// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The counters behind `Store::next_id` (SPEC.md section 4): ids start at
//! 1, rise, and are never given twice, across restarts and after a killed
//! process, without a disk sync for each id.
//!
//! For each kind of id the file holds a **mark**: every id below the mark
//! may have been given out. An id is given only from below the mark, so
//! giving one is a step of a counter in memory and touches no disk. The
//! mark is kept ahead of the counter:
//!
//! - when the store opens, the counter starts at the greater of the stored
//!   mark and the greatest stored id plus 1, and the mark is written
//!   [`BLOCK`] beyond it;
//! - every commit that finds the mark less than [`LOW_WATER`] ahead writes
//!   it [`BLOCK`] ahead again, in the same transaction, so it costs no sync
//!   of its own;
//! - a burst that still uses up the room before any commit raises the mark
//!   in one small transaction of its own: one sync for a block of ids;
//! - a commit that stored rows with ids of their own (an import) raises the
//!   counter and the mark past them;
//! - when the store is closed in good order the mark is written back to
//!   exactly the counter, so a clean restart leaves no gap.
//!
//! After a killed process the counter starts at the mark, past every id the
//! dead process can have given; the ids between its last one and the mark
//! are skipped and never used.

use crate::codec::MAX_ID;
use mem_types::{IdKind, StoreError, StoreResult};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// How far beyond the counter a mark is written.
pub(crate) const BLOCK: u64 = 1024;

/// A commit raises a mark that is less than this ahead of its counter.
pub(crate) const LOW_WATER: u64 = 256;

/// How many kinds of id there are.
pub(crate) const KINDS: usize = IdKind::ALL.len();

/// The greatest id of each kind that one transaction stored; 0 for none.
pub(crate) type Greatest = [u64; KINDS];

/// The place of a kind in [`Greatest`] and in `IdKind::ALL`.
pub(crate) fn slot(kind: IdKind) -> usize {
    match kind {
        IdKind::Node => 0,
        IdKind::Element => 1,
        IdKind::Chunk => 2,
        IdKind::Document => 3,
        IdKind::Turn => 4,
        IdKind::Round => 5,
        IdKind::Point => 6,
        IdKind::Occasion => 7,
        IdKind::Pass => 8,
        IdKind::Exposure => 9,
        IdKind::Command => 10,
    }
}

#[derive(Clone, Copy, Debug)]
struct Counter {
    /// The next id to give.
    next: u64,
    /// The mark as the file holds it.
    mark: u64,
}

/// A mark to be written for one kind.
pub(crate) type Mark = (IdKind, u64);

/// The counters of one open store.
pub(crate) struct Ids {
    counters: Mutex<[Counter; KINDS]>,
}

/// The mark that leaves a block of room above `next`.
fn mark_beyond(next: u64) -> u64 {
    next.saturating_add(BLOCK).min(MAX_ID + 1)
}

impl Ids {
    /// The counters of a store being opened, from where each kind starts
    /// (the greater of its stored mark and its greatest stored id plus 1),
    /// and the marks to write before any id is given.
    pub(crate) fn opening(starts: [u64; KINDS]) -> (Ids, Vec<Mark>) {
        let mut counters = [Counter { next: 1, mark: 1 }; KINDS];
        let mut marks = Vec::with_capacity(KINDS);
        for kind in IdKind::ALL {
            let next = starts[slot(kind)].max(1);
            let mark = mark_beyond(next);
            // Until the marks are known to be in the file nothing is given:
            // the counter stands at its mark.
            counters[slot(kind)] = Counter { next, mark: next };
            marks.push((kind, mark));
        }
        (
            Ids {
                counters: Mutex::new(counters),
            },
            marks,
        )
    }

    fn lock(&self) -> MutexGuard<'_, [Counter; KINDS]> {
        self.counters.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next id of a kind, if one can be given from below the mark.
    /// `None` means the mark must be raised first.
    pub(crate) fn give(&self, kind: IdKind) -> StoreResult<Option<u64>> {
        let mut counters = self.lock();
        let counter = &mut counters[slot(kind)];
        if counter.next > MAX_ID {
            return Err(used_up(kind));
        }
        if counter.next >= counter.mark {
            return Ok(None);
        }
        let id = counter.next;
        counter.next += 1;
        Ok(Some(id))
    }

