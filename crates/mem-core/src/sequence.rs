// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The order of operations in a round, and the records of sessions, turns
//! and rounds (SPEC.md sections 5.8 and 20.1; section 22.1, rule 9).
//!
//! [`Engine`] applies each thing a harness or a model asks for as its own
//! transaction, in the order section 20.1 gives: open the turn, the prompt
//! point, then each action, response, fade call, rating, report and other
//! memory command as it happens, then the turn close and, after the round's
//! last turn, the round close. It holds no state of its own: everything is
//! read from the store each time.

use crate::Env;
use crate::attribution::{attribute_turn, step_of_reply, take_turn_report};
use crate::context::{PointMeaning, prepare_point};
use crate::fade::{FadeOutcome, fade_in_turn};
use crate::frames::{answers_frame, idle_due_frame, pattern_line, rate_frame};
use crate::offer::{PointInput, PointOutcome, confirm_shown, is_held, make_point};
use crate::pruning::all_element_nodes;
use crate::query::{LookOutcome, look_element};
use crate::records::Origin;
use crate::responses::{FileCheck, ResponseInput, apply_response};
use crate::round_close::{RoundOutcome, close_round};
use crate::rows;
use crate::scopes::{self, Held, Named};
use crate::transaction::{self, IdPool};
use crate::turn_close::{CloseInput, CloseOutcome, close_turn};
use crate::versions::{WriteInput, WriteOutcome, apply_write, prepare_write};
use crate::view::ViewTxn;
use crate::{lookback, notice};
use mem_types::{
    ActionArg, ActionRecord, AttentionReport, CommandId, CommandRecord, ElementId, ElementState,
    ErrorCode, IdKind, IdRef, MemError, MemResult, NodeId, OccasionId, PassId, PointId, PointKind,
    Rating, RequestId, RoundId, RoundRow, ScopeId, ScopeRow, SessionId, SessionRow, StackEntry,
    Store, TurnNo, TurnRow, Txn, View, WallMs,
};
use std::collections::BTreeMap;

/// Who made a call: the number of the reply, as counted in the transcript,
/// and the harness's call id where it has one (section 11).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallRef {
    /// The number of the reply that made the call.
    pub reply: Option<u64>,
    /// The harness's call id.
    pub call_id: Option<String>,
    /// The client's request id, for the command log.
    pub request: RequestId,
}

impl CallRef {
    /// A call made by this reply.
    pub fn reply(reply: u64) -> Self {
        CallRef {
            reply: Some(reply),
            ..CallRef::default()
        }
    }
}

/// What a turn is opened with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenTurn {
    /// The input text.
    pub input_text: String,
    /// The harness's id of the input.
    pub input_id: Option<String>,
    /// The number of the first reply of the turn, as counted in the
    /// transcript; 1 when not given.
    pub first_reply: Option<u64>,
    /// Wall time of the request. Read only to close abandoned turns.
    pub wall: WallMs,
    /// The session's working folder.
    pub working_folder: Option<String>,
    /// Whether the turn is opened by a `T_CALLS` cut: the same input goes
    /// on.
    pub cut: bool,
    /// The stack the client names for the turn (section 31.2): the names
    /// of `MEM_SCOPES`, of `stack_by_agent` and of the project's default
    /// stack, in that order. With none the session keeps the seat it has;
    /// a new session sits in the root.
    pub stack: Option<Vec<Named>>,
    /// Whether the turn is opened at a prompt: an input of the user's the
    /// client announces. A stack the session asked for with `scope use` is
    /// taken at its next prompt and at no other opening of a turn: not at
    /// a cut, and not where a command opens one (section 31.2).
    pub prompt: bool,
}

/// One answer to judge with `mem amend` (section 14.1).
#[derive(Clone, Copy, Debug)]
pub struct Amending<'a> {
    /// The element.
    pub id: ElementId,
    /// The turn of the answer, where one is named.
    pub of_turn: Option<TurnNo>,
    /// What was done about it, or why it had no bearing.
    pub note: Option<&'a str>,
    /// With `not_applicable`: an example of work it would bear on.
    pub when: Option<&'a str>,
}

/// How an element stands answered (section 12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NaRun {
    /// The element, by its current version.
    pub id: ElementId,
    /// Answers of `not_applicable` or `note` one after the other.
    pub run: u64,
    /// Whether its answer in the open turn gave it no rest.
    pub unrested: bool,
    /// Its kind.
    pub kind: mem_types::ElementKind,
    /// Whether its answer in the open turn does not fit its kind.
    pub misfit: bool,
    /// What the run stood at when the element was last faded, where it
    /// has been.
    pub faded: Option<u64>,
}

/// What opening a turn did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opened {
    /// The new turn.
    pub turn: TurnNo,
    /// Its round.
    pub round: RoundId,
    /// The close of the turn the session still had open, if it had one.
    pub closed_before: Option<CloseOutcome>,
    /// The close of a round of the session left unrated, if there was one.
    pub round_closed_before: Option<RoundOutcome>,
    /// The names of the stack that were left out, each with why (section
    /// 31.2). The hook log says so; nothing fails.
    pub left_out: Vec<String>,
}

/// A point as the client prints it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointShown {
    /// What the point did.
    pub outcome: PointOutcome,
    /// The frames to print, in order: the offered list, then the rating
    /// question on the round's last turn, then the line for an idle pass
    /// that is due.
    pub frames: Vec<String>,
}

/// What an action point gave, with the cut made before it, if one was.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Acted {
    /// The turn the action is in: a new one after a `T_CALLS` cut.
    pub turn: TurnNo,
    /// The action's index in that turn.
    pub index: u32,
    /// The prompt point of the turn a cut opened.
    pub cut_prompt: Option<PointShown>,
    /// The action point.
    pub point: PointShown,
}

/// What a turn close gave, with the round close that followed at once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Closed {
    /// The turn close.
    pub turn: CloseOutcome,
    /// The round close, where a rating was held and the round was complete.
    pub round: Option<RoundOutcome>,
}

/// The engine over one store: every operation of section 20.1, each as its
/// own transaction.
#[derive(Clone, Copy)]
pub struct Engine<'a> {
    /// The store.
    pub store: &'a dyn Store,
    /// The chosen values, the meaning component and the word rules.
    pub env: Env<'a>,
    /// The seat of a command given outside any session.
    outside: ScopeId,
    /// Whether every element of the store is shown (section 31.3).
    all: bool,
}

fn no_element() -> MemError {
    MemError::refused(ErrorCode::BadArgument, "no element was named")
}

fn no_session() -> MemError {
    MemError::refused(ErrorCode::NoSession, "the session has no open turn")
}

/// The open turn of a session.
fn open_turn_row(txn: &dyn Txn, session: &SessionId) -> MemResult<TurnRow> {
    let row = txn.session(session)?.ok_or_else(no_session)?;
    let number = row.open_turn.ok_or_else(no_session)?;
    txn.turn(number)?
        .filter(|turn| turn.open)
        .ok_or_else(no_session)
}

