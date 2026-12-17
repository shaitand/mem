// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Closing a round (SPEC.md section 14).
//!
//! Steps 1 to 8 in order: the rating; surprise `e` from the rating window;
//! what attention adds to strength, to `prune_weight` and, divided by
//! presence, to the nodes of the final context; `s_mean`; averages and
//! settling; valence and `marked`; salience; the number the round takes.
//!
//! There are no gain constants and no caps. The rating has no separate
//! effect on weight: it acts only through `e`, and the sign of the outcome
//! does not enter. Attention equals value in remembering regardless of
//! sign; the sign reaches an element only through the valence counts, which
//! lead to a review and never to a change of weight.

use crate::Env;
use crate::attribution::counts;
use crate::averages::{enter, entry_or_zero, settle};
use crate::fade::fades_of_turns;
use crate::transaction::bump_seq;
use mem_types::{
    ContextEntry, ElementKind, ElementNode, ErrorCode, FadeRecord, MemError, MemResult, NodeId,
    OccasionRecord, PRUNING_NODE, Rating, Response, RoundId, RoundNo, StoreWide, TurnNo, TurnRow,
    Txn,
};
use std::collections::BTreeMap;

/// What a round close did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoundOutcome {
    /// The number the round took.
    pub number: RoundNo,
    /// The rating it closed with; empty when none was given.
    pub rating: Option<Rating>,
    /// The surprise `e`.
    pub e: f64,
    /// What attention added to each element's strength, in order of node
    /// id.
    pub gains: Vec<(NodeId, f64)>,
    /// The elements newly marked for stage B of the next idle pass.
    pub marked: Vec<NodeId>,
    /// The elements whose salience changed, with the new value.
    pub salience: Vec<(NodeId, u8)>,
}

/// Step 2: the surprise of a rating against the window (section 14). `q` is
/// the share of the ratings in the window that are the same as this one, 0
/// if the window is empty; `e` is 0 for "about usual", otherwise `1 - q`.
pub fn surprise(window: &[Rating], rating: Rating) -> f64 {
    if rating == Rating::Usual {
        return 0.0;
    }
    if window.is_empty() {
        return 1.0;
    }
    let same = window.iter().filter(|held| **held == rating).count();
    1.0 - same as f64 / window.len() as f64
}

/// Divides `g` among the nodes of a context, the element itself left out,
/// in proportion to their presence (section 14, step 3). The parts sum to
/// `g`. With no other node, or no presence, nothing is given.
pub fn divide(g: f64, context: &[ContextEntry], element: NodeId) -> Vec<(NodeId, f64)> {
    let others: Vec<&ContextEntry> = context
        .iter()
        .filter(|entry| entry.node != element && entry.node != PRUNING_NODE && entry.presence > 0.0)
        .collect();
    let sum: f64 = others.iter().map(|entry| entry.presence).sum();
    if sum.is_nan() || sum <= 0.0 {
        return Vec::new();
    }
    others
        .iter()
        .map(|entry| (entry.node, g * entry.presence / sum))
        .collect()
}

/// Whether an element is marked (section 14, step 6): `n = v_for +
/// v_against >= V_MIN` and `v_against / n - base > max(V_MARGIN, V_Z ×
/// sqrt(base × (1 - base) / n))`.
pub fn is_marked(env: &Env<'_>, node: &ElementNode, base: f64) -> bool {
    let n = node.v_for.saturating_add(node.v_against);
    if n == 0 || n < env.config.v_min {
        return false;
    }
    let n = n as f64;
    let against = node.v_against as f64 / n;
    let noise = env.config.v_z * (base * (1.0 - base) / n).sqrt();
    against - base > env.config.v_margin.max(noise)
}

/// `base`: the share of rated rounds that were rated worse; 0 while no
/// round has been rated better or worse.
pub fn base_rate(wide: &StoreWide) -> f64 {
    let rated = wide.rated_better.saturating_add(wide.rated_worse);
    if rated == 0 {
        0.0
    } else {
        wide.rated_worse as f64 / rated as f64
    }
}

/// Whether an element counts toward valence in a round (section 14, step
/// 6): a procedure if it was `followed` or `adapted` at least once; a
/// caution also if `used`; a fact or commitment if it was attended.
fn counts_for_valence(kind: ElementKind, occasions: &[&OccasionRecord]) -> bool {
    let responded = |which: &[Response]| {
        occasions
            .iter()
            .any(|o| o.response.is_some_and(|r| which.contains(&r)))
    };
    match kind {
        ElementKind::Procedure => responded(&[Response::Followed, Response::Adapted]),
        ElementKind::Caution => responded(&[Response::Followed, Response::Adapted, Response::Used]),
        ElementKind::Fact | ElementKind::Commitment => occasions.iter().any(|o| counts(o) > 0.0),
    }
}

