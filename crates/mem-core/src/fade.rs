// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The fade tool (SPEC.md section 15, "`mem_fade(id)`" to the end, and
//! section 20.2).
//!
//! A manual tool, callable by the model on one live element. It is an undo
//! of the attention weight applied to that element during the window its
//! moving averages hold, and nothing more: it moves `prune_weight` back
//! toward the pruning node by what attention had taken off, takes back the
//! strength attention had added, and takes back what attention had added to
//! the entries toward the nodes of the current context, and of the work the
//! element was set aside in since it last bore on any. It also cancels the
//! element's attention in the open round up to the step of the call, and
//! the element rests as one set aside does.
//!
//! There is no clamp at the pruning threshold, and the call never takes
//! back more than attention has added since the averages were last emptied.
//! The idea is not to erase the old item but to let the better choice come
//! before it.

use crate::Env;
use crate::attribution::{attribute_pass, attribute_turn, note_pass_fade, unused};
use crate::averages::{entry_or_zero, settle_in_place, window};
use crate::records::open_fetched;
use crate::rows;
use crate::shared;
use crate::transaction::{IdPool, bump_seq};
use mem_types::{
    ContextEntry, ElementNode, ErrorCode, ExposureDetail, ExposureId, ExposureRecord, FadeRecord,
    FadeTaken, IdKind, MemError, MemResult, MovingAverage, NodeId, NodeKind, PRUNING_NODE, PassRow,
    ReportsSetting, RestRow, RoundNo, SessionId, TurnNo, TurnRow, Txn,
};

/// What a fade call did: the record it leaves as exposure.
#[derive(Clone, Debug, PartialEq)]
pub struct FadeOutcome {
    /// The exposure record written.
    pub exposure: ExposureId,
    /// `F`, step `k` and every amount taken.
    pub record: FadeRecord,
}

/// Steps 3 to 8 of the call on the rows of one element (section 15):
/// settle; back toward the pruning node by `away.avg × away.n`; strength
/// down by `gain.avg × gain.n`, not below 0; each entry toward a node of
/// `F` down by its own window, not below 0; those averages emptied;
/// recency put back. Gives the amounts taken.
fn undo_window(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    node: &mut ElementNode,
    now: RoundNo,
    f: &[ContextEntry],
) -> MemResult<(f64, f64, Vec<FadeTaken>)> {
    let config = env.config;
    let (prune_added, strength_taken, entries_taken, gain_passed) = match shared::books(txn, node) {
        // Account by account: each scope gets back what this seat put
        // there during the window, and nothing more (section 31.6).
        Some(books) => {
            let undone = books.undo_window(txn, f, config.x)?;
            (
                undone.prune_added,
                undone.strength_taken,
                undone.entries_taken,
                undone.gain_passed,
            )
        }
        None => undo_in_root(txn, env, node, f)?,
    };
    // 8. Recency.
    node.insistent = false;
    match node.before_window.take() {
        Some(before) if !gain_passed => {
            // The window still held everything since it was taken.
            node.last_attended = before.last_attended;
            node.recent_from = before.recent_from;
            node.unseen = before.unseen;
        }
        _ => {
            let not_recent = RoundNo(now.get().saturating_sub(config.recent.saturating_add(1)));
            node.recent_from = node.recent_from.min(not_recent);
        }
    }
    Ok((prune_added, strength_taken, entries_taken))
}

/// Steps 3 to 7 on the row of section 5.3, as the root seat keeps it.
fn undo_in_root(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    node: &mut ElementNode,
    f: &[ContextEntry],
) -> MemResult<(f64, f64, Vec<FadeTaken>, bool)> {
    let config = env.config;
    // 3. Settle.
    let mut prune = entry_or_zero(txn, node.node, PRUNING_NODE)?;
    settle_in_place(&mut prune, node, config.x);
    // 4. Toward the pruning node: back by what attention had taken off.
    let prune_added = window(&prune.average);
    prune.weight += prune_added;
    // 5. Strength.
    let mut strength = entry_or_zero(txn, node.node, node.node)?;
    let gain_passed = strength.average.passed;
    let strength_taken = window(&strength.average).min(strength.weight.max(0.0));
    strength.weight -= strength_taken;
    // 6. The current context.
    let mut entries_taken = Vec::new();
    for present in f {
        if present.node == node.node || present.node == PRUNING_NODE {
            continue;
        }
        let Some(mut entry) = txn.weight(node.node, present.node)? else {
            continue;
        };
        let amount = window(&entry.average).min(entry.weight.max(0.0));
        entry.weight -= amount;
        // 7. The average of every entry used in step 6 is emptied.
        entry.average = MovingAverage::default();
        txn.put_weight(&entry)?;
        entries_taken.push(FadeTaken {
            target: present.node,
            amount,
        });
    }
    // 7. `away` and `gain` are emptied; `settle_base = prune_weight`.
    prune.average = MovingAverage::default();
    strength.average = MovingAverage::default();
    txn.put_weight(&prune)?;
    txn.put_weight(&strength)?;
    node.settle_base = prune.weight;
    Ok((prune_added, strength_taken, entries_taken, gain_passed))
}

