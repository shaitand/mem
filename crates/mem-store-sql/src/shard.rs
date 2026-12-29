// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! A store of several shards (SPEC.md section 22.2): the storage interface
//! over a handful of SQLite files, each with its own line of writers.
//!
//! SQLite takes one writer at a time for a whole file. One file therefore
//! means one line, and every writer stands in it. Here the rows are spread
//! over several files by a hash of their key, so writers whose rows fall in
//! different files do not wait for each other, and each file can sit on a
//! medium of its own.
//!
//! # Where a row lives
//!
//! | rows | shard |
//! |---|---|
//! | an element's node row, its vector, its relationship row (by owner), its words | hash of the node |
//! | an element version | hash of the version's id |
//! | a chunk and its words | hash of the chunk's id |
//! | a turn and what hangs on it: actions, points, occasions, exposures, commands, its report | hash of the turn's number |
//! | a session and its rests | hash of the session's id |
//! | a remembered request | hash of the request's id |
//! | a meta value | hash of its key |
//! | the store-wide row, the calibration, triggers, situations, documents, pairs, rounds, idle passes and their records | shard 0 |
//!
//! The rows kept together on shard 0 are those found by something other
//! than their key (a trigger by what it matches, a document by its path, a
//! round by its number) or read whole at every point. A lookup that cannot
//! tell the shard from what it is given (rows that point at a node, a point
//! or an occasion by id alone, every open turn) asks each shard.
//!
//! # A transaction over several shards
//!
//! A transaction has a transaction of its own on each shard it touches,
//! begun at the first touch. Each sees a consistent picture of its shard.
//! The pictures of different shards may be a moment apart.
//!
//! **Committing as one.** A transaction that wrote to one shard commits
//! there and that is all. One that wrote to several commits in two steps.
//! The highest shard it wrote to is its coordinator: the coordinator's commit
//! carries, beside its own rows, a record of every write meant for the other
//! shards. Once that commit is on disk the transaction has happened. The
//! other shards then commit their part, highest first and shard 0 last,
//! each with a mark that it did. A
//! process killed in between leaves the record; the next open applies it to
//! every shard that lacks the mark. So either all of it is in the store or
//! none of it is.
//!
//! With `store_sync` set to `normal`, a loss of power (not a killed process)
//! can take the last commits of each file separately, as it can for one
//! file, and the shards may then stand a moment apart.
//!
//! **Order of what is seen.** Operations that change what is learned read
//! and write the store-wide row, which is on shard 0, so they run one after
//! another (section 22.1, rule 7). Two things keep that true over several
//! shards. A transaction takes its picture of shard 0 before its picture of
//! any other shard, and a commit reaches shard 0 last. So a transaction
//! whose picture of shard 0 holds another's commit sees all of that commit
//! on every shard; one whose picture does not, and which then writes the
//! store-wide row, fails with `Conflict` and is run again.
//!
//! A transaction that does not write the store-wide row has no such
//! promise across shards: while another commits over several shards it may
//! see that commit on one shard and not yet on another. On each single
//! shard it always sees all of a commit or none.
//!
//! **Order of writers.** A transaction that already holds the turn to write
//! on one shard and asks for it on a lower shard could wait for a
//! transaction that waits for it. It therefore asks out of order only for a
//! moment, and if it is not served it fails with `Conflict`. The operation
//! is run again, and this time the store takes the turns it needed, lowest
//! first, before anything else. Turns taken lowest first cannot wait in a
//! circle.

use crate::codec;
use crate::store::{SqlOptions, SqlStore, StoreStats};
use crate::txn::{SqlTxn, WriterError};
use mem_types::{
    ActionRecord, AttentionReport, Calibration, ChunkId, ChunkRow, CommandRecord, DocId,
    DocumentRow, ElementId, ElementNode, ElementVectorRow, ElementVersion, ExposureRecord, Holder,
    IdKind, MeaningVector, MetaRow, NodeId, NodeKind, OccasionId, OccasionRecord, PairRow, PassId,
    PassRow, PointId, PointRecord, ReportOwner, ReportRow, RequestId, RequestRecord, RestRow,
    RoundId, RoundNo, RoundRow, Row, SessionId, SessionRow, SituationRow, Store, StoreError,
    StoreResult, StoreWide, Table, TriggerRow, TriggerSpec, TriggerType, TurnNo, TurnRow, Txn,
    WeightEntry, WordKind, WordRow,
};
use mem_types::{LayerEntry, RecordRow, ScopeId, ScopeRow, ViewWide};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Meta keys that begin with this belong to the store itself.
const RESERVED: &str = "\u{1}";
/// The record of a commit over several shards, on its coordinator.
const INTENT: &str = "\u{1}intent:";
/// The mark that a shard has its part of such a commit.
const APPLIED: &str = "\u{1}applied:";
/// Which shard of how many a file is.
const LAYOUT: &str = "\u{1}layout";
/// How long the turn to write is asked for out of order.
const OUT_OF_ORDER_WAIT: Duration = Duration::from_millis(2);
/// How many finished commits over several shards are left before their
/// records are cleared away.
const TIDY_EVERY: usize = 64;
/// How many shards a store has when nothing says otherwise.
pub const DEFAULT_SHARDS: usize = 4;

/// One write, as it is recorded for the shards of a commit.
#[derive(Clone, Debug, Serialize, Deserialize)]
enum WriteOp {
    Put(Box<Row>),
    Meta(String),
    Version(ElementId),
    Node(NodeId),
    Vector(NodeId),
    Weights(NodeId),
    Document(DocId),
    Chunk(ChunkId),
    Words(Holder),
    Pair(NodeId, NodeId),
    Rest(NodeId, SessionId),
    Occasion(OccasionId),
    Exposure(u64),
    Command(u64),
    Point(u64),
    Layers(NodeId),
    Records(NodeId),
}

/// Makes one recorded write on a shard.
fn apply(txn: &mut SqlTxn<'_>, op: &WriteOp) -> StoreResult<()> {
    match op {
        WriteOp::Put(row) => txn.put_row(row),
        WriteOp::Meta(key) => txn.delete_meta(key),
        WriteOp::Version(id) => txn.delete_element_version(*id),
        WriteOp::Node(node) => txn.delete_element_node(*node),
        WriteOp::Vector(node) => txn.delete_element_vector(*node),
        WriteOp::Weights(owner) => txn.delete_row(*owner),
        WriteOp::Document(id) => txn.delete_document(*id),
        WriteOp::Chunk(id) => txn.delete_chunk(*id),
        WriteOp::Words(holder) => txn.delete_words_of(*holder),
        WriteOp::Pair(a, b) => txn.delete_pair(*a, *b),
        WriteOp::Rest(node, session) => txn.delete_rest(*node, session),
        WriteOp::Occasion(id) => txn.delete_occasion(*id),
        WriteOp::Exposure(id) => txn.delete_id(Table::Exposure, *id),
        WriteOp::Command(id) => txn.delete_id(Table::Command, *id),
        WriteOp::Point(id) => txn.delete_id(Table::Point, *id),
        WriteOp::Layers(owner) => txn.delete_layers_of(*owner),
        WriteOp::Records(node) => txn.delete_records_of(*node),
    }
}

/// The record of a commit over several shards: the writes of every shard
/// but the coordinator.
#[derive(Serialize, Deserialize)]
struct Intent {
    targets: Vec<(usize, Vec<WriteOp>)>,
}

/// A commit over several shards that is complete on every shard.
struct Finished {
    coordinator: usize,
    id: String,
    targets: Vec<usize>,
}

