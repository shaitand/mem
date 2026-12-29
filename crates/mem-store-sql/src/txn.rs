// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! One transaction on a store on disk (SPEC.md section 22.1, rules 2
//! and 3).
//!
//! Nothing here names an engine: a transaction works through the driver
//! boundary, with the statements of [`crate::sql`] and the coding of
//! [`crate::codec`].
//!
//! # How a transaction maps to the engine
//!
//! A transaction has a connection of its own for as long as it is open, so
//! it never shares a picture with another.
//!
//! - It starts **idle**: nothing is begun on the engine until its first
//!   read or write, and its picture of the store is taken then.
//! - Its first **read** begins a reading transaction of the engine on a
//!   connection from the pool. From there on it reads one picture, whatever
//!   others commit. It holds no lock a writer needs and waits for none.
//! - Its first **write** makes it a writer. Under an engine that takes one
//!   writer at a time it first takes its place in the line of writers
//!   ([`crate::queue`]) and waits for its turn, at most the store's bound.
//!   - A transaction that had read nothing yet begins on the newest commit
//!     with the engine's write lock. It cannot lose a conflict.
//!   - A transaction that had already read keeps its picture only if no
//!     other writer has committed since that picture was taken. If one has,
//!     what it read is stale: it fails with `Conflict`, everything it did is
//!     rolled back, and the operation is to be run again from fresh reads.
//!     This is how a lost update is prevented.
//! - **Commit** makes every write visible at once and gives the turn to the
//!   next writer in line. **Roll back**, or dropping the transaction,
//!   discards every write and gives the turn up likewise.
//!
//! A transaction that failed with `Conflict` is dead: every later call on it
//! fails with `Conflict`, a commit included; a roll back succeeds.

use crate::codec::{self, Cells};
use crate::driver::{Cols, Conn, TxnMode, Value, Writers};
use crate::ids::{Greatest, KINDS, slot};
use crate::queue::{Refused, Turn};
use crate::sql;
use crate::store::Shared;
use mem_types::{
    ActionRecord, AttentionReport, Calibration, ChunkId, ChunkRow, CommandRecord, DocId,
    DocumentRow, ElementId, ElementNode, ElementVectorRow, ElementVersion, ExposureRecord, Holder,
    IdKind, MeaningVector, NodeId, NodeKind, OccasionId, OccasionRecord, PRUNING_NODE, PairRow,
    PassId, PassRow, PointId, PointRecord, ReportOwner, RequestId, RequestRecord, RestRow, RoundId,
    RoundNo, RoundRow, Row, SessionId, SessionRow, SituationRow, StoreError, StoreResult,
    StoreWide, Table, TriggerRow, TriggerSpec, TriggerType, TurnNo, TurnRow, Txn, WeightEntry,
    WordKind, WordRow,
};
use mem_types::{LayerEntry, RecordRow, ScopeId, ScopeRow, ViewWide};
use std::cell::{Cell, RefCell};
use std::sync::atomic::Ordering;
use std::time::Duration;

thread_local! {
    /// The number of the store on which this thread's last transaction lost
    /// a conflict, or 0. The thread's next transaction on that store is
    /// most likely the same operation run again; it is given its place in
    /// the line of writers at once, so it does not lose a second time.
    static LOST_ON: Cell<u64> = const { Cell::new(0) };
}

/// Whether this thread's last transaction on the store lost a conflict.
/// Asking forgets it.
pub(crate) fn take_lost_mark(store: u64) -> bool {
    LOST_ON.with(|lost| {
        if lost.get() == store {
            lost.set(0);
            true
        } else {
            false
        }
    })
}

/// Marks this thread's last transaction on the store as one that lost a
/// conflict: for one that could not begin.
pub(crate) fn mark_lost(store: u64) {
    LOST_ON.with(|lost| lost.set(store));
}

/// How far a transaction has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Nothing is begun on the engine.
    Idle,
    /// A reading transaction is open.
    Reading,
    /// A writing transaction is open.
    Writing,
    /// It lost a conflict. Everything was rolled back.
    Dead,
}

struct Core<'s> {
    phase: Phase,
    /// The connection, while something is begun on it.
    conn: Option<Box<dyn Conn>>,
    /// The turn to write, while it is held.
    turn: Option<Turn<'s>>,
    /// How many commits the store had made when the picture was taken.
    seen: u64,
    /// Whether any write was made.
    wrote: bool,
    /// The greatest id of each kind stored by this transaction.
    stored: Greatest,
}

/// One transaction.
pub(crate) struct SqlTxn<'s> {
    shared: &'s Shared,
    /// Begun as known only to read: a write is refused.
    reads_only: bool,
    /// The longest this transaction waits for its turn to write. A store of
    /// several shards shortens it when the turn is asked for out of order.
    wait: Cell<Duration>,
    /// Reads take `&self`, and the first of them begins the transaction on
    /// the engine, so the state is behind a cell.
    core: RefCell<Core<'s>>,
}

impl<'s> Core<'s> {
    fn idle() -> Self {
        Core {
            phase: Phase::Idle,
            conn: None,
            turn: None,
            seen: 0,
            wrote: false,
            stored: [0; KINDS],
        }
    }

    /// Rolls back whatever is open, gives the connection back to the pool
    /// and gives up the turn to write.
    fn end(&mut self, shared: &Shared) -> StoreResult<()> {
        let result = match self.conn.take() {
            Some(mut conn) => match conn.roll_back() {
                Ok(()) => {
                    shared.give_conn(conn);
                    Ok(())
                }
                // A connection that could not roll back is not used again;
                // closing it ends its transaction.
                Err(error) => Err(error),
            },
            None => Ok(()),
        };
        // Only after the engine's lock is released.
        self.turn = None;
        self.phase = Phase::Idle;
        result
    }