/// Takes back what attention added to one entry of an element during the
/// window its average holds, not below 0, and empties that average: step
/// 6 of a fade call, for one entry (section 14.2, "Met and not so").
/// Gives what was taken.
pub fn take_back_entry(txn: &mut dyn Txn, node: &ElementNode, target: NodeId) -> MemResult<f64> {
    if let Some(books) = shared::books(txn, node) {
        return Ok(books.undo_entry(txn, target)?.unwrap_or(0.0));
    }
    let Some(mut entry) = txn.weight(node.node, target)? else {
        return Ok(0.0);
    };
    let amount = window(&entry.average).min(entry.weight.max(0.0));
    entry.weight -= amount;
    entry.average = MovingAverage::default();
    txn.put_weight(&entry)?;
    Ok(amount)
}

/// The rules a fade call is made under now, as its record keeps them
/// (section 33.2): it also takes back from the entries toward the work the
/// element was set aside in, gives a rest and keeps the run.
pub const FADE_RULE: u8 = 1;

/// The nodes of the work the element was set aside in (section 15, step
/// 6): the nodes present when it was shown, at each answer of the run that
/// led here. The run is the answers of this seat that say the element was
/// not used, from the latest back to the last answer that said it was;
/// an answer given in an idle review is no part of it. Nodes of `f`, the
/// element itself and the pruning node are left out: the call has dealt
/// with those.
fn aside_nodes(txn: &dyn Txn, row: &ElementNode, f: &[ContextEntry]) -> MemResult<Vec<NodeId>> {
    let seat = rows::seat(txn);
    let mut answers: Vec<_> = txn
        .occasions_of_node(row.node)?
        .into_iter()
        .filter(|o| o.seat == seat && o.pass.is_none() && o.response.is_some())
        .collect();
    answers.sort_by_key(|o| std::cmp::Reverse(o.id));
    let mut nodes: Vec<NodeId> = Vec::new();
    for answer in answers.iter().take_while(|o| unused(o)) {
        for entry in &answer.showing.context {
            let dealt = entry.node == row.node
                || entry.node == PRUNING_NODE
                || f.iter().any(|present| present.node == entry.node);
            if !dealt && !nodes.contains(&entry.node) {
                nodes.push(entry.node);
            }
        }
    }
    nodes.sort_unstable();
    Ok(nodes)
}

/// Step 6 for the work the element was set aside in: what attention added
/// during the window to each entry toward a node of it is taken back, as
/// for a node of `F`. Entries that gave nothing back are left out.
fn undo_aside(
    txn: &mut dyn Txn,
    row: &ElementNode,
    f: &[ContextEntry],
) -> MemResult<Vec<FadeTaken>> {
    let mut taken = Vec::new();
    for target in aside_nodes(txn, row, f)? {
        let amount = take_back_entry(txn, row, target)?;
        if amount > 0.0 {
            taken.push(FadeTaken { target, amount });
        }
    }
    Ok(taken)
}

/// What a fade call leaves on the element besides the weights (sections
/// 12 and 15): the run of answers that led to it stands, and is doubted
/// again only once it has grown; the warning it brought is answered; and
/// the element rests in the session as one set aside does.
fn after_fade(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    row: &mut ElementNode,
    session: Option<&SessionId>,
) -> MemResult<()> {
    row.na_faded = Some(row.na_run);
    row.na_warned = false;
    if let Some(id) = session
        && let Some(held) = txn.session(id)?
    {
        txn.put_rest(&RestRow {
            node: row.node,
            session: id.clone(),
            rest_until: held.turn_count.saturating_add(env.config.rest),
        })?;
    }
    Ok(())
}

