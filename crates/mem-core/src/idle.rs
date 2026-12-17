// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The idle pass (SPEC.md sections 17 and 20.3).
//!
//! A pass can start when no turn is open in any other session and at least
//! `IDLE_EVERY` rounds have closed since the last pass. It belongs to no
//! round and no rating applies inside it. It is where the deepest material
//! comes up: what no context is calling.
//!
//! An element is never moved toward pruning for having been picked. Time
//! leads to a review; only being passed over when called leads to a flag;
//! and only a flag leads to a nudge.

use crate::Env;
use crate::attribution::{OP_IDLE_BEGIN, OP_IDLE_END, OP_IDLE_NEXT, attribute_pass, counts};
use crate::averages::{enter, entry_or_zero, settle};
use crate::frames::{FrameKind, frame, one_line};
use crate::pruning::{StageD, all_element_nodes, stage_d};
use crate::rows;
use crate::transaction::{IdPool, bump_seq};
use crate::turn_close::{charge, mark_attended};
use mem_types::{
    CommandId, CommandRecord, ElementKind, ElementNode, ElementState, ErrorCode, IdKind, IdleStage,
    MemError, MemResult, NodeId, OccasionId, OccasionRecord, OccasionSource, PRUNING_NODE, PassId,
    PassPlace, PassRow, ReviewRecord, RoundNo, SessionId, Showing, ShowingKind, StoreWide,
    TriggerSpec, Txn,
};
use std::collections::BTreeSet;

fn not_due(message: &str) -> MemError {
    MemError::refused(ErrorCode::NotDue, message)
}

fn no_pass() -> MemError {
    MemError::refused(ErrorCode::NoPass, "no idle pass is open")
}

/// Why a pass cannot start now, if it cannot (section 20.3, step 1): a turn
/// is open in another session, a pass is open, or fewer than `IDLE_EVERY`
/// rounds have closed since the last pass.
pub fn why_not_due(
    txn: &dyn Txn,
    env: &Env<'_>,
    calling: Option<&SessionId>,
) -> MemResult<Option<&'static str>> {
    let wide = rows::store_wide(txn, env.config)?;
    if txn.open_pass()?.is_some() {
        return Ok(Some("an idle pass is already open"));
    }
    if wide.rounds_closed.saturating_sub(wide.last_idle) < env.config.idle_every {
        return Ok(Some("too few rounds have closed since the last pass"));
    }
    if txn
        .open_turns()?
        .iter()
        .any(|turn| Some(&turn.session) != calling)
    {
        return Ok(Some("a turn is open in another session"));
    }
    Ok(None)
}

/// Whether a pass can start now.
pub fn due(txn: &dyn Txn, env: &Env<'_>, calling: Option<&SessionId>) -> MemResult<bool> {
    Ok(why_not_due(txn, env, calling)?.is_none())
}