/// FNV-1a over a tag and some bytes. The same on every machine and in every
/// version, because the place of a row depends on it.
fn hash(tag: u8, bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in std::iter::once(&tag).chain(bytes) {
        h ^= u64::from(*byte);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Whether every row of a table lives on shard 0.
fn on_shard_0(table: Table) -> bool {
    matches!(
        table,
        Table::StoreWide
            | Table::Calibration
            | Table::Trigger
            | Table::Situation
            | Table::Document
            | Table::Pair
            | Table::Round
            | Table::Pass
            | Table::Scope
            | Table::ViewWide
    )
}

/// A part of a row's key, ordered as the engine orders the key's columns.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    N(i128),
    S(String),
}

/// The key a table is read in the order of. Only for tables spread over
/// the shards.
fn key_of(row: &Row) -> Vec<Part> {
    let n = |x: u64| Part::N(i128::from(x));
    let c = |x: i64| Part::N(i128::from(x));
    match row {
        Row::Meta(r) => vec![Part::S(r.key.clone())],
        Row::ElementVersion(r) => vec![n(r.id.0)],
        Row::ElementNode(r) => vec![n(r.node.0)],
        Row::ElementVector(r) => vec![n(r.node.0)],
        Row::Weight(r) => vec![n(r.owner.0), n(r.target.0)],
        Row::Chunk(r) => vec![n(r.id.0)],
        Row::Word(r) => {
            let (kind, id) = codec::holder_cells(r.holder);
            vec![
                c(codec::word_kind_code(r.kind)),
                Part::S(r.word.clone()),
                c(kind),
                n(id),
            ]
        }
        Row::Session(r) => vec![Part::S(r.id.0.clone())],
        Row::Turn(r) => vec![n(r.number.0)],
        Row::Action(r) => vec![n(r.turn.0), n(u64::from(r.index))],
        Row::Point(r) => vec![n(r.id.0)],
        Row::Report(r) => {
            let (kind, id) = codec::report_owner_cells(r.owner);
            vec![c(kind), n(id)]
        }
        Row::Rest(r) => vec![Part::S(r.session.0.clone()), n(r.node.0)],
        Row::Occasion(r) => vec![n(r.id.0)],
        Row::Exposure(r) => vec![n(r.id.0)],
        Row::Command(r) => vec![n(r.id.0)],
        Row::Request(r) => vec![Part::S(r.id.0.clone())],
        Row::Layer(r) => vec![n(r.owner.0), n(r.scope.0), n(r.target.0)],
        Row::Record(r) => vec![n(r.node.0), n(r.scope.0)],
        Row::StoreWide(_)
        | Row::Calibration(_)
        | Row::Trigger(_)
        | Row::Situation(_)
        | Row::Document(_)
        | Row::Pair(_)
        | Row::Round(_)
        | Row::Pass(_)
        | Row::Scope(_)
        | Row::ViewWide(_) => Vec::new(),
    }
}

fn reserved_key() -> StoreError {
    StoreError::Constraint(
        "a meta key must not be empty or begin with a character below U+0002".into(),
    )
}

/// Whether a meta key is one the callers of the store may use.
fn open_key(key: &str) -> bool {
    key.as_bytes().first().is_some_and(|first| *first > 1)
}

fn writer_error(error: WriterError) -> StoreError {
    match error {
        WriterError::SameThread => StoreError::Conflict,
        WriterError::Store(error) => error,
    }
}

fn commit_one(txn: Option<SqlTxn<'_>>) -> StoreResult<()> {
    match txn {
        Some(txn) => Box::new(txn).commit(),
        None => Err(StoreError::Engine(
            "a shard of the transaction has no transaction".into(),
        )),
    }
}

/// Whether a shard file holds nothing but what the store keeps for itself.
fn holds_no_rows(shard: &SqlStore) -> StoreResult<bool> {
    let txn = SqlTxn::reader(shard.shared());
    for table in Table::ALL {
        if table == Table::Meta {
            // The store's own rows come first in key order.
            let rows = txn.count(table)?;
            if rows > 0
                && let Some(Row::Meta(last)) = txn.scan(table, rows - 1, 1)?.pop()
                && !last.key.starts_with(RESERVED)
            {
                return Ok(false);
            }
        } else if txn.count(table)? != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Writes into a shard file which shard of how many it is.
fn write_layout(shard: &SqlStore, layout: &str) -> StoreResult<()> {
    let mut txn = SqlTxn::writer(shard.shared()).map_err(writer_error)?;
    txn.put_meta(LAYOUT, layout)?;
    Box::new(txn).commit()
}

/// The paths of the shard files of a store kept in one folder.
pub fn shard_paths(folder: impl AsRef<Path>, shards: usize) -> Vec<PathBuf> {
    (0..shards)
        .map(|k| folder.as_ref().join(format!("shard-{k}.db")))
        .collect()
}

/// A store spread over several SQLite files. See the [module](self).
pub struct ShardedStore {
    shards: Vec<SqlStore>,
    /// The shards a thread's last transaction needed the turn on when it
    /// lost a conflict. Its next transaction takes them first, in order.
    lost: Mutex<HashMap<ThreadId, BTreeSet<usize>>>,
    finished: Mutex<Vec<Finished>>,
    intents: AtomicU64,
    several: AtomicU64,
    #[cfg(test)]
    stop_after_coordinator: std::sync::atomic::AtomicBool,
}

impl ShardedStore {
    /// Opens a store of one shard for each path, making it if it is not
    /// there and `options.create` is set. The paths may lie on different
    /// media. Their number and order are part of the store: it is opened
    /// again with the same paths in the same order.
    ///
    /// - A store is made once shard 0 says which shard it is, and that is
    ///   the last thing the making writes. A process killed while it made
    ///   the store leaves files that hold no rows; the next open finishes
    ///   the making.
    /// - Once made, a store with a file missing is refused with `Corrupt`,
    ///   and nothing is created. So is a file that is not shard `k` of
    ///   that many, and a store whose shard 0 is new or missing while
    ///   another shard holds rows.
    /// - A commit over several shards that a killed process left half done
    ///   is completed before the store is returned.
    pub fn open(paths: &[PathBuf], options: &SqlOptions) -> StoreResult<ShardedStore> {
        let Some(first_path) = paths.first() else {
            return Err(StoreError::Constraint("a store needs a shard".into()));
        };
        let count = paths.len();
        let says = |shard: &SqlStore| SqlTxn::reader(shard.shared()).meta(LAYOUT);
        let wrong = |k: usize, found: Option<&str>| {
            StoreError::Corrupt(format!(
                "the file given as shard {k} of {count} says it is {}",
                found.unwrap_or("no shard of a store")
            ))
        };

        let first = if first_path.exists() {
            Some(SqlStore::open(first_path, options)?)
        } else {
            None
        };
        let made = match &first {
            None => false,
            Some(shard) => match says(shard)? {
                None => false,
                Some(found) if found == format!("0/{count}") => true,
                Some(found) => return Err(wrong(0, Some(&found))),
            },
        };
        if made {
            if let Some(missing) = paths.iter().find(|path| !path.exists()) {
                return Err(StoreError::Corrupt(format!(
                    "the shard file {} of the store is not there",
                    missing.display()
                )));
            }
        } else if !options.create {
            return Err(StoreError::Engine(format!(
                "there is no store at {}",
                first_path.display()
            )));
        }

        let mut rest = Vec::with_capacity(count - 1);
        for (k, path) in paths.iter().enumerate().skip(1) {
            let shard = SqlStore::open(path, options)?;
            let expected = format!("{k}/{count}");
            let found = says(&shard)?;
            match found.as_deref() {
                Some(found) if found == expected => {}
                None if !made => {}
                other => return Err(wrong(k, other)),
            }
            if !made {
                if !holds_no_rows(&shard)? {
                    return Err(StoreError::Corrupt(format!(
                        "shard 0 of the store is new or missing, and shard {k} holds rows"
                    )));
                }
                if found.is_none() {
                    write_layout(&shard, &expected)?;
                }
            }
            rest.push(shard);
        }
        let first = match first {
            Some(shard) => shard,
            None => SqlStore::open(first_path, options)?,
        };
        if !made {
            if !holds_no_rows(&first)? {
                return Err(StoreError::Corrupt(
                    "shard 0 of the store holds rows and does not say which shard it is".into(),
                ));
            }
            write_layout(&first, &format!("0/{count}"))?;
        }

        let mut shards = vec![first];
        shards.append(&mut rest);
        let store = ShardedStore {
            shards,
            lost: Mutex::new(HashMap::new()),
            finished: Mutex::new(Vec::new()),
            intents: AtomicU64::new(0),
            several: AtomicU64::new(0),
            #[cfg(test)]
            stop_after_coordinator: std::sync::atomic::AtomicBool::new(false),
        };
        store.recover()?;
        Ok(store)
    }

    /// How many shards the store has.
    pub fn shard_count(&self) -> usize {
        self.shards.len()
    }

    /// The path of each shard's file, in order.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.shards
            .iter()
            .map(|shard| shard.path().to_path_buf())
            .collect()
    }

    /// Counts of each shard, in order, for the health check and statistics.
    pub fn stats(&self) -> Vec<StoreStats> {
        self.shards.iter().map(SqlStore::stats).collect()
    }

    /// How many commits wrote to more than one shard since the store was
    /// opened.
    pub fn commits_over_several_shards(&self) -> u64 {
        self.several.load(Ordering::Relaxed)
    }

    /// Checks every shard (section 22.1, rule 10). Gives what it found
    /// wrong, one line each, naming the shard; empty when the store is
    /// sound.
    pub fn integrity_check(&self) -> StoreResult<Vec<String>> {
        let mut found = Vec::new();
        for (k, shard) in self.shards.iter().enumerate() {
            for line in shard.integrity_check()? {
                found.push(format!("shard {k}: {line}"));
            }
        }
        Ok(found)
    }

    /// Writes a consistent copy of the store into a new folder, one file
    /// for each shard under the name it has here, while other threads go on
    /// reading. Writers wait while the copy is taken, so that every shard is
    /// copied at the same moment. `folder` must not exist.
    pub fn backup_to(&self, folder: impl AsRef<Path>) -> StoreResult<()> {
        let folder = folder.as_ref();
        std::fs::create_dir(folder).map_err(|error| {
            StoreError::Engine(format!(
                "the backup folder {} could not be made: {error}",
                folder.display()
            ))
        })?;
        let mut turns = Vec::new();
        for k in 0..self.shards.len() {
            turns.push(self.writer(k)?);
        }
        for (k, shard) in self.shards.iter().enumerate() {
            let name = match shard.path().file_name() {
                Some(name) => PathBuf::from(name),
                None => PathBuf::from(format!("shard-{k}.db")),
            };
            shard.backup_to(folder.join(name))?;
        }
        drop(turns);
        Ok(())
    }

    /// Clears away the records of finished commits, then closes every shard
    /// in good order, and reports whether that worked.
    pub fn close(self) -> StoreResult<()> {
        let tidied = self.tidy();
        let mut result = tidied;
        for shard in self.shards {
            let closed = shard.close();
            if result.is_ok() {
                result = closed;
            }
        }
        result
    }

    // ----- where a row lives -----

    fn place(&self, tag: u8, bytes: &[u8]) -> usize {
        let count = self.shards.len() as u64;
        usize::try_from(hash(tag, bytes) % count).unwrap_or(0)
    }

    fn of_node(&self, node: NodeId) -> usize {
        self.place(b'n', &node.0.to_le_bytes())
    }

    fn of_version(&self, id: ElementId) -> usize {
        self.place(b'v', &id.0.to_le_bytes())
    }

    fn of_chunk(&self, id: ChunkId) -> usize {
        self.place(b'c', &id.0.to_le_bytes())
    }

    fn of_turn(&self, turn: TurnNo) -> usize {
        self.place(b't', &turn.0.to_le_bytes())
    }

    fn of_turn_or_0(&self, turn: Option<TurnNo>) -> usize {
        turn.map_or(0, |turn| self.of_turn(turn))
    }

    fn of_session(&self, session: &SessionId) -> usize {
        self.place(b's', session.0.as_bytes())
    }

    fn of_request(&self, id: &RequestId) -> usize {
        self.place(b'r', id.0.as_bytes())
    }

    fn of_meta(&self, key: &str) -> usize {
        self.place(b'm', key.as_bytes())
    }

    fn of_holder(&self, holder: Holder) -> usize {
        match holder {
            Holder::Element(node) => self.of_node(node),
            Holder::Chunk(id) => self.of_chunk(id),
        }
    }

    fn of_owner(&self, owner: ReportOwner) -> usize {
        match owner {
            ReportOwner::Turn(turn) => self.of_turn(turn),
            ReportOwner::Pass(_) => 0,
        }
    }

    fn of_row(&self, row: &Row) -> usize {
        match row {
            Row::StoreWide(_)
            | Row::Calibration(_)
            | Row::Trigger(_)
            | Row::Situation(_)
            | Row::Document(_)
            | Row::Pair(_)
            | Row::Round(_)
            | Row::Pass(_)
            | Row::Scope(_)
            | Row::ViewWide(_) => 0,
            Row::Meta(r) => self.of_meta(&r.key),
            Row::ElementVersion(r) => self.of_version(r.id),
            Row::ElementNode(r) => self.of_node(r.node),
            Row::ElementVector(r) => self.of_node(r.node),
            Row::Weight(r) => self.of_node(r.owner),
            Row::Chunk(r) => self.of_chunk(r.id),
            Row::Word(r) => self.of_holder(r.holder),
            Row::Session(r) => self.of_session(&r.id),
            Row::Turn(r) => self.of_turn(r.number),
            Row::Action(r) => self.of_turn(r.turn),
            Row::Point(r) => self.of_turn(r.turn),
            Row::Report(r) => self.of_owner(r.owner),
            Row::Rest(r) => self.of_session(&r.session),
            Row::Occasion(r) => self.of_turn_or_0(r.turn),
            Row::Exposure(r) => self.of_turn_or_0(r.turn),
            Row::Command(r) => self.of_turn_or_0(r.turn),
            Row::Request(r) => self.of_request(&r.id),
            Row::Layer(r) => self.of_node(r.owner),
            Row::Record(r) => self.of_node(r.node),
        }
    }

    // ----- commits over several shards -----

    fn writer(&self, k: usize) -> StoreResult<SqlTxn<'_>> {
        SqlTxn::writer(self.shards[k].shared()).map_err(writer_error)
    }

    fn lost(&self) -> MutexGuard<'_, HashMap<ThreadId, BTreeSet<usize>>> {
        self.lost.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn finished(&self) -> MutexGuard<'_, Vec<Finished>> {
        self.finished.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn new_intent_id(&self, coordinator: usize) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let number = self.intents.fetch_add(1, Ordering::Relaxed);
        format!("{coordinator}-{now:x}-{number:x}")
    }

    /// Commits a transaction that wrote to the coordinator and to each of
    /// `targets`.
    fn commit_several<'s>(
        &'s self,
        coordinator: usize,
        targets: &[usize],
        subs: &mut [Option<SqlTxn<'s>>],
        log: &mut [Vec<WriteOp>],
    ) -> StoreResult<()> {
        let id = self.new_intent_id(coordinator);
        let intent = Intent {
            targets: targets
                .iter()
                .map(|k| (*k, std::mem::take(&mut log[*k])))
                .collect(),
        };
        let text = serde_json::to_string(&intent).map_err(|error| {
            StoreError::Constraint(format!("a write could not be recorded: {error}"))
        })?;
        let gone = || StoreError::Engine("a shard of the transaction has no transaction".into());
        let applied = format!("{APPLIED}{id}");
        subs[coordinator]
            .as_mut()
            .ok_or_else(gone)?
            .put_meta(&format!("{INTENT}{id}"), &text)?;
        for k in targets {
            subs[*k].as_mut().ok_or_else(gone)?.put_meta(&applied, "")?;
        }
        // From this commit on, the transaction has happened.
        commit_one(subs[coordinator].take())?;
        self.several.fetch_add(1, Ordering::Relaxed);
        #[cfg(test)]
        if self.stop_after_coordinator.load(Ordering::SeqCst) {
            return Err(StoreError::Engine("stopped by the test".into()));
        }
        let mut failed = None;
        for (k, ops) in &intent.targets {
            if commit_one(subs[*k].take()).is_err()
                && let Err(error) = self.redo(*k, &id, ops)
            {
                failed = Some(error);
            }
        }
        match failed {
            None => {
                self.finished().push(Finished {
                    coordinator,
                    id,
                    targets: targets.to_vec(),
                });
                Ok(())
            }
            Some(error) => Err(StoreError::Engine(format!(
                "the commit is recorded and is completed when the store is next opened: {error:?}"
            ))),
        }
    }

    /// Gives a shard its part of a recorded commit, unless it has it.
    fn redo(&self, k: usize, id: &str, ops: &[WriteOp]) -> StoreResult<()> {
        let key = format!("{APPLIED}{id}");
        let mut txn = self.writer(k)?;
        if txn.meta(&key)?.is_none() {
            for op in ops {
                apply(&mut txn, op)?;
            }
            txn.put_meta(&key, "")?;
        }
        Box::new(txn).commit()
    }

    /// The store's own meta rows on a shard. They come first in key order.
    fn own_rows(&self, k: usize) -> StoreResult<Vec<MetaRow>> {
        let txn = SqlTxn::reader(self.shards[k].shared());
        let mut rows = Vec::new();
        loop {
            let page = txn.scan(Table::Meta, rows.len() as u64, 256)?;
            let full = page.len() == 256;
            for row in page {
                match row {
                    Row::Meta(row) if row.key.starts_with(RESERVED) => rows.push(row),
                    _ => return Ok(rows),
                }
            }
            if !full {
                return Ok(rows);
            }
        }
    }

    /// Completes every commit a killed process left half done, and clears
    /// their records away.
    fn recover(&self) -> StoreResult<()> {
        let count = self.shards.len();
        for coordinator in 0..count {
            for row in self.own_rows(coordinator)? {
                let Some(id) = row.key.strip_prefix(INTENT) else {
                    continue;
                };
                let intent: Intent = serde_json::from_str(&row.value).map_err(|error| {
                    StoreError::Corrupt(format!(
                        "the record of a commit on shard {coordinator} cannot be read: {error}"
                    ))
                })?;
                for (k, ops) in &intent.targets {
                    if *k >= count {
                        return Err(StoreError::Corrupt(format!(
                            "the record of a commit on shard {coordinator} names shard {k} of {count}"
                        )));
                    }
                    self.redo(*k, id, ops)?;
                }
                let mut txn = self.writer(coordinator)?;
                txn.delete_meta(&row.key)?;
                Box::new(txn).commit()?;
            }
        }
        // No record is left, so no mark is needed.
        for k in 0..count {
            let marks: Vec<MetaRow> = self
                .own_rows(k)?
                .into_iter()
                .filter(|row| row.key.starts_with(APPLIED))
                .collect();
            if !marks.is_empty() {
                let mut txn = self.writer(k)?;
                for mark in &marks {
                    txn.delete_meta(&mark.key)?;
                }
                Box::new(txn).commit()?;
            }
        }
        Ok(())
    }

    /// Clears away the records of finished commits: first the records, and
    /// only when those are gone the marks, so that a record never outlives
    /// the marks that stop it being applied twice.
    fn tidy(&self) -> StoreResult<()> {
        let done = std::mem::take(&mut *self.finished());
        if done.is_empty() {
            return Ok(());
        }
        for k in 0..self.shards.len() {
            let mine: Vec<&Finished> = done.iter().filter(|f| f.coordinator == k).collect();
            if !mine.is_empty() {
                let mut txn = self.writer(k)?;
                for finished in mine {
                    txn.delete_meta(&format!("{INTENT}{}", finished.id))?;
                }
                Box::new(txn).commit()?;
            }
        }
        for k in 0..self.shards.len() {
            let mine: Vec<&Finished> = done.iter().filter(|f| f.targets.contains(&k)).collect();
            if !mine.is_empty() {
                let mut txn = self.writer(k)?;
                for finished in mine {
                    txn.delete_meta(&format!("{APPLIED}{}", finished.id))?;
                }
                Box::new(txn).commit()?;
            }
        }
        Ok(())
    }
}

