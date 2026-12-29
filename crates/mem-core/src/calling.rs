// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Being called (SPEC.md section 8, with the engine's side of sections 6.4
//! and 6.5).
//!
//! An element is called by the context in three ways: by trigger, by
//! relation and by meaning; and in a fourth through ring 1. None adds
//! weight. Calls are worked out for every stored element and trace,
//! whatever its state. Recency is not a call.
//!
//! The nearness of an element at a point is the largest of its nearness to
//! the context vector, its nearness to each element in hand, and
//! `EXACT_NEAR` if exact words call it (6.4). That one number decides
//! candidacy against `NEAR_CALL` and is one key in the order. It is never
//! added to a learned weight, and no rule compares it with one (section 2,
//! principle 8).
//!
//! With no component, or at a point where it failed, nothing is called by
//! meaning except by exact words; everything else works as written (6.5).

use crate::Env;
use crate::rows::{self, PAGE};
use crate::triggers::time_due;
use mem_types::{
    Calibration, CallWays, Config, ContextEntry, ElementKind, ElementNode, ElementVersion, Holder,
    MeaningVector, MemResult, NodeId, NodeKind, RoundNo, ShowingKind, TriggerSpec, Txn, WordKind,
};
use std::collections::{BTreeMap, BTreeSet};

/// What calls are worked out against at a point.
#[derive(Clone, Copy, Debug)]
pub struct PointView<'a> {
    /// `now`.
    pub now: RoundNo,
    /// The nodes present, each with its presence (section 7.3).
    pub context: &'a [ContextEntry],
    /// The context vector, where there is one (section 7.2).
    pub vector: Option<&'a MeaningVector>,
    /// The identifying words of the context text, in lower case.
    pub identifying: &'a [String],
    /// The calibration to read nearness with; empty when the point runs as
    /// with no component (section 6.5).
    pub calibration: Option<&'a Calibration>,
}

/// How the context calls one element at a point (section 8).
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// The element's node row.
    pub node: ElementNode,
    /// Its current version.
    pub version: ElementVersion,
    /// Its `prune_weight`.
    pub prune_weight: f64,
    /// `own_i`: one of its own triggers has fired in the turn.
    pub own: bool,
    /// One of its own time triggers fired in this turn (a commitment).
    pub time_fired: bool,
    /// `trig_i`: the sum of its weights to the triggers that fired.
    pub trig: f64,
    /// `hand_i`: the sum of its weights to the other elements in hand.
    pub hand: f64,
    /// `sit_i`: the sum of presence × weight over the situations present.
    pub sit: f64,
    /// `rel_i = trig_i + hand_i + sit_i`.
    pub rel: f64,
    /// `near_i`: its nearness (section 6.4).
    pub near: f64,
    /// Whether exact words call it.
    pub exact: bool,
    /// Whether it is recent: `recent_from >= now - RECENT`.
    pub recent: bool,
    /// The ring its calls give it: 0, 1 or 2. Empty when nothing calls it
    /// and it is here by recency alone.
    pub ring: Option<u8>,
    /// For a ring 2 element, the sum of its weights to the elements of
    /// ring 1 it is called through; 0 otherwise.
    pub ring2_rel: f64,
    /// The place of its scope in the precedence of the view, the seat
    /// first (section 31.2); 0 with no view.
    pub scope_rank: usize,
    /// Where `rel` is above 0 only through what near siblings lend: the
    /// largest presence among those that lent (section 31.7).
    pub lent: Option<f64>,
}

impl Call {
    /// Whether the call is full: one of its own triggers fired, or `rel`
    /// is above 0 (section 8).
    pub fn full(&self) -> bool {
        self.own || self.rel > 0.0
    }

    /// Whether anything calls the element. Recency is not a call.
    pub fn called(&self) -> bool {
        self.ring.is_some()
    }

    /// The `rel` used for the order: for a ring 2 element the sum of its
    /// weights to the elements of ring 1 it is called through (section 8,
    /// ring table).
    pub fn order_rel(&self) -> f64 {
        if self.ring == Some(2) {
            self.ring2_rel
        } else {
            self.rel
        }
    }

    /// The strength `c` of a showing of this call (section 8, "Call
    /// strength"). A call that is full only through lent weight has the
    /// largest presence among the siblings that lent, so that what is
    /// borrowed cannot charge more than its nearness warrants (section
    /// 31.7).
    pub fn strength(&self, config: &Config, kind: ShowingKind, ring: u8) -> f64 {
        let c = call_strength(config, kind, ring, self.full(), self.near);
        match self.lent {
            Some(presence) if !self.own && c > 0.0 => presence.min(c),
            _ => c,
        }
    }

