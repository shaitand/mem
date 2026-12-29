// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The store on disk: opening and creating, the guard against a second
//! opener, the marker of engine and format, migration, ids, the integrity
//! check and backup (SPEC.md sections 22.1, rule 10, 22.2 and 22.3).
//!
//! Nothing here names an engine; the file is reached through the driver
//! boundary.

use crate::codec;
use crate::driver::{self, Conn, Driver, TxnMode, Writers};
use crate::ids::{Ids, KINDS, Mark, slot};
use crate::queue::{Refused, WriterQueue};
use crate::schema::{self, SchemaPlan};
use crate::sql;
use crate::txn::{self, SqlTxn, WriterError};
use mem_types::{
    Config, EngineSetting, IdKind, Store, StoreError, StoreResult, StoreSyncSetting, Table, Txn,
};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// How a store is opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlOptions {
    /// The database engine (section 30.4, `engine`). A build without that
    /// engine refuses to open.
    pub engine: EngineSetting,
    /// How hard a commit is pressed to disk (section 30.4, `store_sync`).
    pub sync: StoreSyncSetting,
    /// Whether to create the store when there is no file at the path. When
    /// this is off, a missing file is an error.
    pub create: bool,
    /// The longest a writer waits for its turn (section 22.1, rule 3). A
    /// writer that waits longer fails with `StoreError::Conflict`.
    pub writer_wait: Duration,
    /// How many idle connections are kept for the next transactions. More
    /// are opened when more transactions are open at once, and closed again
    /// afterwards.
    pub connections_kept: usize,
}

impl Default for SqlOptions {
    /// SQLite, every commit pressed to disk, the store created if it is
    /// not there, five seconds of waiting for the turn to write, eight
    /// connections kept.
    fn default() -> Self {
        SqlOptions {
            engine: EngineSetting::default(),
            sync: StoreSyncSetting::default(),
            create: true,
            writer_wait: Duration::from_secs(5),
            connections_kept: 8,
        }
    }
}

impl SqlOptions {
    /// The options the configuration asks for: its `engine` and its
    /// `store_sync`, and the defaults for the rest.
    pub fn from_config(config: &Config) -> Self {
        SqlOptions {
            engine: config.engine,
            sync: config.store_sync,
            ..SqlOptions::default()
        }
    }
}

/// What opening a store did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    /// Whether the store was created by this opening.
    pub created: bool,
    /// The schema version the file had, if it was older than the program's
    /// and was migrated.
    pub migrated_from: Option<u64>,
    /// The backup written before that migration.
    pub migration_backup: Option<PathBuf>,
    /// The schema version the store has now.
    pub schema_version: u64,
}

/// Counts for the health check and the statistics (section 22.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreStats {
    /// Commits that wrote, since the store was opened.
    pub commits: u64,
    /// Transactions that failed with `Conflict`.
    pub conflicts: u64,
    /// Turns to write that were given.
    pub writer_turns: u64,
    /// The longest any writer waited for its turn.
    pub longest_writer_wait: Duration,
    /// Writers whose wait passed the bound.
    pub writers_gave_up: u64,
}

/// The start of the message of the error a second opener gets.
const ALREADY_OPEN: &str = "the store is already open";

/// Whether an error from [`SqlStore::open`] says that the store's file is
/// already open, in this process or in another (section 22.3).
pub fn is_already_open(error: &StoreError) -> bool {
    matches!(error, StoreError::Engine(message) if message.starts_with(ALREADY_OPEN))
}

/// The file beside the store that is locked for as long as the store is
/// open.
fn guard_path(store: &Path) -> PathBuf {
    let mut name = store.as_os_str().to_owned();
    name.push(".guard");
    PathBuf::from(name)
}

/// The lock that keeps a second opener out. It is released when the file
/// is closed: when this is dropped, or when the process ends, however it
/// ends.
struct Guard {
    _file: File,
}

impl Guard {
    fn take(store: &Path) -> StoreResult<Guard> {
        let path = guard_path(store);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| file_error("the guard file", &path, &e))?;
        match file.try_lock() {
            Ok(()) => Ok(Guard { _file: file }),
            Err(TryLockError::WouldBlock) => Err(StoreError::Engine(format!(
                "{ALREADY_OPEN}: another opener holds {}",
                path.display()
            ))),
            Err(TryLockError::Error(e)) => Err(file_error("the guard file", &path, &e)),
        }
    }
}

fn file_error(what: &str, path: &Path, error: &std::io::Error) -> StoreError {
    StoreError::Engine(format!("{what} {}: {error}", path.display()))
}

/// What is at a path before any engine touches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    /// No file, or an empty one.
    Nothing,
    /// A file with the header of a database.
    Database,
}

/// The first bytes of every database file of the SQLite family.
const MAGIC: &[u8; 16] = b"SQLite format 3\0";
/// The file-format version Turso writes into a file in its concurrent
/// mode, which SQLite cannot open (section 22.2).
const TURSO_CONCURRENT_VERSION: u8 = 255;

