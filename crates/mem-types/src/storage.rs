// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The storage interface (SPEC.md section 22): open, begin, read, write,
//! commit, roll back, behind one narrow interface.
//!
//! The engine works against [`Store`] and [`Txn`] and never learns which
//! database is underneath. Opening a store is the backend's own constructor
//! and is not part of the traits. An SQLite-family backend and the in-memory
//! one implement the same traits.
//!
//! # What a backend guarantees
//!
//! - **A consistent picture** (section 22.1, rule 3). A transaction reads the
//!   store as it stood when the transaction began, plus its own writes.
//! - **Whole or not at all** (rule 2). Nothing a transaction wrote is seen by
//!   any other until `commit` returns `Ok`. `roll_back`, a failed commit, or
//!   dropping the transaction discards all of it.
//! - **Conflicts** (rule 3). Under a backend that lets writers proceed
//!   together, a transaction that wrote a row another transaction wrote and
//!   committed since this one began fails with [`StoreError::Conflict`]: at
//!   the commit, or earlier at any read or write. The caller runs the whole
//!   operation again from fresh reads. Under a backend that takes writers one
//!   at a time, none conflicts. Callers are written for the first case.
//! - **Learned changes in one line** (rule 7). Every operation that changes
//!   what is learned reads the store-wide row, adds 1 to `seq` and writes it
//!   back; any two of them therefore conflict on that row.
//! - **Rows by target** (rule 11). [`Txn::weights_to`] finds the entries that
//!   point at a node without reading every row.
//!
//! # Ids
//!
//! [`Store::next_id`] gives ids outside any transaction, as the store
//! process's counter of section 4 does for turn numbers. An operation takes
//! the ids it needs before it begins its transaction and uses the same ids
//! if it is run again, so that it stays a function of the stored state and
//! its own inputs.
//!
//! # Order
//!
//! Every method that returns several rows returns them in ascending order of
//! the key named in its description. A paged read takes `after`, the key of
//! the last row already seen (`None` to start), and `limit`, the most rows
//! to return.

use crate::attention::AttentionReport;
use crate::element::{ElementNode, ElementVersion};
use crate::error::StoreResult;
use crate::ids::{
    ChunkId, DocId, ElementId, NodeId, OccasionId, PassId, PointId, RequestId, RoundId, RoundNo,
    ScopeId, SessionId, TurnNo,
};
use crate::meaning::{Calibration, MeaningVector};
use crate::node::{NodeKind, SituationRow, TriggerRow, TriggerSpec, TriggerType, WeightEntry};
use crate::records::{
    ActionRecord, CommandRecord, ElementVectorRow, ExposureRecord, MetaRow, OccasionRecord,
    PairRow, PassRow, PointRecord, ReportOwner, ReportRow, RequestRecord, RestRow, RoundRow,
    SessionRow, StoreWide, TurnRow,
};
use crate::reference::{ChunkRow, DocumentRow, Holder, WordKind, WordRow};
use crate::scope::{LayerEntry, RecordRow, ScopeRow, View, ViewWide};
use serde::{Deserialize, Serialize};

/// The kinds of numbered id a store gives out ([`Store::next_id`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdKind {
    /// [`NodeId`]: elements, triggers and situations share one number space.
    Node,
    /// [`ElementId`].
    Element,
    /// [`ChunkId`].
    Chunk,
    /// [`DocId`].
    Document,
    /// [`TurnNo`]: turns are numbered in the order they open.
    Turn,
    /// [`RoundId`].
    Round,
    /// [`PointId`].
    Point,
    /// [`OccasionId`].
    Occasion,
    /// [`PassId`].
    Pass,
    /// `ExposureId`.
    Exposure,
    /// `CommandId`.
    Command,
}

impl IdKind {
    /// Every kind.
    pub const ALL: [IdKind; 11] = [
        IdKind::Node,
        IdKind::Element,
        IdKind::Chunk,
        IdKind::Document,
        IdKind::Turn,
        IdKind::Round,
        IdKind::Point,
        IdKind::Occasion,
        IdKind::Pass,
        IdKind::Exposure,
        IdKind::Command,
    ];
}

