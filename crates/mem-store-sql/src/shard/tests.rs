// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Tests of the store of several shards that need to see inside it. The
//! storage kit, many writers and killed processes are in `tests/sharded.rs`.

use super::*;
use crate::testdir::TestDir;
use mem_types::StoreSyncSetting;

fn options() -> SqlOptions {
    SqlOptions {
        sync: StoreSyncSetting::Normal,
        ..SqlOptions::default()
    }
}

fn open(dir: &TestDir, shards: usize) -> ShardedStore {
    ShardedStore::open(&shard_paths(dir.path(), shards), &options()).expect("the store opens")
}

fn keys(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("key-{i}")).collect()
}

/// What the store keeps for itself on every shard, without the layout.
fn own_keys(store: &ShardedStore) -> Vec<String> {
    (0..store.shard_count())
        .flat_map(|k| store.own_rows(k).expect("own rows"))
        .map(|row| row.key)
        .filter(|key| key != LAYOUT)
        .collect()
}

#[test]
fn the_hash_is_fnv_1a_and_does_not_change() {
    // Published test values of 64-bit FNV-1a for "a" and "foobar".
    assert_eq!(hash(b'a', b""), 0xaf63_dc4c_8601_ec8c);
    assert_eq!(hash(b'f', b"oobar"), 0x8594_4171_f739_67e8);
}

#[test]
fn rows_spread_over_every_shard() {
    let dir = TestDir::new("spread");
    let store = open(&dir, 4);
    let mut used = BTreeSet::new();
    for node in 1..=64_u64 {
        used.insert(store.of_node(NodeId(node)));
        used.insert(store.of_turn(TurnNo(node)));
    }
    assert_eq!(used.len(), 4);
}

#[test]
fn r22_2_a_commit_stopped_after_its_first_step_is_completed_at_the_next_open() {
    let dir = TestDir::new("stopped");
    let store = open(&dir, 4);
    store.stop_after_coordinator.store(true, Ordering::SeqCst);
    let mut txn = store.begin().expect("begin");
    for key in keys(16) {
        txn.put_meta(&key, "whole").expect("put");
    }
    assert!(txn.commit().is_err(), "the test stops the commit half way");
    // Half way: at least one shard lacks its part.
    let reader = store.begin_read().expect("begin");
    let there = keys(16)
        .iter()
        .filter(|key| reader.meta(key).expect("meta").is_some())
        .count();
    drop(reader);
    assert!(there > 0 && there < 16, "{there} of 16 were there");
    drop(store);

    let store = open(&dir, 4);
    let reader = store.begin_read().expect("begin");
    for key in keys(16) {
        assert_eq!(reader.meta(&key).expect("meta").as_deref(), Some("whole"));
    }
    assert_eq!(reader.count(Table::Meta).expect("count"), 16);
    drop(reader);
    assert_eq!(own_keys(&store), Vec::<String>::new());
    assert_eq!(
        store.integrity_check().expect("check"),
        Vec::<String>::new()
    );
}

#[test]
fn r22_2_a_part_already_applied_is_not_applied_twice() {
    let dir = TestDir::new("twice");
    let store = open(&dir, 4);
    let mut txn = store.begin().expect("begin");
    for key in keys(16) {
        txn.put_meta(&key, "first").expect("put");
    }
    txn.commit().expect("commit");
    // The record and the marks of that commit are still there. A later
    // commit changes the rows; opening again must not bring the old ones
    // back.
    assert!(!own_keys(&store).is_empty());
    let mut txn = store.begin().expect("begin");
    txn.put_meta("key-3", "second").expect("put");
    txn.commit().expect("commit");
    drop(store); // Not closed in good order: nothing is cleared away.

    let store = open(&dir, 4);
    let reader = store.begin_read().expect("begin");
    assert_eq!(
        reader.meta("key-3").expect("meta").as_deref(),
        Some("second")
    );
    drop(reader);
    assert_eq!(own_keys(&store), Vec::<String>::new());
}