/// Looks at the header of the file without an engine, so that a file no
/// engine of this build could read is still told apart: not a database at
/// all, or a database of the other engine.
fn sniff(path: &Path) -> StoreResult<Found> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Found::Nothing),
        Err(e) => return Err(file_error("the store file", path, &e)),
    };
    let mut header = [0_u8; 20];
    let mut have = 0;
    while have < header.len() {
        match file.read(&mut header[have..]) {
            Ok(0) => break,
            Ok(n) => have += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(file_error("the store file", path, &e)),
        }
    }
    if have == 0 {
        return Ok(Found::Nothing);
    }
    if have < header.len() || &header[..16] != MAGIC {
        return Err(StoreError::Corrupt(format!(
            "{} is not a database",
            path.display()
        )));
    }
    let (write_version, read_version) = (header[18], header[19]);
    if write_version == TURSO_CONCURRENT_VERSION || read_version == TURSO_CONCURRENT_VERSION {
        return Err(StoreError::WrongEngine {
            found: "turso".into(),
        });
    }
    if !(1..=2).contains(&write_version) || !(1..=2).contains(&read_version) {
        return Err(StoreError::Corrupt(format!(
            "{} has the file-format version {write_version}/{read_version}, which no engine of this program writes",
            path.display()
        )));
    }
    Ok(Found::Database)
}

/// A path that does not exist yet, made from `base` and a number if needed.
fn unused_path(base: &Path) -> StoreResult<PathBuf> {
    if !base.exists() {
        return Ok(base.to_owned());
    }
    for n in 1..10_000_u32 {
        let mut name = base.as_os_str().to_owned();
        name.push(format!(".{n}"));
        let path = PathBuf::from(name);
        if !path.exists() {
            return Ok(path);
        }
    }
    Err(StoreError::Engine(format!(
        "no unused name was found for {}",
        base.display()
    )))
}

/// Presses a file that was just written to disk.
fn sync_file(path: &Path) -> StoreResult<()> {
    OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| file.sync_all())
        .map_err(|e| file_error("the backup", path, &e))
}

/// Writes a consistent copy of the database into a new file and presses it
/// to disk. Nothing is left behind if it fails.
fn copy_database(conn: &mut dyn Conn, target: &Path) -> StoreResult<()> {
    if target.exists() {
        return Err(StoreError::Engine(format!(
            "{} exists already; a backup is written to a new file",
            target.display()
        )));
    }
    let copied = conn.copy_into(target).and_then(|()| sync_file(target));
    if copied.is_err() {
        // Half a backup must not be taken for a whole one.
        let _ = std::fs::remove_file(target);
    }
    copied
}

/// What every transaction of a store shares.
pub(crate) struct Shared {
    /// The number of this store among those opened by the process, from 1.
    pub(crate) number: u64,
    pub(crate) driver: Box<dyn Driver>,
    path: PathBuf,
    sync: StoreSyncSetting,
    /// Idle connections.
    idle: Mutex<Vec<Box<dyn Conn>>>,
    connections_kept: usize,
    /// The line of writers.
    pub(crate) queue: WriterQueue,
    pub(crate) writer_wait: Duration,
    /// How many commits have written. A reader that turns writer compares
    /// it with what it was when its picture was taken.
    pub(crate) commits: AtomicU64,
    pub(crate) conflicts: AtomicU64,
    pub(crate) ids: Ids,
}

impl Shared {
    /// A connection with no transaction open: an idle one, or a new one.
    pub(crate) fn take_conn(&self) -> StoreResult<Box<dyn Conn>> {
        let idle = self
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        match idle {
            Some(conn) => Ok(conn),
            None => self.driver.connect(&self.path, self.sync),
        }
    }

    /// Gives back a connection with no transaction open.
    pub(crate) fn give_conn(&self, conn: Box<dyn Conn>) {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        if idle.len() < self.connections_kept {
            idle.push(conn);
        }
    }

    /// Writes marks of the id counters in a transaction of their own,
    /// taking the turn to write. `marks` is asked for once the turn is
    /// held; if it gives none, nothing is written. A turn that is not had
    /// in time is a lost conflict, as it is for any writer: the operation
    /// that wanted the id is run again.
    fn write_marks(&self, marks: &dyn Fn() -> Vec<Mark>) -> StoreResult<Vec<Mark>> {
        let _turn =
            match self.driver.writers() {
                Writers::OneAtATime => {
                    Some(self.queue.take(self.writer_wait).map_err(|refused| {
                        match refused {
                            Refused::TimedOut => {
                                self.conflicts.fetch_add(1, Ordering::Relaxed);
                                StoreError::Conflict
                            }
                            Refused::SameThread => StoreError::Engine(
                                "no id could be reserved: this thread holds the turn to write"
                                    .to_owned(),
                            ),
                        }
                    })?)
                }
                Writers::Together => None,
            };
        let marks = marks();
        if marks.is_empty() {
            return Ok(marks);
        }
        let mut conn = self.take_conn()?;
        schema::in_transaction(conn.as_mut(), &mut |conn| {
            for (kind, mark) in &marks {
                schema::info_put(conn, schema::info_id_mark(*kind), &mark.to_string())?;
            }
            Ok(())
        })?;
        self.commits.fetch_add(1, Ordering::SeqCst);
        self.give_conn(conn);
        Ok(marks)
    }
}

/// The numbers given to the stores this process opens.
static STORE_NUMBERS: AtomicU64 = AtomicU64::new(1);

/// A store on disk (SPEC.md section 22). It implements the storage
/// interface of `mem_types`.
///
/// One process opens the file (section 22.3): a second opening of the same
/// file, from this process or another, is refused for as long as this value
/// lives. Inside the process any number of threads use it at once.
pub struct SqlStore {
    // Dropped first: the connections close before the guard is released.
    shared: Shared,
    opened: Opened,
    closed: bool,
    _guard: Guard,
}

