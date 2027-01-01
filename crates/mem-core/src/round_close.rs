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
use crate::attribution::{counts, set_aside, share_base, unused};
use crate::averages::{enter, entry_or_zero, lower, settle};
use crate::context::make_present;
use crate::fade::fades_of_turns;
use crate::rows;
use crate::shared;
use crate::transaction::bump_seq;
use mem_types::{
    ContextEntry, ElementKind, ElementNode, ErrorCode, FadeRecord, MemError, MemResult, NodeId,
    NodeKind, OccasionRecord, PRUNING_NODE, Rating, Response, RoundId, RoundNo, ScopeId, StoreWide,
    TurnNo, TurnRow, Txn, ViewWide,
};
use std::collections::{BTreeMap, BTreeSet};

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
    /// What a judgment of `not_applicable` took off an entry (section
    /// 14.2): the element, the node the entry points at, and the amount.
    pub lowered: Vec<(NodeId, NodeId, f64)>,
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
        let Some(mut turn) = txn.turn(*number)? else {
            continue;
        };
        // An element merged away since the turn is the one it was merged
        // into: what attention adds goes to no dead node (section 32.4).
        turn.context = rows::kept_context(txn, &turn.context)?;
        let mut occasions = txn.occasions_of_turn(*number)?;
        occasions.sort_by_key(|o| o.id);
        for occasion in occasions {
            // What was measured on an element merged away during the round
            // is the kept element's: a merge loses no attention (section
            // 32.6, rule 33).
            by_node
                .entry(rows::kept_node(txn, occasion.node)?)
                .or_default()
                .push(occasion);
        }
        turns.insert(*number, turn);
    }
    let fades = fades_of_turns(txn, &row.turns)?;
    let total_of = |occasion: &OccasionRecord| -> f64 {
        occasion
            .turn
            .and_then(|turn| turns.get(&turn))
            .filter(|turn| turn.measured)
            .map_or(0.0, share_base)
    };
    // The context each turn's attention is divided among, by the answers
    // as they stand now: an element answered `not_applicable` in a turn
    // is no part of that turn's context, and one whose answer was changed
    // from that on looking back is part of it again (sections 7.3 and
    // 14.1).
    let mut contexts: BTreeMap<TurnNo, Vec<ContextEntry>> = BTreeMap::new();
    for (number, turn) in &turns {
        // In order of node, each node once: a merge since the turn may
        // have given two entries one node.
        let mut context = Vec::new();
        for entry in &turn.context {
            make_present(&mut context, entry.node, entry.kind, entry.presence);
        }
        contexts.insert(*number, context);
    }
    // Where an element was answered `not_applicable`, and where it was
    // attended with another answer or none. After a merge one element may
    // have both in a turn: it then bore on the work there. An occasion
    // opened by looking back is thought about another turn, and puts the
    // element in neither.
    let mut said_aside: BTreeSet<(TurnNo, NodeId)> = BTreeSet::new();
    let mut bearing: BTreeSet<(TurnNo, NodeId)> = BTreeSet::new();
    for (node_id, occasions) in &by_node {
        for occasion in occasions {
            let Some(turn) = occasion.turn else {
                continue;
            };
            if unused(occasion) {
                said_aside.insert((turn, *node_id));
            } else if occasion.attention.amount > 0.0 && occasion.context_of.is_none() {
                bearing.insert((turn, *node_id));
            }
        }
    }
    let aside: BTreeSet<(TurnNo, NodeId)> = said_aside.difference(&bearing).copied().collect();
    for (turn, node_id) in &aside {
        if let Some(context) = contexts.get_mut(turn) {
            context.retain(|entry| entry.node != *node_id || entry.kind != NodeKind::Element);
        }
    }
    for (turn, node_id) in &bearing {
        if let Some(context) = contexts.get_mut(turn) {
            make_present(context, *node_id, NodeKind::Element, 1.0);
        }
    }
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
            // What the attention adds to other entries goes to the
            // context of the occasion's turn; for an occasion opened by
            // looking back at an answer, to the context of the turn of
            // that answer. Attention to an element answered
            // `not_applicable` there adds to no other entry: the element
            // itself is remembered, and nothing ties it to work it had
            // no bearing on.
            let judged = occasion
                .context_of
                .filter(|judged| contexts.contains_key(judged));
            let of_turn = judged.unwrap_or(turn.number);
            let tied_to_nothing = match judged {
                Some(judged) => aside.contains(&(judged, *node_id)),
                None => unused(occasion),
            };
            let no_context = Vec::new();
            let context = if tied_to_nothing {
                &no_context
            } else {
                contexts.get(&of_turn).unwrap_or(&no_context)
            };
            let counting = counts(occasion);
            if counting > 0.0 {
                let g = counting / total * (1.0 + e);
                strength.weight += g;
                prune.weight -= g;
                gain += g;
                for (target, part) in divide(g, context, *node_id) {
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
                for (target, amount) in divide(g, context, *node_id) {
                    if !fade.context.iter().any(|entry| entry.node == target) {
                        *to_entries.entry(target).or_default() += amount;
                    }
                }
            }
        }
        // Section 14.2: what a judgment of `not_applicable` teaches. The
        // thought of the step that gave the judgment is taken off the
        // entries toward the context of the turn judged, divided as step
        // 3 divides, and added to the entry toward the situation the
        // example stands for. The element itself is remembered by that
        // thought as by any other, above.
        let mut from_entries: BTreeMap<NodeId, f64> = BTreeMap::new();
        for occasion in occasions {
            if !occasion.judged || !set_aside(occasion) {
                continue;
            }
            let (Some(at), Some(of_turn)) = (occasion.judged_at, occasion.turn) else {
                continue;
            };
            // After a merge the element may have borne on the work of
            // that turn by another answer: nothing is taken off then.
            if !aside.contains(&(of_turn, *node_id)) {
                continue;
            }
            let Some(judging) = turns.get(&at.turn).filter(|turn| turn.measured) else {
                continue;
            };
            let total = share_base(judging);
            if total.is_nan() || total <= 0.0 {
                continue;
            }
            let thought: f64 = occasions
                .iter()
                .filter(|held| held.turn == Some(at.turn))
                .flat_map(|held| held.attention.parts.iter())
                .filter(|part| part.step == at.step)
                .map(|part| (part.amount - part.cancelled).max(0.0))
                .sum();
            // One step may have judged two answers of the element.
            let sharing = occasions
                .iter()
                .filter(|held| held.judged && set_aside(held) && held.judged_at == Some(at))
                .count()
                .max(1);
            let g = thought / total * (1.0 + e) / sharing as f64;
            if g.is_nan() || g <= 0.0 {
                continue;
            }
            if let Some(context) = contexts.get(&of_turn) {
                for (target, part) in divide(g, context, *node_id) {
                    *from_entries.entry(target).or_default() += part;
                }
            }
            if let Some(situation) = occasion.toward {
                *to_entries.entry(situation).or_default() += g;
            }
        }
        // Step 5: the sum of what step 3 added enters each entry's moving
        // average as one value.
        // In a seat other than the root every change is shared among the
        // loaded scopes that see the element (section 31.8).
        let books = shared::books(txn, &node);
        if gain > 0.0 {
            match &books {
                Some(books) => {
                    books.gain(txn, *node_id, gain, config.x)?;
                    books.prune(txn, -gain)?;
                }
                None => {
                    enter(&mut strength.average, gain, config.x);
                    txn.put_weight(&strength)?;
                    txn.put_weight(&prune)?;
                }
            }
            outcome.gains.push((*node_id, gain));
        }
        for (target, amount) in &from_entries {
            let taken = match &books {
                Some(books) => books.lower(txn, *target, *amount)?,
                None => match txn.weight(*node_id, *target)? {
                    Some(mut entry) => {
                        let taken = lower(&mut entry, *amount);
                        if taken > 0.0 {
                            txn.put_weight(&entry)?;
                        }
                        taken
                    }
                    None => 0.0,
                },
            };
            if taken > 0.0 {
                outcome.lowered.push((*node_id, *target, taken));
            }
        }
        for (target, amount) in &to_entries {
            match &books {
                Some(books) => books.gain(txn, *target, *amount, config.x)?,
                None => {
                    // An entry that does not exist is made at 0 first.
                    let mut entry = entry_or_zero(txn, *node_id, *target)?;
                    entry.weight += amount;
                    enter(&mut entry.average, *amount, config.x);
                    txn.put_weight(&entry)?;
                }
            }
        }
        match &books {
            Some(books) => books.settle(txn, config.x)?,
            None => settle(txn, &mut node, config.x)?,
        }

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
    // With it, in a seat other than the root, `drawn` takes the same share
    // for the scope the element lives in (section 31.8).
    let seat = txn
        .view()
        .map(|view| view.seat)
        .filter(|seat| !seat.is_root());
    let mut drawn: BTreeMap<ScopeId, f64> = BTreeMap::new();
    for (node_id, occasions) in &by_node {
        for occasion in occasions {
            let total = total_of(occasion);
            if total > 0.0 && occasion.attention.amount > 0.0 {
                let share = occasion.attention.amount / total;
                let count = wide.s_count as f64;
                wide.s_mean = (wide.s_mean * count + share) / (count + 1.0);
                wide.s_count = wide.s_count.saturating_add(1);
                if seat.is_some()
                    && let Some(element) = txn.unviewed().element_node(*node_id)?
                {
                    *drawn.entry(element.scope).or_default() += share;
                }
            }
        }
    }
    if let Some(seat) = seat
        && !drawn.is_empty()
    {
        let raw = txn.unviewed_mut();
        let mut held = raw.view_wide(seat)?.unwrap_or(ViewWide {
            seat,
            ..ViewWide::default()
        });
        for (scope, share) in drawn {
            *held.drawn.entry(scope).or_default() += share;
        }
        raw.put_view_wide(&held)?;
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
    // The judgments of section 14.1 that took no measured thought: each
    // answer judged whose element has an occasion a judgment opened, in a
    // measured turn, with no attention.
    let unthought = by_node
        .values()
        .map(|occasions| {
            let judging_unthought = occasions.iter().any(|occasion| {
                occasion.context_of.is_some()
                    && occasion.attention.amount <= 0.0
                    && occasion
                        .turn
                        .and_then(|turn| turns.get(&turn))
                        .is_some_and(|turn| turn.measured)
            });
            if judging_unthought {
                occasions.iter().filter(|occasion| occasion.judged).count()
            } else {
                0
            }
        })
        .sum::<usize>();
    row.answers_unthought = u32::try_from(unthought).unwrap_or(u32::MAX);
    txn.put_round(&row)?;
    // The mark `rated` of each turn of the round (section 32.1).
    crate::episodes::mark_rated(txn, &row.turns, rating, e)?;
    for occasions in by_node.into_values() {
        for mut occasion in occasions {
            occasion.round_no = Some(number);
            occasion.rating = rating;
            txn.put_occasion(&occasion)?;
        }
    }
    if let Some(mut session) = txn.session(&row.session)? {
        let mut changed = false;
        if session.open_round == Some(row.id) {
            session.open_round = None;
            changed = true;
        }
        // A round that was asked for a rating and closed with none
        // (section 14): at the `TOLD_AGAIN`th since the question was last
        // printed in full, it is printed in full again, and so is the
        // instruction on looking back.
        if row.rate_asked {
            let mut heard = session.heard;
            if rating.is_some() {
                heard.unrated = 0;
            } else {
                heard.unrated = heard.unrated.saturating_add(1);
                if heard.unrated >= config.told_again {
                    heard.rate = false;
                    heard.look = false;
                    heard.unrated = 0;
                }
            }
            if heard != session.heard {
                session.heard = heard;
                changed = true;
            }
        }
        if changed {
            txn.put_session(&session)?;
        }
    }
    Ok(outcome)
}
