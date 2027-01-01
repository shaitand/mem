// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The store-wide row and the records of sessions, turns, rounds, rests,
//! passes, pairs, occasions, exposure, the command log and requests
//! (SPEC.md sections 5.7, 5.8, 5.9, 21 and 22.1).
//!
//! These are plain rows. Every rule about when a field changes is the
//! engine's. Each row has a `Default`, so a row can be built by naming the
//! fields that matter and taking the rest from `..Default::default()`.

use crate::attention::AttentionReport;
use crate::ids::{
    CommandId, ComponentId, ElementId, ExposureId, IdRef, NodeId, OccasionId, PassId, PointId,
    RequestId, RoundId, RoundNo, ScopeId, SessionId, TurnNo,
};
use crate::meaning::MeaningVector;
use crate::node::ContextEntry;
use crate::num::WallMs;
use crate::scope::StackEntry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Whether a flag is unset: such a flag is left out of the stored text, so
/// that a record made before the flag existed reads and writes the same.
#[allow(clippy::trivially_copy_pass_by_ref)]
pub(crate) fn is_no_count(count: &u64) -> bool {
    *count == 0
}

pub(crate) fn is_false(flag: &bool) -> bool {
    !*flag
}

/// The rating of a round (section 14): worse than usual, about usual, or
/// better than usual.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Rating {
    /// Worse than usual: `r = -1`.
    Worse,
    /// About usual: `r = 0`.
    #[default]
    Usual,
    /// Better than usual: `r = +1`.
    Better,
}

impl Rating {
    /// `r`: -1, 0 or +1 (section 14, step 1).
    pub fn value(self) -> i8 {
        match self {
            Rating::Worse => -1,
            Rating::Usual => 0,
            Rating::Better => 1,
        }
    }

    /// The word the model answers with (`mem rate worse|usual|better`).
    pub fn as_str(self) -> &'static str {
        match self {
            Rating::Worse => "worse",
            Rating::Usual => "usual",
            Rating::Better => "better",
        }
    }
}

/// The store-wide values, all in one row (section 5.7). The calibration is
/// stored beside it (`Txn::calibration`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoreWide {
    /// `H`, the horizon. Moved only by a regret and by a trace that expires
    /// with none (section 16).
    pub h: f64,
    /// The running mean of the share of every measured occasion of every
    /// round closed so far (section 14, step 4).
    pub s_mean: f64,
    /// How many shares `s_mean` holds.
    pub s_count: u64,
    /// How many rounds have closed. `now` is this plus 1.
    pub rounds_closed: u64,
    /// Raised by 1 by every operation that changes what is learned
    /// (section 22.1, rule 7).
    pub seq: u64,
    /// Rounds rated better.
    pub rated_better: u64,
    /// Rounds rated worse.
    pub rated_worse: u64,
    /// `rounds_closed` at the end of the last idle pass.
    pub last_idle: u64,
    /// The id of the meaning component in use; empty with none.
    pub meaning_by: Option<ComponentId>,
    /// The last `RATE_WIN` ratings, oldest first.
    pub rating_window: Vec<Rating>,
    /// The running mean of the total thinking of the measured turns of
    /// the root seat (section 32.1).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub t_mean: f64,
    /// How many turns `t_mean` holds.
    #[serde(default, skip_serializing_if = "is_none_yet")]
    pub t_count: u64,
    /// The running mean of the total thinking of the measured turns of
    /// the root seat that carried words of the user's own (section 11,
    /// "Share"): what a usual turn takes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub spoken_mean: f64,
    /// How many turns `spoken_mean` holds.
    #[serde(default, skip_serializing_if = "is_none_yet")]
    pub spoken_count: u64,
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

fn is_none_yet(count: &u64) -> bool {
    *count == 0
}

impl StoreWide {
    /// The row of a new store: `H` at its chosen start, everything else at
    /// the starting values of section 5.7.
    pub fn starting(h: f64, meaning_by: Option<ComponentId>) -> Self {
        StoreWide {
            h,
            s_mean: 0.0,
            s_count: 0,
            rounds_closed: 0,
            seq: 0,
            rated_better: 0,
            rated_worse: 0,
            last_idle: 0,
            meaning_by,
            rating_window: Vec::new(),
            t_mean: 0.0,
            t_count: 0,
            spoken_mean: 0.0,
            spoken_count: 0,
        }
    }

    /// `now`: `rounds_closed + 1` (section 4).
    pub fn now(&self) -> RoundNo {
        RoundNo(self.rounds_closed.saturating_add(1))
    }
}

impl Default for StoreWide {
    /// The row of a new store with the default horizon of section 24 (1.0)
    /// and no meaning component named.
    fn default() -> Self {
        StoreWide::starting(1.0, None)
    }
}

/// One key and value kept by the store process for its own bookkeeping:
/// anything it must remember that is not one of the rows of section 5 (for
/// example the round of the last backup).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaRow {
    /// The key.
    pub key: String,
    /// The value.
    pub value: String,
}

/// The meaning vector of an element, stored beside its node (section 5.2,
/// `meaning` and `meaning_by`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ElementVectorRow {
    /// The element's node.
    pub node: NodeId,
    /// Its vector, with the id of the component that made it.
    pub vector: MeaningVector,
}

