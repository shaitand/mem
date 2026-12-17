// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Reading a transcript (SPEC.md section 11, "Reading a transcript").
//!
//! The packaged harness writes its transcript as JSON lines. What the
//! format is, as its files show:
//!
//! - One record per line. A record of the conversation has a top-level
//!   `type` of `assistant` or `user` and a `message`. Every other line is
//!   the harness's own bookkeeping and is passed over.
//! - One model reply is written as one line per content block. The lines
//!   of a reply share `message.id`, and each repeats the reply's
//!   `message.usage`. The results of a reply's tool calls come back on
//!   `user` lines that can stand between the lines of the reply.
//! - `message.usage.output_tokens_details.thinking_tokens` is the reply's
//!   thinking-token figure. A `thinking` block can have empty text and
//!   only a signature.
//! - A `tool_use` block carries the tool's name, its input and the
//!   harness's call id.
//! - A sub-agent's records are marked `isSidechain` and are kept in files
//!   of their own. They are left out (section 28).
//!
//! A step is one model reply: all records that share one reply id, in
//! transcript order (section 11). Replies are numbered from 1 across the
//! transcript in the order their first record stands, and a reply keeps
//! its number whatever comes between its lines.
//!
//! This is the transcript reader among the parsers that section 27 puts
//! under property tests: no input makes it panic. A line that is not a
//! record is counted and passed over; nothing read from the file is
//! trusted to have a shape.

use crate::calls::{CallKind, CallTest};
use mem_types::{ContentHash, Operation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The longest line the reader takes, unless the options say otherwise:
/// 64 MiB. A longer line is passed over whole and counted.
pub const DEFAULT_LINE_LIMIT: usize = 64 * 1024 * 1024;

/// The largest token figure the reader takes from a record. A larger one
/// is not a count of tokens and is read as absent.
pub const FIGURE_MAX: u64 = 1 << 40;

/// The longest id or name kept as written, in bytes. A longer id is kept
/// as its hash, a longer name is cut.
pub const NAME_KEEP: usize = 200;

/// The model name the harness gives a message it wrote itself (an error
/// notice). Such a message is not a reply of the model.
pub const SYNTHETIC_MODEL: &str = "<synthetic>";

/// How a transcript is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadOptions {
    /// The test that tells a memory command from an action (section 30.3).
    pub calls: CallTest,
    /// The longest line taken, in bytes.
    pub line_limit: usize,
}

impl Default for ReadOptions {
    fn default() -> Self {
        ReadOptions {
            calls: CallTest::default(),
            line_limit: DEFAULT_LINE_LIMIT,
        }
    }
}

/// One call a reply made: a `tool_use` block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    /// The harness's call id, where it has one.
    pub id: Option<String>,
    /// The tool's name.
    pub tool: String,
    /// Whether it is a memory command or an action (section 30.3).
    #[serde(with = "kind_by_name")]
    pub kind: CallKind,
}

/// One content block of a reply, in transcript order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// A thinking block and its text. The text is empty where the harness
    /// kept only a signature.
    Thinking(String),
    /// Text the model wrote outside its thinking and its calls.
    Text(String),
    /// A call.
    Call(Call),
}

/// One model reply: a step (section 4; section 11, "Reading a
/// transcript").
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelReply {
    /// The reply's number, counted from 1 across the transcript.
    pub number: u64,
    /// The reply id its records share.
    pub id: String,
    /// The model that gave it, as the harness names it.
    pub model: Option<String>,
    /// The thinking-token figure the harness recorded, where it did. The
    /// largest of the reply's records.
    pub thinking_tokens: Option<u64>,
    /// The output-token figure the harness recorded, where it did: the
    /// usage's own figure or the sum of its iterations, whichever is
    /// larger (a record carried over from another session has the first
    /// set to 0). The largest of the reply's records.
    pub output_tokens: Option<u64>,
    /// The reply's content blocks in transcript order.
    pub parts: Vec<Part>,
    /// When the model's input for the reply was complete: the stamp of
    /// the last `user` record before the reply's first record, or of that
    /// first record where there is none. In milliseconds since 1970 (UTC).
    pub began_ms: Option<u64>,
    /// The latest stamp among the reply's records.
    pub ended_ms: Option<u64>,
    /// The ids of the records taken, so that a record written twice is
    /// taken once.
    pub records: BTreeSet<String>,
}

impl ModelReply {
    /// How long the model took over the reply, in milliseconds, where the
    /// transcript's stamps say. Section 11 keeps elapsed time beside
    /// attention and never folds it in; no amount is made from it.
    pub fn elapsed_ms(&self) -> Option<u64> {
        self.ended_ms?.checked_sub(self.began_ms?)
    }

    /// The most tokens the reply's usage states: the larger of its output
    /// figure and its thinking figure. `None` when it states neither.
    pub fn stated_tokens(&self) -> Option<u64> {
        self.output_tokens.max(self.thinking_tokens)
    }

    /// The calls the reply made, in order.
    pub fn calls(&self) -> impl Iterator<Item = &Call> {
        self.parts.iter().filter_map(|part| match part {
            Part::Call(call) => Some(call),
            _ => None,
        })
    }

    /// The reply's thinking text: its thinking blocks that have text,
    /// joined by a line break. `None` when the transcript has none.
    pub fn thinking_text(&self) -> Option<String> {
        join_texts(self.parts.iter().filter_map(|part| match part {
            Part::Thinking(text) => Some(text.as_str()),
            _ => None,
        }))
    }

    /// The text the model generated in the reply outside its memory
    /// commands and actions: its thinking text and its other text, in
    /// transcript order, joined by a line break. `None` when there is
    /// none (a reply that is only a command or an action).
    pub fn generated_text(&self) -> Option<String> {
        join_texts(self.parts.iter().filter_map(|part| match part {
            Part::Thinking(text) | Part::Text(text) => Some(text.as_str()),
            Part::Call(_) => None,
        }))
    }
}

/// The texts that are not blank, joined by a line break.
fn join_texts<'a>(texts: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut joined: Option<String> = None;
    for text in texts.filter(|text| !text.trim().is_empty()) {
        match joined.as_mut() {
            Some(so_far) => {
                so_far.push('\n');
                so_far.push_str(text);
            }
            None => joined = Some(text.to_owned()),
        }
    }
    joined
}

/// An input in the transcript: a `user` record that is not the result of
/// a tool call and not the harness's own note.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMark {
    /// How many replies had begun before it. The replies it led to are
    /// numbered from `after + 1`.
    pub after: u64,
    /// The harness's id of the input, where the record has one.
    pub id: Option<String>,
}

/// What a reading has passed, by kind. Lines that are not records of the
/// conversation are counted and never an error.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadCounts {
    /// Whole lines read that were not blank.
    pub lines: u64,
    /// Records of the conversation taken: of a reply, a tool result or an
    /// input.
    pub records: u64,
    /// Lines that are not one JSON object.
    pub bad_lines: u64,
    /// Lines longer than the limit, passed over whole.
    pub too_long: u64,
    /// Records of a sub-agent, left out (section 28).
    pub sidechain: u64,
    /// Messages the harness wrote itself, which are not replies of the
    /// model.
    pub synthetic: u64,
    /// Records of the conversation with no message or no reply id.
    pub malformed: u64,
    /// Records or calls met a second time and taken once.
    pub repeated: u64,
    /// Records of a reply whose content is no longer kept.
    pub late: u64,
    /// The harness's bookkeeping lines.
    pub other: u64,
}

/// What a reading changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// The numbers of the replies first met.
    pub new_replies: BTreeSet<u64>,
    /// The numbers of the replies met before that gained a record.
    pub grown: BTreeSet<u64>,
    /// How many inputs were met.
    pub inputs: u64,
}