/// Step 7: salience at a round close in which the element had a `called`
/// occasion. Gives whether it changed.
fn update_salience(env: &Env<'_>, node: &mut ElementNode) -> bool {
    let config = env.config;
    if node.sal_seen.is_empty() {
        return false;
    }
    let misses = node.sal_seen.iter().filter(|miss| **miss).count();
    let rate = misses as f64 / node.sal_seen.len() as f64;
    let changed = if node.sal_n >= config.sal_min && rate > config.sal_up && node.salience < 2 {
        node.salience += 1;
        true
    } else if node.sal_n >= config.sal_win && rate < config.sal_down && node.salience > 0 {
        node.salience -= 1;
        true
    } else {
        false
    };
    if changed {
        node.sal_n = 0;
        node.sal_seen.clear();
    }
    changed
}

/// The nodes among which the cancelled attention of one part is divided,
/// and the nodes of `F` whose parts are dropped (section 15, step 2). For
/// the turn of the call every part is dropped, which `None` says.
fn cancelled_context<'a>(
    fades: &'a [(TurnNo, FadeRecord)],
    round_turns: &[TurnNo],
    node: NodeId,
    turn: TurnNo,
    step: u64,
) -> Option<&'a FadeRecord> {
    let place = |t: TurnNo| round_turns.iter().position(|x| *x == t);
    let here = place(turn)?;
    if fades
        .iter()
        .any(|(at, fade)| *at == turn && fade.node == node && fade.k >= step)
    {
        return None;
    }
    fades
        .iter()
        .find(|(at, fade)| fade.node == node && place(*at).is_some_and(|p| p > here))
        .map(|(_, fade)| fade)
}

