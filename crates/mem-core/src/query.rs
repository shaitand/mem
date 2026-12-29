// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The query and the flat view (SPEC.md section 10, with the "Asked" rule of
//! section 6.4 and "In a query" of section 18).
//!
//! The query is the same computation as the offered list. It runs when the
//! model asks, with the model's words added. A query shows results and
//! changes nothing: it writes an exposure record, opens no occasion and
//! changes no stored number; its words never enter the context text, and
//! no situation is created, reused or marked attended by it (section 23).
//!
//! The meaning vector of the words is computed before the transaction
//! ([`prepare_query`]); reading the files of the documents whose chunks are
//! to be listed is the caller's part ([`listed_documents`]).

use crate::Env;
use crate::calling::{Call, PointView, compute_calls, ring2_calls};
use crate::context::{make_present, situation_nearness};
use crate::frames::{FrameKind, LineForm, LineOf, element_line, escape, frame, one_line};
use crate::records::{Origin, open_fetched, open_turn_of, write_exposure};
use crate::reference::{elements_about_document, source_changed};
use crate::rows::{self, PAGE, attended_or_created, in_work, resolve_element};
use crate::scopes;
use crate::transaction::IdPool;
use crate::triggers::fired_by_input;
use crate::vector_text::{embed_one, query_vector_text};
use mem_types::{
    Calibration, ChunkId, ChunkRow, ContextEntry, DocId, DocumentRow, ElementForm, ElementId,
    ElementNode, ElementState, ElementVersion, EmbedUse, ErrorCode, ExposureDetail, Holder, IdRef,
    MeaningVector, MemError, MemResult, NodeId, NodeKind, OccasionId, SearchMode, Source,
    StoreWide, Txn, WordKind,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// What a result is marked as (section 10, steps 2 and 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mark {
    /// Live, and at or above the work line.
    OutOfWork,
    /// A standing concern.
    Standing,
    /// Held back by a lease.
    Leased,
    /// At rest in this session.
    AtRest,
    /// A resolved commitment.
    Resolved,
    /// A trace of a pruned element.
    Trace,
    /// A reference chunk.
    Chunk,
    /// A chunk whose document changed and could not be indexed again in
    /// time.
    Changed,
    /// An element whose source no longer matches the text it was written
    /// about.
    SourceChanged,
}

impl Mark {
    /// The words of the mark as printed.
    pub fn as_str(self) -> &'static str {
        match self {
            Mark::OutOfWork => "out of work",
            Mark::Standing => "standing",
            Mark::Leased => "leased",
            Mark::AtRest => "at rest",
            Mark::Resolved => "resolved",
            Mark::Trace => "trace",
            Mark::Chunk => "chunk",
            Mark::Changed => "changed",
            Mark::SourceChanged => "source changed",
        }
    }
}

/// A query ready to run: its words, and what was worked out from them
/// before the transaction began.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedQuery {
    /// The words as given.
    pub words: String,
    /// The mode.
    pub mode: SearchMode,
    /// The page asked for, from 1.
    pub page: u64,
    /// The meaning vector of the words; empty for `--exact`, with no
    /// component, and where the component failed or knows none of them.
    pub vector: Option<MeaningVector>,
    /// `W`: the query's distinct words, in the order they first stand.
    pub distinct: Vec<String>,
    /// The query's distinct identifying words.
    pub identifying: Vec<String>,
    /// How many words the query holds, repeats counted.
    pub word_count: usize,
}

/// Works out what a query needs before its transaction begins: its words
/// and identifying words (section 6.4, "Asked"), and for the plain and the
/// covering query the meaning vector of the words. A page below 1 is
/// refused with `bad_argument`.
pub fn prepare_query(
    env: &Env<'_>,
    words: &str,
    mode: SearchMode,
    page: u64,
) -> MemResult<PreparedQuery> {
    if page == 0 {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            "pages are numbered from 1",
        ));
    }
    let all = env.words.words(words);
    let word_count = all.len();
    let mut distinct: Vec<String> = Vec::new();
    for word in all {
        if !distinct.contains(&word) {
            distinct.push(word);
        }
    }
    let mut identifying: Vec<String> = Vec::new();
    for word in env.words.identifying_words(words) {
        if !identifying.contains(&word) {
            identifying.push(word);
        }
    }
    let vector = match mode {
        SearchMode::Exact => None,
        SearchMode::Plain | SearchMode::Cover => {
            embed_one(env, query_vector_text(words), EmbedUse::Point)
        }
    };
    Ok(PreparedQuery {
        words: words.to_owned(),
        mode,
        page,
        vector,
        distinct,
        identifying,
        word_count,
    })
}

/// What a result is.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// An element or a trace, by its current version.
    Element {
        /// Its node row.
        node: Box<ElementNode>,
        /// Its current version.
        version: Box<ElementVersion>,
        /// Its `prune_weight`.
        prune_weight: f64,
    },
    /// A reference chunk.
    Chunk {
        /// The chunk.
        chunk: Box<ChunkRow>,
        /// Its document's path.
        path: String,
    },
}

