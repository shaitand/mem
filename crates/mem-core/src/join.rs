// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! `mem store join` (SPEC.md section 31.2): what a store of its own held
//! is brought into another store as one scope of it. Ids are given anew;
//! the store joined is read from its export and is left as it was.
//!
//! What is brought: every element with its versions, its relationship
//! vector as the record of the scope, the fields the scope's own seat
//! keeps for it, its meaning vector, its place in the index, and the
//! triggers and situations its weights point at. The history of the store
//! joined (turns, occasions, rounds, passes) and its index of documents
//! stay where they are.

use crate::Env;
use crate::rows;
use crate::transaction::IdPool;
use crate::versions::index_element;
use mem_types::{
    Account, ElementId, ElementNode, ElementVersion, ErrorCode, IdKind, LayerEntry, MeaningVector,
    MemError, MemResult, NodeId, PRUNING_NODE, RecordRow, RoundNo, Row, ScopeId, SituationRow,
    Source, StoreWide, TriggerRow, TriggerSpec, TurnNo, Txn, ViewWide, WeightEntry,
};
use serde::Serialize;
use std::collections::BTreeMap;

/// What a join brought.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Joined {
    /// The elements brought, live or not.
    pub elements: u64,
    /// The triggers made; one the store already had is used as it is.
    pub triggers: u64,
    /// The situations made.
    pub situations: u64,
    /// The entries of the relationship vectors brought.
    pub weights: u64,
    /// Whether the meaning vectors came too: they do only where both
    /// stores were made with the same meaning component.
    pub vectors: bool,
    /// Whether this is the answer of an earlier join of the same store:
    /// nothing was brought this time.
    pub again: bool,
}

impl Joined {
    /// What the scope keeps of the join of the store `from`.
    pub fn note(&self, from: &str) -> mem_types::JoinNote {
        mem_types::JoinNote {
            from: from.to_owned(),
            elements: self.elements,
            triggers: self.triggers,
            situations: self.situations,
            weights: self.weights,
            vectors: self.vectors,
        }
    }

    /// The answer of a join that was made before.
    pub fn of_note(note: &mem_types::JoinNote) -> Joined {
        Joined {
            elements: note.elements,
            triggers: note.triggers,
            situations: note.situations,
            weights: note.weights,
            vectors: note.vectors,
            again: true,
        }
    }
}

/// The join of the store `from` that this store holds, with the name of
/// the scope it went to.
pub fn joined_before(txn: &dyn Txn, from: &str) -> MemResult<Option<(String, Joined)>> {
    Ok(txn.scopes()?.into_iter().find_map(|scope| {
        scope
            .joined
            .iter()
            .find(|note| note.from == from)
            .map(|note| (scope.name.clone(), Joined::of_note(note)))
    }))
}

fn refused(message: impl Into<String>) -> MemError {
    MemError::refused(ErrorCode::BadArgument, message)
}

/// A round of the store joined, as a round of this store: as long ago as
/// it was there.
fn shifted(round: RoundNo, by: i128) -> RoundNo {
    let moved = i128::from(round.get()).saturating_add(by).max(0);
    RoundNo(u64::try_from(moved).unwrap_or(u64::MAX))
}

/// The rows of an export, sorted out.
#[derive(Default)]
struct Parts {
    wide: Option<StoreWide>,
    versions: Vec<ElementVersion>,
    nodes: Vec<ElementNode>,
    vectors: Vec<(NodeId, MeaningVector)>,
    weights: Vec<WeightEntry>,
    triggers: Vec<TriggerRow>,
    situations: Vec<SituationRow>,
}

