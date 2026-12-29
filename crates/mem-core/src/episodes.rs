// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Growing from experience (SPEC.md section 32): the marks a closed turn
//! carries, the order in which stage E of the idle pass takes episodes up,
//! what a review of one prints, and what an element written from one
//! starts with.
//!
//! Nothing here judges the work. A mark is a fact the store already has;
//! it changes no weight and can only lead to a review.

use crate::Env;
use crate::attribution::counts;
use crate::averages::{enter, entry_or_zero, settle};
use crate::context::{PointMeaning, close_situation};
use crate::fade::fades_of_turns;
use crate::frames::{cut_chars, one_line};
use crate::round_close::divide;
use crate::rows;
use crate::shared;
use crate::transaction::IdPool;
use mem_types::{
    ContextEntry, ElementNode, IdRef, Lesson, MemResult, NodeId, NodeKind, PRUNING_NODE, PassRow,
    Rating, Row, ScopeId, StoreResult, StoreWide, Table, TurnNo, TurnRow, Txn,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// How many turn rows are read at a time.
const PAGE: usize = 256;

/// Whether a turn carries at least one mark (section 32.1).
pub fn has_mark(turn: &TurnRow) -> bool {
    turn.effort.is_some()
        || turn.rated.is_some()
        || turn.cut_in
        || turn.failed_then_done
        || turn.faded
}

/// The marks a turn takes when it closes: `effort`, against the mean of
/// its seat as it stood before this turn; `cut_in`; `faded`; and
/// `failed_then_done`, for this turn and for an earlier turn of its round
/// whose failed action has only now been followed by one that was not.
/// The seat's mean then takes this turn in.
pub fn mark_at_close(
    txn: &mut dyn Txn,
    wide: &mut StoreWide,
    turn: &mut TurnRow,
    cut_in: bool,
) -> MemResult<()> {
    turn.cut_in = cut_in;
    turn.faded = !fades_of_turns(txn, &[turn.number])?.is_empty();
    if turn.measured {
        // `wide` is read through the view of the turn's seat: the mean is
        // that seat's own (section 31.6).
        let total = turn.total_thinking as f64;
        if wide.t_count > 0 && wide.t_mean > 0.0 && total > wide.t_mean {
            turn.effort = Some(total / wide.t_mean);
        }
        let count = wide.t_count as f64;
        wide.t_mean = (wide.t_mean * count + total) / (count + 1.0);
        wide.t_count = wide.t_count.saturating_add(1);
        // What a usual turn takes is measured on the turns the user
        // opened with words of their own (section 11, "Share").
        if !turn.unspoken {
            let count = wide.spoken_count as f64;
            wide.spoken_mean = (wide.spoken_mean * count + total) / (count + 1.0);
            wide.spoken_count = wide.spoken_count.saturating_add(1);
        }
    }
    // A failed action and a later action of the same tool that did not
    // fail, anywhere in the round so far.
    let Some(round) = txn.round(turn.round)? else {
        return Ok(());
    };
    let mut numbers: Vec<TurnNo> = round.turns.clone();
    if !numbers.contains(&turn.number) {
        numbers.push(turn.number);
    }
    numbers.sort_unstable();
    let mut failed_in: BTreeMap<String, BTreeSet<TurnNo>> = BTreeMap::new();
    let mut recovered: BTreeSet<TurnNo> = BTreeSet::new();
    for number in &numbers {
        let mut actions = txn.actions_of_turn(*number)?;
        actions.sort_by_key(|action| action.index);
        for action in actions.iter().filter(|action| action.acted) {
            if action.failed {
                failed_in
                    .entry(action.name.clone())
                    .or_default()
                    .insert(*number);
            } else if let Some(turns) = failed_in.remove(&action.name) {
                recovered.extend(turns);
            }
        }
    }
    for number in recovered {
        if number == turn.number {
            turn.failed_then_done = true;
        } else if let Some(mut earlier) = txn.turn(number)?
            && !earlier.failed_then_done
        {
            earlier.failed_then_done = true;
            txn.put_turn(&earlier)?;
        }
    }
    Ok(())
}

/// The mark `rated`, set when a round closes with a rating of better or
/// worse, on each of its turns.
pub fn mark_rated(
    txn: &mut dyn Txn,
    turns: &[TurnNo],
    rating: Option<Rating>,
    e: f64,
) -> StoreResult<()> {
    let Some(rating @ (Rating::Better | Rating::Worse)) = rating else {
        return Ok(());
    };
    for number in turns {
        if let Some(mut turn) = txn.turn(*number)? {
            turn.rated = Some((rating, e));
            txn.put_turn(&turn)?;
        }
    }
    Ok(())
}

fn e_of(turn: &TurnRow, rating: Rating) -> Option<f64> {
    turn.rated
        .filter(|(given, _)| *given == rating)
        .map(|(_, e)| e)
}

fn larger_first(a: Option<f64>, b: Option<f64>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => b.total_cmp(&a),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// The order of stage E (section 32.2): the first that differs decides.
pub fn order(a: &TurnRow, b: &TurnRow) -> Ordering {
    larger_first(e_of(a, Rating::Worse), e_of(b, Rating::Worse))
        .then(b.cut_in.cmp(&a.cut_in))
        .then(b.failed_then_done.cmp(&a.failed_then_done))
        .then(b.faded.cmp(&a.faded))
        .then(larger_first(a.effort, b.effort))
        .then(larger_first(
            e_of(a, Rating::Better),
            e_of(b, Rating::Better),
        ))
        .then(b.number.cmp(&a.number))
}

/// The episodes of a seat that no pass has reviewed, in the order stage E
/// takes them.
pub fn unreviewed(txn: &dyn Txn, seat: ScopeId) -> MemResult<Vec<TurnRow>> {
    let mut found: Vec<TurnRow> = Vec::new();
    let mut offset = 0u64;
    loop {
        let page = txn.scan(Table::Turn, offset, PAGE)?;
        let read = page.len();
        for row in page {
            if let Row::Turn(turn) = row
                && !turn.open
                && turn.seat == seat
                && turn.reviewed.is_none()
                && has_mark(&turn)
            {
                found.push(turn);
            }
        }
        offset += read as u64;
        if read < PAGE {
            break;
        }
    }
    found.sort_by(order);
    Ok(found)
}

/// How many episodes the store holds, by what has become of them and by
/// mark, for `stats` (section 32.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Tally {
    /// Closed turns with a mark.
    pub marked: u64,
    /// Those no idle pass has reviewed.
    pub unreviewed: u64,
    /// Those whose lesson has been given its start.
    pub spent: u64,
    /// By mark; a turn with two marks counts under each.
    pub by_mark: BTreeMap<&'static str, u64>,
}

/// Counts the episodes of the store.
pub fn tally(txn: &dyn Txn) -> MemResult<Tally> {
    let mut counts = Tally::default();
    let mut offset = 0u64;
    loop {
        let page = txn.scan(Table::Turn, offset, PAGE)?;
        let read = page.len();
        for row in page {
            let Row::Turn(turn) = row else { continue };
            if turn.open || !has_mark(&turn) {
                continue;
            }
            counts.marked += 1;
            counts.unreviewed += u64::from(turn.reviewed.is_none());
            counts.spent += u64::from(turn.spent);
            for (mark, has) in [
                ("effort", turn.effort.is_some()),
                ("rated", turn.rated.is_some()),
                ("cut_in", turn.cut_in),
                ("failed_then_done", turn.failed_then_done),
                ("faded", turn.faded),
            ] {
                if has {
                    *counts.by_mark.entry(mark).or_default() += 1;
                }
            }
        }
        offset += read as u64;
        if read < PAGE {
            break;
        }
    }
    Ok(counts)
}

/// The marks of a turn, as a review prints them.
pub fn marks_line(turn: &TurnRow) -> String {
    let mut marks: Vec<String> = Vec::new();
    if let Some((rating, e)) = turn.rated {
        marks.push(format!("rated {} (e {e:.2})", rating.as_str()));
    }
    if turn.cut_in {
        marks.push("cut in".to_owned());
    }
    if turn.failed_then_done {
        marks.push("failed then done".to_owned());
    }
    if turn.faded {
        marks.push("faded".to_owned());
    }
    if let Some(ratio) = turn.effort {
        marks.push(format!("effort {ratio:.2} of the usual"));
    }
    marks.join(", ")
}

/// What a review of an episode prints (section 32.2), from the turn's
/// record, and the elements that had an occasion in it and are still
/// visible and live: each of those gets an occasion of the review.
pub fn review_lines(
    txn: &dyn Txn,
    env: &Env<'_>,
    turn: &TurnRow,
) -> MemResult<(Vec<String>, Vec<ElementNode>)> {
    let line_max = usize::try_from(env.config.line_max).unwrap_or(usize::MAX);
    let cut = |text: &str| cut_chars(&one_line(text), line_max).to_owned();
    let id = IdRef::Turn(turn.number);
    let mut lines = vec![
        format!("episode {id}: {}", marks_line(turn)),
        cut(&format!("input: {}", turn.input_text)),
    ];
    let mut actions = txn.actions_of_turn(turn.number)?;
    actions.sort_by_key(|action| action.index);
    if !actions.is_empty() {
        lines.push("actions:".to_owned());
    }
    for action in &actions {
        let args: Vec<String> = action
            .args
            .iter()
            .map(|arg| format!("{}={}", arg.name, arg.value))
            .collect();
        let failed = if action.failed { " [failed]" } else { "" };
        lines.push(cut(&format!(
            "  {}{failed} {}",
            action.name,
            args.join(" ")
        )));
    }
    let mut occasions = txn.occasions_of_turn(turn.number)?;
    occasions.sort_by_key(|occasion| occasion.id);
    let mut nodes: Vec<ElementNode> = Vec::new();
    let mut printed = false;
    for occasion in &occasions {
        // An element outside this view, or deleted since, is not printed.
        let Some(node) = txn.element_node(occasion.node)? else {
            continue;
        };
        if !printed {
            lines.push("elements:".to_owned());
            printed = true;
        }
        let version = rows::current_version(txn, &node)?;
        lines.push(cut(&format!(
            "  {} [{}] {} | response {} share {}",
            IdRef::Element(version.id),
            version.kind.as_str(),
            version.gist,
            occasion.response.map_or("-", |response| response.as_str()),
            occasion
                .share
                .map_or("-".to_owned(), |share| format!("{share:.2}")),
        )));
        if node.state.is_live() && !nodes.iter().any(|seen| seen.node == node.node) {
            nodes.push(node);
        }
    }
    let rating = txn
        .round(turn.round)?
        .and_then(|round| round.rating)
        .map_or("none", |rating| rating.as_str());
    lines.push(format!("rating of its round: {rating}"));
    lines.push(format!(
        "what it taught, if anything: mem write with source {id}, or mem revise an element above"
    ));
    Ok((lines, nodes))
}

/// The thinking of a turn that no element took (section 32.3, step 1), as
/// a share of the turn's total: `free / T`.
pub fn free_share(txn: &dyn Txn, turn: &TurnRow) -> MemResult<f64> {
    let total = turn.total_thinking as f64;
    if !turn.measured || total <= 0.0 {
        return Ok(0.0);
    }
    let taken: f64 = txn
        .occasions_of_turn(turn.number)?
        .iter()
        .map(|occasion| occasion.attention.amount)
        .sum();
    Ok(((total - taken) / total).clamp(0.0, 1.0))
}

/// Adds `g` to an element as section 14, step 3 does: to its strength, off
/// its entry toward the pruning node, and among the nodes of `context` in
/// proportion to their presence; each part enters its moving average. In a
/// seat other than the root it is shared as section 31.8 says.
pub fn give(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    node: &mut ElementNode,
    g: f64,
    context: &[ContextEntry],
) -> MemResult<()> {
    let x = env.config.x;
    let parts = divide(g, &rows::kept_context(txn, context)?, node.node);
    match shared::books(txn, node) {
        Some(books) => {
            books.gain(txn, node.node, g, x)?;
            books.prune(txn, -g)?;
            for (target, part) in &parts {
                books.gain(txn, *target, *part, x)?;
            }
            books.settle(txn, x)?;
        }
        None => {
            let mut strength = entry_or_zero(txn, node.node, node.node)?;
            strength.weight += g;
            enter(&mut strength.average, g, x);
            txn.put_weight(&strength)?;
            let mut prune = entry_or_zero(txn, node.node, PRUNING_NODE)?;
            prune.weight -= g;
            txn.put_weight(&prune)?;
            for (target, part) in &parts {
                let mut entry = entry_or_zero(txn, node.node, *target)?;
                entry.weight += part;
                enter(&mut entry.average, *part, x);
                txn.put_weight(&entry)?;
            }
            settle(txn, node, x)?;
        }
    }
    Ok(())
}

/// What the lessons of a pass were given.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Started {
    /// Each element written from an episode, with the turn and its part.
    pub given: Vec<(TurnNo, NodeId, f64)>,
}

