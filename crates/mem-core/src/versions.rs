// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Writing and versions (SPEC.md section 19).
//!
//! `write` stores a new element; `revise` makes a new version of one. Each
//! is done in two parts, because nothing outside is awaited inside a
//! transaction (section 22.1, rule 5): the text is checked against the size
//! limits and its meaning vector is computed first ([`prepare_write`],
//! [`prepare_revise`]), and then everything is stored in one transaction
//! ([`apply_write`], [`apply_revise`]).
//!
//! A write makes a row: `prune_weight` at 0 or the value given, strength at
//! `S0`, an entry at 0 for each own trigger. A revision changes nothing in
//! the row except to make an entry at 0 for a trigger it adds (section 23,
//! rule 4). Who wrote an element is not recorded (section 2, principle 4).

use crate::Env;
use crate::records::{Origin, open_fetched, open_turn_of};
use crate::rows::{self, resolve_element};
use crate::transaction::{IdPool, bump_seq};
use crate::triggers::{TriggerInput, find_or_make, normal_spec};
use crate::vector_text::{element_index_text, element_vector_text, embed_one};
use mem_types::{
    Check, CheckSpec, ChunkIdentity, Config, ElementForm, ElementId, ElementKind, ElementVersion,
    EmbedUse, ErrorCode, Holder, IdKind, IdRef, MeaningVector, MemError, MemResult, NodeId,
    OccasionId, Source, StoreError, TriggerSpec, TriggerType, Txn, WordRow,
};

/// What `mem write` is given (section 30.3).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WriteInput {
    /// The kind.
    pub kind: ElementKind,
    /// The one line that is offered.
    pub gist: String,
    /// The text loaded on request.
    pub body: Option<String>,
    /// The element's own triggers, each a type and a pattern.
    pub triggers: Vec<TriggerInput>,
    /// The situation it applies in (procedure, caution).
    pub when: Option<String>,
    /// The action (procedure, caution).
    pub do_: Option<String>,
    /// The outcome it serves (procedure, caution).
    pub why: Option<String>,
    /// The optional observation of whether `do` was carried out, with its
    /// `expect`.
    pub check: Option<CheckSpec>,
    /// What the element was derived from: ids of elements and of chunks.
    pub sources: Vec<IdRef>,
    /// The starting `prune_weight`; 0 when not given.
    pub prune_weight: Option<f64>,
}

/// What `mem revise` is given: any field of a write except `kind`. A field
/// that is given replaces the old one; a field that is not given is
/// inherited (section 19, "Versions").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviseInput {
    /// A new gist.
    pub gist: Option<String>,
    /// A new body.
    pub body: Option<String>,
    /// New own triggers, replacing the old ones.
    pub triggers: Option<Vec<TriggerInput>>,
    /// A new `when`.
    pub when: Option<String>,
    /// A new `do`.
    pub do_: Option<String>,
    /// A new `why`.
    pub why: Option<String>,
    /// A new `check`.
    pub check: Option<CheckSpec>,
    /// New sources, replacing the old ones.
    pub sources: Option<Vec<IdRef>>,
}

/// A write that has passed the checks, with its meaning vector computed
/// (section 19, step 1).
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedWrite {
    /// What was given.
    pub input: WriteInput,
    /// The meaning vector of its text; empty with no component, or where
    /// the component failed or knows nothing of the text.
    pub vector: Option<MeaningVector>,
}

/// What a write did.
#[derive(Clone, Debug, PartialEq)]
pub struct WriteOutcome {
    /// The new id.
    pub id: ElementId,
    /// The new node.
    pub node: NodeId,
    /// The elements the command names: the new element and each element in
    /// its `sources[]` (section 11, way 1).
    pub names: Vec<NodeId>,
    /// The `fetched` occasion of the new element, where the command came
    /// from a session with a turn open.
    pub occasion: Option<OccasionId>,
}

