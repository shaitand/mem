// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Synthetic transcripts in the shape the packaged harness writes
//! (SPEC.md section 11, "Reading a transcript").
//!
//! For tests, of this crate and of the parts that call it (the hooks are
//! tested "against recorded inputs", section 27). Every text in a
//! transcript made here is invented by the test that makes it; nothing is
//! copied from a real session. The shape is the real one: one line per
//! content block, the lines of a reply sharing `message.id` and each
//! repeating the reply's usage, tool results on `user` lines, and fields
//! the reader has no use for.

use serde_json::{Value, json};

/// What the lines of one reply share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyHead {
    /// The reply id (`message.id`).
    pub id: String,
    /// The model's name.
    pub model: String,
    /// The thinking-token figure of the usage; `None` leaves the figure
    /// out, as a harness that records none does.
    pub thinking_tokens: Option<u64>,
    /// The output-token figure of the usage; `None` leaves the usage out
    /// altogether.
    pub output_tokens: Option<u64>,
    /// The output of the usage's one iteration; `None` writes no
    /// iterations. A record carried over from another session has its
    /// real output here and 0 as its own figure.
    pub iterations_output: Option<u64>,
    /// Whether the records are a sub-agent's.
    pub sidechain: bool,
}

impl ReplyHead {
    /// A reply with these figures.
    pub fn new(id: &str, thinking_tokens: u64, output_tokens: u64) -> Self {
        ReplyHead {
            id: id.to_owned(),
            model: "fixture-model".to_owned(),
            thinking_tokens: Some(thinking_tokens),
            output_tokens: Some(output_tokens),
            iterations_output: None,
            sidechain: false,
        }
    }

    /// A reply whose records carry no usage at all.
    pub fn bare(id: &str) -> Self {
        ReplyHead {
            id: id.to_owned(),
            model: "fixture-model".to_owned(),
            thinking_tokens: None,
            output_tokens: None,
            iterations_output: None,
            sidechain: false,
        }
    }
}

/// The text of a transcript, built line by line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptText {
    text: String,
    records: u64,
}

impl TranscriptText {
    /// An empty transcript.
    pub fn new() -> Self {
        TranscriptText::default()
    }

    /// The text so far.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The text so far, as bytes.
    pub fn as_bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    /// How many bytes the text has.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// Whether nothing has been written.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Writes text exactly as given, with no line break added: a broken
    /// line, a line cut short.
    pub fn raw(&mut self, text: &str) -> &mut Self {
        self.text.push_str(text);
        self
    }

    /// Writes one record as one line.
    pub fn record(&mut self, record: &Value) -> &mut Self {
        self.text.push_str(&record.to_string());
        self.text.push('\n');
        self
    }

    /// The fields every record of the conversation carries.
    fn envelope(&mut self, kind: &str, sidechain: bool, message: Value) -> Value {
        self.records += 1;
        let n = self.records;
        json!({
            "type": kind,
            "uuid": format!("rec-{n}"),
            "parentUuid": if n > 1 { json!(format!("rec-{}", n - 1)) } else { Value::Null },
            "timestamp": format!("2026-01-01T00:{:02}:{:02}.000Z", (n / 60) % 60, n % 60),
            "sessionId": "fixture-session",
            "isSidechain": sidechain,
            "userType": "external",
            "version": "0.0.0",
            "message": message,
        })
    }

    /// Writes a line of the harness's own bookkeeping, which is no record
    /// of the conversation.
    pub fn bookkeeping(&mut self, kind: &str) -> &mut Self {
        let line = json!({"type": kind, "sessionId": "fixture-session", "data": {"n": 1}});
        self.record(&line)
    }

    /// Writes an input: what a person, or the harness in a person's
    /// place, gave the model to work on.
    pub fn input(&mut self, text: &str) -> &mut Self {
        let mut record = self.envelope("user", false, json!({"role": "user", "content": text}));
        record["promptSource"] = json!("sdk");
        self.record(&record)
    }

    /// Writes a note of the harness on a `user` line: not an input.
    pub fn note(&mut self, text: &str) -> &mut Self {
        let mut record = self.envelope("user", false, json!({"role": "user", "content": text}));
        record["isMeta"] = json!(true);
        self.record(&record)
    }

    /// Writes one line of a reply holding one content block.
    pub fn block(&mut self, reply: &ReplyHead, block: Value) -> &mut Self {
        let mut message = json!({
            "id": reply.id,
            "type": "message",
            "role": "assistant",
            "model": reply.model,
            "content": [block],
            "stop_reason": "tool_use",
            "stop_sequence": null,
        });
        if let Some(output) = reply.output_tokens {
            let mut usage = json!({
                "input_tokens": 3,
                "cache_read_input_tokens": 1000,
                "output_tokens": output,
                "service_tier": "standard",
            });
            if let Some(thinking) = reply.thinking_tokens {
                usage["output_tokens_details"] = json!({"thinking_tokens": thinking});
            }
            if let Some(iteration) = reply.iterations_output {
                usage["iterations"] = json!([{"type": "message", "output_tokens": iteration}]);
            }
            message["usage"] = usage;
        }
        let mut record = self.envelope("assistant", reply.sidechain, message);
        record["requestId"] = json!(format!("req-{}", reply.id));
        self.record(&record)
    }

    /// Writes a thinking block of a reply. An empty text is a block with
    /// only a signature.
    pub fn thinking(&mut self, reply: &ReplyHead, text: &str) -> &mut Self {
        self.block(
            reply,
            json!({"type": "thinking", "thinking": text, "signature": "c2lnbmF0dXJl"}),
        )
    }

    /// Writes a text block of a reply.
    pub fn text(&mut self, reply: &ReplyHead, text: &str) -> &mut Self {
        self.block(reply, json!({"type": "text", "text": text}))
    }

    /// Writes a call of a reply: a `tool_use` block.
    pub fn call(
        &mut self,
        reply: &ReplyHead,
        call_id: &str,
        tool: &str,
        input: Value,
    ) -> &mut Self {
        self.block(
            reply,
            json!({"type": "tool_use", "id": call_id, "name": tool, "input": input}),
        )
    }

    /// Writes the result of a call, on a `user` line.
    pub fn result(&mut self, call_id: &str, text: &str) -> &mut Self {
        let message = json!({
            "role": "user",
            "content": [{"type": "tool_result", "tool_use_id": call_id, "content": text}],
        });
        let mut record = self.envelope("user", false, message);
        record["toolUseResult"] = json!({"stdout": text, "stderr": ""});
        self.record(&record)
    }
}
