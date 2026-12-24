// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The operations as requests and replies (SPEC.md sections 30.1, 30.2 and
//! 30.3).
//!
//! [`handle`] reads the arguments of an operation from a [`Request`], asks
//! the [`Engine`] for it and writes the result into a [`Reply`]. It covers
//! the model's and the harness's operations and, of the user's, `stats`
//! and `config`. The operations that read or write files (`index`,
//! `serve`, `health`, `backup`, `export`, `import`, `recompute`) belong to
//! the store process: for those [`handle`] gives `None`.
//!
//! A request whose id was answered before is answered from the record
//! (section 22.1, rule 4).

use crate::frames::{FrameKind, frame};
use crate::responses::{FileCheck, ResponseInput};
use crate::rows;
use crate::sequence::{CallRef, Engine, OpenTurn};
use crate::transaction::{self, IdPool};
use crate::triggers::{TriggerInput, find_or_make, normal_spec};
use crate::turn_close::{META_TURNS_CLOSED, META_TURNS_UNMEASURED, count_of};
use crate::versions::{ReviseInput, WriteInput};
use mem_types::{
    AttentionReport, Check, CheckSpec, DocId, DocumentRow, ElementForm, ElementId, ElementKind,
    ElementState, ErrorCode, IdRef, MemError, MemResult, NodeId, Operation, PointId, Rating, Reply,
    Request, RequestRecord, Response, SearchMode, SessionId, TriggerType, WallMs,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn bad(message: impl Into<String>) -> MemError {
    MemError::refused(ErrorCode::BadArgument, message)
}

fn no_session() -> MemError {
    MemError::refused(ErrorCode::NoSession, "the operation needs a session")
}

/// The arguments of a request: an object, or nothing.
fn object(args: &Value) -> MemResult<Map<String, Value>> {
    match args {
        Value::Null => Ok(Map::new()),
        Value::Object(map) => Ok(map.clone()),
        _ => Err(bad("the arguments are not an object")),
    }
}

fn text(args: &Map<String, Value>, name: &str) -> MemResult<Option<String>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(bad(format!("`{name}` is not text"))),
    }
}

fn required(args: &Map<String, Value>, name: &str) -> MemResult<String> {
    text(args, name)?.ok_or_else(|| bad(format!("`{name}` is missing")))
}

fn number(args: &Map<String, Value>, name: &str) -> MemResult<Option<u64>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| bad(format!("`{name}` is not a whole number"))),
    }
}

/// A value of one of the named kinds of `mem-types`, read by its name.
fn named<T: serde::de::DeserializeOwned>(value: &Value, what: &str) -> MemResult<T> {
    serde_json::from_value(value.clone()).map_err(|_| bad(format!("{what} is not known")))
}

fn id_ref(args: &Map<String, Value>, name: &str) -> MemResult<IdRef> {
    required(args, name)?
        .parse::<IdRef>()
        .map_err(|_| bad(format!("`{name}` is not an id")))
}

fn element_id(args: &Map<String, Value>, name: &str) -> MemResult<ElementId> {
    match id_ref(args, name)? {
        IdRef::Element(id) => Ok(id),
        _ => Err(MemError::refused(
            ErrorCode::UnknownId,
            "no element has that id",
        )),
    }
}

/// The elements a response names: `ids`, a list, or `id`, one id or
/// several with commas between them. Each is named once, in the order
/// given.
fn element_ids(args: &Map<String, Value>) -> MemResult<Vec<ElementId>> {
    let named: Vec<String> = match args.get("ids") {
        None | Some(Value::Null) => required(args, "id")?
            .split(',')
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .collect(),
        Some(Value::Array(list)) => list
            .iter()
            .map(|id| id.as_str().map(|id| id.trim().to_owned()))
            .collect::<Option<_>>()
            .ok_or_else(|| bad("`ids` is not a list of ids"))?,
        Some(_) => return Err(bad("`ids` is not a list of ids")),
    };
    let mut ids = Vec::new();
    for name in &named {
        match name.parse::<IdRef>() {
            Ok(IdRef::Element(id)) => {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            Ok(_) => {
                return Err(MemError::refused(
                    ErrorCode::UnknownId,
                    format!("{name}: no element has that id"),
                ));
            }
            Err(_) => return Err(bad(format!("`{name}` is not an id"))),
        }
    }
    if ids.is_empty() {
        return Err(bad("`id` is missing"));
    }
    Ok(ids)
}

fn trigger(value: &Value) -> MemResult<TriggerInput> {
    let map = value
        .as_object()
        .ok_or_else(|| bad("a trigger is a type and a pattern"))?;
    let kind: TriggerType = named(
        map.get("type")
            .ok_or_else(|| bad("a trigger has no type"))?,
        "the trigger type",
    )?;
    Ok(TriggerInput {
        kind,
        pattern: required(map, "pattern")?,
    })
}

fn triggers(args: &Map<String, Value>) -> MemResult<Option<Vec<TriggerInput>>> {
    match args.get("triggers") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(all)) => all.iter().map(trigger).collect::<MemResult<_>>().map(Some),
        Some(_) => Err(bad("`triggers` is not a list")),
    }
}