    /// The next id of a kind, given from above the mark. For the thread
    /// that holds the turn to write: its own commit writes the mark past
    /// this id, and if it never commits the id is in no stored row. And
    /// for a thread that must not stand in this store's line because it
    /// holds the turn on a higher shard: the next commit here writes the
    /// mark, and until then the id is covered by the shard that stores the
    /// row, whose own commit raises its counter and its mark past every id
    /// it stores; the next id of a store of several shards is the
    /// greatest any shard would give.
    pub(crate) fn give_beyond_mark(&self, kind: IdKind) -> StoreResult<u64> {
        let mut counters = self.lock();
        let counter = &mut counters[slot(kind)];
        if counter.next > MAX_ID {
            return Err(used_up(kind));
        }
        let id = counter.next;
        counter.next += 1;
        Ok(id)
    }

    /// The mark to write for a kind whose room is used up, or `None` if it
    /// has room again.
    pub(crate) fn mark_wanted(&self, kind: IdKind) -> Option<Mark> {
        let counters = self.lock();
        let counter = counters[slot(kind)];
        (counter.next >= counter.mark).then(|| (kind, mark_beyond(counter.next)))
    }

    /// The marks a commit writes with its own rows: for every kind whose
    /// room has run low, or whose greatest stored id the transaction raised
    /// past the room.
    pub(crate) fn marks_for_commit(&self, stored: &Greatest) -> Vec<Mark> {
        let counters = self.lock();
        let mut marks = Vec::new();
        for kind in IdKind::ALL {
            let counter = counters[slot(kind)];
            let next = counter.next.max(stored[slot(kind)].saturating_add(1));
            if counter.mark < next.saturating_add(LOW_WATER).min(MAX_ID + 1) {
                marks.push((kind, mark_beyond(next)));
            }
        }
        marks
    }

    /// Takes in what a commit made durable: the marks it wrote, and the ids
    /// of the rows it stored, which are never given again.
    pub(crate) fn committed(&self, stored: &Greatest, marks: &[Mark]) {
        let mut counters = self.lock();
        for kind in IdKind::ALL {
            let counter = &mut counters[slot(kind)];
            counter.next = counter.next.max(stored[slot(kind)].saturating_add(1));
        }
        for (kind, mark) in marks {
            let counter = &mut counters[slot(*kind)];
            counter.mark = counter.mark.max(*mark);
        }
    }

    /// The marks to write when the store closes in good order: exactly the
    /// counters. After this no id is given without raising a mark again.
    pub(crate) fn closing(&self) -> Vec<Mark> {
        let mut counters = self.lock();
        let mut marks = Vec::with_capacity(KINDS);
        for kind in IdKind::ALL {
            let counter = &mut counters[slot(kind)];
            counter.mark = counter.next;
            marks.push((kind, counter.next));
        }
        marks
    }
}

