// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Closing a turn (SPEC.md section 13).
//!
//! Steps 1 to 9 in order: reports and the unmeasured turn; attribution;
//! what counts after a fade call cancelled; the final context; each
//! occasion by the occasion table, with the two charges and the limit on a
//! charge made on a guess; cooling off; regret; the pulls on the return to
//! a quiet situation; situations attended; rests, `complied` and the
//! occasion records. An abandoned turn is closed by the same steps, except
//! that no charge is made and `insistent` is not set.
//!
//! What attention adds is not applied here: that is the round close
//! (section 14). A turn close only charges: an element called and passed
//! over, or attended below a typical act, moves toward the pruning node.

use crate::Env;
use crate::attribution::{
    attribute_turn, counts, is_called, seen_only, share_base, step_of_reply, unused,
};
use crate::averages::entry_or_zero;
use crate::context::{ClosedSituation, PointMeaning, close_situation, presence_of};
use crate::episodes;
use crate::fade::{complete_at_close, take_back_entry};
use crate::offer::drop_unshown;
use crate::pruning::regret;
use crate::responses::{FileCheck, complied, confidence_of, note_before, standing_decline};
use crate::rows;
use crate::shared;
use crate::transaction::{IdPool, bump_seq};
use mem_types::{
    BeforeWindow, Calibration, ElementNode, ElementState, ErrorCode, MemError, MemResult, NodeId,
    NodeKind, OccasionRecord, PRUNING_NODE, PointKind, Response, RoundNo, SessionRow, ShowingKind,
    StoreWide, TurnNo, TurnRow, Txn,
};
use std::collections::{BTreeMap, BTreeSet};

/// What a turn close is given besides the store.
#[derive(Clone, Debug)]
pub struct CloseInput<'a> {
    /// The turn to close.
    pub turn: TurnNo,
    /// The closing context, prepared before the transaction (section 7.4).
    pub meaning: &'a PointMeaning,
    /// Whether the turn is closed as abandoned (section 22.1, rule 9).
    pub abandoned: bool,
    /// Whether the turn is closed by the opening of the session's next
    /// turn on a new input (section 32.1, `cut_in`).
    pub cut_in: bool,
    /// What the closing client found for each `file_contains` check, by
    /// element.
    pub file_checks: BTreeMap<NodeId, FileCheck>,
}

/// What a turn close did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CloseOutcome {
    /// Whether the turn was measured (section 11, "Unmeasured").
    pub measured: bool,
    /// The elements attended in the turn, in the order their occasions were
    /// opened.
    pub attended: Vec<NodeId>,
    /// The elements passed over, in that order.
    pub passed_over: Vec<NodeId>,
    /// What each charge added to `prune_weight`.
    pub charged: Vec<(NodeId, f64)>,
    /// The elements that cooled off.
    pub cooled: Vec<NodeId>,
    /// The traces restored by a regret.
    pub regrets: Vec<NodeId>,
    /// The pull each element got on the return to a quiet situation.
    pub pulled: Vec<(NodeId, f64)>,
    /// The situation reused or created (section 7.4).
    pub situation: Option<ClosedSituation>,
    /// How many occasions of unconfirmed points were dropped.
    pub dropped: usize,
    /// Whether the turn's round now holds `N_ROUND` turns.
    pub round_complete: bool,
    /// The supposed ties met in the turn (section 14.2): the element,
    /// the situation, and whether the tie was kept.
    pub supposed_met: Vec<(NodeId, NodeId, bool)>,
}

/// Whether two elements are neighbours: their meaning vectors are at least
/// `NEAR_ALIKE` near (section 16).
fn are_neighbours(
    txn: &dyn Txn,
    env: &Env<'_>,
    calibration: Option<&Calibration>,
    a: NodeId,
    b: NodeId,
) -> MemResult<bool> {
    let Some(calibration) = calibration else {
        return Ok(false);
    };
    let (Some(va), Some(vb)) = (txn.element_vector(a)?, txn.element_vector(b)?) else {
        return Ok(false);
    };
    Ok(env.meaning.near(calibration, &va, &vb) >= env.config.near_alike)
}

/// Sets the four counters to 0.
fn clear_counters(node: &mut ElementNode) {
    node.unanswered = 0;
    node.unanswered_c = 0.0;
    node.unanswered_top = 0.0;
    node.miss_run = 0;
}