impl SqlStore {
    /// Opens the store at `path`, creating it if `options.create` is set
    /// and nothing is there.
    ///
    /// - A file that is already open is refused; [`is_already_open`] tells
    ///   that error from others.
    /// - A file made by the other engine is refused with
    ///   `StoreError::WrongEngine` (section 22.2).
    /// - A file whose schema is newer than this program's is refused with
    ///   `StoreError::TooNew` (section 22.1, rule 10).
    /// - A file whose schema is older is first copied whole to a new file
    ///   beside it and then migrated, each step in one transaction.
    ///   [`opened`](SqlStore::opened) names the copy.
    /// - A file that is not a database, or is not a store of this program,
    ///   or is damaged where opening reads it, is refused with
    ///   `StoreError::Corrupt`. Nothing is written into such a file.
    pub fn open(path: impl AsRef<Path>, options: &SqlOptions) -> StoreResult<SqlStore> {
        Self::open_with_plan(path.as_ref(), options, &schema::PLAN)
    }

    /// Opens a store as a program with the given schema versions would.
    pub(crate) fn open_with_plan(
        path: &Path,
        options: &SqlOptions,
        plan: &SchemaPlan,
    ) -> StoreResult<SqlStore> {
        let driver = driver::driver_for(options.engine)?;
        // Before anything is created beside a file that is not a store.
        let found = sniff(path)?;
        if found == Found::Nothing && !options.create {
            return Err(StoreError::Engine(format!(
                "there is no store at {}",
                path.display()
            )));
        }
        let guard = Guard::take(path)?;
        // Again, now that no other opener can be half way through creating.
        sniff(path)?;
        let mut conn = driver.connect(path, options.sync)?;
        let mut opened = Opened {
            created: false,
            migrated_from: None,
            migration_backup: None,
            schema_version: plan.current,
        };
        match schema::read_marker(conn.as_mut())? {
            None => {
                schema::create_store(conn.as_mut(), driver.engine(), plan)?;
                opened.created = true;
            }
            Some(marker) => {
                if marker.engine != driver.engine() {
                    return Err(StoreError::WrongEngine {
                        found: marker.engine,
                    });
                }
                if marker.format != schema::FORMAT {
                    return Err(schema::not_a_store("its format marker is another's"));
                }
                if marker.schema > plan.current {
                    return Err(StoreError::TooNew {
                        found: marker.schema,
                        supported: plan.current,
                    });
                }
                if marker.schema < plan.current {
                    let mut name = path.as_os_str().to_owned();
                    name.push(format!(".schema-{}.bak", marker.schema));
                    let backup = unused_path(Path::new(&name))?;
                    copy_database(conn.as_mut(), &backup)?;
                    schema::migrate(conn.as_mut(), marker.schema, plan)?;
                    opened.migrated_from = Some(marker.schema);
                    opened.migration_backup = Some(backup);
                }
            }
        }
        let ids = open_ids(conn.as_mut())?;
        Ok(SqlStore {
            shared: Shared {
                number: STORE_NUMBERS.fetch_add(1, Ordering::Relaxed),
                driver,
                path: path.to_owned(),
                sync: options.sync,
                idle: Mutex::new(vec![conn]),
                connections_kept: options.connections_kept.max(1),
                queue: WriterQueue::new(),
                writer_wait: options.writer_wait,
                commits: AtomicU64::new(0),
                conflicts: AtomicU64::new(0),
                ids,
            },
            opened,
            closed: false,
            _guard: guard,
        })
    }

    /// What the transactions of this store share. A store of several
    /// shards begins transactions on each shard through it.
    pub(crate) fn shared(&self) -> &Shared {
        &self.shared
    }

    /// The path of the store's file.
    pub fn path(&self) -> &Path {
        &self.shared.path
    }

    /// The name of the engine underneath, as the file's marker has it.
    pub fn engine(&self) -> &'static str {
        self.shared.driver.engine()
    }

    /// What opening the store did.
    pub fn opened(&self) -> &Opened {
        &self.opened
    }

    /// Counts for the health check and the statistics.
    pub fn stats(&self) -> StoreStats {
        let queue = self.shared.queue.stats();
        StoreStats {
            commits: self.shared.commits.load(Ordering::SeqCst),
            conflicts: self.shared.conflicts.load(Ordering::Relaxed),
            writer_turns: queue.turns,
            longest_writer_wait: queue.longest_wait,
            writers_gave_up: queue.gave_up,
        }
    }

    /// Checks the file (section 22.1, rule 10): the engine's own check of
    /// its pages and indexes, the marker, and every stored row against the
    /// coding of rows (it must be readable, and its key and lookup columns
    /// must say what the row says). Gives what it found wrong, one line
    /// each; empty when the store is sound. It reads one consistent picture
    /// and does not hold writers up.
    pub fn integrity_check(&self) -> StoreResult<Vec<String>> {
        /// More findings than this are not listed one by one.
        const LISTED: usize = 50;
        let mut conn = self.shared.take_conn()?;
        let mut found = Vec::new();
        match conn.engine_check() {
            Ok(lines) => found.extend(lines.into_iter().map(|line| format!("engine: {line}"))),
            Err(error) => found.push(format!("engine: {error}")),
        }
        let mut rows_checked = Ok(());
        if conn.begin(TxnMode::Read).is_ok() {
            match schema::read_marker(conn.as_mut()) {
                Ok(Some(marker)) => {
                    if marker.engine != self.engine() || marker.format != schema::FORMAT {
                        found.push(format!("marker: the file says {marker:?}"));
                    }
                    if marker.schema != self.opened.schema_version {
                        found.push(format!(
                            "marker: the schema version is {}, not {}",
                            marker.schema, self.opened.schema_version
                        ));
                    }
                }
                Ok(None) => found.push("marker: the database is empty".to_owned()),
                Err(error) => found.push(format!("marker: {error}")),
            }
            let mut unlisted = 0_u64;
            for table in Table::ALL {
                let name = schema::def(table).name;
                let mut place = 0_u64;
                let scanned = conn.query(&sql::of(table).all, &[], &mut |cols| {
                    place += 1;
                    if let Some(wrong) = codec::check_stored(table, cols) {
                        if found.len() < LISTED {
                            found.push(format!("{name}, row {place}: {wrong}"));
                        } else {
                            unlisted += 1;
                        }
                    }
                    Ok(())
                });
                if let Err(error) = scanned {
                    found.push(format!("{name}: {error}"));
                }
            }
            if unlisted > 0 {
                found.push(format!("and {unlisted} more rows"));
            }
            rows_checked = conn.roll_back();
        } else {
            found.push("the store could not be read".to_owned());
        }
        if rows_checked.is_ok() {
            self.shared.give_conn(conn);
        }
        Ok(found)
    }

    /// Writes a consistent backup of the whole store into a new file
    /// (section 22.1, rule 10) while other threads go on reading and
    /// writing: the copy is the store as it stood at one commit. `target`
    /// must not exist. The copy is a store file like any other and is
    /// opened with [`SqlStore::open`].
    pub fn backup_to(&self, target: impl AsRef<Path>) -> StoreResult<()> {
        let mut conn = self.shared.take_conn()?;
        copy_database(conn.as_mut(), target.as_ref())?;
        self.shared.give_conn(conn);
        Ok(())
    }

    /// Closes the store in good order and reports whether that worked.
    /// Dropping the store does the same and cannot report.
    pub fn close(mut self) -> StoreResult<()> {
        self.close_in_good_order()
    }

    /// Writes the id counters back exactly, so that a clean restart leaves
    /// no gap in the ids.
    fn close_in_good_order(&mut self) -> StoreResult<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let ids = &self.shared.ids;
        self.shared.write_marks(&|| ids.closing()).map(drop)
    }
}

