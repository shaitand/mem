// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Looking back at answers (SPEC.md sections 14.1 and 14.2). Before a
//! round is rated the model is shown those of its answers in the round
//! that the memory has reason to doubt, and judges them: it gives the
//! answer that was true, with a word on each. The round is then learned
//! from by the answers as they stand. Nothing here stops an action or
//! refuses an answer: the model is asked, and what it says is taken.
//!
//! One answer given to several elements is doubted for nothing by itself.
//! What is doubted is what was observed, and a pattern: the same elements
//! answered `not_applicable` together time after time.

use crate::Env;
use crate::attribution::{unused, unused_answer};
use crate::context::{context_vector, situation_nearness};
use crate::context_text::{ContextText, input_part};
use crate::frames::one_line;
use crate::records::open_fetched;
use crate::responses::{applies_to, normal_note};
use crate::rows;
use crate::transaction::IdPool;
use mem_types::{
    CommandId, Complied, ElementKind, ElementNode, EmbedUse, ErrorCode, IdKind, IdRef, JudgedAt,
    MeaningVector, MemError, MemResult, NodeId, OccasionRecord, Response, RoundRow, SessionRow,
    SituationRow, TurnNo, TurnRow, Txn,
};
use std::collections::{BTreeMap, BTreeSet};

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
    /// Given by one response with an answer that what was done next did
    /// not bear out.
    With {
        /// That other element, as it is printed.
        other: String,
    },
    /// `not_applicable`, this many times one after the other, given by
    /// one response with others answered so as often: the pattern.
    Pattern {
        /// The element's run of such answers.
        run: u64,
        /// How many elements of that response make the pattern, this one
        /// counted.
        of: u32,
    },
    /// `not_applicable`, this many times one after the other.
    Run(u64),
}

impl Reason {
    /// Where the reason stands in the order of the list: what was
    /// observed comes before what was counted.
    fn rank(&self) -> u8 {
        match self {
            Reason::CheckNotMet => 0,
            Reason::ActedOnIt { .. } => 1,
            Reason::With { .. } => 2,
            Reason::Pattern { .. } => 3,
            Reason::Run(_) => 4,
        }
    }

