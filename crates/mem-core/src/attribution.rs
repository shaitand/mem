// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Attention as the store reads it (SPEC.md section 11).
//!
//! The report is the `AttentionReport` of `mem-types`; reading a transcript
//! to make one is the `mem-attention` crate's work. Here are: the checks
//! that refuse a report; one method and one unit for a round; the placing
//! of a command in a step; the three ways a step operates on an element; the
//! equal split of a step's thinking; an occasion's attention and how much
//! of it a fade call cancelled; and when an element is in hand.
//!
//! Attribution is worked out again from the whole of the latest report each
//! time one is taken in, so taking the same report twice changes nothing.

use crate::Env;
use crate::context::make_present;
use crate::context_text::context_text;
use crate::records::open_fetched;
use crate::rows;
use crate::transaction::IdPool;
use mem_types::{
    AttentionPart, AttentionReport, CommandRecord, ElementNode, ErrorCode, ExposureDetail,
    MemError, MemResult, NodeId, NodeKind, OccasionRecord, PassRow, PointKind, ReportOwner,
    ReportStep, ShowingKind, TurnRow, Txn,
};
use std::collections::{BTreeMap, BTreeSet};

/// The name a command of the idle pass is logged under: `begin`.
pub const OP_IDLE_BEGIN: &str = "idle begin";
/// The name a command of the idle pass is logged under: `next`.
pub const OP_IDLE_NEXT: &str = "idle next";
/// The name a command of the idle pass is logged under: `end`.
pub const OP_IDLE_END: &str = "idle end";
/// The name a response is logged under, in a turn and in a pass.
pub const OP_RESPOND: &str = "respond";

fn refused(message: impl Into<String>) -> MemError {
    MemError::refused(ErrorCode::RefusedReport, message)
}

/// An element shown, with the words its texts are matched by: its node,
/// the ids it is written with, the identifying words of its gist, and the
/// identifying words of its other fields.
type ShownText = (NodeId, Vec<String>, BTreeSet<String>, Vec<String>);

/// Refuses a report whose step numbers are not 1 to n in order, whose
/// amounts are negative, or whose amounts do not sum to `total` (section
/// 11). An amount that is not whole does not parse. The method and unit are
/// checked against the round's by [`check_method`].
pub fn check_report(report: &AttentionReport) -> MemResult<()> {
    let mut sum: i64 = 0;
    for (at, step) in report.steps.iter().enumerate() {
        let expected = u64::try_from(at).unwrap_or(u64::MAX).saturating_add(1);
        if step.number != expected {
            return Err(refused(format!(
                "step numbers must run from 1 in order: found {} where {expected} belongs",
                step.number
            )));
        }
        if step.amount < 0 {
            return Err(refused(format!(
                "step {} has a negative amount",
                step.number
            )));
        }
        sum = sum
            .checked_add(step.amount)
            .ok_or_else(|| refused("the amounts are too large to add"))?;
    }
    if report.total < 0 || sum != report.total {
        return Err(refused(format!(
            "the amounts sum to {sum} and the total is {}",
            report.total
        )));
    }
    Ok(())
}

/// Refuses a report whose method or unit differs from the round's (section
/// 11: a round uses one method).
pub fn check_method(
    round_method: Option<&str>,
    round_unit: Option<&str>,
    report: &AttentionReport,
) -> MemResult<()> {
    if round_method.is_some_and(|method| method != report.method)
        || round_unit.is_some_and(|unit| unit != report.unit)
    {
        return Err(refused(format!(
            "the round is measured by {} in {}, and this report is by {} in {}",
            round_method.unwrap_or("?"),
            round_unit.unwrap_or("?"),
            report.method,
            report.unit
        )));
    }
    Ok(())
}

/// The step of a turn a reply is: 1 at the turn's first reply (section 4,
/// "Step"). A reply before the turn's first is no step of it.
pub fn step_of_reply(first_reply: Option<u64>, reply: Option<u64>) -> Option<u64> {
    let first = first_reply.unwrap_or(1);
    reply?.checked_sub(first).map(|past| past + 1)
}

