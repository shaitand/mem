// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Hostile input on the transcript reader and the other readers of this
//! crate (SPEC.md section 27, quality gates: "Property tests on every
//! parser: transcript reader"). No input makes a reader panic; no amount
//! is negative or more than the reply's usage states; every report built
//! passes the check of section 11.

use mem_attention::calls::CallTest;
use mem_attention::methods::{auto_method, measure, total};
use mem_attention::reader::ReaderState;
use mem_attention::report::{accept_report, build_report, check_report, parse_report};
use mem_attention::tokeniser::count_tokens;
use mem_attention::transcript::{
    FIGURE_MAX, ReadOptions, SYNTHETIC_MODEL, Transcript, timestamp_ms,
};
use mem_types::{BuiltinMethod, ReportSubject, SessionId};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Nothing is written into the project: a failing case is printed, not
/// kept in a file beside the sources.
fn config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn subject() -> ReportSubject {
    ReportSubject::Session(SessionId::from("s"))
}

/// Field names a transcript uses, so that hostile values land where the
/// reader looks.
const KEYS: [&str; 24] = [
    "type",
    "message",
    "id",
    "uuid",
    "content",
    "usage",
    "output_tokens",
    "output_tokens_details",
    "thinking_tokens",
    "model",
    "isSidechain",
    "isMeta",
    "isApiErrorMessage",
    "isCompactSummary",
    "name",
    "input",
    "command",
    "thinking",
    "text",
    "role",
    "tool_use_id",
    "session",
    "steps",
    "total",
];

/// Words a transcript uses, as values.
const WORDS: [&str; 12] = [
    "assistant",
    "user",
    "tool_use",
    "tool_result",
    "thinking",
    "text",
    "<synthetic>",
    "Bash",
    "mem look e1",
    "mcp__mem__mem_look",
    "msg_0",
    "",
];

fn leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        any::<f64>()
            .prop_map(|x| serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number)),
        ".{0,12}".prop_map(Value::from),
        prop::sample::select(WORDS.to_vec()).prop_map(Value::from),
    ]
}

/// Any JSON value, with the transcript's own field names for keys.
fn hostile() -> impl Strategy<Value = Value> {
    leaf().prop_recursive(4, 48, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            prop::collection::vec((prop::sample::select(KEYS.to_vec()), inner), 0..6).prop_map(
                |pairs| {
                    Value::Object(
                        pairs
                            .into_iter()
                            .map(|(key, value)| (key.to_owned(), value))
                            .collect(),
                    )
                }
            ),
        ]
    })
}

/// A token figure as a transcript might state it, with what it states:
/// the figure, where it is one.
fn figure() -> impl Strategy<Value = (Value, Option<u64>)> {
    prop_oneof![
        4 => (0u64..5000).prop_map(|n| (json!(n), Some(n))),
        1 => Just((json!(FIGURE_MAX), Some(FIGURE_MAX))),
        1 => Just((json!(FIGURE_MAX + 1), None)),
        1 => Just((json!(u64::MAX), None)),
        1 => (-5000i64..0).prop_map(|n| (json!(n), None)),
        1 => Just((json!(2.5), None)),
        1 => Just((json!("17"), None)),
        1 => Just((Value::Null, None)),
    ]
}

/// A usage, with the output and thinking figures it states.
fn usage() -> impl Strategy<Value = (Option<Value>, Option<u64>, Option<u64>)> {
    prop_oneof![
        1 => Just((None, None, None)),
        1 => Just((Some(json!("no usage here")), None, None)),
        1 => figure().prop_map(|(out, stated)| (Some(json!({"output_tokens": out})), stated, None)),
        4 => (figure(), figure(), iterations()).prop_map(
            |((out, stated_out), (think, stated_think), (iterations, stated_iterations))| {
                let mut usage = json!({
                    "output_tokens": out,
                    "output_tokens_details": {"thinking_tokens": think},
                });
                if let Some(iterations) = iterations {
                    usage["iterations"] = iterations;
                }
                // The output a usage states is its own figure or the sum
                // of its iterations, whichever is larger.
                (Some(usage), stated_out.max(stated_iterations), stated_think)
            }
        ),
    ]
}

