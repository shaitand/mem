// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! `mem merge` (SPEC.md section 32.4) and `mem why` (section 33.1) as the
//! engine runs them.

use super::commands::pass_of;
use super::{CallRef, Engine, PointShown, Who, log_ending, open_turn_row};
use crate::attribution::attribute_turn;
use crate::frames::{FrameKind, frame};
use crate::idle;
use crate::merge;
use crate::rows;
use crate::transaction::IdPool;
use crate::versions::{ReviseInput, prepare_revise};
use crate::why::{WhyInput, why};
use mem_types::{ElementId, ErrorCode, MemError, MemResult, NodeId, SessionId, TurnNo, Txn};

/// What a merge did.
#[derive(Clone, Debug)]
pub struct Merged {
    /// The current id of the element kept.
    pub keep: ElementId,
    /// Its node.
    pub node: NodeId,
    /// The response point of a revision made with the merge, in a turn.
    pub point: Option<PointShown>,
}

impl Engine<'_> {
    /// `mem merge KEEP DROP` with any field of `revise`. `KEEP` is revised
    /// with the fields given, then `DROP` is merged into it. The merge is
    /// an action of the memory's own: the step that makes it operates on
    /// `KEEP` (section 11, way 1).
    pub fn merge(
        &self,
        session: Option<&SessionId>,
        keep: ElementId,
        drop: ElementId,
        fields: Option<ReviseInput>,
        call: &CallRef,
    ) -> MemResult<Merged> {
        // A merge moves nothing: the element kept stays where it lives.
        if fields.as_ref().is_some_and(|fields| fields.scope.is_some()) {
            return Err(MemError::refused(
                ErrorCode::BadArgument,
                "a merge moves no element: revise the element kept to move it, then merge",
            ));
        }
        // Refused before anything is changed: the merge itself, and the
        // fields the element kept is to be revised with.
        let prepared = self.read_as(Who::InPass(session), |txn| {
            merge::check(txn, keep, drop)?;
            match &fields {
                Some(fields) => prepare_revise(txn, &self.env, keep, fields.clone()).map(Some),
                None => Ok(None),
            }
        })?;
        // One transaction for both, so that a revision refused for what
        // only its making finds (a source nothing has, a trigger that
        // cannot be read) leaves nothing merged. The merge first, so that
        // the point the revision makes offers nothing merged away.
        let (node, revised) = self.run_as(Who::InPass(session), |txn, ids| {
            let node = self.merge_in(txn, ids, session, keep, drop, call)?;
            let revised = match &prepared {
                Some(prepared) => Some(self.revise_in(txn, ids, session, prepared, call)?),
                None => None,
            };
            Ok((node, revised))
        })?;
        let point = match revised {
            Some((outcome, turn)) => self.point_of_revision(turn, &outcome, call)?,
            None => None,
        };
        let keep = self.read(|txn| Ok(txn.element_node(node)?.map_or(keep, |row| row.current)))?;
        Ok(Merged { keep, node, point })
    }

    /// The merge itself, inside the transaction the caller holds.
    fn merge_in(
        &self,
        txn: &mut dyn Txn,
        ids: &mut IdPool<'_>,
        session: Option<&SessionId>,
        keep: ElementId,
        drop: ElementId,
        call: &CallRef,
    ) -> MemResult<NodeId> {
        let (_, dropped) = merge::check(txn, keep, drop)?;
        {
            let node = merge::apply(txn, keep, drop)?;
            if let Some(pass) = pass_of(txn, session)? {
                // What stood open for the element merged away is closed:
                // its id is the kept element's from now on, so no answer
                // could reach it.
                for mut occasion in txn.occasions_of_pass(pass.id)? {
                    if occasion.node == dropped.node && !occasion.released {
                        occasion.released = true;
                        txn.put_occasion(&occasion)?;
                    }
                }
                let pass_call = idle::PassCall {
                    session: session.cloned(),
                    reply: call.reply,
                    call_id: call.call_id.clone(),
                };
                idle::log_ending(
                    txn,
                    ids,
                    pass.id,
                    &pass_call,
                    "merge",
                    vec![node],
                    vec![dropped.node],
                )?;
                return Ok(node);
            }
            if let Some(session) = session
                && let Ok(mut turn) = open_turn_row(txn, session)
            {
                for mut occasion in txn.occasions_of_turn(turn.number)? {
                    if occasion.node == dropped.node && !occasion.released {
                        occasion.released = true;
                        occasion.provisional = None;
                        txn.put_occasion(&occasion)?;
                    }
                }
                let seq = rows::store_wide(txn, self.env.config)?.seq;
                // The element merged away is ended by this step and not
                // named by it: it was live up to here (section 11).
                log_ending(
                    txn,
                    ids,
                    Some(session),
                    turn.number,
                    call,
                    "merge",
                    vec![node],
                    vec![dropped.node],
                    seq,
                )?;
                attribute_turn(txn, &self.env, ids, &mut turn)?;
                txn.put_turn(&turn)?;
            }
            Ok(node)
        }
    }

    /// `mem why ID [turn]`: one frame of kind `why`. It answers for the
    /// latest point of the session's open turn, or for the turn named. It
    /// is exposure: nothing is written.
    pub fn why(
        &self,
        session: Option<&SessionId>,
        id: ElementId,
        turn: Option<TurnNo>,
    ) -> MemResult<String> {
        let open = match session {
            Some(session) => {
                self.read(|txn| Ok(txn.session(session)?.and_then(|row| row.open_turn)))?
            }
            None => None,
        };
        let turn = turn.or(open);
        // The context of an open turn is prepared as a point prepares it.
        let meaning = match turn {
            Some(number)
                if self.read(|txn| Ok(txn.turn(number)?.is_some_and(|row| row.open)))? =>
            {
                Some(self.meaning_of(number)?)
            }
            _ => None,
        };
        let input = WhyInput {
            id,
            session,
            turn,
            meaning: meaning.as_ref(),
        };
        let lines = self.read_as(Who::Maybe(session), |txn| why(txn, &self.env, &input))?;
        Ok(frame(FrameKind::Why, &lines))
    }
}