/// One result of a query.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryResult {
    /// The id it is printed with.
    pub id: IdRef,
    /// Its ring (section 10, step 3).
    pub ring: u8,
    /// `rel`, taken against the turn's context, the triggers the words
    /// fire and the situations the words make present. A chunk has 0.
    pub rel: f64,
    /// `near_q`: the larger of its nearness to the meaning vector of the
    /// words and the fraction of the query's distinct words it holds.
    pub near_q: f64,
    /// What it is marked as.
    pub marks: Vec<Mark>,
    /// What a view adds to the marks (section 31.3): the scope of an
    /// element outside it, and the element that shadows one.
    pub also: Vec<String>,
    /// What it is.
    pub found: Found,
    /// For a pick of the covering query, the words it covered.
    pub covered: Vec<String>,
    /// For a chunk, the elements written about it, listed beneath it. They
    /// are not results by that listing.
    pub beneath: Vec<(ElementId, Vec<Mark>)>,
}

/// What a query gives.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchOutcome {
    /// The picks of a covering query, in the order picked.
    pub picks: Vec<QueryResult>,
    /// The result lines of the page asked for, in the order printed.
    pub page: Vec<QueryResult>,
    /// How many results there are in all.
    pub total: usize,
    /// The frame of kind `search` to print.
    pub frame: String,
}

/// A result while it is being worked out.
#[derive(Clone, Debug)]
struct Candidate {
    found: Found,
    ring: u8,
    rel: f64,
    /// Its nearness to the meaning vector of the words.
    near_vector: f64,
    /// The words of `W` it holds.
    held: BTreeSet<String>,
    /// Its meaning vector, for the covering query.
    vector: Option<MeaningVector>,
    marks: Vec<Mark>,
    also: Vec<String>,
}

impl Candidate {
    fn near_q(&self, distinct: usize) -> f64 {
        self.near_vector.max(fraction(self.held.len(), distinct))
    }

    fn id(&self) -> IdRef {
        match &self.found {
            Found::Element { version, .. } => IdRef::Element(version.id),
            Found::Chunk { chunk, .. } => IdRef::Chunk(chunk.id),
        }
    }
}

/// The fraction of a word set that is held. The fraction of an empty set
/// is 0.
fn fraction(held: usize, of: usize) -> f64 {
    if of == 0 {
        0.0
    } else {
        // Counts of words are far below 2^53, so the conversion is exact.
        held as f64 / of as f64
    }
}

/// The order of results (section 10, step 3): by ring; within a ring the
/// larger `rel`; then the larger `near_q`; then an element before a chunk;
/// then for elements the lower `prune_weight` (a value below 0 counting as
/// 0), the more recently attended, the older and the lower id; for chunks
/// the document path and then the chunk number. Kind is not a key of a
/// query.
fn order_of_results(a: &Candidate, b: &Candidate, distinct: usize) -> Ordering {
    a.ring
        .cmp(&b.ring)
        .then(b.rel.total_cmp(&a.rel))
        .then(b.near_q(distinct).total_cmp(&a.near_q(distinct)))
        .then_with(|| match (&a.found, &b.found) {
            (Found::Element { .. }, Found::Chunk { .. }) => Ordering::Less,
            (Found::Chunk { .. }, Found::Element { .. }) => Ordering::Greater,
            (
                Found::Element {
                    node: x,
                    prune_weight: px,
                    ..
                },
                Found::Element {
                    node: y,
                    prune_weight: py,
                    ..
                },
            ) => px
                .max(0.0)
                .total_cmp(&py.max(0.0))
                .then(attended_or_created(y).cmp(&attended_or_created(x)))
                .then(x.created.cmp(&y.created))
                .then(x.node.cmp(&y.node)),
            (
                Found::Chunk {
                    chunk: x,
                    path: path_x,
                },
                Found::Chunk {
                    chunk: y,
                    path: path_y,
                },
            ) => path_x
                .cmp(path_y)
                .then(x.number.cmp(&y.number))
                .then(x.id.cmp(&y.id)),
        })
}

/// Everything a query worked out, before a page is cut from it.
struct Computed {
    /// Every result, in order.
    results: Vec<Candidate>,
    wide: StoreWide,
    calibration: Option<Calibration>,
    turn: Option<mem_types::TurnNo>,
}