/// The step of a turn that made a call: the step among whose calls the
/// report lists it, else the step its reply number gives. The report is
/// read from the finished transcript, so it places a call that was logged
/// before the reply making it could be numbered.
fn step_of_call(
    report: &AttentionReport,
    first_reply: Option<u64>,
    reply: Option<u64>,
    call_id: Option<&str>,
) -> Option<u64> {
    call_id
        .and_then(|id| {
            report.steps.iter().find(|step| {
                step.calls
                    .iter()
                    .any(|call| call.call_id.as_deref() == Some(id))
            })
        })
        .map(|step| step.number)
        .or_else(|| step_of_reply(first_reply, reply))
}

/// Way 3 of section 11: the steps an element is before the model in, from
/// the step after `shown` up to and including the first step after it
/// that answers the element. With no answer there are none.
fn steps_before_the_model(shown: u64, answers: &[u64]) -> Option<(u64, u64)> {
    let answer = answers.iter().copied().filter(|step| *step > shown).min()?;
    Some((shown + 1, answer))
}

/// One element a step may operate on through its text (section 11, way 2).
#[derive(Clone, Debug)]
struct Shown {
    node: NodeId,
    /// The ids of its versions as printed, in lower case.
    ids: Vec<String>,
    /// The identifying words of its gist that are in neither the context
    /// text nor the text of any other element shown.
    words: Vec<String>,
    /// The step in which its occasion was opened; steps after it can match.
    opened: u64,
    /// The review it belongs to, in an idle pass.
    review: Option<u32>,
}