    /// The ways the element is called, for the record (section 21).
    pub fn ways(&self, config: &Config) -> CallWays {
        let through_ring1 = self.ring == Some(2);
        CallWays {
            own_trigger: self.own,
            trigger: self.trig > 0.0,
            in_hand: self.hand > 0.0,
            situation: self.sit > 0.0,
            meaning: !through_ring1 && self.near >= config.near_call,
            exact_words: self.exact,
            through_ring1,
            recent: self.recent,
        }
    }
}

/// The strength `c` of a showing, used only for the charges of section 13
/// (section 8, "Call strength"; first that applies): 0 for a `recent` or
/// `fetched` showing; 1 for a full call; `MEANING_CHARGE × near` for ring 1
/// by meaning alone; 0 for ring 2.
pub fn call_strength(config: &Config, kind: ShowingKind, ring: u8, full: bool, near: f64) -> f64 {
    match kind {
        ShowingKind::Recent | ShowingKind::Fetched => 0.0,
        ShowingKind::Called if ring >= 2 => 0.0,
        ShowingKind::Called if full => 1.0,
        ShowingKind::Called if ring == 1 => config.meaning_charge * near,
        ShowingKind::Called => 0.0,
    }
}

/// The nodes of one kind in a context, in order of node id.
fn nodes_of(context: &[ContextEntry], kind: NodeKind) -> Vec<(NodeId, f64)> {
    context
        .iter()
        .filter(|entry| entry.kind == kind)
        .map(|entry| (entry.node, entry.presence))
        .collect()
}

/// What an element's row holds toward the nodes present.
#[derive(Default)]
struct Sums {
    trig: f64,
    hand: f64,
    sit: f64,
    /// The fired triggers the row has an entry to.
    fired: Vec<NodeId>,
}

/// The largest nearness of each element that has a vector to any of
/// `vectors`, the element's own vector left out. Only nearness above 0 is
/// kept.
fn nearness_to(
    txn: &dyn Txn,
    env: &Env<'_>,
    calibration: &Calibration,
    vectors: &[(Option<NodeId>, &MeaningVector)],
) -> MemResult<BTreeMap<NodeId, f64>> {
    let mut near = BTreeMap::new();
    if vectors.is_empty() {
        return Ok(near);
    }
    let mut after = None;
    loop {
        let page = txn.element_vectors(after, PAGE)?;
        let Some(last) = page.last() else { break };
        after = Some(last.node);
        for row in &page {
            let mut largest = 0.0_f64;
            for (of, vector) in vectors {
                if *of == Some(row.node) {
                    continue;
                }
                largest = largest.max(env.meaning.near(calibration, vector, &row.vector));
            }
            if largest > 0.0 {
                near.insert(row.node, largest);
            }
        }
    }
    Ok(near)
}

/// The elements whose own text holds, as an identifying word, one of the
/// identifying words of the context text: the call by exact words (section
/// 6.4, "Unasked"). The same whole run is compared without regard to case;
/// its parts do not count, and ordinary words call nothing unasked.
pub fn called_by_exact_words(txn: &dyn Txn, identifying: &[String]) -> MemResult<BTreeSet<NodeId>> {
    let mut called = BTreeSet::new();
    for word in identifying {
        for holder in txn.holders_of_word(WordKind::Identifying, &word.to_lowercase())? {
            if let Holder::Element(node) = holder {
                called.insert(node);
            }
        }
    }
    Ok(called)
}

/// Whether another element stands in for this one in the view (section
/// 31.3, "Shadowing").
pub fn shadowed(txn: &dyn Txn, node: NodeId) -> bool {
    txn.view()
        .is_some_and(|view| view.shadowed_by.contains_key(&node))
}

/// The place of an element's scope in the precedence of the view.
fn scope_rank(txn: &dyn Txn, node: &ElementNode) -> usize {
    txn.view()
        .and_then(|view| view.rank_of(node.scope))
        .unwrap_or(0)
}