/// Step 1 and step 3 of section 10: who is a result, and in what order.
fn compute(
    txn: &dyn Txn,
    env: &Env<'_>,
    origin: &Origin<'_>,
    query: &PreparedQuery,
    changed: &BTreeSet<DocId>,
) -> MemResult<Computed> {
    let config = env.config;
    let wide = rows::store_wide(txn, config)?;
    let now = wide.now();
    let exact_only = query.mode == SearchMode::Exact;
    let calibration = if exact_only || query.vector.is_none() {
        None
    } else {
        rows::calibration_in_use(txn, env, &wide)?
    };
    let turn = open_turn_of(txn, origin)?;
    let session = match origin.session {
        Some(id) => txn.session(id)?,
        None => None,
    };
    let folder = session
        .as_ref()
        .and_then(|row| row.working_folder.as_deref());
    let mut at_rest: BTreeSet<NodeId> = BTreeSet::new();
    if let Some(session) = &session {
        for rest in txn.rests_of_session(&session.id)? {
            if session.turn_count < rest.rest_until {
                at_rest.insert(rest.node);
            }
        }
    }

    // The triggers the words fire: a keyword in the words, a path in the
    // words.
    let fired: Vec<NodeId> = if exact_only {
        Vec::new()
    } else {
        fired_by_input(txn, &query.words, folder, env.windows_paths)?
    };
    // The situations the words make present.
    let mut situations: Vec<(NodeId, f64)> = Vec::new();
    let enough_words = u64::try_from(query.word_count).unwrap_or(u64::MAX) >= config.sit_min_words;
    if enough_words
        && let (Some(calibration), Some(vector)) = (&calibration, &query.vector)
        && let Some(near) = situation_nearness(txn, env, calibration, &wide, vector)?
    {
        situations = near
            .into_iter()
            .filter(|(_, nearness)| *nearness >= config.near_call)
            .collect();
        situations.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        situations.truncate(usize::try_from(config.sit_k).unwrap_or(usize::MAX));
    }

    // `rel` is taken against the turn's context, the triggers the words
    // fire and the situations the words make present.
    let mut context: Vec<ContextEntry> = turn
        .as_ref()
        .map(|turn| turn.context.clone())
        .unwrap_or_default();
    for trigger in &fired {
        make_present(&mut context, *trigger, NodeKind::Trigger, 1.0);
    }
    for (situation, nearness) in &situations {
        make_present(&mut context, *situation, NodeKind::Situation, *nearness);
    }
    // Only what is learned is read here: no vector, no words.
    let learned_view = PointView {
        now,
        context: &context,
        vector: None,
        identifying: &[],
        calibration: None,
    };
    let learned: BTreeMap<NodeId, Call> = compute_calls(txn, env, &learned_view)?;

    // Who the words call.
    let mut by_words: BTreeSet<NodeId> = BTreeSet::new();
    let mut by_trigger: BTreeSet<NodeId> = BTreeSet::new();
    for trigger in &fired {
        for entry in txn.weights_to(*trigger)? {
            let own = match txn.element_node(entry.owner)? {
                Some(node) => rows::current_version(txn, &node)?
                    .triggers
                    .contains(trigger),
                None => false,
            };
            if own || entry.weight > 0.0 {
                by_trigger.insert(entry.owner);
            }
        }
    }
    by_words.extend(by_trigger.iter().copied());
    for (situation, _) in &situations {
        for entry in txn.weights_to(*situation)? {
            if entry.weight > 0.0 {
                by_words.insert(entry.owner);
            }
        }
    }
    let mut held_by: BTreeMap<Holder, BTreeSet<String>> = BTreeMap::new();
    for word in &query.distinct {
        for holder in txn.holders_of_word(WordKind::Word, word)? {
            held_by.entry(holder).or_default().insert(word.clone());
        }
    }
    for word in &query.identifying {
        for holder in txn.holders_of_word(WordKind::Identifying, word)? {
            held_by.entry(holder).or_default();
        }
    }
    let mut element_near: BTreeMap<NodeId, f64> = BTreeMap::new();
    let mut chunk_near: BTreeMap<ChunkId, f64> = BTreeMap::new();
    if let (Some(calibration), Some(vector)) = (&calibration, &query.vector) {
        let mut after = None;
        loop {
            let page = txn.element_vectors(after, PAGE)?;
            let Some(last) = page.last() else { break };
            after = Some(last.node);
            for row in &page {
                let nearness = env.meaning.near(calibration, vector, &row.vector);
                if nearness > 0.0 {
                    element_near.insert(row.node, nearness);
                }
            }
        }
        let mut after = None;
        loop {
            let page = txn.chunks(after, PAGE)?;
            let Some(last) = page.last() else { break };
            after = Some(last.id);
            for chunk in &page {
                if let Some(theirs) = &chunk.vector {
                    let nearness = env.meaning.near(calibration, vector, theirs);
                    if nearness > 0.0 {
                        chunk_near.insert(chunk.id, nearness);
                    }
                }
            }
        }
    }
    let distinct = query.distinct.len();
    for (holder, held) in &held_by {
        if let Holder::Element(node) = holder {
            // It holds one of the words (and so also where the fraction it
            // holds reaches NEAR_QUERY).
            let _ = held;
            by_words.insert(*node);
        }
    }
    for (node, nearness) in &element_near {
        if *nearness >= config.near_query {
            by_words.insert(*node);
        }
    }

    let mut results: Vec<Candidate> = Vec::new();
    for id in &by_words {
        let Some(node) = txn.element_node(*id)? else {
            continue;
        };
        let version = rows::current_version(txn, &node)?;
        let call = learned.get(id);
        let hand = call.is_some_and(|call| call.hand > 0.0);
        let ring = if by_trigger.contains(id) || hand {
            0
        } else {
            1
        };
        let prune_weight = rows::prune_weight(txn, *id)?;
        let mut marks = Vec::new();
        match node.state {
            ElementState::Active if !in_work(prune_weight, config, wide.h) => {
                marks.push(Mark::OutOfWork);
            }
            ElementState::Standing => marks.push(Mark::Standing),
            ElementState::Leased => marks.push(Mark::Leased),
            ElementState::Resolved => marks.push(Mark::Resolved),
            ElementState::Pruned => marks.push(Mark::Trace),
            ElementState::Active | ElementState::Superseded => {}
        }
        if at_rest.contains(id) {
            marks.push(Mark::AtRest);
        }
        if source_changed(&version) {
            marks.push(Mark::SourceChanged);
        }
        results.push(Candidate {
            also: scopes::marks_of(txn, &node)?,
            ring,
            rel: call.map_or(0.0, |call| call.rel),
            near_vector: element_near.get(id).copied().unwrap_or(0.0),
            held: held_by
                .get(&Holder::Element(*id))
                .cloned()
                .unwrap_or_default(),
            vector: txn.element_vector(*id)?,
            marks,
            found: Found::Element {
                node: Box::new(node),
                version: Box::new(version),
                prune_weight,
            },
        });
    }
    // Chunks are results like elements, by meaning and by words, marked as
    // chunks. A chunk is ring 1 and has a `rel` of 0.
    let mut chunk_ids: BTreeSet<ChunkId> = held_by
        .keys()
        .filter_map(|holder| match holder {
            Holder::Chunk(chunk) => Some(*chunk),
            Holder::Element(_) => None,
        })
        .collect();
    chunk_ids.extend(
        chunk_near
            .iter()
            .filter(|(_, nearness)| **nearness >= config.near_query)
            .map(|(chunk, _)| *chunk),
    );
    let mut paths: BTreeMap<DocId, String> = BTreeMap::new();
    for id in chunk_ids {
        let Some(chunk) = txn.chunk(id)? else {
            continue;
        };
        if let std::collections::btree_map::Entry::Vacant(slot) = paths.entry(chunk.doc) {
            let Some(document) = txn.document(chunk.doc)? else {
                continue;
            };
            slot.insert(document.path);
        }
        let path = paths.get(&chunk.doc).cloned().unwrap_or_default();
        let mut marks = vec![Mark::Chunk];
        if changed.contains(&chunk.doc) {
            marks.push(Mark::Changed);
        }
        results.push(Candidate {
            also: Vec::new(),
            ring: 1,
            rel: 0.0,
            near_vector: chunk_near.get(&id).copied().unwrap_or(0.0),
            held: held_by.get(&Holder::Chunk(id)).cloned().unwrap_or_default(),
            vector: chunk.vector.clone(),
            marks,
            found: Found::Chunk {
                chunk: Box::new(chunk),
                path,
            },
        });
    }
    results.sort_by(|a, b| order_of_results(a, b, distinct));

    // Then, as ring 2, whatever is called through the first RING1_FRONT of
    // those.
    if !exact_only {
        let front: Vec<NodeId> = results
            .iter()
            .take(usize::try_from(config.ring1_front).unwrap_or(usize::MAX))
            .filter_map(|candidate| match &candidate.found {
                Found::Element { node, .. } => Some(node.node),
                Found::Chunk { .. } => None,
            })
            .collect();
        let view = PointView {
            now,
            context: &context,
            vector: None,
            identifying: &[],
            calibration: calibration.as_ref(),
        };
        for call in ring2_calls(txn, env, &view, &front, &by_words)? {
            let mut marks = Vec::new();
            match call.node.state {
                ElementState::Active if !in_work(call.prune_weight, config, wide.h) => {
                    marks.push(Mark::OutOfWork);
                }
                ElementState::Standing => marks.push(Mark::Standing),
                ElementState::Leased => marks.push(Mark::Leased),
                ElementState::Resolved => marks.push(Mark::Resolved),
                ElementState::Pruned => marks.push(Mark::Trace),
                ElementState::Active | ElementState::Superseded => {}
            }
            if at_rest.contains(&call.node.node) {
                marks.push(Mark::AtRest);
            }
            if source_changed(&call.version) {
                marks.push(Mark::SourceChanged);
            }
            results.push(Candidate {
                also: Vec::new(),
                ring: 2,
                rel: call.ring2_rel,
                near_vector: element_near.get(&call.node.node).copied().unwrap_or(0.0),
                held: BTreeSet::new(),
                vector: txn.element_vector(call.node.node)?,
                marks,
                found: Found::Element {
                    prune_weight: call.prune_weight,
                    node: Box::new(call.node),
                    version: Box::new(call.version),
                },
            });
        }
        results.sort_by(|a, b| order_of_results(a, b, distinct));
    }
    Ok(Computed {
        results,
        wide,
        calibration,
        turn: turn.map(|turn| turn.number),
    })
}

