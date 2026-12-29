// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! A client of the store process (SPEC.md section 22.3): the command line,
//! the hook commands and each session's tool server are all one of these.
//!
//! A client that finds no store process starts one and waits for it. One
//! that finds a store process of an older program asks it to leave and
//! starts its own, so a program put in place of an older one serves from
//! then on. One request is one line and one reply is one line. A request
//! whose connection broke is sent again under the same id, and the store
//! answers it once (section 22.1, rule 4).

use crate::home::{HOME_ENV, Home};
use crate::pipe;
use interprocess::local_socket::Stream;
use interprocess::local_socket::traits::Stream as _;
use mem_types::{PROGRAM, PROTOCOL_VERSION, Reply, ReplyError, Request, RequestId};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Who makes a request: the session, the number of the reply that made the
/// call, and the harness's call id (section 30.1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caller {
    /// The session.
    pub session: Option<String>,
    /// The number of the reply that made the call.
    pub step: Option<u64>,
    /// The harness's call id.
    pub call_id: Option<String>,
}

impl Caller {
    /// A caller with a session and nothing else.
    pub fn session(session: Option<String>) -> Self {
        Caller {
            session,
            ..Caller::default()
        }
    }
}

/// What takes requests for the store: a connection to the store process,
/// or the store process itself when it takes up an event of its journal
/// (section 22.4).
pub trait Asks {
    /// The result of a request, or its refusal with its code.
    fn ask(
        &mut self,
        caller: &Caller,
        op: &str,
        args: Value,
    ) -> io::Result<Result<Value, ReplyError>>;

    /// A control line: something only the store process knows, asked for
    /// by name, with its fields.
    fn control(&mut self, name: &str, fields: Value) -> io::Result<Value>;
}

/// The operations of a hook that change the store and must be done once,
/// whoever makes them: the hook itself, or the store process taking up
/// the hook's entry in the journal (section 22.4). A hook makes each at
/// most once.
const ONCE_OPS: [&str; 4] = ["open-turn", "acted", "close-turn", "end-session"];

/// The id of a request. One of the operations a journal entry may repeat
/// carries the entry's name and its own, so that the store, which answers
/// an id once (section 22.1, rule 4), does the operation once. Any other
/// has an id no other request of this machine has.
pub(crate) fn request_id(once: Option<&str>, op: &str) -> RequestId {
    match once {
        Some(entry) if ONCE_OPS.contains(&op) => RequestId::from(format!("{entry}:{op}")),
        _ => new_id(),
    }
}

/// A connection to the store process.
pub struct Client {
    folder: PathBuf,
    wait: Duration,
    budget: Option<Duration>,
    conn: BufReader<Stream>,
    /// The journal entry this client's requests belong to, if any.
    once: Option<String>,
    /// Whether the connection was made anew since this was last asked.
    reconnected: bool,
}

/// How a greeting ended.
enum Greeted {
    /// The store process serves this client.
    Served(Client),
    /// A store process of another protocol version answered, and was
    /// asked to exit.
    OtherProtocol,
    /// A store process of an older program answered, and was asked to
    /// exit.
    OlderProgram,
}

/// How many times one connecting client asks a store process of an older
/// program to leave. A session of the older program that is still running
/// starts its own store process when it finds none, and may be the first
/// to; after this many tries the client is served by the older one, which
/// speaks its protocol, and the next client tries again.
const TAKE_OVERS: u32 = 3;

/// How long a client that asked a store process to exit waits for its pipe
/// to be gone before it greets again. The wait only spares a start that
/// would find the store still held. It is short because whatever answers
/// on the pipe after it may be another store process, started meanwhile by
/// someone else, and only a greeting tells which.
const LEAVE_WAIT: Duration = Duration::from_secs(2);

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A request id no other request of this machine has: the process, the
/// moment and a count.
fn new_id() -> RequestId {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    RequestId::from(format!("{}-{nanos}-{count}", std::process::id()))
}

