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

/// A store of its own, in a folder of its own, with a working folder
/// beside it.
struct Program {
    root: PathBuf,
}

impl Program {
    fn new(name: &str) -> Program {
        Program::with_config(name, json!({}))
    }

    fn with_config(name: &str, mut config: Value) -> Program {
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
            config["hook_deadline"] = json!(20_000);
        }
        std::fs::write(root.join("store").join("config.json"), config.to_string())
            .expect("the configuration");
        Program { root }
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
    let hello = raw.send(r#"{"hello":1}"#).expect("a greeting");
    assert_eq!(hello["hello"], 1);

    let garbage = raw.send("this is not json").expect("an answer");
    assert_eq!(garbage["error"]["code"], "bad_argument", "{garbage}");

    let request = json!({
        "v": 1, "id": "the-same-id", "session": "s1", "op": "write",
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
        "v": 1, "id": "long", "session": "s1", "op": "write",
        "args": { "kind": "fact", "gist": "x".repeat(8000) },
    })
    .to_string();
    let too_large = raw.send(&long).expect("a reply");
    assert_eq!(too_large["error"]["code"], "too_large", "{too_large}");
    assert!(raw.send(r#"{"hello":1}"#).is_none());
    assert_eq!(program.stats()["elements"], 1);
}

#[test]
fn r22_3_a_client_of_another_version_has_the_store_process_replaced() {
    let program = Program::new("version");
    write_procedure(&program, "s1");
    // What a client of another version does: it greets, sees the answer is
    // not its own version, and asks the store process to exit.
    let mut raw = Raw::connect(&program.home());
    let hello = raw.send(r#"{"hello":2}"#).expect("a greeting");
    assert_eq!(hello["hello"], 1);
    let asked = raw.send(r#"{"control":"exit"}"#).expect("an answer");
    assert_eq!(asked["ok"], true);
    drop(raw);
    program.wait_until_stopped();
    assert_eq!(program.stats()["elements"], 1);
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

/// A tool server as the harness runs it.
struct ToolServer {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
}

impl ToolServer {
    fn start(program: &Program) -> ToolServer {
        let mut child = program
            .command(None, &["mcp"])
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
            "mem_index",
            "mem_idle",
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
}

impl Projects {
    fn new(name: &str, projects: &[&str]) -> Projects {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let top = std::env::temp_dir().join(format!(
            "mem-projects-{}-{}-{name}-{nanos}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let made = Projects { top };
        for project in projects {
            std::fs::create_dir_all(made.folder(project).join(".git")).expect("a repository");
            std::fs::create_dir_all(made.folder(project).join("src")).expect("a folder");
            made.patient(&made.place(project).entry);
        }
        made.patient(&made.stores().join("common"));
        made
    }

    /// A machine busy with other tests must not make a hook late.
    fn patient(&self, store: &Path) {
        std::fs::create_dir_all(store).expect("the store's folder");
        std::fs::write(
            store.join("config.json"),
            json!({ "hook_deadline": 20_000, "serve_wait": 60_000 }).to_string(),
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
        let mut command = Command::new(MEM);
        command
            .args(args)
            .current_dir(folder)
            .env("MEM_STORES", self.stores())
            .env("MEM_MODELS", MODELS)
            .env_remove("MEM_HOME")
            .env_remove("MEM_PROJECT")
            .env_remove("CLAUDE_PROJECT_DIR")
            .env_remove("MEM_SESSION");
        if let Some(session) = session {
            command.env("MEM_SESSION", session);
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
        let mut stores = vec![self.stores().join("common")];
        if let Ok(entries) = std::fs::read_dir(self.stores().join("projects")) {
            stores.extend(entries.flatten().map(|entry| entry.path()));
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
fn r30_4_each_project_has_a_store_of_its_own_until_it_is_told_to_use_the_common_one() {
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
    assert!(
        projects
            .run("a", None, &["store"])
            .contains("its own store")
    );
    assert!(projects.stores().join("projects").is_dir());
    assert!(!projects.stores().join("common").join("shard-0.db").exists());

    // Told to, both use the common store: what one writes the other knows,
    // and what A kept for itself stays out of it.
    for project in ["a", "b"] {
        let said = projects.run(project, None, &["store", "common"]);
        assert!(said.contains("the common store"), "{said}");
    }
    projects.listed("a", "a2");
    projects.write_fact("a", "a2", SHARED);
    let in_b = projects.listed("b", "b2");
    assert!(in_b.contains(SHARED), "{in_b}");
    assert!(!in_b.contains(IN_A), "{in_b}");

    // Told to go back, A has what it had and not what is common.
    projects.run("a", None, &["store", "project"]);
    let back = projects.listed("a", "a3");
    assert!(back.contains(IN_A), "{back}");
    assert!(!back.contains(SHARED), "{back}");
    // B was not moved by that.
    assert!(projects.listed("b", "b3").contains(SHARED));

    let refused = projects.run_in(&projects.folder("a"), None, &["store", "elsewhere"], "");
    assert_eq!(refused.code, 2, "{}", refused.err);
}

#[test]
fn r30_4_a_turn_ends_in_the_store_it_began_in_and_the_next_prompt_moves() {
    let projects = Projects::new("moving", &["a"]);
    let own = projects.place("a").store();
    let common = projects.stores().join("common");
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

    // The prompt opens the turn in the project's own store, found from a
    // folder below the project's.
    hook(
        "prompt",
        "UserPromptSubmit",
        json!({ "prompt": "tidy the ledger" }),
    );
    assert_eq!(
        mem::home::bound(&projects.stores(), "h1"),
        Some(own.clone())
    );
    let before = turns(&own);

    // The project is told to use the common store while the turn is open:
    // the turn still ends where it began.
    projects.run("a", None, &["store", "common"]);
    hook("stop", "Stop", json!({}));
    assert_eq!(
        mem::home::bound(&projects.stores(), "h1"),
        Some(own.clone())
    );
    let after = turns(&own);
    assert_ne!(
        before, after,
        "the turn was closed in the store it began in"
    );
    assert!(!common.join("shard-0.db").exists());

    // The next prompt is in the common store, and the session's end
    // forgets where it was.
    hook(
        "prompt",
        "UserPromptSubmit",
        json!({ "prompt": "now the release notes" }),
    );
    assert_eq!(
        mem::home::bound(&projects.stores(), "h1"),
        Some(common.clone())
    );
    assert!(common.join("shard-0.db").exists());
    hook("stop", "Stop", json!({}));
    hook("session-end", "SessionEnd", json!({}));
    assert_eq!(mem::home::bound(&projects.stores(), "h1"), None);
}