/// The lines of one page (section 10, steps 4 and 5): `QUERY_PAGE` result
/// lines, with the chunks of one document that fall on the page put
/// together, in document order, at the place of the best placed of them.
fn page_of(results: &[Candidate], env: &Env<'_>, page: u64) -> Vec<Candidate> {
    let size = usize::try_from(env.config.query_page).unwrap_or(usize::MAX);
    let start = usize::try_from(page.saturating_sub(1))
        .unwrap_or(usize::MAX)
        .saturating_mul(size);
    let on_page: Vec<&Candidate> = results.iter().skip(start).take(size).collect();
    let mut printed: Vec<Candidate> = Vec::with_capacity(on_page.len());
    let mut done: BTreeSet<String> = BTreeSet::new();
    for candidate in &on_page {
        match &candidate.found {
            Found::Element { .. } => printed.push((*candidate).clone()),
            Found::Chunk { path, .. } => {
                if !done.insert(path.clone()) {
                    continue;
                }
                let mut together: Vec<&Candidate> = on_page
                    .iter()
                    .copied()
                    .filter(
                        |other| matches!(&other.found, Found::Chunk { path: theirs, .. } if theirs == path),
                    )
                    .collect();
                together.sort_by_key(|other| match &other.found {
                    Found::Chunk { chunk, .. } => chunk.number,
                    Found::Element { .. } => 0,
                });
                printed.extend(together.into_iter().cloned());
            }
        }
    }
    printed
}

