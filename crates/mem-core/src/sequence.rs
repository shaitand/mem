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
use crate::frames::{idle_due_frame, rate_frame};
use crate::offer::{PointInput, PointOutcome, confirm_shown, make_point};
use crate::pruning::all_element_nodes;
use crate::query::{LookOutcome, look_element};
use crate::records::Origin;
use crate::responses::{FileCheck, ResponseInput, apply_response};
use crate::round_close::{RoundOutcome, close_round};
use crate::rows;
use crate::transaction::{self, IdPool};
use crate::turn_close::{CloseInput, CloseOutcome, close_turn};
use crate::versions::{WriteInput, WriteOutcome, apply_write, prepare_write};
use mem_types::{
    ActionArg, ActionRecord, AttentionReport, CommandId, CommandRecord, ElementId, ElementState,
    ErrorCode, IdKind, IdRef, MemError, MemResult, NodeId, OccasionId, PassId, PointId, PointKind,
    Rating, RequestId, RoundId, RoundRow, SessionId, SessionRow, Store, TurnNo, TurnRow, Txn,
    WallMs,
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
    txn.put_command(&CommandRecord {
        id: CommandId(ids.take(IdKind::Command)?),
        request: call.request.clone(),
        session: session.cloned(),
        turn,
        pass,
        reply: call.reply,
        call_id: call.call_id.clone(),
        op: op.to_owned(),
        action,
        names,
        seq_read,
    })?;
    Ok(())
}

