// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The offered list (SPEC.md sections 9.1, 9.2, 9.4, 9.5 and 9.6).
//!
//! The offered list runs on its own at every point. This module says who
//! can be offered, with the four exceptions (9.1); orders a ring (9.2);
//! takes ring 0 into the allowance and opens a deeper ring only when
//! everything offered has been answered, then one element at a time (9.4);
//! rebuilds the pending list (9.5); and makes the re-presentations of a
//! procedure or caution by its salience (9.6).
//!
//! A point shows and changes no weight: it writes `last_shown`, `last_slow`
//! and `time_fired` on the elements it offers, ends a lease where section
//! 9.1 says an offer does, and opens occasions. Until the client confirms
//! that it printed the lines, those occasions are provisional, and what the
//! point wrote on an element is put back if it never does (section 23,
//! rule 20). Nothing is blocked, delayed or denied here.

use crate::Env;
use crate::calling::{Call, PointView, compute_calls, ring2_calls};
use crate::context::{PointMeaning, make_present, presence_of, update_situations};
use crate::frames::{
    ANSWER_DIRECTIVE, ANSWER_SHORT, FrameKind, LineForm, LineOf, RECALL_LINE, allowance,
    element_line, frame, lines_that_fit, pending_note,
};
use crate::records::{Origin, write_exposure};
use crate::rows::{self, attended_or_created, in_work};
use crate::transaction::IdPool;
use crate::triggers::{fired_by_action, fired_by_input, fired_by_time};
use mem_types::{
    ActionRecord, Config, ContextEntry, ElementForm, ElementKind, ElementState, ErrorCode,
    ExposureDetail, IdKind, InputRef, MemError, MemResult, NodeId, NodeKind, OccasionId,
    OccasionRecord, OccasionSource, PendingEntry, PointId, PointKind, PointRecord, RoundNo,
    SessionRow, Showing, ShowingKind, ShownUndo, TurnNo, TurnRow, Txn,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// An element that is called or recent at a point, with the ring it is in
/// and whether it can be offered (sections 8 and 9.1).
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    /// How the context calls it.
    pub call: Call,
    /// The first ring whose condition it meets.
    pub ring: u8,
    /// `called`, or `recent` for an element in ring 0 by recency alone.
    pub kind: ShowingKind,
    /// Whether it is a slow return: a called element that is `standing`, or
    /// `active` and out of work, or a trace.
    pub slow: bool,
    /// Whether it can be offered at this point.
    pub can_offer: bool,
    /// Whether offering it ends a lease or a `standing` state.
    pub ends_lease: bool,
}

impl Placed {
    /// The strength `c` of this showing (section 8).
    pub fn c(&self, config: &Config) -> f64 {
        self.call.strength(config, self.kind, self.ring)
    }

    /// Whether it is a commitment whose time trigger fired in this turn
    /// (section 9.2, key 4).
    fn time_fired(&self) -> bool {
        self.call.time_fired && self.call.node.kind == ElementKind::Commitment
    }
}

/// What a point knows of the turn besides the calls.
#[derive(Clone, Debug)]
pub struct Scene<'a> {
    /// `now`.
    pub now: RoundNo,
    /// `H`.
    pub h: f64,
    /// The nodes present.
    pub context: &'a [ContextEntry],
    /// The elements that have an occasion in this turn.
    pub with_occasion: BTreeSet<NodeId>,
    /// The elements for which a rest is in force in this session.
    pub at_rest: BTreeSet<NodeId>,
    /// Whether every `called` or `recent` occasion opened so far in the
    /// turn has a response.
    pub all_answered: bool,
    /// Whether the turn is held (section 9.1): a notice opened it and it
    /// has made no action yet. Only an element one of whose own triggers
    /// fired can be offered; the rest waits for the first action.
    pub own_only: bool,
}