/// The elements written about a chunk, to list beneath it: those whose
/// `sources[]` name the chunk's identity, and, beneath the first chunk
/// printed of a document, those whose source stayed as the path alone,
/// marked `source changed` (section 18, rule 6).
fn beneath(
    txn: &dyn Txn,
    chunk: &ChunkRow,
    path: &str,
    first_of_document: bool,
) -> MemResult<Vec<(ElementId, Vec<Mark>)>> {
    let mut listed = Vec::new();
    for (_, version) in elements_about_document(txn, path)? {
        let names_chunk = version.sources.iter().any(|source| match source {
            Source::Chunk { identity, .. } => {
                identity.heading_path == chunk.heading_path
                    && identity.number == chunk.number_under_heading
            }
            Source::Document { .. } | Source::Element { .. } | Source::Turn { .. } => false,
        });
        let lost = source_changed(&version);
        if names_chunk || (lost && first_of_document) {
            let marks = if lost {
                vec![Mark::SourceChanged]
            } else {
                Vec::new()
            };
            listed.push((version.id, marks));
        }
    }
    Ok(listed)
}

fn marks_text(marks: &[Mark]) -> String {
    marks
        .iter()
        .map(|mark| mark.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The marks of a result with what its view adds to them.
fn all_marks(marks: &[Mark], also: &[String]) -> String {
    marks
        .iter()
        .map(|mark| mark.as_str())
        .chain(also.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One result line.
fn result_line(env: &Env<'_>, result: &QueryResult) -> String {
    let mut head = format!("[ring {}", result.ring);
    if !result.marks.is_empty() || !result.also.is_empty() {
        head.push_str("; ");
        head.push_str(&all_marks(&result.marks, &result.also));
    }
    head.push(']');
    let body = match &result.found {
        Found::Element { node, version, .. } => element_line(
            env.config,
            &LineOf {
                id: version.id,
                kind: version.kind,
                gist: &version.gist,
                do_: version.do_.as_deref(),
                why: version.why.as_deref(),
                gist_alone: node.form == ElementForm::Stub || rows::is_trace(node),
            },
            LineForm::GistThenWhy,
        ),
        Found::Chunk { chunk, path } => chunk_line(chunk, path),
    };
    if result.covered.is_empty() {
        format!("{head} {body}")
    } else {
        format!(
            "{head} {body} (covers: {})",
            one_line(&result.covered.join(" "))
        )
    }
}

/// A chunk's line: its id, its document path, heading path and line range.
fn chunk_line(chunk: &ChunkRow, path: &str) -> String {
    let headings = if chunk.heading_path.is_empty() {
        String::new()
    } else {
        format!(" > {}", chunk.heading_path.join(" > "))
    };
    one_line(&format!(
        "{} {path}{headings} lines {}-{}",
        IdRef::Chunk(chunk.id),
        chunk.line_start,
        chunk.line_end
    ))
}

fn to_result(candidate: &Candidate, distinct: usize) -> QueryResult {
    QueryResult {
        id: candidate.id(),
        ring: candidate.ring,
        rel: candidate.rel,
        near_q: candidate.near_q(distinct),
        marks: candidate.marks.clone(),
        also: candidate.also.clone(),
        found: candidate.found.clone(),
        covered: Vec::new(),
        beneath: Vec::new(),
    }
}

/// The length of a vector, accumulated in order as doubles.
fn length(vector: &[f64]) -> f64 {
    let mut square = 0.0_f64;
    for value in vector {
        square += value * value;
    }
    square.sqrt()
}

/// Covering a question (section 10): picks that span the parts of the
/// question, by meaning vectors and words only, never a learned weight.
///
/// 1. `q` is the meaning vector of the words. `W` is the set of the
///    query's distinct words.
/// 2. The value of a result is the larger of its nearness to `q` and the
///    fraction of `W` it holds. Nearness is taken as 0 once `q` is shorter
///    than `COVER_MIN`, and for a result with no vector of the present
///    component. The fraction of an empty `W` is 0. The result with the
///    largest value is picked; where two are equal, the order of results
///    decides.
/// 3. What the pick covers is taken out: `q = q - (q · m) m`, and every
///    word the pick holds leaves `W`. A pick with no vector leaves `q`
///    unchanged. `q` is not rescaled.
/// 4. It stops when `COVER_PICKS` picks are made; or no result is left; or
///    no remaining result has a nearness of at least `NEAR_QUERY` by step 2
///    or holds a word of `W`.
fn cover(env: &Env<'_>, computed: &Computed, query: &PreparedQuery) -> Vec<QueryResult> {
    let config = env.config;
    let distinct = query.distinct.len();
    let mut w: BTreeSet<String> = query.distinct.iter().cloned().collect();
    let mut q: Option<(Vec<f64>, &MeaningVector)> = match (&computed.calibration, &query.vector) {
        (Some(_), Some(vector)) => Some((
            vector.values.iter().map(|v| f64::from(*v)).collect(),
            vector,
        )),
        _ => None,
    };
    let mut picked: BTreeSet<usize> = BTreeSet::new();
    let mut picks = Vec::new();
    while u64::try_from(picks.len()).unwrap_or(u64::MAX) < config.cover_picks {
        let q_now: Option<MeaningVector> = match &q {
            Some((values, from)) if length(values) >= config.cover_min => Some(MeaningVector {
                by: from.by.clone(),
                // Stored vectors are single precision; the narrowing is
                // intended.
                values: values.iter().map(|v| *v as f32).collect(),
            }),
            _ => None,
        };
        let mut best: Option<(usize, f64)> = None;
        for (at, candidate) in computed.results.iter().enumerate() {
            if picked.contains(&at) {
                continue;
            }
            let nearness = match (&computed.calibration, &q_now, &candidate.vector) {
                (Some(calibration), Some(q_now), Some(theirs)) => {
                    env.meaning.near(calibration, q_now, theirs)
                }
                _ => 0.0,
            };
            let holds = candidate.held.intersection(&w).count();
            if nearness < config.near_query && holds == 0 {
                continue;
            }
            let value = nearness.max(fraction(holds, w.len()));
            // Results are in order, so the first of two equal values stays.
            if best.is_none_or(|(_, most)| value > most) {
                best = Some((at, value));
            }
        }
        let Some((at, _)) = best else { break };
        picked.insert(at);
        let pick = &computed.results[at];
        let covered: Vec<String> = query
            .distinct
            .iter()
            .filter(|word| w.contains(*word) && pick.held.contains(*word))
            .cloned()
            .collect();
        for word in &covered {
            w.remove(word);
        }
        if let (Some((values, from)), Some(m)) = (&mut q, &pick.vector)
            && m.by == from.by
            && m.values.len() == values.len()
        {
            let m_length = length(&m.values.iter().map(|v| f64::from(*v)).collect::<Vec<_>>());
            if m_length > 0.0 {
                let unit: Vec<f64> = m.values.iter().map(|v| f64::from(*v) / m_length).collect();
                let mut dot = 0.0_f64;
                for (a, b) in values.iter().zip(&unit) {
                    dot += a * b;
                }
                for (a, b) in values.iter_mut().zip(&unit) {
                    *a -= dot * b;
                }
            }
        }
        let mut result = to_result(pick, distinct);
        result.covered = covered;
        picks.push(result);
    }
    picks
}

/// The documents whose chunks a query would list on the page asked for.
/// Before a chunk is listed, the caller compares the stored hash of each
/// with its file; where they differ the document is indexed again first
/// (section 18), or, past the deadline, its id is handed to [`search`] so
/// that the result is marked `changed` (section 10, step 5).
pub fn listed_documents(
    txn: &dyn Txn,
    env: &Env<'_>,
    origin: &Origin<'_>,
    query: &PreparedQuery,
) -> MemResult<Vec<DocumentRow>> {
    let computed = compute(txn, env, origin, query, &BTreeSet::new())?;
    let mut ids: BTreeSet<DocId> = BTreeSet::new();
    let mut considered: Vec<Candidate> = page_of(&computed.results, env, query.page);
    if query.mode == SearchMode::Cover {
        // A pick can be any result.
        considered.extend(computed.results.iter().cloned());
    }
    for candidate in &considered {
        if let Found::Chunk { chunk, .. } = &candidate.found {
            ids.insert(chunk.doc);
        }
    }
    let mut documents = Vec::new();
    for id in ids {
        if let Some(document) = txn.document(id)? {
            documents.push(document);
        }
    }
    Ok(documents)
}

/// `mem search` in its three modes (section 10).
///
/// - Plain: who the words call, all rings open, in the order of step 3, a
///   page of `QUERY_PAGE` result lines.
/// - `--cover`: the picks first, each with the words it covered, then the
///   plain page.
/// - `--exact`: words only. Nothing is matched by meaning, by trigger or
///   through a situation, and there is no ring 2.
///
/// `changed` holds the documents whose file differs from the stored hash
/// and could not be indexed again in time. The query writes an exposure
/// record (the words, the mode, the ids returned) and nothing else.
pub fn search(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    origin: &Origin<'_>,
    query: &PreparedQuery,
    changed: &BTreeSet<DocId>,
) -> MemResult<SearchOutcome> {
    let computed = compute(txn, env, origin, query, changed)?;
    let distinct = query.distinct.len();
    let picks = if query.mode == SearchMode::Cover {
        cover(env, &computed, query)
    } else {
        Vec::new()
    };
    let mut page: Vec<QueryResult> = Vec::new();
    let mut documents_begun: BTreeSet<String> = BTreeSet::new();
    for candidate in page_of(&computed.results, env, query.page) {
        let mut result = to_result(&candidate, distinct);
        if let Found::Chunk { chunk, path } = &candidate.found {
            let first = documents_begun.insert(path.clone());
            result.beneath = beneath(txn, chunk, path, first)?;
        }
        page.push(result);
    }

    let mut lines: Vec<String> = Vec::new();
    for pick in &picks {
        lines.push(format!("pick {}", result_line(env, pick)));
    }
    for result in &page {
        lines.push(result_line(env, result));
        for (element, marks) in &result.beneath {
            if let Some(version) = txn.element_version(*element)? {
                let mark = if marks.is_empty() {
                    String::new()
                } else {
                    format!("[{}] ", marks_text(marks))
                };
                lines.push(format!(
                    "  {mark}{} {}: {}",
                    IdRef::Element(version.id),
                    version.kind.as_str(),
                    one_line(&version.gist)
                ));
            }
        }
    }
    let total = computed.results.len();
    lines.push(format!(
        "page {} of {} results",
        query.page,
        u64::try_from(total).unwrap_or(u64::MAX)
    ));

    let mut returned: Vec<IdRef> = picks.iter().map(|pick| pick.id).collect();
    returned.extend(page.iter().map(|result| result.id));
    write_exposure(
        txn,
        ids,
        computed.wide.now(),
        origin,
        computed.turn,
        ExposureDetail::Search {
            words: query.words.clone(),
            mode: query.mode,
            page: query.page,
            returned,
        },
    )?;
    Ok(SearchOutcome {
        picks,
        page,
        total,
        frame: frame(FrameKind::Search, &lines),
    })
}

/// What `mem list` gives.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListOutcome {
    /// The ids on the page, in the order written.
    pub listed: Vec<IdRef>,
    /// The frame of kind `list` to print.
    pub frame: String,
}

/// `mem list`: the whole store in the order written, in pages of
/// `QUERY_PAGE` lines (section 10, "The flat view"): the elements and
/// traces in the order their nodes were made, then the reference chunks in
/// the order they were stored. Each is marked with its state. It is
/// exposure and changes nothing but the exposure record it writes. A page
/// below 1 is refused with `bad_argument`.
pub fn list(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    origin: &Origin<'_>,
    page: u64,
) -> MemResult<ListOutcome> {
    if page == 0 {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            "pages are numbered from 1",
        ));
    }
    let config = env.config;
    let wide = rows::store_wide(txn, config)?;
    let size = usize::try_from(config.query_page).unwrap_or(usize::MAX);
    let mut skip = usize::try_from(page - 1)
        .unwrap_or(usize::MAX)
        .saturating_mul(size);
    let mut listed: Vec<IdRef> = Vec::new();
    let mut lines: Vec<String> = Vec::new();

    let mut after = None;
    'elements: loop {
        let nodes = txn.element_nodes(after, PAGE)?;
        let Some(last) = nodes.last() else { break };
        after = Some(last.node);
        for node in &nodes {
            // An element folded into another is that other now (section
            // 32.5): the list holds it once.
            if node.merged_into.is_some() {
                continue;
            }
            if skip > 0 {
                skip -= 1;
                continue;
            }
            if listed.len() == size {
                break 'elements;
            }
            let version = rows::current_version(txn, node)?;
            let line = element_line(
                config,
                &LineOf {
                    id: version.id,
                    kind: version.kind,
                    gist: &version.gist,
                    do_: version.do_.as_deref(),
                    why: version.why.as_deref(),
                    gist_alone: node.form == ElementForm::Stub || rows::is_trace(node),
                },
                LineForm::GistThenWhy,
            );
            let mut marks = vec![node.state.as_str().to_owned()];
            marks.extend(scopes::marks_of(txn, node)?);
            lines.push(format!("[{}] {line}", marks.join("; ")));
            listed.push(IdRef::Element(version.id));
        }
    }
    let mut paths: BTreeMap<DocId, String> = BTreeMap::new();
    let mut after = None;
    'chunks: loop {
        if listed.len() == size {
            break;
        }
        let chunks = txn.chunks(after, PAGE)?;
        let Some(last) = chunks.last() else { break };
        after = Some(last.id);
        for chunk in &chunks {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            if listed.len() == size {
                break 'chunks;
            }
            if let std::collections::btree_map::Entry::Vacant(slot) = paths.entry(chunk.doc) {
                let path = txn
                    .document(chunk.doc)?
                    .map(|document| document.path)
                    .unwrap_or_default();
                slot.insert(path);
            }
            let path = paths.get(&chunk.doc).map_or("", String::as_str);
            lines.push(format!("[chunk] {}", chunk_line(chunk, path)));
            listed.push(IdRef::Chunk(chunk.id));
        }
    }
    lines.push(format!("page {page}"));
    let turn = open_turn_of(txn, origin)?.map(|turn| turn.number);
    write_exposure(
        txn,
        ids,
        wide.now(),
        origin,
        turn,
        ExposureDetail::List {
            page,
            returned: listed.clone(),
        },
    )?;
    Ok(ListOutcome {
        listed,
        frame: frame(FrameKind::List, &lines),
    })
}