/// The lower-case tokens of a text made of letters and digits.
fn tokens(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The elements shown, with what in a step's text names each.
fn shown_elements(
    txn: &dyn Txn,
    env: &Env<'_>,
    occasions: &[(NodeId, u64, Option<u32>)],
    context_words: &BTreeSet<String>,
) -> MemResult<Vec<Shown>> {
    let mut texts: Vec<ShownText> = Vec::new();
    for (node, _, _) in occasions {
        let Some(row) = txn.element_node(*node)? else {
            continue;
        };
        let version = rows::current_version(txn, &row)?;
        let ids = txn
            .element_versions_of(*node)?
            .iter()
            .map(|v| format!("e{}", v.id.get()))
            .collect();
        let mut all = version.gist.clone();
        for part in [&version.why, &version.do_].into_iter().flatten() {
            all.push(' ');
            all.push_str(part);
        }
        let all_words: BTreeSet<String> = env.words.words(&all).into_iter().collect();
        texts.push((
            *node,
            ids,
            all_words,
            env.words.identifying_words(&version.gist),
        ));
    }
    let mut shown = Vec::new();
    for (at, (node, ids, _, identifying)) in texts.iter().enumerate() {
        let (_, opened, review) = occasions
            .iter()
            .find(|(n, _, _)| n == node)
            .copied()
            .unwrap_or((*node, 0, None));
        let words = identifying
            .iter()
            .filter(|word| !context_words.contains(*word))
            .filter(|word| {
                !texts.iter().enumerate().any(|(other, (_, _, theirs, _))| {
                    // In a pass only the elements of the same review are
                    // shown together.
                    other != at
                        && occasions.get(other).map(|o| o.2) == Some(review)
                        && theirs.contains(*word)
                })
            })
            .cloned()
            .collect();
        shown.push(Shown {
            node: *node,
            ids: ids.clone(),
            words,
            opened,
            review,
        });
    }
    Ok(shown)
}

/// The thinking of each step given to the elements it operates on, split
/// equally (section 11, "Attribution by step"). `named` holds, for each
/// step, the elements its memory commands name (way 1). `review_of` gives
/// the review a step belongs to in an idle pass. `takes` says whether an
/// element takes a part of a step.
fn split_steps(
    env: &Env<'_>,
    steps: &[&ReportStep],
    named: &BTreeMap<u64, BTreeSet<NodeId>>,
    shown: &[Shown],
    review_of: &dyn Fn(u64) -> Option<u32>,
    takes: &dyn Fn(NodeId, u64) -> bool,
) -> BTreeMap<NodeId, Vec<(u64, f64)>> {
    let mut parts: BTreeMap<NodeId, Vec<(u64, f64)>> = BTreeMap::new();
    for step in steps {
        let mut on: BTreeSet<NodeId> = named.get(&step.number).cloned().unwrap_or_default();
        if let Some(text) = &step.text {
            let ids = tokens(text);
            let words: BTreeSet<String> = env.words.words(text).into_iter().collect();
            let review = review_of(step.number);
            for element in shown {
                if element.opened >= step.number || element.review != review {
                    continue;
                }
                if element.ids.iter().any(|id| ids.contains(id))
                    || element.words.iter().any(|word| words.contains(word))
                {
                    on.insert(element.node);
                }
            }
        }
        let on: Vec<NodeId> = on
            .into_iter()
            .filter(|node| takes(*node, step.number))
            .collect();
        if on.is_empty() || step.amount <= 0 {
            continue;
        }
        let part = step.amount as f64 / on.len() as f64;
        for node in on {
            parts.entry(node).or_default().push((step.number, part));
        }
    }
    parts
}

/// Writes the attention of an occasion from its parts, with what fade calls
/// cancelled: every part of a step up to and including `cancel_to`.
fn set_attention(
    occasion: &mut OccasionRecord,
    parts: &[(u64, f64)],
    cancel_to: Option<u64>,
    commands: u64,
) {
    let mut attention = mem_types::OccasionAttention {
        elapsed_ms: occasion.attention.elapsed_ms,
        commands,
        ..Default::default()
    };
    for (step, amount) in parts {
        let cancelled = if cancel_to.is_some_and(|k| *step <= k) {
            *amount
        } else {
            0.0
        };
        attention.amount += amount;
        attention.cancelled += cancelled;
        attention.parts.push(AttentionPart {
            step: *step,
            amount: *amount,
            cancelled,
        });
    }
    occasion.attention = attention;
}

/// The steps of a turn's report that belong to an idle pass the turn was
/// set aside for: those after the step that made `begin`, up to and
/// including the one that made `end` (section 17).
fn set_aside_steps(turn: &TurnRow, commands: &[CommandRecord]) -> Vec<(u64, u64)> {
    let mut ranges = Vec::new();
    let mut begun: Option<u64> = None;
    for command in commands {
        let Some(step) = step_of_reply(turn.first_reply, command.reply) else {
            continue;
        };
        if command.op == OP_IDLE_BEGIN {
            begun = Some(step);
        } else if command.op == OP_IDLE_END
            && let Some(from) = begun.take()
        {
            ranges.push((from, step));
        }
    }
    if let Some(from) = begun {
        ranges.push((from, u64::MAX));
    }
    ranges
}

/// Whether an element takes a part of a step: it was live when the step
/// began, or it is a trace shown this turn (section 11).
fn takes_part(row: Option<&ElementNode>, has_occasion: bool, step: u64, last_named: u64) -> bool {
    match row {
        Some(row) if row.state.is_live() => true,
        Some(row) if rows::is_trace(row) => has_occasion,
        // It left the live set in this turn: by the command of a step, so it
        // was live when that step began.
        Some(_) => step <= last_named,
        None => false,
    }
}

/// Works out the attention of every occasion of an open turn from the
/// latest report stored for it (sections 11 and 13, steps 2 and 3), and
/// brings the elements in hand into the turn's context. The turn row is
/// changed in place and written by the caller. With no report stored
/// nothing changes.
pub fn attribute_turn(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    turn: &mut TurnRow,
) -> MemResult<()> {
    let Some(report) = txn.report(ReportOwner::Turn(turn.number))? else {
        return Ok(());
    };
    let wide = rows::store_wide(txn, env.config)?;
    let commands = txn.commands_of_turn(turn.number)?;
    let aside = set_aside_steps(turn, &commands);
    let in_pass = |step: u64| aside.iter().any(|(from, to)| step > *from && step <= *to);
    let steps: Vec<&ReportStep> = report
        .steps
        .iter()
        .filter(|step| !in_pass(step.number))
        .collect();
    let total: u64 = steps
        .iter()
        .map(|step| u64::try_from(step.amount).unwrap_or(0))
        .sum();

    // Way 1: the elements the memory commands of each step name.
    let mut named: BTreeMap<u64, BTreeSet<NodeId>> = BTreeMap::new();
    let mut last_named: BTreeMap<NodeId, u64> = BTreeMap::new();
    let mut command_count: BTreeMap<NodeId, u64> = BTreeMap::new();
    let place = |reply: Option<u64>, call_id: Option<&str>| {
        step_of_call(&report, turn.first_reply, reply, call_id)
    };
    // The steps that answer each element: way 3 ends at the first of them.
    let mut answers: BTreeMap<NodeId, Vec<u64>> = BTreeMap::new();
    for command in commands.iter().filter(|c| !c.action && c.pass.is_none()) {
        for node in &command.names {
            *command_count.entry(*node).or_default() += 1;
        }
        let Some(step) = place(command.reply, command.call_id.as_deref()) else {
            continue;
        };
        if in_pass(step) {
            continue;
        }
        // One the command ended without naming it was live when this step
        // began, and takes no part after it.
        for node in &command.ended {
            let last = last_named.entry(*node).or_default();
            *last = (*last).max(step);
        }
        for node in &command.names {
            named.entry(step).or_default().insert(*node);
            let last = last_named.entry(*node).or_default();
            *last = (*last).max(step);
            if command.op == OP_RESPOND {
                answers.entry(*node).or_default().push(step);
            }
        }
    }

    // An element named by a memory command with no occasion in the turn has
    // a `fetched` occasion from that step (section 13, step 2).
    let mut occasions = txn.occasions_of_turn(turn.number)?;
    for (step, nodes) in &named {
        for node in nodes {
            if occasions.iter().any(|o| o.node == *node) {
                continue;
            }
            let Some(row) = txn.element_node(*node)? else {
                continue;
            };
            if open_fetched(txn, ids, &wide, &row, turn, Some(*step), true)?.is_some() {
                occasions = txn.occasions_of_turn(turn.number)?;
            }
        }
    }

    // Way 2: what in a step's text names an element already shown.
    let points = txn.points_of_turn(turn.number)?;
    let actions = txn.actions_of_turn(turn.number)?;
    // The step in which an occasion was opened: 0 at the prompt, before
    // any step; at an action point, the step that made the action. `None`
    // where the point cannot be placed in a step.
    let opened_in = |occasion: &OccasionRecord| -> Option<u64> {
        if let Some(step) = occasion.opened_step {
            return Some(step);
        }
        let Some(point) = occasion
            .point
            .and_then(|id| points.iter().find(|p| p.id == id))
        else {
            return Some(0);
        };
        if point.kind == PointKind::Prompt {
            return Some(0);
        }
        let action = point
            .action
            .and_then(|index| actions.iter().find(|a| a.index == index));
        place(
            point.reply.or(action.and_then(|a| a.reply)),
            action.and_then(|a| a.call_id.as_deref()),
        )
    };
    let opened_at = |occasion: &OccasionRecord| opened_in(occasion).unwrap_or(0);

    // Way 3: an element the memory showed is before the model from the
    // step after its showing up to the step that answers it.
    for occasion in occasions
        .iter()
        .filter(|o| o.showing.kind != ShowingKind::Fetched)
    {
        let Some(shown) = opened_in(occasion) else {
            continue;
        };
        let answered = answers.get(&occasion.node).map_or(&[][..], Vec::as_slice);
        if let Some((from, to)) = steps_before_the_model(shown, answered) {
            for step in steps.iter().filter(|s| s.number >= from && s.number <= to) {
                named.entry(step.number).or_default().insert(occasion.node);
            }
        }
    }

    let shown_list: Vec<(NodeId, u64, Option<u32>)> = occasions
        .iter()
        .map(|o| (o.node, opened_at(o), None))
        .collect();
    let has_text = steps.iter().any(|step| step.text.is_some());
    let shown = if has_text {
        let whole = context_text(env.config, &turn.input_text, &actions).whole();
        let context_words: BTreeSet<String> = env.words.words(&whole).into_iter().collect();
        shown_elements(txn, env, &shown_list, &context_words)?
    } else {
        Vec::new()
    };

    let mut node_rows: BTreeMap<NodeId, Option<ElementNode>> = BTreeMap::new();
    for node in occasions.iter().map(|o| o.node) {
        node_rows.insert(node, txn.element_node(node)?);
    }
    let with_occasion: BTreeSet<NodeId> = occasions.iter().map(|o| o.node).collect();
    // One merged away by no command of this turn, in a pass begun from it
    // or by another session, was live in every step the turn has: what
    // was measured on it stands (section 32.4).
    let ended_here: BTreeSet<NodeId> = commands
        .iter()
        .flat_map(|command| command.ended.iter().copied())
        .collect();
    for (node, row) in &node_rows {
        if row.as_ref().is_some_and(|row| row.merged_into.is_some()) && !ended_here.contains(node) {
            last_named.insert(*node, u64::MAX);
        }
    }
    let takes = |node: NodeId, step: u64| {
        takes_part(
            node_rows.get(&node).and_then(Option::as_ref),
            with_occasion.contains(&node),
            step,
            last_named.get(&node).copied().unwrap_or(0),
        )
    };
    let parts = split_steps(env, &steps, &named, &shown, &|_| None, &takes);

    // What fade calls of this turn cancelled: up to and including step `k`.
    let mut cancel_to: BTreeMap<NodeId, u64> = BTreeMap::new();
    for exposure in txn.exposures_of_turn(turn.number)? {
        if let ExposureDetail::Fade(fade) = &exposure.detail
            && fade.pass.is_none()
        {
            let k = cancel_to.entry(fade.node).or_default();
            *k = (*k).max(fade.k);
        }
    }

    for mut occasion in occasions {
        let before = occasion.attention.clone();
        let node = occasion.node;
        set_attention(
            &mut occasion,
            parts.get(&node).map_or(&[][..], Vec::as_slice),
            cancel_to.get(&node).copied(),
            command_count.get(&node).copied().unwrap_or(0),
        );
        if unused(&occasion) || occasion.context_of.is_some() {
            // Answered as having no bearing on the work, or as seen and
            // no more: it is not in hand, whatever thought the answer
            // took (section 7.3). Nor
            // is one that is only being looked back at: that thought is
            // about an earlier turn, not the work in hand (section 14.1).
            turn.context
                .retain(|entry| entry.node != occasion.node || entry.kind != NodeKind::Element);
        } else if occasion.attention.amount > 0.0 {
            // In hand as of this report (section 13, step 4), whether or not
            // a fade call cancelled the attention (section 15).
            make_present(&mut turn.context, occasion.node, NodeKind::Element, 1.0);
        }
        if occasion.attention != before {
            txn.put_occasion(&occasion)?;
        }
    }
    turn.total_thinking = total;
    turn.measured = total > 0;
    turn.method = Some(report.method.clone());
    turn.unit = Some(report.unit.clone());
    Ok(())
}

/// Takes in an attention report for an open turn (section 11): it is
/// checked, checked against the round's one method and unit, stored as the
/// turn's latest, and attributed. The round takes its method from the first
/// report of a measured turn. The turn row is changed in place and written
/// by the caller.
pub fn take_turn_report(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    turn: &mut TurnRow,
    report: &AttentionReport,
) -> MemResult<()> {
    check_report(report)?;
    if let Some(mut round) = txn.round(turn.round)? {
        check_method(round.method.as_deref(), round.unit.as_deref(), report)?;
        if round.method.is_none() && report.total > 0 {
            round.method = Some(report.method.clone());
            round.unit = Some(report.unit.clone());
            txn.put_round(&round)?;
        }
    }
    txn.put_report(ReportOwner::Turn(turn.number), report)?;
    attribute_turn(txn, env, ids, turn)
}

/// The step of a pass a reply is: the step after the one that made `begin`
/// is 1 (section 17). With no `begin` logged with a reply, the reply's own
/// number.
pub(crate) fn pass_step(begin_reply: Option<u64>, reply: Option<u64>) -> Option<u64> {
    match begin_reply {
        Some(begin) => reply?.checked_sub(begin),
        None => reply,
    }
}

/// What the report of an idle pass gives (section 17, "Attention in the
/// pass").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PassAttention {
    /// All the thinking of the pass.
    pub total: u64,
    /// Whether a report was stored for the pass.
    pub reported: bool,
}