impl Store for ShardedStore {
    /// Begins a transaction. Nothing is begun on a shard until the
    /// transaction touches it. If this thread's last transaction lost a
    /// conflict, the turns to write it needed are taken first, lowest
    /// first, so that the same operation run again cannot lose the same
    /// way.
    fn begin(&self) -> StoreResult<Box<dyn Txn + '_>> {
        let me = std::thread::current().id();
        let needed = self.lost().remove(&me);
        let txn = ShardedTxn::new(self, false);
        if let Some(needed) = needed
            && let Err(error) = txn.take_turns(needed.iter().copied())
        {
            // A turn was not had in time: the writer before is slow, not
            // gone. The operation is run again, and asks for the same
            // turns then.
            if error == StoreError::Conflict {
                self.lost().insert(me, needed);
            }
            return Err(error);
        }
        Ok(Box::new(txn))
    }

    /// Begins a transaction with the turn to write on every shard, taken
    /// lowest first. It never loses a conflict, and no other writer
    /// proceeds until it ends: for work that must see and change the whole
    /// store at one moment.
    fn begin_write(&self) -> StoreResult<Box<dyn Txn + '_>> {
        let txn = ShardedTxn::new(self, false);
        txn.take_turns(0..self.shards.len())?;
        Ok(Box::new(txn))
    }

    fn begin_read(&self) -> StoreResult<Box<dyn Txn + '_>> {
        Ok(Box::new(ShardedTxn::new(self, true)))
    }

    /// The greatest of what the shards would give, so that an id is new on
    /// every shard, whichever one holds the rows that carry earlier ids.
    ///
    /// A shard whose room for ids is used up raises its mark in a small
    /// transaction of its own, which takes that shard's turn to write. A
    /// thread that holds the turn on a higher shard does not stand in that
    /// line: it would be asking out of order, for as long as any writer
    /// waits, and the writer ahead of it there may be waiting for the turn
    /// it holds.
    fn next_id(&self, kind: IdKind) -> StoreResult<u64> {
        let top = self
            .shards
            .iter()
            .rposition(|shard| shard.shared().queue.held_by_this_thread());
        let mut greatest = 0;
        for (k, shard) in self.shards.iter().enumerate() {
            let may_wait = top.is_none_or(|top| k >= top);
            greatest = greatest.max(shard.next_id_in_line(kind, may_wait)?);
        }
        Ok(greatest)
    }
}