/// The iterations of a usage, with the output they state together: the
/// sum of the figures among them, where there is one and it is a count
/// of tokens.
fn iterations() -> impl Strategy<Value = (Option<Value>, Option<u64>)> {
    prop_oneof![
        3 => Just((None, None)),
        1 => Just((Some(json!("none")), None)),
        1 => Just((Some(json!([7, null, "x"])), None)),
        3 => prop::collection::vec(figure(), 0..3).prop_map(|figures| {
            let stated: Vec<u64> = figures.iter().filter_map(|figure| figure.1).collect();
            let sum = stated.iter().fold(0u64, |sum, n| sum.saturating_add(*n));
            let together = (!stated.is_empty() && sum <= FIGURE_MAX).then_some(sum);
            let list = figures
                .iter()
                .map(|figure| json!({"type": "message", "output_tokens": figure.0}))
                .collect();
            (Some(Value::Array(list)), together)
        }),
    ]
}

fn block() -> impl Strategy<Value = Value> {
    let commands = prop::sample::select(vec![
        "mem look e1",
        "ls; mem list",
        "mem respond e2 used",
        "cargo test",
        "\"",
    ]);
    let tools = prop::sample::select(vec!["Read", "Bash", "PowerShell", "mcp__mem__mem_look", ""]);
    prop_oneof![
        3 => "[ a-zé日\\n.]{0,60}".prop_map(|text| json!({"type": "thinking", "thinking": text, "signature": "s"})),
        3 => "[ a-zé日\\n.]{0,60}".prop_map(|text| json!({"type": "text", "text": text})),
        3 => (0u8..5, tools, commands).prop_map(|(id, tool, command)| {
            json!({"type": "tool_use", "id": format!("call_{id}"), "name": tool, "input": {"command": command}})
        }),
        1 => Just(json!({"type": "tool_use"})),
        1 => Just(json!({"type": "tool_result", "tool_use_id": "call_0", "content": "ok"})),
        1 => Just(json!({"type": "redacted_thinking", "data": "xx"})),
        1 => hostile(),
    ]
}

fn content() -> impl Strategy<Value = Option<Value>> {
    prop_oneof![
        6 => prop::collection::vec(block(), 0..4).prop_map(|blocks| Some(Value::Array(blocks))),
        1 => "[ a-z]{0,30}".prop_map(|text| Some(Value::from(text))),
        1 => Just(None),
        1 => hostile().prop_map(Some),
    ]
}

/// One line of a hostile transcript, and what the test knows of it.
#[derive(Clone, Debug)]
struct Line {
    /// The line's text.
    text: String,
    /// The reply the line is a record of, when it is one: the key the
    /// reply's records share.
    reply: Option<String>,
    /// The output figure the line states, where it states one.
    output: Option<u64>,
    /// The thinking figure the line states, where it states one.
    thinking: Option<u64>,
}

