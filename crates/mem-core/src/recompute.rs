// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Replacing the meaning component, as the store sees it (SPEC.md
//! section 6.6).
//!
//! What changes: nothing learned. Every relationship vector and every
//! moving average stays as it is, bit for bit, and so does every store-wide
//! value except the component id and the calibration. This module writes
//! no weight and no average.
//!
//! What is recomputed, in this order: the calibration and the component
//! id, written first; the vector of every situation; the meaning vector of
//! every element and trace; the meaning vector of every reference chunk;
//! the pairs that mean alike. Texts are read in one transaction, vectors
//! are asked for outside any transaction (section 22.1, rule 5), and the
//! results are written in transactions of at most `STORE_BATCH` rows (rule
//! 6). Until a vector has been recomputed it belongs to the old component
//! and has nearness 0 to everything new; if the work stops part-way,
//! running it again recomputes only the vectors that still carry another
//! id.

use crate::Env;
use crate::rows::{self, PAGE};
use crate::transaction::{IdPool, run};
use crate::vector_text::{chunk_vector_text, element_vector_text};
use mem_types::{
    Calibration, ChunkId, ComponentId, EmbedUse, ErrorCode, MeaningVector, MemError, MemResult,
    NodeId, PairRow, Store, Txn,
};
use std::collections::BTreeMap;

/// What a recompute did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecomputeOutcome {
    /// Situations whose vector was recomputed.
    pub situations: u64,
    /// Elements and traces whose vector was recomputed.
    pub elements: u64,
    /// Reference chunks whose vector was recomputed.
    pub chunks: u64,
    /// Pairs in the new pair set.
    pub pairs: u64,
    /// Whether all five steps were done. Not set when the component failed
    /// part-way: the vectors not yet recomputed keep the old id, and
    /// running it again recomputes only those.
    pub complete: bool,
}