fn sources(args: &Map<String, Value>) -> MemResult<Option<Vec<IdRef>>> {
    match args.get("sources") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(all)) => all
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .and_then(|text| text.parse::<IdRef>().ok())
                    .ok_or_else(|| bad("a source is not an id"))
            })
            .collect::<MemResult<_>>()
            .map(Some),
        Some(_) => Err(bad("`sources` is not a list")),
    }
}

/// `check` with `expect` beside it or inside it.
fn check(args: &Map<String, Value>) -> MemResult<Option<CheckSpec>> {
    let Some(Value::Object(given)) = args.get("check") else {
        return match args.get("check") {
            None | Some(Value::Null) => Ok(None),
            Some(_) => Err(bad("`check` is not an object")),
        };
    };
    let mut spec = given.clone();
    if let Some(expect) = args.get("expect") {
        spec.insert("expect".to_owned(), expect.clone());
    }
    spec.entry("expect").or_insert_with(|| json!("seen"));
    serde_json::from_value(Value::Object(spec))
        .map(Some)
        .map_err(|_| bad(format!("the check is not one of {}", Check::FORMS)))
}

fn write_input(args: &Map<String, Value>) -> MemResult<WriteInput> {
    let kind: ElementKind = named(
        args.get("kind").ok_or_else(|| bad("`kind` is missing"))?,
        "the kind",
    )?;
    let prune_weight = match args.get("prune_weight") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_f64()
                .ok_or_else(|| bad("`prune_weight` is not a number"))?,
        ),
    };
    Ok(WriteInput {
        kind,
        gist: required(args, "gist")?,
        body: text(args, "body")?,
        triggers: triggers(args)?.unwrap_or_default(),
        when: text(args, "when")?,
        do_: text(args, "do")?,
        why: text(args, "why")?,
        check: check(args)?,
        sources: sources(args)?.unwrap_or_default(),
        prune_weight,
    })
}

fn revise_input(args: &Map<String, Value>) -> MemResult<ReviseInput> {
    if args.contains_key("kind") {
        return Err(bad("a revision cannot change the kind"));
    }
    Ok(ReviseInput {
        gist: text(args, "gist")?,
        body: text(args, "body")?,
        triggers: triggers(args)?,
        when: text(args, "when")?,
        do_: text(args, "do")?,
        why: text(args, "why")?,
        check: check(args)?,
        sources: sources(args)?,
    })
}

/// The arguments of an action: an object of name to value, in the order
/// given. A value that is not text is written as its JSON.
fn action_args(args: &Map<String, Value>) -> Vec<(String, String)> {
    match args.get("args") {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(name, value)| {
                let value = match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                (name.clone(), value)
            })
            .collect(),
        Some(Value::String(text)) => vec![("arguments".to_owned(), text.clone())],
        _ => Vec::new(),
    }
}

fn reply_frame(lines: &[String]) -> String {
    frame(FrameKind::Reply, lines)
}

fn frames_of(first: Option<String>, rest: Vec<String>) -> Value {
    let all: Vec<String> = first.into_iter().chain(rest).collect();
    json!(all)
}

/// One request, as its own run of transactions. `wall` is the wall time of
/// the request, read only to close abandoned turns.
struct Handler<'e, 'a> {
    engine: &'e Engine<'a>,
    request: &'e Request,
    wall: WallMs,
    /// Of the documents a query would list, those whose files the caller
    /// finds changed since they were indexed (section 10, step 5).
    changed: &'e dyn Fn(Vec<DocumentRow>) -> BTreeSet<DocId>,
}