/// Writes one entry of the command log (section 21).
#[allow(clippy::too_many_arguments)] // The fields of the record.
fn log_command(
    txn: &mut dyn Txn,
    ids: &mut IdPool<'_>,
    session: Option<&SessionId>,
    turn: Option<TurnNo>,
    pass: Option<PassId>,
    call: &CallRef,
    op: &str,
    action: bool,
    names: Vec<NodeId>,
    seq_read: u64,
) -> MemResult<()> {
    let id = CommandId(ids.take(IdKind::Command)?);
    log_command_as(
        txn, id, session, turn, pass, call, op, action, names, seq_read,
    )
}

/// Writes the entry of a command whose id was taken beforehand.
#[allow(clippy::too_many_arguments)] // The fields of the record.
fn log_command_as(
    txn: &mut dyn Txn,
    id: CommandId,
    session: Option<&SessionId>,
    turn: Option<TurnNo>,
    pass: Option<PassId>,
    call: &CallRef,
    op: &str,
    action: bool,
    names: Vec<NodeId>,
    seq_read: u64,
) -> MemResult<()> {
    txn.put_command(&CommandRecord {
        seat: rows::seat(txn),
        id,
        request: call.request.clone(),
        session: session.cloned(),
        turn,
        pass,
        reply: call.reply,
        call_id: call.call_id.clone(),
        op: op.to_owned(),
        action,
        names,
        ended: Vec::new(),
        seq_read,
    })?;
    Ok(())
}

/// Writes the entry of a command of a turn that ends elements it does not
/// name: a merge, which operates on the element kept (section 32.4).
#[allow(clippy::too_many_arguments)] // The fields of the record.
fn log_ending(
    txn: &mut dyn Txn,
    ids: &mut IdPool<'_>,
    session: Option<&SessionId>,
    turn: TurnNo,
    call: &CallRef,
    op: &str,
    names: Vec<NodeId>,
    ended: Vec<NodeId>,
    seq_read: u64,
) -> MemResult<()> {
    txn.put_command(&CommandRecord {
        seat: rows::seat(txn),
        id: CommandId(ids.take(IdKind::Command)?),
        request: call.request.clone(),
        session: session.cloned(),
        turn: Some(turn),
        pass: None,
        reply: call.reply,
        call_id: call.call_id.clone(),
        op: op.to_owned(),
        action: false,
        names,
        ended,
        seq_read,
    })?;
    Ok(())
}

