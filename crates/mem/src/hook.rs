// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The hook commands (SPEC.md section 30.5): `mem hook <event>`, run by
//! the harness with the event's input on the standard input.
//!
//! A hook never blocks and never denies. It has `HOOK_DEADLINE`; past it,
//! or on any error, it prints nothing and exits with success. What it
//! prints is text for the model: the frames of a point. Only after the
//! text is printed is the point told that it was shown.
//!
//! Every hook that names a transcript first sends the attention report
//! for the replies complete so far (section 11). A hook input from a
//! sub-agent is ignored.
//!
//! An event that changes the store and that no store process took in
//! time is not lost: the hook leaves it in the store's journal, and the
//! store process takes it up before it serves anything later (section
//! 22.4).

use crate::client::{Asks, Caller, Client};
use crate::files;
use crate::home::{self, Home};
use crate::journal;
use crate::tools;
use mem_attention::calls::{CallKind, CallTest};
use mem_attention::reader::{Reader, state_file_for};
use mem_attention::transcript::ReadOptions;
use mem_types::{BuiltinMethod, ReportSubject, SessionId};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The events (section 30.5; a tool call that failed, section 32.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A prompt was submitted.
    Prompt,
    /// Before a tool call.
    PreTool,
    /// After a tool call.
    PostTool,
    /// After a tool call that failed.
    PostToolFailure,
    /// The model stops.
    Stop,
    /// The session ends.
    SessionEnd,
    /// The harness shortened the session's context.
    Compacted,
}

impl Event {
    /// The event a word of the command line names.
    pub fn from_name(name: &str) -> Option<Event> {
        Some(match name {
            "prompt" => Event::Prompt,
            "pre-tool" => Event::PreTool,
            "post-tool" => Event::PostTool,
            "post-tool-failure" => Event::PostToolFailure,
            "stop" => Event::Stop,
            "session-end" => Event::SessionEnd,
            "compacted" => Event::Compacted,
            _ => return None,
        })
    }

    /// The word of the command line.
    pub fn as_str(self) -> &'static str {
        match self {
            Event::Prompt => "prompt",
            Event::PreTool => "pre-tool",
            Event::PostTool => "post-tool",
            Event::PostToolFailure => "post-tool-failure",
            Event::Stop => "stop",
            Event::SessionEnd => "session-end",
            Event::Compacted => "compacted",
        }
    }
}

/// What a hook has to print, and what it owes once that is printed.
#[derive(Default)]
pub struct Done {
    /// The text for the harness, if there is any.
    pub print: Option<String>,
    client: Option<Client>,
    caller: Caller,
    points: Vec<String>,
}

impl Done {
    /// Tells each point that it was shown, and ends the connection. Called
    /// once the text is printed.
    pub fn finish(mut self) {
        if let Some(mut client) = self.client.take() {
            if self.print.is_some() {
                for point in &self.points {
                    let _ = client.ask(&self.caller, "shown", json!({ "point": point }));
                }
            }
            client.bye();
        }
    }
}

/// The transcript of the session as far as it has been written, read from
/// where the last hook left it. With `within`, no further than that many
/// bytes: the transcript as it was at an event that is taken up later.
fn read_transcript(
    home: &Home,
    calls: &CallTest,
    input: &Value,
    within: Option<u64>,
) -> Option<Reader> {
    let transcript = input["transcript_path"].as_str()?;
    let folder = home.state_folder();
    std::fs::create_dir_all(&folder).ok()?;
    let state = state_file_for(&folder, Path::new(transcript));
    let options = ReadOptions {
        calls: calls.clone(),
        ..ReadOptions::default()
    };
    let mut reader = Reader::open(transcript, Some(state), options);
    reader.advance_within(within).ok()?;
    Some(reader)
}

/// Sends the attention report of the session's open turn for the replies
/// complete so far, when it has changed since the last one sent.
fn send_report<S: Asks>(client: &mut S, home: &Home, session: &str, reader: &mut Reader) {
    let Ok(info) = client.control("turn", json!({ "session": session })) else {
        return;
    };
    if info["turn"].is_null() {
        return;
    }
    if let Some(first) = info["first_reply"].as_u64() {
        reader.set_turn_first(first);
    }
    let round_method = info["method"].as_str().and_then(BuiltinMethod::from_name);
    let subject = ReportSubject::Session(SessionId::from(session));
    if let Ok(turn) = reader.report(subject, home.config.attention_method, round_method)
        && turn.changed
        && let Some(report) = turn.report
        && let Ok(args) = serde_json::to_value(&report)
    {
        let _ = client.ask(&Caller::session(Some(session.to_owned())), "report", args);
    }
}