fn used_up(kind: IdKind) -> StoreError {
    StoreError::Engine(format!("every id of the kind {kind:?} has been given"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(starts: [u64; KINDS]) -> Ids {
        let (ids, marks) = Ids::opening(starts);
        ids.committed(&[0; KINDS], &marks);
        ids
    }

    #[test]
    fn r4_ids_start_at_1_and_rise() {
        let ids = opened([0; KINDS]);
        for kind in IdKind::ALL {
            assert_eq!(ids.give(kind).unwrap(), Some(1));
            assert_eq!(ids.give(kind).unwrap(), Some(2));
        }
    }

    #[test]
    fn r4_no_id_is_given_until_its_mark_is_in_the_file() {
        let (ids, marks) = Ids::opening([7; KINDS]);
        assert_eq!(ids.give(IdKind::Turn).unwrap(), None);
        assert_eq!(marks[slot(IdKind::Turn)], (IdKind::Turn, 7 + BLOCK));
        ids.committed(&[0; KINDS], &marks);
        assert_eq!(ids.give(IdKind::Turn).unwrap(), Some(7));
    }

    #[test]
    fn r4_an_id_is_only_given_from_below_the_mark() {
        let ids = opened([1; KINDS]);
        for expected in 1..=BLOCK {
            assert_eq!(ids.give(IdKind::Point).unwrap(), Some(expected));
        }
        // The room is used up: the mark must be raised, by a block.
        assert_eq!(ids.give(IdKind::Point).unwrap(), None);
        let (kind, mark) = ids.mark_wanted(IdKind::Point).unwrap();
        assert_eq!((kind, mark), (IdKind::Point, 1 + 2 * BLOCK));
        ids.committed(&[0; KINDS], &[(kind, mark)]);
        assert_eq!(ids.mark_wanted(IdKind::Point), None);
        assert_eq!(ids.give(IdKind::Point).unwrap(), Some(BLOCK + 1));
        // Another kind was not touched.
        assert_eq!(ids.give(IdKind::Pass).unwrap(), Some(1));
    }

    #[test]
    fn r4_a_commit_keeps_the_mark_ahead_so_that_giving_needs_no_sync() {
        let ids = opened([1; KINDS]);
        assert!(ids.marks_for_commit(&[0; KINDS]).is_empty(), "room enough");
        for _ in 0..(BLOCK - LOW_WATER) {
            ids.give(IdKind::Occasion).unwrap().unwrap();
        }
        assert!(ids.marks_for_commit(&[0; KINDS]).is_empty(), "just enough");
        let last = ids.give(IdKind::Occasion).unwrap().unwrap();
        let marks = ids.marks_for_commit(&[0; KINDS]);
        assert_eq!(marks, [(IdKind::Occasion, last + 1 + BLOCK)]);
        ids.committed(&[0; KINDS], &marks);
        assert!(ids.marks_for_commit(&[0; KINDS]).is_empty());
    }

    #[test]
    fn r4_rows_stored_with_ids_of_their_own_raise_the_counter_and_the_mark() {
        let ids = opened([1; KINDS]);
        ids.give(IdKind::Turn).unwrap();
        let mut stored = [0; KINDS];
        stored[slot(IdKind::Turn)] = 500_000;
        stored[slot(IdKind::Node)] = 3;
        let marks = ids.marks_for_commit(&stored);
        assert_eq!(marks, [(IdKind::Turn, 500_001 + BLOCK)]);
        ids.committed(&stored, &marks);
        assert_eq!(ids.give(IdKind::Turn).unwrap(), Some(500_001));
        assert_eq!(ids.give(IdKind::Node).unwrap(), Some(4));
    }

    #[test]
    fn r4_a_clean_close_leaves_no_gap_and_a_kill_skips_to_the_mark() {
        let ids = opened([1; KINDS]);
        for _ in 0..10 {
            ids.give(IdKind::Command).unwrap();
        }
        // Killed here: the file still holds the mark written at opening.
        let after_kill = opened([1 + BLOCK; KINDS]);
        assert_eq!(after_kill.give(IdKind::Command).unwrap(), Some(1 + BLOCK));
        // Closed in good order instead: the mark is the counter itself.
        let marks = ids.closing();
        assert_eq!(marks[slot(IdKind::Command)], (IdKind::Command, 11));
        assert_eq!(ids.give(IdKind::Command).unwrap(), None, "closed");
        let reopened = opened([11; KINDS]);
        assert_eq!(reopened.give(IdKind::Command).unwrap(), Some(11));
    }

    #[test]
    fn ids_end_at_the_greatest_the_store_holds_and_are_then_refused() {
        let ids = opened([MAX_ID - 1; KINDS]);
        assert_eq!(ids.give(IdKind::Chunk).unwrap(), Some(MAX_ID - 1));
        assert_eq!(ids.give(IdKind::Chunk).unwrap(), Some(MAX_ID));
        assert!(matches!(
            ids.give(IdKind::Chunk),
            Err(StoreError::Engine(_))
        ));
        assert!(matches!(
            ids.give_beyond_mark(IdKind::Chunk),
            Err(StoreError::Engine(_))
        ));
    }

    #[test]
    fn the_slots_follow_the_order_of_the_kinds() {
        for (place, kind) in IdKind::ALL.into_iter().enumerate() {
            assert_eq!(slot(kind), place);
        }
    }
}