/// What becomes of the stored meaning vector at a revision.
#[derive(Clone, Debug, PartialEq)]
pub enum VectorChange {
    /// The text the vector is made from did not change.
    Keep,
    /// The vector of the new text.
    Set(MeaningVector),
    /// The new text has no vector: none is stored until `mem recompute`
    /// fills it in (section 6.5).
    Clear,
}

/// A revision that has passed the checks, with the vector of its new text.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedRevise {
    /// The version the revision was prepared against.
    pub base: ElementId,
    /// The element.
    pub node: NodeId,
    /// What was given.
    pub input: ReviseInput,
    /// What becomes of the meaning vector.
    pub vector: VectorChange,
}

/// What a revision did.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviseOutcome {
    /// The new id.
    pub id: ElementId,
    /// The element's node, unchanged.
    pub node: NodeId,
    /// The elements the command names: the element, and each element in
    /// the sources it gave.
    pub names: Vec<NodeId>,
}

fn too_large(what: &str, limit: u64) -> MemError {
    MemError::refused(
        ErrorCode::TooLarge,
        format!("{what} is over its limit of {limit}"),
    )
}

fn bad(message: impl Into<String>) -> MemError {
    MemError::refused(ErrorCode::BadArgument, message)
}

fn chars(text: &str) -> u64 {
    u64::try_from(text.chars().count()).unwrap_or(u64::MAX)
}

fn has_line_break(text: &str) -> bool {
    text.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
}

/// The text of an element checked against the rules of section 5.2 and the
/// size limits of section 24. Over a limit is `too_large`; anything else
/// that is wrong is `bad_argument`. Nothing is changed by a refusal.
fn check_text(config: &Config, version: &ElementVersion) -> MemResult<()> {
    if version.gist.trim().is_empty() {
        return Err(bad("an element needs a gist"));
    }
    if has_line_break(&version.gist) {
        return Err(bad("a gist is one line"));
    }
    if chars(&version.gist) > config.gist_max {
        return Err(too_large("the gist", config.gist_max));
    }
    if let Some(body) = &version.body
        && chars(body) > config.body_max
    {
        return Err(too_large("the body", config.body_max));
    }
    let procedure_like = version.kind.is_procedure_like();
    if !procedure_like
        && (version.when.is_some()
            || version.do_.is_some()
            || version.why.is_some()
            || version.check.is_some())
    {
        return Err(bad(
            "when, do, why and check belong to a procedure or a caution",
        ));
    }
    if let Some(why) = &version.why {
        if has_line_break(why) {
            return Err(bad("why is one line"));
        }
        if chars(why) > config.why_max {
            return Err(too_large("why", config.why_max));
        }
    }
    if let Some(spec) = &version.check {
        let regexes: Vec<&str> = match &spec.check {
            Check::CommandRan { regex } | Check::FileContains { regex, .. } => vec![regex],
            Check::ToolCalled { .. } | Check::PathTouched { .. } => Vec::new(),
        };
        for regex in regexes {
            if chars(regex) > config.regex_max {
                return Err(too_large("the regex of the check", config.regex_max));
            }
        }
    }
    Ok(())
}

/// The triggers a command gives, checked: at most `TRIGGERS_MAX`, and a
/// time trigger only on a commitment (section 5.4).
fn check_triggers(config: &Config, kind: ElementKind, triggers: &[TriggerInput]) -> MemResult<()> {
    if u64::try_from(triggers.len()).unwrap_or(u64::MAX) > config.triggers_max {
        return Err(too_large("the number of own triggers", config.triggers_max));
    }
    if kind != ElementKind::Commitment && triggers.iter().any(|t| t.kind == TriggerType::Time) {
        return Err(bad("a time trigger belongs to a commitment"));
    }
    Ok(())
}

