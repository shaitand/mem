// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The tables of the in-memory store and one transaction over them
//! (SPEC.md section 22.1).
//!
//! Each kind of row has a table keyed as `mem_types::Table` says. Beside
//! them are tables that only serve lookups by something other than the key
//! (rows of the relationship table by target node, section 22.1, rule 11;
//! occasions by turn; a trigger by its type and pattern; and so on). They
//! are written by the same `put_*` and `delete_*` that write the rows, in
//! the same transaction, so they commit or are discarded together.

use crate::MemStore;
use crate::shelf::{Merged, Overlay, Shelf};
use mem_types::{
    ActionRecord, AttentionReport, Calibration, ChunkId, ChunkRow, CommandId, CommandRecord, DocId,
    DocumentRow, ElementId, ElementNode, ElementVectorRow, ElementVersion, ExposureId,
    ExposureRecord, Holder, IdKind, MeaningVector, MetaRow, NodeId, NodeKind, OccasionId,
    OccasionRecord, PRUNING_NODE, PairRow, PassId, PassRow, PointId, PointRecord, ReportOwner,
    ReportRow, RequestId, RequestRecord, RestRow, RoundId, RoundNo, RoundRow, Row, SessionId,
    SessionRow, SituationRow, StoreError, StoreResult, StoreWide, Table, TriggerRow, TriggerSpec,
    TriggerType, TurnNo, TurnRow, Txn, WeightEntry, WordKind, WordRow,
};
use mem_types::{LayerEntry, RecordRow, ScopeId, ScopeRow, ViewWide};

