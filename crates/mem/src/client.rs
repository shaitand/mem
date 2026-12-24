// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! A client of the store process (SPEC.md section 22.3): the command line,
//! the hook commands and each session's tool server are all one of these.
//!
//! A client that finds no store process starts one and waits for it. One
//! request is one line and one reply is one line. A request whose
//! connection broke is sent again under the same id, and the store answers
//! it once (section 22.1, rule 4).

use crate::home::{HOME_ENV, Home};
use crate::pipe;
use interprocess::local_socket::Stream;
use interprocess::local_socket::traits::Stream as _;
use mem_types::{PROTOCOL_VERSION, Reply, ReplyError, Request, RequestId};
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

/// A connection to the store process.
pub struct Client {
    folder: PathBuf,
    wait: Duration,
    budget: Option<Duration>,
    conn: BufReader<Stream>,
}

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
        loop {
            match Client::greet(home, wait, budget) {
                Ok(Some(client)) => return Ok(client),
                // Another version answered and was asked to exit.
                Ok(None) => {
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
                start_store_process(&home.folder)?;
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

    /// Connects only to a store process that is already running.
    pub fn connect_running(home: &Home) -> io::Result<Option<Client>> {
        Client::greet(home, Duration::from_millis(u64::from(u32::MAX)), None)
    }

    /// Connects and checks the protocol version. Gives `None` when a store
    /// process of another version answered; it has then been asked to exit
    /// once its requests in flight are done.
    fn greet(home: &Home, wait: Duration, budget: Option<Duration>) -> io::Result<Option<Client>> {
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
        if answer["hello"].as_u64() != Some(u64::from(PROTOCOL_VERSION)) {
            write_line(&mut conn, &json!({ "control": "exit" }))?;
            let _ = read_line(&mut conn);
            // Wait for it to go, so that the next connection is to ours.
            let gone = Instant::now() + wait;
            while Instant::now() < gone && pipe::connect(&home.folder).is_ok() {
                std::thread::sleep(Duration::from_millis(20));
            }
            return Ok(None);
        }
        // A command may take as long as it takes; a hook may not.
        let _ = conn
            .get_ref()
            .set_recv_timeout(budget.map(|budget| budget.max(least)));
        Ok(Some(Client {
            folder: home.folder.clone(),
            wait,
            budget,
            conn,
        }))
    }

    /// Sends a request and gives its reply. A connection that breaks is
    /// made again once and the request sent again under the same id.
    pub fn send(&mut self, caller: &Caller, op: &str, args: Value) -> io::Result<Reply> {
        let request = Request {
            v: PROTOCOL_VERSION,
            id: new_id(),
            session: caller.session.as_deref().map(Into::into),
            step: caller.step,
            call_id: caller.call_id.clone(),
            op: op.to_owned(),
            args,
        };
        let line = serde_json::to_value(&request)
            .map_err(|error| other(format!("the request does not print: {error}")))?;
        match self.exchange(&line) {
            Ok(reply) => Ok(reply),
            Err(first) if first.kind() == io::ErrorKind::TimedOut => Err(first),
            Err(_) => {
                let home = Home::at(self.folder.clone()).map_err(other)?;
                *self = Client::connect(&home, self.wait, self.budget)?;
                self.exchange(&line)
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
    /// name, with its fields.
    pub fn control(&mut self, name: &str, mut fields: Value) -> io::Result<Value> {
        if !fields.is_object() {
            fields = json!({});
        }
        fields["control"] = json!(name);
        write_line(&mut self.conn, &fields)?;
        read_line(&mut self.conn)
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
    /// done.
    pub fn ask_to_exit(mut self) -> io::Result<()> {
        write_line(&mut self.conn, &json!({ "control": "exit" }))?;
        let _ = read_line(&mut self.conn);
        Ok(())
    }

    /// Says that this client is done, so that a hook that ends in time is
    /// not counted as one that passed its deadline.
    pub fn bye(mut self) {
        let _ = write_line(&mut self.conn, &json!({ "bye": true }));
    }
}