/// Where an element's `rel` is above 0 only through what near siblings
/// lend, the largest presence among those that lent (section 31.7).
fn lent_only(
    txn: &dyn Txn,
    node: NodeId,
    fired: &[(NodeId, f64)],
    in_hand: &[(NodeId, f64)],
    situations: &[(NodeId, f64)],
) -> MemResult<Option<f64>> {
    let Some(view) = txn.view().filter(|view| !view.lenders.is_empty()) else {
        return Ok(None);
    };
    let raw = txn.unviewed();
    let living = |of: NodeId| Ok(raw.element_node(of)?.map(|row| row.scope));
    let mut own = 0.0;
    let mut lent = 0.0;
    let mut largest: Option<f64> = None;
    let targets = fired
        .iter()
        .map(|(target, _)| (*target, 1.0))
        .chain(
            in_hand
                .iter()
                .filter(|(target, _)| *target != node)
                .map(|(target, _)| (*target, 1.0)),
        )
        .chain(situations.iter().copied());
    for (target, presence) in targets {
        let terms = crate::view::terms(raw, view, &living, node, target, 0)?;
        let mut lent_here = 0.0;
        for (_, of_sibling, weight) in &terms.lent {
            lent_here += of_sibling * weight;
            if of_sibling * weight > 0.0 {
                largest = Some(largest.map_or(*of_sibling, |held: f64| held.max(*of_sibling)));
            }
        }
        lent += presence * lent_here;
        own += presence * (terms.total().unwrap_or(0.0) - lent_here);
    }
    Ok(if lent > 0.0 && own <= 0.0 {
        largest
    } else {
        None
    })
}

/// Works out, for every stored element and trace whatever its state, how
/// the context calls it at a point (section 8), and gives those that are
/// called in ring 0 or 1 or are recent, by node. Ring 2 is worked out by
/// [`ring2_calls`] when it is reached or read.
pub fn compute_calls(
    txn: &dyn Txn,
    env: &Env<'_>,
    view: &PointView<'_>,
) -> MemResult<BTreeMap<NodeId, Call>> {
    let config = env.config;
    let fired = nodes_of(view.context, NodeKind::Trigger);
    let in_hand = nodes_of(view.context, NodeKind::Element);
    let situations = nodes_of(view.context, NodeKind::Situation);

    // The rounds of the time triggers among those that fired.
    let mut time_rounds: BTreeMap<NodeId, RoundNo> = BTreeMap::new();
    for (trigger, _) in &fired {
        if let Some(row) = txn.trigger(*trigger)?
            && let TriggerSpec::Time(round) = row.spec
        {
            time_rounds.insert(*trigger, round);
        }
    }

    // Rows are found by the node an entry points at (section 22.1, rule
    // 11). Sums are accumulated in order of node id.
    let mut sums: BTreeMap<NodeId, Sums> = BTreeMap::new();
    for (trigger, _) in &fired {
        for entry in txn.weights_to(*trigger)? {
            let of = sums.entry(entry.owner).or_default();
            of.trig += entry.weight;
            of.fired.push(*trigger);
        }
    }
    for (element, _) in &in_hand {
        for entry in txn.weights_to(*element)? {
            if entry.owner != *element {
                sums.entry(entry.owner).or_default().hand += entry.weight;
            }
        }
    }
    for (situation, presence) in &situations {
        for entry in txn.weights_to(*situation)? {
            sums.entry(entry.owner).or_default().sit += presence * entry.weight;
        }
    }

    // Nearness to the context vector and to each element in hand.
    let mut hand_vectors: Vec<(NodeId, MeaningVector)> = Vec::new();
    if view.calibration.is_some() {
        for (element, _) in &in_hand {
            if let Some(vector) = txn.element_vector(*element)? {
                hand_vectors.push((*element, vector));
            }
        }
    }
    let near = match view.calibration {
        Some(calibration) => {
            let mut against: Vec<(Option<NodeId>, &MeaningVector)> = Vec::new();
            if let Some(vector) = view.vector {
                against.push((None, vector));
            }
            for (element, vector) in &hand_vectors {
                against.push((Some(*element), vector));
            }
            nearness_to(txn, env, calibration, &against)?
        }
        None => BTreeMap::new(),
    };
    let exact = called_by_exact_words(txn, view.identifying)?;

    let mut calls = BTreeMap::new();
    let mut after = None;
    loop {
        let page = txn.element_nodes(after, PAGE)?;
        let Some(last) = page.last() else { break };
        after = Some(last.node);
        for node in page {
            // An element another stands in for is not called in a view
            // that sees both (section 31.3).
            if shadowed(txn, node.node) {
                continue;
            }
            let of = sums.get(&node.node);
            let is_exact = exact.contains(&node.node);
            let mut nearness = near.get(&node.node).copied().unwrap_or(0.0);
            if is_exact {
                nearness = nearness.max(config.exact_near);
            }
            let recent = rows::is_recent(&node, view.now, config);
            if of.is_none() && nearness < config.near_call && !recent {
                continue;
            }
            let version = rows::current_version(txn, &node)?;
            let mut own = false;
            let mut time_fired = false;
            if let Some(of) = of {
                for trigger in &of.fired {
                    if !version.triggers.contains(trigger) {
                        continue;
                    }
                    match time_rounds.get(trigger) {
                        // A time trigger fires for a commitment once in a
                        // round (section 5.4, row 4).
                        Some(round) => {
                            if node.kind == ElementKind::Commitment
                                && time_due(*round, node.time_fired, view.now)
                            {
                                own = true;
                                time_fired = true;
                            }
                        }
                        None => own = true,
                    }
                }
            }
            let (trig, hand, sit) = of.map_or((0.0, 0.0, 0.0), |s| (s.trig, s.hand, s.sit));
            let rel = trig + hand + sit;
            let ring = if own || trig > 0.0 || hand > 0.0 {
                Some(0)
            } else if sit > 0.0 || nearness >= config.near_call {
                Some(1)
            } else {
                None
            };
            if ring.is_none() && !recent {
                continue;
            }
            let prune_weight = rows::prune_weight(txn, node.node)?;
            let lent = if rel > 0.0 && !own {
                lent_only(txn, node.node, &fired, &in_hand, &situations)?
            } else {
                None
            };
            let scope_rank = scope_rank(txn, &node);
            calls.insert(
                node.node,
                Call {
                    scope_rank,
                    lent,
                    node,
                    version,
                    prune_weight,
                    own,
                    time_fired,
                    trig,
                    hand,
                    sit,
                    rel,
                    near: nearness,
                    exact: is_exact,
                    recent,
                    ring,
                    ring2_rel: 0.0,
                },
            );
        }
    }
    Ok(calls)
}