/// Checks a write and computes its meaning vector, before the transaction
/// begins (section 19, step 1). A write over a size limit of section 24 is
/// refused with `too_large` and changes nothing.
pub fn prepare_write(env: &Env<'_>, input: WriteInput) -> MemResult<PreparedWrite> {
    let text = ElementVersion {
        kind: input.kind,
        gist: input.gist.clone(),
        body: input.body.clone(),
        when: input.when.clone(),
        do_: input.do_.clone(),
        why: input.why.clone(),
        check: input.check.clone(),
        ..ElementVersion::default()
    };
    check_text(env.config, &text)?;
    check_triggers(env.config, input.kind, &input.triggers)?;
    if input.prune_weight.is_some_and(|weight| !weight.is_finite()) {
        return Err(bad("prune_weight is a finite number"));
    }
    let vector = embed_one(env, &element_vector_text(&text), EmbedUse::Point);
    Ok(PreparedWrite { input, vector })
}

/// What `sources[]` resolves to.
struct Sources {
    /// The sources as stored.
    stored: Vec<Source>,
    /// The elements named, by node.
    elements: Vec<NodeId>,
    /// The paths of the documents whose chunks are named.
    documents: Vec<String>,
}

/// Resolves the ids of `sources[]` (section 5.2): for an element, its
/// node; for a reference chunk, its identity (section 18) and the hash of
/// its text now. An id nothing has is refused with `unknown_id`.
fn resolve_sources(txn: &dyn Txn, given: &[IdRef]) -> MemResult<Sources> {
    let mut sources = Sources {
        stored: Vec::new(),
        elements: Vec::new(),
        documents: Vec::new(),
    };
    for id in given {
        let source = match id {
            IdRef::Element(element) => {
                let (node, _) = resolve_element(txn, *element)?;
                if !sources.elements.contains(&node.node) {
                    sources.elements.push(node.node);
                }
                Source::Element { node: node.node }
            }
            IdRef::Chunk(chunk) => {
                let unknown = || {
                    MemError::refused(
                        ErrorCode::UnknownId,
                        format!("no chunk has the id c{}", chunk.get()),
                    )
                };
                let row = txn.chunk(*chunk)?.ok_or_else(unknown)?;
                let document = txn.document(row.doc)?.ok_or_else(unknown)?;
                if !sources.documents.contains(&document.path) {
                    sources.documents.push(document.path.clone());
                }
                Source::Chunk {
                    identity: ChunkIdentity {
                        path: document.path,
                        heading_path: row.heading_path,
                        number: row.number_under_heading,
                    },
                    text_hash: row.text_hash,
                }
            }
            IdRef::Point(_) | IdRef::Pass(_) => {
                return Err(bad("a source is an element or a chunk"));
            }
        };
        if !sources.stored.contains(&source) {
            sources.stored.push(source);
        }
    }
    Ok(sources)
}

/// The paths of the documents a list of stored sources points into.
fn document_paths(sources: &[Source]) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    for source in sources {
        let path = match source {
            Source::Chunk { identity, .. } => &identity.path,
            Source::Document { path } => path,
            Source::Element { .. } => continue,
        };
        if !paths.contains(path) {
            paths.push(path.clone());
        }
    }
    paths
}

/// The trigger nodes a command's triggers name, made where new, each once.
fn own_triggers(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    given: &[TriggerInput],
    working_folder: Option<&str>,
) -> MemResult<Vec<NodeId>> {
    let mut own = Vec::new();
    for trigger in given {
        let spec = normal_spec(trigger, working_folder, env.windows_paths)?;
        let node = find_or_make(txn, ids, &spec)?;
        if !own.contains(&node) {
            own.push(node);
        }
    }
    Ok(own)
}

/// Adds, as own triggers, the paths of the documents the sources point
/// into (section 18, "Elements written about a chunk"): the element is
/// then called when the document is opened. The trigger is a literal path,
/// compared for equality.
fn add_document_triggers(
    txn: &mut dyn Txn,
    ids: &mut IdPool<'_>,
    own: &mut Vec<NodeId>,
    paths: &[String],
) -> MemResult<()> {
    for path in paths {
        let node = find_or_make(txn, ids, &TriggerSpec::DocumentPath(path.clone()))?;
        if !own.contains(&node) {
            own.push(node);
        }
    }
    Ok(())
}