/// Closes a round (section 14, steps 1 to 8), as one transaction's worth of
/// work. Every turn of the round has closed. `rating` is the rating given
/// now; the one held from the last turn is used where none is given. A
/// round already closed is refused.
pub fn close_round(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    round: RoundId,
    rating: Option<Rating>,
) -> MemResult<RoundOutcome> {
    let config = env.config;
    let mut row = txn
        .round(round)?
        .filter(|row| !row.closed)
        .ok_or_else(|| MemError::refused(ErrorCode::NoRoundToRate, "there is no open round"))?;
    let mut wide = bump_seq(txn, config)?;
    let number = wide.now();

    // Steps 1 and 2: the rating and its surprise. A missing rating acts as
    // 0 and is left out of the window and of `base`.
    let rating = rating.or(row.held_rating);
    let e = match rating {
        Some(rating) => {
            let e = surprise(&wide.rating_window, rating);
            wide.rating_window.push(rating);
            let keep = usize::try_from(config.rate_win).unwrap_or(usize::MAX);
            if wide.rating_window.len() > keep {
                let extra = wide.rating_window.len() - keep;
                wide.rating_window.drain(..extra);
            }
            e
        }
        None => 0.0,
    };

    // The occasions of the round, by element in order of node id, each
    // element's in the order they were opened.
    let mut turns: BTreeMap<TurnNo, TurnRow> = BTreeMap::new();
    let mut by_node: BTreeMap<NodeId, Vec<OccasionRecord>> = BTreeMap::new();
    for number in &row.turns {
        let Some(turn) = txn.turn(*number)? else {
            continue;
        };
        let mut occasions = txn.occasions_of_turn(*number)?;
        occasions.sort_by_key(|o| o.id);
        for occasion in occasions {
            by_node.entry(occasion.node).or_default().push(occasion);
        }
        turns.insert(*number, turn);
    }
    let fades = fades_of_turns(txn, &row.turns)?;
    let total_of = |occasion: &OccasionRecord| -> f64 {
        occasion
            .turn
            .and_then(|turn| turns.get(&turn))
            .filter(|turn| turn.measured)
            .map_or(0.0, |turn| turn.total_thinking as f64)
    };
    let mut outcome = RoundOutcome {
        number,
        rating,
        e,
        ..RoundOutcome::default()
    };
    let base = base_rate(&wide);

    for (node_id, occasions) in &by_node {
        let Some(mut node) = txn.element_node(*node_id)? else {
            continue;
        };
        // An element that left the live set during the round gets no
        // update.
        if !node.state.is_live() {
            continue;
        }
        // Step 3: what attention adds.
        let mut gain = 0.0f64;
        let mut to_entries: BTreeMap<NodeId, f64> = BTreeMap::new();
        let mut prune = entry_or_zero(txn, *node_id, PRUNING_NODE)?;
        let mut strength = entry_or_zero(txn, *node_id, *node_id)?;
        for occasion in occasions {
            let total = total_of(occasion);
            if total.is_nan() || total <= 0.0 {
                continue;
            }
            let Some(turn) = occasion.turn.and_then(|t| turns.get(&t)) else {
                continue;
            };
            let counting = counts(occasion);
            if counting > 0.0 {
                let g = counting / total * (1.0 + e);
                strength.weight += g;
                prune.weight -= g;
                gain += g;
                for (target, part) in divide(g, &turn.context, *node_id) {
                    *to_entries.entry(target).or_default() += part;
                }
            }
            // Attention a fade call cancelled adds nothing to strength and
            // nothing to `prune_weight`. Its division among context nodes
            // is still worked out; a part that falls to a node outside `F`
            // is added and entered as usual.
            for part in occasion
                .attention
                .parts
                .iter()
                .filter(|p| p.cancelled > 0.0)
            {
                let Some(fade) =
                    cancelled_context(&fades, &row.turns, *node_id, turn.number, part.step)
                else {
                    continue;
                };
                let g = part.cancelled / total * (1.0 + e);
                for (target, amount) in divide(g, &turn.context, *node_id) {
                    if !fade.context.iter().any(|entry| entry.node == target) {
                        *to_entries.entry(target).or_default() += amount;
                    }
                }
            }
        }
        // Step 5: the sum of what step 3 added enters each entry's moving
        // average as one value.
        if gain > 0.0 {
            enter(&mut strength.average, gain, config.x);
            txn.put_weight(&strength)?;
            txn.put_weight(&prune)?;
            outcome.gains.push((*node_id, gain));
        }
        for (target, amount) in &to_entries {
            // An entry that does not exist is made at 0 first.
            let mut entry = entry_or_zero(txn, *node_id, *target)?;
            entry.weight += amount;
            enter(&mut entry.average, *amount, config.x);
            txn.put_weight(&entry)?;
        }
        settle(txn, &mut node, config.x)?;

        // Step 6: valence. At most one count per element per round.
        let refs: Vec<&OccasionRecord> = occasions.iter().collect();
        if counts_for_valence(node.kind, &refs) {
            match rating {
                Some(Rating::Better) => node.v_for = node.v_for.saturating_add(1),
                Some(Rating::Worse) => node.v_against = node.v_against.saturating_add(1),
                _ => {}
            }
        }
        let marked = is_marked(env, &node, base);
        if marked && !node.marked {
            outcome.marked.push(*node_id);
        }
        node.marked = marked;

        // Step 7: salience.
        if node.kind.is_procedure_like()
            && occasions
                .iter()
                .any(|o| o.showing.kind == mem_types::ShowingKind::Called)
            && update_salience(env, &mut node)
        {
            outcome.salience.push((*node_id, node.salience));
        }
        txn.put_element_node(&node)?;
    }

    // Step 4: `s_mean` takes in the share of each measured occasion of the
    // round, taken from all its attention, cancelled or not. It is updated
    // after what attention adds and before nothing that reads it here.
    for occasions in by_node.values() {
        for occasion in occasions {
            let total = total_of(occasion);
            if total > 0.0 && occasion.attention.amount > 0.0 {
                let share = occasion.attention.amount / total;
                let count = wide.s_count as f64;
                wide.s_mean = (wide.s_mean * count + share) / (count + 1.0);
                wide.s_count = wide.s_count.saturating_add(1);
            }
        }
    }

    // Step 8: the round takes its number.
    wide.rounds_closed = wide.rounds_closed.saturating_add(1);
    match rating {
        Some(Rating::Better) => wide.rated_better = wide.rated_better.saturating_add(1),
        Some(Rating::Worse) => wide.rated_worse = wide.rated_worse.saturating_add(1),
        _ => {}
    }
    txn.put_store_wide(&wide)?;
    row.number = Some(number);
    row.rating = rating;
    row.held_rating = None;
    row.e = Some(e);
    row.closed = true;
    txn.put_round(&row)?;
    for occasions in by_node.into_values() {
        for mut occasion in occasions {
            occasion.round_no = Some(number);
            occasion.rating = rating;
            txn.put_occasion(&occasion)?;
        }
    }
    if let Some(mut session) = txn.session(&row.session)?
        && session.open_round == Some(row.id)
    {
        session.open_round = None;
        txn.put_session(&session)?;
    }
    Ok(outcome)
}