/// The command that runs an idle command. One whose first word is `mem`
/// is run by this program itself, whatever the search path holds, so
/// that `mem idle drive` is the same setting on every system. Any other
/// is given to the system's shell.
fn idle_process(command: &str) -> std::process::Command {
    let words = crate::drive::words_of(command);
    if words.first().is_some_and(|word| word == "mem")
        && let Ok(program) = std::env::current_exe()
    {
        let mut own = std::process::Command::new(program);
        own.args(&words[1..]);
        return own;
    }
    #[cfg(windows)]
    {
        // The command goes to the shell as it is written. With `/S` the
        // shell takes away the first and the last quote of what follows
        // `/C` and reads the rest untouched, so a quoted path with a
        // space in it stays a quoted path.
        use std::os::windows::process::CommandExt;
        let mut shell = std::process::Command::new("cmd");
        shell.arg("/S").arg("/C").raw_arg(format!("\"{command}\""));
        shell
    }
    #[cfg(not(windows))]
    {
        let mut shell = std::process::Command::new("sh");
        shell.arg("-c").arg(command);
        shell
    }
}

/// Whether this process has started the idle command. A hook process
/// answers one event, so this is once for one end of a session. It is
/// held from the question to the start of the command: whoever comes
/// second waits until the first has started it, and only then goes on to
/// end the process.
static IDLE_COMMAND_STARTED: Mutex<bool> = Mutex::new(false);

/// Starts the configured idle command and does not wait for it. It runs
/// in the folder of the session that ended, so that a command of the
/// memory's in it finds the same store and the same scopes; where
/// `MEM_HOME` names the store, the command inherits it.
fn start_idle_command(command: &str, session: &str, folder: Option<&str>) {
    // Once for one end of a session, whoever gets here first: the work of
    // the hook, or the hook itself when its deadline passed first.
    let mut started = IDLE_COMMAND_STARTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *started {
        return;
    }
    *started = true;
    let mut shell = idle_process(command);
    if let Some(folder) = folder.filter(|folder| Path::new(folder).is_dir()) {
        shell.current_dir(folder);
    }
    shell
        .env("MEM_ENDED_SESSION", session)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        shell.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        shell.process_group(0);
    }
    mem_sys::keep_standard_handles();
    let _ = shell.spawn();
}

/// The environment variable that names a file to which a hook appends why
/// it stayed silent. A hook prints nothing of this: it is for the person
/// who wonders why the memory said nothing.
pub const HOOK_LOG_ENV: &str = "MEM_HOOK_LOG";

fn log(event: Event, message: &str) {
    let Some(file) = std::env::var_os(HOOK_LOG_ENV).filter(|file| !file.is_empty()) else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        let _ = writeln!(file, "{}: {message}", event.as_str());
    }
}

/// Why the work of a hook did not come to its end.
enum Why {
    /// No store process took a request in time. The event is one for the
    /// journal.
    Unreached(String),
    /// The store refused, or the input is not one to work on: the same
    /// would happen if it were tried again.
    Refused(String),
}

impl Why {
    fn text(&self) -> &str {
        match self {
            Why::Unreached(text) | Why::Refused(text) => text,
        }
    }
}

/// A reply's result, or why there is none.
fn result_of(
    what: &str,
    asked: std::io::Result<Result<Value, mem_types::ReplyError>>,
) -> Result<Value, Why> {
    match asked {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(refusal)) => Err(not_done(what, &refusal)),
        Err(error) => Err(Why::Unreached(format!("{what}: {error}"))),
    }
}

/// Why a request the store answered was not done. `conflict` is "not
/// now": the store was closed for a join, or the request lost its
/// conflicts with other writers. Asked later it may well be done, so the
/// event is kept like one no store process took. Any other refusal would
/// be given again.
fn not_done(what: &str, refusal: &mem_types::ReplyError) -> Why {
    let text = format!("{what}: {}: {}", refusal.code.as_str(), refusal.message);
    if refusal.code == mem_types::ErrorCode::Conflict {
        Why::Unreached(text)
    } else {
        Why::Refused(text)
    }
}