impl Handler<'_, '_> {
    fn call(&self) -> CallRef {
        CallRef {
            reply: self.request.step,
            call_id: self.request.call_id.clone(),
            request: self.request.id.clone(),
        }
    }

    fn session(&self) -> MemResult<&SessionId> {
        self.request.session.as_ref().ok_or_else(no_session)
    }

    /// "A request with no open turn" (section 22.1): a point, a report or a
    /// memory command of the model for a session with no open turn opens
    /// one first, with the input text the request carries, or failing that
    /// the input text of the session's last turn, or failing that none. A
    /// request with no session opens none.
    fn ensure_turn(&self, args: &Map<String, Value>) -> MemResult<()> {
        let Some(session) = self.request.session.as_ref() else {
            return Ok(());
        };
        if !self.engine.outside_turn(Some(session))? || self.engine.in_pass(Some(session))? {
            return Ok(());
        }
        let input_text = match text(args, "input_text")? {
            Some(given) => given,
            None => self.engine.last_input_text(session)?.unwrap_or_default(),
        };
        self.engine.open_turn(
            session,
            &OpenTurn {
                input_text,
                first_reply: self.request.step,
                working_folder: text(args, "working_folder")?,
                wall: self.wall,
                ..OpenTurn::default()
            },
        )?;
        Ok(())
    }