/// Whether a recompute is owed (section 6.6): some stored situation has a
/// vector whose `vector_by` differs from the store's `meaning_by`. While it is, no
/// situation is found or created. The health check reports it.
pub fn recompute_owed(txn: &dyn Txn, env: &Env<'_>) -> MemResult<bool> {
    let wide = rows::store_wide(txn, env.config)?;
    let mut after = None;
    loop {
        let page = txn.situations(after, PAGE)?;
        let Some(last) = page.last() else { break };
        after = Some(last.id);
        if page.iter().any(|situation| {
            situation
                .vector
                .as_ref()
                .is_some_and(|vector| Some(&vector.by) != wide.meaning_by.as_ref())
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Asks the component for the vectors of some texts, at most `EMBED_BATCH`
/// to a call. Gives nothing when the component fails.
fn embed_all(env: &Env<'_>, texts: &[String]) -> Option<Vec<Option<MeaningVector>>> {
    let batch = usize::try_from(env.config.embed_batch)
        .unwrap_or(usize::MAX)
        .max(1);
    let mut vectors = Vec::with_capacity(texts.len());
    for group in texts.chunks(batch) {
        let borrowed: Vec<&str> = group.iter().map(String::as_str).collect();
        match env.meaning.embed(&borrowed, EmbedUse::Bulk) {
            Ok(found) if found.len() == group.len() => vectors.extend(found),
            _ => return None,
        }
    }
    Some(vectors)
}

/// The size of one batch of work.
fn batch_of(env: &Env<'_>) -> usize {
    usize::try_from(env.config.store_batch)
        .unwrap_or(usize::MAX)
        .max(1)
}

/// Step 2: the vector of every situation that does not carry the new id,
/// from its stored `input_text` and `action_text`, made as a context
/// vector is (section 7.2). Gives the count, or nothing if the component
/// failed.
fn situations(store: &dyn Store, env: &Env<'_>, by: &ComponentId) -> MemResult<Option<u64>> {
    let mut done = 0u64;
    let mut after: Option<NodeId> = None;
    loop {
        let mut ids = IdPool::new(store);
        let page = run(store, env.config, &mut ids, |txn, _| {
            Ok(txn.situations(after, batch_of(env))?)
        })?;
        let Some(last) = page.last() else { break };
        after = Some(last.id);
        let waiting: Vec<_> = page
            .into_iter()
            .filter(|situation| situation.vector.as_ref().map(|v| &v.by) != Some(by))
            .collect();
        let mut made: Vec<(NodeId, Option<MeaningVector>)> = Vec::with_capacity(waiting.len());
        for situation in &waiting {
            let texts: Vec<String> = [&situation.input_text, &situation.action_text]
                .into_iter()
                .filter(|part| !part.trim().is_empty())
                .cloned()
                .collect();
            let Some(parts) = embed_all(env, &texts) else {
                return Ok(None);
            };
            let parts: Vec<&MeaningVector> = parts.iter().flatten().collect();
            made.push((situation.id, env.meaning.combine(&parts)));
        }
        let mut ids = IdPool::new(store);
        run(store, env.config, &mut ids, |txn, _| {
            for (id, vector) in &made {
                // A situation is never moved, merged or deleted; only its
                // vector changes, and only here.
                // Where the new component knows nothing of its text it has
                // no vector, and is near to nothing.
                if let Some(mut row) = txn.situation(*id)? {
                    row.vector = vector.clone();
                    txn.put_situation(&row)?;
                }
            }
            Ok(())
        })?;
        done += u64::try_from(made.iter().filter(|(_, vector)| vector.is_some()).count())
            .unwrap_or(u64::MAX);
    }
    Ok(Some(done))
}

/// Step 3: the meaning vector of every element and trace that does not
/// carry the new id, from its present text. A stub or a trace is
/// recomputed from the text it still has (section 6.2).
fn elements(store: &dyn Store, env: &Env<'_>, by: &ComponentId) -> MemResult<Option<u64>> {
    let mut done = 0u64;
    let mut after: Option<NodeId> = None;
    loop {
        let mut ids = IdPool::new(store);
        let (last, waiting) = run(store, env.config, &mut ids, |txn, _| {
            let page = txn.element_nodes(after, batch_of(env))?;
            let last = page.last().map(|node| node.node);
            let mut waiting: Vec<(NodeId, String)> = Vec::new();
            for node in &page {
                let stored = txn.element_vector(node.node)?;
                if stored.as_ref().map(|v| &v.by) != Some(by) {
                    let version = rows::current_version(txn, node)?;
                    waiting.push((node.node, element_vector_text(&version)));
                }
            }
            Ok((last, waiting))
        })?;
        let Some(last) = last else { break };
        after = Some(last);
        let texts: Vec<String> = waiting.iter().map(|(_, text)| text.clone()).collect();
        let Some(vectors) = embed_all(env, &texts) else {
            return Ok(None);
        };
        let mut ids = IdPool::new(store);
        run(store, env.config, &mut ids, |txn, _| {
            for ((node, _), vector) in waiting.iter().zip(&vectors) {
                match vector {
                    Some(vector) => txn.put_element_vector(*node, vector)?,
                    // The new component knows nothing of this text: the
                    // old vector would be near to nothing anyway.
                    None => txn.delete_element_vector(*node)?,
                }
            }
            Ok(())
        })?;
        done += u64::try_from(vectors.iter().flatten().count()).unwrap_or(u64::MAX);
    }
    Ok(Some(done))
}

/// Step 4: the meaning vector of every reference chunk that does not carry
/// the new id, from its stored heading path and text.
fn chunks(store: &dyn Store, env: &Env<'_>, by: &ComponentId) -> MemResult<Option<u64>> {
    let mut done = 0u64;
    let mut after: Option<ChunkId> = None;
    loop {
        let mut ids = IdPool::new(store);
        let page = run(store, env.config, &mut ids, |txn, _| {
            Ok(txn.chunks(after, batch_of(env))?)
        })?;
        let Some(last) = page.last() else { break };
        after = Some(last.id);
        let waiting: Vec<_> = page
            .into_iter()
            .filter(|chunk| chunk.vector.as_ref().map(|v| &v.by) != Some(by))
            .collect();
        let texts: Vec<String> = waiting
            .iter()
            .map(|chunk| chunk_vector_text(&chunk.heading_path, &chunk.text))
            .collect();
        let Some(vectors) = embed_all(env, &texts) else {
            return Ok(None);
        };
        let mut ids = IdPool::new(store);
        run(store, env.config, &mut ids, |txn, _| {
            for (chunk, vector) in waiting.iter().zip(&vectors) {
                // Only the vector is replaced; the text may have been
                // indexed again meanwhile, and then its vector is new.
                if let Some(mut row) = txn.chunk(chunk.id)?
                    && row.text_hash == chunk.text_hash
                {
                    row.vector = vector.clone();
                    txn.put_chunk(&row)?;
                }
            }
            Ok(())
        })?;
        done += u64::try_from(vectors.iter().flatten().count()).unwrap_or(u64::MAX);
    }
    Ok(Some(done))
}

/// Step 5: the pairs that mean alike (section 17). The pair set is
/// replaced; a pair that is still in it keeps its `last_drawn`.
fn pairs(store: &dyn Store, env: &Env<'_>, calibration: &Calibration) -> MemResult<u64> {
    // The new set is worked out from what is stored, element by element in
    // order of node id.
    let mut fresh: BTreeMap<(NodeId, NodeId), f64> = BTreeMap::new();
    let mut after: Option<NodeId> = None;
    loop {
        let mut ids = IdPool::new(store);
        let (last, found) = run(store, env.config, &mut ids, |txn, _| {
            let page = txn.element_nodes(after, batch_of(env))?;
            let last = page.last().map(|node| node.node);
            let mut found: Vec<((NodeId, NodeId), f64)> = Vec::new();
            for node in page.iter().filter(|node| node.state.is_live()) {
                let Some(vector) = txn.element_vector(node.node)? else {
                    continue;
                };
                for (other, nearness) in
                    rows::nearest_alike(txn, env, calibration, node.node, &vector)?
                {
                    found.push(((node.node.min(other), node.node.max(other)), nearness));
                }
            }
            Ok((last, found))
        })?;
        let Some(last) = last else { break };
        after = Some(last);
        fresh.extend(found);
    }
    let mut ids = IdPool::new(store);
    let stale: Vec<PairRow> = run(store, env.config, &mut ids, |txn, _| {
        Ok(txn
            .pairs()?
            .into_iter()
            .filter(|pair| !fresh.contains_key(&(pair.a, pair.b)))
            .collect())
    })?;
    for group in stale.chunks(batch_of(env)) {
        let mut ids = IdPool::new(store);
        run(store, env.config, &mut ids, |txn, _| {
            for pair in group {
                txn.delete_pair(pair.a, pair.b)?;
            }
            Ok(())
        })?;
    }
    let wanted: Vec<((NodeId, NodeId), f64)> = fresh.into_iter().collect();
    for group in wanted.chunks(batch_of(env)) {
        let mut ids = IdPool::new(store);
        run(store, env.config, &mut ids, |txn, _| {
            for ((a, b), nearness) in group {
                let last_drawn = txn.pair(*a, *b)?.and_then(|old| old.last_drawn);
                txn.put_pair(&PairRow {
                    a: *a,
                    b: *b,
                    nearness: *nearness,
                    last_drawn,
                })?;
            }
            Ok(())
        })?;
    }
    Ok(u64::try_from(wanted.len()).unwrap_or(u64::MAX))
}

/// `mem recompute` (section 6.6), given the calibration of the component
/// now in use, already computed (section 6.3). In order:
///
/// 1. The calibration (`c0`, `c1`) and the component id, written first.
/// 2. The vector of every situation, from its stored `input_text` and
///    `action_text`.
/// 3. The meaning vector of every element and trace, from its present
///    text.
/// 4. The meaning vector of every reference chunk, from its stored text.
/// 5. The pairs that mean alike. The pair set is replaced; a pair that is
///    still in it keeps its `last_drawn`.
///
/// A calibration for a component other than the one in use, or with no
/// component in use, is refused with `bad_argument`. Nothing learned is
/// changed.
pub fn recompute(
    store: &dyn Store,
    env: &Env<'_>,
    calibration: &Calibration,
) -> MemResult<RecomputeOutcome> {
    let Some(component) = env.meaning.id() else {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            "there is no meaning component to recompute for",
        ));
    };
    if calibration.component != component {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            "the calibration is for another component than the one in use",
        ));
    }
    let mut ids = IdPool::new(store);
    run(store, env.config, &mut ids, |txn, _| {
        txn.put_calibration(calibration)?;
        let mut wide = rows::store_wide(txn, env.config)?;
        wide.meaning_by = Some(component.clone());
        txn.put_store_wide(&wide)?;
        Ok(())
    })?;
    let mut outcome = RecomputeOutcome::default();
    let Some(done) = situations(store, env, &component)? else {
        return Ok(outcome);
    };
    outcome.situations = done;
    let Some(done) = elements(store, env, &component)? else {
        return Ok(outcome);
    };
    outcome.elements = done;
    let Some(done) = chunks(store, env, &component)? else {
        return Ok(outcome);
    };
    outcome.chunks = done;
    outcome.pairs = pairs(store, env, calibration)?;
    outcome.complete = true;
    Ok(outcome)
}

#[cfg(test)]
#[path = "recompute_tests.rs"]
mod tests;