/// What a look gives.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookOutcome {
    /// The element the look names, for the split of attention (section
    /// 11); empty for a chunk.
    pub names: Option<NodeId>,
    /// The `fetched` occasion the look opened, if it opened one.
    pub occasion: Option<OccasionId>,
    /// The elements it has the strongest weights to, strongest first.
    pub to: Vec<(NodeId, f64)>,
    /// The elements that have the strongest weights to it, strongest
    /// first.
    pub from: Vec<(NodeId, f64)>,
    /// The frame of kind `look` to print.
    pub frame: String,
}

/// The elements at the other end of the strongest weights above 0, at most
/// `QUERY_PAGE` of them, strongest first and then the lower node.
fn strongest(mut weights: Vec<(NodeId, f64)>, most: usize) -> Vec<(NodeId, f64)> {
    weights.retain(|(_, weight)| *weight > 0.0);
    weights.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    weights.truncate(most);
    weights
}

/// The gist of an element by its node, for a line of a look.
fn gist_line(txn: &dyn Txn, node: NodeId, weight: f64) -> MemResult<Option<String>> {
    let Some(row) = txn.element_node(node)? else {
        return Ok(None);
    };
    let version = rows::current_version(txn, &row)?;
    Ok(Some(format!(
        "  {} {}: {} (weight {weight})",
        IdRef::Element(version.id),
        version.kind.as_str(),
        one_line(&version.gist)
    )))
}

