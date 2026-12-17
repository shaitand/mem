// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The context of a turn: its vector, the nodes present, and situations
//! (SPEC.md sections 5.5, 7.2, 7.3 and 7.4).
//!
//! The context vector is the vector of the input text plus the vector of
//! the action text, scaled to length 1, a part that is empty being left
//! out; it is made through `MeaningComponent::combine`. There is none when
//! the two parts hold fewer than `SIT_MIN_WORDS` words or the component is
//! none (7.2). The context is the set of nodes present, each with a
//! presence from 0 to 1; a node once present stays to the end of the turn
//! (7.3). A situation is reused or created at the close of a turn in which
//! attention was paid (7.4), and is never moved, merged or deleted (5.5).
//!
//! Every nearness is obtained through `MeaningComponent::near` with the
//! stored calibration, and nowhere else.

use crate::Env;
use crate::context_text::{ContextText, clean, context_text};
use crate::rows::PAGE;
use crate::transaction::IdPool;
use mem_types::{
    ActionRecord, Calibration, ContextEntry, EmbedUse, IdKind, MeaningVector, MemResult, NodeId,
    NodeKind, RoundNo, SituationRow, StoreResult, StoreWide, Txn,
};

/// What a point reads of meaning, worked out before its transaction begins
/// (section 22.1, rule 5): the context text, its vector where it has one,
/// and its identifying words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointMeaning {
    /// The context text (section 7.1).
    pub text: ContextText,
    /// The turn's input text with framed blocks and stripped text removed,
    /// not cut: what keyword and path triggers are tested against.
    pub trigger_text: String,
    /// The context vector (section 7.2); empty when the text is too short,
    /// the component is none, or it failed.
    pub vector: Option<MeaningVector>,
    /// The identifying words of the context text, each once, in lower case
    /// (section 6.4, "Unasked").
    pub identifying: Vec<String>,
    /// Set when the component failed at this point: the point then runs as
    /// with no component (section 6.5).
    pub failed: bool,
}

/// How many words the two parts of a context text hold together.
pub fn word_count(env: &Env<'_>, text: &ContextText) -> usize {
    env.words.words(&text.input).len() + env.words.words(&text.action).len()
}

/// The context vector of a context text (section 7.2): `u_in + u_act`
/// scaled to length 1, a part that is empty left out. Gives no vector when
/// the two parts together hold fewer than `SIT_MIN_WORDS` words or the
/// component is none. The second value is set when the component failed.
/// A situation's vector is made the same way from its two stored parts.
pub fn context_vector(
    env: &Env<'_>,
    text: &ContextText,
    used_for: EmbedUse,
) -> (Option<MeaningVector>, bool) {
    if env.meaning.id().is_none() {
        return (None, false);
    }
    let least = usize::try_from(env.config.sit_min_words).unwrap_or(usize::MAX);
    if word_count(env, text) < least {
        return (None, false);
    }
    let texts: Vec<&str> = [text.input.as_str(), text.action.as_str()]
        .into_iter()
        .filter(|part| !part.trim().is_empty())
        .collect();
    if texts.is_empty() {
        return (None, false);
    }
    match env.meaning.embed(&texts, used_for) {
        Ok(vectors) if vectors.len() == texts.len() => {
            let parts: Vec<&MeaningVector> = vectors.iter().flatten().collect();
            (env.meaning.combine(&parts), false)
        }
        _ => (None, true),
    }
}

/// Everything a point reads of meaning, from the turn's input text and the
/// actions of the present turn so far, the action at the present point
/// included (sections 7.1 and 7.2). It may wait on a configured server, so
/// it is called before the point's transaction begins.
pub fn prepare_point(env: &Env<'_>, input_text: &str, actions: &[ActionRecord]) -> PointMeaning {
    let text = context_text(env.config, input_text, actions);
    let (vector, failed) = context_vector(env, &text, EmbedUse::Point);
    let mut identifying = env.words.identifying_words(&text.whole());
    identifying.sort();
    identifying.dedup();
    PointMeaning {
        trigger_text: clean(env.config, input_text),
        text,
        vector,
        identifying,
        failed,
    }
}

/// The presence of a node in a context, if it is present.
pub fn presence_of(context: &[ContextEntry], node: NodeId) -> Option<f64> {
    context
        .iter()
        .find(|entry| entry.node == node)
        .map(|entry| entry.presence)
}

/// Makes a node present, or raises its presence: a node once present stays
/// to the end of the turn, and the largest presence so far is kept
/// (section 7.3). The context is kept in order of node id. The pruning
/// node is never in a context.
pub fn make_present(context: &mut Vec<ContextEntry>, node: NodeId, kind: NodeKind, presence: f64) {
    if kind == NodeKind::Pruning || node == mem_types::PRUNING_NODE {
        return;
    }
    let presence = presence.clamp(0.0, 1.0);
    match context.binary_search_by(|entry| entry.node.cmp(&node)) {
        Ok(at) => {
            if presence > context[at].presence {
                context[at].presence = presence;
            }
        }
        Err(at) => context.insert(
            at,
            ContextEntry {
                node,
                kind,
                presence,
            },
        ),
    }
}

