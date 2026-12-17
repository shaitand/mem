// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! One operation, one transaction (SPEC.md section 22.1, rules 2 to 8).
//!
//! Implemented here: the ids an operation takes before its transaction and
//! uses again when it is run again ([`IdPool`]); running an operation in one
//! transaction and running it again from fresh reads when its commit loses a
//! conflict, up to `STORE_RETRY` times, then the error `conflict` with no
//! change ([`run`], rules 2 and 3); and the counter `seq` that every
//! operation that changes what is learned raises by 1, so that any two of
//! them conflict and commit one after the other ([`bump_seq`], rule 7).
//!
//! Left for the part that applies requests: the request record of rule 4
//! and the batching of bulk work other than indexing and recomputing.

use crate::rows;
use mem_types::{
    Config, IdKind, MemError, MemResult, Store, StoreError, StoreResult, StoreWide, Txn,
};
use std::collections::BTreeMap;

/// The ids one operation uses. An id is taken from the store the first time
/// it is asked for, outside any transaction, and the same ids are given
/// again, in the same order, when the operation is run again after a
/// conflict: the operation stays a function of the stored state and its own
/// inputs (section 22.1, rule 3).
pub struct IdPool<'s> {
    store: &'s dyn Store,
    taken: BTreeMap<IdKind, Vec<u64>>,
    used: BTreeMap<IdKind, usize>,
}

impl<'s> IdPool<'s> {
    /// A pool that takes its ids from `store`.
    pub fn new(store: &'s dyn Store) -> Self {
        IdPool {
            store,
            taken: BTreeMap::new(),
            used: BTreeMap::new(),
        }
    }

    /// The next id of this kind for the present run of the operation.
    pub fn take(&mut self, kind: IdKind) -> StoreResult<u64> {
        let used = self.used.entry(kind).or_insert(0);
        let taken = self.taken.entry(kind).or_default();
        let id = match taken.get(*used) {
            Some(id) => *id,
            None => {
                let id = self.store.next_id(kind)?;
                taken.push(id);
                id
            }
        };
        *used += 1;
        Ok(id)
    }

    /// Starts the operation again: the ids already taken are given again in
    /// the same order.
    pub fn rewind(&mut self) {
        self.used.clear();
    }
}

/// Adds 1 to `seq` in the store-wide row and gives the row as written
/// (section 22.1, rule 7). Every operation that changes what is learned
/// calls this once: a turn close, a round close, a fade call, the end of an
/// idle pass, a write and a revision. Any two of them therefore write the
/// same row and conflict.
pub fn bump_seq(txn: &mut dyn Txn, config: &Config) -> StoreResult<StoreWide> {
    let mut wide = rows::store_wide(txn, config)?;
    wide.seq = wide.seq.saturating_add(1);
    txn.put_store_wide(&wide)?;
    Ok(wide)
}