/// A record of the conversation, well formed or not in ways the test can
/// follow.
fn record() -> impl Strategy<Value = Line> {
    let kind = prop_oneof![
        6 => Just(json!("assistant")),
        2 => Just(json!("user")),
        1 => Just(json!("system")),
        1 => Just(json!(17)),
    ];
    // The reply id: one of a few, or none, or not a text.
    let id = prop_oneof![
        6 => (0u8..4).prop_map(|n| (Some(json!(format!("msg_{n}"))), Some(format!("msg_{n}")))),
        1 => Just((None, None)),
        1 => Just((Some(json!(5)), None)),
        1 => Just((Some(json!("")), None)),
    ];
    let uuid = prop_oneof![
        4 => (0u8..8).prop_map(|n| Some(format!("rec_{n}"))),
        1 => Just(None),
    ];
    // Whether the record is a sub-agent's: only the value `true` says so.
    let sidechain = prop_oneof![
        4 => Just((None, false)),
        2 => Just((Some(json!(false)), false)),
        1 => Just((Some(json!(true)), true)),
        1 => Just((Some(json!("true")), false)),
    ];
    let model = prop_oneof![
        6 => Just((Some("fixture-model"), false)),
        1 => Just((Some(SYNTHETIC_MODEL), true)),
        1 => Just((None, false)),
    ];
    // What stands where the message should: 0 an object, 1 nothing, 2 a text.
    let message_form = prop_oneof![8 => Just(0u8), 1 => Just(1u8), 1 => Just(2u8)];
    (
        (kind, id, uuid, sidechain, model),
        (message_form, usage(), content(), any::<bool>(), hostile()),
    )
        .prop_map(
            |((kind, id, uuid, sidechain, model), (form, usage, content, api_error, extra))| {
                let mut message = serde_json::Map::new();
                if let Some(id) = &id.0 {
                    message.insert("id".into(), id.clone());
                }
                if let Some(model) = model.0 {
                    message.insert("model".into(), json!(model));
                }
                if let Some(usage) = &usage.0 {
                    message.insert("usage".into(), usage.clone());
                }
                if let Some(content) = content {
                    message.insert("content".into(), content);
                }
                let mut record = serde_json::Map::new();
                record.insert("type".into(), kind.clone());
                record.insert("extra".into(), extra);
                if let Some(uuid) = &uuid {
                    record.insert("uuid".into(), json!(uuid));
                }
                if let Some(flag) = sidechain.0 {
                    record.insert("isSidechain".into(), flag);
                }
                // One record in sixteen or so is marked as an error notice.
                let api_error = api_error && uuid.as_deref() == Some("rec_0");
                if api_error {
                    record.insert("isApiErrorMessage".into(), json!(true));
                }
                match form {
                    0 => {
                        record.insert("message".into(), Value::Object(message));
                    }
                    1 => {}
                    _ => {
                        record.insert("message".into(), json!("a text"));
                    }
                }
                let is_reply = kind == json!("assistant")
                    && !sidechain.1
                    && form == 0
                    && !model.1
                    && !api_error;
                let key = id.1.or(uuid);
                let reply = if is_reply { key } else { None };
                let stated = reply.is_some();
                Line {
                    text: Value::Object(record).to_string(),
                    output: usage.1.filter(|_| stated),
                    thinking: usage.2.filter(|_| stated),
                    reply,
                }
            },
        )
}

/// A line that is no record: broken JSON, other JSON, or nothing.
fn junk() -> impl Strategy<Value = Line> {
    prop_oneof![
        "[^\\n]{0,40}",
        Just(String::new()),
        Just(
            "{\"type\":\"assistant\",\"message\":{\"id\":\"msg_0\",\"usage\":{\"output_tokens\":1"
                .to_owned()
        ),
        hostile().prop_map(|value| value.to_string()),
    ]
    .prop_map(|text| {
        // A junk line that happens to be an object is the reader's to
        // classify; the test only follows lines that cannot be records.
        let text =
            if text.trim_start().starts_with('{') && serde_json::from_str::<Value>(&text).is_ok() {
                format!("#{text}")
            } else {
                text
            };
        Line {
            text,
            reply: None,
            output: None,
            thinking: None,
        }
    })
}

fn lines() -> impl Strategy<Value = Vec<Line>> {
    prop::collection::vec(prop_oneof![5 => record(), 1 => junk()], 0..24)
}

fn bytes_of(lines: &[Line]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for line in lines {
        bytes.extend_from_slice(line.text.as_bytes());
        bytes.push(b'\n');
    }
    bytes
}