fn other(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// Starts a store process for a folder and leaves it running, detached
/// from this process and from its console.
pub fn start_store_process(folder: &std::path::Path) -> io::Result<()> {
    // The store process must not hold this process's input or output:
    // whoever reads them would wait for it.
    mem_sys::keep_standard_handles();
    let program = std::env::current_exe()?;
    let command = |flags: u32| {
        let mut command = std::process::Command::new(&program);
        command
            .arg("serve")
            .env(HOME_ENV, folder)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(flags);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let _ = flags;
            command.process_group(0);
        }
        command
    };
    // No console window, and its own process group, so that closing the
    // client's console does not end it. Outside the client's job where
    // the job allows that, so that it outlives a harness that ends
    // everything a hook started; where the job does not allow it, inside.
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let base = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
    if cfg!(windows) && command(base | CREATE_BREAKAWAY_FROM_JOB).spawn().is_ok() {
        return Ok(());
    }
    command(base).spawn().map(|_| ())
}

fn write_line(conn: &mut BufReader<Stream>, value: &Value) -> io::Result<()> {
    let mut line = value.to_string();
    line.push('\n');
    let stream = conn.get_mut();
    stream.write_all(line.as_bytes())?;
    stream.flush()
}

fn read_line(conn: &mut BufReader<Stream>) -> io::Result<Value> {
    let mut line = String::new();
    if conn.read_line(&mut line)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the store process closed the connection",
        ));
    }
    serde_json::from_str(&line).map_err(|error| other(format!("a reply does not parse: {error}")))
}

impl Client {
    /// Connects to the store process of a home, starting one if none is
    /// listening and waiting up to `wait` for it. `budget` is what a hook
    /// has left of its deadline: the store process counts a hook that
    /// passes it.
    pub fn connect(home: &Home, wait: Duration, budget: Option<Duration>) -> io::Result<Client> {
        Client::connect_with(home, wait, budget, &start_store_process)
    }

    /// [`Client::connect`], telling the caller each time no store process
    /// took the greeting, just before one is started: the moment a hook
    /// writes its event into the journal (section 22.4).
    pub fn connect_noting(
        home: &Home,
        wait: Duration,
        budget: Option<Duration>,
        none_answered: &dyn Fn(),
    ) -> io::Result<Client> {
        Client::connect_with(home, wait, budget, &|folder| {
            none_answered();
            start_store_process(folder)
        })
    }

    /// Has the requests this client makes for a journal entry carry the
    /// entry's name (section 22.4).
    pub fn answer_once_as(&mut self, entry: &str) {
        self.once = Some(entry.to_owned());
    }