/// The tables of the store: one per kind of row (sections 5 and 21).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Table {
    /// The one store-wide row.
    StoreWide,
    /// The one calibration.
    Calibration,
    /// The store process's own keys and values, by key.
    Meta,
    /// Versions of elements, by `id`.
    ElementVersion,
    /// Element nodes, by `node`.
    ElementNode,
    /// Meaning vectors of elements, by `node`.
    ElementVector,
    /// Entries of relationship vectors, by `(owner, target)`.
    Weight,
    /// Triggers, by `node`.
    Trigger,
    /// Situations, by `id`.
    Situation,
    /// Documents, by `id`.
    Document,
    /// Reference chunks, by `id`.
    Chunk,
    /// The exact-word index, by `(kind, word, holder)`.
    Word,
    /// Pairs, by `(a, b)`.
    Pair,
    /// Sessions, by `id`.
    Session,
    /// Turns, by `number`.
    Turn,
    /// Actions, by `(turn, index)`.
    Action,
    /// Points, by `id`.
    Point,
    /// Attention reports, by owner.
    Report,
    /// Rounds, by `id`.
    Round,
    /// Rests, by `(session, node)`.
    Rest,
    /// Idle passes, by `id`.
    Pass,
    /// Occasion records, by `id`.
    Occasion,
    /// Exposure records, by `id`.
    Exposure,
    /// The command log, by `id`.
    Command,
    /// Committed requests, by `id`.
    Request,
    /// Scopes, by `id` (section 31.1).
    Scope,
    /// Entries of relationship vectors as scopes other than the root hold
    /// them, by `(owner, scope, target)`.
    Layer,
    /// Records of elements in scopes other than the root, by `(node,
    /// scope)`.
    Record,
    /// The values kept by seat, by `seat`.
    ViewWide,
}

impl Table {
    /// Every table, in the order an export writes them.
    pub const ALL: [Table; 29] = [
        Table::StoreWide,
        Table::Calibration,
        Table::Meta,
        Table::ElementVersion,
        Table::ElementNode,
        Table::ElementVector,
        Table::Weight,
        Table::Trigger,
        Table::Situation,
        Table::Document,
        Table::Chunk,
        Table::Word,
        Table::Pair,
        Table::Session,
        Table::Turn,
        Table::Action,
        Table::Point,
        Table::Report,
        Table::Round,
        Table::Rest,
        Table::Pass,
        Table::Occasion,
        Table::Exposure,
        Table::Command,
        Table::Request,
        Table::Scope,
        Table::Layer,
        Table::Record,
        Table::ViewWide,
    ];
}

/// One row of any table. It is what [`Txn::scan`] returns and
/// [`Txn::put_row`] takes, so that export, import and other bulk work can be
/// written once above the interface, whatever the engine (section 22.1,
/// rules 6 and 10). Written as JSON it is one record of the export.
// Rows pass through here one at a time in bulk work; boxing the large ones
// would cost an allocation per row for no gain.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Row {
    /// The store-wide row.
    StoreWide(StoreWide),
    /// The calibration.
    Calibration(Calibration),
    /// A key and value of the store process.
    Meta(MetaRow),
    /// A version of an element.
    ElementVersion(ElementVersion),
    /// An element node.
    ElementNode(ElementNode),
    /// The meaning vector of an element.
    ElementVector(ElementVectorRow),
    /// An entry of a relationship vector.
    Weight(WeightEntry),
    /// A trigger.
    Trigger(TriggerRow),
    /// A situation.
    Situation(SituationRow),
    /// A document.
    Document(DocumentRow),
    /// A reference chunk.
    Chunk(ChunkRow),
    /// A row of the exact-word index.
    Word(WordRow),
    /// A pair.
    Pair(PairRow),
    /// A session.
    Session(SessionRow),
    /// A turn.
    Turn(TurnRow),
    /// An action.
    Action(ActionRecord),
    /// A point.
    Point(PointRecord),
    /// An attention report.
    Report(ReportRow),
    /// A round.
    Round(RoundRow),
    /// A rest.
    Rest(RestRow),
    /// An idle pass.
    Pass(PassRow),
    /// An occasion record.
    Occasion(OccasionRecord),
    /// An exposure record.
    Exposure(ExposureRecord),
    /// An entry of the command log.
    Command(CommandRecord),
    /// A committed request.
    Request(RequestRecord),
    /// A scope.
    Scope(ScopeRow),
    /// An entry of a scope.
    Layer(LayerEntry),
    /// A record of an element in a scope.
    Record(RecordRow),
    /// The values of a seat.
    ViewWide(ViewWide),
}

