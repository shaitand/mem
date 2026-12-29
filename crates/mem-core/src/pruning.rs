// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The pruning threshold (SPEC.md section 16).
//!
//! "Prunable" is a node. Every element has a weight toward it. `H` is the
//! horizon: where on that weight an element is pruned. Here are neighbours
//! and `uq`; the lines for `gist`, `stub` and `pruned`; stage D of the idle
//! pass, which alone applies them; traces and their deletion; and regret,
//! which moves the horizon.
//!
//! Nothing here raises `prune_weight`. An element is never moved toward
//! pruning for being rare, old or unused: only for being passed over when
//! called (section 13), and by the fade tool (section 15).

use crate::Env;
use crate::rows::{self, PAGE};
use crate::versions::index_element;
use mem_types::{
    Calibration, Config, ElementForm, ElementNode, ElementState, Holder, MemResult, NodeId,
    PRUNING_NODE, RoundNo, StoreResult, StoreWide, Txn,
};
use std::collections::BTreeSet;

use crate::scopes::Scopes;
use crate::shared;
use mem_types::ScopeId;

/// How many neighbours an element has: the other live elements whose
/// meaning vector is at least `NEAR_ALIKE` near to its own (section 16).
/// With no vector or no calibration an element has none: every element is
/// then a sole carrier.
pub fn neighbours(
    txn: &dyn Txn,
    env: &Env<'_>,
    calibration: Option<&Calibration>,
    node: NodeId,
) -> StoreResult<u64> {
    neighbours_among(txn, env, calibration, node, None)
}

/// [`neighbours`], counted among the elements visible wherever the element
/// is: those whose scope is in `among`, the closure of its own (section
/// 31.9). With no `among`, among all.
pub fn neighbours_among(
    txn: &dyn Txn,
    env: &Env<'_>,
    calibration: Option<&Calibration>,
    node: NodeId,
    among: Option<&BTreeSet<ScopeId>>,
) -> StoreResult<u64> {
    let Some(calibration) = calibration else {
        return Ok(0);
    };
    let Some(vector) = txn.element_vector(node)? else {
        return Ok(0);
    };
    let mut count = 0u64;
    let mut after = None;
    loop {
        let page = txn.element_vectors(after, PAGE)?;
        let Some(last) = page.last() else { break };
        after = Some(last.node);
        for row in &page {
            if row.node == node
                || env.meaning.near(calibration, &vector, &row.vector) < env.config.near_alike
            {
                continue;
            }
            if txn.element_node(row.node)?.is_some_and(|other| {
                other.state.is_live() && among.is_none_or(|among| among.contains(&other.scope))
            }) {
                count += 1;
            }
        }
    }
    Ok(count)
}

/// `uq = 1 / (1 + neighbours)`: 1 for a sole carrier of a meaning.
pub fn uq(neighbours: u64) -> f64 {
    1.0 / (1.0 + neighbours as f64)
}

/// The three lines of an element with this `uq` (section 16): where it
/// loses its body, where it becomes a stub, and where it is pruned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lines {
    /// `F_GIST × H × (1 + GAMMA × uq)`.
    pub gist: f64,
    /// `F_STUB × H × (1 + GAMMA × uq)`.
    pub stub: f64,
    /// `H × (1 + GAMMA × uq)`.
    pub pruned: f64,
}

/// The lines for an element.
pub fn lines(config: &Config, h: f64, uq: f64) -> Lines {
    let reach = h * (1.0 + config.gamma * uq);
    Lines {
        gist: config.f_gist * reach,
        stub: config.f_stub * reach,
        pruned: reach,
    }
}

/// `H` kept within `[H_MIN, H_MAX]`.
fn bounded_h(config: &Config, h: f64) -> f64 {
    h.clamp(config.h_min.min(config.h_max), config.h_max)
}

/// A regret (section 16): a trace's occasion was attended, so pruning it
/// was a mistake. `H += H_UP`, and the element is restored as an `active`
/// stub with `prune_weight`, `settle_base` and `checked_weight` at `F_WORK
/// × H` for the new `H`, and `pruned_at` emptied. The store-wide row and
/// the node row are changed in place; the caller writes them.
pub fn regret(
    txn: &mut dyn Txn,
    config: &Config,
    wide: &mut StoreWide,
    node: &mut ElementNode,
) -> StoreResult<()> {
    wide.h = bounded_h(config, wide.h + config.h_up);
    let line = rows::work_line(config, wide.h);
    match crate::shared::books(txn, node) {
        // The seat's own part is set so that the effective value in this
        // view is the line (section 31.6).
        Some(books) => books.regret(txn, line)?,
        None => {
            let mut prune = crate::averages::entry_or_zero(txn, node.node, PRUNING_NODE)?;
            prune.weight = line;
            txn.put_weight(&prune)?;
        }
    }
    node.state = ElementState::Active;
    node.form = ElementForm::Stub;
    node.settle_base = line;
    node.checked_weight = line;
    node.pruned_at = None;
    node.lease_until = None;
    node.lease_trigger = None;
    node.lease_c = None;
    Ok(())
}

/// What stage D did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StageD {
    /// The elements that lost their body.
    pub to_gist: Vec<NodeId>,
    /// The elements that became stubs.
    pub to_stub: Vec<NodeId>,
    /// The elements pruned: now traces.
    pub pruned: Vec<NodeId>,
    /// The traces deleted after `TRACE_LIFE` rounds with no regret.
    pub deleted: Vec<NodeId>,
    /// The elements left out because they have an occasion in an open turn.
    pub left_out: Vec<NodeId>,
}

