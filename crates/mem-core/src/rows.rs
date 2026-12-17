// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The rules on stored rows (SPEC.md sections 5.1, 5.2, 5.3, 5.7 and 5.9).
//!
//! The rows themselves are plain data in `mem-types`. Here are the rules
//! that say how each starts and how it is read: the store-wide row and its
//! starting values (5.7); the node row of a new element (5.2); the
//! relationship vector as a sparse row, with `prune_weight` as the entry
//! toward the pruning node and strength as the entry toward the element
//! itself, an absent entry reading as weight 0 (5.3); the work line; an id
//! of a superseded version taken as its node's current version (5.2, row
//! 1); and the pairs that mean alike as they are recorded with an element
//! (5.9).
//!
//! Nothing here adds to a weight. A row is made when an element is written,
//! an entry at 0 when a revision adds a trigger; every other change belongs
//! to measured attention and the fade tool (section 23, rule 3).

use crate::Env;
use mem_types::{
    Calibration, ComponentId, Config, ElementForm, ElementId, ElementKind, ElementNode,
    ElementState, ElementVersion, ErrorCode, MeaningVector, MemError, MemResult, MovingAverage,
    NodeId, PRUNING_NODE, PairRow, RoundNo, StoreError, StoreResult, StoreWide, Txn, WeightEntry,
};

/// How many rows a paged read asks for at a time.
pub(crate) const PAGE: usize = 1024;

/// The store-wide row, or its starting values where the store has none yet
/// (section 5.7): `H` at its chosen start, everything else at 0 or empty.
pub fn store_wide(txn: &dyn Txn, config: &Config) -> StoreResult<StoreWide> {
    Ok(txn
        .store_wide()?
        .unwrap_or_else(|| StoreWide::starting(config.h, None)))
}

/// Writes the store-wide row of a new store with its starting values and
/// the id of the meaning component in use (section 5.7, `meaning_by`: "set
/// at install"). A store that already has the row is left as it is.
pub fn init_store(
    txn: &mut dyn Txn,
    config: &Config,
    meaning_by: Option<ComponentId>,
) -> StoreResult<StoreWide> {
    if let Some(row) = txn.store_wide()? {
        return Ok(row);
    }
    let row = StoreWide::starting(config.h, meaning_by);
    txn.put_store_wide(&row)?;
    Ok(row)
}

/// The weight of one entry of an element's row; 0 where the row has no such
/// entry (section 5.3).
pub fn weight_of(txn: &dyn Txn, owner: NodeId, target: NodeId) -> StoreResult<f64> {
    Ok(txn.weight(owner, target)?.map_or(0.0, |entry| entry.weight))
}

/// `prune_weight`: the weight toward the pruning node (section 5.3, row 1).
pub fn prune_weight(txn: &dyn Txn, node: NodeId) -> StoreResult<f64> {
    weight_of(txn, node, PRUNING_NODE)
}

/// Strength: the weight of an element toward itself (section 5.3, row 2).
pub fn strength(txn: &dyn Txn, node: NodeId) -> StoreResult<f64> {
    weight_of(txn, node, node)
}

/// An entry at weight 0 with an empty average.
fn entry_at(owner: NodeId, target: NodeId, weight: f64) -> WeightEntry {
    WeightEntry {
        owner,
        target,
        weight,
        average: MovingAverage::default(),
    }
}

/// Makes the row of a new element (sections 5.3 and 19, step 3):
/// `prune_weight` at the value given, strength at `S0`, and an entry at 0
/// for each of its own triggers. Every average starts empty.
pub fn make_row(
    txn: &mut dyn Txn,
    config: &Config,
    node: NodeId,
    starting_prune_weight: f64,
    own_triggers: &[NodeId],
) -> StoreResult<()> {
    txn.put_weight(&entry_at(node, PRUNING_NODE, starting_prune_weight))?;
    txn.put_weight(&entry_at(node, node, config.s0))?;
    for trigger in own_triggers {
        txn.put_weight(&entry_at(node, *trigger, 0.0))?;
    }
    Ok(())
}