#[test]
fn the_records_of_finished_commits_are_cleared_away() {
    let dir = TestDir::new("tidy");
    let store = open(&dir, 4);
    for round in 0..(TIDY_EVERY * 2 + 5) {
        let mut txn = store.begin().expect("begin");
        for key in keys(8) {
            txn.put_meta(&key, &round.to_string()).expect("put");
        }
        txn.commit().expect("commit");
    }
    assert_eq!(
        store.commits_over_several_shards(),
        (TIDY_EVERY * 2 + 5) as u64
    );
    // At most what has gathered since the last clearing, on each shard.
    assert!(own_keys(&store).len() < TIDY_EVERY * 4);
    store.close().expect("close");
    let store = open(&dir, 4);
    assert_eq!(own_keys(&store), Vec::<String>::new());
    let reader = store.begin_read().expect("begin");
    assert_eq!(reader.count(Table::Meta).expect("count"), 8);
}

#[test]
fn the_keys_of_the_store_itself_are_out_of_reach() {
    let dir = TestDir::new("reserved");
    let store = open(&dir, 3);
    let mut txn = store.begin().expect("begin");
    assert!(matches!(
        txn.put_meta(LAYOUT, "9/9"),
        Err(StoreError::Constraint(_))
    ));
    assert!(matches!(
        txn.put_meta("", "x"),
        Err(StoreError::Constraint(_))
    ));
    assert!(matches!(
        txn.delete_meta(LAYOUT),
        Err(StoreError::Constraint(_))
    ));
    assert_eq!(txn.meta(LAYOUT).expect("meta"), None);
    assert_eq!(txn.count(Table::Meta).expect("count"), 0);
    assert_eq!(txn.scan(Table::Meta, 0, 10).expect("scan").len(), 0);
}

#[test]
fn r22_2_shard_files_in_another_order_or_number_are_refused() {
    let dir = TestDir::new("layout");
    let paths = shard_paths(dir.path(), 3);
    ShardedStore::open(&paths, &options())
        .expect("a new store")
        .close()
        .expect("close");

    let mut swapped = paths.clone();
    swapped.swap(0, 2);
    assert!(matches!(
        ShardedStore::open(&swapped, &options()),
        Err(StoreError::Corrupt(_))
    ));
    assert!(matches!(
        ShardedStore::open(&paths[..2], &options()),
        Err(StoreError::Corrupt(_))
    ));
    let four = shard_paths(dir.path(), 4);
    assert!(matches!(
        ShardedStore::open(&four, &options()),
        Err(StoreError::Corrupt(_))
    ));
    assert!(
        !four[3].exists(),
        "nothing is created for a store that is refused"
    );
    ShardedStore::open(&paths, &options()).expect("the store as it was made");
}

#[test]
fn a_turn_asked_for_out_of_order_gives_way_and_the_next_run_takes_them_in_order() {
    let dir = TestDir::new("order");
    let store = open(&dir, 4);
    // Two keys on different shards, `low` on the lower one.
    let (mut low, mut high) = (String::new(), String::new());
    for key in keys(64) {
        match store.of_meta(&key) {
            1 if low.is_empty() => low = key,
            3 if high.is_empty() => high = key,
            _ => {}
        }
    }
    std::thread::scope(|scope| {
        let (store, low, high) = (&store, &low, &high);
        let mut other = store.begin().expect("begin");
        other.put_meta(low, "other").expect("put");
        // This thread now holds the turn on shard 1. The thread below takes
        // shard 3, then asks for shard 1 and must not wait for long.
        let done = scope.spawn(move || {
            let mut txn = store.begin().expect("begin");
            txn.put_meta(high, "mine").expect("put");
            let asked = std::time::Instant::now();
            let refused = txn.put_meta(low, "mine");
            assert!(matches!(refused, Err(StoreError::Conflict)));
            assert!(asked.elapsed() < Duration::from_secs(1));
            drop(txn);
            // Run again: the turns are taken lowest first, and this waits
            // for the other transaction to end.
            let mut txn = store.begin().expect("begin");
            txn.put_meta(high, "mine").expect("put");
            txn.put_meta(low, "mine").expect("put");
            txn.commit().expect("commit");
        });
        std::thread::sleep(Duration::from_millis(100));
        other.commit().expect("commit");
        done.join().expect("the thread");
    });
    let reader = store.begin_read().expect("begin");
    assert_eq!(reader.meta(&low).expect("meta").as_deref(), Some("mine"));
    assert_eq!(reader.meta(&high).expect("meta").as_deref(), Some("mine"));
}

