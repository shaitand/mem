// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! `mem why` (SPEC.md section 33.1): why an element was offered at a point,
//! or was not. It reads and changes nothing: no occasion is opened, the
//! element it names is not `fetched`, and no thinking is attributed
//! through it.

use crate::Env;
use crate::calling::{Call, PointView, compute_calls, ring2_calls};
use crate::context::PointMeaning;
use crate::frames::{allowance, cut_chars, one_line};
use crate::offer::{Placed, SelectFor, behind_because, order_in_ring, place, scene_of, select};
use crate::rows;
use crate::scopes::{self, Scopes};
use crate::view::{Terms, terms};
use mem_types::{
    CallWays, ContextEntry, ElementId, ElementNode, ElementState, ErrorCode, IdRef, MemError,
    MemResult, NodeId, NodeKind, PRUNING_NODE, PointKind, SessionId, SessionRow, ShowingKind,
    StoreResult, TriggerSpec, TurnNo, TurnRow, Txn, View,
};
use std::collections::BTreeSet;

/// What `mem why` is asked.
#[derive(Clone, Copy, Debug)]
pub struct WhyInput<'a> {
    /// The element.
    pub id: ElementId,
    /// The session that asks, if one does.
    pub session: Option<&'a SessionId>,
    /// The turn to answer for: the session's open turn, or the one named.
    pub turn: Option<TurnNo>,
    /// For an open turn, its context as a point would prepare it, made
    /// before the transaction.
    pub meaning: Option<&'a PointMeaning>,
}

fn ways_line(ways: &CallWays) -> String {
    let mut by: Vec<&str> = Vec::new();
    for (on, name) in [
        (ways.own_trigger, "a trigger of its own"),
        (ways.trigger, "a trigger it has a weight to"),
        (ways.in_hand, "an element in hand"),
        (ways.situation, "a situation"),
        (ways.meaning, "meaning"),
        (ways.exact_words, "exact words"),
        (ways.through_ring1, "an element of ring 1"),
        (ways.recent, "recency"),
    ] {
        if on {
            by.push(name);
        }
    }
    if by.is_empty() {
        "nothing".to_owned()
    } else {
        by.join(", ")
    }
}

/// What a node of a context is, in a few words.
fn label(txn: &dyn Txn, entry: &ContextEntry, line_max: usize) -> StoreResult<String> {
    let text = match entry.kind {
        NodeKind::Trigger => match txn.trigger(entry.node)?.map(|row| row.spec) {
            Some(TriggerSpec::Keyword(word)) => format!("trigger keyword:{word}"),
            Some(TriggerSpec::Path(path) | TriggerSpec::DocumentPath(path)) => {
                format!("trigger path:{path}")
            }
            Some(TriggerSpec::Tool(tool)) => format!("trigger tool:{tool}"),
            Some(TriggerSpec::Time(round)) => format!("trigger time:{}", round.get()),
            None => "a trigger no longer stored".to_owned(),
        },
        NodeKind::Situation => match txn.situation(entry.node)? {
            Some(row) => format!("situation \"{}\"", row.input_text),
            None => "a situation no longer stored".to_owned(),
        },
        _ => match txn.unviewed().element_node(entry.node)? {
            Some(row) => format!("element {}", IdRef::Element(row.current)),
            None => "an element no longer stored".to_owned(),
        },
    };
    Ok(cut_chars(&one_line(&text), line_max).to_owned())
}

/// The lines under one term of `rel`: what each scope's record gave, what
/// each sibling lent, and what came through a shadow.
fn split_lines(scopes: &Scopes, split: &Terms) -> Vec<String> {
    let mut lines = Vec::new();
    for (scope, value) in &split.held {
        lines.push(format!(
            "      the record of {} holds {value:.4}",
            scopes.name_of(*scope)
        ));
    }
    for (sibling, presence, held) in &split.lent {
        lines.push(format!(
            "      {} lends {:.4}: it holds {held:.4} and its presence is {presence:.2}",
            scopes.name_of(*sibling),
            held * presence
        ));
    }
    if let Some((node, value)) = split.shadowed {
        lines.push(format!(
            "      {value:.4} is of the element it shadows, node {}",
            node.get()
        ));
    }
    if let Some((node, value)) = split.through {
        lines.push(format!(
            "      {value:.4} is held to the element that one shadows, node {}",
            node.get()
        ));
    }
    lines
}