/// The review a step of a pass belongs to: the steps after one `next`, up
/// to and including the step that makes the following `next` or `end`.
fn review_of_step(next_steps: &[u64], step: u64) -> Option<u32> {
    let before = next_steps.iter().filter(|next| **next < step).count();
    u32::try_from(before).ok().filter(|review| *review > 0)
}

/// Works out the attention of every occasion of an idle pass from the
/// latest report stored for it (section 17): as in a turn, with the pass in
/// place of the turn and each review in place of the context.
pub fn attribute_pass(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    pass: &PassRow,
) -> MemResult<PassAttention> {
    let Some(report) = txn.report(ReportOwner::Pass(pass.id))? else {
        return Ok(PassAttention::default());
    };
    let commands = txn.commands_of_pass(pass.id)?;
    let begin_reply = commands
        .iter()
        .find(|c| c.op == OP_IDLE_BEGIN)
        .and_then(|c| c.reply);
    let mut next_steps: Vec<u64> = commands
        .iter()
        .filter(|c| c.op == OP_IDLE_NEXT)
        .filter_map(|c| pass_step(begin_reply, c.reply))
        .collect();
    next_steps.sort_unstable();
    let review_of = |step: u64| review_of_step(&next_steps, step);

    let mut occasions = txn.occasions_of_pass(pass.id)?;
    occasions.sort_by_key(|o| o.id);
    let mut named: BTreeMap<u64, BTreeSet<NodeId>> = BTreeMap::new();
    let mut command_count: BTreeMap<NodeId, u64> = BTreeMap::new();
    let mut answers: BTreeMap<(NodeId, Option<u32>), Vec<u64>> = BTreeMap::new();
    for command in commands.iter().filter(|c| !c.action) {
        for node in &command.names {
            *command_count.entry(*node).or_default() += 1;
        }
        let Some(step) = pass_step(begin_reply, command.reply) else {
            continue;
        };
        if command.op == OP_IDLE_NEXT || command.op == OP_IDLE_BEGIN {
            continue;
        }
        let review = review_of(step);
        // The step that merges an element under review away operates on
        // it too: what it measures there is the kept element's at the end
        // of the pass, whether or not that one is under review (section
        // 32.4).
        for node in command.names.iter().chain(&command.ended) {
            // Only an element under review in that step.
            if occasions
                .iter()
                .any(|o| o.node == *node && o.review == review)
            {
                named.entry(step).or_default().insert(*node);
                if command.op == OP_RESPOND {
                    answers.entry((*node, review)).or_default().push(step);
                }
            }
        }
    }
    // Way 3, with the review in place of the turn: from the step after the
    // one that showed the element up to the step that answers it.
    for occasion in &occasions {
        let Some(shown) = occasion.opened_step else {
            continue;
        };
        let answered = answers
            .get(&(occasion.node, occasion.review))
            .map_or(&[][..], Vec::as_slice);
        if let Some((from, to)) = steps_before_the_model(shown, answered) {
            for step in report
                .steps
                .iter()
                .filter(|s| s.number >= from && s.number <= to)
                .filter(|s| review_of(s.number) == occasion.review)
            {
                named.entry(step.number).or_default().insert(occasion.node);
            }
        }
    }
    let shown_list: Vec<(NodeId, u64, Option<u32>)> = occasions
        .iter()
        .map(|o| (o.node, o.opened_step.unwrap_or(0), o.review))
        .collect();
    let steps: Vec<&ReportStep> = report.steps.iter().collect();
    let shown = if steps.iter().any(|step| step.text.is_some()) {
        shown_elements(txn, env, &shown_list, &BTreeSet::new())?
    } else {
        Vec::new()
    };
    let parts = split_steps(env, &steps, &named, &shown, &review_of, &|_, _| true);

    let mut cancel_to: BTreeMap<NodeId, u64> = BTreeMap::new();
    for exposure in pass_fades(txn, pass)? {
        let k = cancel_to.entry(exposure.0).or_default();
        *k = (*k).max(exposure.1);
    }
    for mut occasion in occasions {
        let before = occasion.attention.clone();
        // An element reviewed twice in a pass keeps the parts of its own
        // review.
        let own: Vec<(u64, f64)> = parts
            .get(&occasion.node)
            .map(|all| {
                all.iter()
                    .filter(|(step, _)| review_of(*step) == occasion.review)
                    .copied()
                    .collect()
            })
            .unwrap_or_default();
        let node = occasion.node;
        set_attention(
            &mut occasion,
            &own,
            cancel_to.get(&node).copied(),
            command_count.get(&node).copied().unwrap_or(0),
        );
        if occasion.attention != before {
            txn.put_occasion(&occasion)?;
        }
    }
    Ok(PassAttention {
        total: u64::try_from(report.total).unwrap_or(0),
        reported: true,
    })
}