/// A transaction of a [`ShardedStore`].
struct ShardedTxn<'s> {
    store: &'s ShardedStore,
    reads_only: bool,
    subs: Vec<RefCell<Option<SqlTxn<'s>>>>,
    /// The writes made so far, by shard.
    log: Vec<Vec<WriteOp>>,
    /// The highest shard this transaction holds the turn to write on.
    highest_turn: Cell<Option<usize>>,
    /// Set when a conflict was lost: every later call fails the same way.
    dead: Cell<bool>,
    /// Set once the picture of every shard is taken.
    pictured: Cell<bool>,
}

impl<'s> ShardedTxn<'s> {
    fn new(store: &'s ShardedStore, reads_only: bool) -> Self {
        let count = store.shards.len();
        ShardedTxn {
            store,
            reads_only,
            subs: (0..count).map(|_| RefCell::new(None)).collect(),
            log: vec![Vec::new(); count],
            highest_turn: Cell::new(None),
            dead: Cell::new(false),
            pictured: Cell::new(false),
        }
    }

    /// Takes the turn to write on each of the shards, which come lowest
    /// first. A shard on which this thread already holds the turn in
    /// another transaction is left to be begun when it is touched.
    fn take_turns(&self, shards: impl Iterator<Item = usize>) -> StoreResult<()> {
        for k in shards {
            if k != 0 && self.subs[0].borrow().is_none() {
                self.picture(0)?;
            }
            match SqlTxn::writer(self.store.shards[k].shared()) {
                Ok(txn) => {
                    *self.subs[k].borrow_mut() = Some(txn);
                    self.highest_turn.set(Some(k));
                }
                Err(WriterError::SameThread) => {}
                Err(WriterError::Store(error)) => return Err(error),
            }
        }
        Ok(())
    }

