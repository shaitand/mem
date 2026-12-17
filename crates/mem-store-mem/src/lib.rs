// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The storage interface of SPEC.md section 22 held in memory.
//!
//! [`MemStore`] implements `mem_types::Store` with real transactions
//! (section 22.1, rules 2 and 3):
//!
//! - a transaction sees the store as it stood when it began, plus its own
//!   writes;
//! - its writes are invisible to every other transaction until it commits;
//! - rolling it back, or dropping it, discards them;
//! - two transactions that wrote the same row conflict: the one that commits
//!   second fails with `StoreError::Conflict` and none of its writes is
//!   kept, so the rule "run it again from fresh reads" can be tested.
//!
//! It lets writers proceed together and finds conflicts by row at commit,
//! which is the harder of the two cases section 22.1, rule 3 names. Nothing
//! is written to disk: it is for tests of the engine, and it is the
//! reference a backend on disk is compared with.

#![forbid(unsafe_code)]

pub mod conformance;
mod shelf;
mod txn;

use mem_types::{IdKind, Store, StoreResult, Txn};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A store held in memory. Cloning is not offered: share it by reference or
/// in an `Arc`. It is `Send` and `Sync`, and several threads may each hold a
/// transaction at once.
#[derive(Default)]
pub struct MemStore {
    inner: Mutex<Inner>,
}

/// Everything behind the lock.
#[derive(Default)]
struct Inner {
    /// The committed rows of every table.
    tables: txn::Committed,
    /// The stamp of the last commit that wrote anything.
    stamp: u64,
    /// The next id of each kind; a kind not yet asked for starts at 1.
    next: BTreeMap<IdKind, u64>,
    /// How many transactions are open.
    open: usize,
}

impl MemStore {
    /// An empty store. Its store-wide row is absent until one is written.
    pub fn new() -> Self {
        MemStore::default()
    }

    /// The lock. A thread that panicked while holding it cannot have left
    /// the tables half written: a commit checks first and then only moves
    /// rows, so the picture behind a poisoned lock is still whole.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many transactions are open. For tests of callers that must not
    /// leave one behind.
    pub fn open_transactions(&self) -> usize {
        self.lock().open
    }
}

impl Store for MemStore {
    fn begin(&self) -> StoreResult<Box<dyn Txn + '_>> {
        let mut inner = self.lock();
        inner.open += 1;
        Ok(Box::new(txn::MemTxn::new(
            self,
            inner.stamp,
            inner.tables.working(),
        )))
    }

    fn next_id(&self, kind: IdKind) -> StoreResult<u64> {
        let mut inner = self.lock();
        let next = inner.next.entry(kind).or_insert(1);
        let id = *next;
        *next = id.saturating_add(1);
        Ok(id)
    }
}

impl Inner {
    /// Raises each id counter past the greatest id now stored, so that rows
    /// written with ids of their own (an import) are never given again.
    fn raise_counters(&mut self) {
        for kind in IdKind::ALL {
            if let Some(greatest) = self.tables.greatest_id(kind) {
                let next = self.next.entry(kind).or_insert(1);
                *next = (*next).max(greatest.saturating_add(1));
            }
        }
    }
}
