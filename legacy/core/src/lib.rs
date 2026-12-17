// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The rules engine of the attention-drain memory system, with weights taken
//! from measured attention.
//!
//! Sources, in order of precedence: `live-test.md` section 9; `rules.md`
//! (v4), which folds that section in together with the fixes R1 to R25; the
//! engine findings C6, C8 and C9 of the last review. "Section N" in a
//! comment is a section of `rules.md`; "live 9" is `live-test.md` section 9;
//! "R12", "C6" and the like are review findings.
//!
//! This crate holds only the arithmetic: no model calls, no cue matching, no
//! text of elements. The only I/O is the plain-text save and load of the
//! whole store (`Engine::save`, `Engine::load`).
//!
//! Attention is an input. The harness measures, for each round, the share
//! `s` (0 to 1) of the round's thinking that the model spent on each element
//! and hands it over when the round is closed. The engine derives no weight
//! from labels or wording. A response (`Response`) is an action: it
//! releases, rests, leases or resolves, and carries no weight.
//!
//! "Fade" names only the tool (`Engine::mem_fade`). The number on each
//! element is `prune_weight`: its weight toward the pruning node.
//!
//! One round, as the harness drives it (a round is one turn; with
//! `n_period = 1` it is also one period):
//!
//! 1. `begin_turn(cues)` returns the elements shown.
//! 2. During the round, as the model acts: `add_context`, `mem_fade`,
//!    `add_item`, `revise`. Nothing else changes the store.
//! 3. `close_round(occasions, rating)`, or `end_turn(occasions)` followed by
//!    `close_period(rating)` when the period is due.
//! 4. Optionally `idle_pass`.
//!
//! Where the specifications did not say enough to code, the choice made is
//! marked `ASSUMED` in a comment.

use std::collections::VecDeque;

mod store;

/// Differences of floating-point values at or below this size are read as 0.
/// ASSUMED: "a value enters only if it is greater than 0" (section 8) means
/// greater than rounding noise, so a quantity that did not move cannot push a
/// real value out of its average.
pub const EPS: f64 = 1e-12;

/// The chosen values that remain (live 9, last paragraph, and section 14).
/// None of them is a gain: they decide when and how many, not how much.
/// `T_CALLS` and `K_TOOL` belong to the harness and are not here.
///
/// Removed with the depth labels and fixed gains: `N_WARM`, `S_MAX`,
/// `T_MAX`, `G`, `K_RATE`, `K_LEN`, `LEN_CAP`, `C_RATE`, `A_WORK`, `B_CONS`,
/// `B_PROD`. Four amounts in the unit of attention remain with no measured
/// source yet (section 14): `S0`, `T0`, `E_PULSE` and `A_IDLE`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// Turns (rounds) in a period. The live test uses 1: see
    /// `Params::per_round`.
    pub n_period: u32,
    /// Section 7: the surprise of a rating is read against the previous
    /// `RATE_WIN` rated periods.
    pub rate_win: usize,
    /// Starting strength of a new element.
    pub s0: f64,
    /// Starting tie to an own cue, and the least tie at which an element is
    /// a candidate on a cue.
    /// Ties are running totals of attention in rounds' worth of thought, so
    /// a fetched element becomes a candidate on a context cue only after
    /// `T0` rounds' worth of thought there (section 4).
    pub t0: f64,
    /// Length of the fade window: the most values a moving average counts.
    pub x: u32,
    pub rescue_quiet: u32,
    /// The rescue pull of section 6.
    pub e_pulse: f64,
    /// The idle nudge of section 11: `A_IDLE / (1 + strength)`.
    pub a_idle: f64,
    pub r_max: u32,
    pub lease: u32,
    pub rest: u32,
    pub near: u32,
    pub gamma: f64,
    pub f_work: f64,
    pub f_gist: f64,
    pub f_stub: f64,
    pub h_start: f64,
    pub h_min: f64,
    pub h_max: f64,
    pub h_up: f64,
    pub h_down: f64,
    pub trace_life: u32,
    pub k_prompt: usize,
    pub idle_b: usize,
    pub idle_every: u32,
    pub v_min: u32,
    pub v_margin: f64,
    pub v_z: f64,
    pub sal_win: usize,
    pub sal_min: usize,
    pub sal_up: f64,
    pub sal_down: f64,
}

impl Default for Params {
    /// The values of section 14.
    fn default() -> Self {
        Params {
            n_period: 10,
            rate_win: 50,
            s0: 1.0,
            t0: 1.0,
            x: 5,
            rescue_quiet: 10,
            e_pulse: 0.25,
            a_idle: 0.20,
            r_max: 3,
            lease: 5,
            rest: 5,
            near: 3,
            gamma: 1.0,
            f_work: 0.25,
            f_gist: 0.50,
            f_stub: 0.75,
            h_start: 1.0,
            h_min: 0.5,
            h_max: 3.0,
            h_up: 0.1,
            h_down: 0.01,
            trace_life: 500,
            k_prompt: 2,
            idle_b: 24,
            idle_every: 1,
            v_min: 8,
            v_margin: 0.20,
            v_z: 3.0,
            sal_win: 10,
            sal_min: 5,
            sal_up: 0.4,
            sal_down: 0.1,
        }
    }
}

impl Params {
    /// The values of section 14 with a period of one round, as the live test
    /// uses them. Rests are counted in turns and leases in periods, so with
    /// one round to a period both are counted in rounds.
    pub fn per_round() -> Self {
        Params { n_period: 1, ..Params::default() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Fact,
    Commitment,
    Procedure,
    Caution,
}

impl Kind {
    /// Every rule that names procedures applies to cautions too.
    pub fn procedural(self) -> bool {
        matches!(self, Kind::Procedure | Kind::Caution)
    }
}

/// Section 3. The first three are live.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Active,
    Leased,
    Standing,
    Resolved,
    Superseded,
    Pruned,
}

/// Section 10. Only ever moves toward `Stub`: lost detail does not come back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Form {
    Full,
    Gist,
    Stub,
}

/// Section 2: why an element was shown. A slow return (section 9, group 4)
/// is `Cued`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Showing {
    /// Shown on its own cue: a cue the element is tied to matched.
    Cued,
    /// Not shown: the model went and got it.
    Fetched,
    /// Shown only because it is recent.
    Recent,
}

/// Section 5 ("disposition" there, "response" in live 9): what the model
/// recorded that it did with an element. An action, never a weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    Note,
    Used,
    /// `periods` defaults to `LEASE`. `cue` is kept as `lease_cue`: the lease
    /// ends in the turn that cue enters the context.
    Later { periods: Option<u32>, cue: Option<u32> },
    Resolve,
    Followed,
    Adapted,
    Declined,
    NotApplicable,
    /// The new version itself is made by `Engine::revise`, at the moment of
    /// the command. As a recorded response it only releases.
    Revise,
}

impl Response {
    /// Section 5, the "applies to" column. A response that does not apply to
    /// the element's kind changes no state and gives no rest (R24).
    pub fn applies_to(self, kind: Kind) -> bool {
        match self {
            Response::Note | Response::Used => matches!(kind, Kind::Fact | Kind::Caution),
            Response::Resolve => kind == Kind::Commitment,
            Response::Followed | Response::Adapted | Response::Declined | Response::NotApplicable => kind.procedural(),
            Response::Later { .. } | Response::Revise => true,
        }
    }
}

/// Section 5: whether `do` was observed to be carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Complied {
    Yes,
    No,
    Unknown,
}

/// Section 5, the `complied` table, first row that applies.
/// `expect_seen` is `expect = seen`; `observed` is "the observation was made";
/// `governed` is "a governed action occurred". The window the observation is
/// read over (R4) is the harness's business.
pub fn judge_complied(
    has_check: bool,
    response: Option<Response>,
    expect_seen: bool,
    observed: bool,
    governed: bool,
) -> Complied {
    if !has_check || response == Some(Response::Adapted) {
        return Complied::Unknown;
    }
    match (expect_seen, observed, governed) {
        (true, true, _) | (false, false, true) => Complied::Yes,
        (false, true, _) | (true, false, true) => Complied::No,
        _ => Complied::Unknown,
    }
}

/// Section 5: notes are compared after trimming, lower-casing and collapsing
/// whitespace.
pub fn normalise_note(note: &str) -> String {
    note.split_whitespace().map(|w| w.to_lowercase()).collect::<Vec<_>>().join(" ")
}

/// Section 5, the standing-decline exception: a note that repeats
/// `last_note`. An empty note is no note.
pub fn note_repeats(last_note: Option<&str>, note: &str) -> bool {
    let n = normalise_note(note);
    !n.is_empty() && last_note.map_or(false, |l| normalise_note(l) == n)
}

/// Section 3: `last_note` is the last non-empty note. A response with no
/// note leaves it unchanged.
pub fn next_last_note(last_note: Option<String>, note: &str) -> Option<String> {
    if normalise_note(note).is_empty() {
        last_note
    } else {
        Some(note.to_string())
    }
}

/// One element shown at the prompt point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub id: usize,
    pub showing: Showing,
    /// The cue that brought the element up: of the matching cues, the one it
    /// is most strongly tied to (R19). `None` for a recent showing and for a
    /// commitment's time cue.
    pub cue: Option<u32>,
    /// The order group of section 9: 1 commitment, 2 procedure or caution,
    /// 3 fact, 4 slow return, 5 recent.
    pub group: u8,
}