    /// The transaction lost a conflict: nothing of it is kept.
    fn die(&mut self, shared: &Shared) -> StoreError {
        // The conflict is what is reported, whatever the roll back says.
        let _ = self.end(shared);
        self.phase = Phase::Dead;
        shared.conflicts.fetch_add(1, Ordering::Relaxed);
        LOST_ON.with(|lost| lost.set(shared.number));
        StoreError::Conflict
    }

    /// Begins a writing transaction with nothing read yet: in the line of
    /// writers, then on the newest commit.
    fn begin_writing(&mut self, shared: &'s Shared, wait: Duration) -> Result<(), BeginError> {
        if shared.driver.writers() == Writers::OneAtATime {
            match shared.queue.take(wait) {
                Ok(turn) => self.turn = Some(turn),
                Err(refused) => return Err(BeginError::Refused(refused)),
            }
        }
        let begun = shared.take_conn().and_then(|mut conn| {
            conn.begin(TxnMode::Write)?;
            Ok(conn)
        });
        match begun {
            Ok(conn) => {
                self.conn = Some(conn);
                self.phase = Phase::Writing;
                Ok(())
            }
            Err(error) => {
                self.turn = None;
                Err(BeginError::Store(error))
            }
        }
    }

    fn start_reading(&mut self, shared: &'s Shared) -> StoreResult<()> {
        match self.phase {
            Phase::Reading | Phase::Writing => Ok(()),
            Phase::Dead => Err(StoreError::Conflict),
            Phase::Idle => {
                // Read before the picture is taken: a commit that lands in
                // between makes this transaction look stale when it is not,
                // which costs one more run and can never lose an update.
                self.seen = shared.commits.load(Ordering::SeqCst);
                let mut conn = shared.take_conn()?;
                conn.begin(TxnMode::Read)?;
                self.conn = Some(conn);
                self.phase = Phase::Reading;
                Ok(())
            }
        }
    }

    fn start_writing(&mut self, shared: &'s Shared, wait: Duration) -> StoreResult<()> {
        match self.phase {
            Phase::Writing => Ok(()),
            Phase::Dead => Err(StoreError::Conflict),
            Phase::Idle => match self.begin_writing(shared, wait) {
                Ok(()) => Ok(()),
                Err(BeginError::Refused(_)) => Err(self.die(shared)),
                Err(BeginError::Store(StoreError::Conflict)) => Err(self.die(shared)),
                Err(BeginError::Store(error)) => Err(error),
            },
            Phase::Reading => {
                if shared.driver.writers() == Writers::OneAtATime {
                    // Stale already: no need to stand in line to be told.
                    if shared.commits.load(Ordering::SeqCst) != self.seen {
                        return Err(self.die(shared));
                    }
                    match shared.queue.take(wait) {
                        Ok(turn) => self.turn = Some(turn),
                        Err(_) => return Err(self.die(shared)),
                    }
                    // Whoever was ahead in the line has committed by now.
                    if shared.commits.load(Ordering::SeqCst) != self.seen {
                        return Err(self.die(shared));
                    }
                }
                let upgraded = match self.conn.as_mut() {
                    Some(conn) => conn.upgrade(),
                    None => Err(lost_connection()),
                };
                match upgraded {
                    Ok(()) => {
                        self.phase = Phase::Writing;
                        Ok(())
                    }
                    Err(StoreError::Conflict) => Err(self.die(shared)),
                    Err(error) => {
                        self.turn = None;
                        Err(error)
                    }
                }
            }
        }
    }

    fn conn(&mut self) -> StoreResult<&mut dyn Conn> {
        match self.conn.as_mut() {
            Some(conn) => Ok(conn.as_mut()),
            None => Err(lost_connection()),
        }
    }
}

/// Why a writing transaction could not begin.
enum BeginError {
    /// It was not given its turn.
    Refused(Refused),
    /// The store failed.
    Store(StoreError),
}

/// A state the code above never leaves a transaction in; reported, not
/// panicked on.
fn lost_connection() -> StoreError {
    StoreError::Engine("the transaction has no connection".into())
}