/// Replaces the rows of the exact-word index for an element with those of
/// its present text: `gist`, `body`, `when`, `do`, `why`, each word and each
/// identifying word, an identifying word whole and also by its words
/// (section 6.4, "What is indexed").
pub fn index_element(txn: &mut dyn Txn, env: &Env<'_>, version: &ElementVersion) -> MemResult<()> {
    let holder = Holder::Element(version.node);
    txn.delete_words_of(holder)?;
    for (kind, word) in env.words.entries(&element_index_text(version)) {
        txn.put_word(&WordRow { kind, word, holder })?;
    }
    Ok(())
}

/// The working folder of the session a command came from.
fn working_folder(txn: &dyn Txn, origin: &Origin<'_>) -> MemResult<Option<String>> {
    Ok(match origin.session {
        Some(session) => txn.session(session)?.and_then(|row| row.working_folder),
        None => None,
    })
}

/// Stores a new element, as one transaction's worth of work (section 19,
/// steps 2 to 4):
///
/// 2. The element is stored with a new `id` and a new `node`, state
///    `active`, form `full`, `created = recent_from = now`.
/// 3. Its row is made: `prune_weight` at 0 or the value given; strength at
///    `S0`; an entry at 0 for each of its own triggers. A reference chunk
///    in `sources[]` adds the document's path as an own trigger.
/// 4. Its words enter the exact-word index, and its pairs are recorded.
///
/// The write opens a `fetched` occasion of the new element at the step of
/// the command; the element is not offered in that turn and `last_shown`
/// stays empty, so it is still never shown. It adds 1 to `seq` (section
/// 22.1, rule 7). A write adds no weight: what the thought spent on it adds
/// is applied at the round close like any other attention.
pub fn apply_write(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    prepared: &PreparedWrite,
    origin: &Origin<'_>,
) -> MemResult<WriteOutcome> {
    let config = env.config;
    let input = &prepared.input;
    let wide = bump_seq(txn, config)?;
    let now = wide.now();
    let folder = working_folder(txn, origin)?;
    let id = ElementId(ids.take(IdKind::Element)?);
    let node = NodeId(ids.take(IdKind::Node)?);

    let sources = resolve_sources(txn, &input.sources)?;
    let mut own = own_triggers(txn, env, ids, &input.triggers, folder.as_deref())?;
    add_document_triggers(txn, ids, &mut own, &sources.documents)?;

    let version = ElementVersion {
        id,
        node,
        kind: input.kind,
        gist: input.gist.clone(),
        body: input.body.clone(),
        triggers: own.clone(),
        when: input.when.clone(),
        do_: input.do_.clone(),
        why: input.why.clone(),
        check: input.check.clone(),
        sources: sources.stored,
        prev: None,
        superseded: false,
    };
    let starting = input.prune_weight.unwrap_or(0.0);
    let node_row = rows::new_element_node(node, input.kind, id, now, starting);
    txn.put_element_version(&version)?;
    txn.put_element_node(&node_row)?;
    rows::make_row(txn, config, node, starting, &own)?;
    index_element(txn, env, &version)?;
    if let Some(vector) = &prepared.vector {
        txn.put_element_vector(node, vector)?;
        if let Some(calibration) = rows::calibration_in_use(txn, env, &wide)? {
            rows::record_pairs(txn, env, &calibration, node, vector)?;
        }
    }

    let mut occasion = None;
    if let Some(turn) = open_turn_of(txn, origin)? {
        occasion = open_fetched(txn, ids, &wide, &node_row, &turn, origin.step, false)?;
        for source in &sources.elements {
            if let Some(row) = txn.element_node(*source)? {
                open_fetched(txn, ids, &wide, &row, &turn, origin.step, true)?;
            }
        }
    }
    let mut names = vec![node];
    names.extend(sources.elements);
    Ok(WriteOutcome {
        id,
        node,
        names,
        occasion,
    })
}