/// Whether a commitment's time has come: one of its own triggers is a time
/// trigger whose round `now` has reached.
fn time_has_come(txn: &dyn Txn, node: &ElementNode, now: RoundNo) -> MemResult<bool> {
    if node.kind != ElementKind::Commitment {
        return Ok(false);
    }
    let version = rows::current_version(txn, node)?;
    for trigger in &version.triggers {
        if let Some(row) = txn.trigger(*trigger)?
            && let TriggerSpec::Time(round) = row.spec
            && round <= now
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The round an element was last reviewed in, its creation standing in.
fn reviewed_or_created(node: &ElementNode) -> RoundNo {
    node.last_reviewed.unwrap_or(node.created)
}

/// Selects the places of a pass (sections 17 and 20.3, step 2): stage A,
/// then B, then the pairs, then the rest of C, each from what the earlier
/// stages left, within the budget `IDLE_B`.
pub fn select(txn: &dyn Txn, env: &Env<'_>, wide: &StoreWide) -> MemResult<Vec<PassPlace>> {
    let config = env.config;
    let now = wide.now();
    let budget = usize::try_from(config.idle_b).unwrap_or(usize::MAX);
    let live: Vec<ElementNode> = all_element_nodes(txn)?
        .into_iter()
        .filter(|node| node.state.is_live())
        .collect();
    let mut places: Vec<PassPlace> = Vec::new();
    let mut taken: BTreeSet<NodeId> = BTreeSet::new();

    // Stage A: flagged elements, those that have cooled off most often
    // first, then the strongest; then live commitments whose time has
    // come, oldest `last_reviewed` first. Up to 1/3 of the budget.
    let mut flagged: Vec<(u64, f64, NodeId)> = Vec::new();
    for node in live.iter().filter(|node| node.flagged) {
        flagged.push((node.cooled_n, rows::strength(txn, node.node)?, node.node));
    }
    flagged.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    let mut due_commitments: Vec<(RoundNo, NodeId)> = Vec::new();
    for node in live.iter().filter(|node| !node.flagged) {
        if time_has_come(txn, node, now)? {
            due_commitments.push((reviewed_or_created(node), node.node));
        }
    }
    due_commitments.sort();
    let stage_a = flagged
        .iter()
        .map(|(_, _, node)| *node)
        .chain(due_commitments.iter().map(|(_, node)| *node));
    for node in stage_a.take(budget / 3) {
        taken.insert(node);
        places.push(PassPlace {
            stage: IdleStage::A,
            nodes: vec![node],
        });
    }

    // Stage B: marked elements not taken in A. Up to 1/6.
    let marked: Vec<NodeId> = live
        .iter()
        .filter(|node| node.marked && !taken.contains(&node.node))
        .map(|node| node.node)
        .take(budget / 6)
        .collect();
    for node in marked {
        taken.insert(node);
        places.push(PassPlace {
            stage: IdleStage::B,
            nodes: vec![node],
        });
    }

    // Stage C, pairs: pairs that mean alike and were never attended
    // together. Up to 1/4 of what is left; a pair takes one place.
    let left = budget.saturating_sub(places.len());
    let live_ids: BTreeSet<NodeId> = live.iter().map(|node| node.node).collect();
    let mut pairs = Vec::new();
    for pair in txn.pairs()? {
        if !live_ids.contains(&pair.a) || !live_ids.contains(&pair.b) {
            continue;
        }
        // Neither row has an entry to the other: never in hand together.
        if txn.weight(pair.a, pair.b)?.is_some() || txn.weight(pair.b, pair.a)?.is_some() {
            continue;
        }
        pairs.push(pair);
    }
    // Never drawn first, then the pair drawn longest ago; among those, the
    // nearer.
    pairs.sort_by(|a, b| {
        a.last_drawn
            .cmp(&b.last_drawn)
            .then(b.nearness.total_cmp(&a.nearness))
            .then(a.a.cmp(&b.a))
            .then(a.b.cmp(&b.b))
    });
    let mut pair_places = 0usize;
    for pair in pairs {
        if pair_places >= left / 4 {
            break;
        }
        if taken.contains(&pair.a) || taken.contains(&pair.b) {
            continue;
        }
        taken.insert(pair.a);
        taken.insert(pair.b);
        places.push(PassPlace {
            stage: IdleStage::Pair,
            nodes: vec![pair.a, pair.b],
        });
        pair_places += 1;
    }

    // Stage C, the rest: half (and the odd place) by highest `strength ×
    // (now - max(last_attended, last_reviewed))`, half by oldest
    // `last_reviewed`.
    let left = budget.saturating_sub(places.len());
    let mut rest: Vec<(f64, RoundNo, NodeId)> = Vec::new();
    for node in live.iter().filter(|node| !taken.contains(&node.node)) {
        let seen = rows::attended_or_created(node).max(reviewed_or_created(node));
        let quiet = now.get().saturating_sub(seen.get()) as f64;
        rest.push((
            rows::strength(txn, node.node)? * quiet,
            reviewed_or_created(node),
            node.node,
        ));
    }
    let by_depth = left - left / 2;
    rest.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.2.cmp(&b.2)));
    let deep: Vec<NodeId> = rest.iter().take(by_depth).map(|r| r.2).collect();
    rest.retain(|r| !deep.contains(&r.2));
    rest.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)));
    let old: Vec<NodeId> = rest.iter().take(left / 2).map(|r| r.2).collect();
    for node in deep.into_iter().chain(old) {
        places.push(PassPlace {
            stage: IdleStage::C,
            nodes: vec![node],
        });
    }
    Ok(places)
}