/// `mem look <id>` on an element (section 10, "A look"): the element in
/// full, with its body, its sources, and the elements it has the strongest
/// weights to and from. A look is a memory command that names the element:
/// if the element is live and has no occasion in the turn, the look opens a
/// `fetched` occasion. It writes an exposure record. An id of a superseded
/// version is taken as its node's current version; an id no element has is
/// refused with `unknown_id`.
pub fn look_element(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    origin: &Origin<'_>,
    id: ElementId,
) -> MemResult<LookOutcome> {
    let config = env.config;
    let wide = rows::store_wide(txn, config)?;
    let (node, version) = resolve_element(txn, id)?;
    let most = usize::try_from(config.query_page).unwrap_or(usize::MAX);

    let mut to = Vec::new();
    for entry in txn.row(node.node)? {
        if entry.target != node.node && txn.element_node(entry.target)?.is_some() {
            to.push((entry.target, entry.weight));
        }
    }
    let from: Vec<(NodeId, f64)> = txn
        .weights_to(node.node)?
        .into_iter()
        .filter(|entry| entry.owner != node.node)
        .map(|entry| (entry.owner, entry.weight))
        .collect();
    let to = strongest(to, most);
    let from = strongest(from, most);

    let mut marks = vec![node.state.as_str().to_owned()];
    marks.extend(scopes::marks_of(txn, &node)?);
    let mut lines = vec![format!(
        "{} {} [{}]",
        IdRef::Element(version.id),
        version.kind.as_str(),
        marks.join("; ")
    )];
    lines.push(format!("gist: {}", one_line(&version.gist)));
    for (name, field) in [
        ("when", &version.when),
        ("do", &version.do_),
        ("why", &version.why),
    ] {
        if let Some(text) = field {
            lines.push(format!("{name}: {}", one_line(text)));
        }
    }
    if let Some(body) = &version.body {
        lines.push("body:".to_owned());
        lines.extend(body.lines().map(escape));
    }
    if !version.sources.is_empty() {
        lines.push("sources:".to_owned());
    }
    for source in &version.sources {
        lines.push(match source {
            Source::Element { node: of } => match txn.element_node(*of)? {
                Some(row) => format!("  {}", IdRef::Element(row.current)),
                None => "  an element no longer stored".to_owned(),
            },
            Source::Chunk { identity, .. } => one_line(&format!(
                "  {} > {} #{}",
                identity.path,
                identity.heading_path.join(" > "),
                identity.number
            )),
            Source::Document { path } => one_line(&format!("  {path} [source changed]")),
            Source::Turn { turn } => format!("  {}", IdRef::Turn(*turn)),
        });
    }
    if !to.is_empty() {
        lines.push("strongest weights to:".to_owned());
        for (other, weight) in &to {
            lines.extend(gist_line(txn, *other, *weight)?);
        }
    }
    if !from.is_empty() {
        lines.push("strongest weights from:".to_owned());
        for (other, weight) in &from {
            lines.extend(gist_line(txn, *other, *weight)?);
        }
    }

    // An element outside the view, shown because the look asked for all,
    // is read and nothing more (section 31.3).
    let outside = scopes::outside(txn, &node);
    let turn = open_turn_of(txn, origin)?;
    let occasion = match &turn {
        Some(turn) if !outside => open_fetched(txn, ids, &wide, &node, turn, origin.step, true)?,
        _ => None,
    };
    write_exposure(
        txn,
        ids,
        wide.now(),
        origin,
        turn.as_ref().map(|turn| turn.number),
        ExposureDetail::Look {
            target: IdRef::Element(version.id),
        },
    )?;
    Ok(LookOutcome {
        names: (!outside).then_some(node.node),
        occasion,
        to,
        from,
        frame: frame(FrameKind::Look, &lines),
    })
}