/// Each term of `rel` for an element against a context: the node, its
/// presence, the effective weight, and under it the split by scope and
/// lender.
fn rel_lines(
    txn: &dyn Txn,
    env: &Env<'_>,
    node: &ElementNode,
    context: &[ContextEntry],
) -> MemResult<Vec<String>> {
    let line_max = usize::try_from(env.config.line_max).unwrap_or(usize::MAX);
    let scopes = Scopes::read(txn)?;
    let view: Option<&View> = txn.view();
    let raw = txn.unviewed();
    let living =
        |of: NodeId| -> StoreResult<Option<_>> { Ok(raw.element_node(of)?.map(|row| row.scope)) };
    let mut lines = Vec::new();
    for entry in context {
        if entry.node == node.node || entry.node == PRUNING_NODE {
            continue;
        }
        let Some(weight) = txn.weight(node.node, entry.node)?.map(|held| held.weight) else {
            continue;
        };
        if weight == 0.0 {
            continue;
        }
        // A situation counts by its presence; a trigger that fired and an
        // element in hand count whole (section 8).
        let counted = if entry.kind == NodeKind::Situation {
            entry.presence * weight
        } else {
            weight
        };
        lines.push(format!(
            "    {} (presence {:.2}): weight {weight:.4}, adds {counted:.4}",
            label(txn, entry, line_max)?,
            entry.presence
        ));
        if let Some(view) = view {
            let split = terms(raw, view, &living, node.node, entry.node, 0)?;
            lines.extend(split_lines(&scopes, &split));
        }
    }
    Ok(lines)
}

/// Where an element stands in the view (section 33.1, first part).
fn standing_lines(
    txn: &dyn Txn,
    env: &Env<'_>,
    node: &ElementNode,
    session: Option<&SessionRow>,
) -> MemResult<Vec<String>> {
    let config = env.config;
    let wide = rows::store_wide(txn, config)?;
    let scopes = Scopes::read(txn)?;
    let mut lines = vec![format!("scope: {}", scopes.name_of(node.scope))];
    let state = match node.state {
        ElementState::Leased => {
            let mut held = vec!["leased".to_owned()];
            if let Some(until) = node.lease_until {
                held.push(format!("until round {}", until.get()));
            }
            if node.lease_trigger.is_some() {
                held.push("until its trigger fires".to_owned());
            }
            if let Some(c) = node.lease_c {
                held.push(format!("lease_c {c:.2}"));
            }
            held.join(", ")
        }
        other => other.as_str().to_owned(),
    };
    lines.push(format!("state: {state}"));
    let prune = rows::prune_weight(txn, node.node)?;
    let line = rows::work_line(config, wide.h);
    lines.push(if rows::in_work(prune, config, wide.h) {
        format!("in work: its prune_weight {prune:.4} is below the line {line:.4}")
    } else {
        format!("out of work: its prune_weight {prune:.4} is not below the line {line:.4}")
    });
    if let Some(session) = session
        && let Some(rest) = txn.rest(node.node, &session.id)?
        && session.turn_count < rest.rest_until
    {
        lines.push(format!(
            "at rest in this session: {} more inputs",
            rest.rest_until - session.turn_count
        ));
    }
    for mark in scopes::marks_of(txn, node)? {
        lines.push(mark);
    }
    if let Some(shadowed) = node.shadows
        && let Some(of) = txn.unviewed().element_node(shadowed)?
    {
        lines.push(format!("it shadows {}", IdRef::Element(of.current)));
    }
    Ok(lines)
}

/// The call lines every answer shares.
fn call_lines(ring: Option<u8>, ways: &CallWays, rel: f64, near: f64, c: f64) -> Vec<String> {
    vec![
        match ring {
            Some(ring) => format!("call: ring {ring}, by {}", ways_line(ways)),
            None => format!("call: in no ring, by {}", ways_line(ways)),
        },
        format!(
            "  a trigger of its own fired: {}",
            if ways.own_trigger { "yes" } else { "no" }
        ),
        format!("  rel {rel:.4}, near {near:.4}, c {c:.4}"),
    ]
}