fn limit_param(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

impl<'s> SqlTxn<'s> {
    /// A transaction that is begun on the engine at its first read or
    /// write.
    pub(crate) fn lazy(shared: &'s Shared) -> Self {
        SqlTxn {
            shared,
            reads_only: false,
            wait: Cell::new(shared.writer_wait),
            core: RefCell::new(Core::idle()),
        }
    }

    /// A transaction known only to read.
    pub(crate) fn reader(shared: &'s Shared) -> Self {
        SqlTxn {
            shared,
            reads_only: true,
            wait: Cell::new(shared.writer_wait),
            core: RefCell::new(Core::idle()),
        }
    }

    /// A transaction known to write: it takes its place in the line of
    /// writers now and returns when its turn has come. `Err(SameThread)`
    /// when the calling thread itself holds the turn.
    pub(crate) fn writer(shared: &'s Shared) -> Result<Self, WriterError> {
        let mut core = Core::idle();
        match core.begin_writing(shared, shared.writer_wait) {
            Ok(()) => Ok(SqlTxn {
                shared,
                reads_only: false,
                wait: Cell::new(shared.writer_wait),
                core: RefCell::new(core),
            }),
            Err(BeginError::Refused(Refused::SameThread)) => Err(WriterError::SameThread),
            Err(BeginError::Refused(Refused::TimedOut)) => {
                shared.conflicts.fetch_add(1, Ordering::Relaxed);
                Err(WriterError::Store(StoreError::Conflict))
            }
            Err(BeginError::Store(error)) => Err(WriterError::Store(error)),
        }
    }

    /// Sets the longest this transaction waits for its turn to write.
    pub(crate) fn set_writer_wait(&self, wait: Duration) {
        self.wait.set(wait);
    }

    /// Whether a table keyed by one id holds a row with this id.
    pub(crate) fn has_id(&self, table: Table, id: u64) -> StoreResult<bool> {
        match codec::id_param(id) {
            Some(id) => self.any(&sql::of(table).get, &[Value::Int(id)]),
            None => Ok(false),
        }
    }

    /// Deletes the row with this id from a table keyed by one id.
    pub(crate) fn delete_id(&mut self, table: Table, id: u64) -> StoreResult<()> {
        self.delete(table, id)
    }

    /// Whether this transaction holds the turn to write.
    pub(crate) fn is_writing(&self) -> bool {
        self.core.borrow().phase == Phase::Writing
    }

    fn reading<T>(&self, work: impl FnOnce(&mut dyn Conn) -> StoreResult<T>) -> StoreResult<T> {
        let mut core = self.core.borrow_mut();
        core.start_reading(self.shared)?;
        let result = core.conn().and_then(work);
        match result {
            Err(StoreError::Conflict) => Err(core.die(self.shared)),
            other => other,
        }
    }

    fn writing<T>(&self, work: impl FnOnce(&mut dyn Conn) -> StoreResult<T>) -> StoreResult<T> {
        if self.reads_only {
            return Err(StoreError::Constraint(
                "a write was made in a transaction begun for reading".into(),
            ));
        }
        let mut core = self.core.borrow_mut();
        core.start_writing(self.shared, self.wait.get())?;
        core.wrote = true;
        let result = core.conn().and_then(work);
        match result {
            Err(StoreError::Conflict) => Err(core.die(self.shared)),
            other => other,
        }
    }

    /// The rows a statement gives, each read with `read`.
    fn many<T>(
        &self,
        sql: &str,
        params: &[Value<'_>],
        read: impl Fn(&dyn Cols) -> StoreResult<T>,
    ) -> StoreResult<Vec<T>> {
        self.reading(|conn| {
            let mut rows = Vec::new();
            conn.query(sql, params, &mut |cols| {
                rows.push(read(cols)?);
                Ok(())
            })?;
            Ok(rows)
        })
    }

    /// The first row a statement gives, if it gives any.
    fn one<T>(
        &self,
        sql: &str,
        params: &[Value<'_>],
        read: impl Fn(&dyn Cols) -> StoreResult<T>,
    ) -> StoreResult<Option<T>> {
        self.reading(|conn| {
            let mut found = None;
            conn.query(sql, params, &mut |cols| {
                if found.is_none() {
                    found = Some(read(cols)?);
                }
                Ok(())
            })?;
            Ok(found)
        })
    }

    /// Whether a statement gives any row.
    fn any(&self, sql: &str, params: &[Value<'_>]) -> StoreResult<bool> {
        Ok(self.one(sql, params, |_| Ok(()))?.is_some())
    }

    /// Runs a statement that changes rows.
    fn change(&self, sql: &str, params: &[Value<'_>]) -> StoreResult<()> {
        self.writing(|conn| conn.execute(sql, params).map(drop))
    }

    /// Writes a whole row of a table.
    fn put(&self, table: Table, cells: &Cells) -> StoreResult<()> {
        self.change(&sql::of(table).put, &codec::bind(cells))
    }

    /// Notes an id stored by this transaction, so that it is never given
    /// out afterwards.
    fn stored(&self, kind: IdKind, id: u64) {
        let mut core = self.core.borrow_mut();
        let greatest = &mut core.stored[slot(kind)];
        *greatest = (*greatest).max(id);
    }

    /// A page of a table whose key is one id: at most `limit` rows after
    /// the key `after`.
    fn page<T>(
        &self,
        table: Table,
        after: Option<u64>,
        limit: usize,
        read: impl Fn(&dyn Cols) -> StoreResult<T>,
    ) -> StoreResult<Vec<T>> {
        let after = match after {
            None => -1,
            Some(id) => match codec::id_param(id) {
                Some(id) => id,
                // No row has a key that large, so none comes after it.
                None => return Ok(Vec::new()),
            },
        };
        self.many(
            &sql::of(table).after,
            &[Value::Int(after), Value::Int(limit_param(limit))],
            read,
        )
    }

    /// The rows found by one id, by a lookup statement.
    fn by_id<T>(
        &self,
        sql: &str,
        id: u64,
        read: impl Fn(&dyn Cols) -> StoreResult<T>,
    ) -> StoreResult<Vec<T>> {
        match codec::id_param(id) {
            Some(id) => self.many(sql, &[Value::Int(id)], read),
            None => Ok(Vec::new()),
        }
    }

    /// The row of a table whose key is one id.
    fn get<T>(
        &self,
        table: Table,
        id: u64,
        read: impl Fn(&dyn Cols) -> StoreResult<T>,
    ) -> StoreResult<Option<T>> {
        match codec::id_param(id) {
            Some(id) => self.one(&sql::of(table).get, &[Value::Int(id)], read),
            None => Ok(None),
        }
    }

    /// Deletes the row of a table whose key is one id.
    fn delete(&self, table: Table, id: u64) -> StoreResult<()> {
        match codec::id_param(id) {
            Some(id) => self.change(&sql::of(table).delete, &[Value::Int(id)]),
            // No row has a key that large: there is nothing to delete.
            None => Ok(()),
        }
    }

    /// Ends the transaction by a commit.
    fn finish(&self) -> StoreResult<()> {
        let shared = self.shared;
        let mut core = self.core.borrow_mut();
        match core.phase {
            Phase::Idle => Ok(()),
            Phase::Dead => Err(StoreError::Conflict),
            // Nothing was written: there is nothing to make durable.
            Phase::Reading => core.end(shared),
            Phase::Writing if !core.wrote => core.end(shared),
            Phase::Writing => {
                let stored = core.stored;
                let marks = shared.ids.marks_for_commit(&stored);
                let committed = core.conn().and_then(|conn| {
                    for (kind, mark) in &marks {
                        crate::schema::info_put(
                            conn,
                            crate::schema::info_id_mark(*kind),
                            &mark.to_string(),
                        )?;
                    }
                    conn.commit()
                });
                match committed {
                    Ok(()) => {
                        // Counted while the turn is still held, so a writer
                        // that waited in line sees it.
                        shared.commits.fetch_add(1, Ordering::SeqCst);
                        shared.ids.committed(&stored, &marks);
                        core.end(shared)
                    }
                    Err(StoreError::Conflict) => Err(core.die(shared)),
                    Err(error) => {
                        // Nothing is kept of a commit that failed.
                        let _ = core.end(shared);
                        Err(error)
                    }
                }
            }
        }
    }
}

/// Why a transaction known to write could not be begun.
pub(crate) enum WriterError {
    /// The calling thread holds the turn to write itself.
    SameThread,
    /// The store failed, or the wait passed its bound (`Conflict`).
    Store(StoreError),
}

impl Drop for SqlTxn<'_> {
    /// A transaction that is dropped without a commit leaves nothing.
    fn drop(&mut self) {
        let _ = self.core.get_mut().end(self.shared);
    }
}

impl Txn for SqlTxn<'_> {
    fn commit(self: Box<Self>) -> StoreResult<()> {
        self.finish()
    }

    fn roll_back(self: Box<Self>) -> StoreResult<()> {
        self.core.borrow_mut().end(self.shared)
    }

    // ----- store-wide values -----

    fn store_wide(&self) -> StoreResult<Option<StoreWide>> {
        self.one(
            &sql::of(Table::StoreWide).get,
            &[Value::Int(codec::ONLY_ROW)],
            codec::store_wide_from,
        )
    }

    fn put_store_wide(&mut self, row: &StoreWide) -> StoreResult<()> {
        self.put(Table::StoreWide, &codec::store_wide_cells(row)?)
    }

    fn calibration(&self) -> StoreResult<Option<Calibration>> {
        self.one(
            &sql::of(Table::Calibration).get,
            &[Value::Int(codec::ONLY_ROW)],
            codec::calibration_from,
        )
    }

    fn put_calibration(&mut self, row: &Calibration) -> StoreResult<()> {
        self.put(Table::Calibration, &codec::calibration_cells(row)?)
    }

    fn meta(&self, key: &str) -> StoreResult<Option<String>> {
        Ok(self
            .one(
                &sql::of(Table::Meta).get,
                &[Value::Text(key)],
                codec::meta_from,
            )?
            .map(|row| row.value))
    }

    fn put_meta(&mut self, key: &str, value: &str) -> StoreResult<()> {
        self.put(Table::Meta, &codec::meta_cells(key, value))
    }

    fn delete_meta(&mut self, key: &str) -> StoreResult<()> {
        self.change(&sql::of(Table::Meta).delete, &[Value::Text(key)])
    }

    // ----- nodes -----

    fn node_kind(&self, node: NodeId) -> StoreResult<Option<NodeKind>> {
        if node == PRUNING_NODE {
            return Ok(Some(NodeKind::Pruning));
        }
        let Some(id) = codec::id_param(node.0) else {
            return Ok(None);
        };
        let lookups = sql::lookups();
        let id = [Value::Int(id)];
        Ok(if self.any(&lookups.node_is_element, &id)? {
            Some(NodeKind::Element)
        } else if self.any(&lookups.node_is_trigger, &id)? {
            Some(NodeKind::Trigger)
        } else if self.any(&lookups.node_is_situation, &id)? {
            Some(NodeKind::Situation)
        } else {
            None
        })
    }

    // ----- elements -----

    fn element_version(&self, id: ElementId) -> StoreResult<Option<ElementVersion>> {
        self.get(Table::ElementVersion, id.0, codec::element_version_from)
    }

    fn element_versions_of(&self, node: NodeId) -> StoreResult<Vec<ElementVersion>> {
        self.by_id(
            &sql::lookups().versions_of_node,
            node.0,
            codec::element_version_from,
        )
    }

    fn put_element_version(&mut self, row: &ElementVersion) -> StoreResult<()> {
        self.put(Table::ElementVersion, &codec::element_version_cells(row)?)?;
        self.stored(IdKind::Element, row.id.0);
        Ok(())
    }

    fn delete_element_version(&mut self, id: ElementId) -> StoreResult<()> {
        self.delete(Table::ElementVersion, id.0)
    }

    fn element_node(&self, node: NodeId) -> StoreResult<Option<ElementNode>> {
        self.get(Table::ElementNode, node.0, codec::element_node_from)
    }

    fn element_nodes(&self, after: Option<NodeId>, limit: usize) -> StoreResult<Vec<ElementNode>> {
        self.page(
            Table::ElementNode,
            after.map(|node| node.0),
            limit,
            codec::element_node_from,
        )
    }

    fn put_element_node(&mut self, row: &ElementNode) -> StoreResult<()> {
        self.put(Table::ElementNode, &codec::element_node_cells(row)?)?;
        self.stored(IdKind::Node, row.node.0);
        Ok(())
    }

    fn delete_element_node(&mut self, node: NodeId) -> StoreResult<()> {
        self.delete(Table::ElementNode, node.0)
    }

    fn element_vector(&self, node: NodeId) -> StoreResult<Option<MeaningVector>> {
        Ok(self
            .get(Table::ElementVector, node.0, codec::element_vector_from)?
            .map(|row| row.vector))
    }

    fn element_vectors(
        &self,
        after: Option<NodeId>,
        limit: usize,
    ) -> StoreResult<Vec<ElementVectorRow>> {
        self.page(
            Table::ElementVector,
            after.map(|node| node.0),
            limit,
            codec::element_vector_from,
        )
    }

    fn put_element_vector(&mut self, node: NodeId, vector: &MeaningVector) -> StoreResult<()> {
        self.put(
            Table::ElementVector,
            &codec::element_vector_cells(node, vector)?,
        )
    }

    fn delete_element_vector(&mut self, node: NodeId) -> StoreResult<()> {
        self.delete(Table::ElementVector, node.0)
    }

    // ----- relationship vectors -----

    fn weight(&self, owner: NodeId, target: NodeId) -> StoreResult<Option<WeightEntry>> {
        let (Some(owner), Some(target)) = (codec::id_param(owner.0), codec::id_param(target.0))
        else {
            return Ok(None);
        };
        self.one(
            &sql::of(Table::Weight).get,
            &[Value::Int(owner), Value::Int(target)],
            codec::weight_from,
        )
    }

    fn row(&self, owner: NodeId) -> StoreResult<Vec<WeightEntry>> {
        self.by_id(&sql::lookups().weights_row, owner.0, codec::weight_from)
    }

    fn weights_to(&self, target: NodeId) -> StoreResult<Vec<WeightEntry>> {
        self.by_id(&sql::lookups().weights_to, target.0, codec::weight_from)
    }

    fn put_weight(&mut self, entry: &WeightEntry) -> StoreResult<()> {
        self.put(Table::Weight, &codec::weight_cells(entry)?)
    }

    fn delete_row(&mut self, owner: NodeId) -> StoreResult<()> {
        match codec::id_param(owner.0) {
            Some(owner) => self.change(&sql::lookups().delete_weights_row, &[Value::Int(owner)]),
            None => Ok(()),
        }
    }

    // ----- triggers -----

    fn trigger(&self, node: NodeId) -> StoreResult<Option<TriggerRow>> {
        self.get(Table::Trigger, node.0, codec::trigger_from)
    }

    fn trigger_by_spec(&self, spec: &TriggerSpec) -> StoreResult<Option<TriggerRow>> {
        let (code, form, pattern) = codec::trigger_spec_cells(spec);
        self.one(
            &sql::lookups().trigger_by_spec,
            &[Value::Int(code), Value::Int(form), Value::Text(&pattern)],
            codec::trigger_from,
        )
    }

    fn triggers(&self, of_type: Option<TriggerType>) -> StoreResult<Vec<TriggerRow>> {
        match of_type {
            Some(of_type) => self.many(
                &sql::lookups().triggers_of_type,
                &[Value::Int(codec::trigger_type_code(of_type))],
                codec::trigger_from,
            ),
            None => self.many(&sql::of(Table::Trigger).all, &[], codec::trigger_from),
        }
    }

    fn put_trigger(&mut self, row: &TriggerRow) -> StoreResult<()> {
        self.put(Table::Trigger, &codec::trigger_cells(row)?)?;
        self.stored(IdKind::Node, row.node.0);
        Ok(())
    }

    // ----- situations -----

    fn situation(&self, id: NodeId) -> StoreResult<Option<SituationRow>> {
        self.get(Table::Situation, id.0, codec::situation_from)
    }

    fn situations(&self, after: Option<NodeId>, limit: usize) -> StoreResult<Vec<SituationRow>> {
        self.page(
            Table::Situation,
            after.map(|node| node.0),
            limit,
            codec::situation_from,
        )
    }

    fn put_situation(&mut self, row: &SituationRow) -> StoreResult<()> {
        self.put(Table::Situation, &codec::situation_cells(row)?)?;
        self.stored(IdKind::Node, row.id.0);
        Ok(())
    }

    // ----- documents and reference chunks -----

    fn document(&self, id: DocId) -> StoreResult<Option<DocumentRow>> {
        self.get(Table::Document, id.0, codec::document_from)
    }

    fn document_by_path(&self, path: &str) -> StoreResult<Option<DocumentRow>> {
        self.one(
            &sql::lookups().document_by_path,
            &[Value::Text(path)],
            codec::document_from,
        )
    }

    fn documents(&self) -> StoreResult<Vec<DocumentRow>> {
        self.many(&sql::of(Table::Document).all, &[], codec::document_from)
    }

    fn put_document(&mut self, row: &DocumentRow) -> StoreResult<()> {
        self.put(Table::Document, &codec::document_cells(row)?)?;
        self.stored(IdKind::Document, row.id.0);
        Ok(())
    }

    fn delete_document(&mut self, id: DocId) -> StoreResult<()> {
        self.delete(Table::Document, id.0)
    }

    fn chunk(&self, id: ChunkId) -> StoreResult<Option<ChunkRow>> {
        self.get(Table::Chunk, id.0, codec::chunk_from)
    }

    fn chunks_of_document(&self, doc: DocId) -> StoreResult<Vec<ChunkRow>> {
        self.by_id(&sql::lookups().chunks_of_document, doc.0, codec::chunk_from)
    }

    fn chunks(&self, after: Option<ChunkId>, limit: usize) -> StoreResult<Vec<ChunkRow>> {
        self.page(
            Table::Chunk,
            after.map(|chunk| chunk.0),
            limit,
            codec::chunk_from,
        )
    }

    fn put_chunk(&mut self, row: &ChunkRow) -> StoreResult<()> {
        self.put(Table::Chunk, &codec::chunk_cells(row)?)?;
        self.stored(IdKind::Chunk, row.id.0);
        Ok(())
    }

    fn delete_chunk(&mut self, id: ChunkId) -> StoreResult<()> {
        self.delete(Table::Chunk, id.0)
    }

    // ----- the exact-word index -----

    fn words_of(&self, holder: Holder) -> StoreResult<Vec<WordRow>> {
        let (kind, number) = codec::holder_cells(holder);
        let Some(number) = codec::id_param(number) else {
            return Ok(Vec::new());
        };
        self.many(
            &sql::lookups().words_of_holder,
            &[Value::Int(kind), Value::Int(number)],
            codec::word_from,
        )
    }

    fn holders_of_word(&self, kind: WordKind, word: &str) -> StoreResult<Vec<Holder>> {
        Ok(self
            .many(
                &sql::lookups().holders_of_word,
                &[Value::Int(codec::word_kind_code(kind)), Value::Text(word)],
                codec::word_from,
            )?
            .into_iter()
            .map(|row| row.holder)
            .collect())
    }

    fn put_word(&mut self, row: &WordRow) -> StoreResult<()> {
        self.put(Table::Word, &codec::word_cells(row)?)
    }

    fn delete_words_of(&mut self, holder: Holder) -> StoreResult<()> {
        let (kind, number) = codec::holder_cells(holder);
        match codec::id_param(number) {
            Some(number) => self.change(
                &sql::lookups().delete_words_of_holder,
                &[Value::Int(kind), Value::Int(number)],
            ),
            None => Ok(()),
        }
    }

    // ----- pairs -----

    fn pair(&self, a: NodeId, b: NodeId) -> StoreResult<Option<PairRow>> {
        let (a, b) = codec::pair_key(a, b);
        let (Some(a), Some(b)) = (codec::id_param(a.0), codec::id_param(b.0)) else {
            return Ok(None);
        };
        self.one(
            &sql::of(Table::Pair).get,
            &[Value::Int(a), Value::Int(b)],
            codec::pair_from,
        )
    }

    fn pairs_of(&self, node: NodeId) -> StoreResult<Vec<PairRow>> {
        // In order of (a, b): first the pairs whose other node is lower,
        // then those whose other node is higher. Two walks of two indexes.
        let lookups = sql::lookups();
        let mut pairs = self.by_id(&lookups.pairs_below, node.0, codec::pair_from)?;
        pairs.extend(self.by_id(&lookups.pairs_above, node.0, codec::pair_from)?);
        Ok(pairs)
    }

    fn pairs(&self) -> StoreResult<Vec<PairRow>> {
        self.many(&sql::of(Table::Pair).all, &[], codec::pair_from)
    }

    fn put_pair(&mut self, row: &PairRow) -> StoreResult<()> {
        self.put(Table::Pair, &codec::pair_cells(row)?)
    }

    fn delete_pair(&mut self, a: NodeId, b: NodeId) -> StoreResult<()> {
        let (a, b) = codec::pair_key(a, b);
        match (codec::id_param(a.0), codec::id_param(b.0)) {
            (Some(a), Some(b)) => self.change(
                &sql::of(Table::Pair).delete,
                &[Value::Int(a), Value::Int(b)],
            ),
            _ => Ok(()),
        }
    }

    // ----- sessions, turns and rounds -----

    fn session(&self, id: &SessionId) -> StoreResult<Option<SessionRow>> {
        self.one(
            &sql::of(Table::Session).get,
            &[Value::Text(&id.0)],
            codec::session_from,
        )
    }

    fn sessions(&self) -> StoreResult<Vec<SessionRow>> {
        self.many(&sql::of(Table::Session).all, &[], codec::session_from)
    }

    fn put_session(&mut self, row: &SessionRow) -> StoreResult<()> {
        self.put(Table::Session, &codec::session_cells(row)?)
    }

    fn turn(&self, number: TurnNo) -> StoreResult<Option<TurnRow>> {
        self.get(Table::Turn, number.0, codec::turn_from)
    }

    fn open_turns(&self) -> StoreResult<Vec<TurnRow>> {
        self.many(
            &sql::lookups().turns_by_open,
            &[Value::Int(1)],
            codec::turn_from,
        )
    }

    fn put_turn(&mut self, row: &TurnRow) -> StoreResult<()> {
        self.put(Table::Turn, &codec::turn_cells(row)?)?;
        self.stored(IdKind::Turn, row.number.0);
        Ok(())
    }

    fn actions_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<ActionRecord>> {
        self.by_id(&sql::lookups().actions_of_turn, turn.0, codec::action_from)
    }

    fn put_action(&mut self, row: &ActionRecord) -> StoreResult<()> {
        self.put(Table::Action, &codec::action_cells(row)?)
    }

    fn point(&self, id: PointId) -> StoreResult<Option<PointRecord>> {
        self.get(Table::Point, id.0, codec::point_from)
    }

    fn points_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<PointRecord>> {
        self.by_id(&sql::lookups().points_of_turn, turn.0, codec::point_from)
    }

    fn put_point(&mut self, row: &PointRecord) -> StoreResult<()> {
        self.put(Table::Point, &codec::point_cells(row)?)?;
        self.stored(IdKind::Point, row.id.0);
        Ok(())
    }

    fn report(&self, owner: ReportOwner) -> StoreResult<Option<AttentionReport>> {
        let (kind, number) = codec::report_owner_cells(owner);
        let Some(number) = codec::id_param(number) else {
            return Ok(None);
        };
        Ok(self
            .one(
                &sql::of(Table::Report).get,
                &[Value::Int(kind), Value::Int(number)],
                codec::report_from,
            )?
            .map(|row| row.report))
    }

    fn put_report(&mut self, owner: ReportOwner, report: &AttentionReport) -> StoreResult<()> {
        self.put(Table::Report, &codec::report_cells(owner, report)?)
    }

    fn round(&self, id: RoundId) -> StoreResult<Option<RoundRow>> {
        self.get(Table::Round, id.0, codec::round_from)
    }

    fn round_by_number(&self, number: RoundNo) -> StoreResult<Option<RoundRow>> {
        Ok(self
            .by_id(&sql::lookups().round_by_number, number.0, codec::round_from)?
            .into_iter()
            .next())
    }

    fn put_round(&mut self, row: &RoundRow) -> StoreResult<()> {
        self.put(Table::Round, &codec::round_cells(row)?)?;
        self.stored(IdKind::Round, row.id.0);
        Ok(())
    }

    // ----- rests and passes -----

    fn rest(&self, node: NodeId, session: &SessionId) -> StoreResult<Option<RestRow>> {
        let Some(node) = codec::id_param(node.0) else {
            return Ok(None);
        };
        self.one(
            &sql::of(Table::Rest).get,
            &[Value::Text(&session.0), Value::Int(node)],
            codec::rest_from,
        )
    }

    fn rests_of_session(&self, session: &SessionId) -> StoreResult<Vec<RestRow>> {
        self.many(
            &sql::lookups().rests_of_session,
            &[Value::Text(&session.0)],
            codec::rest_from,
        )
    }

    fn put_rest(&mut self, row: &RestRow) -> StoreResult<()> {
        self.put(Table::Rest, &codec::rest_cells(row)?)
    }

    fn delete_rest(&mut self, node: NodeId, session: &SessionId) -> StoreResult<()> {
        match codec::id_param(node.0) {
            Some(node) => self.change(
                &sql::of(Table::Rest).delete,
                &[Value::Text(&session.0), Value::Int(node)],
            ),
            None => Ok(()),
        }
    }

    fn pass(&self, id: PassId) -> StoreResult<Option<PassRow>> {
        self.get(Table::Pass, id.0, codec::pass_from)
    }

    fn open_pass(&self) -> StoreResult<Option<PassRow>> {
        self.one(
            &sql::lookups().pass_by_open,
            // Open, and the first one only.
            &[Value::Int(1), Value::Int(1)],
            codec::pass_from,
        )
    }

    fn put_pass(&mut self, row: &PassRow) -> StoreResult<()> {
        self.put(Table::Pass, &codec::pass_cells(row)?)?;
        self.stored(IdKind::Pass, row.id.0);
        Ok(())
    }

    // ----- records -----

    fn occasion(&self, id: OccasionId) -> StoreResult<Option<OccasionRecord>> {
        self.get(Table::Occasion, id.0, codec::occasion_from)
    }

    fn occasions_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<OccasionRecord>> {
        self.by_id(
            &sql::lookups().occasions_of_turn,
            turn.0,
            codec::occasion_from,
        )
    }

    fn occasions_of_pass(&self, pass: PassId) -> StoreResult<Vec<OccasionRecord>> {
        self.by_id(
            &sql::lookups().occasions_of_pass,
            pass.0,
            codec::occasion_from,
        )
    }

    fn occasions_of_node(&self, node: NodeId) -> StoreResult<Vec<OccasionRecord>> {
        self.by_id(
            &sql::lookups().occasions_of_node,
            node.0,
            codec::occasion_from,
        )
    }

    fn put_occasion(&mut self, row: &OccasionRecord) -> StoreResult<()> {
        self.put(Table::Occasion, &codec::occasion_cells(row)?)?;
        self.stored(IdKind::Occasion, row.id.0);
        Ok(())
    }

    fn delete_occasion(&mut self, id: OccasionId) -> StoreResult<()> {
        self.delete(Table::Occasion, id.0)
    }

    fn exposures_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<ExposureRecord>> {
        self.by_id(
            &sql::lookups().exposures_of_turn,
            turn.0,
            codec::exposure_from,
        )
    }

    fn put_exposure(&mut self, row: &ExposureRecord) -> StoreResult<()> {
        self.put(Table::Exposure, &codec::exposure_cells(row)?)?;
        self.stored(IdKind::Exposure, row.id.0);
        Ok(())
    }

    fn commands_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<CommandRecord>> {
        self.by_id(
            &sql::lookups().commands_of_turn,
            turn.0,
            codec::command_from,
        )
    }

    fn commands_of_pass(&self, pass: PassId) -> StoreResult<Vec<CommandRecord>> {
        self.by_id(
            &sql::lookups().commands_of_pass,
            pass.0,
            codec::command_from,
        )
    }

    fn put_command(&mut self, row: &CommandRecord) -> StoreResult<()> {
        self.put(Table::Command, &codec::command_cells(row)?)?;
        self.stored(IdKind::Command, row.id.0);
        Ok(())
    }

    // ----- asked twice, done once -----

    fn request(&self, id: &RequestId) -> StoreResult<Option<RequestRecord>> {
        self.one(
            &sql::of(Table::Request).get,
            &[Value::Text(&id.0)],
            codec::request_from,
        )
    }

    fn put_request(&mut self, row: &RequestRecord) -> StoreResult<()> {
        self.put(Table::Request, &codec::request_cells(row))
    }

    // ----- scopes -----

    fn scope(&self, id: ScopeId) -> StoreResult<Option<ScopeRow>> {
        self.get(Table::Scope, id.0, codec::scope_from)
    }

    fn scope_by_name(&self, name: &str) -> StoreResult<Option<ScopeRow>> {
        self.one(
            &sql::lookups().scope_by_name,
            &[Value::Text(name)],
            codec::scope_from,
        )
    }

    fn scopes(&self) -> StoreResult<Vec<ScopeRow>> {
        self.many(&sql::of(Table::Scope).all, &[], codec::scope_from)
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
        self.put(Table::Scope, &codec::scope_cells(row)?)
    }

    fn layer(&self, scope: ScopeId, owner: NodeId, target: NodeId) -> StoreResult<Option<f64>> {
        let (Some(owner), Some(scope), Some(target)) = (
            codec::id_param(owner.0),
            codec::id_param(scope.0),
            codec::id_param(target.0),
        ) else {
            return Ok(None);
        };
        Ok(self
            .one(
                &sql::of(Table::Layer).get,
                &[Value::Int(owner), Value::Int(scope), Value::Int(target)],
                codec::layer_from,
            )?
            .map(|entry| entry.weight))
    }

    fn layer_row(&self, scope: ScopeId, owner: NodeId) -> StoreResult<Vec<LayerEntry>> {
        let (Some(owner), Some(scope)) = (codec::id_param(owner.0), codec::id_param(scope.0))
        else {
            return Ok(Vec::new());
        };
        self.many(
            &sql::lookups().layer_row,
            &[Value::Int(owner), Value::Int(scope)],
            codec::layer_from,
        )
    }

    fn layers_of(&self, owner: NodeId) -> StoreResult<Vec<LayerEntry>> {
        self.by_id(&sql::lookups().layers_of, owner.0, codec::layer_from)
    }

    fn layers_to(&self, target: NodeId) -> StoreResult<Vec<LayerEntry>> {
        self.by_id(&sql::lookups().layers_to, target.0, codec::layer_from)
    }

    fn put_layer(&mut self, entry: &LayerEntry) -> StoreResult<()> {
        self.put(Table::Layer, &codec::layer_cells(entry)?)
    }

    fn delete_layers_of(&mut self, owner: NodeId) -> StoreResult<()> {
        match codec::id_param(owner.0) {
            Some(owner) => self.change(&sql::lookups().delete_layers_of, &[Value::Int(owner)]),
            None => Ok(()),
        }
    }

    fn record(&self, scope: ScopeId, node: NodeId) -> StoreResult<Option<RecordRow>> {
        let (Some(node), Some(scope)) = (codec::id_param(node.0), codec::id_param(scope.0)) else {
            return Ok(None);
        };
        self.one(
            &sql::of(Table::Record).get,
            &[Value::Int(node), Value::Int(scope)],
            codec::record_from,
        )
    }

    fn records_of(&self, node: NodeId) -> StoreResult<Vec<RecordRow>> {
        self.by_id(&sql::lookups().records_of, node.0, codec::record_from)
    }

    fn put_record(&mut self, row: &RecordRow) -> StoreResult<()> {
        self.put(Table::Record, &codec::record_cells(row)?)
    }

    fn delete_records_of(&mut self, node: NodeId) -> StoreResult<()> {
        match codec::id_param(node.0) {
            Some(node) => self.change(&sql::lookups().delete_records_of, &[Value::Int(node)]),
            None => Ok(()),
        }
    }

    fn view_wide(&self, seat: ScopeId) -> StoreResult<Option<ViewWide>> {
        self.get(Table::ViewWide, seat.0, codec::view_wide_from)
    }

    fn view_wides(&self) -> StoreResult<Vec<ViewWide>> {
        self.many(&sql::of(Table::ViewWide).all, &[], codec::view_wide_from)
    }

    fn put_view_wide(&mut self, row: &ViewWide) -> StoreResult<()> {
        self.put(Table::ViewWide, &codec::view_wide_cells(row)?)
    }

    fn unviewed(&self) -> &dyn Txn {
        self
    }

    fn unviewed_mut(&mut self) -> &mut dyn Txn {
        self
    }

    // ----- whole tables -----

    fn count(&self, table: Table) -> StoreResult<u64> {
        let rows = self
            .one(&sql::of(table).count, &[], |cols| codec::int(cols, 0))?
            .unwrap_or(0);
        Ok(u64::try_from(rows).unwrap_or(0))
    }

    fn scan(&self, table: Table, offset: u64, limit: usize) -> StoreResult<Vec<Row>> {
        let Some(offset) = codec::id_param(offset) else {
            return Ok(Vec::new());
        };
        self.many(
            &sql::of(table).scan,
            &[Value::Int(limit_param(limit)), Value::Int(offset)],
            |cols| codec::row_from(table, cols),
        )
    }

    fn put_row(&mut self, row: &Row) -> StoreResult<()> {
        match row {
            Row::StoreWide(r) => self.put_store_wide(r),
            Row::Calibration(r) => self.put_calibration(r),
            Row::Meta(r) => self.put_meta(&r.key, &r.value),
            Row::ElementVersion(r) => self.put_element_version(r),
            Row::ElementNode(r) => self.put_element_node(r),
            Row::ElementVector(r) => self.put_element_vector(r.node, &r.vector),
            Row::Weight(r) => self.put_weight(r),
            Row::Trigger(r) => self.put_trigger(r),
            Row::Situation(r) => self.put_situation(r),
            Row::Document(r) => self.put_document(r),
            Row::Chunk(r) => self.put_chunk(r),
            Row::Word(r) => self.put_word(r),
            Row::Pair(r) => self.put_pair(r),
            Row::Session(r) => self.put_session(r),
            Row::Turn(r) => self.put_turn(r),
            Row::Action(r) => self.put_action(r),
            Row::Point(r) => self.put_point(r),
            Row::Report(r) => self.put_report(r.owner, &r.report),
            Row::Round(r) => self.put_round(r),
            Row::Rest(r) => self.put_rest(r),
            Row::Pass(r) => self.put_pass(r),
            Row::Occasion(r) => self.put_occasion(r),
            Row::Exposure(r) => self.put_exposure(r),
            Row::Command(r) => self.put_command(r),
            Row::Request(r) => self.put_request(r),
            Row::Scope(r) => self.put_scope(r),
            Row::Layer(r) => self.put_layer(r),
            Row::Record(r) => self.put_record(r),
            Row::ViewWide(r) => self.put_view_wide(r),
        }
    }
}
