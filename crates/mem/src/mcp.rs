// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The tool server (SPEC.md sections 30.2 and 30.3): `mem mcp`, one for
//! each session, started by the harness. It speaks the Model Context
//! Protocol over its standard input and output, one JSON-RPC message on a
//! line, and passes each tool call to the store process.
//!
//! The harness does not tell a tool server which session it belongs to.
//! The hook that runs before each tool call does know, and announces the
//! call to the store process; the tool server claims the announcement of
//! the same tool with the same arguments, takes the session from it, and
//! keeps it.

use crate::client::{Caller, Client};
use crate::home::Home;
use crate::tools;
use mem_types::{Audience, Operation};

use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::time::Duration;

/// The protocol version answered when the client names none.
const MCP_VERSION: &str = "2025-06-18";

/// The tool server's hold on the store process and on its session.
#[derive(Default)]
pub struct ToolServer {
    home: Option<Home>,
    client: Option<Client>,
    session: Option<String>,
    /// Made for one home, and so never moved to another.
    fixed: bool,
}

fn text_result(text: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

impl ToolServer {
    /// A tool server for the store of a home.
    pub fn new(home: Home) -> Self {
        ToolServer {
            home: Some(home),
            client: None,
            session: None,
            fixed: true,
        }
    }

    /// The session this tool server has taken, if it has one yet.
    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    fn client(&mut self) -> Result<&mut Client, String> {
        if self.client.is_none() {
            let home = match &self.home {
                Some(home) => home.clone(),
                None => Home::from_env()?,
            };
            let wait = Duration::from_millis(home.config.serve_wait);
            let client = Client::connect(&home, wait, None)
                .map_err(|error| format!("the store process could not be reached: {error}"))?;
            self.home = Some(home);
            self.client = Some(client);
        }
        self.client
            .as_mut()
            .ok_or_else(|| "the store process could not be reached".to_owned())
    }

    /// Asks the store process which session and reply a call belongs to
    /// (section 30.2).
    fn claim(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let client = self.client()?;
        client.take_reconnected();
        let claimed = client
            .control("claim", json!({ "op": op, "args": args }))
            .unwrap_or(Value::Null);
        // The store process this call was announced to may have gone
        // between the announcement and this claim, and the announcement
        // with it. A call nobody claims would be done in the wrong seat,
        // so it is not done: asked again, it is announced again.
        if claimed["session"].is_null() && client.take_reconnected() {
            return Err(
                "the store process was replaced while this call was on its way: call again"
                    .to_owned(),
            );
        }
        Ok(claimed)
    }

    /// Whether the project now uses another store than the one this tool
    /// server holds; if so, it lets go of the old one. A tool server made
    /// for one home never moves.
    fn moved(&mut self) -> bool {
        if self.fixed {
            return false;
        }
        let Ok(now) = Home::from_env() else {
            return false;
        };
        if self
            .home
            .as_ref()
            .is_some_and(|held| held.folder == now.folder)
        {
            return false;
        }
        self.home = Some(now);
        self.client = None;
        self.session = None;
        true
    }

    /// The store tool: which store the project uses, or a change of it.
    fn store(&mut self, arguments: &Value) -> Value {
        // The store this turn was opened in is held first, so that the rest
        // of the turn stays in it; the hooks move at the next prompt, and
        // this tool server follows them then.
        let _ = self.client();
        let words: Vec<&str> = arguments["use"].as_str().into_iter().collect();
        match crate::home::store_command(&words, None, crate::home::Asker::Model) {
            Ok(text) => text_result(text, false),
            Err(message) => text_result(message, true),
        }
    }

    /// One tool call: the result as the protocol gives it to the model.
    pub fn call(&mut self, tool: &str, arguments: Value) -> Value {
        if tool == tools::STORE_TOOL {
            return self.store(&arguments);
        }
        let Some(op) = tools::operation_of(tool) else {
            return text_result(
                format!("bad_argument: `{tool}` is not a tool of this server"),
                true,
            );
        };
        let mut args = match arguments {
            Value::Object(_) => arguments,
            Value::Null => json!({}),
            _ => return text_result("bad_argument: the arguments are not an object".into(), true),
        };
        // A project whose file cannot be read has nothing done for it,
        // by a tool server that was started before the file was spoiled
        // as by any other (section 31.2).
        if crate::home::named_store().is_none()
            && let Some(problem) = crate::home::Place::of(None).problem()
        {
            return text_result(problem, true);
        }
        // The call is claimed with its arguments as the harness gave
        // them, which is how the hook announced it (section 30.2).
        let mut claimed = match self.claim(op.as_str(), &args) {
            Ok(claimed) => claimed,
            Err(message) => return text_result(message, true),
        };
        // No hook announced this call in the store held: the session's
        // hooks may have moved to another store at its last prompt.
        if claimed["session"].is_null() && self.moved() {
            claimed = match self.claim(op.as_str(), &args) {
                Ok(claimed) => claimed,
                Err(message) => return text_result(message, true),
            };
        }
        // Where the session sits is the client's to say, not the model's.
        if let Some(given) = args.as_object_mut() {
            for key in tools::CLIENT_ARGS {
                given.remove(key);
            }
        }
        if op == Operation::Scope
            && let Err(message) = tools::model_scope_args(&args)
        {
            return text_result(message, true);
        }
        let mut caller = Caller::session(self.session.clone());
        let client = match self.client() {
            Ok(client) => client,
            Err(message) => return text_result(message, true),
        };
        if let Some(session) = claimed["session"].as_str() {
            caller.session = Some(session.to_owned());
            caller.step = claimed["step"].as_u64();
            caller.call_id = claimed["call_id"].as_str().map(str::to_owned);
        }
        if args.get("working_folder").is_none()
            && let Ok(folder) = std::env::current_dir()
        {
            args["working_folder"] = json!(folder.to_string_lossy());
        }
        crate::home::seat_args(&mut args, op.as_str(), None, None);
        // A call no session has claimed is still a call from this project:
        // it is read and written in the project's scope, never in the root.
        if caller.session.is_none() && op.audience() == Audience::Model {
            crate::home::seat_outside_session(&mut args, None);
        }
        let outcome = client.ask(&caller, op.as_str(), args);
        // The reply carries the lines of a point to the model, and no hook
        // prints them: the point is confirmed shown here (section 9.4).
        // Left unconfirmed, its elements would be offered a second time at
        // the next action.
        if op != Operation::Point
            && let Ok(Ok(result)) = &outcome
            && let Some(point) = result["point"].as_str()
        {
            let _ = client.ask(&caller, "shown", json!({ "point": point }));
        }
        if caller.session.is_some() {
            self.session = caller.session;
        }
        match outcome {
            Ok(Ok(result)) => text_result(tools::render(&result), false),
            Ok(Err(refusal)) => text_result(
                format!("{}: {}", refusal.code.as_str(), refusal.message),
                true,
            ),
            Err(error) => {
                self.client = None;
                text_result(
                    format!("the store process could not be reached: {error}"),
                    true,
                )
            }
        }
    }

    /// Answers one message of the protocol. `None` for a notification,
    /// which has no answer.
    pub fn message(&mut self, message: &Value) -> Option<Value> {
        let id = message.get("id").cloned();
        let method = message["method"].as_str().unwrap_or_default();
        let result = match method {
            "initialize" => {
                // The store process is started now, so that the first hook
                // of the session finds it ready.
                let _ = self.client();
                Ok(json!({
                    "protocolVersion": message["params"]["protocolVersion"]
                        .as_str()
                        .unwrap_or(MCP_VERSION),
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "mem", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": tools::INSTRUCTIONS,
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools::listed() })),
            "tools/call" => {
                let params = &message["params"];
                match params["name"].as_str() {
                    Some(tool) => Ok(self.call(tool, params["arguments"].clone())),
                    None => Err((-32602, "`name` is missing".to_owned())),
                }
            }
            _ => Err((-32601, format!("`{method}` is not a method of this server"))),
        };
        // A message with no id is a notification: whatever it was, it is
        // not answered.
        let id = id?;
        Some(match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": code, "message": message },
            }),
        })
    }

    /// Serves the lines of `input` until it ends, answering on `output`.
    pub fn serve(&mut self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let answer = match serde_json::from_str::<Value>(&line) {
                Ok(message) => self.message(&message),
                Err(error) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("the line is not JSON: {error}") },
                })),
            };
            if let Some(answer) = answer {
                writeln!(output, "{answer}")?;
                output.flush()?;
            }
        }
        Ok(())
    }
}

/// `mem mcp`: serves the standard input and output until the harness
/// closes them. Gives the exit code.
pub fn run() -> i32 {
    let mut server = ToolServer::default();
    let input = std::io::stdin().lock();
    let output = std::io::stdout().lock();
    match server.serve(input, output) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}