/// The text of a revision: each field given replaces the old one, each
/// field not given is inherited. `kind` cannot be changed.
fn merged_text(old: &ElementVersion, input: &ReviseInput) -> ElementVersion {
    ElementVersion {
        kind: old.kind,
        gist: input.gist.clone().unwrap_or_else(|| old.gist.clone()),
        body: input.body.clone().or_else(|| old.body.clone()),
        when: input.when.clone().or_else(|| old.when.clone()),
        do_: input.do_.clone().or_else(|| old.do_.clone()),
        why: input.why.clone().or_else(|| old.why.clone()),
        check: input.check.clone().or_else(|| old.check.clone()),
        ..ElementVersion::default()
    }
}

/// Checks a revision against the element as it stands and computes the
/// vector of its new text, before the transaction begins. The id may name
/// a superseded version: it is taken as the node's current version. An id
/// no element has is `unknown_id`; an element that is not live is
/// `not_live`; over a size limit is `too_large`.
pub fn prepare_revise(
    txn: &dyn Txn,
    env: &Env<'_>,
    id: ElementId,
    input: ReviseInput,
) -> MemResult<PreparedRevise> {
    let (node, old) = resolve_element(txn, id)?;
    rows::require_live(&node)?;
    let text = merged_text(&old, &input);
    if !old.kind.is_procedure_like()
        && (input.when.is_some()
            || input.do_.is_some()
            || input.why.is_some()
            || input.check.is_some())
    {
        return Err(bad(
            "when, do, why and check belong to a procedure or a caution",
        ));
    }
    check_text(env.config, &text)?;
    if let Some(triggers) = &input.triggers {
        check_triggers(env.config, old.kind, triggers)?;
    }
    let new_text = element_vector_text(&text);
    let vector = if new_text == element_vector_text(&old) {
        VectorChange::Keep
    } else {
        match embed_one(env, &new_text, EmbedUse::Point) {
            Some(vector) => VectorChange::Set(vector),
            None => VectorChange::Clear,
        }
    };
    Ok(PreparedRevise {
        base: old.id,
        node: node.node,
        input,
        vector,
    })
}

/// The form after a revision (section 19): `form` says what stage D has
/// deleted and a revision has not since given back. A revision of a
/// procedure or caution that supplies `do` and `why`, and any revision of a
/// fact or commitment, gives back what a stub lost; one that supplies
/// `body` gives back the body. A revision never moves `form` forward.
fn form_after(old: ElementForm, kind: ElementKind, input: &ReviseInput) -> ElementForm {
    let gives_fields = !kind.is_procedure_like() || (input.do_.is_some() && input.why.is_some());
    let gives_body = input.body.is_some();
    match old {
        ElementForm::Full => ElementForm::Full,
        ElementForm::Gist if gives_body => ElementForm::Full,
        ElementForm::Gist => ElementForm::Gist,
        ElementForm::Stub if gives_fields && gives_body => ElementForm::Full,
        ElementForm::Stub if gives_fields => ElementForm::Gist,
        ElementForm::Stub => ElementForm::Stub,
    }
}