/// What the harness hands over for one element at the end of a round: the
/// measured attention, how the element came up, and the response the model
/// recorded, if any. One per element per round; several for one element are
/// merged (see `Engine::end_turn`).
#[derive(Clone, Debug, PartialEq)]
pub struct Occasion {
    pub id: usize,
    pub showing: Showing,
    /// The cue (or cues) that brought the element up; for a fetched element
    /// the round's context. Each is strengthened by the attention (live 9).
    /// Ignored for a recent showing.
    pub cues: Vec<u32>,
    /// The share of the round's thinking spent on the element, 0 to 1. If
    /// the element was faded in this round, only the part spent in steps up
    /// to and including the step of the (last) `mem_fade` call on it.
    pub s_before: f64,
    /// The part of the share spent after that call. 0 for an element that
    /// was not faded in this round.
    pub s_after: f64,
    pub response: Option<Response>,
    /// `Unknown` unless the harness observed a `check`.
    pub complied: Complied,
    /// The miss exception "standing decline" needs this: the note given with
    /// the response repeats `last_note`.
    pub repeats_last_note: bool,
}

impl Occasion {
    fn new(id: usize, showing: Showing, cues: Vec<u32>, s: f64) -> Self {
        Occasion {
            id,
            showing,
            cues,
            s_before: s,
            s_after: 0.0,
            response: None,
            complied: Complied::Unknown,
            repeats_last_note: false,
        }
    }
    /// An occasion for an element the engine showed, slow returns included.
    pub fn of(shown: &Shown, s: f64) -> Self {
        Occasion::new(shown.id, shown.showing, shown.cue.into_iter().collect(), s)
    }
    /// Shown on its own cue.
    pub fn cued(id: usize, cue: u32, s: f64) -> Self {
        Occasion::new(id, Showing::Cued, vec![cue], s)
    }
    /// Fetched by the model, in a round with this context.
    pub fn fetched(id: usize, context: &[u32], s: f64) -> Self {
        Occasion::new(id, Showing::Fetched, context.to_vec(), s)
    }
    pub fn recent(id: usize, s: f64) -> Self {
        Occasion::new(id, Showing::Recent, Vec::new(), s)
    }
    /// Sets the whole share, none of it after a fade call.
    pub fn share(mut self, s: f64) -> Self {
        self.s_before = s;
        self.s_after = 0.0;
        self
    }
    /// For an element faded in this round: the share up to and including the
    /// step of the call, and the share after it.
    pub fn split(mut self, s_before: f64, s_after: f64) -> Self {
        self.s_before = s_before;
        self.s_after = s_after;
        self
    }
    pub fn respond(mut self, r: Response) -> Self {
        self.response = Some(r);
        self
    }
    pub fn complied(mut self, c: Complied) -> Self {
        self.complied = c;
        self
    }
    pub fn repeating(mut self, yes: bool) -> Self {
        self.repeats_last_note = yes;
        self
    }
}

/// Section 8: one moving average with its own count, at most `X`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Avg {
    pub avg: f64,
    pub n: u32,
}

impl Avg {
    /// What the fade tool takes back: `avg * n`. Never more than the sum of
    /// the values entered, less what drift removed.
    pub fn total(&self) -> f64 {
        self.avg * f64::from(self.n)
    }

    /// A value enters only if it is greater than 0.
    pub fn enter(&mut self, value: f64, x: u32) {
        if value <= EPS || !value.is_finite() {
            return;
        }
        let x = x.max(1);
        if self.n < x {
            self.avg = (self.avg * f64::from(self.n) + value) / f64::from(self.n + 1);
            self.n += 1;
        } else {
            self.avg += (value - self.avg) / f64::from(x);
        }
    }

    /// The drift rule: a rise of `t` lowers the average by `t / n`, not
    /// below 0.
    pub fn drift(&mut self, t: f64) {
        if self.n > 0 && t > EPS {
            self.avg = (self.avg - t / f64::from(self.n)).max(0.0);
        }
    }

    pub fn reset(&mut self) {
        *self = Avg::default();
    }
}

/// Sections 3 and 4: relational strength between an element and one cue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tie {
    pub cue: u32,
    /// A running total of attention, with no cap. An own cue starts at `T0`;
    /// a tie to any other cue starts at 0 when attention first adds to it
    /// (R19).
    pub weight: f64,
    /// One of the element's own cues, given when it was written. The fade
    /// tool takes such a tie no lower than `T0` (R18).
    pub own: bool,
    /// Recent gains in this tie (section 8).
    pub gain: Avg,
}

/// What cooling off did, if `unanswered` reached `R_MAX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cooling {
    #[default]
    None,
    /// Salience was raised instead of resting the element.
    Louder,
    /// Flagged and, if it was active, leased.
    Rested,
}

/// What the end of the round did with one occasion.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scored {
    /// The version the occasion went to: the newest version of the element
    /// named.
    pub id: usize,
    /// The share that counts toward the period close: the whole share, or
    /// only the part after a fade call in this round.
    pub counted: f64,
    /// `counted > 0`.
    pub attended: bool,
    /// What being passed over added to `prune_weight`.
    pub passed_over: f64,
    pub miss: bool,
    pub cooling: Cooling,
    /// The rescue on return fired for this occasion's topic.
    pub rescued: bool,
    /// Real attention to a trace shown as a slow return: the element was
    /// restored and the horizon moved out.
    pub regret: bool,
}

/// What `end_turn` returns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnReport {
    /// One entry per element that had an occasion in the round, elements
    /// shown by the engine and not mentioned by the harness included.
    pub scored: Vec<Scored>,
    /// Elements whose occasion changed nothing because they are not live
    /// (a trace shown and not attended included) or do not exist.
    pub unscored: Vec<usize>,
    /// That was the last turn of the period: `close_period` is due before
    /// the next turn.
    pub period_due: bool,
}

/// What attention added to one element at a period close.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moved {
    pub id: usize,
    /// Added to `strength`: `s * (1 + e)`.
    pub strength: f64,
    /// Taken from `prune_weight`: the same amount, less what the floor at 0
    /// cut off.
    pub fall: f64,
    /// Added to each tie.
    pub ties: Vec<(u32, f64)>,
}

/// What `close_period` returns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Closed {
    /// The period that was closed.
    pub period: u32,
    /// The share of earlier ratings that gave the same answer.
    pub q: f64,
    /// The surprise of the rating.
    pub e: f64,
    pub moved: Vec<Moved>,
}

/// Section 8: the amounts one `mem_fade` call moved. Stored with the log
/// entry by the harness.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FadeLog {
    /// False when the element was not live: nothing was done.
    pub applied: bool,
    /// Step 3: added to `prune_weight`.
    pub away: f64,
    /// Step 4: taken from `strength`.
    pub gain: f64,
    /// Step 5: taken from each tie to a cue of the current context.
    pub ties: Vec<(u32, f64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: usize,
    pub kind: Kind,
    /// `None` is the empty topic: no neighbours.
    pub topic: Option<u32>,
    /// One weight per cue. The element's own cues are entered at `T0`; a
    /// fetched element gains entries for the context it proved useful in.
    pub ties: Vec<Tie>,
    /// A time cue: the period at whose start it passes. Acted on for
    /// commitments only (section 9, group 1).
    pub time_cue: Option<u32>,
    /// A running total of attention, with no cap. Starts at `S0`.
    pub strength: f64,
    /// Weight toward the pruning node. 0 upward.
    pub prune_weight: f64,
    /// `prune_weight` when the element was last settled (R13, section 8).
    /// May be below 0 after an idle fall or a rescue pull.
    pub period_base: f64,
    /// Recent falls in `prune_weight`.
    pub away: Avg,
    /// Recent gains in `strength`.
    pub gain: Avg,
    pub v_for: u32,
    pub v_against: u32,
    pub salience: u8,
    pub state: State,
    pub lease_until: u32,
    pub lease_cue: Option<u32>,
    /// The turn at which a rest ends at the latest. 0: no rest.
    pub rest_until: u64,
    /// A turn has passed, during the rest, in which none of the element's
    /// cues matched.
    pub rest_gap: bool,
    pub form: Form,
    pub unanswered: u32,
    pub miss_run: u32,
    pub insistent: bool,
    pub flagged: bool,
    pub cooled_n: u32,
    pub created: u32,
    pub last_attended: Option<u32>,
    pub last_reviewed: Option<u32>,
    /// Turn of the last showing. Empty for an element never shown: it then
    /// goes ahead of the stronger tie once (R14, live 9).
    pub last_shown: Option<u64>,
    /// Period of the last showing in group 4 or 5.
    pub last_slow: Option<u32>,
    /// Period of creation, or of the last attention whose showing kind was
    /// not `recent`. Group 5 reads this (R11).
    pub recent_from: u32,
    /// `prune_weight` when stage D last processed the element. Starts at the
    /// starting `prune_weight` (R25).
    pub checked_weight: f64,
    /// For a pruned element kept as a trace: the period at which the trace
    /// is deleted. `None` on a pruned element means the trace is gone.
    pub trace_until: Option<u32>,
    /// The version this one superseded, and the version that superseded it.
    pub prev: Option<usize>,
    pub next: Option<usize>,
    /// Count of showings. Not in the rules; kept for reports.
    pub shown_n: u32,
    /// Count of `mem_fade` calls that acted on the element (exposure only).
    pub fades_n: u32,

    time_fired: bool,
    // Released in this turn: shown, or a version made in it.
    shown_turn: Option<u64>,
    slow_shown: Option<u32>,
    recent_shown: Option<u32>,
    // The turn in which the rest in force was set.
    rest_from: u64,
    // The turn of the last `mem_fade` call made inside a round, and the
    // context at that call.
    faded_turn: Option<u64>,
    faded_ctx: Vec<u32>,
    // Salience: cued occasions since salience last changed, by either route,
    // and miss or not for the last SAL_WIN of them (R11).
    sal_count: u32,
    sal_hist: VecDeque<bool>,
    // The fade window (C6): one snapshot, taken when attention first moves
    // the element after its window was last closed. Not a list of movements.
    w_open: bool,
    w_last_attended: Option<u32>,
    w_recent_from: u32,
    // The current period: the share that counts for strength and
    // prune_weight, the share that counts for each cue, whether a response
    // counts for valence, and whether there was a cued occasion.
    p_s: f64,
    // The whole share measured on the element in the period, the part a
    // fade call cancelled included: what `s_mean` takes in.
    p_m: f64,
    p_cue: Vec<(u32, f64)>,
    p_followed: bool,
    p_cued: bool,
}