/// A session record (section 5.8).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRow {
    /// The harness's session id.
    pub id: SessionId,
    /// How many turns the session has opened. Rests are counted against it.
    pub turn_count: u64,
    /// Its open round, if it has one.
    pub open_round: Option<RoundId>,
    /// Its open turn, if it has one.
    pub open_turn: Option<TurnNo>,
    /// The last turn it opened, open or closed.
    pub last_turn: Option<TurnNo>,
    /// Whether the session has ended. A later request with the same id
    /// reopens it with a new round.
    pub ended: bool,
    /// The wall time of its last request. Read only by section 22.1, rule 9.
    pub last_request: WallMs,
    /// The session's working folder, against which paths are put in normal
    /// form (section 5.4).
    pub working_folder: Option<String>,
    /// The seat of the session (section 31.2): the root where it names no
    /// scope.
    #[serde(default, skip_serializing_if = "ScopeId::is_root")]
    pub seat: ScopeId,
    /// The scopes the session names, in order, each with the mode it was
    /// named with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stack: Vec<StackEntry>,
    /// The stack `scope use` named, which takes the place of what the
    /// client gives from the session's next prompt (section 31.10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_stack: Option<Vec<StackEntry>>,
    /// Whether the session's stack is one `scope use` named. It then holds
    /// for the session, whatever the client gives, until `scope use` with
    /// no name gives the stack back to the client.
    #[serde(default, skip_serializing_if = "is_false")]
    pub own_stack: bool,
    /// Whether the session has been shown the instruction on how to answer
    /// in full, and has left no offered element unanswered since (section
    /// 9.3). While it is set the offered list opens with the short line.
    #[serde(default, skip_serializing_if = "is_false")]
    pub told: bool,
    /// The round of the session in which the line that an idle pass is due
    /// was last printed: it is printed once in a round (section 17).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_told: Option<RoundId>,
    /// What else the session has been told in full, and what it has let
    /// lapse since (sections 9.3 and 14).
    #[serde(default, skip_serializing_if = "Heard::is_nothing")]
    pub heard: Heard,
}

/// What a session has been told in full besides how to answer, and what
/// it has let lapse since it was told (sections 9.3, 14 and 14.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heard {
    /// The turns that left an offered element unanswered since the
    /// instruction on how to answer was last shown in full. At
    /// `TOLD_AGAIN` of them it is shown in full again.
    #[serde(default)]
    pub missed: u64,
    /// Whether the rating question has been printed in full.
    #[serde(default)]
    pub rate: bool,
    /// Whether the instruction on looking back at answers has been
    /// printed in full.
    #[serde(default)]
    pub look: bool,
    /// The rounds that were asked for a rating and closed with none since
    /// the question was last printed in full. At `TOLD_AGAIN` of them it
    /// is printed in full again.
    #[serde(default)]
    pub unrated: u64,
}

impl Heard {
    /// Whether nothing of it is set.
    pub fn is_nothing(&self) -> bool {
        *self == Heard::default()
    }
}

/// One scalar argument of an action, as the harness gave it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionArg {
    /// The argument's name.
    pub name: String,
    /// Its value as text.
    pub value: String,
}

/// One action of a turn: a tool call that is not a memory command
/// (sections 4 and 5.8).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionRecord {
    /// The turn it belongs to.
    pub turn: TurnNo,
    /// Its place in the turn, from 1.
    pub index: u32,
    /// The tool's name.
    pub name: String,
    /// Its scalar argument values, in the order the harness gave them.
    pub args: Vec<ActionArg>,
    /// The number of the reply that made the call.
    pub reply: Option<u64>,
    /// The harness's call id, where it has one.
    pub call_id: Option<String>,
    /// The action point computed before it.
    pub point: Option<PointId>,
    /// Set when the harness reported that the action happened (`acted`).
    pub acted: bool,
    /// Whether the harness reported the action as failed (section 32.1).
    #[serde(default, skip_serializing_if = "is_false")]
    pub failed: bool,
}

/// The three points of a turn (section 4).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum PointKind {
    /// The turn opens.
    #[default]
    Prompt,
    /// Before an action.
    Action,
    /// The reply to a response.
    Response,
}

/// One line of the pending list (section 9.5): an element that could be
/// offered at the latest point and was not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingEntry {
    /// The element.
    pub node: NodeId,
    /// Its ring: 0, 1 or 2.
    pub ring: u8,
    /// Whether it is there by recency alone.
    pub recent: bool,
}