impl Changes {
    /// Whether anything of the conversation was read.
    pub fn any(&self) -> bool {
        !self.new_replies.is_empty() || !self.grown.is_empty() || self.inputs > 0
    }

    /// Adds what a later reading changed.
    pub fn merge(&mut self, later: Changes) {
        for number in later.new_replies {
            self.grown.remove(&number);
            self.new_replies.insert(number);
        }
        for number in later.grown {
            if !self.new_replies.contains(&number) {
                self.grown.insert(number);
            }
        }
        self.inputs = self.inputs.saturating_add(later.inputs);
    }
}

/// The replies that followed one input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnView<'a> {
    /// The input that opened it. `None` for replies that stand before the
    /// first input read.
    pub input: Option<&'a InputMark>,
    /// The number of its first reply. Steps are numbered from 1 from
    /// there (section 4).
    pub first_reply: u64,
    /// Its replies in order.
    pub replies: &'a [ModelReply],
}

/// A transcript as read so far.
///
/// It is fed bytes as they come ([`Transcript::feed`]), in pieces of any
/// size, and keeps what does not yet end in a line break until the rest
/// arrives. [`Transcript::position`] is how far whole lines have been
/// taken; a reading can stop there and go on later from the same byte.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transcript {
    /// Every reply id met, with the reply's number.
    numbers: BTreeMap<String, u64>,
    /// The replies whose content is kept: those numbered from `kept_from`
    /// on, in order.
    kept: Vec<ModelReply>,
    /// The number of the first reply whose content is kept.
    kept_from: u64,
    /// The inputs met, in order.
    inputs: Vec<InputMark>,
    /// The call ids met in the kept replies.
    call_ids: BTreeSet<String>,
    /// The latest stamp of a `user` record so far.
    #[serde(default)]
    last_user_ms: Option<u64>,
    /// What was passed, by kind.
    counts: ReadCounts,
    /// How many bytes of whole lines have been taken.
    consumed: u64,
    /// The bytes after the last line break.
    #[serde(skip)]
    pending: Vec<u8>,
    /// How many bytes stand after the last line break, those of a line
    /// being passed over included.
    #[serde(skip)]
    partial: u64,
    /// Whether the line being read is over the limit.
    #[serde(skip)]
    skipping: bool,
}

impl Default for Transcript {
    fn default() -> Self {
        Transcript {
            numbers: BTreeMap::new(),
            kept: Vec::new(),
            kept_from: 1,
            inputs: Vec::new(),
            call_ids: BTreeSet::new(),
            last_user_ms: None,
            counts: ReadCounts::default(),
            consumed: 0,
            pending: Vec::new(),
            partial: 0,
            skipping: false,
        }
    }
}

/// The first field looked at in a line: its `type`. Everything else in
/// the line is skipped without being built.
#[derive(Deserialize)]
struct Probe {
    #[serde(default, rename = "type")]
    kind: Option<Value>,
}

/// Which record of the conversation a line is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordKind {
    /// A record of a model reply.
    Assistant,
    /// A `user` record: an input, a tool result or a note.
    User,
}

/// What a line is, from its first look.
enum Line {
    /// Not one JSON object.
    Bad,
    /// A JSON object that is not a record of the conversation.
    Other,
    /// A record of the conversation.
    Record(RecordKind),
}

/// Looks at a line without building it.
fn probe(line: &[u8]) -> Line {
    if line.first() != Some(&b'{') {
        return Line::Bad;
    }
    match serde_json::from_slice::<Probe>(line) {
        Err(_) => Line::Bad,
        Ok(probe) => match probe.kind.as_ref().and_then(Value::as_str) {
            Some("assistant") => Line::Record(RecordKind::Assistant),
            Some("user") => Line::Record(RecordKind::User),
            _ => Line::Other,
        },
    }
}

/// A line without the white space around it and without a byte-order
/// mark.
fn trimmed(line: &[u8]) -> &[u8] {
    let line = line.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(line);
    line.trim_ascii()
}

/// A text of the record, where the value is a text that is not empty.
fn text_at<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// Whether a flag of the record is set: the JSON value `true` and nothing
/// else.
fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

/// A token figure of the record: a whole number from 0 to
/// [`FIGURE_MAX`]. Anything else is read as absent.
fn figure(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64).filter(|n| *n <= FIGURE_MAX)
}

/// The output the usage's `iterations` state together: the sum of their
/// output figures. A record carried over from another session has its own
/// output figure set to 0 and the real one here. `None` when no iteration
/// states one, or when the sum is no count of tokens.
fn iterations_output(usage: &Value) -> Option<u64> {
    let iterations = usage.get("iterations")?.as_array()?;
    let mut sum: Option<u64> = None;
    for iteration in iterations {
        if let Some(stated) = figure(iteration.get("output_tokens")) {
            sum = Some(sum.unwrap_or(0).saturating_add(stated));
        }
    }
    sum.filter(|sum| *sum <= FIGURE_MAX)
}

/// The moment a stamp names, in milliseconds since 1970-01-01T00:00:00Z.
///
/// A stamp is a date and time as the harness writes it on every record:
/// `2026-01-31T14:03:59.250Z`, with a fraction of any length or none and
/// with `Z` or an offset (`+02:00`). Anything else, or a moment before
/// 1970, gives `None`.
pub fn timestamp_ms(stamp: &str) -> Option<u64> {
    let bytes = stamp.as_bytes();
    let number = |from: usize, to: usize| -> Option<i64> {
        let digits = bytes.get(from..to)?;
        digits.iter().try_fold(0i64, |so_far, digit| {
            digit
                .is_ascii_digit()
                .then(|| so_far * 10 + i64::from(digit - b'0'))
        })
    };
    let is = |at: usize, wanted: &[u8]| bytes.get(at).is_some_and(|b| wanted.contains(b));
    if bytes.len() > 40 || !is(4, b"-") || !is(7, b"-") || !is(10, b"Tt ") || !is(13, b":") {
        return None;
    }
    if !is(16, b":") {
        return None;
    }
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day < 1 || day > days_in_month || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // The fraction: its first three digits are the milliseconds.
    let mut at = 19;
    let mut millis = 0i64;
    if is(at, b".") {
        at += 1;
        let from = at;
        while is(at, b"0123456789") {
            if at - from < 3 {
                millis = millis * 10 + number(at, at + 1)?;
            }
            at += 1;
        }
        if at == from {
            return None;
        }
        for _ in (at - from)..3 {
            millis *= 10;
        }
    }
    // The zone: `Z`, or hours and minutes ahead of or behind UTC.
    let offset_seconds = if is(at, b"Zz") && bytes.len() == at + 1 {
        0
    } else if is(at, b"+-") && is(at + 3, b":") && bytes.len() == at + 6 {
        let (hours, minutes) = (number(at + 1, at + 3)?, number(at + 4, at + 6)?);
        if hours > 23 || minutes > 59 {
            return None;
        }
        let ahead = hours * 3600 + minutes * 60;
        if is(at, b"+") { ahead } else { -ahead }
    } else {
        return None;
    };
    // Days since 1970-01-01, by the civil-calendar count of days.
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year.rem_euclid(400);
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset_seconds;
    u64::try_from(seconds * 1000 + millis).ok()
}

/// An id as it is kept: as written, or as its hash when it is longer
/// than [`NAME_KEEP`]. Two different ids are never kept alike.
fn kept_id(id: &str) -> String {
    if id.len() > NAME_KEEP {
        format!("sha256:{}", ContentHash::of_text(id).as_str())
    } else {
        id.to_owned()
    }
}

/// A name as it is kept: cut to [`NAME_KEEP`] bytes at a character.
fn kept_name(name: &str) -> String {
    if name.len() <= NAME_KEEP {
        return name.to_owned();
    }
    let mut cut = NAME_KEEP;
    while cut > 0 && !name.is_char_boundary(cut) {
        cut -= 1;
    }
    name[..cut].to_owned()
}

