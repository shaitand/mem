// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Records (SPEC.md section 21).
//!
//! Implemented here: the exposure record a pending read, a query, a list
//! and a look each write, and the `fetched` occasion that a memory command
//! opens when it names a live element with no occasion in the turn
//! (section 4, "Occasion"). An exposure record changes no field of an
//! occasion record, and a command that carries no session opens no
//! occasion (section 30.2).
//!
//! The offered occasions of a point are written by the `offer` module. The
//! fields an occasion record gains at the close of its turn and of its
//! round, and the command log, belong to the parts that close turns and
//! apply requests.

use crate::rows;
use crate::transaction::IdPool;
use mem_types::{
    ElementNode, ExposureDetail, ExposureId, ExposureRecord, IdKind, MemResult, OccasionId,
    OccasionRecord, OccasionSource, RoundNo, SessionId, Showing, ShowingKind, StoreWide, TurnNo,
    TurnRow, Txn,
};

/// Where a memory command came from: its session, if it carried one, and
/// the step that made it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Origin<'a> {
    /// The session of the request. A command with none is recorded as
    /// exposure and opens no occasion (section 30.2).
    pub session: Option<&'a SessionId>,
    /// The step that made the command, numbered within the turn.
    pub step: Option<u64>,
}

/// The open turn of the session a command came from, if it has one.
pub fn open_turn_of(txn: &dyn Txn, origin: &Origin<'_>) -> MemResult<Option<TurnRow>> {
    let Some(session) = origin.session else {
        return Ok(None);
    };
    let Some(row) = txn.session(session)? else {
        return Ok(None);
    };
    let Some(number) = row.open_turn else {
        return Ok(None);
    };
    Ok(txn.turn(number)?.filter(|turn| turn.open))
}

/// Writes one exposure record (section 21): a pending read, a query, a
/// list, a look, or a command with no session. It opens no occasion and
/// changes nothing else.
pub fn write_exposure(
    txn: &mut dyn Txn,
    ids: &mut IdPool<'_>,
    now: RoundNo,
    origin: &Origin<'_>,
    turn: Option<TurnNo>,
    detail: ExposureDetail,
) -> MemResult<ExposureId> {
    let id = ExposureId(ids.take(IdKind::Exposure)?);
    txn.put_exposure(&ExposureRecord {
        seat: rows::seat(txn),
        id,
        session: origin.session.cloned(),
        turn,
        step: origin.step,
        round_no: now,
        detail,
    })?;
    Ok(id)
}

/// Opens a `fetched` occasion for an element a memory command names, at
/// the step of the command, when the element is live and has no occasion
/// in the turn (sections 4 and 10: the model reached the element itself).
/// Gives the occasion opened, or none where the element already has one or
/// is not live.
///
/// A `fetched` showing has `c = 0` (section 8). `mark_shown` sets
/// `last_shown` to the turn, as for a showing of any kind; a write passes
/// `false` for the element it has just made, which stays never shown
/// (section 19).
pub fn open_fetched(
    txn: &mut dyn Txn,
    ids: &mut IdPool<'_>,
    wide: &StoreWide,
    node: &ElementNode,
    turn: &TurnRow,
    step: Option<u64>,
    mark_shown: bool,
) -> MemResult<Option<OccasionId>> {
    if !node.state.is_live() {
        return Ok(None);
    }
    let has_one = txn
        .occasions_of_turn(turn.number)?
        .iter()
        .any(|occasion| occasion.node == node.node);
    if has_one {
        return Ok(None);
    }
    let id = OccasionId(ids.take(IdKind::Occasion)?);
    txn.put_occasion(&OccasionRecord {
        seat: rows::seat(txn),
        id,
        element: node.current,
        node: node.node,
        session: Some(turn.session.clone()),
        source: OccasionSource::Work,
        turn: Some(turn.number),
        round: Some(turn.round),
        opened_step: step,
        showing: Showing {
            kind: ShowingKind::Fetched,
            ring: None,
            c: 0.0,
            context: turn.context.clone(),
            ..Showing::default()
        },
        meaning_by: wide.meaning_by.clone(),
        ..OccasionRecord::default()
    })?;
    if mark_shown && node.last_shown != Some(turn.number) {
        let mut row = node.clone();
        row.last_shown = Some(turn.number);
        txn.put_element_node(&row)?;
    }
    Ok(Some(id))
}
