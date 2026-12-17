// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Reading a model instance's transcript: a JSON-lines file `agent-*.jsonl`
//! as Claude Code writes it for a sub-agent.
//!
//! What the format is, as observed in real files:
//!
//! - One line per record. Records of the conversation have a top-level
//!   `type` of `user` or `assistant`, a `timestamp` (UTC) and a `message`.
//!   Other lines (`attachment`, `api-request-blob`, `api-request-shape`,
//!   `data-flow-records` and so on) are bookkeeping and are skipped; some of
//!   them repeat the text of the conversation.
//! - The opening prompt is the `user` records before the first `assistant`
//!   record, whose `message.content` is a text (or text blocks). A workflow
//!   agent has two of them.
//! - One model message is written as one line per content block. The lines of
//!   a message share `message.id` and each repeats the message's `usage`, so
//!   a message's figures are counted once.
//! - `message.usage.output_tokens_details.thinking_tokens` is the thinking of
//!   the message. The text of the thinking is empty.
//! - A `tool_use` block carries the tool's name and input; for the Bash tool
//!   the command is `input.command`.
//!
//! A step (live-test.md section 9) is one model message.

use crate::json::Json;
use crate::util::{parse_iso_ms, slashed};
use std::path::{Path, PathBuf};

/// One tool call of a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub tool: String,
    /// `input.command`, when the input has one (the Bash tool).
    pub command: Option<String>,
    /// Every text in the tool's input, for the contamination check.
    pub strings: Vec<String>,
}

/// One model message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub msg_id: String,
    pub model: String,
    /// Thinking tokens of the message; `None` when the transcript gives no
    /// figure for it.
    pub thinking: Option<u64>,
    pub output: u64,
    /// Input tokens of the message's request, cached ones included.
    pub input: u64,
    pub calls: Vec<ToolCall>,
    /// When the model's input for this message was complete: the stamp of the
    /// last `user` record before the message's first line.
    pub start_ms: Option<i64>,
    /// The stamp of the message's last line.
    pub end_ms: Option<i64>,
}

impl Step {
    /// The time the model took to produce the message.
    pub fn elapsed_ms(&self) -> i64 {
        match (self.start_ms, self.end_ms) {
            (Some(a), Some(b)) if b >= a => b - a,
            _ => 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transcript {
    pub path: PathBuf,
    /// The text of the opening prompt (its records joined by a line break).
    pub opening: String,
    pub opening_ms: Option<i64>,
    /// The last stamp of a `user` or `assistant` record.
    pub last_ms: Option<i64>,
    pub steps: Vec<Step>,
    /// The file says of itself that it was made by hand (a line with
    /// `"type":"fake-transcript"`). Only the tests write such files.
    pub fake: bool,
    pub lines: usize,
    /// Lines that are not JSON (a line still being written, for instance).
    pub bad_lines: usize,
}

impl Transcript {
    /// From the opening prompt to the last record.
    pub fn elapsed_ms(&self) -> i64 {
        match (self.opening_ms, self.last_ms) {
            (Some(a), Some(b)) if b >= a => b - a,
            _ => 0,
        }
    }
}

/// The text of a `user` record that is a prompt: a plain text, or its text
/// blocks. A record that only carries tool results has none.
fn user_text(v: &Json) -> Option<String> {
    match v.path(&["message", "content"])? {
        Json::Str(s) => Some(s.clone()),
        Json::Arr(blocks) => {
            let parts: Vec<&str> = blocks
                .iter()
                .filter(|b| b.get("type").and_then(Json::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Json::as_str))
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join("\n"))
            }
        }
        _ => None,
    }
}

fn max_opt(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, None) => x,
        (None, y) => y,
    }
}

