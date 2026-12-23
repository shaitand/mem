// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The command line (SPEC.md section 30.3): `mem <operation> ...`.
//!
//! Every operation can be asked for here. A command of the model takes
//! the same arguments as its tool: by place where that reads well
//! (`mem respond e12 followed`), and by name (`--note "..."`). The session
//! is read from `MEM_SESSION` (section 30.2); a command with no session is
//! exposure only.

use crate::client::{Caller, Client};
use crate::home::{Home, SESSION_ENV};
use crate::tools;
use crate::{hook, mcp, serve};
use mem_types::{Audience, Operation};
use serde_json::{Map, Value, json};
use std::io::Read;
use std::time::Duration;

/// What `mem help` prints.
pub const USAGE: &str = "\
mem: a memory for language models

For the model (each is also a tool of the tool server):
  mem write --kind fact|commitment|procedure|caution --gist TEXT [--body TEXT]
            [--trigger TYPE:PATTERN]... [--when TEXT] [--do TEXT] [--why TEXT]
            [--check JSON] [--expect seen|not_seen] [--source ID]...
  mem look ID
  mem search WORDS... [--mode plain|cover|exact] [--page N]
  mem respond ID[,ID...] RESPONSE [--note TEXT] [--rounds N] [--trigger TYPE:PATTERN]
  mem revise ID [any field of write except --kind]
  mem fade ID
  mem list [--page N]
  mem pending
  mem rate worse|usual|better
  mem index PATH [--remove]
  mem idle begin|next|keep ID|end

For the harness:
  mem open-turn --input-text TEXT [--input-id ID]
  mem point prompt | mem point action NAME [--args JSON]
  mem shown POINT
  mem acted NAME [--args JSON]
  mem report --json JSON
  mem close-turn
  mem end-session
  mem idle run
  mem hook prompt|pre-tool|post-tool|stop|session-end    (reads the hook's input)
  mem mcp                                                (the tool server)

For the user:
  mem store [project|common]   which store this project uses, or a change of it
  mem serve [--stop]      the store process; it is started when needed
  mem stats | health | config | recompute
  mem backup [PATH] | export PATH | import PATH

Any operation also takes --json JSON, its arguments as one object ('-' reads them
from the input). Each project has a store of its own under the folder MEM_STORES
names; MEM_HOME names one store for everything. MEM_SESSION names the session.";

fn type_of(schema: Option<&Value>, key: &str) -> Option<String> {
    schema?["properties"][key]["type"]
        .as_str()
        .map(str::to_owned)
}

/// A value given on the command line, as the type its argument has.
fn typed(kind: Option<&str>, key: &str, word: &str) -> Result<Value, String> {
    let parsed = || serde_json::from_str::<Value>(word).ok();
    match kind {
        Some("string") => Ok(json!(word)),
        Some("integer") => word
            .parse::<u64>()
            .map(|n| json!(n))
            .map_err(|_| format!("--{key} takes a whole number")),
        Some("number") => word
            .parse::<f64>()
            .map(|n| json!(n))
            .map_err(|_| format!("--{key} takes a number")),
        Some("boolean") => match word {
            "true" => Ok(json!(true)),
            "false" => Ok(json!(false)),
            _ => Err(format!("--{key} takes true or false")),
        },
        _ if key == "trigger" || key == "triggers" => match parsed() {
            Some(value @ Value::Object(_)) => Ok(value),
            _ => match word.split_once(':') {
                Some((kind, pattern)) => Ok(json!({ "type": kind, "pattern": pattern })),
                None => Err(format!("--{key} takes TYPE:PATTERN")),
            },
        },
        Some("object") => match parsed() {
            Some(value @ Value::Object(_)) => Ok(value),
            _ => Err(format!("--{key} takes a JSON object")),
        },
        // An argument this program has no description of: a number, true,
        // false, null, an object or a list where the word is one, else
        // text.
        _ => Ok(match parsed() {
            Some(Value::String(_)) | None => json!(word),
            Some(value) => value,
        }),
    }
}

/// The arguments of an operation from the words after it on the command
/// line.
pub fn arguments(op: Operation, words: &[String]) -> Result<Value, String> {
    let schema = tools::describe(op).map(|(_, schema)| schema);
    let schema = schema.as_ref();
    let places = tools::by_place(op);
    let mut args = Map::new();
    let mut placed: Vec<String> = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let word = &words[at];
        at += 1;
        let Some(name) = word.strip_prefix("--") else {
            placed.push(word.clone());
            continue;
        };
        if name.is_empty() {
            placed.extend(words[at..].iter().cloned());
            break;
        }
        let mut key = name.replace('-', "_");
        if name == "json" {
            let given = words.get(at).ok_or("--json takes the arguments as JSON")?;
            at += 1;
            let text = if given == "-" {
                let mut text = String::new();
                std::io::stdin()
                    .read_to_string(&mut text)
                    .map_err(|error| format!("the input could not be read: {error}"))?;
                text
            } else {
                given.clone()
            };
            match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(given)) => args.extend(given),
                Ok(_) => return Err("--json takes a JSON object".into()),
                Err(error) => return Err(format!("--json is not JSON: {error}")),
            }
            continue;
        }
        // `--trigger` and `--source` may be given more than once.
        let plural = format!("{key}s");
        if type_of(schema, &key).is_none() && type_of(schema, &plural).as_deref() == Some("array") {
            key = plural;
        }
        let kind = type_of(schema, &key);
        let next = words.get(at).filter(|next| !next.starts_with("--"));
        let value = match (kind.as_deref(), next) {
            (Some("boolean"), None) => json!(true),
            (Some("boolean"), Some(next)) if next != "true" && next != "false" => json!(true),
            (None, None) => json!(true),
            (_, None) => return Err(format!("--{name} takes a value")),
            (Some("array"), Some(next)) => {
                at += 1;
                let item =
                    schema.and_then(|schema| schema["properties"][&key]["items"]["type"].as_str());
                let item = if key == "triggers" { None } else { item };
                typed(item, &key, next)?
            }
            (kind, Some(next)) => {
                at += 1;
                typed(kind, &key, next)?
            }
        };
        if kind.as_deref() == Some("array") {
            match args.entry(key).or_insert_with(|| json!([])) {
                Value::Array(items) => items.push(value),
                other => *other = json!([value]),
            }
        } else {
            args.insert(key, value);
        }
    }
    for (number, word) in placed.iter().enumerate() {
        let Some(key) = places.get(number).or(places.last()) else {
            return Err(format!("`{op}` takes no `{word}`"));
        };
        if number >= places.len() {
            // Words past the last place belong to it: `mem search two words`.
            if let Some(Value::String(text)) = args.get_mut(*key) {
                text.push(' ');
                text.push_str(word);
                continue;
            }
            return Err(format!("`{op}` takes no `{word}`"));
        }
        let kind = type_of(schema, key);
        args.insert(
            (*key).to_owned(),
            typed(kind.as_deref().or(Some("string")), key, word)?,
        );
    }
    Ok(Value::Object(args))
}