/// Who made a command of a pass, for the command log.
#[derive(Clone, Debug, Default)]
pub struct PassCall {
    /// The session, if the driver has one.
    pub session: Option<SessionId>,
    /// The number of the reply that made the call.
    pub reply: Option<u64>,
    /// The harness's call id.
    pub call_id: Option<String>,
}

pub(crate) fn log(
    txn: &mut dyn Txn,
    ids: &mut IdPool<'_>,
    pass: PassId,
    call: &PassCall,
    op: &str,
    names: Vec<NodeId>,
) -> MemResult<()> {
    txn.put_command(&CommandRecord {
        id: CommandId(ids.take(IdKind::Command)?),
        session: call.session.clone(),
        pass: Some(pass),
        reply: call.reply,
        call_id: call.call_id.clone(),
        op: op.to_owned(),
        names,
        ..CommandRecord::default()
    })?;
    Ok(())
}

/// `mem idle begin` (section 17): makes the checks of section 20.3, step 1,
/// selects and stores the list, and gives the pass. If the calling session
/// has a turn open, that turn is set aside. Refused with `not_due` when a
/// pass cannot start. Abandoned turns have been closed by the caller.
pub fn begin(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    call: &PassCall,
) -> MemResult<PassRow> {
    if let Some(why) = why_not_due(txn, env, call.session.as_ref())? {
        return Err(not_due(why));
    }
    let wide = rows::store_wide(txn, env.config)?;
    let id = PassId(ids.take(IdKind::Pass)?);
    let mut pass = PassRow {
        id,
        session: call.session.clone(),
        begun: wide.now(),
        selection: select(txn, env, &wide)?,
        reviews: Vec::new(),
        open: true,
        set_aside_turn: None,
    };
    if let Some(session) = &call.session
        && let Some(row) = txn.session(session)?
        && let Some(number) = row.open_turn
        && let Some(mut turn) = txn.turn(number)?
    {
        turn.set_aside = Some(id);
        txn.put_turn(&turn)?;
        pass.set_aside_turn = Some(number);
        // Logged in the turn too: the steps after it belong to the pass.
        txn.put_command(&CommandRecord {
            id: CommandId(ids.take(IdKind::Command)?),
            session: Some(session.clone()),
            turn: Some(number),
            reply: call.reply,
            call_id: call.call_id.clone(),
            op: OP_IDLE_BEGIN.to_owned(),
            ..CommandRecord::default()
        })?;
    }
    txn.put_pass(&pass)?;
    log(txn, ids, id, call, OP_IDLE_BEGIN, Vec::new())?;
    Ok(pass)
}

/// One place as `mem idle next` prints it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewShown {
    /// The review's number in the pass, from 1.
    pub review: u32,
    /// The stage that selected the place.
    pub stage: IdleStage,
    /// The elements printed.
    pub nodes: Vec<NodeId>,
    /// The occasions opened for them.
    pub occasions: Vec<OccasionId>,
    /// The frame of kind `review`.
    pub frame: String,
}

/// The open pass, or the refusal `no_pass`.
pub fn open_pass(txn: &dyn Txn) -> MemResult<PassRow> {
    txn.open_pass()?.ok_or_else(no_pass)
}

/// The lines of one element in full.
fn full_lines(txn: &dyn Txn, node: &ElementNode) -> MemResult<Vec<String>> {
    let version = rows::current_version(txn, node)?;
    let mut lines = vec![format!(
        "e{} [{}] {}",
        version.id.get(),
        version.kind.as_str(),
        one_line(&version.gist)
    )];
    for (name, text) in [
        ("when", &version.when),
        ("do", &version.do_),
        ("why", &version.why),
    ] {
        if let Some(text) = text {
            lines.push(format!("{name}: {}", one_line(text)));
        }
    }
    if let Some(body) = &version.body {
        lines.push("body:".to_owned());
        lines.extend(body.lines().map(one_line));
    }
    Ok(lines)
}