/// What an attended occasion sets on the element besides the counters
/// (section 13, after the occasion table).
pub(crate) fn mark_attended(
    node: &mut ElementNode,
    now: RoundNo,
    showing: ShowingKind,
    unused: bool,
) {
    if node.before_window.is_none() {
        node.before_window = Some(BeforeWindow {
            last_attended: node.last_attended,
            recent_from: node.recent_from,
            unseen: node.unseen,
        });
    }
    node.last_attended = Some(now);
    if showing != ShowingKind::Recent {
        // Set aside, or seen and not used, it is not among what the work
        // was lately about: it is not shown again for that alone
        // (section 8).
        if !unused {
            node.recent_from = now;
        }
        node.unseen = false;
    }
    node.insistent = false;
    if node.state == ElementState::Standing {
        node.state = ElementState::Active;
    }
}

/// Adds a charge to `prune_weight` (section 13, "A guess is charged only so
/// far"): for an element whose strength is above `S0`, a charge with `c <
/// 1` does not raise `prune_weight` above `F_WORK × H`. Gives what was
/// added.
pub(crate) fn charge(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    h: f64,
    node: NodeId,
    amount: f64,
    c: f64,
) -> MemResult<f64> {
    if amount.is_nan() || amount <= 0.0 {
        return Ok(0.0);
    }
    let mut prune = entry_or_zero(txn, node, PRUNING_NODE)?;
    let mut after = prune.weight + amount;
    if c < 1.0 && rows::strength(txn, node)? > env.config.s0 {
        after = after.min(rows::work_line(env.config, h).max(prune.weight));
    }
    let added = after - prune.weight;
    if added > 0.0 {
        // The limit was worked out on the effective value in the view; the
        // change that results is then shared (section 31.6).
        match shared::books_of(txn, node)? {
            Some(books) => books.prune(txn, added)?,
            None => {
                prune.weight = after;
                txn.put_weight(&prune)?;
            }
        }
    }
    Ok(added.max(0.0))
}

/// Cooling off (section 13). Only live elements cool off, when `unanswered
/// >= R_MAX`. Gives whether the element cooled off.
fn cool_off(env: &Env<'_>, node: &mut ElementNode, now: RoundNo) -> bool {
    let config = env.config;
    if !node.state.is_live() || node.unanswered < config.r_max {
        return false;
    }
    if node.kind.is_procedure_like() && node.salience < 2 && node.miss_run > 0 {
        // Made more noticeable before it is rested.
        node.salience += 1;
        node.sal_n = 0;
        node.sal_seen.clear();
        clear_counters(node);
        return true;
    }
    node.flagged = true;
    node.flag_strength = node.unanswered_c / node.unanswered as f64;
    node.cooled_n = node.cooled_n.saturating_add(1);
    if node.state == ElementState::Active {
        node.state = ElementState::Leased;
        node.lease_until = Some(RoundNo(now.get().saturating_add(config.lease)));
        node.lease_trigger = None;
        node.lease_c = Some(node.unanswered_top);
    }
    clear_counters(node);
    true
}