/// Places one element in its ring and says whether it can be offered
/// (sections 8 and 9.1). Gives nothing for an element that nothing calls
/// and whose recency does not show it.
///
/// An element that is called or recent can be offered when it has no
/// occasion in this turn, no rest is in force for it in this session, and
/// it is `active` and in work. The four exceptions:
///
/// - a slow return (a called element that is `standing`, or `active` and
///   out of work, or a trace) can be offered at most once per round and
///   keeps the ring its call gives it;
/// - recency adds one showing per round, of kind `recent`, whatever else
///   calls the element short of ring 0; for the rest of the round recency
///   is ignored;
/// - a commitment on the turn its time trigger first fires can be offered
///   whatever its `prune_weight`, and a lease or `standing` state ends;
/// - a cooled-off element (`lease_c` below 1) can be offered where its
///   call is full; the lease then ends. A lease with `lease_c = 1`, or one
///   set by `later`, holds against every call.
///
/// In a held turn (one a notice opened, before its first action) only an
/// element one of whose own triggers fired can be offered: a notice is
/// not the user speaking of the work, and what it is merely like in
/// meaning, or tied to by what was learned, waits until there is work.
pub fn place(config: &Config, scene: &Scene<'_>, call: &Call) -> Option<Placed> {
    let node = &call.node;
    let now = scene.now;
    let live = node.state.is_live();
    let time_first = call.time_fired
        && node.kind == ElementKind::Commitment
        && node.time_fired.is_none()
        && live;
    let lease_over = node.state == ElementState::Leased
        && (node.lease_until.is_some_and(|until| until <= now)
            || node
                .lease_trigger
                .is_some_and(|trigger| presence_of(scene.context, trigger).is_some())
            || (node.lease_c.is_some_and(|c| c < 1.0) && call.full()));
    let ends_lease = (time_first
        && matches!(node.state, ElementState::Leased | ElementState::Standing))
        || lease_over;
    let state = if ends_lease {
        ElementState::Active
    } else {
        node.state
    };
    let working = time_first || in_work(call.prune_weight, config, scene.h);
    let plain = state == ElementState::Active && working;
    let slow_state = state == ElementState::Standing
        || (state == ElementState::Active && !working)
        || state == ElementState::Pruned;
    let not_slow_this_round = node.last_slow.is_none_or(|round| round < now);

    let (ring, kind) = match call.ring {
        Some(0) => (0, ShowingKind::Called),
        // Recency alone: one showing per round, and only where the element
        // could be offered in the plain way.
        _ if call.recent && not_slow_this_round && plain => (0, ShowingKind::Recent),
        Some(ring) => (ring, ShowingKind::Called),
        None => return None,
    };
    let slow = kind == ShowingKind::Called && slow_state;
    let free = !scene.with_occasion.contains(&node.node) && !scene.at_rest.contains(&node.node);
    let held_back = scene.own_only && !(call.own && kind == ShowingKind::Called);
    let can_offer = free && !held_back && (plain || (slow && not_slow_this_round));
    Some(Placed {
        call: call.clone(),
        ring,
        kind,
        slow,
        can_offer,
        ends_lease: ends_lease && can_offer,
    })
}

/// The rank of a kind in the order: commitments, then procedures and
/// cautions, then facts (section 9.2, key 6).
fn kind_rank(kind: ElementKind) -> u8 {
    match kind {
        ElementKind::Commitment => 0,
        ElementKind::Procedure | ElementKind::Caution => 1,
        ElementKind::Fact => 2,
    }
}

/// The order inside a ring (section 9.2): the first key that differs
/// decides.
///
/// 1. An element that is not a slow return, before one that is.
/// 2. An insistent element.
/// 3. An element never shown.
/// 4. A commitment whose time trigger fired in this turn.
/// 5. The larger `rel`.
/// 6. The scope that comes first in precedence (section 31.5): narrower
///    wins only between elements that have earned the same in this
///    context.
/// 7. By kind: commitments, then procedures and cautions, then facts.
/// 8. The nearer in meaning.
/// 9. The lower `prune_weight`, a value below 0 counting as 0.
/// 10. The more recently attended.
/// 11. The older, then the lower id.
///
/// Strength is never used. Keys 5 and 8 are compared one after the other
/// and never added (section 23, rule 9).
pub fn order_in_ring(a: &Placed, b: &Placed) -> Ordering {
    order_keys(a, b)
        .into_iter()
        .fold(Ordering::Equal, |so_far, (_, key)| so_far.then(key))
}

