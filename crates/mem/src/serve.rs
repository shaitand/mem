// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The store process (SPEC.md section 22.3): the one process that opens
//! the store's files.
//!
//! It listens on the local pipe. A client sends one line and gets one
//! line. A line is either a request of section 30.1, which is answered
//! with a reply, or a control line: the greeting that checks the protocol
//! version, `exit`, and the few things only this process can know for a
//! client (which call a hook announced, the checks a turn close must test,
//! the turn a session has open).
//!
//! The process keeps nothing that is not in the store except what it can
//! rebuild: the announcements of calls, the count of late hooks and the
//! time of recent points are gone when it exits and nothing depends on
//! them.

use crate::client::{Asks, Caller, request_id};
use crate::files::{self, canonical_text};
use crate::home::Home;
use crate::{hook, journal, pipe};
use interprocess::local_socket::Stream;
use interprocess::local_socket::prelude::*;
use mem_core::sequence::Engine;
use mem_core::transaction::{self, IdPool};
use mem_core::{Env, ops, recompute, reference, rows};
use mem_meaning::{
    BUILTIN_TABLE_HASH, CalibrationFile, CalibrationValues, Checked, MeaningForm,
    SHIPPED_CALIBRATION_HASH, Selected, TextRules, calibrate, calibration_is_current, select,
};
use mem_store_sql::{SCHEMA_VERSION, ShardedStore, SqlOptions, is_already_open};
use mem_types::{
    Calibration, DocId, DocumentRow, EmbedUse, ErrorCode, MeaningComponent, MeaningSetting,
    MemError, MemResult, Outcome, PROTOCOL_VERSION, Reply, Request, RequestId, SessionId, Store,
    WallMs,
};
use serde_json::{Value, json};
use std::collections::{BTreeSet, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

/// How a run of the store process ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// It served and has exited: it was asked to, or had no client for
    /// `SERVE_IDLE`.
    Served,
    /// Another store process holds the store, so this one exits.
    AlreadyRunning,
}

/// A call a hook announced, for the tool server to claim (section 30.2).
struct Announced {
    session: String,
    op: String,
    args: String,
    call_id: Option<String>,
    step: Option<u64>,
    at: Instant,
}

/// How many announcements are kept, and for how long.
const ANNOUNCED_MAX: usize = 256;
const ANNOUNCED_FOR: Duration = Duration::from_secs(600);
/// How many recent points the slowest is taken over.
const POINTS_KEPT: usize = 100;
/// The folder among a store's own files that `mem store join` passes an
/// export through.
pub const JOINS_FOLDER: &str = "joins";

/// The store process.
pub struct Server {
    home: Home,
    store: RwLock<Option<ShardedStore>>,
    meaning: Checked,
    form: MeaningForm,
    /// Why the configured component is not the one in use, if it is not.
    meaning_note: Option<String>,
    words: TextRules,
    announced: Mutex<VecDeque<Announced>>,
    late_hooks: AtomicU64,
    /// Requests answered with the error `conflict`.
    conflicts_answered: AtomicU64,
    clients: AtomicU64,
    quiet_since: Mutex<Instant>,
    exiting: AtomicBool,
    /// Set once the loop that waits for clients has ended.
    stopped: AtomicBool,
    backed_up_at: AtomicU64,
    points: Mutex<VecDeque<u64>>,
    /// The connection whose join this store is closed for, or 0 while it
    /// is open (section 31.2): from the export a join asked for until
    /// that join ends, or until the connection that asked for it closes.
    /// Nothing is asked of the store meanwhile, so that what the export
    /// holds is all the store holds. A connection of its own is counted
    /// among the clients, so the process does not leave for want of use
    /// while it is closed; and a join that dies leaves no store closed.
    joining: AtomicU64,
    /// The number the next connection takes, from 1.
    connections: AtomicU64,
    /// The requests under way, and whether the process was asked to leave
    /// while some were.
    flight: Mutex<Flight>,
    /// Held by whoever takes up the journal: one at a time, in order.
    journal: Mutex<()>,
    /// Journal entries taken up, and those dropped.
    journal_applied: AtomicU64,
    journal_dropped: AtomicU64,
    /// The ids of the requests being answered. A request that comes under
    /// an id being answered waits for that answer and is then given it
    /// from the record: the record is written after the work, and two at
    /// once would each find none and each do the work (section 22.1,
    /// rule 4).
    answering: Mutex<BTreeSet<RequestId>>,
    answered: Condvar,
}

/// A request being answered: its id is held until the answer is made.
struct Answering<'a> {
    server: &'a Server,
    id: &'a RequestId,
}

impl Drop for Answering<'_> {
    fn drop(&mut self) {
        lock(&self.server.answering).remove(self.id);
        self.server.answered.notify_all();
    }
}

/// The requests under way (section 22.3). A process asked to leave while
/// some are goes on serving until those are done, and only those: what
/// comes after the asking is served, and waited for by nobody.
#[derive(Default)]
struct Flight {
    under_way: u64,
    /// Asked to leave, and still serving.
    leaving: bool,
    /// Of the requests under way when it was asked, those not yet done.
    owed: u64,
}

/// One request under way, from its start to its answer.
struct UnderWay<'a> {
    server: &'a Server,
    /// It began before the process was asked to leave.
    before: bool,
}

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        let leave = {
            let mut flight = lock(&self.server.flight);
            flight.under_way = flight.under_way.saturating_sub(1);
            if self.before && flight.leaving {
                flight.owed = flight.owed.saturating_sub(1);
            }
            flight.leaving && flight.owed == 0
        };
        if leave {
            self.server.begin_exit();
        }
    }
}

/// What a request is refused with when the store has been let go of.
const EXITING: &str = "the store process is exiting";

/// What a request is refused with while the store is closed for a join.
const JOINING: &str = "this store is being joined into the shared store: ask again in a moment";

/// How often the store process asks again, in place, a request of a
/// journal entry that lost its conflicts, and how long it waits between.
const JOURNAL_TRIES: u32 = 10;
const JOURNAL_PAUSE: Duration = Duration::from_millis(50);

