// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The store of several shards (SPEC.md section 22.2) from outside: the
//! storage kit, many writers at once, and processes killed in the middle of
//! a commit.

mod common;

use common::{TempDir, TempSharded, options, run_until_committed};
use mem_store_sql::{ShardedStore, shard_paths};
use mem_types::{Row, Store, StoreSyncSetting, Table};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

mod four_shards_sync_full {
    use super::common::TempSharded;
    use mem_types::StoreSyncSetting;

    mem_store_mem::conformance_tests!(TempSharded::new(StoreSyncSetting::Full, 4));
}

mod four_shards_sync_normal {
    use super::common::TempSharded;
    use mem_types::StoreSyncSetting;

    mem_store_mem::conformance_tests!(TempSharded::new(StoreSyncSetting::Normal, 4));
}

mod one_shard {
    use super::common::TempSharded;
    use mem_types::StoreSyncSetting;

    mem_store_mem::conformance_tests!(TempSharded::new(StoreSyncSetting::Normal, 1));
}

mod seven_shards {
    use super::common::TempSharded;
    use mem_types::StoreSyncSetting;

    mem_store_mem::conformance_tests!(TempSharded::new(StoreSyncSetting::Normal, 7));
}

fn number(value: Option<String>) -> i64 {
    value.map_or(0, |text| text.parse().expect("a number"))
}

