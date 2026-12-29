// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Looking back at answers (SPEC.md section 14.1). Before a round is
//! rated the model is shown those of its answers in the round that the
//! memory has reason to doubt, and judges each: it gives the answer that
//! was true, with a word on why. The round is then learned from by the
//! answers as they stand. Nothing here stops an action or refuses an
//! answer: the model is asked, and what it says is taken.

use crate::Env;
use crate::frames::one_line;
use crate::records::open_fetched;
use crate::responses::applies_to;
use crate::rows;
use crate::transaction::IdPool;
use mem_types::{
    Complied, ElementKind, ErrorCode, IdRef, MemError, MemResult, NodeId, OccasionRecord, Response,
    RoundRow, SessionRow, TurnNo, TurnRow, Txn,
};
use std::collections::BTreeSet;

/// Why the memory doubts an answer.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// `followed`, and the element's own check was not met in the turn.
    CheckNotMet,
    /// `not_applicable`, and an action that the element's own trigger
    /// names was then made in the turn.
    ActedOnIt {
        /// The tool of that action.
        tool: String,
    },
    /// `not_applicable`, this many times one after the other.
    Run(u64),
    /// `not_applicable`, given to this many elements by one response.
    Together(u32),
}

impl Reason {
    /// Where the reason stands in the order of the list: what was
    /// observed comes before what was counted.
    fn rank(&self) -> u8 {
        match self {
            Reason::CheckNotMet => 0,
            Reason::ActedOnIt { .. } => 1,
            Reason::Run(_) => 2,
            Reason::Together(_) => 3,
        }
    }
}

/// An answer to look back at.
#[derive(Clone, Debug, PartialEq)]
pub struct Doubt {
    /// The element, as it is printed.
    pub id: String,
    /// Its node.
    pub node: NodeId,
    /// The turn of the answer.
    pub turn: TurnNo,
    /// The element's kind.
    pub kind: ElementKind,
    /// Its gist.
    pub gist: String,
    /// The answer given.
    pub answer: Response,
    /// Why it is doubted.
    pub reason: Reason,
}

impl Doubt {
    /// The line of the answer in the frame of section 14.1.
    pub fn line(&self) -> String {
        let answer = self.answer.as_str();
        let why = match &self.reason {
            Reason::CheckNotMet => {
                format!("you answered {answer}; its check was not met in that turn")
            }
            Reason::ActedOnIt { tool } => format!(
                "you answered {answer}; after it, in that turn, you used {} on what its own trigger names",
                one_line(tool)
            ),
            Reason::Run(run) => format!(
                "you answered {answer}, now {run} times running; if that is true, fade it: mem_fade {}",
                self.id
            ),
            Reason::Together(count) => {
                format!("you answered {answer} to {count} elements in one call")
            }
        };
        format!(
            "{} {} {}: {} | {why}",
            self.id,
            IdRef::Turn(self.turn),
            self.kind.as_str(),
            one_line(&self.gist)
        )
    }
}

/// The session's round that is open, if it has one.
fn open_round(txn: &dyn Txn, session: &SessionRow) -> MemResult<Option<RoundRow>> {
    let Some(id) = session.open_round else {
        return Ok(None);
    };
    Ok(txn.round(id)?.filter(|round| !round.closed))
}

/// The answers of the round's turns: each occasion of a turn that has an
/// answer. Those of the turn now open are left out unless `with_open`.
fn answered(
    txn: &dyn Txn,
    session: &SessionRow,
    round: &RoundRow,
    with_open: bool,
) -> MemResult<Vec<(TurnNo, OccasionRecord)>> {
    let mut found = Vec::new();
    for number in &round.turns {
        if !with_open && session.open_turn == Some(*number) {
            continue;
        }
        for occasion in txn.occasions_of_turn(*number)? {
            if occasion.response.is_some() && occasion.pass.is_none() {
                found.push((*number, occasion));
            }
        }
    }
    Ok(found)
}

