// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! A writer kept waiting by a slow one (SPEC.md section 22.1, rule 3, and
//! section 22.2): the engine's operation on the store the program uses.

use mem_core::transaction::{self, IdPool};
use mem_store_sql::{ShardedStore, SqlOptions, shard_paths};
use mem_types::{Config, MemError, Store, StoreSyncSetting};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A folder of its own under the system's temporary folder, removed when
/// it is dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("mem-waits-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a folder for the test");
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How many writers of the store gave up waiting for their turn.
fn gave_up(store: &ShardedStore) -> u64 {
    store
        .stats()
        .iter()
        .map(|shard| shard.writers_gave_up)
        .sum()
}

#[test]
fn r22_1_3_an_operation_kept_waiting_by_a_slow_writer_is_done_when_its_turn_comes() {
    let folder = Folder::new("slow-writer");
    let options = SqlOptions {
        sync: StoreSyncSetting::Normal,
        writer_wait: Duration::from_millis(100),
        ..SqlOptions::default()
    };
    let store = ShardedStore::open(&shard_paths(&folder.0, 4), &options).expect("a new store");
    let config = Config::default();
    let add_one = |store: &ShardedStore| -> Result<u64, MemError> {
        let mut ids = IdPool::new(store);
        transaction::run(store, &config, &mut ids, |txn, _| {
            let was: u64 = txn
                .meta("counter")?
                .map_or(0, |text| text.parse().expect("a number"));
            txn.put_meta("counter", &(was + 1).to_string())?;
            Ok(was + 1)
        })
    };
    assert_eq!(add_one(&store).expect("nobody is in the way"), 1);

    std::thread::scope(|scope| {
        let (held, is_held) = std::sync::mpsc::channel();
        let store = &store;
        scope.spawn(move || {
            // A writer that is slow: it holds every turn until the one
            // behind it has given up waiting three times over, which is a
            // first run and two more that could not so much as begin.
            let mut slow = store.begin_write().expect("every turn to write");
            slow.put_meta("slow", "done").expect("a write");
            let before = gave_up(store);
            held.send(()).expect("the test listens");
            let until = Instant::now() + Duration::from_secs(60);
            while gave_up(store) < before + 3 && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
            slow.commit().expect("the slow writer commits");
        });
        is_held.recv().expect("the slow writer holds the turns");
        // No conflict reaches the one who asked: the operation stands in
        // line again and is done when its turn comes.
        assert_eq!(add_one(store).expect("done once the slow writer ended"), 2);
    });
    let after = store.begin_read().expect("a reader");
    assert_eq!(after.meta("counter").expect("a read").as_deref(), Some("2"));
    assert_eq!(after.meta("slow").expect("a read").as_deref(), Some("done"));
}