impl Row {
    /// The table the row belongs to.
    pub fn table(&self) -> Table {
        match self {
            Row::StoreWide(_) => Table::StoreWide,
            Row::Calibration(_) => Table::Calibration,
            Row::Meta(_) => Table::Meta,
            Row::ElementVersion(_) => Table::ElementVersion,
            Row::ElementNode(_) => Table::ElementNode,
            Row::ElementVector(_) => Table::ElementVector,
            Row::Weight(_) => Table::Weight,
            Row::Trigger(_) => Table::Trigger,
            Row::Situation(_) => Table::Situation,
            Row::Document(_) => Table::Document,
            Row::Chunk(_) => Table::Chunk,
            Row::Word(_) => Table::Word,
            Row::Pair(_) => Table::Pair,
            Row::Session(_) => Table::Session,
            Row::Turn(_) => Table::Turn,
            Row::Action(_) => Table::Action,
            Row::Point(_) => Table::Point,
            Row::Report(_) => Table::Report,
            Row::Round(_) => Table::Round,
            Row::Rest(_) => Table::Rest,
            Row::Pass(_) => Table::Pass,
            Row::Occasion(_) => Table::Occasion,
            Row::Exposure(_) => Table::Exposure,
            Row::Command(_) => Table::Command,
            Row::Request(_) => Table::Request,
            Row::Scope(_) => Table::Scope,
            Row::Layer(_) => Table::Layer,
            Row::Record(_) => Table::Record,
            Row::ViewWide(_) => Table::ViewWide,
        }
    }
}

/// An open store (section 22). One process opens the file; every session's
/// work goes through it.
pub trait Store: Send + Sync {
    /// Begins a transaction. It reads the store as it stands now.
    fn begin(&self) -> StoreResult<Box<dyn Txn + '_>>;

    /// Begins a transaction that is known to write. It behaves as
    /// [`begin`](Store::begin) does in every backend; the difference is
    /// only in what the backend can do with the knowledge.
    ///
    /// A backend that takes writers one at a time (section 22.1, rule 3)
    /// gives the transaction its place in the line of writers here, in the
    /// order of arrival, and waits for its turn before it returns. Every
    /// read of the transaction is then made after the writer before it has
    /// committed, so it never loses a conflict. A wait that passes the
    /// backend's bound fails with
    /// [`StoreError::Conflict`](crate::error::StoreError::Conflict).
    ///
    /// One thread must not hold two such transactions open at once: the
    /// second could never be given its turn, and is refused with `Conflict`.
    fn begin_write(&self) -> StoreResult<Box<dyn Txn + '_>> {
        self.begin()
    }

    /// Begins a transaction that is known only to read (a query, a list, an
    /// export). It never waits for a writer and never conflicts. A backend
    /// may refuse a write made through it with
    /// [`StoreError::Constraint`](crate::error::StoreError::Constraint).
    fn begin_read(&self) -> StoreResult<Box<dyn Txn + '_>> {
        self.begin()
    }

    /// The next unused id of a kind. Ids start at 1, rise, and are never
    /// given twice; a number given to a transaction that was rolled back is
    /// not given again. A backend rebuilds its counters when it opens, as
    /// the largest stored id plus 1 (section 4).
    fn next_id(&self, kind: IdKind) -> StoreResult<u64>;
}