/// What holds for any transcript, whatever was read: its parts agree,
/// every amount is within what the reply's usage states, and the report
/// of any stretch of replies passes the check of section 11.
fn holds_for_any(transcript: &Transcript) -> Result<(), TestCaseError> {
    prop_assert!(transcript.is_sound());
    let replies = transcript.replies();
    prop_assert_eq!(replies.len() as u64, transcript.last_reply());
    for (at, reply) in replies.iter().enumerate() {
        prop_assert_eq!(reply.number, at as u64 + 1);
        for method in BuiltinMethod::IN_ORDER {
            let measured = measure(method, reply);
            // A thinking figure alone says nothing of the text outside
            // thinking, so it bounds a count of all generated text only
            // together with an output figure (`methods::measure`).
            let bound = match method {
                BuiltinMethod::StepTokens => reply.output_tokens.and(reply.stated_tokens()),
                _ => reply.stated_tokens(),
            };
            if let Some(stated) = bound {
                prop_assert!(
                    measured.amount <= stated,
                    "{:?} over what the usage states",
                    method
                );
            }
            if let Some(text) = &measured.text {
                prop_assert!(!text.trim().is_empty());
                prop_assert!(
                    measured.amount <= text.chars().count() as u64
                        || method == BuiltinMethod::ThinkingTokens
                );
            }
        }
        let by_figure = measure(BuiltinMethod::ThinkingTokens, reply).amount;
        prop_assert_eq!(by_figure, reply.thinking_tokens.unwrap_or(0));
        prop_assert!(reply.thinking_tokens.unwrap_or(0) <= FIGURE_MAX);
        prop_assert!(reply.output_tokens.unwrap_or(0) <= FIGURE_MAX);
    }
    for method in BuiltinMethod::IN_ORDER {
        let report = build_report(subject(), method, replies);
        let report = report.map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(check_report(&report, None), Ok(()));
        prop_assert!(report.steps.iter().all(|step| step.amount >= 0));
        prop_assert_eq!(report.total as u64, total(method, replies));
        prop_assert_eq!(report.steps.len(), replies.len());
    }
    if let Some(method) = auto_method(replies) {
        prop_assert!(total(method, replies) > 0);
    }
    // The turns hold every reply once, in order.
    let listed: Vec<u64> = transcript
        .turns()
        .iter()
        .flat_map(|turn| turn.replies.iter().map(|reply| reply.number))
        .collect();
    let all: Vec<u64> = replies.iter().map(|reply| reply.number).collect();
    prop_assert_eq!(listed, all);
    for turn in transcript.turns() {
        if let Some(first) = turn.replies.first() {
            prop_assert_eq!(first.number, turn.first_reply);
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn r27_no_bytes_make_the_transcript_reader_panic(bytes in prop::collection::vec(any::<u8>(), 0..3000)) {
        let transcript = Transcript::read(&bytes, &ReadOptions::default());
        holds_for_any(&transcript)?;
        prop_assert!(transcript.position() <= bytes.len() as u64);
    }

    #[test]
    fn r27_no_text_of_lines_makes_the_transcript_reader_panic(text in "[{}\\[\\]\":,a-z0-9\\n .\\\\-]{0,600}") {
        let transcript = Transcript::read(text.as_bytes(), &ReadOptions::default());
        holds_for_any(&transcript)?;
    }

    #[test]
    fn r27_no_json_value_makes_the_transcript_reader_panic(values in prop::collection::vec(hostile(), 0..12)) {
        let mut bytes = Vec::new();
        for value in &values {
            bytes.extend_from_slice(value.to_string().as_bytes());
            bytes.push(b'\n');
        }
        let transcript = Transcript::read(&bytes, &ReadOptions::default());
        holds_for_any(&transcript)?;
    }

    #[test]
    fn r27_a_reply_is_its_records_and_its_figures_are_what_they_state(lines in lines()) {
        let transcript = Transcript::read(&bytes_of(&lines), &ReadOptions::default());
        holds_for_any(&transcript)?;

        // What the test knows: the replies in the order of their first
        // record, and the largest figure any record of each states.
        let mut order: Vec<String> = Vec::new();
        let mut output: BTreeMap<String, u64> = BTreeMap::new();
        let mut thinking: BTreeMap<String, u64> = BTreeMap::new();
        for line in &lines {
            let Some(key) = &line.reply else { continue };
            if !order.contains(key) {
                order.push(key.clone());
            }
            if let Some(stated) = line.output {
                let largest = output.entry(key.clone()).or_insert(0);
                *largest = (*largest).max(stated);
            }
            if let Some(stated) = line.thinking {
                let largest = thinking.entry(key.clone()).or_insert(0);
                *largest = (*largest).max(stated);
            }
        }
        let read: Vec<String> = transcript.replies().iter().map(|r| r.id.clone()).collect();
        prop_assert_eq!(&read, &order);
        for reply in transcript.replies() {
            prop_assert_eq!(reply.output_tokens, output.get(&reply.id).copied());
            prop_assert_eq!(reply.thinking_tokens, thinking.get(&reply.id).copied());
            // No amount of the reply's step is more than its usage states.
            // A thinking figure alone states nothing about the text
            // outside thinking, so it does not bound `step_tokens`.
            let stated = output.get(&reply.id).max(thinking.get(&reply.id));
            for method in BuiltinMethod::IN_ORDER {
                let amount = measure(method, reply).amount;
                let stated = match method {
                    BuiltinMethod::StepTokens => output.get(&reply.id).and(stated),
                    _ => stated,
                };
                if let Some(stated) = stated {
                    prop_assert!(amount <= *stated);
                }
            }
            // The thinking figure is the amount as stated, cut by nothing.
            let by_figure = measure(BuiltinMethod::ThinkingTokens, reply).amount;
            prop_assert_eq!(by_figure, thinking.get(&reply.id).copied().unwrap_or(0));
        }
    }

    #[test]
    fn r27_lines_in_any_order_keep_every_reply_whole(lines in lines(), seed in any::<u64>()) {
        // The same lines in another order: the same replies with the same
        // figures, whatever their numbers.
        let mut shuffled = lines.clone();
        let mut state = seed;
        for at in (1..shuffled.len()).rev() {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            shuffled.swap(at, (state >> 33) as usize % (at + 1));
        }
        let options = ReadOptions::default();
        let straight = Transcript::read(&bytes_of(&lines), &options);
        let mixed = Transcript::read(&bytes_of(&shuffled), &options);
        holds_for_any(&mixed)?;
        let figures = |t: &Transcript| -> BTreeMap<String, (Option<u64>, Option<u64>)> {
            t.replies()
                .iter()
                .map(|r| (r.id.clone(), (r.output_tokens, r.thinking_tokens)))
                .collect()
        };
        prop_assert_eq!(figures(&straight), figures(&mixed));
    }

    #[test]
    fn r27_a_transcript_cut_or_damaged_anywhere_is_read_without_a_panic(
        lines in lines(),
        cut in any::<prop::sample::Index>(),
        damage in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..8),
    ) {
        let mut bytes = bytes_of(&lines);
        if !bytes.is_empty() {
            for (at, byte) in &damage {
                let at = at.index(bytes.len());
                bytes[at] = *byte;
            }
            bytes.truncate(cut.index(bytes.len() + 1));
        }
        let transcript = Transcript::read(&bytes, &ReadOptions::default());
        holds_for_any(&transcript)?;
    }

    #[test]
    fn r30_5_pieces_of_any_size_and_a_kept_state_give_what_one_reading_gives(
        lines in lines(),
        sizes in prop::collection::vec(1usize..200, 1..20),
        stop in any::<prop::sample::Index>(),
        limit in prop_oneof![Just(usize::MAX), 20usize..400],
    ) {
        let bytes = bytes_of(&lines);
        let options = ReadOptions { line_limit: limit, ..ReadOptions::default() };
        let whole = Transcript::read(&bytes, &options);

        // Fed in pieces.
        let mut pieces = Transcript::new();
        let mut rest: &[u8] = &bytes;
        let mut sizes = sizes.iter().cycle();
        while !rest.is_empty() {
            let size = (*sizes.next().unwrap_or(&1)).min(rest.len());
            let (piece, later) = rest.split_at(size);
            pieces.feed(piece, &options);
            rest = later;
        }
        pieces.finish(&options);
        prop_assert_eq!(&pieces, &whole);

        // Stopped anywhere, kept as a state file keeps it, taken up again
        // from the kept position.
        let stop = stop.index(bytes.len() + 1);
        let mut first = Transcript::new();
        first.feed(&bytes[..stop], &options);
        let kept = serde_json::to_string(&first).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let mut second: Transcript =
            serde_json::from_str(&kept).map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert!(second.is_sound());
        let from = second.position() as usize;
        prop_assert!(from <= stop);
        second.feed(&bytes[from..], &options);
        second.finish(&options);
        prop_assert_eq!(&second, &whole);
    }

    #[test]
    fn r30_5_letting_go_of_replies_changes_no_number_and_no_later_reply(
        lines in lines(),
        more in lines(),
        first in 0u64..12,
    ) {
        let options = ReadOptions::default();
        let mut all = bytes_of(&lines);
        let mut forgetful = Transcript::read(&all, &options);
        forgetful.forget_before(first);
        prop_assert!(forgetful.is_sound());
        let kept_from = forgetful.kept_from();
        let later = bytes_of(&more);
        forgetful.feed(&later, &options);
        forgetful.finish(&options);
        prop_assert!(forgetful.is_sound());
        all.extend_from_slice(&later);
        let whole = Transcript::read(&all, &options);
        prop_assert_eq!(forgetful.last_reply(), whole.last_reply());
        // Replies that began after the forgetting are the same.
        for reply in forgetful.replies() {
            let same = whole.replies().iter().find(|r| r.number == reply.number);
            prop_assert_eq!(same.map(|r| &r.id), Some(&reply.id));
            prop_assert!(reply.number >= kept_from);
        }
        // Content is given from the first kept reply on, and not before.
        let kept_from = forgetful.kept_from();
        for number in 0..kept_from + 2 {
            prop_assert_eq!(forgetful.replies_from(number).is_none(), number < kept_from);
        }
    }

    #[test]
    fn r27_a_state_file_of_any_content_is_never_used_unsound(value in hostile(), numbers in prop::collection::vec(0u64..6, 0..6)) {
        // Anything at all in place of the state.
        let any = serde_json::from_value::<ReaderState>(value);
        if let Ok(state) = any {
            let _ = state.is_sound();
        }
        // A state of the right shape whose numbers were tampered with:
        // sound or not, nothing done with it panics.
        let entries: serde_json::Map<String, Value> = numbers
            .iter()
            .enumerate()
            .map(|(at, number)| (format!("msg_{at}"), json!(number)))
            .collect();
        let kept: Vec<Value> = numbers
            .iter()
            .enumerate()
            .map(|(at, number)| json!({"number": number, "id": format!("msg_{at}"), "model": null,
                "thinking_tokens": null, "output_tokens": null, "parts": [], "records": []}))
            .collect();
        let tampered = json!({
            "numbers": entries,
            "kept": kept,
            "kept_from": numbers.first().copied().unwrap_or(1),
            "inputs": [{"after": numbers.last().copied().unwrap_or(0), "id": null}],
            "call_ids": [],
            "counts": {"lines": 0, "records": 0, "bad_lines": 0, "too_long": 0, "sidechain": 0,
                "synthetic": 0, "malformed": 0, "repeated": 0, "late": 0, "other": 0},
            "consumed": 0,
        });
        let mut transcript: Transcript =
            serde_json::from_value(tampered).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let sound = transcript.is_sound();
        let _ = transcript.turns();
        let _ = transcript.replies_from(2);
        let _ = transcript.reply_of_call("call_0");
        let _ = transcript.first_reply_after_last_input();
        transcript.forget_before(3);
        transcript.feed(b"{\"type\":\"assistant\",\"message\":{\"id\":\"msg_new\",\"content\":[]}}\n", &ReadOptions::default());
        let _ = transcript.turns();
        if sound {
            holds_for_sound(&transcript)?;
        }
    }

    #[test]
    fn r11_refusal_no_text_makes_the_report_reader_panic_and_what_it_accepts_adds_up(
        text in "\\PC{0,200}",
        value in hostile(),
    ) {
        let _ = parse_report(&text);
        if let Ok(report) = accept_report(&value.to_string(), None) {
            let sum: i64 = report.steps.iter().map(|step| step.amount).sum();
            prop_assert_eq!(sum, report.total);
            prop_assert!(report.steps.iter().all(|step| step.amount >= 0));
            for (at, step) in report.steps.iter().enumerate() {
                prop_assert_eq!(step.number, at as u64 + 1);
            }
        }
    }

    #[test]
    fn r11_refusal_a_report_is_accepted_only_when_it_keeps_to_section_11(
        amounts in prop::collection::vec(-3i64..1000, 0..8),
        numbers_off in any::<bool>(),
        total_off in -2i64..3,
    ) {
        let steps: Vec<Value> = amounts
            .iter()
            .enumerate()
            .map(|(at, amount)| {
                let number = if numbers_off { at as u64 } else { at as u64 + 1 };
                json!({"number": number, "amount": amount, "calls": []})
            })
            .collect();
        let total: i64 = amounts.iter().sum::<i64>() + total_off;
        let text = json!({"session": "s", "method": "m", "unit": "u", "steps": steps, "total": total}).to_string();
        let keeps = !(numbers_off && !amounts.is_empty())
            && amounts.iter().all(|amount| *amount >= 0)
            && total_off == 0;
        prop_assert_eq!(accept_report(&text, None).is_ok(), keeps);
    }

    #[test]
    fn r11_methods_2_the_tokeniser_counts_any_text_and_never_more_than_its_characters(
        a in "\\PC{0,80}",
        b in any::<String>(),
    ) {
        let (count_a, count_b) = (count_tokens(&a), count_tokens(&b));
        prop_assert!(count_a <= a.chars().count() as u64);
        prop_assert!(count_b <= b.chars().count() as u64);
        prop_assert_eq!(count_tokens(&a), count_a);
        let joined = format!("{a}{b}");
        let together = count_tokens(&joined);
        prop_assert!(together <= count_a + count_b);
        prop_assert!(together >= count_a.max(count_b));
    }

    #[test]
    fn r11_unit_no_text_makes_the_stamp_reader_panic_and_later_stamps_are_later_moments(
        text in "\\PC{0,40}",
        near in "[0-9T:.Z+-]{15,32}",
        a in (1970u32..2200, 1u32..13, 1u32..29, 0u32..24, 0u32..60, 0u32..60, 0u32..1000),
        b in (1970u32..2200, 1u32..13, 1u32..29, 0u32..24, 0u32..60, 0u32..60, 0u32..1000),
    ) {
        let _ = timestamp_ms(&text);
        let _ = timestamp_ms(&near);
        let stamp = |(y, mo, d, h, mi, s, ms): (u32, u32, u32, u32, u32, u32, u32)| {
            format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{ms:03}Z")
        };
        let (at_a, at_b) = (timestamp_ms(&stamp(a)), timestamp_ms(&stamp(b)));
        prop_assert!(at_a.is_some() && at_b.is_some());
        prop_assert_eq!(at_a.cmp(&at_b), a.cmp(&b));
    }

    #[test]
    fn r30_3_no_tool_name_or_command_line_makes_the_test_panic(
        tool in "\\PC{0,40}",
        line in "[ -~\\n\\t'\"`$&|;()éß]{0,80}",
        input in hostile(),
    ) {
        let test = CallTest::default();
        let _ = test.kind_of(&tool, &input);
        let _ = test.server_tool(&tool);
        let first = test.invocation(&line);
        prop_assert_eq!(test.invocation(&line), first);
        // A line with a separator outside any quote is never one
        // invocation.
        if !line.contains(['\'', '"']) && line.trim().contains([';', '|', '\n', '`', '(', ')']) {
            prop_assert_eq!(first, None);
        }
        // Whatever follows `mem` and a separator makes it an action.
        let chained = format!("mem look e1; {line}");
        prop_assert_eq!(test.invocation(&chained), None);
        let kind = test.kind_of("Bash", &json!({"command": chained}));
        prop_assert!(kind.is_action());
    }
}

/// What holds for a kept reading that is sound, after more was read.
fn holds_for_sound(transcript: &Transcript) -> Result<(), TestCaseError> {
    for (at, reply) in transcript.replies().iter().enumerate() {
        prop_assert_eq!(reply.number, transcript.kept_from() + at as u64);
    }
    for method in BuiltinMethod::IN_ORDER {
        let report = build_report(subject(), method, transcript.replies());
        let report = report.map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(check_report(&report, None), Ok(()));
    }
    Ok(())
}