/// The nodes of one kind present in a context, in order of node id.
pub fn present_of_kind(context: &[ContextEntry], kind: NodeKind) -> Vec<ContextEntry> {
    context
        .iter()
        .filter(|entry| entry.kind == kind)
        .copied()
        .collect()
}

/// The nearness of every stored situation to a vector, in order of id.
/// `None` while any stored situation has a vector made by a component
/// other than the store's `meaning_by`: until the situations have been
/// recomputed, none is found or created (section 6.6).
pub fn situation_nearness(
    txn: &dyn Txn,
    env: &Env<'_>,
    calibration: &Calibration,
    wide: &StoreWide,
    vector: &MeaningVector,
) -> StoreResult<Option<Vec<(NodeId, f64)>>> {
    let mut near = Vec::new();
    let mut after = None;
    loop {
        let page = txn.situations(after, PAGE)?;
        let Some(last) = page.last() else { break };
        after = Some(last.id);
        for situation in &page {
            let Some(theirs) = &situation.vector else {
                continue;
            };
            if Some(&theirs.by) != wide.meaning_by.as_ref() {
                return Ok(None);
            }
            near.push((situation.id, env.meaning.near(calibration, vector, theirs)));
        }
    }
    Ok(Some(near))
}

/// Brings the situations present up to date at a point (section 7.3, row
/// 3). The presence of a situation is its nearness to the context vector,
/// taken at each point, the largest so far in the turn being kept. A
/// situation becomes present at the first point at which that nearness
/// reaches `NEAR_CALL` while fewer than `SIT_K` situations are present;
/// candidates are taken nearest first, the lower id first where two are
/// equally near. With no context vector or no calibration nothing changes.
pub fn update_situations(
    txn: &dyn Txn,
    env: &Env<'_>,
    calibration: Option<&Calibration>,
    wide: &StoreWide,
    vector: Option<&MeaningVector>,
    context: &mut Vec<ContextEntry>,
) -> StoreResult<()> {
    let (Some(calibration), Some(vector)) = (calibration, vector) else {
        return Ok(());
    };
    let Some(near) = situation_nearness(txn, env, calibration, wide, vector)? else {
        return Ok(());
    };
    let mut candidates = Vec::new();
    for (node, nearness) in near {
        match presence_of(context, node) {
            Some(_) => make_present(context, node, NodeKind::Situation, nearness),
            None if nearness >= env.config.near_call => candidates.push((node, nearness)),
            None => {}
        }
    }
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let most = usize::try_from(env.config.sit_k).unwrap_or(usize::MAX);
    let room = most.saturating_sub(present_of_kind(context, NodeKind::Situation).len());
    for (node, nearness) in candidates.into_iter().take(room) {
        make_present(context, node, NodeKind::Situation, nearness);
    }
    Ok(())
}

/// What the close of a turn did about its situation (section 7.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClosedSituation {
    /// The situation reused or created.
    pub node: NodeId,
    /// Whether it was created at this close.
    pub created: bool,
    /// Its presence in the turn's final context.
    pub presence: f64,
}

/// Reuses or creates the situation of a turn at its close (section 7.4).
/// The caller has established that at least one occasion of the turn is
/// measured; `meaning` is the closing context.
///
/// 1. The stored situation nearest the closing context vector is found.
/// 2. If its nearness is at least `SIT_REUSE` it is reused: it is present
///    in the final context with the larger of its presence so far and this
///    nearness, whether or not it was among the `SIT_K`.
/// 3. Otherwise a new situation is created from the closing context text,
///    present with presence 1.
///
/// With no context vector, no calibration, or a recompute owed, nothing is
/// found or created.
#[allow(clippy::too_many_arguments)] // Each is one input of the rule; a struct would only rename them.
pub fn close_situation(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    calibration: Option<&Calibration>,
    wide: &StoreWide,
    meaning: &PointMeaning,
    now: RoundNo,
    context: &mut Vec<ContextEntry>,
) -> MemResult<Option<ClosedSituation>> {
    let (Some(calibration), Some(vector)) = (calibration, meaning.vector.as_ref()) else {
        return Ok(None);
    };
    let Some(near) = situation_nearness(txn, env, calibration, wide, vector)? else {
        return Ok(None);
    };
    let mut nearest: Option<(NodeId, f64)> = None;
    for (node, nearness) in near {
        // In order of id, so the lower id is kept where two are equally near.
        if nearest.is_none_or(|(_, best)| nearness > best) {
            nearest = Some((node, nearness));
        }
    }
    if let Some((node, nearness)) = nearest
        && nearness >= env.config.sit_reuse
    {
        make_present(context, node, NodeKind::Situation, nearness);
        let presence = presence_of(context, node).unwrap_or(nearness);
        return Ok(Some(ClosedSituation {
            node,
            created: false,
            presence,
        }));
    }
    let node = NodeId(ids.take(IdKind::Node)?);
    txn.put_situation(&SituationRow {
        id: node,
        input_text: meaning.text.input.clone(),
        action_text: meaning.text.action.clone(),
        vector: Some(vector.clone()),
        created: now,
        last_attended: now,
    })?;
    make_present(context, node, NodeKind::Situation, 1.0);
    Ok(Some(ClosedSituation {
        node,
        created: true,
        presence: 1.0,
    }))
}

#[cfg(test)]
#[path = "context_tests.rs"]
mod tests;