/// The keys of [`order_in_ring`], each with what it compares, in order.
fn order_keys(a: &Placed, b: &Placed) -> [(&'static str, Ordering); 12] {
    let (x, y) = (&a.call.node, &b.call.node);
    [
        ("it is a slow return", a.slow.cmp(&b.slow)),
        ("it is not insistent", y.insistent.cmp(&x.insistent)),
        (
            "it has been shown before",
            x.last_shown.is_some().cmp(&y.last_shown.is_some()),
        ),
        (
            "no time trigger of its own fired in this turn",
            b.time_fired().cmp(&a.time_fired()),
        ),
        (
            "its rel is smaller",
            b.call.order_rel().total_cmp(&a.call.order_rel()),
        ),
        (
            "its scope comes later in precedence",
            a.call.scope_rank.cmp(&b.call.scope_rank),
        ),
        ("its kind", kind_rank(x.kind).cmp(&kind_rank(y.kind))),
        (
            "it is less near in meaning",
            b.call.near.total_cmp(&a.call.near),
        ),
        (
            "its prune_weight is higher",
            a.call
                .prune_weight
                .max(0.0)
                .total_cmp(&b.call.prune_weight.max(0.0)),
        ),
        (
            "it was attended longer ago",
            attended_or_created(y).cmp(&attended_or_created(x)),
        ),
        ("it is newer", x.created.cmp(&y.created)),
        ("its id is higher", x.node.cmp(&y.node)),
    ]
}

/// Why `behind` comes after `ahead` in a ring: what the first key that
/// differs between them compares (section 33.1).
pub fn behind_because(behind: &Placed, ahead: &Placed) -> &'static str {
    order_keys(behind, ahead)
        .into_iter()
        .find(|(_, key)| *key != Ordering::Equal)
        .map_or("nothing sets them apart", |(what, _)| what)
}

/// The line of an element in an offered or pending list.
fn line_of(config: &Config, call: &Call, form: LineForm) -> String {
    let version = &call.version;
    element_line(
        config,
        &LineOf {
            id: version.id,
            kind: version.kind,
            gist: &version.gist,
            do_: version.do_.as_deref(),
            why: version.why.as_deref(),
            gist_alone: call.node.form == ElementForm::Stub || rows::is_trace(&call.node),
        },
        form,
    )
}

/// What a point decided: who is offered, in order, and who is left
/// pending.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    /// The elements offered, in the order offered, each with its line.
    pub offered: Vec<(Placed, String)>,
    /// Every element that could be offered and was not, in ring order and
    /// then the order of section 9.2 (section 9.5).
    pub pending: Vec<Placed>,
}

/// Whether [`select`] offers, or only lists what could be offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectFor {
    /// A point: close first, then deeper (section 9.4).
    Offer {
        /// The allowance in characters.
        allowance: usize,
    },
    /// A read of the pending list: nothing is offered, and ring 2 is
    /// worked out (section 9.5).
    Read,
}

/// Close first, then deeper (section 9.4), and the pending list (9.5).
///
/// 1. Ring 0: every element of ring 0 that can be offered is taken in
///    order into the allowance.
/// 2. Ring 1 is looked at only if step 1 found no element that could be
///    offered, and every `called` or `recent` occasion opened so far in the
///    turn has a response. Then at most one element is offered: the first
///    of ring 1 in order.
/// 3. Ring 2 is looked at only if step 2 was reached and ring 1 had no
///    element that could be offered. Then at most one element is offered:
///    the first of ring 2 in order. `RING_MAX` is the deepest ring that
///    opens during work.
pub fn select(
    txn: &dyn Txn,
    env: &Env<'_>,
    view: &PointView<'_>,
    scene: &Scene<'_>,
    calls: &BTreeMap<NodeId, Call>,
    select_for: SelectFor,
) -> MemResult<Selection> {
    let config = env.config;
    let placed: Vec<Placed> = calls
        .values()
        .filter_map(|call| place(config, scene, call))
        .collect();
    let in_ring = |ring: u8| {
        let mut of_ring: Vec<&Placed> = placed.iter().filter(|p| p.ring == ring).collect();
        of_ring.sort_by(|a, b| order_in_ring(a, b));
        of_ring
    };
    let ring0 = in_ring(0);
    let ring1 = in_ring(1);
    let can0: Vec<&Placed> = ring0.iter().copied().filter(|p| p.can_offer).collect();
    let can1: Vec<&Placed> = if config.ring_max >= 1 {
        ring1.iter().copied().filter(|p| p.can_offer).collect()
    } else {
        Vec::new()
    };
    // Ring 2 is reached through the first RING1_FRONT of ring 1, counted
    // over all called elements of ring 1 whether or not they can be offered.
    let ring2 = |txn: &dyn Txn| -> MemResult<Vec<Placed>> {
        if config.ring_max < 2 {
            return Ok(Vec::new());
        }
        let front: Vec<NodeId> = ring1
            .iter()
            .take(usize::try_from(config.ring1_front).unwrap_or(usize::MAX))
            .map(|p| p.call.node.node)
            .collect();
        let taken: BTreeSet<NodeId> = placed.iter().map(|p| p.call.node.node).collect();
        let mut of_ring: Vec<Placed> = ring2_calls(txn, env, view, &front, &taken)?
            .iter()
            .filter_map(|call| place(config, scene, call))
            .filter(|p| p.ring == 2 && p.can_offer)
            .collect();
        of_ring.sort_by(order_in_ring);
        Ok(of_ring)
    };

    let mut selection = Selection::default();
    let allowance = match select_for {
        SelectFor::Read => {
            selection.pending.extend(can0.into_iter().cloned());
            selection.pending.extend(can1.into_iter().cloned());
            selection.pending.extend(ring2(txn)?);
            return Ok(selection);
        }
        SelectFor::Offer { allowance } => allowance,
    };
    if !can0.is_empty() {
        let lines: Vec<String> = can0
            .iter()
            .map(|p| line_of(config, &p.call, LineForm::GistThenWhy))
            .collect();
        let fit = lines_that_fit(&lines, allowance);
        for (at, (p, line)) in can0.iter().zip(lines).enumerate() {
            if at < fit {
                selection.offered.push(((*p).clone(), line));
            } else {
                selection.pending.push((*p).clone());
            }
        }
        selection.pending.extend(can1.into_iter().cloned());
        return Ok(selection);
    }
    if config.ring_max < 1 {
        return Ok(selection);
    }
    if !can1.is_empty() {
        let mut rest = can1.into_iter();
        if scene.all_answered
            && let Some(first) = rest.next()
        {
            let line = line_of(config, &first.call, LineForm::GistThenWhy);
            selection.offered.push((first.clone(), line));
        }
        selection.pending.extend(rest.cloned());
        return Ok(selection);
    }
    if scene.all_answered {
        let mut rest = ring2(txn)?.into_iter();
        if let Some(first) = rest.next() {
            let line = line_of(config, &first.call, LineForm::GistThenWhy);
            selection.offered.push((first, line));
        }
        selection.pending.extend(rest);
    }
    Ok(selection)
}