/// One point of a turn (sections 5.8 and 9.4).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PointRecord {
    /// The point id the reply carries.
    pub id: PointId,
    /// The turn it belongs to.
    pub turn: TurnNo,
    /// Its place among the turn's points, from 1.
    pub index: u32,
    /// Which of the three points it is.
    pub kind: PointKind,
    /// For an action point, the index of the action in the turn.
    pub action: Option<u32>,
    /// For a response point, the element responded to.
    pub responded: Option<NodeId>,
    /// The number of the reply that made the call that led to the point.
    pub reply: Option<u64>,
    /// The context at the point: each node present and its presence.
    pub context: Vec<ContextEntry>,
    /// The elements offered at the point, in the order offered.
    pub offered: Vec<NodeId>,
    /// The pending list as rebuilt at the point.
    pub pending: Vec<PendingEntry>,
    /// Whether the client confirmed that it printed the point's lines
    /// (`shown <point id>`). Until then its occasions are provisional.
    pub shown: bool,
    /// Whether the point's frame carried the instruction on how to answer
    /// in full (section 9.3). When the point is confirmed shown, its
    /// session has been told.
    #[serde(default, skip_serializing_if = "is_false")]
    pub told: bool,
    /// Whether the rating question was printed with it in full (section
    /// 14). When the point is confirmed shown, its session has read it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rate_full: bool,
    /// The same for the instruction on looking back (section 14.1).
    #[serde(default, skip_serializing_if = "is_false")]
    pub look_full: bool,
}

/// A turn record (section 5.8). Its actions, its points and its attention
/// report are rows of their own, keyed by the turn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnRow {
    /// The turn's number.
    pub number: TurnNo,
    /// The session it belongs to.
    pub session: SessionId,
    /// The round it belongs to.
    pub round: RoundId,
    /// The harness's id of the input that opened it.
    pub input_id: Option<String>,
    /// Which segment of that input it is: 1, and one more after each
    /// `T_CALLS` cut.
    pub segment: u32,
    /// The text the turn was opened with.
    pub input_text: String,
    /// Whether the turn is open.
    pub open: bool,
    /// Whether it was closed as abandoned (section 22.1, rule 9).
    pub abandoned: bool,
    /// The number of the first reply of the turn, as counted in the
    /// transcript; steps are numbered from 1 from there.
    pub first_reply: Option<u64>,
    /// How many actions the turn has.
    pub action_count: u32,
    /// The context as it stands; at the close, the final context
    /// (section 13, step 4).
    pub context: Vec<ContextEntry>,
    /// The elements called while at rest (section 20.1, step 2.3).
    pub called_at_rest: Vec<NodeId>,
    /// The situation created at the close of this turn, if one was
    /// (section 7.4).
    pub created_situation: Option<NodeId>,
    /// All thinking of the turn, in the unit of the method.
    pub total_thinking: u64,
    /// Whether the turn was measured (section 11, "Unmeasured").
    pub measured: bool,
    /// The attention method.
    pub method: Option<String>,
    /// The unit of the method.
    pub unit: Option<String>,
    /// The idle pass this turn is set aside for, while it is (section 17).
    pub set_aside: Option<PassId>,
    /// The seat the turn was opened in (section 31.2). The stack is read at
    /// the prompt point and holds for the turn.
    #[serde(default, skip_serializing_if = "ScopeId::is_root")]
    pub seat: ScopeId,
    /// The mark `effort` (section 32.1): the ratio of the turn's total
    /// thinking to the mean of its seat, where it was above that mean.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<f64>,
    /// The mark `cut_in`: the turn was closed by the opening of the next
    /// turn on a new input.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cut_in: bool,
    /// The mark `failed_then_done`: an action failed and a later action of
    /// the same tool in the same round did not.
    #[serde(default, skip_serializing_if = "is_false")]
    pub failed_then_done: bool,
    /// The mark `faded`: a fade call was made in the turn.
    #[serde(default, skip_serializing_if = "is_false")]
    pub faded: bool,
    /// Whether the turn carries no words of the user's own (section 11,
    /// "Share"): it was opened by a notice of the harness or a message of
    /// another agent, on the input the session already had, by a cut, or
    /// by a command.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unspoken: bool,
    /// For an unspoken turn that was measured: the mean thinking of the
    /// measured turns of its seat as it stood when this turn closed. Its
    /// shares are taken of that where the turn thought less.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usual_thinking: Option<f64>,
    /// The mark `rated`: the rating of the turn's round, where that was
    /// better or worse, with its `e`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rated: Option<(Rating, f64)>,
    /// The idle pass that showed the turn as an episode (section 32.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed: Option<PassId>,
    /// Whether the turn's free thinking has been given to a lesson
    /// (section 32.3). It is given once.
    #[serde(default, skip_serializing_if = "is_false")]
    pub spent: bool,
    /// Whether the turn counts toward its round (section 14): the user
    /// opened it with words of their own, or it has made an action.
    #[serde(default, skip_serializing_if = "is_false")]
    pub worked: bool,
    /// Whether the turn was opened on the input the session already had
    /// (section 12): every rest was put forward by one at its opening.
    #[serde(default, skip_serializing_if = "is_false")]
    pub went_on: bool,
    /// How many showings of the turn were dropped because no client
    /// confirmed them shown (section 9.4), for `mem stats`.
    #[serde(default, skip_serializing_if = "is_none_listed")]
    pub dropped: u32,
}

