// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! SQLite as the engine (SPEC.md section 22.2): compiled into the program,
//! with its write-ahead log.
//!
//! This is the only module of the crate that names `rusqlite`.
//!
//! - **Write-ahead log.** Readers on other connections go on reading the
//!   picture they began with while one connection writes, and do not wait
//!   for it.
//! - **One writer.** SQLite takes one writer at a time for the whole file.
//!   The store gives out the turn to write in the order writers arrive
//!   ([`crate::queue`]), so connections do not contest SQLite's own lock.
//!   Its busy handler is left on with a short limit as a net for the cases
//!   the queue does not cover, and a lock that still cannot be had is
//!   reported as a conflict.
//! - **A reader that turns writer.** SQLite refuses the first write of a
//!   transaction whose picture is no longer the newest commit. That refusal
//!   is the conflict of section 22.1, rule 3.
//! - **`store_sync`.** `full` presses the log to disk at every commit;
//!   `normal` does so only when the log is folded into the file.

use super::{Cols, Conn, Driver, TxnMode, Value, Writers};
use mem_types::{StoreError, StoreResult, StoreSyncSetting};
use rusqlite::types::{Assign, ValueRef};
use rusqlite::{Connection, ErrorCode, OpenFlags, ToSql};
use std::path::Path;
use std::time::Duration;

/// The name of this engine in a file's marker.
pub(crate) const ENGINE: &str = "sqlite";

/// How long SQLite's own busy handler keeps asking for a lock before the
/// statement fails. The store's queue of writers means it is not normally
/// asked at all.
const BUSY_LIMIT: Duration = Duration::from_millis(2_000);

/// How many prepared statements a connection keeps. The program has fewer
/// statements than this, so each is compiled once per connection.
const STATEMENT_CACHE: usize = 512;

/// The SQLite driver.
pub(crate) struct Sqlite;

impl Driver for Sqlite {
    fn engine(&self) -> &'static str {
        ENGINE
    }

    fn writers(&self) -> Writers {
        Writers::OneAtATime
    }

    fn connect(&self, path: &Path, sync: StoreSyncSetting) -> StoreResult<Box<dyn Conn>> {
        Ok(Box::new(SqliteConn::open(path, sync)?))
    }
}

/// One SQLite connection.
struct SqliteConn {
    conn: Connection,
}

impl SqliteConn {
    fn open(path: &Path, sync: StoreSyncSetting) -> StoreResult<Self> {
        // No URI flag: a path is a path, whatever characters it holds. No
        // mutex inside SQLite: the store hands a connection to one thread at
        // a time.
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags).map_err(engine_error)?;
        conn.busy_timeout(BUSY_LIMIT).map_err(engine_error)?;
        conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
        let mode: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
            .map_err(engine_error)?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(StoreError::Engine(format!(
                "the write-ahead log could not be turned on (the file is in mode {mode})"
            )));
        }
        let settings = match sync {
            StoreSyncSetting::Full => "PRAGMA synchronous = FULL;",
            StoreSyncSetting::Normal => "PRAGMA synchronous = NORMAL;",
        };
        conn.execute_batch(settings).map_err(engine_error)?;
        // Check every cell as it is read, so damage is reported and not
        // followed; and never run code named in the file's schema.
        conn.execute_batch("PRAGMA cell_size_check = ON; PRAGMA trusted_schema = OFF;")
            .map_err(engine_error)?;
        Ok(SqliteConn { conn })
    }

    /// Runs one fixed statement with no values.
    fn fixed(&mut self, sql: &str) -> StoreResult<()> {
        let mut statement = self.conn.prepare_cached(sql).map_err(engine_error)?;
        statement.execute([]).map_err(engine_error)?;
        Ok(())
    }
}

impl Conn for SqliteConn {
    fn begin(&mut self, mode: TxnMode) -> StoreResult<()> {
        match mode {
            TxnMode::Read => self.fixed("BEGIN"),
            TxnMode::Write => self.fixed("BEGIN IMMEDIATE"),
        }
    }

    fn upgrade(&mut self) -> StoreResult<()> {
        // SQLite makes a reading transaction a writing one at its first
        // write, and refuses there if its picture is stale.
        Ok(())
    }

    fn commit(&mut self) -> StoreResult<()> {
        self.fixed("COMMIT")
    }