/// Makes an entry at 0 if the row has none; an existing entry is left as it
/// is (sections 5.3 and 19: a trigger a revision adds as own). Gives
/// whether an entry was made.
pub fn ensure_entry(txn: &mut dyn Txn, owner: NodeId, target: NodeId) -> StoreResult<bool> {
    if txn.weight(owner, target)?.is_some() {
        return Ok(false);
    }
    txn.put_weight(&entry_at(owner, target, 0.0))?;
    Ok(true)
}

/// The work line: `F_WORK × H` (section 16).
pub fn work_line(config: &Config, h: f64) -> f64 {
    config.f_work * h
}

/// Whether an element is in work: `prune_weight < F_WORK × H`
/// (sections 9.1 and 16).
pub fn in_work(prune_weight: f64, config: &Config, h: f64) -> bool {
    prune_weight < work_line(config, h)
}

/// Whether an element is recent in round `now`: `recent_from >= now -
/// RECENT` (section 8).
pub fn is_recent(recent_from: RoundNo, now: RoundNo, config: &Config) -> bool {
    recent_from.get().saturating_add(config.recent) >= now.get()
}

/// Whether an element is a trace: pruned by stage D and kept until it
/// expires (section 16).
pub fn is_trace(node: &ElementNode) -> bool {
    node.state == ElementState::Pruned
}

/// The round an element was last attended in, its round of creation
/// standing in where that is empty (section 5.2, `created`).
pub fn attended_or_created(node: &ElementNode) -> RoundNo {
    node.last_attended.unwrap_or(node.created)
}

/// The node row of a new element (sections 5.2 and 19, step 2): state
/// `active`, form `full`, `created = recent_from = now`, `settle_base` and
/// `checked_weight` at the starting `prune_weight`, every counter at 0 and
/// every mark empty.
pub fn new_element_node(
    node: NodeId,
    kind: ElementKind,
    current: ElementId,
    now: RoundNo,
    starting_prune_weight: f64,
) -> ElementNode {
    ElementNode {
        node,
        kind,
        current,
        state: ElementState::Active,
        form: ElementForm::Full,
        settle_base: starting_prune_weight,
        checked_weight: starting_prune_weight,
        created: now,
        recent_from: now,
        ..ElementNode::default()
    }
}

/// The element an id names: its node row and the node's current version.
/// An id of a superseded version is taken as its node's current version
/// (section 5.2, row 1; section 30.1). An id no element has is refused with
/// `unknown_id`.
pub fn resolve_element(txn: &dyn Txn, id: ElementId) -> MemResult<(ElementNode, ElementVersion)> {
    let unknown = || {
        MemError::refused(
            ErrorCode::UnknownId,
            format!("no element has the id e{}", id.get()),
        )
    };
    let named = txn.element_version(id)?.ok_or_else(unknown)?;
    let node = txn.element_node(named.node)?.ok_or_else(unknown)?;
    let current = if node.current == named.id {
        named
    } else {
        current_version(txn, &node)?
    };
    Ok((node, current))
}

/// The current version of an element.
pub fn current_version(txn: &dyn Txn, node: &ElementNode) -> MemResult<ElementVersion> {
    txn.element_version(node.current)?.ok_or_else(|| {
        MemError::Store(StoreError::Corrupt(format!(
            "element node {} names a current version e{} that is not stored",
            node.node.get(),
            node.current.get()
        )))
    })
}

/// A live element, or the refusal `not_live` (section 30.1).
pub fn require_live(node: &ElementNode) -> MemResult<()> {
    if node.state.is_live() {
        Ok(())
    } else {
        Err(MemError::refused(
            ErrorCode::NotLive,
            format!(
                "the element is {}, and this needs a live element",
                node.state.as_str()
            ),
        ))
    }
}