/// Why the memory doubts an answer, if it does.
fn reason_of(
    txn: &dyn Txn,
    env: &Env<'_>,
    turn: TurnNo,
    occasion: &OccasionRecord,
    na_run: u64,
) -> MemResult<Option<Reason>> {
    let config = env.config;
    Ok(match occasion.response {
        Some(Response::Followed) if occasion.complied == Complied::No => Some(Reason::CheckNotMet),
        Some(Response::NotApplicable) => {
            // The governed action, where it is a later one than the
            // action the element was shown at: that one was already under
            // way when the element was weighed, and says nothing more.
            let later_action = match occasion.action_ref {
                Some(index) => txn
                    .actions_of_turn(turn)?
                    .into_iter()
                    .find(|action| action.index == index)
                    .filter(|action| occasion.point.is_none() || action.point != occasion.point),
                None => None,
            };
            if let Some(action) = later_action {
                Some(Reason::ActedOnIt { tool: action.name })
            } else if na_run >= config.na_fade {
                Some(Reason::Run(na_run))
            } else if u64::from(occasion.answered_with) >= config.batch {
                Some(Reason::Together(occasion.answered_with))
            } else {
                None
            }
        }
        _ => None,
    })
}

/// The answers of the session's open round that the memory has reason to
/// doubt and the model has not yet judged, in the order they are shown:
/// what was observed first, then what was counted; within that the later
/// turn first. An element doubted only for how often or how it was
/// answered is listed once, at its latest answer.
pub fn doubts(txn: &dyn Txn, env: &Env<'_>, session: &SessionRow) -> MemResult<Vec<Doubt>> {
    let Some(round) = open_round(txn, session)? else {
        return Ok(Vec::new());
    };
    let mut found: Vec<Doubt> = Vec::new();
    // Elements whose latest answer has been judged: a count is doubted
    // once, at the latest answer, and that doubt is then settled.
    let mut settled: BTreeSet<NodeId> = BTreeSet::new();
    let mut answers = answered(txn, session, &round, false)?;
    answers.sort_by_key(|(turn, occasion)| (std::cmp::Reverse(*turn), occasion.id));
    for (turn, occasion) in answers {
        if occasion.judged {
            settled.insert(occasion.node);
            continue;
        }
        let Some(node) = txn.element_node(occasion.node)? else {
            continue;
        };
        if !node.state.is_live() {
            continue;
        }
        let Some(reason) = reason_of(txn, env, turn, &occasion, node.na_run)? else {
            continue;
        };
        if reason.rank() >= 2
            && (settled.contains(&node.node) || found.iter().any(|doubt| doubt.node == node.node))
        {
            continue;
        }
        let version = rows::current_version(txn, &node)?;
        found.push(Doubt {
            id: IdRef::Element(version.id).to_string(),
            node: node.node,
            turn,
            kind: node.kind,
            gist: version.gist.clone(),
            answer: occasion.response.unwrap_or(Response::NotApplicable),
            reason,
        });
    }
    found.sort_by_key(|doubt| {
        (
            doubt.reason.rank(),
            std::cmp::Reverse(doubt.turn),
            doubt.node,
        )
    });
    Ok(found)
}

/// What a judgment did.
#[derive(Clone, Debug, PartialEq)]
pub struct Judgment {
    /// The turn of the answer judged.
    pub turn: TurnNo,
    /// The answer as it stood.
    pub before: Response,
    /// The answer as it stands now.
    pub after: Response,
    /// How many times running the element stands answered
    /// `not_applicable`.
    pub na_run: u64,
}

/// The answers a judgment may give: judgments of what was done. `later`
/// and `resolve` change what happens next, and are given to the element
/// itself when it is offered.
const JUDGMENTS: [Response; 6] = [
    Response::Note,
    Response::Used,
    Response::Followed,
    Response::Adapted,
    Response::Declined,
    Response::NotApplicable,
];

fn refuse(message: impl Into<String>) -> MemError {
    MemError::refused(ErrorCode::BadArgument, message)
}