macro_rules! tables {
    ($( $(#[$doc:meta])* $name:ident : $key:ty => $value:ty ; )*) => {
        /// The committed rows of every table.
        #[derive(Default)]
        pub(crate) struct Committed {
            $( $(#[$doc])* $name: Shelf<$key, $value>, )*
        }

        /// One transaction's view of every table.
        #[derive(Default)]
        pub(crate) struct Working {
            $( $name: Overlay<$key, $value>, )*
        }

        impl Committed {
            /// The view a transaction begins with.
            pub(crate) fn working(&self) -> Working {
                Working { $( $name: self.$name.overlay(), )* }
            }

            /// Whether a commit after `since` wrote a row `working` wrote.
            fn conflicts_with(&self, working: &Working, since: u64) -> bool {
                $( self.$name.conflicts_with(&working.$name, since) || )* false
            }

            /// Makes the transaction's changes the committed rows.
            fn apply(&mut self, working: Working, stamp: u64) {
                $( self.$name.apply(working.$name, stamp); )*
            }

            /// Forgets every stamp; right only when no transaction is open.
            fn forget_stamps(&mut self) {
                $( self.$name.forget_stamps(); )*
            }
        }
    };
}

tables! {
    // The rows of `mem_types::Table`, keyed as it says.
    store_wide: () => StoreWide;
    calibration: () => Calibration;
    meta: String => String;
    versions: ElementId => ElementVersion;
    nodes: NodeId => ElementNode;
    vectors: NodeId => MeaningVector;
    /// Keyed by `(owner, target)`.
    weights: (NodeId, NodeId) => WeightEntry;
    triggers: NodeId => TriggerRow;
    situations: NodeId => SituationRow;
    documents: DocId => DocumentRow;
    chunks: ChunkId => ChunkRow;
    words: (WordKind, String, Holder) => ();
    /// Keyed by `(a, b)` with `a` the lower node.
    pairs: (NodeId, NodeId) => PairRow;
    sessions: SessionId => SessionRow;
    turns: TurnNo => TurnRow;
    actions: (TurnNo, u32) => ActionRecord;
    points: PointId => PointRecord;
    reports: ReportOwner => AttentionReport;
    rounds: RoundId => RoundRow;
    rests: (SessionId, NodeId) => RestRow;
    passes: PassId => PassRow;
    occasions: OccasionId => OccasionRecord;
    exposures: ExposureId => ExposureRecord;
    commands: CommandId => CommandRecord;
    requests: RequestId => RequestRecord;
    scopes: ScopeId => ScopeRow;
    /// Keyed by `(owner, scope, target)`.
    layers: (NodeId, ScopeId, NodeId) => f64;
    /// Keyed by `(node, scope)`.
    records: (NodeId, ScopeId) => RecordRow;
    view_wides: ScopeId => ViewWide;

    // Lookups by something other than the key.
    /// `(target, owner)`: section 22.1, rule 11.
    weights_by_target: (NodeId, NodeId) => ();
    versions_by_node: (NodeId, ElementId) => ();
    trigger_by_spec: TriggerSpec => NodeId;
    document_by_path: String => DocId;
    /// `(document, number in the document, chunk)`.
    chunks_by_document: (DocId, u32, ChunkId) => ();
    words_by_holder: (Holder, WordKind, String) => ();
    /// `(node, the other node of the pair)`, both ways round.
    pairs_by_node: (NodeId, NodeId) => ();
    open_turns: TurnNo => ();
    points_by_turn: (TurnNo, PointId) => ();
    round_by_number: RoundNo => RoundId;
    open_passes: PassId => ();
    occasions_by_turn: (TurnNo, OccasionId) => ();
    occasions_by_pass: (PassId, OccasionId) => ();
    occasions_by_node: (NodeId, OccasionId) => ();
    exposures_by_turn: (TurnNo, ExposureId) => ();
    commands_by_turn: (TurnNo, CommandId) => ();
    commands_by_pass: (PassId, CommandId) => ();
    scope_by_name: String => ScopeId;
    /// `(target, scope, owner)`.
    layers_by_target: (NodeId, ScopeId, NodeId) => ();
}

impl Committed {
    /// The greatest stored id of a kind, if any is stored.
    pub(crate) fn greatest_id(&self, kind: IdKind) -> Option<u64> {
        match kind {
            IdKind::Node => [
                self.nodes.last_key().map(|k| k.0),
                self.triggers.last_key().map(|k| k.0),
                self.situations.last_key().map(|k| k.0),
            ]
            .into_iter()
            .flatten()
            .max(),
            IdKind::Element => self.versions.last_key().map(|k| k.0),
            IdKind::Chunk => self.chunks.last_key().map(|k| k.0),
            IdKind::Document => self.documents.last_key().map(|k| k.0),
            IdKind::Turn => self.turns.last_key().map(|k| k.0),
            IdKind::Round => self.rounds.last_key().map(|k| k.0),
            IdKind::Point => self.points.last_key().map(|k| k.0),
            IdKind::Occasion => self.occasions.last_key().map(|k| k.0),
            IdKind::Pass => self.passes.last_key().map(|k| k.0),
            IdKind::Exposure => self.exposures.last_key().map(|k| k.0),
            IdKind::Command => self.commands.last_key().map(|k| k.0),
        }
    }
}

/// The two ends of the keys `(first, anything)`.
fn span<A: Copy, B: From<u64>>(first: A) -> std::ops::RangeInclusive<(A, B)> {
    (first, B::from(0))..=(first, B::from(u64::MAX))
}

/// The key of a pair: the lower node first.
fn pair_key(a: NodeId, b: NodeId) -> (NodeId, NodeId) {
    if a <= b { (a, b) } else { (b, a) }
}

/// The rows of a merged range, copied out, at most `limit` of them.
fn copied<K: Ord, V: Clone>(rows: Merged<'_, K, V>, limit: usize) -> Vec<V> {
    rows.take(limit).map(|(_, value)| value.clone()).collect()
}

impl Working {
    fn unindex_occasion(&mut self, old: &OccasionRecord) {
        if let Some(turn) = old.turn {
            self.occasions_by_turn.delete(&(turn, old.id));
        }
        if let Some(pass) = old.pass {
            self.occasions_by_pass.delete(&(pass, old.id));
        }
        self.occasions_by_node.delete(&(old.node, old.id));
    }

    fn index_occasion(&mut self, row: &OccasionRecord) {
        if let Some(turn) = row.turn {
            self.occasions_by_turn.put((turn, row.id), ());
        }
        if let Some(pass) = row.pass {
            self.occasions_by_pass.put((pass, row.id), ());
        }
        self.occasions_by_node.put((row.node, row.id), ());
    }

    fn unindex_command(&mut self, old: &CommandRecord) {
        if let Some(turn) = old.turn {
            self.commands_by_turn.delete(&(turn, old.id));
        }
        if let Some(pass) = old.pass {
            self.commands_by_pass.delete(&(pass, old.id));
        }
    }

    fn occasions_at<P: Copy>(
        &self,
        index: &Overlay<(P, OccasionId), ()>,
        place: P,
    ) -> Vec<OccasionRecord>
    where
        (P, OccasionId): Ord + Clone,
    {
        index
            .range(span::<P, OccasionId>(place))
            .filter_map(|((_, id), ())| self.occasions.get(id).cloned())
            .collect()
    }

    fn commands_at<P: Copy>(
        &self,
        index: &Overlay<(P, CommandId), ()>,
        place: P,
    ) -> Vec<CommandRecord>
    where
        (P, CommandId): Ord + Clone,
    {
        index
            .range(span::<P, CommandId>(place))
            .filter_map(|((_, id), ())| self.commands.get(id).cloned())
            .collect()
    }
}

/// One transaction on a [`MemStore`].
pub(crate) struct MemTxn<'a> {
    store: &'a MemStore,
    /// The stamp of the last commit when this transaction began.
    since: u64,
    w: Working,
}

impl<'a> MemTxn<'a> {
    pub(crate) fn new(store: &'a MemStore, since: u64, w: Working) -> Self {
        MemTxn { store, since, w }
    }
}

impl Drop for MemTxn<'_> {
    /// Leaving a transaction, however it ends: it is no longer open, and
    /// once none is open the stamps of past commits are no longer needed.
    fn drop(&mut self) {
        let mut inner = self.store.lock();
        inner.open = inner.open.saturating_sub(1);
        if inner.open == 0 {
            inner.tables.forget_stamps();
        }
    }
}

impl Txn for MemTxn<'_> {
    fn commit(mut self: Box<Self>) -> StoreResult<()> {
        let working = std::mem::take(&mut self.w);
        let result = {
            let mut inner = self.store.lock();
            if inner.tables.conflicts_with(&working, self.since) {
                Err(StoreError::Conflict)
            } else {
                inner.stamp += 1;
                let stamp = inner.stamp;
                inner.tables.apply(working, stamp);
                inner.raise_counters();
                Ok(())
            }
        };
        // The lock is released before `self` is dropped, which takes it
        // again to mark the transaction closed.
        drop(self);
        result
    }

    fn roll_back(self: Box<Self>) -> StoreResult<()> {
        // Dropping the transaction discards everything it wrote.
        Ok(())
    }

    // ----- store-wide values -----

    fn store_wide(&self) -> StoreResult<Option<StoreWide>> {
        Ok(self.w.store_wide.get(&()).cloned())
    }

    fn put_store_wide(&mut self, row: &StoreWide) -> StoreResult<()> {
        self.w.store_wide.put((), row.clone());
        Ok(())
    }

    fn calibration(&self) -> StoreResult<Option<Calibration>> {
        Ok(self.w.calibration.get(&()).cloned())
    }

    fn put_calibration(&mut self, row: &Calibration) -> StoreResult<()> {
        self.w.calibration.put((), row.clone());
        Ok(())
    }

    fn meta(&self, key: &str) -> StoreResult<Option<String>> {
        Ok(self.w.meta.get(&key.to_owned()).cloned())
    }

    fn put_meta(&mut self, key: &str, value: &str) -> StoreResult<()> {
        self.w.meta.put(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete_meta(&mut self, key: &str) -> StoreResult<()> {
        self.w.meta.delete(&key.to_owned());
        Ok(())
    }

    // ----- nodes -----

    fn node_kind(&self, node: NodeId) -> StoreResult<Option<NodeKind>> {
        Ok(if node == PRUNING_NODE {
            Some(NodeKind::Pruning)
        } else if self.w.nodes.get(&node).is_some() {
            Some(NodeKind::Element)
        } else if self.w.triggers.get(&node).is_some() {
            Some(NodeKind::Trigger)
        } else if self.w.situations.get(&node).is_some() {
            Some(NodeKind::Situation)
        } else {
            None
        })
    }

    // ----- elements -----

    fn element_version(&self, id: ElementId) -> StoreResult<Option<ElementVersion>> {
        Ok(self.w.versions.get(&id).cloned())
    }

    fn element_versions_of(&self, node: NodeId) -> StoreResult<Vec<ElementVersion>> {
        Ok(self
            .w
            .versions_by_node
            .range(span::<NodeId, ElementId>(node))
            .filter_map(|((_, id), ())| self.w.versions.get(id).cloned())
            .collect())
    }

    fn put_element_version(&mut self, row: &ElementVersion) -> StoreResult<()> {
        if let Some(old_node) = self.w.versions.get(&row.id).map(|old| old.node) {
            self.w.versions_by_node.delete(&(old_node, row.id));
        }
        self.w.versions_by_node.put((row.node, row.id), ());
        self.w.versions.put(row.id, row.clone());
        Ok(())
    }

    fn delete_element_version(&mut self, id: ElementId) -> StoreResult<()> {
        if let Some(old_node) = self.w.versions.get(&id).map(|old| old.node) {
            self.w.versions_by_node.delete(&(old_node, id));
            self.w.versions.delete(&id);
        }
        Ok(())
    }

    fn element_node(&self, node: NodeId) -> StoreResult<Option<ElementNode>> {
        Ok(self.w.nodes.get(&node).cloned())
    }

    fn element_nodes(&self, after: Option<NodeId>, limit: usize) -> StoreResult<Vec<ElementNode>> {
        Ok(copied(self.w.nodes.after(after.as_ref()), limit))
    }

    fn put_element_node(&mut self, row: &ElementNode) -> StoreResult<()> {
        self.w.nodes.put(row.node, row.clone());
        Ok(())
    }

    fn delete_element_node(&mut self, node: NodeId) -> StoreResult<()> {
        self.w.nodes.delete(&node);
        Ok(())
    }

    fn element_vector(&self, node: NodeId) -> StoreResult<Option<MeaningVector>> {
        Ok(self.w.vectors.get(&node).cloned())
    }

    fn element_vectors(
        &self,
        after: Option<NodeId>,
        limit: usize,
    ) -> StoreResult<Vec<ElementVectorRow>> {
        Ok(self
            .w
            .vectors
            .after(after.as_ref())
            .take(limit)
            .map(|(node, vector)| ElementVectorRow {
                node: *node,
                vector: vector.clone(),
            })
            .collect())
    }

    fn put_element_vector(&mut self, node: NodeId, vector: &MeaningVector) -> StoreResult<()> {
        self.w.vectors.put(node, vector.clone());
        Ok(())
    }

    fn delete_element_vector(&mut self, node: NodeId) -> StoreResult<()> {
        self.w.vectors.delete(&node);
        Ok(())
    }

    // ----- relationship vectors -----

    fn weight(&self, owner: NodeId, target: NodeId) -> StoreResult<Option<WeightEntry>> {
        Ok(self.w.weights.get(&(owner, target)).copied())
    }

    fn row(&self, owner: NodeId) -> StoreResult<Vec<WeightEntry>> {
        Ok(copied(
            self.w.weights.range(span::<NodeId, NodeId>(owner)),
            usize::MAX,
        ))
    }

    fn weights_to(&self, target: NodeId) -> StoreResult<Vec<WeightEntry>> {
        Ok(self
            .w
            .weights_by_target
            .range(span::<NodeId, NodeId>(target))
            .filter_map(|((target, owner), ())| self.w.weights.get(&(*owner, *target)).copied())
            .collect())
    }

    fn put_weight(&mut self, entry: &WeightEntry) -> StoreResult<()> {
        self.w.weights.put((entry.owner, entry.target), *entry);
        self.w
            .weights_by_target
            .put((entry.target, entry.owner), ());
        Ok(())
    }

    fn delete_row(&mut self, owner: NodeId) -> StoreResult<()> {
        let targets: Vec<NodeId> = self
            .w
            .weights
            .range(span::<NodeId, NodeId>(owner))
            .map(|((_, target), _)| *target)
            .collect();
        for target in targets {
            self.w.weights.delete(&(owner, target));
            self.w.weights_by_target.delete(&(target, owner));
        }
        Ok(())
    }

    // ----- triggers -----

    fn trigger(&self, node: NodeId) -> StoreResult<Option<TriggerRow>> {
        Ok(self.w.triggers.get(&node).cloned())
    }

    fn trigger_by_spec(&self, spec: &TriggerSpec) -> StoreResult<Option<TriggerRow>> {
        Ok(self
            .w
            .trigger_by_spec
            .get(spec)
            .and_then(|node| self.w.triggers.get(node))
            .cloned())
    }

    fn triggers(&self, of_type: Option<TriggerType>) -> StoreResult<Vec<TriggerRow>> {
        Ok(self
            .w
            .triggers
            .iter()
            .filter(|(_, row)| of_type.is_none_or(|t| row.spec.trigger_type() == t))
            .map(|(_, row)| row.clone())
            .collect())
    }

    fn put_trigger(&mut self, row: &TriggerRow) -> StoreResult<()> {
        if let Some(holder) = self.w.trigger_by_spec.get(&row.spec)
            && *holder != row.node
        {
            return Err(StoreError::Constraint(format!(
                "trigger {:?} is already node {}",
                row.spec, holder.0
            )));
        }
        if let Some(old) = self.w.triggers.get(&row.node).cloned()
            && old.spec != row.spec
        {
            self.w.trigger_by_spec.delete(&old.spec);
        }
        self.w.trigger_by_spec.put(row.spec.clone(), row.node);
        self.w.triggers.put(row.node, row.clone());
        Ok(())
    }

    // ----- situations -----

    fn situation(&self, id: NodeId) -> StoreResult<Option<SituationRow>> {
        Ok(self.w.situations.get(&id).cloned())
    }

    fn situations(&self, after: Option<NodeId>, limit: usize) -> StoreResult<Vec<SituationRow>> {
        Ok(copied(self.w.situations.after(after.as_ref()), limit))
    }

    fn put_situation(&mut self, row: &SituationRow) -> StoreResult<()> {
        self.w.situations.put(row.id, row.clone());
        Ok(())
    }

    // ----- documents and reference chunks -----

    fn document(&self, id: DocId) -> StoreResult<Option<DocumentRow>> {
        Ok(self.w.documents.get(&id).cloned())
    }

    fn document_by_path(&self, path: &str) -> StoreResult<Option<DocumentRow>> {
        Ok(self
            .w
            .document_by_path
            .get(&path.to_owned())
            .and_then(|id| self.w.documents.get(id))
            .cloned())
    }

    fn documents(&self) -> StoreResult<Vec<DocumentRow>> {
        Ok(copied(self.w.documents.iter(), usize::MAX))
    }

    fn put_document(&mut self, row: &DocumentRow) -> StoreResult<()> {
        if let Some(holder) = self.w.document_by_path.get(&row.path)
            && *holder != row.id
        {
            return Err(StoreError::Constraint(format!(
                "the path {:?} is already document {}",
                row.path, holder.0
            )));
        }
        if let Some(old) = self.w.documents.get(&row.id).cloned()
            && old.path != row.path
        {
            self.w.document_by_path.delete(&old.path);
        }
        self.w.document_by_path.put(row.path.clone(), row.id);
        self.w.documents.put(row.id, row.clone());
        Ok(())
    }

    fn delete_document(&mut self, id: DocId) -> StoreResult<()> {
        if let Some(old) = self.w.documents.get(&id).cloned() {
            self.w.document_by_path.delete(&old.path);
            self.w.documents.delete(&id);
        }
        Ok(())
    }

    fn chunk(&self, id: ChunkId) -> StoreResult<Option<ChunkRow>> {
        Ok(self.w.chunks.get(&id).cloned())
    }

    fn chunks_of_document(&self, doc: DocId) -> StoreResult<Vec<ChunkRow>> {
        let from = (doc, 0, ChunkId(0));
        let to = (doc, u32::MAX, ChunkId(u64::MAX));
        Ok(self
            .w
            .chunks_by_document
            .range(from..=to)
            .filter_map(|((_, _, id), ())| self.w.chunks.get(id).cloned())
            .collect())
    }

    fn chunks(&self, after: Option<ChunkId>, limit: usize) -> StoreResult<Vec<ChunkRow>> {
        Ok(copied(self.w.chunks.after(after.as_ref()), limit))
    }

    fn put_chunk(&mut self, row: &ChunkRow) -> StoreResult<()> {
        if let Some((doc, number)) = self.w.chunks.get(&row.id).map(|old| (old.doc, old.number)) {
            self.w.chunks_by_document.delete(&(doc, number, row.id));
        }
        self.w
            .chunks_by_document
            .put((row.doc, row.number, row.id), ());
        self.w.chunks.put(row.id, row.clone());
        Ok(())
    }

    fn delete_chunk(&mut self, id: ChunkId) -> StoreResult<()> {
        if let Some((doc, number)) = self.w.chunks.get(&id).map(|old| (old.doc, old.number)) {
            self.w.chunks_by_document.delete(&(doc, number, id));
            self.w.chunks.delete(&id);
        }
        Ok(())
    }

    // ----- the exact-word index -----

    fn words_of(&self, holder: Holder) -> StoreResult<Vec<WordRow>> {
        let from = (holder, WordKind::Word, String::new());
        Ok(self
            .w
            .words_by_holder
            .range(from..)
            .take_while(|((h, _, _), ())| *h == holder)
            .map(|((_, kind, word), ())| WordRow {
                kind: *kind,
                word: word.clone(),
                holder,
            })
            .collect())
    }

    fn holders_of_word(&self, kind: WordKind, word: &str) -> StoreResult<Vec<Holder>> {
        // `Holder::Element(NodeId(0))` is the least holder there is.
        let from = (kind, word.to_owned(), Holder::Element(NodeId(0)));
        Ok(self
            .w
            .words
            .range(from..)
            .take_while(|((k, w, _), ())| *k == kind && w == word)
            .map(|((_, _, holder), ())| *holder)
            .collect())
    }

    fn put_word(&mut self, row: &WordRow) -> StoreResult<()> {
        self.w
            .words
            .put((row.kind, row.word.clone(), row.holder), ());
        self.w
            .words_by_holder
            .put((row.holder, row.kind, row.word.clone()), ());
        Ok(())
    }

    fn delete_words_of(&mut self, holder: Holder) -> StoreResult<()> {
        for row in self.words_of(holder)? {
            self.w
                .words_by_holder
                .delete(&(holder, row.kind, row.word.clone()));
            self.w.words.delete(&(row.kind, row.word, holder));
        }
        Ok(())
    }

    // ----- pairs -----

    fn pair(&self, a: NodeId, b: NodeId) -> StoreResult<Option<PairRow>> {
        Ok(self.w.pairs.get(&pair_key(a, b)).copied())
    }

    fn pairs_of(&self, node: NodeId) -> StoreResult<Vec<PairRow>> {
        Ok(self
            .w
            .pairs_by_node
            .range(span::<NodeId, NodeId>(node))
            .filter_map(|((node, other), ())| self.w.pairs.get(&pair_key(*node, *other)).copied())
            .collect())
    }

    fn pairs(&self) -> StoreResult<Vec<PairRow>> {
        Ok(copied(self.w.pairs.iter(), usize::MAX))
    }

    fn put_pair(&mut self, row: &PairRow) -> StoreResult<()> {
        let (a, b) = pair_key(row.a, row.b);
        self.w.pairs.put((a, b), PairRow { a, b, ..*row });
        self.w.pairs_by_node.put((a, b), ());
        self.w.pairs_by_node.put((b, a), ());
        Ok(())
    }

    fn delete_pair(&mut self, a: NodeId, b: NodeId) -> StoreResult<()> {
        let (a, b) = pair_key(a, b);
        self.w.pairs.delete(&(a, b));
        self.w.pairs_by_node.delete(&(a, b));
        self.w.pairs_by_node.delete(&(b, a));
        Ok(())
    }

    // ----- sessions, turns and rounds -----

    fn session(&self, id: &SessionId) -> StoreResult<Option<SessionRow>> {
        Ok(self.w.sessions.get(id).cloned())
    }

    fn sessions(&self) -> StoreResult<Vec<SessionRow>> {
        Ok(copied(self.w.sessions.iter(), usize::MAX))
    }

    fn put_session(&mut self, row: &SessionRow) -> StoreResult<()> {
        self.w.sessions.put(row.id.clone(), row.clone());
        Ok(())
    }

    fn turn(&self, number: TurnNo) -> StoreResult<Option<TurnRow>> {
        Ok(self.w.turns.get(&number).cloned())
    }

    fn open_turns(&self) -> StoreResult<Vec<TurnRow>> {
        Ok(self
            .w
            .open_turns
            .iter()
            .filter_map(|(number, ())| self.w.turns.get(number).cloned())
            .collect())
    }

    fn put_turn(&mut self, row: &TurnRow) -> StoreResult<()> {
        if row.open {
            self.w.open_turns.put(row.number, ());
        } else {
            self.w.open_turns.delete(&row.number);
        }
        self.w.turns.put(row.number, row.clone());
        Ok(())
    }

    fn actions_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<ActionRecord>> {
        Ok(copied(
            self.w.actions.range((turn, 0)..=(turn, u32::MAX)),
            usize::MAX,
        ))
    }

    fn put_action(&mut self, row: &ActionRecord) -> StoreResult<()> {
        self.w.actions.put((row.turn, row.index), row.clone());
        Ok(())
    }

    fn point(&self, id: PointId) -> StoreResult<Option<PointRecord>> {
        Ok(self.w.points.get(&id).cloned())
    }

    fn points_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<PointRecord>> {
        Ok(self
            .w
            .points_by_turn
            .range(span::<TurnNo, PointId>(turn))
            .filter_map(|((_, id), ())| self.w.points.get(id).cloned())
            .collect())
    }

    fn put_point(&mut self, row: &PointRecord) -> StoreResult<()> {
        if let Some(old_turn) = self.w.points.get(&row.id).map(|old| old.turn) {
            self.w.points_by_turn.delete(&(old_turn, row.id));
        }
        self.w.points_by_turn.put((row.turn, row.id), ());
        self.w.points.put(row.id, row.clone());
        Ok(())
    }

    fn report(&self, owner: ReportOwner) -> StoreResult<Option<AttentionReport>> {
        Ok(self.w.reports.get(&owner).cloned())
    }

    fn put_report(&mut self, owner: ReportOwner, report: &AttentionReport) -> StoreResult<()> {
        self.w.reports.put(owner, report.clone());
        Ok(())
    }

    fn round(&self, id: RoundId) -> StoreResult<Option<RoundRow>> {
        Ok(self.w.rounds.get(&id).cloned())
    }

    fn round_by_number(&self, number: RoundNo) -> StoreResult<Option<RoundRow>> {
        Ok(self
            .w
            .round_by_number
            .get(&number)
            .and_then(|id| self.w.rounds.get(id))
            .cloned())
    }

    fn put_round(&mut self, row: &RoundRow) -> StoreResult<()> {
        if let Some(number) = row.number
            && let Some(holder) = self.w.round_by_number.get(&number)
            && *holder != row.id
        {
            return Err(StoreError::Constraint(format!(
                "round number {} is already round record {}",
                number.0, holder.0
            )));
        }
        if let Some(old_number) = self.w.rounds.get(&row.id).and_then(|old| old.number)
            && Some(old_number) != row.number
        {
            self.w.round_by_number.delete(&old_number);
        }
        if let Some(number) = row.number {
            self.w.round_by_number.put(number, row.id);
        }
        self.w.rounds.put(row.id, row.clone());
        Ok(())
    }

    // ----- rests and passes -----

    fn rest(&self, node: NodeId, session: &SessionId) -> StoreResult<Option<RestRow>> {
        Ok(self.w.rests.get(&(session.clone(), node)).cloned())
    }

    fn rests_of_session(&self, session: &SessionId) -> StoreResult<Vec<RestRow>> {
        let from = (session.clone(), NodeId(0));
        Ok(self
            .w
            .rests
            .range(from..)
            .take_while(|((s, _), _)| s == session)
            .map(|(_, row)| row.clone())
            .collect())
    }

    fn put_rest(&mut self, row: &RestRow) -> StoreResult<()> {
        self.w
            .rests
            .put((row.session.clone(), row.node), row.clone());
        Ok(())
    }

    fn delete_rest(&mut self, node: NodeId, session: &SessionId) -> StoreResult<()> {
        self.w.rests.delete(&(session.clone(), node));
        Ok(())
    }

    fn pass(&self, id: PassId) -> StoreResult<Option<PassRow>> {
        Ok(self.w.passes.get(&id).cloned())
    }

    fn open_pass(&self) -> StoreResult<Option<PassRow>> {
        Ok(self
            .w
            .open_passes
            .iter()
            .find_map(|(id, ())| self.w.passes.get(id).cloned()))
    }

    fn put_pass(&mut self, row: &PassRow) -> StoreResult<()> {
        if row.open {
            self.w.open_passes.put(row.id, ());
        } else {
            self.w.open_passes.delete(&row.id);
        }
        self.w.passes.put(row.id, row.clone());
        Ok(())
    }

    // ----- records -----

    fn occasion(&self, id: OccasionId) -> StoreResult<Option<OccasionRecord>> {
        Ok(self.w.occasions.get(&id).cloned())
    }

    fn occasions_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<OccasionRecord>> {
        Ok(self.w.occasions_at(&self.w.occasions_by_turn, turn))
    }

    fn occasions_of_pass(&self, pass: PassId) -> StoreResult<Vec<OccasionRecord>> {
        Ok(self.w.occasions_at(&self.w.occasions_by_pass, pass))
    }

    fn occasions_of_node(&self, node: NodeId) -> StoreResult<Vec<OccasionRecord>> {
        Ok(self.w.occasions_at(&self.w.occasions_by_node, node))
    }

    fn put_occasion(&mut self, row: &OccasionRecord) -> StoreResult<()> {
        if let Some(old) = self.w.occasions.get(&row.id).cloned() {
            self.w.unindex_occasion(&old);
        }
        self.w.index_occasion(row);
        self.w.occasions.put(row.id, row.clone());
        Ok(())
    }

    fn delete_occasion(&mut self, id: OccasionId) -> StoreResult<()> {
        if let Some(old) = self.w.occasions.get(&id).cloned() {
            self.w.unindex_occasion(&old);
            self.w.occasions.delete(&id);
        }
        Ok(())
    }

    fn exposures_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<ExposureRecord>> {
        Ok(self
            .w
            .exposures_by_turn
            .range(span::<TurnNo, ExposureId>(turn))
            .filter_map(|((_, id), ())| self.w.exposures.get(id).cloned())
            .collect())
    }

    fn put_exposure(&mut self, row: &ExposureRecord) -> StoreResult<()> {
        if let Some(old_turn) = self.w.exposures.get(&row.id).and_then(|old| old.turn) {
            self.w.exposures_by_turn.delete(&(old_turn, row.id));
        }
        if let Some(turn) = row.turn {
            self.w.exposures_by_turn.put((turn, row.id), ());
        }
        self.w.exposures.put(row.id, row.clone());
        Ok(())
    }

    fn commands_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<CommandRecord>> {
        Ok(self.w.commands_at(&self.w.commands_by_turn, turn))
    }

    fn commands_of_pass(&self, pass: PassId) -> StoreResult<Vec<CommandRecord>> {
        Ok(self.w.commands_at(&self.w.commands_by_pass, pass))
    }

    fn put_command(&mut self, row: &CommandRecord) -> StoreResult<()> {
        if let Some(old) = self.w.commands.get(&row.id).cloned() {
            self.w.unindex_command(&old);
        }
        if let Some(turn) = row.turn {
            self.w.commands_by_turn.put((turn, row.id), ());
        }
        if let Some(pass) = row.pass {
            self.w.commands_by_pass.put((pass, row.id), ());
        }
        self.w.commands.put(row.id, row.clone());
        Ok(())
    }

    // ----- asked twice, done once -----

    fn request(&self, id: &RequestId) -> StoreResult<Option<RequestRecord>> {
        Ok(self.w.requests.get(id).cloned())
    }

    fn put_request(&mut self, row: &RequestRecord) -> StoreResult<()> {
        self.w.requests.put(row.id.clone(), row.clone());
        Ok(())
    }

    // ----- scopes -----

    fn scope(&self, id: ScopeId) -> StoreResult<Option<ScopeRow>> {
        Ok(self.w.scopes.get(&id).cloned())
    }

    fn scope_by_name(&self, name: &str) -> StoreResult<Option<ScopeRow>> {
        Ok(self
            .w
            .scope_by_name
            .get(&name.to_owned())
            .and_then(|id| self.w.scopes.get(id))
            .cloned())
    }

    fn scopes(&self) -> StoreResult<Vec<ScopeRow>> {
        Ok(copied(self.w.scopes.iter(), usize::MAX))
    }

    fn put_scope(&mut self, row: &ScopeRow) -> StoreResult<()> {
        if let Some(holder) = self.w.scope_by_name.get(&row.name)
            && *holder != row.id
        {
            return Err(StoreError::Constraint(format!(
                "the scope name {:?} is taken",
                row.name
            )));
        }
        if let Some(old) = self.w.scopes.get(&row.id).cloned()
            && old.name != row.name
        {
            self.w.scope_by_name.delete(&old.name);
        }
        self.w.scope_by_name.put(row.name.clone(), row.id);
        self.w.scopes.put(row.id, row.clone());
        Ok(())
    }

    fn layer(&self, scope: ScopeId, owner: NodeId, target: NodeId) -> StoreResult<Option<f64>> {
        Ok(self.w.layers.get(&(owner, scope, target)).copied())
    }

    fn layer_row(&self, scope: ScopeId, owner: NodeId) -> StoreResult<Vec<LayerEntry>> {
        Ok(self
            .w
            .layers
            .range((owner, scope, NodeId(0))..=(owner, scope, NodeId(u64::MAX)))
            .map(|((owner, scope, target), weight)| LayerEntry {
                scope: *scope,
                owner: *owner,
                target: *target,
                weight: *weight,
            })
            .collect())
    }

    fn layers_of(&self, owner: NodeId) -> StoreResult<Vec<LayerEntry>> {
        Ok(self
            .w
            .layers
            .range((owner, ScopeId(0), NodeId(0))..=(owner, ScopeId(u64::MAX), NodeId(u64::MAX)))
            .map(|((owner, scope, target), weight)| LayerEntry {
                scope: *scope,
                owner: *owner,
                target: *target,
                weight: *weight,
            })
            .collect())
    }

    fn layers_to(&self, target: NodeId) -> StoreResult<Vec<LayerEntry>> {
        Ok(self
            .w
            .layers_by_target
            .range((target, ScopeId(0), NodeId(0))..=(target, ScopeId(u64::MAX), NodeId(u64::MAX)))
            .filter_map(|((target, scope, owner), ())| {
                self.w
                    .layers
                    .get(&(*owner, *scope, *target))
                    .map(|weight| LayerEntry {
                        scope: *scope,
                        owner: *owner,
                        target: *target,
                        weight: *weight,
                    })
            })
            .collect())
    }

    fn put_layer(&mut self, entry: &LayerEntry) -> StoreResult<()> {
        self.w
            .layers
            .put((entry.owner, entry.scope, entry.target), entry.weight);
        self.w
            .layers_by_target
            .put((entry.target, entry.scope, entry.owner), ());
        Ok(())
    }

    fn delete_layers_of(&mut self, owner: NodeId) -> StoreResult<()> {
        let keys: Vec<(NodeId, ScopeId, NodeId)> = self
            .w
            .layers
            .range((owner, ScopeId(0), NodeId(0))..=(owner, ScopeId(u64::MAX), NodeId(u64::MAX)))
            .map(|(key, _)| *key)
            .collect();
        for (owner, scope, target) in keys {
            self.w.layers.delete(&(owner, scope, target));
            self.w.layers_by_target.delete(&(target, scope, owner));
        }
        Ok(())
    }

    fn record(&self, scope: ScopeId, node: NodeId) -> StoreResult<Option<RecordRow>> {
        Ok(self.w.records.get(&(node, scope)).cloned())
    }

    fn records_of(&self, node: NodeId) -> StoreResult<Vec<RecordRow>> {
        Ok(copied(
            self.w.records.range(span::<NodeId, ScopeId>(node)),
            usize::MAX,
        ))
    }

    fn put_record(&mut self, row: &RecordRow) -> StoreResult<()> {
        self.w.records.put((row.node, row.scope), row.clone());
        Ok(())
    }

    fn delete_records_of(&mut self, node: NodeId) -> StoreResult<()> {
        let keys: Vec<(NodeId, ScopeId)> = self
            .w
            .records
            .range(span::<NodeId, ScopeId>(node))
            .map(|(key, _)| *key)
            .collect();
        for key in keys {
            self.w.records.delete(&key);
        }
        Ok(())
    }

    fn view_wide(&self, seat: ScopeId) -> StoreResult<Option<ViewWide>> {
        Ok(self.w.view_wides.get(&seat).cloned())
    }

    fn view_wides(&self) -> StoreResult<Vec<ViewWide>> {
        Ok(copied(self.w.view_wides.iter(), usize::MAX))
    }

    fn put_view_wide(&mut self, row: &ViewWide) -> StoreResult<()> {
        self.w.view_wides.put(row.seat, row.clone());
        Ok(())
    }

    fn unviewed(&self) -> &dyn Txn {
        self
    }

    fn unviewed_mut(&mut self) -> &mut dyn Txn {
        self
    }

    // ----- whole tables -----

    fn count(&self, table: Table) -> StoreResult<u64> {
        let rows = match table {
            Table::StoreWide => self.w.store_wide.iter().count(),
            Table::Calibration => self.w.calibration.iter().count(),
            Table::Meta => self.w.meta.iter().count(),
            Table::ElementVersion => self.w.versions.iter().count(),
            Table::ElementNode => self.w.nodes.iter().count(),
            Table::ElementVector => self.w.vectors.iter().count(),
            Table::Weight => self.w.weights.iter().count(),
            Table::Trigger => self.w.triggers.iter().count(),
            Table::Situation => self.w.situations.iter().count(),
            Table::Document => self.w.documents.iter().count(),
            Table::Chunk => self.w.chunks.iter().count(),
            Table::Word => self.w.words.iter().count(),
            Table::Pair => self.w.pairs.iter().count(),
            Table::Session => self.w.sessions.iter().count(),
            Table::Turn => self.w.turns.iter().count(),
            Table::Action => self.w.actions.iter().count(),
            Table::Point => self.w.points.iter().count(),
            Table::Report => self.w.reports.iter().count(),
            Table::Round => self.w.rounds.iter().count(),
            Table::Rest => self.w.rests.iter().count(),
            Table::Pass => self.w.passes.iter().count(),
            Table::Occasion => self.w.occasions.iter().count(),
            Table::Exposure => self.w.exposures.iter().count(),
            Table::Command => self.w.commands.iter().count(),
            Table::Request => self.w.requests.iter().count(),
            Table::Scope => self.w.scopes.iter().count(),
            Table::Layer => self.w.layers.iter().count(),
            Table::Record => self.w.records.iter().count(),
            Table::ViewWide => self.w.view_wides.iter().count(),
        };
        // A count of rows held in memory always fits.
        Ok(u64::try_from(rows).unwrap_or(u64::MAX))
    }

    fn scan(&self, table: Table, offset: u64, limit: usize) -> StoreResult<Vec<Row>> {
        let skip = usize::try_from(offset).unwrap_or(usize::MAX);
        fn page<K: Ord, V, F>(rows: Merged<'_, K, V>, skip: usize, limit: usize, f: F) -> Vec<Row>
        where
            F: Fn(&K, &V) -> Row,
        {
            rows.skip(skip).take(limit).map(|(k, v)| f(k, v)).collect()
        }
        let w = &self.w;
        Ok(match table {
            Table::StoreWide => page(w.store_wide.iter(), skip, limit, |_, v| {
                Row::StoreWide(v.clone())
            }),
            Table::Calibration => page(w.calibration.iter(), skip, limit, |_, v| {
                Row::Calibration(v.clone())
            }),
            Table::Meta => page(w.meta.iter(), skip, limit, |k, v| {
                Row::Meta(MetaRow {
                    key: k.clone(),
                    value: v.clone(),
                })
            }),
            Table::ElementVersion => page(w.versions.iter(), skip, limit, |_, v| {
                Row::ElementVersion(v.clone())
            }),
            Table::ElementNode => page(w.nodes.iter(), skip, limit, |_, v| {
                Row::ElementNode(v.clone())
            }),
            Table::ElementVector => page(w.vectors.iter(), skip, limit, |k, v| {
                Row::ElementVector(ElementVectorRow {
                    node: *k,
                    vector: v.clone(),
                })
            }),
            Table::Weight => page(w.weights.iter(), skip, limit, |_, v| Row::Weight(*v)),
            Table::Trigger => page(w.triggers.iter(), skip, limit, |_, v| {
                Row::Trigger(v.clone())
            }),
            Table::Situation => page(w.situations.iter(), skip, limit, |_, v| {
                Row::Situation(v.clone())
            }),
            Table::Document => page(w.documents.iter(), skip, limit, |_, v| {
                Row::Document(v.clone())
            }),
            Table::Chunk => page(w.chunks.iter(), skip, limit, |_, v| Row::Chunk(v.clone())),
            Table::Word => page(w.words.iter(), skip, limit, |(kind, word, holder), ()| {
                Row::Word(WordRow {
                    kind: *kind,
                    word: word.clone(),
                    holder: *holder,
                })
            }),
            Table::Pair => page(w.pairs.iter(), skip, limit, |_, v| Row::Pair(*v)),
            Table::Session => page(w.sessions.iter(), skip, limit, |_, v| {
                Row::Session(v.clone())
            }),
            Table::Turn => page(w.turns.iter(), skip, limit, |_, v| Row::Turn(v.clone())),
            Table::Action => page(w.actions.iter(), skip, limit, |_, v| Row::Action(v.clone())),
            Table::Point => page(w.points.iter(), skip, limit, |_, v| Row::Point(v.clone())),
            Table::Report => page(w.reports.iter(), skip, limit, |k, v| {
                Row::Report(ReportRow {
                    owner: *k,
                    report: v.clone(),
                })
            }),
            Table::Round => page(w.rounds.iter(), skip, limit, |_, v| Row::Round(v.clone())),
            Table::Rest => page(w.rests.iter(), skip, limit, |_, v| Row::Rest(v.clone())),
            Table::Pass => page(w.passes.iter(), skip, limit, |_, v| Row::Pass(v.clone())),
            Table::Occasion => page(w.occasions.iter(), skip, limit, |_, v| {
                Row::Occasion(v.clone())
            }),
            Table::Exposure => page(w.exposures.iter(), skip, limit, |_, v| {
                Row::Exposure(v.clone())
            }),
            Table::Command => page(w.commands.iter(), skip, limit, |_, v| {
                Row::Command(v.clone())
            }),
            Table::Request => page(w.requests.iter(), skip, limit, |_, v| {
                Row::Request(v.clone())
            }),
            Table::Scope => page(w.scopes.iter(), skip, limit, |_, v| Row::Scope(v.clone())),
            Table::Layer => page(w.layers.iter(), skip, limit, |k, v| {
                Row::Layer(LayerEntry {
                    owner: k.0,
                    scope: k.1,
                    target: k.2,
                    weight: *v,
                })
            }),
            Table::Record => page(w.records.iter(), skip, limit, |_, v| Row::Record(v.clone())),
            Table::ViewWide => page(w.view_wides.iter(), skip, limit, |_, v| {
                Row::ViewWide(v.clone())
            }),
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    use mem_types::Store;

    #[test]
    fn stamps_are_forgotten_once_no_transaction_is_open() {
        let store = MemStore::new();
        let mut a = store.begin().unwrap();
        let b = store.begin().unwrap();
        a.put_meta("k", "v").unwrap();
        a.commit().unwrap();
        // `b` is still open, so the stamp of that commit is still needed.
        assert_eq!(store.lock().tables.meta.stamps_held(), 1);
        assert_eq!(store.open_transactions(), 1);
        b.roll_back().unwrap();
        assert_eq!(store.lock().tables.meta.stamps_held(), 0);
        assert_eq!(store.open_transactions(), 0);
    }

    #[test]
    fn a_transaction_dropped_without_commit_is_no_longer_open() {
        let store = MemStore::new();
        {
            let mut t = store.begin().unwrap();
            t.put_meta("k", "v").unwrap();
            assert_eq!(store.open_transactions(), 1);
        }
        assert_eq!(store.open_transactions(), 0);
        assert_eq!(store.begin().unwrap().meta("k").unwrap(), None);
    }
}