/// Deletes from an element's current version what a form no longer keeps,
/// and brings the exact-word index up to date.
fn cut_to_form(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    node: &ElementNode,
    form: ElementForm,
) -> MemResult<()> {
    let mut version = rows::current_version(txn, node)?;
    version.body = None;
    if form == ElementForm::Stub {
        version.when = None;
        version.do_ = None;
        version.why = None;
        version.check = None;
    }
    txn.put_element_version(&version)?;
    index_element(txn, env, &version)
}

/// Deletes a trace (section 16): its element record, row, averages, index
/// entries and pairs. Its occasion and exposure records are kept.
fn delete_trace(txn: &mut dyn Txn, node: NodeId) -> StoreResult<()> {
    for version in txn.element_versions_of(node)? {
        txn.delete_element_version(version.id)?;
    }
    for pair in txn.pairs_of(node)? {
        txn.delete_pair(pair.a, pair.b)?;
    }
    txn.delete_words_of(Holder::Element(node))?;
    txn.delete_element_vector(node)?;
    txn.delete_row(node)?;
    // What every other scope held for it goes with it (section 31.9).
    txn.delete_layers_of(node)?;
    txn.delete_records_of(node)?;
    txn.delete_element_node(node)
}

/// Every element node, in order of node id.
pub fn all_element_nodes(txn: &dyn Txn) -> StoreResult<Vec<ElementNode>> {
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let page = txn.element_nodes(after, PAGE)?;
        let Some(last) = page.last() else { break };
        after = Some(last.node);
        all.extend(page);
    }
    Ok(all)
}

/// Stage D of the idle pass (sections 16 and 17). Plain code, no budget.
///
/// Live elements are taken in descending order of `prune_weight`, the lower
/// id first where two are equal. The lines are applied only to an element
/// whose `prune_weight` is above its `checked_weight`: its own weight has
/// risen since stage D last ran. A change in `H` or in neighbours alone
/// never deletes anything. Neighbours are counted afresh for each such
/// element, so after a prune the last carrier of a meaning is judged as a
/// sole carrier. Then `checked_weight = prune_weight` for every live
/// element not left out; expired traces are deleted, and `H` falls by
/// `H_DOWN` for each. An element with an occasion in an open turn is left
/// out until the next pass. The store-wide row is changed in place; the
/// caller writes it.
pub fn stage_d(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    wide: &mut StoreWide,
    now: RoundNo,
) -> MemResult<StageD> {
    let config = env.config;
    // Pruning is of the store, not of a view: every element is read as it
    // is kept, and judged by the view that holds it furthest from the
    // pruning node (section 31.9).
    let scopes = Scopes::read(txn)?;
    let txn = txn.unviewed_mut();
    let across = !scopes.none_stored();
    let mut done = StageD::default();
    let mut in_open_turn: BTreeSet<NodeId> = BTreeSet::new();
    for turn in txn.open_turns()? {
        for occasion in txn.occasions_of_turn(turn.number)? {
            in_open_turn.insert(occasion.node);
        }
    }
    let calibration = rows::calibration_in_use(txn, env, wide)?;
    let all = all_element_nodes(txn)?;
    let mut live: Vec<(f64, ElementNode)> = Vec::new();
    for node in &all {
        if node.state.is_live() {
            let prune_weight = if across {
                shared::least_prune_weight(txn, &scopes, node)?
            } else {
                rows::prune_weight(txn, node.node)?
            };
            live.push((prune_weight, node.clone()));
        }
    }
    live.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.node.cmp(&b.1.node)));
    for (prune_weight, mut node) in live {
        if in_open_turn.contains(&node.node) {
            done.left_out.push(node.node);
            continue;
        }
        if prune_weight > node.checked_weight {
            let among = across.then(|| scopes.closure(node.scope));
            let count =
                neighbours_among(txn, env, calibration.as_ref(), node.node, among.as_ref())?;
            let at = lines(config, wide.h, uq(count));
            if prune_weight >= at.pruned {
                cut_to_form(txn, env, &node, ElementForm::Stub)?;
                node.form = ElementForm::Stub;
                node.state = ElementState::Pruned;
                node.pruned_at = Some(now);
                node.lease_until = None;
                node.lease_trigger = None;
                node.lease_c = None;
                node.flagged = false;
                done.pruned.push(node.node);
            } else if prune_weight >= at.stub {
                if node.form != ElementForm::Stub {
                    cut_to_form(txn, env, &node, ElementForm::Stub)?;
                    node.form = ElementForm::Stub;
                    done.to_stub.push(node.node);
                }
            } else if prune_weight >= at.gist && node.form == ElementForm::Full {
                cut_to_form(txn, env, &node, ElementForm::Gist)?;
                node.form = ElementForm::Gist;
                done.to_gist.push(node.node);
            }
        }
        node.checked_weight = prune_weight;
        txn.put_element_node(&node)?;
    }
    // Traces whose time is up. One pruned in this pass is not yet due.
    for node in all.iter().filter(|node| rows::is_trace(node)) {
        if in_open_turn.contains(&node.node) {
            continue;
        }
        let Some(pruned_at) = node.pruned_at else {
            continue;
        };
        if now.get().saturating_sub(pruned_at.get()) >= config.trace_life {
            delete_trace(txn, node.node)?;
            if across {
                crate::scopes::forget(txn, node.node)?;
            }
            wide.h = bounded_h(config, wide.h - config.h_down);
            done.deleted.push(node.node);
        }
    }
    Ok(done)
}
