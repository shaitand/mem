// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The rest of the model's commands on [`Engine`]: queries, the flat view,
//! the pending list, revisions, and the idle pass with the commands made
//! inside one (SPEC.md sections 10, 12, 17 and 19).
//!
//! A command made while the calling session has an idle pass open belongs
//! to the pass: it is logged against the pass, opens no occasion in the
//! turn that was set aside, and no point is computed after it (section 17).

use super::Who;
use super::{CallRef, Engine, PointShown, log_command, no_session, open_turn_row};
use crate::attribution::{
    OP_IDLE_BEGIN, attribute_turn, note_pass_fade, pass_step, step_of_reply, take_pass_report,
};
use crate::context::PointMeaning;
use crate::fade::{FadeOutcome, fade_in_pass};
use crate::idle::{self, PassCall, PassOutcome, ReviewShown};
use crate::offer::{PendingRead, read_pending};
use crate::query::{
    ListOutcome, LookOutcome, SearchOutcome, list, listed_documents, look_chunk, look_element,
    prepare_query, search,
};
use crate::records::Origin;
use crate::reference::{TouchedDocuments, note_action_paths};
use crate::responses::{ResponseInput, apply_response};
use crate::rows;
use crate::transaction::IdPool;
use crate::triggers::{action_paths, normal_path};
use crate::versions::{PreparedRevise, ReviseInput, ReviseOutcome, apply_revise, prepare_revise};
use mem_types::{
    AttentionReport, Check, CheckSpec, ChunkId, DocId, DocumentRow, ElementId, ElementState,
    ErrorCode, MemError, MemResult, NodeId, OccasionId, PassId, PassRow, PointKind, ReportSubject,
    Response, RoundNo, SearchMode, SessionId, TurnNo, Txn,
};
use std::collections::{BTreeMap, BTreeSet};

/// The open pass, if it is this session's.
pub(super) fn pass_of(txn: &dyn Txn, session: Option<&SessionId>) -> MemResult<Option<PassRow>> {
    Ok(txn
        .open_pass()?
        .filter(|pass| pass.session.as_ref() == session))
}

fn pass_call(session: Option<&SessionId>, call: &CallRef) -> PassCall {
    PassCall {
        session: session.cloned(),
        reply: call.reply,
        call_id: call.call_id.clone(),
    }
}

/// The step of a call within a pass: counted from the reply that made
/// `mem idle begin`.
fn step_in_pass(txn: &dyn Txn, pass: &PassRow, call: &CallRef) -> MemResult<Option<u64>> {
    let begin = txn
        .commands_of_pass(pass.id)?
        .iter()
        .find(|command| command.op == OP_IDLE_BEGIN)
        .and_then(|command| command.reply);
    Ok(pass_step(begin, call.reply))
}