/// Whether a turn's final context holds a situation.
pub fn has_situation(turn: &TurnRow) -> bool {
    turn.context
        .iter()
        .any(|entry| entry.kind == NodeKind::Situation)
}

/// The start of each lesson of a pass (section 32.3), at its end: for each
/// episode reviewed in it that is not `spent` and from which at least one
/// element was written, `g = (free / T) × (1 + e)` divided equally among
/// those elements, each part applied in the pass's seat; where the round
/// was rated each element takes one count of valence; and the turn is
/// `spent`.
pub fn start_lessons(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    wide: &StoreWide,
    pass: &PassRow,
    meanings: &BTreeMap<TurnNo, PointMeaning>,
) -> MemResult<Started> {
    let mut by_turn: BTreeMap<TurnNo, Vec<NodeId>> = BTreeMap::new();
    for Lesson { turn, node } in &pass.lessons {
        let nodes = by_turn.entry(*turn).or_default();
        if !nodes.contains(node) {
            nodes.push(*node);
        }
    }
    let mut started = Started::default();
    for (number, nodes) in by_turn {
        let Some(mut turn) = txn.turn(number)? else {
            continue;
        };
        if turn.spent || turn.reviewed != Some(pass.id) {
            continue;
        }
        let mut live: Vec<ElementNode> = Vec::new();
        for node in nodes {
            if let Some(row) = txn.element_node(node)?
                && row.state.is_live()
            {
                live.push(row);
            }
        }
        if live.is_empty() {
            continue;
        }
        let round = txn.round(turn.round)?.filter(|round| round.closed);
        let rating = round.as_ref().and_then(|round| round.rating);
        let e = round
            .as_ref()
            .filter(|round| round.rating.is_some())
            .and_then(|round| round.e)
            .unwrap_or(0.0);
        let g = free_share(txn, &turn)? * (1.0 + e);
        let part = g / live.len() as f64;
        // A turn that closed with no situation in its context takes one
        // now, from its stored input and actions (section 7.4).
        if part > 0.0
            && !has_situation(&turn)
            && let Some(meaning) = meanings.get(&number)
            && !meaning.failed
        {
            let calibration = rows::calibration_in_use(txn, env, wide)?;
            if let Some(closed) = close_situation(
                txn,
                env,
                ids,
                calibration.as_ref(),
                wide,
                meaning,
                wide.now(),
                &mut turn.context,
            )? && closed.created
            {
                turn.created_situation = Some(closed.node);
            }
        }
        for mut node in live {
            if part > 0.0 {
                give(txn, env, &mut node, part, &turn.context)?;
            }
            match rating {
                Some(Rating::Better) => node.v_for = node.v_for.saturating_add(1),
                Some(Rating::Worse) => node.v_against = node.v_against.saturating_add(1),
                _ => {}
            }
            txn.put_element_node(&node)?;
            started.given.push((number, node.node, part));
        }
        turn.spent = true;
        txn.put_turn(&turn)?;
    }
    Ok(started)
}

/// What `counts` gives for each occasion of a turn, summed: the thinking
/// its elements were credited with. Kept beside [`free_share`] for the
/// health figures of section 33.2.
pub fn credited(txn: &dyn Txn, turn: TurnNo) -> MemResult<f64> {
    Ok(txn.occasions_of_turn(turn)?.iter().map(counts).sum())
}