    fn run(&self, op: Operation) -> MemResult<Option<Value>> {
        let args = object(&self.request.args)?;
        let session = self.request.session.as_ref();
        let call = self.call();
        let engine = self.engine;
        let done = |value: Value| Ok(Some(value));
        match op {
            Operation::Write => {
                let input = write_input(&args)?;
                self.ensure_turn(&args)?;
                let outcome = engine.write(session, input, &call)?;
                done(json!({ "id": IdRef::Element(outcome.id).to_string() }))
            }
            Operation::Look => {
                self.ensure_turn(&args)?;
                let outcome = match id_ref(&args, "id")? {
                    IdRef::Element(id) => match session {
                        Some(session) if !engine.outside_turn(Some(session))? => {
                            engine.look(session, id, &call)?
                        }
                        _ => engine.look_outside_turn(session, id, &call)?,
                    },
                    IdRef::Chunk(id) => engine.look_chunk(session, id, &call)?,
                    _ => {
                        return Err(MemError::refused(
                            ErrorCode::UnknownId,
                            "no element or chunk has that id",
                        ));
                    }
                };
                done(json!({ "frames": [outcome.frame] }))
            }
            Operation::Search => {
                let words = required(&args, "words")?;
                let mode: SearchMode = match args.get("mode") {
                    None | Some(Value::Null) => SearchMode::Plain,
                    Some(value) => named(value, "the mode")?,
                };
                let page = number(&args, "page")?.unwrap_or(1);
                self.ensure_turn(&args)?;
                let listed = engine.listed(session, &words, mode, page, &call)?;
                let changed = (self.changed)(listed);
                let outcome = engine.search(session, &words, mode, page, &changed, &call)?;
                done(json!({ "frames": [outcome.frame], "total": outcome.total }))
            }
            Operation::Respond => {
                let elements = element_ids(&args)?;
                let response: Response = named(
                    args.get("response")
                        .ok_or_else(|| bad("`response` is missing"))?,
                    "the response",
                )?;
                if response == Response::Revise {
                    return Err(bad("a revision is made with `revise`"));
                }
                let lease_trigger = match args.get("trigger") {
                    None | Some(Value::Null) => None,
                    Some(value) => Some(engine.trigger_node(session, &trigger(value)?)?),
                };
                let input = ResponseInput {
                    response,
                    note: text(&args, "note")?,
                    rounds: number(&args, "rounds")?,
                    trigger: lease_trigger,
                    step: None,
                };
                let line = format!(
                    "{} recorded for {}",
                    args["response"],
                    elements
                        .iter()
                        .map(|id| IdRef::Element(*id).to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                if engine.in_pass(session)? {
                    let [id] = elements[..] else {
                        return Err(bad("an idle pass reviews one element at a time"));
                    };
                    engine.respond_in_pass(session, id, &input, &call)?;
                    return done(json!({ "frames": [reply_frame(&[line])] }));
                }
                self.ensure_turn(&args)?;
                let (_, point) = engine.respond_each(self.session()?, &elements, &input, &call)?;
                done(json!({
                    "point": IdRef::Point(point.outcome.point).to_string(),
                    "frames": frames_of(Some(reply_frame(&[line])), point.frames),
                }))
            }
            Operation::Revise => {
                let id = element_id(&args, "id")?;
                let input = revise_input(&args)?;
                self.ensure_turn(&args)?;
                let (outcome, point) = engine.revise(session, id, input, &call)?;
                let new = IdRef::Element(outcome.id).to_string();
                let line = format!("{} is now {new}", IdRef::Element(id));
                let (point_id, frames) = match point {
                    Some(point) => (
                        Some(IdRef::Point(point.outcome.point).to_string()),
                        point.frames,
                    ),
                    None => (None, Vec::new()),
                };
                done(json!({
                    "id": new,
                    "point": point_id,
                    "frames": frames_of(Some(reply_frame(&[line])), frames),
                }))
            }
            Operation::Fade => {
                let id = element_id(&args, "id")?;
                let outcome = if engine.in_pass(session)? {
                    engine.fade_in_pass(session, id, &call)?
                } else {
                    self.ensure_turn(&args)?;
                    engine.fade(self.session()?, id, &call)?
                };
                let record = &outcome.record;
                let line = format!(
                    "{} faded: {} added toward pruning, {} taken from its strength, {} weights to the context taken back",
                    IdRef::Element(id),
                    record.prune_added,
                    record.strength_taken,
                    record.entries_taken.len(),
                );
                done(json!({
                    "frames": [reply_frame(&[line])],
                    "prune_added": record.prune_added,
                    "strength_taken": record.strength_taken,
                }))
            }
            Operation::List => {
                let page = number(&args, "page")?.unwrap_or(1);
                let outcome = engine.list(session, page, &call)?;
                done(json!({ "frames": [outcome.frame] }))
            }
            Operation::Pending => {
                self.ensure_turn(&args)?;
                let outcome = engine.pending(session, &call)?;
                done(json!({ "frames": [outcome.frame] }))
            }
            Operation::Rate => {
                let rating: Rating = named(
                    args.get("rating")
                        .ok_or_else(|| bad("`rating` is missing"))?,
                    "the rating",
                )?;
                let session = self.session()?;
                if !engine.outside_turn(Some(session))? {
                    engine.command(session, "rate", &[], &call)?;
                }
                let closed = engine.rate(session, rating)?;
                let line = match closed {
                    Some(round) => format!("round {} rated and closed", round.number.get()),
                    None => "rating held until the turn closes".to_owned(),
                };
                done(json!({ "frames": [reply_frame(&[line])] }))
            }
            Operation::Idle => self.idle(&args).map(Some),
            Operation::OpenTurn => {
                let session = self.session()?;
                engine.close_abandoned(self.wall)?;
                let opened = engine.open_turn(
                    session,
                    &OpenTurn {
                        input_text: text(&args, "input_text")?.unwrap_or_default(),
                        input_id: text(&args, "input_id")?,
                        first_reply: number(&args, "first_reply")?.or(self.request.step),
                        wall: self.wall,
                        working_folder: text(&args, "working_folder")?,
                        cut: false,
                    },
                )?;
                done(json!({ "turn": opened.turn.get() }))
            }
            Operation::Point => {
                let session = self.session()?;
                self.ensure_turn(&args)?;
                match required(&args, "kind")?.as_str() {
                    "prompt" => {
                        let turn = engine.open_turn_number(session)?;
                        let point = engine.prompt_point(turn)?;
                        done(json!({
                            "point": IdRef::Point(point.outcome.point).to_string(),
                            "frames": point.frames,
                        }))
                    }
                    "action" => {
                        let name = required(&args, "name")?;
                        let acted = engine.act(session, &name, &action_args(&args), &call)?;
                        let mut frames = Vec::new();
                        let mut points = Vec::new();
                        if let Some(cut) = acted.cut_prompt {
                            points.push(IdRef::Point(cut.outcome.point).to_string());
                            frames.extend(cut.frames);
                        }
                        points.push(IdRef::Point(acted.point.outcome.point).to_string());
                        frames.extend(acted.point.frames);
                        done(json!({
                            "point": points.last(),
                            "points": points,
                            "turn": acted.turn.get(),
                            "index": acted.index,
                            "frames": frames,
                        }))
                    }
                    _ => Err(bad("a point is `prompt` or `action`")),
                }
            }
            Operation::Shown => {
                let point = match id_ref(&args, "point")? {
                    IdRef::Point(id) => id,
                    _ => PointId(0),
                };
                engine.shown(point)?;
                done(Value::Null)
            }
            Operation::Acted => {
                let session = self.session()?;
                let name = required(&args, "name")?;
                let index = number(&args, "index")?.and_then(|n| u32::try_from(n).ok());
                engine.acted_by_name(session, &name, &action_args(&args), index)?;
                done(Value::Null)
            }
            Operation::Report => {
                let mut given = self.request.args.clone();
                // The pass may be named as `idle begin` printed it.
                if let Some(pass) = given.pointer_mut("/subject/pass")
                    && let Some(Ok(IdRef::Pass(id))) = pass.as_str().map(str::parse::<IdRef>)
                {
                    *pass = json!(id.get());
                }
                let report: AttentionReport = serde_json::from_value(given).map_err(|error| {
                    MemError::refused(
                        ErrorCode::RefusedReport,
                        format!("the report does not parse: {error}"),
                    )
                })?;
                self.ensure_turn(&Map::new())?;
                engine.any_report(&report)?;
                done(Value::Null)
            }
            Operation::CloseTurn => {
                let session = self.session()?;
                let mut checks: BTreeMap<NodeId, FileCheck> = BTreeMap::new();
                if let Some(Value::Object(given)) = args.get("checks") {
                    for (id, result) in given {
                        let IdRef::Element(id) = id
                            .parse::<IdRef>()
                            .map_err(|_| bad("a check is keyed by an id"))?
                        else {
                            return Err(bad("a check is keyed by an element id"));
                        };
                        let result = match result.as_str() {
                            Some("made") => FileCheck::Made,
                            Some("not_made") => FileCheck::NotMade,
                            Some("not_evaluated") | None => FileCheck::NotEvaluated,
                            Some(_) => return Err(bad("a check result is not known")),
                        };
                        checks.insert(engine.node_of(id)?, result);
                    }
                }
                let closed = engine.close_turn(session, checks)?;
                done(json!({
                    "measured": closed.turn.measured,
                    "round_closed": closed.round.map(|round| round.number.get()),
                }))
            }
            Operation::EndSession => {
                let closed = self.engine.end_session(self.session()?)?;
                done(json!({ "round_closed": closed.map(|round| round.number.get()) }))
            }
            Operation::Stats => engine.stats().map(Some),
            Operation::Config => done(
                serde_json::to_value(engine.env.config)
                    .map_err(|error| bad(format!("the configuration does not print: {error}")))?,
            ),
            Operation::Index
            | Operation::Serve
            | Operation::Recompute
            | Operation::Health
            | Operation::Backup
            | Operation::Export
            | Operation::Import => Ok(None),
        }
    }

    fn idle(&self, args: &Map<String, Value>) -> MemResult<Value> {
        let session = self.request.session.as_ref();
        let call = self.call();
        let engine = self.engine;
        match required(args, "cmd")?.as_str() {
            "begin" => {
                engine.close_abandoned(self.wall)?;
                let pass = engine.idle_begin(session, &call)?;
                Ok(json!({ "pass": IdRef::Pass(pass).to_string() }))
            }
            "next" => {
                let frames: Vec<String> = match engine.idle_next(session, &call)? {
                    Some(shown) => vec![shown.frame],
                    None => vec![reply_frame(&[
                        "every place has been reviewed: mem idle end".to_owned(),
                    ])],
                };
                Ok(json!({ "frames": frames }))
            }
            "keep" => {
                let id = element_id(args, "id")?;
                engine.idle_keep(id)?;
                let line = format!("{} is kept as a standing concern", IdRef::Element(id));
                Ok(json!({ "frames": [reply_frame(&[line])] }))
            }
            "end" => {
                let outcome = engine.idle_end(session, &call)?;
                Ok(pass_result(&outcome))
            }
            "run" => {
                engine.close_abandoned(self.wall)?;
                let outcome = engine.idle_run()?;
                Ok(pass_result(&outcome))
            }
            _ => Err(bad("an idle command is begin, next, keep, end or run")),
        }
    }
}

fn pass_result(outcome: &crate::idle::PassOutcome) -> Value {
    let line = format!(
        "pass ended: {} attended, {} kept, {} nudged, {} to gist, {} to stub, {} pruned, {} traces expired",
        outcome.attended.len(),
        outcome.kept.len(),
        outcome.nudged.len(),
        outcome.stage_d.to_gist.len(),
        outcome.stage_d.to_stub.len(),
        outcome.stage_d.pruned.len(),
        outcome.stage_d.deleted.len(),
    );
    json!({
        "pass": IdRef::Pass(outcome.pass).to_string(),
        "attended": outcome.attended.len(),
        "kept": outcome.kept.len(),
        "nudged": outcome.nudged.len(),
        "to_gist": outcome.stage_d.to_gist.len(),
        "to_stub": outcome.stage_d.to_stub.len(),
        "pruned": outcome.stage_d.pruned.len(),
        "expired": outcome.stage_d.deleted.len(),
        "frames": [reply_frame(&[line])],
    })
}

impl Engine<'_> {
    /// The node of an element id.
    pub fn node_of(&self, id: ElementId) -> MemResult<NodeId> {
        let txn = self.store.begin_read()?;
        let found = rows::resolve_element(txn.as_ref(), id).map(|(node, _)| node.node);
        let _ = txn.roll_back();
        found
    }

    /// The number of the session's open turn.
    pub fn open_turn_number(&self, session: &SessionId) -> MemResult<mem_types::TurnNo> {
        let txn = self.store.begin_read()?;
        let found = txn
            .session(session)
            .map_err(MemError::from)
            .and_then(|row| row.and_then(|row| row.open_turn).ok_or_else(no_session));
        let _ = txn.roll_back();
        found
    }

    /// The input text of the session's last turn, if it has had one.
    pub fn last_input_text(&self, session: &SessionId) -> MemResult<Option<String>> {
        let txn = self.store.begin_read()?;
        let found = (|| {
            let Some(last) = txn.session(session)?.and_then(|row| row.last_turn) else {
                return Ok(None);
            };
            Ok(txn.turn(last)?.map(|turn| turn.input_text))
        })();
        let _ = txn.roll_back();
        found
    }

    /// The node of a trigger given as a type and a pattern, made if the
    /// store has none like it.
    pub fn trigger_node(
        &self,
        session: Option<&SessionId>,
        input: &TriggerInput,
    ) -> MemResult<NodeId> {
        let mut ids = IdPool::new(self.store);
        transaction::run(self.store, self.env.config, &mut ids, |txn, ids| {
            let folder = match session {
                Some(session) => txn.session(session)?.and_then(|row| row.working_folder),
                None => None,
            };
            let spec = normal_spec(input, folder.as_deref(), self.env.windows_paths)?;
            find_or_make(txn, ids, &spec)
        })
    }

    /// Confirms that an action of the session's open turn was carried out:
    /// the one with that index, or the first not yet confirmed that has
    /// that name and those arguments.
    pub fn acted_by_name(
        &self,
        session: &SessionId,
        name: &str,
        args: &[(String, String)],
        index: Option<u32>,
    ) -> MemResult<()> {
        let turn = self.open_turn_number(session)?;
        let index = match index {
            Some(index) => Some(index),
            None => {
                let txn = self.store.begin_read()?;
                let actions = txn.actions_of_turn(turn);
                let _ = txn.roll_back();
                actions?
                    .into_iter()
                    .find(|action| {
                        !action.acted
                            && action.name == name
                            && action.args.len() == args.len()
                            && action
                                .args
                                .iter()
                                .zip(args)
                                .all(|(a, (n, v))| &a.name == n && &a.value == v)
                    })
                    .map(|action| action.index)
            }
        };
        match index {
            Some(index) => self.acted(turn, index),
            // An action this program never saw a point for: nothing to mark.
            None => Ok(()),
        }
    }

    /// `mem stats` (section 30.3): counts, and the store-wide figures. It
    /// reads only.
    pub fn stats(&self) -> MemResult<Value> {
        let txn = self.store.begin_read()?;
        let result = (|| {
            let wide = rows::store_wide(txn.as_ref(), self.env.config)?;
            let nodes = crate::pruning::all_element_nodes(txn.as_ref())?;
            let mut by_kind: BTreeMap<&str, u64> = BTreeMap::new();
            let mut by_state: BTreeMap<String, u64> = BTreeMap::new();
            let mut by_form: BTreeMap<&str, u64> = BTreeMap::new();
            let (mut flagged, mut marked) = (0u64, 0u64);
            for node in &nodes {
                *by_kind.entry(node.kind.as_str()).or_default() += 1;
                let state = serde_json::to_value(node.state)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default();
                *by_state.entry(state).or_default() += 1;
                let form = match node.form {
                    ElementForm::Full => "full",
                    ElementForm::Gist => "gist",
                    ElementForm::Stub => "stub",
                };
                *by_form.entry(form).or_default() += 1;
                flagged += u64::from(node.flagged);
                marked += u64::from(node.marked);
            }
            let live = nodes
                .iter()
                .filter(|node| node.state != ElementState::Pruned)
                .count();
            let turns = count_of(txn.as_ref(), META_TURNS_CLOSED)?;
            let unmeasured = count_of(txn.as_ref(), META_TURNS_UNMEASURED)?;
            Ok(json!({
                "elements": nodes.len(),
                "live": live,
                "by_kind": by_kind,
                "by_state": by_state,
                "by_form": by_form,
                "situations": txn.count(mem_types::Table::Situation)?,
                "chunks": txn.count(mem_types::Table::Chunk)?,
                "documents": txn.count(mem_types::Table::Document)?,
                "h": wide.h,
                "s_mean": wide.s_mean,
                "s_count": wide.s_count,
                "rounds_closed": wide.rounds_closed,
                "flagged": flagged,
                "marked": marked,
                "turns_closed": turns,
                "unmeasured_share": if turns == 0 { 0.0 } else { unmeasured as f64 / turns as f64 },
            }))
        })();
        let _ = txn.roll_back();
        result
    }
}

/// Answers one request. Gives `None` for an operation that belongs to the
/// store process (it reads or writes files). An operation name this
/// program does not have is refused with `bad_argument`. An error of the
/// store that section 30.1 has no code for is reported as `conflict` when
/// retries ran out, and otherwise as `bad_argument` with the store's
/// message.
pub fn handle(engine: &Engine<'_>, request: &Request, wall: WallMs) -> Option<Reply> {
    handle_with(engine, request, wall, &|_| BTreeSet::new())
}

/// [`handle`], with the caller's check of the documents a query would
/// list: it gives those whose files have changed since they were
/// indexed, having indexed again the ones it could (section 10, step 5).
pub fn handle_with(
    engine: &Engine<'_>,
    request: &Request,
    wall: WallMs,
    changed: &dyn Fn(Vec<DocumentRow>) -> BTreeSet<DocId>,
) -> Option<Reply> {
    let id = request.id.clone();
    let Some(op) = Operation::from_name(&request.op) else {
        return Some(Reply::failed(
            id,
            ErrorCode::BadArgument,
            format!("`{}` is not an operation", request.op),
        ));
    };
    // Asked twice, done once.
    if let Ok(txn) = engine.store.begin_read() {
        let before = txn.request(&id);
        let _ = txn.roll_back();
        if let Ok(Some(record)) = before
            && let Ok(reply) = serde_json::from_str::<Reply>(&record.reply)
        {
            return Some(reply);
        }
    }
    let handler = Handler {
        engine,
        request,
        wall,
        changed,
    };
    let reply = match handler.run(op) {
        Ok(None) => return None,
        Ok(Some(result)) => Reply::done(id.clone(), result),
        Err(error) => Reply::of_error(id.clone(), &error).unwrap_or_else(|| {
            Reply::failed(id.clone(), ErrorCode::BadArgument, error.to_string())
        }),
    };
    // Only what was applied is remembered: a refusal changed nothing and
    // is worked out again if asked again.
    if reply.ok()
        && let Ok(line) = serde_json::to_string(&reply)
    {
        let mut ids = IdPool::new(engine.store);
        let _ = transaction::run(engine.store, engine.env.config, &mut ids, |txn, _| {
            txn.put_request(&RequestRecord {
                id: id.clone(),
                reply: line.clone(),
            })?;
            Ok(())
        });
    }
    Some(reply)
}

#[cfg(test)]
#[path = "ops_tests.rs"]
mod tests;