impl Transcript {
    /// A transcript with nothing read.
    pub fn new() -> Self {
        Transcript::default()
    }

    /// Reads a whole transcript from its bytes. A last line with no line
    /// break is taken when it is a whole record.
    pub fn read(bytes: &[u8], options: &ReadOptions) -> Self {
        let mut transcript = Transcript::new();
        transcript.feed(bytes, options);
        transcript.finish(options);
        transcript
    }

    /// Takes the next bytes of the transcript. Whole lines are read; what
    /// follows the last line break is kept for the next call.
    pub fn feed(&mut self, bytes: &[u8], options: &ReadOptions) -> Changes {
        let mut changes = Changes::default();
        let mut rest = bytes;
        loop {
            let Some(end) = rest.iter().position(|byte| *byte == b'\n') else {
                self.partial = self.partial.saturating_add(rest.len() as u64);
                if !self.skipping {
                    if self.pending.len().saturating_add(rest.len()) > options.line_limit {
                        self.skipping = true;
                        self.pending = Vec::new();
                    } else {
                        self.pending.extend_from_slice(rest);
                    }
                }
                break;
            };
            let (head, tail) = rest.split_at(end);
            let over = self.pending.len().saturating_add(head.len()) > options.line_limit;
            let first = self.consumed == 0;
            if self.skipping || over {
                self.counts.lines += 1;
                self.counts.too_long += 1;
            } else if self.pending.is_empty() {
                self.line(head, first, options, &mut changes);
            } else {
                let mut whole = std::mem::take(&mut self.pending);
                whole.extend_from_slice(head);
                self.line(&whole, first, options, &mut changes);
            }
            self.consumed = self
                .consumed
                .saturating_add(self.partial)
                .saturating_add(head.len() as u64 + 1);
            self.pending.clear();
            self.partial = 0;
            self.skipping = false;
            // `tail` begins with the line break found above.
            rest = tail.get(1..).unwrap_or_default();
        }
        changes
    }

    /// Ends a reading for now. What stands after the last line break is
    /// taken if it is a whole record (a JSON object is whole or it does
    /// not parse, so a line still being written is never taken). Returns
    /// what that changed, and whether a part of a line is left waiting.
    pub fn finish(&mut self, options: &ReadOptions) -> (Changes, bool) {
        let mut changes = Changes::default();
        if self.skipping {
            return (changes, true);
        }
        let first = self.consumed == 0;
        let tail = trimmed(&self.pending);
        if tail.is_empty() {
            return (changes, false);
        }
        if matches!(probe(tail), Line::Bad) {
            return (changes, true);
        }
        let whole = std::mem::take(&mut self.pending);
        self.line(&whole, first, options, &mut changes);
        self.consumed = self.consumed.saturating_add(self.partial);
        self.partial = 0;
        (changes, false)
    }

    /// Reads one whole line.
    fn line(&mut self, line: &[u8], first: bool, options: &ReadOptions, changes: &mut Changes) {
        let line = if first {
            trimmed(line)
        } else {
            line.trim_ascii()
        };
        if line.is_empty() {
            return;
        }
        self.counts.lines += 1;
        let kind = match probe(line) {
            Line::Bad => {
                self.counts.bad_lines += 1;
                return;
            }
            Line::Other => {
                self.counts.other += 1;
                return;
            }
            Line::Record(kind) => kind,
        };
        let record: Value = match serde_json::from_slice(line) {
            Ok(record) => record,
            Err(_) => {
                self.counts.bad_lines += 1;
                return;
            }
        };
        if flag(&record, "isSidechain") {
            self.counts.sidechain += 1;
            return;
        }
        match kind {
            RecordKind::Assistant => self.reply_record(&record, options, changes),
            RecordKind::User => self.user_record(&record, changes),
        }
    }