fn sort_out(rows: &[Row]) -> MemResult<Parts> {
    let mut parts = Parts::default();
    for row in rows {
        match row {
            Row::StoreWide(wide) => parts.wide = Some(wide.clone()),
            Row::ElementVersion(version) => parts.versions.push(version.clone()),
            Row::ElementNode(node) => parts.nodes.push(node.clone()),
            Row::ElementVector(row) => parts.vectors.push((row.node, row.vector.clone())),
            Row::Weight(entry) => parts.weights.push(*entry),
            Row::Trigger(trigger) => parts.triggers.push(trigger.clone()),
            Row::Situation(situation) => parts.situations.push(situation.clone()),
            Row::Scope(scope) if !scope.id.is_root() => {
                return Err(refused(
                    "the store to be joined has scopes of its own: only a store with none can become one scope",
                ));
            }
            _ => {}
        }
    }
    parts.versions.sort_by_key(|version| version.id);
    parts.nodes.sort_by_key(|node| node.node);
    parts.triggers.sort_by_key(|trigger| trigger.node);
    parts.situations.sort_by_key(|situation| situation.id);
    Ok(parts)
}

/// Brings the rows of an export into the scope `into`. The transaction is
/// read through the view seated in that scope, so that each element's
/// fields go where that seat keeps them.
pub fn apply(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    rows: &[Row],
    into: ScopeId,
) -> MemResult<Joined> {
    if into.is_root() || txn.view().is_none_or(|view| view.seat != into) {
        return Err(refused("a store is joined as a scope other than the root"));
    }
    let parts = sort_out(rows)?;
    let here = rows::store_wide(txn, env.config)?;
    let there = parts
        .wide
        .clone()
        .ok_or_else(|| refused("the export holds no store-wide row"))?;
    let by = i128::from(here.now().get()) - i128::from(there.now().get());
    let same_component = here.meaning_by == there.meaning_by;
    let mut joined = Joined {
        vectors: same_component,
        ..Joined::default()
    };

    // Nodes first: every id an entry or a source can point at.
    let mut node_of: BTreeMap<NodeId, NodeId> = BTreeMap::new();
    node_of.insert(PRUNING_NODE, PRUNING_NODE);
    for trigger in &parts.triggers {
        let spec = match &trigger.spec {
            TriggerSpec::Time(round) => TriggerSpec::Time(shifted(*round, by)),
            other => other.clone(),
        };
        let node = match txn.trigger_by_spec(&spec)? {
            Some(held) => held.node,
            None => {
                let node = NodeId(ids.take(IdKind::Node)?);
                txn.put_trigger(&TriggerRow { node, spec })?;
                joined.triggers += 1;
                node
            }
        };
        node_of.insert(trigger.node, node);
    }
    for situation in &parts.situations {
        let id = NodeId(ids.take(IdKind::Node)?);
        txn.put_situation(&SituationRow {
            id,
            vector: situation.vector.clone().filter(|_| same_component),
            created: shifted(situation.created, by),
            last_attended: shifted(situation.last_attended, by),
            ..situation.clone()
        })?;
        joined.situations += 1;
        node_of.insert(situation.id, id);
    }
    for node in &parts.nodes {
        node_of.insert(node.node, NodeId(ids.take(IdKind::Node)?));
    }
    let mut element_of: BTreeMap<ElementId, ElementId> = BTreeMap::new();
    for version in &parts.versions {
        element_of.insert(version.id, ElementId(ids.take(IdKind::Element)?));
    }
    let mapped = |node: NodeId| node_of.get(&node).copied();

    // The versions, each under its new id.
    let mut current: BTreeMap<NodeId, ElementVersion> = BTreeMap::new();
    for version in &parts.versions {
        let (Some(node), Some(id)) = (mapped(version.node), element_of.get(&version.id)) else {
            continue;
        };
        let brought = ElementVersion {
            id: *id,
            node,
            triggers: version.triggers.iter().filter_map(|t| mapped(*t)).collect(),
            sources: version
                .sources
                .iter()
                .filter_map(|source| match source {
                    Source::Element { node } => mapped(*node).map(|node| Source::Element { node }),
                    // A turn of the store joined is no turn of this one.
                    Source::Turn { .. } => None,
                    other => Some(other.clone()),
                })
                .collect(),
            prev: version.prev.and_then(|prev| element_of.get(&prev).copied()),
            ..version.clone()
        };
        txn.put_element_version(&brought)?;
        if !brought.superseded {
            current.insert(node, brought);
        }
    }

    // The elements. Each is put through the view of the scope's own seat:
    // what belongs to the element goes to its row, and what a seat keeps
    // for it goes to that seat's record.
    let round = |at: Option<RoundNo>| at.map(|at| shifted(at, by));
    // A round of the store joined may lie before this store began, and is
    // then kept as this store's first. An element whose time of being
    // recent had passed there must not become recent here by that: it is
    // kept as one this seat has not yet met (section 31.4).
    let passed = |from: RoundNo| from.get().saturating_add(env.config.recent) < there.now().get();
    for node in &parts.nodes {
        let (Some(new), Some(current_id)) = (mapped(node.node), element_of.get(&node.current))
        else {
            continue;
        };
        let brought = ElementNode {
            node: new,
            current: *current_id,
            scope: into,
            shadows: None,
            merged_into: node.merged_into.and_then(mapped),
            lease_until: round(node.lease_until),
            lease_trigger: node.lease_trigger.and_then(mapped),
            created: shifted(node.created, by),
            last_attended: round(node.last_attended),
            last_reviewed: round(node.last_reviewed),
            recent_from: shifted(node.recent_from, by),
            // Shown before, in a turn that is none of this store's.
            last_shown: node.last_shown.map(|_| TurnNo(0)),
            last_slow: round(node.last_slow),
            time_fired: round(node.time_fired),
            pruned_at: round(node.pruned_at),
            before_window: node.before_window.map(|before| mem_types::BeforeWindow {
                last_attended: round(before.last_attended),
                recent_from: shifted(before.recent_from, by),
                unseen: before.unseen || passed(before.recent_from),
            }),
            unseen: node.unseen || passed(node.recent_from),
            ..node.clone()
        };
        txn.put_element_node(&brought)?;
        joined.elements += 1;
    }

    // The relationship vectors: the record of the scope, and the seat's
    // account of what it put there, so that a fade call can still take
    // back what the window holds.
    let mut accounts: BTreeMap<NodeId, Account> = BTreeMap::new();
    for entry in &parts.weights {
        let (Some(owner), Some(target)) = (mapped(entry.owner), mapped(entry.target)) else {
            continue;
        };
        if !parts.nodes.iter().any(|node| node.node == entry.owner) {
            continue;
        }
        txn.unviewed_mut().put_layer(&LayerEntry {
            scope: into,
            owner,
            target,
            weight: entry.weight,
        })?;
        joined.weights += 1;
        if entry.average.n > 0 {
            accounts
                .entry(owner)
                .or_default()
                .averages
                .insert(target, entry.average);
        }
    }
    for (owner, account) in accounts {
        let raw = txn.unviewed_mut();
        let mut record = raw.record(into, owner)?.unwrap_or(RecordRow {
            scope: into,
            node: owner,
            ..RecordRow::default()
        });
        record.accounts.insert(into, account);
        raw.put_record(&record)?;
    }

    // Meaning: the vectors where the component is the same, the index of
    // words, and the pairs each element now makes in this store.
    if same_component {
        for (node, vector) in &parts.vectors {
            if let Some(new) = mapped(*node) {
                txn.put_element_vector(new, vector)?;
            }
        }
    }
    for version in current.values() {
        index_element(txn, env, version)?;
    }
    if same_component && let Some(calibration) = rows::calibration_in_use(txn, env, &here)? {
        for (node, vector) in &parts.vectors {
            if let Some(new) = mapped(*node)
                && txn
                    .element_node(new)?
                    .is_some_and(|row| row.state.is_live())
            {
                rows::record_pairs(txn, env, &calibration, new, vector)?;
            }
        }
    }

    // What a typical act of attention was there, and how its rater rated,
    // is the seat's from now on, where the seat has none of its own.
    let raw = txn.unviewed_mut();
    if raw.view_wide(into)?.is_none() {
        raw.put_view_wide(&ViewWide {
            seat: into,
            s_mean: there.s_mean,
            s_count: there.s_count,
            drawn: BTreeMap::new(),
            rating_window: there.rating_window.clone(),
            rated_better: there.rated_better,
            rated_worse: there.rated_worse,
            t_mean: there.t_mean,
            t_count: there.t_count,
            spoken_mean: there.spoken_mean,
            spoken_count: there.spoken_count,
        })?;
    }
    Ok(joined)
}
