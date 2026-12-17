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

use crate::files::{self, canonical_text};
use crate::home::Home;
use crate::pipe;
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
use std::sync::{Arc, Mutex, PoisonError, RwLock};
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
    clients: AtomicU64,
    quiet_since: Mutex<Instant>,
    exiting: AtomicBool,
    /// Set once the loop that waits for clients has ended.
    stopped: AtomicBool,
    backed_up_at: AtomicU64,
    points: Mutex<VecDeque<u64>>,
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
            clients: AtomicU64::new(0),
            quiet_since: Mutex::new(Instant::now()),
            exiting: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            backed_up_at: AtomicU64::new(wide.rounds_closed),
            points: Mutex::new(VecDeque::new()),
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

    /// Asks the process to exit once its requests in flight are done, and
    /// wakes the loop that waits for clients.
    fn begin_exit(&self) {
        if !self.exiting.swap(true, Ordering::SeqCst) {
            let _ = pipe::connect(&self.home.folder);
        }
    }

    /// Serves until asked to exit or until there has been no client for
    /// `SERVE_IDLE`, then closes the store.
    pub fn serve(self) -> Result<(), String> {
        let listener = pipe::listen(&self.home.folder)
            .map_err(|error| format!("{}: {error}", pipe::name_of(&self.home.folder)))?;
        let server = Arc::new(self);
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
                        json!({ "hello": PROTOCOL_VERSION })
                    }
                    Ok(value) if value.get("bye").is_some() => {
                        said_bye = true;
                        break;
                    }
                    Ok(value) if value.get("control").is_some() => self.control(&value),
                    Ok(value) => match serde_json::from_value::<Request>(value) {
                        Ok(request) => json!(self.request(&request)),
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
                self.begin_exit();
                json!({ "ok": true })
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
            return Err(refused(ErrorCode::Conflict, "the store process is exiting"));
        };
        work(&Engine {
            store,
            env: self.env(),
        })
    }

    /// Answers one request.
    pub fn request(&self, request: &Request) -> Reply {
        let id = request.id.clone();
        if request.v != PROTOCOL_VERSION {
            return Reply::failed(
                id,
                ErrorCode::BadArgument,
                format!(
                    "the request is of protocol version {}, and this store process speaks {PROTOCOL_VERSION}",
                    request.v
                ),
            );
        }
        let guard = self.store.read().unwrap_or_else(PoisonError::into_inner);
        let Some(store) = guard.as_ref() else {
            return Reply::failed(id, ErrorCode::Conflict, "the store process is exiting");
        };
        let engine = Engine {
            store,
            env: self.env(),
        };
        let folder = self.working_folder(&engine, request);
        let folder = folder.as_deref();
        let own = match request.op.as_str() {
            "index" => Some(self.index(&engine, request, folder)),
            "recompute" => Some(self.recompute(store)),
            "health" => Some(self.health(store)),
            "backup" => Some(self.backup(store, request, folder)),
            "export" => Some(self.export(store, request, folder)),
            "import" => Some(self.import(store, request, folder)),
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
        let mut reply = ops::handle_with(&engine, request, WallMs(now_ms()), &changed)
            .unwrap_or_else(|| {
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
            "late_hooks": self.late_hooks.load(Ordering::Relaxed),
            "slowest_recent_point_us": lock(&self.points).iter().max().copied(),
            "clients": self.clients.load(Ordering::SeqCst),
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
        let (wide, calibration, owed) = {
            let txn = store.begin_read()?;
            (
                rows::store_wide(txn.as_ref(), env.config)?,
                txn.calibration()?,
                recompute::recompute_owed(txn.as_ref(), &env)?,
            )
        };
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
        let path = self.allowed_new_path(request, folder)?;
        let batch = usize::try_from(self.home.config.store_batch)
            .unwrap_or(200)
            .max(1);
        let rows = files::export(store, &path, batch)?;
        Ok(json!({ "path": path, "rows": rows }))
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

/// Runs the store process of a home until it exits.
pub fn run(home: Home) -> Result<Ended, String> {
    match Server::open(home)? {
        None => Ok(Ended::AlreadyRunning),
        Some(server) => server.serve().map(|()| Ended::Served),
    }
}