/// The answer for a turn that is open: the call is worked out again as a
/// point would work it out now.
fn open_lines(
    txn: &dyn Txn,
    env: &Env<'_>,
    node: &ElementNode,
    turn: &TurnRow,
    meaning: &PointMeaning,
) -> MemResult<Vec<String>> {
    let config = env.config;
    let wide = rows::store_wide(txn, config)?;
    let now = wide.now();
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
    let session = txn.session(&turn.session)?.unwrap_or_else(|| SessionRow {
        id: turn.session.clone(),
        ..SessionRow::default()
    });
    let calls = compute_calls(txn, env, &view)?;
    let (scene, occasions) = scene_of(txn, turn, &session, now, wide.h)?;
    let mut placed: Vec<Placed> = calls
        .values()
        .filter_map(|call| place(config, &scene, call))
        .collect();
    placed.sort_by(|a, b| a.ring.cmp(&b.ring).then(order_in_ring(a, b)));
    // Ring 2 is reached through the front of ring 1.
    if !placed.iter().any(|p| p.call.node.node == node.node) && config.ring_max >= 2 {
        let front: Vec<NodeId> = placed
            .iter()
            .filter(|p| p.ring == 1)
            .take(usize::try_from(config.ring1_front).unwrap_or(usize::MAX))
            .map(|p| p.call.node.node)
            .collect();
        let taken: BTreeSet<NodeId> = placed.iter().map(|p| p.call.node.node).collect();
        let mut ring2: Vec<Placed> = ring2_calls(txn, env, &view, &front, &taken)?
            .iter()
            .filter_map(|call| place(config, &scene, call))
            .filter(|p| p.ring == 2)
            .collect();
        ring2.sort_by(order_in_ring);
        placed.extend(ring2);
    }

    let mut lines = vec![format!(
        "at the latest point of turn {}, as the store stands now:",
        IdRef::Turn(turn.number)
    )];
    let Some(at) = placed.iter().position(|p| p.call.node.node == node.node) else {
        let call: Option<&Call> = calls.get(&node.node);
        lines.push(match call {
            Some(_) => "call: nothing calls it, and its recency does not show it".to_owned(),
            None if crate::calling::shadowed(txn, node.node) => {
                "call: none; an element that shadows it stands in for it in this view".to_owned()
            }
            None if config.ring_max < 2 => format!(
                "call: none; nothing in the context calls it, and ring 2 is not looked in: RING_MAX is {}",
                config.ring_max
            ),
            None => "call: none; nothing in the context calls it and it is not near in meaning"
                .to_owned(),
        });
        lines.push("not offered: it has no place in any ring".to_owned());
        return Ok(lines);
    };
    let mine = &placed[at];
    let kind = mine.kind;
    lines.extend(call_lines(
        Some(mine.ring),
        &mine.call.ways(config),
        mine.call.order_rel(),
        mine.call.near,
        mine.c(config),
    ));
    if kind == ShowingKind::Recent {
        lines.push("  it is in ring 0 by recency alone".to_owned());
    }
    let split = rel_lines(txn, env, node, &turn.context)?;
    if !split.is_empty() {
        lines.push("  the terms of rel:".to_owned());
        lines.extend(split);
    }
    if let Some(presence) = mine.call.lent {
        lines.push(format!(
            "  its call is full only through lent weight: c is held to the lender's presence {presence:.2}"
        ));
    }

    // Its place in its ring.
    let ring: Vec<&Placed> = placed.iter().filter(|p| p.ring == mine.ring).collect();
    let place_in_ring = ring
        .iter()
        .position(|p| p.call.node.node == node.node)
        .unwrap_or(0);
    lines.push(format!(
        "place: {} of {} in ring {}",
        place_in_ring + 1,
        ring.len(),
        mine.ring
    ));
    if place_in_ring > 0 {
        let ahead = ring[place_in_ring - 1];
        lines.push(format!(
            "  behind {} because {}",
            IdRef::Element(ahead.call.node.current),
            behind_because(mine, ahead)
        ));
    }

    // Whether it was offered, and if not, the first condition that failed.
    let points = txn.points_of_turn(turn.number)?;
    let offered_at = points
        .iter()
        .filter(|point| point.shown && point.offered.contains(&node.node))
        .map(|point| IdRef::Point(point.id).to_string())
        .next_back();
    if let Some(point) = offered_at {
        lines.push(format!("offered: at point {point} of this turn"));
        return Ok(lines);
    }
    let in_work = rows::in_work(mine.call.prune_weight, config, wide.h);
    let reason = if occasions.iter().any(|o| o.node == node.node) {
        "it already has an occasion in this turn".to_owned()
    } else if scene.at_rest.contains(&node.node) {
        "a rest is in force for it in this session".to_owned()
    } else if scene.own_only && !(mine.call.own && kind == ShowingKind::Called) {
        "a notice opened this turn and it has made no action yet: until it does, only what a trigger of its own calls is offered"
            .to_owned()
    } else if !mine.can_offer {
        match node.state {
            ElementState::Leased => "it is leased, and nothing has ended the lease".to_owned(),
            ElementState::Standing | ElementState::Pruned => {
                "it is a slow return, and it has had its one showing of this round".to_owned()
            }
            ElementState::Active if !in_work => {
                "it is out of work, and it has had its one slow return of this round".to_owned()
            }
            other => format!("its state is {}", other.as_str()),
        }
    } else {
        let last_kind = points.last().map_or(PointKind::Prompt, |point| point.kind);
        let selection = select(
            txn,
            env,
            &view,
            &scene,
            &calls,
            SelectFor::Offer {
                allowance: allowance(config, last_kind),
            },
        )?;
        let would = selection
            .offered
            .iter()
            .any(|(p, _)| p.call.node.node == node.node);
        let nearer = placed.iter().any(|p| p.ring < mine.ring && p.can_offer);
        if would {
            "nothing stands in its way: the next point offers it".to_owned()
        } else if u64::from(mine.ring) > config.ring_max {
            format!(
                "ring {} does not open during work: RING_MAX is {}",
                mine.ring, config.ring_max
            )
        } else if nearer {
            format!(
                "a ring nearer than ring {} has something to offer",
                mine.ring
            )
        } else if mine.ring == 0 {
            "the allowance of the point ended before it".to_owned()
        } else if !scene.all_answered {
            "an element offered in this turn has not been answered yet".to_owned()
        } else {
            format!(
                "ring {} offers one element at a point, and it is not the first",
                mine.ring
            )
        }
    };
    lines.push(format!("not offered: {reason}"));
    Ok(lines)
}