impl Item {
    pub fn live(&self) -> bool {
        matches!(self.state, State::Active | State::Leased | State::Standing)
    }

    /// The element's tie to a cue; 0 if it has none.
    pub fn tie(&self, cue: u32) -> f64 {
        self.ties.iter().find(|t| t.cue == cue).map_or(0.0, |t| t.weight)
    }

    /// A pruned element whose trace has not yet been deleted.
    pub fn is_trace(&self) -> bool {
        self.state == State::Pruned && self.trace_until.is_some()
    }

    /// `created` stands in where `last_attended` is empty.
    pub fn attended_or_created(&self) -> u32 {
        self.last_attended.unwrap_or(self.created)
    }

    /// The shares of the current period's rounds so far that will count at
    /// its close, added up (the close divides by the number of rounds).
    pub fn period_share(&self) -> f64 {
        self.p_s
    }

    fn restart_salience_count(&mut self) {
        self.sal_count = 0;
        self.sal_hist.clear();
    }

    fn reset_period(&mut self) {
        self.p_s = 0.0;
        self.p_m = 0.0;
        self.p_cue.clear();
        self.p_followed = false;
        self.p_cued = false;
    }

    /// Section 8, "Settling" (R13): a rise since the element was last
    /// settled is taken off the stored fall as drift; a fall is entered as
    /// one value; then `period_base = prune_weight`.
    fn settle(&mut self, x: u32) {
        let d = self.prune_weight - self.period_base;
        if d > EPS {
            self.away.drift(d);
        } else if d < -EPS {
            self.away.enter(-d, x);
        }
        self.period_base = self.prune_weight;
    }