/// `mem look <chunk id>` (section 10): the chunk with its document path
/// and line range, naming the chunk before and the chunk after it in the
/// document. It opens no occasion; it writes an exposure record. An id no
/// chunk has is refused with `unknown_id`.
pub fn look_chunk(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    origin: &Origin<'_>,
    id: ChunkId,
) -> MemResult<LookOutcome> {
    let wide = rows::store_wide(txn, env.config)?;
    let unknown = || {
        MemError::refused(
            ErrorCode::UnknownId,
            format!("no chunk has the id c{}", id.get()),
        )
    };
    let chunk = txn.chunk(id)?.ok_or_else(unknown)?;
    let document = txn.document(chunk.doc)?.ok_or_else(unknown)?;
    let mut others = txn.chunks_of_document(chunk.doc)?;
    others.sort_by_key(|other| other.number);
    let before = others.iter().rfind(|other| other.number < chunk.number);
    let after = others.iter().find(|other| other.number > chunk.number);

    let mut lines = vec![chunk_line(&chunk, &document.path)];
    lines.extend(chunk.text.lines().map(escape));
    if let Some(before) = before {
        lines.push(format!("before: {}", IdRef::Chunk(before.id)));
    }
    if let Some(after) = after {
        lines.push(format!("after: {}", IdRef::Chunk(after.id)));
    }
    let turn = open_turn_of(txn, origin)?.map(|turn| turn.number);
    write_exposure(
        txn,
        ids,
        wide.now(),
        origin,
        turn,
        ExposureDetail::Look {
            target: IdRef::Chunk(id),
        },
    )?;
    Ok(LookOutcome {
        frame: frame(FrameKind::Look, &lines),
        ..LookOutcome::default()
    })
}

#[cfg(test)]
#[path = "query_tests.rs"]
mod tests;