/// A request whose result is not read: it was taken, refused or not, or
/// no store process took it.
fn sent(
    what: &str,
    asked: std::io::Result<Result<Value, mem_types::ReplyError>>,
) -> Result<(), Why> {
    match asked {
        Ok(Err(refusal)) if refusal.code == mem_types::ErrorCode::Conflict => {
            Err(not_done(what, &refusal))
        }
        Ok(_) => Ok(()),
        Err(error) => Err(Why::Unreached(format!("{what}: {error}"))),
    }
}

/// Where the session sits, as this process's surroundings say (section
/// 31.2): what a prompt's `open-turn` carries. It is worked out in the
/// hook, whose surroundings are the session's; the store process has its
/// own.
fn seat_of(input: &Value) -> Value {
    let mut seat = json!({});
    home::seat_args(
        &mut seat,
        "open-turn",
        input["cwd"].as_str().map(Path::new),
        input["agent_type"].as_str(),
    );
    seat
}

/// A hook's event, kept for the journal while it is not known to be done
/// (section 22.4). It is written the first time no store process takes
/// the hook's greeting, and when the hook's deadline passes with its work
/// unfinished, whichever comes first; it is taken away again when the
/// work comes to its end in time.
pub struct Kept {
    store: PathBuf,
    max: u64,
    event: Event,
    entry: journal::Entry,
    state: Mutex<KeptState>,
}

#[derive(Default)]
struct KeptState {
    /// The entry is in the journal.
    written: bool,
    /// Nothing more is to be written: the work is done, or the journal
    /// did not take the entry.
    closed: bool,
}