/// `mem idle next` (section 17): prints the next place in a frame of kind
/// `review`: each element in full; both elements of a pair; and in stage B
/// the element's occasion records, one line each. It opens an occasion of
/// source `idle` for each element printed. Gives nothing when every place
/// has been reviewed.
pub fn next(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    call: &PassCall,
) -> MemResult<Option<ReviewShown>> {
    let mut pass = open_pass(txn)?;
    let wide = rows::store_wide(txn, env.config)?;
    let reviewed = pass.reviews.len();
    // A place whose elements have all left the live set since the
    // selection is passed by.
    let mut at = reviewed;
    let mut place_nodes: Vec<ElementNode> = Vec::new();
    while let Some(place) = pass.selection.get(at) {
        place_nodes.clear();
        for node in &place.nodes {
            if let Some(row) = txn.element_node(*node)?
                && row.state.is_live()
            {
                place_nodes.push(row);
            }
        }
        if !place_nodes.is_empty() {
            break;
        }
        at += 1;
        pass.reviews.push(ReviewRecord {
            number: u32::try_from(pass.reviews.len() + 1).unwrap_or(u32::MAX),
            place: u32::try_from(at - 1).unwrap_or(u32::MAX),
            kept: Vec::new(),
        });
    }
    let Some(place) = pass.selection.get(at).cloned() else {
        txn.put_pass(&pass)?;
        log(txn, ids, pass.id, call, OP_IDLE_NEXT, Vec::new())?;
        return Ok(None);
    };
    let review = u32::try_from(pass.reviews.len() + 1).unwrap_or(u32::MAX);
    let begin_reply = txn
        .commands_of_pass(pass.id)?
        .iter()
        .find(|c| c.op == OP_IDLE_BEGIN)
        .and_then(|c| c.reply);
    let step = match (begin_reply, call.reply) {
        (Some(begin), Some(reply)) => reply.checked_sub(begin),
        (None, reply) => reply,
        _ => None,
    };
    let mut shown = ReviewShown {
        review,
        stage: place.stage,
        ..ReviewShown::default()
    };
    let mut lines: Vec<String> = Vec::new();
    for node in &place_nodes {
        lines.extend(full_lines(txn, node)?);
        if place.stage == IdleStage::B {
            let mut records = txn.occasions_of_node(node.node)?;
            records.sort_by_key(|o| o.id);
            for record in records.iter().filter(|o| o.closed) {
                lines.push(format!(
                    "  round {} rating {} response {} complied {:?} called {:?}",
                    record
                        .round_no
                        .map_or("-".to_owned(), |r| r.get().to_string()),
                    record.rating.map_or("-", |r| r.as_str()),
                    record.response.map_or("-", |r| r.as_str()),
                    record.complied,
                    record.showing.kind,
                ));
            }
        }
        let id = OccasionId(ids.take(IdKind::Occasion)?);
        txn.put_occasion(&OccasionRecord {
            id,
            element: node.current,
            node: node.node,
            session: pass.session.clone(),
            source: OccasionSource::Idle,
            pass: Some(pass.id),
            review: Some(review),
            opened_step: step,
            showing: Showing {
                kind: ShowingKind::Fetched,
                ..Showing::default()
            },
            presentations: 1,
            meaning_by: wide.meaning_by.clone(),
            ..OccasionRecord::default()
        })?;
        shown.nodes.push(node.node);
        shown.occasions.push(id);
    }
    shown.frame = frame(FrameKind::Review, &lines);
    pass.reviews.push(ReviewRecord {
        number: review,
        place: u32::try_from(at).unwrap_or(u32::MAX),
        kept: Vec::new(),
    });
    txn.put_pass(&pass)?;
    log(txn, ids, pass.id, call, OP_IDLE_NEXT, Vec::new())?;
    Ok(Some(shown))
}

