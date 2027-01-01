// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Responses and what is observed (SPEC.md section 12).
//!
//! A response is an action of the model on an element. Its effect is
//! applied at once, when it is given, and it has no weight: whatever thought
//! went with it is measured as in section 11. `complied` is observed and
//! kept in the occasion record; no rule reads it.

use crate::Env;
use crate::attribution::unused_answer;
use crate::records::open_fetched;
use crate::rows;
use crate::transaction::IdPool;
use crate::triggers::{action_paths, fired_by_action, glob_match};
use mem_types::{
    ActionRecord, Check, CheckSpec, CommandId, Complied, Confidence, ElementKind, ElementNode,
    ElementState, ElementVersion, ErrorCode, Expect, ExposureDetail, MemError, MemResult, NodeId,
    OccasionId, OccasionRecord, Response, RestRow, RoundNo, SessionRow, TurnRow, Txn,
};

/// A response as given.
#[derive(Clone, Debug, PartialEq)]
pub struct ResponseInput {
    /// Which response.
    pub response: Response,
    /// The note given with it, if any.
    pub note: Option<String>,
    /// For `later`: the number of rounds; `LEASE` when not given.
    pub rounds: Option<u64>,
    /// For `later`: the trigger whose firing ends the lease, if one was
    /// given.
    pub trigger: Option<NodeId>,
    /// The step that made the response.
    pub step: Option<u64>,
    /// How many elements the one response answers.
    pub together: u32,
    /// The command that gives the response, where it is logged.
    pub call: Option<CommandId>,
}

/// Whether a response applies to a kind of element (section 12, the table).
pub fn applies_to(response: Response, kind: ElementKind) -> bool {
    match response {
        Response::Note | Response::Used => {
            matches!(kind, ElementKind::Fact | ElementKind::Caution)
        }
        Response::Later | Response::Revise | Response::NotApplicable => true,
        Response::Resolve => kind == ElementKind::Commitment,
        Response::Followed | Response::Adapted | Response::Declined => kind.is_procedure_like(),
    }
}

/// Refuses a response the session's hold on the element's scope does not
/// allow: resolving ends the element for every view, so it needs the scope
/// held `full` (section 31.3; section 31.12, rule 29). Every other response
/// changes only what the session's own seat holds.
pub fn require_mode(txn: &dyn Txn, response: Response, row: &ElementNode) -> MemResult<()> {
    if response == Response::Resolve && applies_to(response, row.kind) && row.state.is_live() {
        crate::scopes::require_full(txn, row.scope)?;
    }
    Ok(())
}

/// A note as it is compared: trimmed, in lower case, with white space
/// collapsed. An empty note is no note (section 12, "Standing decline").
pub fn normal_note(note: Option<&str>) -> Option<String> {
    let folded = note?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    (!folded.is_empty()).then_some(folded)
}