/// `mem amend` (section 14.1): the model's judgment of an answer it gave
/// earlier in the session's open round. `of_turn` names the turn of the
/// answer; with none it is the element's latest answer in the round, one
/// not yet judged before one that is. The answer given replaces the one
/// that stood, which is kept as `amended_from`; the same answer given
/// again leaves it standing. Either way the occasion is marked judged and
/// takes the note.
///
/// An answer changed from `not_applicable` ends the rest that answer gave
/// in the session, where no later answer of the round gave one, and ends
/// the element's run of such answers. In an open turn the element gets an
/// occasion there if it has none, as for any command that names it; what
/// its attention adds to other entries goes to the context of the turn
/// judged.
#[allow(clippy::too_many_arguments)]
pub fn judge(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    session: &SessionRow,
    open: Option<&TurnRow>,
    node: NodeId,
    of_turn: Option<TurnNo>,
    response: Response,
    note: Option<&str>,
    step: Option<u64>,
) -> MemResult<Judgment> {
    let mut row = txn
        .element_node(node)?
        .ok_or_else(|| MemError::refused(ErrorCode::UnknownId, "no element has that id"))?;
    if !JUDGMENTS.contains(&response) || !applies_to(response, row.kind) {
        let fit: Vec<&str> = JUDGMENTS
            .iter()
            .filter(|r| applies_to(**r, row.kind))
            .map(|r| r.as_str())
            .collect();
        return Err(refuse(format!(
            "a {} is judged as one of: {}",
            row.kind.as_str(),
            fit.join(", ")
        )));
    }
    let note = note
        .map(str::trim)
        .filter(|note| !note.is_empty())
        .ok_or_else(|| {
            refuse("give a `note`: what you did about it, or why it had no bearing on that work")
        })?;
    let mut round = open_round(txn, session)?
        .ok_or_else(|| refuse("there is no round open with answers to look back at"))?;
    // Every answer to the element in the round, in order of turn; the
    // one judged is of a turn before the turn now open.
    let mut answers: Vec<(TurnNo, OccasionRecord)> = answered(txn, session, &round, true)?
        .into_iter()
        .filter(|(_, occasion)| occasion.node == node)
        .collect();
    answers.sort_by_key(|(turn, _)| *turn);
    let earlier = |number: &TurnNo| session.open_turn != Some(*number);
    let at = match of_turn {
        Some(turn) => answers
            .iter()
            .position(|(number, _)| *number == turn && earlier(number)),
        None => answers
            .iter()
            .rposition(|(number, occasion)| earlier(number) && !occasion.judged)
            .or_else(|| answers.iter().rposition(|(number, _)| earlier(number))),
    }
    .ok_or_else(|| {
        refuse("that element has no answer of yours in an earlier turn of this round")
    })?;
    // What was answered after it, the turn now open included.
    let later: Vec<Response> = answers[at + 1..]
        .iter()
        .filter_map(|(_, occasion)| occasion.response)
        .collect();
    let (turn, mut occasion) = answers.swap_remove(at);
    let before = occasion.response.unwrap_or(response);
    // An answer is counted at its first judgment.
    let first = !occasion.judged;
    if before == response {
        if first {
            round.answers_upheld = round.answers_upheld.saturating_add(1);
        }
    } else {
        occasion.amended_from.get_or_insert(before);
        occasion.response = Some(response);
        if first {
            round.answers_amended = round.answers_amended.saturating_add(1);
        }
        if before == Response::NotApplicable {
            // It did bear on the work: the rest that answer gave ends,
            // unless a later answer gave one; and the run of such answers
            // is what has been given since.
            let later_rest = later.iter().any(|given| {
                matches!(
                    given,
                    Response::Note | Response::Used | Response::Declined | Response::NotApplicable
                )
            });
            if !later_rest {
                txn.delete_rest(node, &session.id)?;
            }
            row.na_run = later.iter().fold(0, |run, given| {
                if *given == Response::NotApplicable {
                    run + 1
                } else {
                    0
                }
            });
        }
    }
    occasion.judged = true;
    occasion.note = Some(note.to_owned());
    row.last_note = Some(note.to_owned());
    txn.put_occasion(&occasion)?;
    txn.put_round(&round)?;
    txn.put_element_node(&row)?;
    if let Some(open) = open {
        let wide = rows::store_wide(txn, env.config)?;
        if let Some(opened) = open_fetched(txn, ids, &wide, &row, open, step, true)?
            && let Some(mut fetched) = txn.occasion(opened)?
        {
            fetched.context_of = Some(turn);
            txn.put_occasion(&fetched)?;
        }
    }
    let na_run = txn.element_node(node)?.map_or(row.na_run, |now| now.na_run);
    Ok(Judgment {
        turn,
        before,
        after: response,
        na_run,
    })
}