/// The pending list as stored with a point (section 9.5): each element
/// marked with its ring, and one that is there by recency alone marked
/// `recent`.
fn pending_entries(pending: &[Placed]) -> Vec<PendingEntry> {
    pending
        .iter()
        .map(|p| PendingEntry {
            node: p.call.node.node,
            ring: p.ring,
            recent: p.kind == ShowingKind::Recent,
        })
        .collect()
}

/// What the turn holds besides the calls, read from the store.
pub(crate) fn scene_of<'a>(
    txn: &dyn Txn,
    turn: &'a TurnRow,
    session: &SessionRow,
    now: RoundNo,
    h: f64,
) -> MemResult<(Scene<'a>, Vec<OccasionRecord>)> {
    let occasions = txn.occasions_of_turn(turn.number)?;
    let with_occasion = occasions.iter().map(|o| o.node).collect();
    // One shown for recall needs no answer, and holds nothing back.
    let all_answered = occasions
        .iter()
        .filter(|o| o.showing.kind == ShowingKind::Called)
        .all(|o| o.released || o.response.is_some());
    let at_rest = txn
        .rests_of_session(&turn.session)?
        .into_iter()
        .filter(|rest| session.turn_count < rest.rest_until)
        .map(|rest| rest.node)
        .collect();
    Ok((
        Scene {
            now,
            h,
            context: &turn.context,
            with_occasion,
            at_rest,
            all_answered,
            own_only: is_held(turn),
        },
        occasions,
    ))
}

/// Whether a turn is held (section 9.1): it carries no words of the
/// user's own and has made no action yet.
pub fn is_held(turn: &TurnRow) -> bool {
    turn.unspoken && turn.action_count == 0
}

/// What a point is computed from.
#[derive(Clone, Debug)]
pub struct PointInput<'a> {
    /// The open turn.
    pub turn: TurnNo,
    /// Which of the three points it is.
    pub kind: PointKind,
    /// For an action point, the action, already among the turn's actions.
    pub action: Option<&'a ActionRecord>,
    /// For a response point, the element responded to.
    pub responded: Option<NodeId>,
    /// The number of the reply that made the call that led to the point.
    pub reply: Option<u64>,
    /// A point made for the same request and printed with this one: the
    /// prompt point of the turn a long run was cut into, before the point
    /// of the action that cut it.
    pub with: Option<PointId>,
    /// What the point reads of meaning, prepared before the transaction.
    pub meaning: &'a PointMeaning,
    /// Transcript and position of the model's input, for the records.
    pub input_ref: Option<InputRef>,
    /// The model's identifier and version, for the records.
    pub model: Option<String>,
}