/// One transaction (section 22.1, rule 2). See the module description for
/// what a backend guarantees.
///
/// A `put_*` writes the whole row, replacing a row with the same key. A
/// `delete_*` of a row that is not there does nothing. Any method may fail
/// with [`StoreError::Conflict`](crate::error::StoreError::Conflict); the
/// transaction is then to be rolled back and the operation run again.
pub trait Txn {
    /// Commits: every write becomes visible at once, or none does. On a lost
    /// conflict it fails with `Conflict` and nothing is kept.
    fn commit(self: Box<Self>) -> StoreResult<()>;

    /// Rolls back: every write is discarded.
    fn roll_back(self: Box<Self>) -> StoreResult<()>;

    // ----- store-wide values (section 5.7) -----

    /// The store-wide row; `None` in a store that has not been set up.
    fn store_wide(&self) -> StoreResult<Option<StoreWide>>;
    /// Writes the store-wide row. Every operation that changes what is
    /// learned does this, with `seq` raised by 1 (section 22.1, rule 7).
    fn put_store_wide(&mut self, row: &StoreWide) -> StoreResult<()>;
    /// The stored calibration of the meaning component (section 6.3).
    fn calibration(&self) -> StoreResult<Option<Calibration>>;
    /// Writes the calibration.
    fn put_calibration(&mut self, row: &Calibration) -> StoreResult<()>;
    /// A value the store process keeps for itself.
    fn meta(&self, key: &str) -> StoreResult<Option<String>>;
    /// Writes such a value.
    fn put_meta(&mut self, key: &str, value: &str) -> StoreResult<()>;
    /// Deletes such a value.
    fn delete_meta(&mut self, key: &str) -> StoreResult<()>;

    // ----- nodes (section 5.1) -----

    /// What a node is: the pruning node, or an element, trigger or situation
    /// that is stored. `None` for a node that does not exist (an entry to
    /// such a node is left in place and does nothing, section 5.3).
    fn node_kind(&self, node: NodeId) -> StoreResult<Option<NodeKind>>;

    // ----- elements (section 5.2) -----

    /// One version of an element.
    fn element_version(&self, id: ElementId) -> StoreResult<Option<ElementVersion>>;
    /// Every version of an element, by `id`.
    fn element_versions_of(&self, node: NodeId) -> StoreResult<Vec<ElementVersion>>;
    /// Writes a version.
    fn put_element_version(&mut self, row: &ElementVersion) -> StoreResult<()>;
    /// Deletes a version (an expired trace, section 16).
    fn delete_element_version(&mut self, id: ElementId) -> StoreResult<()>;
    /// The node row of an element.
    fn element_node(&self, node: NodeId) -> StoreResult<Option<ElementNode>>;
    /// Element nodes by `node`, paged. This is the order written.
    fn element_nodes(&self, after: Option<NodeId>, limit: usize) -> StoreResult<Vec<ElementNode>>;
    /// Writes a node row.
    fn put_element_node(&mut self, row: &ElementNode) -> StoreResult<()>;
    /// Deletes a node row (an expired trace).
    fn delete_element_node(&mut self, node: NodeId) -> StoreResult<()>;
    /// The meaning vector of an element; `None` where it has none.
    fn element_vector(&self, node: NodeId) -> StoreResult<Option<MeaningVector>>;
    /// Meaning vectors of elements by `node`, paged.
    fn element_vectors(
        &self,
        after: Option<NodeId>,
        limit: usize,
    ) -> StoreResult<Vec<ElementVectorRow>>;
    /// Writes the meaning vector of an element.
    fn put_element_vector(&mut self, node: NodeId, vector: &MeaningVector) -> StoreResult<()>;
    /// Deletes the meaning vector of an element.
    fn delete_element_vector(&mut self, node: NodeId) -> StoreResult<()>;

    // ----- relationship vectors (section 5.3) -----