impl Engine<'_> {
    /// The origin of a command and the session's open turn, where it has
    /// one. A command with no session, or with no open turn, is exposure
    /// only.
    fn origin_step(
        txn: &dyn Txn,
        session: Option<&SessionId>,
        call: &CallRef,
    ) -> MemResult<Option<u64>> {
        let Some(session) = session else {
            return Ok(None);
        };
        Ok(open_turn_row(txn, session)
            .ok()
            .and_then(|turn| step_of_reply(turn.first_reply, call.reply)))
    }

    /// Logs a command that names no element in the session's open turn, if
    /// it has one, or in its open pass.
    fn log_plain(
        &self,
        txn: &mut dyn Txn,
        ids: &mut IdPool<'_>,
        session: Option<&SessionId>,
        call: &CallRef,
        op: &str,
    ) -> MemResult<()> {
        if let Some(pass) = pass_of(txn, session)? {
            return idle::log(txn, ids, pass.id, &pass_call(session, call), op, Vec::new());
        }
        let Some(session) = session else {
            return Ok(());
        };
        let Ok(turn) = open_turn_row(txn, session) else {
            return Ok(());
        };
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
            Vec::new(),
            seq,
        )
    }

    /// `mem search` (section 10). `changed` holds the documents whose
    /// files the caller found changed since they were indexed.
    pub fn search(
        &self,
        session: Option<&SessionId>,
        words: &str,
        mode: SearchMode,
        page: u64,
        changed: &BTreeSet<DocId>,
        call: &CallRef,
    ) -> MemResult<SearchOutcome> {
        let query = prepare_query(&self.env, words, mode, page)?;
        self.run_as(Who::Maybe(session), |txn, ids| {
            let origin = Origin {
                session,
                step: Self::origin_step(txn, session, call)?,
            };
            let outcome = search(txn, &self.env, ids, &origin, &query, changed)?;
            self.log_plain(txn, ids, session, call, "search")?;
            Ok(outcome)
        })
    }

    /// `mem list` (section 10, "The flat view").
    pub fn list(
        &self,
        session: Option<&SessionId>,
        page: u64,
        call: &CallRef,
    ) -> MemResult<ListOutcome> {
        self.run_as(Who::Maybe(session), |txn, ids| {
            let origin = Origin {
                session,
                step: Self::origin_step(txn, session, call)?,
            };
            let outcome = list(txn, &self.env, ids, &origin, page)?;
            self.log_plain(txn, ids, session, call, "list")?;
            Ok(outcome)
        })
    }

    /// `mem pending` (section 9.5).
    pub fn pending(&self, session: Option<&SessionId>, call: &CallRef) -> MemResult<PendingRead> {
        let turn = match session {
            Some(session) => self.read(|txn| Ok(open_turn_row(txn, session).ok()))?,
            None => None,
        };
        let meaning = match &turn {
            Some(turn) => self.meaning_of(turn.number)?,
            None => PointMeaning::default(),
        };
        self.run_as(Who::Maybe(session), |txn, ids| {
            let origin = Origin {
                session,
                step: Self::origin_step(txn, session, call)?,
            };
            let number = turn.as_ref().map(|turn| turn.number);
            let outcome = read_pending(txn, &self.env, ids, &origin, number, &meaning)?;
            self.log_plain(txn, ids, session, call, "pending")?;
            Ok(outcome)
        })
    }

    /// `mem look` on a reference chunk: exposure only.
    pub fn look_chunk(
        &self,
        session: Option<&SessionId>,
        id: ChunkId,
        call: &CallRef,
    ) -> MemResult<LookOutcome> {
        self.run_as(Who::Maybe(session), |txn, ids| {
            let origin = Origin {
                session,
                step: Self::origin_step(txn, session, call)?,
            };
            let outcome = look_chunk(txn, &self.env, ids, &origin, id)?;
            self.log_plain(txn, ids, session, call, "look")?;
            Ok(outcome)
        })
    }

    /// `mem look` on an element by a caller with no open turn, or inside
    /// its idle pass: exposure, and in a pass the step operates on the
    /// element if it is under review.
    pub fn look_outside_turn(
        &self,
        session: Option<&SessionId>,
        id: ElementId,
        call: &CallRef,
    ) -> MemResult<LookOutcome> {
        self.run_as(Who::InPass(session), |txn, ids| {
            let origin = Origin {
                session: None,
                step: None,
            };
            let outcome = look_element(txn, &self.env, ids, &origin, id)?;
            if let Some(pass) = pass_of(txn, session)? {
                idle::log(
                    txn,
                    ids,
                    pass.id,
                    &pass_call(session, call),
                    "look",
                    outcome.names.into_iter().collect(),
                )?;
            }
            Ok(outcome)
        })
    }

    /// Whether the session's commands belong to an idle pass now, or it
    /// has no open turn for them to belong to.
    pub fn outside_turn(&self, session: Option<&SessionId>) -> MemResult<bool> {
        self.read(|txn| {
            if pass_of(txn, session)?.is_some() {
                return Ok(true);
            }
            Ok(match session {
                Some(session) => open_turn_row(txn, session).is_err(),
                None => true,
            })
        })
    }

    /// Whether the session has an idle pass open.
    pub fn in_pass(&self, session: Option<&SessionId>) -> MemResult<bool> {
        self.read(|txn| Ok(pass_of(txn, session)?.is_some()))
    }

    /// A response made in an idle review (section 17, "A review"): it is
    /// recorded on the element's occasion of the pass, and `resolve` and
    /// `later` take effect. It carries no weight and no point follows.
    pub fn respond_in_pass(
        &self,
        session: Option<&SessionId>,
        id: ElementId,
        input: &ResponseInput,
        call: &CallRef,
    ) -> MemResult<OccasionId> {
        self.run_as(Who::InPass(session), |txn, ids| {
            let pass = idle::open_pass(txn)?;
            let (mut node, _) = rows::resolve_element(txn, id)?;
            // A review resolves an element of any kind, and for every
            // view: it needs the element's scope held `full`.
            if input.response == Response::Resolve && node.state.is_live() {
                crate::scopes::require_full(txn, node.scope)?;
            }
            let mut occasion = txn
                .occasions_of_pass(pass.id)?
                .into_iter()
                .filter(|occasion| occasion.node == node.node)
                .max_by_key(|occasion| occasion.id)
                .ok_or_else(|| {
                    MemError::refused(
                        ErrorCode::BadArgument,
                        "the element is not under review in this pass",
                    )
                })?;
            occasion.response = Some(input.response);
            occasion.released = true;
            if let Some(note) = input
                .note
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
            {
                occasion.note = Some(note.to_owned());
                node.last_note = Some(note.to_owned());
            }
            node.insistent = false;
            if node.state.is_live() {
                match input.response {
                    Response::Resolve => {
                        node.state = ElementState::Resolved;
                        node.lease_until = None;
                        node.lease_trigger = None;
                        node.lease_c = None;
                    }
                    Response::Later => {
                        let now = rows::store_wide(txn, self.env.config)?.now();
                        let rounds = input.rounds.unwrap_or(self.env.config.lease);
                        node.state = ElementState::Leased;
                        node.lease_until = Some(RoundNo(now.get().saturating_add(rounds)));
                        node.lease_trigger = input.trigger;
                        node.lease_c = None;
                    }
                    _ => {}
                }
            }
            txn.put_element_node(&node)?;
            txn.put_occasion(&occasion)?;
            idle::log(
                txn,
                ids,
                pass.id,
                &pass_call(session, call),
                "respond",
                vec![node.node],
            )?;
            Ok(occasion.id)
        })
    }

    /// `mem revise` (section 19): the new version, then, in an open turn,
    /// the occasion is released as by any response and a response point
    /// follows. In an idle pass, or with no open turn, only the new version
    /// is made.
    pub fn revise(
        &self,
        session: Option<&SessionId>,
        id: ElementId,
        input: ReviseInput,
        call: &CallRef,
    ) -> MemResult<(ReviseOutcome, Option<PointShown>)> {
        let prepared = self.read_as(Who::InPass(session), |txn| {
            prepare_revise(txn, &self.env, id, input.clone())
        })?;
        let (outcome, turn) = self.run_as(Who::InPass(session), |txn, ids| {
            self.revise_in(txn, ids, session, &prepared, call)
        })?;
        let point = self.point_of_revision(turn, &outcome, call)?;
        Ok((outcome, point))
    }

    /// The point a revision made in an open turn is followed by.
    pub(crate) fn point_of_revision(
        &self,
        turn: Option<TurnNo>,
        outcome: &ReviseOutcome,
        call: &CallRef,
    ) -> MemResult<Option<PointShown>> {
        match turn {
            Some(turn) => Ok(Some(self.point(
                turn,
                PointKind::Response,
                None,
                Some(outcome.node),
                call.reply,
                None,
            )?)),
            None => Ok(None),
        }
    }

    /// A revision inside a transaction the caller holds, so that what
    /// goes with it is done whole or not at all (section 32.4). It gives
    /// the turn a point is owed in, if any.
    pub(crate) fn revise_in(
        &self,
        txn: &mut dyn Txn,
        ids: &mut IdPool<'_>,
        session: Option<&SessionId>,
        prepared: &PreparedRevise,
        call: &CallRef,
    ) -> MemResult<(ReviseOutcome, Option<TurnNo>)> {
        let pass = pass_of(txn, session)?;
        let open = match (session, &pass) {
            (Some(session), None) => open_turn_row(txn, session).ok(),
            _ => None,
        };
        let origin = Origin {
            session: if open.is_some() { session } else { None },
            step: open
                .as_ref()
                .and_then(|turn| step_of_reply(turn.first_reply, call.reply)),
        };
        let outcome = apply_revise(txn, &self.env, ids, prepared, &origin)?;
        if let Some(pass) = pass {
            idle::log(
                txn,
                ids,
                pass.id,
                &pass_call(session, call),
                "revise",
                outcome.names.clone(),
            )?;
            return Ok((outcome, None));
        }
        let (Some(session), Some(mut turn)) = (session, open) else {
            return Ok((outcome, None));
        };
        let row = txn.session(session)?.ok_or_else(no_session)?;
        let given = ResponseInput {
            response: Response::Revise,
            note: None,
            rounds: None,
            trigger: None,
            step: origin.step,
            together: 1,
            call: None,
        };
        apply_response(txn, &self.env, ids, &turn, &row, outcome.node, &given)?;
        let seq = rows::store_wide(txn, self.env.config)?.seq;
        log_command(
            txn,
            ids,
            Some(session),
            Some(turn.number),
            None,
            call,
            "revise",
            false,
            outcome.names.clone(),
            seq,
        )?;
        attribute_turn(txn, &self.env, ids, &mut turn)?;
        txn.put_turn(&turn)?;
        Ok((outcome, Some(turn.number)))
    }

    /// `mem_fade(id)` made in an idle review (section 15).
    pub fn fade_in_pass(
        &self,
        session: Option<&SessionId>,
        id: ElementId,
        call: &CallRef,
    ) -> MemResult<FadeOutcome> {
        self.run_as(Who::InPass(session), |txn, ids| {
            let pass = idle::open_pass(txn)?;
            let (node, _) = rows::resolve_element(txn, id)?;
            rows::require_live(&node)?;
            let k = step_in_pass(txn, &pass, call)?.unwrap_or(0);
            idle::log(
                txn,
                ids,
                pass.id,
                &pass_call(session, call),
                "fade",
                vec![node.node],
            )?;
            note_pass_fade(txn, &pass, node.node, k)?;
            fade_in_pass(txn, &self.env, ids, &pass, node.node, k)
        })
    }

    /// `mem idle due`: why a pass cannot start now, or nothing when one
    /// can (section 20.3, step 1). It changes nothing.
    pub fn idle_due(&self, session: Option<&SessionId>) -> MemResult<Option<&'static str>> {
        // Read as `begin` would be, so that the seat is the pass's.
        self.read_as(Who::Maybe(session), |txn| {
            idle::why_not_due(txn, &self.env, session)
        })
    }

    /// `mem idle begin` (section 17). The caller has closed abandoned
    /// turns.
    pub fn idle_begin(&self, session: Option<&SessionId>, call: &CallRef) -> MemResult<PassId> {
        let call = pass_call(session, call);
        self.run_as(Who::Maybe(session), |txn, ids| {
            Ok(idle::begin(txn, &self.env, ids, &call)?.id)
        })
    }

    /// `mem idle next`: the next place, or nothing when every place has
    /// been reviewed.
    pub fn idle_next(
        &self,
        session: Option<&SessionId>,
        call: &CallRef,
    ) -> MemResult<Option<ReviewShown>> {
        let call = pass_call(session, call);
        self.run_as(Who::Pass(session), |txn, ids| {
            idle::next(txn, &self.env, ids, &call)
        })
    }

    /// `mem idle keep <id>`.
    pub fn idle_keep(&self, id: ElementId) -> MemResult<NodeId> {
        self.run_as(Who::Pass(None), |txn, _| {
            let (node, _) = rows::resolve_element(txn, id)?;
            idle::keep(txn, node.node)?;
            Ok(node.node)
        })
    }

    /// `mem idle end`: what the reviews measured is applied, then stage D.
    pub fn idle_end(&self, session: Option<&SessionId>, call: &CallRef) -> MemResult<PassOutcome> {
        let call = pass_call(session, call);
        // The closing context of each episode a lesson was written from,
        // where its turn closed with no situation (section 32.3), made
        // before the transaction.
        let owed: Vec<TurnNo> = self.read(|txn| {
            let Some(pass) = txn.open_pass()? else {
                return Ok(Vec::new());
            };
            let mut owed = Vec::new();
            for lesson in &pass.lessons {
                if !owed.contains(&lesson.turn)
                    && let Some(turn) = txn.turn(lesson.turn)?
                    && !turn.spent
                    && !crate::episodes::has_situation(&turn)
                {
                    owed.push(lesson.turn);
                }
            }
            Ok(owed)
        })?;
        let mut meanings = BTreeMap::new();
        for turn in owed {
            meanings.insert(turn, self.meaning_of(turn)?);
        }
        self.run_as(Who::Pass(session), |txn, ids| {
            idle::end(txn, &self.env, ids, &call, &meanings)
        })
    }

    /// `mem idle run`: a pass with no reviews.
    pub fn idle_run(&self) -> MemResult<PassOutcome> {
        self.run_as(Who::Maybe(None), |txn, ids| {
            idle::run_without_reviews(txn, &self.env, ids)
        })
    }

    /// An attention report (section 11), of a session or of the open pass.
    pub fn any_report(&self, report: &AttentionReport) -> MemResult<()> {
        match &report.subject {
            ReportSubject::Session(session) => self.report(session, report),
            ReportSubject::Pass(id) => self.run_as(Who::Pass(None), |txn, _| {
                let pass = idle::open_pass(txn)?;
                if pass.id != *id {
                    return Err(MemError::refused(
                        ErrorCode::UnknownId,
                        "no open pass has that id",
                    ));
                }
                take_pass_report(txn, &self.env, &pass, report)?;
                Ok(())
            }),
        }
    }
}