/// Applies a response to an element in the session's open turn (section
/// 12). The occasion of the element in the turn is released and takes the
/// response; an element with no occasion in the turn gets a `fetched` one,
/// as for any command that names it. Gives the occasion.
///
/// The effect by response is the table of section 12. A response that does
/// not apply to the element's kind is recorded as given, releases the
/// occasion and is taken as seen, not used: it changes no state, and the
/// element rests as one set aside does. `revise` makes its new
/// version in the `versions` module; here it is recorded and releases.
pub fn apply_response(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    turn: &TurnRow,
    session: &SessionRow,
    node: NodeId,
    input: &ResponseInput,
) -> MemResult<OccasionId> {
    let config = env.config;
    let wide = rows::store_wide(txn, config)?;
    let now = wide.now();
    let mut row = txn
        .element_node(node)?
        .ok_or_else(|| MemError::refused(ErrorCode::UnknownId, "no element has that id"))?;
    if !row.state.is_live() && !rows::is_trace(&row) {
        rows::require_live(&row)?;
    }
    require_mode(txn, input.response, &row)?;
    let existing = txn
        .occasions_of_turn(turn.number)?
        .into_iter()
        .find(|occasion| occasion.node == node);
    let mut occasion = match existing {
        Some(occasion) => occasion,
        None => {
            let opened = open_fetched(txn, ids, &wide, &row, turn, input.step, true)?
                .ok_or_else(|| MemError::refused(ErrorCode::NotLive, "the element is not live"))?;
            row = txn.element_node(node)?.unwrap_or(row);
            txn.occasion(opened)?.ok_or_else(|| {
                MemError::refused(ErrorCode::UnknownId, "the occasion was not stored")
            })?
        }
    };
    // What the occasion said before this answer, where it had one.
    let was_unused = crate::attribution::unused(&occasion);
    occasion.response = Some(input.response);
    occasion.answered_with = input.together.max(1);
    occasion.answered_by = input.call;
    occasion.released = true;
    // Shown and answered: the showing reached the model.
    occasion.provisional = None;
    let note = input
        .note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty());
    if let Some(note) = note {
        occasion.note = Some(note.to_owned());
        row.last_note = Some(note.to_owned());
    }
    // Any response clears `insistent`, a bare one included.
    row.insistent = false;
    // An answer that does not fit the element's kind is recorded as it
    // was given and taken as seen, not used (section 12): it is refused
    // nowhere, and it says nothing of what was done.
    let fits = applies_to(input.response, row.kind);
    occasion.misfit = !fits;
    // Not used: set aside as having no bearing, or seen and no more.
    let unused = !fits || unused_answer(input.response);
    // How many times running it has been answered so.
    row.na_run = if unused {
        row.na_run.saturating_add(1)
    } else {
        // The run is over, and with it what a fade noted of it.
        row.na_faded = None;
        0
    };
    // Faded earlier in this very turn and now set aside: the two are one
    // act, in whichever order the calls arrived (section 12). The fade
    // answered the run as this answer leaves it.
    if unused
        && row.na_faded.is_some()
        && txn
            .exposures_of_turn(turn.number)?
            .iter()
            .any(|held| matches!(&held.detail, ExposureDetail::Fade(fade) if fade.node == node))
    {
        row.na_faded = Some(row.na_run);
    }
    // After a warning (section 12): the element's run of such answers was
    // shown to the model to look back at, it neither judged the answer
    // nor faded the element, and now answers it so again together with
    // others. That is no acknowledgement, and it gives no rest.
    let again = unused && row.na_warned && u64::from(input.together) >= config.batch;
    if !unused {
        row.na_warned = false;
    }
    occasion.unrested = again;
    if again {
        txn.delete_rest(node, &session.id)?;
        if let Some(mut round) = txn.round(turn.round)? {
            round.answers_unrested = round.answers_unrested.saturating_add(1);
            txn.put_round(&round)?;
        }
    }
    if !fits && row.state.is_live() {
        // Seen: it rests as one set aside does, and nothing else of the
        // answer is carried out.
        if !again {
            txn.put_rest(&RestRow {
                node,
                session: session.id.clone(),
                rest_until: session.turn_count.saturating_add(config.rest),
            })?;
        }
    } else if row.state.is_live() {
        match input.response {
            Response::NotApplicable | Response::Note if again => {}
            // Weighed, and no part of the work in hand: it rests while that
            // work goes on calling it.
            Response::Note | Response::Used | Response::Declined | Response::NotApplicable => {
                txn.put_rest(&RestRow {
                    node,
                    session: session.id.clone(),
                    rest_until: session.turn_count.saturating_add(config.rest),
                })?;
            }
            Response::Later => {
                let rounds = input.rounds.unwrap_or(config.lease);
                row.state = ElementState::Leased;
                row.lease_until = Some(RoundNo(now.get().saturating_add(rounds)));
                row.lease_trigger = input.trigger;
                row.lease_c = None;
            }
            Response::Resolve => {
                row.state = ElementState::Resolved;
                row.lease_until = None;
                row.lease_trigger = None;
                row.lease_c = None;
            }
            Response::Followed | Response::Adapted | Response::Revise => {}
        }
    }
    // An answer given again in the turn, this time as one that says the
    // element was used: the rest the earlier answer gave ends with it.
    if was_unused
        && !unused
        && matches!(
            input.response,
            Response::Followed | Response::Adapted | Response::Revise
        )
    {
        txn.delete_rest(node, &session.id)?;
    }
    txn.put_element_node(&row)?;
    txn.put_occasion(&occasion)?;
    Ok(occasion.id)
}

/// What the client that closes a turn found for a `file_contains` check
/// (section 12): made, not made, or not evaluated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileCheck {
    /// The observation was made.
    Made,
    /// The observation was not made.
    NotMade,
    /// The evaluation was skipped, failed or passed its deadline.
    #[default]
    NotEvaluated,
}