impl Drop for SqlStore {
    fn drop(&mut self) {
        // A close that fails leaves the marks ahead of the counters, which
        // costs a gap in the ids and nothing else.
        let _ = self.close_in_good_order();
    }
}

/// Sets up the id counters of a store being opened: each starts at the
/// greater of its stored mark and its greatest stored id plus 1, and the
/// marks are written a block ahead before any id is given.
fn open_ids(conn: &mut dyn Conn) -> StoreResult<Ids> {
    let mut starts = [1_u64; KINDS];
    for kind in IdKind::ALL {
        let name = schema::info_id_mark(kind);
        if let Some(mark) = schema::info_get(conn, name)? {
            let mark = mark.parse::<u64>().map_err(|_| {
                StoreError::Corrupt(format!("the id mark {name} holds {mark:?}, not a number"))
            })?;
            starts[slot(kind)] = starts[slot(kind)].max(mark);
        }
    }
    // The tables whose key is an id of each kind.
    let keyed = [
        (IdKind::Node, Table::ElementNode),
        (IdKind::Node, Table::Trigger),
        (IdKind::Node, Table::Situation),
        (IdKind::Element, Table::ElementVersion),
        (IdKind::Chunk, Table::Chunk),
        (IdKind::Document, Table::Document),
        (IdKind::Turn, Table::Turn),
        (IdKind::Round, Table::Round),
        (IdKind::Point, Table::Point),
        (IdKind::Occasion, Table::Occasion),
        (IdKind::Pass, Table::Pass),
        (IdKind::Exposure, Table::Exposure),
        (IdKind::Command, Table::Command),
    ];
    for (kind, table) in keyed {
        let mut greatest = None;
        conn.query(&sql::of(table).max_key, &[], &mut |cols| {
            // Nothing, for a table with no rows.
            if let driver::Value::Int(n) = cols.get(0)? {
                greatest = Some(n);
            }
            Ok(())
        })?;
        if let Some(greatest) = greatest.and_then(|n| u64::try_from(n).ok()) {
            starts[slot(kind)] = starts[slot(kind)].max(greatest.saturating_add(1));
        }
    }
    let (ids, marks) = Ids::opening(starts);
    schema::in_transaction(conn, &mut |conn| {
        for (kind, mark) in &marks {
            schema::info_put(conn, schema::info_id_mark(*kind), &mark.to_string())?;
        }
        Ok(())
    })?;
    ids.committed(&[0; KINDS], &marks);
    Ok(ids)
}

impl Store for SqlStore {
    /// Begins a transaction. Nothing is begun on the engine until its first
    /// read or write, and its picture of the store is taken then. See
    /// [`crate`] for what happens when it writes.
    fn begin(&self) -> StoreResult<Box<dyn Txn + '_>> {
        let shared = &self.shared;
        // The same operation run again after a lost conflict: straight into
        // the line of writers, so that it does not lose a second time.
        if txn::take_lost_mark(shared.number) {
            match SqlTxn::writer(shared) {
                Ok(writer) => return Ok(Box::new(writer)),
                // This thread holds the turn in another transaction; the
                // new one can still read.
                Err(WriterError::SameThread) => {}
                Err(WriterError::Store(error)) => {
                    // The turn was not had in time: the operation is run
                    // again, and stands in line first then too.
                    if error == StoreError::Conflict {
                        txn::mark_lost(shared.number);
                    }
                    return Err(error);
                }
            }
        }
        Ok(Box::new(SqlTxn::lazy(shared)))
    }

    fn begin_write(&self) -> StoreResult<Box<dyn Txn + '_>> {
        match SqlTxn::writer(&self.shared) {
            Ok(writer) => Ok(Box::new(writer)),
            Err(WriterError::SameThread) => {
                self.shared.conflicts.fetch_add(1, Ordering::Relaxed);
                Err(StoreError::Conflict)
            }
            Err(WriterError::Store(error)) => Err(error),
        }
    }

    fn begin_read(&self) -> StoreResult<Box<dyn Txn + '_>> {
        Ok(Box::new(SqlTxn::reader(&self.shared)))
    }

    fn next_id(&self, kind: IdKind) -> StoreResult<u64> {
        self.next_id_in_line(kind, true)
    }
}