/// Whether a reply says no more than that this process is on its way out.
/// Such a reply is not written: the connection ends instead, and the
/// client sends the request again to the next store process, under the
/// same id (section 22.3).
fn is_exiting(reply: &Reply) -> bool {
    matches!(&reply.outcome, Outcome::Failed(error)
        if error.code == ErrorCode::Conflict && error.message == EXITING)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn refused(code: ErrorCode, message: impl Into<String>) -> MemError {
    MemError::refused(code, message)
}

fn bad(message: impl Into<String>) -> MemError {
    refused(ErrorCode::BadArgument, message)
}

/// The meaning component a store starts with, and the calibration to
/// store for it, worked out before any transaction begins.
struct Meaning {
    selected: Selected,
    note: Option<String>,
    calibration: Option<Calibration>,
}

/// Selects the component the configuration names and works out its
/// calibration where one is owed: at install, and when the shipped
/// calibration file is not the one the stored calibration was made from
/// (section 22.1, rule 10). A component that cannot be made, or that the
/// calibration refuses at install, leaves the system running with none.
fn start_meaning(home: &Home, store: &ShardedStore) -> MemResult<Meaning> {
    let (wide, stored) = {
        let txn = store.begin_read()?;
        (txn.store_wide()?, txn.calibration()?)
    };
    let new_store = wide.is_none();
    let stored_by = wide.as_ref().and_then(|row| row.meaning_by.clone());
    let (mut selected, mut note) = match select(&home.config, &Home::models(), stored_by.as_ref()) {
        Ok(selected) => (selected, None),
        Err(error) => (Selected::none(), Some(error.to_string())),
    };
    let mut calibration = None;
    if let Some(id) = selected.component.id() {
        let installing = new_store;
        let same = stored_by.as_ref() == Some(&id);
        let file = CalibrationFile::shipped().map_err(|error| bad(error.to_string()))?;
        let owed =
            installing || (same && !calibration_is_current(stored.as_ref(), Some(&id), &file));
        if owed {
            let values = CalibrationValues::from_config(&home.config);
            match selected.calibrate(&file, values) {
                Ok(made) => calibration = Some(made),
                Err(error) if installing => {
                    note = Some(error.to_string());
                    selected = Selected::none();
                }
                // The stored calibration stays in use until it can be
                // computed.
                Err(error) => note = Some(error.to_string()),
            }
        }
    }
    Ok(Meaning {
        selected,
        note,
        calibration,
    })
}

impl Server {
    /// Opens the store of a home and makes it ready to serve. Gives `None`
    /// when another process holds the store.
    pub fn open(home: Home) -> Result<Option<Server>, String> {
        std::fs::create_dir_all(&home.folder)
            .map_err(|error| format!("{}: {error}", home.folder.display()))?;
        let paths = home.shard_paths();
        let store = match ShardedStore::open(&paths, &SqlOptions::from_config(&home.config)) {
            Ok(store) => store,
            Err(error) if is_already_open(&error) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let meaning = start_meaning(&home, &store).map_err(|error| error.to_string())?;
        let mut ids = IdPool::new(&store);
        let wide = transaction::run(&store, &home.config, &mut ids, |txn, _| {
            let wide = rows::init_store(txn, &home.config, meaning.selected.component.id())?;
            if let Some(calibration) = &meaning.calibration {
                txn.put_calibration(calibration)?;
            }
            Ok(wide)
        })
        .map_err(|error| error.to_string())?;
        drop(ids);
        Ok(Some(Server {
            words: TextRules::from_config(&home.config),
            home,
            store: RwLock::new(Some(store)),
            meaning: meaning.selected.component,
            form: meaning.selected.form,
            meaning_note: meaning.note,
            announced: Mutex::new(VecDeque::new()),
            late_hooks: AtomicU64::new(0),
            conflicts_answered: AtomicU64::new(0),
            clients: AtomicU64::new(0),
            quiet_since: Mutex::new(Instant::now()),
            exiting: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            backed_up_at: AtomicU64::new(wide.rounds_closed),
            joining: AtomicU64::new(0),
            connections: AtomicU64::new(1),
            points: Mutex::new(VecDeque::new()),
            flight: Mutex::new(Flight::default()),
            journal: Mutex::new(()),
            journal_applied: AtomicU64::new(0),
            journal_dropped: AtomicU64::new(0),
            answering: Mutex::new(BTreeSet::new()),
            answered: Condvar::new(),
        }))
    }

    fn env(&self) -> Env<'_> {
        Env {
            config: &self.home.config,
            meaning: &self.meaning,
            words: &self.words,
            windows_paths: cfg!(windows),
        }
    }

    /// Stops the process from taking clients, and wakes the loop that
    /// waits for them. The requests in flight are waited for when the
    /// store is closed.
    fn begin_exit(&self) {
        if !self.exiting.swap(true, Ordering::SeqCst) {
            let _ = pipe::connect(&self.home.folder);
        }
    }

    /// Marks a request as under way until what this gives is dropped.
    fn under_way(&self) -> UnderWay<'_> {
        let mut flight = lock(&self.flight);
        flight.under_way += 1;
        UnderWay {
            server: self,
            before: !flight.leaving,
        }
    }

    /// The process is asked to leave. With nothing under way it leaves
    /// now. With a request under way it goes on serving, that request and
    /// whatever comes meanwhile, and leaves when the requests that were
    /// under way at the asking are done (section 22.3). Gives whether it
    /// still serves.
    fn leave(&self) -> bool {
        let serving = {
            let mut flight = lock(&self.flight);
            if !flight.leaving && flight.under_way > 0 {
                flight.leaving = true;
                flight.owed = flight.under_way;
            }
            flight.leaving && flight.owed > 0
        };
        if !serving {
            self.begin_exit();
        }
        serving && !self.exiting.load(Ordering::SeqCst)
    }

    /// Takes up the journal (section 22.4): every event a hook left
    /// because the store process did not take it in time, oldest first,
    /// before the request that found them is served. Each is done as the
    /// hook would have done it, at the moment it happened, with nothing
    /// printed. An entry is taken away once it has been taken up, whether
    /// or not the store refused something of it; one that finds the store
    /// closed stays, and so do those after it. Gives whether entries were
    /// left because the store is closed.
    fn take_up_journal(&self) -> bool {
        if !journal::any(&self.home.folder) {
            return false;
        }
        let _one = lock(&self.journal);
        journal::sweep(&self.home.folder);
        for path in journal::waiting(&self.home.folder) {
            if self.exiting.load(Ordering::SeqCst) || self.joining.load(Ordering::SeqCst) != 0 {
                return true;
            }
            let now = now_ms();
            let entry = match journal::find(&path) {
                // Its hook came to the end of its work after all and took
                // it away.
                journal::Found::Gone => continue,
                journal::Found::Entry(entry)
                    if now.saturating_sub(entry.at_ms) <= journal::KEPT_FOR_MS =>
                {
                    entry
                }
                journal::Found::Entry(_) | journal::Found::NoEntry => {
                    journal::remove(&path);
                    self.journal_dropped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            };
            let mut direct = Direct {
                server: self,
                entry: &entry.id,
                at: entry.at_ms.min(now),
                closed: false,
            };
            let taken = hook::take_up(&mut direct, &entry, &self.home);
            if direct.closed {
                return true;
            }
            journal::remove(&path);
            let count = if taken {
                &self.journal_applied
            } else {
                &self.journal_dropped
            };
            count.fetch_add(1, Ordering::Relaxed);
        }
        false
    }

    /// Holds a request's id while it is answered, waiting first for any
    /// request under the same id that is being answered now.
    fn answering<'a>(&'a self, id: &'a RequestId) -> Option<Answering<'a>> {
        if id.as_str().is_empty() {
            return None;
        }
        let mut ids = lock(&self.answering);
        while ids.contains(id) {
            ids = self
                .answered
                .wait(ids)
                .unwrap_or_else(PoisonError::into_inner);
        }
        ids.insert(id.clone());
        Some(Answering { server: self, id })
    }

    /// Serves until asked to exit or until there has been no client for
    /// `SERVE_IDLE`, then closes the store.
    pub fn serve(self) -> Result<(), String> {
        Server::serve_shared(Arc::new(self))
    }

    /// [`Server::serve`], for a store process someone else also holds.
    fn serve_shared(server: Arc<Server>) -> Result<(), String> {
        let listener = pipe::listen(&server.home.folder)
            .map_err(|error| format!("{}: {error}", pipe::name_of(&server.home.folder)))?;
        let idle = Duration::from_millis(server.home.config.serve_idle);
        let watcher = Arc::clone(&server);
        std::thread::spawn(move || {
            let pause = (idle / 4).clamp(Duration::from_millis(10), Duration::from_millis(250));
            while !watcher.stopped.load(Ordering::SeqCst) {
                std::thread::sleep(pause);
                if watcher.exiting.load(Ordering::SeqCst) {
                    // Wakes the loop that waits for clients, again and
                    // again until it has ended: one lost wake must not
                    // leave a process that serves nobody.
                    let _ = pipe::connect(&watcher.home.folder);
                    continue;
                }
                let quiet = watcher.clients.load(Ordering::SeqCst) == 0
                    && lock(&watcher.quiet_since).elapsed() >= idle;
                if quiet {
                    watcher.begin_exit();
                }
            }
        });
        for stream in listener.incoming() {
            if server.exiting.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = stream else { continue };
            server.clients.fetch_add(1, Ordering::SeqCst);
            let worker = Arc::clone(&server);
            std::thread::spawn(move || {
                worker.connection(stream);
                *lock(&worker.quiet_since) = Instant::now();
                worker.clients.fetch_sub(1, Ordering::SeqCst);
            });
        }
        server.stopped.store(true, Ordering::SeqCst);
        drop(listener);
        // Waits for the requests in flight, which hold the store for
        // reading.
        let store = server
            .store
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        match store {
            Some(store) => store.close().map_err(|error| error.to_string()),
            None => Ok(()),
        }
    }

    /// One client, from its greeting to the end of its connection.
    fn connection(&self, stream: Stream) {
        let started = Instant::now();
        let number = self.connections.fetch_add(1, Ordering::SeqCst);
        let mut conn = BufReader::new(stream);
        let mut budget: Option<u64> = None;
        let mut said_bye = false;
        let max = self.home.config.req_max;
        loop {
            let mut line = Vec::new();
            match (&mut conn)
                .take(max.saturating_add(1))
                .read_until(b'\n', &mut line)
            {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if self.exiting.load(Ordering::SeqCst) {
                // Not served: the client sends it again to the next store
                // process, under the same id.
                break;
            }
            let answer = if line.last() != Some(&b'\n')
                && u64::try_from(line.len()).unwrap_or(u64::MAX) > max
            {
                let reply = Reply::failed(
                    RequestId::default(),
                    ErrorCode::TooLarge,
                    format!("a request is over REQ_MAX ({max} bytes)"),
                );
                let _ = write_line(&mut conn, &json!(reply));
                break;
            } else {
                match serde_json::from_slice::<Value>(&line) {
                    Err(error) => json!(Reply::failed(
                        RequestId::default(),
                        ErrorCode::BadArgument,
                        format!("the line is not JSON: {error}"),
                    )),
                    Ok(value) if value.get("hello").is_some() => {
                        budget = value["budget_ms"].as_u64();
                        // The program is named so that a client of a newer
                        // one can put its own in this one's place.
                        json!({
                            "hello": mem_types::greeting_answer(value["hello"].as_u64()),
                            "program": mem_types::PROGRAM,
                        })
                    }
                    Ok(value) if value.get("bye").is_some() => {
                        said_bye = true;
                        break;
                    }
                    Ok(value) if value.get("control").is_some() => {
                        // What a control line tells of a turn is told
                        // after the journal, like any request.
                        if matches!(value["control"].as_str(), Some("turn" | "checks")) {
                            let _under_way = self.under_way();
                            self.take_up_journal();
                            self.control(&value)
                        } else {
                            self.control(&value)
                        }
                    }
                    Ok(value) => match serde_json::from_value::<Request>(value) {
                        Ok(request) => {
                            let _under_way = self.under_way();
                            // Entries left because this process is on its
                            // way out are the next one's to take up, and
                            // so is whatever came after them.
                            if self.take_up_journal() && self.exiting.load(Ordering::SeqCst) {
                                break;
                            }
                            let reply = self.request_on(number, &request);
                            if is_exiting(&reply) {
                                // Not answered: the client sends it again
                                // to the next store process.
                                break;
                            }
                            json!(reply)
                        }
                        Err(error) => json!(Reply::failed(
                            RequestId::default(),
                            ErrorCode::BadArgument,
                            format!("the line is not a request: {error}"),
                        )),
                    },
                }
            };
            if write_line(&mut conn, &answer).is_err() {
                break;
            }
        }
        // A store closed for the join of this connection opens again when
        // the connection ends, whether or not it said the join had ended.
        let _ = self
            .joining
            .compare_exchange(number, 0, Ordering::SeqCst, Ordering::SeqCst);
        if let Some(budget) = budget {
            let late = started.elapsed() > Duration::from_millis(budget);
            if late || !said_bye {
                self.late_hooks.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// A control line.
    fn control(&self, value: &Value) -> Value {
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        match value["control"].as_str() {
            Some("exit") => {
                if self.leave() {
                    json!({ "ok": true, "serving": true })
                } else {
                    json!({ "ok": true })
                }
            }
            Some("announce") => {
                let (Some(session), Some(op)) = (text("session"), text("op")) else {
                    return json!({ "ok": false });
                };
                let mut announced = lock(&self.announced);
                announced.retain(|one| one.at.elapsed() < ANNOUNCED_FOR);
                while announced.len() >= ANNOUNCED_MAX {
                    announced.pop_front();
                }
                announced.push_back(Announced {
                    session,
                    op,
                    args: canonical_text(&value["args"]),
                    call_id: text("call_id"),
                    step: value["step"].as_u64(),
                    at: Instant::now(),
                });
                json!({ "ok": true })
            }
            Some("claim") => {
                // The same tool with the same argument text, next in order
                // (section 30.2).
                let op = text("op").unwrap_or_default();
                let args = canonical_text(&value["args"]);
                let mut announced = lock(&self.announced);
                let found = announced
                    .iter()
                    .position(|one| one.op == op && one.args == args)
                    .and_then(|at| announced.remove(at));
                match found {
                    Some(one) => json!({
                        "session": one.session,
                        "call_id": one.call_id,
                        "step": one.step,
                    }),
                    None => json!({ "session": null }),
                }
            }
            Some("turn") => self
                .with_engine(|engine| {
                    let session = SessionId::from(text("session").unwrap_or_default());
                    let info = engine.turn_info(&session)?;
                    Ok(json!({
                        "turn": info.turn.map(|turn| turn.get()),
                        "first_reply": info.first_reply,
                        "method": info.method,
                        "working_folder": info.working_folder,
                    }))
                })
                .unwrap_or_else(|_| json!({ "turn": null })),
            Some("checks") => self
                .with_engine(|engine| {
                    let session = SessionId::from(text("session").unwrap_or_default());
                    let (asked, touched) = engine.file_checks(&session)?;
                    let checks: Vec<Value> = asked
                        .iter()
                        .map(|check| {
                            json!({
                                "id": format!("e{}", check.id.get()),
                                "glob": check.glob,
                                "regex": check.regex,
                            })
                        })
                        .collect();
                    Ok(json!({
                        "checks": checks,
                        "touched": touched,
                        "allowed": self.allowed_folders(text("working_folder").as_deref()),
                    }))
                })
                .unwrap_or_else(|_| json!({ "checks": [], "touched": [], "allowed": [] })),
            _ => json!({ "ok": false }),
        }
    }

    /// Runs something against the store, unless the process is exiting.
    fn with_engine<T>(&self, work: impl FnOnce(&Engine<'_>) -> MemResult<T>) -> MemResult<T> {
        let guard = self.store.read().unwrap_or_else(PoisonError::into_inner);
        let Some(store) = guard.as_ref() else {
            return Err(refused(ErrorCode::Conflict, EXITING));
        };
        work(&Engine::new(store, self.env()))
    }

    /// Answers one request of the connection with this number, and counts
    /// an answer that is the error `conflict`: the one who asked was told
    /// to ask again, which the store's own running again is there to spare
    /// them (section 22.1, rule 3).
    fn request_on(&self, connection: u64, request: &Request) -> Reply {
        self.request_at(connection, request, None)
    }

    /// [`Server::request_on`], at a moment the caller gives: an event of
    /// the journal is done at the moment it happened.
    fn request_at(&self, connection: u64, request: &Request, at: Option<u64>) -> Reply {
        let _answering = self.answering(&request.id);
        let reply = self.answer_on(connection, request, at);
        // One that is not written is not an answer anyone was given.
        if matches!(&reply.outcome, Outcome::Failed(error) if error.code == ErrorCode::Conflict)
            && !is_exiting(&reply)
        {
            self.conflicts_answered.fetch_add(1, Ordering::Relaxed);
        }
        reply
    }

    fn answer_on(&self, connection: u64, request: &Request, at: Option<u64>) -> Reply {
        let id = request.id.clone();
        if !mem_types::speaks(u64::from(request.v)) {
            return Reply::failed(
                id,
                ErrorCode::BadArgument,
                format!(
                    "the request is of protocol version {}, and this store process speaks {} to {PROTOCOL_VERSION}",
                    request.v,
                    mem_types::OLDEST_PROTOCOL
                ),
            );
        }
        let own_export = request.op == "export"
            && request.args.get("own").and_then(Value::as_bool) == Some(true);
        if own_export {
            // Closed first, then every request under way is waited for:
            // one that began before sees the store through, and one that
            // begins after is refused below.
            // One join at a time: a store closed for another connection
            // is closed to this one too.
            if let Err(other) =
                self.joining
                    .compare_exchange(0, connection, Ordering::SeqCst, Ordering::SeqCst)
                && other != connection
            {
                return Reply::failed(id, ErrorCode::Conflict, JOINING);
            }
            drop(self.store.write().unwrap_or_else(PoisonError::into_inner));
        }
        if request.op == "join-end" {
            // The join is ended by the connection that began it, and by
            // no other: a store closed for one join is not opened by the
            // end of another.
            let _ =
                self.joining
                    .compare_exchange(connection, 0, Ordering::SeqCst, Ordering::SeqCst);
            let open = self.joining.load(Ordering::SeqCst) == 0;
            return Reply::done(id, json!({ "open": open }));
        }
        let guard = self.store.read().unwrap_or_else(PoisonError::into_inner);
        let Some(store) = guard.as_ref() else {
            return Reply::failed(id, ErrorCode::Conflict, EXITING);
        };
        if !own_export && self.joining.load(Ordering::SeqCst) != 0 {
            return Reply::failed(id, ErrorCode::Conflict, JOINING);
        }
        let engine = Engine::new(store, self.env());
        let folder = self.working_folder(&engine, request);
        let folder = folder.as_deref();
        let own = match request.op.as_str() {
            "index" => Some(self.index(&engine, request, folder)),
            "recompute" => Some(self.recompute(store)),
            "health" => Some(self.health(store)),
            "backup" => Some(self.backup(store, request, folder)),
            "export" => Some(self.export(store, request, folder)),
            "import" => Some(self.import(store, request, folder)),
            "join" => Some(self.join(&engine, request)),
            "serve" => Some(Err(bad("`serve` is run, not asked for"))),
            _ => None,
        };
        if let Some(result) = own {
            return match result {
                Ok(value) => Reply::done(id, value),
                Err(error) => Reply::of_error(id.clone(), &error).unwrap_or_else(|| {
                    Reply::failed(id, ErrorCode::BadArgument, error.to_string())
                }),
            };
        }
        let op = request.op.as_str();
        if matches!(op, "search" | "close-turn") {
            self.refresh_marked(&engine, folder);
        }
        let changed = |listed: Vec<DocumentRow>| self.changed_documents(&engine, listed, folder);
        let began = Instant::now();
        let wall = WallMs(at.unwrap_or_else(now_ms));
        let mut reply = ops::handle_with(&engine, request, wall, &changed).unwrap_or_else(|| {
            Reply::failed(
                id,
                ErrorCode::BadArgument,
                format!("`{op}` is not an operation of the store process"),
            )
        });
        if !reply.ok() {
            return reply;
        }
        match op {
            "point" => {
                let took = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
                let mut points = lock(&self.points);
                if points.len() >= POINTS_KEPT {
                    points.pop_front();
                }
                points.push_back(took);
            }
            "acted" => {
                if let Some(session) = &request.session {
                    self.after_action(&engine, session, folder);
                }
            }
            "close-turn" | "end-session" => self.backup_if_due(store),
            "stats" => {
                if let Outcome::Done(Value::Object(result)) = &mut reply.outcome {
                    result.insert("process".into(), self.figures(store));
                }
            }
            "config" => {
                if let Outcome::Done(Value::Object(result)) = &mut reply.outcome {
                    result.insert(
                        "store_folder".into(),
                        json!(self.home.folder.to_string_lossy()),
                    );
                }
            }
            _ => {}
        }
        reply
    }

    /// The figures only this process has: the hooks that passed their
    /// deadline, the slowest recent point, and how the store's writers
    /// fared (section 22.3).
    fn figures(&self, store: &ShardedStore) -> Value {
        let shards: Vec<Value> = store
            .stats()
            .iter()
            .map(|stats| {
                json!({
                    "commits": stats.commits,
                    "conflicts": stats.conflicts,
                    "writer_turns": stats.writer_turns,
                    "longest_writer_wait_ms": u64::try_from(stats.longest_writer_wait.as_millis())
                        .unwrap_or(u64::MAX),
                    "writers_gave_up": stats.writers_gave_up,
                })
            })
            .collect();
        json!({
            "program": mem_types::PROGRAM,
            "late_hooks": self.late_hooks.load(Ordering::Relaxed),
            "conflicts_answered": self.conflicts_answered.load(Ordering::Relaxed),
            "slowest_recent_point_us": lock(&self.points).iter().max().copied(),
            "clients": self.clients.load(Ordering::SeqCst),
            "journal": {
                "waiting": journal::waiting(&self.home.folder).len(),
                "taken_up": self.journal_applied.load(Ordering::Relaxed),
                "dropped": self.journal_dropped.load(Ordering::Relaxed),
            },
            "shards": shards,
            "commits_over_several_shards": store.commits_over_several_shards(),
        })
    }

    /// The working folder a request's paths are taken against: the one it
    /// gives, else the one its session opened its turn in.
    fn working_folder(&self, engine: &Engine<'_>, request: &Request) -> Option<String> {
        if let Some(given) = request.args.get("working_folder").and_then(Value::as_str) {
            return Some(given.to_owned());
        }
        let session = request.session.as_ref()?;
        engine.turn_info(session).ok()?.working_folder
    }

    /// The allowed folders in normal form: those of the configuration, or
    /// the working folder where it lists none (section 30.4).
    fn allowed_folders(&self, folder: Option<&str>) -> Vec<String> {
        files::allowed_folders(&self.home.config, folder)
    }

    /// The normal form of a path a request names, refused unless it lies
    /// inside the allowed folders.
    fn allowed_path(&self, request: &Request, folder: Option<&str>) -> MemResult<String> {
        let Some(path) = request.args.get("path").and_then(Value::as_str) else {
            return Err(bad("`path` is missing"));
        };
        let path = files::normal(path, folder);
        if !files::is_allowed(&path, &self.allowed_folders(folder)) {
            return Err(refused(
                ErrorCode::OutsideAllowed,
                format!("{path} is outside the allowed folders"),
            ));
        }
        Ok(path)
    }

    /// The path a request names for something new, refused unless it lies
    /// inside the allowed folders: given back in the case it was written
    /// in, which is the name the new file or folder gets.
    fn allowed_new_path(&self, request: &Request, folder: Option<&str>) -> MemResult<String> {
        self.allowed_path(request, folder)?;
        let path = request.args.get("path").and_then(Value::as_str);
        Ok(files::as_written(path.unwrap_or_default(), folder))
    }

    /// Reads, splits and stores one document. The file is read and its
    /// vectors are computed before any transaction that writes begins.
    fn index_file(&self, engine: &Engine<'_>, path: &str, kept: bool) -> MemResult<Value> {
        let (text, file_hash) = files::read_document(path, self.home.config.doc_max)?;
        let pieces = mem_meaning::split_document(&text, self.home.config.chunk_max);
        let input = reference::IndexInput {
            path: path.to_owned(),
            file_hash,
            kept,
            pieces,
        };
        let prepared = {
            let txn = engine.store.begin_read()?;
            reference::prepare_index(txn.as_ref(), &engine.env, input)?
        };
        let counts = reference::index_document(engine.store, &engine.env, &prepared)?;
        Ok(json!({
            "added": counts.added,
            "changed": counts.changed,
            "removed": counts.removed,
        }))
    }

    /// `index` (section 30.3).
    fn index(
        &self,
        engine: &Engine<'_>,
        request: &Request,
        folder: Option<&str>,
    ) -> MemResult<Value> {
        if request.args.get("remove").and_then(Value::as_bool) == Some(true) {
            let Some(path) = request.args.get("path").and_then(Value::as_str) else {
                return Err(bad("`path` is missing"));
            };
            let path = files::normal(path, folder);
            let counts = reference::remove_document(engine.store, &engine.env, &path)?;
            return Ok(json!({ "added": 0, "changed": 0, "removed": counts.removed }));
        }
        let path = self.allowed_path(request, folder)?;
        let kept = reference::in_kept_folder(&engine.env, &path, folder);
        self.index_file(engine, &path, kept)
    }

    /// Compares each marked document with its file: one that has changed
    /// is indexed again, and the mark of one that has not is cleared
    /// (section 18, "Kept folders").
    fn refresh_marked(&self, engine: &Engine<'_>, folder: Option<&str>) {
        let marked = engine
            .store
            .begin_read()
            .and_then(|txn| reference::marked_documents(txn.as_ref()))
            .unwrap_or_default();
        let allowed = self.allowed_folders(folder);
        for document in marked {
            let changed = files::hash_of(&document.path)
                .is_some_and(|hash| reference::file_changed(&document, &hash));
            let indexed = changed
                && files::is_allowed(&document.path, &allowed)
                && self
                    .index_file(engine, &document.path, document.kept)
                    .is_ok();
            if !indexed {
                let mut ids = IdPool::new(engine.store);
                let _ = transaction::run(engine.store, engine.env.config, &mut ids, |txn, _| {
                    Ok(reference::clear_mark(txn, document.id)?)
                });
            }
        }
    }

    /// Of the documents a query would list, those whose files have changed
    /// and could not be indexed again; the ones that could, have been
    /// (section 10, step 5).
    fn changed_documents(
        &self,
        engine: &Engine<'_>,
        listed: Vec<DocumentRow>,
        folder: Option<&str>,
    ) -> BTreeSet<DocId> {
        let allowed = self.allowed_folders(folder);
        let mut changed = BTreeSet::new();
        for document in listed {
            let same = files::hash_of(&document.path)
                .is_some_and(|hash| !reference::file_changed(&document, &hash));
            if same {
                continue;
            }
            let indexed = files::is_allowed(&document.path, &allowed)
                && self
                    .index_file(engine, &document.path, document.kept)
                    .is_ok();
            if !indexed {
                changed.insert(document.id);
            }
        }
        changed
    }

    /// After an action: indexed documents among its paths are marked, and
    /// a file in a kept folder that is seen for the first time is indexed.
    fn after_action(&self, engine: &Engine<'_>, session: &SessionId, folder: Option<&str>) {
        let Ok(touched) = engine.note_actions(session) else {
            return;
        };
        let allowed = self.allowed_folders(folder);
        for path in touched.to_index {
            if files::is_allowed(&path, &allowed) {
                let _ = self.index_file(engine, &path, true);
            }
        }
    }

    /// `recompute` (section 6.6).
    fn recompute(&self, store: &ShardedStore) -> MemResult<Value> {
        let env = self.env();
        if env.meaning.id().is_none() {
            return Err(bad(match &self.meaning_note {
                Some(note) => format!("there is no meaning component to recompute for: {note}"),
                None => "there is no meaning component to recompute for".to_owned(),
            }));
        }
        let file = CalibrationFile::shipped().map_err(|error| bad(error.to_string()))?;
        let calibration = calibrate(
            &self.meaning,
            &file,
            CalibrationValues::from_config(&self.home.config),
            self.form == MeaningForm::Server,
        )
        .map_err(|error| bad(error.to_string()))?;
        let outcome = recompute::recompute(store, &env, &calibration)?;
        Ok(json!({
            "situations": outcome.situations,
            "elements": outcome.elements,
            "chunks": outcome.chunks,
            "pairs": outcome.pairs,
            "complete": outcome.complete,
        }))
    }

    /// `health` (section 30.3). `ok` is false when a check fails.
    fn health(&self, store: &ShardedStore) -> MemResult<Value> {
        let env = self.env();
        let integrity = store.integrity_check()?;
        let component = env.meaning.id();
        let (wide, calibration, owed, measurement) = {
            let txn = store.begin_read()?;
            (
                rows::store_wide(txn.as_ref(), env.config)?,
                txn.calibration()?,
                recompute::recompute_owed(txn.as_ref(), &env)?,
                mem_core::measure::seat_health(txn.as_ref(), env.config)?,
            )
        };
        // A warning, never a failure: attention that does not reach the
        // memory is silent otherwise (section 33.2).
        let warnings = mem_core::measure::warnings(&measurement);
        let owed = owed || wide.meaning_by != component;
        let server_answers = match &self.home.config.meaning {
            MeaningSetting::Server { .. } => Some(
                component.is_some()
                    && env
                        .meaning
                        .embed(&["health"], EmbedUse::Point)
                        .is_ok_and(|vectors| vectors.iter().all(Option::is_some)),
            ),
            _ => None,
        };
        let mut backups: Vec<String> = std::fs::read_dir(self.home.backups())
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        backups.sort();
        let ok =
            integrity.is_empty() && server_answers != Some(false) && self.meaning_note.is_none();
        Ok(json!({
            "ok": ok,
            "warnings": warnings,
            "measurement": measurement,
            "integrity": integrity,
            "schema_version": SCHEMA_VERSION,
            "shards": store.shard_count(),
            "component": component,
            "component_of_store": wide.meaning_by,
            "component_note": self.meaning_note,
            "calibration": calibration.map(|calibration| json!({
                "component": calibration.component,
                "c0": calibration.c0,
                "c1": calibration.c1,
                "file_hash": calibration.file_hash.to_string(),
            })),
            "table_hash": BUILTIN_TABLE_HASH,
            "calibration_file_hash": SHIPPED_CALIBRATION_HASH,
            "recompute_owed": owed,
            "server_answers": server_answers,
            "last_idle": wide.last_idle,
            "rounds_closed": wide.rounds_closed,
            "backups": backups,
            "process": self.figures(store),
        }))
    }

    /// `backup` (section 22.1, rule 10): to the path given, inside the
    /// allowed folders, or to a new folder among the store's own backups.
    fn backup(
        &self,
        store: &ShardedStore,
        request: &Request,
        folder: Option<&str>,
    ) -> MemResult<Value> {
        if request.args.get("path").is_some() {
            let path = self.allowed_new_path(request, folder)?;
            store.backup_to(&path)?;
            return Ok(json!({ "path": path }));
        }
        let path = self.backup_to_own(store)?;
        Ok(json!({ "path": path }))
    }

    /// A backup among the store's own, of which the last `BACKUP_KEEP` are
    /// kept.
    fn backup_to_own(&self, store: &ShardedStore) -> MemResult<String> {
        let folder = self.home.backups();
        std::fs::create_dir_all(&folder)
            .map_err(|error| bad(format!("{}: {error}", folder.display())))?;
        let mut target = folder.join(format!("backup-{:013}", now_ms()));
        let mut again = 0;
        while target.exists() {
            again += 1;
            target = folder.join(format!("backup-{:013}-{again}", now_ms()));
        }
        store.backup_to(&target)?;
        let mut kept: Vec<_> = std::fs::read_dir(&folder)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| entry.file_name().to_string_lossy().starts_with("backup-"))
                    .map(|entry| entry.path())
                    .collect()
            })
            .unwrap_or_default();
        kept.sort();
        let keep = usize::try_from(self.home.config.backup_keep).unwrap_or(usize::MAX);
        let over = kept.len().saturating_sub(keep);
        for old in kept.into_iter().take(over) {
            let _ = std::fs::remove_dir_all(old);
        }
        Ok(target.to_string_lossy().into_owned())
    }

    /// Takes a backup when another `BACKUP_EVERY` rounds have closed.
    fn backup_if_due(&self, store: &ShardedStore) {
        let every = self.home.config.backup_every.max(1);
        let Ok(Some(wide)) = store.begin_read().and_then(|txn| txn.store_wide()) else {
            return;
        };
        let last = self.backed_up_at.load(Ordering::SeqCst);
        if wide.rounds_closed / every > last / every
            && self
                .backed_up_at
                .compare_exchange(last, wide.rounds_closed, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            let _ = self.backup_to_own(store);
        }
    }

    /// `export`: every row of the store, one record on a line, in a form
    /// that does not depend on the database engine.
    fn export(
        &self,
        store: &ShardedStore,
        request: &Request,
        folder: Option<&str>,
    ) -> MemResult<Value> {
        let batch = usize::try_from(self.home.config.store_batch)
            .unwrap_or(200)
            .max(1);
        // `own`: among the store's own files, for `mem store join`, which
        // takes the file away once it is written.
        let path = if request.args.get("own").and_then(Value::as_bool) == Some(true) {
            let folder = self.home.folder.join(JOINS_FOLDER);
            std::fs::create_dir_all(&folder)
                .map_err(|error| bad(format!("{}: {error}", folder.display())))?;
            folder
                .join(format!("out-{:013}-{}.jsonl", now_ms(), std::process::id()))
                .to_string_lossy()
                .into_owned()
        } else {
            self.allowed_new_path(request, folder)?
        };
        let rows = files::export(store, &path, batch)?;
        Ok(json!({ "path": path, "rows": rows }))
    }

    /// `join` (section 31.2): the export of a store of its own, which
    /// `mem store join` has put among this store's own files, becomes the
    /// scope named. `file` is a name in the store's `joins` folder and
    /// nothing else: this reads no path a request gives. `from` names the
    /// store joined: a store is brought once, and a join of one brought
    /// before is answered with what it brought then. With no `file` the
    /// request only asks whether `from` was joined.
    fn join(&self, engine: &Engine<'_>, request: &Request) -> MemResult<Value> {
        let from = request
            .args
            .get("from")
            .and_then(Value::as_str)
            .filter(|from| !from.trim().is_empty())
            .ok_or_else(|| bad("`from` is missing"))?;
        let answer = |joined: &mem_core::join::Joined, scope: &str| -> MemResult<Value> {
            let mut reply = serde_json::to_value(joined)
                .map_err(|error| bad(format!("the outcome does not print: {error}")))?;
            reply["joined"] = json!(true);
            reply["scope"] = json!(scope);
            // Vectors made by another component are not brought: they are
            // owed.
            reply["recompute_owed"] = json!(!joined.vectors);
            Ok(reply)
        };
        let Some(name) = request.args.get("file").and_then(Value::as_str) else {
            return match engine.joined_before(from)? {
                Some((scope, before)) => answer(&before, &scope),
                None => Ok(json!({ "joined": false })),
            };
        };
        if name.is_empty()
            || name.starts_with('.')
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(bad("`file` is a name in the store's joins folder"));
        }
        let scope = request
            .args
            .get("scope")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("`scope` is missing"))?;
        let path = self.home.folder.join(JOINS_FOLDER).join(name);
        if let Some((scope, before)) = engine.joined_before(from)? {
            let _ = std::fs::remove_file(&path);
            return answer(&before, &scope);
        }
        let rows = files::read_rows(&path.to_string_lossy())?;
        let joined = engine.join(&rows, scope, from)?;
        let _ = std::fs::remove_file(&path);
        answer(&joined, scope)
    }

    /// `import`: the export format, in batches, into a store that holds
    /// nothing.
    fn import(
        &self,
        store: &ShardedStore,
        request: &Request,
        folder: Option<&str>,
    ) -> MemResult<Value> {
        let path = self.allowed_path(request, folder)?;
        let batch = usize::try_from(self.home.config.store_batch)
            .unwrap_or(200)
            .max(1);
        let rows = files::import(store, &path, batch)?;
        Ok(json!({ "path": path, "rows": rows }))
    }
}

fn write_line(conn: &mut BufReader<Stream>, value: &Value) -> io::Result<()> {
    let mut line = value.to_string();
    line.push('\n');
    let stream = conn.get_mut();
    stream.write_all(line.as_bytes())?;
    stream.flush()
}

/// The store process as the taker of its own journal's requests: what a
/// hook would have asked over the pipe is asked here, at the moment of
/// the hook's event (section 22.4).
struct Direct<'a> {
    server: &'a Server,
    /// The name of the entry being taken up.
    entry: &'a str,
    /// The moment of its event.
    at: u64,
    /// Set when the store was closed to a request: the entry stays.
    closed: bool,
}