/// Many threads move amounts between rows that lie on different shards.
/// Every move reads two rows and writes two. Nothing may be lost, made
/// twice, or wait for ever.
#[test]
fn r22_1_7_moves_between_shards_by_many_writers_keep_the_sum() {
    const ROWS: usize = 12;
    const THREADS: usize = 8;
    const MOVES: usize = 60;
    let store = TempSharded::new(StoreSyncSetting::Normal, 4);
    run_until_committed(&store, &|txn| {
        for row in 0..ROWS {
            txn.put_meta(&format!("account-{row}"), "100")?;
        }
        Ok(())
    });
    let again: u32 = std::thread::scope(|scope| {
        let store = &store;
        let threads: Vec<_> = (0..THREADS)
            .map(|t| {
                scope.spawn(move || {
                    let mut again = 0;
                    for m in 0..MOVES {
                        // Half of the threads go up through the rows and
                        // half go down, so that turns are asked for in both
                        // orders.
                        let a = (t * 5 + m * 7) % ROWS;
                        let b = (a + 1 + (t + m) % (ROWS - 1)) % ROWS;
                        let (from, to) = if t % 2 == 0 { (a, b) } else { (b, a) };
                        again += run_until_committed(store, &|txn| {
                            let from = format!("account-{from}");
                            let to = format!("account-{to}");
                            let have = number(txn.meta(&from)?);
                            let other = number(txn.meta(&to)?);
                            txn.put_meta(&from, &(have - 1).to_string())?;
                            txn.put_meta(&to, &(other + 1).to_string())
                        });
                    }
                    again
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().expect("a writer"))
            .sum()
    });
    let reader = store.begin_read().expect("begin");
    let sum: i64 = (0..ROWS)
        .map(|row| number(reader.meta(&format!("account-{row}")).expect("meta")))
        .sum();
    assert_eq!(sum, 100 * ROWS as i64);
    drop(reader);
    assert!(store.sharded().commits_over_several_shards() > 0);
    assert_eq!(
        store.sharded().integrity_check().expect("check"),
        Vec::<String>::new()
    );
    println!(
        "{} moves by {THREADS} writers, {} over several shards, {again} run again after a conflict",
        THREADS * MOVES,
        store.sharded().commits_over_several_shards()
    );
}

/// Writers whose rows lie on different shards, with every commit forced to
/// the disk. Returns how long all of it took and the longest any writer
/// stood in a line.
fn writers_each_with_rows_of_their_own(shards: usize) -> (Duration, Duration) {
    const THREADS: usize = 8;
    const COMMITS: usize = 60;
    let store = TempSharded::new(StoreSyncSetting::Full, shards);
    let began = Instant::now();
    std::thread::scope(|scope| {
        let store = &store;
        for t in 0..THREADS {
            scope.spawn(move || {
                for c in 0..COMMITS {
                    let mut txn = store.begin().expect("begin");
                    txn.put_meta(&format!("writer-{t}-{c}"), "x").expect("put");
                    txn.commit().expect("commit");
                }
            });
        }
    });
    let took = began.elapsed();
    let reader = store.begin_read().expect("begin");
    assert_eq!(
        reader.count(Table::Meta).expect("count"),
        (THREADS * COMMITS) as u64
    );
    let longest = store
        .sharded()
        .stats()
        .iter()
        .map(|stats| stats.longest_writer_wait)
        .max()
        .unwrap_or_default();
    (took, longest)
}

/// Not a pass or fail on speed, which belongs to the machine: this checks
/// that nothing is lost either way and prints both, to be read.
#[test]
fn writers_on_one_shard_and_on_several() {
    for shards in [1, 4, 8] {
        let (took, longest) = writers_each_with_rows_of_their_own(shards);
        println!(
            "{shards} shard(s): 8 writers x 60 commits forced to disk took {took:?}; longest wait in a line {longest:?}"
        );
    }
}

const KILL_DIR: &str = "MEM_STORE_SQL_KILL_DIR";
const KILL_ROUND: &str = "MEM_STORE_SQL_KILL_ROUND";
const PARTS: usize = 6;

/// Run only as a child of the test below: commits groups of rows over
/// several shards until it is killed.
#[test]
fn child_commits_over_several_shards_until_killed() {
    let (Ok(dir), Ok(round)) = (std::env::var(KILL_DIR), std::env::var(KILL_ROUND)) else {
        return;
    };
    let store = ShardedStore::open(&shard_paths(&dir, 4), &options(StoreSyncSetting::Full))
        .expect("the child opens the store");
    let mut group = 0_u64;
    loop {
        group += 1;
        let mut txn = store.begin().expect("begin");
        for part in 0..PARTS {
            txn.put_meta(&format!("r{round}-g{group}-p{part}"), "x")
                .expect("put");
        }
        txn.commit().expect("commit");
    }
}

/// A process is killed again and again while it commits over several
/// shards. After each kill the store opens, is sound, and holds every
/// group whole or not at all.
#[test]
fn r22_2_a_killed_process_leaves_every_commit_whole_or_absent() {
    const KILLS: usize = 12;
    let dir = TempDir::new("killed");
    let exe = std::env::current_exe().expect("the test program");
    let mut whole = 0;
    for round in 0..KILLS {
        let mut child = std::process::Command::new(&exe)
            .args([
                "child_commits_over_several_shards_until_killed",
                "--exact",
                "--test-threads=1",
            ])
            .env(KILL_DIR, dir.path())
            .env(KILL_ROUND, round.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the child starts");
        std::thread::sleep(Duration::from_millis(350 + 41 * round as u64));
        child.kill().expect("the child is killed");
        child.wait().expect("the child ends");

        let store = ShardedStore::open(
            &shard_paths(dir.path(), 4),
            &options(StoreSyncSetting::Full),
        )
        .expect("the store opens after a kill");
        assert_eq!(
            store.integrity_check().expect("check"),
            Vec::<String>::new()
        );
        let reader = store.begin_read().expect("begin");
        let mut groups: BTreeMap<String, usize> = BTreeMap::new();
        let mut offset = 0;
        loop {
            let page = reader.scan(Table::Meta, offset, 500).expect("scan");
            offset += page.len() as u64;
            let last = page.len() < 500;
            for row in page {
                if let Row::Meta(row) = row {
                    let (group, _) = row.key.rsplit_once("-p").expect("a part");
                    *groups.entry(group.to_owned()).or_default() += 1;
                }
            }
            if last {
                break;
            }
        }
        for (group, parts) in &groups {
            assert_eq!(*parts, PARTS, "group {group} after kill {round}");
        }
        whole = groups.len();
        drop(reader);
        // Dropped, not closed: the next child finds what a kill leaves.
    }
    assert!(
        whole > KILLS,
        "the children committed too little to test anything: {whole} groups"
    );
    println!("{KILLS} kills; {whole} groups of {PARTS} rows, every one whole");
}

/// A process is killed while it makes the store, earlier or later each
/// time. What it leaves always opens, and works.
#[test]
fn r22_2_a_process_killed_while_it_makes_the_store_leaves_one_that_opens() {
    let exe = std::env::current_exe().expect("the test program");
    for round in 0..16_u64 {
        let dir = TempDir::new("half-made");
        let mut child = std::process::Command::new(&exe)
            .args([
                "child_commits_over_several_shards_until_killed",
                "--exact",
                "--test-threads=1",
            ])
            .env(KILL_DIR, dir.path())
            .env(KILL_ROUND, "0")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the child starts");
        std::thread::sleep(Duration::from_millis(12 * round));
        child.kill().expect("the child is killed");
        child.wait().expect("the child ends");

        let store = ShardedStore::open(
            &shard_paths(dir.path(), 4),
            &options(StoreSyncSetting::Full),
        )
        .unwrap_or_else(|error| panic!("after a kill {}ms in: {error}", 12 * round));
        let mut txn = store.begin().expect("begin");
        for part in 0..PARTS {
            txn.put_meta(&format!("after-p{part}"), "x").expect("put");
        }
        txn.commit().expect("commit");
        assert_eq!(
            store.integrity_check().expect("check"),
            Vec::<String>::new()
        );
    }
}
