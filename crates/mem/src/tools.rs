// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The commands of the model as the tool server lists them and as the
//! command line reads them (SPEC.md section 30.3): one description of
//! each, used by both, so that a tool and its command take the same
//! arguments.

use mem_types::{Check, Operation};
use serde_json::{Map, Value, json};

/// What the tool server tells the model about itself: short, because it is
/// in the context of every session.
pub const INSTRUCTIONS: &str = "A memory that calls its own contents to mind. A block that \
opens with a tag whose first word is memory (memory offered, memory pending and so on) is the \
memory speaking: elements it is reminding you of, with their ids. Consider each element of an \
offered block and answer it with mem_respond, even if only to say `later`: one left \
unanswered comes back more insistently. The pending list is what waits its turn; nothing on \
it needs an answer. Answer an element when you weigh it, in the same reply as the step it bears on, \
not at the end of the work. A procedure or caution is something to weigh, not an order; \
`declined` and `not_applicable` are honest answers. Write what is worth keeping with \
mem_write, look things up with mem_search, and use mem_fade on an element that came up but \
should not have. Where the memory names a command such as `mem rate better`, the tool of that \
name (mem_rate) does the same. Each project has a store of its own; mem_store moves the \
project to the common store, and only when the user says to.";

fn text(about: &str) -> Value {
    json!({ "type": "string", "description": about })
}

fn trigger() -> Value {
    json!({
        "type": "object",
        "properties": {
            "type": { "type": "string", "enum": ["keyword", "path", "tool", "time"] },
            "pattern": { "type": "string" },
        },
        "required": ["type", "pattern"],
    })
}

fn element_fields() -> Map<String, Value> {
    let fields = json!({
        "gist": text("One line that says it."),
        "body": text("The rest, if a line is not enough."),
        "triggers": {
            "type": "array",
            "items": trigger(),
            "description": "What should call it to mind: a keyword in the input, a path glob, a tool's name, or a time.",
        },
        "when": text("Procedure or caution: the situation it applies in."),
        "do": text("Procedure or caution: what to do, or to avoid."),
        "why": text("Procedure or caution: the reason, so it can be weighed."),
        "check": {
            "type": "object",
            "description": format!("Procedure or caution: how to tell it was followed. One of {}.", Check::FORMS),
        },
        "expect": { "type": "string", "enum": ["seen", "not_seen"] },
        "sources": {
            "type": "array",
            "items": { "type": "string" },
            "description": "Ids it was learned from: elements (e12) or reference chunks (c3).",
        },
    });
    match fields {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

/// What a command of the model is for, and the arguments it takes. `None`
/// for an operation that is not a command of the model.
pub fn describe(op: Operation) -> Option<(&'static str, Value)> {
    let id = || text("The id as the memory printed it, such as e12.");
    Some(match op {
        Operation::Write => {
            let mut properties = element_fields();
            properties.insert(
                "kind".into(),
                json!({ "type": "string", "enum": ["fact", "commitment", "procedure", "caution"] }),
            );
            (
                "Keep something: a fact, a commitment to come back to, a procedure, or a caution.",
                object(Value::Object(properties), &["kind", "gist"]),
            )
        }
        Operation::Look => (
            "Read one element or reference chunk in full.",
            object(
                json!({ "id": text("An element (e12) or a chunk (c3).") }),
                &["id"],
            ),
        ),
        Operation::Search => (
            "Search the memory and the indexed documents by meaning and by exact words.",
            object(
                json!({
                    "words": text("What to look for."),
                    "mode": {
                        "type": "string",
                        "enum": ["plain", "cover", "exact"],
                        "description": "plain: the nearest. cover: results that between them cover the words. exact: the words as written.",
                    },
                    "page": { "type": "integer", "minimum": 1 },
                }),
                &["words"],
            ),
        ),
        Operation::Respond => (
            "Answer an element the memory brought up, or several that take the same answer.",
            object(
                json!({
                    "id": id(),
                    "ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "In place of id: several elements that take the same answer, such as [\"e3\", \"e7\"] with not_applicable. All are answered or none.",
                    },
                    "response": {
                        "type": "string",
                        "enum": ["note", "used", "later", "resolve", "followed", "adapted", "declined", "not_applicable"],
                        "description": "Fact or caution: note, used. Commitment: resolve. Procedure or caution: followed, adapted, declined. Any: later, not_applicable. An element answered declined or not_applicable stays away while the same work goes on.",
                    },
                    "note": text("A word on why, kept with the answer."),
                    "rounds": { "type": "integer", "minimum": 1, "description": "With later: bring it back after this many rounds." },
                    "trigger": { "description": "With later: bring it back on this instead.", "type": "object" },
                }),
                &["response"],
            ),
        ),
        Operation::Revise => {
            let mut properties = element_fields();
            properties.insert("id".into(), id());
            (
                "Replace an element's text with a better version. What was learned about it is kept.",
                object(Value::Object(properties), &["id"]),
            )
        }
        Operation::Fade => (
            "Take back the attention an element gained lately, so that a better one comes before it. Nothing is erased.",
            object(json!({ "id": id() }), &["id"]),
        ),
        Operation::List => (
            "List what the memory holds, a page at a time.",
            object(json!({ "page": { "type": "integer", "minimum": 1 } }), &[]),
        ),
        Operation::Pending => (
            "List the elements waiting for an answer.",
            object(json!({}), &[]),
        ),
        Operation::Rate => (
            "Say how the stretch of work since the last rating went, as it seems to you.",
            object(
                json!({ "rating": { "type": "string", "enum": ["worse", "usual", "better"] } }),
                &["rating"],
            ),
        ),
        Operation::Index => (
            "Index a document so that its parts can be found by search, or remove it from the index.",
            object(
                json!({
                    "path": text("The file."),
                    "remove": { "type": "boolean" },
                }),
                &["path"],
            ),
        ),
        Operation::Idle => (
            "Review the memory while nothing else is asked: begin a pass, take the next thing to review, keep an element, end the pass.",
            object(
                json!({
                    "cmd": { "type": "string", "enum": ["begin", "next", "keep", "end"] },
                    "id": text("With keep: the element."),
                }),
                &["cmd"],
            ),
        ),
        _ => return None,
    })
}

/// The arguments a command takes by place on the command line, before any
/// `--name value`. The last may take every word that is left.
pub fn by_place(op: Operation) -> &'static [&'static str] {
    match op {
        Operation::Look | Operation::Fade | Operation::Revise => &["id"],
        Operation::Search => &["words"],
        Operation::Respond => &["id", "response"],
        Operation::Rate => &["rating"],
        Operation::Index | Operation::Backup | Operation::Export | Operation::Import => &["path"],
        Operation::Idle => &["cmd", "id"],
        Operation::Point => &["kind", "name"],
        Operation::Shown => &["point"],
        Operation::Acted => &["name"],
        _ => &[],
    }
}

/// The tool that says or changes which store the project uses. It is not
/// an operation of the store: the tool server and the command line answer
/// it themselves (section 30.4).
pub const STORE_TOOL: &str = "mem_store";

/// Whether a tool call, by the name the harness gives it, is the store
/// tool.
pub fn is_store_tool(tool: &str) -> bool {
    tool == STORE_TOOL || tool.ends_with("__mem_store")
}

fn store_tool() -> Value {
    json!({
        "name": STORE_TOOL,
        "description": "Which store this project's memory is kept in. Each project has its own, empty to begin with. With no argument, says which is in use. `common` moves this project to the store shared by every project that was told to use it; `project` moves it back. Change it only when the user says to.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "use": { "type": "string", "enum": ["project", "common"] },
            },
            "required": [],
        },
    })
}