    /// One entry of an element's row. `target` is [`PRUNING_NODE`] for
    /// `prune_weight` and `owner` itself for strength.
    ///
    /// [`PRUNING_NODE`]: crate::ids::PRUNING_NODE
    fn weight(&self, owner: NodeId, target: NodeId) -> StoreResult<Option<WeightEntry>>;
    /// The whole row of an element, by `target`.
    fn row(&self, owner: NodeId) -> StoreResult<Vec<WeightEntry>>;
    /// Every entry that points at a node, by `owner`, found without reading
    /// every row (section 22.1, rule 11).
    fn weights_to(&self, target: NodeId) -> StoreResult<Vec<WeightEntry>>;
    /// Writes one entry.
    fn put_weight(&mut self, entry: &WeightEntry) -> StoreResult<()>;
    /// Deletes the whole row of an element (an expired trace). Entries in
    /// other rows that point at it are left in place.
    fn delete_row(&mut self, owner: NodeId) -> StoreResult<()>;

    // ----- triggers (section 5.4) -----

    /// A trigger by its node.
    fn trigger(&self, node: NodeId) -> StoreResult<Option<TriggerRow>>;
    /// A trigger by its type and pattern: its identity.
    fn trigger_by_spec(&self, spec: &TriggerSpec) -> StoreResult<Option<TriggerRow>>;
    /// Every trigger, or every trigger of one type, by `node`.
    fn triggers(&self, of_type: Option<TriggerType>) -> StoreResult<Vec<TriggerRow>>;
    /// Writes a trigger.
    fn put_trigger(&mut self, row: &TriggerRow) -> StoreResult<()>;

    // ----- situations (section 5.5) -----

    /// A situation by its node.
    fn situation(&self, id: NodeId) -> StoreResult<Option<SituationRow>>;
    /// Situations by `id`, paged.
    fn situations(&self, after: Option<NodeId>, limit: usize) -> StoreResult<Vec<SituationRow>>;
    /// Writes a situation.
    fn put_situation(&mut self, row: &SituationRow) -> StoreResult<()>;

    // ----- documents and reference chunks (sections 5.6 and 18) -----

    /// A document by id.
    fn document(&self, id: DocId) -> StoreResult<Option<DocumentRow>>;
    /// A document by its path in normal form.
    fn document_by_path(&self, path: &str) -> StoreResult<Option<DocumentRow>>;
    /// Every document, by `id`.
    fn documents(&self) -> StoreResult<Vec<DocumentRow>>;
    /// Writes a document.
    fn put_document(&mut self, row: &DocumentRow) -> StoreResult<()>;
    /// Deletes a document row. Its chunks are deleted one by one.
    fn delete_document(&mut self, id: DocId) -> StoreResult<()>;
    /// A chunk by id.
    fn chunk(&self, id: ChunkId) -> StoreResult<Option<ChunkRow>>;
    /// The chunks of a document, in document order (`number`).
    fn chunks_of_document(&self, doc: DocId) -> StoreResult<Vec<ChunkRow>>;
    /// Chunks by `id`, paged.
    fn chunks(&self, after: Option<ChunkId>, limit: usize) -> StoreResult<Vec<ChunkRow>>;
    /// Writes a chunk.
    fn put_chunk(&mut self, row: &ChunkRow) -> StoreResult<()>;
    /// Deletes a chunk.
    fn delete_chunk(&mut self, id: ChunkId) -> StoreResult<()>;

    // ----- the exact-word index (section 6.4) -----

    /// Every index row of one element or chunk, by `(kind, word)`.
    fn words_of(&self, holder: Holder) -> StoreResult<Vec<WordRow>>;
    /// The elements and chunks whose text holds a word, in ascending order.
    /// `word` is in lower case.
    fn holders_of_word(&self, kind: WordKind, word: &str) -> StoreResult<Vec<Holder>>;
    /// Adds one row to the index.
    fn put_word(&mut self, row: &WordRow) -> StoreResult<()>;
    /// Deletes every index row of one element or chunk.
    fn delete_words_of(&mut self, holder: Holder) -> StoreResult<()>;

    // ----- pairs (section 5.9) -----