#[test]
fn a_backup_is_a_whole_store() {
    let dir = TestDir::new("backup");
    let store = open(&dir, 4);
    let mut txn = store.begin().expect("begin");
    for key in keys(32) {
        txn.put_meta(&key, "kept").expect("put");
    }
    txn.commit().expect("commit");
    let target = dir.path().join("copy");
    store.backup_to(&target).expect("backup");
    assert!(
        store.backup_to(&target).is_err(),
        "a backup never overwrites"
    );

    let copy = ShardedStore::open(&shard_paths(&target, 4), &options()).expect("the copy opens");
    let reader = copy.begin_read().expect("begin");
    assert_eq!(reader.count(Table::Meta).expect("count"), 32);
    drop(reader);
    assert_eq!(copy.integrity_check().expect("check"), Vec::<String>::new());
}

#[test]
fn r22_2_a_store_whose_first_shard_is_gone_is_not_made_anew_over_the_rest() {
    let dir = TestDir::new("first-gone");
    let paths = shard_paths(dir.path(), 3);
    let store = ShardedStore::open(&paths, &options()).expect("a new store");
    let mut txn = store.begin().expect("begin");
    for key in keys(16) {
        txn.put_meta(&key, "kept").expect("put");
    }
    txn.commit().expect("commit");
    store.close().expect("close");

    std::fs::remove_file(&paths[0]).expect("shard 0 is taken away");
    assert!(matches!(
        ShardedStore::open(&paths, &options()),
        Err(StoreError::Corrupt(_))
    ));
}

#[test]
fn r22_2_a_store_left_half_made_is_finished_at_the_next_open() {
    let dir = TestDir::new("half-made");
    let paths = shard_paths(dir.path(), 3);
    // As a kill leaves it: the last shard made and named, the middle one
    // made and not named, shard 0 not there.
    let last = SqlStore::open(&paths[2], &options()).expect("a file");
    write_layout(&last, "2/3").expect("layout");
    last.close().expect("close");
    SqlStore::open(&paths[1], &options())
        .expect("a file")
        .close()
        .expect("close");

    let without_create = SqlOptions {
        create: false,
        ..options()
    };
    assert!(ShardedStore::open(&paths, &without_create).is_err());
    let store = ShardedStore::open(&paths, &options()).expect("the making is finished");
    let mut txn = store.begin().expect("begin");
    for key in keys(16) {
        txn.put_meta(&key, "kept").expect("put");
    }
    txn.commit().expect("commit");
    store.close().expect("close");
    ShardedStore::open(&paths, &without_create).expect("a made store opens");
}