    fn roll_back(&mut self) -> StoreResult<()> {
        if self.conn.is_autocommit() {
            return Ok(());
        }
        self.fixed("ROLLBACK")
    }

    fn execute(&mut self, sql: &str, params: &[Value<'_>]) -> StoreResult<u64> {
        let mut statement = self.conn.prepare_cached(sql).map_err(engine_error)?;
        let changed = statement
            .execute(rusqlite::params_from_iter(params.iter()))
            .map_err(engine_error)?;
        Ok(u64::try_from(changed).unwrap_or(u64::MAX))
    }

    fn query(
        &mut self,
        sql: &str,
        params: &[Value<'_>],
        each: &mut dyn FnMut(&dyn Cols) -> StoreResult<()>,
    ) -> StoreResult<()> {
        let mut statement = self.conn.prepare_cached(sql).map_err(engine_error)?;
        let len = statement.column_count();
        let mut rows = statement
            .query(rusqlite::params_from_iter(params.iter()))
            .map_err(engine_error)?;
        while let Some(row) = rows.next().map_err(engine_error)? {
            each(&SqliteRow { row, len })?;
        }
        Ok(())
    }

    fn run_script(&mut self, sql: &str) -> StoreResult<()> {
        self.conn.execute_batch(sql).map_err(engine_error)
    }

    fn engine_check(&mut self) -> StoreResult<Vec<String>> {
        let mut found = Vec::new();
        self.query("PRAGMA integrity_check", &[], &mut |cols| {
            match cols.get(0)? {
                Value::Text(line) => found.push(line.to_owned()),
                other => found.push(format!("{other:?}")),
            }
            Ok(())
        })?;
        if found.len() == 1 && found[0].eq_ignore_ascii_case("ok") {
            found.clear();
        }
        Ok(found)
    }

    fn copy_into(&mut self, target: &Path) -> StoreResult<()> {
        let Some(target) = target.to_str() else {
            return Err(StoreError::Engine(format!(
                "the path {} is not Unicode text",
                target.display()
            )));
        };
        // One reading transaction inside SQLite: the copy is the store as it
        // stood at one commit, whatever is written meanwhile.
        self.execute("VACUUM INTO ?1", &[Value::Text(target)])?;
        Ok(())
    }
}

/// One row of a result.
struct SqliteRow<'a, 'stmt> {
    row: &'a rusqlite::Row<'stmt>,
    len: usize,
}

impl Cols for SqliteRow<'_, '_> {
    fn len(&self) -> usize {
        self.len
    }

    fn get(&self, index: usize) -> StoreResult<Value<'_>> {
        Ok(match self.row.get_ref(index).map_err(engine_error)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n) => Value::Int(n),
            ValueRef::Real(x) => Value::Real(x),
            ValueRef::Text(bytes) => Value::Text(std::str::from_utf8(bytes).map_err(|e| {
                StoreError::Corrupt(format!("column {index} holds text that is not UTF-8: {e}"))
            })?),
            ValueRef::Blob(bytes) => Value::Blob(bytes),
        })
    }
}

impl ToSql for Value<'_> {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        // Text and bytes are handed over with their length, so a NUL inside
        // them is kept, and SQLite copies them before this returns.
        match *self {
            Value::Null => to.assign_null(),
            Value::Int(n) => to.assign_int(n),
            Value::Real(x) => to.assign_real(x),
            Value::Text(text) => to.assign_transient_text(text),
            Value::Blob(bytes) => to.assign_transient_blob(bytes),
        }
    }
}