impl<'a> Engine<'a> {
    /// An engine over a store.
    pub fn new(store: &'a dyn Store, env: Env<'a>) -> Self {
        Engine { store, env }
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
            self.close_turn_number(*turn, true, BTreeMap::new())?;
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
            let closed = self.close_turn_number(open, false, BTreeMap::new())?;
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
            Ok(txn.round(round)?.filter(|round| {
                !round.closed
                    && u64::try_from(round.turns.len()).unwrap_or(u64::MAX) >= config.n_round
            }))
        })?;
        if let Some(round) = unrated {
            opened.round_closed_before =
                Some(self.run(|txn, _| close_round(txn, &self.env, round.id, None))?);
        }
        let (turn, round) = self.run(|txn, ids| {
            let number = TurnNo(ids.take(IdKind::Turn)?);
            let wide = rows::store_wide(txn, config)?;
            let now = wide.now();
            let mut row = txn.session(session)?.unwrap_or_else(|| SessionRow {
                id: session.clone(),
                ..SessionRow::default()
            });
            row.ended = false;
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
                        ..RoundRow::default()
                    })
                },
                Ok,
            )?;
            round.turns.push(number);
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
            // A rest is counted in inputs. A turn on the input the session
            // already had puts every rest forward by one; on a new input,
            // the rests that have run out end.
            for mut rest in txn.rests_of_session(session)? {
                if same_input {
                    rest.rest_until = rest.rest_until.saturating_add(1);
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
    /// is due, both at the prompt point.
    fn point(
        &self,
        turn: TurnNo,
        kind: PointKind,
        action: Option<&ActionRecord>,
        responded: Option<NodeId>,
        reply: Option<u64>,
    ) -> MemResult<PointShown> {
        let meaning = self.meaning_of(turn)?;
        let config = self.env.config;
        self.run(|txn, ids| {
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
                    meaning: &meaning,
                    input_ref: None,
                    model: None,
                },
            )?;
            let mut frames: Vec<String> = outcome.frame.clone().into_iter().collect();
            if kind == PointKind::Prompt {
                let row = txn.turn(turn)?.ok_or_else(no_session)?;
                let last_of_round = txn.round(row.round)?.is_some_and(|round| {
                    u64::try_from(round.turns.len()).unwrap_or(u64::MAX) >= config.n_round
                });
                if last_of_round {
                    frames.push(rate_frame());
                }
                if crate::idle::due(txn, &self.env, Some(&row.session))? {
                    frames.push(idle_due_frame());
                }
            }
            Ok(PointShown { outcome, frames })
        })
    }

    /// The prompt point of a turn (section 20.1, step 2).
    pub fn prompt_point(&self, turn: TurnNo) -> MemResult<PointShown> {
        self.point(turn, PointKind::Prompt, None, None, None)
    }

    /// Confirms that the client printed the lines of a point (section 9.4).
    pub fn shown(&self, point: PointId) -> MemResult<()> {
        self.run(|txn, _| confirm_shown(txn, point))
    }

    /// Takes in an attention report for the session's open turn (section
    /// 11): elements come into hand.
    pub fn report(&self, session: &SessionId, report: &AttentionReport) -> MemResult<()> {
        self.run(|txn, ids| {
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
            };
            let segment = turn.segment.saturating_add(1);
            let opened = self.open_turn(session, &cut)?;
            self.run(|txn, _| {
                let mut row = txn.turn(opened.turn)?.ok_or_else(no_session)?;
                row.segment = segment;
                txn.put_turn(&row)?;
                Ok(())
            })?;
            cut_prompt = Some(self.prompt_point(opened.turn)?);
            turn = self.read(|txn| open_turn_row(txn, session))?;
        }
        let number = turn.number;
        let action = self.run(|txn, ids| {
            let mut row = txn.turn(number)?.ok_or_else(no_session)?;
            row.action_count = row.action_count.saturating_add(1);
            let action = ActionRecord {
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
        let point = self.point(number, PointKind::Action, Some(&action), None, call.reply)?;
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
    pub fn acted(&self, turn: TurnNo, index: u32) -> MemResult<()> {
        self.run(|txn, _| {
            for mut action in txn.actions_of_turn(turn)? {
                if action.index == index && !action.acted {
                    action.acted = true;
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
        self.run(|txn, ids| {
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
        let (occasions, turn, last) = self.run(|txn, ids| {
            let mut turn = open_turn_row(txn, session)?;
            let row = txn.session(session)?.ok_or_else(no_session)?;
            let mut given = input.clone();
            given.step = given
                .step
                .or_else(|| step_of_reply(turn.first_reply, call.reply));
            let mut nodes: Vec<NodeId> = Vec::new();
            let mut occasions = Vec::new();
            for id in elements {
                let (node, _) = rows::resolve_element(txn, *id).map_err(|e| about(*id, e))?;
                if nodes.contains(&node.node) {
                    continue;
                }
                let occasion = apply_response(txn, &self.env, ids, &turn, &row, node.node, &given)
                    .map_err(|e| about(*id, e))?;
                occasions.push(occasion);
                nodes.push(node.node);
            }
            let last = nodes.last().copied().ok_or_else(no_element)?;
            let seq = rows::store_wide(txn, self.env.config)?.seq;
            log_command(
                txn,
                ids,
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
        let point = self.point(turn, PointKind::Response, None, Some(last), call.reply)?;
        Ok((occasions, point))
    }

    /// `mem look` on an element: exposure, and a `fetched` occasion where
    /// it has none in the turn.
    pub fn look(
        &self,
        session: &SessionId,
        id: ElementId,
        call: &CallRef,
    ) -> MemResult<LookOutcome> {
        self.run(|txn, ids| {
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
        self.run(|txn, ids| {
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
        self.run(|txn, ids| {
            let mut turn = open_turn_row(txn, session)?;
            let (node, _) = rows::resolve_element(txn, id)?;
            rows::require_live(&node)?;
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
                vec![node.node],
                seq,
            )?;
            // The thinking of step `k` belongs to the element: attribute
            // with the command logged, so that it is in hand and cancelled
            // with the rest.
            attribute_turn(txn, &self.env, ids, &mut turn)?;
            let outcome = fade_in_turn(txn, &self.env, ids, &mut turn, node.node, k)?;
            txn.put_turn(&turn)?;
            Ok(outcome)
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
        self.run(|txn, _| {
            let row = txn.session(session)?.ok_or_else(refuse)?;
            let mut round = row
                .open_round
                .map(|id| txn.round(id))
                .transpose()?
                .flatten()
                .filter(|round| !round.closed)
                .ok_or_else(refuse)?;
            if u64::try_from(round.turns.len()).unwrap_or(u64::MAX) < config.n_round {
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
        file_checks: BTreeMap<NodeId, FileCheck>,
    ) -> MemResult<Closed> {
        let meaning = self.meaning_of(turn)?;
        let input = CloseInput {
            turn,
            meaning: &meaning,
            abandoned,
            file_checks,
        };
        let closed = self.run(|txn, ids| close_turn(txn, &self.env, ids, &input))?;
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
                Some(self.run(|txn, _| close_round(txn, &self.env, round, None))?)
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
        self.close_turn_number(turn.number, false, file_checks)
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
            Some(open) => Ok(self.close_turn_number(open, false, BTreeMap::new())?.round),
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
                round_closed = Some(self.run(|txn, _| close_round(txn, &self.env, round, None))?);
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

#[path = "commands.rs"]
mod commands;

#[cfg(test)]
#[path = "worked_example_tests.rs"]
mod worked_example;

#[cfg(test)]
#[path = "engine_tests.rs"]
mod engine_tests;