/// The calibration to read nearness with at this moment, if meaning can be
/// used at all: the component is one that makes vectors, it is the
/// component the store was last computed for (`meaning_by`), and a
/// calibration for it is stored (sections 6.1, 6.3 and 6.5). Otherwise the
/// system runs as with no component.
pub fn calibration_in_use(
    txn: &dyn Txn,
    env: &Env<'_>,
    wide: &StoreWide,
) -> StoreResult<Option<Calibration>> {
    let Some(component) = env.meaning.id() else {
        return Ok(None);
    };
    if wide.meaning_by.as_ref() != Some(&component) {
        return Ok(None);
    }
    Ok(txn
        .calibration()?
        .filter(|calibration| calibration.component == component))
}

/// The `ALIKE_K` nearest live elements to a vector with nearness at least
/// `NEAR_CALL`, nearest first, the lower node first where two are equally
/// near (section 17, "Pairs"). `node` itself is left out.
pub fn nearest_alike(
    txn: &dyn Txn,
    env: &Env<'_>,
    calibration: &Calibration,
    node: NodeId,
    vector: &MeaningVector,
) -> StoreResult<Vec<(NodeId, f64)>> {
    let keep = usize::try_from(env.config.alike_k).unwrap_or(usize::MAX);
    if keep == 0 {
        return Ok(Vec::new());
    }
    let mut near: Vec<(NodeId, f64)> = Vec::new();
    let mut after = None;
    loop {
        let page = txn.element_vectors(after, PAGE)?;
        let Some(last) = page.last() else { break };
        after = Some(last.node);
        for row in &page {
            if row.node == node {
                continue;
            }
            let nearness = env.meaning.near(calibration, vector, &row.vector);
            if nearness >= env.config.near_call {
                near.push((row.node, nearness));
            }
        }
    }
    near.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut alike = Vec::new();
    for (other, nearness) in near {
        if alike.len() == keep {
            break;
        }
        if txn
            .element_node(other)?
            .is_some_and(|row| row.state.is_live())
        {
            alike.push((other, nearness));
        }
    }
    Ok(alike)
}

/// Records the pairs of an element that was just written or whose vector
/// was just computed again (sections 5.9 and 17): one pair with each of its
/// `ALIKE_K` nearest live elements at or above `NEAR_CALL`. A pair that is
/// already stored keeps its `last_drawn` and takes the nearness found now.
pub fn record_pairs(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    calibration: &Calibration,
    node: NodeId,
    vector: &MeaningVector,
) -> StoreResult<Vec<PairRow>> {
    let mut recorded = Vec::new();
    for (other, nearness) in nearest_alike(txn, env, calibration, node, vector)? {
        let pair = PairRow {
            a: node.min(other),
            b: node.max(other),
            nearness,
            last_drawn: txn.pair(node, other)?.and_then(|old| old.last_drawn),
        };
        txn.put_pair(&pair)?;
        recorded.push(pair);
    }
    Ok(recorded)
}

/// Brings the pairs of a revised element up to date (section 19: "the
/// pairs are updated"). A stored pair of the element is kept, with the
/// nearness found now and its `last_drawn`, while the two still mean alike
/// (`NEAR_CALL`); otherwise it is removed. Then the pairs of the new vector
/// are recorded as for a new element. With no vector the element has no
/// pairs.
pub fn refresh_pairs(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    calibration: Option<&Calibration>,
    node: NodeId,
    vector: Option<&MeaningVector>,
) -> StoreResult<()> {
    for pair in txn.pairs_of(node)? {
        let other = if pair.a == node { pair.b } else { pair.a };
        let nearness = match (calibration, vector, txn.element_vector(other)?) {
            (Some(calibration), Some(vector), Some(theirs)) => {
                Some(env.meaning.near(calibration, vector, &theirs))
            }
            _ => None,
        };
        match nearness {
            Some(nearness) if nearness >= env.config.near_call => {
                txn.put_pair(&PairRow { nearness, ..pair })?;
            }
            _ => txn.delete_pair(pair.a, pair.b)?,
        }
    }
    if let (Some(calibration), Some(vector)) = (calibration, vector) {
        record_pairs(txn, env, calibration, node, vector)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