/// `mem idle keep <id>` (section 17): keeps a stage A element under review
/// as a standing concern. The state changes at the end of the pass.
pub fn keep(txn: &mut dyn Txn, node: NodeId) -> MemResult<()> {
    let mut pass = open_pass(txn)?;
    let Some(review) = pass.reviews.last_mut() else {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            "no review is under way",
        ));
    };
    let place = pass
        .selection
        .get(usize::try_from(review.place).unwrap_or(usize::MAX));
    let in_stage_a =
        place.is_some_and(|place| place.stage == IdleStage::A && place.nodes.contains(&node));
    if !in_stage_a {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            "only a stage A element under review can be kept as a standing concern",
        ));
    }
    if !review.kept.contains(&node) {
        review.kept.push(node);
    }
    txn.put_pass(&pass)?;
    Ok(())
}

/// What the end of a pass did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PassOutcome {
    /// The pass.
    pub pass: PassId,
    /// The elements attended in a review, with what the attention added.
    pub attended: Vec<(NodeId, f64)>,
    /// The elements kept as standing concerns.
    pub kept: Vec<NodeId>,
    /// The flagged elements nudged, with what was added to `prune_weight`.
    pub nudged: Vec<(NodeId, f64)>,
    /// What stage D did.
    pub stage_d: StageD,
}

/// Section 20.3, step 5: the table of section 17 for each reviewed element,
/// in the order reviewed.
fn apply_reviews(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    wide: &StoreWide,
    pass: &PassRow,
    total: f64,
    outcome: &mut PassOutcome,
) -> MemResult<()> {
    let config = env.config;
    let now = wide.now();
    let mut occasions = txn.occasions_of_pass(pass.id)?;
    occasions.sort_by_key(|o| o.id);
    for review in &pass.reviews {
        let place = pass
            .selection
            .get(usize::try_from(review.place).unwrap_or(usize::MAX));
        let in_review: Vec<&OccasionRecord> = occasions
            .iter()
            .filter(|o| o.review == Some(review.number))
            .collect();
        let measured: Vec<NodeId> = in_review
            .iter()
            .filter(|o| o.attention.amount > 0.0)
            .map(|o| o.node)
            .collect();
        for occasion in &in_review {
            let Some(mut node) = txn.element_node(occasion.node)? else {
                continue;
            };
            node.last_reviewed = Some(now);
            if !node.state.is_live() {
                txn.put_element_node(&node)?;
                continue;
            }
            let kept = review.kept.contains(&node.node);
            let counting = counts(occasion);
            if counting > 0.0 && total > 0.0 {
                // Attended: section 14, step 3, with the share of the pass
                // and `e = 0`. The context is the other elements measured
                // in the same review, each with presence 1.
                let g = counting / total;
                let mut strength = entry_or_zero(txn, node.node, node.node)?;
                strength.weight += g;
                enter(&mut strength.average, g, config.x);
                txn.put_weight(&strength)?;
                let mut prune = entry_or_zero(txn, node.node, PRUNING_NODE)?;
                prune.weight -= g;
                txn.put_weight(&prune)?;
                let others: Vec<NodeId> = measured
                    .iter()
                    .copied()
                    .filter(|other| *other != node.node)
                    .collect();
                for other in &others {
                    let part = g / others.len() as f64;
                    let mut entry = entry_or_zero(txn, node.node, *other)?;
                    entry.weight += part;
                    enter(&mut entry.average, part, config.x);
                    txn.put_weight(&entry)?;
                }
                node.unanswered = 0;
                node.unanswered_c = 0.0;
                node.unanswered_top = 0.0;
                node.miss_run = 0;
                let was_standing = node.state == ElementState::Standing;
                mark_attended(&mut node, now, ShowingKind::Fetched);
                if was_standing && kept {
                    node.state = ElementState::Standing;
                }
                node.flagged = false;
                settle(txn, &mut node, config.x)?;
                outcome.attended.push((node.node, g));
            } else if node.flagged && node.state != ElementState::Standing && !kept {
                // Not attended, flagged: one nudge per cooling off.
                let strength = rows::strength(txn, node.node)?;
                let amount = node.flag_strength * config.a_idle * wide.s_mean / (1.0 + strength);
                let added = charge(txn, env, wide.h, node.node, amount, node.flag_strength)?;
                node.flagged = false;
                settle(txn, &mut node, config.x)?;
                if added > 0.0 {
                    outcome.nudged.push((node.node, added));
                }
            }
            if kept {
                node.state = ElementState::Standing;
                node.flagged = false;
                node.lease_until = None;
                node.lease_trigger = None;
                node.lease_c = None;
                outcome.kept.push(node.node);
            }
            // Step 6: whatever a stage B review does, the valence counts
            // are then set to 0.
            if place.is_some_and(|place| place.stage == IdleStage::B) {
                node.v_for = 0;
                node.v_against = 0;
                node.marked = false;
            }
            txn.put_element_node(&node)?;
        }
        // Step 6: a pair that was drawn gets `last_drawn = now`.
        if let Some(place) = place
            && place.stage == IdleStage::Pair
            && let [a, b] = place.nodes[..]
            && let Some(mut pair) = txn.pair(a, b)?
        {
            pair.last_drawn = Some(now);
            txn.put_pair(&pair)?;
        }
    }
    for mut occasion in occasions {
        occasion.closed = true;
        occasion.share = (total > 0.0).then(|| counts(&occasion) / total);
        txn.put_occasion(&occasion)?;
    }
    Ok(())
}