/// What a point did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointOutcome {
    /// The point id the reply carries.
    pub point: PointId,
    /// The triggers that fired at this point.
    pub fired: Vec<NodeId>,
    /// The elements offered, in the order offered.
    pub offered: Vec<NodeId>,
    /// The occasions opened for them, in the same order.
    pub occasions: Vec<OccasionId>,
    /// The elements re-presented (section 9.6).
    pub represented: Vec<NodeId>,
    /// The pending list as rebuilt.
    pub pending: Vec<PendingEntry>,
    /// The frame of kind `offered` to print, if there is anything in it.
    pub frame: Option<String>,
    /// The `seq` the point read (section 22.1, rule 7).
    pub seq_read: u64,
}

/// The open turn with this number, or a refusal.
fn open_turn(txn: &dyn Txn, number: TurnNo) -> MemResult<TurnRow> {
    txn.turn(number)?.filter(|turn| turn.open).ok_or_else(|| {
        MemError::refused(
            ErrorCode::BadArgument,
            format!("turn {} is not open", number.get()),
        )
    })
}

/// Computes one point of a turn (section 20.1, steps 2.1 to 2.4), as one
/// transaction's worth of work:
///
/// 1. Occasions of an earlier point that was never confirmed shown are
///    dropped (section 9.4).
/// 2. Triggers are tested: keyword, path and time triggers against the
///    input text and `now` at the prompt point; path and tool triggers
///    against the action at an action point (section 5.4). A trigger that
///    fired stays in the turn's context.
/// 3. The situations present are brought up to date (section 7.3).
/// 4. Calls and rings are computed for every element and trace (section
///    8). Elements at rest that are called are noted.
/// 5. The offered list is made; occasions are opened; the pending list is
///    rebuilt; re-presentations are made at an action point (sections 9.1
///    to 9.6).
///
/// No weight, no average and no store-wide value is changed.
pub fn make_point(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    input: &PointInput<'_>,
) -> MemResult<PointOutcome> {
    let config = env.config;
    // The calls of one reply are made together, and the point of one may
    // be asked for before the point of another is confirmed: those are
    // not yet known to be unshown. That holds for the reply to an answer
    // as for the point before an action.
    let beside = input.reply.filter(|_| input.kind != PointKind::Prompt);
    let dropped = drop_unshown(txn, input.turn, beside, input.with)?;
    let mut turn = open_turn(txn, input.turn)?;
    turn.dropped = turn
        .dropped
        .saturating_add(u32::try_from(dropped).unwrap_or(u32::MAX));
    let wide = rows::store_wide(txn, config)?;
    let now = wide.now();
    let session = txn.session(&turn.session)?.unwrap_or_else(|| SessionRow {
        id: turn.session.clone(),
        ..SessionRow::default()
    });
    let folder = session.working_folder.as_deref();

    let fired = match (input.kind, input.action) {
        (PointKind::Prompt, _) => {
            let mut fired =
                fired_by_input(txn, &input.meaning.trigger_text, folder, env.windows_paths)?;
            fired.extend(fired_by_time(txn, now)?);
            fired.sort_unstable();
            fired.dedup();
            fired
        }
        (PointKind::Action, Some(action)) => {
            fired_by_action(txn, config, action, folder, env.windows_paths)?
        }
        (PointKind::Action, None) => {
            return Err(MemError::refused(
                ErrorCode::BadArgument,
                "an action point needs its action",
            ));
        }
        (PointKind::Response, _) => Vec::new(),
    };
    for trigger in &fired {
        make_present(&mut turn.context, *trigger, NodeKind::Trigger, 1.0);
    }

    let calibration = if input.meaning.failed {
        None
    } else {
        rows::calibration_in_use(txn, env, &wide)?
    };
    update_situations(
        txn,
        env,
        calibration.as_ref(),
        &wide,
        input.meaning.vector.as_ref(),
        &mut turn.context,
    )?;

    let view = PointView {
        now,
        context: &turn.context,
        vector: input.meaning.vector.as_ref(),
        identifying: &input.meaning.identifying,
        calibration: calibration.as_ref(),
    };
    let calls = compute_calls(txn, env, &view)?;
    let (scene, occasions) = scene_of(txn, &turn, &session, now, wide.h)?;
    // The first action of a turn that was held: what waited for it is
    // offered now, with the allowance the prompt point would have had.
    let released = input.kind == PointKind::Action
        && turn.unspoken
        && input.action.is_some_and(|action| action.index == 1);
    let room = if released {
        PointKind::Prompt
    } else {
        input.kind
    };
    let selection = select(
        txn,
        env,
        &view,
        &scene,
        &calls,
        SelectFor::Offer {
            allowance: allowance(config, room),
        },
    )?;
    let mut called_at_rest: BTreeSet<NodeId> = turn.called_at_rest.iter().copied().collect();
    called_at_rest.extend(
        calls
            .values()
            .filter(|call| call.called() && scene.at_rest.contains(&call.node.node))
            .map(|call| call.node.node),
    );

    let point = PointId(ids.take(IdKind::Point)?);
    let mut outcome = PointOutcome {
        point,
        fired: fired.clone(),
        seq_read: wide.seq,
        ..PointOutcome::default()
    };
    let mut lines: Vec<String> = Vec::new();
    // Those shown for recall alone: they need no answer, and stand apart
    // under a line that says so (section 9.3).
    let mut recalled: Vec<String> = Vec::new();

    // Each element offered gets an occasion (section 9.4).
    for (placed, line) in &selection.offered {
        let mut node = placed.call.node.clone();
        let undo = ShownUndo {
            last_shown: node.last_shown,
            last_slow: node.last_slow,
            time_fired: node.time_fired,
            state: node.state,
            lease_until: node.lease_until,
            lease_trigger: node.lease_trigger,
            lease_c: node.lease_c,
        };
        node.last_shown = Some(turn.number);
        if placed.slow || placed.kind == ShowingKind::Recent {
            node.last_slow = Some(now);
        }
        if placed.call.time_fired {
            node.time_fired = Some(now);
        }
        if placed.ends_lease {
            node.state = ElementState::Active;
            node.lease_until = None;
            node.lease_trigger = None;
            node.lease_c = None;
        }
        txn.put_element_node(&node)?;
        let id = OccasionId(ids.take(IdKind::Occasion)?);
        txn.put_occasion(&OccasionRecord {
            seat: rows::seat(txn),
            id,
            element: node.current,
            node: node.node,
            session: Some(turn.session.clone()),
            source: OccasionSource::Work,
            turn: Some(turn.number),
            round: Some(turn.round),
            point: Some(point),
            showing: Showing {
                kind: placed.kind,
                ring: Some(placed.ring),
                ways: placed.call.ways(config),
                slow_return: placed.slow,
                c: placed.c(config),
                rel: placed.call.order_rel(),
                near: placed.call.near,
                context: turn.context.clone(),
            },
            input_ref: input.input_ref.clone(),
            presentations: 1,
            model: input.model.clone(),
            meaning_by: wide.meaning_by.clone(),
            provisional: Some(undo),
            ..OccasionRecord::default()
        })?;
        outcome.offered.push(node.node);
        outcome.occasions.push(id);
        if placed.kind == ShowingKind::Recent {
            recalled.push(line.clone());
        } else {
            lines.push(line.clone());
        }
    }

    // Re-presentations (section 9.6): not new occasions, outside the
    // allowance, and they delay and deny nothing.
    if input.kind == PointKind::Action {
        for occasion in &occasions {
            if let Some(line) = represent(txn, config, occasion, &fired)? {
                outcome.represented.push(occasion.node);
                lines.push(line);
            }
        }
    }

    // The program's own line on how to answer stands first wherever there
    // is an element to answer (section 9.3): in full until the session
    // has been shown it, and again after a turn that left an offered
    // element unanswered; otherwise in its short form.
    let mut told = false;
    if !lines.is_empty() {
        told = !session.told;
        let directive = if told { ANSWER_DIRECTIVE } else { ANSWER_SHORT };
        lines.insert(0, directive.to_owned());
    }
    if !recalled.is_empty() {
        lines.push(RECALL_LINE.to_owned());
        lines.append(&mut recalled);
    }
    outcome.pending = pending_entries(&selection.pending);
    // How many wait is said with what is offered, and where a turn's work
    // opens: the prompt point of a turn that is not held, and the first
    // action of one that was. A frame of that count alone is not printed
    // at every action, nor at a notice that may bring no work.
    let opens = match input.kind {
        PointKind::Prompt => !is_held(&turn),
        _ => released,
    };
    if !outcome.pending.is_empty() && (!lines.is_empty() || opens) {
        lines.push(pending_note(outcome.pending.len()));
    }
    if !lines.is_empty() {
        outcome.frame = Some(frame(FrameKind::Offered, &lines));
    }

    let index = u32::try_from(txn.points_of_turn(turn.number)?.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    let mut shown_here = outcome.offered.clone();
    shown_here.extend(outcome.represented.iter().copied());
    txn.put_point(&PointRecord {
        id: point,
        turn: turn.number,
        index,
        kind: input.kind,
        action: input.action.map(|action| action.index),
        responded: input.responded,
        reply: input.reply,
        context: turn.context.clone(),
        offered: shown_here,
        pending: outcome.pending.clone(),
        shown: false,
        told,
        rate_full: false,
        look_full: false,
    })?;
    turn.called_at_rest = called_at_rest.into_iter().collect();
    txn.put_turn(&turn)?;
    Ok(outcome)
}

/// Makes the re-presentation an occasion is due at an action point, if any
/// (section 9.6), and gives its line.
///
/// | Salience | How the element is shown |
/// |---|---|
/// | 0 | Once, as the gist then `why` |
/// | 1 | While it has no response: once more at the next action point whose action fires one of its own triggers, as `why` then the gist |
/// | 2 | While it has no response: a second time, at the matching action point after that, as the question |
///
/// A stub is re-presented by its gist. `fired` holds the triggers this
/// action fired.
fn represent(
    txn: &mut dyn Txn,
    config: &Config,
    occasion: &OccasionRecord,
    fired: &[NodeId],
) -> MemResult<Option<String>> {
    if occasion.released
        || occasion.response.is_some()
        || occasion.provisional.is_some()
        || occasion.showing.kind == ShowingKind::Fetched
    {
        return Ok(None);
    }
    let Some(node) = txn.element_node(occasion.node)? else {
        return Ok(None);
    };
    if !node.kind.is_procedure_like() {
        return Ok(None);
    }
    let form = match (occasion.presentations, node.salience) {
        (1, salience) if salience >= 1 => LineForm::WhyThenGist,
        (2, salience) if salience >= 2 => LineForm::Question,
        _ => return Ok(None),
    };
    let version = rows::current_version(txn, &node)?;
    if !version.triggers.iter().any(|own| fired.contains(own)) {
        return Ok(None);
    }
    let line = element_line(
        config,
        &LineOf {
            id: version.id,
            kind: version.kind,
            gist: &version.gist,
            do_: version.do_.as_deref(),
            why: version.why.as_deref(),
            gist_alone: node.form == ElementForm::Stub || rows::is_trace(&node),
        },
        form,
    );
    let mut shown_again = occasion.clone();
    shown_again.presentations = shown_again.presentations.saturating_add(1);
    txn.put_occasion(&shown_again)?;
    Ok(Some(line))
}

/// Confirms that the client printed the lines of a point (section 9.4,
/// "Shown or not"): its occasions stop being provisional. A point id no
/// point has is refused with `unknown_id`. Confirming twice, or confirming
/// a point whose occasions were already dropped, changes nothing more.
pub fn confirm_shown(txn: &mut dyn Txn, point: PointId) -> MemResult<()> {
    let mut record = txn.point(point)?.ok_or_else(|| {
        MemError::refused(
            ErrorCode::UnknownId,
            format!("no point has the id p{}", point.get()),
        )
    })?;
    for mut occasion in txn.occasions_of_turn(record.turn)? {
        if occasion.point == Some(point) && occasion.provisional.is_some() {
            occasion.provisional = None;
            txn.put_occasion(&occasion)?;
        }
    }
    // Confirmed a second time, a point tells the session nothing more.
    if record.shown {
        return Ok(());
    }
    record.shown = true;
    txn.put_point(&record)?;
    // What reached the model in full is from here said shortly: how to
    // answer (section 9.3), the rating question (section 14) and how to
    // look back (section 14.1).
    if (record.told || record.rate_full || record.look_full)
        && let Some(turn) = txn.turn(record.turn)?
        && let Some(mut session) = txn.session(&turn.session)?
    {
        let before = (session.told, session.heard);
        if record.told {
            session.told = true;
            session.heard.missed = 0;
        }
        session.heard.rate |= record.rate_full;
        session.heard.look |= record.look_full;
        if before != (session.told, session.heard) {
            txn.put_session(&session)?;
        }
    }
    Ok(())
}

/// Drops the occasions of every point of a turn that was not confirmed
/// shown (section 9.4, "Shown or not"; section 13, step 1), but for the
/// points of the reply `beside`, whose confirmation may still be on its
/// way, and the point `with`, which is printed with the one being made:
/// they are treated as never opened. `last_shown`, `last_slow` and `time_fired` are
/// put back, a lease or `standing` state that the offer ended is put back,
/// a re-presentation made at the point is taken back, the elements can be
/// offered again, and nothing is charged. Called when the session's next
/// request, or the turn close, arrives before the confirmation. Gives how
/// many occasions were dropped.
pub fn drop_unshown(
    txn: &mut dyn Txn,
    turn: TurnNo,
    beside: Option<u64>,
    with: Option<PointId>,
) -> MemResult<usize> {
    let mut dropped = 0usize;
    for mut point in txn.points_of_turn(turn)? {
        if point.shown || point.offered.is_empty() {
            continue;
        }
        if (beside.is_some() && point.reply == beside) || Some(point.id) == with {
            continue;
        }
        for occasion in txn.occasions_of_turn(turn)? {
            if occasion.point == Some(point.id) {
                let Some(undo) = &occasion.provisional else {
                    continue;
                };
                if let Some(mut node) = txn.element_node(occasion.node)? {
                    node.last_shown = undo.last_shown;
                    node.last_slow = undo.last_slow;
                    node.time_fired = undo.time_fired;
                    if node.state == ElementState::Active && undo.state != ElementState::Active {
                        node.state = undo.state;
                        node.lease_until = undo.lease_until;
                        node.lease_trigger = undo.lease_trigger;
                        node.lease_c = undo.lease_c;
                    }
                    txn.put_element_node(&node)?;
                }
                txn.delete_occasion(occasion.id)?;
                dropped += 1;
            } else if point.offered.contains(&occasion.node) && occasion.presentations > 1 {
                // Re-presented at this point: that showing did not reach
                // the model either.
                let mut earlier = occasion.clone();
                earlier.presentations -= 1;
                txn.put_occasion(&earlier)?;
            }
        }
        point.offered.clear();
        txn.put_point(&point)?;
    }
    Ok(dropped)
}

/// What a read of the pending list gives.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PendingRead {
    /// The list, in ring order and then the order of section 9.2.
    pub entries: Vec<PendingEntry>,
    /// The frame of kind `pending` to print.
    pub frame: String,
}