#[test]
fn r22_2_an_id_is_taken_without_standing_in_the_line_of_a_lower_shard_out_of_order() {
    let dir = TestDir::new("ids-out-of-order");
    let store = ShardedStore::open(
        &shard_paths(dir.path(), 4),
        &SqlOptions {
            writer_wait: Duration::from_millis(200),
            ..options()
        },
    )
    .expect("the store opens");
    let kind = IdKind::Occasion;
    let low = store.shards[0].shared();
    // The room for ids on shard 0 is used up: a burst took it, and no
    // commit there has raised the mark since.
    while low.ids.give(kind).expect("an id").is_some() {}
    assert!(low.ids.mark_wanted(kind).is_some());
    std::thread::scope(|scope| {
        let (held, is_held) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let store = &store;
        let other = scope.spawn(move || {
            // Another writer holds the turn on shard 0 and keeps it.
            let mut txn = SqlTxn::writer(store.shards[0].shared())
                .map_err(writer_error)
                .expect("the turn on shard 0");
            txn.put_meta("other", "1").expect("a write");
            held.send(()).expect("the test listens");
            let _ = released.recv_timeout(Duration::from_secs(120));
            Box::new(txn).commit().expect("committed");
        });
        is_held.recv().expect("shard 0 is held");
        // This thread holds the turn on shard 3 and takes an id. It does
        // not wait in the line of shard 0, where the writer ahead could be
        // waiting for shard 3: the id comes at once, from above the mark.
        let mine = SqlTxn::writer(store.shards[3].shared())
            .map_err(writer_error)
            .expect("the turn on shard 3");
        let asked = std::time::Instant::now();
        let gave_up = low.queue.stats().gave_up;
        let id = store.next_id(kind).expect("an id without the line");
        assert!(
            asked.elapsed() < Duration::from_millis(150),
            "{:?}",
            asked.elapsed()
        );
        assert_eq!(
            low.queue.stats().gave_up,
            gave_up,
            "nobody stood in the line"
        );
        assert!(id > crate::ids::BLOCK, "{id}");
        drop(mine);
        release.send(()).expect("the other writer listens");
        other.join().expect("the other writer");
    });
    // The commit on shard 0 wrote its mark past the id: it has room again,
    // and no id is given twice.
    assert!(low.ids.mark_wanted(kind).is_none());
    assert!(store.next_id(kind).expect("the next id") > crate::ids::BLOCK + 1);
    // A thread that holds no turn stands in the line as before.
    while low.ids.give(kind).expect("an id").is_some() {}
    let turns = low.queue.stats().turns;
    store
        .next_id(kind)
        .expect("an id after the mark was raised");
    assert_eq!(low.queue.stats().turns, turns + 1);
}

#[test]
fn r22_2_an_id_that_waits_too_long_for_its_shards_mark_has_lost_a_conflict() {
    let dir = TestDir::new("ids-slow-line");
    let store = ShardedStore::open(
        &shard_paths(dir.path(), 4),
        &SqlOptions {
            writer_wait: Duration::from_millis(100),
            ..options()
        },
    )
    .expect("the store opens");
    let kind = IdKind::Point;
    let low = store.shards[0].shared();
    while low.ids.give(kind).expect("an id").is_some() {}
    std::thread::scope(|scope| {
        let (held, is_held) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let store = &store;
        let other = scope.spawn(move || {
            let mut txn = SqlTxn::writer(store.shards[0].shared())
                .map_err(writer_error)
                .expect("the turn on shard 0");
            txn.put_meta("other", "1").expect("a write");
            held.send(()).expect("the test listens");
            let _ = released.recv_timeout(Duration::from_secs(120));
            Box::new(txn).commit().expect("committed");
        });
        is_held.recv().expect("shard 0 is held");
        // This thread holds no turn, so it stands in the line of shard 0,
        // in order. The writer ahead is slow: the wait runs out, which is
        // a lost conflict and not a failure of the store, so the operation
        // that wanted the id is run again.
        let conflicts = low.conflicts.load(Ordering::Relaxed);
        assert_eq!(store.next_id(kind), Err(StoreError::Conflict));
        assert_eq!(low.conflicts.load(Ordering::Relaxed), conflicts + 1);
        release.send(()).expect("the other writer listens");
        other.join().expect("the other writer");
    });
    assert!(store.next_id(kind).expect("an id, the line having moved") > crate::ids::BLOCK);
}