/// The tools of the tool server, as `tools/list` gives them.
pub fn listed() -> Vec<Value> {
    Operation::ALL
        .into_iter()
        .filter_map(|op| {
            let (about, schema) = describe(op)?;
            // The answer to an element belongs in the reply that weighs it,
            // so its tool is there from the start; a harness that loads
            // tools on demand would otherwise put a step between the two.
            let mut tool = json!({
                "name": op.tool_name()?,
                "description": about,
                "inputSchema": schema,
            });
            if op == Operation::Respond {
                tool["_meta"] = json!({ "anthropic/alwaysLoad": true });
            }
            Some(tool)
        })
        .chain(std::iter::once(store_tool()))
        .collect()
}

/// The operation a tool of the tool server stands for.
pub fn operation_of(tool: &str) -> Option<Operation> {
    Operation::ALL
        .into_iter()
        .find(|op| op.tool_name().as_deref() == Some(tool))
}

/// A result as text for the model or the terminal: what it names (an id, a
/// count) one to a line, then the frames.
pub fn render(result: &Value) -> String {
    let mut lines = Vec::new();
    match result {
        Value::Null => {}
        Value::Object(map) => {
            for (key, value) in map {
                match value {
                    Value::Null => {}
                    _ if key == "frames" => {}
                    Value::String(text) => lines.push(format!("{key}: {text}")),
                    other => lines.push(format!("{key}: {other}")),
                }
            }
            for frame in map
                .get("frames")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                match frame {
                    Value::String(text) => lines.push(text.clone()),
                    other => lines.push(other.to_string()),
                }
            }
        }
        Value::String(text) => lines.push(text.clone()),
        other => lines.push(other.to_string()),
    }
    lines.join("\n")
}

/// The frames of a result alone, as one text; empty when it has none.
pub fn frames_of(result: &Value) -> String {
    result["frames"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|frame| !frame.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use mem_types::Audience;

    #[test]
    fn r30_3_every_command_of_the_model_is_a_tool_and_nothing_else_is() {
        for op in Operation::ALL {
            let for_model = op.audience() == Audience::Model;
            assert_eq!(describe(op).is_some(), for_model, "{op}");
            if let Some(name) = op.tool_name() {
                assert_eq!(operation_of(&name), Some(op));
            }
        }
        let tools = listed();
        // The eleven commands of the model, and the store tool.
        assert_eq!(tools.len(), 12);
        assert!(is_store_tool("mcp__plugin_mem_mem__mem_store"));
        assert!(operation_of(STORE_TOOL).is_none());
        for tool in &tools {
            assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
            let required = tool["inputSchema"]["required"]
                .as_array()
                .expect("required");
            for name in required {
                let name = name.as_str().expect("a name");
                assert!(
                    tool["inputSchema"]["properties"].get(name).is_some(),
                    "{tool} requires {name} and does not describe it"
                );
            }
        }
    }

    #[test]
    fn r30_3_a_result_prints_what_it_names_and_then_its_frames() {
        let result = json!({ "id": "e3", "point": null, "frames": ["<memory offered>\na\n</memory>", "<memory reply>\nb\n</memory>"] });
        assert_eq!(
            render(&result),
            "id: e3\n<memory offered>\na\n</memory>\n<memory reply>\nb\n</memory>"
        );
        assert_eq!(
            frames_of(&result),
            "<memory offered>\na\n</memory>\n<memory reply>\nb\n</memory>"
        );
        assert_eq!(render(&Value::Null), "");
        assert_eq!(frames_of(&json!({ "frames": [] })), "");
    }
}