/// The live element a fade call names, or the refusal.
fn live_element(txn: &dyn Txn, node: NodeId) -> MemResult<ElementNode> {
    let row = txn
        .element_node(node)?
        .ok_or_else(|| MemError::refused(ErrorCode::UnknownId, "no element has that id"))?;
    rows::require_live(&row)?;
    Ok(row)
}

/// `mem_fade(id)` made in a turn (sections 15 and 20.2): steps 1 to 8 in
/// order, in one transaction, then the exposure record with `F` and the
/// amounts taken. The attention report sent with the call has been taken in
/// already. `k` is the step of the call. The turn row is changed in place
/// and written by the caller.
pub fn fade_in_turn(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    turn: &mut TurnRow,
    node: NodeId,
    k: u64,
) -> MemResult<FadeOutcome> {
    let config = env.config;
    let wide = bump_seq(txn, config)?;
    let now = wide.now();
    let mut row = live_element(txn, node)?;
    // 1. The moment. With no occasion in the turn the call opens a
    //    `fetched` one, as any command that names the element does.
    if open_fetched(txn, ids, &wide, &row, turn, Some(k), true)?.is_some() {
        row = live_element(txn, node)?;
    }
    let f: Vec<ContextEntry> = turn
        .context
        .iter()
        .filter(|entry| entry.node != node)
        .copied()
        .collect();
    let (prune_added, strength_taken, entries_taken) = undo_window(txn, env, &mut row, now, &f)?;
    let aside_taken = undo_aside(txn, &row, &f)?;
    let session = turn.session.clone();
    after_fade(txn, env, &mut row, Some(&session))?;
    txn.put_element_node(&row)?;
    let record = FadeRecord {
        node,
        k,
        context: f,
        pass: None,
        prune_added,
        strength_taken,
        entries_taken,
        to_complete_at_close: config.reports == ReportsSetting::AtClose,
        rule: FADE_RULE,
        aside_taken,
    };
    let exposure = ExposureId(ids.take(IdKind::Exposure)?);
    txn.put_exposure(&ExposureRecord {
        seat: rows::seat(txn),
        id: exposure,
        session: Some(turn.session.clone()),
        turn: Some(turn.number),
        step: Some(k),
        round_no: now,
        detail: ExposureDetail::Fade(record.clone()),
    })?;
    // 2. Cancel: the element's attention in the open round of the session,
    //    up to and including step `k`. In this turn the attribution reads
    //    the record just written; in the earlier turns of the round, all
    //    of it.
    attribute_turn(txn, env, ids, turn)?;
    if let Some(round) = txn.round(turn.round)? {
        for earlier in round.turns.iter().filter(|t| **t != turn.number) {
            cancel_all(txn, *earlier, node)?;
        }
    }
    // The call releases the element's occasion in the turn.
    for mut occasion in txn.occasions_of_turn(turn.number)? {
        if occasion.node == node && !occasion.released {
            occasion.released = true;
            occasion.provisional = None;
            txn.put_occasion(&occasion)?;
        }
    }
    Ok(FadeOutcome { exposure, record })
}

/// Cancels all the attention of an element's occasion in an earlier turn of
/// the round.
fn cancel_all(txn: &mut dyn Txn, turn: TurnNo, node: NodeId) -> MemResult<()> {
    for mut occasion in txn.occasions_of_turn(turn)? {
        if occasion.node != node || occasion.attention.cancelled >= occasion.attention.amount {
            continue;
        }
        for part in &mut occasion.attention.parts {
            part.cancelled = part.amount;
        }
        occasion.attention.cancelled = occasion.attention.amount;
        txn.put_occasion(&occasion)?;
    }
    Ok(())
}