    /// Takes the picture of every shard, shard 0 first, at the first touch
    /// of any: a transaction reads the store as it stood at its first read
    /// (section 22.1, rule 3). See "Order of what is seen" in the
    /// [module](self).
    fn ensure(&self) -> StoreResult<()> {
        if !self.pictured.get() {
            for k in 0..self.subs.len() {
                if self.subs[k].borrow().is_none() {
                    self.picture(k)?;
                }
            }
            self.pictured.set(true);
        }
        Ok(())
    }

    /// Begins on a shard and reads from it, which is when the engine takes
    /// the picture.
    fn picture(&self, k: usize) -> StoreResult<()> {
        self.begin_on(k);
        match self.subs[k].borrow().as_ref() {
            Some(txn) => txn.store_wide().map(drop),
            None => Ok(()),
        }
    }

    fn begin_on(&self, k: usize) {
        let mut sub = self.subs[k].borrow_mut();
        if sub.is_none() {
            let shared = self.store.shards[k].shared();
            *sub = Some(if self.reads_only {
                SqlTxn::reader(shared)
            } else {
                SqlTxn::lazy(shared)
            });
        }
    }

    /// Remembers which shards this transaction needed the turn on, for the
    /// next transaction of the thread, and ends this one.
    fn lose(&self, also: Option<usize>) -> StoreError {
        if !self.dead.replace(true) {
            let mut needed: BTreeSet<usize> = (0..self.log.len())
                .filter(|k| {
                    !self.log[*k].is_empty()
                        || self.subs[*k]
                            .borrow()
                            .as_ref()
                            .is_some_and(SqlTxn::is_writing)
                })
                .collect();
            needed.extend(also);
            self.store
                .lost()
                .insert(std::thread::current().id(), needed);
        }
        StoreError::Conflict
    }