/// The elements of ring 2 (section 8, ring table, row 3): those not in ring
/// 0 or 1 that are called through one of the `front` elements of ring 1,
/// by a weight above 0 to it or by a meaning vector at least `NEAR_CALL`
/// near to its vector. For the order, the `rel` of such an element is the
/// sum of those weights (`ring2_rel`) and its `near` is the largest of
/// those nearnesses.
///
/// `front` is the first `RING1_FRONT` elements of ring 1 in the order of
/// section 9.2; `placed` holds every element already in ring 0 or 1.
pub fn ring2_calls(
    txn: &dyn Txn,
    env: &Env<'_>,
    view: &PointView<'_>,
    front: &[NodeId],
    placed: &BTreeSet<NodeId>,
) -> MemResult<Vec<Call>> {
    let config = env.config;
    let mut found: BTreeMap<NodeId, (f64, f64)> = BTreeMap::new();
    for element in front {
        for entry in txn.weights_to(*element)? {
            if entry.weight > 0.0 && entry.owner != *element && !placed.contains(&entry.owner) {
                found.entry(entry.owner).or_insert((0.0, 0.0)).0 += entry.weight;
            }
        }
    }
    if let Some(calibration) = view.calibration {
        let mut front_vectors: Vec<(NodeId, MeaningVector)> = Vec::new();
        for element in front {
            if let Some(vector) = txn.element_vector(*element)? {
                front_vectors.push((*element, vector));
            }
        }
        let against: Vec<(Option<NodeId>, &MeaningVector)> = front_vectors
            .iter()
            .map(|(element, vector)| (Some(*element), vector))
            .collect();
        for (node, nearness) in nearness_to(txn, env, calibration, &against)? {
            if placed.contains(&node) {
                continue;
            }
            if nearness >= config.near_call {
                found.entry(node).or_insert((0.0, 0.0)).1 = nearness;
            } else if let Some(entry) = found.get_mut(&node) {
                entry.1 = nearness;
            }
        }
    }
    let mut calls = Vec::new();
    for (id, (ring2_rel, nearness)) in found {
        let Some(node) = txn.element_node(id)? else {
            continue;
        };
        if shadowed(txn, id) {
            continue;
        }
        let version = rows::current_version(txn, &node)?;
        let prune_weight = rows::prune_weight(txn, id)?;
        let recent = rows::is_recent(&node, view.now, config);
        calls.push(Call {
            scope_rank: scope_rank(txn, &node),
            lent: None,
            node,
            version,
            prune_weight,
            own: false,
            time_fired: false,
            trig: 0.0,
            hand: 0.0,
            sit: 0.0,
            rel: 0.0,
            near: nearness,
            exact: false,
            recent,
            ring: Some(2),
            ring2_rel,
        });
    }
    Ok(calls)
}

#[cfg(test)]
#[path = "calling_tests.rs"]
mod tests;