    /// The pair of two nodes, given in either order.
    fn pair(&self, a: NodeId, b: NodeId) -> StoreResult<Option<PairRow>>;
    /// Every pair an element is in, by `(a, b)`.
    fn pairs_of(&self, node: NodeId) -> StoreResult<Vec<PairRow>>;
    /// Every pair, by `(a, b)`.
    fn pairs(&self) -> StoreResult<Vec<PairRow>>;
    /// Writes a pair. It is stored with the lower node as `a`.
    fn put_pair(&mut self, row: &PairRow) -> StoreResult<()>;
    /// Deletes the pair of two nodes, given in either order.
    fn delete_pair(&mut self, a: NodeId, b: NodeId) -> StoreResult<()>;

    // ----- sessions, turns and rounds (section 5.8) -----

    /// A session.
    fn session(&self, id: &SessionId) -> StoreResult<Option<SessionRow>>;
    /// Every session, by `id`.
    fn sessions(&self) -> StoreResult<Vec<SessionRow>>;
    /// Writes a session.
    fn put_session(&mut self, row: &SessionRow) -> StoreResult<()>;
    /// A turn.
    fn turn(&self, number: TurnNo) -> StoreResult<Option<TurnRow>>;
    /// Every turn that is open, in any session, by `number`.
    fn open_turns(&self) -> StoreResult<Vec<TurnRow>>;
    /// Writes a turn.
    fn put_turn(&mut self, row: &TurnRow) -> StoreResult<()>;
    /// The actions of a turn, in order.
    fn actions_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<ActionRecord>>;
    /// Writes an action, keyed by its turn and index.
    fn put_action(&mut self, row: &ActionRecord) -> StoreResult<()>;
    /// A point.
    fn point(&self, id: PointId) -> StoreResult<Option<PointRecord>>;
    /// The points of a turn, by `id`: the order they were computed in.
    fn points_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<PointRecord>>;
    /// Writes a point.
    fn put_point(&mut self, row: &PointRecord) -> StoreResult<()>;
    /// The latest attention report taken in for a turn or a pass.
    fn report(&self, owner: ReportOwner) -> StoreResult<Option<AttentionReport>>;
    /// Writes the attention report of a turn or a pass, replacing an earlier
    /// one.
    fn put_report(&mut self, owner: ReportOwner, report: &AttentionReport) -> StoreResult<()>;
    /// A round by the identity of its record.
    fn round(&self, id: RoundId) -> StoreResult<Option<RoundRow>>;
    /// A closed round by its number.
    fn round_by_number(&self, number: RoundNo) -> StoreResult<Option<RoundRow>>;
    /// Writes a round.
    fn put_round(&mut self, row: &RoundRow) -> StoreResult<()>;

    // ----- rests and passes (section 5.8) -----

    /// The rest of an element in a session.
    fn rest(&self, node: NodeId, session: &SessionId) -> StoreResult<Option<RestRow>>;
    /// Every rest a session gave, by `node`.
    fn rests_of_session(&self, session: &SessionId) -> StoreResult<Vec<RestRow>>;
    /// Writes a rest.
    fn put_rest(&mut self, row: &RestRow) -> StoreResult<()>;
    /// Ends a rest.
    fn delete_rest(&mut self, node: NodeId, session: &SessionId) -> StoreResult<()>;
    /// An idle pass.
    fn pass(&self, id: PassId) -> StoreResult<Option<PassRow>>;
    /// The idle pass that is open, if one is; the one with the lowest id if
    /// several are.
    fn open_pass(&self) -> StoreResult<Option<PassRow>>;
    /// Writes an idle pass.
    fn put_pass(&mut self, row: &PassRow) -> StoreResult<()>;

    // ----- records (section 21) -----