    /// Reads from one shard.
    fn at<T>(&self, k: usize, read: impl FnOnce(&SqlTxn<'s>) -> StoreResult<T>) -> StoreResult<T> {
        if self.dead.get() {
            return Err(StoreError::Conflict);
        }
        self.ensure()?;
        let sub = self.subs[k].borrow();
        let result = match sub.as_ref() {
            Some(txn) => read(txn),
            None => Err(StoreError::Engine("a shard has no transaction".into())),
        };
        drop(sub);
        match result {
            Err(StoreError::Conflict) => Err(self.lose(None)),
            other => other,
        }
    }

    /// Reads from every shard and puts the answers together.
    fn all<T>(&self, read: impl Fn(&SqlTxn<'s>) -> StoreResult<Vec<T>>) -> StoreResult<Vec<T>> {
        let mut together = Vec::new();
        for k in 0..self.subs.len() {
            together.extend(self.at(k, &read)?);
        }
        Ok(together)
    }

    /// Asks every shard for a row that only one of them can hold.
    fn find<T>(
        &self,
        read: impl Fn(&SqlTxn<'s>) -> StoreResult<Option<T>>,
    ) -> StoreResult<Option<(usize, T)>> {
        for k in 0..self.subs.len() {
            if let Some(found) = self.at(k, &read)? {
                return Ok(Some((k, found)));
            }
        }
        Ok(None)
    }

    /// Makes one write on its shard and records it.
    fn write(&mut self, k: usize, op: WriteOp) -> StoreResult<()> {
        if self.dead.get() {
            return Err(StoreError::Conflict);
        }
        if self.reads_only {
            return Err(StoreError::Constraint(
                "a write was made in a transaction begun for reading".into(),
            ));
        }
        // No picture is taken for a write: a transaction that writes without
        // having read goes straight into the line of its shard, and cannot
        // lose a conflict there.
        self.begin_on(k);
        let mut sub = self.subs[k].borrow_mut();
        let result = match sub.as_mut() {
            Some(txn) => {
                if !txn.is_writing() {
                    let shared = self.store.shards[k].shared();
                    let out_of_order = self.highest_turn.get().is_some_and(|top| k < top);
                    txn.set_writer_wait(if out_of_order {
                        shared.writer_wait.min(OUT_OF_ORDER_WAIT)
                    } else {
                        shared.writer_wait
                    });
                }
                let result = apply(txn, &op);
                if txn.is_writing() {
                    let top = self.highest_turn.get().map_or(k, |top| top.max(k));
                    self.highest_turn.set(Some(top));
                }
                result
            }
            None => Err(StoreError::Engine("a shard has no transaction".into())),
        };
        drop(sub);
        match result {
            Ok(()) => {
                self.log[k].push(op);
                Ok(())
            }
            Err(StoreError::Conflict) => Err(self.lose(Some(k))),
            Err(error) => Err(error),
        }
    }

    fn put(&mut self, row: Row) -> StoreResult<()> {
        if let Row::Meta(meta) = &row
            && !open_key(&meta.key)
        {
            return Err(reserved_key());
        }
        let k = self.store.of_row(&row);
        // These lie with their turn, which is not their key. One that is
        // written again with another turn must not stay where it was.
        // The other shards are asked outside this transaction's pictures,
        // so that the question does not turn a plain write into one that
        // can lose a conflict.
        if let Some((table, id)) = record_id(&row) {
            for other in (0..self.subs.len()).filter(|other| *other != k) {
                let there = match self.written_here(other, table, id) {
                    Some(there) => there,
                    None => SqlTxn::reader(self.store.shards[other].shared()).has_id(table, id)?,
                };
                if there {
                    let gone = match table {
                        Table::Occasion => WriteOp::Occasion(OccasionId(id)),
                        Table::Exposure => WriteOp::Exposure(id),
                        Table::Command => WriteOp::Command(id),
                        _ => WriteOp::Point(id),
                    };
                    self.write(other, gone)?;
                }
            }
        }
        self.write(k, WriteOp::Put(Box::new(row)))
    }

    /// Whether this transaction's own writes left a record on a shard:
    /// `None` if it wrote nothing about that record there.
    fn written_here(&self, k: usize, table: Table, id: u64) -> Option<bool> {
        self.log[k].iter().rev().find_map(|op| match op {
            WriteOp::Put(row) if record_id(row) == Some((table, id)) => Some(true),
            other if gone_id(other) == Some((table, id)) => Some(false),
            _ => None,
        })
    }

    /// How many of the store's own meta rows a shard holds.
    fn own_count(&self, k: usize) -> StoreResult<u64> {
        let mut count: u64 = 0;
        loop {
            let page = self.at(k, |txn| txn.scan(Table::Meta, count, 64))?;
            let own = page
                .iter()
                .take_while(|row| matches!(row, Row::Meta(meta) if meta.key.starts_with(RESERVED)))
                .count();
            count += own as u64;
            if own < 64 {
                return Ok(count);
            }
        }
    }
}

/// The table and id of a record that lies with its turn rather than by its
/// key, and so can move from one shard to another.
fn record_id(row: &Row) -> Option<(Table, u64)> {
    match row {
        Row::Occasion(r) => Some((Table::Occasion, r.id.0)),
        Row::Exposure(r) => Some((Table::Exposure, r.id.0)),
        Row::Command(r) => Some((Table::Command, r.id.0)),
        Row::Point(r) => Some((Table::Point, r.id.0)),
        _ => None,
    }
}

/// The table and id of the record a write deletes, if it deletes one.
fn gone_id(op: &WriteOp) -> Option<(Table, u64)> {
    match op {
        WriteOp::Occasion(id) => Some((Table::Occasion, id.0)),
        WriteOp::Exposure(id) => Some((Table::Exposure, *id)),
        WriteOp::Command(id) => Some((Table::Command, *id)),
        WriteOp::Point(id) => Some((Table::Point, *id)),
        _ => None,
    }
}

/// Rows from several shards in the order of a key, and no more than `limit`.
fn in_order<T, K: Ord>(mut rows: Vec<T>, key: impl Fn(&T) -> K, limit: Option<usize>) -> Vec<T> {
    rows.sort_by_cached_key(key);
    if let Some(limit) = limit {
        rows.truncate(limit);
    }
    rows
}

impl Txn for ShardedTxn<'_> {
    fn commit(self: Box<Self>) -> StoreResult<()> {
        let this = *self;
        if this.dead.get() {
            return Err(StoreError::Conflict);
        }
        let store = this.store;
        let written: Vec<usize> = (0..this.log.len())
            .filter(|k| !this.log[*k].is_empty())
            .collect();
        let mut subs: Vec<Option<SqlTxn<'_>>> =
            this.subs.into_iter().map(RefCell::into_inner).collect();
        let mut log = this.log;
        let outcome = match written.as_slice() {
            [] => Ok(()),
            [only] => commit_one(subs[*only].take()),
            [targets @ .., coordinator] => {
                // Highest first, so that shard 0 comes last.
                let targets: Vec<usize> = targets.iter().rev().copied().collect();
                store.commit_several(*coordinator, &targets, &mut subs, &mut log)
            }
        };
        // Whatever is left only read, or is given up: it ends here, and
        // with it every turn this transaction held.
        drop(subs);
        match &outcome {
            Ok(()) => {
                if store.finished().len() >= TIDY_EVERY {
                    // What is left over is cleared at the next commit, at
                    // close, or when the store is opened.
                    let _ = store.tidy();
                }
            }
            Err(StoreError::Conflict) => {
                store
                    .lost()
                    .insert(std::thread::current().id(), written.into_iter().collect());
            }
            Err(_) => {}
        }
        outcome
    }

    fn roll_back(self: Box<Self>) -> StoreResult<()> {
        let mut result = Ok(());
        for sub in self.subs {
            if let Some(txn) = sub.into_inner() {
                let ended = Box::new(txn).roll_back();
                if result.is_ok() {
                    result = ended;
                }
            }
        }
        result
    }

    // ----- store-wide values -----

    fn store_wide(&self) -> StoreResult<Option<StoreWide>> {
        self.at(0, |txn| txn.store_wide())
    }

    fn put_store_wide(&mut self, row: &StoreWide) -> StoreResult<()> {
        self.put(Row::StoreWide(row.clone()))
    }

    fn calibration(&self) -> StoreResult<Option<Calibration>> {
        self.at(0, |txn| txn.calibration())
    }

    fn put_calibration(&mut self, row: &Calibration) -> StoreResult<()> {
        self.put(Row::Calibration(row.clone()))
    }

    fn meta(&self, key: &str) -> StoreResult<Option<String>> {
        if !open_key(key) {
            return Ok(None);
        }
        self.at(self.store.of_meta(key), |txn| txn.meta(key))
    }

    fn put_meta(&mut self, key: &str, value: &str) -> StoreResult<()> {
        self.put(Row::Meta(MetaRow {
            key: key.to_owned(),
            value: value.to_owned(),
        }))
    }

    fn delete_meta(&mut self, key: &str) -> StoreResult<()> {
        if !open_key(key) {
            return Err(reserved_key());
        }
        self.write(self.store.of_meta(key), WriteOp::Meta(key.to_owned()))
    }

    // ----- nodes and elements -----

    fn node_kind(&self, node: NodeId) -> StoreResult<Option<NodeKind>> {
        let k = self.store.of_node(node);
        match self.at(k, |txn| txn.node_kind(node))? {
            // Triggers and situations are on shard 0.
            None if k != 0 => self.at(0, |txn| txn.node_kind(node)),
            found => Ok(found),
        }
    }

    fn element_version(&self, id: ElementId) -> StoreResult<Option<ElementVersion>> {
        self.at(self.store.of_version(id), |txn| txn.element_version(id))
    }

    fn element_versions_of(&self, node: NodeId) -> StoreResult<Vec<ElementVersion>> {
        let rows = self.all(|txn| txn.element_versions_of(node))?;
        Ok(in_order(rows, |row| row.id, None))
    }

    fn put_element_version(&mut self, row: &ElementVersion) -> StoreResult<()> {
        self.put(Row::ElementVersion(row.clone()))
    }

    fn delete_element_version(&mut self, id: ElementId) -> StoreResult<()> {
        self.write(self.store.of_version(id), WriteOp::Version(id))
    }

    fn element_node(&self, node: NodeId) -> StoreResult<Option<ElementNode>> {
        self.at(self.store.of_node(node), |txn| txn.element_node(node))
    }

    fn element_nodes(&self, after: Option<NodeId>, limit: usize) -> StoreResult<Vec<ElementNode>> {
        let rows = self.all(|txn| txn.element_nodes(after, limit))?;
        Ok(in_order(rows, |row| row.node, Some(limit)))
    }

    fn put_element_node(&mut self, row: &ElementNode) -> StoreResult<()> {
        self.put(Row::ElementNode(row.clone()))
    }

    fn delete_element_node(&mut self, node: NodeId) -> StoreResult<()> {
        self.write(self.store.of_node(node), WriteOp::Node(node))
    }

    fn element_vector(&self, node: NodeId) -> StoreResult<Option<MeaningVector>> {
        self.at(self.store.of_node(node), |txn| txn.element_vector(node))
    }

    fn element_vectors(
        &self,
        after: Option<NodeId>,
        limit: usize,
    ) -> StoreResult<Vec<ElementVectorRow>> {
        let rows = self.all(|txn| txn.element_vectors(after, limit))?;
        Ok(in_order(rows, |row| row.node, Some(limit)))
    }

    fn put_element_vector(&mut self, node: NodeId, vector: &MeaningVector) -> StoreResult<()> {
        self.put(Row::ElementVector(ElementVectorRow {
            node,
            vector: vector.clone(),
        }))
    }

    fn delete_element_vector(&mut self, node: NodeId) -> StoreResult<()> {
        self.write(self.store.of_node(node), WriteOp::Vector(node))
    }

    // ----- relationship rows -----

    fn weight(&self, owner: NodeId, target: NodeId) -> StoreResult<Option<WeightEntry>> {
        self.at(self.store.of_node(owner), |txn| txn.weight(owner, target))
    }

    fn row(&self, owner: NodeId) -> StoreResult<Vec<WeightEntry>> {
        self.at(self.store.of_node(owner), |txn| txn.row(owner))
    }

    fn weights_to(&self, target: NodeId) -> StoreResult<Vec<WeightEntry>> {
        let rows = self.all(|txn| txn.weights_to(target))?;
        Ok(in_order(rows, |row| row.owner, None))
    }

    fn put_weight(&mut self, entry: &WeightEntry) -> StoreResult<()> {
        self.put(Row::Weight(*entry))
    }

    fn delete_row(&mut self, owner: NodeId) -> StoreResult<()> {
        self.write(self.store.of_node(owner), WriteOp::Weights(owner))
    }

    // ----- triggers and situations (shard 0) -----

    fn trigger(&self, node: NodeId) -> StoreResult<Option<TriggerRow>> {
        self.at(0, |txn| txn.trigger(node))
    }

    fn trigger_by_spec(&self, spec: &TriggerSpec) -> StoreResult<Option<TriggerRow>> {
        self.at(0, |txn| txn.trigger_by_spec(spec))
    }

    fn triggers(&self, of_type: Option<TriggerType>) -> StoreResult<Vec<TriggerRow>> {
        self.at(0, |txn| txn.triggers(of_type))
    }

    fn put_trigger(&mut self, row: &TriggerRow) -> StoreResult<()> {
        self.put(Row::Trigger(row.clone()))
    }

    fn situation(&self, id: NodeId) -> StoreResult<Option<SituationRow>> {
        self.at(0, |txn| txn.situation(id))
    }

    fn situations(&self, after: Option<NodeId>, limit: usize) -> StoreResult<Vec<SituationRow>> {
        self.at(0, |txn| txn.situations(after, limit))
    }

    fn put_situation(&mut self, row: &SituationRow) -> StoreResult<()> {
        self.put(Row::Situation(row.clone()))
    }

    // ----- documents (shard 0) and chunks -----

    fn document(&self, id: DocId) -> StoreResult<Option<DocumentRow>> {
        self.at(0, |txn| txn.document(id))
    }

    fn document_by_path(&self, path: &str) -> StoreResult<Option<DocumentRow>> {
        self.at(0, |txn| txn.document_by_path(path))
    }

    fn documents(&self) -> StoreResult<Vec<DocumentRow>> {
        self.at(0, |txn| txn.documents())
    }

    fn put_document(&mut self, row: &DocumentRow) -> StoreResult<()> {
        self.put(Row::Document(row.clone()))
    }

    fn delete_document(&mut self, id: DocId) -> StoreResult<()> {
        self.write(0, WriteOp::Document(id))
    }

    fn chunk(&self, id: ChunkId) -> StoreResult<Option<ChunkRow>> {
        self.at(self.store.of_chunk(id), |txn| txn.chunk(id))
    }

    fn chunks_of_document(&self, doc: DocId) -> StoreResult<Vec<ChunkRow>> {
        let rows = self.all(|txn| txn.chunks_of_document(doc))?;
        Ok(in_order(rows, |row| (row.number, row.id), None))
    }

    fn chunks(&self, after: Option<ChunkId>, limit: usize) -> StoreResult<Vec<ChunkRow>> {
        let rows = self.all(|txn| txn.chunks(after, limit))?;
        Ok(in_order(rows, |row| row.id, Some(limit)))
    }

    fn put_chunk(&mut self, row: &ChunkRow) -> StoreResult<()> {
        self.put(Row::Chunk(row.clone()))
    }

    fn delete_chunk(&mut self, id: ChunkId) -> StoreResult<()> {
        self.write(self.store.of_chunk(id), WriteOp::Chunk(id))
    }

    // ----- the exact-word index -----

    fn words_of(&self, holder: Holder) -> StoreResult<Vec<WordRow>> {
        self.at(self.store.of_holder(holder), |txn| txn.words_of(holder))
    }

    fn holders_of_word(&self, kind: WordKind, word: &str) -> StoreResult<Vec<Holder>> {
        let rows = self.all(|txn| txn.holders_of_word(kind, word))?;
        Ok(in_order(rows, |holder| codec::holder_cells(*holder), None))
    }

    fn put_word(&mut self, row: &WordRow) -> StoreResult<()> {
        self.put(Row::Word(row.clone()))
    }

    fn delete_words_of(&mut self, holder: Holder) -> StoreResult<()> {
        self.write(self.store.of_holder(holder), WriteOp::Words(holder))
    }

    // ----- pairs (shard 0) -----

    fn pair(&self, a: NodeId, b: NodeId) -> StoreResult<Option<PairRow>> {
        self.at(0, |txn| txn.pair(a, b))
    }

    fn pairs_of(&self, node: NodeId) -> StoreResult<Vec<PairRow>> {
        self.at(0, |txn| txn.pairs_of(node))
    }

    fn pairs(&self) -> StoreResult<Vec<PairRow>> {
        self.at(0, |txn| txn.pairs())
    }

    fn put_pair(&mut self, row: &PairRow) -> StoreResult<()> {
        self.put(Row::Pair(*row))
    }

    fn delete_pair(&mut self, a: NodeId, b: NodeId) -> StoreResult<()> {
        self.write(0, WriteOp::Pair(a, b))
    }

    // ----- sessions, turns and what hangs on them -----

    fn session(&self, id: &SessionId) -> StoreResult<Option<SessionRow>> {
        self.at(self.store.of_session(id), |txn| txn.session(id))
    }

    fn sessions(&self) -> StoreResult<Vec<SessionRow>> {
        let rows = self.all(|txn| txn.sessions())?;
        Ok(in_order(rows, |row| row.id.0.clone(), None))
    }

    fn put_session(&mut self, row: &SessionRow) -> StoreResult<()> {
        self.put(Row::Session(row.clone()))
    }

    fn turn(&self, number: TurnNo) -> StoreResult<Option<TurnRow>> {
        self.at(self.store.of_turn(number), |txn| txn.turn(number))
    }

    fn open_turns(&self) -> StoreResult<Vec<TurnRow>> {
        let rows = self.all(|txn| txn.open_turns())?;
        Ok(in_order(rows, |row| row.number, None))
    }

    fn put_turn(&mut self, row: &TurnRow) -> StoreResult<()> {
        self.put(Row::Turn(row.clone()))
    }

    fn actions_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<ActionRecord>> {
        self.at(self.store.of_turn(turn), |txn| txn.actions_of_turn(turn))
    }

    fn put_action(&mut self, row: &ActionRecord) -> StoreResult<()> {
        self.put(Row::Action(row.clone()))
    }

    fn point(&self, id: PointId) -> StoreResult<Option<PointRecord>> {
        Ok(self.find(|txn| txn.point(id))?.map(|(_, row)| row))
    }

    fn points_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<PointRecord>> {
        self.at(self.store.of_turn(turn), |txn| txn.points_of_turn(turn))
    }

    fn put_point(&mut self, row: &PointRecord) -> StoreResult<()> {
        self.put(Row::Point(row.clone()))
    }

    fn report(&self, owner: ReportOwner) -> StoreResult<Option<AttentionReport>> {
        self.at(self.store.of_owner(owner), |txn| txn.report(owner))
    }

    fn put_report(&mut self, owner: ReportOwner, report: &AttentionReport) -> StoreResult<()> {
        self.put(Row::Report(ReportRow {
            owner,
            report: report.clone(),
        }))
    }

    // ----- rounds (shard 0), rests, passes (shard 0) -----

    fn round(&self, id: RoundId) -> StoreResult<Option<RoundRow>> {
        self.at(0, |txn| txn.round(id))
    }

    fn round_by_number(&self, number: RoundNo) -> StoreResult<Option<RoundRow>> {
        self.at(0, |txn| txn.round_by_number(number))
    }

    fn put_round(&mut self, row: &RoundRow) -> StoreResult<()> {
        self.put(Row::Round(row.clone()))
    }

    fn rest(&self, node: NodeId, session: &SessionId) -> StoreResult<Option<RestRow>> {
        self.at(self.store.of_session(session), |txn| {
            txn.rest(node, session)
        })
    }

    fn rests_of_session(&self, session: &SessionId) -> StoreResult<Vec<RestRow>> {
        self.at(self.store.of_session(session), |txn| {
            txn.rests_of_session(session)
        })
    }

    fn put_rest(&mut self, row: &RestRow) -> StoreResult<()> {
        self.put(Row::Rest(row.clone()))
    }

    fn delete_rest(&mut self, node: NodeId, session: &SessionId) -> StoreResult<()> {
        self.write(
            self.store.of_session(session),
            WriteOp::Rest(node, session.clone()),
        )
    }

    fn pass(&self, id: PassId) -> StoreResult<Option<PassRow>> {
        self.at(0, |txn| txn.pass(id))
    }

    fn open_pass(&self) -> StoreResult<Option<PassRow>> {
        self.at(0, |txn| txn.open_pass())
    }

    fn put_pass(&mut self, row: &PassRow) -> StoreResult<()> {
        self.put(Row::Pass(row.clone()))
    }

    // ----- records -----

    fn occasion(&self, id: OccasionId) -> StoreResult<Option<OccasionRecord>> {
        Ok(self.find(|txn| txn.occasion(id))?.map(|(_, row)| row))
    }

    fn occasions_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<OccasionRecord>> {
        self.at(self.store.of_turn(turn), |txn| txn.occasions_of_turn(turn))
    }

    fn occasions_of_pass(&self, pass: PassId) -> StoreResult<Vec<OccasionRecord>> {
        let rows = self.all(|txn| txn.occasions_of_pass(pass))?;
        Ok(in_order(rows, |row| row.id, None))
    }

    fn occasions_of_node(&self, node: NodeId) -> StoreResult<Vec<OccasionRecord>> {
        let rows = self.all(|txn| txn.occasions_of_node(node))?;
        Ok(in_order(rows, |row| row.id, None))
    }

    fn put_occasion(&mut self, row: &OccasionRecord) -> StoreResult<()> {
        self.put(Row::Occasion(row.clone()))
    }

    fn delete_occasion(&mut self, id: OccasionId) -> StoreResult<()> {
        match self.find(|txn| txn.occasion(id))? {
            Some((k, _)) => self.write(k, WriteOp::Occasion(id)),
            None => Ok(()),
        }
    }

    fn exposures_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<ExposureRecord>> {
        self.at(self.store.of_turn(turn), |txn| txn.exposures_of_turn(turn))
    }

    fn put_exposure(&mut self, row: &ExposureRecord) -> StoreResult<()> {
        self.put(Row::Exposure(row.clone()))
    }

    fn commands_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<CommandRecord>> {
        self.at(self.store.of_turn(turn), |txn| txn.commands_of_turn(turn))
    }

    fn commands_of_pass(&self, pass: PassId) -> StoreResult<Vec<CommandRecord>> {
        let rows = self.all(|txn| txn.commands_of_pass(pass))?;
        Ok(in_order(rows, |row| row.id, None))
    }

    fn put_command(&mut self, row: &CommandRecord) -> StoreResult<()> {
        self.put(Row::Command(row.clone()))
    }

    fn request(&self, id: &RequestId) -> StoreResult<Option<RequestRecord>> {
        self.at(self.store.of_request(id), |txn| txn.request(id))
    }

    fn put_request(&mut self, row: &RequestRecord) -> StoreResult<()> {
        self.put(Row::Request(row.clone()))
    }

    // ----- whole tables -----

    // ----- scopes (shard 0), and what a scope holds for an element (with
    // the element) -----

    fn scope(&self, id: ScopeId) -> StoreResult<Option<ScopeRow>> {
        self.at(0, |txn| txn.scope(id))
    }

    fn scope_by_name(&self, name: &str) -> StoreResult<Option<ScopeRow>> {
        self.at(0, |txn| txn.scope_by_name(name))
    }

    fn scopes(&self) -> StoreResult<Vec<ScopeRow>> {
        self.at(0, |txn| txn.scopes())
    }

    fn put_scope(&mut self, row: &ScopeRow) -> StoreResult<()> {
        if let Some(holder) = self.scope_by_name(&row.name)?
            && holder.id != row.id
        {
            return Err(StoreError::Constraint(format!(
                "the scope name {:?} is taken",
                row.name
            )));
        }
        self.put(Row::Scope(row.clone()))
    }

    fn layer(&self, scope: ScopeId, owner: NodeId, target: NodeId) -> StoreResult<Option<f64>> {
        self.at(self.store.of_node(owner), |txn| {
            txn.layer(scope, owner, target)
        })
    }

    fn layer_row(&self, scope: ScopeId, owner: NodeId) -> StoreResult<Vec<LayerEntry>> {
        self.at(self.store.of_node(owner), |txn| txn.layer_row(scope, owner))
    }

    fn layers_of(&self, owner: NodeId) -> StoreResult<Vec<LayerEntry>> {
        self.at(self.store.of_node(owner), |txn| txn.layers_of(owner))
    }

    fn layers_to(&self, target: NodeId) -> StoreResult<Vec<LayerEntry>> {
        let rows = self.all(|txn| txn.layers_to(target))?;
        Ok(in_order(rows, |row| (row.scope, row.owner), None))
    }

    fn put_layer(&mut self, entry: &LayerEntry) -> StoreResult<()> {
        self.put(Row::Layer(*entry))
    }

    fn delete_layers_of(&mut self, owner: NodeId) -> StoreResult<()> {
        self.write(self.store.of_node(owner), WriteOp::Layers(owner))
    }

    fn record(&self, scope: ScopeId, node: NodeId) -> StoreResult<Option<RecordRow>> {
        self.at(self.store.of_node(node), |txn| txn.record(scope, node))
    }

    fn records_of(&self, node: NodeId) -> StoreResult<Vec<RecordRow>> {
        self.at(self.store.of_node(node), |txn| txn.records_of(node))
    }

    fn put_record(&mut self, row: &RecordRow) -> StoreResult<()> {
        self.put(Row::Record(row.clone()))
    }

    fn delete_records_of(&mut self, node: NodeId) -> StoreResult<()> {
        self.write(self.store.of_node(node), WriteOp::Records(node))
    }

    fn view_wide(&self, seat: ScopeId) -> StoreResult<Option<ViewWide>> {
        self.at(0, |txn| txn.view_wide(seat))
    }

    fn view_wides(&self) -> StoreResult<Vec<ViewWide>> {
        self.at(0, |txn| txn.view_wides())
    }

    fn put_view_wide(&mut self, row: &ViewWide) -> StoreResult<()> {
        self.put(Row::ViewWide(row.clone()))
    }

    fn unviewed(&self) -> &dyn Txn {
        self
    }

    fn unviewed_mut(&mut self) -> &mut dyn Txn {
        self
    }

    fn count(&self, table: Table) -> StoreResult<u64> {
        if on_shard_0(table) {
            return self.at(0, |txn| txn.count(table));
        }
        let mut count = 0;
        for k in 0..self.subs.len() {
            count += self.at(k, |txn| txn.count(table))?;
            if table == Table::Meta {
                count -= self.own_count(k)?;
            }
        }
        Ok(count)
    }

    /// A page of a table in key order. For a table spread over the shards
    /// this reads `offset + limit` rows of each shard, so paging to the end
    /// of a large table costs more with every page; bulk work reads each
    /// shard's file in turn instead.
    fn scan(&self, table: Table, offset: u64, limit: usize) -> StoreResult<Vec<Row>> {
        if on_shard_0(table) {
            return self.at(0, |txn| txn.scan(table, offset, limit));
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let skip = usize::try_from(offset).unwrap_or(usize::MAX);
        let want = skip.saturating_add(limit);
        let mut rows = Vec::new();
        for k in 0..self.subs.len() {
            let from = if table == Table::Meta {
                self.own_count(k)?
            } else {
                0
            };
            rows.extend(self.at(k, |txn| txn.scan(table, from, want))?);
        }
        rows.sort_by_cached_key(key_of);
        Ok(rows.into_iter().skip(skip).take(limit).collect())
    }

    fn put_row(&mut self, row: &Row) -> StoreResult<()> {
        self.put(row.clone())
    }
}

#[cfg(test)]
mod tests;