impl SqlStore {
    /// The next id of a kind. When the room below the mark is used up the
    /// mark is raised first, in a small transaction that takes the turn to
    /// write, unless the caller must not stand in this store's line:
    /// `may_wait` is false for a thread that holds the turn on a higher
    /// shard of the same store, which could otherwise wait for a writer
    /// that waits for it (section 22.2, the order of writers). The id is
    /// then given from above the mark, as it is to the thread that holds
    /// this store's own turn, and the next commit here writes the mark
    /// past it.
    pub(crate) fn next_id_in_line(&self, kind: IdKind, may_wait: bool) -> StoreResult<u64> {
        let shared = &self.shared;
        loop {
            if let Some(id) = shared.ids.give(kind)? {
                return Ok(id);
            }
            // The room below the mark is used up. A thread that holds the
            // turn to write cannot wait for it; its own commit writes the
            // mark past the ids it takes meanwhile.
            if shared.driver.writers() == Writers::OneAtATime
                && (!may_wait || shared.queue.held_by_this_thread())
            {
                return shared.ids.give_beyond_mark(kind);
            }
            let marks =
                shared.write_marks(&|| shared.ids.mark_wanted(kind).into_iter().collect())?;
            shared.ids.committed(&[0; KINDS], &marks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::Value;
    use crate::schema::Migration;
    use crate::testdir::TestDir;
    use mem_types::{
        ElementNode, MetaRow, NodeId, Row, SessionId, SessionRow, TurnNo, WeightEntry,
    };

    // ----- an invented earlier schema, to prove the migration mechanism -----
    //
    // Version 1 of the invention kept the store's keys and values in a
    // table `settings (k, v)` and had no index by target on the weights.
    // Version 2 gave the settings table the columns of today under the name
    // `meta_v2`. Version 3 is today's layout: `meta`, and the index.

    fn invented_v1(conn: &mut dyn Conn) -> StoreResult<()> {
        let today = schema::create_script();
        let script = today
            .replace(
                "CREATE TABLE meta (name TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (name));",
                "CREATE TABLE settings (k TEXT NOT NULL, v TEXT NOT NULL, PRIMARY KEY (k));",
            )
            .replace(
                "CREATE INDEX weights_by_target ON weights (target, owner);\n",
                "",
            );
        assert_ne!(
            script, today,
            "the invention must differ from today's layout"
        );
        assert!(!script.contains("weights_by_target") && !script.contains("TABLE meta"));
        conn.run_script(&script)
    }

    fn step_1_to_2(conn: &mut dyn Conn) -> StoreResult<()> {
        conn.run_script(
            "CREATE TABLE meta_v2 (name TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (name));",
        )?;
        // Rows are carried over with their values bound, not pasted.
        let mut rows = Vec::new();
        conn.query("SELECT k, v FROM settings ORDER BY k", &[], &mut |cols| {
            rows.push((
                codec::text_at(cols, 0)?.to_owned(),
                codec::text_at(cols, 1)?.to_owned(),
            ));
            Ok(())
        })?;
        for (name, value) in &rows {
            conn.execute(
                "INSERT INTO meta_v2 (name, value) VALUES (?1, ?2)",
                &[Value::Text(name), Value::Text(value)],
            )?;
        }
        conn.run_script("DROP TABLE settings;")
    }

    fn step_2_to_3(conn: &mut dyn Conn) -> StoreResult<()> {
        conn.run_script(
            "ALTER TABLE meta_v2 RENAME TO meta;\n\
             CREATE INDEX weights_by_target ON weights (target, owner);",
        )
    }

    fn step_that_fails(conn: &mut dyn Conn) -> StoreResult<()> {
        step_2_to_3(conn)?;
        conn.execute("DELETE FROM meta", &[])?;
        Err(StoreError::Engine("the step was interrupted".into()))
    }

    static AS_OF_V1: SchemaPlan = SchemaPlan {
        current: 1,
        create: invented_v1,
        migrations: &[],
    };

    static AS_OF_V3: SchemaPlan = SchemaPlan {
        current: 3,
        create: |conn| conn.run_script(&schema::create_script()),
        migrations: &[
            Migration {
                from: 2,
                to: 3,
                run: step_2_to_3,
            },
            Migration {
                from: 1,
                to: 2,
                run: step_1_to_2,
            },
        ],
    };

    static AS_OF_V3_BROKEN: SchemaPlan = SchemaPlan {
        current: 3,
        create: |conn| conn.run_script(&schema::create_script()),
        migrations: &[
            Migration {
                from: 1,
                to: 2,
                run: step_1_to_2,
            },
            Migration {
                from: 2,
                to: 3,
                run: step_that_fails,
            },
        ],
    };

    static AS_OF_V3_WITH_A_GAP: SchemaPlan = SchemaPlan {
        current: 3,
        create: |conn| conn.run_script(&schema::create_script()),
        migrations: &[Migration {
            from: 2,
            to: 3,
            run: step_2_to_3,
        }],
    };

    fn options() -> SqlOptions {
        SqlOptions {
            sync: StoreSyncSetting::Normal,
            ..SqlOptions::default()
        }
    }

    /// A store as the invented version 1 left it, with rows in it.
    fn old_store(dir: &TestDir) -> PathBuf {
        let path = dir.file("old.db");
        let store = SqlStore::open_with_plan(&path, &options(), &AS_OF_V1).unwrap();
        assert!(store.opened().created);
        assert_eq!(store.opened().schema_version, 1);
        // The old layout is written to directly: today's statements do not
        // know its table of settings.
        let mut conn = store.shared.take_conn().unwrap();
        schema::in_transaction(conn.as_mut(), &mut |conn| {
            for (k, v) in [
                ("last_backup", "50"),
                ("quote ' \u{1f600}", "kept \0 whole"),
            ] {
                conn.execute(
                    "INSERT INTO settings (k, v) VALUES (?1, ?2)",
                    &[Value::Text(k), Value::Text(v)],
                )?;
            }
            Ok(())
        })
        .unwrap();
        store.shared.give_conn(conn);
        let mut txn = store.begin().unwrap();
        for owner in 1..=3 {
            txn.put_weight(&WeightEntry {
                owner: NodeId(owner),
                target: NodeId(9),
                weight: 0.1 + 0.2,
                ..WeightEntry::default()
            })
            .unwrap();
        }
        txn.commit().unwrap();
        store.close().unwrap();
        path
    }

    /// The layout of a database: every table and index with its definition.
    fn layout(store: &SqlStore) -> Vec<(String, String)> {
        let mut conn = store.shared.take_conn().unwrap();
        let mut objects = Vec::new();
        conn.query(
            "SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name",
            &[],
            &mut |cols| {
                // A renamed table keeps its definition with the new name in
                // quotes; the layout is the same.
                let sql = codec::text_at(cols, 1)?.replace('"', "");
                objects.push((codec::text_at(cols, 0)?.to_owned(), sql));
                Ok(())
            },
        )
        .unwrap();
        store.shared.give_conn(conn);
        objects
    }

    #[test]
    fn r22_1_10_a_store_of_an_earlier_schema_is_backed_up_and_migrated_step_by_step() {
        let dir = TestDir::new("migrate");
        let path = old_store(&dir);

        let store = SqlStore::open_with_plan(&path, &options(), &AS_OF_V3).unwrap();
        let opened = store.opened().clone();
        assert!(!opened.created);
        assert_eq!(opened.migrated_from, Some(1));
        assert_eq!(opened.schema_version, 3);

        // Everything the old store held is there, under today's layout and
        // through today's interface.
        let txn = store.begin().unwrap();
        assert_eq!(txn.meta("last_backup").unwrap().as_deref(), Some("50"));
        assert_eq!(
            txn.meta("quote ' \u{1f600}").unwrap().as_deref(),
            Some("kept \0 whole")
        );
        assert_eq!(txn.count(Table::Meta).unwrap(), 2);
        let to_nine = txn.weights_to(NodeId(9)).unwrap();
        assert_eq!(to_nine.len(), 3);
        assert_eq!(to_nine[0].weight.to_bits(), (0.1_f64 + 0.2).to_bits());
        txn.roll_back().unwrap();
        assert_eq!(store.integrity_check().unwrap(), Vec::<String>::new());

        // The migrated layout is the layout of a store created today.
        let fresh = SqlStore::open_with_plan(&dir.file("fresh.db"), &options(), &AS_OF_V3).unwrap();
        assert_eq!(layout(&store), layout(&fresh));
        drop(fresh);
        store.close().unwrap();

        // The backup was written first, to a new file, and is the old store
        // whole: schema 1, its settings table, its rows.
        let backup = opened.migration_backup.expect("a backup");
        assert!(backup.exists());
        assert_ne!(backup, path);
        let old = SqlStore::open_with_plan(&backup, &options(), &AS_OF_V1).unwrap();
        assert_eq!(old.opened().migrated_from, None);
        let mut conn = old.shared.take_conn().unwrap();
        let mut settings = 0;
        conn.query("SELECT k FROM settings", &[], &mut |_| {
            settings += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(settings, 2);
        old.shared.give_conn(conn);
        assert_eq!(old.begin().unwrap().count(Table::Weight).unwrap(), 3);
        drop(old);

        // Opened again, there is nothing left to migrate and no new backup.
        let again = SqlStore::open_with_plan(&path, &options(), &AS_OF_V3).unwrap();
        assert_eq!(again.opened().migrated_from, None);
        assert_eq!(again.opened().migration_backup, None);
    }

    #[test]
    fn r22_1_10_a_migration_step_that_fails_leaves_the_store_whole_at_the_step_before() {
        let dir = TestDir::new("migrate-fails");
        let path = old_store(&dir);
        let failed = SqlStore::open_with_plan(&path, &options(), &AS_OF_V3_BROKEN);
        assert_eq!(
            failed.err(),
            Some(StoreError::Engine("the step was interrupted".into()))
        );
        // The first step was kept, the second left no trace: the store is
        // at version 2, with its rows, and a program that knows the steps
        // finishes the work.
        let store = SqlStore::open_with_plan(&path, &options(), &AS_OF_V3).unwrap();
        assert_eq!(store.opened().migrated_from, Some(2));
        let txn = store.begin().unwrap();
        assert_eq!(
            txn.count(Table::Meta).unwrap(),
            2,
            "the failed step deleted nothing"
        );
        assert_eq!(txn.weights_to(NodeId(9)).unwrap().len(), 3);
        txn.roll_back().unwrap();
        // Two openings migrated, so two backups stand beside the store,
        // neither written over the other.
        let first = PathBuf::from(format!("{}.schema-1.bak", path.display()));
        let second = PathBuf::from(format!("{}.schema-2.bak", path.display()));
        assert!(first.exists() && second.exists());
    }

    #[test]
    fn r22_1_10_a_version_with_no_step_from_it_is_an_error_and_changes_nothing() {
        let dir = TestDir::new("migrate-gap");
        let path = old_store(&dir);
        let refused = SqlStore::open_with_plan(&path, &options(), &AS_OF_V3_WITH_A_GAP);
        assert!(
            matches!(&refused, Err(StoreError::Engine(m)) if m.contains("no migration from schema version 1")),
            "{:?}",
            refused.err()
        );
        let store = SqlStore::open_with_plan(&path, &options(), &AS_OF_V1).unwrap();
        assert_eq!(store.opened().migrated_from, None);
    }

    #[test]
    fn r22_1_10_a_schema_newer_than_the_program_is_not_opened_and_not_touched() {
        let dir = TestDir::new("too-new");
        let path = dir.file("new.db");
        let store = SqlStore::open_with_plan(&path, &options(), &AS_OF_V3).unwrap();
        let mut txn = store.begin().unwrap();
        txn.put_row(&Row::Meta(MetaRow {
            key: "k".into(),
            value: "v".into(),
        }))
        .unwrap();
        txn.commit().unwrap();
        store.close().unwrap();
        let before = std::fs::read(&path).unwrap();

        // The program of today knows no version above its own.
        let refused = SqlStore::open(&path, &options());
        assert_eq!(
            refused.err(),
            Some(StoreError::TooNew {
                found: 3,
                supported: SCHEMA_VERSION_OF_TODAY,
            })
        );
        assert_eq!(std::fs::read(&path).unwrap(), before, "not a byte changed");
        // It is still a good store for the program that made it.
        let store = SqlStore::open_with_plan(&path, &options(), &AS_OF_V3).unwrap();
        assert_eq!(
            store.begin().unwrap().meta("k").unwrap().as_deref(),
            Some("v")
        );
    }

    const SCHEMA_VERSION_OF_TODAY: u64 = schema::SCHEMA_VERSION;

    /// The layout version 1 shipped with: today's without the tables of
    /// scopes and without a session's seat and stack.
    fn shipped_v1(conn: &mut dyn Conn) -> StoreResult<()> {
        let today = schema::create_script();
        let script: String = today
            .lines()
            .filter(|line| {
                !["scopes", "layers", "records", "view_wides"]
                    .iter()
                    .any(|table| line.contains(&format!(" {table} ")))
            })
            .map(|line| line.replace(", seat INTEGER, stack TEXT", "") + "\n")
            .collect();
        assert!(!script.contains("scopes") && !script.contains("seat"));
        assert_eq!(script.matches("CREATE TABLE").count(), 26);
        conn.run_script(&script)
    }

    static AS_SHIPPED_V1: SchemaPlan = SchemaPlan {
        current: 1,
        create: shipped_v1,
        migrations: &[],
    };

    #[test]
    fn r31_12_21_a_store_made_before_scopes_is_migrated_and_holds_what_it_held() {
        let dir = TestDir::new("scopes");
        let path = dir.file("v1.db");
        let store = SqlStore::open_with_plan(&path, &options(), &AS_SHIPPED_V1).unwrap();
        assert_eq!(store.opened().schema_version, 1);
        // A session as version 1 wrote it: eight columns.
        let mut conn = store.shared.take_conn().unwrap();
        schema::in_transaction(conn.as_mut(), &mut |conn| {
            conn.execute(
                "INSERT INTO sessions (id, turn_count, open_round, open_turn, last_turn, \
                 ended, last_request, working_folder) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                &[
                    Value::Text("old"),
                    Value::Int(4),
                    Value::Null,
                    Value::Null,
                    Value::Int(9),
                    Value::Int(0),
                    Value::Int(77),
                    Value::Text("/work"),
                ],
            )
            .map(drop)
        })
        .unwrap();
        store.shared.give_conn(conn);
        let node = ElementNode {
            node: NodeId(3),
            settle_base: 0.1 + 0.2,
            ..ElementNode::default()
        };
        let entry = WeightEntry {
            owner: NodeId(3),
            target: NodeId(0),
            weight: 0.1 + 0.2,
            ..WeightEntry::default()
        };
        let mut txn = store.begin().unwrap();
        txn.put_element_node(&node).unwrap();
        txn.put_weight(&entry).unwrap();
        txn.commit().unwrap();
        let body_before = {
            let mut conn = store.shared.take_conn().unwrap();
            let mut body = String::new();
            conn.query("SELECT body FROM element_nodes", &[], &mut |cols| {
                body = codec::text_at(cols, 0)?.to_owned();
                Ok(())
            })
            .unwrap();
            store.shared.give_conn(conn);
            body
        };
        store.close().unwrap();

        let store = SqlStore::open(&path, &options()).unwrap();
        assert_eq!(store.opened().migrated_from, Some(1));
        assert_eq!(store.opened().schema_version, 2);
        assert!(store.opened().migration_backup.is_some());
        assert_eq!(store.integrity_check().unwrap(), Vec::<String>::new());
        // It has the tables and indexes of a store made today.
        let fresh = SqlStore::open(dir.file("fresh.db"), &options()).unwrap();
        let names = |store: &SqlStore| -> Vec<String> {
            layout(store).into_iter().map(|(name, _)| name).collect()
        };
        assert_eq!(names(&store), names(&fresh));
        fresh.close().unwrap();
        let mut txn = store.begin().unwrap();
        // What the store held is the record of the root scope, as it stood.
        assert_eq!(txn.element_node(NodeId(3)).unwrap(), Some(node.clone()));
        assert_eq!(txn.weight(NodeId(3), NodeId(0)).unwrap(), Some(entry));
        let old = txn.session(&SessionId::from("old")).unwrap().unwrap();
        assert_eq!(old.turn_count, 4);
        assert_eq!(old.last_turn, Some(TurnNo(9)));
        assert_eq!(old.working_folder.as_deref(), Some("/work"));
        assert!(old.seat.is_root() && old.stack.is_empty());
        for table in [Table::Scope, Table::Layer, Table::Record, Table::ViewWide] {
            assert_eq!(txn.count(table).unwrap(), 0, "{table:?}");
        }
        // And today's rows can be written beside it.
        let seated = SessionRow {
            seat: mem_types::ScopeId(7),
            stack: vec![mem_types::StackEntry {
                scope: mem_types::ScopeId(7),
                mode: Some(mem_types::ScopeMode::Weights),
            }],
            ..old.clone()
        };
        txn.put_session(&seated).unwrap();
        txn.put_layer(&mem_types::LayerEntry {
            scope: mem_types::ScopeId(7),
            owner: NodeId(3),
            target: NodeId(0),
            weight: -0.125,
        })
        .unwrap();
        // The element is written again unchanged: not a byte of its record
        // differs from what version 1 wrote.
        txn.put_element_node(&node).unwrap();
        txn.commit().unwrap();
        let txn = store.begin().unwrap();
        assert_eq!(txn.session(&seated.id).unwrap(), Some(seated));
        assert_eq!(
            txn.layer(mem_types::ScopeId(7), NodeId(3), NodeId(0))
                .unwrap(),
            Some(-0.125)
        );
        txn.roll_back().unwrap();
        let mut conn = store.shared.take_conn().unwrap();
        let mut body_after = String::new();
        conn.query("SELECT body FROM element_nodes", &[], &mut |cols| {
            body_after = codec::text_at(cols, 0)?.to_owned();
            Ok(())
        })
        .unwrap();
        store.shared.give_conn(conn);
        assert_eq!(body_after, body_before);
    }

    #[test]
    fn the_plan_of_today_creates_version_2_and_reaches_it_from_version_1() {
        assert_eq!(schema::PLAN.current, 2);
        assert_eq!(schema::PLAN.migrations.len(), 1);
        assert_eq!(schema::PLAN.migrations[0].from, 1);
        assert_eq!(schema::PLAN.migrations[0].to, 2);
        let dir = TestDir::new("plan");
        let store = SqlStore::open(dir.file("s.db"), &options()).unwrap();
        assert_eq!(
            *store.opened(),
            Opened {
                created: true,
                migrated_from: None,
                migration_backup: None,
                schema_version: 2,
            }
        );
        assert_eq!(store.engine(), "sqlite");
    }

    #[test]
    fn the_header_of_a_file_tells_what_it_is_before_any_engine_reads_it() {
        let dir = TestDir::new("sniff");
        assert_eq!(sniff(&dir.file("missing.db")).unwrap(), Found::Nothing);
        let empty = dir.file("empty.db");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(sniff(&empty).unwrap(), Found::Nothing);

        let mut header = MAGIC.to_vec();
        header.extend_from_slice(&[0x10, 0x00, 2, 2]);
        let good = dir.file("good.db");
        std::fs::write(&good, &header).unwrap();
        assert_eq!(sniff(&good).unwrap(), Found::Database);

        // Turso's concurrent mode marks the file with version 255.
        let mut other = header.clone();
        other[18] = 255;
        other[19] = 255;
        let turso = dir.file("turso.db");
        std::fs::write(&turso, &other).unwrap();
        assert_eq!(
            sniff(&turso),
            Err(StoreError::WrongEngine {
                found: "turso".into()
            })
        );

        for (name, bytes) in [
            ("short.db", &header[..10]),
            ("text.db", &b"these are notes, not a database"[..]),
        ] {
            let path = dir.file(name);
            std::fs::write(&path, bytes).unwrap();
            assert!(
                matches!(sniff(&path), Err(StoreError::Corrupt(_))),
                "{name}"
            );
        }
        let mut strange = header;
        strange[18] = 9;
        let path = dir.file("strange.db");
        std::fs::write(&path, &strange).unwrap();
        assert!(matches!(sniff(&path), Err(StoreError::Corrupt(_))));
    }

    #[test]
    fn a_backup_is_never_written_over_a_file_that_is_there() {
        let dir = TestDir::new("backup-new-file");
        let store = SqlStore::open(dir.file("s.db"), &options()).unwrap();
        let target = dir.file("backup.db");
        store.backup_to(&target).unwrap();
        let first = std::fs::read(&target).unwrap();
        let refused = store.backup_to(&target);
        assert!(
            matches!(&refused, Err(StoreError::Engine(m)) if m.contains("exists already")),
            "{refused:?}"
        );
        assert_eq!(std::fs::read(&target).unwrap(), first);
        // A backup that cannot be written leaves nothing behind.
        let nowhere = dir.file("no-such-folder").join("backup.db");
        assert!(store.backup_to(&nowhere).is_err());
        assert!(!nowhere.exists());
    }

    #[test]
    fn an_unused_name_is_found_beside_names_that_are_taken() {
        let dir = TestDir::new("unused");
        let base = dir.file("x.bak");
        assert_eq!(unused_path(&base).unwrap(), base);
        std::fs::write(&base, b"1").unwrap();
        let second = unused_path(&base).unwrap();
        assert_eq!(second, dir.file("x.bak.1"));
        std::fs::write(&second, b"2").unwrap();
        assert_eq!(unused_path(&base).unwrap(), dir.file("x.bak.2"));
    }
}