/// A round record (section 5.8).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RoundRow {
    /// The identity of the record.
    pub id: RoundId,
    /// The round's number, given at its close.
    pub number: Option<RoundNo>,
    /// The session it belongs to.
    pub session: SessionId,
    /// Its turns, in the order they opened.
    pub turns: Vec<TurnNo>,
    /// A rating held until its last turn closes (section 14).
    pub held_rating: Option<Rating>,
    /// The rating it closed with; empty when none was given.
    pub rating: Option<Rating>,
    /// The surprise `e` (section 14, step 2).
    pub e: Option<f64>,
    /// All thinking of its turns.
    pub total_thinking: u64,
    /// The one attention method of the round.
    pub method: Option<String>,
    /// The unit of that method.
    pub unit: Option<String>,
    /// Whether the round has closed.
    pub closed: bool,
    /// How many answers the model was asked to look back at (section
    /// 14.1): the most elements listed at one time.
    #[serde(default, skip_serializing_if = "is_none_listed")]
    pub answers_listed: u32,
    /// How many of them it left standing, with a word on why.
    #[serde(default, skip_serializing_if = "is_none_listed")]
    pub answers_upheld: u32,
    /// How many it gave another answer to.
    #[serde(default, skip_serializing_if = "is_none_listed")]
    pub answers_amended: u32,
    /// How many of its judgments took no measured thought.
    #[serde(default, skip_serializing_if = "is_none_listed")]
    pub answers_unthought: u32,
    /// How many elements a warning of a pattern named (section 14.1): the
    /// most at one time.
    #[serde(default, skip_serializing_if = "is_none_listed")]
    pub pattern_named: u32,
    /// How many answers gave no rest, being given together again after
    /// such a warning (section 12).
    #[serde(default, skip_serializing_if = "is_none_listed")]
    pub answers_unrested: u32,
    /// How many judgments carried a note that another judgment of the
    /// same call carried word for word.
    #[serde(default, skip_serializing_if = "is_none_listed")]
    pub notes_same: u32,
    /// Whether the rating question has been printed for the round in full
    /// (section 14): after that it is printed in its short form.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rate_asked: bool,
    /// Whether the answers to look back at have been printed for the round
    /// with their instruction in full (section 14.1).
    #[serde(default, skip_serializing_if = "is_false")]
    pub answers_asked: bool,
    /// The commands of the model that were refused in the round, counted
    /// by the code of the refusal (section 33.2).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub refusals: BTreeMap<String, u32>,
    /// How many of its turns count toward `N_ROUND` (section 14): those
    /// the user opened and those that made an action. Empty in a round
    /// opened before turns were counted so: every turn of it counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worked: Option<u32>,
}

impl RoundRow {
    /// How many of the round's turns count toward `N_ROUND` (section 14).
    pub fn counted(&self) -> u64 {
        match self.worked {
            Some(worked) => u64::from(worked),
            None => u64::try_from(self.turns.len()).unwrap_or(u64::MAX),
        }
    }
}

fn is_none_listed(count: &u32) -> bool {
    *count == 0
}

/// A rest (section 5.8): one per element and session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestRow {
    /// The element at rest.
    pub node: NodeId,
    /// The session that gave the rest.
    pub session: SessionId,
    /// That session's turn count at which the rest ends.
    pub rest_until: u64,
}

/// The stages of an idle pass that take places of the budget (section 17).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum IdleStage {
    /// Flagged elements, then live commitments whose time has come.
    #[default]
    A,
    /// Marked elements not taken in A.
    B,
    /// A pair that means alike and was never attended together.
    Pair,
    /// Every other live element.
    C,
    /// An episode: a closed turn that carries a mark (section 32.2).
    E,
}

/// One place of an idle pass's stored selection: one element, or the two of
/// a pair (section 17).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassPlace {
    /// The stage that selected it.
    pub stage: IdleStage,
    /// The element, or the two elements of a pair.
    pub nodes: Vec<NodeId>,
    /// In stage E, the turn that is the episode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnNo>,
    /// In a pair of two scopes (section 32.5), the element the pass's view
    /// does not see. It is printed and gets no occasion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unseen: Option<NodeId>,
}

/// An element written from an episode in a review of it (section 32.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lesson {
    /// The turn that is the episode.
    pub turn: TurnNo,
    /// The element written from it.
    pub node: NodeId,
}

/// One review done in an idle pass (section 17).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRecord {
    /// The review's number in the pass, from 1.
    pub number: u32,
    /// Which place of the selection it reviewed, from 0.
    pub place: u32,
    /// The elements this review kept as standing concerns.
    pub kept: Vec<NodeId>,
}

/// An idle pass record (section 5.8).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassRow {
    /// The pass id.
    pub id: PassId,
    /// The session that began it, if one did.
    pub session: Option<SessionId>,
    /// `now` when it began.
    pub begun: RoundNo,
    /// The stored selection, in order.
    pub selection: Vec<PassPlace>,
    /// The reviews done so far.
    pub reviews: Vec<ReviewRecord>,
    /// Whether the pass is open.
    pub open: bool,
    /// The turn set aside for it, if any.
    pub set_aside_turn: Option<TurnNo>,
    /// The seat it was made in (section 31.10).
    #[serde(default, skip_serializing_if = "ScopeId::is_root")]
    pub seat: ScopeId,
    /// The elements written from the episodes reviewed in it (section
    /// 32.3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lessons: Vec<Lesson>,
}