/// What a hook needs to know of a session before it reports (section 11).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnInfo {
    /// The session's open turn.
    pub turn: Option<TurnNo>,
    /// The number of that turn's first reply, as counted in the transcript.
    pub first_reply: Option<u64>,
    /// The method of the session's open round, once a turn of it has been
    /// measured: a round uses one method.
    pub method: Option<String>,
    /// The session's working folder.
    pub working_folder: Option<String>,
}

/// A `file_contains` check the client that closes a turn is asked to test
/// (section 12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileCheckAsked {
    /// The element.
    pub id: ElementId,
    /// The files to look in, among those the turn's actions touched.
    pub glob: String,
    /// What to look for.
    pub regex: String,
}

impl Engine<'_> {
    /// The documents the page of a query would list, for the caller to
    /// compare with their files before the query is made (section 10,
    /// step 5).
    pub fn listed(
        &self,
        session: Option<&SessionId>,
        words: &str,
        mode: SearchMode,
        page: u64,
        call: &CallRef,
    ) -> MemResult<Vec<DocumentRow>> {
        let query = prepare_query(&self.env, words, mode, page)?;
        self.read_as(Who::Maybe(session), |txn| {
            let origin = Origin {
                session,
                step: Self::origin_step(txn, session, call)?,
            };
            listed_documents(txn, &self.env, &origin, &query)
        })
    }

    /// The session's open turn, the method of its round and its working
    /// folder.
    pub fn turn_info(&self, session: &SessionId) -> MemResult<TurnInfo> {
        self.read(|txn| {
            let Some(row) = txn.session(session)? else {
                return Ok(TurnInfo::default());
            };
            let turn = match row.open_turn {
                Some(number) => txn.turn(number)?.filter(|turn| turn.open),
                None => None,
            };
            let method = match row.open_round {
                Some(id) => txn.round(id)?.and_then(|round| round.method),
                None => None,
            };
            Ok(TurnInfo {
                turn: turn.as_ref().map(|turn| turn.number),
                first_reply: turn.as_ref().and_then(|turn| turn.first_reply),
                method,
                working_folder: row.working_folder,
            })
        })
    }

    /// The `file_contains` checks of the elements that have an occasion in
    /// the session's open turn, and the paths the turn's actions touched,
    /// in normal form.
    pub fn file_checks(
        &self,
        session: &SessionId,
    ) -> MemResult<(Vec<FileCheckAsked>, BTreeSet<String>)> {
        self.read_as(Who::Session(session), |txn| {
            let turn = open_turn_row(txn, session)?;
            let folder = txn.session(session)?.and_then(|row| row.working_folder);
            let mut asked = Vec::new();
            let mut seen = BTreeSet::new();
            for occasion in txn.occasions_of_turn(turn.number)? {
                if !seen.insert(occasion.node) {
                    continue;
                }
                let Some(node) = txn.element_node(occasion.node)? else {
                    continue;
                };
                let version = rows::current_version(txn, &node)?;
                if let Some(CheckSpec {
                    check: Check::FileContains { glob, regex },
                    ..
                }) = version.check
                {
                    asked.push(FileCheckAsked {
                        id: version.id,
                        glob: normal_path(&glob, folder.as_deref(), self.env.windows_paths),
                        regex,
                    });
                }
            }
            let mut touched = BTreeSet::new();
            for action in txn.actions_of_turn(turn.number)? {
                if action.acted {
                    touched.extend(action_paths(
                        self.env.config,
                        &action,
                        folder.as_deref(),
                        self.env.windows_paths,
                    ));
                }
            }
            Ok((asked, touched))
        })
    }

    /// Notes the paths of the actions of the session's open turn that have
    /// been carried out (section 18, "Kept folders"): indexed documents
    /// among them are marked, and paths in a kept folder that are not
    /// indexed yet are given back for the caller to read and index.
    pub fn note_actions(&self, session: &SessionId) -> MemResult<TouchedDocuments> {
        self.run_as(Who::Session(session), |txn, _| {
            let Ok(turn) = open_turn_row(txn, session) else {
                return Ok(TouchedDocuments::default());
            };
            let folder = txn.session(session)?.and_then(|row| row.working_folder);
            let mut paths = BTreeSet::new();
            for action in txn.actions_of_turn(turn.number)? {
                if action.acted {
                    paths.extend(action_paths(
                        self.env.config,
                        &action,
                        folder.as_deref(),
                        self.env.windows_paths,
                    ));
                }
            }
            Ok(note_action_paths(
                txn,
                &self.env,
                &paths,
                folder.as_deref(),
            )?)
        })
    }
}
