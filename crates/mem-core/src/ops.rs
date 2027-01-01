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

use crate::attribution::unused_answer;
use crate::frames::{FrameKind, fade_line, faded_again_line, frame, misfit_line, unrested_line};
use crate::responses::{FileCheck, ResponseInput, applies_to};
use crate::rows;
use crate::scopes::Named;
use crate::sequence::{Amending, CallRef, Engine, OpenTurn};
use crate::transaction::{self, IdPool};
use crate::triggers::{TriggerInput, find_or_make, normal_spec};
use crate::turn_close::{META_TURNS_CLOSED, META_TURNS_UNMEASURED, count_of};
use crate::versions::{ReviseInput, WriteInput};
use mem_types::{
    AttentionReport, Audience, Check, CheckSpec, DocId, DocumentRow, ElementForm, ElementId,
    ElementKind, ElementState, ErrorCode, IdRef, MemError, MemResult, NodeId, Operation, Outcome,
    PointId, Rating, Reply, Request, RequestRecord, Response, ScopeMode, SearchMode, SessionId,
    TriggerType, WallMs,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The answers that say what was done about an element: the ones named to
/// a model whose answer does not fit the element's kind (section 12).
const FITTING: [Response; 5] = [
    Response::Used,
    Response::Followed,
    Response::Adapted,
    Response::Declined,
    Response::Resolve,
];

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

/// A switch: absent is off.
fn flag(args: &Map<String, Value>, name: &str) -> MemResult<bool> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(on)) => Ok(*on),
        Some(_) => Err(bad(format!("`{name}` is true or false"))),
    }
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

/// The elements a response or a fade names: `ids`, a list, or `id`, one
/// id or several with commas or spaces between them. Each is named once,
/// in the order given.
fn element_ids(args: &Map<String, Value>) -> MemResult<Vec<ElementId>> {
    let named: Vec<String> = match args.get("ids") {
        None | Some(Value::Null) => required(args, "id")?
            .split(|c: char| c == ',' || c.is_whitespace())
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
        scope: text(args, "scope")?,
        default_scope: text(args, "write_scope")?,
        project_scope: text(args, "project_scope")?,
        shadows: match args.get("shadows") {
            None | Some(Value::Null) => None,
            Some(_) => Some(element_id(args, "shadows")?),
        },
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
        scope: text(args, "scope")?,
    })
}

/// One element, as `stats` counts it.
struct Counted {
    kind: &'static str,
    state: String,
    form: &'static str,
    live: bool,
    flagged: bool,
    marked: bool,
}

/// The counts of section 30.3: of a store, or of one of its scopes.
#[derive(Default, serde::Serialize)]
struct Counts {
    elements: u64,
    live: u64,
    by_kind: BTreeMap<&'static str, u64>,
    by_state: BTreeMap<String, u64>,
    by_form: BTreeMap<&'static str, u64>,
    flagged: u64,
    marked: u64,
}

impl Counts {
    fn add(&mut self, element: &Counted) {
        self.elements += 1;
        self.live += u64::from(element.live);
        *self.by_kind.entry(element.kind).or_default() += 1;
        *self.by_state.entry(element.state.clone()).or_default() += 1;
        *self.by_form.entry(element.form).or_default() += 1;
        self.flagged += u64::from(element.flagged);
        self.marked += u64::from(element.marked);
    }
}

/// The stack a client names: `stack`, a list of `name` or `name:mode`
/// (section 31.2). Absent, the session keeps the seat it has.
///
/// The stack comes from a project's settings and the environment, not
/// from the command in hand, so an entry that cannot be read does not
/// fail the command: it is kept as it was written, which is the name of
/// no scope, and is left out when the seat is worked out, with the rest
/// of the stack standing.
fn stack_of(args: &Map<String, Value>) -> MemResult<Option<Vec<Named>>> {
    let entry = |text: &str| Named::parse(text).unwrap_or_else(|_| Named::plain(text.trim()));
    match args.get("stack") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(one)) => Ok(Some(vec![entry(one)])),
        Some(Value::Array(entries)) => Ok(Some(
            entries
                .iter()
                .map(|value| match value {
                    Value::String(text) => entry(text),
                    other => Named::plain(&other.to_string()),
                })
                .collect(),
        )),
        Some(_) => Err(bad("`stack` is a list of scope names")),
    }
}