/// Makes a new version of an element, as one transaction's worth of work
/// (section 19, "Versions"):
///
/// 1. The relationship vector, the moving averages and every number belong
///    to the node and pass to the new version unchanged.
/// 2. The node keeps its state and its lease.
/// 3. The triggers are inherited unless the revision replaces them. A
///    trigger that is dropped keeps its entry in the row and is no longer
///    an own trigger. A trigger the revision adds as own gets an entry at 0
///    if the row has none; an existing entry is left as it is.
/// 4. `form` is given back as far as the revision supplies what stage D
///    deleted, and never moves forward.
/// 5. `v_for`, `v_against` and the counters start at 0. `flagged`,
///    `insistent` and `last_note` are inherited.
/// 6. The meaning vector is computed from the new text. The exact-word
///    index and the pairs are updated.
/// 7. The old version becomes `superseded` and is kept. The node's open
///    occasions in every session pass to the new version.
/// 8. The new version counts as already shown in the turn it is made.
///
/// It adds 1 to `seq`. If the element was revised by another writer since
/// [`prepare_revise`] read it, the operation loses a conflict and is run
/// again from fresh reads.
pub fn apply_revise(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    prepared: &PreparedRevise,
    origin: &Origin<'_>,
) -> MemResult<ReviseOutcome> {
    let config = env.config;
    let input = &prepared.input;
    let stale = || MemError::Store(StoreError::Conflict);
    let first = txn.element_node(prepared.node)?.ok_or_else(stale)?;
    if first.current != prepared.base {
        return Err(stale());
    }
    rows::require_live(&first)?;
    let mut old = rows::current_version(txn, &first)?;
    let wide = bump_seq(txn, config)?;
    let folder = working_folder(txn, origin)?;
    let turn = open_turn_of(txn, origin)?;

    let sources = match &input.sources {
        Some(given) => Some(resolve_sources(txn, given)?),
        None => None,
    };
    // A revision names the element: it has an occasion in the turn from
    // this step on, and so do the elements in the sources it gives.
    if let Some(turn) = &turn {
        open_fetched(txn, ids, &wide, &first, turn, origin.step, true)?;
        if let Some(sources) = &sources {
            for source in &sources.elements {
                if let Some(row) = txn.element_node(*source)? {
                    open_fetched(txn, ids, &wide, &row, turn, origin.step, true)?;
                }
            }
        }
    }
    let mut node = txn.element_node(prepared.node)?.ok_or_else(stale)?;

    let mut own = match &input.triggers {
        Some(given) => own_triggers(txn, env, ids, given, folder.as_deref())?,
        None => old.triggers.clone(),
    };
    let stored_sources = match &sources {
        Some(sources) => sources.stored.clone(),
        None => old.sources.clone(),
    };
    add_document_triggers(txn, ids, &mut own, &document_paths(&stored_sources))?;
    for trigger in &own {
        rows::ensure_entry(txn, node.node, *trigger)?;
    }

    let id = ElementId(ids.take(IdKind::Element)?);
    let text = merged_text(&old, input);
    let version = ElementVersion {
        id,
        node: node.node,
        triggers: own,
        sources: stored_sources,
        prev: Some(old.id),
        superseded: false,
        ..text
    };
    txn.put_element_version(&version)?;
    old.superseded = true;
    txn.put_element_version(&old)?;

    node.current = id;
    node.form = form_after(node.form, node.kind, input);
    node.v_for = 0;
    node.v_against = 0;
    node.unanswered = 0;
    node.unanswered_c = 0.0;
    node.unanswered_top = 0.0;
    node.miss_run = 0;
    if let Some(turn) = &turn {
        node.last_shown = Some(turn.number);
    }
    txn.put_element_node(&node)?;

    index_element(txn, env, &version)?;
    let calibration = rows::calibration_in_use(txn, env, &wide)?;
    match &prepared.vector {
        VectorChange::Keep => {}
        VectorChange::Set(vector) => {
            txn.put_element_vector(node.node, vector)?;
            rows::refresh_pairs(txn, env, calibration.as_ref(), node.node, Some(vector))?;
        }
        VectorChange::Clear => {
            txn.delete_element_vector(node.node)?;
            rows::refresh_pairs(txn, env, calibration.as_ref(), node.node, None)?;
        }
    }

    for mut occasion in txn.occasions_of_node(node.node)? {
        if !occasion.closed && occasion.element != id {
            occasion.element = id;
            txn.put_occasion(&occasion)?;
        }
    }
    let mut names = vec![node.node];
    if let Some(sources) = sources {
        names.extend(sources.elements);
    }
    Ok(ReviseOutcome {
        id,
        node: node.node,
        names,
    })
}

#[cfg(test)]
#[path = "versions_tests.rs"]
mod tests;
