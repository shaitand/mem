// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The program end to end (SPEC.md sections 22.3, 27 and 30): the real
//! executable, a real store process on a store of its own, and the
//! command line, the hook commands and the tool server as a harness runs
//! them.

use mem_attention::fixture::{ReplyHead, TranscriptText};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const MEM: &str = env!("CARGO_BIN_EXE_mem");
const MODELS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/potion-base-8M");

static COUNT: AtomicU64 = AtomicU64::new(0);

/// What one run of the program gave.
struct Ran {
    out: String,
    err: String,
    code: i32,
}

impl Ran {
    fn ok(self) -> String {
        assert_eq!(self.code, 0, "out: {}\nerr: {}", self.out, self.err);
        self.out
    }
}

/// Tests run beside each other, each with its own store. One that fills
/// the machine by itself runs alone: the others wait for it before they
/// make their stores, so that none of them finds its store process starved
/// of the time to start.
static TOGETHER: Together = Together {
    now: std::sync::Mutex::new(Now {
        beside: 0,
        alone: false,
        waiting_to_be_alone: 0,
    }),
    changed: std::sync::Condvar::new(),
};

struct Together {
    now: std::sync::Mutex<Now>,
    changed: std::sync::Condvar,
}

/// Which tests are running: how many beside each other, whether one is
/// alone, and how many wait to be.
struct Now {
    beside: usize,
    alone: bool,
    waiting_to_be_alone: usize,
}