impl Asks for Direct<'_> {
    fn ask(
        &mut self,
        caller: &Caller,
        op: &str,
        args: Value,
    ) -> io::Result<Result<Value, mem_types::ReplyError>> {
        let request = Request {
            v: PROTOCOL_VERSION,
            id: request_id(Some(self.entry), op),
            session: caller.session.as_deref().map(Into::into),
            step: caller.step,
            call_id: caller.call_id.clone(),
            op: op.to_owned(),
            args,
        };
        let mut tries = 0;
        loop {
            let reply = self.server.request_at(0, &request, Some(self.at));
            let error = match reply.outcome {
                Outcome::Done(result) => return Ok(Ok(result)),
                Outcome::Failed(error) => error,
            };
            if error.code != ErrorCode::Conflict {
                return Ok(Err(error));
            }
            // Closed for a join, or let go of: nothing was done, and the
            // entry is taken up when the store is open again.
            if error.message == EXITING || error.message == JOINING {
                self.closed = true;
                return Err(io::Error::other(error.message));
            }
            // It lost its conflicts with other writers. What comes after
            // this event must not be done before it, so it is asked again
            // here, under the same id, and nothing else is served
            // meanwhile; an entry that still cannot be done is dropped.
            tries += 1;
            if tries >= JOURNAL_TRIES {
                return Err(io::Error::other(error.message));
            }
            std::thread::sleep(JOURNAL_PAUSE);
        }
    }

    fn control(&mut self, name: &str, mut fields: Value) -> io::Result<Value> {
        if !fields.is_object() {
            fields = json!({});
        }
        fields["control"] = json!(name);
        Ok(self.server.control(&fields))
    }
}