/// A pair of elements that mean alike (section 5.9). `a` is the lower node
/// id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PairRow {
    /// The lower of the two nodes.
    pub a: NodeId,
    /// The higher of the two nodes.
    pub b: NodeId,
    /// Their nearness when the pair was recorded or recomputed.
    pub nearness: f64,
    /// The round of the pass that last drew the pair.
    pub last_drawn: Option<RoundNo>,
}

/// A response: an action the model takes on an element (section 12). It
/// carries no weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    /// Fact, caution: released, with a rest.
    Note,
    /// Fact, caution: released, with a rest.
    Used,
    /// All kinds: leased.
    Later,
    /// Commitment: resolved.
    Resolve,
    /// Procedure, caution: released for this turn.
    Followed,
    /// Procedure, caution: released for this turn.
    Adapted,
    /// Procedure, caution: released for this turn.
    Declined,
    /// Procedure, caution: released for this turn.
    NotApplicable,
    /// All kinds: a new version (section 19).
    Revise,
}

impl Response {
    /// Every response, in the order of the table of section 12.
    pub const ALL: [Response; 9] = [
        Response::Note,
        Response::Used,
        Response::Later,
        Response::Resolve,
        Response::Followed,
        Response::Adapted,
        Response::Declined,
        Response::NotApplicable,
        Response::Revise,
    ];

    /// The word of the response in a command.
    pub fn as_str(self) -> &'static str {
        match self {
            Response::Note => "note",
            Response::Used => "used",
            Response::Later => "later",
            Response::Resolve => "resolve",
            Response::Followed => "followed",
            Response::Adapted => "adapted",
            Response::Declined => "declined",
            Response::NotApplicable => "not_applicable",
            Response::Revise => "revise",
        }
    }

    /// The response with this word, if section 12 knows it.
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == word)
    }
}

/// Whether an occasion belongs to work or to an idle review (section 21).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum OccasionSource {
    /// A turn of a session.
    #[default]
    Work,
    /// A review of an idle pass.
    Idle,
}

/// How an element came to be shown (section 4, "Showing kind").
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ShowingKind {
    /// The offered list brought it.
    #[default]
    Called,
    /// The model reached it itself.
    Fetched,
    /// Offered through recency.
    Recent,
}

/// The ways a showing was called (section 8). More than one can hold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CallWays {
    /// One of the element's own triggers fired (`own_i`).
    pub own_trigger: bool,
    /// A trigger fired to which its row has a weight above 0 (`trig_i > 0`).
    pub trigger: bool,
    /// Its row has a weight above 0 to an element in hand (`hand_i > 0`).
    pub in_hand: bool,
    /// Its row has a weight above 0 to a situation present (`sit_i > 0`).
    pub situation: bool,
    /// Its nearness is at least `NEAR_CALL`.
    pub meaning: bool,
    /// Exact words call it (section 6.4, "Unasked").
    pub exact_words: bool,
    /// It was called through an element of ring 1 (ring 2).
    pub through_ring1: bool,
    /// It is recent (not a call).
    pub recent: bool,
}

/// The showing of an occasion (section 21, `showing`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Showing {
    /// `called`, `fetched` or `recent`.
    pub kind: ShowingKind,
    /// The ring of the call, for a `called` or `recent` showing.
    pub ring: Option<u8>,
    /// The ways it was called.
    pub ways: CallWays,
    /// Whether it was offered as a slow return (section 9.1).
    pub slow_return: bool,
    /// The call strength `c` (section 8).
    pub c: f64,
    /// `rel` at the point of the showing.
    pub rel: f64,
    /// `near` at the point of the showing.
    pub near: f64,
    /// The context at the point of the showing.
    pub context: Vec<ContextEntry>,
}

/// Where the model's input stood when an element was shown (section 21,
/// `input_ref`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRef {
    /// The transcript.
    pub transcript: String,
    /// The position in it.
    pub position: u64,
}

/// The thinking of one step that belongs to an element (section 21,
/// `attention`). A step's thinking is split equally among the elements it
/// operates on, so a part need not be whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AttentionPart {
    /// The step, numbered within the turn or the pass.
    pub step: u64,
    /// The thinking of that step that belongs to the element.
    pub amount: f64,
    /// How much of it a fade call cancelled.
    pub cancelled: f64,
}

/// The attention of an occasion (section 21, `attention`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OccasionAttention {
    /// Thinking that belongs to the element in the turn: the sum of the
    /// parts.
    pub amount: f64,
    /// How much of it a fade call cancelled.
    pub cancelled: f64,
    /// The step each part came from.
    pub parts: Vec<AttentionPart>,
    /// Elapsed time, kept apart and never folded into attention.
    pub elapsed_ms: Option<u64>,
    /// The number of memory commands on the element, kept apart likewise.
    pub commands: u64,
}

/// Whether `do` was seen to be carried out (section 12). No rule reads it.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Complied {
    /// The observation agrees with `expect`.
    Yes,
    /// The observation disagrees with `expect`.
    No,
    /// No check, `adapted`, or the evaluation could not be made.
    #[default]
    Unknown,
}