/// Where the client says a command of no session may sit, in order
/// (section 31.2): names, each without a mode. What is no text is passed
/// over.
fn sits_of(args: &Map<String, Value>) -> Vec<String> {
    let plain = |text: &str| text.split(':').next().unwrap_or(text).trim().to_owned();
    match args.get("sits") {
        Some(Value::String(one)) => vec![plain(one)],
        Some(Value::Array(entries)) => entries
            .iter()
            .filter_map(Value::as_str)
            .map(plain)
            .filter(|name| !name.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// A list of scope names, each `name` or `name:mode`. One name may be
/// given as text.
fn stack_named(args: &Map<String, Value>, key: &str) -> MemResult<Option<Vec<Named>>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(one)) => Ok(Some(vec![Named::parse(one)?])),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| match entry {
                Value::String(text) => Named::parse(text),
                _ => Err(bad(format!(
                    "an entry of `{key}` is a name, or `name:mode`"
                ))),
            })
            .collect::<MemResult<Vec<Named>>>()
            .map(Some),
        Some(_) => Err(bad(format!("`{key}` is a list of scope names"))),
    }
}

/// `mode`: read, weights or full.
fn mode_of(args: &Map<String, Value>) -> MemResult<Option<ScopeMode>> {
    match text(args, "mode")? {
        None => Ok(None),
        Some(word) => ScopeMode::from_word(&word)
            .map(Some)
            .ok_or_else(|| bad("`mode` is read, weights or full")),
    }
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
                // A turn a command opens keeps the seat of a session that
                // has one. A session met here for the first time sits
                // where the client says.
                stack: if self.engine.last_input_text(session)?.is_some() {
                    None
                } else {
                    stack_of(args)?
                },
                ..OpenTurn::default()
            },
        )?;
        Ok(())
    }

    fn run(&self, op: Operation) -> MemResult<Option<Value>> {
        let args = object(&self.request.args)?;
        let session = self.request.session.as_ref();
        let call = self.call();
        // A command given outside any session sits where it says: in the
        // scope it names as its seat, or in the one it writes to (section
        // 31.2). It is held to no mode. One that says neither sits in the
        // first of the places its client names that is a scope of this
        // store; a name that is none is left out, as it is from a stack.
        let seated;
        let mut engine = self.engine;
        if session.is_none() {
            let named = match text(&args, "seat")? {
                Some(name) => Some(name),
                None if matches!(op, Operation::Write) => text(&args, "scope")?,
                None => None,
            };
            let seat = match named {
                Some(name) => Some(engine.scope_named(&name)?.id),
                None => {
                    let mut found = None;
                    for name in sits_of(&args) {
                        match engine.scope_named(&name) {
                            Ok(row) if !row.is_combined() => {
                                found = Some(row.id);
                                break;
                            }
                            Ok(_) | Err(MemError::Refused { .. }) => {}
                            Err(error) => return Err(error),
                        }
                    }
                    found
                }
            };
            if let Some(seat) = seat {
                seated = engine.seated(seat);
                engine = &seated;
            }
        }
        // `all` shows every element of the store to a look, a list and a
        // search (section 31.3).
        let wide;
        if matches!(op, Operation::Look | Operation::Search | Operation::List)
            && flag(&args, "all")?
        {
            wide = engine.showing_all();
            engine = &wide;
        }
        let done = |value: Value| Ok(Some(value));
        match op {
            Operation::Write => {
                let input = write_input(&args)?;
                self.ensure_turn(&args)?;
                let outcome = engine.write(session, input, &call)?;
                let id = IdRef::Element(outcome.id).to_string();
                // A repeat is easiest to see as it is made (section 19).
                let frames: Vec<String> = outcome
                    .nearest
                    .iter()
                    .map(|near| {
                        let held = IdRef::Element(near.id);
                        reply_frame(&[format!(
                            "{id} is written. The nearest the memory already holds is {held} {}: {} (nearness {:.2}). If the new one says the same, keep one of them: mem merge {held} {id}.",
                            near.kind.as_str(),
                            crate::frames::one_line(&near.gist),
                            near.nearness
                        )])
                    })
                    .collect();
                done(json!({ "id": id, "frames": frames }))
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
                    together: u32::try_from(elements.len()).unwrap_or(u32::MAX),
                    call: None,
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
                // An element answered `not_applicable` time after time is
                // one to fade, or one answered untruly (section 12).
                let mut lines = vec![line];
                let stand = engine.na_runs(self.session()?, &elements)?;
                // An answer that does not fit the element's kind is not
                // refused: it is taken as seen, and a few words say so.
                for held in stand.iter().filter(|held| held.misfit) {
                    let fit: Vec<&str> = FITTING
                        .iter()
                        .filter(|answer| applies_to(**answer, held.kind))
                        .map(|answer| answer.as_str())
                        .collect();
                    lines.push(misfit_line(
                        &IdRef::Element(held.id).to_string(),
                        held.kind.as_str(),
                        response.as_str(),
                        &fit,
                    ));
                }
                if unused_answer(response) || stand.iter().any(|held| held.misfit) {
                    let every = engine.env.config.na_fade;
                    // Given together again after the memory doubted it:
                    // no rest, and one line says so for all of them.
                    let unrested: Vec<String> = stand
                        .iter()
                        .filter(|held| held.unrested)
                        .map(|held| IdRef::Element(held.id).to_string())
                        .collect();
                    if !unrested.is_empty() {
                        lines.push(unrested_line(&unrested));
                    }
                    for held in stand {
                        let id = IdRef::Element(held.id).to_string();
                        if held.unrested {
                            // The line on rest has said what is to be done.
                        } else if held.faded.is_some_and(|at| held.run == at + 1) {
                            // Faded, and set aside again: said at once.
                            lines.push(faded_again_line(&id));
                        } else if held.run > 0 && held.run % every == 0 {
                            lines.push(fade_line(&id, held.run));
                        }
                    }
                }
                done(json!({
                    "point": IdRef::Point(point.outcome.point).to_string(),
                    "frames": frames_of(Some(reply_frame(&lines)), point.frames),
                }))
            }
            Operation::Amend => {
                let response: Response = named(
                    args.get("response")
                        .ok_or_else(|| bad("`response` is missing"))?,
                    "the response",
                )?;
                // One answer judged, by `id`, `turn`, `note` and `when`;
                // or several that take the same answer, each an entry of
                // `items` with those fields of its own.
                let maps: Vec<Map<String, Value>> = match args.get("items") {
                    None | Some(Value::Null) => vec![args.clone()],
                    Some(Value::Array(list)) if !list.is_empty() => {
                        list.iter().map(object).collect::<MemResult<_>>()?
                    }
                    Some(_) => {
                        return Err(bad(
                            "`items` is a list of answers, each with `id`, `note` and where it applies `turn` and `when`",
                        ));
                    }
                };
                let mut held = Vec::with_capacity(maps.len());
                for map in &maps {
                    let of_turn = match map.get("turn") {
                        None | Some(Value::Null) => None,
                        Some(_) => match id_ref(map, "turn")? {
                            IdRef::Turn(turn) => Some(turn),
                            _ => return Err(bad("`turn` is not a turn, such as t44")),
                        },
                    };
                    held.push((
                        element_id(map, "id")?,
                        of_turn,
                        text(map, "note")?,
                        text(map, "when")?,
                    ));
                }
                let items: Vec<Amending<'_>> = held
                    .iter()
                    .map(|(id, of_turn, note, when)| Amending {
                        id: *id,
                        of_turn: *of_turn,
                        note: note.as_deref(),
                        when: when.as_deref(),
                    })
                    .collect();
                let mut lines = Vec::new();
                for (id, judged) in engine.amend(self.session()?, response, &items, &call)? {
                    let element = IdRef::Element(id).to_string();
                    let turn = IdRef::Turn(judged.turn);
                    let mut line = if judged.before == judged.after {
                        format!(
                            "\"{}\" stands for {element} in {turn}",
                            judged.after.as_str()
                        )
                    } else {
                        format!(
                            "{element} in {turn} is now \"{}\", where it was \"{}\"",
                            judged.after.as_str(),
                            judged.before.as_str()
                        )
                    };
                    if judged.toward.is_some() {
                        line.push_str("; it is tied to work like your example");
                    }
                    lines.push(line);
                }
                done(json!({ "frames": [reply_frame(&lines)] }))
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
                let elements = element_ids(&args)?;
                let faded = if engine.in_pass(session)? {
                    let [id] = elements[..] else {
                        return Err(bad("an idle pass reviews one element at a time"));
                    };
                    vec![(id, engine.fade_in_pass(session, id, &call)?)]
                } else {
                    self.ensure_turn(&args)?;
                    engine.fade_each(self.session()?, &elements, &call)?
                };
                let lines: Vec<String> = faded
                    .iter()
                    .map(|(id, outcome)| {
                        let record = &outcome.record;
                        format!(
                            "{} faded: {} added toward pruning, {} taken from its strength, {} weights to the context taken back, {} to the work it was set aside in; it rests for the next few turns",
                            IdRef::Element(*id),
                            record.prune_added,
                            record.strength_taken,
                            record.entries_taken.len(),
                            record.aside_taken.len(),
                        )
                    })
                    .collect();
                let sum = |of: fn(&mem_types::FadeRecord) -> f64| -> f64 {
                    faded.iter().map(|(_, outcome)| of(&outcome.record)).sum()
                };
                done(json!({
                    "frames": [reply_frame(&lines)],
                    "prune_added": sum(|record| record.prune_added),
                    "strength_taken": sum(|record| record.strength_taken),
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
            Operation::Idle => self.idle(engine, &args).map(Some),
            Operation::Scope => self.scope(engine, &args).map(Some),
            Operation::Merge => {
                let keep = element_id(&args, "keep")?;
                let drop = element_id(&args, "drop")?;
                let fields = revise_input(&args)?;
                let fields = (fields != ReviseInput::default()).then_some(fields);
                self.ensure_turn(&args)?;
                let merged = engine.merge(session, keep, drop, fields, &call)?;
                let kept = IdRef::Element(merged.keep).to_string();
                let line = format!(
                    "{} is merged into {kept}: what both earned is now in {kept}",
                    IdRef::Element(drop)
                );
                let (point_id, frames) = match merged.point {
                    Some(point) => (
                        Some(IdRef::Point(point.outcome.point).to_string()),
                        point.frames,
                    ),
                    None => (None, Vec::new()),
                };
                done(json!({
                    "id": kept,
                    "point": point_id,
                    "frames": frames_of(Some(reply_frame(&[line])), frames),
                }))
            }
            Operation::Why => {
                let id = element_id(&args, "id")?;
                let turn = match text(&args, "turn")? {
                    None => None,
                    Some(word) => match word.parse::<IdRef>() {
                        Ok(IdRef::Turn(turn)) => Some(turn),
                        _ => match word.parse::<u64>() {
                            Ok(number) => Some(mem_types::TurnNo(number)),
                            Err(_) => {
                                return Err(bad("`turn` is a turn number, or t and the number"));
                            }
                        },
                    },
                };
                let frame = engine.why(session, id, turn)?;
                done(json!({ "frames": [frame] }))
            }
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
                        stack: stack_of(&args)?,
                        prompt: true,
                    },
                )?;
                done(json!({ "turn": opened.turn.get(), "left_out": opened.left_out }))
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
                let failed = flag(&args, "failed")?;
                engine.acted_by_name(session, &name, &action_args(&args), index, failed)?;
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
            Operation::Compacted => {
                self.engine.compacted(self.session()?)?;
                done(Value::Null)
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

    /// `scope` (section 31.10).
    fn scope(&self, engine: &Engine<'_>, args: &Map<String, Value>) -> MemResult<Value> {
        let session = self.request.session.as_ref();
        let names = |key: &str| -> MemResult<Vec<Named>> {
            Ok(stack_named(args, key)?.unwrap_or_default())
        };
        let lines = match text(args, "cmd")?.as_deref() {
            None | Some("show") => engine.scope_show(session)?,
            Some("use") => {
                let session = session.ok_or_else(|| {
                    bad("`scope use` changes the stack of a session; outside one, `mem scope default` sets the project's")
                })?;
                engine.scope_use(session, &names("names")?, &names("project_stack")?)?
            }
            Some("add") => {
                let parents: Vec<String> = names("parents")?
                    .into_iter()
                    .map(|parent| parent.name)
                    .collect();
                let row = engine.scope_add(
                    &required(args, "name")?,
                    &text(args, "about")?.unwrap_or_default(),
                    &parents,
                    mode_of(args)?,
                )?;
                vec![format!(
                    "the scope {} is made [{}]",
                    row.name,
                    row.mode.as_str()
                )]
            }
            Some("about") => {
                let row = engine.scope_about(
                    &required(args, "name")?,
                    &text(args, "about")?.unwrap_or_default(),
                )?;
                vec![format!(
                    "{} is for: {}",
                    row.name,
                    crate::frames::one_line(&row.about)
                )]
            }
            Some("mode") => {
                let mode = mode_of(args)?.ok_or_else(|| bad("`mode` is read, weights or full"))?;
                let row = engine.scope_mode(&required(args, "name")?, mode)?;
                vec![format!(
                    "{} is held {} where a stack names no mode",
                    row.name,
                    row.mode.as_str()
                )]
            }
            Some(_) => return Err(bad("a scope command is show, use, add, about or mode")),
        };
        Ok(json!({ "frames": [reply_frame(&lines)] }))
    }

    /// `engine` is seated where a command of no session sits, so that a
    /// pass begun outside any session has that view (section 31.2).
    fn idle(&self, engine: &Engine<'_>, args: &Map<String, Value>) -> MemResult<Value> {
        let session = self.request.session.as_ref();
        let call = self.call();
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
                // A pass without reviews has no view (section 31.6).
                let engine = self.engine;
                engine.close_abandoned(self.wall)?;
                let outcome = engine.idle_run()?;
                Ok(pass_result(&outcome))
            }
            "due" => {
                engine.close_abandoned(self.wall)?;
                let why = engine.idle_due(session)?;
                Ok(json!({ "due": why.is_none(), "why": why }))
            }
            _ => Err(bad("an idle command is begin, next, keep, end, run or due")),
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
        failed: bool,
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
            Some(index) => self.acted(turn, index, failed),
            // An action this program never saw a point for: nothing to mark.
            None => Ok(()),
        }
    }

    /// `mem stats` (section 30.3): counts, for the store and for each of
    /// its scopes, and the store-wide figures. It reads only.
    pub fn stats(&self) -> MemResult<Value> {
        let txn = self.store.begin_read()?;
        let result = (|| {
            let wide = rows::store_wide(txn.as_ref(), self.env.config)?;
            let nodes = crate::pruning::all_element_nodes(txn.as_ref())?;
            // The counts of the whole store, and the same counts for each
            // scope (section 31.10), each element counted in the scope it
            // lives in.
            let scopes = crate::scopes::Scopes::read(txn.as_ref())?;
            let mut all = Counts::default();
            let mut by_scope: BTreeMap<String, Counts> = BTreeMap::new();
            if !scopes.none_stored() {
                for scope in scopes.all() {
                    by_scope.insert(scope.name.clone(), Counts::default());
                }
            }
            for node in &nodes {
                // What a seat keeps for an element is in that seat's
                // record. Whether it is leased or standing is counted as
                // the seat of its own scope keeps it; it is flagged or
                // marked where any seat has it so.
                let records = if scopes.none_stored() {
                    Vec::new()
                } else {
                    txn.records_of(node.node)?
                };
                let own = records.iter().find(|record| record.scope == node.scope);
                let state = match own {
                    Some(record) if node.state.is_live() && !node.scope.is_root() => {
                        record.view.state
                    }
                    _ => node.state,
                };
                let counted = Counted {
                    kind: node.kind.as_str(),
                    state: serde_json::to_value(state)
                        .ok()
                        .and_then(|value| value.as_str().map(str::to_owned))
                        .unwrap_or_default(),
                    form: match node.form {
                        ElementForm::Full => "full",
                        ElementForm::Gist => "gist",
                        ElementForm::Stub => "stub",
                    },
                    live: node.state != ElementState::Pruned,
                    flagged: node.flagged || records.iter().any(|record| record.view.flagged),
                    marked: node.marked || records.iter().any(|record| record.view.marked),
                };
                all.add(&counted);
                if !scopes.none_stored() {
                    by_scope
                        .entry(scopes.name_of(node.scope))
                        .or_default()
                        .add(&counted);
                }
            }
            let Counts {
                live,
                by_kind,
                by_state,
                by_form,
                flagged,
                marked,
                ..
            } = all;
            let turns = count_of(txn.as_ref(), META_TURNS_CLOSED)?;
            let unmeasured = count_of(txn.as_ref(), META_TURNS_UNMEASURED)?;
            // The measurement health of each seat (section 33.2).
            let measurement = crate::measure::seat_health(txn.as_ref(), self.env.config)?;
            Ok(json!({
                "by_scope": by_scope,
                "layer_entries": txn.count(mem_types::Table::Layer)?,
                "records": txn.count(mem_types::Table::Record)?,
                "measurement": measurement,
                "episodes": crate::episodes::tally(txn.as_ref())?,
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
    // A command of the model that was refused is counted, by its code, in
    // the round of its session: how often the memory says no is part of
    // what it costs to use (section 33.2).
    if let Outcome::Failed(error) = &reply.outcome
        && op.audience() == Audience::Model
        && let Some(session) = &request.session
    {
        let _ = engine.count_refusal(session, error.code);
    }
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