/// Runs the store process of a home until it exits.
pub fn run(home: Home) -> Result<Ended, String> {
    match Server::open(home)? {
        None => Ok(Ended::AlreadyRunning),
        Some(server) => server.serve().map(|()| Ended::Served),
    }
}

#[cfg(test)]
mod tests {
    use super::{PoisonError, Server, is_exiting, now_ms};
    use crate::client::{Caller, Client};
    use crate::home::Home;
    use crate::journal::{self, Entry};
    use mem_types::{ErrorCode, Outcome, PROTOCOL_VERSION, Reply, Request, RequestId, SessionId};
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::Duration;

    fn request(id: &str, op: &str, args: Value) -> Request {
        Request {
            v: PROTOCOL_VERSION,
            id: RequestId::from(id.to_owned()),
            session: None,
            step: None,
            call_id: None,
            op: op.to_owned(),
            args,
        }
    }

    /// A store process on a store of its own, for one test.
    fn opened(name: &str) -> (Server, PathBuf) {
        let folder = std::env::temp_dir().join(format!(
            "mem-serve-{name}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        let home = Home::at(folder.clone()).expect("a store's folder");
        let server = Server::open(home)
            .expect("the store opens")
            .expect("no other process holds it");
        (server, folder)
    }

    fn stats(server: &Server) -> Value {
        let reply = server.request_on(1, &request(&format!("s{}", now_ms()), "stats", json!({})));
        match reply.outcome {
            Outcome::Done(stats) => stats,
            Outcome::Failed(error) => panic!("{error:?}"),
        }
    }

    /// The events of one turn of a session, as its hooks would have left
    /// them: a prompt, an action after it, and the stop.
    fn turn_of(folder: &std::path::Path, session: &str, from_ms: u64) -> [Entry; 3] {
        let input = |more: Value| {
            let mut input = json!({ "session_id": session, "cwd": folder.to_string_lossy() });
            for (key, value) in more.as_object().into_iter().flatten() {
                input[key] = value.clone();
            }
            input
        };
        let mut prompt = Entry::new(
            "prompt",
            &input(json!({ "prompt": "deploy the billing service" })),
            json!({}),
        );
        let mut acted = Entry::new(
            "post-tool",
            &input(json!({
                "tool_name": "Edit",
                "tool_input": { "file_path": "notes.txt" },
                "tool_use_id": "toolu_1",
            })),
            Value::Null,
        );
        let mut stop = Entry::new("stop", &input(json!({})), Value::Null);
        prompt.at_ms = from_ms;
        acted.at_ms = from_ms + 2_000;
        stop.at_ms = from_ms + 5_000;
        [prompt, acted, stop]
    }

    #[test]
    fn r22_3_a_store_process_asked_to_leave_serves_until_the_requests_under_way_are_done() {
        // With nothing under way it leaves at once.
        let (idle, idle_folder) = opened("leave-idle");
        assert!(!idle.leave());
        assert!(idle.exiting.load(Ordering::SeqCst));
        drop(idle);
        let _ = std::fs::remove_dir_all(idle_folder);

        let (server, folder) = opened("leave-busy");
        let long = server.under_way();
        // Asked while a request is under way: it says that it serves on.
        assert!(server.leave());
        assert!(!server.exiting.load(Ordering::SeqCst));
        // What comes meanwhile is served, and is waited for by nobody:
        // its end does not make the process leave, and neither does being
        // asked again.
        {
            let _short = server.under_way();
            assert_eq!(stats(&server)["process"]["program"], mem_types::PROGRAM);
        }
        assert!(!server.exiting.load(Ordering::SeqCst));
        assert!(server.leave());
        let other = server.under_way();
        // The request that was under way at the asking is done: it leaves,
        // whatever began after.
        drop(long);
        assert!(server.exiting.load(Ordering::SeqCst));
        assert!(!server.leave());
        drop(other);
        drop(server);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn r22_3_a_client_is_served_by_a_store_process_that_was_asked_to_leave_and_has_not_left() {
        let (server, folder) = opened("leave-pipe");
        let home = Home::at(folder.clone()).expect("the home");
        let server = Arc::new(server);
        let serving = {
            let server = Arc::clone(&server);
            std::thread::spawn(move || Server::serve_shared(server))
        };
        let connected = || {
            (0..2400).find_map(|_| match Client::connect_running(&home) {
                Ok(Some(client)) => Some(client),
                _ => {
                    std::thread::sleep(Duration::from_millis(25));
                    None
                }
            })
        };
        let long = server.under_way();
        let first = connected().expect("the store process listens");
        assert!(first.ask_to_exit().expect("an answer"), "it serves on");
        // A client that comes after the asking is greeted and served.
        let mut next = connected().expect("it still listens");
        let figures = next
            .ask(&Caller::default(), "stats", json!({}))
            .expect("carried")
            .expect("answered");
        assert_eq!(figures["process"]["program"], mem_types::PROGRAM);
        next.bye();
        // The long request ends, and the process leaves by itself.
        drop(long);
        serving
            .join()
            .expect("the loop ended")
            .expect("the store closed");
        assert!(crate::pipe::connect(&folder).is_err());
        // What reaches a store process that has let go of its store is
        // not answered with an error for the caller to see.
        let late = server.request_on(1, &request("late", "stats", json!({})));
        assert!(is_exiting(&late), "{late:?}");
        assert_eq!(server.conflicts_answered.load(Ordering::Relaxed), 0);
        drop(server);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn r22_4_the_journal_is_taken_up_in_order_each_event_once_and_at_its_own_moment() {
        let (server, folder) = opened("journal");
        let at = now_ms() - 3_600_000;
        let [prompt, acted, stop] = turn_of(&folder, "main", at);
        // Written in another order than they happened: their names put
        // them back.
        for entry in [&stop, &prompt, &acted] {
            assert!(journal::write(&folder, entry, 1 << 20).expect("written"));
        }
        // Another session's turn, later, of which the store has nothing.
        for entry in &turn_of(&folder, "other", at + 60_000) {
            assert!(journal::write(&folder, entry, 1 << 20).expect("written"));
        }
        // The hook of the prompt had opened the turn before its deadline
        // passed: the store has that request already, under the id the
        // entry gives it.
        let mut by_hook = request(
            &format!("{}:open-turn", prompt.id),
            "open-turn",
            json!({ "input_text": "deploy the billing service" }),
        );
        by_hook.session = Some(SessionId::from("main"));
        let opened_turn = server.request_at(1, &by_hook, Some(at));
        assert!(
            matches!(opened_turn.outcome, Outcome::Done(_)),
            "{opened_turn:?}"
        );

        server.take_up_journal();
        assert!(!journal::any(&folder));
        let figures = stats(&server);
        // One turn for each session, opened once and closed: the
        // open-turn of the first entry was the one the store already had.
        assert_eq!(figures["turns_closed"], 2, "{figures}");
        assert_eq!(
            figures["process"]["journal"],
            json!({ "waiting": 0, "taken_up": 6, "dropped": 0 }),
            "{figures}"
        );
        // Each was done at the moment it happened, not when it was taken
        // up: the store has the session's turn as opened then.
        let heard = |session: &str| {
            server
                .with_engine(|engine| {
                    let txn = engine.store.begin_read()?;
                    let row = txn.session(&SessionId::from(session))?;
                    let _ = txn.roll_back();
                    Ok(row.map(|row| row.last_request.0))
                })
                .expect("the session is read")
        };
        assert_eq!(heard("main"), Some(at));
        assert_eq!(heard("other"), Some(at + 60_000));
        // Taking up an empty journal does nothing.
        server.take_up_journal();
        assert_eq!(stats(&server)["process"]["journal"]["taken_up"], 6);
        drop(server);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn r22_1_4_a_request_asked_twice_at_once_is_done_once() {
        // The record of a request is written after its work. Two under
        // one id at the same moment must not both find none: the hook of
        // an event may still be asking when the store process takes the
        // same event up from the journal (section 22.4).
        let (server, folder) = opened("same-id");
        let server = Arc::new(server);
        let open = |id: &str| {
            let mut asked = request(
                id,
                "open-turn",
                json!({ "input_text": "deploy the service" }),
            );
            asked.session = Some(SessionId::from("main"));
            asked
        };
        let together = Arc::new(std::sync::Barrier::new(6));
        let asking: Vec<_> = (0..6)
            .map(|_| {
                let (server, together, asked) = (
                    Arc::clone(&server),
                    Arc::clone(&together),
                    open("j1-2-3-4:open-turn"),
                );
                std::thread::spawn(move || {
                    together.wait();
                    server.request_on(1, &asked)
                })
            })
            .collect();
        let replies: Vec<Reply> = asking
            .into_iter()
            .map(|one| one.join().expect("answered"))
            .collect();
        // Every one was given the one answer, and one turn was opened:
        // the next to be opened is the second.
        let turn_of = |reply: &Reply| match &reply.outcome {
            Outcome::Done(result) => result["turn"].as_u64().expect("a turn"),
            Outcome::Failed(error) => panic!("{error:?}"),
        };
        assert!(
            replies.iter().all(|reply| turn_of(reply) == 1),
            "{replies:?}"
        );
        assert_eq!(turn_of(&server.request_on(1, &open("another"))), 2);
        // An id is held no longer than its answer takes.
        assert!(super::lock(&server.answering).is_empty());

        // Step by step: while a request is being answered, one under the
        // same id waits, however long the first takes, and is then given
        // the first one's answer.
        let first = open("j5-6-7-8:open-turn");
        let held = server.answering(&first.id).expect("an id is held");
        let (answered, answer) = mpsc::channel();
        let second = {
            let (server, asked) = (Arc::clone(&server), first.clone());
            std::thread::spawn(move || {
                let _ = answered.send(server.request_on(1, &asked));
            })
        };
        assert!(answer.recv_timeout(Duration::from_millis(400)).is_err());
        let done = server.answer_on(1, &first, None);
        assert_eq!(turn_of(&done), 3);
        assert!(answer.recv_timeout(Duration::from_millis(200)).is_err());
        drop(held);
        let given = answer
            .recv_timeout(Duration::from_secs(30))
            .expect("answered once the first was");
        assert_eq!(turn_of(&given), 3);
        second.join().expect("ended");
        assert_eq!(turn_of(&server.request_on(1, &open("one more"))), 4);
        drop(server);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn r22_4_an_entry_its_hook_took_away_is_neither_taken_up_nor_dropped() {
        let (server, folder) = opened("journal-gone");
        // A waiting file that is gone by the time it is read: its hook
        // came to the end of its work after all.
        let entry = Entry::new(
            "stop",
            &json!({ "session_id": "main", "cwd": folder.to_string_lossy() }),
            Value::Null,
        );
        let gone = journal::folder_of(&folder).join(entry.file_name());
        assert_eq!(journal::find(&gone), journal::Found::Gone);
        assert!(journal::write(&folder, &entry, 1 << 20).expect("written"));
        assert_eq!(journal::find(&gone), journal::Found::Entry(entry.clone()));
        journal::remove_entry(&folder, &entry);
        assert!(!server.take_up_journal());
        assert_eq!(
            stats(&server)["process"]["journal"],
            json!({ "waiting": 0, "taken_up": 0, "dropped": 0 })
        );
        drop(server);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn r22_4_an_event_is_measured_from_the_transcript_as_it_was_when_it_happened() {
        use mem_attention::fixture::{ReplyHead, TranscriptText};
        let (server, folder) = opened("journal-limit");
        let transcript = folder.join("session.jsonl");
        let mut text = TranscriptText::new();
        std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
        let input = |more: Value| {
            let mut input = json!({
                "session_id": "main",
                "cwd": folder.to_string_lossy(),
                "transcript_path": transcript.to_string_lossy(),
            });
            for (key, value) in more.as_object().into_iter().flatten() {
                input[key] = value.clone();
            }
            input
        };
        // The prompt, with the transcript still empty.
        let mut prompt = Entry::new(
            "prompt",
            &input(json!({ "prompt": "deploy the billing service" })),
            json!({}),
        );
        prompt.at_ms = now_ms() - 10_000;
        assert_eq!(prompt.transcript_len, Some(0));
        // The model thinks, answers and stops.
        let first = ReplyHead::new("msg_1", 600, 700);
        text.input("deploy the billing service")
            .thinking(&first, "Weighing the migration check.")
            .text(&first, "Deployed.");
        std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
        let mut stop = Entry::new("stop", &input(json!({})), Value::Null);
        stop.at_ms = prompt.at_ms + 4_000;
        assert_eq!(stop.transcript_len, Some(text.len() as u64));
        // The session went on before anything was taken up: a second
        // turn with far more thinking is in the transcript by then.
        let second = ReplyHead::new("msg_2", 5_000, 5_100);
        text.input("and now something else")
            .thinking(&second, "A long thought about another thing.")
            .text(&second, "Done too.");
        std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
        for entry in [&prompt, &stop] {
            assert!(journal::write(&folder, entry, 1 << 20).expect("written"));
        }

        server.take_up_journal();
        assert_eq!(
            stats(&server)["process"]["journal"],
            json!({ "waiting": 0, "taken_up": 2, "dropped": 0 })
        );
        // The turn that was closed is the first one, with the thinking of
        // its own reply and nothing of what came after the stop.
        let turn = server
            .with_engine(|engine| {
                let txn = engine.store.begin_read()?;
                let turn = txn.turn(mem_types::TurnNo(1))?;
                let _ = txn.roll_back();
                Ok(turn)
            })
            .expect("the turn is read")
            .expect("the turn is there");
        assert!(!turn.open, "{turn:?}");
        assert_eq!(turn.first_reply, Some(1), "{turn:?}");
        assert_eq!(turn.total_thinking, 600, "{turn:?}");
        drop(server);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn r22_4_an_entry_waits_while_the_store_is_closed_and_one_that_is_no_entry_is_dropped() {
        let (server, folder) = opened("journal-closed");
        let [prompt, _, _] = turn_of(&folder, "main", now_ms());
        assert!(journal::write(&folder, &prompt, 1 << 20).expect("written"));
        // Closed for a join: nothing is asked of the store, and the entry
        // stays where it is.
        server.joining.store(9, Ordering::SeqCst);
        server.take_up_journal();
        assert_eq!(journal::waiting(&folder).len(), 1);
        server.joining.store(0, Ordering::SeqCst);
        server.take_up_journal();
        assert!(!journal::any(&folder));
        assert_eq!(stats(&server)["process"]["journal"]["taken_up"], 1);

        // A file that holds no entry, an entry of an event this program
        // does not have, and one kept past its time are dropped and
        // counted; none of them holds up the one that follows.
        let journal_folder = journal::folder_of(&folder);
        std::fs::write(journal_folder.join("0000000000001-junk.json"), b"{").expect("written");
        let mut unknown = Entry::new(
            "no-such-event",
            &json!({ "session_id": "main" }),
            Value::Null,
        );
        unknown.at_ms = 2;
        let [mut old, _, _] = turn_of(&folder, "old", 0);
        old.at_ms = now_ms() - journal::KEPT_FOR_MS - 60_000;
        let [fresh, _, _] = turn_of(&folder, "fresh", now_ms());
        for entry in [&unknown, &old, &fresh] {
            assert!(journal::write(&folder, entry, 1 << 20).expect("written"));
        }
        server.take_up_journal();
        assert!(!journal::any(&folder));
        assert_eq!(
            stats(&server)["process"]["journal"],
            json!({ "waiting": 0, "taken_up": 2, "dropped": 3 })
        );
        drop(server);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn r31_2_the_export_of_a_join_waits_for_the_requests_under_way_and_closes_the_store() {
        let folder = std::env::temp_dir().join(format!(
            "mem-serve-barrier-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        let home = Home::at(folder.clone()).expect("a store's folder");
        let server = Server::open(home)
            .expect("the store opens")
            .expect("no other process holds it");
        let (done, is_done) = mpsc::channel::<Reply>();
        std::thread::scope(|scope| {
            // A request under way holds the store for reading.
            let under_way = server.store.read().unwrap_or_else(PoisonError::into_inner);
            scope.spawn(|| {
                let export = request("x1", "export", json!({ "own": true }));
                let _ = done.send(server.request_on(7, &export));
            });
            // The store is closed from the moment the export was asked
            // for, and the export does not begin while that request is
            // under way.
            let closed = (0..2400).any(|_| {
                let closed = server.joining.load(Ordering::SeqCst) == 7;
                if !closed {
                    std::thread::sleep(Duration::from_millis(25));
                }
                closed
            });
            assert!(closed, "the store closes when the export is asked for");
            assert!(is_done.recv_timeout(Duration::from_millis(300)).is_err());
            drop(under_way);
            let reply = is_done
                .recv_timeout(Duration::from_secs(60))
                .expect("the export, once the request under way had ended");
            assert!(matches!(reply.outcome, Outcome::Done(_)), "{reply:?}");
        });
        let refused = server.request_on(8, &request("x2", "stats", json!({})));
        assert!(
            matches!(&refused.outcome, Outcome::Failed(error) if error.code == ErrorCode::Conflict),
            "{refused:?}"
        );
        // One join at a time: another connection can neither begin a join
        // of its own nor end this one.
        let second = server.request_on(8, &request("x3", "export", json!({ "own": true })));
        assert!(
            matches!(&second.outcome, Outcome::Failed(error) if error.code == ErrorCode::Conflict),
            "{second:?}"
        );
        let not_theirs = server.request_on(8, &request("x4", "join-end", json!({})));
        assert!(
            matches!(&not_theirs.outcome, Outcome::Done(said) if said["open"] == false),
            "{not_theirs:?}"
        );
        assert_eq!(server.joining.load(Ordering::SeqCst), 7);
        // The end of the join, said by the connection that began it,
        // opens the store for everyone.
        let ended = server.request_on(7, &request("x5", "join-end", json!({})));
        assert!(
            matches!(&ended.outcome, Outcome::Done(said) if said["open"] == true),
            "{ended:?}"
        );
        let open = server.request_on(8, &request("x6", "stats", json!({})));
        assert!(matches!(open.outcome, Outcome::Done(_)), "{open:?}");
        // Each answer that told someone to ask again was counted, and the
        // count is among the figures of the process.
        let Outcome::Done(stats) = &open.outcome else {
            unreachable!("the statistics were given");
        };
        assert_eq!(stats["process"]["conflicts_answered"], 2, "{stats}");
        drop(server);
        let _ = std::fs::remove_dir_all(folder);
    }
}