fn working_folder() -> Option<String> {
    std::env::current_dir()
        .ok()
        .map(|folder| folder.to_string_lossy().into_owned())
}

/// Runs one operation against the store process and prints its result.
/// Gives the exit code.
fn operation(op: Operation, words: &[String]) -> i32 {
    let mut args = match arguments(op, words) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("mem {op}: {message}");
            return 2;
        }
    };
    let home = match Home::from_env() {
        Ok(home) => home,
        Err(message) => {
            eprintln!("mem: {message}");
            return 2;
        }
    };
    let wait = Duration::from_millis(home.config.serve_wait);
    let mut client = match Client::connect(&home, wait, None) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("mem: the store process could not be reached: {error}");
            return 2;
        }
    };
    let mut caller = Caller::session(
        std::env::var(SESSION_ENV)
            .ok()
            .filter(|session| !session.is_empty()),
    );
    if op.audience() == Audience::Model {
        // A hook that saw this command being called has said which reply
        // of which session made it (section 30.2).
        if let Ok(claimed) = client.control("claim", json!({ "op": op.as_str(), "args": null }))
            && let Some(session) = claimed["session"].as_str()
            && caller.session.as_deref().is_none_or(|own| own == session)
        {
            caller.session = Some(session.to_owned());
            caller.step = claimed["step"].as_u64();
            caller.call_id = claimed["call_id"].as_str().map(str::to_owned);
        }
    }
    // Paths are taken against the folder the command is run in, and a turn
    // the command opens is a turn in that folder.
    if args.get("working_folder").is_none()
        && let Some(folder) = working_folder()
    {
        args["working_folder"] = json!(folder);
    }
    if op == Operation::CloseTurn
        && args.get("checks").is_none()
        && let Some(session) = &caller.session
    {
        // The client that closes the turn tests its file checks (section 12).
        let asked = client
            .control(
                "checks",
                json!({ "session": session, "working_folder": working_folder() }),
            )
            .unwrap_or(Value::Null);
        args["checks"] =
            crate::files::test_checks(&asked, home.config.doc_max, home.config.regex_max);
    }
    let outcome = client.ask(&caller, op.as_str(), args);
    client.bye();
    match outcome {
        Err(error) => {
            eprintln!("mem: the store process could not be reached: {error}");
            2
        }
        Ok(Err(refusal)) => {
            eprintln!("mem {op}: {}: {}", refusal.code.as_str(), refusal.message);
            1
        }
        Ok(Ok(result)) => {
            if op.audience() == Audience::User {
                let text = serde_json::to_string_pretty(&result).unwrap_or_default();
                println!("{text}");
                if op == Operation::Health && result["ok"] == json!(false) {
                    return 1;
                }
            } else {
                let text = tools::render(&result);
                if !text.is_empty() {
                    println!("{text}");
                }
            }
            0
        }
    }
}