/// The full argument text of an action.
fn argument_text(action: &ActionRecord) -> String {
    action
        .args
        .iter()
        .map(|arg| arg.value.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a check was observed in the window of actions (section 12, the
/// first three rows). `None` where the evaluation could not be made.
fn observed(
    env: &Env<'_>,
    check: &Check,
    window: &[ActionRecord],
    working_folder: Option<&str>,
    file: FileCheck,
) -> Option<bool> {
    let config = env.config;
    match check {
        Check::ToolCalled { name } => Some(window.iter().any(|action| &action.name == name)),
        Check::PathTouched { glob } => Some(window.iter().any(|action| {
            action_paths(config, action, working_folder, env.windows_paths)
                .iter()
                .any(|path| glob_match(glob, path))
        })),
        Check::CommandRan { regex } => {
            if regex.chars().count() > usize::try_from(config.regex_max).unwrap_or(usize::MAX) {
                return None;
            }
            let pattern = regex::Regex::new(regex).ok()?;
            Some(
                window
                    .iter()
                    .filter(|action| config.command_tools.contains(&action.name))
                    .any(|action| pattern.is_match(&argument_text(action))),
            )
        }
        Check::FileContains { .. } => match file {
            FileCheck::Made => Some(true),
            FileCheck::NotMade => Some(false),
            FileCheck::NotEvaluated => None,
        },
    }
}

/// `complied` for one occasion of a procedure or caution (section 12), with
/// the governed action by its index in the turn.
///
/// The governed action is the first action, at or after the showing, that
/// carries one of the element's own path or tool triggers. The check is
/// observed from the showing to the end of the turn.
#[allow(clippy::too_many_arguments)] // Each is one input of the rule.
pub fn complied(
    txn: &dyn Txn,
    env: &Env<'_>,
    version: &ElementVersion,
    occasion: &OccasionRecord,
    shown_before_action: u32,
    actions: &[ActionRecord],
    working_folder: Option<&str>,
    file: FileCheck,
) -> MemResult<(Complied, Option<u32>)> {
    let window: Vec<ActionRecord> = actions
        .iter()
        .filter(|action| action.index >= shown_before_action)
        .cloned()
        .collect();
    let mut governed = None;
    for action in &window {
        let fired = fired_by_action(txn, env.config, action, working_folder, env.windows_paths)?;
        if version.triggers.iter().any(|own| fired.contains(own)) {
            governed = Some(action.index);
            break;
        }
    }
    let Some(CheckSpec { check, expect }) = &version.check else {
        return Ok((Complied::Unknown, governed));
    };
    if occasion.response == Some(Response::Adapted) {
        return Ok((Complied::Unknown, governed));
    }
    let Some(seen) = observed(env, check, &window, working_folder, file) else {
        return Ok((Complied::Unknown, governed));
    };
    let result = match (expect, seen, governed.is_some()) {
        (Expect::Seen, true, _) | (Expect::NotSeen, false, true) => Complied::Yes,
        (Expect::NotSeen, true, _) | (Expect::Seen, false, true) => Complied::No,
        _ => Complied::Unknown,
    };
    Ok((result, governed))
}

/// The confidence that goes with a value of `complied` (section 21).
pub fn confidence_of(complied: Complied) -> Confidence {
    match complied {
        Complied::Yes | Complied::No => Confidence::High,
        Complied::Unknown => Confidence::Low,
    }
}

/// Whether a response is a standing decline (section 12, "Miss"):
/// `declined` or `not_applicable` with a note that repeats the note the
/// element last carried before this occasion.
pub fn standing_decline(occasion: &OccasionRecord, note_before: Option<&str>) -> bool {
    matches!(
        occasion.response,
        Some(Response::Declined | Response::NotApplicable)
    ) && match (
        normal_note(occasion.note.as_deref()),
        normal_note(note_before),
    ) {
        (Some(given), Some(before)) => given == before,
        _ => false,
    }
}

/// The last non-empty note an element carried before an occasion: the note
/// of its latest earlier occasion that has one.
pub fn note_before(
    txn: &dyn Txn,
    node: &ElementNode,
    occasion: OccasionId,
) -> MemResult<Option<String>> {
    let mut earlier = txn.occasions_of_node(node.node)?;
    earlier.retain(|o| o.id < occasion && normal_note(o.note.as_deref()).is_some());
    earlier.sort_by_key(|o| o.id);
    Ok(earlier.pop().and_then(|o| o.note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r12_responses_1_each_response_applies_to_the_kinds_of_the_table() {
        use ElementKind::{Caution, Commitment, Fact, Procedure};
        for (response, kinds) in [
            (Response::Note, vec![Fact, Caution]),
            (Response::Used, vec![Fact, Caution]),
            (Response::Later, vec![Fact, Commitment, Procedure, Caution]),
            (Response::Resolve, vec![Commitment]),
            (Response::Followed, vec![Procedure, Caution]),
            (Response::Adapted, vec![Procedure, Caution]),
            (Response::Declined, vec![Procedure, Caution]),
            (
                Response::NotApplicable,
                vec![Fact, Commitment, Procedure, Caution],
            ),
            (Response::Revise, vec![Fact, Commitment, Procedure, Caution]),
        ] {
            for kind in [Fact, Commitment, Procedure, Caution] {
                assert_eq!(
                    applies_to(response, kind),
                    kinds.contains(&kind),
                    "{response:?} on {kind:?}"
                );
            }
        }
    }

    #[test]
    fn r12_miss_2_notes_are_compared_trimmed_lower_cased_and_collapsed() {
        assert_eq!(
            normal_note(Some("  Not  on THIS\tbranch ")),
            Some("not on this branch".to_owned())
        );
        assert_eq!(normal_note(Some("   ")), None, "an empty note is no note");
        let occasion = OccasionRecord {
            response: Some(Response::Declined),
            note: Some("Not on this  branch".into()),
            ..OccasionRecord::default()
        };
        assert!(standing_decline(&occasion, Some("not on this branch")));
        assert!(!standing_decline(&occasion, Some("another reason")));
        assert!(!standing_decline(&occasion, None));
        let followed = OccasionRecord {
            response: Some(Response::Followed),
            ..occasion
        };
        assert!(!standing_decline(&followed, Some("not on this branch")));
    }
}