/// How far `complied` can be relied on (section 21).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    /// `complied` is `yes` or `no`.
    High,
    /// Otherwise, and for facts and commitments.
    #[default]
    Low,
}

/// What a showing changed on the element before its point was confirmed
/// shown, kept so that it can be put back (section 9.4, "Shown or not";
/// section 23, rule 20: a point not confirmed shown leaves every element as
/// if the point had not been computed).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ShownUndo {
    /// `last_shown` before the showing.
    pub last_shown: Option<TurnNo>,
    /// `last_slow` before the showing.
    pub last_slow: Option<RoundNo>,
    /// `time_fired` before the showing.
    pub time_fired: Option<RoundNo>,
    /// The state before the showing, where offering ended a lease or a
    /// `standing` state (section 9.1).
    pub state: crate::element::ElementState,
    /// `lease_until` before the showing.
    pub lease_until: Option<RoundNo>,
    /// `lease_trigger` before the showing.
    pub lease_trigger: Option<NodeId>,
    /// `lease_c` before the showing.
    pub lease_c: Option<f64>,
}

/// The occasion record (section 21). One is written per occasion.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OccasionRecord {
    /// The occasion id.
    pub id: OccasionId,
    /// The version shown.
    pub element: ElementId,
    /// The element across versions. Every per-turn condition is keyed by
    /// this.
    pub node: NodeId,
    /// The session; empty for a review of a pass no session began.
    pub session: Option<SessionId>,
    /// `work` or `idle`.
    pub source: OccasionSource,
    /// The turn, for a work occasion.
    pub turn: Option<TurnNo>,
    /// The round record, for a work occasion.
    pub round: Option<RoundId>,
    /// The round's number, filled when the round closes.
    pub round_no: Option<RoundNo>,
    /// The pass, for an idle occasion.
    pub pass: Option<PassId>,
    /// The review number in the pass, for an idle occasion.
    pub review: Option<u32>,
    /// The point that offered it; empty for a `fetched` occasion.
    pub point: Option<PointId>,
    /// The step at which it was opened, where a command opened it.
    pub opened_step: Option<u64>,
    /// The showing.
    pub showing: Showing,
    /// Transcript and position of the model's input when it was shown.
    pub input_ref: Option<InputRef>,
    /// The response; it may be empty.
    pub response: Option<Response>,
    /// The note given with the response.
    pub note: Option<String>,
    /// Whether the occasion is released: the element is not presented again
    /// in this turn.
    pub released: bool,
    /// How many times the element has been presented in the turn, the first
    /// showing included (section 9.6).
    pub presentations: u32,
    /// The attention measured on it.
    pub attention: OccasionAttention,
    /// Attention that counts divided by the turn's total; filled at the turn
    /// close.
    pub share: Option<f64>,
    /// The governed action, by its index in the turn (section 12).
    pub action_ref: Option<u32>,
    /// Kept for a later export; no rule reads it.
    pub complied: Complied,
    /// `high` when `complied` is `yes` or `no`; `low` otherwise.
    pub confidence: Confidence,
    /// The round's rating, filled at the round close; it may be missing.
    pub rating: Option<Rating>,
    /// The attention method.
    pub method: Option<String>,
    /// The model's identifier and version.
    pub model: Option<String>,
    /// The meaning component in use.
    pub meaning_by: Option<ComponentId>,
    /// Set while the occasion's point is not confirmed shown: what to put
    /// back if it never is.
    pub provisional: Option<ShownUndo>,
    /// Whether the occasion is closed (the end of its turn or pass).
    pub closed: bool,
    /// The seat it was made in (section 31.10).
    #[serde(default, skip_serializing_if = "ScopeId::is_root")]
    pub seat: ScopeId,
    /// The answer as first given, where the model gave another on looking
    /// back (section 14.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amended_from: Option<Response>,
    /// Whether the model has judged this answer on looking back.
    #[serde(default, skip_serializing_if = "is_false")]
    pub judged: bool,
    /// How many elements the response that answered it answered.
    #[serde(default, skip_serializing_if = "is_none_listed")]
    pub answered_with: u32,
    /// For an occasion opened by such a judgment: the turn of the answer
    /// judged. What its attention adds to other entries is divided among
    /// the context of that turn, not of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_of: Option<TurnNo>,
    /// The command that answered it: answers with one command here were
    /// given by one response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<CommandId>,
    /// Whether the answer gave no rest (section 12, "After a warning").
    #[serde(default, skip_serializing_if = "is_false")]
    pub unrested: bool,
    /// Whether the answer given does not fit the element's kind (section
    /// 12): it is recorded as given and taken as seen, not used.
    #[serde(default, skip_serializing_if = "is_false")]
    pub misfit: bool,
    /// On an answer judged `not_applicable`: the example the model gave of
    /// work the element would bear on (section 14.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// The situation that example stands for, where one was found or
    /// made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toward: Option<NodeId>,
    /// Where the judgment that stands was given: the turn that was open
    /// and the step that made it. The thought of that step is what the
    /// judgment teaches by (section 14.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judged_at: Option<JudgedAt>,
}