    /// An occasion record.
    fn occasion(&self, id: OccasionId) -> StoreResult<Option<OccasionRecord>>;
    /// The occasions of a turn, by `id`: the order they were opened in.
    fn occasions_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<OccasionRecord>>;
    /// The occasions of an idle pass, by `id`.
    fn occasions_of_pass(&self, pass: PassId) -> StoreResult<Vec<OccasionRecord>>;
    /// Every occasion of an element, by `id`.
    fn occasions_of_node(&self, node: NodeId) -> StoreResult<Vec<OccasionRecord>>;
    /// Writes an occasion record.
    fn put_occasion(&mut self, row: &OccasionRecord) -> StoreResult<()>;
    /// Deletes an occasion record: one whose point was never confirmed
    /// shown is treated as never opened (section 9.4).
    fn delete_occasion(&mut self, id: OccasionId) -> StoreResult<()>;
    /// The exposure records made in a turn, by `id`.
    fn exposures_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<ExposureRecord>>;
    /// Writes an exposure record.
    fn put_exposure(&mut self, row: &ExposureRecord) -> StoreResult<()>;
    /// The command-log entries of a turn, by `id`: the order applied.
    fn commands_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<CommandRecord>>;
    /// The command-log entries of an idle pass, by `id`.
    fn commands_of_pass(&self, pass: PassId) -> StoreResult<Vec<CommandRecord>>;
    /// Writes an entry of the command log.
    fn put_command(&mut self, row: &CommandRecord) -> StoreResult<()>;

    // ----- asked twice, done once (section 22.1, rule 4) -----

    /// The record of a committed request, if this id was committed.
    fn request(&self, id: &RequestId) -> StoreResult<Option<RequestRecord>>;
    /// Remembers a request and its reply. It is written in the transaction
    /// of the operation itself, so the two commit together or not at all.
    fn put_request(&mut self, row: &RequestRecord) -> StoreResult<()>;

    // ----- scopes (section 31) -----

    /// A scope by id. The root is not stored and is never given.
    fn scope(&self, id: ScopeId) -> StoreResult<Option<ScopeRow>>;
    /// A scope by its name.
    fn scope_by_name(&self, name: &str) -> StoreResult<Option<ScopeRow>>;
    /// Every stored scope, by `id`.
    fn scopes(&self) -> StoreResult<Vec<ScopeRow>>;
    /// Writes a scope.
    fn put_scope(&mut self, row: &ScopeRow) -> StoreResult<()>;
    /// The weight one scope other than the root holds for one entry.
    fn layer(&self, scope: ScopeId, owner: NodeId, target: NodeId) -> StoreResult<Option<f64>>;
    /// The entries one scope holds for an element, by `target`.
    fn layer_row(&self, scope: ScopeId, owner: NodeId) -> StoreResult<Vec<LayerEntry>>;
    /// The entries every scope holds for an element, by `(scope, target)`.
    fn layers_of(&self, owner: NodeId) -> StoreResult<Vec<LayerEntry>>;
    /// The entries of every scope that point at a node, by `(scope,
    /// owner)`, found without reading every row.
    fn layers_to(&self, target: NodeId) -> StoreResult<Vec<LayerEntry>>;
    /// Writes one entry of a scope.
    fn put_layer(&mut self, entry: &LayerEntry) -> StoreResult<()>;
    /// Deletes every entry every scope holds for an element (an expired
    /// trace, or an element merged away).
    fn delete_layers_of(&mut self, owner: NodeId) -> StoreResult<()>;
    /// The record of an element in a scope other than the root.
    fn record(&self, scope: ScopeId, node: NodeId) -> StoreResult<Option<RecordRow>>;
    /// Every record of an element, by `scope`.
    fn records_of(&self, node: NodeId) -> StoreResult<Vec<RecordRow>>;
    /// Writes a record.
    fn put_record(&mut self, row: &RecordRow) -> StoreResult<()>;
    /// Deletes every record of an element.
    fn delete_records_of(&mut self, node: NodeId) -> StoreResult<()>;
    /// The values kept by seat, for a seat other than the root.
    fn view_wide(&self, seat: ScopeId) -> StoreResult<Option<ViewWide>>;
    /// Those of every seat that has any, by `seat`.
    fn view_wides(&self) -> StoreResult<Vec<ViewWide>>;
    /// Writes the values of a seat.
    fn put_view_wide(&mut self, row: &ViewWide) -> StoreResult<()>;