/// Completes, at the turn close, the fade calls made under `reports:
/// at_close` (section 15): no element was in hand at the call, so the
/// in-hand members of `F` are settled now as the elements with measured
/// attention in steps up to `k`, and step 6 is applied for those nodes.
pub fn complete_at_close(txn: &mut dyn Txn, env: &Env<'_>, turn: &mut TurnRow) -> MemResult<()> {
    let _ = env;
    let exposures = txn.exposures_of_turn(turn.number)?;
    if !exposures
        .iter()
        .any(|e| matches!(&e.detail, ExposureDetail::Fade(fade) if fade.to_complete_at_close))
    {
        return Ok(());
    }
    let occasions = txn.occasions_of_turn(turn.number)?;
    for mut exposure in exposures {
        let ExposureDetail::Fade(fade) = &mut exposure.detail else {
            continue;
        };
        if !fade.to_complete_at_close {
            continue;
        }
        for occasion in &occasions {
            let in_hand = occasion.node != fade.node
                && occasion
                    .attention
                    .parts
                    .iter()
                    .any(|part| part.step <= fade.k && part.amount > 0.0);
            if !in_hand || fade.context.iter().any(|entry| entry.node == occasion.node) {
                continue;
            }
            fade.context.push(ContextEntry {
                node: occasion.node,
                kind: NodeKind::Element,
                presence: 1.0,
            });
            let amount = match shared::books_of(txn, fade.node)? {
                Some(books) => {
                    let Some(amount) = books.undo_entry(txn, occasion.node)? else {
                        continue;
                    };
                    amount
                }
                None => {
                    let Some(mut entry) = txn.weight(fade.node, occasion.node)? else {
                        continue;
                    };
                    let amount = window(&entry.average).min(entry.weight.max(0.0));
                    entry.weight -= amount;
                    entry.average = MovingAverage::default();
                    txn.put_weight(&entry)?;
                    amount
                }
            };
            fade.entries_taken.push(FadeTaken {
                target: occasion.node,
                amount,
            });
        }
        fade.context.sort_by_key(|entry| entry.node);
        fade.to_complete_at_close = false;
        txn.put_exposure(&exposure)?;
    }
    Ok(())
}

/// `mem_fade(id)` made in an idle review (section 15, "In an idle review").
/// `k` is the step within the pass. `F` is the other elements measured so
/// far in the same review. What is cancelled is the element's attention in
/// the pass up to `k`. The report sent with the call has been taken in.
pub fn fade_in_pass(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    pass: &PassRow,
    node: NodeId,
    k: u64,
) -> MemResult<FadeOutcome> {
    let wide = bump_seq(txn, env.config)?;
    let now = wide.now();
    let mut row = live_element(txn, node)?;
    let occasions = txn.occasions_of_pass(pass.id)?;
    let review = occasions
        .iter()
        .filter(|o| o.node == node)
        .map(|o| o.review)
        .max()
        .flatten();
    let mut f: Vec<ContextEntry> = occasions
        .iter()
        .filter(|o| o.node != node && o.review == review && o.attention.amount > 0.0)
        .map(|o| ContextEntry {
            node: o.node,
            kind: NodeKind::Element,
            presence: 1.0,
        })
        .collect();
    f.sort_by_key(|entry| entry.node);
    f.dedup_by_key(|entry| entry.node);
    let (prune_added, strength_taken, entries_taken) = undo_window(txn, env, &mut row, now, &f)?;
    let aside_taken = undo_aside(txn, &row, &f)?;
    after_fade(txn, env, &mut row, pass.session.as_ref())?;
    txn.put_element_node(&row)?;
    let record = FadeRecord {
        node,
        k,
        context: f,
        pass: Some(pass.id),
        prune_added,
        strength_taken,
        entries_taken,
        to_complete_at_close: false,
        rule: FADE_RULE,
        aside_taken,
    };
    let exposure = ExposureId(ids.take(IdKind::Exposure)?);
    txn.put_exposure(&ExposureRecord {
        seat: rows::seat(txn),
        id: exposure,
        session: pass.session.clone(),
        turn: None,
        step: Some(k),
        round_no: now,
        detail: ExposureDetail::Fade(record.clone()),
    })?;
    note_pass_fade(txn, pass, node, k)?;
    attribute_pass(txn, env, pass)?;
    Ok(FadeOutcome { exposure, record })
}

/// The fade calls made in the turns of a round, in the order made, each
/// with its turn: what the round close needs to divide cancelled attention
/// (section 15, step 2).
pub fn fades_of_turns(txn: &dyn Txn, turns: &[TurnNo]) -> MemResult<Vec<(TurnNo, FadeRecord)>> {
    let mut all = Vec::new();
    for turn in turns {
        let mut exposures = txn.exposures_of_turn(*turn)?;
        exposures.sort_by_key(|e| e.id);
        for exposure in exposures {
            if let ExposureDetail::Fade(fade) = exposure.detail {
                all.push((*turn, fade));
            }
        }
    }
    Ok(all)
}
