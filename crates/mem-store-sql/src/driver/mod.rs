// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The driver boundary: everything the store asks of a database engine
//! (SPEC.md section 22.2, "behind one narrow interface").
//!
//! The rest of the crate is written against [`Driver`] and [`Conn`] and
//! never names an engine's own types. The schema ([`crate::schema`]), the
//! statements ([`crate::sql`]) and the coding of rows ([`crate::codec`]) are
//! the same text and the same bytes whichever engine is underneath, so two
//! engines end with the same tables and the same exported records.
//!
//! An engine is one module beside this one that implements the two traits,
//! built only when its cargo feature is on:
//!
//! - `sqlite` (feature `sqlite`, the default): SQLite through `rusqlite`.
//!
//! # What an engine must do
//!
//! - A connection is used by one thread at a time; it is `Send`.
//! - A statement's values arrive as [`Value`]s and are bound as parameters
//!   `?1`, `?2`, … in order. Nothing is ever pasted into statement text.
//! - A row is handed to the caller as [`Cols`]; a column is given back in
//!   the storage class it was written in (an integer as [`Value::Int`], a
//!   double as [`Value::Real`] with the same 64 bits, text and bytes
//!   unchanged, including NUL characters).
//! - Errors are given as `StoreError`: a lost conflict or a lock that could
//!   not be had as `Conflict`; a broken uniqueness rule as `Constraint`; a
//!   file that is damaged or is not a database as `Corrupt`; anything else
//!   as `Engine`.

#[cfg(not(feature = "sqlite"))]
use mem_types::StoreError;
use mem_types::{EngineSetting, StoreResult, StoreSyncSetting};
use std::path::Path;

#[cfg(feature = "sqlite")]
pub(crate) mod sqlite;

/// One value bound to a statement or read from a column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Value<'a> {
    /// No value.
    Null,
    /// A whole number.
    Int(i64),
    /// A double.
    Real(f64),
    /// Text.
    Text(&'a str),
    /// Bytes.
    Blob(&'a [u8]),
}

/// The columns of one row of a result, in the order the statement names
/// them.
pub(crate) trait Cols {
    /// How many columns the row has.
    fn len(&self) -> usize;
    /// The value of column `index`, from 0.
    fn get(&self, index: usize) -> StoreResult<Value<'_>>;
}

/// How a transaction is begun on a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TxnMode {
    /// It reads one consistent picture, taken at its first read. It may
    /// later be made a writer with [`Conn::upgrade`].
    Read,
    /// It writes. Under an engine that takes writers one at a time the
    /// caller holds the store's turn to write, and the engine takes its
    /// write lock here; the picture read is the newest commit.
    Write,
}

/// How an engine treats two writers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Writers {
    /// One writer at a time for the whole file. The store queues writers in
    /// the order they arrive and only the one whose turn it is touches the
    /// engine's write lock (section 22.2).
    OneAtATime,
    /// Writers proceed together and a conflict is found by the engine, at a
    /// statement or at the commit. The store does not queue them.
    // No engine built into this crate answers so yet; the second engine of
    // section 22.2 does.
    #[allow(dead_code)]
    Together,
}

/// One connection to the store's file.
pub(crate) trait Conn: Send {
    /// Begins a transaction.
    fn begin(&mut self, mode: TxnMode) -> StoreResult<()>;

    /// Makes the open reading transaction a writing one. Called before its
    /// first write. Fails with `Conflict` when another writer has committed
    /// since its picture was taken; an engine that only finds that out at
    /// the write itself may do nothing here and fail there.
    fn upgrade(&mut self) -> StoreResult<()>;

    /// Commits the open transaction.
    fn commit(&mut self) -> StoreResult<()>;

    /// Rolls the open transaction back. Does nothing when none is open.
    fn roll_back(&mut self) -> StoreResult<()>;

    /// Runs a statement that gives no rows. Gives how many rows it changed.
    fn execute(&mut self, sql: &str, params: &[Value<'_>]) -> StoreResult<u64>;

    /// Runs a statement and hands each row of the result, in order, to
    /// `each`. An error from `each` ends the statement and is returned.
    fn query(
        &mut self,
        sql: &str,
        params: &[Value<'_>],
        each: &mut dyn FnMut(&dyn Cols) -> StoreResult<()>,
    ) -> StoreResult<()>;

    /// Runs statements that define the schema: text of the program with no
    /// values in it (creating the tables, a step of a migration).
    fn run_script(&mut self, sql: &str) -> StoreResult<()>;

    /// The engine's own check of the file. Gives what it found wrong; empty
    /// when the file is sound.
    fn engine_check(&mut self) -> StoreResult<Vec<String>>;

    /// Writes a consistent copy of the whole database into a new file while
    /// other connections go on reading and writing. No transaction is open
    /// on this connection when it is called.
    fn copy_into(&mut self, target: &Path) -> StoreResult<()>;
}

/// A database engine.
pub(crate) trait Driver: Send + Sync {
    /// The name written into the file's marker (section 22.2).
    fn engine(&self) -> &'static str;

    /// How the engine treats two writers.
    fn writers(&self) -> Writers;

    /// Opens a connection to the file, creating the file if it is not
    /// there, with commits pressed to disk as `sync` says.
    fn connect(&self, path: &Path, sync: StoreSyncSetting) -> StoreResult<Box<dyn Conn>>;
}

/// The driver of the engine the configuration names (section 30.4,
/// `engine`), if this build has it.
pub(crate) fn driver_for(engine: EngineSetting) -> StoreResult<Box<dyn Driver>> {
    match engine {
        #[cfg(feature = "sqlite")]
        EngineSetting::Sqlite => Ok(Box::new(sqlite::Sqlite)),
        #[cfg(not(feature = "sqlite"))]
        EngineSetting::Sqlite => Err(not_built("sqlite")),
    }
}

/// The error for an engine this build was made without.
#[cfg(not(feature = "sqlite"))]
fn not_built(engine: &str) -> StoreError {
    StoreError::Engine(format!(
        "this program was built without the {engine} engine"
    ))
}