/// `mem idle end` (section 17; section 20.3, steps 4 to 8): the report
/// stored for the pass is attributed; the table of section 17 is applied
/// to each reviewed element; stage B counters are reset and drawn pairs
/// marked; stage D runs; `last_idle = rounds_closed`. A pass left open is
/// ended the same way with what was reported so far.
pub fn end(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    call: &PassCall,
) -> MemResult<PassOutcome> {
    let mut pass = open_pass(txn)?;
    log(txn, ids, pass.id, call, OP_IDLE_END, Vec::new())?;
    if let Some(number) = pass.set_aside_turn {
        // Logged in the turn too: the steps after it are the turn's again.
        txn.put_command(&CommandRecord {
            id: CommandId(ids.take(IdKind::Command)?),
            session: call.session.clone(),
            turn: Some(number),
            reply: call.reply,
            call_id: call.call_id.clone(),
            op: OP_IDLE_END.to_owned(),
            ..CommandRecord::default()
        })?;
    }
    let mut wide = bump_seq(txn, env.config)?;
    let now = wide.now();
    let attention = attribute_pass(txn, env, &pass)?;
    let mut outcome = PassOutcome {
        pass: pass.id,
        ..PassOutcome::default()
    };
    apply_reviews(txn, env, &wide, &pass, attention.total as f64, &mut outcome)?;
    pass.open = false;
    txn.put_pass(&pass)?;
    if let Some(number) = pass.set_aside_turn
        && let Some(mut turn) = txn.turn(number)?
        && turn.set_aside == Some(pass.id)
    {
        turn.set_aside = None;
        txn.put_turn(&turn)?;
    }
    outcome.stage_d = stage_d(txn, env, &mut wide, now)?;
    wide.last_idle = wide.rounds_closed;
    txn.put_store_wide(&wide)?;
    Ok(outcome)
}

/// `mem idle run` (section 17, driver "none"): section 20.3, steps 1, 2, 7
/// and 8 only. No element is nudged without a review. Refused with
/// `not_due` when a pass cannot start.
pub fn run_without_reviews(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
) -> MemResult<PassOutcome> {
    if let Some(why) = why_not_due(txn, env, None)? {
        return Err(not_due(why));
    }
    let mut wide = bump_seq(txn, env.config)?;
    let now = wide.now();
    let pass = PassRow {
        id: PassId(ids.take(IdKind::Pass)?),
        session: None,
        begun: now,
        selection: select(txn, env, &wide)?,
        reviews: Vec::new(),
        open: false,
        set_aside_turn: None,
    };
    txn.put_pass(&pass)?;
    let stage_d = stage_d(txn, env, &mut wide, now)?;
    wide.last_idle = wide.rounds_closed;
    txn.put_store_wide(&wide)?;
    Ok(PassOutcome {
        pass: pass.id,
        stage_d,
        ..PassOutcome::default()
    })
}