    /// [`Client::connect`], with what starts a store process for a folder
    /// given by the caller.
    fn connect_with(
        home: &Home,
        wait: Duration,
        budget: Option<Duration>,
        start: &dyn Fn(&std::path::Path) -> io::Result<()>,
    ) -> io::Result<Client> {
        let until = Instant::now() + wait;
        // A store process that is exiting closes its pipe before it lets go
        // of the store. One started in that gap finds the store held and
        // exits, so while nothing answers one is started again now and then;
        // a start that finds the store held costs little. Each wait before
        // the next start is twice the last: a store process that is slow
        // to come up on a loaded machine is given the time, not company.
        const START_AGAIN: Duration = Duration::from_millis(400);
        const START_AGAIN_MOST: Duration = Duration::from_millis(6_400);
        let mut again = START_AGAIN;
        let mut started: Option<Instant> = None;
        let mut taken_over = 0;
        loop {
            match Client::greet(home, wait, budget, taken_over < TAKE_OVERS) {
                Ok(Greeted::Served(client)) => return Ok(client),
                // Another version or an older program answered and was
                // asked to exit: this client's own is started at once.
                Ok(left) => {
                    if matches!(left, Greeted::OlderProgram) {
                        taken_over += 1;
                    }
                    started = None;
                    again = START_AGAIN;
                }
                Err(_) if Instant::now() < until => {}
                Err(error) => {
                    return Err(io::Error::new(
                        error.kind(),
                        format!("no store process answered in time ({error})"),
                    ));
                }
            }
            if started.is_none_or(|at| at.elapsed() >= again) {
                if started.is_some() {
                    again = (again * 2).min(START_AGAIN_MOST);
                }
                std::fs::create_dir_all(&home.folder)?;
                start(&home.folder)?;
                started = Some(Instant::now());
            }
            if Instant::now() >= until {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "no store process answered in time",
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Connects only to a store process that is already running. Gives
    /// `None` when the one that answered was of another version or of an
    /// older program: it has then been asked to exit.
    pub fn connect_running(home: &Home) -> io::Result<Option<Client>> {
        let wait = Duration::from_millis(u64::from(u32::MAX));
        Ok(match Client::greet(home, wait, None, true)? {
            Greeted::Served(client) => Some(client),
            Greeted::OtherProtocol | Greeted::OlderProgram => None,
        })
    }

    /// Connects, and checks the protocol version and the program of the
    /// store process that answers. One of another protocol version is
    /// asked to exit once its requests in flight are done; so is one of an
    /// older program, where `take_over` says to.
    fn greet(
        home: &Home,
        wait: Duration,
        budget: Option<Duration>,
        take_over: bool,
    ) -> io::Result<Greeted> {
        let stream = pipe::connect(&home.folder)?;
        // Not every system can put a limit on a pipe; a hook is also held
        // to its deadline by the process itself.
        let least = Duration::from_millis(50);
        let patience = budget.unwrap_or(wait).max(least);
        let _ = stream.set_recv_timeout(Some(patience));
        let _ = stream.set_send_timeout(Some(patience));
        let mut conn = BufReader::new(stream);
        let mut hello = json!({ "hello": PROTOCOL_VERSION });
        if let Some(budget) = budget {
            hello["budget_ms"] = json!(u64::try_from(budget.as_millis()).unwrap_or(u64::MAX));
        }
        write_line(&mut conn, &hello)?;
        let answer = read_line(&mut conn)?;
        let other_protocol = answer["hello"].as_u64() != Some(u64::from(PROTOCOL_VERSION));
        if other_protocol || (take_over && mem_types::older_program(answer.get("program"), PROGRAM))
        {
            write_line(&mut conn, &json!({ "control": "exit" }))?;
            let said = read_line(&mut conn).unwrap_or(Value::Null);
            // One that has a request under way goes on serving until that
            // is done, and says so. It speaks this client's protocol, so
            // it serves this client too; whoever connects once it has
            // left starts the newer one.
            if !other_protocol && said["serving"] == true {
                let _ = conn
                    .get_ref()
                    .set_recv_timeout(budget.map(|budget| budget.max(least)));
                return Ok(Greeted::Served(Client {
                    folder: home.folder.clone(),
                    wait,
                    budget,
                    conn,
                    once: None,
                    reconnected: false,
                }));
            }
            // Wait a moment for it to go, so that this client's own is
            // not started while the store is still held. Not for long: a
            // pipe that answers may by now be another store process's,
            // and the next greeting finds out. One that is on its way out
            // answers no greeting.
            let gone = Instant::now() + wait.min(LEAVE_WAIT);
            while Instant::now() < gone && pipe::connect(&home.folder).is_ok() {
                std::thread::sleep(Duration::from_millis(20));
            }
            return Ok(if other_protocol {
                Greeted::OtherProtocol
            } else {
                Greeted::OlderProgram
            });
        }
        // A command may take as long as it takes; a hook may not.
        let _ = conn
            .get_ref()
            .set_recv_timeout(budget.map(|budget| budget.max(least)));
        Ok(Greeted::Served(Client {
            folder: home.folder.clone(),
            wait,
            budget,
            conn,
            once: None,
            reconnected: false,
        }))
    }

    /// Sends a request and gives its reply. While no store process takes
    /// it the request waits with this client: a connection that breaks is
    /// made again and the request sent again under the same id, for as
    /// long as the client would wait for a store process to start. So a
    /// store process that leaves, or is replaced, costs a call nothing
    /// but the wait.
    pub fn send(&mut self, caller: &Caller, op: &str, args: Value) -> io::Result<Reply> {
        let request = Request {
            v: PROTOCOL_VERSION,
            id: request_id(self.once.as_deref(), op),
            session: caller.session.as_deref().map(Into::into),
            step: caller.step,
            call_id: caller.call_id.clone(),
            op: op.to_owned(),
            args,
        };
        let line = serde_json::to_value(&request)
            .map_err(|error| other(format!("the request does not print: {error}")))?;
        self.resending(|client| client.exchange(&line))
    }

    /// Does an exchange with the store process, and does it again on a
    /// connection made anew for as long as the connection breaks under
    /// it: the wait is counted from the first break, so a request that
    /// was long under way when its store process went is still sent
    /// again. An answer that does not come within a hook's time is not
    /// waited for twice.
    fn resending<T>(
        &mut self,
        mut exchange: impl FnMut(&mut Client) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut until = None;
        let mut pause = Duration::from_millis(20);
        loop {
            match exchange(self) {
                Ok(answer) => return Ok(answer),
                Err(late) if late.kind() == io::ErrorKind::TimedOut => return Err(late),
                Err(broken) => {
                    let until = *until.get_or_insert_with(|| Instant::now() + self.wait);
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(broken);
                    }
                    // A store process that takes greetings and drops
                    // requests is not asked in a tight loop.
                    std::thread::sleep(pause.min(left));
                    pause = (pause * 2).min(Duration::from_millis(500));
                    let home = Home::at(self.folder.clone()).map_err(other)?;
                    let mut again = Client::connect(&home, left, self.budget)?;
                    again.wait = self.wait;
                    again.once = self.once.take();
                    again.reconnected = true;
                    *self = again;
                }
            }
        }
    }

    fn exchange(&mut self, line: &Value) -> io::Result<Reply> {
        write_line(&mut self.conn, line)?;
        let answer = read_line(&mut self.conn)?;
        serde_json::from_value(answer)
            .map_err(|error| other(format!("a reply does not parse: {error}")))
    }

    /// A control line: something only the store process knows, asked for by
    /// name, with its fields. Like a request, it is sent again while no
    /// store process takes it; what a control line asks is safe to ask
    /// twice.
    pub fn control(&mut self, name: &str, mut fields: Value) -> io::Result<Value> {
        if !fields.is_object() {
            fields = json!({});
        }
        fields["control"] = json!(name);
        self.resending(|client| {
            write_line(&mut client.conn, &fields)?;
            read_line(&mut client.conn)
        })
    }

    /// Whether this client has had to connect anew since this was last
    /// asked: what a store process held in memory for it, such as a call
    /// a hook announced, may have gone with the process it was told to.
    pub fn take_reconnected(&mut self) -> bool {
        std::mem::take(&mut self.reconnected)
    }

    /// The result of a request, or its refusal with its code.
    pub fn ask(
        &mut self,
        caller: &Caller,
        op: &str,
        args: Value,
    ) -> io::Result<Result<Value, ReplyError>> {
        let reply = self.send(caller, op, args)?;
        Ok(match reply.outcome {
            mem_types::Outcome::Done(result) => Ok(result),
            mem_types::Outcome::Failed(error) => Err(error),
        })
    }

    /// Asks the store process to exit once its requests in flight are
    /// done. Gives whether it has one under way and serves until then.
    pub fn ask_to_exit(mut self) -> io::Result<bool> {
        write_line(&mut self.conn, &json!({ "control": "exit" }))?;
        let said = read_line(&mut self.conn).unwrap_or(Value::Null);
        Ok(said["serving"] == true)
    }

    /// Says that this client is done, so that a hook that ends in time is
    /// not counted as one that passed its deadline.
    pub fn bye(mut self) {
        let _ = write_line(&mut self.conn, &json!({ "bye": true }));
    }
}

impl Asks for Client {
    fn ask(
        &mut self,
        caller: &Caller,
        op: &str,
        args: Value,
    ) -> io::Result<Result<Value, ReplyError>> {
        Client::ask(self, caller, op, args)
    }

    fn control(&mut self, name: &str, fields: Value) -> io::Result<Value> {
        Client::control(self, name, fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use interprocess::local_socket::traits::Listener as _;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    /// A folder of its own for one test, removed when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos());
            let folder = std::env::temp_dir()
                .join(format!("mem-client-{name}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&folder).expect("a folder for the test");
            Folder(folder)
        }

        fn home(&self) -> Home {
            Home::at(self.0.clone()).expect("the home")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// What a stand-in for a store process says of itself.
    #[derive(Clone, Copy, Default)]
    struct Says {
        /// Its name in the replies it gives.
        name: &'static str,
        /// The protocol version it answers a greeting with; the client's
        /// own where `None`.
        hello: Option<u64>,
        /// The program it names in that answer, if it names one.
        program: Option<&'static str>,
        /// Whether it is back each time it is told to be after it left, as
        /// the store process of an older program is when a session of that
        /// program finds none and starts its own.
        comes_back: bool,
        /// Whether it has a request under way when it is asked to leave:
        /// it then says that it serves on, and does.
        stays: bool,
        /// How many requests it takes and does not answer: it ends the
        /// connection instead, as a store process does that is on its way
        /// out.
        drops: u64,
        /// How long it keeps a request it then drops, in milliseconds.
        drops_after_ms: u64,
    }

    /// A stand-in for a store process on the pipe of a folder: it answers
    /// greetings, leaves when asked to, and answers every request with its
    /// name.
    struct Fake {
        folder: PathBuf,
        asked_to_exit: Arc<AtomicU64>,
        served: Arc<AtomicU64>,
        /// The ids of the requests it took, answered or not, in order.
        taken: Arc<Mutex<Vec<String>>>,
        stop: Arc<AtomicBool>,
        back: std::sync::mpsc::Sender<()>,
        is_listening: std::sync::mpsc::Receiver<()>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Fake {
        fn start(folder: &Path, says: Says) -> Fake {
            let asked_to_exit = Arc::new(AtomicU64::new(0));
            let served = Arc::new(AtomicU64::new(0));
            let taken = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let (listening, is_listening) = std::sync::mpsc::channel();
            let (back, told_back) = std::sync::mpsc::channel::<()>();
            let thread = {
                let folder = folder.to_path_buf();
                let (asked_to_exit, served, taken, stop) = (
                    Arc::clone(&asked_to_exit),
                    Arc::clone(&served),
                    Arc::clone(&taken),
                    Arc::clone(&stop),
                );
                std::thread::spawn(move || {
                    let mut to_drop = says.drops;
                    loop {
                        let listener = pipe::listen(&folder).expect("the stand-in listens");
                        let _ = listening.send(());
                        let mut leaves = false;
                        while !leaves && !stop.load(Ordering::SeqCst) {
                            let Ok(stream) = listener.accept() else {
                                break;
                            };
                            let mut conn = BufReader::new(stream);
                            while let Ok(line) = read_line(&mut conn) {
                                let answer = if line.get("hello").is_some() {
                                    let mut answer = json!({ "hello": says.hello.map_or(line["hello"].clone(), Value::from) });
                                    if let Some(program) = says.program {
                                        answer["program"] = json!(program);
                                    }
                                    answer
                                } else if line["control"] == "exit" {
                                    asked_to_exit.fetch_add(1, Ordering::SeqCst);
                                    if says.stays {
                                        json!({ "ok": true, "serving": true })
                                    } else {
                                        leaves = true;
                                        json!({ "ok": true })
                                    }
                                } else {
                                    let id = line["id"].as_str().unwrap_or_default();
                                    taken.lock().expect("the list").push(id.to_owned());
                                    if to_drop > 0 {
                                        to_drop -= 1;
                                        std::thread::sleep(Duration::from_millis(
                                            says.drops_after_ms,
                                        ));
                                        break;
                                    }
                                    served.fetch_add(1, Ordering::SeqCst);
                                    json!(Reply::done(
                                        RequestId::from(id.to_owned()),
                                        json!({ "by": says.name })
                                    ))
                                };
                                if write_line(&mut conn, &answer).is_err() || leaves {
                                    break;
                                }
                            }
                        }
                        drop(listener);
                        // Back when someone starts it again, and not
                        // before.
                        loop {
                            if !says.comes_back || stop.load(Ordering::SeqCst) {
                                return;
                            }
                            if told_back.recv_timeout(Duration::from_millis(20)).is_ok() {
                                break;
                            }
                        }
                    }
                })
            };
            is_listening
                .recv_timeout(Duration::from_secs(30))
                .expect("the stand-in is listening");
            Fake {
                folder: folder.to_path_buf(),
                asked_to_exit,
                served,
                taken,
                stop,
                back,
                is_listening,
                thread: Some(thread),
            }
        }

        fn taken(&self) -> Vec<String> {
            self.taken.lock().expect("the list").clone()
        }

        /// Starts it again after it left, and waits until it listens.
        fn come_back(&self) {
            self.back.send(()).expect("the stand-in is there");
            self.is_listening
                .recv_timeout(Duration::from_secs(30))
                .expect("the stand-in is listening again");
        }

        fn asked_to_exit(&self) -> u64 {
            self.asked_to_exit.load(Ordering::SeqCst)
        }

        fn served(&self) -> u64 {
            self.served.load(Ordering::SeqCst)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            // Wakes it where it waits for a client, until it has ended.
            let Some(thread) = self.thread.take() else {
                return;
            };
            while !thread.is_finished() {
                let _ = pipe::connect(&self.folder);
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = thread.join();
        }
    }

    const WAIT: Duration = Duration::from_secs(60);

    /// The name of whoever answers a request of this client.
    fn answered_by(client: &mut Client) -> String {
        let result = client
            .ask(&Caller::default(), "stats", json!({}))
            .expect("the request is carried")
            .expect("the request is answered");
        result["by"].as_str().expect("a name").to_owned()
    }

    #[test]
    fn r22_3_a_store_process_of_an_older_program_is_asked_to_leave_and_the_clients_own_serves() {
        // One that names no program, and one that names an older one.
        for (case, program) in [("unnamed", None), ("named", Some("0.0.1"))] {
            let folder = Folder::new(&format!("older-{case}"));
            let older = Fake::start(
                &folder.0,
                Says {
                    name: "older",
                    hello: None,
                    program,
                    comes_back: false,
                    ..Says::default()
                },
            );
            let own: Mutex<Vec<Fake>> = Mutex::new(Vec::new());
            let start = |at: &Path| {
                let mut own = own.lock().expect("the list");
                // Started once the older one has gone, and only once.
                assert!(
                    pipe::connect(at).is_err(),
                    "{case}: the older one is still there"
                );
                assert!(own.is_empty(), "{case}: started twice");
                own.push(Fake::start(
                    at,
                    Says {
                        name: "own",
                        hello: None,
                        program: Some(PROGRAM),
                        comes_back: false,
                        ..Says::default()
                    },
                ));
                Ok(())
            };
            let mut client =
                Client::connect_with(&folder.home(), WAIT, None, &start).expect("connected");
            assert_eq!(answered_by(&mut client), "own", "{case}");
            assert_eq!(older.asked_to_exit(), 1, "{case}");
            assert_eq!(older.served(), 0, "{case}");
            let own = own.lock().expect("the list");
            assert_eq!(own.len(), 1, "{case}");
            assert_eq!(own[0].asked_to_exit(), 0, "{case}");
            drop(client);
        }
    }

    #[test]
    fn r22_3_a_store_process_of_the_same_program_or_a_newer_one_serves() {
        for (case, program) in [
            ("same", Some(PROGRAM)),
            ("newer", Some("9999.0.0")),
            // A name that cannot be read is not taken for an older one.
            ("unread", Some("soon")),
        ] {
            let folder = Folder::new(&format!("serves-{case}"));
            let there = Fake::start(
                &folder.0,
                Says {
                    name: "there",
                    hello: None,
                    program,
                    comes_back: false,
                    ..Says::default()
                },
            );
            let start = |_: &Path| -> io::Result<()> {
                panic!("{case}: a store process is running and none is started")
            };
            let mut client =
                Client::connect_with(&folder.home(), WAIT, None, &start).expect("connected");
            assert_eq!(answered_by(&mut client), "there", "{case}");
            assert_eq!(there.asked_to_exit(), 0, "{case}");
            assert_eq!(there.served(), 1, "{case}");
            // The same holds for a client that only looks for one that is
            // running. (The stand-in talks to one client at a time.)
            drop(client);
            let mut looking = Client::connect_running(&folder.home())
                .expect("it answers")
                .expect("it is one to talk to");
            assert_eq!(answered_by(&mut looking), "there", "{case}");
            assert_eq!(there.asked_to_exit(), 0, "{case}");
        }
    }

    #[test]
    fn r22_3_an_older_store_process_that_keeps_coming_back_serves_after_three_tries() {
        let folder = Folder::new("comes-back");
        let older = Fake::start(
            &folder.0,
            Says {
                name: "older",
                hello: None,
                program: None,
                comes_back: true,
                ..Says::default()
            },
        );
        // This client's own never comes up: each time it starts one, a
        // session of the older program has started the older one first.
        let starts = AtomicU64::new(0);
        let start = |at: &Path| {
            assert!(pipe::connect(at).is_err(), "the older one is still there");
            starts.fetch_add(1, Ordering::SeqCst);
            older.come_back();
            Ok(())
        };
        let mut client =
            Client::connect_with(&folder.home(), WAIT, None, &start).expect("connected");
        // It asked three times, the number the rule gives, and is then
        // served by the one that is there, which speaks its protocol.
        assert_eq!(TAKE_OVERS, 3);
        assert_eq!(older.asked_to_exit(), 3);
        assert_eq!(starts.load(Ordering::SeqCst), 3);
        assert_eq!(answered_by(&mut client), "older");
        assert_eq!(older.served(), 1);
        drop(client);
    }

    #[test]
    fn r22_3_an_older_store_process_with_a_request_under_way_serves_on_and_serves_this_client() {
        let folder = Folder::new("stays");
        let older = Fake::start(
            &folder.0,
            Says {
                name: "older",
                program: Some("0.0.1"),
                stays: true,
                ..Says::default()
            },
        );
        let start = |_: &Path| -> io::Result<()> {
            panic!("the older one serves on, and none is started beside it")
        };
        let mut client =
            Client::connect_with(&folder.home(), WAIT, None, &start).expect("connected");
        // Asked once, on the connection it then serves: no wait for it to
        // go, no second greeting.
        assert_eq!(answered_by(&mut client), "older");
        assert_eq!(older.asked_to_exit(), 1);
        assert_eq!(older.served(), 1);
        drop(client);
        // One that only looks for a running store process, as `serve
        // --stop` does, is told that it serves on.
        let looking = Client::connect_running(&folder.home())
            .expect("it answers")
            .expect("it is one to talk to");
        assert!(looking.ask_to_exit().expect("an answer"));
        assert_eq!(older.asked_to_exit(), 3);
    }

    #[test]
    fn r22_3_a_request_no_store_process_answered_waits_with_the_client_and_is_sent_again() {
        let folder = Folder::new("waits");
        // It takes the request three times and ends the connection each
        // time without an answer, as a store process on its way out does.
        let there = Fake::start(
            &folder.0,
            Says {
                name: "there",
                program: Some(PROGRAM),
                drops: 3,
                ..Says::default()
            },
        );
        let start = |_: &Path| -> io::Result<()> { panic!("one is running: none is started") };
        let mut client =
            Client::connect_with(&folder.home(), WAIT, None, &start).expect("connected");
        assert_eq!(answered_by(&mut client), "there");
        // One request, under one id, sent until it was answered.
        let taken = there.taken();
        assert_eq!(taken.len(), 4, "{taken:?}");
        assert!(taken.iter().all(|id| *id == taken[0]), "{taken:?}");
        assert_eq!(there.served(), 1);
        // The next is another request.
        assert_eq!(answered_by(&mut client), "there");
        assert_ne!(there.taken()[4], taken[0]);
        drop(client);

        // A client that waits no longer gives up and says so: the wait is
        // the one it would give a store process to start.
        let gone = Folder::new("waits-out");
        let never = Fake::start(
            &gone.0,
            Says {
                name: "never",
                program: Some(PROGRAM),
                drops: u64::MAX,
                ..Says::default()
            },
        );
        let mut hurried =
            Client::connect_with(&gone.home(), Duration::from_millis(300), None, &start)
                .expect("connected");
        assert!(hurried.ask(&Caller::default(), "stats", json!({})).is_err());
        assert!(never.taken().len() >= 2);
        assert_eq!(never.served(), 0);
        drop(hurried);

        // The wait is counted from the break, not from the asking: a
        // request that was under way longer than the client waits when
        // its store process went is sent again all the same.
        let long = Folder::new("waits-long");
        let slow = Fake::start(
            &long.0,
            Says {
                name: "slow",
                program: Some(PROGRAM),
                drops: 1,
                drops_after_ms: 600,
                ..Says::default()
            },
        );
        let mut patient =
            Client::connect_with(&long.home(), Duration::from_millis(300), None, &start)
                .expect("connected");
        patient.wait = Duration::from_millis(300);
        assert_eq!(answered_by(&mut patient), "slow");
        assert_eq!(slow.taken().len(), 2);
        drop(patient);

        // A control line waits the same way, and the client knows that it
        // had to connect anew: what the store process that went held in
        // memory for it is gone.
        let asked = Folder::new("waits-control");
        let told = Fake::start(
            &asked.0,
            Says {
                name: "told",
                program: Some(PROGRAM),
                drops: 2,
                ..Says::default()
            },
        );
        let mut client =
            Client::connect_with(&asked.home(), WAIT, None, &start).expect("connected");
        assert!(!client.take_reconnected());
        let said = client
            .control("claim", json!({ "op": "respond" }))
            .expect("answered");
        assert!(said.to_string().contains("told"), "{said}");
        assert_eq!(told.taken().len(), 3);
        assert!(client.take_reconnected());
        assert!(!client.take_reconnected());
        assert_eq!(answered_by(&mut client), "told");
        assert!(!client.take_reconnected());
    }

    #[test]
    fn r22_4_what_a_journal_entry_may_repeat_carries_the_entrys_name_and_is_asked_once() {
        // The four operations of a hook that change the store.
        for op in ["open-turn", "acted", "close-turn", "end-session"] {
            assert_eq!(
                request_id(Some("j1-2-3-4"), op),
                RequestId::from(format!("j1-2-3-4:{op}")),
            );
            assert_ne!(request_id(None, op), request_id(None, op));
        }
        // What may be asked again and again has an id of its own each
        // time, entry or not.
        for op in ["report", "point", "shown", "stats"] {
            assert_ne!(request_id(Some("j1"), op), request_id(Some("j1"), op));
        }
        // A client that works for an entry sends those ids, and keeps
        // doing so when it has had to connect again.
        let folder = Folder::new("once");
        let there = Fake::start(
            &folder.0,
            Says {
                name: "there",
                program: Some(PROGRAM),
                drops: 1,
                ..Says::default()
            },
        );
        let start = |_: &Path| -> io::Result<()> { panic!("one is running: none is started") };
        let mut client =
            Client::connect_with(&folder.home(), WAIT, None, &start).expect("connected");
        client.answer_once_as("j9-8-7-6");
        for op in ["open-turn", "report", "close-turn"] {
            client
                .ask(&Caller::default(), op, json!({}))
                .expect("carried")
                .expect("answered");
        }
        let taken = there.taken();
        assert_eq!(taken[0], "j9-8-7-6:open-turn");
        assert_eq!(taken[1], "j9-8-7-6:open-turn");
        assert!(!taken[2].starts_with("j9-8-7-6"), "{taken:?}");
        assert_eq!(taken[3], "j9-8-7-6:close-turn");
    }

    #[test]
    fn r22_3_a_store_process_of_another_protocol_is_asked_to_leave_whatever_program_it_names() {
        let folder = Folder::new("protocol");
        // It names a newer program, and speaks a protocol this client
        // does not.
        let other = Fake::start(
            &folder.0,
            Says {
                name: "other",
                hello: Some(u64::from(PROTOCOL_VERSION) + 1),
                program: Some("9999.0.0"),
                comes_back: false,
                ..Says::default()
            },
        );
        let own: Mutex<Vec<Fake>> = Mutex::new(Vec::new());
        let start = |at: &Path| {
            own.lock().expect("the list").push(Fake::start(
                at,
                Says {
                    name: "own",
                    hello: None,
                    program: Some(PROGRAM),
                    comes_back: false,
                    ..Says::default()
                },
            ));
            Ok(())
        };
        let mut client =
            Client::connect_with(&folder.home(), WAIT, None, &start).expect("connected");
        assert_eq!(answered_by(&mut client), "own");
        assert_eq!(other.asked_to_exit(), 1);
        assert_eq!(other.served(), 0);
        // One that only looks for a running store process has it leave
        // too, and is given none.
        drop(client);
        own.lock().expect("the list").clear();
        let other = Fake::start(
            &folder.0,
            Says {
                name: "older",
                hello: None,
                program: None,
                comes_back: false,
                ..Says::default()
            },
        );
        assert!(
            Client::connect_running(&folder.home())
                .expect("it answers")
                .is_none()
        );
        assert_eq!(other.asked_to_exit(), 1);
    }
}