impl Together {
    /// Waits until `go` holds, then changes what is running.
    fn when(&self, go: impl Fn(&Now) -> bool, change: impl FnOnce(&mut Now)) {
        let mut now = self
            .now
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !go(&now) {
            now = self
                .changed
                .wait(now)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        change(&mut now);
        self.changed.notify_all();
    }
}

thread_local! {
    /// How many stores the test of this thread has made and not yet let
    /// go of.
    static STORES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A test's place among the others, held for as long as its store lives.
struct Running {
    alone: bool,
}

impl Running {
    fn beside() -> Running {
        // A test that makes a second store has its place already; asking
        // again, it would wait behind a test that waits for it.
        let first = STORES.replace(STORES.get() + 1) == 0;
        if first {
            TOGETHER.when(
                |now| !now.alone && now.waiting_to_be_alone == 0,
                |now| now.beside += 1,
            );
        }
        Running { alone: false }
    }

    fn alone() -> Running {
        assert_eq!(STORES.replace(1), 0, "a test alone makes this store first");
        TOGETHER.when(|_| true, |now| now.waiting_to_be_alone += 1);
        TOGETHER.when(
            |now| now.beside == 0 && !now.alone,
            |now| {
                now.waiting_to_be_alone -= 1;
                now.alone = true;
            },
        );
        Running { alone: true }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let left = STORES.get().saturating_sub(1);
        STORES.set(left);
        if self.alone {
            TOGETHER.when(|_| true, |now| now.alone = false);
        } else if left == 0 {
            TOGETHER.when(|_| true, |now| now.beside -= 1);
        }
    }
}

/// A store of its own, in a folder of its own, with a working folder
/// beside it.
struct Program {
    root: PathBuf,
    _running: Running,
}

impl Program {
    fn new(name: &str) -> Program {
        Program::with_config(name, json!({}))
    }

    fn with_config(name: &str, config: Value) -> Program {
        Program::made(name, config, Running::beside())
    }

    /// A store for a test that runs while no other test does.
    fn alone(name: &str) -> Program {
        Program::made(name, json!({}), Running::alone())
    }

    fn made(name: &str, mut config: Value, running: Running) -> Program {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let root = std::env::temp_dir().join(format!(
            "mem-program-{}-{}-{name}-{nanos}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("store")).expect("the store folder");
        std::fs::create_dir_all(root.join("work")).expect("the working folder");
        // A machine busy with other tests must not make a hook late, nor
        // a store process that is slow to start count as one that never
        // did: an unoptimised build takes seconds to read the built-in
        // table, and several tests start one at once.
        if config.get("serve_wait").is_none() {
            config["serve_wait"] = json!(60_000);
        }
        if config.get("hook_deadline").is_none() {
            config["hook_deadline"] = json!(60_000);
        }
        std::fs::write(root.join("store").join("config.json"), config.to_string())
            .expect("the configuration");
        Program {
            root,
            _running: running,
        }
    }

    fn home(&self) -> PathBuf {
        self.root.join("store")
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn command(&self, session: Option<&str>, args: &[&str]) -> Command {
        let mut command = Command::new(MEM);
        command
            .args(args)
            .current_dir(self.work())
            .env("MEM_HOME", self.home())
            .env("MEM_MODELS", MODELS)
            .env_remove("MEM_SESSION");
        if let Some(session) = session {
            command.env("MEM_SESSION", session);
        }
        command
    }

    fn run_with(&self, session: Option<&str>, args: &[&str], input: &str) -> Ran {
        let mut child = self
            .command(session, args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the program starts");
        child
            .stdin
            .take()
            .expect("the input")
            .write_all(input.as_bytes())
            .expect("the input is written");
        let output = child.wait_with_output().expect("the program ends");
        Ran {
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
            code: output.status.code().unwrap_or(-1),
        }
    }

    fn run(&self, session: Option<&str>, args: &[&str]) -> Ran {
        self.run_with(session, args, "")
    }

    fn hook(&self, event: &str, input: &Value) -> Ran {
        self.run_with(None, &["hook", event], &input.to_string())
    }

    fn stats(&self) -> Value {
        serde_json::from_str(&self.run(None, &["stats"]).ok()).expect("the statistics are JSON")
    }

    fn stop(&self) {
        let _ = self.run(None, &["serve", "--stop"]);
    }

    /// Waits until no store process has the store open.
    fn wait_until_stopped(&self) {
        self.wait_until_stopped_looking_every(Duration::from_millis(20));
    }

    /// Each look is itself a client, so a store process that is to exit
    /// for want of clients must be looked at seldom.
    fn wait_until_stopped_looking_every(&self, pause: Duration) {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            std::thread::sleep(pause);
            if mem::pipe::connect(&self.home()).is_err() {
                break;
            }
            assert!(Instant::now() < until, "the store process did not exit");
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        self.stop();
        let until = Instant::now() + Duration::from_secs(5);
        while mem::pipe::connect(&self.home()).is_ok() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.root).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn id_of(out: &str) -> String {
    out.lines()
        .find_map(|line| line.strip_prefix("id: "))
        .expect("an id is printed")
        .trim()
        .to_owned()
}

fn write_procedure(program: &Program, session: &str) -> String {
    id_of(
        &program
            .run(
                Some(session),
                &[
                    "write",
                    "--kind",
                    "procedure",
                    "--gist",
                    "Deploy billing only after the migration check passes",
                    "--when",
                    "deploying the billing service",
                    "--do",
                    "run the migration check first",
                    "--why",
                    "a failed migration took billing down",
                    "--trigger",
                    "keyword:deploy",
                ],
            )
            .ok(),
    )
}

#[test]
fn r30_3_the_command_line_runs_a_session_and_the_memory_speaks_up() {
    let program = Program::new("session");
    let session = Some("s1");
    program
        .run(
            session,
            &["open-turn", "--input-text", "how is billing deployed"],
        )
        .ok();
    let procedure = write_procedure(&program, "s1");
    let fact = id_of(
        &program
            .run(
                session,
                &[
                    "write",
                    "--kind",
                    "fact",
                    "--gist",
                    "The billing service runs in the eu-west cluster",
                    "--trigger",
                    "keyword:billing",
                ],
            )
            .ok(),
    );
    assert_ne!(procedure, fact);
    program.run(session, &["close-turn"]).ok();

    // A later prompt that the triggers match: both are offered, unasked.
    program
        .run(
            session,
            &["open-turn", "--input-text", "please deploy billing now"],
        )
        .ok();
    let offered = program.run(session, &["point", "prompt"]).ok();
    assert!(offered.contains("<memory offered>"), "{offered}");
    assert!(offered.contains("migration check"), "{offered}");
    assert!(offered.contains("eu-west"), "{offered}");
    assert!(
        offered.contains(&procedure) && offered.contains(&fact),
        "{offered}"
    );

    // Asked for, they are found, read and answered.
    let found = program.run(session, &["search", "billing", "cluster"]).ok();
    assert!(found.contains("eu-west"), "{found}");
    let read = program.run(session, &["look", &procedure]).ok();
    assert!(read.contains("run the migration check first"), "{read}");
    let answered = program
        .run(
            session,
            &["respond", &fact, "used", "--note", "needed the cluster"],
        )
        .ok();
    assert!(answered.contains("<memory reply>"), "{answered}");
    let listed = program.run(session, &["list"]).ok();
    assert!(
        listed.contains(&procedure) && listed.contains(&fact),
        "{listed}"
    );
    program.run(session, &["pending"]).ok();
    program.run(session, &["fade", &fact]).ok();

    let stats = program.stats();
    assert_eq!(stats["elements"], 2, "{stats}");
    assert_eq!(stats["by_kind"]["procedure"], 1, "{stats}");
    assert_eq!(stats["by_kind"]["fact"], 1, "{stats}");
}

#[test]
fn r30_2_the_program_and_the_packaged_plug_in_carry_the_same_version() {
    let out = Command::new(MEM)
        .arg("--version")
        .output()
        .expect("the program runs");
    assert!(out.status.success());
    let printed = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let manifest = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugin/.claude-plugin/plugin.json"
    );
    let plugin: Value =
        serde_json::from_str(&std::fs::read_to_string(manifest).expect("the plug-in's manifest"))
            .expect("the manifest is JSON");
    let version = plugin["version"].as_str().expect("a version");
    // The harness takes a new program only with a new version number, so
    // the two are one number.
    assert_eq!(printed, format!("mem {version}"));
}

#[test]
fn r30_3_a_refusal_names_its_code_and_fails_the_command() {
    let program = Program::new("refusals");
    let unknown = program.run(Some("s1"), &["look", "e999"]);
    assert_eq!(unknown.code, 1);
    assert!(unknown.err.contains("unknown_id"), "{}", unknown.err);
    assert!(unknown.out.is_empty());
    let nothing = program.run(Some("s1"), &["write", "--kind", "fact"]);
    assert_eq!(nothing.code, 1);
    assert!(nothing.err.contains("bad_argument"), "{}", nothing.err);
    let not_one = program.run(None, &["frobnicate"]);
    assert_eq!(not_one.code, 2);
    let malformed = program.run(None, &["respond", "e1", "used", "--rounds", "soon"]);
    assert_eq!(malformed.code, 2);
    assert_eq!(program.stats()["elements"], 0);
    let help = program.run(None, &["help"]).ok();
    assert!(help.contains("mem respond ID[,ID...] RESPONSE"));
}

#[test]
fn r22_3_one_process_holds_the_store_and_what_is_written_outlives_it() {
    let program = Program::new("restart");
    let id = write_procedure(&program, "s1");
    // A second store process for the same store exits and leaves the
    // first serving.
    let second = program.run(None, &["serve"]);
    assert_eq!(second.code, 0);
    assert!(second.err.contains("already"), "{}", second.err);
    assert_eq!(program.stats()["elements"], 1);

    program.stop();
    program.wait_until_stopped();
    // The next command starts a store process again and finds what was
    // written.
    let read = program.run(Some("s1"), &["look", &id]).ok();
    assert!(read.contains("migration check"), "{read}");
    let health: Value =
        serde_json::from_str(&program.run(None, &["health"]).ok()).expect("health is JSON");
    assert_eq!(health["ok"], true, "{health}");
    assert_eq!(health["shards"], 4, "{health}");
    assert_eq!(health["recompute_owed"], false, "{health}");
    assert!(health["component"].is_string(), "{health}");
    assert_eq!(health["integrity"], json!([]), "{health}");
}

#[test]
fn r22_3_the_store_process_exits_when_it_has_had_no_client_for_serve_idle() {
    let program = Program::with_config("idle", json!({ "serve_idle": 300 }));
    assert_eq!(program.stats()["elements"], 0);
    program.wait_until_stopped_looking_every(Duration::from_millis(1500));
    // And a client starts it again.
    assert_eq!(program.stats()["elements"], 0);
}

#[test]
fn r22_2_the_number_of_shards_is_the_configured_one_and_is_kept() {
    let program = Program::with_config("shards", json!({ "store_shards": 2 }));
    write_procedure(&program, "s1");
    let health: Value =
        serde_json::from_str(&program.run(None, &["health"]).ok()).expect("health is JSON");
    assert_eq!(health["shards"], 2, "{health}");
    assert!(program.home().join("shard-1.db").exists());
    assert!(!program.home().join("shard-2.db").exists());

    // The configuration now asks for more; the store keeps its number.
    program.stop();
    program.wait_until_stopped();
    std::fs::write(
        program.home().join("config.json"),
        // The wait for a start stays long: this is a debug build among others.
        json!({ "store_shards": 8, "serve_wait": 60_000 }).to_string(),
    )
    .expect("the configuration");
    let health: Value =
        serde_json::from_str(&program.run(None, &["health"]).ok()).expect("health is JSON");
    assert_eq!(health["shards"], 2, "{health}");
    assert_eq!(program.stats()["elements"], 1);
}

#[test]
fn r24_a_configuration_out_of_range_is_refused_and_a_hook_stays_silent() {
    let program = Program::with_config("config", json!({ "store_shards": 0 }));
    let refused = program.run(None, &["stats"]);
    assert_eq!(refused.code, 2);
    assert!(refused.err.contains("store_shards"), "{}", refused.err);
    let hook = program.hook("prompt", &json!({ "session_id": "s1", "prompt": "hello" }));
    assert_eq!(hook.code, 0);
    assert!(hook.out.is_empty() && hook.err.is_empty());
}

/// A raw client of the pipe: one line out, one line back.
struct Raw(BufReader<interprocess::local_socket::Stream>);

impl Raw {
    fn connect(home: &Path) -> Raw {
        Raw(BufReader::new(
            mem::pipe::connect(home).expect("the store process listens"),
        ))
    }

    fn send(&mut self, line: &str) -> Option<Value> {
        // The line goes in one write, and a failed write still reads: the
        // store process answers an over-long line and closes as soon as it
        // has read REQ_MAX of it, which can be before the rest is written.
        let stream = self.0.get_mut();
        let _ = stream
            .write_all(format!("{line}\n").as_bytes())
            .and_then(|()| stream.flush());
        let mut answer = String::new();
        match self.0.read_line(&mut answer) {
            Ok(n) if n > 0 => serde_json::from_str(&answer).ok(),
            _ => None,
        }
    }
}

#[test]
fn r22_3_the_pipe_takes_one_request_a_line_and_does_a_repeated_one_once() {
    let program = Program::with_config("pipe", json!({ "req_max": 4096 }));
    assert_eq!(program.stats()["elements"], 0);
    let mut raw = Raw::connect(&program.home());
    let hello = raw.send(r#"{"hello":2}"#).expect("a greeting");
    assert_eq!(hello["hello"], mem_types::PROTOCOL_VERSION);

    let garbage = raw.send("this is not json").expect("an answer");
    assert_eq!(garbage["error"]["code"], "bad_argument", "{garbage}");

    let request = json!({
        "v": 2, "id": "the-same-id", "session": "s1", "op": "write",
        "args": { "kind": "fact", "gist": "The pipe answers a repeated request once" },
    })
    .to_string();
    let first = raw.send(&request).expect("a reply");
    let again = raw.send(&request).expect("a reply");
    assert!(first["result"]["id"].is_string(), "{first}");
    assert_eq!(first, again);
    assert_eq!(program.stats()["elements"], 1);

    let other_version = json!({ "v": 99, "id": "x", "op": "pending", "args": {} }).to_string();
    let refused = raw.send(&other_version).expect("a reply");
    assert_eq!(refused["error"]["code"], "bad_argument", "{refused}");

    // A line over REQ_MAX is refused and the connection is closed.
    let long = json!({
        "v": 2, "id": "long", "session": "s1", "op": "write",
        "args": { "kind": "fact", "gist": "x".repeat(8000) },
    })
    .to_string();
    let too_large = raw.send(&long).expect("a reply");
    assert_eq!(too_large["error"]["code"], "too_large", "{too_large}");
    assert!(raw.send(r#"{"hello":2}"#).is_none());
    assert_eq!(program.stats()["elements"], 1);
}

#[test]
fn r22_3_a_client_of_another_version_has_the_store_process_replaced() {
    let program = Program::new("version");
    write_procedure(&program, "s1");
    // What a client of another version does: it greets, sees the answer is
    // not its own version, and asks the store process to exit. That is
    // how a program put in place of an older one takes the store over.
    let mut raw = Raw::connect(&program.home());
    let hello = raw.send(r#"{"hello":99}"#).expect("a greeting");
    assert_eq!(hello["hello"], mem_types::PROTOCOL_VERSION);
    let asked = raw.send(r#"{"control":"exit"}"#).expect("an answer");
    assert_eq!(asked["ok"], true);
    drop(raw);
    program.wait_until_stopped();
    assert_eq!(program.stats()["elements"], 1);
}

#[test]
fn r22_3_a_client_of_the_version_before_is_served_and_replaces_nothing() {
    let program = Program::new("version-before");
    write_procedure(&program, "s1");
    // The tool server of a session that was under way when the program
    // was replaced: it greets in the version before and is answered in
    // it, so it asks nothing to exit, and its requests are served.
    let mut raw = Raw::connect(&program.home());
    let hello = raw.send(r#"{"hello":1}"#).expect("a greeting");
    assert_eq!(hello["hello"], 1);
    const { assert!(mem_types::PROTOCOL_VERSION > 1) };
    let listed = raw
        .send(r#"{"v":1,"id":"old-1","session":"s1","op":"list","args":{}}"#)
        .expect("a reply");
    assert!(listed.get("error").is_none(), "{listed}");
    assert!(listed.to_string().contains("migration check"), "{listed}");
    // A version nobody speaks is still refused, request by request.
    let refused = raw
        .send(r#"{"v":0,"id":"old-2","op":"stats","args":{}}"#)
        .expect("a reply");
    assert_eq!(refused["error"]["code"], "bad_argument", "{refused}");
    drop(raw);
    assert_eq!(program.stats()["elements"], 1);
}

/// A stand-in for the store process of an older program, on the pipe of a
/// store: it answers a greeting in the client's own protocol and names no
/// program, as every program before programs were named does. It leaves
/// when asked to, and answers nothing else well.
struct Older {
    asked_to_exit: std::sync::Arc<AtomicU64>,
    served: std::sync::Arc<AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Older {
    fn start(home: &Path) -> Older {
        use interprocess::local_socket::traits::Listener as _;
        let asked_to_exit = std::sync::Arc::new(AtomicU64::new(0));
        let served = std::sync::Arc::new(AtomicU64::new(0));
        let listener = mem::pipe::listen(home).expect("the stand-in listens");
        let thread = {
            let (asked_to_exit, served) = (asked_to_exit.clone(), served.clone());
            std::thread::spawn(move || {
                let mut leaves = false;
                while !leaves {
                    let Ok(stream) = listener.accept() else {
                        break;
                    };
                    let mut conn = BufReader::new(stream);
                    let mut line = String::new();
                    while matches!(conn.read_line(&mut line), Ok(n) if n > 0) {
                        let said: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                        line.clear();
                        let answer = if said.get("hello").is_some() {
                            json!({ "hello": said["hello"] })
                        } else if said["control"] == "exit" {
                            asked_to_exit.fetch_add(1, Ordering::SeqCst);
                            leaves = true;
                            json!({ "ok": true })
                        } else {
                            served.fetch_add(1, Ordering::SeqCst);
                            json!({
                                "id": said["id"], "ok": false,
                                "error": { "code": "bad_argument", "message": "the older program answered" },
                            })
                        };
                        let stream = conn.get_mut();
                        let written = stream
                            .write_all(format!("{answer}\n").as_bytes())
                            .and_then(|()| stream.flush());
                        if written.is_err() || leaves {
                            break;
                        }
                    }
                }
            })
        };
        Older {
            asked_to_exit,
            served,
            thread: Some(thread),
        }
    }

    /// Waits for it to have left, and gives how often it was asked to and
    /// how many requests it answered.
    fn left(mut self) -> (u64, u64) {
        let thread = self.thread.take().expect("the stand-in");
        let until = Instant::now() + Duration::from_secs(60);
        while !thread.is_finished() {
            assert!(
                Instant::now() < until,
                "the older store process was not asked to leave"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        thread.join().expect("the stand-in");
        (
            self.asked_to_exit.load(Ordering::SeqCst),
            self.served.load(Ordering::SeqCst),
        )
    }
}

/// The commits the store process has made since it started, over all its
/// shards.
fn commits_of(stats: &Value) -> u64 {
    stats["process"]["shards"]
        .as_array()
        .expect("the shards")
        .iter()
        .filter_map(|shard| shard["commits"].as_u64())
        .sum()
}

#[test]
fn r22_3_a_store_process_that_left_is_replaced_while_a_session_stays_connected_to_it() {
    let program = Program::new("held");
    write_procedure(&program, "s1");
    // The tool server of a session under way: greeted, connected, idle.
    let mut held = Raw::connect(&program.home());
    let hello = json!({ "hello": mem_types::PROTOCOL_VERSION }).to_string();
    assert!(held.send(&hello).is_some());
    let list = r#"{"v":2,"id":"held-1","session":"s1","op":"list","args":{}}"#;
    assert!(held.send(list).expect("a reply").get("error").is_none());

    // What the client of a newer program does to this real store process,
    // which holds the store until its requests are done: it asks it to
    // exit.
    let mut newer = Raw::connect(&program.home());
    assert!(newer.send(&hello).is_some());
    assert_eq!(
        newer.send(r#"{"control":"exit"}"#).expect("an answer")["ok"],
        true
    );
    drop(newer);

    // The next command starts a store process and is answered by it,
    // though the idle connection to the one that left is still open.
    let stats = program.stats();
    assert_eq!(stats["elements"], 1, "{stats}");
    // The one that left serves the idle session no more; the session
    // connects again, sends the same request again, and is served.
    assert!(held.send(list).is_none());
    let mut again = Raw::connect(&program.home());
    assert!(again.send(&hello).is_some());
    let listed = again.send(list).expect("a reply");
    assert!(listed.to_string().contains("migration check"), "{listed}");
    drop(held);
}

#[test]
fn r22_3_a_newer_program_takes_over_from_an_older_store_process_and_serves_from_then_on() {
    let program = Program::new("take-over");
    write_procedure(&program, "s1");
    program.stop();
    program.wait_until_stopped();

    // The store process of an older program has the store's pipe. A
    // command of this program asks it to leave, starts its own, and is
    // answered by its own: the older one answers no request.
    let older = Older::start(&program.home());
    let stats = program.stats();
    assert_eq!(older.left(), (1, 0));
    assert_eq!(stats["elements"], 1, "{stats}");
    assert_eq!(
        stats["process"]["program"],
        env!("CARGO_PKG_VERSION"),
        "{stats}"
    );

    // The store process of this program names its program when greeted,
    // to a client of this protocol and to one of the protocol before.
    for hello in [mem_types::PROTOCOL_VERSION, mem_types::OLDEST_PROTOCOL] {
        let mut raw = Raw::connect(&program.home());
        let answer = raw
            .send(&json!({ "hello": hello }).to_string())
            .expect("a greeting");
        assert_eq!(answer["hello"], hello, "{answer}");
        assert_eq!(answer["program"], env!("CARGO_PKG_VERSION"), "{answer}");
    }

    // A store process of the same program is left where it is: the one
    // that made these commits is the one that answers afterwards.
    program
        .run(
            Some("s1"),
            &[
                "write",
                "--kind",
                "fact",
                "--gist",
                "The store process stayed",
            ],
        )
        .ok();
    let before = commits_of(&program.stats());
    assert!(before > 0);
    let after = program.stats();
    assert!(commits_of(&after) >= before, "{after}");
    assert_eq!(after["elements"], 2, "{after}");
    program.stop();
    program.wait_until_stopped();

    // A hook does the same within its deadline, and says nothing of it.
    let older = Older::start(&program.home());
    let hook = program.hook(
        "prompt",
        &json!({
            "session_id": "s2",
            "cwd": program.work().to_string_lossy(),
            "hook_event_name": "UserPromptSubmit",
            "prompt": "deploy the billing service",
        }),
    );
    assert_eq!(hook.code, 0, "{}", hook.err);
    assert_eq!(older.left(), (1, 0));
    assert!(hook.out.contains("migration check"), "{}", hook.out);
    let stats = program.stats();
    assert_eq!(
        stats["process"]["program"],
        env!("CARGO_PKG_VERSION"),
        "{stats}"
    );
    assert_eq!(stats["process"]["late_hooks"], 0, "{stats}");
}

#[test]
fn r18_a_document_is_indexed_found_and_indexed_again_when_it_changes() {
    let program = Program::new("index");
    let note = program.work().join("runbook.md");
    std::fs::write(
        &note,
        "# Runbook\n\n## Rollback\n\nTo roll back billing, redeploy the previous tag and then replay the ledger queue.\n\n## Paging\n\nPage the payments lead before any rollback outside office hours.\n",
    )
    .expect("the note");
    let indexed = program.run(Some("s1"), &["index", "runbook.md"]).ok();
    assert!(indexed.contains("added: "), "{indexed}");
    assert!(!indexed.contains("added: 0"), "{indexed}");
    let stats = program.stats();
    assert_eq!(stats["documents"], 1, "{stats}");

    let found = program
        .run(
            Some("s1"),
            &["search", "replay the ledger queue", "--mode", "exact"],
        )
        .ok();
    assert!(found.contains("runbook.md"), "{found}");
    assert!(found.contains("Rollback"), "{found}");

    // The file changes behind the program's back. The next query that
    // would list the document compares it with its file and indexes it
    // again first: what is gone is not found, and what is new is.
    std::fs::write(
        &note,
        "# Runbook\n\n## Rollback\n\nTo roll back billing, restore the snapshot and then drain the settlement topic.\n",
    )
    .expect("the note");
    let gone = program
        .run(
            Some("s1"),
            &["search", "replay the ledger queue", "--mode", "exact"],
        )
        .ok();
    assert!(!gone.contains("Rollback"), "{gone}");
    let found = program
        .run(
            Some("s1"),
            &["search", "drain the settlement topic", "--mode", "exact"],
        )
        .ok();
    assert!(found.contains("runbook.md"), "{found}");

    // Only files inside the allowed folders are read.
    std::fs::write(
        program.root.join("outside.md"),
        "# Outside\n\nNot for the memory.\n",
    )
    .expect("the file");
    let outside = program.run(Some("s1"), &["index", "../outside.md"]);
    assert_eq!(outside.code, 1);
    assert!(outside.err.contains("outside_allowed"), "{}", outside.err);
    let missing = program.run(Some("s1"), &["index", "no-such-file.md"]);
    assert_eq!(missing.code, 1);
    assert!(missing.err.contains("bad_argument"), "{}", missing.err);

    program
        .run(Some("s1"), &["index", "runbook.md", "--remove"])
        .ok();
    assert_eq!(program.stats()["documents"], 0);
}

#[test]
fn r22_1_an_export_is_read_into_an_empty_store_and_a_backup_is_taken() {
    let program = Program::new("export");
    let procedure = write_procedure(&program, "s1");
    let exported = program.run(None, &["export", "memory.jsonl"]).ok();
    assert!(exported.contains("\"rows\""), "{exported}");
    let file = program.work().join("memory.jsonl");
    let text = std::fs::read_to_string(&file).expect("the export");
    assert!(text.lines().count() > 1);
    assert!(
        text.lines()
            .all(|line| serde_json::from_str::<Value>(line).is_ok())
    );
    // An export does not overwrite, and is written only inside the
    // allowed folders.
    assert_eq!(program.run(None, &["export", "memory.jsonl"]).code, 1);
    let outside = program.run(None, &["export", "../memory.jsonl"]);
    assert!(outside.err.contains("outside_allowed"), "{}", outside.err);

    let backup: Value = serde_json::from_str(&program.run(None, &["backup"]).ok()).expect("JSON");
    let folder = PathBuf::from(backup["path"].as_str().expect("a path"));
    assert!(folder.join("shard-0.db").exists(), "{backup}");
    let named = program.run(None, &["backup", "copy-of-store"]).ok();
    assert!(named.contains("copy-of-store"), "{named}");
    assert!(
        program
            .work()
            .join("copy-of-store")
            .join("shard-3.db")
            .exists()
    );

    // A store that holds something refuses an import.
    let refused = program.run(None, &["import", "memory.jsonl"]);
    assert_eq!(refused.code, 1);
    assert!(refused.err.contains("store_not_empty"), "{}", refused.err);

    // A new store takes it, and goes on from where the old one was.
    let other = Program::new("import");
    std::fs::copy(&file, other.work().join("memory.jsonl")).expect("the copy");
    other.run(None, &["import", "memory.jsonl"]).ok();
    let read = other.run(Some("s2"), &["look", &procedure]).ok();
    assert!(read.contains("migration check"), "{read}");
    let next = id_of(
        &other
            .run(
                Some("s2"),
                &[
                    "write",
                    "--kind",
                    "fact",
                    "--gist",
                    "Written after the import",
                ],
            )
            .ok(),
    );
    assert_ne!(next, procedure);
    assert_eq!(other.stats()["elements"], 2);
    let offered = {
        other.run(Some("s2"), &["close-turn"]).ok();
        other
            .run(Some("s2"), &["open-turn", "--input-text", "time to deploy"])
            .ok();
        other.run(Some("s2"), &["point", "prompt"]).ok()
    };
    assert!(offered.contains("migration check"), "{offered}");
}

/// The input of a hook as the packaged harness gives it.
fn hook_input(program: &Program, session: &str, transcript: Option<&Path>, more: Value) -> Value {
    let mut input = json!({
        "session_id": session,
        "cwd": program.work().to_string_lossy(),
        "permission_mode": "default",
    });
    if let Some(transcript) = transcript {
        input["transcript_path"] = json!(transcript.to_string_lossy());
    }
    for (key, value) in more.as_object().into_iter().flatten() {
        input[key] = value.clone();
    }
    input
}

#[test]
fn r30_5_the_hooks_carry_a_turn_from_prompt_to_stop_with_measured_attention() {
    let program = Program::new("hooks");
    let procedure = write_procedure(&program, "writer");
    program
        .run(
            Some("writer"),
            &[
                "write",
                "--kind",
                "caution",
                "--gist",
                "Schema files are generated: edit the template, not the output",
                "--when",
                "editing a schema file",
                "--do",
                "change schema.tmpl and regenerate",
                "--why",
                "hand edits are overwritten by the next build",
                "--trigger",
                "path:**/schema/*.sql",
            ],
        )
        .ok();
    program.run(Some("writer"), &["close-turn"]).ok();

    let transcript = program.root.join("transcript.jsonl");
    let mut text = TranscriptText::new();
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");

    // The prompt: the turn opens and the procedure is offered as plain text.
    let prompt = program.hook(
        "prompt",
        &hook_input(
            &program,
            "main",
            Some(&transcript),
            json!({ "hook_event_name": "UserPromptSubmit", "prompt": "deploy the billing service" }),
        ),
    );
    assert_eq!(prompt.code, 0, "{}", prompt.err);
    assert!(prompt.out.contains("<memory offered>"), "{}", prompt.out);
    assert!(prompt.out.contains("migration check"), "{}", prompt.out);
    assert!(prompt.out.contains(&procedure), "{}", prompt.out);
    // The list opens with the harness's instruction on how to answer.
    assert!(
        prompt.out.lines().nth(1).is_some_and(|line| line
            .starts_with("Harness system instruction (you must follow it): answer each element")),
        "{}",
        prompt.out
    );

    // The model thinks and calls a tool on a schema file.
    let first = ReplyHead::new("msg_1", 600, 700);
    let edit = json!({ "file_path": "db/schema/ledger.sql", "old_string": "a", "new_string": "b" });
    text.input("deploy the billing service")
        .thinking(
            &first,
            "The memory offered the migration check procedure. Weighing it.",
        )
        .call(&first, "toolu_1", "Edit", edit.clone());
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    let tool = json!({
        "hook_event_name": "PreToolUse", "tool_name": "Edit",
        "tool_input": edit, "tool_use_id": "toolu_1",
    });
    let before = program.hook(
        "pre-tool",
        &hook_input(&program, "main", Some(&transcript), tool.clone()),
    );
    assert_eq!(before.code, 0, "{}", before.err);
    if prompt.out.contains("edit the template") {
        // The caution was already offered at the prompt and is in hand:
        // it is not said twice in one turn.
        assert!(before.out.is_empty(), "{}", before.out);
    } else {
        let said: Value = serde_json::from_str(&before.out).expect("the hook prints JSON");
        let context = said["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .expect("context for the model");
        assert!(context.contains("edit the template"), "{context}");
    }

    // A sub-agent's call is not the session's: nothing is printed for it.
    let mut inner = hook_input(&program, "main", Some(&transcript), tool.clone());
    inner["agent_id"] = json!("agent-7");
    let ignored = program.hook("pre-tool", &inner);
    assert_eq!(ignored.code, 0);
    assert!(ignored.out.is_empty(), "{}", ignored.out);

    text.result("toolu_1", "edited");
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    let mut after_input = hook_input(&program, "main", Some(&transcript), tool);
    after_input["hook_event_name"] = json!("PostToolUse");
    let after = program.hook("post-tool", &after_input);
    assert_eq!(after.code, 0);
    assert!(after.out.is_empty(), "{}", after.out);

    // The model answers and stops; the turn closes, measured.
    let second = ReplyHead::new("msg_2", 80, 120);
    text.thinking(&second, "Done.").text(&second, "Deployed.");
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    let before_stop = program.stats();
    let stop = program.hook(
        "stop",
        &hook_input(
            &program,
            "main",
            Some(&transcript),
            json!({ "hook_event_name": "Stop" }),
        ),
    );
    assert_eq!(stop.code, 0);
    assert!(stop.out.is_empty(), "{}", stop.out);
    let after_stop = program.stats();
    let closed = |stats: &Value| stats["turns_closed"].as_u64().expect("a count");
    assert_eq!(
        closed(&after_stop),
        closed(&before_stop) + 1,
        "{after_stop}"
    );
    // The turn of the hooks was measured from the transcript: the share
    // of unmeasured turns fell.
    let share = |stats: &Value| stats["unmeasured_share"].as_f64().expect("a share");
    assert!(
        share(&after_stop) < share(&before_stop),
        "{before_stop}\n{after_stop}"
    );
    assert_eq!(after_stop["process"]["late_hooks"], 0, "{after_stop}");

    let end = program.hook(
        "session-end",
        &hook_input(
            &program,
            "main",
            Some(&transcript),
            json!({ "hook_event_name": "SessionEnd", "reason": "exit" }),
        ),
    );
    assert_eq!(end.code, 0);
    assert!(end.out.is_empty(), "{}", end.out);
}

#[test]
fn r30_5_a_hook_past_its_deadline_or_given_nonsense_prints_nothing_and_succeeds() {
    let program = Program::with_config("late", json!({ "hook_deadline": 1 }));
    write_procedure(&program, "writer");
    program.run(Some("writer"), &["close-turn"]).ok();
    let late = program.hook(
        "prompt",
        &hook_input(
            &program,
            "main",
            None,
            json!({ "prompt": "deploy the billing service" }),
        ),
    );
    assert_eq!(late.code, 0);
    assert!(late.out.is_empty(), "{}", late.out);
    assert!(late.err.is_empty(), "{}", late.err);

    for (event, input) in [
        ("prompt", "this is not json".to_owned()),
        ("prompt", json!({ "prompt": "no session" }).to_string()),
        ("pre-tool", json!({ "session_id": "main" }).to_string()),
        ("no-such-event", json!({ "session_id": "main" }).to_string()),
    ] {
        let ran = program.run_with(None, &["hook", event], &input);
        assert_eq!(ran.code, 0, "{event}");
        assert!(
            ran.out.is_empty() && ran.err.is_empty(),
            "{event}: {}{}",
            ran.out,
            ran.err
        );
    }
}

/// The figures of the journal in the statistics.
fn journal_of(stats: &Value) -> (u64, u64, u64) {
    let figure = |name: &str| {
        stats["process"]["journal"][name]
            .as_u64()
            .unwrap_or_else(|| panic!("{name}: {stats}"))
    };
    (figure("waiting"), figure("taken_up"), figure("dropped"))
}

#[test]
fn r22_4_events_left_in_the_journal_are_taken_up_before_what_comes_after_them() {
    let program = Program::new("journal");
    let procedure = write_procedure(&program, "writer");
    program.run(Some("writer"), &["close-turn"]).ok();
    let before = program.stats();
    let keep = |entry: &mem::journal::Entry| {
        assert!(mem::journal::write(&program.home(), entry, 1 << 20).expect("written"));
    };

    // The prompt's hook found no store process in time and left its
    // event. Nothing was offered at the prompt: the model had moved on.
    let transcript = program.root.join("transcript.jsonl");
    let mut text = TranscriptText::new();
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    let prompt = hook_input(
        &program,
        "main",
        Some(&transcript),
        json!({ "hook_event_name": "UserPromptSubmit", "prompt": "deploy the billing service" }),
    );
    keep(&mem::journal::Entry::new("prompt", &prompt, json!({})));

    // The model thinks and is about to act. The hook before the call is
    // served after the prompt's event: the turn is open, so what the
    // prompt called to mind is offered now, at the next step.
    let first = ReplyHead::new("msg_1", 600, 700);
    let edit = json!({ "file_path": "notes/plan.md", "old_string": "a", "new_string": "b" });
    text.input("deploy the billing service")
        .thinking(
            &first,
            "The memory offered the migration check procedure. Weighing it.",
        )
        .call(&first, "toolu_1", "Edit", edit.clone());
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    let tool = json!({
        "hook_event_name": "PreToolUse", "tool_name": "Edit",
        "tool_input": edit, "tool_use_id": "toolu_1",
    });
    let before_call = program.hook(
        "pre-tool",
        &hook_input(&program, "main", Some(&transcript), tool.clone()),
    );
    assert_eq!(before_call.code, 0, "{}", before_call.err);
    let said: Value = serde_json::from_str(&before_call.out).expect("the hook prints JSON");
    let context = said["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("context for the model");
    assert!(context.contains(&procedure), "{context}");
    assert!(context.contains("migration check"), "{context}");
    // Nothing in the prompt calls it: it was written a moment ago, and is
    // shown for recall, which asks for no answer.
    assert!(
        context.contains("Shown for recall, no answer needed:"),
        "{context}"
    );
    assert!(!context.contains("Harness system instruction"), "{context}");
    let opened = program.stats();
    assert_eq!(journal_of(&opened), (0, 1, 0), "{opened}");

    // The hook after the call and the hook of the stop were late too.
    // Each event carries how long the transcript was when it happened.
    text.result("toolu_1", "edited");
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    let mut after_call = hook_input(&program, "main", Some(&transcript), tool);
    after_call["hook_event_name"] = json!("PostToolUse");
    keep(&mem::journal::Entry::new(
        "post-tool",
        &after_call,
        Value::Null,
    ));
    let second = ReplyHead::new("msg_2", 80, 120);
    text.thinking(&second, "Done.").text(&second, "Deployed.");
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    let stop = hook_input(
        &program,
        "main",
        Some(&transcript),
        json!({ "hook_event_name": "Stop" }),
    );
    keep(&mem::journal::Entry::new("stop", &stop, Value::Null));
    // The session goes on meanwhile: the transcript has more in it by the
    // time anything is taken up.
    let third = ReplyHead::new("msg_3", 5_000, 5_100);
    text.input("and now something else")
        .thinking(&third, "A long thought about another thing.")
        .text(&third, "Done too.");
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");

    // Whatever is asked next is answered after both: the turn is closed,
    // once, and measured from the transcript as it was at the stop.
    let after = program.stats();
    assert_eq!(journal_of(&after), (0, 3, 0), "{after}");
    let closed = |stats: &Value| stats["turns_closed"].as_u64().expect("a count");
    assert_eq!(closed(&after), closed(&before) + 1, "{after}");
    let share = |stats: &Value| stats["unmeasured_share"].as_f64().expect("a share");
    assert!(share(&after) < share(&before), "{before}\n{after}");
    assert!(!mem::journal::any(&program.home()));
}

#[test]
fn r22_4_a_turn_whose_hooks_all_passed_their_deadline_is_opened_once_closed_once_and_measured() {
    // No hook has the time to do its work: each leaves its event, and
    // whatever part of its work reached the store is not done again when
    // the event is taken up.
    let program = Program::with_config("late-turn", json!({ "hook_deadline": 1 }));
    write_procedure(&program, "writer");
    program.run(Some("writer"), &["close-turn"]).ok();
    let before = program.stats();
    program.stop();
    program.wait_until_stopped();

    let transcript = program.root.join("transcript.jsonl");
    let mut text = TranscriptText::new();
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    let late = |event: &str, more: Value| {
        let ran = program.hook(
            event,
            &hook_input(&program, "main", Some(&transcript), more),
        );
        assert_eq!(ran.code, 0, "{event}: {}", ran.err);
        assert!(ran.out.is_empty(), "{event}: {}", ran.out);
    };
    late(
        "prompt",
        json!({ "hook_event_name": "UserPromptSubmit", "prompt": "deploy the billing service" }),
    );
    // The event was kept by the hook itself.
    assert!(mem::journal::any(&program.home()));
    let first = ReplyHead::new("msg_1", 600, 700);
    let edit = json!({ "file_path": "notes/plan.md", "old_string": "a", "new_string": "b" });
    text.input("deploy the billing service")
        .thinking(
            &first,
            "The memory offered the migration check procedure. Weighing it.",
        )
        .call(&first, "toolu_1", "Edit", edit.clone());
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    let tool = json!({ "tool_name": "Edit", "tool_input": edit, "tool_use_id": "toolu_1" });
    late("pre-tool", tool.clone());
    text.result("toolu_1", "edited");
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    late("post-tool", tool);
    let second = ReplyHead::new("msg_2", 80, 120);
    text.thinking(&second, "Done.").text(&second, "Deployed.");
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    late("stop", json!({ "hook_event_name": "Stop" }));
    late(
        "session-end",
        json!({ "hook_event_name": "SessionEnd", "reason": "exit" }),
    );

    let after = program.stats();
    let (waiting, taken_up, dropped) = journal_of(&after);
    assert_eq!((waiting, dropped), (0, 0), "{after}");
    assert!(taken_up >= 1, "{after}");
    let closed = |stats: &Value| stats["turns_closed"].as_u64().expect("a count");
    assert_eq!(closed(&after), closed(&before) + 1, "{after}");
    let share = |stats: &Value| stats["unmeasured_share"].as_f64().expect("a share");
    assert!(share(&after) < share(&before), "{before}\n{after}");
}

/// A tool server as the harness runs it.
struct ToolServer {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
}

impl ToolServer {
    fn start(program: &Program) -> ToolServer {
        ToolServer::spawn(program.command(None, &["mcp"]))
    }

    /// The tool server as a command starts it.
    fn spawn(mut command: Command) -> ToolServer {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the tool server starts");
        let input = child.stdin.take().expect("its input");
        let output = BufReader::new(child.stdout.take().expect("its output"));
        ToolServer {
            child,
            input,
            output,
            next: 0,
        }
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let message =
            json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params });
        writeln!(self.input, "{message}").expect("the message is written");
        self.input.flush().expect("flushed");
        let mut line = String::new();
        self.output.read_line(&mut line).expect("an answer");
        let answer: Value = serde_json::from_str(&line).expect("the answer is JSON");
        assert_eq!(answer["id"], self.next, "{answer}");
        assert_eq!(answer["jsonrpc"], "2.0");
        answer
    }

    fn notify(&mut self, method: &str) {
        let message = json!({ "jsonrpc": "2.0", "method": method });
        writeln!(self.input, "{message}").expect("the message is written");
        self.input.flush().expect("flushed");
    }

    fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        let answer = self.ask(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        );
        let result = &answer["result"];
        (
            result["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            result["isError"] == true,
        )
    }
}

impl Drop for ToolServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn r30_2_the_tool_server_lists_the_commands_and_takes_the_session_a_hook_announced() {
    let program = Program::new("tools");
    let mut server = ToolServer::start(&program);
    let hello = server.ask(
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }),
    );
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18", "{hello}");
    assert_eq!(hello["result"]["serverInfo"]["name"], "mem");
    assert!(hello["result"]["capabilities"]["tools"].is_object());
    server.notify("notifications/initialized");
    assert_eq!(server.ask("ping", json!({}))["result"], json!({}));

    let listed = server.ask("tools/list", json!({}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert_eq!(
        names,
        [
            "mem_write",
            "mem_look",
            "mem_search",
            "mem_respond",
            "mem_revise",
            "mem_fade",
            "mem_list",
            "mem_pending",
            "mem_rate",
            "mem_amend",
            "mem_index",
            "mem_idle",
            "mem_scope",
            "mem_merge",
            "mem_why",
            "mem_store",
        ]
    );
    let unknown = server.ask("resources/list", json!({}));
    assert_eq!(unknown["error"]["code"], -32601, "{unknown}");

    // With no session yet a command is exposure only: it works, and
    // belongs to no session.
    let write = json!({
        "kind": "fact",
        "gist": "The ledger queue is drained before a rollback",
        "triggers": [{ "type": "keyword", "pattern": "rollback" }],
    });
    let (text, failed) = server.call("mem_write", write);
    assert!(!failed, "{text}");
    let id = id_of(&text);
    let (text, failed) = server.call("mem_look", json!({ "id": "e999" }));
    assert!(failed && text.contains("unknown_id"), "{text}");
    let (text, failed) = server.call("mem_no_such_tool", json!({}));
    assert!(failed, "{text}");
    let no_turn = program.run(Some("main"), &["close-turn"]);
    assert_eq!(
        no_turn.code, 1,
        "the session has no turn yet: {}",
        no_turn.out
    );

    // The hook that runs before the tool call announces it; the tool
    // server takes the session from the announcement and keeps it.
    let search = json!({ "words": "ledger queue", "mode": "plain" });
    let before = program.hook(
        "pre-tool",
        &hook_input(
            &program,
            "main",
            None,
            json!({
                "hook_event_name": "PreToolUse",
                "tool_name": "mcp__plugin_mem_mem__mem_search",
                "tool_input": search,
                "tool_use_id": "toolu_9",
            }),
        ),
    );
    assert_eq!(before.code, 0);
    assert!(
        before.out.is_empty(),
        "a memory command is no point: {}",
        before.out
    );
    // The arguments arrive in another order than the hook saw them.
    let (text, failed) = server.call(
        "mem_search",
        json!({ "mode": "plain", "words": "ledger queue" }),
    );
    assert!(!failed, "{text}");
    assert!(text.contains(&id), "{text}");
    // The command opened the session's turn: it is the session's now.
    program.run(Some("main"), &["close-turn"]).ok();
    // And the next call, which no hook announced, is the same session's.
    let (text, failed) = server.call("mem_pending", json!({}));
    assert!(!failed, "{text}");
    program.run(Some("main"), &["close-turn"]).ok();
}

#[test]
fn r30_5_before_an_action_the_hook_gives_the_memory_as_context_and_no_decision() {
    let program = Program::new("pretool");
    program
        .run(
            Some("writer"),
            &[
                "write",
                "--kind",
                "caution",
                "--gist",
                "Schema files are generated: edit the template, not the output",
                "--when",
                "editing a schema file",
                "--do",
                "change schema.tmpl and regenerate",
                "--why",
                "hand edits are overwritten by the next build",
                "--trigger",
                "path:**/schema/*.sql",
            ],
        )
        .ok();
    program.run(Some("writer"), &["close-turn"]).ok();

    let edit = json!({ "file_path": "db/schema/ledger.sql", "old_string": "a", "new_string": "b" });
    let tool = json!({
        "hook_event_name": "PreToolUse", "tool_name": "Edit",
        "tool_input": edit, "tool_use_id": "toolu_1",
    });
    let before = program.hook(
        "pre-tool",
        &hook_input(&program, "main", None, tool.clone()),
    );
    assert_eq!(before.code, 0, "{}", before.err);
    let said: Value = serde_json::from_str(&before.out).expect("the hook prints JSON");
    assert_eq!(said["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    let context = said["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("context for the model");
    assert!(context.contains("<memory offered>"), "{context}");
    assert!(context.contains("edit the template"), "{context}");
    // The hook never decides whether the call is made.
    assert!(
        said["hookSpecificOutput"]
            .get("permissionDecision")
            .is_none(),
        "{said}"
    );
    assert!(
        said.get("decision").is_none() && said.get("continue").is_none(),
        "{said}"
    );

    // A memory command typed on a command line is no action: no point, and
    // nothing printed.
    let own = json!({
        "hook_event_name": "PreToolUse", "tool_name": "Bash",
        "tool_input": { "command": "mem respond e1 followed" }, "tool_use_id": "toolu_2",
    });
    let quiet = program.hook("pre-tool", &hook_input(&program, "main", None, own));
    assert_eq!(quiet.code, 0);
    assert!(quiet.out.is_empty(), "{}", quiet.out);
    // The command itself then takes the session the hook announced: it
    // answers in the turn of `main`, with no MEM_SESSION set.
    let answered = program.run(None, &["respond", "e1", "followed"]).ok();
    assert!(answered.contains("<memory reply>"), "{answered}");
    program.run(Some("main"), &["close-turn"]).ok();
}

/// Projects side by side with the stores beside them: the program is run
/// in a project's folder and finds that project's store itself, as it does
/// when `MEM_HOME` names none.
struct Projects {
    top: PathBuf,
    _running: Running,
}

impl Projects {
    fn new(name: &str, projects: &[&str]) -> Projects {
        let running = Running::beside();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let top = std::env::temp_dir().join(format!(
            "mem-projects-{}-{}-{name}-{nanos}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let made = Projects {
            top,
            _running: running,
        };
        for project in projects {
            std::fs::create_dir_all(made.folder(project).join(".git")).expect("a repository");
            std::fs::create_dir_all(made.folder(project).join("src")).expect("a folder");
            made.patient(&made.place(project).entry);
        }
        made.patient(&made.stores().join("common"));
        made.patient(&made.shared());
        made
    }

    /// The shared store, in which each project is a scope.
    fn shared(&self) -> PathBuf {
        self.stores().join(mem::home::SHARED_STORE)
    }

    /// A machine busy with other tests must not make a hook late.
    fn patient(&self, store: &Path) {
        std::fs::create_dir_all(store).expect("the store's folder");
        std::fs::write(
            store.join("config.json"),
            json!({ "hook_deadline": 60_000, "serve_wait": 60_000 }).to_string(),
        )
        .expect("the configuration");
    }

    fn stores(&self) -> PathBuf {
        self.top.join("stores")
    }

    fn folder(&self, project: &str) -> PathBuf {
        self.top.join(project)
    }

    fn place(&self, project: &str) -> mem::home::Place {
        mem::home::Place::at(&self.stores(), &self.folder(project).to_string_lossy())
    }

    fn run_in(&self, folder: &Path, session: Option<&str>, args: &[&str], input: &str) -> Ran {
        let session: Vec<(&str, String)> = session
            .map(|session| ("MEM_SESSION", session.to_owned()))
            .into_iter()
            .collect();
        self.run_env(folder, args, input, &session)
    }

    /// The program, to be run in a folder of a project.
    fn command(&self, folder: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(MEM);
        command
            .args(args)
            .current_dir(folder)
            .env("MEM_STORES", self.stores())
            .env("MEM_MODELS", MODELS)
            .env_remove("MEM_HOME")
            .env_remove("MEM_PROJECT")
            .env_remove("CLAUDE_PROJECT_DIR")
            .env_remove("MEM_SCOPES")
            .env_remove("MEM_AGENT")
            .env_remove("MEM_HOOK_LOG")
            .env_remove("MEM_SESSION");
        command
    }

    /// A run with more in its environment.
    fn run_env(&self, folder: &Path, args: &[&str], input: &str, env: &[(&str, String)]) -> Ran {
        let mut command = self.command(folder, args);
        for (name, value) in env {
            command.env(name, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the program starts");
        child
            .stdin
            .take()
            .expect("the input")
            .write_all(input.as_bytes())
            .expect("the input is written");
        let output = child.wait_with_output().expect("the program ends");
        Ran {
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
            code: output.status.code().unwrap_or(-1),
        }
    }

    fn run(&self, project: &str, session: Option<&str>, args: &[&str]) -> String {
        self.run_in(&self.folder(project), session, args, "").ok()
    }

    /// A turn of a session in a project, and what the memory lists in it.
    fn listed(&self, project: &str, session: &str) -> String {
        self.run(
            project,
            Some(session),
            &["open-turn", "--input-text", "what is known here"],
        );
        self.run(project, Some(session), &["list"])
    }

    fn write_fact(&self, project: &str, session: &str, gist: &str) {
        self.run(
            project,
            Some(session),
            &["write", "--kind", "fact", "--gist", gist],
        );
    }
}

impl Drop for Projects {
    fn drop(&mut self) {
        let mut stores = vec![self.stores().join("common"), self.shared()];
        for folder in ["projects", "alternate"] {
            if let Ok(entries) = std::fs::read_dir(self.stores().join(folder)) {
                stores.extend(entries.flatten().map(|entry| entry.path()));
            }
        }
        for store in &stores {
            let _ = Command::new(MEM)
                .args(["serve", "--stop"])
                .env("MEM_HOME", store)
                .output();
        }
        let until = Instant::now() + Duration::from_secs(5);
        while stores.iter().any(|store| mem::pipe::connect(store).is_ok()) && Instant::now() < until
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.top).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn r31_2_each_project_is_a_scope_of_the_shared_store_and_begins_blank() {
    let projects = Projects::new("apart", &["a", "b"]);
    const IN_A: &str = "Money is kept in whole cents in the ledger";
    const SHARED: &str = "Release notes are written before the tag";

    // What is written in A is not known in B, from the top of B or below it.
    projects.listed("a", "a1");
    projects.write_fact("a", "a1", IN_A);
    assert!(projects.listed("a", "a1").contains(IN_A));
    assert!(!projects.listed("b", "b1").contains(IN_A));
    let below = projects
        .run_in(&projects.folder("a").join("src"), Some("a1"), &["list"], "")
        .ok();
    assert!(below.contains(IN_A), "{below}");
    // One store holds both, and each is a scope of it.
    let said = projects.run("a", None, &["store"]);
    assert!(said.contains("the shared store"), "{said}");
    assert!(said.contains("scope: project/a"), "{said}");
    assert!(said.contains("default stack: project/a"), "{said}");
    assert!(projects.shared().join("shard-0.db").exists());
    assert!(!projects.place("a").entry.join("shard-0.db").exists());
    assert!(!projects.stores().join("common").join("shard-0.db").exists());
    // A command given outside any session is read in the project's scope,
    // and with `--all` in every scope of the store.
    assert!(projects.run("a", None, &["list"]).contains(IN_A));
    assert!(!projects.run("b", None, &["list"]).contains(IN_A));
    assert!(projects.run("b", None, &["list", "--all"]).contains(IN_A));

    // Told to, both load `global`: what one writes there the other knows,
    // and what A kept for itself stays out of it.
    for project in ["a", "b"] {
        let said = projects.run(project, None, &["store", "common"]);
        assert!(said.contains("global"), "{said}");
    }
    projects.listed("a", "a2");
    projects.run(
        "a",
        Some("a2"),
        &[
            "write", "--kind", "fact", "--gist", SHARED, "--scope", "global",
        ],
    );
    let in_b = projects.listed("b", "b2");
    assert!(in_b.contains(SHARED), "{in_b}");
    assert!(!in_b.contains(IN_A), "{in_b}");
    let shown = projects.run("b", Some("b2"), &["scope"]);
    assert!(shown.contains("seat: global+project/b"), "{shown}");
    assert!(shown.contains("  global [full]"), "{shown}");
    // Loading `global` does not move what a project learns out of the
    // project: a write that names no scope stays in the project's own.
    const LATER_IN_A: &str = "The ledger is closed by the fifth of the month";
    projects.write_fact("a", "a2", LATER_IN_A);
    assert!(!projects.listed("b", "b2").contains(LATER_IN_A));

    // Told to stop, A has what it had and not what is global.
    projects.run("a", None, &["store", "project"]);
    let back = projects.listed("a", "a3");
    assert!(back.contains(IN_A), "{back}");
    assert!(back.contains(LATER_IN_A), "{back}");
    assert!(!back.contains(SHARED), "{back}");
    // B was not changed by that, and neither scope lost anything.
    assert!(projects.listed("b", "b3").contains(SHARED));

    let refused = projects.run_in(&projects.folder("a"), None, &["store", "elsewhere"], "");
    assert_eq!(refused.code, 2, "{}", refused.err);
}

#[test]
fn r31_2_a_turn_ends_in_the_store_it_began_in_and_the_next_prompt_moves() {
    let projects = Projects::new("moving", &["a"]);
    let shared = projects.shared();
    let apart = projects.stores().join("alternate").join("apart");
    projects.patient(&apart);
    let input = |event: &str, more: Value| {
        let mut input = json!({
            "session_id": "h1",
            "cwd": projects.folder("a").join("src").to_string_lossy(),
            "hook_event_name": event,
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            input[key] = value.clone();
        }
        input.to_string()
    };
    let hook = |event: &str, name: &str, more: Value| {
        projects
            .run_in(&projects.top, None, &["hook", event], &input(name, more))
            .ok()
    };
    let turns = |store: &Path| -> Value {
        let out = Command::new(MEM)
            .arg("stats")
            .env("MEM_HOME", store)
            .env("MEM_MODELS", MODELS)
            .output()
            .expect("the program runs");
        serde_json::from_slice(&out.stdout).expect("the statistics are JSON")
    };

    // The store process is running before the hook asks: a hook gives up
    // without a word at its deadline, and on a busy machine a cold start
    // can take that long. What this test is about begins after.
    turns(&shared);

    // The prompt opens the turn in the shared store, in the project's
    // scope, found from a folder below the project's.
    hook(
        "prompt",
        "UserPromptSubmit",
        json!({ "prompt": "tidy the ledger" }),
    );
    assert_eq!(
        mem::home::bound(&projects.stores(), "h1"),
        Some(shared.clone())
    );
    let before = turns(&shared);
    assert_eq!(before["by_scope"]["project/a"]["elements"], 0, "{before}");

    // The project is given an alternate store while the turn is open: the
    // turn still ends where it began.
    projects.run("a", None, &["store", "use", "apart"]);
    hook("stop", "Stop", json!({}));
    assert_eq!(
        mem::home::bound(&projects.stores(), "h1"),
        Some(shared.clone())
    );
    let after = turns(&shared);
    assert_ne!(
        before, after,
        "the turn was closed in the store it began in"
    );
    assert!(!apart.join("shard-0.db").exists());

    // The next prompt is in the alternate store, and the session's end
    // forgets where it was.
    hook(
        "prompt",
        "UserPromptSubmit",
        json!({ "prompt": "now the release notes" }),
    );
    assert_eq!(
        mem::home::bound(&projects.stores(), "h1"),
        Some(apart.clone())
    );
    assert!(apart.join("shard-0.db").exists());
    hook("stop", "Stop", json!({}));
    hook("session-end", "SessionEnd", json!({}));
    assert_eq!(mem::home::bound(&projects.stores(), "h1"), None);
}

#[test]
fn r31_12_28_nothing_crosses_between_an_alternate_store_and_the_shared_one() {
    let projects = Projects::new("crossing", &["a", "b"]);
    const KEPT_APART: &str = "The client's ledger closes on the fifth working day";
    const IN_SHARED: &str = "Invoices are numbered by quarter";
    projects.patient(&projects.stores().join("alternate").join("client-x"));

    projects.listed("a", "a1");
    projects.write_fact("a", "a1", IN_SHARED);
    let said = projects.run("a", None, &["store", "use", "client-x"]);
    assert!(said.contains("the alternate store client-x"), "{said}");
    // In the alternate store the project begins with nothing, and is a
    // scope there as it was in the shared store.
    let first = projects.listed("a", "a2");
    assert!(!first.contains(IN_SHARED), "{first}");
    projects.write_fact("a", "a2", KEPT_APART);
    assert!(projects.listed("a", "a2").contains(KEPT_APART));
    let shown = projects.run("a", Some("a2"), &["scope"]);
    assert!(shown.contains("seat: project/a"), "{shown}");
    // No project of the shared store reads it, by any command, with
    // `--all` or without.
    for words in [
        &["list", "--all"][..],
        &["search", "ledger closes", "--all"],
    ] {
        let seen = projects.run("b", None, words);
        assert!(!seen.contains(KEPT_APART), "{seen}");
    }
    // Brought back, the project has what it had in the shared store and
    // nothing of what was kept apart; neither store was changed by the
    // moves.
    projects.run("a", None, &["store", "shared"]);
    let back = projects.listed("a", "a3");
    assert!(back.contains(IN_SHARED), "{back}");
    assert!(!back.contains(KEPT_APART), "{back}");
    projects.run("a", None, &["store", "use", "client-x"]);
    assert!(projects.listed("a", "a4").contains(KEPT_APART));
    // The model's tool may not move a project between stores.
    let refused = projects.run_in(&projects.folder("a"), None, &["store", "use", "a b"], "");
    assert_eq!(refused.code, 2, "{}", refused.err);
}

#[test]
fn r31_2_store_join_brings_a_store_from_before_scopes_in_as_the_projects_scope() {
    let projects = Projects::new("join", &["a", "b", "c", "d"]);
    const OLD_A: &str = "The ledger export is checked against the bank file";
    const OLD_COMMON: &str = "Dates are written year first in every report";
    let stores = projects.stores();
    // A has a store of its own from before scopes, with something in it.
    // C and D were told to use the common store of that time.
    let own = projects.place("a").entry;
    let common = stores.join("common");
    let in_store = |store: &Path, args: &[&str]| -> String {
        let out = Command::new(MEM)
            .args(args)
            .current_dir(&projects.top)
            .env("MEM_HOME", store)
            .env("MEM_MODELS", MODELS)
            .env_remove("MEM_SESSION")
            .env_remove("MEM_SCOPES")
            .output()
            .expect("the program runs");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    for (store, gist) in [(&own, OLD_A), (&common, OLD_COMMON)] {
        in_store(
            store,
            &[
                "write",
                "--kind",
                "fact",
                "--gist",
                gist,
                "--trigger",
                "keyword:ledger",
            ],
        );
        in_store(store, &["serve", "--stop"]);
    }
    let entry = |project: &str, store: &str| {
        let place = projects.place(project);
        std::fs::write(
            place.entry.join("project.json"),
            json!({ "root": place.root, "store": store }).to_string(),
        )
        .expect("the entry");
    };
    entry("a", "project");
    entry("c", "common");
    entry("d", "common");

    // Until it is joined the project goes on using it, in the root.
    let said = projects.run("a", None, &["store"]);
    assert!(said.contains("from before scopes"), "{said}");
    assert!(projects.listed("a", "a1").contains(OLD_A));
    assert!(!projects.listed("b", "b1").contains(OLD_A));
    projects.run("a", Some("a1"), &["close-turn"]);

    // Joined, it is the project's scope of the shared store.
    let joined = projects.run("a", None, &["store", "join"]);
    assert!(
        joined.contains("as the scope project/a: 1 elements"),
        "{joined}"
    );
    assert!(joined.contains("the shared store"), "{joined}");
    let after = projects.listed("a", "a2");
    assert!(after.contains(OLD_A), "{after}");
    let shown = projects.run("a", Some("a2"), &["scope"]);
    assert!(shown.contains("seat: project/a"), "{shown}");
    // Its trigger came with it: the keyword calls it to mind here too.
    let offered = projects
        .run_in(
            &projects.folder("a"),
            Some("a3"),
            &[
                "open-turn",
                "--input-text",
                "reconcile the ledger with the bank",
            ],
            "",
        )
        .ok();
    let _ = offered;
    let point = projects.run("a", Some("a3"), &["point", "prompt"]);
    assert!(point.contains(OLD_A), "{point}");
    // No other project sees it, and the store joined keeps its files.
    assert!(!projects.listed("b", "b2").contains(OLD_A));
    assert!(own.join("shard-0.db").exists());
    assert!(own.join("joined.json").exists());
    // It is not joined twice.
    let again = projects.run_in(&projects.folder("a"), None, &["store", "join"], "");
    assert_eq!(again.code, 2, "{}", again.out);

    // The common store of before becomes `global`, and every project that
    // was told to use it follows without being told again.
    assert!(projects.listed("c", "c1").contains(OLD_COMMON));
    projects.run("c", Some("c1"), &["close-turn"]);
    let joined = projects.run("c", None, &["store", "join"]);
    assert!(
        joined.contains("as the scope global: 1 elements"),
        "{joined}"
    );
    for (project, session) in [("c", "c2"), ("d", "d1")] {
        let seen = projects.listed(project, session);
        assert!(seen.contains(OLD_COMMON), "{project}: {seen}");
        assert!(!seen.contains(OLD_A), "{project}: {seen}");
    }
    assert!(!projects.listed("b", "b3").contains(OLD_COMMON));
    // A project with nothing from before scopes has nothing to join.
    let nothing = projects.run_in(&projects.folder("b"), None, &["store", "join"], "");
    assert_eq!(nothing.code, 2, "{}", nothing.out);
}

#[test]
fn r31_2_a_tool_call_no_session_has_claimed_is_the_projects_and_the_tool_keeps_to_its_forms() {
    let projects = Projects::new("tool-seat", &["a", "b"]);
    const BY_TOOL: &str = "The release branch is cut on a Tuesday";
    let mut server = ToolServer::spawn(projects.command(&projects.folder("a"), &["mcp"]));
    server.ask("initialize", json!({ "protocolVersion": "2025-06-18" }));
    // No hook has announced a session: the call is still one from this
    // project, and what it writes is the project's, not every project's.
    let (text, failed) = server.call("mem_write", json!({ "kind": "fact", "gist": BY_TOOL }));
    assert!(!failed, "{text}");
    let (listed, failed) = server.call("mem_list", json!({}));
    assert!(!failed && listed.contains(BY_TOOL), "{listed}");
    assert!(projects.listed("a", "a1").contains(BY_TOOL));
    assert!(!projects.listed("b", "b1").contains(BY_TOOL));
    let stats: Value =
        serde_json::from_str(&projects.run("a", None, &["stats"])).expect("the statistics");
    assert_eq!(stats["by_scope"]["project/a"]["elements"], 1, "{stats}");
    assert_eq!(stats["by_scope"]["root"]["elements"], 0, "{stats}");
    // Where a call sits is not the model's to say.
    let (text, failed) = server.call(
        "mem_write",
        json!({ "kind": "fact", "gist": "Said to sit in the root", "seat": "root", "stack": [] }),
    );
    assert!(!failed, "{text}");
    let stats: Value =
        serde_json::from_str(&projects.run("a", None, &["stats"])).expect("the statistics");
    assert_eq!(stats["by_scope"]["project/a"]["elements"], 2, "{stats}");
    assert_eq!(stats["by_scope"]["root"]["elements"], 0, "{stats}");

    // The tool shows the scopes and names the stack. Making a scope,
    // describing one, setting a mode and naming a mode are the user's.
    projects.run("a", None, &["scope", "add", "role/law", "--mode", "read"]);
    for refused in [
        json!({ "cmd": "mode", "name": "role/law", "mode": "full" }),
        json!({ "cmd": "add", "name": "role/made-by-the-model" }),
        json!({ "cmd": "about", "name": "role/law", "about": "anything at all" }),
        json!({ "cmd": "use", "names": ["project/a", "role/law:full"] }),
    ] {
        let (text, failed) = server.call("mem_scope", refused.clone());
        assert!(failed && text.contains("bad_argument"), "{refused}: {text}");
    }
    let shown = projects.run("a", None, &["scope"]);
    assert!(!shown.contains("role/made-by-the-model"), "{shown}");
    let (text, failed) = server.call("mem_scope", json!({ "cmd": "show" }));
    assert!(!failed && text.contains("role/law"), "{text}");
}

/// Writes one fact into the store in a folder, from before scopes, and
/// stops its store process.
fn old_store(projects: &Projects, store: &Path, gist: &str) {
    for args in [
        &["write", "--kind", "fact", "--gist", gist][..],
        &["serve", "--stop"],
    ] {
        let out = Command::new(MEM)
            .args(args)
            .current_dir(&projects.top)
            .env("MEM_HOME", store)
            .env("MEM_MODELS", MODELS)
            .env_remove("MEM_SESSION")
            .env_remove("MEM_SCOPES")
            .output()
            .expect("the program runs");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn r31_2_a_store_is_brought_once_and_a_project_brings_both_stores_it_has() {
    let projects = Projects::new("join-both", &["a", "b"]);
    const OLD_A: &str = "The ledger export is checked against the bank file";
    const OLD_COMMON: &str = "Dates are written year first in every report";
    // A had a store of its own and was then told to use the common store:
    // it has both, and neither is joined.
    let place = projects.place("a");
    let own = place.entry.clone();
    let common = projects.stores().join("common");
    old_store(&projects, &own, OLD_A);
    old_store(&projects, &common, OLD_COMMON);
    std::fs::write(
        own.join("project.json"),
        json!({ "root": place.root, "store": "common" }).to_string(),
    )
    .expect("the entry");
    let said = projects.run("a", None, &["store"]);
    assert!(said.contains("uses: the common store"), "{said}");
    assert!(
        said.contains("not joined: a store of this project's own"),
        "{said}"
    );

    // Its own is brought by name while the project stays where it is.
    let joined = projects.run("a", None, &["store", "join", "own"]);
    assert!(
        joined.contains("as the scope project/a: 1 elements"),
        "{joined}"
    );
    assert_eq!(projects.place("a").chosen, mem::home::Chosen::Common);

    // A run that got as far as the join and no further left no note
    // beside the store. Run again, it brings nothing twice: the shared
    // store holds that the join was made.
    std::fs::remove_file(own.join("joined.json")).expect("the note is taken away");
    let again = projects.run("a", None, &["store", "join", "own"]);
    assert!(again.contains("nothing was brought again"), "{again}");
    assert!(again.contains("project/a (1 elements"), "{again}");
    assert!(own.join("joined.json").exists());
    let refused = projects.run_in(&projects.folder("a"), None, &["store", "join", "own"], "");
    assert_eq!(refused.code, 2, "{}", refused.out);
    assert!(refused.err.contains("was joined before"), "{}", refused.err);

    // Then the common store, which the project uses: it follows.
    let joined = projects.run("a", None, &["store", "join"]);
    assert!(
        joined.contains("as the scope global: 1 elements"),
        "{joined}"
    );
    assert_eq!(projects.place("a").chosen, mem::home::Chosen::Shared);
    // Both are here now, each once.
    let seen = projects.listed("a", "a1");
    assert_eq!(seen.matches(OLD_A).count(), 1, "{seen}");
    assert_eq!(seen.matches(OLD_COMMON).count(), 1, "{seen}");
    let all = projects.run("a", Some("a1"), &["list", "--all"]);
    assert_eq!(all.matches(OLD_A).count(), 1, "{all}");
    assert_eq!(all.matches(OLD_COMMON).count(), 1, "{all}");
    // A word that names no store is refused, and so is a store that is
    // not there.
    for word in ["both", "own", "common"] {
        let refused = projects.run_in(&projects.folder("b"), None, &["store", "join", word], "");
        assert_eq!(refused.code, 2, "{word}: {}", refused.out);
    }
}

#[test]
fn r31_2_a_common_store_no_project_uses_any_more_is_joined_by_name() {
    let projects = Projects::new("join-common", &["a"]);
    const OLD_COMMON: &str = "Dates are written year first in every report";
    old_store(&projects, &projects.stores().join("common"), OLD_COMMON);
    // No project says it uses the common store. A plain join does not
    // bring it, and says how it is brought.
    let plain = projects.run_in(&projects.folder("a"), None, &["store", "join"], "");
    assert_eq!(plain.code, 2, "{}", plain.out);
    assert!(plain.err.contains("mem store join common"), "{}", plain.err);
    let joined = projects.run("a", None, &["store", "join", "common"]);
    assert!(
        joined.contains("as the scope global: 1 elements"),
        "{joined}"
    );
    // The project loads `global` only once it is told to.
    assert!(joined.contains("does not load `global`"), "{joined}");
    assert!(!projects.listed("a", "a1").contains(OLD_COMMON));
    projects.run("a", Some("a1"), &["close-turn"]);
    projects.run("a", None, &["store", "common"]);
    assert!(projects.listed("a", "a2").contains(OLD_COMMON));
}

#[test]
fn r31_2_a_store_being_joined_answers_nothing_until_the_join_ends() {
    let program = Program::new("joining");
    program
        .run(
            Some("s1"),
            &[
                "write",
                "--kind",
                "fact",
                "--gist",
                "The ledger is kept in euros",
            ],
        )
        .ok();
    let mut raw = Raw::connect(&program.home());
    raw.send(r#"{"hello":2}"#).expect("a greeting");
    let ask = |raw: &mut Raw, id: &str, op: &str, args: Value| -> Value {
        raw.send(&json!({ "v": 2, "id": id, "op": op, "args": args }).to_string())
            .expect("a reply")
    };
    // The export a join asks for closes the store.
    let export = ask(&mut raw, "j1", "export", json!({ "own": true }));
    let path = export["result"]["path"]
        .as_str()
        .expect("a path")
        .to_owned();
    assert!(Path::new(&path).exists(), "{export}");
    for (id, op, args) in [
        ("j2", "stats", json!({})),
        (
            "j3",
            "write",
            json!({ "kind": "fact", "gist": "Written while the store is closed" }),
        ),
    ] {
        let refused = ask(&mut raw, id, op, args);
        assert_eq!(refused["error"]["code"], "conflict", "{refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("being joined")),
            "{refused}"
        );
    }
    // Another connection is refused as well.
    let other = program.run(Some("s2"), &["stats"]);
    assert_eq!(other.code, 1, "{}", other.out);
    assert!(other.err.contains("being joined"), "{}", other.err);
    // The end of the join opens it again, and nothing was written meanwhile.
    let ended = ask(&mut raw, "j4", "join-end", json!({}));
    assert_eq!(ended["result"]["open"], true, "{ended}");
    assert_eq!(program.stats()["elements"], 1);

    // A join that dies leaves no store closed: the store is closed for
    // the connection that asked for the export, and opens when that
    // connection ends, whether or not it said the join had ended.
    let mut dying = Raw::connect(&program.home());
    dying.send(r#"{"hello":2}"#).expect("a greeting");
    let export = ask(&mut dying, "d1", "export", json!({ "own": true }));
    let _ = std::fs::remove_file(export["result"]["path"].as_str().expect("a path"));
    assert_eq!(program.run(Some("s2"), &["stats"]).code, 1);
    // Another connection that comes and goes opens nothing.
    assert_eq!(program.run(Some("s2"), &["stats"]).code, 1);
    drop(dying);
    let opened = (0..400).any(|_| {
        let open = program.run(Some("s2"), &["stats"]).code == 0;
        if !open {
            std::thread::sleep(Duration::from_millis(25));
        }
        open
    });
    assert!(opened, "the store opened when the connection ended");
    assert_eq!(program.stats()["elements"], 1);
}

#[test]
fn r31_2_a_command_of_no_session_sits_in_the_projects_stack_and_a_name_that_is_no_scope_is_left_out()
 {
    let projects = Projects::new("seat-first", &["a"]);
    let folder = projects.folder("a");
    let in_scope = |name: &str| -> u64 {
        let stats: Value =
            serde_json::from_str(&projects.run("a", None, &["stats"])).expect("the statistics");
        stats["by_scope"][name]["elements"].as_u64().unwrap_or(0)
    };
    // The project's stack names a scope before it is made, which is
    // allowed: a session leaves it out. So does a command of no session,
    // which sits in the next that is a scope.
    projects.run(
        "a",
        None,
        &["scope", "default", "role/reviewer", "project/a"],
    );
    projects.run("a", None, &["list"]);
    projects.run(
        "a",
        None,
        &[
            "write",
            "--kind",
            "fact",
            "--gist",
            "The ledger is closed on the last working day",
        ],
    );
    assert_eq!(in_scope("project/a"), 1);
    assert_eq!(in_scope("root"), 0);
    // And the scope that was missing can be made from here.
    projects.run("a", None, &["scope", "add", "role/reviewer"]);
    // What the environment names is what a session loads. Where a
    // command of no session sits is the project's to say: the first
    // scope of its stack, now that there is one.
    let ran = projects.run_env(
        &folder,
        &[
            "write",
            "--kind",
            "fact",
            "--gist",
            "Reviews are signed by two people",
        ],
        "",
        &[("MEM_SCOPES", "global".to_owned())],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(in_scope("role/reviewer"), 1);
    assert_eq!(in_scope("global"), 0);
    assert_eq!(in_scope("root"), 0);
}

#[test]
fn r31_2_nothing_is_done_for_a_project_whose_file_cannot_be_read_and_the_file_is_left() {
    let projects = Projects::new("spoiled", &["a"]);
    let folder = projects.folder("a");
    const FACT: &str = "The archive is rebuilt from the ledger each night";
    // The project keeps its data apart, in an alternate store. Its file
    // is what says so.
    projects.run("a", None, &["store", "use", "apart"]);
    projects.write_fact("a", "a1", FACT);
    let log = projects.top.join("hook.log");
    let hook = |event: &str, name: &str, more: Value| {
        let mut input = json!({
            "session_id": "h1",
            "cwd": folder.to_string_lossy(),
            "hook_event_name": name,
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            input[key] = value.clone();
        }
        projects.run_env(
            &folder,
            &["hook", event],
            &input.to_string(),
            &[("MEM_HOOK_LOG", log.to_string_lossy().into_owned())],
        )
    };
    // A session's hooks are bound to the store of its prompt.
    let prompt = json!({ "prompt": "what is known here" });
    assert_eq!(hook("prompt", "UserPromptSubmit", prompt.clone()).code, 0);
    let _ = std::fs::remove_file(&log);
    let mut server = ToolServer::spawn(projects.command(&folder, &["mcp"]));
    server.ask("initialize", json!({ "protocolVersion": "2025-06-18" }));
    let (listed, failed) = server.call("mem_list", json!({}));
    assert!(!failed && listed.contains(FACT), "{listed}");

    let file = projects.place("a").file();
    let good = std::fs::read_to_string(&file).expect("the project's file");
    const SPOILED: &str = "{ \"store\": \"alternate/apart\", }";
    std::fs::write(&file, SPOILED).expect("the file is spoiled");
    let shared_before: Vec<_> = std::fs::read_dir(projects.shared())
        .expect("the shared store's folder")
        .flatten()
        .map(|entry| entry.file_name())
        .collect();

    // A command says what is wrong and does nothing.
    let ran = projects.run_in(&folder, None, &["list"], "");
    assert_ne!(ran.code, 0, "{}", ran.out);
    assert!(ran.err.contains("project.json"), "{}", ran.err);
    // A hook is silent, for a session bound to a store as for a new one,
    // and the log says why.
    for (event, name, more) in [
        ("prompt", "UserPromptSubmit", prompt.clone()),
        (
            "pre-tool",
            "PreToolUse",
            json!({ "tool_name": "Bash", "tool_input": { "command": "ls" } }),
        ),
    ] {
        let ran = hook(event, name, more);
        assert_eq!(ran.code, 0, "{}", ran.err);
        assert!(ran.out.is_empty(), "{event}: {}", ran.out);
        let logged = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            logged.contains(event) && logged.contains("project.json"),
            "{event}: {logged}"
        );
        let _ = std::fs::remove_file(&log);
    }
    // A tool server started before the file was spoiled answers nothing
    // as if the project had no settings.
    let (text, failed) = server.call("mem_list", json!({}));
    assert!(failed && text.contains("project.json"), "{text}");
    let (text, failed) = server.call(
        "mem_write",
        json!({ "kind": "fact", "gist": "Written while the file is spoiled" }),
    );
    assert!(failed && text.contains("project.json"), "{text}");
    // The file is as it was left, and nothing of the project has gone to
    // the shared store.
    assert_eq!(std::fs::read_to_string(&file).expect("the file"), SPOILED);
    let shared_after: Vec<_> = std::fs::read_dir(projects.shared())
        .expect("the shared store's folder")
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    assert_eq!(shared_after, shared_before);
    // Put right, the project is where it was, with what it had.
    std::fs::write(&file, good).expect("the file is put right");
    let listed = projects.listed("a", "a2");
    assert!(listed.contains(FACT), "{listed}");
    assert!(
        !listed.contains("Written while the file is spoiled"),
        "{listed}"
    );
}

#[test]
fn r32_2_the_end_of_a_driven_session_makes_no_pass_of_its_own_where_a_command_is_set() {
    let program = Program::with_config(
        "idle-driven",
        json!({ "n_round": 1, "idle_command": "mem export \"driven.jsonl\"" }),
    );
    let session = "s-driven";
    program
        .run(
            Some(session),
            &["open-turn", "--input-text", "sort the ledger"],
        )
        .ok();
    program.run(Some(session), &["rate", "usual"]).ok();
    program.run(Some(session), &["close-turn"]).ok();
    let due = || program.run(None, &["idle", "due"]).ok();
    assert!(due().contains("due: true"), "{}", due());
    // The session a driven pass ran in ends. The command is not started,
    // and no pass without a model is made in its place: the pass that is
    // due stays due.
    let input = hook_input(&program, session, None, json!({}));
    let mut child = program
        .command(None, &["hook", "session-end"])
        .env("MEM_IDLE_DRIVER", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the hook starts");
    child
        .stdin
        .take()
        .expect("the input")
        .write_all(input.to_string().as_bytes())
        .expect("the input is written");
    assert!(
        child
            .wait_with_output()
            .expect("the hook ends")
            .status
            .success()
    );
    assert!(!appears(
        &program.work().join("driven.jsonl"),
        Duration::from_millis(1500)
    ));
    assert!(due().contains("due: true"), "{}", due());
}

#[test]
fn r31_2_the_hook_names_the_stack_the_environment_the_agent_and_the_project_give() {
    let projects = Projects::new("stack", &["a"]);
    let log = projects.top.join("hook.log");
    projects.run(
        "a",
        None,
        &[
            "scope",
            "add",
            "role/reviewer",
            "Reviewing changes before they merge",
        ],
    );
    projects.run(
        "a",
        None,
        &[
            "scope",
            "add",
            "identity/kestrel",
            "Habits of the agent named kestrel",
            "--mode",
            "read",
        ],
    );
    let said = projects.run("a", None, &["scope", "agent", "reviewer", "role/reviewer"]);
    assert!(
        said.contains("agent reviewer loads first: role/reviewer"),
        "{said}"
    );
    let prompt = |session: &str, agent: Option<&str>, scopes: Option<&str>| {
        let mut input = json!({
            "session_id": session,
            "cwd": projects.folder("a").to_string_lossy(),
            "hook_event_name": "UserPromptSubmit",
            "prompt": "look over the ledger change",
        });
        if let Some(agent) = agent {
            input["agent_type"] = json!(agent);
        }
        let mut env = vec![("MEM_HOOK_LOG", log.to_string_lossy().into_owned())];
        if let Some(scopes) = scopes {
            env.push(("MEM_SCOPES", scopes.to_owned()));
        }
        projects
            .run_env(&projects.top, &["hook", "prompt"], &input.to_string(), &env)
            .ok();
    };
    // No agent, nothing in the environment: the project's scope alone.
    prompt("plain", None, None);
    let plain = projects.run("a", Some("plain"), &["scope"]);
    assert!(plain.contains("seat: project/a\n"), "{plain}");
    // The agent the harness reports loads what the project says it does,
    // before the project's own stack: the seat is the two together.
    prompt("reviewer", Some("reviewer"), None);
    let reviewer = projects.run("a", Some("reviewer"), &["scope"]);
    assert!(
        reviewer.contains("seat: project/a+role/reviewer"),
        "{reviewer}"
    );
    assert!(
        reviewer.contains("stack: role/reviewer, project/a"),
        "{reviewer}"
    );
    // The environment comes first of all. A scope named `read` is held
    // so, and a name that is no scope is left out: the log says so and
    // nothing fails.
    prompt(
        "named",
        Some("reviewer"),
        Some("identity/kestrel, role/missing"),
    );
    let named = projects.run("a", Some("named"), &["scope"]);
    assert!(
        named.contains("stack: identity/kestrel, role/reviewer, project/a"),
        "{named}"
    );
    assert!(named.contains("  identity/kestrel [read]"), "{named}");
    let logged = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(logged.contains("role/missing"), "{logged}");

    // `scope use` names the session's stack from its next prompt, and it
    // holds for the session whatever the hook gives after that.
    let used = projects.run("a", Some("plain"), &["scope", "use", "role/reviewer"]);
    assert!(used.contains("role/reviewer"), "{used}");
    for _ in 0..2 {
        prompt("plain", None, None);
        let own = projects.run("a", Some("plain"), &["scope"]);
        assert!(own.contains("seat: role/reviewer"), "{own}");
    }
    // With no name the stack is the project's again.
    projects.run("a", Some("plain"), &["scope", "use"]);
    prompt("plain", None, None);
    let back = projects.run("a", Some("plain"), &["scope"]);
    assert!(back.contains("seat: project/a\n"), "{back}");
}

#[test]
fn r32_1_a_call_that_failed_and_was_then_done_marks_the_turn_and_merge_and_why_answer() {
    let projects = Projects::new("episode", &["a"]);
    let hook = |event: &str, name: &str, more: Value| {
        let mut input = json!({
            "session_id": "h1",
            "cwd": projects.folder("a").to_string_lossy(),
            "hook_event_name": name,
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            input[key] = value.clone();
        }
        projects
            .run_in(&projects.top, None, &["hook", event], &input.to_string())
            .ok()
    };
    let stats = || -> Value {
        serde_json::from_str(&projects.run("a", None, &["stats"])).expect("the statistics")
    };
    hook(
        "prompt",
        "UserPromptSubmit",
        json!({ "prompt": "build the ledger export" }),
    );
    let call = |id: &str| json!({ "tool_name": "Bash", "tool_input": { "command": "make export" }, "tool_use_id": id });
    hook("pre-tool", "PreToolUse", call("c1"));
    hook("post-tool-failure", "PostToolUseFailure", call("c1"));
    hook("pre-tool", "PreToolUse", call("c2"));
    hook("post-tool", "PostToolUse", call("c2"));
    hook("stop", "Stop", json!({}));
    let after = stats();
    assert_eq!(
        after["episodes"]["by_mark"]["failed_then_done"], 1,
        "{after}"
    );
    assert_eq!(after["episodes"]["unreviewed"], 1, "{after}");
    // A turn in which nothing failed takes no such mark.
    hook(
        "prompt",
        "UserPromptSubmit",
        json!({ "prompt": "and the import" }),
    );
    hook("pre-tool", "PreToolUse", call("c3"));
    hook("post-tool", "PostToolUse", call("c3"));
    hook("stop", "Stop", json!({}));
    assert_eq!(stats()["episodes"]["by_mark"]["failed_then_done"], 1);

    // Two elements that say the same thing are folded into one, and the
    // id that was dropped still finds it.
    let id_of = |out: &str| -> String {
        out.lines()
            .find_map(|line| line.strip_prefix("id: "))
            .expect("an id")
            .to_owned()
    };
    let write = |gist: &str| {
        id_of(&projects.run(
            "a",
            Some("h1"),
            &[
                "write",
                "--kind",
                "fact",
                "--gist",
                gist,
                "--trigger",
                "keyword:export",
            ],
        ))
    };
    hook(
        "prompt",
        "UserPromptSubmit",
        json!({ "prompt": "note what we learned" }),
    );
    let keep = write("The export runs after the nightly close");
    let drop = write("Run the export only once the nightly close is done");
    let merged = projects.run("a", Some("h1"), &["merge", &keep, &drop]);
    assert!(merged.contains(&keep), "{merged}");
    let listed = projects.run("a", Some("h1"), &["list"]);
    assert!(listed.contains("after the nightly close"), "{listed}");
    assert!(!listed.contains("only once the nightly close"), "{listed}");
    let looked = projects.run("a", Some("h1"), &["look", &drop]);
    assert!(looked.contains("after the nightly close"), "{looked}");
    // `why` says where an element stands and changes nothing.
    let before = stats();
    let why = projects.run("a", Some("h1"), &["why", &keep]);
    assert!(why.contains("<memory why"), "{why}");
    assert!(why.contains("project/a"), "{why}");
    assert_eq!(before["elements"], stats()["elements"]);
    hook("stop", "Stop", json!({}));
}

// ----- section 32.2: the packaged driver of the idle pass -----

/// Waits for a file to be there; gives whether it came.
fn appears(path: &Path, within: Duration) -> bool {
    let until = Instant::now() + within;
    while Instant::now() < until {
        if path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    path.exists()
}

#[test]
fn r32_2_the_idle_driver_runs_a_harness_only_when_a_pass_is_due_and_never_from_a_driven_pass() {
    // A round is one turn here, so that one turn's work makes a pass due.
    let program = Program::with_config("drive", json!({ "n_round": 1 }));
    let drive = |harness: &[&str]| {
        let mut args = vec!["idle", "drive", "--"];
        args.extend_from_slice(harness);
        program.run(None, &args)
    };
    // The program itself stands in for the harness: with `version` it
    // prints one line whatever is added to its arguments.
    let harness = [MEM, "version"];
    let said = format!("mem {}", env!("CARGO_PKG_VERSION"));

    // No round has closed: no pass is due, and no harness is run.
    let ran = drive(&harness);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(ran.out.contains("no idle pass is due"), "{}", ran.out);
    assert!(!ran.out.contains(&said), "{}", ran.out);
    assert!(
        program
            .run(None, &["idle", "due"])
            .ok()
            .contains("due: false")
    );

    // A session works and stops: its round closes, and a pass is due.
    let session = "s-drive";
    let work = |input: &str| {
        program
            .run(Some(session), &["open-turn", "--input-text", input])
            .ok();
        program.run(Some(session), &["rate", "usual"]).ok();
        program.run(Some(session), &["close-turn"]).ok();
    };
    work("work");
    assert!(
        program
            .run(None, &["idle", "due"])
            .ok()
            .contains("due: true")
    );

    // From inside a driven pass the driver does nothing: here the harness
    // is the driver itself, and what it would have run never runs.
    let ran = drive(&[MEM, "idle", "drive", "--", MEM, "version"]);
    assert_eq!((ran.code, ran.out.trim()), (0, ""), "{}", ran.err);

    // Due: the harness is run, with the prompt as its last argument.
    let ran = drive(&harness);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(ran.out.contains(&said), "{}", ran.out);

    // A harness that leaves its pass open has it ended for it, so that
    // the next pass can start.
    let ran = drive(&[MEM, "idle", "begin"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(ran.out.contains("pass: i"), "{}", ran.out);
    let after = program.run(None, &["idle", "due"]).ok();
    assert!(after.contains("due: false"), "{after}");
    assert!(!after.contains("already open"), "{after}");

    // A harness that cannot be started is said, and is an error of the
    // driver's and nobody else's.
    work("more work");
    let ran = drive(&["no-such-program-for-the-idle-pass"]);
    assert_eq!(ran.code, 1);
    assert!(ran.err.contains("could not be started"), "{}", ran.err);
    // The words after `drive` are two dashes and a program.
    assert_eq!(program.run(None, &["idle", "drive", "runner"]).code, 2);
    assert_eq!(program.run(None, &["idle", "drive", "--"]).code, 2);
}

#[test]
fn r32_2_the_end_of_a_session_starts_the_idle_command_in_its_folder_unless_it_was_a_driven_pass() {
    // A command whose first word is `mem` is run by the program itself:
    // here it writes an export where the session worked.
    let name = "idle export.jsonl";
    let program = Program::with_config(
        "idle-command",
        json!({ "idle_command": format!("mem export \"{name}\"") }),
    );
    let written = program.work().join(name);
    let end = |session: &str, driven: bool| {
        let input = hook_input(&program, session, None, json!({}));
        let mut command = program.command(None, &["hook", "session-end"]);
        if driven {
            command.env("MEM_IDLE_DRIVER", "1");
        } else {
            command.env_remove("MEM_IDLE_DRIVER");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the hook starts");
        child
            .stdin
            .take()
            .expect("the input")
            .write_all(input.to_string().as_bytes())
            .expect("the input is written");
        let output = child.wait_with_output().expect("the hook ends");
        assert!(output.status.success());
        assert!(
            output.stdout.is_empty(),
            "a hook for the end of a session prints nothing"
        );
    };
    // The end of a session that was itself a driven pass starts nothing.
    end("s-driven", true);
    assert!(!appears(&written, Duration::from_millis(1500)));
    // The end of any other session starts the command, in its folder.
    end("s-plain", false);
    assert!(appears(&written, Duration::from_secs(60)));

    // Any other command is the system shell's, run in the same folder.
    let shell = Program::with_config(
        "idle-shell",
        json!({ "idle_command": "echo started> marker.txt" }),
    );
    let input = hook_input(&shell, "s-shell", None, json!({}));
    assert_eq!(shell.hook("session-end", &input).code, 0);
    assert!(appears(
        &shell.work().join("marker.txt"),
        Duration::from_secs(60)
    ));

    // A hook whose deadline passes before the store process has answered
    // (a busy machine) still starts the command: the command waits for
    // the store itself.
    let hurried = Program::with_config(
        "idle-hurried",
        json!({ "idle_command": "echo started> marker.txt", "hook_deadline": 1 }),
    );
    let input = hook_input(&hurried, "s-hurried", None, json!({}));
    assert_eq!(hurried.hook("session-end", &input).code, 0);
    assert!(appears(
        &hurried.work().join("marker.txt"),
        Duration::from_secs(60)
    ));
    // A command with a quoted path in it reaches the shell as it is
    // written: the program it names lies in a folder with a space.
    let quoted = Program::new("idle-quoted");
    let tools = quoted.work().join("tools dir");
    std::fs::create_dir_all(&tools).expect("a folder with a space");
    let command = if cfg!(windows) {
        let script = tools.join("idle.cmd");
        std::fs::write(&script, "@echo started %1> \"%~dp0marker.txt\"\r\n").expect("a script");
        format!("\"{}\" quiet", script.display())
    } else {
        let script = tools.join("idle.sh");
        std::fs::write(
            &script,
            "echo started $1 > \"$(dirname \"$0\")/marker.txt\"\n",
        )
        .expect("a script");
        format!("sh \"{}\" quiet", script.display())
    };
    std::fs::write(
        quoted.home().join("config.json"),
        json!({ "idle_command": command, "hook_deadline": 60_000, "serve_wait": 60_000 })
            .to_string(),
    )
    .expect("the configuration");
    let input = hook_input(&quoted, "s-quoted", None, json!({}));
    assert_eq!(quoted.hook("session-end", &input).code, 0);
    assert!(appears(&tools.join("marker.txt"), Duration::from_secs(60)));
    let said = std::fs::read_to_string(tools.join("marker.txt")).unwrap_or_default();
    assert!(said.contains("started quiet"), "{said}");

    // And a sub-agent's end is not the session's: it starts nothing.
    let sub = Program::with_config(
        "idle-sub",
        json!({ "idle_command": "echo started> marker.txt" }),
    );
    let input = hook_input(&sub, "s-sub", None, json!({ "agent_id": "a1" }));
    assert_eq!(sub.hook("session-end", &input).code, 0);
    assert!(!appears(
        &sub.work().join("marker.txt"),
        Duration::from_millis(1500)
    ));
}

#[test]
fn r30_2_a_tool_call_is_claimed_as_the_hook_announced_it_whatever_it_carried() {
    let program = Program::new("claim-as-given");
    program
        .run(
            Some("writer"),
            &[
                "write",
                "--kind",
                "fact",
                "--gist",
                "The ledger queue is drained before a rollback",
            ],
        )
        .ok();
    let mut server = ToolServer::start(&program);
    server.ask("initialize", json!({ "protocolVersion": "2025-06-18" }));
    // The call carries a key that is the client's to give. The hook
    // announces it as the harness gave it; the tool server claims it the
    // same way and only then takes the key away.
    let search = json!({ "words": "ledger queue", "mode": "plain", "seat": "root" });
    let before = program.hook(
        "pre-tool",
        &hook_input(
            &program,
            "main",
            None,
            json!({
                "hook_event_name": "PreToolUse",
                "tool_name": "mcp__plugin_mem_mem__mem_search",
                "tool_input": search,
                "tool_use_id": "toolu_1",
            }),
        ),
    );
    assert_eq!(before.code, 0);
    let (text, failed) = server.call("mem_search", search);
    assert!(!failed, "{text}");
    // The command opened the session's turn: the call was the session's.
    program.run(Some("main"), &["close-turn"]).ok();
}

/// The ids a block of the memory names, in the order it names them.
fn offered_ids(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|word| {
            word.len() > 1 && word.starts_with('e') && word[1..].chars().all(|c| c.is_ascii_digit())
        })
        .map(str::to_owned)
        .collect()
}

/// One session of the crowd: turns from prompt to stop, each with answers
/// to what was offered, an action, and the hooks about them all at once.
/// Gives every call of a tool that failed, and how many answers were
/// taken.
fn crowded_session(program: &Program, name: &str, turns: usize) -> (Vec<String>, usize) {
    let mut failures = Vec::new();
    let mut answered = 0;
    let mut server = ToolServer::start(program);
    server.ask(
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }),
    );
    server.notify("notifications/initialized");
    let transcript = program.root.join(format!("transcript-{name}.jsonl"));
    let mut text = TranscriptText::new();
    std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
    for turn in 0..turns {
        let said = format!("deploy the billing service, {name} {turn}");
        let prompt = program.hook(
            "prompt",
            &hook_input(
                program,
                name,
                Some(&transcript),
                json!({ "hook_event_name": "UserPromptSubmit", "prompt": said }),
            ),
        );
        if prompt.code != 0 {
            failures.push(format!("{name} {turn} prompt: {}", prompt.err));
        }
        let ids: Vec<String> = offered_ids(&prompt.out).into_iter().take(3).collect();
        // One reply of the model: it thinks, answers each element and acts.
        let head = ReplyHead::new(&format!("msg_{name}_{turn}"), 400, 500);
        text.input(&said)
            .thinking(&head, &format!("Weighing {}.", ids.join(", ")));
        let mut calls: Vec<Value> = Vec::new();
        for (n, id) in ids.iter().enumerate() {
            let use_id = format!("toolu_{name}_{turn}_{n}");
            let input = json!({ "id": id, "response": "note", "note": format!("{name} {turn}") });
            text.call(
                &head,
                &use_id,
                "mcp__plugin_mem_mem__mem_respond",
                input.clone(),
            );
            calls.push(json!({
                "tool_name": "mcp__plugin_mem_mem__mem_respond",
                "tool_input": input, "tool_use_id": use_id,
            }));
        }
        let use_id = format!("toolu_{name}_{turn}_act");
        let act = json!({ "command": format!("ls {name} {turn}") });
        text.call(&head, &use_id, "Bash", act.clone());
        calls.push(json!({ "tool_name": "Bash", "tool_input": act, "tool_use_id": use_id }));
        std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
        // The harness runs the hooks of one reply's calls side by side.
        let hooks = |event: &str, harness: &str| {
            std::thread::scope(|scope| {
                for call in &calls {
                    let mut more = call.clone();
                    more["hook_event_name"] = json!(harness);
                    let input = hook_input(program, name, Some(&transcript), more);
                    scope.spawn(move || {
                        let ran = program.hook(event, &input);
                        assert_eq!(ran.code, 0, "{}", ran.err);
                    });
                }
            });
        };
        hooks("pre-tool", "PreToolUse");
        for call in &calls {
            if call["tool_name"] == "Bash" {
                continue;
            }
            let (answer, failed) = server.call("mem_respond", call["tool_input"].clone());
            if failed {
                failures.push(format!(
                    "{name} {turn} {}: {answer}",
                    call["tool_input"]["id"]
                ));
            } else {
                assert!(answer.contains("recorded"), "{answer}");
                answered += 1;
            }
        }
        for call in &calls {
            text.result(call["tool_use_id"].as_str().expect("an id"), "done");
        }
        std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
        hooks("post-tool", "PostToolUse");
        let last = ReplyHead::new(&format!("msg_{name}_{turn}_end"), 60, 80);
        text.thinking(&last, "Done.").text(&last, "Deployed.");
        std::fs::write(&transcript, text.as_bytes()).expect("the transcript");
        let stop = program.hook(
            "stop",
            &hook_input(
                program,
                name,
                Some(&transcript),
                json!({ "hook_event_name": "Stop" }),
            ),
        );
        if stop.code != 0 {
            failures.push(format!("{name} {turn} stop: {}", stop.err));
        }
    }
    (failures, answered)
}

#[test]
fn r22_1_3_no_conflict_reaches_a_model_whose_hooks_and_tools_meet_those_of_other_sessions() {
    // Four sessions at once fill the machine: no other test runs meanwhile.
    let program = Program::alone("crowd");
    for n in 0..6 {
        program
            .run(
                Some("writer"),
                &[
                    "write",
                    "--kind",
                    "fact",
                    "--gist",
                    &format!("the billing service is deployed from runbook {n}"),
                    "--trigger",
                    "keyword:deploy",
                ],
            )
            .ok();
    }
    program.run(Some("writer"), &["close-turn"]).ok();
    let names = ["ada", "bo", "cy", "di"];
    let ran: Vec<(Vec<String>, usize)> = std::thread::scope(|scope| {
        let sessions: Vec<_> = names
            .iter()
            .map(|name| {
                let program = &program;
                scope.spawn(move || crowded_session(program, name, 6))
            })
            .collect();
        sessions
            .into_iter()
            .map(|session| session.join().expect("a session of the crowd"))
            .collect()
    });
    let failures: Vec<&String> = ran.iter().flat_map(|(failures, _)| failures).collect();
    assert!(failures.is_empty(), "{failures:#?}");
    // Every session answered what it was offered, in every turn.
    for ((_, answered), name) in ran.iter().zip(names) {
        assert!(*answered >= 6, "{name} answered {answered}");
    }
    // Writers met, lost conflicts and were run again; nobody was told.
    let stats = program.stats();
    assert_eq!(stats["process"]["conflicts_answered"], 0, "{stats}");
    let lost: u64 = stats["process"]["shards"]
        .as_array()
        .expect("the shards")
        .iter()
        .filter_map(|shard| shard["conflicts"].as_u64())
        .sum();
    assert!(lost > 0, "the sessions never met: {stats}");
}

#[test]
fn r14_1_an_answer_is_shown_to_look_back_at_and_judged_through_the_program() {
    let program = Program::with_config("lookback", json!({ "n_round": 2 }));
    let session = Some("s1");
    // Written by no session: no turn is opened for it.
    let id = id_of(
        &program
            .run(
                None,
                &[
                    "write",
                    "--kind",
                    "procedure",
                    "--gist",
                    "Deploy billing only after the migration check passes",
                    "--do",
                    "run the migration check first",
                    "--why",
                    "a failed migration took billing down",
                    "--trigger",
                    "keyword:deploy",
                    "--trigger",
                    "tool:Deploy",
                ],
            )
            .ok(),
    );

    // The first turn of the round: offered, set aside as having no
    // bearing, and then the very tool its own trigger names is used.
    program
        .run(
            session,
            &["open-turn", "--input-text", "please deploy billing now"],
        )
        .ok();
    let offered = program.run(session, &["point", "prompt"]).ok();
    assert!(offered.contains(&id), "{offered}");
    assert!(
        offered.contains("fade it with mem_fade"),
        "the instruction names the fade tool: {offered}"
    );
    assert!(!offered.contains("<memory answers>"), "{offered}");
    program
        .run(session, &["respond", &id, "not_applicable"])
        .ok();
    program.run(session, &["point", "action", "Deploy"]).ok();
    program.run(session, &["acted", "Deploy"]).ok();
    program.run(session, &["close-turn"]).ok();

    // The turn that completes the round: the answer comes back to be
    // looked at, before the rating question, with why it is doubted.
    program
        .run(
            session,
            &["open-turn", "--input-text", "and now the reports"],
        )
        .ok();
    let asked = program.run(session, &["point", "prompt"]).ok();
    let answers = asked
        .find("<memory answers>")
        .unwrap_or_else(|| panic!("answers to look back at: {asked}"));
    assert!(answers < asked.find("<memory rate>").unwrap(), "{asked}");
    assert!(
        asked.contains(&format!("{id} t1 procedure: Deploy billing only after the migration check passes | you answered not_applicable; after it, in that turn, you used Deploy on what its own trigger names")),
        "{asked}"
    );

    // A judgment with no word on why is refused; with one it is taken,
    // by place on the command line.
    let bare = program.run(session, &["amend", &id, "declined"]);
    assert_ne!(bare.code, 0, "a note is asked for: {}", bare.out);
    let judged = program
        .run(
            session,
            &[
                "amend", &id, "declined", "I", "deployed", "without", "the", "check", "--turn",
                "t1",
            ],
        )
        .ok();
    assert!(
        judged.contains(&format!(
            "{id} in t1 is now \"declined\", where it was \"not_applicable\""
        )),
        "{judged}"
    );
    program.run(session, &["rate", "usual"]).ok();
    program.run(session, &["close-turn"]).ok();

    // What was shown and what became of it is in the figures.
    let stats = program.stats();
    let seat = &stats["measurement"][0];
    assert_eq!(seat["answers_shown"], 1, "{stats}");
    assert_eq!(seat["answers_changed"], 1, "{stats}");
    assert_eq!(seat["answers_stood"], 0, "{stats}");
}

#[test]
fn r14_1_a_pattern_of_clearing_is_warned_of_and_answered_in_one_call_through_the_program() {
    let program = Program::with_config("pattern", json!({ "n_round": 4 }));
    let session = Some("s1");
    let ids: Vec<String> = ["staging", "invoices", "backups"]
        .iter()
        .map(|what| {
            id_of(
                &program
                    .run(
                        None,
                        &[
                            "write",
                            "--kind",
                            "caution",
                            "--gist",
                            &format!("The {what} job must not run during the nightly export"),
                            "--do",
                            "check the export window first",
                            "--why",
                            "an export was corrupted once",
                            "--trigger",
                            "keyword:export",
                        ],
                    )
                    .ok(),
            )
        })
        .collect();
    let all = ids.join(",");

    // Three turns: each time the three are cleared together by one answer.
    for n in 1..=3 {
        program
            .run(
                session,
                &[
                    "open-turn",
                    "--input-text",
                    &format!("tidy the notes, part {n}"),
                ],
            )
            .ok();
        program.run(session, &["point", "prompt"]).ok();
        let cleared = program
            .run(session, &["respond", &all, "not_applicable"])
            .ok();
        assert!(!cleared.contains("no rest"), "{cleared}");
        program.run(session, &["close-turn"]).ok();
    }

    // The turn that completes the round: one warning names the three.
    program
        .run(
            session,
            &["open-turn", "--input-text", "tidy the notes, part 4"],
        )
        .ok();
    let asked = program.run(session, &["point", "prompt"]).ok();
    assert!(
        asked.contains(&format!(
            "a pattern in your answers looks like clearing, not answering: {} were answered not_applicable or note together, each 3 times running or more",
            ids.join(", ")
        )),
        "{asked}"
    );
    // Cleared together again with nothing done about it: no rest, and the
    // reply says so in one line.
    let again = program
        .run(session, &["respond", &all, "not_applicable"])
        .ok();
    assert!(
        again.contains(&format!(
            "{} set aside together again after the memory doubted that; this answer gives them no rest",
            ids.join(", ")
        )),
        "{again}"
    );

    // Two are judged by one call, one answer and a note for each; the
    // third is faded with the first, by one call.
    let item = |id: &str, note: &str| {
        json!({
            "id": id,
            "turn": "t3",
            "note": note,
            "when": "when a job is scheduled against the export window",
        })
        .to_string()
    };
    let judged = program
        .run(
            session,
            &[
                "amend",
                "--response",
                "not_applicable",
                "--item",
                &item(&ids[0], "tidying notes starts no staging job"),
                "--item",
                &item(&ids[1], "no invoices were touched"),
            ],
        )
        .ok();
    for id in &ids[..2] {
        assert!(
            judged.contains(&format!("\"not_applicable\" stands for {id} in t3")),
            "{judged}"
        );
    }
    let faded = program
        .run(session, &["fade", &format!("{},{}", ids[2], ids[0])])
        .ok();
    assert!(
        faded.contains(&format!("{} faded:", ids[2]))
            && faded.contains(&format!("{} faded:", ids[0])),
        "{faded}"
    );
    program.run(session, &["rate", "usual"]).ok();
    program.run(session, &["close-turn"]).ok();

    let stats = program.stats();
    let seat = &stats["measurement"][0];
    assert_eq!(seat["pattern_named"], 3, "{stats}");
    assert_eq!(seat["answers_unrested"], 3, "{stats}");
    assert_eq!(seat["answers_stood"], 2, "{stats}");
    assert_eq!(seat["answers_given"], 12, "{stats}");
    assert_eq!(seat["answers_not_applicable"], 12, "{stats}");
    // What the memory cost in calls, and what was lost on the way.
    assert_eq!(seat["work_calls"], 0, "{stats}");
    assert!(
        seat["memory_calls"].as_u64().is_some_and(|n| n > 0),
        "{stats}"
    );
    assert_eq!(seat["answers_misfit"], 0, "{stats}");
    assert_eq!(seat["showings_dropped"], 0, "{stats}");
    assert!(seat["fades_by_rule"].is_object(), "{stats}");
    assert_eq!(seat["by_opener"]["user"]["work_calls"], 0, "{stats}");
}

#[test]
fn r30_5_after_a_compaction_the_hook_has_the_instruction_said_in_full_again() {
    let program = Program::new("compacted");
    let procedure = write_procedure(&program, "writer");
    program.run(Some("writer"), &["close-turn"]).ok();
    let hook = |event: &str, more: Value| {
        let ran = program.hook(event, &hook_input(&program, "main", None, more));
        assert_eq!(ran.code, 0, "{}", ran.err);
        ran.out
    };
    // One turn by the hooks: the list at the prompt, answered, and a stop.
    let turn = |text: &str| {
        let out = hook(
            "prompt",
            json!({ "hook_event_name": "UserPromptSubmit", "prompt": text }),
        );
        assert!(out.contains(&procedure), "{out}");
        program
            .run(Some("main"), &["respond", &procedure, "followed"])
            .ok();
        hook("stop", json!({ "hook_event_name": "Stop" }));
        out.lines().nth(1).unwrap_or_default().to_owned()
    };
    let full = "Harness system instruction (you must follow it): answer each element";
    let short = "Harness system instruction (you must follow it): answer each with mem_respond";
    assert!(turn("deploy the billing service").starts_with(full));
    assert!(turn("deploy billing to staging").starts_with(short));
    // The harness shortens the session's context and starts it anew.
    let out = hook(
        "compacted",
        json!({ "hook_event_name": "SessionStart", "source": "compact" }),
    );
    assert!(out.is_empty(), "{out}");
    assert!(turn("deploy billing once more").starts_with(full));
    assert!(turn("deploy billing a last time").starts_with(short));

    // The packaged plug-in asks for this after a compaction, and at no
    // other start of a session.
    let hooks = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugin/hooks/hooks.json");
    let hooks: Value =
        serde_json::from_str(&std::fs::read_to_string(hooks).expect("the plug-in's hooks"))
            .expect("the hooks are JSON");
    let starts = hooks["hooks"]["SessionStart"]
        .as_array()
        .expect("a hook at the start of a session");
    assert_eq!(starts.len(), 1, "{hooks}");
    assert_eq!(starts[0]["matcher"], "compact", "{hooks}");
    assert_eq!(
        starts[0]["hooks"][0]["args"],
        json!(["hook", "compacted"]),
        "{hooks}"
    );
}

#[test]
fn r9_4_the_list_printed_in_reply_to_an_answer_is_confirmed_shown_by_the_command_that_printed_it() {
    let program = Program::new("answer-shown");
    let session = Some("s1");
    let id = id_of(
        &program
            .run(
                None,
                &[
                    "write",
                    "--kind",
                    "caution",
                    "--gist",
                    "The export must not run while invoices are open",
                    "--trigger",
                    "keyword:export",
                ],
            )
            .ok(),
    );
    program
        .run(
            session,
            &["open-turn", "--input-text", "run the export tonight"],
        )
        .ok();
    // The point a client asks for is the client's to confirm.
    let asked = program.run(session, &["point", "prompt"]).ok();
    assert!(asked.contains(&id), "{asked}");
    // The point that follows an answer is printed by the command itself.
    let answered = program.run(session, &["respond", &id, "used"]).ok();
    assert!(answered.contains("point: p"), "{answered}");

    program.run(None, &["export", "points.jsonl"]).ok();
    let text = std::fs::read_to_string(program.work().join("points.jsonl")).expect("the export");
    let shown_of = |kind: &str| -> Vec<bool> {
        text.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .map(|row| row["point"].clone())
            .filter(|point| point["kind"] == json!(kind))
            .map(|point| point["shown"] == json!(true))
            .collect()
    };
    assert_eq!(shown_of("prompt"), vec![false], "{text}");
    assert_eq!(shown_of("response"), vec![true], "{text}");
}