    /// Whether the answer is doubted for how often or how the element was
    /// answered, and for nothing seen in the turn.
    pub fn is_counted(&self) -> bool {
        self.rank() >= 3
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
            Reason::With { other } => format!(
                "you answered {answer} in one call with {other}, and what you did next did not bear that answer out"
            ),
            Reason::Pattern { run, of } => format!(
                "you answered {answer}, now {run} times running, in one call with {} others answered so time after time",
                of.saturating_sub(1)
            ),
            Reason::Run(run) => format!(
                "you answered {answer}, now {run} times running; fade it if it bears on no work like this (mem_fade {}), or say when it would",
                self.id
            ),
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

/// The elements a pattern names, in the order of the list, each once.
pub fn pattern_ids(found: &[Doubt]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for doubt in found {
        if matches!(doubt.reason, Reason::Pattern { .. }) && !ids.contains(&doubt.id) {
            ids.push(doubt.id.clone());
        }
    }
    ids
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

/// What the turn itself showed against an answer, taken as `given`: the
/// check of a `followed` that was not met, or an action made after a
/// `not_applicable` on what the element's own trigger names.
fn observed(
    txn: &dyn Txn,
    turn: TurnNo,
    occasion: &OccasionRecord,
    given: Option<Response>,
) -> MemResult<Option<Reason>> {
    Ok(match given {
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
            later_action.map(|action| Reason::ActedOnIt { tool: action.name })
        }
        _ => None,
    })
}

/// One answer of the round with what is known of it.
struct Answer {
    turn: TurnNo,
    occasion: OccasionRecord,
    /// The element, where it is live.
    node: Option<ElementNode>,
    /// What the turn showed against the answer as it was first given.
    seen: Option<Reason>,
}

impl Answer {
    /// Whether the model looked back at the answer and left it standing.
    fn upheld(&self) -> bool {
        self.occasion.judged && self.occasion.amended_from.is_none()
    }
}

/// Whether an element's run of answers that say it was not used is one to
/// look back at (section 14.1): `NA_FADE` or more, and grown since the
/// element was last faded. A fade answers the run as it stood; the
/// element set aside again after it is doubted at once.
pub fn run_doubted(config: &mem_types::Config, node: &ElementNode) -> bool {
    node.na_run >= config.na_fade && node.na_faded.is_none_or(|at| node.na_run > at)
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
    let config = env.config;
    let mut answers: Vec<Answer> = Vec::new();
    for (turn, occasion) in answered(txn, session, &round, false)? {
        let node = txn
            .element_node(occasion.node)?
            .filter(|node| node.state.is_live());
        let first = occasion.amended_from.or(occasion.response);
        let seen = observed(txn, turn, &occasion, first)?;
        answers.push(Answer {
            turn,
            occasion,
            node,
            seen,
        });
    }
    answers.sort_by_key(|answer| (std::cmp::Reverse(answer.turn), answer.occasion.id));
    // The answers each response gave, by the command that gave them.
    let mut by_call: BTreeMap<CommandId, Vec<usize>> = BTreeMap::new();
    for (at, answer) in answers.iter().enumerate() {
        if let Some(call) = answer.occasion.answered_by {
            by_call.entry(call).or_default().push(at);
        }
    }
    let none: Vec<usize> = Vec::new();
    let mates = |at: usize| {
        answers[at]
            .occasion
            .answered_by
            .and_then(|call| by_call.get(&call))
            .unwrap_or(&none)
    };
    let mut found: Vec<Doubt> = Vec::new();
    // Elements whose latest answer has been judged: a count is doubted
    // once, at the latest answer, and that doubt is then settled.
    let mut settled: BTreeSet<NodeId> = BTreeSet::new();
    for (at, answer) in answers.iter().enumerate() {
        if answer.occasion.judged {
            settled.insert(answer.occasion.node);
            continue;
        }
        let Some(node) = &answer.node else {
            continue;
        };
        let stands_aside = unused(&answer.occasion);
        let reason = if let Some(seen) = &answer.seen {
            Some(seen.clone())
        } else if let Some(other) = mates(at)
            .iter()
            .map(|mate| &answers[*mate])
            .filter(|mate| mate.occasion.node != node.node)
            .filter(|mate| mate.seen.is_some() && !mate.upheld())
            .min_by_key(|mate| mate.occasion.node)
        {
            // One act of judgment gave them all, and it was shown wrong
            // for one of them.
            let other = match txn.element_node(other.occasion.node)? {
                Some(row) => IdRef::Element(rows::current_version(txn, &row)?.id).to_string(),
                None => IdRef::Element(other.occasion.element).to_string(),
            };
            Some(Reason::With { other })
        } else if stands_aside && run_doubted(config, node) {
            // The pattern: given together with others that were also
            // answered so time after time.
            let mut together: BTreeSet<NodeId> = BTreeSet::new();
            if u64::from(answer.occasion.answered_with) >= config.batch {
                for mate in mates(at).iter().map(|mate| &answers[*mate]) {
                    if unused(&mate.occasion)
                        && mate
                            .node
                            .as_ref()
                            .is_some_and(|row| run_doubted(config, row))
                    {
                        together.insert(mate.occasion.node);
                    }
                }
            }
            let of = u32::try_from(together.len()).unwrap_or(u32::MAX);
            if u64::from(of) >= config.batch {
                Some(Reason::Pattern {
                    run: node.na_run,
                    of,
                })
            } else {
                Some(Reason::Run(node.na_run))
            }
        } else {
            None
        };
        let Some(reason) = reason else {
            continue;
        };
        if reason.is_counted()
            && (settled.contains(&node.node) || found.iter().any(|doubt| doubt.node == node.node))
        {
            continue;
        }
        let version = rows::current_version(txn, node)?;
        found.push(Doubt {
            id: IdRef::Element(version.id).to_string(),
            node: node.node,
            turn: answer.turn,
            kind: node.kind,
            gist: version.gist.clone(),
            answer: answer.occasion.response.unwrap_or(Response::NotApplicable),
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

/// Marks the elements whose answers were shown for a count: from here an
/// answer of `not_applicable` given to one of them together with others
/// gives it no rest (section 12, "After a warning"). `shown` is the lines
/// printed; every element a pattern names is marked, printed or not.
pub fn mark_warned(txn: &mut dyn Txn, found: &[Doubt], shown: usize) -> MemResult<()> {
    for (at, doubt) in found.iter().enumerate() {
        let named = matches!(doubt.reason, Reason::Pattern { .. });
        if !doubt.reason.is_counted() || (at >= shown && !named) {
            continue;
        }
        if let Some(mut row) = txn.element_node(doubt.node)?
            && !row.na_warned
        {
            row.na_warned = true;
            txn.put_element_node(&row)?;
        }
    }
    Ok(())
}

/// One answer to judge.
#[derive(Clone, Copy, Debug, Default)]
pub struct Judging<'a> {
    /// The element.
    pub node: NodeId,
    /// The turn of the answer; with none, the element's latest answer in
    /// the round, one not yet judged before one that is.
    pub of_turn: Option<TurnNo>,
    /// What the model did about the element in that turn, or why it had
    /// no bearing on that work.
    pub note: Option<&'a str>,
    /// With `not_applicable`: an example of work it would bear on.
    pub when: Option<&'a str>,
    /// The meaning vector of that example, where it has one.
    pub when_vector: Option<&'a MeaningVector>,
}

/// What a judgment did.
#[derive(Clone, Debug, PartialEq)]
pub struct Judgment {
    /// The element judged.
    pub node: NodeId,
    /// The turn of the answer judged.
    pub turn: TurnNo,
    /// The answer as it stood.
    pub before: Response,
    /// The answer as it stands now.
    pub after: Response,
    /// How many times running the element stands answered
    /// `not_applicable`.
    pub na_run: u64,
    /// The situation the example given stands for, where one was found
    /// or made.
    pub toward: Option<NodeId>,
}

/// The answers a judgment may give: judgments of what was done. `later`
/// and `resolve` change what happens next, and are given to the element
/// itself when it is offered.
const JUDGMENTS: [Response; 5] = [
    Response::Used,
    Response::Followed,
    Response::Adapted,
    Response::Declined,
    Response::NotApplicable,
];

fn refuse(message: impl Into<String>) -> MemError {
    MemError::refused(ErrorCode::BadArgument, message)
}

/// The meaning of an example of when an element would apply (section
/// 14.2): its text as a context text with no action part, and the vector
/// of that. It may wait on a configured server, so it is made before the
/// judgment's transaction begins.
pub fn example_meaning(env: &Env<'_>, example: &str) -> Option<MeaningVector> {
    let text = ContextText {
        input: input_part(env.config, example),
        action: String::new(),
    };
    context_vector(env, &text, EmbedUse::Point).0
}

/// The situation an example stands for (section 14.2): the stored
/// situation nearest it where that nearness is at least `SIT_REUSE`,
/// otherwise a new one made from the example's words. Nothing with no
/// calibration, or while a recompute is owed.
fn supposed_situation(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    example: &str,
    vector: &MeaningVector,
) -> MemResult<Option<NodeId>> {
    let wide = rows::store_wide(txn, env.config)?;
    let Some(calibration) = rows::calibration_in_use(txn, env, &wide)? else {
        return Ok(None);
    };
    let Some(near) = situation_nearness(txn, env, &calibration, &wide, vector)? else {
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
        return Ok(Some(node));
    }
    let node = NodeId(ids.take(IdKind::Node)?);
    let now = wide.now();
    txn.put_situation(&SituationRow {
        id: node,
        input_text: input_part(env.config, example),
        action_text: String::new(),
        vector: Some(vector.clone()),
        created: now,
        last_attended: now,
    })?;
    Ok(Some(node))
}

/// The call that judges (section 14.1): whose it is, the turn it was made
/// in and the step there, where a turn is open, and the one answer it
/// gives to every answer it names.
#[derive(Debug, Clone, Copy)]
pub struct JudgedBy<'a> {
    /// The session.
    pub session: &'a SessionRow,
    /// The turn the session has open.
    pub open: Option<&'a TurnRow>,
    /// The answer given.
    pub response: Response,
    /// The step of the call in that turn.
    pub step: Option<u64>,
}

/// `mem amend` (section 14.1): the model's judgment of an answer it gave
/// earlier in the session's open round. The answer given replaces the one
/// that stood, which is kept as `amended_from`; the same answer given
/// again leaves it standing. Either way the occasion is marked judged and
/// takes the note.
///
/// An answer changed from `not_applicable` ends the rest that answer gave
/// in the session, where no later answer of the round gave one, and ends
/// the element's run of such answers. One judged `not_applicable` carries
/// an example of when the element would apply; in an open turn the
/// situation that example stands for is found or made, and the element is
/// tied to it at the round close by the thought the judgment took
/// (section 14.2). In an open turn the element gets an occasion there if
/// it has none, as for any command that names it.
pub fn judge(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    by: &JudgedBy<'_>,
    item: &Judging<'_>,
) -> MemResult<Judgment> {
    let JudgedBy {
        session,
        open,
        response,
        step,
    } = *by;
    let node = item.node;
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
    let aside = response == Response::NotApplicable;
    fn filled(text: Option<&str>) -> Option<&str> {
        text.map(str::trim).filter(|text| !text.is_empty())
    }
    let note = filled(item.note).ok_or_else(|| {
        refuse(if aside {
            "give a `note`: why it had no bearing on that work"
        } else {
            "give a `note`: what you did about it in that turn"
        })
    })?;
    let when = if aside {
        Some(filled(item.when).ok_or_else(|| {
            refuse(
                "give `when`: an example of work it would bear on. If it would bear on none, fade it instead: mem_fade",
            )
        })?)
    } else {
        None
    };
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
    let at = match item.of_turn {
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
    let later: Vec<(Response, bool)> = answers[at + 1..]
        .iter()
        .filter_map(|(_, occasion)| occasion.response.map(|given| (given, occasion.misfit)))
        .collect();
    let (turn, mut occasion) = answers.swap_remove(at);
    let before = occasion.response.unwrap_or(response);
    // Whether the answer judged said the element was not used: set aside,
    // or seen and no more.
    let was_unused = unused(&occasion);
    // An answer is counted at its first judgment.
    let first = !occasion.judged;
    if before == response {
        if first {
            round.answers_upheld = round.answers_upheld.saturating_add(1);
        }
    } else {
        occasion.amended_from.get_or_insert(before);
        occasion.response = Some(response);
        // A judgment fits the element's kind.
        occasion.misfit = false;
        if first {
            round.answers_amended = round.answers_amended.saturating_add(1);
        }
        if was_unused && !aside {
            // It did bear on the work: the rest that answer gave ends,
            // unless a later answer gave one; and the run of such answers
            // is what has been given since.
            let later_rest = later.iter().any(|(given, misfit)| {
                *misfit
                    || matches!(
                        given,
                        Response::Note
                            | Response::Used
                            | Response::Declined
                            | Response::NotApplicable
                    )
            });
            if !later_rest {
                txn.delete_rest(node, &session.id)?;
            }
            row.na_run = later.iter().fold(0, |run, (given, misfit)| {
                if *misfit || unused_answer(*given) {
                    run + 1
                } else {
                    0
                }
            });
            row.na_faded = row.na_faded.map(|at| at.min(row.na_run));
        }
    }
    // The situation the example stands for. It is found or made only in
    // an open turn: with none, no thought is measured on the judgment and
    // nothing would tie the element to it.
    let toward = match (when, item.when_vector, open) {
        (Some(example), Some(vector), Some(_)) => {
            supposed_situation(txn, env, ids, example, vector)?
        }
        _ => None,
    };
    occasion.judged = true;
    occasion.note = Some(note.to_owned());
    occasion.when = when.map(str::to_owned);
    occasion.toward = toward;
    occasion.judged_at = match (open, step) {
        (Some(open), Some(step)) => Some(JudgedAt {
            turn: open.number,
            step,
        }),
        _ => None,
    };
    row.last_note = Some(note.to_owned());
    // Judged: the warning of a pattern, if it had one, is answered.
    row.na_warned = false;
    if let Some(situation) = toward
        && !row.supposed.contains(&situation)
    {
        row.supposed.push(situation);
    }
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
        node,
        turn,
        before,
        after: response,
        na_run,
        toward,
    })
}

/// Several answers judged by one command (section 14.1): one answer for
/// all of them, a note for each, all of them or none. A note that repeats
/// another of the same command word for word is taken, and counted.
pub fn judge_each(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    by: &JudgedBy<'_>,
    items: &[Judging<'_>],
) -> MemResult<Vec<Judgment>> {
    let session = by.session;
    let several = items.len() > 1;
    let mut judged = Vec::with_capacity(items.len());
    for item in items {
        let judgment = judge(txn, env, ids, by, item).map_err(|error| match error {
            MemError::Refused { code, message } if several => {
                let name = txn
                    .element_node(item.node)
                    .ok()
                    .flatten()
                    .map_or_else(String::new, |row| {
                        format!("{}: ", IdRef::Element(row.current))
                    });
                MemError::refused(code, format!("{name}{message}"))
            }
            other => other,
        })?;
        judged.push(judgment);
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let same = items
        .iter()
        .filter_map(|item| normal_note(item.note))
        .filter(|note| !seen.insert(note.clone()))
        .count();
    if same > 0
        && let Some(mut round) = open_round(txn, session)?
    {
        round.notes_same = round
            .notes_same
            .saturating_add(u32::try_from(same).unwrap_or(u32::MAX));
        txn.put_round(&round)?;
    }
    Ok(judged)
}