/// The index of the first action at or after the showing of an occasion.
fn shown_before_action(txn: &dyn Txn, turn: &TurnRow, occasion: &OccasionRecord) -> MemResult<u32> {
    let actions = txn.actions_of_turn(turn.number)?;
    let past_all = u32::try_from(actions.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    if let Some(point) = occasion.point {
        let Some(record) = txn.point(point)? else {
            return Ok(1);
        };
        return Ok(match (record.kind, record.action) {
            (PointKind::Action, Some(index)) => index,
            (PointKind::Prompt, _) => 1,
            // The first action whose own point came after this one.
            _ => actions
                .iter()
                .find(|action| action.point.is_some_and(|p| p > point))
                .map_or(past_all, |action| action.index),
        });
    }
    let Some(step) = occasion.opened_step else {
        return Ok(1);
    };
    Ok(actions
        .iter()
        .find(|action| step_of_reply(turn.first_reply, action.reply).is_some_and(|at| at >= step))
        .map_or(past_all, |action| action.index))
}

/// Ends the rests of step 9: a rest ends when the session's turn count has
/// reached `rest_until`, and for no other reason. A turn in which the
/// element was not called does not end it, and neither does the end of the
/// session, which may be taken up again under the same id.
fn end_rests(txn: &mut dyn Txn, session: &SessionRow) -> MemResult<()> {
    for rest in txn.rests_of_session(&session.id)? {
        if session.turn_count >= rest.rest_until {
            txn.delete_rest(rest.node, &session.id)?;
        }
    }
    Ok(())
}

/// Closes a turn (section 13, steps 1 to 9), as one transaction's worth of
/// work. The last attention report must have been taken in already. A turn
/// that is not open is refused.
pub fn close_turn(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    input: &CloseInput<'_>,
) -> MemResult<CloseOutcome> {
    let config = env.config;
    let mut turn = txn
        .turn(input.turn)?
        .filter(|turn| turn.open)
        .ok_or_else(|| {
            MemError::refused(
                ErrorCode::BadArgument,
                format!("turn {} is not open", input.turn.get()),
            )
        })?;
    let mut wide: StoreWide = bump_seq(txn, config)?;
    let now = wide.now();
    // A turn with no words of the user's own is held against what a usual
    // turn of its seat takes, as that stood before this turn (section 11,
    // "Share").
    turn.usual_thinking = (turn.unspoken && wide.spoken_count > 0).then_some(wide.spoken_mean);
    let mut session = txn.session(&turn.session)?.unwrap_or_else(|| SessionRow {
        id: turn.session.clone(),
        ..SessionRow::default()
    });

    // Step 1: reports. Occasions of a point never confirmed shown are
    // dropped; the report stored is attributed (steps 2 and 3).
    let mut outcome = CloseOutcome {
        dropped: drop_unshown(txn, turn.number, None, None)?,
        ..CloseOutcome::default()
    };
    turn.dropped = turn
        .dropped
        .saturating_add(u32::try_from(outcome.dropped).unwrap_or(u32::MAX));
    attribute_turn(txn, env, ids, &mut turn)?;
    complete_at_close(txn, env, &mut turn)?;
    let mut occasions = txn.occasions_of_turn(turn.number)?;
    occasions.sort_by_key(|o| o.id);
    // An element offered for an answer that got none (section 9.3). One
    // shown for recall needs none, and an abandoned turn says nothing.
    let lapsed = !input.abandoned
        && occasions
            .iter()
            .any(|o| is_called(o) && o.response.is_none() && !o.released);
    outcome.measured = turn.measured;
    let total = share_base(&turn);
    let any_measured = occasions.iter().any(|o| o.attention.amount > 0.0);
    let calibration = if input.meaning.failed {
        None
    } else {
        rows::calibration_in_use(txn, env, &wide)?
    };
    let s_mean = wide.s_mean;

    if turn.measured {
        // Step 4: the final context. Triggers that fired and elements in
        // hand are in it already; the situation is reused or created.
        if any_measured {
            outcome.situation = close_situation(
                txn,
                env,
                ids,
                calibration.as_ref(),
                &wide,
                input.meaning,
                now,
                &mut turn.context,
            )?;
            if let Some(closed) = outcome.situation
                && closed.created
            {
                turn.created_situation = Some(closed.node);
            }
        }
        // A situation reused at the close that was not among those present
        // is a return too, if it was quiet.
        let mut returned: Vec<NodeId> = Vec::new();
        for entry in turn
            .context
            .iter()
            .filter(|e| e.kind == NodeKind::Situation)
        {
            if Some(entry.node) == turn.created_situation {
                continue;
            }
            let is_quiet = if let Some(situation) = txn.situation(entry.node)? {
                now.get().saturating_sub(situation.last_attended.get()) >= config.rescue_quiet
            } else {
                false
            };
            if is_quiet {
                returned.push(entry.node);
            }
        }

        // Step 5: each occasion, in the order opened.
        let called_and_measured: Vec<NodeId> = occasions
            .iter()
            .filter(|o| is_called(o) && o.attention.amount > 0.0)
            .map(|o| o.node)
            .collect();
        let mut traces_attended: Vec<NodeId> = Vec::new();
        for occasion in &mut occasions {
            let Some(mut node) = txn.element_node(occasion.node)? else {
                continue;
            };
            let counting = counts(occasion);
            let attended = counting > 0.0;
            let share = if total > 0.0 { counting / total } else { 0.0 };
            occasion.share = Some(share);
            let trace = rows::is_trace(&node);
            let standing = node.state == ElementState::Standing;
            let called = is_called(occasion);
            let c = occasion.showing.c;
            let mut is_miss = false;
            if node.merged_into.is_some() {
                // Merged away in the turn: nothing is charged, counted,
                // marked or written for it. What it held went to the
                // element kept, and so does what was measured on it, at
                // the round close (section 32.4).
                continue;
            }
            if occasion.attention.amount > 0.0 && !attended {
                // All of its attention was cancelled by a fade call: neither
                // attended nor passed over.
            } else if attended {
                if called && c > 0.0 && !standing && !trace && !input.abandoned {
                    let strength = rows::strength(txn, node.node)?;
                    let amount = c * (s_mean - share).max(0.0) / (1.0 + strength);
                    let added = charge(txn, env, wide.h, node.node, amount, c)?;
                    if added > 0.0 {
                        outcome.charged.push((node.node, added));
                    }
                }
                clear_counters(&mut node);
                mark_attended(&mut node, now, occasion.showing.kind, unused(occasion));
                outcome.attended.push(node.node);
                if trace {
                    traces_attended.push(node.node);
                }
            } else if !called || standing || trace {
                // `recent` or `fetched`, or a standing element or a trace:
                // no change.
            } else if !input.abandoned {
                // Passed over.
                let strength = rows::strength(txn, node.node)?;
                let amount = c * s_mean / (1.0 + strength);
                let added = charge(txn, env, wide.h, node.node, amount, c)?;
                if added > 0.0 {
                    outcome.charged.push((node.node, added));
                }
                if node.kind.is_procedure_like() {
                    let mut replaced = false;
                    for other in &called_and_measured {
                        if *other == node.node {
                            continue;
                        }
                        let other_kind = txn.element_node(*other)?.map(|row| row.kind);
                        if other_kind.is_some_and(|kind| kind.is_procedure_like())
                            && are_neighbours(txn, env, calibration.as_ref(), node.node, *other)?
                        {
                            replaced = true;
                            break;
                        }
                    }
                    let before = note_before(txn, &node, occasion.id)?;
                    is_miss = !replaced && !standing_decline(occasion, before.as_deref());
                }
                node.unanswered = node.unanswered.saturating_add(1);
                node.unanswered_c += c;
                node.unanswered_top = node.unanswered_top.max(c);
                if is_miss {
                    node.miss_run = node.miss_run.saturating_add(1);
                }
                if occasion.response.is_none() && !occasion.released {
                    node.insistent = true;
                }
                outcome.passed_over.push(node.node);
            }
            if called && node.kind.is_procedure_like() && !input.abandoned {
                node.sal_n = node.sal_n.saturating_add(1);
                node.sal_seen.push(is_miss);
                let keep = usize::try_from(config.sal_win).unwrap_or(usize::MAX);
                if node.sal_seen.len() > keep {
                    let extra = node.sal_seen.len() - keep;
                    node.sal_seen.drain(..extra);
                }
            }
            if cool_off(env, &mut node, now) {
                outcome.cooled.push(node.node);
            }
            txn.put_element_node(&node)?;
        }

        // Step 6: regret, in the order the traces' occasions were opened.
        for trace in traces_attended {
            if let Some(mut node) = txn.element_node(trace)? {
                regret(txn, config, &mut wide, &mut node)?;
                txn.put_element_node(&node)?;
                outcome.regrets.push(trace);
            }
        }

        // Step 7: pulls on the return to a quiet situation.
        if any_measured && !returned.is_empty() {
            let in_turn: BTreeSet<NodeId> = occasions.iter().map(|o| o.node).collect();
            let mut due: BTreeMap<NodeId, f64> = BTreeMap::new();
            for situation in &returned {
                let presence = presence_of(&turn.context, *situation).unwrap_or(0.0);
                for entry in txn.weights_to(*situation)? {
                    if entry.weight <= 0.0 || in_turn.contains(&entry.owner) {
                        continue;
                    }
                    let fall = (config.e_pulse * s_mean).min(presence * entry.weight);
                    let largest = due.entry(entry.owner).or_insert(0.0);
                    *largest = largest.max(fall);
                }
            }
            for (owner, fall) in due {
                let Some(mut node) = txn.element_node(owner)? else {
                    continue;
                };
                if !node.state.is_live() {
                    continue;
                }
                let mut prune = entry_or_zero(txn, owner, PRUNING_NODE)?;
                // A pull never takes `prune_weight` below 0.
                let fell = fall.min(prune.weight.max(0.0));
                if fell.is_nan() || fell <= 0.0 {
                    continue;
                }
                match shared::books(txn, &node) {
                    Some(books) => books.pull(txn, fell)?,
                    None => {
                        prune.weight -= fell;
                        txn.put_weight(&prune)?;
                        // A pull is not attention: it is left out of `away`.
                        node.settle_base -= fell;
                    }
                }
                txn.put_element_node(&node)?;
                outcome.pulled.push((owner, fell));
            }
        }

        // Step 8: situations attended.
        if any_measured {
            for entry in turn
                .context
                .iter()
                .filter(|e| e.kind == NodeKind::Situation)
            {
                if let Some(mut situation) = txn.situation(entry.node)?
                    && situation.last_attended != now
                {
                    situation.last_attended = now;
                    txn.put_situation(&situation)?;
                }
            }
        }
    }

    // Section 14.2, "Met and not so": an element tied to a situation by
    // an example, answered in a turn where that situation is present, has
    // met it. Answered as bearing on the work, the tie is one like any
    // other from here. Answered `not_applicable` there too, the example
    // was wrong, and what it added to the entry is taken back.
    let situations: BTreeSet<NodeId> = turn
        .context
        .iter()
        .filter(|entry| entry.kind == NodeKind::Situation)
        .map(|entry| entry.node)
        .collect();
    if !situations.is_empty() {
        for occasion in &occasions {
            // Seen and no more, it is neither: the supposition stands.
            if seen_only(occasion) {
                continue;
            }
            let kept = match occasion.response {
                Some(Response::NotApplicable) => false,
                Some(
                    Response::Used | Response::Followed | Response::Adapted | Response::Declined,
                ) => true,
                _ => continue,
            };
            let Some(mut node) = txn.element_node(occasion.node)? else {
                continue;
            };
            if !node.state.is_live() || !node.supposed.iter().any(|s| situations.contains(s)) {
                continue;
            }
            let met: Vec<NodeId> = node
                .supposed
                .iter()
                .copied()
                .filter(|s| situations.contains(s))
                .collect();
            for situation in &met {
                if !kept {
                    take_back_entry(txn, &node, *situation)?;
                }
                outcome.supposed_met.push((node.node, *situation, kept));
            }
            // The entry may have been written through the view: read the
            // row again before it is put back.
            node = txn.element_node(occasion.node)?.unwrap_or(node);
            node.supposed.retain(|s| !met.contains(s));
            txn.put_element_node(&node)?;
        }
    }

    // Step 9: rests, `complied`, and the occasion records.
    end_rests(txn, &session)?;
    let actions = txn.actions_of_turn(turn.number)?;
    for mut occasion in occasions {
        if let Some(node) = txn.element_node(occasion.node)?
            && node.kind.is_procedure_like()
            && let Some(version) = txn.element_version(occasion.element)?
        {
            let from = shown_before_action(txn, &turn, &occasion)?;
            let (result, governed) = complied(
                txn,
                env,
                &version,
                &occasion,
                from,
                &actions,
                session.working_folder.as_deref(),
                input
                    .file_checks
                    .get(&occasion.node)
                    .copied()
                    .unwrap_or_default(),
            )?;
            occasion.complied = result;
            occasion.confidence = confidence_of(result);
            occasion.action_ref = governed;
        }
        occasion.method = turn.method.clone();
        occasion.provisional = None;
        occasion.closed = true;
        txn.put_occasion(&occasion)?;
    }
    // Counted for `mem stats`: the share of turns that were unmeasured.
    count_one(txn, META_TURNS_CLOSED)?;
    if !turn.measured {
        count_one(txn, META_TURNS_UNMEASURED)?;
    }
    turn.open = false;
    turn.abandoned = input.abandoned;
    // The marks of section 32.1. None changes a weight.
    episodes::mark_at_close(txn, &mut wide, &mut turn, input.cut_in)?;
    txn.put_turn(&turn)?;
    if session.open_turn == Some(turn.number) {
        session.open_turn = None;
    }
    // An element offered for an answer and left with none (section 9.3):
    // at the `TOLD_AGAIN`th such turn since the session was told in full
    // how to answer, it is told in full again.
    if lapsed {
        session.heard.missed = session.heard.missed.saturating_add(1);
        if session.heard.missed >= config.told_again {
            session.told = false;
        }
    }
    txn.put_session(&session)?;
    txn.put_store_wide(&wide)?;
    if let Some(mut round) = txn.round(turn.round)? {
        round.total_thinking = round.total_thinking.saturating_add(turn.total_thinking);
        outcome.round_complete = round.counted() >= config.n_round;
        txn.put_round(&round)?;
    }
    Ok(outcome)
}

/// The meta key of the count of turns closed.
pub const META_TURNS_CLOSED: &str = "turns-closed";
/// The meta key of the count of turns closed unmeasured.
pub const META_TURNS_UNMEASURED: &str = "turns-unmeasured";

/// A count kept in a meta row, 0 where there is none.
pub fn count_of(txn: &dyn Txn, key: &str) -> MemResult<u64> {
    Ok(txn
        .meta(key)?
        .and_then(|text| text.parse().ok())
        .unwrap_or(0))
}

fn count_one(txn: &mut dyn Txn, key: &str) -> MemResult<()> {
    let count = count_of(txn, key)?.saturating_add(1);
    txn.put_meta(key, &count.to_string())?;
    Ok(())
}