/// Where a judgment of an answer was given (section 14.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JudgedAt {
    /// The turn that was open.
    pub turn: TurnNo,
    /// The step that made the judgment, numbered within that turn.
    pub step: u64,
}

/// The modes of a query (section 10).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    /// `mem search "<words>"`.
    #[default]
    Plain,
    /// `mem search --cover "<words>"`.
    Cover,
    /// `mem search --exact "<words>"`.
    Exact,
}

/// One amount a fade call took from an entry to a node of `F`
/// (section 15, step 6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FadeTaken {
    /// The node the entry points at.
    pub target: NodeId,
    /// The amount taken from the weight.
    pub amount: f64,
}

/// What a fade call's exposure record keeps: `F`, step `k` and every amount
/// taken (sections 15, 20.2 and 21).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FadeRecord {
    /// The element the call names.
    pub node: NodeId,
    /// `k`: the step of the call, within the turn or the pass.
    pub k: u64,
    /// `F`: the context as it stood, the element itself left out.
    pub context: Vec<ContextEntry>,
    /// The pass and review, for a call made in an idle review.
    pub pass: Option<PassId>,
    /// What step 4 added to `prune_weight`.
    pub prune_added: f64,
    /// What step 5 took from strength.
    pub strength_taken: f64,
    /// What step 6 took from each entry to a node of `F`.
    pub entries_taken: Vec<FadeTaken>,
    /// Set with `reports: at_close` until the turn close has completed the
    /// call.
    pub to_complete_at_close: bool,
    /// The rules the call was made under, for `mem stats` (section 33.2):
    /// 0 as first built; 1 where it also took back from the entries
    /// toward the work the element was set aside in, gave a rest and kept
    /// the run of such answers.
    #[serde(default, skip_serializing_if = "is_no_rule")]
    pub rule: u8,
    /// What the call took from each entry toward a node of the work the
    /// element was set aside in, outside `F` (section 15, step 6).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aside_taken: Vec<FadeTaken>,
}

fn is_no_rule(rule: &u8) -> bool {
    *rule == 0
}

/// What an exposure record is about (section 21).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExposureDetail {
    /// A fade call.
    Fade(FadeRecord),
    /// A read of the pending list, with the elements it listed.
    Pending {
        /// The elements listed, in order.
        listed: Vec<NodeId>,
    },
    /// A query, with its words and the ids returned.
    Search {
        /// The words of the query.
        words: String,
        /// The mode.
        mode: SearchMode,
        /// The page asked for.
        page: u64,
        /// The ids returned, in order.
        returned: Vec<IdRef>,
    },
    /// A read of the flat view.
    List {
        /// The page asked for.
        page: u64,
        /// The ids listed.
        returned: Vec<IdRef>,
    },
    /// A look.
    Look {
        /// What was looked at.
        target: IdRef,
    },
    /// A command that carries no session: recorded, and opens no occasion
    /// (section 30.2).
    NoSession {
        /// The operation.
        op: String,
    },
}

impl Default for ExposureDetail {
    fn default() -> Self {
        ExposureDetail::Pending { listed: Vec::new() }
    }
}

/// An exposure record (section 21). None of them changes a field of an
/// occasion record.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExposureRecord {
    /// The record's id.
    pub id: ExposureId,
    /// The session, if the command carried one.
    pub session: Option<SessionId>,
    /// The turn it was made in, if any.
    pub turn: Option<TurnNo>,
    /// The step that made it, numbered within the turn or the pass.
    pub step: Option<u64>,
    /// `now` when it was made.
    pub round_no: RoundNo,
    /// What it is about.
    pub detail: ExposureDetail,
    /// The seat it was made in (section 31.10).
    #[serde(default, skip_serializing_if = "ScopeId::is_root")]
    pub seat: ScopeId,
}

/// One entry of the command log (section 21): every request, with what is
/// needed to join it to a step of an attention report (section 11).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRecord {
    /// The entry's id. Entries are in the order the requests were applied.
    pub id: CommandId,
    /// The client's request id.
    pub request: RequestId,
    /// The session, if the request carried one.
    pub session: Option<SessionId>,
    /// The turn the request fell in, if any.
    pub turn: Option<TurnNo>,
    /// The idle pass the request fell in, if any.
    pub pass: Option<PassId>,
    /// The number of the reply that made the call.
    pub reply: Option<u64>,
    /// The harness's call id, where there is one.
    pub call_id: Option<String>,
    /// The operation (section 30.3).
    pub op: String,
    /// Whether the request reported an action of the model rather than a
    /// memory command.
    pub action: bool,
    /// The elements the command names: what the step that made it operates
    /// on (section 11, way 1).
    pub names: Vec<NodeId>,
    /// The elements the command ended without naming them: one merged
    /// away, which was live until this step (sections 11 and 32.4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended: Vec<NodeId>,
    /// The `seq` the request read (section 22.1, rule 7).
    pub seq_read: u64,
    /// The seat it was made in (section 31.10).
    #[serde(default, skip_serializing_if = "ScopeId::is_root")]
    pub seat: ScopeId,
}

