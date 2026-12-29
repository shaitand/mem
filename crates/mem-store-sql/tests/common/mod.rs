// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! What the tests of the store on disk share: a folder of its own for each
//! test, outside the project and removed afterwards, and a store in it.

// Each test file takes what it needs.
#![allow(dead_code)]

use mem_store_sql::{SqlOptions, SqlStore};
use mem_types::{IdKind, Store, StoreError, StoreResult, StoreSyncSetting, Txn};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A temporary folder, removed when it is dropped.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// Makes a new, empty folder under the system's temporary folder.
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "mem-store-sql-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("a temporary folder for the test");
        TempDir { path }
    }

    /// The path of a file in the folder.
    pub fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    /// The folder itself.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The options the tests open a store with, but for the sync setting. A
/// writer is given a long wait for its turn: on a machine busy with other
/// work a writer that is only standing in line must not count as one that
/// lost, and no test here is about the length of the wait.
pub fn options(sync: StoreSyncSetting) -> SqlOptions {
    SqlOptions {
        sync,
        writer_wait: std::time::Duration::from_secs(120),
        ..SqlOptions::default()
    }
}

/// A new store in a folder of its own. The store is closed and the folder
/// removed when this is dropped.
pub struct TempStore {
    // Dropped before the folder is removed.
    store: SqlStore,
    dir: TempDir,
}

impl TempStore {
    /// A new, empty store.
    pub fn new(sync: StoreSyncSetting) -> Self {
        let dir = TempDir::new("store");
        let store = SqlStore::open(dir.file("store.db"), &options(sync)).expect("a new store");
        TempStore { store, dir }
    }

    /// The store itself.
    pub fn sql(&self) -> &SqlStore {
        &self.store
    }

    /// The folder the store is in.
    pub fn dir(&self) -> &TempDir {
        &self.dir
    }
}

impl Store for TempStore {
    fn begin(&self) -> StoreResult<Box<dyn Txn + '_>> {
        self.store.begin()
    }

    fn begin_write(&self) -> StoreResult<Box<dyn Txn + '_>> {
        self.store.begin_write()
    }

    fn begin_read(&self) -> StoreResult<Box<dyn Txn + '_>> {
        self.store.begin_read()
    }

    fn next_id(&self, kind: IdKind) -> StoreResult<u64> {
        self.store.next_id(kind)
    }
}

/// Runs one operation to its commit, again from fresh reads for as long as
/// it loses a conflict, as the engine's retry loop does. Gives how many
/// times it was run again.
pub fn run_until_committed(
    store: &dyn Store,
    operation: &dyn Fn(&mut dyn Txn) -> StoreResult<()>,
) -> u32 {
    let mut again = 0;
    loop {
        // A writer whose wait for its turn ran out has lost a conflict
        // like any other: nothing of its was acknowledged.
        let done = store
            .begin()
            .and_then(|mut txn| operation(txn.as_mut()).and_then(|()| txn.commit()));
        match done {
            Ok(()) => return again,
            Err(StoreError::Conflict) => {
                again += 1;
                assert!(again < 1_000, "the operation never stopped conflicting");
            }
            Err(other) => panic!("the store failed: {other}"),
        }
    }
}

/// Every row of every table of a store, by `scan` in batches: what the
/// engine-neutral export reads.
pub fn export(store: &dyn Store, batch: usize) -> Vec<mem_types::Row> {
    let txn = store.begin_read().expect("begin");
    let mut rows = Vec::new();
    for table in mem_types::Table::ALL {
        let mut offset = 0_u64;
        loop {
            let page = txn.scan(table, offset, batch).expect("scan");
            offset += page.len() as u64;
            let last = page.len() < batch;
            rows.extend(page);
            if last {
                break;
            }
        }
        assert_eq!(txn.count(table).expect("count"), offset, "{table:?}");
    }
    rows
}

/// Puts rows into a store in batches, one transaction each: what the
/// engine-neutral import does.
pub fn import(store: &dyn Store, rows: &[mem_types::Row], batch: usize) {
    for part in rows.chunks(batch) {
        let mut txn = store.begin_write().expect("begin");
        for row in part {
            txn.put_row(row).expect("put_row");
        }
        txn.commit().expect("commit");
    }
}

/// A new, empty store of several shards in a folder of its own.
pub struct TempSharded {
    store: mem_store_sql::ShardedStore,
    dir: TempDir,
}

impl TempSharded {
    pub fn new(sync: StoreSyncSetting, shards: usize) -> Self {
        let dir = TempDir::new("sharded");
        let paths = mem_store_sql::shard_paths(dir.path(), shards);
        let store = mem_store_sql::ShardedStore::open(&paths, &options(sync)).expect("a new store");
        TempSharded { store, dir }
    }

    pub fn sharded(&self) -> &mem_store_sql::ShardedStore {
        &self.store
    }

    pub fn dir(&self) -> &TempDir {
        &self.dir
    }
}

impl Store for TempSharded {
    fn begin(&self) -> StoreResult<Box<dyn Txn + '_>> {
        self.store.begin()
    }

    fn begin_write(&self) -> StoreResult<Box<dyn Txn + '_>> {
        self.store.begin_write()
    }

    fn begin_read(&self) -> StoreResult<Box<dyn Txn + '_>> {
        self.store.begin_read()
    }

    fn next_id(&self, kind: IdKind) -> StoreResult<u64> {
        self.store.next_id(kind)
    }
}