    /// C6: the snapshot of the fade window is taken before attention first
    /// changes when the element was last attended.
    fn open_window(&mut self) {
        if !self.w_open {
            self.w_open = true;
            self.w_last_attended = self.last_attended;
            self.w_recent_from = self.recent_from;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    A,
    B,
    C,
}

/// Section 11: what the idle pass drew from one element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IdleOutcome {
    /// The review was attended: the number is the element's share of the
    /// pass's thinking, 0 to 1 (0 is not attended). What the review did
    /// (resolved, rewrote, merged, produced an insight or a link) is an
    /// action and carries no weight.
    Attended(f64),
    /// Kept as a standing concern, with no thinking measured on it.
    /// Honoured in stage A only, and not for a commitment whose time cue has
    /// not passed; otherwise it counts as not attended.
    Standing,
    /// Both rows of section 11 at once: attended with this share, and kept
    /// as a standing concern (under the same conditions).
    AttendedStanding(f64),
    /// Not attended.
    Nothing,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IdleReport {
    /// False when fewer than `IDLE_EVERY` periods had closed since the last
    /// pass: nothing was done.
    pub ran: bool,
    pub a: Vec<usize>,
    pub b: Vec<usize>,
    pub c_score: Vec<usize>,
    pub c_cursor: Vec<usize>,
    /// Elements that got the idle nudge.
    pub nudged: Vec<usize>,
    pub pruned: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Engine {
    pub p: Params,
    pub items: Vec<Item>,
    /// Index of the current turn (round), counted across sessions.
    pub turn: u64,
    pub period: u32,
    pub h: f64,
    /// Rated periods so far.
    pub rated_n: u32,
    pub worse_n: u32,
    pub better_n: u32,
    /// Traces that got real attention on a slow return, and traces deleted
    /// at `TRACE_LIFE` without one.
    pub regrets: u32,
    pub unmissed: u32,
    /// Section 6: the running mean of `s` over every attended element of
    /// every period closed so far, and how many shares it is the mean of.
    /// While `s_n` is 0, being passed over adds nothing.
    pub s_mean: f64,
    pub s_n: u64,
    /// Rounds ended in the current period so far.
    pub period_rounds: u32,
    /// The elements shown at the prompt point of the current turn, in order.
    pub shown: Vec<Shown>,
    /// Candidates that found the prompt budget used this turn, in order.
    /// They have no occasion.
    pub pending: Vec<Shown>,
    /// The context of the current turn: the cues that have matched so far.
    pub context: Vec<u32>,
    /// `q` and `e` of the last period close.
    pub last_q: f64,
    pub last_e: f64,
    in_turn: bool,
    ratings: VecDeque<i8>,
    last_idle: Option<u32>,
}

/// A share as the engine reads it: between 0 and 1; anything that is not a
/// number, or is below 0, is 0.
fn share(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        v.min(1.0)
    } else {
        0.0
    }
}

struct Merged {
    id: usize,
    showing: Showing,
    cues: Vec<u32>,
    s_before: f64,
    s_after: f64,
    response: Option<Response>,
    complied: Complied,
    repeats: bool,
}

impl Engine {
    pub fn new(p: Params) -> Self {
        Engine {
            p,
            items: Vec::new(),
            turn: 0,
            period: 0,
            h: p.h_start,
            rated_n: 0,
            worse_n: 0,
            better_n: 0,
            regrets: 0,
            unmissed: 0,
            s_mean: 0.0,
            s_n: 0,
            period_rounds: 0,
            shown: Vec::new(),
            pending: Vec::new(),
            context: Vec::new(),
            last_q: 0.0,
            last_e: 0.0,
            in_turn: false,
            ratings: VecDeque::new(),
            last_idle: None,
        }
    }

    /// A new element. Each of its own cues starts with a tie of `T0`;
    /// strength starts at `S0` and `prune_weight` at 0.
    pub fn add_item(&mut self, kind: Kind, topic: Option<u32>, cues: &[u32]) -> usize {
        let id = self.items.len();
        let mut ties: Vec<Tie> = Vec::new();
        for &cue in cues {
            if !ties.iter().any(|t| t.cue == cue) {
                ties.push(Tie { cue, weight: self.p.t0, own: true, gain: Avg::default() });
            }
        }
        self.items.push(Item {
            id,
            kind,
            topic,
            ties,
            time_cue: None,
            strength: self.p.s0,
            prune_weight: 0.0,
            period_base: 0.0,
            away: Avg::default(),
            gain: Avg::default(),
            v_for: 0,
            v_against: 0,
            salience: 0,
            state: State::Active,
            lease_until: 0,
            lease_cue: None,
            rest_until: 0,
            rest_gap: false,
            form: Form::Full,
            unanswered: 0,
            miss_run: 0,
            insistent: false,
            flagged: false,
            cooled_n: 0,
            created: self.period,
            last_attended: None,
            last_reviewed: None,
            last_shown: None,
            last_slow: None,
            recent_from: self.period,
            checked_weight: 0.0,
            trace_until: None,
            prev: None,
            next: None,
            shown_n: 0,
            fades_n: 0,
            time_fired: false,
            shown_turn: None,
            slow_shown: None,
            recent_shown: None,
            rest_from: 0,
            faded_turn: None,
            faded_ctx: Vec::new(),
            sal_count: 0,
            sal_hist: VecDeque::new(),
            w_open: false,
            w_last_attended: None,
            w_recent_from: self.period,
            p_s: 0.0,
            p_m: 0.0,
            p_cue: Vec::new(),
            p_followed: false,
            p_cued: false,
        });
        id
    }

    /// Gives an element a time cue: the period at whose start it passes.
    /// Setting it again re-arms it.
    pub fn set_time_cue(&mut self, id: usize, period: u32) {
        self.items[id].time_cue = Some(period);
        self.items[id].time_fired = false;
    }

    /// Starting weights for an element (a world that starts "at random
    /// weights"). `period_base` and `checked_weight` start at the starting
    /// `prune_weight` (R17, R25), so nothing counts as a movement.
    pub fn set_start(&mut self, id: usize, strength: f64, prune_weight: f64) {
        let it = &mut self.items[id];
        it.strength = strength;
        it.prune_weight = prune_weight;
        it.period_base = prune_weight;
        it.checked_weight = prune_weight;
    }

    /// Places an element at a `prune_weight` as if its own weight had just
    /// risen there: nothing enters a moving average, and stage D sees a rise
    /// if the new weight is above `checked_weight`. For setting up a state.
    pub fn set_prune_weight(&mut self, id: usize, w: f64) {
        let it = &mut self.items[id];
        it.prune_weight = w;
        it.period_base = w;
    }

    /// Sets an element's tie to a cue, for setting up a state. A cue the
    /// element has no tie to becomes one of its own.
    pub fn set_tie(&mut self, id: usize, cue: u32, weight: f64) {
        let it = &mut self.items[id];
        match it.ties.iter_mut().find(|t| t.cue == cue) {
            Some(t) => t.weight = weight,
            None => it.ties.push(Tie { cue, weight, own: true, gain: Avg::default() }),
        }
    }

    /// The newest version of an element.
    pub fn current(&self, id: usize) -> usize {
        let mut id = id;
        while let Some(n) = self.items[id].next {
            id = n;
        }
        id
    }

    /// Section 3, Versions, with the R10 fix: a new active element with its
    /// own id and `prev` set. It inherits every numeric field, the ties and
    /// the form; `v_for`, `v_against`, `unanswered` and `miss_run` start at
    /// 0; `flagged` and `insistent` are inherited. The old version becomes
    /// superseded and is kept. The old version's attention of the current
    /// period counts as the new version's at the period close, and the new
    /// version counts as already shown in the turn it is made. An occasion
    /// handed over later for the old id goes to the new version.
    ///
    /// `cues` replaces the element's own cues, or `None` keeps them.
    /// Returns `None`, and does nothing, if the newest version of `id` is
    /// not live.
    pub fn revise(&mut self, id: usize, cues: Option<&[u32]>) -> Option<usize> {
        if id >= self.items.len() {
            return None;
        }
        let old = self.current(id);
        if !self.items[old].live() {
            return None;
        }
        let new_id = self.items.len();
        let mut it = self.items[old].clone();
        it.id = new_id;
        it.prev = Some(old);
        it.next = None;
        // ASSUMED: "a new active item": a lease or a standing state of the
        // old version is not carried over.
        it.state = State::Active;
        it.lease_until = 0;
        it.lease_cue = None;
        it.v_for = 0;
        it.v_against = 0;
        it.unanswered = 0;
        it.miss_run = 0;
        it.shown_turn = Some(self.turn);
        if let Some(cues) = cues {
            // ASSUMED: when a revision replaces the cues, a tie to a cue
            // that is no longer one of the element's own is dropped, and a
            // cue it already had a tie to keeps that tie, raised to `T0` if
            // it was an acquired tie below it (an own cue is never under
            // `T0`).
            let mut ties: Vec<Tie> = Vec::new();
            for &cue in cues {
                if ties.iter().any(|t| t.cue == cue) {
                    continue;
                }
                match it.ties.iter().find(|t| t.cue == cue) {
                    Some(t) => ties.push(Tie { own: true, weight: t.weight.max(self.p.t0), ..*t }),
                    None => ties.push(Tie { cue, weight: self.p.t0, own: true, gain: Avg::default() }),
                }
            }
            it.p_cue.retain(|e| ties.iter().any(|t| t.cue == e.0));
            it.ties = ties;
        }
        let o = &mut self.items[old];
        o.state = State::Superseded;
        o.next = Some(new_id);
        o.reset_period();
        self.items.push(it);
        Some(new_id)
    }

    /// Section 3: the other live elements with the same non-empty topic.
    pub fn neighbours(&self, id: usize) -> u32 {
        let Some(t) = self.items[id].topic else {
            return 0;
        };
        self.items.iter().filter(|n| n.id != id && n.topic == Some(t) && n.live()).count() as u32
    }

    /// Section 10: `uq = 1 / (1 + neighbours)`.
    pub fn uq(&self, id: usize) -> f64 {
        1.0 / (1.0 + f64::from(self.neighbours(id)))
    }

    /// `F_WORK * H`: at or past this weight an element is out of work.
    pub fn work_limit(&self) -> f64 {
        self.p.f_work * self.h
    }

    /// The pruning threshold of section 10 for one element, with the current
    /// `H` and neighbours.
    pub fn prune_threshold(&self, id: usize) -> f64 {
        self.h * (1.0 + self.p.gamma * self.uq(id))
    }

    /// Traces of pruned elements not yet deleted.
    pub fn traces(&self) -> usize {
        self.items.iter().filter(|it| it.is_trace()).count()
    }

    /// The ids on the pending list.
    pub fn pending_ids(&self) -> Vec<usize> {
        self.pending.iter().map(|s| s.id).collect()
    }

    /// A round is open: `begin_turn` has been called and `end_turn` has not.
    pub fn in_turn(&self) -> bool {
        self.in_turn
    }

    /// Section 6: a topic's last attention is the latest `last_attended`
    /// among its elements of any state. `None` if none was ever attended.
    pub fn topic_last_attended(&self, topic: u32) -> Option<u32> {
        self.items.iter().filter(|it| it.topic == Some(topic)).filter_map(|it| it.last_attended).max()
    }

    /// Adds a cue to the current turn's context (a match at a tool point).
    /// Surfacing at tool points is the harness's job (section 16). A lease
    /// waiting on this cue ends (section 5: "in the turn `lease_cue`
    /// matches"), at a tool point as at the prompt point (C9).
    pub fn add_context(&mut self, cue: u32) {
        if !self.context.contains(&cue) {
            self.context.push(cue);
        }
        for it in self.items.iter_mut() {
            if it.state == State::Leased && it.lease_cue == Some(cue) {
                it.state = State::Active;
                it.lease_cue = None;
            }
        }
    }

    /// Section 9: the candidates for a context, in order, with no budget and
    /// no side effect. `timed` lists commitments whose time cue matches this
    /// turn, each with whether this is the turn the cue passes.
    fn ordered(&self, context: &[u32], timed: &[(usize, bool)]) -> Vec<Shown> {
        let p = &self.p;
        let (now_t, now_p) = (self.turn, self.period);
        let limit = self.work_limit();

        struct Cand {
            group: u8,
            quiet: bool,
            seen: bool,
            tie: f64,
            pw: f64,
            attended: u32,
            created: u32,
            id: usize,
            showing: Showing,
            cue: Option<u32>,
        }
        let mut cand: Vec<Cand> = Vec::new();
        for it in &self.items {
            // A cue "matches an item" when it matched and the tie to it is
            // at least T0. When several do, the one with the strongest tie
            // is the cue that brought the element up (R19).
            let mut best: Option<(f64, Option<u32>)> = None;
            for &c in context {
                let w = it.tie(c);
                if w >= p.t0 && best.map_or(true, |b| w > b.0) {
                    best = Some((w, Some(c)));
                }
            }
            let time = timed.iter().find(|t| t.0 == it.id).map(|t| t.1);
            // ASSUMED: a time cue has no tie of its own; a match by time cue
            // alone ranks as a tie of T0.
            if best.is_none() && time.is_some() {
                best = Some((p.t0, None));
            }
            let passing = time == Some(true);
            // Every group needs no rest in force; an element already shown
            // this turn is not a candidate.
            let out = it.rest_until > now_t || it.shown_turn == Some(now_t);
            let (group, tie, cue, showing) = match best {
                Some((tie, cue)) => {
                    if out {
                        continue;
                    }
                    let group = if it.state == State::Active && (it.prune_weight < limit || passing) {
                        match it.kind {
                            Kind::Commitment => 1,
                            Kind::Procedure | Kind::Caution => 2,
                            Kind::Fact => 3,
                        }
                    } else if (matches!(it.state, State::Active | State::Standing) || it.is_trace())
                        && it.slow_shown != Some(now_p)
                    {
                        // Slow return: standing, out of work, or a trace. At
                        // most one such showing per element per period.
                        4
                    } else {
                        continue;
                    };
                    (group, tie, cue, Showing::Cued)
                }
                None => {
                    // Group 5: recent. It needs state active and a weight
                    // inside work, as groups 1 to 3 do (R3, R20).
                    if out
                        || it.state != State::Active
                        || it.prune_weight >= limit
                        || it.recent_shown == Some(now_p)
                        || now_p.saturating_sub(it.recent_from) > p.near
                    {
                        continue;
                    }
                    (5, 0.0, None, Showing::Recent)
                }
            };
            cand.push(Cand {
                group,
                quiet: !it.insistent,
                seen: it.last_shown.is_some(),
                tie,
                pw: it.prune_weight,
                attended: it.attended_or_created(),
                created: it.created,
                id: it.id,
                showing,
                cue,
            });
        }
        // By group; then an insistent element; then one that has never been
        // shown; then the stronger tie to the matching cue; then the lower
        // prune_weight; then the more recently attended; then the older.
        // Strength is never used here.
        // ASSUMED: "the older" is the earlier `created`, then the lower id.
        cand.sort_by(|a, b| {
            a.group
                .cmp(&b.group)
                .then(a.quiet.cmp(&b.quiet))
                .then(a.seen.cmp(&b.seen))
                .then(b.tie.partial_cmp(&a.tie).unwrap_or(std::cmp::Ordering::Equal))
                .then(a.pw.partial_cmp(&b.pw).unwrap_or(std::cmp::Ordering::Equal))
                .then(b.attended.cmp(&a.attended))
                .then(a.created.cmp(&b.created))
                .then(a.id.cmp(&b.id))
        });
        cand.into_iter().map(|c| Shown { id: c.id, showing: c.showing, cue: c.cue, group: c.group }).collect()
    }

    /// The order in which the candidates for these cues would be offered
    /// now, with no budget applied and nothing changed. Leases, rests and
    /// time cues are read as they stand.
    pub fn peek_order(&self, cues: &[u32]) -> Vec<Shown> {
        self.ordered(cues, &[])
    }

    /// Section 9, the prompt point: the start of a round. `cues` are the
    /// cues that matched; they become the turn's context. Returns the
    /// elements shown, in order (also kept in `shown`). Candidates over the
    /// budget go to `pending`.
    ///
    /// Time cues of commitments are handled here: the harness does not list
    /// them. Call once per round: `in_turn()` tells whether a round is open.
    ///
    /// ASSUMED: if the previous round was never ended, it is ended first
    /// with no occasions handed over (everything shown in it was passed
    /// over); a period the harness did not close is closed with no rating.
    pub fn begin_turn(&mut self, cues: &[u32]) -> Vec<Shown> {
        if self.in_turn {
            self.end_turn(&[]);
        }
        let n = u64::from(self.p.n_period.max(1));
        while self.turn >= (u64::from(self.period) + 1) * n {
            self.close_period(None);
        }
        let (now_t, now_p) = (self.turn, self.period);
        self.in_turn = true;
        self.context.clear();
        for &c in cues {
            if !self.context.contains(&c) {
                self.context.push(c);
            }
        }
        self.pending.clear();
        self.shown.clear();

        let first_turn = now_t % n == 0;
        let mut timed: Vec<(usize, bool)> = Vec::new();
        for it in self.items.iter_mut() {
            // Section 5: a rest ends when a turn has passed in which none of
            // the element's cues matched, or at `rest_until`, whichever is
            // first.
            if it.rest_until != 0 && (it.rest_until <= now_t || it.rest_gap) {
                it.rest_until = 0;
                it.rest_gap = false;
            }
            // Section 5: a lease ends in the turn `lease_cue` matches. The
            // element is then active and is shown when its own cue next
            // matches, this turn included.
            if it.state == State::Leased && it.lease_cue.map_or(false, |c| self.context.contains(&c)) {
                it.state = State::Active;
                it.lease_cue = None;
            }
            // Section 9, group 1: commitments with a time cue.
            if !it.live() || it.kind != Kind::Commitment {
                continue;
            }
            let Some(t) = it.time_cue else { continue };
            if now_p < t {
                continue;
            }
            if !it.time_fired {
                // The turn the cue passes: a candidate whatever its
                // prune_weight, and a lease or standing state ends.
                // ASSUMED: "a candidate", not "shown": if the budget is used
                // by elements ranked before it, it goes to the pending list
                // and the passing turn is spent all the same.
                it.time_fired = true;
                if matches!(it.state, State::Leased | State::Standing) {
                    it.state = State::Active;
                    it.lease_cue = None;
                }
                timed.push((it.id, true));
            } else if first_turn {
                // Afterwards the time cue matches on the first turn of each
                // period.
                timed.push((it.id, false));
            }
        }

        let context = self.context.clone();
        let cand = self.ordered(&context, &timed);
        for (k, c) in cand.into_iter().enumerate() {
            if k >= self.p.k_prompt {
                self.pending.push(c);
                continue;
            }
            let it = &mut self.items[c.id];
            it.shown_n += 1;
            it.last_shown = Some(now_t);
            it.shown_turn = Some(now_t);
            // ASSUMED: section 9 limits slow returns and recent showings to
            // one per element per period each; the two limits are kept
            // apart, and `last_slow` (section 3) records the later of the
            // two.
            match c.group {
                4 => {
                    it.slow_shown = Some(now_p);
                    it.last_slow = Some(now_p);
                }
                5 => {
                    it.recent_shown = Some(now_p);
                    it.last_slow = Some(now_p);
                }
                _ => {}
            }
            self.shown.push(c);
        }
        self.shown.clone()
    }

    /// An occasion for an element, filled from what the engine knows of the
    /// current round, with no attention and no response: if the engine
    /// showed the element (or the version it was revised from), its showing
    /// kind and the cue that brought it up; otherwise fetched, with the
    /// round's context. The harness sets the share and the response.
    pub fn occasion(&self, id: usize) -> Occasion {
        let cur = if id < self.items.len() { self.current(id) } else { id };
        match self.shown.iter().find(|s| self.current(s.id) == cur) {
            Some(s) => Occasion::of(s, 0.0),
            None => Occasion::fetched(id, &self.context, 0.0),
        }
    }

    /// The end of a round. `occs` is what the harness measured and logged:
    /// one occasion per element the model attended or answered.
    ///
    /// An element the engine showed in this round and that `occs` does not
    /// mention was shown and neither attended nor answered: its occasion is
    /// supplied here. An occasion naming a superseded version goes to the
    /// newest version.
    ///
    /// ASSUMED: several occasions for one element are merged: the shares
    /// are added, the cues joined, a later response or observed `complied`
    /// replaces an earlier one, and `cued` outranks `fetched` outranks
    /// `recent`.
    ///
    /// ASSUMED: every response of the round is applied here, when the round
    /// ends. Section 2 releases an occasion at the first response; nothing in
    /// the engine can present an element twice in a round, so the release
    /// has no earlier effect to give. A harness that surfaces at tool points
    /// must itself leave out elements already shown or answered.
    ///
    /// Order (sections 2 and 6): every occasion's own update, then the
    /// rescue pulls. The result does not depend on the order of `occs`.
    pub fn end_turn(&mut self, occs: &[Occasion]) -> TurnReport {
        let mut rep = TurnReport::default();
        let (turn, period) = (self.turn, self.period);

        // Merge.
        let mut merged: Vec<Merged> = Vec::new();
        let rank = |s: Showing| match s {
            Showing::Cued => 2,
            Showing::Fetched => 1,
            Showing::Recent => 0,
        };
        let defaults: Vec<Occasion> = self.shown.iter().map(|s| Occasion::of(s, 0.0)).collect();
        for o in occs.iter().chain(defaults.iter()) {
            if o.id >= self.items.len() {
                if !rep.unscored.contains(&o.id) {
                    rep.unscored.push(o.id);
                }
                continue;
            }
            let id = self.current(o.id);
            let k = match merged.iter().position(|m| m.id == id) {
                Some(k) => k,
                None => {
                    merged.push(Merged {
                        id,
                        showing: o.showing,
                        cues: Vec::new(),
                        s_before: 0.0,
                        s_after: 0.0,
                        response: None,
                        complied: Complied::Unknown,
                        repeats: false,
                    });
                    merged.len() - 1
                }
            };
            let m = &mut merged[k];
            if rank(o.showing) > rank(m.showing) {
                m.showing = o.showing;
            }
            for &c in &o.cues {
                if !m.cues.contains(&c) {
                    m.cues.push(c);
                }
            }
            m.s_before = share(m.s_before + share(o.s_before));
            m.s_after = share(m.s_after + share(o.s_after));
            if let Some(r) = o.response {
                m.response = Some(r);
                m.repeats = o.repeats_last_note;
            }
            if o.complied != Complied::Unknown {
                m.complied = o.complied;
            }
        }
        for m in merged.iter_mut() {
            if m.showing == Showing::Recent {
                m.cues.clear();
            }
            // The whole share of one element is at most 1.
            m.s_after = m.s_after.min(1.0 - m.s_before);
        }

        // What counts: the whole share, or only the part after a fade call
        // made on the element in this round.
        let faded: Vec<bool> = merged.iter().map(|m| self.items[m.id].faded_turn == Some(turn)).collect();
        let counted: Vec<f64> =
            merged.iter().zip(&faded).map(|(m, &f)| if f { m.s_after } else { m.s_before + m.s_after }).collect();

        // Rescue on return reads the topic as it stood at the start of the
        // turn (R9): last attended at least RESCUE_QUIET periods ago. A
        // topic never attended is not a return.
        let quiet: Vec<Option<u32>> = merged
            .iter()
            .zip(&counted)
            .map(|(m, &c)| {
                let t = self.items[m.id].topic?;
                let last = self.topic_last_attended(t)?;
                (c > 0.0 && period.saturating_sub(last) >= self.p.rescue_quiet).then_some(t)
            })
            .collect();

        // Miss exception "replacement": another procedure or caution with
        // the same non-empty topic, shown on the same cue in the same turn,
        // was attended.
        let replaced: Vec<bool> = (0..merged.len())
            .map(|i| {
                let (a, ia) = (&merged[i], &self.items[merged[i].id]);
                ia.topic.is_some()
                    && (0..merged.len()).any(|j| {
                        let (b, ib) = (&merged[j], &self.items[merged[j].id]);
                        j != i
                            && ib.kind.procedural()
                            && ib.topic == ia.topic
                            && b.showing == Showing::Cued
                            && counted[j] > 0.0
                            && b.cues.iter().any(|c| a.cues.contains(c))
                    })
            })
            .collect();

        // Every occasion's own update.
        let mut at: Vec<Option<usize>> = Vec::with_capacity(merged.len());
        for (k, m) in merged.iter().enumerate() {
            match self.score_own(m, counted[k], faded[k], replaced[k]) {
                Some(s) => {
                    at.push(Some(rep.scored.len()));
                    rep.scored.push(s);
                }
                None => {
                    at.push(None);
                    if !rep.unscored.contains(&m.id) {
                        rep.unscored.push(m.id);
                    }
                }
            }
        }

        // The rescue pulls: once per topic in a turn, to every live element
        // of the topic not itself attended in that turn (R9). A pull is not
        // attention to the neighbour: it is left out of `away` by lowering
        // `period_base` by what the neighbour actually fell (R21).
        let attended_now: Vec<usize> =
            merged.iter().zip(&counted).zip(&at).filter(|((_, &c), a)| c > 0.0 && a.is_some()).map(|((m, _), _)| m.id).collect();
        let mut rescued: Vec<u32> = Vec::new();
        for k in 0..merged.len() {
            let (Some(t), Some(slot)) = (quiet[k], at[k]) else { continue };
            rep.scored[slot].rescued = true;
            if rescued.contains(&t) {
                continue;
            }
            rescued.push(t);
            let pulse = self.p.e_pulse;
            for it in self.items.iter_mut() {
                if it.topic == Some(t) && it.live() && !attended_now.contains(&it.id) {
                    let fall = pulse.min(it.prune_weight).max(0.0);
                    it.prune_weight -= fall;
                    it.period_base -= fall;
                }
            }
        }
        // Attention that a fade call cancelled is no attention for the topic
        // either (section 8: the occasion is not attended and sets no
        // `last_attended`): it gives no rescue pull.

        // Section 5: a turn has passed in which none of a resting element's
        // cues matched.
        // ASSUMED: "a turn has passed" is a turn after the one in which the
        // rest was given. The turn of the response itself does not count,
        // or a note given to a fetched element in a turn on another cue
        // would end its rest at once (C9).
        let t0 = self.p.t0;
        for it in self.items.iter_mut() {
            if it.rest_until > turn && it.rest_from < turn {
                let matched = it.ties.iter().any(|t| t.weight >= t0 && self.context.contains(&t.cue));
                if !matched {
                    it.rest_gap = true;
                }
            }
        }

        // The round is over: nothing is shown any more, so a second call
        // cannot count the same showings twice.
        self.shown.clear();
        self.in_turn = false;
        self.turn += 1;
        self.period_rounds += 1;
        rep.period_due = self.turn % u64::from(self.p.n_period.max(1)) == 0;
        rep
    }

    /// One occasion's own update: the response's state change, then the
    /// table of section 6 as live 9 reads it, then cooling off. `None` when
    /// the element is not live and was not restored: nothing was done.
    fn score_own(&mut self, m: &Merged, counted: f64, faded: bool, replaced: bool) -> Option<Scored> {
        let p = self.p;
        let (period, turn) = (self.period, self.turn);
        let attended = counted > 0.0;
        let mut out = Scored { id: m.id, counted, attended, ..Scored::default() };

        // Section 10: real attention to a trace shown as a slow return is a
        // regret. Anything less is access and changes nothing.
        // ASSUMED: only the slow return counts, as written; a fetched trace
        // is not restored.
        {
            let it = &self.items[m.id];
            if it.state == State::Pruned {
                if !(it.is_trace() && m.showing == Showing::Cued && attended) {
                    return None;
                }
                out.regret = true;
            } else if !it.live() {
                return None;
            }
        }
        if out.regret {
            // The element is restored as an active stub at F_WORK * H for
            // the new H, before the occasion's own change is applied; that
            // change (the fall at the period close) puts it back in work.
            // ASSUMED: R7 and R25 differ on whether the jump from the pruned
            // weight down to F_WORK * H enters `away`. R25 is followed
            // (`period_base` is set with `prune_weight`, so the jump is no
            // movement): live 9 makes the averages "of the amounts above",
            // and the jump is not one of them.
            self.h = (self.h + p.h_up).min(p.h_max);
            self.regrets += 1;
            let w = p.f_work * self.h;
            let it = &mut self.items[m.id];
            it.state = State::Active;
            it.trace_until = None;
            it.form = Form::Stub;
            it.prune_weight = w;
            it.period_base = w;
            it.checked_weight = w;
        }

        let s_mean = if self.s_n > 0 { self.s_mean } else { 0.0 };
        let it = &mut self.items[m.id];
        let procedural = it.kind.procedural();
        let applies = m.response.map_or(false, |r| r.applies_to(it.kind));
        // An adapted occasion has complied unknown by the table of section
        // 5, whatever is passed in.
        let complied = if m.response == Some(Response::Adapted) { Complied::Unknown } else { m.complied };
        let decline = matches!(m.response, Some(Response::Declined | Response::NotApplicable));
        // R12: the occasion of the round of a fade call, as far as the call
        // cancels it, is "no change" whatever else is true of it.
        let cancelled = faded && !attended;
        out.miss = procedural
            && !attended
            && !cancelled
            && complied == Complied::No
            && !replaced
            && !(decline && m.repeats);

        // The occasion is open: the element is not presented again in this
        // turn.
        it.shown_turn = Some(turn);

        // Sections 3 and 5: a cued occasion with no response, not attended
        // and with `complied` not yes sets insistent. Any response clears
        // it, and so does an occasion with `complied` yes. Attention with no
        // response neither sets nor clears it. The fade call cleared it
        // already, and an occasion it cancelled does not set it again.
        if m.response.is_some() || complied == Complied::Yes {
            it.insistent = false;
        } else if m.showing == Showing::Cued && !attended && !cancelled {
            it.insistent = true;
        }

        // What the period close will apply. Ties: the cues the harness
        // named. A fade call in this round cancels the share before it for
        // strength and prune_weight, and for ties to cues that were in the
        // context at the call; a tie outside that context keeps it (R15).
        it.p_s += counted;
        it.p_m += m.s_before + m.s_after;
        for &c in &m.cues {
            let sc = if faded && it.faded_ctx.contains(&c) { m.s_after } else { m.s_before + m.s_after };
            if sc > 0.0 {
                match it.p_cue.iter_mut().find(|e| e.0 == c) {
                    Some(e) => e.1 += sc,
                    None => it.p_cue.push((c, sc)),
                }
            }
        }
        // Valence (section 7): a procedure counts if it was followed or
        // adapted; a caution also if used.
        // ASSUMED: a fade call cancels attention, not what was done: the
        // response of a procedure or caution still counts for valence in a
        // round the call cancelled. A fact or commitment counts by being
        // attended, so its cancelled round does not.
        let acted = match m.response {
            Some(Response::Followed | Response::Adapted) => procedural,
            Some(Response::Used) => it.kind == Kind::Caution,
            _ => false,
        };
        if acted {
            it.p_followed = true;
        }
        if m.showing == Showing::Cued {
            it.p_cued = true;
        }

        // 1. The response's state change. A response that does not apply to
        // the element's kind only releases the occasion.
        if applies {
            match m.response {
                Some(Response::Later { periods, cue }) => {
                    // ASSUMED: `later(0)` is the same as `later(1)`: a lease
                    // ends at the start of period `lease_until`, and the
                    // first period to start is the next one (C9).
                    it.state = State::Leased;
                    it.lease_until = period + periods.unwrap_or(p.lease);
                    it.lease_cue = cue;
                }
                Some(Response::Resolve) => it.state = State::Resolved,
                Some(Response::Note | Response::Used) => {
                    // ASSUMED: "REST further turns have passed" means REST
                    // whole turns after this one, so the element can come
                    // back on turn t + REST + 1 at the latest.
                    it.rest_until = turn + 1 + u64::from(p.rest);
                    it.rest_from = turn;
                    it.rest_gap = false;
                }
                _ => {}
            }
        }

        // 2. The table of section 6, first row that applies, with
        // "attended" for considered or productive and "not attended" for
        // none or shallow (live 9).
        if attended {
            // What attention adds is applied when the period is closed
            // (live 9). Here: the run of unanswered occasions ends (with its
            // misses, R11), and the element was attended now.
            it.unanswered = 0;
            it.miss_run = 0;
            it.open_window();
            it.last_attended = Some(period);
            // Attention on a recent showing does not renew the recent
            // window.
            if m.showing != Showing::Recent {
                it.recent_from = period;
            }
            if it.state == State::Standing {
                it.state = State::Active;
            }
        } else if !cancelled {
            // Section 6, rows 2 and 3: no change for a showing that was not
            // on the element's own cue (recent, or fetched), for a standing
            // element (read after the response's state change; a trace
            // never gets here), and for one done right with no thought
            // measured on it. A response, of the right kind or not, does not
            // save an element from being passed over.
            let exempt = m.showing != Showing::Cued || it.state == State::Standing;
            if !(exempt || complied == Complied::Yes) {
                // Row 4: `prune_weight += s_mean / (1 + strength)`. Until
                // something has been attended, being passed over adds
                // nothing; the occasion still counts as unanswered.
                let add = s_mean / (1.0 + it.strength);
                it.prune_weight += add;
                out.passed_over = add;
                it.unanswered += 1;
                if out.miss {
                    it.miss_run += 1;
                }
            }
        }
        if procedural && m.showing == Showing::Cued {
            it.sal_count += 1;
            it.sal_hist.push_back(out.miss);
            while it.sal_hist.len() > p.sal_win.max(1) {
                it.sal_hist.pop_front();
            }
        }

        // 3. Cooling off. Only live elements cool off (R6).
        if it.live() && it.unanswered >= p.r_max.max(1) {
            if procedural && it.salience < 2 && it.miss_run > 0 {
                // Made more noticeable before it is rested.
                it.salience += 1;
                it.restart_salience_count();
                out.cooling = Cooling::Louder;
            } else {
                it.flagged = true;
                it.cooled_n += 1;
                // A lease the model has just set is kept as given.
                if it.state == State::Active {
                    it.state = State::Leased;
                    it.lease_until = period + p.lease;
                    it.lease_cue = None;
                }
                out.cooling = Cooling::Rested;
            }
            it.unanswered = 0;
            it.miss_run = 0;
        }
        Some(out)
    }

    /// The surprise of a rating given now: `q`, the share of the previous
    /// `RATE_WIN` recorded ratings that gave the same answer (0 if there are
    /// none), and `e = |r| * (1 - q)`. No warm-up (live 9).
    pub fn surprise(&self, r: i8) -> (f64, f64) {
        let r = r.signum();
        let q = if self.ratings.is_empty() {
            0.0
        } else {
            self.ratings.iter().filter(|x| **x == r).count() as f64 / self.ratings.len() as f64
        };
        (q, f64::from(r.abs()) * (1.0 - q))
    }

    /// The close of a period: what attention adds (live 9), then valence,
    /// salience and the moving averages (sections 7 and 8). `r` is -1
    /// (worse than usual), 0 (about usual) or +1 (better), or `None` when
    /// the rating is missing: it then acts as 0 and counts in no baseline.
    ///
    /// May be called before the period's turns are used up; the turn counter
    /// then moves to the start of the next period. If a round is still open
    /// it is ended first with no occasions.
    ///
    /// ASSUMED: `s` is the element's share of all the thinking of the
    /// period (section 5). The harness hands over shares of a round, not
    /// token counts, so with several rounds to a period each round is taken
    /// to hold the same amount of thinking: `s` is the sum of the element's
    /// round shares divided by the number of rounds the period had. With one
    /// round to a period it is the round's share.
    pub fn close_period(&mut self, r: Option<i8>) -> Closed {
        if self.in_turn {
            self.end_turn(&[]);
        }
        let p = self.p;
        let period = self.period;

        // Rating and surprise.
        let (mut q, mut e, mut sign) = (0.0, 0.0, 0i8);
        if let Some(raw) = r {
            sign = raw.signum();
            (q, e) = self.surprise(sign);
            self.ratings.push_back(sign);
            while self.ratings.len() > p.rate_win.max(1) {
                self.ratings.pop_front();
            }
            self.rated_n += 1;
            if sign < 0 {
                self.worse_n += 1;
            } else if sign > 0 {
                self.better_n += 1;
            }
        }
        self.last_q = q;
        self.last_e = e;
        let mut out = Closed { period, q, e, moved: Vec::new() };

        let rounds = f64::from(self.period_rounds.max(1));
        for it in self.items.iter_mut() {
            // Section 7: `s_mean` takes in the `s` of each element attended
            // in the period. It is read only when an element is passed over,
            // which never happens inside a close.
            // ASSUMED: an element that left the live set during the period
            // (resolved, say) gets no update of its own, but the thought
            // spent on it was an act of attention like any other and enters
            // the mean.
            // ASSUMED: the whole measured share enters, the part a fade call
            // cancelled included. `s_mean` says what an act of attention by
            // this model is worth; it is not credit to the element, and the
            // fade tool must change nothing but the one element (section
            // 12, must-never 4), which a change to this store-wide number
            // would break at the next passing-over of any other.
            let measured = it.p_m / rounds;
            if measured > 0.0 {
                self.s_n += 1;
                self.s_mean += (measured - self.s_mean) / self.s_n as f64;
            }
            let s = it.p_s / rounds;
            if !it.live() {
                // An element that left the live set during the period gets
                // no update.
                it.reset_period();
                it.period_base = it.prune_weight;
                continue;
            }
            // Section 7: strength, each tie and prune_weight move by
            // `s * (1 + e)`. No gain constants, no caps.
            let w = s * (1.0 + e);
            let mut moved = Moved { id: it.id, ..Moved::default() };
            if w > 0.0 {
                it.strength += w;
                moved.strength = w;
                let fall = w.min(it.prune_weight).max(0.0);
                it.prune_weight -= fall;
                moved.fall = fall;
            }
            let per_cue = std::mem::take(&mut it.p_cue);
            for (c, sc) in per_cue {
                let add = sc / rounds * (1.0 + e);
                if add <= 0.0 {
                    continue;
                }
                let k = match it.ties.iter().position(|t| t.cue == c) {
                    Some(k) => k,
                    None => {
                        // A tie to a cue that is not one of the element's
                        // own starts at 0 when attention first adds to it
                        // (R19).
                        it.ties.push(Tie { cue: c, weight: 0.0, own: false, gain: Avg::default() });
                        it.ties.len() - 1
                    }
                };
                it.ties[k].weight += add;
                it.ties[k].gain.enter(add, p.x);
                moved.ties.push((c, add));
            }
            // Valence: at most one count per element per period. A
            // procedure or caution counts by what was done with it; a fact
            // or commitment if it was attended.
            let counts = if it.kind.procedural() { it.p_followed } else { it.p_s > 0.0 };
            if counts {
                if sign > 0 {
                    it.v_for += 1;
                } else if sign < 0 {
                    it.v_against += 1;
                }
            }
            // Salience, at a period close in which the element had a cued
            // occasion.
            if it.kind.procedural() && it.p_cued && !it.sal_hist.is_empty() {
                let misses = it.sal_hist.iter().filter(|m| **m).count() as f64;
                let rate = misses / it.sal_hist.len() as f64;
                let count = it.sal_count as usize;
                if count >= p.sal_min && rate > p.sal_up && it.salience < 2 {
                    it.salience += 1;
                    it.restart_salience_count();
                } else if count >= p.sal_win && rate < p.sal_down && it.salience > 0 {
                    it.salience -= 1;
                    it.restart_salience_count();
                }
            }
            // Section 8: every element is settled at each period close, and
            // the gain in strength enters its average.
            it.settle(p.x);
            it.gain.enter(moved.strength, p.x);
            // A lease ends at the start of period `lease_until`.
            if it.state == State::Leased && it.lease_until <= period + 1 {
                it.state = State::Active;
                it.lease_cue = None;
            }
            it.reset_period();
            if moved.strength > 0.0 || !moved.ties.is_empty() {
                out.moved.push(moved);
            }
        }

        // Section 10: a trace that reaches TRACE_LIFE without a regret is
        // deleted, and the horizon moves in.
        let next = period + 1;
        for it in self.items.iter_mut() {
            if it.state == State::Pruned && it.trace_until.map_or(false, |t| t <= next) {
                it.trace_until = None;
                self.h = (self.h - p.h_down).max(p.h_min);
                self.unmissed += 1;
            }
        }

        self.period = next;
        self.period_rounds = 0;
        self.turn = self.turn.max(u64::from(next) * u64::from(p.n_period.max(1)));
        out
    }

    /// One round that is also one period: `end_turn(occs)` and then
    /// `close_period(rating)`, whatever `n_period` is. Use it with
    /// `n_period = 1` (`Params::per_round`): with a longer period the turn
    /// counter jumps to the next period's start at every call, which
    /// shortens every rest.
    pub fn close_round(&mut self, occs: &[Occasion], rating: Option<i8>) -> (TurnReport, Closed) {
        let turn = self.end_turn(occs);
        let closed = self.close_period(rating);
        (turn, closed)
    }

    /// Section 7: enough evidence against the element, relative to how
    /// often periods are rated worse at all, and beyond chance for this
    /// count.
    pub fn is_marked(&self, id: usize) -> bool {
        let it = &self.items[id];
        let n = it.v_for + it.v_against;
        let rated = self.worse_n + self.better_n;
        if n < self.p.v_min || n == 0 || rated == 0 {
            return false;
        }
        let nf = f64::from(n);
        let base = f64::from(self.worse_n) / f64::from(rated);
        let noise = self.p.v_z * (base * (1.0 - base) / nf).sqrt();
        f64::from(it.v_against) / nf - base > self.p.v_margin.max(noise)
    }

    /// Section 10, as stage D of section 11 applies it: in descending order
    /// of `prune_weight`, with `uq` read afresh for every element, and only
    /// for an element whose own weight has risen since stage D last
    /// processed it. Returns how many elements were pruned.
    pub fn stage_d(&mut self) -> usize {
        let p = self.p;
        let mut order: Vec<usize> = self.items.iter().filter(|it| it.live()).map(|it| it.id).collect();
        order.sort_by(|&a, &b| {
            self.items[b]
                .prune_weight
                .partial_cmp(&self.items[a].prune_weight)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.cmp(&b))
        });
        let mut pruned = 0;
        for i in order {
            let w = self.items[i].prune_weight;
            let risen = w > self.items[i].checked_weight;
            self.items[i].checked_weight = w;
            if !risen {
                continue;
            }
            let m = self.prune_threshold(i);
            let period = self.period;
            let it = &mut self.items[i];
            if w >= m {
                // The stub is kept as a trace for TRACE_LIFE periods.
                it.state = State::Pruned;
                it.form = Form::Stub;
                it.trace_until = Some(period + p.trace_life);
                pruned += 1;
            } else if w >= p.f_stub * m {
                it.form = it.form.max(Form::Stub);
            } else if w >= p.f_gist * m {
                it.form = it.form.max(Form::Gist);
            }
        }
        pruned
    }

    /// Section 8, the fade tool: an undo of whatever attention added to one
    /// live element during the recent window, and nothing more. Returns the
    /// amounts, for the log entry. The call is exposure only: it is not an
    /// occasion.
    ///
    /// After a call, `prune_weight` is not above its highest value since the
    /// previous call on the element, and `strength` is not below its value
    /// at that call.
    ///
    /// It takes back what the window's attention added to `prune_weight`,
    /// to `strength`, and to the ties to cues in the current context;
    /// cancels the element's attention in the current period up to the call
    /// (in the round of the call: up to and including its step, which the
    /// harness reports as `Occasion::s_before`); clears `insistent`; and
    /// leaves the element no more recently attended than before the window.
    /// There is no clamp at the threshold. It does nothing to an element
    /// that is not live (a superseded version included: see `current`), and
    /// it changes no other element, no tie outside the context, and nothing
    /// else in the engine.
    pub fn mem_fade(&mut self, id: usize) -> FadeLog {
        let mut log = FadeLog::default();
        if id >= self.items.len() || !self.items[id].live() {
            return log;
        }
        log.applied = true;
        let (turn, t0) = (self.turn, self.p.t0);
        // ASSUMED: outside a round there is no current context, so a call
        // made between rounds touches no tie and cancels nothing of the
        // round that follows (C9).
        let context: Vec<u32> = if self.in_turn { self.context.clone() } else { Vec::new() };
        let in_turn = self.in_turn;
        let it = &mut self.items[id];

        // 1. The element's attention in the current period so far adds
        // nothing to its strength or prune_weight at this period's close,
        // and nothing to its ties to cues in the current context. Gains to
        // ties with other cues are applied as usual (R15).
        it.p_s = 0.0;
        it.p_cue.retain(|e| !context.contains(&e.0));
        if in_turn {
            it.faded_turn = Some(turn);
            it.faded_ctx = context.clone();
        }
        // 2. The element is settled: a rise since it was last settled is
        // taken off the stored fall as drift, so a drift toward pruning is
        // not undone twice.
        it.settle(self.p.x);
        // 3. No clamp at the threshold.
        log.away = it.away.total();
        it.prune_weight += log.away;
        // 4.
        log.gain = it.gain.total().min(it.strength).max(0.0);
        it.strength -= log.gain;
        // 5. Ties to cues of the current context only: not below T0 for one
        // of the element's own cues, not below 0 for any other (R18).
        for t in it.ties.iter_mut() {
            if context.contains(&t.cue) {
                let floor = if t.own { t0 } else { 0.0 };
                let taken = t.gain.total().min(t.weight - floor).max(0.0);
                t.weight -= taken;
                t.gain.reset();
                log.ties.push((t.cue, taken));
            }
        }
        // 6. Every average used is reset with its count. The tool's own
        // rise is neither a fall nor a drift of this period.
        it.away.reset();
        it.gain.reset();
        it.period_base = it.prune_weight;
        // 7. No more recently attended than before the window (C6). An
        // element still inside the window of its creation stays recent:
        // creation is not attention.
        if it.w_open {
            it.last_attended = it.w_last_attended;
            it.recent_from = it.w_recent_from;
            it.w_open = false;
        }
        it.insistent = false;
        it.fades_n += 1;
        log
    }

    /// Section 11: at least `IDLE_EVERY` periods have closed since the last
    /// pass. Whether a task is active is for the harness to know.
    pub fn idle_due(&self) -> bool {
        self.last_idle.map_or(true, |l| self.period >= l + self.p.idle_every)
    }

    /// Section 11. `review` stands in for the model working with no task: it
    /// is given each element picked and its stage, and returns what was
    /// drawn from it.
    pub fn idle_pass<F: FnMut(&Item, Stage) -> IdleOutcome>(&mut self, mut review: F) -> IdleReport {
        let p = self.p;
        let now = self.period;
        let mut rep = IdleReport::default();
        if !self.idle_due() {
            return rep;
        }
        rep.ran = true;
        self.last_idle = Some(now);
        let mut taken = vec![false; self.items.len()];

        // Stage A: flagged elements, those that cooled off most often
        // first, then the strongest; then live commitments whose time cue
        // has passed, oldest `last_reviewed` first (R6).
        let mut a: Vec<usize> = self.items.iter().filter(|it| it.live() && it.flagged).map(|it| it.id).collect();
        a.sort_by(|&x, &y| {
            let (ix, iy) = (&self.items[x], &self.items[y]);
            iy.cooled_n
                .cmp(&ix.cooled_n)
                .then(iy.strength.partial_cmp(&ix.strength).unwrap_or(std::cmp::Ordering::Equal))
                .then(x.cmp(&y))
        });
        let mut due: Vec<usize> = self
            .items
            .iter()
            .filter(|it| {
                it.live() && !it.flagged && it.kind == Kind::Commitment && it.time_cue.map_or(false, |t| t <= now)
            })
            .map(|it| it.id)
            .collect();
        due.sort_by_key(|&i| (self.items[i].last_reviewed.unwrap_or(self.items[i].created), i));
        a.extend(due);
        a.truncate(p.idle_b / 3);
        for &i in &a {
            taken[i] = true;
        }

        // Stage B: marked elements not taken in A.
        // ASSUMED: "marked" is tested when the pass runs; nothing is stored,
        // so a mark that no longer holds by then is dropped.
        let mut b: Vec<usize> =
            (0..self.items.len()).filter(|&i| self.items[i].live() && !taken[i] && self.is_marked(i)).collect();
        b.truncate(p.idle_b / 6);
        for &i in &b {
            taken[i] = true;
        }

        // Stage C: every other live element. Half, and the odd place, by
        // strength times the time since it was last attended or reviewed;
        // half by oldest review. `created` stands in where either is empty.
        // ASSUMED: "every other" means not taken by A or B in this pass, so
        // a flagged or marked element that did not fit there can be picked
        // here.
        // ASSUMED: "the remainder" of the budget is what A and B left
        // unused, not IDLE_B less their two full shares (C9).
        let budget = p.idle_b.saturating_sub(a.len() + b.len());
        let by_score = budget.div_ceil(2);
        let since = |it: &Item| {
            let last = it.attended_or_created().max(it.last_reviewed.unwrap_or(it.created));
            f64::from(now.saturating_sub(last))
        };
        let mut pool: Vec<usize> = self.items.iter().filter(|it| it.live() && !taken[it.id]).map(|it| it.id).collect();
        pool.sort_by(|&x, &y| {
            let sx = self.items[x].strength * since(&self.items[x]);
            let sy = self.items[y].strength * since(&self.items[y]);
            sy.partial_cmp(&sx).unwrap_or(std::cmp::Ordering::Equal).then(x.cmp(&y))
        });
        let c1: Vec<usize> = pool.iter().copied().take(by_score).collect();
        for &i in &c1 {
            taken[i] = true;
        }
        let mut rest: Vec<usize> = pool.into_iter().filter(|&i| !taken[i]).collect();
        rest.sort_by_key(|&i| (self.items[i].last_reviewed.unwrap_or(self.items[i].created), i));
        let c2: Vec<usize> = rest.into_iter().take(budget - c1.len()).collect();

        let plan: Vec<(usize, Stage)> = a
            .iter()
            .map(|&i| (i, Stage::A))
            .chain(b.iter().map(|&i| (i, Stage::B)))
            .chain(c1.iter().map(|&i| (i, Stage::C)))
            .chain(c2.iter().map(|&i| (i, Stage::C)))
            .collect();

        for (i, stage) in plan {
            let out = review(&self.items[i], stage);
            let it = &mut self.items[i];
            let not_yet_due = it.kind == Kind::Commitment && it.time_cue.map_or(false, |t| t > now);
            let (s, wants_standing) = match out {
                IdleOutcome::Attended(s) => (share(s), false),
                IdleOutcome::AttendedStanding(s) => (share(s), true),
                IdleOutcome::Standing => (0.0, true),
                IdleOutcome::Nothing => (0.0, false),
            };
            let keep_standing = wants_standing && stage == Stage::A && !not_yet_due;
            if s > 0.0 {
                // Row 1, attended: what attention adds (section 7) with the
                // element's share of the pass's thinking and `e = 0`. It is
                // applied as each review returns: no review reads another
                // element, so this is the same as at the end of the pass.
                // `s_mean` is not changed by the pass.
                // ASSUMED: a review has no cue and no context, so no tie
                // gains; `recent_from` is not set (section 11 names
                // `last_attended` only, and a review is no showing); the
                // review is the topic's last attention (that is read from
                // `last_attended`) and gives no rescue pull, which needs an
                // occasion in a turn.
                let fall = s.min(it.prune_weight).max(0.0);
                it.prune_weight -= fall;
                it.strength += s;
                it.unanswered = 0;
                it.miss_run = 0;
                it.open_window();
                it.last_attended = Some(now);
                it.flagged = false;
                if it.state == State::Standing && !keep_standing {
                    it.state = State::Active;
                }
                // Section 8: the gain enters its average at once as one
                // value, and the element is settled at once.
                it.gain.enter(s, p.x);
                it.settle(p.x);
            }
            if keep_standing {
                // Row 2. The cooling-off lease is cleared with the flag, or
                // the standing concern would end when the lease does.
                it.state = State::Standing;
                it.lease_until = 0;
                it.lease_cue = None;
                it.flagged = false;
            } else if s <= 0.0 && it.flagged && it.state != State::Standing {
                // Row 3: not attended, flagged and not standing: the one
                // nudge per cooling off.
                // ASSUMED: leaving a stage B element "changes neither its
                // prune_weight nor its strength" (section 11), so a flagged
                // element reviewed in stage B and not attended is not nudged
                // there and keeps its flag for stage A of a later pass.
                if stage != Stage::B {
                    it.prune_weight += p.a_idle / (1.0 + it.strength);
                    // An idle nudge is followed at once by settling the
                    // element, so a later fade call does not undo attention
                    // from before the nudge on top of it.
                    it.settle(p.x);
                    it.flagged = false;
                    rep.nudged.push(i);
                }
            }
            if stage == Stage::B {
                it.v_for = 0;
                it.v_against = 0;
            }
            it.last_reviewed = Some(now);
        }
        rep.a = a;
        rep.b = b;
        rep.c_score = c1;
        rep.c_cursor = c2;

        rep.pruned = self.stage_d();
        rep
    }
}

#[cfg(test)]
mod tests;