/// The fade calls made in a pass: the element and the step `k` of each. A
/// call made in a pass is logged as exposure with no turn; the pass row
/// keeps them in its meta list.
fn pass_fades(txn: &dyn Txn, pass: &PassRow) -> MemResult<Vec<(NodeId, u64)>> {
    let key = pass_fade_key(pass);
    let Some(text) = txn.meta(&key)? else {
        return Ok(Vec::new());
    };
    Ok(text
        .split(';')
        .filter_map(|pair| {
            let (node, k) = pair.split_once(',')?;
            Some((NodeId(node.parse().ok()?), k.parse().ok()?))
        })
        .collect())
}

/// The key under which the fade calls of a pass are kept.
pub fn pass_fade_key(pass: &PassRow) -> String {
    format!("pass-fades:{}", pass.id.get())
}

/// Notes a fade call made in a pass, so that the attribution of the pass
/// cancels the element's attention up to step `k`.
pub fn note_pass_fade(txn: &mut dyn Txn, pass: &PassRow, node: NodeId, k: u64) -> MemResult<()> {
    let key = pass_fade_key(pass);
    let mut text = txn.meta(&key)?.unwrap_or_default();
    if !text.is_empty() {
        text.push(';');
    }
    text.push_str(&format!("{},{k}", node.get()));
    txn.put_meta(&key, &text)?;
    Ok(())
}