/// The answer for a turn that has closed: the call as its occasion record
/// kept it. The split by scope is read as the records stand now.
fn past_lines(
    txn: &dyn Txn,
    env: &Env<'_>,
    node: &ElementNode,
    turn: &TurnRow,
) -> MemResult<Vec<String>> {
    let mut lines = vec![format!("in turn {}:", IdRef::Turn(turn.number))];
    let mut occasions = txn.occasions_of_turn(turn.number)?;
    occasions.retain(|occasion| occasion.node == node.node);
    occasions.sort_by_key(|occasion| occasion.id);
    let points = txn.points_of_turn(turn.number)?;
    let Some(occasion) = occasions.last() else {
        let waited = points
            .iter()
            .flat_map(|point| point.pending.iter())
            .find(|entry| entry.node == node.node);
        lines.push(match waited {
            Some(entry) => format!(
                "not offered: it waited on the pending list in ring {}{}",
                entry.ring,
                if entry.recent { ", by recency" } else { "" }
            ),
            None => "not offered: it had no place at any point of that turn".to_owned(),
        });
        return Ok(lines);
    };
    let showing = &occasion.showing;
    lines.extend(call_lines(
        showing.ring,
        &showing.ways,
        showing.rel,
        showing.near,
        showing.c,
    ));
    let split = rel_lines(txn, env, node, &showing.context)?;
    if !split.is_empty() {
        lines.push(
            "  the terms of rel, against the context kept with the occasion; the weights and their split are as the records stand now:"
                .to_owned(),
        );
        lines.extend(split);
    }
    let offered_at = points
        .iter()
        .find(|point| point.offered.contains(&node.node))
        .map(|point| IdRef::Point(point.id).to_string());
    lines.push(match (showing.kind, offered_at) {
        (ShowingKind::Fetched, _) => "it was fetched by a command, not offered".to_owned(),
        (_, Some(point)) => format!(
            "offered: at point {point}; response {}",
            occasion
                .response
                .map_or("none", |response| response.as_str())
        ),
        (_, None) => "offered in that turn".to_owned(),
    });
    Ok(lines)
}

/// The lines of a frame of kind `why` (section 33.1).
pub fn why(txn: &dyn Txn, env: &Env<'_>, input: &WhyInput<'_>) -> MemResult<Vec<String>> {
    let line_max = usize::try_from(env.config.line_max).unwrap_or(usize::MAX);
    let (node, version) = match rows::resolve_element(txn, input.id) {
        Ok(found) => found,
        // Outside the view: said, not refused. The answer names nothing
        // of the element but where it lives.
        Err(MemError::Refused {
            code: ErrorCode::OutOfScope,
            message,
        }) => {
            return Ok(vec![
                format!("{} is not visible in this view", IdRef::Element(input.id)),
                message,
            ]);
        }
        Err(other) => return Err(other),
    };
    let session = match input.session {
        Some(session) => txn.session(session)?,
        None => None,
    };
    let mut lines = vec![
        cut_chars(
            &one_line(&format!(
                "{} [{}] {}",
                IdRef::Element(version.id),
                version.kind.as_str(),
                version.gist
            )),
            line_max,
        )
        .to_owned(),
    ];
    lines.extend(standing_lines(txn, env, &node, session.as_ref())?);
    let Some(number) = input.turn else {
        lines.push("no turn is open: name a turn to see how it was called there".to_owned());
        return Ok(lines);
    };
    let turn = txn.turn(number)?.ok_or_else(|| {
        MemError::refused(
            ErrorCode::UnknownId,
            format!("no turn has the id t{}", number.get()),
        )
    })?;
    match input.meaning {
        Some(meaning) if turn.open => lines.extend(open_lines(txn, env, &node, &turn, meaning)?),
        _ => lines.extend(past_lines(txn, env, &node, &turn)?),
    }
    Ok(lines)
}