/// Reads a transcript from its text. With `opening_only` it stops at the
/// first model message.
pub fn parse(path: &Path, text: &str, opening_only: bool) -> Transcript {
    let mut t = Transcript {
        path: path.to_path_buf(),
        opening: String::new(),
        opening_ms: None,
        last_ms: None,
        steps: Vec::new(),
        fake: false,
        lines: 0,
        bad_lines: 0,
    };
    let mut seen_assistant = false;
    let mut last_input_ms: Option<i64> = None;
    let mut seen_tools: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        t.lines += 1;
        // Cheap skip of the bulky bookkeeping lines.
        if line.starts_with("{\"type\":\"api-request") {
            continue;
        }
        let v = match Json::parse(line) {
            Ok(v) => v,
            Err(_) => {
                t.bad_lines += 1;
                continue;
            }
        };
        let ts = v.get("timestamp").and_then(Json::as_str).and_then(parse_iso_ms);
        match v.get("type").and_then(Json::as_str) {
            Some("fake-transcript") => t.fake = true,
            Some("user") => {
                if !seen_assistant {
                    if let Some(text) = user_text(&v) {
                        if !t.opening.is_empty() {
                            t.opening.push('\n');
                        }
                        t.opening.push_str(&text);
                        if t.opening_ms.is_none() {
                            t.opening_ms = ts;
                        }
                    }
                }
                last_input_ms = max_opt(last_input_ms, ts);
                t.last_ms = max_opt(t.last_ms, ts);
            }
            Some("assistant") => {
                seen_assistant = true;
                if opening_only {
                    break;
                }
                let Some(msg) = v.get("message") else { continue };
                let model = msg.get("model").and_then(Json::as_str).unwrap_or("").to_string();
                if model == "<synthetic>" {
                    // A message the client wrote itself (an error notice):
                    // not a step of the model.
                    continue;
                }
                t.last_ms = max_opt(t.last_ms, ts);
                let id = msg
                    .get("id")
                    .and_then(Json::as_str)
                    .or_else(|| v.get("uuid").and_then(Json::as_str))
                    .unwrap_or("")
                    .to_string();
                let k = match t.steps.iter().position(|s| s.msg_id == id) {
                    Some(k) => k,
                    None => {
                        t.steps.push(Step {
                            msg_id: id,
                            model,
                            thinking: None,
                            output: 0,
                            input: 0,
                            calls: Vec::new(),
                            start_ms: last_input_ms,
                            end_ms: None,
                        });
                        t.steps.len() - 1
                    }
                };
                let step = &mut t.steps[k];
                step.end_ms = max_opt(step.end_ms, ts);
                if let Some(u) = msg.get("usage") {
                    // The lines of a message repeat its usage. Should a line
                    // carry a running figure, the largest is the message's.
                    if let Some(th) = u.path(&["output_tokens_details", "thinking_tokens"]).and_then(Json::as_u64) {
                        step.thinking = Some(step.thinking.map_or(th, |x| x.max(th)));
                    }
                    let n = |k: &str| u.get(k).and_then(Json::as_u64).unwrap_or(0);
                    step.output = step.output.max(n("output_tokens"));
                    step.input =
                        step.input.max(n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"));
                }
                if let Some(blocks) = msg.get("content").and_then(Json::as_arr) {
                    for b in blocks {
                        if b.get("type").and_then(Json::as_str) != Some("tool_use") {
                            continue;
                        }
                        let tool_id = b.get("id").and_then(Json::as_str).unwrap_or("").to_string();
                        if !tool_id.is_empty() {
                            if seen_tools.contains(&tool_id) {
                                continue;
                            }
                            seen_tools.push(tool_id);
                        }
                        let mut strings = Vec::new();
                        if let Some(input) = b.get("input") {
                            input.strings(&mut strings);
                        }
                        step.calls.push(ToolCall {
                            tool: b.get("name").and_then(Json::as_str).unwrap_or("").to_string(),
                            command: b.path(&["input", "command"]).and_then(Json::as_str).map(str::to_string),
                            strings,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    t
}

/// Reads a whole transcript file.
pub fn read(path: &Path) -> Result<Transcript, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", slashed(path)))?;
    Ok(parse(path, &String::from_utf8_lossy(&bytes), false))
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 16 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, depth + 1, out);
        } else if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            if name.starts_with("agent-") && name.ends_with(".jsonl") {
                out.push(p);
            }
        }
    }
}

/// The transcripts under `dir` (at any depth) whose opening prompt contains
/// the token, in order of their opening. A token that only appears later in a
/// file (quoted in a tool's output, say) does not count.
pub fn find(dir: &Path, token: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    walk(dir, 0, &mut files);
    let needle = token.as_bytes();
    let mut hits: Vec<(Option<i64>, PathBuf)> = Vec::new();
    for f in files {
        let Ok(bytes) = std::fs::read(&f) else { continue };
        if needle.is_empty() || !bytes.windows(needle.len()).any(|w| w == needle) {
            continue;
        }
        let t = parse(&f, &String::from_utf8_lossy(&bytes), true);
        if t.opening.contains(token) {
            hits.push((t.opening_ms, f));
        }
    }
    hits.sort();
    hits.into_iter().map(|h| h.1).collect()
}

/// For the tests: the lines of a hand-made transcript in the real format.
/// The first line marks the file as fake.
pub mod fake {
    use crate::json::quote;
    use crate::util::iso_from_ms;

    pub struct FakeStep {
        pub thinking: u64,
        pub output: u64,
        /// Bash commands, one tool call each.
        pub commands: Vec<String>,
        /// When the message was complete.
        pub at_ms: i64,
    }

    pub fn write(prompt: &str, start_ms: i64, steps: &[FakeStep]) -> String {
        let mut out = String::new();
        out.push_str("{\"type\":\"fake-transcript\",\"note\":\"made by hand for a test of the lab harness; not a model\"}\n");
        out.push_str(&format!(
            "{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":{}}},\"uuid\":\"u0\",\"timestamp\":{}}}\n",
            quote(prompt),
            quote(&iso_from_ms(start_ms))
        ));
        for (k, s) in steps.iter().enumerate() {
            let usage = format!(
                "\"usage\":{{\"input_tokens\":3,\"cache_creation_input_tokens\":100,\"cache_read_input_tokens\":1000,\"output_tokens\":{},\"output_tokens_details\":{{\"thinking_tokens\":{}}}}}",
                s.output, s.thinking
            );
            let head = format!("\"model\":\"fake-model\",\"id\":\"msg_fake_{k}\",\"type\":\"message\",\"role\":\"assistant\"");
            // As in a real file: one line per content block, each repeating
            // the usage.
            out.push_str(&format!(
                "{{\"message\":{{{head},\"content\":[{{\"type\":\"thinking\",\"thinking\":\"\"}}],{usage}}},\"type\":\"assistant\",\"uuid\":\"a{k}t\",\"timestamp\":{}}}\n",
                quote(&iso_from_ms(s.at_ms))
            ));
            for (j, c) in s.commands.iter().enumerate() {
                out.push_str(&format!(
                    "{{\"message\":{{{head},\"content\":[{{\"type\":\"tool_use\",\"id\":\"toolu_fake_{k}_{j}\",\"name\":\"Bash\",\"input\":{{\"command\":{},\"description\":\"step\"}}}}],{usage}}},\"type\":\"assistant\",\"uuid\":\"a{k}c{j}\",\"timestamp\":{}}}\n",
                    quote(c),
                    quote(&iso_from_ms(s.at_ms))
                ));
                out.push_str(&format!(
                    "{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":[{{\"tool_use_id\":\"toolu_fake_{k}_{j}\",\"type\":\"tool_result\",\"content\":\"ok\"}}]}},\"uuid\":\"r{k}c{j}\",\"timestamp\":{}}}\n",
                    quote(&iso_from_ms(s.at_ms + 1))
                ));
            }
        }
        out
    }
}