/// Takes in an attention report for an open pass (section 17): checked,
/// stored as the pass's latest, and attributed.
pub fn take_pass_report(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    pass: &PassRow,
    report: &AttentionReport,
) -> MemResult<PassAttention> {
    check_report(report)?;
    txn.put_report(ReportOwner::Pass(pass.id), report)?;
    attribute_pass(txn, env, pass)
}

/// The elements with a measured occasion among these: in hand (section 13,
/// step 4).
pub fn measured_nodes(occasions: &[OccasionRecord]) -> BTreeSet<NodeId> {
    occasions
        .iter()
        .filter(|o| o.attention.amount > 0.0)
        .map(|o| o.node)
        .collect()
}

/// Whether the occasion's answer says the element had no bearing on the
/// work: such an element is not in hand, and its attention adds to no
/// other entry (sections 7.3 and 14).
pub fn set_aside(occasion: &OccasionRecord) -> bool {
    occasion.response == Some(mem_types::Response::NotApplicable)
}

/// Whether the occasion's answer says the element was seen and no more:
/// `note`, or an answer that does not fit the element's kind (section 12).
pub fn seen_only(occasion: &OccasionRecord) -> bool {
    occasion.misfit || occasion.response == Some(mem_types::Response::Note)
}

/// Whether the element was not used in the work of the occasion's turn:
/// it was set aside or only seen. Such an element is not in hand, and its
/// attention adds to no other entry (sections 7.3 and 14).
pub fn unused(occasion: &OccasionRecord) -> bool {
    set_aside(occasion) || seen_only(occasion)
}

/// Whether an answer, by itself, says the element was not used.
pub fn unused_answer(response: mem_types::Response) -> bool {
    matches!(
        response,
        mem_types::Response::NotApplicable | mem_types::Response::Note
    )
}

/// What the shares of a turn are taken of (section 11, "Share"): all the
/// thinking of the turn; for a turn that carries no words of the user's
/// own and thought less than a usual turn, what a usual turn takes.
pub fn share_base(turn: &TurnRow) -> f64 {
    let total = turn.total_thinking as f64;
    match turn.usual_thinking {
        Some(usual) if turn.unspoken && usual > total => usual,
        _ => total,
    }
}

/// Attention that counts: attention not cancelled (section 13, step 3).
pub fn counts(occasion: &OccasionRecord) -> f64 {
    (occasion.attention.amount - occasion.attention.cancelled).max(0.0)
}

/// Whether the showing is one the charges of section 13 apply to.
pub fn is_called(occasion: &OccasionRecord) -> bool {
    occasion.showing.kind == ShowingKind::Called
}