/// A committed request and its reply, so that a repeated request is answered
/// from the record (section 22.1, rule 4).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestRecord {
    /// The client's request id.
    pub id: RequestId,
    /// The reply as it was sent: one line of JSON (section 30.1).
    pub reply: String,
}

/// What a stored attention report belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportOwner {
    /// A turn.
    Turn(TurnNo),
    /// An idle pass.
    Pass(PassId),
}

impl Default for ReportOwner {
    fn default() -> Self {
        ReportOwner::Turn(TurnNo(0))
    }
}

/// The latest attention report taken in for a turn or a pass, with its steps
/// as the store placed them (section 11).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportRow {
    /// The turn or pass the report was placed in.
    pub owner: ReportOwner,
    /// The report.
    pub report: AttentionReport,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ChunkId;

    #[test]
    fn r5_7_a_new_store_wide_row_starts_as_the_table_says() {
        let row = StoreWide::starting(1.0, Some(ComponentId::from("table")));
        assert_eq!(row.h, 1.0);
        assert_eq!((row.s_mean, row.s_count), (0.0, 0));
        assert_eq!((row.rounds_closed, row.seq, row.last_idle), (0, 0, 0));
        assert_eq!((row.rated_better, row.rated_worse), (0, 0));
        assert!(row.rating_window.is_empty());
        assert_eq!(row.meaning_by, Some(ComponentId::from("table")));
        assert_eq!(StoreWide::default().h, 1.0);
    }

    #[test]
    fn r4_7_now_is_rounds_closed_plus_1() {
        let mut row = StoreWide::default();
        assert_eq!(row.now(), RoundNo(1));
        row.rounds_closed = 20;
        assert_eq!(row.now(), RoundNo(21));
    }

    #[test]
    fn r14_1_a_rating_is_minus_1_0_or_plus_1() {
        assert_eq!(Rating::Worse.value(), -1);
        assert_eq!(Rating::Usual.value(), 0);
        assert_eq!(Rating::Better.value(), 1);
        for (rating, word) in [
            (Rating::Worse, "worse"),
            (Rating::Usual, "usual"),
            (Rating::Better, "better"),
        ] {
            assert_eq!(rating.as_str(), word);
            assert_eq!(
                serde_json::to_string(&rating).unwrap(),
                format!("\"{word}\"")
            );
        }
    }

    #[test]
    fn r12_the_responses_are_those_of_the_table_and_no_other() {
        let words: Vec<_> = Response::ALL.iter().map(|r| r.as_str()).collect();
        assert_eq!(
            words,
            [
                "note",
                "used",
                "later",
                "resolve",
                "followed",
                "adapted",
                "declined",
                "not_applicable",
                "revise"
            ]
        );
        for r in Response::ALL {
            assert_eq!(Response::from_word(r.as_str()), Some(r));
            assert_eq!(
                serde_json::to_string(&r).unwrap(),
                format!("\"{}\"", r.as_str())
            );
        }
        assert_eq!(Response::from_word("approve"), None);
        assert_eq!(
            Response::from_word("keep"),
            None,
            "keeping is not a response"
        );
    }

    #[test]
    fn r21_a_new_occasion_record_has_no_response_and_unknown_complied() {
        let o = OccasionRecord::default();
        assert_eq!(o.response, None);
        assert_eq!(o.complied, Complied::Unknown);
        assert_eq!(o.confidence, Confidence::Low);
        assert_eq!(o.attention.amount, 0.0);
        assert_eq!(o.share, None);
        assert!(!o.released && !o.closed);
    }

    #[test]
    fn r21_an_exposure_record_keeps_a_query_s_words_and_the_ids_returned() {
        let record = ExposureRecord {
            id: ExposureId(4),
            detail: ExposureDetail::Search {
                words: "rejected manifest checksum".into(),
                mode: SearchMode::Plain,
                page: 1,
                returned: vec![IdRef::Element(ElementId(3)), IdRef::Chunk(ChunkId(9))],
            },
            ..ExposureRecord::default()
        };
        let json = serde_json::to_string(&record).unwrap();
        assert!(json.contains(r#""returned":["e3","c9"]"#), "{json}");
        assert!(json.contains("rejected manifest checksum"));
        assert_eq!(
            serde_json::from_str::<ExposureRecord>(&json).unwrap(),
            record
        );
    }

    #[test]
    fn r21_a_fade_record_keeps_f_step_k_and_every_amount_taken() {
        let fade = FadeRecord {
            node: NodeId(5),
            k: 5,
            context: vec![ContextEntry {
                node: NodeId(2),
                kind: crate::node::NodeKind::Trigger,
                presence: 1.0,
            }],
            prune_added: 0.30,
            strength_taken: 0.30,
            entries_taken: vec![FadeTaken {
                target: NodeId(2),
                amount: 0.15,
            }],
            ..FadeRecord::default()
        };
        let record = ExposureRecord {
            detail: ExposureDetail::Fade(fade.clone()),
            ..ExposureRecord::default()
        };
        let json = serde_json::to_string(&record).unwrap();
        let back: ExposureRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(back.detail, ExposureDetail::Fade(fade));
    }
}