/// Whose view a transaction reads and writes through (section 31.2).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Who<'s> {
    /// The session's.
    Session(&'s SessionId),
    /// The session's, or with no session that of a command of the user's
    /// given outside any: the engine's own seat, held to no mode.
    Maybe(Option<&'s SessionId>),
    /// That of the session the turn belongs to.
    Turn(TurnNo),
    /// That of the session the point was made for.
    Point(PointId),
    /// That of the open idle pass where the pass is the caller's own; with
    /// none open, or one that is another session's, as `Maybe`. A pass has
    /// the view of the session that began it (section 31.6) and lends it to
    /// no other session's commands.
    InPass(Option<&'s SessionId>),
    /// That of the open idle pass, whoever calls: for what is done to the
    /// pass itself. With none open, as `Maybe`.
    Pass(Option<&'s SessionId>),
    /// A seat given outright, with the stack that holds it.
    Seat(ScopeId, &'s [StackEntry]),
}

impl<'a> Engine<'a> {
    /// An engine over a store.
    pub fn new(store: &'a dyn Store, env: Env<'a>) -> Self {
        Engine {
            store,
            env,
            outside: ScopeId::ROOT,
            all: false,
        }
    }

    /// The same engine showing every element of the store: the `all` of
    /// `look`, `list` and `search` (section 31.3). An element outside the
    /// view is marked with its scope, and is read and nothing more.
    pub fn showing_all(&self) -> Engine<'a> {
        Engine {
            store: self.store,
            env: self.env,
            outside: self.outside,
            all: true,
        }
    }

    /// The same engine for a command of the user's given outside any
    /// session, seated where the command says (section 31.2).
    pub fn seated(&self, seat: ScopeId) -> Engine<'a> {
        Engine {
            store: self.store,
            env: self.env,
            outside: seat,
            all: self.all,
        }
    }

    /// The seat a command given outside any session is read in.
    pub fn outside(&self) -> ScopeId {
        self.outside
    }

    /// The scope with a name, or the refusal `unknown_scope`. `global` and
    /// a project's scope are made the first time they are named.
    pub fn scope_named(&self, name: &str) -> MemResult<ScopeRow> {
        let found = self.read(|txn| Ok(scopes::Scopes::read(txn)?.named(name).cloned()))?;
        match found {
            Some(row) => Ok(row),
            None => self
                .run(|txn, _| scopes::ensure(txn, self.env.config, name))?
                .ok_or_else(|| {
                    MemError::refused(
                        ErrorCode::UnknownScope,
                        format!("the store has no scope named {name:?}"),
                    )
                }),
        }
    }

    /// The view a transaction is read through; nothing where the store is
    /// read as it stands (section 31.12, rule 21).
    fn view_for(&self, txn: &dyn Txn, who: Who<'_>) -> MemResult<Option<View>> {
        Ok(self.view_of(txn, who)?.map(|mut view| {
            view.all = self.all;
            view
        }))
    }

    fn view_of(&self, txn: &dyn Txn, who: Who<'_>) -> MemResult<Option<View>> {
        let of_session = |session: Option<&SessionId>| -> MemResult<Option<View>> {
            let row = match session {
                Some(session) => txn.session(session)?,
                None => None,
            };
            match row {
                Some(row) => scopes::view_of(txn, &self.env, row.seat, Held::ByStack(&row.stack)),
                None => scopes::view_of(txn, &self.env, self.outside, Held::Free),
            }
        };
        let of_pass = |pass: &mem_types::PassRow| -> MemResult<Option<View>> {
            let stack = match &pass.session {
                Some(session) => txn.session(session)?.map(|row| row.stack),
                None => None,
            };
            match &stack {
                Some(stack) => scopes::view_of(txn, &self.env, pass.seat, Held::ByStack(stack)),
                None => scopes::view_of(txn, &self.env, pass.seat, Held::Free),
            }
        };
        match who {
            Who::Session(session) => of_session(Some(session)),
            Who::Maybe(session) => of_session(session),
            Who::Turn(turn) => {
                let session = txn.turn(turn)?.map(|row| row.session);
                of_session(session.as_ref())
            }
            Who::Point(point) => {
                let session = match txn.point(point)? {
                    Some(point) => txn.turn(point.turn)?.map(|row| row.session),
                    None => None,
                };
                of_session(session.as_ref())
            }
            Who::InPass(session) => match txn.open_pass()? {
                Some(pass) if pass.session.as_ref() == session => of_pass(&pass),
                _ => of_session(session),
            },
            Who::Pass(session) => match txn.open_pass()? {
                Some(pass) => of_pass(&pass),
                None => of_session(session),
            },
            Who::Seat(seat, stack) => scopes::view_of(txn, &self.env, seat, Held::ByStack(stack)),
        }
    }

    /// Runs one operation as one transaction, read and written through the
    /// view of whoever it is for.
    pub(crate) fn run_as<T>(
        &self,
        who: Who<'_>,
        mut work: impl FnMut(&mut dyn Txn, &mut IdPool<'_>) -> MemResult<T>,
    ) -> MemResult<T> {
        let mut ids = IdPool::new(self.store);
        transaction::run(self.store, self.env.config, &mut ids, |txn, ids| match self
            .view_for(txn, who)?
        {
            Some(view) => work(&mut ViewTxn::new(txn, view), ids),
            None => work(txn, ids),
        })
    }

    /// Reads, through the view of whoever it is for, without changing
    /// anything.
    pub(crate) fn read_as<T>(
        &self,
        who: Who<'_>,
        work: impl FnOnce(&dyn Txn) -> MemResult<T>,
    ) -> MemResult<T> {
        let mut txn = self.store.begin_read()?;
        let result = match self.view_for(txn.as_ref(), who) {
            Ok(Some(view)) => work(&ViewTxn::new(txn.as_mut(), view)),
            Ok(None) => work(txn.as_ref()),
            Err(error) => Err(error),
        };
        let _ = txn.roll_back();
        result
    }

    fn run<T>(
        &self,
        work: impl FnMut(&mut dyn Txn, &mut IdPool<'_>) -> MemResult<T>,
    ) -> MemResult<T> {
        let mut ids = IdPool::new(self.store);
        transaction::run(self.store, self.env.config, &mut ids, work)
    }

    /// Reads without changing anything.
    fn read<T>(&self, work: impl FnOnce(&dyn Txn) -> MemResult<T>) -> MemResult<T> {
        let txn = self.store.begin_read()?;
        let result = work(txn.as_ref());
        let _ = txn.roll_back();
        result
    }

    /// What a point reads of meaning for a turn, from what the store holds
    /// of it; prepared before the point's transaction (section 22.1, rule
    /// 5).
    fn meaning_of(&self, turn: TurnNo) -> MemResult<PointMeaning> {
        let (input_text, actions) = self.read(|txn| {
            let row = txn.turn(turn)?.ok_or_else(no_session)?;
            Ok((row.input_text, txn.actions_of_turn(turn)?))
        })?;
        Ok(prepare_point(&self.env, &input_text, &actions))
    }

    /// Closes every turn its session abandoned: open, with no request from
    /// its session for `STALE_AFTER` of wall time (section 22.1, rule 9).
    /// Every session silent that long is then ended: its open round closes
    /// with the rating missing. Gives the turns closed.
    pub fn close_abandoned(&self, wall: WallMs) -> MemResult<Vec<TurnNo>> {
        let stale_after = self.env.config.stale_after;
        let silent = |last: WallMs| wall.0.saturating_sub(last.0) >= stale_after;
        let stale: Vec<TurnNo> = self.read(|txn| {
            let mut stale = Vec::new();
            for turn in txn.open_turns()? {
                let last = txn
                    .session(&turn.session)?
                    .map_or(WallMs(0), |session| session.last_request);
                if silent(last) {
                    stale.push(turn.number);
                }
            }
            Ok(stale)
        })?;
        for turn in &stale {
            self.close_turn_number(*turn, true, false, BTreeMap::new())?;
        }
        let gone: Vec<SessionId> = self.read(|txn| {
            Ok(txn
                .sessions()?
                .into_iter()
                .filter(|row| !row.ended && row.open_round.is_some() && silent(row.last_request))
                .map(|row| row.id)
                .collect())
        })?;
        for session in &gone {
            self.finish_session(session)?;
        }
        Ok(stale)
    }

    /// Opens a turn (section 20.1, step 1). A turn the session still has
    /// open is closed first. A round of the session left unrated is closed
    /// first, as its own transaction. The turn takes its number; the
    /// session's turn count goes up by 1; leases that end at this round,
    /// and rests that have run out, end; the input text is stored.
    pub fn open_turn(&self, session: &SessionId, input: &OpenTurn) -> MemResult<Opened> {
        let config = self.env.config;
        let mut opened = Opened::default();
        let before = self.read(|txn| Ok(txn.session(session)?))?;
        // The same input goes on when a long run is cut, and when the
        // harness opens a turn under the id of the input before: a
        // notice of its own, or a message sent while the model works.
        let last_turn = before.as_ref().and_then(|row| row.last_turn);
        let same_input = input.cut
            || match (&input.input_id, last_turn) {
                (Some(id), Some(last)) => self.read(|txn| {
                    Ok(txn
                        .turn(last)?
                        .is_some_and(|turn| turn.input_id.as_ref() == Some(id)))
                })?,
                _ => false,
            };
        if let Some(open) = before.as_ref().and_then(|row| row.open_turn) {
            // The user spoke before the model had finished (section 32.1).
            let closed = self.close_turn_number(open, false, !same_input, BTreeMap::new())?;
            opened.closed_before = Some(closed.turn);
            opened.round_closed_before = closed.round;
        }
        // A complete round still open was not rated: it closes now, unless
        // the same input goes on. The rating was asked for "before you
        // finish", and the work on that input is not finished.
        let unrated = self.read(|txn| {
            let Some(row) = txn.session(session)? else {
                return Ok(None);
            };
            if same_input {
                return Ok(None);
            }
            let Some(round) = row.open_round else {
                return Ok(None);
            };
            Ok(txn
                .round(round)?
                .filter(|round| !round.closed && round.counted() >= config.n_round))
        })?;
        if let Some(round) = unrated {
            opened.round_closed_before = Some(self.run_as(Who::Session(session), |txn, _| {
                close_round(txn, &self.env, round.id, None)
            })?);
        }
        // The stack is read at the prompt point and holds for the turn
        // (section 31.2). One given by the session's own `scope use` comes
        // before the one the client sends, and holds for the session; with
        // neither the session keeps the seat it has.
        let next = before
            .as_ref()
            .and_then(|row| row.next_stack.clone())
            .filter(|_| input.prompt && !same_input);
        let took_own = next.is_some();
        let keeps_own = took_own || before.as_ref().is_some_and(|row| row.own_stack);
        let asked: Option<Vec<Named>> = match next {
            Some(next) => Some(self.read(|txn| {
                let scopes = scopes::Scopes::read(txn)?;
                Ok(next
                    .iter()
                    .map(|entry| Named {
                        name: scopes.name_of(entry.scope),
                        mode: entry.mode,
                    })
                    .collect())
            })?),
            None if same_input || keeps_own => None,
            None => input.stack.clone(),
        };
        let seating = match &asked {
            Some(names) => self.run(|txn, _| scopes::seat_of(txn, config, names))?,
            None => scopes::Seating {
                seat: before.as_ref().map_or(ScopeId::ROOT, |row| row.seat),
                stack: before
                    .as_ref()
                    .map(|row| row.stack.clone())
                    .unwrap_or_default(),
                left_out: Vec::new(),
            },
        };
        opened.left_out.clone_from(&seating.left_out);
        // What a round measured is applied in the seat it was measured in:
        // a round still open when the seat changes closes first, unrated.
        if let Some(row) = &before
            && row.seat != seating.seat
            && opened.round_closed_before.is_none()
            && let Some(round) = row.open_round
            && self.read(|txn| Ok(txn.round(round)?.is_some_and(|round| !round.closed)))?
        {
            opened.round_closed_before = Some(self.run_as(Who::Session(session), |txn, _| {
                close_round(txn, &self.env, round, None)
            })?);
        }
        let (turn, round) = self.run_as(Who::Seat(seating.seat, &seating.stack), |txn, ids| {
            let number = TurnNo(ids.take(IdKind::Turn)?);
            let wide = rows::store_wide(txn, config)?;
            let now = wide.now();
            let mut row = txn.session(session)?.unwrap_or_else(|| SessionRow {
                id: session.clone(),
                ..SessionRow::default()
            });
            row.ended = false;
            row.seat = seating.seat;
            row.stack.clone_from(&seating.stack);
            // One not taken yet waits for the session's next prompt.
            if took_own {
                row.next_stack = None;
            }
            row.own_stack = keeps_own;
            row.turn_count = row.turn_count.saturating_add(1);
            row.open_turn = Some(number);
            row.last_turn = Some(number);
            row.last_request = input.wall;
            if input.working_folder.is_some() {
                row.working_folder = input.working_folder.clone();
            }
            let mut round = match row.open_round {
                Some(id) => txn.round(id)?.filter(|round| !round.closed),
                None => None,
            }
            .map_or_else(
                || -> MemResult<RoundRow> {
                    Ok(RoundRow {
                        id: RoundId(ids.take(IdKind::Round)?),
                        session: session.clone(),
                        worked: Some(0),
                        ..RoundRow::default()
                    })
                },
                Ok,
            )?;
            // A notice, or a turn a command opened after the input's own
            // turn had closed, carries no words of the user's.
            let unspoken = (!input.prompt && !input.cut)
                || notice::is_notice(&input.input_text, &config.notice_prefixes);
            round.turns.push(number);
            // A turn the user opened counts toward the round at once; one
            // a notice opened counts from its first action (section 14).
            if !unspoken && let Some(worked) = round.worked.as_mut() {
                *worked = worked.saturating_add(1);
            }
            row.open_round = Some(round.id);
            txn.put_round(&round)?;
            txn.put_turn(&TurnRow {
                number,
                session: session.clone(),
                round: round.id,
                input_id: input.input_id.clone(),
                segment: 1,
                input_text: input.input_text.clone(),
                open: true,
                first_reply: input.first_reply,
                seat: seating.seat,
                unspoken,
                worked: !unspoken,
                went_on: same_input,
                ..TurnRow::default()
            })?;
            // Leases that end at this round end; a `standing` element that
            // was leased is `active` when the lease ends (section 12).
            for mut node in all_element_nodes(txn)? {
                if node.state == ElementState::Leased
                    && node.lease_until.is_some_and(|until| until <= now)
                {
                    node.state = ElementState::Active;
                    node.lease_until = None;
                    node.lease_trigger = None;
                    node.lease_c = None;
                    txn.put_element_node(&node)?;
                }
            }
            // A rest is counted in inputs that brought work. A turn on the
            // input the session already had puts every rest forward by
            // one, and so does a turn that follows one a notice opened and
            // that made no action: nothing was weighed there, and it used
            // up none of the rest. On a new input otherwise, the rests
            // that have run out end.
            // A turn that went on with the input before it was made up
            // for at its own opening, and is not made up for twice.
            let idle_before = match last_turn {
                Some(last) => txn
                    .turn(last)?
                    .is_some_and(|turn| turn.unspoken && turn.action_count == 0 && !turn.went_on),
                None => false,
            };
            let forward = u64::from(same_input) + u64::from(idle_before);
            for mut rest in txn.rests_of_session(session)? {
                if forward > 0 {
                    rest.rest_until = rest.rest_until.saturating_add(forward);
                    txn.put_rest(&rest)?;
                } else if row.turn_count >= rest.rest_until {
                    txn.delete_rest(rest.node, session)?;
                }
            }
            txn.put_session(&row)?;
            Ok((number, round.id))
        })?;
        opened.turn = turn;
        opened.round = round;
        Ok(opened)
    }

    /// Computes a point of a turn (section 20.1, step 2), with the rating
    /// question on the round's last turn and the line for an idle pass that
    /// is due, both at the point the turn's work opens at: the prompt point
    /// of a turn the user opened, and the first action of one a notice
    /// opened, which is held until then (section 9.1).
    fn point(
        &self,
        turn: TurnNo,
        kind: PointKind,
        action: Option<&ActionRecord>,
        responded: Option<NodeId>,
        reply: Option<u64>,
        with: Option<PointId>,
    ) -> MemResult<PointShown> {
        let meaning = self.meaning_of(turn)?;
        let config = self.env.config;
        self.run_as(Who::Turn(turn), |txn, ids| {
            let outcome = make_point(
                txn,
                &self.env,
                ids,
                &PointInput {
                    turn,
                    kind,
                    action,
                    responded,
                    reply,
                    with,
                    meaning: &meaning,
                    input_ref: None,
                    model: None,
                },
            )?;
            let mut frames: Vec<String> = outcome.frame.clone().into_iter().collect();
            let row = txn.turn(turn)?.ok_or_else(no_session)?;
            let opening = match kind {
                PointKind::Prompt => !is_held(&row),
                // By the action's own place in the turn, which no other
                // call made with it can change.
                PointKind::Action => row.unspoken && action.is_some_and(|action| action.index == 1),
                PointKind::Response => false,
            };
            if opening {
                let round_row = txn.round(row.round)?;
                let last_of_round = round_row
                    .as_ref()
                    .is_some_and(|round| round.counted() >= config.n_round);
                let mut session = txn.session(&row.session)?;
                let heard = session.as_ref().map(|held| held.heard).unwrap_or_default();
                // What the session has been asked in full already is asked
                // again in its short form (sections 14 and 14.1): the
                // question stands until it is answered, and neither a turn
                // opened on the same input nor a later round needs a
                // second reading of it.
                let rate_again =
                    heard.rate || round_row.as_ref().is_some_and(|round| round.rate_asked);
                let answers_again =
                    heard.look || round_row.as_ref().is_some_and(|round| round.answers_asked);
                // Whether the warning of a pattern was printed for this
                // round already.
                let warned_before = round_row.as_ref().is_some_and(|round| round.answers_asked);
                let mut answers_shown = false;
                if last_of_round {
                    // Before the question, the answers of the round the
                    // memory has reason to doubt (section 14.1).
                    if let Some(session) = &session {
                        let found = lookback::doubts(txn, &self.env, session)?;
                        if !found.is_empty() {
                            let most = usize::try_from(config.look_back).unwrap_or(usize::MAX);
                            let lines: Vec<String> =
                                found.iter().take(most).map(lookback::Doubt::line).collect();
                            // The same elements cleared together time
                            // after time: one warning names them all.
                            let named = lookback::pattern_ids(&found);
                            let in_pattern = u32::try_from(named.len()).unwrap_or(u32::MAX);
                            // The warning is printed once, and again only
                            // where it names more than it did.
                            let warned_of = round_row.as_ref().map_or(0, |r| r.pattern_named);
                            let pattern = (!named.is_empty()
                                && (!warned_before || in_pattern > warned_of))
                                .then(|| pattern_line(&named, config.na_fade));
                            frames.push(answers_frame(
                                &lines,
                                found.len() - lines.len(),
                                pattern,
                                answers_again,
                            ));
                            answers_shown = true;
                            lookback::mark_warned(txn, &found, lines.len())?;
                            let listed = u32::try_from(lines.len()).unwrap_or(u32::MAX);
                            if let Some(mut round) = txn.round(row.round)?
                                && (listed > round.answers_listed
                                    || in_pattern > round.pattern_named)
                            {
                                round.answers_listed = round.answers_listed.max(listed);
                                round.pattern_named = round.pattern_named.max(in_pattern);
                                txn.put_round(&round)?;
                            }
                        }
                    }
                    frames.push(rate_frame(rate_again));
                    if let Some(mut round) = txn.round(row.round)?
                        && (!round.rate_asked || (answers_shown && !round.answers_asked))
                    {
                        round.rate_asked = true;
                        round.answers_asked |= answers_shown;
                        txn.put_round(&round)?;
                    }
                }
                // What the point carries in full is kept with it: the
                // session has read it once the point is confirmed shown
                // (section 9.4), and not before.
                let rate_full = last_of_round && !rate_again;
                let look_full = answers_shown && !answers_again;
                if (rate_full || look_full)
                    && let Some(mut record) = txn.point(outcome.point)?
                {
                    record.rate_full = rate_full;
                    record.look_full = look_full;
                    txn.put_point(&record)?;
                }
                // That an idle pass is due is said once in a round.
                if let Some(session) = session.as_mut()
                    && session.idle_told != Some(row.round)
                    && crate::idle::due(txn, &self.env, Some(&row.session))?
                {
                    frames.push(idle_due_frame());
                    session.idle_told = Some(row.round);
                    txn.put_session(session)?;
                }
            }
            Ok(PointShown { outcome, frames })
        })
    }

    /// The prompt point of a turn (section 20.1, step 2).
    pub fn prompt_point(&self, turn: TurnNo) -> MemResult<PointShown> {
        self.point(turn, PointKind::Prompt, None, None, None, None)
    }

    /// Confirms that the client printed the lines of a point (section 9.4).
    pub fn shown(&self, point: PointId) -> MemResult<()> {
        self.run_as(Who::Point(point), |txn, _| confirm_shown(txn, point))
    }

    /// Takes in an attention report for the session's open turn (section
    /// 11): elements come into hand.
    pub fn report(&self, session: &SessionId, report: &AttentionReport) -> MemResult<()> {
        self.run_as(Who::Session(session), |txn, ids| {
            let mut turn = open_turn_row(txn, session)?;
            take_turn_report(txn, &self.env, ids, &mut turn, report)?;
            txn.put_turn(&turn)?;
            Ok(())
        })
    }

    /// An action of the model (section 20.1, step 3): the action point
    /// before it. When the action would be the turn's `T_CALLS + 1`th, the
    /// turn is closed and a new one is opened with the same input text; the
    /// new turn's prompt point is computed, and then the action point.
    pub fn act(
        &self,
        session: &SessionId,
        name: &str,
        args: &[(String, String)],
        call: &CallRef,
    ) -> MemResult<Acted> {
        let config = self.env.config;
        let mut turn = self.read(|txn| open_turn_row(txn, session))?;
        let mut cut_prompt = None;
        if u64::from(turn.action_count) >= config.t_calls {
            let cut = OpenTurn {
                input_text: turn.input_text.clone(),
                input_id: turn.input_id.clone(),
                first_reply: call.reply,
                wall: self
                    .read(|txn| Ok(txn.session(session)?))?
                    .map(|row| row.last_request)
                    .unwrap_or_default(),
                working_folder: None,
                cut: true,
                stack: None,
                prompt: false,
            };
            let segment = turn.segment.saturating_add(1);
            let opened = self.open_turn(session, &cut)?;
            self.run(|txn, _| {
                let mut row = txn.turn(opened.turn)?.ok_or_else(no_session)?;
                row.segment = segment;
                txn.put_turn(&row)?;
                Ok(())
            })?;
            // Its prompt point is made for the reply that made the call:
            // no call of that reply drops what it offers before it is
            // confirmed (section 9.4).
            cut_prompt =
                Some(self.point(opened.turn, PointKind::Prompt, None, None, call.reply, None)?);
            turn = self.read(|txn| open_turn_row(txn, session))?;
        }
        let number = turn.number;
        let action = self.run_as(Who::Session(session), |txn, ids| {
            let mut row = txn.turn(number)?.ok_or_else(no_session)?;
            row.action_count = row.action_count.saturating_add(1);
            // The first action of a turn a notice opened: from here it
            // counts toward its round (section 14).
            if !row.worked {
                row.worked = true;
                if let Some(mut round) = txn.round(row.round)?
                    && let Some(worked) = round.worked
                {
                    round.worked = Some(worked.saturating_add(1));
                    txn.put_round(&round)?;
                }
            }
            let action = ActionRecord {
                failed: false,
                turn: number,
                index: row.action_count,
                name: name.to_owned(),
                args: args
                    .iter()
                    .map(|(name, value)| ActionArg {
                        name: name.clone(),
                        value: value.clone(),
                    })
                    .collect(),
                reply: call.reply,
                call_id: call.call_id.clone(),
                point: None,
                acted: false,
            };
            txn.put_action(&action)?;
            txn.put_turn(&row)?;
            let seq = rows::store_wide(txn, config)?.seq;
            log_command(
                txn,
                ids,
                Some(session),
                Some(number),
                None,
                call,
                name,
                true,
                Vec::new(),
                seq,
            )?;
            Ok(action)
        })?;
        // The prompt point of a turn the run was just cut into is printed
        // with this one: its showings are not yet known to be unshown.
        let with = cut_prompt.as_ref().map(|shown| shown.outcome.point);
        let point = self.point(
            number,
            PointKind::Action,
            Some(&action),
            None,
            call.reply,
            with,
        )?;
        let id = point.outcome.point;
        self.run(|txn, _| {
            let mut stored = action.clone();
            stored.point = Some(id);
            txn.put_action(&stored)?;
            Ok(())
        })?;
        Ok(Acted {
            turn: number,
            index: action.index,
            cut_prompt,
            point,
        })
    }

    /// Notes that an action happened (`acted`).
    pub fn acted(&self, turn: TurnNo, index: u32, failed: bool) -> MemResult<()> {
        self.run_as(Who::Turn(turn), |txn, _| {
            for mut action in txn.actions_of_turn(turn)? {
                if action.index == index && !action.acted {
                    action.acted = true;
                    // What the harness reports of it (section 32.1).
                    action.failed = failed;
                    txn.put_action(&action)?;
                }
            }
            Ok(())
        })
    }

    /// Logs a memory command of the session's open turn that names these
    /// elements, and attributes again: the step that made it operates on
    /// them (section 11, way 1). A query, a pending read, a list and a
    /// rating name no element.
    pub fn command(
        &self,
        session: &SessionId,
        op: &str,
        names: &[NodeId],
        call: &CallRef,
    ) -> MemResult<()> {
        self.run_as(Who::Session(session), |txn, ids| {
            let mut turn = open_turn_row(txn, session)?;
            let seq = rows::store_wide(txn, self.env.config)?.seq;
            log_command(
                txn,
                ids,
                Some(session),
                Some(turn.number),
                None,
                call,
                op,
                false,
                names.to_vec(),
                seq,
            )?;
            attribute_turn(txn, &self.env, ids, &mut turn)?;
            txn.put_turn(&turn)?;
            Ok(())
        })
    }

    /// A response (section 20.1, step 3): its effect, the occasion
    /// released, then a response point.
    pub fn respond(
        &self,
        session: &SessionId,
        id: ElementId,
        input: &ResponseInput,
        call: &CallRef,
    ) -> MemResult<(OccasionId, PointShown)> {
        let (occasions, point) = self.respond_each(session, &[id], input, call)?;
        let occasion = occasions.first().copied().ok_or_else(no_element)?;
        Ok((occasion, point))
    }

    /// One response given to several elements in one command (section 12,
    /// "Several at once"): the effect on each, in the order named, all of
    /// them or none, then one response point. An element named twice is
    /// answered once. A refusal says which element it was about.
    pub fn respond_each(
        &self,
        session: &SessionId,
        elements: &[ElementId],
        input: &ResponseInput,
        call: &CallRef,
    ) -> MemResult<(Vec<OccasionId>, PointShown)> {
        let several = elements.len() > 1;
        let about = |id: ElementId, error: MemError| match error {
            MemError::Refused { code, message } if several => {
                MemError::refused(code, format!("{}: {message}", IdRef::Element(id)))
            }
            other => other,
        };
        let (occasions, turn, last) = self.run_as(Who::Session(session), |txn, ids| {
            let mut turn = open_turn_row(txn, session)?;
            let row = txn.session(session)?.ok_or_else(no_session)?;
            // Each element once, however often it is named.
            let mut named: Vec<(ElementId, NodeId)> = Vec::new();
            for id in elements {
                let (node, _) = rows::resolve_element(txn, *id).map_err(|e| about(*id, e))?;
                if !named.iter().any(|(_, held)| *held == node.node) {
                    named.push((*id, node.node));
                }
            }
            let mut given = input.clone();
            given.together = u32::try_from(named.len()).unwrap_or(u32::MAX);
            // The command's id is taken first: the answers it gives carry
            // it, so that those given by one response can be told.
            let command = CommandId(ids.take(IdKind::Command)?);
            given.call = Some(command);
            given.step = given
                .step
                .or_else(|| step_of_reply(turn.first_reply, call.reply));
            let mut nodes: Vec<NodeId> = Vec::new();
            let mut occasions = Vec::new();
            for (id, node) in named {
                let occasion = apply_response(txn, &self.env, ids, &turn, &row, node, &given)
                    .map_err(|e| about(id, e))?;
                occasions.push(occasion);
                nodes.push(node);
            }
            let last = nodes.last().copied().ok_or_else(no_element)?;
            let seq = rows::store_wide(txn, self.env.config)?.seq;
            log_command_as(
                txn,
                command,
                Some(session),
                Some(turn.number),
                None,
                call,
                "respond",
                false,
                nodes,
                seq,
            )?;
            attribute_turn(txn, &self.env, ids, &mut turn)?;
            txn.put_turn(&turn)?;
            Ok((occasions, turn.number, last))
        })?;
        let point = self.point(
            turn,
            PointKind::Response,
            None,
            Some(last),
            call.reply,
            None,
        )?;
        Ok((occasions, point))
    }

    /// `mem amend` (section 14.1): the model's judgment of answers it
    /// gave earlier in the round, one answer for all of them and a note
    /// for each, all of them or none. In an open turn the command is
    /// logged, so the thought of the step that made it counts on the
    /// elements.
    pub fn amend(
        &self,
        session: &SessionId,
        response: mem_types::Response,
        items: &[Amending<'_>],
        call: &CallRef,
    ) -> MemResult<Vec<(ElementId, lookback::Judgment)>> {
        // The meaning of each example is taken before the transaction: it
        // may wait on a configured server.
        let vectors: Vec<Option<mem_types::MeaningVector>> = items
            .iter()
            .map(|item| {
                item.when
                    .filter(|_| response == mem_types::Response::NotApplicable)
                    .and_then(|example| lookback::example_meaning(&self.env, example))
            })
            .collect();
        self.run_as(Who::Session(session), |txn, ids| {
            let row = txn.session(session)?.ok_or_else(no_session)?;
            let several = items.len() > 1;
            let mut judging = Vec::with_capacity(items.len());
            let mut nodes: Vec<NodeId> = Vec::new();
            for (item, vector) in items.iter().zip(&vectors) {
                let (node, _) = rows::resolve_element(txn, item.id).map_err(|e| match e {
                    MemError::Refused { code, message } if several => {
                        MemError::refused(code, format!("{}: {message}", IdRef::Element(item.id)))
                    }
                    other => other,
                })?;
                if !nodes.contains(&node.node) {
                    nodes.push(node.node);
                }
                judging.push(lookback::Judging {
                    node: node.node,
                    of_turn: item.of_turn,
                    note: item.note,
                    when: item.when,
                    when_vector: vector.as_ref(),
                });
            }
            let mut open = match row.open_turn {
                Some(number) => txn.turn(number)?.filter(|turn| turn.open),
                None => None,
            };
            let step = open
                .as_ref()
                .and_then(|turn| step_of_reply(turn.first_reply, call.reply));
            let judged = lookback::judge_each(
                txn,
                &self.env,
                ids,
                &lookback::JudgedBy {
                    session: &row,
                    open: open.as_ref(),
                    response,
                    step,
                },
                &judging,
            )?;
            if let Some(turn) = open.as_mut() {
                let seq = rows::store_wide(txn, self.env.config)?.seq;
                log_command(
                    txn,
                    ids,
                    Some(session),
                    Some(turn.number),
                    None,
                    call,
                    "amend",
                    false,
                    nodes,
                    seq,
                )?;
                attribute_turn(txn, &self.env, ids, turn)?;
                txn.put_turn(turn)?;
            }
            Ok(items.iter().map(|item| item.id).zip(judged).collect())
        })
    }

    /// The session's context was shortened by its harness (section 9.3):
    /// what it was told in full may be gone from what the model reads, so
    /// each instruction is said in full once more. A session the store
    /// does not know is told in full anyway, and nothing is done for it.
    pub fn compacted(&self, session: &SessionId) -> MemResult<()> {
        self.run_as(Who::Session(session), |txn, _| {
            if let Some(mut row) = txn.session(session)? {
                row.told = false;
                row.heard = mem_types::Heard::default();
                row.idle_told = None;
                // The round it is in has asked nothing that is still in
                // front of the model.
                if let Some(mut round) = row
                    .open_round
                    .map(|id| txn.round(id))
                    .transpose()?
                    .flatten()
                    && !round.closed
                    && (round.rate_asked || round.answers_asked)
                {
                    round.rate_asked = false;
                    round.answers_asked = false;
                    txn.put_round(&round)?;
                }
                txn.put_session(&row)?;
            }
            Ok(())
        })
    }

    /// Counts a command of the model that was refused, by the code of the
    /// refusal, in the session's open round (section 33.2). A refusal
    /// changes nothing else; a session with no round open counts nothing.
    pub fn count_refusal(&self, session: &SessionId, code: ErrorCode) -> MemResult<()> {
        self.run_as(Who::Session(session), |txn, _| {
            let open = txn.session(session)?.and_then(|row| row.open_round);
            if let Some(id) = open
                && let Some(mut round) = txn.round(id)?
            {
                let count = round.refusals.entry(code.as_str().to_owned()).or_default();
                *count = count.saturating_add(1);
                txn.put_round(&round)?;
            }
            Ok(())
        })
    }

    /// How each of these elements stands answered in the session's seat
    /// (section 12): how many times running `not_applicable`, and whether
    /// the answer just given gave it no rest.
    pub fn na_runs(&self, session: &SessionId, elements: &[ElementId]) -> MemResult<Vec<NaRun>> {
        self.read_as(Who::Session(session), |txn| {
            let open = txn.session(session)?.and_then(|row| row.open_turn);
            let answered = match open {
                Some(turn) => txn.occasions_of_turn(turn)?,
                None => Vec::new(),
            };
            let mut runs: Vec<NaRun> = Vec::new();
            for id in elements {
                let (node, version) = rows::resolve_element(txn, *id)?;
                if !runs.iter().any(|held| held.id == version.id) {
                    let of_node = |held: &&mem_types::OccasionRecord| held.node == node.node;
                    runs.push(NaRun {
                        id: version.id,
                        run: node.na_run,
                        unrested: answered.iter().filter(of_node).any(|held| held.unrested),
                        kind: node.kind,
                        misfit: answered.iter().filter(of_node).any(|held| held.misfit),
                        faded: node.na_faded,
                    });
                }
            }
            Ok(runs)
        })
    }

    /// `mem look` on an element: exposure, and a `fetched` occasion where
    /// it has none in the turn.
    pub fn look(
        &self,
        session: &SessionId,
        id: ElementId,
        call: &CallRef,
    ) -> MemResult<LookOutcome> {
        self.run_as(Who::Session(session), |txn, ids| {
            let mut turn = open_turn_row(txn, session)?;
            let step = step_of_reply(turn.first_reply, call.reply);
            let origin = Origin {
                session: Some(session),
                step,
            };
            let outcome = look_element(txn, &self.env, ids, &origin, id)?;
            let seq = rows::store_wide(txn, self.env.config)?.seq;
            log_command(
                txn,
                ids,
                Some(session),
                Some(turn.number),
                None,
                call,
                "look",
                false,
                outcome.names.into_iter().collect(),
                seq,
            )?;
            attribute_turn(txn, &self.env, ids, &mut turn)?;
            txn.put_turn(&turn)?;
            Ok(outcome)
        })
    }

    /// `mem write` (section 19). With a session whose turn is open, the
    /// step that writes operates on the new element and on its sources.
    pub fn write(
        &self,
        session: Option<&SessionId>,
        input: WriteInput,
        call: &CallRef,
    ) -> MemResult<WriteOutcome> {
        let prepared = prepare_write(&self.env, input)?;
        self.run_as(Who::Maybe(session), |txn, ids| {
            let open = match session {
                Some(session) => open_turn_row(txn, session).ok(),
                None => None,
            };
            let origin = Origin {
                session,
                step: open
                    .as_ref()
                    .and_then(|turn| step_of_reply(turn.first_reply, call.reply)),
            };
            let outcome = apply_write(txn, &self.env, ids, &prepared, &origin)?;
            if let Some(mut turn) = open {
                let seq = rows::store_wide(txn, self.env.config)?.seq;
                log_command(
                    txn,
                    ids,
                    session,
                    Some(turn.number),
                    None,
                    call,
                    "write",
                    false,
                    outcome.names.clone(),
                    seq,
                )?;
                attribute_turn(txn, &self.env, ids, &mut turn)?;
                txn.put_turn(&turn)?;
            }
            Ok(outcome)
        })
    }

    /// `mem_fade(id)` in the session's open turn (section 20.2).
    pub fn fade(
        &self,
        session: &SessionId,
        id: ElementId,
        call: &CallRef,
    ) -> MemResult<FadeOutcome> {
        let mut faded = self.fade_each(session, &[id], call)?;
        faded
            .pop()
            .map(|(_, outcome)| outcome)
            .ok_or_else(no_element)
    }

    /// `mem_fade` of several elements by one command (section 15,
    /// "Several at once"): each is faded as by a call of its own, in the
    /// order named, all of them or none. An element named twice is faded
    /// once. A refusal says which element it was about.
    pub fn fade_each(
        &self,
        session: &SessionId,
        elements: &[ElementId],
        call: &CallRef,
    ) -> MemResult<Vec<(ElementId, FadeOutcome)>> {
        let several = elements.len() > 1;
        let about = |id: ElementId, error: MemError| match error {
            MemError::Refused { code, message } if several => {
                MemError::refused(code, format!("{}: {message}", IdRef::Element(id)))
            }
            other => other,
        };
        self.run_as(Who::Session(session), |txn, ids| {
            let mut turn = open_turn_row(txn, session)?;
            let mut named: Vec<(ElementId, NodeId)> = Vec::new();
            for id in elements {
                let (node, _) = rows::resolve_element(txn, *id).map_err(|e| about(*id, e))?;
                rows::require_live(&node).map_err(|e| about(*id, e))?;
                if !named.iter().any(|(_, held)| *held == node.node) {
                    named.push((*id, node.node));
                }
            }
            let k = step_of_reply(turn.first_reply, call.reply).unwrap_or(0);
            let seq = rows::store_wide(txn, self.env.config)?.seq;
            log_command(
                txn,
                ids,
                Some(session),
                Some(turn.number),
                None,
                call,
                "fade",
                false,
                named.iter().map(|(_, node)| *node).collect(),
                seq,
            )?;
            // The thinking of step `k` belongs to the elements: attribute
            // with the command logged, so that each is in hand and
            // cancelled with the rest.
            attribute_turn(txn, &self.env, ids, &mut turn)?;
            let mut faded = Vec::with_capacity(named.len());
            for (id, node) in named {
                let outcome = fade_in_turn(txn, &self.env, ids, &mut turn, node, k)
                    .map_err(|e| about(id, e))?;
                faded.push((id, outcome));
            }
            txn.put_turn(&turn)?;
            Ok(faded)
        })
    }

    /// `mem rate` (section 14). A rating given while the round's last turn
    /// is open is held, and applied when the turn closes. One given after
    /// that turn has closed, before the session opens its next, closes the
    /// round at once. A rating at any other time is refused with
    /// `no_round_to_rate`.
    pub fn rate(&self, session: &SessionId, rating: Rating) -> MemResult<Option<RoundOutcome>> {
        let config = self.env.config;
        let refuse =
            || MemError::refused(ErrorCode::NoRoundToRate, "there is no round to rate now");
        self.run_as(Who::Session(session), |txn, _| {
            let row = txn.session(session)?.ok_or_else(refuse)?;
            let mut round = row
                .open_round
                .map(|id| txn.round(id))
                .transpose()?
                .flatten()
                .filter(|round| !round.closed)
                .ok_or_else(refuse)?;
            if round.counted() < config.n_round {
                return Err(refuse());
            }
            if row.open_turn.is_some() {
                round.held_rating = Some(rating);
                txn.put_round(&round)?;
                Ok(None)
            } else {
                Ok(Some(close_round(txn, &self.env, round.id, Some(rating))?))
            }
        })
    }

    /// Closes a turn by its number; then the round, at once, where the
    /// round is complete and a rating is held.
    fn close_turn_number(
        &self,
        turn: TurnNo,
        abandoned: bool,
        cut_in: bool,
        file_checks: BTreeMap<NodeId, FileCheck>,
    ) -> MemResult<Closed> {
        let meaning = self.meaning_of(turn)?;
        let input = CloseInput {
            turn,
            meaning: &meaning,
            abandoned,
            cut_in,
            file_checks,
        };
        let closed = self.run_as(Who::Turn(turn), |txn, ids| {
            close_turn(txn, &self.env, ids, &input)
        })?;
        let held = self.read(|txn| {
            let Some(row) = txn.turn(turn)? else {
                return Ok(None);
            };
            Ok(txn
                .round(row.round)?
                .filter(|round| !round.closed && round.held_rating.is_some())
                .map(|round| round.id))
        })?;
        let round = match held {
            Some(round) if closed.round_complete => {
                Some(self.run_as(Who::Turn(turn), |txn, _| {
                    close_round(txn, &self.env, round, None)
                })?)
            }
            _ => None,
        };
        Ok(Closed {
            turn: closed,
            round,
        })
    }

    /// Closes the session's open turn (section 20.1, step 4). The last
    /// attention report has been sent already.
    pub fn close_turn(
        &self,
        session: &SessionId,
        file_checks: BTreeMap<NodeId, FileCheck>,
    ) -> MemResult<Closed> {
        let turn = self.read(|txn| open_turn_row(txn, session))?;
        self.close_turn_number(turn.number, false, false, file_checks)
    }

    /// The harness says the session's process has stopped: its open turn is
    /// closed, and nothing else. This is not the end of the session. A
    /// harness stops the process whenever the user pauses and takes the same
    /// session up again under the same id, so its round stays open and its
    /// rests stay in force. A session ends when it has made no request for
    /// `STALE_AFTER` (section 22.1, rule 9).
    pub fn end_session(&self, session: &SessionId) -> MemResult<Option<RoundOutcome>> {
        let Some(row) = self.read(|txn| Ok(txn.session(session)?))? else {
            return Ok(None);
        };
        match row.open_turn {
            Some(open) => Ok(self
                .close_turn_number(open, false, false, BTreeMap::new())?
                .round),
            None => Ok(None),
        }
    }

    /// Ends a session that has gone silent: its open round closes with no
    /// rating, and a later request under its id opens a new round.
    fn finish_session(&self, session: &SessionId) -> MemResult<Option<RoundOutcome>> {
        let mut round_closed = None;
        let still_open =
            self.read(|txn| Ok(txn.session(session)?.and_then(|row| row.open_round)))?;
        if let Some(round) = still_open {
            let open = self.read(|txn| Ok(txn.round(round)?.is_some_and(|row| !row.closed)))?;
            if open {
                round_closed = Some(self.run_as(Who::Session(session), |txn, _| {
                    close_round(txn, &self.env, round, None)
                })?);
            }
        }
        self.run(|txn, _| {
            if let Some(mut row) = txn.session(session)? {
                row.ended = true;
                row.open_turn = None;
                row.open_round = None;
                txn.put_session(&row)?;
            }
            Ok(())
        })?;
        Ok(round_closed)
    }
}

#[path = "insight_cmds.rs"]
mod insight_cmds;
pub use insight_cmds::Merged;

#[path = "scope_cmds.rs"]
mod scope_cmds;

#[path = "commands.rs"]
mod commands;

#[cfg(test)]
#[path = "worked_example_tests.rs"]
mod worked_example;

#[cfg(test)]
#[path = "engine_tests.rs"]
mod engine_tests;

#[cfg(test)]
#[path = "scope_more_tests.rs"]
mod scope_more_tests;
#[cfg(test)]
#[path = "scope_tests.rs"]
mod scope_tests;

#[cfg(test)]
#[path = "insight_tests.rs"]
mod insight_tests;

#[cfg(test)]
#[path = "lookback_tests.rs"]
mod lookback_tests;