    // ----- views (section 31.5) -----

    /// The view this transaction reads through, where it is one of a seat
    /// other than the root. A backend gives `None`: it stores what the
    /// root holds and knows no view.
    fn view(&self) -> Option<&View> {
        None
    }
    /// The transaction underneath a view: the store as it is kept, with no
    /// sum over scopes. A backend gives itself.
    fn unviewed(&self) -> &dyn Txn;
    /// The same, to write through.
    fn unviewed_mut(&mut self) -> &mut dyn Txn;

    // ----- whole tables: export, import, statistics -----

    /// How many rows a table holds.
    fn count(&self, table: Table) -> StoreResult<u64>;
    /// Rows of a table in the order of its key (see [`Table`]), `limit` of
    /// them starting after the first `offset`.
    fn scan(&self, table: Table, offset: u64, limit: usize) -> StoreResult<Vec<Row>>;
    /// Writes one row of any table, exactly as the table's own `put_*`
    /// would.
    fn put_row(&mut self, row: &Row) -> StoreResult<()>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::PRUNING_NODE;

    #[test]
    fn every_row_names_its_own_table() {
        let rows = [
            Row::StoreWide(StoreWide::default()),
            Row::Calibration(Calibration::default()),
            Row::Meta(MetaRow::default()),
            Row::ElementVersion(ElementVersion::default()),
            Row::ElementNode(ElementNode::default()),
            Row::ElementVector(ElementVectorRow::default()),
            Row::Weight(WeightEntry::default()),
            Row::Trigger(TriggerRow::default()),
            Row::Situation(SituationRow::default()),
            Row::Document(DocumentRow::default()),
            Row::Chunk(ChunkRow::default()),
            Row::Word(WordRow::default()),
            Row::Pair(PairRow::default()),
            Row::Session(SessionRow::default()),
            Row::Turn(TurnRow::default()),
            Row::Action(ActionRecord::default()),
            Row::Point(PointRecord::default()),
            Row::Report(ReportRow::default()),
            Row::Round(RoundRow::default()),
            Row::Rest(RestRow::default()),
            Row::Pass(PassRow::default()),
            Row::Occasion(OccasionRecord::default()),
            Row::Exposure(ExposureRecord::default()),
            Row::Command(CommandRecord::default()),
            Row::Request(RequestRecord::default()),
            Row::Scope(ScopeRow::default()),
            Row::Layer(LayerEntry::default()),
            Row::Record(RecordRow::default()),
            Row::ViewWide(ViewWide::default()),
        ];
        let tables: Vec<Table> = rows.iter().map(Row::table).collect();
        assert_eq!(tables, Table::ALL, "one row kind per table, in table order");
    }

    #[test]
    fn r22_1_10_a_row_is_one_line_of_text_that_reads_back_the_same() {
        let weight = Row::Weight(WeightEntry {
            owner: NodeId(7),
            target: PRUNING_NODE,
            weight: -0.105_581_395_348_837_2,
            average: crate::node::MovingAverage {
                avg: 0.082_790_697_674_418_6,
                n: 2,
                passed: false,
            },
        });
        let line = serde_json::to_string(&weight).unwrap();
        assert!(!line.contains('\n'));
        assert!(line.starts_with(r#"{"weight":{"#), "{line}");
        let back: Row = serde_json::from_str(&line).unwrap();
        assert_eq!(back, weight);
        // Bit for bit, not only equal.
        if let (Row::Weight(a), Row::Weight(b)) = (&back, &weight) {
            assert_eq!(a.weight.to_bits(), b.weight.to_bits());
            assert_eq!(a.average.avg.to_bits(), b.average.avg.to_bits());
        }
        for row in [
            Row::ElementNode(ElementNode::default()),
            Row::Occasion(OccasionRecord::default()),
            Row::Turn(TurnRow::default()),
        ] {
            let line = serde_json::to_string(&row).unwrap();
            assert!(!line.contains('\n'));
            assert_eq!(serde_json::from_str::<Row>(&line).unwrap(), row);
        }
    }
}