/// Runs one operation as one transaction (section 22.1, rule 2): it is
/// applied whole or not at all. When the commit, or any read or write
/// inside, loses a conflict with another writer, the transaction is rolled
/// back and the operation is run again from fresh reads with the same ids,
/// up to `STORE_RETRY` times; after that it fails with the error `conflict`
/// and nothing is changed (rule 3). Any other error rolls the transaction
/// back and is returned.
pub fn run<T>(
    store: &dyn Store,
    config: &Config,
    ids: &mut IdPool<'_>,
    mut operation: impl FnMut(&mut dyn Txn, &mut IdPool<'_>) -> MemResult<T>,
) -> MemResult<T> {
    let mut runs_left = config.store_retry.saturating_add(1);
    loop {
        runs_left -= 1;
        ids.rewind();
        let mut txn = store.begin()?;
        let outcome = match operation(txn.as_mut(), ids) {
            Ok(value) => txn.commit().map(|()| value).map_err(MemError::from),
            Err(error) => {
                // The error of the operation is the one to report; a roll
                // back that fails leaves nothing behind either way.
                let _ = txn.roll_back();
                Err(error)
            }
        };
        match outcome {
            Err(MemError::Store(StoreError::Conflict)) if runs_left > 0 => continue,
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::World;
    use mem_types::{ErrorCode, MetaRow, Row};

    #[test]
    fn r22_1_3_ids_are_taken_once_and_given_again_when_the_operation_is_run_again() {
        let world = World::new();
        let mut ids = world.ids();
        let a = ids.take(IdKind::Node).unwrap();
        let b = ids.take(IdKind::Node).unwrap();
        let c = ids.take(IdKind::Element).unwrap();
        assert_ne!(a, b);
        ids.rewind();
        assert_eq!(ids.take(IdKind::Node).unwrap(), a);
        assert_eq!(ids.take(IdKind::Element).unwrap(), c);
        assert_eq!(ids.take(IdKind::Node).unwrap(), b);
        let d = ids.take(IdKind::Node).unwrap();
        assert!(d != a && d != b, "a run that needs more ids takes new ones");
    }

    #[test]
    fn r22_1_2_an_operation_that_fails_changes_nothing() {
        let world = World::new();
        let mut ids = world.ids();
        let result: MemResult<()> = run(&world.store, &world.config, &mut ids, |txn, _| {
            txn.put_meta("k", "v")?;
            Err(MemError::refused(ErrorCode::BadArgument, "no"))
        });
        assert_eq!(result.unwrap_err().code(), Some(ErrorCode::BadArgument));
        assert_eq!(world.begin().meta("k").unwrap(), None);
        assert_eq!(world.store.open_transactions(), 0);
    }

    #[test]
    fn r22_1_3_a_lost_conflict_is_run_again_from_fresh_reads() {
        let world = World::new();
        let mut ids = world.ids();
        let mut runs = 0;
        let seen = run(&world.store, &world.config, &mut ids, |txn, _| {
            runs += 1;
            let before = txn.meta("counter")?.unwrap_or_default();
            if runs == 1 {
                // Another writer commits the same row while this one is open.
                let mut other = world.begin();
                other.put_meta("counter", "other")?;
                other.commit()?;
            }
            txn.put_meta("counter", &format!("{before}+mine"))?;
            Ok(before)
        })
        .unwrap();
        assert_eq!(runs, 2);
        assert_eq!(seen, "other", "the second run read what the other wrote");
        assert_eq!(
            world.begin().meta("counter").unwrap().as_deref(),
            Some("other+mine")
        );
    }

    #[test]
    fn r22_1_3_after_store_retry_runs_the_operation_fails_with_conflict_and_no_change() {
        let mut world = World::new();
        world.config.store_retry = 2;
        let mut ids = world.ids();
        let mut runs = 0;
        let result: MemResult<()> = run(&world.store, &world.config, &mut ids, |txn, _| {
            runs += 1;
            let mut other = world.begin();
            other.put_meta("counter", &format!("other{runs}"))?;
            other.commit()?;
            txn.put_meta("counter", "mine")?;
            Ok(())
        });
        assert_eq!(runs, 3, "one run and STORE_RETRY more");
        assert_eq!(result.unwrap_err().code(), Some(ErrorCode::Conflict));
        assert_eq!(
            world.begin().meta("counter").unwrap().as_deref(),
            Some("other3")
        );
    }

    #[test]
    fn r22_1_7_operations_that_change_what_is_learned_conflict_on_seq() {
        let world = World::new();
        let mut first = world.begin();
        let mut second = world.begin();
        let a = bump_seq(first.as_mut(), &world.config).unwrap();
        let b = bump_seq(second.as_mut(), &world.config).unwrap();
        assert_eq!((a.seq, b.seq), (1, 1));
        // They touch nothing else in common.
        first
            .put_row(&Row::Meta(MetaRow {
                key: "a".into(),
                value: "1".into(),
            }))
            .unwrap();
        first.commit().unwrap();
        assert_eq!(second.commit(), Err(StoreError::Conflict));
        assert_eq!(world.begin().store_wide().unwrap().unwrap().seq, 1);
    }
}