/// An error of SQLite as an error of the storage interface.
fn engine_error(error: rusqlite::Error) -> StoreError {
    match error.sqlite_error_code() {
        // A lock that could not be had, or a picture gone stale under a
        // reader that turned writer: another writer was in the way.
        Some(ErrorCode::DatabaseBusy) => StoreError::Conflict,
        Some(ErrorCode::ConstraintViolation) => StoreError::Constraint(error.to_string()),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
            StoreError::Corrupt(error.to_string())
        }
        _ => StoreError::Engine(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema;
    use crate::sql;
    use crate::testdir::TestDir;

    fn fresh(dir: &TestDir, sync: StoreSyncSetting) -> SqliteConn {
        let mut conn = SqliteConn::open(&dir.file("store.db"), sync).unwrap();
        conn.run_script(&schema::create_script()).unwrap();
        conn
    }

    fn pragma(conn: &mut SqliteConn, sql: &str) -> Value<'static> {
        let mut found = Value::Null;
        conn.query(sql, &[], &mut |cols| {
            found = match cols.get(0)? {
                Value::Int(n) => Value::Int(n),
                Value::Text(text) if text.eq_ignore_ascii_case("wal") => Value::Text("wal"),
                other => panic!("unexpected {other:?}"),
            };
            Ok(())
        })
        .unwrap();
        found
    }

    #[test]
    fn r22_2_the_engine_runs_with_its_write_ahead_log() {
        let dir = TestDir::new("sqlite-wal");
        let mut conn = fresh(&dir, StoreSyncSetting::Full);
        assert_eq!(pragma(&mut conn, "PRAGMA journal_mode"), Value::Text("wal"));
    }

    #[test]
    fn r22_2_store_sync_full_presses_every_commit_to_disk_and_normal_does_not() {
        let dir = TestDir::new("sqlite-sync");
        let mut full = fresh(&dir, StoreSyncSetting::Full);
        // SQLite's own numbers: 2 is FULL, 1 is NORMAL.
        assert_eq!(pragma(&mut full, "PRAGMA synchronous"), Value::Int(2));
        let mut normal = SqliteConn::open(&dir.file("store.db"), StoreSyncSetting::Normal).unwrap();
        assert_eq!(pragma(&mut normal, "PRAGMA synchronous"), Value::Int(1));
        // The setting belongs to the connection, not to the file.
        assert_eq!(pragma(&mut full, "PRAGMA synchronous"), Value::Int(2));
    }

    #[test]
    fn every_statement_of_the_program_compiles_against_the_schema() {
        let dir = TestDir::new("sqlite-statements");
        let conn = fresh(&dir, StoreSyncSetting::Normal);
        let statements = sql::all_statements();
        assert!(statements.len() > 150, "{}", statements.len());
        for statement in statements {
            if let Err(e) = conn.conn.prepare(statement) {
                panic!("{statement}\n  does not compile: {e}");
            }
        }
    }

    /// The plan SQLite makes for a statement, one line per step.
    fn plan(conn: &SqliteConn, statement: &str) -> Vec<String> {
        let mut explain = conn
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {statement}"))
            .unwrap();
        // The plan does not depend on the values; every mark needs one.
        let values = vec![Value::Int(1); explain.parameter_count()];
        // Bound to a name so that the rows end before the statement does.
        #[allow(clippy::let_and_return)]
        let lines = explain
            .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        lines
    }

    #[test]
    fn r22_1_11_every_lookup_and_every_page_is_found_through_a_key_or_an_index() {
        let dir = TestDir::new("sqlite-plans");
        let conn = fresh(&dir, StoreSyncSetting::Normal);
        let lookups = sql::keyed_statements();
        assert!(lookups.len() > 100, "{}", lookups.len());
        for statement in lookups {
            let steps = plan(&conn, statement);
            assert!(!steps.is_empty(), "{statement}");
            for step in &steps {
                // SEARCH is a walk from a key; SCAN reads a whole table or
                // index; a TEMP B-TREE is a sort of rows already read.
                assert!(
                    step.starts_with("SEARCH") && !step.contains("TEMP B-TREE"),
                    "{statement}\n  reads more than it asks for: {steps:?}"
                );
            }
        }
        // Rows by target (rule 11) go through the index made for it.
        let by_target = plan(&conn, &sql::lookups().weights_to);
        assert!(by_target[0].contains("weights_by_target"), "{by_target:?}");
    }

    #[test]
    fn a_whole_table_is_read_in_key_order_without_a_sort() {
        let dir = TestDir::new("sqlite-scans");
        let conn = fresh(&dir, StoreSyncSetting::Normal);
        for table in mem_types::Table::ALL {
            for statement in [&sql::of(table).scan, &sql::of(table).all] {
                let steps = plan(&conn, statement);
                assert!(
                    steps.iter().all(|step| !step.contains("TEMP B-TREE")),
                    "{statement}: {steps:?}"
                );
            }
        }
    }

    #[test]
    fn values_are_bound_and_read_back_in_the_class_they_were_written_in() {
        let dir = TestDir::new("sqlite-values");
        let mut conn = SqliteConn::open(&dir.file("v.db"), StoreSyncSetting::Normal).unwrap();
        conn.run_script("CREATE TABLE v (i INTEGER, r REAL, t TEXT, b BLOB, n TEXT)")
            .unwrap();
        let text = "quote ' \" semicolon ; NUL \0 and beyond — ü 火";
        let bytes = [0_u8, 255, 1, 0, 39];
        for real in [-0.0_f64, 5e-324, f64::MAX, f64::MIN, 1.0, 0.1 + 0.2] {
            conn.execute("DELETE FROM v", &[]).unwrap();
            conn.execute(
                "INSERT INTO v (i, r, t, b, n) VALUES (?1, ?2, ?3, ?4, ?5)",
                &[
                    Value::Int(i64::MIN),
                    Value::Real(real),
                    Value::Text(text),
                    Value::Blob(&bytes),
                    Value::Null,
                ],
            )
            .unwrap();
            let mut seen = 0;
            conn.query("SELECT i, r, t, b, n FROM v", &[], &mut |cols| {
                seen += 1;
                assert_eq!(cols.len(), 5);
                assert_eq!(cols.get(0)?, Value::Int(i64::MIN));
                match cols.get(1)? {
                    Value::Real(back) => assert_eq!(back.to_bits(), real.to_bits(), "{real:e}"),
                    other => panic!("{other:?}"),
                }
                assert_eq!(cols.get(2)?, Value::Text(text));
                assert_eq!(cols.get(3)?, Value::Blob(&bytes));
                assert_eq!(cols.get(4)?, Value::Null);
                Ok(())
            })
            .unwrap();
            assert_eq!(seen, 1);
        }
    }

    #[test]
    fn r22_1_3_a_reader_whose_picture_went_stale_is_refused_its_write_as_a_conflict() {
        let dir = TestDir::new("sqlite-stale");
        let mut first = fresh(&dir, StoreSyncSetting::Normal);
        let mut second = SqliteConn::open(&dir.file("store.db"), StoreSyncSetting::Normal).unwrap();
        let put = &sql::of(mem_types::Table::Meta).put;
        let count = &sql::of(mem_types::Table::Meta).count;
        second.begin(TxnMode::Read).unwrap();
        second.query(count, &[], &mut |_| Ok(())).unwrap();
        first.begin(TxnMode::Write).unwrap();
        first
            .execute(put, &[Value::Text("k"), Value::Text("first")])
            .unwrap();
        first.commit().unwrap();
        let refused = second.execute(put, &[Value::Text("k"), Value::Text("second")]);
        assert_eq!(refused, Err(StoreError::Conflict));
        second.roll_back().unwrap();
        // Rolling back with nothing open is not an error.
        second.roll_back().unwrap();
    }

    #[test]
    fn a_broken_uniqueness_rule_is_a_constraint_and_a_strange_file_is_corrupt() {
        let dir = TestDir::new("sqlite-errors");
        let mut conn = fresh(&dir, StoreSyncSetting::Normal);
        let put = &sql::of(mem_types::Table::Document).put;
        let row = |id| {
            [
                Value::Int(id),
                Value::Text("/w/a.md"),
                Value::Text("h"),
                Value::Int(0),
                Value::Int(0),
            ]
        };
        conn.execute(put, &row(1)).unwrap();
        let refused = conn.execute(put, &row(2));
        assert!(
            matches!(refused, Err(StoreError::Constraint(_))),
            "{refused:?}"
        );

        let strange = dir.file("strange.db");
        std::fs::write(&strange, vec![7_u8; 8192]).unwrap();
        let opened = SqliteConn::open(&strange, StoreSyncSetting::Full);
        assert!(
            matches!(opened, Err(StoreError::Corrupt(_))),
            "{:?}",
            opened.err()
        );
    }

    #[test]
    fn the_engine_check_is_empty_for_a_sound_file() {
        let dir = TestDir::new("sqlite-check");
        let mut conn = fresh(&dir, StoreSyncSetting::Normal);
        assert_eq!(conn.engine_check().unwrap(), Vec::<String>::new());
    }
}