/// `mem serve`: runs the store process, or with `--stop` asks the one
/// that is running to exit.
fn serve_command(words: &[String]) -> i32 {
    let home = match Home::from_env() {
        Ok(home) => home,
        Err(message) => {
            eprintln!("mem serve: {message}");
            return 2;
        }
    };
    if words.iter().any(|word| word == "--stop") {
        return match Client::connect_running(&home) {
            Ok(Some(client)) => {
                let _ = client.ask_to_exit();
                0
            }
            Ok(None) | Err(_) => 0,
        };
    }
    match serve::run(home) {
        Ok(serve::Ended::Served) => 0,
        Ok(serve::Ended::AlreadyRunning) => {
            eprintln!("mem serve: a store process already has this store open");
            0
        }
        Err(message) => {
            eprintln!("mem serve: {message}");
            1
        }
    }
}

/// Runs the program with the words of its command line, the program's
/// name left out. Gives the exit code.
pub fn run(words: &[String]) -> i32 {
    let Some(first) = words.first() else {
        println!("{USAGE}");
        return 0;
    };
    let rest = &words[1..];
    match first.as_str() {
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            0
        }
        "version" | "--version" | "-V" => {
            println!("mem {}", env!("CARGO_PKG_VERSION"));
            0
        }
        "serve" => serve_command(rest),
        "store" => match crate::home::store_command(rest.first().map(String::as_str), None) {
            Ok(text) => {
                println!("{text}");
                0
            }
            Err(message) => {
                eprintln!("mem store: {message}");
                2
            }
        },
        "mcp" => mcp::run(),
        "hook" => hook::run(rest),
        name => match Operation::from_name(name) {
            Some(op) => operation(op, rest),
            None => {
                eprintln!("mem: `{name}` is not an operation; `mem help` lists them");
                2
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &[&str]) -> Vec<String> {
        line.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn r30_3_a_command_takes_its_arguments_by_place_and_by_name() {
        let args = arguments(
            Operation::Respond,
            &words(&[
                "e12",
                "later",
                "--rounds",
                "3",
                "--note",
                "after the release",
            ]),
        )
        .expect("arguments");
        assert_eq!(
            args,
            json!({ "id": "e12", "response": "later", "rounds": 3, "note": "after the release" })
        );
        let args = arguments(
            Operation::Search,
            &words(&["release", "steps", "--mode", "cover"]),
        )
        .expect("arguments");
        assert_eq!(args, json!({ "words": "release steps", "mode": "cover" }));
        let args = arguments(Operation::Idle, &words(&["keep", "e4"])).expect("arguments");
        assert_eq!(args, json!({ "cmd": "keep", "id": "e4" }));
        let args =
            arguments(Operation::Index, &words(&["notes/a.md", "--remove"])).expect("arguments");
        assert_eq!(args, json!({ "path": "notes/a.md", "remove": true }));
    }

    #[test]
    fn r30_3_write_takes_several_triggers_and_sources() {
        let args = arguments(
            Operation::Write,
            &words(&[
                "--kind",
                "procedure",
                "--gist",
                "42",
                "--trigger",
                "keyword:deploy",
                "--trigger",
                "path:src/**/*.rs",
                "--source",
                "e1",
                "--source",
                "c2",
                "--check",
                r#"{"check":"tool_called","name":"Bash"}"#,
            ]),
        )
        .expect("arguments");
        assert_eq!(
            args,
            json!({
                "kind": "procedure",
                "gist": "42",
                "triggers": [
                    { "type": "keyword", "pattern": "deploy" },
                    { "type": "path", "pattern": "src/**/*.rs" },
                ],
                "sources": ["e1", "c2"],
                "check": { "check": "tool_called", "name": "Bash" },
            })
        );
    }

    #[test]
    fn r30_3_the_harness_operations_take_json_where_they_need_it() {
        let args = arguments(
            Operation::Point,
            &words(&["action", "Edit", "--args", r#"{"file_path":"a.rs"}"#]),
        )
        .expect("arguments");
        assert_eq!(
            args,
            json!({ "kind": "action", "name": "Edit", "args": { "file_path": "a.rs" } })
        );
        let args = arguments(Operation::Report, &words(&["--json", r#"{"steps":[]}"#]))
            .expect("arguments");
        assert_eq!(args, json!({ "steps": [] }));
        assert!(arguments(Operation::Pending, &words(&["extra"])).is_err());
        assert!(
            arguments(
                Operation::Respond,
                &words(&["e1", "used", "--rounds", "soon"])
            )
            .is_err()
        );
        assert!(arguments(Operation::Write, &words(&["--gist"])).is_err());
    }
}