/// `mem pending` (section 9.5): every element that could be offered at the
/// latest point and was not, ring 2 included, each marked with its ring
/// and one there by recency alone marked `recent`. Reading it is exposure:
/// it writes an exposure record, opens no occasion and changes nothing
/// else. `meaning` is the context of the latest point, prepared again
/// before the transaction. With no open turn the list is empty.
pub fn read_pending(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    origin: &Origin<'_>,
    turn: Option<TurnNo>,
    meaning: &PointMeaning,
) -> MemResult<PendingRead> {
    let config = env.config;
    let wide = rows::store_wide(txn, config)?;
    let now = wide.now();
    let mut pending: Vec<Placed> = Vec::new();
    let open = match turn {
        Some(number) => txn.turn(number)?.filter(|turn| turn.open),
        None => None,
    };
    if let Some(turn) = &open {
        let session = txn.session(&turn.session)?.unwrap_or_else(|| SessionRow {
            id: turn.session.clone(),
            ..SessionRow::default()
        });
        let calibration = if meaning.failed {
            None
        } else {
            rows::calibration_in_use(txn, env, &wide)?
        };
        let view = PointView {
            now,
            context: &turn.context,
            vector: meaning.vector.as_ref(),
            identifying: &meaning.identifying,
            calibration: calibration.as_ref(),
        };
        let calls = compute_calls(txn, env, &view)?;
        let (scene, _) = scene_of(txn, turn, &session, now, wide.h)?;
        pending = select(txn, env, &view, &scene, &calls, SelectFor::Read)?.pending;
    }
    let entries = pending_entries(&pending);
    let lines: Vec<String> = pending
        .iter()
        .map(|p| {
            let mark = if p.kind == ShowingKind::Recent {
                "recent".to_owned()
            } else {
                format!("ring {}", p.ring)
            };
            format!(
                "[{mark}] {}",
                line_of(config, &p.call, LineForm::GistThenWhy)
            )
        })
        .collect();
    write_exposure(
        txn,
        ids,
        now,
        origin,
        open.as_ref().map(|turn| turn.number),
        ExposureDetail::Pending {
            listed: entries.iter().map(|entry| entry.node).collect(),
        },
    )?;
    Ok(PendingRead {
        entries,
        frame: frame(FrameKind::Pending, &lines),
    })
}

#[cfg(test)]
#[path = "offer_tests.rs"]
mod tests;