    /// Takes a record of a model reply.
    fn reply_record(&mut self, record: &Value, options: &ReadOptions, changes: &mut Changes) {
        let Some(message) = record.get("message").filter(|m| m.is_object()) else {
            self.counts.malformed += 1;
            return;
        };
        if text_at(message, "model") == Some(SYNTHETIC_MODEL) || flag(record, "isApiErrorMessage") {
            self.counts.synthetic += 1;
            return;
        }
        // A reply id is the message's; a record with none stands for a
        // reply of its own under the record's id.
        let Some(id) = text_at(message, "id").or_else(|| text_at(record, "uuid")) else {
            self.counts.malformed += 1;
            return;
        };
        let id = kept_id(id);
        let number = match self.numbers.get(&id) {
            Some(number) => *number,
            None => {
                let number = self.numbers.len() as u64 + 1;
                self.numbers.insert(id.clone(), number);
                self.kept.push(ModelReply {
                    number,
                    id,
                    began_ms: self.last_user_ms,
                    ..ModelReply::default()
                });
                changes.new_replies.insert(number);
                number
            }
        };
        let slot = number
            .checked_sub(self.kept_from)
            .and_then(|at| usize::try_from(at).ok())
            .and_then(|at| self.kept.get_mut(at));
        let Some(reply) = slot else {
            self.counts.late += 1;
            return;
        };
        // The usage is read from every record of the reply, one met a
        // second time included: what any of them states is stated.
        if let Some(usage) = message.get("usage") {
            // The records of a reply repeat its usage. Should one carry a
            // running figure, the largest is the reply's.
            let output = figure(usage.get("output_tokens")).max(iterations_output(usage));
            reply.output_tokens = reply.output_tokens.max(output);
            let thinking = figure(
                usage
                    .get("output_tokens_details")
                    .and_then(|details| details.get("thinking_tokens")),
            );
            reply.thinking_tokens = reply.thinking_tokens.max(thinking);
        }
        if let Some(uuid) = text_at(record, "uuid")
            && !reply.records.insert(kept_id(uuid))
        {
            self.counts.repeated += 1;
            return;
        }
        self.counts.records += 1;
        if let Some(stamp) = text_at(record, "timestamp").and_then(timestamp_ms) {
            reply.ended_ms = reply.ended_ms.max(Some(stamp));
            reply.began_ms = reply.began_ms.or(Some(stamp));
        }
        if !changes.new_replies.contains(&number) {
            changes.grown.insert(number);
        }
        if reply.model.is_none() {
            reply.model = text_at(message, "model").map(kept_name);
        }
        match message.get("content") {
            Some(Value::String(text)) => reply.parts.push(Part::Text(text.clone())),
            Some(Value::Array(blocks)) => {
                for block in blocks {
                    match block.get("type").and_then(Value::as_str) {
                        Some("thinking") => {
                            let text = block.get("thinking").and_then(Value::as_str);
                            reply
                                .parts
                                .push(Part::Thinking(text.unwrap_or_default().to_owned()));
                        }
                        Some("redacted_thinking") => {
                            reply.parts.push(Part::Thinking(String::new()))
                        }
                        Some("text") => {
                            if let Some(text) = block.get("text").and_then(Value::as_str) {
                                reply.parts.push(Part::Text(text.to_owned()));
                            }
                        }
                        Some("tool_use") => {
                            let call_id = text_at(block, "id").map(kept_id);
                            if let Some(call_id) = &call_id
                                && !self.call_ids.insert(call_id.clone())
                            {
                                self.counts.repeated += 1;
                                continue;
                            }
                            let tool = block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let input = block.get("input").unwrap_or(&Value::Null);
                            reply.parts.push(Part::Call(Call {
                                id: call_id,
                                tool: kept_name(tool),
                                kind: options.calls.kind_of(tool, input),
                            }));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    /// Takes a `user` record: an input, a tool result or a note of the
    /// harness.
    fn user_record(&mut self, record: &Value, changes: &mut Changes) {
        let Some(message) = record.get("message").filter(|m| m.is_object()) else {
            self.counts.malformed += 1;
            return;
        };
        self.counts.records += 1;
        if let Some(stamp) = text_at(record, "timestamp").and_then(timestamp_ms) {
            self.last_user_ms = self.last_user_ms.max(Some(stamp));
        }
        if flag(record, "isMeta")
            || flag(record, "isCompactSummary")
            || flag(record, "isVisibleInTranscriptOnly")
        {
            return;
        }
        let is_input = match message.get("content") {
            Some(Value::String(_)) => true,
            Some(Value::Array(blocks)) => {
                // Blocks of a known kind, none of them the result of a
                // tool call.
                let kinds = || {
                    blocks
                        .iter()
                        .filter_map(|block| block.get("type").and_then(Value::as_str))
                };
                kinds().next().is_some() && !kinds().any(|kind| kind == "tool_result")
            }
            _ => false,
        };
        if is_input {
            self.inputs.push(InputMark {
                after: self.numbers.len() as u64,
                id: text_at(record, "uuid").map(kept_id),
            });
            changes.inputs = changes.inputs.saturating_add(1);
        }
    }

    /// Lets go of the part of a line held since the last line break. The
    /// position is unchanged: a reading that goes on from it meets those
    /// bytes again.
    pub fn drop_partial(&mut self) {
        self.pending = Vec::new();
        self.partial = 0;
        self.skipping = false;
    }

    /// How many bytes of whole lines have been taken: where a later
    /// reading goes on.
    pub fn position(&self) -> u64 {
        self.consumed
    }

    /// What the reading has passed, by kind.
    pub fn counts(&self) -> ReadCounts {
        self.counts
    }

    /// Whether anything read was a record of a conversation, a
    /// sub-agent's included. A file that is not a transcript at all gives
    /// `false` and no replies.
    pub fn is_transcript(&self) -> bool {
        let counts = &self.counts;
        counts.records > 0 || counts.sidechain > 0 || counts.synthetic > 0
    }

    /// The number of the last reply in the transcript: the number a
    /// request carries as the reply that made the call (section 11,
    /// "Reading a transcript"). 0 when there is no reply yet.
    pub fn last_reply(&self) -> u64 {
        self.numbers.len() as u64
    }

    /// The number of the first reply whose content is kept.
    pub fn kept_from(&self) -> u64 {
        self.kept_from
    }

    /// The replies whose content is kept, in order.
    pub fn replies(&self) -> &[ModelReply] {
        &self.kept
    }

    /// The replies numbered from `first` on, in order. `None` when the
    /// content of some of them is no longer kept. An empty list when no
    /// reply has that number yet.
    pub fn replies_from(&self, first: u64) -> Option<&[ModelReply]> {
        let at = usize::try_from(first.checked_sub(self.kept_from)?).ok()?;
        Some(self.kept.get(at..).unwrap_or_default())
    }

    /// The inputs met, in order.
    pub fn inputs(&self) -> &[InputMark] {
        &self.inputs
    }

    /// The number of the first reply after the last input: where the
    /// turn begins when nothing else says. 1 when no input was met.
    pub fn first_reply_after_last_input(&self) -> u64 {
        self.inputs
            .last()
            .map_or(1, |input| input.after.saturating_add(1))
    }

    /// The number of the reply that made the call with this id, among the
    /// kept replies.
    pub fn reply_of_call(&self, call_id: &str) -> Option<u64> {
        let call_id = kept_id(call_id);
        self.kept
            .iter()
            .rev()
            .find(|reply| {
                reply
                    .calls()
                    .any(|call| call.id.as_deref() == Some(&call_id))
            })
            .map(|reply| reply.number)
    }

    /// The kept replies, split at the inputs: the replies that followed
    /// each input, in order. An input with no reply yet gives a turn with
    /// none.
    ///
    /// A turn is listed only when the content of all its replies is kept.
    /// Kept replies that stand before the first such input are listed
    /// first, as a turn with no input.
    pub fn turns(&self) -> Vec<TurnView<'_>> {
        let last = self.last_reply();
        // Each turn as its input, its first reply and its last.
        let mut spans: Vec<(Option<&InputMark>, u64, u64)> = Vec::new();
        let mut open: (Option<&InputMark>, u64) = (None, self.kept_from);
        for input in &self.inputs {
            spans.push((open.0, open.1, input.after));
            open = (Some(input), input.after.saturating_add(1));
        }
        spans.push((open.0, open.1, last));
        spans
            .into_iter()
            .filter(|(_, first, _)| *first >= self.kept_from)
            .map(|(input, first, last)| TurnView {
                input,
                first_reply: first,
                replies: self.span(first, last),
            })
            .filter(|turn| turn.input.is_some() || !turn.replies.is_empty())
            .collect()
    }

    /// The kept replies numbered from `first` to `last`; `first` is not
    /// below the first kept.
    fn span(&self, first: u64, last: u64) -> &[ModelReply] {
        let start = usize::try_from(first.saturating_sub(self.kept_from)).unwrap_or(usize::MAX);
        let count = last.saturating_add(1).saturating_sub(first);
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        let end = start.saturating_add(count).min(self.kept.len());
        self.kept.get(start..end).unwrap_or_default()
    }

    /// Lets go of the content of the replies numbered below `first`.
    /// Their numbers are kept, so a later record of one of them is known
    /// and counted as late. Nothing is forgotten past the last reply.
    pub fn forget_before(&mut self, first: u64) {
        let first = first.min(self.last_reply().saturating_add(1));
        let Some(count) = first.checked_sub(self.kept_from) else {
            return;
        };
        let count = usize::try_from(count)
            .unwrap_or(usize::MAX)
            .min(self.kept.len());
        for reply in self.kept.drain(..count) {
            for call in reply.calls() {
                if let Some(id) = &call.id {
                    self.call_ids.remove(id);
                }
            }
        }
        self.kept_from = first;
        // Inputs of forgotten turns are let go too, but for the last.
        let keep_from = self.inputs.len().saturating_sub(1);
        let mut at = 0;
        self.inputs.retain(|input| {
            let keep = at >= keep_from || input.after.saturating_add(1) >= first;
            at += 1;
            keep
        });
    }

    /// Whether the parts of this value agree with each other. A value
    /// built by reading always does; one read back from a file that
    /// something else wrote may not, and is then not used.
    pub fn is_sound(&self) -> bool {
        let count = self.numbers.len() as u64;
        if self.kept_from == 0 || self.kept_from.saturating_add(self.kept.len() as u64) != count + 1
        {
            return false;
        }
        // The numbers are 1 to n, each once.
        let mut seen = vec![false; self.numbers.len()];
        for number in self.numbers.values() {
            let slot = number
                .checked_sub(1)
                .and_then(|at| usize::try_from(at).ok())
                .and_then(|at| seen.get_mut(at));
            match slot {
                Some(taken) if !*taken => *taken = true,
                _ => return false,
            }
        }
        let numbered = self.kept.iter().enumerate().all(|(at, reply)| {
            reply.number == self.kept_from + at as u64
                && self.numbers.get(&reply.id) == Some(&reply.number)
        });
        numbered && self.inputs.iter().all(|input| input.after <= count)
    }
}

/// A call's kind in a state file: the word `action`, or `command` with
/// the operation's name where there is one. (`Operation` has no stored
/// form of its own.)
mod kind_by_name {
    use super::{CallKind, Operation};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Stored {
        Action,
        Command(Option<String>),
    }

    pub fn serialize<S: Serializer>(kind: &CallKind, serializer: S) -> Result<S::Ok, S::Error> {
        let stored = match kind {
            CallKind::Action => Stored::Action,
            CallKind::Command(op) => Stored::Command(op.map(|op| op.as_str().to_owned())),
        };
        stored.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<CallKind, D::Error> {
        Ok(match Stored::deserialize(deserializer)? {
            Stored::Action => CallKind::Action,
            Stored::Command(name) => {
                CallKind::Command(name.as_deref().and_then(Operation::from_name))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{ReplyHead, TranscriptText};
    use serde_json::json;

    fn read(text: &TranscriptText) -> Transcript {
        Transcript::read(text.as_bytes(), &ReadOptions::default())
    }

    fn texts(reply: &ModelReply) -> Vec<String> {
        reply
            .parts
            .iter()
            .map(|part| match part {
                Part::Thinking(t) => format!("thinking:{t}"),
                Part::Text(t) => format!("text:{t}"),
                Part::Call(c) => format!("call:{}", c.tool),
            })
            .collect()
    }

    /// One turn: an input, a reply of three blocks with a result between
    /// them, and a second reply.
    fn small() -> TranscriptText {
        let a = ReplyHead::new("msg_a", 600, 900);
        let b = ReplyHead::new("msg_b", 0, 40);
        let mut t = TranscriptText::new();
        t.bookkeeping("mode")
            .input("find the tide table")
            .thinking(&a, "")
            .text(&a, "I will look in two places.")
            .call(&a, "call_1", "Read", json!({"file_path": "tides.md"}))
            .result("call_1", "high 04:10")
            .call(&a, "call_2", "Bash", json!({"command": "ls notes"}))
            .result("call_2", "plan.md")
            .bookkeeping("file-history-snapshot")
            .text(&b, "High water is at ten past four.");
        t
    }

    #[test]
    fn r11_reading_1_a_step_is_all_records_that_share_one_reply_id_in_transcript_order() {
        let t = read(&small());
        // Four lines of msg_a are one reply, though results stand between
        // them; msg_b is the second.
        assert_eq!(t.last_reply(), 2);
        let replies = t.replies();
        assert_eq!(replies[0].id, "msg_a");
        assert_eq!(replies[0].number, 1);
        assert_eq!(
            texts(&replies[0]),
            [
                "thinking:",
                "text:I will look in two places.",
                "call:Read",
                "call:Bash"
            ]
        );
        assert_eq!(replies[1].id, "msg_b");
        assert_eq!(replies[1].number, 2);
        assert_eq!(texts(&replies[1]), ["text:High water is at ten past four."]);
    }

    #[test]
    fn r11_reading_1_the_usage_each_line_repeats_is_the_replys_once() {
        let t = read(&small());
        // Four lines each say 600 and 900: the reply's figures are 600
        // and 900, not four times that.
        assert_eq!(t.replies()[0].thinking_tokens, Some(600));
        assert_eq!(t.replies()[0].output_tokens, Some(900));
        assert_eq!(t.replies()[1].thinking_tokens, Some(0));
    }

    #[test]
    fn r11_reading_1_lines_out_of_order_keep_each_reply_whole_and_numbered_by_its_first_record() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let b = ReplyHead::new("msg_b", 20, 200);
        let mut t = TranscriptText::new();
        t.input("go")
            .thinking(&a, "a1")
            .thinking(&b, "b1")
            .text(&a, "a2")
            .text(&b, "b2")
            .call(&a, "call_a", "Read", json!({}));
        let t = read(&t);
        assert_eq!(t.last_reply(), 2);
        assert_eq!(t.replies()[0].id, "msg_a");
        assert_eq!(
            texts(&t.replies()[0]),
            ["thinking:a1", "text:a2", "call:Read"]
        );
        assert_eq!(texts(&t.replies()[1]), ["thinking:b1", "text:b2"]);
        assert_eq!(t.replies()[0].thinking_tokens, Some(10));
        assert_eq!(t.replies()[1].thinking_tokens, Some(20));
    }

    #[test]
    fn r11_reading_1_a_running_usage_gives_the_largest_figure_stated() {
        let mut early = ReplyHead::new("msg_a", 5, 8);
        let mut t = TranscriptText::new();
        t.input("go").thinking(&early, "");
        early.thinking_tokens = Some(700);
        early.output_tokens = Some(950);
        t.call(&early, "call_1", "Read", json!({}));
        early.thinking_tokens = Some(300);
        early.output_tokens = Some(400);
        t.call(&early, "call_2", "Read", json!({}));
        let t = read(&t);
        assert_eq!(t.replies()[0].thinking_tokens, Some(700));
        assert_eq!(t.replies()[0].output_tokens, Some(950));
    }

    #[test]
    fn r11_reading_1_a_record_carried_from_another_session_states_its_output_in_its_iterations() {
        // As the harness writes a reply it took over from an earlier
        // session: its own output figure is 0, the thinking figure stands,
        // and the real output is in the iterations.
        let mut carried = ReplyHead::new("msg_a", 812, 0);
        carried.iterations_output = Some(10_841);
        let mut t = TranscriptText::new();
        t.thinking(&carried, "")
            .call(&carried, "c1", "Read", json!({}));
        let t = read(&t);
        assert_eq!(t.replies()[0].thinking_tokens, Some(812));
        assert_eq!(t.replies()[0].output_tokens, Some(10_841));
        assert_eq!(t.replies()[0].stated_tokens(), Some(10_841));

        // Several iterations are summed; ones that state nothing are
        // passed over; a usage with none keeps its own figure.
        let mut t = TranscriptText::new();
        t.record(
            &json!({"type": "assistant", "message": {"id": "m", "content": [],
            "usage": {"output_tokens": 5, "iterations": [
                {"output_tokens": 100}, {"output_tokens": "x"}, 7, {"output_tokens": 20}]}}}),
        )
        .record(
            &json!({"type": "assistant", "message": {"id": "n", "content": [],
                "usage": {"output_tokens": 5, "iterations": "none"}}}),
        );
        let t = read(&t);
        assert_eq!(t.replies()[0].output_tokens, Some(120));
        assert_eq!(t.replies()[1].output_tokens, Some(5));
    }

    #[test]
    fn r11_reading_2_a_request_carries_the_number_of_the_last_reply_and_the_call_id() {
        let t = read(&small());
        // The last reply in the transcript when a request is made.
        assert_eq!(t.last_reply(), 2);
        // The join by the harness's call id.
        assert_eq!(t.reply_of_call("call_1"), Some(1));
        assert_eq!(t.reply_of_call("call_2"), Some(1));
        assert_eq!(t.reply_of_call("call_9"), None);
        let ids: Vec<_> = t.replies()[0].calls().map(|c| c.id.clone()).collect();
        assert_eq!(ids, [Some("call_1".to_owned()), Some("call_2".to_owned())]);
        // A transcript with no reply yet has no last reply.
        let mut only_input = TranscriptText::new();
        only_input.input("hello");
        assert_eq!(read(&only_input).last_reply(), 0);
    }

    #[test]
    fn r30_3_each_call_of_a_reply_is_marked_a_memory_command_or_an_action() {
        let a = ReplyHead::new("msg_a", 50, 300);
        let mut t = TranscriptText::new();
        t.input("go")
            .call(&a, "c1", "mcp__mem__mem_look", json!({"id": "e4"}))
            .call(&a, "c2", "Bash", json!({"command": "mem respond e4 used"}))
            .call(&a, "c3", "Bash", json!({"command": "mem look e4 && make"}))
            .call(&a, "c4", "Edit", json!({"file_path": "a.rs"}));
        let t = read(&t);
        let kinds: Vec<CallKind> = t.replies()[0].calls().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            [
                CallKind::Command(Some(Operation::Look)),
                CallKind::Command(Some(Operation::Respond)),
                CallKind::Action,
                CallKind::Action,
            ]
        );
    }

    #[test]
    fn r28_13_the_records_of_a_sub_agent_are_left_out() {
        let main = ReplyHead::new("msg_main", 100, 200);
        let mut side = ReplyHead::new("msg_side", 5000, 9000);
        side.sidechain = true;
        let mut t = TranscriptText::new();
        t.input("go")
            .thinking(&main, "")
            .thinking(&side, "a sub-agent thinking")
            .call(&side, "call_side", "Read", json!({}))
            .call(&main, "call_main", "Read", json!({}));
        let t = read(&t);
        assert_eq!(t.last_reply(), 1);
        assert_eq!(t.replies()[0].id, "msg_main");
        assert_eq!(t.counts().sidechain, 2);
        assert_eq!(t.reply_of_call("call_side"), None);

        // A file that is all a sub-agent's gives no reply at all.
        let mut all_side = TranscriptText::new();
        all_side
            .thinking(&side, "x")
            .call(&side, "c", "Read", json!({}));
        let all_side = read(&all_side);
        assert_eq!(all_side.last_reply(), 0);
        assert!(all_side.replies().is_empty());
    }

    #[test]
    fn r11_reading_a_message_the_harness_wrote_itself_is_not_a_reply() {
        let real = ReplyHead::new("msg_real", 10, 20);
        let mut fake = ReplyHead::new("msg_fake", 10, 20);
        fake.model = SYNTHETIC_MODEL.to_owned();
        let mut t = TranscriptText::new();
        t.input("go")
            .text(&fake, "API error")
            .text(&real, "an answer");
        let t = read(&t);
        assert_eq!(t.last_reply(), 1);
        assert_eq!(t.replies()[0].id, "msg_real");
        assert_eq!(t.counts().synthetic, 1);
    }

    #[test]
    fn r11_methods_1_a_thinking_block_with_only_a_signature_has_no_text() {
        let t = read(&small());
        let reply = &t.replies()[0];
        assert_eq!(reply.parts[0], Part::Thinking(String::new()));
        assert_eq!(reply.thinking_text(), None);
        // What was generated outside calls is the text block alone.
        assert_eq!(
            reply.generated_text().as_deref(),
            Some("I will look in two places.")
        );
    }

    #[test]
    fn r11_unit_a_stamp_is_read_as_a_moment_or_not_at_all() {
        assert_eq!(timestamp_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(timestamp_ms("1970-01-01T00:00:01.5Z"), Some(1500));
        assert_eq!(
            timestamp_ms("2026-12-15T14:34:57.425Z"),
            Some(1_797_345_297_425)
        );
        assert_eq!(
            timestamp_ms("2024-02-29T23:59:59.999999Z"),
            Some(1_709_251_199_999)
        );
        assert_eq!(
            timestamp_ms("2000-03-01T00:00:00+00:00"),
            Some(951_868_800_000)
        );
        // An offset ahead of UTC is an earlier moment.
        assert_eq!(
            timestamp_ms("2026-01-01T02:00:00+02:00"),
            timestamp_ms("2026-01-01T00:00:00Z")
        );
        assert_eq!(
            timestamp_ms("2025-12-31T19:00:00.000-05:00"),
            timestamp_ms("2026-01-01T00:00:00Z")
        );
        for bad in [
            "",
            "yesterday",
            "2026-12-15",
            "2026-12-15T14:34:57",
            "2026-13-15T14:34:57Z",
            "2026-02-29T14:34:57Z",
            "2026-12-15T24:00:00Z",
            "2026-12-15T14:60:00Z",
            "2026-12-15T14:34:57.Z",
            "2026-12-15T14:34:57Zjunk",
            "2026-12-15T14:34:57+2:00",
            "1969-12-31T23:59:59Z",
            "２０２６-12-15T14:34:57Z",
            "2026-12-15T14:34:57.000000000000000000000000000Z",
        ] {
            assert_eq!(timestamp_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn r11_unit_elapsed_time_is_kept_beside_the_reply_and_makes_no_amount() {
        let stamped = |kind: &str, id: &str, stamp: &str| {
            json!({"type": kind, "uuid": format!("{id}-{stamp}"), "timestamp": stamp,
                "message": {"id": id, "role": kind, "content": [{"type": "text", "text": "words"}],
                    "usage": {"output_tokens": 50, "output_tokens_details": {"thinking_tokens": 7}}}})
        };
        let mut t = TranscriptText::new();
        t.record(&stamped("user", "in", "2026-01-01T00:00:10.000Z"))
            .record(&stamped("assistant", "msg_a", "2026-01-01T00:00:12.500Z"))
            // A later line of the same reply, and one stamped out of order.
            .record(&stamped("assistant", "msg_a", "2026-01-01T00:00:15.000Z"))
            .record(&stamped("assistant", "msg_a", "2026-01-01T00:00:14.000Z"))
            .record(&stamped("assistant", "msg_b", "not a stamp"));
        let t = read(&t);
        let a = &t.replies()[0];
        // From the input being complete to the reply's last record.
        assert_eq!(a.elapsed_ms(), Some(5000));
        // The time is no part of the amount.
        assert_eq!(a.thinking_tokens, Some(7));
        // The next reply began when the same input was complete, and has
        // no stamp of its own: no elapsed time is made up.
        assert_eq!(t.replies()[1].elapsed_ms(), None);
    }

    #[test]
    fn r27_a_half_written_last_line_is_left_until_it_is_whole() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let mut whole = TranscriptText::new();
        whole.input("go").thinking(&a, "one");
        let mut next = TranscriptText::new();
        next.call(&a, "call_1", "Read", json!({}));
        let line = next.as_str();
        let (head, tail) = line.split_at(line.len() / 2);

        let options = ReadOptions::default();
        let mut t = Transcript::new();
        t.feed(whole.as_bytes(), &options);
        t.feed(head.as_bytes(), &options);
        let (changes, left) = t.finish(&options);
        // The half line is not taken and the position stays before it.
        assert!(left);
        assert!(!changes.any());
        assert_eq!(t.position(), whole.len() as u64);
        assert_eq!(t.replies()[0].calls().count(), 0);
        assert_eq!(t.counts().bad_lines, 0);

        // The rest arrives: the line is taken once.
        let changes = t.feed(tail.as_bytes(), &options);
        assert!(changes.grown.contains(&1));
        assert_eq!(t.replies()[0].calls().count(), 1);
        assert_eq!(t.position(), (whole.len() + line.len()) as u64);
    }

    #[test]
    fn r27_a_last_line_with_no_line_break_is_taken_when_it_is_a_whole_record() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let mut t = TranscriptText::new();
        t.input("go").thinking(&a, "one");
        let cut = t.as_str().trim_end_matches('\n');
        let read = Transcript::read(cut.as_bytes(), &ReadOptions::default());
        assert_eq!(read.last_reply(), 1);
        assert_eq!(read.position(), cut.len() as u64);
        // The line break arriving later is an empty line.
        let mut read = read;
        let changes = read.feed(b"\n", &ReadOptions::default());
        assert!(!changes.any());
        assert_eq!(read.last_reply(), 1);
        assert_eq!(read.position(), cut.len() as u64 + 1);
    }

    #[test]
    fn r27_a_transcript_cut_off_anywhere_gives_the_replies_whole_before_the_cut() {
        let text = small();
        let bytes = text.as_bytes();
        let whole = read(&text);
        for cut in 0..=bytes.len() {
            let t = Transcript::read(&bytes[..cut], &ReadOptions::default());
            // Never more than the whole file gives, and never a bad line:
            // a cut line is waited for, not misread.
            assert!(t.last_reply() <= whole.last_reply(), "cut {cut}");
            assert_eq!(t.counts().bad_lines, 0, "cut {cut}");
            assert!(t.position() <= cut as u64, "cut {cut}");
            assert!(t.is_sound(), "cut {cut}");
        }
    }

    #[test]
    fn r27_fields_and_blocks_and_lines_the_reader_does_not_know_are_passed_over() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let mut t = TranscriptText::new();
        t.bookkeeping("some-new-kind")
            .record(&json!({"no_type_at_all": true}))
            .record(&json!({"type": 17}))
            .input("go")
            .block(&a, json!({"type": "server_tool_use", "id": "srv_1", "name": "web_search"}))
            .block(&a, json!({"type": "hologram", "data": [1, 2, 3]}))
            .block(&a, json!({"type": "text", "text": "kept", "citations": [{"x": 1}]}))
            .block(&a, json!("a bare string where a block should be"))
            .block(&a, json!({"type": "tool_use", "id": "c1", "name": "Read", "input": {}, "caller": {"type": "direct"}}));
        let t = read(&t);
        assert_eq!(t.last_reply(), 1);
        assert_eq!(texts(&t.replies()[0]), ["text:kept", "call:Read"]);
        assert_eq!(t.counts().other, 3);
        assert_eq!(t.counts().bad_lines, 0);
    }

    #[test]
    fn r27_a_file_that_is_not_a_transcript_gives_no_replies_and_says_so() {
        let options = ReadOptions::default();
        let not_transcripts: [&[u8]; 8] = [
            b"",
            b"\n\n\n",
            b"just some words\nand more words\n",
            b"[{\"type\":\"assistant\"}]\n",
            b"{\"type\":\"assistant\"\n",
            b"\x00\x01\x02\xff\xfe\n\x80\x81",
            b"<html><body>assistant</body></html>",
            b"\"assistant\"\n42\nnull\ntrue\n",
        ];
        for bytes in not_transcripts {
            let t = Transcript::read(bytes, &options);
            assert_eq!(t.last_reply(), 0);
            assert!(t.replies().is_empty());
            assert!(!t.is_transcript());
            assert!(t.turns().is_empty());
        }
        assert!(read(&small()).is_transcript());
    }

    #[test]
    fn r27_a_bad_line_is_counted_and_the_reading_goes_on() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let mut t = TranscriptText::new();
        t.input("go")
            .thinking(&a, "one")
            .raw("{\"type\":\"assistant\",\"message\":{\"id\":\"msg_a\",\"content\":[{\"type\":\"text\",\"te\n")
            .raw("not json at all\n")
            .raw("{\"type\":\"assistant\"}\n")
            .raw("{\"type\":\"assistant\",\"message\":\"a text, not an object\"}\n")
            .raw("{\"type\":\"assistant\",\"message\":{\"content\":[]}}\n")
            .raw("{\"type\":\"user\",\"message\":[1,2]}\n")
            .text(&a, "two");
        let t = read(&t);
        assert_eq!(t.counts().bad_lines, 2);
        assert_eq!(t.counts().malformed, 4);
        assert_eq!(t.last_reply(), 1);
        assert_eq!(texts(&t.replies()[0]), ["thinking:one", "text:two"]);
    }

    #[test]
    fn r27_a_record_or_a_call_written_twice_is_taken_once() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let mut once = TranscriptText::new();
        once.input("go").thinking(&a, "one");
        let line = once.as_str().lines().last().unwrap().to_owned();
        let mut t = once.clone();
        // The same record again, and the same call under two records.
        t.raw(&line).raw("\n");
        t.call(&a, "call_1", "Read", json!({}))
            .call(&a, "call_1", "Read", json!({}));
        let t = read(&t);
        assert_eq!(texts(&t.replies()[0]), ["thinking:one", "call:Read"]);
        assert_eq!(t.counts().repeated, 2);
    }

    #[test]
    fn r27_figures_that_are_not_counts_of_tokens_are_read_as_absent() {
        for bad in [
            json!(-5),
            json!(3.7),
            json!("12"),
            json!(null),
            json!([1]),
            json!({"n": 1}),
            json!(true),
            json!(FIGURE_MAX + 1),
            json!(u64::MAX),
            json!(1e30),
        ] {
            let mut t = TranscriptText::new();
            t.input("go").record(&json!({
                "type": "assistant",
                "uuid": "u1",
                "message": {
                    "id": "msg_a",
                    "content": [{"type": "text", "text": "words"}],
                    "usage": {"output_tokens": bad, "output_tokens_details": {"thinking_tokens": bad}},
                },
            }));
            let t = read(&t);
            assert_eq!(t.replies()[0].thinking_tokens, None, "{bad}");
            assert_eq!(t.replies()[0].output_tokens, None, "{bad}");
        }
        // The largest figure taken, and 0, are figures.
        for good in [0u64, 1, FIGURE_MAX] {
            let a = ReplyHead::new("msg_a", good, good);
            let mut t = TranscriptText::new();
            t.text(&a, "x");
            assert_eq!(read(&t).replies()[0].thinking_tokens, Some(good));
        }
        // A usage of the wrong kind altogether.
        let mut t = TranscriptText::new();
        t.record(
            &json!({"type": "assistant", "message": {"id": "m", "usage": "none", "content": 7}}),
        );
        let t = read(&t);
        assert_eq!(t.replies()[0].output_tokens, None);
        assert!(t.replies()[0].parts.is_empty());
    }

    #[test]
    fn r27_a_line_over_the_limit_is_passed_over_whole() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let mut t = TranscriptText::new();
        t.input("go").thinking(&a, "one");
        let long = "x".repeat(5000);
        t.text(&a, &long).text(&a, "after");
        let options = ReadOptions {
            line_limit: 2000,
            ..ReadOptions::default()
        };
        // Whole, and in small pieces, the long line is skipped alike.
        let whole = Transcript::read(t.as_bytes(), &options);
        let mut pieces = Transcript::new();
        for piece in t.as_bytes().chunks(7) {
            pieces.feed(piece, &options);
        }
        pieces.finish(&options);
        for read in [&whole, &pieces] {
            assert_eq!(read.counts().too_long, 1);
            assert_eq!(texts(&read.replies()[0]), ["thinking:one", "text:after"]);
            assert_eq!(read.position(), t.len() as u64);
        }
        assert_eq!(whole, pieces);
    }

    #[test]
    fn r30_5_bytes_fed_in_pieces_of_any_size_give_the_same_transcript() {
        let text = small();
        let whole = read(&text);
        let options = ReadOptions::default();
        for size in [1, 2, 3, 5, 17, 64, 1000] {
            let mut t = Transcript::new();
            for piece in text.as_bytes().chunks(size) {
                t.feed(piece, &options);
            }
            t.finish(&options);
            assert_eq!(t, whole, "pieces of {size}");
            assert_eq!(t.position(), text.len() as u64);
        }
    }

    #[test]
    fn r30_5_each_feeding_names_only_the_replies_that_are_new_or_grew() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let b = ReplyHead::new("msg_b", 10, 100);
        let options = ReadOptions::default();
        let mut t = Transcript::new();

        let mut first = TranscriptText::new();
        first.input("go").thinking(&a, "one");
        let changes = t.feed(first.as_bytes(), &options);
        assert_eq!(changes.new_replies.iter().copied().collect::<Vec<_>>(), [1]);
        assert!(changes.grown.is_empty());
        assert_eq!(changes.inputs, 1);

        let mut second = TranscriptText::new();
        second.call(&a, "c1", "Read", json!({})).text(&b, "two");
        let changes = t.feed(second.as_bytes(), &options);
        assert_eq!(changes.new_replies.iter().copied().collect::<Vec<_>>(), [2]);
        assert_eq!(changes.grown.iter().copied().collect::<Vec<_>>(), [1]);

        // Nothing more: nothing changed.
        let changes = t.feed(b"", &options);
        assert!(!changes.any());
        let (changes, left) = t.finish(&options);
        assert!(!changes.any());
        assert!(!left);
    }

    #[test]
    fn r4_2_an_input_opens_a_turn_and_results_and_notes_do_not() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let b = ReplyHead::new("msg_b", 10, 100);
        let c = ReplyHead::new("msg_c", 10, 100);
        let mut t = TranscriptText::new();
        t.note("a note of the harness")
            .input("first question")
            .call(&a, "c1", "Read", json!({}))
            .result("c1", "text of the file")
            .note("another note")
            .text(&b, "first answer")
            .input("second question")
            .text(&c, "second answer");
        // A summary the harness wrote in a person's place is no input.
        t.record(&json!({"type": "user", "isCompactSummary": true,
            "message": {"role": "user", "content": "summary of earlier work"}}));
        let t = read(&t);
        assert_eq!(t.inputs().len(), 2);
        assert_eq!(t.inputs()[0].after, 0);
        assert_eq!(t.inputs()[1].after, 2);
        assert_eq!(t.first_reply_after_last_input(), 3);

        let turns = t.turns();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].first_reply, 1);
        let ids: Vec<&str> = turns[0].replies.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["msg_a", "msg_b"]);
        assert_eq!(turns[1].first_reply, 3);
        assert_eq!(turns[1].replies.len(), 1);
        assert_eq!(turns[1].replies[0].id, "msg_c");
        assert!(turns[1].input.is_some());
    }

    #[test]
    fn r4_2_a_reply_begun_before_an_input_stays_in_the_turn_it_began_in() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let b = ReplyHead::new("msg_b", 10, 100);
        let mut t = TranscriptText::new();
        t.input("first")
            .thinking(&a, "one")
            .input("second, typed while the model worked")
            .text(&a, "a late line of the first reply")
            .text(&b, "answer to the second");
        let t = read(&t);
        let turns = t.turns();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].replies.len(), 1);
        assert_eq!(turns[0].replies[0].parts.len(), 2);
        assert_eq!(turns[1].replies[0].id, "msg_b");
    }

    #[test]
    fn r11_reading_replies_before_any_input_are_a_turn_with_no_input() {
        let a = ReplyHead::new("msg_a", 10, 100);
        let mut t = TranscriptText::new();
        t.text(&a, "an answer with no question in the file");
        let t = read(&t);
        let turns = t.turns();
        assert_eq!(turns.len(), 1);
        assert!(turns[0].input.is_none());
        assert_eq!(turns[0].first_reply, 1);
        assert_eq!(t.first_reply_after_last_input(), 1);
    }

    #[test]
    fn r30_5_letting_go_of_earlier_replies_changes_no_number() {
        let heads: Vec<ReplyHead> = (1..=4)
            .map(|n| ReplyHead::new(&format!("msg_{n}"), 10, 100))
            .collect();
        let mut t = TranscriptText::new();
        t.input("one").text(&heads[0], "a").text(&heads[1], "b");
        t.input("two").call(&heads[2], "c3", "Read", json!({}));
        let options = ReadOptions::default();
        let mut read = Transcript::read(t.as_bytes(), &options);
        read.forget_before(3);
        assert_eq!(read.kept_from(), 3);
        assert_eq!(read.last_reply(), 3);
        assert_eq!(read.replies().len(), 1);
        assert_eq!(read.replies_from(2), None);
        assert_eq!(read.replies_from(3).unwrap()[0].id, "msg_3");
        assert!(read.replies_from(4).unwrap().is_empty());
        assert!(read.is_sound());

        // A late line of a forgotten reply is known and counted, and the
        // next new reply takes the next number.
        let mut more = TranscriptText::new();
        more.text(&heads[0], "late").text(&heads[3], "d");
        let changes = read.feed(more.as_bytes(), &options);
        assert_eq!(read.counts().late, 1);
        assert_eq!(changes.new_replies.iter().copied().collect::<Vec<_>>(), [4]);
        assert_eq!(read.replies_from(3).unwrap().len(), 2);
        assert_eq!(read.replies_from(4).unwrap()[0].id, "msg_4");
        // Only the turn whose replies are all kept is listed.
        let turns = read.turns();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].first_reply, 3);
        // Forgetting never reaches past the last reply.
        read.forget_before(99);
        assert_eq!(read.kept_from(), 5);
        assert!(read.is_sound());
    }

    #[test]
    fn r30_5_a_reading_kept_and_taken_up_again_gives_what_one_reading_gives() {
        let text = small();
        let bytes = text.as_bytes();
        let options = ReadOptions::default();
        let whole = read(&text);
        for cut in [
            0,
            1,
            bytes.len() / 3,
            bytes.len() / 2,
            bytes.len() - 1,
            bytes.len(),
        ] {
            let mut first = Transcript::new();
            first.feed(&bytes[..cut], &options);
            // Kept as a state file keeps it: without the half line.
            let kept = serde_json::to_string(&first).unwrap();
            let mut second: Transcript = serde_json::from_str(&kept).unwrap();
            assert!(second.is_sound());
            let from = second.position() as usize;
            second.feed(&bytes[from..], &options);
            second.finish(&options);
            assert_eq!(second, whole, "cut {cut}");
        }
    }

    #[test]
    fn r27_a_kept_reading_whose_parts_disagree_is_not_sound() {
        let good = serde_json::to_value(read(&small())).unwrap();
        let from = |v: &Value| serde_json::from_value::<Transcript>(v.clone()).unwrap();
        assert!(from(&good).is_sound());

        let mut wrong = good.clone();
        wrong["kept_from"] = json!(0);
        assert!(!from(&wrong).is_sound());
        let mut wrong = good.clone();
        wrong["kept_from"] = json!(2);
        assert!(!from(&wrong).is_sound());
        let mut wrong = good.clone();
        wrong["numbers"]["msg_b"] = json!(1);
        assert!(!from(&wrong).is_sound());
        let mut wrong = good.clone();
        wrong["numbers"]["msg_b"] = json!(7);
        assert!(!from(&wrong).is_sound());
        let mut wrong = good.clone();
        wrong["kept"][0]["number"] = json!(2);
        assert!(!from(&wrong).is_sound());
        let mut wrong = good.clone();
        wrong["inputs"][0]["after"] = json!(50);
        assert!(!from(&wrong).is_sound());
    }

    #[test]
    fn r27_a_byte_order_mark_and_windows_line_ends_are_read_through() {
        let text = small();
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(text.as_str().replace('\n', "\r\n").as_bytes());
        let t = Transcript::read(&bytes, &ReadOptions::default());
        assert_eq!(t.counts().bad_lines, 0);
        assert_eq!(t.last_reply(), 2);
        assert_eq!(t.replies(), read(&text).replies());
        assert_eq!(t.position(), bytes.len() as u64);
    }

    #[test]
    fn r27_ids_and_names_of_any_length_are_kept_short() {
        let long_id = "m".repeat(5000);
        let other_id = format!("{}x", "m".repeat(4999));
        let long_tool = "é".repeat(3000);
        let a = ReplyHead::new(&long_id, 1, 2);
        let b = ReplyHead::new(&other_id, 1, 2);
        let mut t = TranscriptText::new();
        t.call(&a, &long_id, &long_tool, json!({}))
            .text(&a, "same reply")
            .text(&b, "another reply");
        let t = read(&t);
        // Two long ids that differ are two replies; the same one is one.
        assert_eq!(t.last_reply(), 2);
        assert_eq!(t.replies()[0].parts.len(), 2);
        assert!(t.replies()[0].id.len() < 100);
        let call = t.replies()[0].calls().next().unwrap();
        assert!(call.tool.len() <= NAME_KEEP);
        assert!(call.id.as_ref().unwrap().len() < 100);
        // The call is still found by the id as the harness wrote it.
        assert_eq!(t.reply_of_call(&long_id), Some(1));
    }
}