impl Kept {
    /// What is kept for an event, or `None` for one that changes nothing
    /// in the store: a sub-agent's, one before a tool call, or one after
    /// a call that is not an action of the work.
    fn of(event: Event, input: &Value, home: &Home) -> Option<Kept> {
        if input.get("agent_id").is_some_and(|id| !id.is_null()) {
            return None;
        }
        input["session_id"].as_str()?;
        let seat = match event {
            Event::Prompt => seat_of(input),
            // Lost, a shortening costs one full instruction unsaid: it is
            // not kept for later.
            Event::PreTool | Event::Compacted => return None,
            Event::PostTool | Event::PostToolFailure => {
                let tool = input["tool_name"].as_str()?;
                let calls = CallTest::with_command_tools(&home.config.command_tools);
                let tool_input = input.get("tool_input").unwrap_or(&Value::Null);
                let action = !tools::is_store_tool(tool)
                    && matches!(calls.kind_of(tool, tool_input), CallKind::Action);
                if !action {
                    return None;
                }
                Value::Null
            }
            Event::Stop | Event::SessionEnd => Value::Null,
        };
        Some(Kept {
            store: home.folder.clone(),
            max: home.config.req_max,
            event,
            entry: journal::Entry::new(event.as_str(), input, seat),
            state: Mutex::new(KeptState::default()),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, KeptState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Writes the entry into the journal, once.
    fn keep(&self) {
        let mut state = self.state();
        if state.written || state.closed {
            return;
        }
        match journal::write(&self.store, &self.entry, self.max) {
            Ok(true) => state.written = true,
            Ok(false) => {
                state.closed = true;
                log(
                    self.event,
                    "the event was not kept: it is too long, or the journal is full",
                );
            }
            Err(error) => {
                state.closed = true;
                log(self.event, &format!("the event was not kept: {error}"));
            }
        }
    }

    /// The work came to its end: nothing is left for the journal.
    fn done(&self) {
        let mut state = self.state();
        state.closed = true;
        if state.written {
            journal::remove_entry(&self.store, &self.entry);
            state.written = false;
        }
    }
}

/// What the person wrote in a prompt: the prompt without the blocks the
/// harness adds to it for the model (`<system-reminder>` to its end tag).
/// Those are the harness speaking, the same at every prompt, and would be
/// matched as if the person had said them. A prompt that is nothing but
/// such blocks is kept whole: it is all the turn has to go by.
pub fn spoken(prompt: &str) -> String {
    const OPEN: &str = "<system-reminder>";
    const CLOSE: &str = "</system-reminder>";
    let mut kept = String::new();
    let mut rest = prompt;
    while let Some(start) = rest.find(OPEN) {
        let Some(length) = rest[start..].find(CLOSE) else {
            break;
        };
        kept.push_str(&rest[..start]);
        rest = &rest[start + length + CLOSE.len()..];
    }
    kept.push_str(rest);
    if kept.trim().is_empty() {
        prompt.to_owned()
    } else {
        kept.trim().to_owned()
    }
}

/// Does what an event asks, within `budget`, and gives what to print. On
/// any error it gives nothing to print.
pub fn handle(event: Event, input: &Value, home: &Home, budget: Duration) -> Done {
    handle_kept(event, input, home, budget, None)
}

/// [`handle`], with what is kept of the event for the journal.
fn handle_kept(
    event: Event,
    input: &Value,
    home: &Home,
    budget: Duration,
    kept: Option<&Kept>,
) -> Done {
    let keep = || {
        if let Some(kept) = kept {
            kept.keep();
        }
    };
    // A sub-agent's calls are not the session's (section 30.5).
    if input.get("agent_id").is_some_and(|id| !id.is_null()) {
        return Done::default();
    }
    let connected = Client::connect_noting(home, budget, Some(budget), &keep);
    let mut client = match connected {
        Ok(client) => client,
        Err(error) => {
            log(
                event,
                &format!("the store process could not be reached: {error}"),
            );
            keep();
            return Done::default();
        }
    };
    if let Some(kept) = kept {
        client.answer_once_as(&kept.entry.id);
    }
    let seat = kept.map(|kept| &kept.entry.seat);
    match work(&mut client, event, input, home, seat, None) {
        Ok(worked) => {
            if let Some(kept) = kept {
                kept.done();
            }
            Done {
                print: worked.print,
                client: Some(client),
                caller: worked.caller,
                points: worked.points,
            }
        }
        Err(why) => {
            log(event, why.text());
            match (&why, kept) {
                (Why::Unreached(_), _) => keep(),
                (Why::Refused(_), Some(kept)) => kept.done(),
                (Why::Refused(_), None) => {}
            }
            Done::default()
        }
    }
}

/// Takes up an event of the journal (section 22.4): what its hook would
/// have asked of the store is asked of `store`, as of the moment of the
/// event. Nothing is printed, so nothing is offered: the model is no
/// longer where the event found it. Gives whether the work came to its
/// end.
pub fn take_up<S: Asks>(store: &mut S, entry: &journal::Entry, home: &Home) -> bool {
    let Some(event) = Event::from_name(&entry.event) else {
        return false;
    };
    match work(
        store,
        event,
        &entry.input,
        home,
        Some(&entry.seat),
        Some(entry),
    ) {
        Ok(_) => true,
        Err(why) => {
            log(event, &format!("from the journal: {}", why.text()));
            false
        }
    }
}

/// What the work of a hook came to.
#[derive(Default)]
struct Worked {
    print: Option<String>,
    points: Vec<String>,
    caller: Caller,
}

/// The work of an event. `later` is the journal entry the event is taken
/// up from, where it is: the transcript is then read as far as it went
/// at the event, and what is only for a model at that moment (the offered
/// list, the announcement of a call, an idle pass) is left out.
fn work<S: Asks>(
    client: &mut S,
    event: Event,
    input: &Value,
    home: &Home,
    seat: Option<&Value>,
    later: Option<&journal::Entry>,
) -> Result<Worked, Why> {
    // A sub-agent's calls are not the session's (section 30.5).
    if input.get("agent_id").is_some_and(|id| !id.is_null()) {
        return Ok(Worked::default());
    }
    let now = later.is_none();
    let session = input["session_id"]
        .as_str()
        .ok_or_else(|| Why::Refused("the input names no session".to_owned()))?
        .to_owned();
    let folder = input["cwd"].as_str();
    let calls = CallTest::with_command_tools(&home.config.command_tools);
    let mut caller = Caller::session(Some(session.clone()));
    let within = later.and_then(|entry| entry.transcript_len);
    // After a shortening the transcript is not what it was: nothing is
    // measured from it at that event.
    let mut reader = match event {
        Event::Compacted => None,
        _ => read_transcript(home, &calls, input, within),
    };
    if let Some(reader) = reader.as_mut() {
        send_report(client, home, &session, reader);
    }
    let mut print = None;
    let mut points = Vec::new();
    match event {
        Event::Prompt => {
            let mut args = json!({
                "input_text": spoken(input["prompt"].as_str().unwrap_or_default()),
                "working_folder": folder,
            });
            if let Some(id) = input["prompt_id"].as_str() {
                args["input_id"] = json!(id);
            }
            if let Some(reader) = reader.as_mut() {
                args["first_reply"] = json!(reader.begin_turn());
            }
            // The stack is read at the prompt and holds for the turn
            // (section 31.2).
            let read_now;
            let seat = match seat {
                Some(seat) => seat,
                None => {
                    read_now = seat_of(input);
                    &read_now
                }
            };
            for (key, value) in seat.as_object().into_iter().flatten() {
                args[key.as_str()] = value.clone();
            }
            let opened = result_of("open-turn", client.ask(&caller, "open-turn", args))?;
            for left in opened["left_out"].as_array().into_iter().flatten() {
                if let Some(left) = left.as_str() {
                    log(event, &format!("a scope of the stack was left out: {left}"));
                }
            }
            if now {
                let point = result_of(
                    "point",
                    client.ask(&caller, "point", json!({ "kind": "prompt" })),
                )?;
                let frames = tools::frames_of(&point);
                if !frames.is_empty() {
                    print = Some(frames);
                    points.extend(point["point"].as_str().map(str::to_owned));
                }
            }
        }
        Event::PreTool | Event::PostTool | Event::PostToolFailure => {
            let tool = input["tool_name"]
                .as_str()
                .ok_or_else(|| Why::Refused("the input names no tool".to_owned()))?;
            let tool_input = input.get("tool_input").cloned().unwrap_or(Value::Null);
            caller.call_id = input["tool_use_id"].as_str().map(str::to_owned);
            caller.step = match (&reader, &caller.call_id) {
                (Some(reader), Some(id)) => reader.transcript().reply_of_call(id),
                _ => None,
            };
            match (event, calls.kind_of(tool, &tool_input)) {
                // The store tool is neither a command of the store nor an
                // action of the work.
                _ if tools::is_store_tool(tool) => {}
                (Event::PreTool, CallKind::Command(Some(op))) if now => {
                    // Announced, so that the command can take this session
                    // and this reply as its own (section 30.2). A tool of
                    // the tool server is known again by its arguments; a
                    // command line only by its operation.
                    let args = if calls.server_tool(tool).is_some() {
                        tool_input
                    } else {
                        Value::Null
                    };
                    let _ = client.control(
                        "announce",
                        json!({
                            "session": session,
                            "op": op.as_str(),
                            "args": args,
                            "call_id": caller.call_id,
                            "step": caller.step,
                        }),
                    );
                }
                (Event::PreTool, CallKind::Action) if now => {
                    let point = result_of(
                        "point",
                        client.ask(
                            &caller,
                            "point",
                            json!({ "kind": "action", "name": tool, "args": tool_input, "working_folder": folder }),
                        ),
                    )?;
                    let frames = tools::frames_of(&point);
                    if !frames.is_empty() {
                        // No permission decision is given: the harness's
                        // own rules decide whether the call is made.
                        print = Some(
                            json!({
                                "hookSpecificOutput": {
                                    "hookEventName": "PreToolUse",
                                    "additionalContext": frames,
                                }
                            })
                            .to_string(),
                        );
                        match point["points"].as_array() {
                            Some(all) => points
                                .extend(all.iter().filter_map(Value::as_str).map(str::to_owned)),
                            None => points.extend(point["point"].as_str().map(str::to_owned)),
                        }
                    }
                }
                (Event::PostTool | Event::PostToolFailure, CallKind::Action) => {
                    // A call that failed is an action all the same, and is
                    // marked so: a turn in which something failed and was
                    // then done is one to learn from (section 32.1).
                    sent(
                        "acted",
                        client.ask(
                            &caller,
                            "acted",
                            json!({
                                "name": tool,
                                "args": tool_input,
                                "working_folder": folder,
                                "failed": event == Event::PostToolFailure,
                            }),
                        ),
                    )?;
                }
                _ => {}
            }
        }
        Event::Stop => {
            let asked = client
                .control(
                    "checks",
                    json!({ "session": session, "working_folder": folder }),
                )
                .unwrap_or(Value::Null);
            let checks = files::test_checks(&asked, home.config.doc_max, home.config.regex_max);
            sent(
                "close-turn",
                client.ask(&caller, "close-turn", json!({ "checks": checks })),
            )?;
        }
        Event::Compacted => {
            // What the session was told in full may be gone from what the
            // model reads: it is told in full again (section 9.3).
            sent("compacted", client.ask(&caller, "compacted", json!({})))?;
        }
        Event::SessionEnd => {
            sent("end-session", client.ask(&caller, "end-session", json!({})))?;
            // The end of a session that was itself a driven idle pass
            // starts no pass of its own (section 32.2). Neither does one
            // taken up from the journal: its hook started the idle
            // command when the session ended, and a pass made in the
            // middle of what is served now would be nobody's.
            match home.config.idle_command.as_ref() {
                _ if !now => {}
                // A driven pass drives no pass, and makes none without a
                // model either: the pass it was run for is the one that
                // counts, made or not.
                Some(_) if crate::drive::driven() => {}
                Some(command) => start_idle_command(command, &session, folder),
                // `idle run` only where no command is configured (section
                // 30.5).
                None => {
                    let _ = client.ask(&Caller::default(), "idle", json!({ "cmd": "run" }));
                }
            }
        }
    }
    if let Some(reader) = &reader {
        let _ = reader.save();
    }
    Ok(Worked {
        print,
        points,
        caller,
    })
}

/// The store an event goes to, and the store the session has just left
/// where it left one (section 30.4).
///
/// A prompt opens its turn in the store the project uses now, and that is
/// recorded for the session; every later event of the turn goes to the
/// recorded store, so that a turn ends where it began even when the
/// project was told to use another store meanwhile.
fn home_of(event: Event, input: &Value) -> Result<(Home, Option<Home>), String> {
    if home::named_store().is_some() {
        return Ok((Home::from_env()?, None));
    }
    let stores = home::stores_folder();
    let folder = input["cwd"].as_str().map(Path::new);
    // Nothing is done for a project whose file cannot be read, in the
    // store a session is bound to as in any other (section 31.2). The
    // end of a session is still told to the store it was in.
    if event != Event::SessionEnd
        && let Some(problem) = home::Place::of(folder).problem()
    {
        return Err(problem);
    }
    let own = input.get("agent_id").is_none_or(Value::is_null);
    let session = input["session_id"].as_str().filter(|_| own);
    let was = session.and_then(|session| home::bound(&stores, session));
    match (event, session, was) {
        (Event::Prompt, Some(session), was) => {
            let home = Home::for_folder(folder)?;
            home::bind(&stores, session, &home.folder);
            let left = was
                .filter(|old| *old != home.folder)
                .and_then(|old| Home::at(old).ok());
            Ok((home, left))
        }
        (Event::SessionEnd, Some(session), Some(was)) => {
            home::unbind(&stores, session);
            Ok((Home::at(was)?, None))
        }
        (_, _, Some(was)) => Ok((Home::at(was)?, None)),
        _ => Ok((Home::for_folder(folder)?, None)),
    }
}

/// Ends a session in the store it has left, so that nothing of it is
/// left open there.
fn leave(left: &Home, input: &Value, budget: Duration) {
    let Some(session) = input["session_id"].as_str() else {
        return;
    };
    // Kept for the journal of the store that is left, if that store's
    // process does not take it in time. Only what names the session goes
    // there: the prompt belongs to the store the session has moved to.
    let end = json!({
        "session_id": session,
        "transcript_path": input["transcript_path"],
        "cwd": input["cwd"],
    });
    let entry = journal::Entry::new(Event::SessionEnd.as_str(), &end, Value::Null);
    // Written the first time that store's process does not take the
    // greeting, as for the hook's own event: this hook may be past its
    // deadline, and gone, before one has started.
    let written = std::cell::Cell::new(false);
    let keep = || {
        if !written.replace(true) {
            let _ = journal::write(&left.folder, &entry, left.config.req_max);
        }
    };
    let ended = match Client::connect_noting(left, budget, Some(budget), &keep) {
        Ok(mut client) => {
            client.answer_once_as(&entry.id);
            let caller = Caller::session(Some(session.to_owned()));
            let asked = sent("end-session", client.ask(&caller, "end-session", json!({})));
            client.bye();
            asked.is_ok()
        }
        Err(_) => false,
    };
    if !ended {
        keep();
    } else if written.get() {
        journal::remove_entry(&left.folder, &entry);
    }
}

/// `mem hook <event>`: reads the input, does what the event asks, prints
/// what there is to print. Always gives the exit code of success: a hook
/// that fails or is late is silent, and never stands in the model's way.
pub fn run(words: &[String]) -> i32 {
    let started = Instant::now();
    // The input is read whatever comes of it: a harness that is still
    // writing it must not find the pipe closed.
    let mut text = String::new();
    let read = std::io::stdin().read_to_string(&mut text);
    let Some(event) = words.first().and_then(|word| Event::from_name(word)) else {
        return 0;
    };
    if read.is_err() {
        return 0;
    }
    let Ok(input) = serde_json::from_str::<Value>(&text) else {
        return 0;
    };
    let (home, old_store) = match home_of(event, &input) {
        Ok(found) => found,
        Err(why) => {
            // Silent, and the log says why (section 30.4).
            log(event, &why);
            return 0;
        }
    };
    let deadline = started + Duration::from_millis(home.config.hook_deadline);
    let left = || deadline.saturating_duration_since(Instant::now());
    // The idle command is started at the end of a session whether or not
    // the store process answered in time: it waits for the store itself,
    // and a busy machine must not cost the memory its idle pass. The end
    // of a session that was itself a driven pass starts none (section
    // 32.2).
    let idle_command = home
        .config
        .idle_command
        .clone()
        .filter(|_| event == Event::SessionEnd && !crate::drive::driven())
        // A sub-agent's events are not the session's (section 30.5).
        .filter(|_| input.get("agent_id").is_none_or(Value::is_null));
    let ended = (
        input["session_id"].as_str().map(str::to_owned),
        input["cwd"].as_str().map(str::to_owned),
    );
    let start_idle = move || {
        if let (Some(command), (Some(session), folder)) = (&idle_command, &ended) {
            start_idle_command(command, session, folder.as_deref());
        }
    };
    let (to_print, printing) = mpsc::channel::<Option<String>>();
    let (printed, was_printed) = mpsc::channel::<()>();
    let (finished, finishing) = mpsc::channel::<()>();
    let budget = left();
    let kept = Kept::of(event, &input, &home).map(Arc::new);
    let kept_by_work = kept.clone();
    std::thread::spawn(move || {
        if let Some(old_store) = &old_store {
            leave(old_store, &input, budget);
        }
        let done = handle_kept(event, &input, &home, budget, kept_by_work.as_deref());
        if to_print.send(done.print.clone()).is_ok() && was_printed.recv().is_ok() {
            done.finish();
        }
        let _ = finished.send(());
    });
    // Past the deadline nothing is printed, whatever the work came to.
    // What the event changes in the store is not left to chance: it is
    // kept in the journal (section 22.4).
    let Ok(print) = printing.recv_timeout(left()) else {
        if let Some(kept) = &kept {
            kept.keep();
        }
        log(
            event,
            "the deadline passed before there was anything to print",
        );
        start_idle();
        return 0;
    };
    if let Some(print) = print {
        let mut out = std::io::stdout().lock();
        if writeln!(out, "{print}").is_err() || out.flush().is_err() {
            start_idle();
            return 0;
        }
    }
    let _ = printed.send(());
    let _ = finishing.recv_timeout(left().max(Duration::from_millis(50)));
    start_idle();
    0
}

#[cfg(test)]
mod tests {
    use super::{Event, Kept, spoken};
    use crate::home::Home;
    use crate::journal;
    use serde_json::{Value, json};

    #[test]
    fn r22_4_an_answer_of_conflict_keeps_the_event_and_another_refusal_does_not() {
        use super::{Why, result_of, sent};
        use mem_types::{ErrorCode, ReplyError};
        let refusal = |code: ErrorCode| ReplyError {
            code,
            message: "no".to_owned(),
        };
        // Not now: the store was closed for a join, or the request lost
        // its conflicts. Later it may be done, so the event is kept.
        assert!(matches!(
            result_of("open-turn", Ok(Err(refusal(ErrorCode::Conflict)))),
            Err(Why::Unreached(_))
        ));
        assert!(matches!(
            sent("close-turn", Ok(Err(refusal(ErrorCode::Conflict)))),
            Err(Why::Unreached(_))
        ));
        // Refused for what it is: asked later it would be refused again.
        assert!(matches!(
            result_of("open-turn", Ok(Err(refusal(ErrorCode::BadArgument)))),
            Err(Why::Refused(_))
        ));
        assert!(sent("acted", Ok(Err(refusal(ErrorCode::BadArgument)))).is_ok());
        // No store process took it.
        assert!(matches!(
            sent("acted", Err(std::io::Error::other("gone"))),
            Err(Why::Unreached(_))
        ));
        assert!(sent("acted", Ok(Ok(json!({})))).is_ok());
    }

    #[test]
    fn r22_4_an_event_that_changes_the_store_is_kept_once_and_taken_away_when_it_is_done() {
        let folder = std::env::temp_dir().join(format!(
            "mem-hook-kept-{}-{}",
            std::process::id(),
            journal::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        let home = Home::at(folder.clone()).expect("a store's folder");
        let input = |more: Value| {
            let mut input = json!({ "session_id": "main", "cwd": folder.to_string_lossy() });
            for (key, value) in more.as_object().into_iter().flatten() {
                input[key] = value.clone();
            }
            input
        };
        let tool = |name: &str| input(json!({ "tool_name": name, "tool_input": {} }));
        let kept = |event: Event, input: &Value| Kept::of(event, input, &home);

        // What changes the store: the prompt, an action done, the stop,
        // the end of the session.
        let prompt = kept(Event::Prompt, &input(json!({ "prompt": "go" }))).expect("kept");
        assert!(prompt.entry.seat.is_object(), "{:?}", prompt.entry.seat);
        assert_eq!(prompt.entry.event, "prompt");
        assert!(kept(Event::PostTool, &tool("Edit")).is_some());
        assert!(kept(Event::PostToolFailure, &tool("Edit")).is_some());
        assert!(kept(Event::Stop, &input(json!({}))).is_some());
        assert!(kept(Event::SessionEnd, &input(json!({}))).is_some());
        // What changes nothing there is not kept: the moment before a
        // call, a command of the memory's own, the store tool, an event
        // of a sub-agent, one that names no session or no tool.
        assert!(kept(Event::PreTool, &tool("Edit")).is_none());
        assert!(kept(Event::PostTool, &tool("mcp__plugin_mem_mem__mem_respond")).is_none());
        assert!(kept(Event::PostTool, &tool(crate::tools::STORE_TOOL)).is_none());
        assert!(kept(Event::Stop, &input(json!({ "agent_id": "agent-7" }))).is_none());
        assert!(kept(Event::Stop, &json!({ "cwd": "x" })).is_none());
        assert!(kept(Event::PostTool, &input(json!({}))).is_none());

        // Written once however often it is asked for; taken away when the
        // work is done; and not written after that.
        let stop = kept(Event::Stop, &input(json!({}))).expect("kept");
        assert!(!journal::any(&folder));
        stop.keep();
        stop.keep();
        let waiting = journal::waiting(&folder);
        assert_eq!(waiting.len(), 1);
        assert_eq!(journal::read(&waiting[0]), Some(stop.entry.clone()));
        stop.done();
        assert!(!journal::any(&folder));
        stop.keep();
        assert!(!journal::any(&folder));
        // The work done before anything was written leaves nothing.
        let quick = kept(Event::Stop, &input(json!({}))).expect("kept");
        quick.done();
        quick.keep();
        assert!(!journal::any(&folder));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn r30_5_a_prompt_is_taken_without_what_the_harness_added_to_it() {
        let prompt = "<system-reminder>\nthe ledger schema\n</system-reminder>\nRename the column.\n\
                      <system-reminder>more</system-reminder>";
        assert_eq!(spoken(prompt), "Rename the column.");
        assert_eq!(spoken("Rename the column."), "Rename the column.");
        // Nothing but the harness's own text: kept whole.
        let only = "<system-reminder>a session ended</system-reminder>";
        assert_eq!(spoken(only), only);
        // A block that never closes is the person's text.
        assert_eq!(
            spoken("see <system-reminder> here"),
            "see <system-reminder> here"
        );
    }
}
