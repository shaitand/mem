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

use crate::client::{Caller, Client};
use crate::files;
use crate::home::{self, HOME_ENV, Home};
use crate::tools;
use mem_attention::calls::{CallKind, CallTest};
use mem_attention::reader::{Reader, state_file_for};
use mem_attention::transcript::ReadOptions;
use mem_types::{BuiltinMethod, ReportSubject, SessionId};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The five events (section 30.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A prompt was submitted.
    Prompt,
    /// Before a tool call.
    PreTool,
    /// After a tool call.
    PostTool,
    /// The model stops.
    Stop,
    /// The session ends.
    SessionEnd,
}

impl Event {
    /// The event a word of the command line names.
    pub fn from_name(name: &str) -> Option<Event> {
        Some(match name {
            "prompt" => Event::Prompt,
            "pre-tool" => Event::PreTool,
            "post-tool" => Event::PostTool,
            "stop" => Event::Stop,
            "session-end" => Event::SessionEnd,
            _ => return None,
        })
    }

    /// The word of the command line.
    pub fn as_str(self) -> &'static str {
        match self {
            Event::Prompt => "prompt",
            Event::PreTool => "pre-tool",
            Event::PostTool => "post-tool",
            Event::Stop => "stop",
            Event::SessionEnd => "session-end",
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
/// where the last hook left it.
fn read_transcript(home: &Home, calls: &CallTest, input: &Value) -> Option<Reader> {
    let transcript = input["transcript_path"].as_str()?;
    let folder = home.state_folder();
    std::fs::create_dir_all(&folder).ok()?;
    let state = state_file_for(&folder, Path::new(transcript));
    let options = ReadOptions {
        calls: calls.clone(),
        ..ReadOptions::default()
    };
    let mut reader = Reader::open(transcript, Some(state), options);
    reader.advance().ok()?;
    Some(reader)
}

/// Sends the attention report of the session's open turn for the replies
/// complete so far, when it has changed since the last one sent.
fn send_report(client: &mut Client, home: &Home, session: &str, reader: &mut Reader) {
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

/// Starts the configured idle command and does not wait for it.
fn start_idle_command(home: &Home, command: &str, session: &str) {
    let mut shell = if cfg!(windows) {
        let mut shell = std::process::Command::new("cmd");
        shell.arg("/C").arg(command);
        shell
    } else {
        let mut shell = std::process::Command::new("sh");
        shell.arg("-c").arg(command);
        shell
    };
    shell
        .env(HOME_ENV, &home.folder)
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

/// A reply's result, or why there is none, as text.
fn result_of(
    what: &str,
    asked: std::io::Result<Result<Value, mem_types::ReplyError>>,
) -> Result<Value, String> {
    match asked {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(refusal)) => Err(format!(
            "{what}: {}: {}",
            refusal.code.as_str(),
            refusal.message
        )),
        Err(error) => Err(format!("{what}: {error}")),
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
    match work(event, input, home, budget) {
        Ok(done) => done,
        Err(message) => {
            log(event, &message);
            Done::default()
        }
    }
}

fn work(event: Event, input: &Value, home: &Home, budget: Duration) -> Result<Done, String> {
    // A sub-agent's calls are not the session's (section 30.5).
    if input.get("agent_id").is_some_and(|id| !id.is_null()) {
        return Ok(Done::default());
    }
    let session = input["session_id"]
        .as_str()
        .ok_or("the input names no session")?
        .to_owned();
    let folder = input["cwd"].as_str();
    let calls = CallTest::with_command_tools(&home.config.command_tools);
    let mut client = Client::connect(home, budget, Some(budget))
        .map_err(|error| format!("the store process could not be reached: {error}"))?;
    let mut caller = Caller::session(Some(session.clone()));
    let mut reader = read_transcript(home, &calls, input);
    if let Some(reader) = reader.as_mut() {
        send_report(&mut client, home, &session, reader);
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
            result_of("open-turn", client.ask(&caller, "open-turn", args))?;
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
        Event::PreTool | Event::PostTool => {
            let tool = input["tool_name"]
                .as_str()
                .ok_or("the input names no tool")?;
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
                (Event::PreTool, CallKind::Command(Some(op))) => {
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
                (Event::PreTool, CallKind::Action) => {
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
                (Event::PostTool, CallKind::Action) => {
                    let _ = client.ask(
                        &caller,
                        "acted",
                        json!({ "name": tool, "args": tool_input, "working_folder": folder }),
                    );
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
            let _ = client.ask(&caller, "close-turn", json!({ "checks": checks }));
        }
        Event::SessionEnd => {
            let _ = client.ask(&caller, "end-session", json!({}));
            match &home.config.idle_command {
                Some(command) => start_idle_command(home, command, &session),
                None => {
                    let _ = client.ask(&Caller::default(), "idle", json!({ "cmd": "run" }));
                }
            }
        }
    }
    if let Some(reader) = &reader {
        let _ = reader.save();
    }
    Ok(Done {
        print,
        client: Some(client),
        caller,
        points,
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
    if let Ok(mut client) = Client::connect(left, budget, Some(budget)) {
        let caller = Caller::session(Some(session.to_owned()));
        let _ = client.ask(&caller, "end-session", json!({}));
        client.bye();
    }
}

/// `mem hook <event>`: reads the input, does what the event asks, prints
/// what there is to print. Always gives the exit code of success: a hook
/// that fails or is late is silent, and never stands in the model's way.
pub fn run(words: &[String]) -> i32 {
    let started = Instant::now();
    let Some(event) = words.first().and_then(|word| Event::from_name(word)) else {
        return 0;
    };
    let mut text = String::new();
    if std::io::stdin().read_to_string(&mut text).is_err() {
        return 0;
    }
    let Ok(input) = serde_json::from_str::<Value>(&text) else {
        return 0;
    };
    let Ok((home, old_store)) = home_of(event, &input) else {
        return 0;
    };
    let deadline = started + Duration::from_millis(home.config.hook_deadline);
    let left = || deadline.saturating_duration_since(Instant::now());
    let (to_print, printing) = mpsc::channel::<Option<String>>();
    let (printed, was_printed) = mpsc::channel::<()>();
    let (finished, finishing) = mpsc::channel::<()>();
    let budget = left();
    std::thread::spawn(move || {
        if let Some(old_store) = &old_store {
            leave(old_store, &input, budget);
        }
        let done = handle(event, &input, &home, budget);
        if to_print.send(done.print.clone()).is_ok() && was_printed.recv().is_ok() {
            done.finish();
        }
        let _ = finished.send(());
    });
    // Past the deadline nothing is printed, whatever the work came to.
    let Ok(print) = printing.recv_timeout(left()) else {
        log(
            event,
            "the deadline passed before there was anything to print",
        );
        return 0;
    };
    if let Some(print) = print {
        let mut out = std::io::stdout().lock();
        if writeln!(out, "{print}").is_err() || out.flush().is_err() {
            return 0;
        }
    }
    let _ = printed.send(());
    let _ = finishing.recv_timeout(left().max(Duration::from_millis(50)));
    0
}

#[cfg(test)]
mod tests {
    use super::spoken;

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
