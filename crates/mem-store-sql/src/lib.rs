// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The store on disk (SPEC.md section 22): the storage interface of
//! `mem_types` on a database engine.
//!
//! [`SqlStore`] implements `mem_types::Store`, and its transactions
//! implement `mem_types::Txn`. The engine today is SQLite (cargo feature
//! `sqlite`, on by default). The crate is laid out so that a second engine
//! sits beside it behind a feature of its own and shares everything but the
//! few lines that talk to the engine:
//!
//! | module | what it holds | names an engine? |
//! |---|---|---|
//! | `schema` | the tables and indexes, the marker, the schema versions and their migrations | no |
//! | `sql` | the text of every statement, built from the layout | no |
//! | `codec` | a row of the interface to and from the columns of its table | no |
//! | `queue` | the line of writers | no |
//! | `ids` | the counters behind `next_id` | no |
//! | `txn` | one transaction: every method of `Txn` | no |
//! | `store` | opening, the guard, migration, integrity check, backup | no |
//! | `driver` | the boundary: the traits an engine implements | no |
//! | `driver::sqlite` | SQLite through `rusqlite` | **yes, the only one** |
//!
//! So two engines end with the same tables, the same statements and the
//! same exported records.
//!
//! # Tables
//!
//! One table for each kind of row of the interface, and one more,
//! `store_info`, for what the store keeps about itself: the marker of engine
//! and format, the schema version, and the marks of the id counters.
//!
//! Every key and everything a row is looked up by is a column of its own
//! with an index: rows of a relationship vector by owner and, separately, by
//! target (section 22.1, rule 11); exact words by word and by holder;
//! chunks by document; records by turn, by pass and by node; a trigger by
//! what it matches; a document by its path.
//!
//! - Ids in such columns are whole numbers from 0 to 2^63 - 1. A greater id
//!   is refused with `Constraint`, never wrapped.
//! - Other whole numbers keep all 64 bits.
//! - A weight or other double is stored as the engine's 8-byte double and
//!   comes back bit for bit. A number that is not finite is refused with
//!   `Constraint`.
//! - A meaning vector is stored as bytes, four to a number, little-endian,
//!   beside the id of the component that made it.
//! - A row made only of plain values is stored column by column. A row that
//!   holds lists or records inside it is stored as its key and lookup
//!   columns and a `body`: the row as the same JSON text the engine-neutral
//!   export writes. Before such a row is accepted its body is read back and
//!   must equal the row.
//!
//! # Transactions and writers
//!
//! See [`SqlStore`]'s implementation of `Store` and the notes here.
//!
//! A transaction has a connection of its own. Nothing is begun on the
//! engine until its first read or write; its picture of the store is taken
//! then and does not change, whatever others commit, and it sees its own
//! writes. Nothing it writes is visible to another before its commit; a
//! roll back, or dropping it, leaves nothing.
//!
//! SQLite takes one writer at a time. The store gives out the turn to write
//! in the order writers arrive, so none is starved and none contests the
//! engine's lock; readers never wait for a writer.
//!
//! - `Store::begin_write` takes its place in the line at once and returns
//!   when its turn has come. Such a transaction never loses a conflict.
//! - `Store::begin_read` never waits and never conflicts; a write through
//!   it is refused with `Constraint`.
//! - `Store::begin` does not say which it will be. If its first operation
//!   is a write, it is a writer as above. If it reads first and writes
//!   later, the write goes through only if **no other writer has committed
//!   since its picture was taken**. Otherwise what it read may be stale, so
//!   the write fails with `StoreError::Conflict`, everything the transaction
//!   did is rolled back, every later call on it fails with `Conflict`, and
//!   the caller runs the operation again. The next `begin` on that thread
//!   takes its place in the line of writers at once, so the second run
//!   reads the newest commit with the turn already in hand and cannot lose
//!   again.
//!
//! Waits are bounded by [`SqlOptions::writer_wait`]: a writer not served in
//! that time fails with `Conflict`. A thread that asks for the turn while
//! it holds it in another transaction is refused at once with `Conflict`
//! rather than left to wait for itself.
//!
//! # Ids
//!
//! `next_id` steps a counter in memory. The file holds, for each kind, a
//! mark that every given id is below; marks are moved a block at a time,
//! inside commits that happen anyway. Ids are never given twice, across
//! restarts and after a killed process (which skips at most a block), and
//! giving one does not sync the disk.

#![forbid(unsafe_code)]

mod codec;
mod driver;
mod ids;
mod queue;
mod schema;
mod shard;
mod sql;
mod store;
#[cfg(test)]
mod testdir;
mod txn;

pub use schema::SCHEMA_VERSION;
pub use shard::{DEFAULT_SHARDS, ShardedStore, shard_paths};
pub use store::{Opened, SqlOptions, SqlStore, StoreStats, is_already_open};
