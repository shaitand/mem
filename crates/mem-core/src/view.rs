// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! A transaction read through the view of a seat (SPEC.md sections 31.3 to
//! 31.5).
//!
//! [`ViewTxn`] wraps the transaction of a backend and answers as the
//! storage interface does, so that every rule of sections 8 to 17 reads
//! what its session's view holds without knowing that scopes exist:
//!
//! - an element whose scope the seat does not load is not there;
//! - an entry of a relationship vector is its effective value: the sum over
//!   the loaded scopes that see the element, plus what near siblings lend,
//!   plus the same entry of the element it shadows;
//! - the fields of the view come from the record of the seat, and the
//!   values kept by seat from the seat's own row.
//!
//! Nothing is copied to make a view. Every answer is worked out from the
//! records as they stand at the moment of reading, so a change in a wider
//! scope or in a lending sibling shows at the next read (section 31.12,
//! rule 27).
//!
//! The view of the root seat reads the store as it is kept: the root's
//! record of an element is its row of section 5.3 and its node row of
//! section 5.2. Only what the root does not load is hidden from it.
//!
//! A weight is never written through a view of another seat. Every change
//! to an entry is shared among scopes by [`crate::shared`], which writes
//! to the records underneath.

use crate::scopes::SHADOW_DEPTH;
use mem_types::{
    ActionRecord, AttentionReport, Calibration, ChunkId, ChunkRow, CommandRecord, DocId,
    DocumentRow, ElementId, ElementNode, ElementVectorRow, ElementVersion, ExposureRecord, Holder,
    LayerEntry, MeaningVector, MovingAverage, NodeId, NodeKind, OccasionId, OccasionRecord,
    PRUNING_NODE, PairRow, PassId, PassRow, PointId, PointRecord, RecordRow, ReportOwner,
    RequestId, RequestRecord, RestRow, RoundId, RoundNo, RoundRow, Row, ScopeId, ScopeRow,
    SessionId, SessionRow, SituationRow, StoreError, StoreResult, StoreWide, Table, TriggerRow,
    TriggerSpec, TriggerType, TurnNo, TurnRow, Txn, View, ViewFields, ViewWide, WeightEntry,
    WordKind, WordRow,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// What one scope's record holds of an entry: the root's is the entry of
/// section 5.3, any other scope's is in its layer.
pub fn part(
    raw: &dyn Txn,
    scope: ScopeId,
    owner: NodeId,
    target: NodeId,
) -> StoreResult<Option<f64>> {
    if scope.is_root() {
        Ok(raw.weight(owner, target)?.map(|entry| entry.weight))
    } else {
        raw.layer(scope, owner, target)
    }
}

/// Where the effective value of one entry comes from (sections 31.5 and
/// 33.1).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Terms {
    /// What the record of each loaded scope that sees the element holds, in
    /// order of precedence.
    pub held: Vec<(ScopeId, f64)>,
    /// What each near sibling lends: the sibling, its presence, and the
    /// weight its records hold. The amount lent is the two multiplied.
    pub lent: Vec<(ScopeId, f64, f64)>,
    /// For an element that shadows another: that one, and the effective
    /// value of its same entry.
    pub shadowed: Option<(NodeId, f64)>,
    /// For an entry to an element that shadows another: that one, and the
    /// effective weight the owner holds to it.
    pub through: Option<(NodeId, f64)>,
}

impl Terms {
    /// The effective value; nothing where no record, sibling or shadow
    /// gives the entry.
    pub fn total(&self) -> Option<f64> {
        let mut total: Option<f64> = None;
        let mut add = |value: f64| {
            total = Some(match total {
                Some(sum) => sum + value,
                None => value,
            });
        };
        for (_, value) in &self.held {
            add(*value);
        }
        for (_, presence, value) in &self.lent {
            add(presence * value);
        }
        if let Some((_, value)) = self.shadowed {
            add(value);
        }
        if let Some((_, value)) = self.through {
            add(value);
        }
        total
    }

    /// The largest presence among the siblings that lent, where the entry
    /// is above 0 only through what was lent (section 31.7).
    pub fn lent_only(&self) -> Option<f64> {
        let lent: f64 = self.lent.iter().map(|(_, p, v)| p * v).sum();
        let whole = self.total().unwrap_or(0.0);
        if lent > 0.0 && whole - lent <= 0.0 {
            self.lent
                .iter()
                .filter(|(_, p, v)| p * v > 0.0)
                .map(|(_, p, _)| *p)
                .max_by(f64::total_cmp)
        } else {
            None
        }
    }
}

/// The terms of one entry in a view. `living` is the scope the owner lives
/// in.
pub fn terms(
    raw: &dyn Txn,
    view: &View,
    living: &dyn Fn(NodeId) -> StoreResult<Option<ScopeId>>,
    owner: NodeId,
    target: NodeId,
    depth: usize,
) -> StoreResult<Terms> {
    terms_of(raw, view, living, owner, target, depth, false)
}

/// The terms of one entry. With `own_only`, without what the owner reads
/// through the element it shadows: that part is counted once, by the term
/// `shadowed` of the entry this one is a part of.
fn terms_of(
    raw: &dyn Txn,
    view: &View,
    living: &dyn Fn(NodeId) -> StoreResult<Option<ScopeId>>,
    owner: NodeId,
    target: NodeId,
    depth: usize,
    own_only: bool,
) -> StoreResult<Terms> {
    let mut terms = Terms::default();
    let Some(lives_in) = living(owner)? else {
        return Ok(terms);
    };
    for loaded in view.seeing(lives_in) {
        if let Some(value) = part(raw, loaded.scope, owner, target)? {
            terms.held.push((loaded.scope, value));
        }
    }
    // A sibling lends entries to triggers, situations and other elements:
    // no strength, and nothing toward the pruning node.
    if target != PRUNING_NODE && target != owner {
        for lender in &view.lenders {
            for scope in &lender.scopes {
                if let Some(value) = part(raw, *scope, owner, target)? {
                    terms.lent.push((lender.sibling, lender.presence, value));
                }
            }
        }
    }
    if depth < SHADOW_DEPTH {
        // What the element the owner shadows reads for the same entry,
        // whatever stands in for the target included.
        let shadows = view.shadow_of.get(&owner).filter(|_| !own_only);
        if let Some(of) = shadows {
            let same = if target == owner { *of } else { target };
            if let Some(value) = terms_of(raw, view, living, *of, same, depth + 1, false)?.total() {
                terms.shadowed = Some((*of, value));
            }
        }
        // What the owner's own records hold to the element the target
        // shadows. Where the owner shadows another too, what that one
        // holds there is already in `shadowed`, and is not counted twice.
        if target != owner
            && let Some(of) = view.shadow_of.get(&target)
            && *of != owner
            && let Some(value) = terms_of(
                raw,
                view,
                living,
                owner,
                *of,
                depth + 1,
                own_only || view.shadow_of.contains_key(&owner),
            )?
            .total()
        {
            terms.through = Some((*of, value));
        }
    }
    Ok(terms)
}

/// A transaction as the session of one seat reads it.
pub struct ViewTxn<'t> {
    inner: &'t mut dyn Txn,
    view: View,
    /// Where each element met in this transaction lives.
    lives: RefCell<BTreeMap<NodeId, Option<ScopeId>>>,
}

impl<'t> ViewTxn<'t> {
    /// Wraps a transaction of a backend in the view of a seat.
    pub fn new(inner: &'t mut dyn Txn, view: View) -> Self {
        ViewTxn {
            inner,
            view,
            lives: RefCell::new(BTreeMap::new()),
        }
    }

    fn rooted(&self) -> bool {
        self.view.seat.is_root()
    }

    /// The scope an element lives in; nothing for a node that is no
    /// element.
    fn living(&self, node: NodeId) -> StoreResult<Option<ScopeId>> {
        if let Some(known) = self.lives.borrow().get(&node) {
            return Ok(*known);
        }
        let scope = self.inner.element_node(node)?.map(|row| row.scope);
        self.lives.borrow_mut().insert(node, scope);
        Ok(scope)
    }

    /// The terms of one entry in this view.
    pub fn terms(&self, owner: NodeId, target: NodeId) -> StoreResult<Terms> {
        terms(
            &*self.inner,
            &self.view,
            &|node| self.living(node),
            owner,
            target,
            0,
        )
    }

    fn effective(&self, owner: NodeId, target: NodeId) -> StoreResult<Option<WeightEntry>> {
        Ok(self
            .terms(owner, target)?
            .total()
            .map(|weight| WeightEntry {
                owner,
                target,
                weight,
                average: MovingAverage::default(),
            }))
    }

    /// Whether a record of `scope` can give this view an entry to `target`.
    fn reads(&self, scope: ScopeId, target: NodeId) -> bool {
        self.view.loads(scope)
            || (target != PRUNING_NODE
                && self
                    .view
                    .lenders
                    .iter()
                    .any(|lender| lender.scopes.contains(&scope)))
    }

    /// The node row of a visible element as this view reads it: the fields
    /// of the element from its row, the fields of the view from the record
    /// of the seat.
    fn compose(&self, mut row: ElementNode) -> StoreResult<ElementNode> {
        if self.rooted() {
            return Ok(row);
        }
        let fields = self
            .inner
            .record(self.view.seat, row.node)?
            .map(|record| record.view)
            .unwrap_or_default();
        fields.onto(&mut row);
        Ok(row)
    }

    fn owners_into(
        &self,
        target: NodeId,
        owners: &mut BTreeSet<NodeId>,
        depth: usize,
    ) -> StoreResult<()> {
        for entry in self.inner.weights_to(target)? {
            owners.insert(entry.owner);
        }
        for entry in self.inner.layers_to(target)? {
            if self.reads(entry.scope, target) {
                owners.insert(entry.owner);
            }
        }
        if depth < SHADOW_DEPTH
            && let Some(of) = self.view.shadow_of.get(&target)
        {
            self.owners_into(*of, owners, depth + 1)?;
        }
        Ok(())
    }
}

fn not_through_a_view(what: &str) -> StoreError {
    StoreError::Engine(format!(
        "{what} through the view of a seat: a change to a weight is shared among scopes, not written to one"
    ))
}

impl Txn for ViewTxn<'_> {
    fn commit(self: Box<Self>) -> StoreResult<()> {
        Err(StoreError::Engine(
            "a view does not end the transaction it reads through".into(),
        ))
    }

    fn roll_back(self: Box<Self>) -> StoreResult<()> {
        Err(StoreError::Engine(
            "a view does not end the transaction it reads through".into(),
        ))
    }

    fn view(&self) -> Option<&View> {
        Some(&self.view)
    }

    fn unviewed(&self) -> &dyn Txn {
        &*self.inner
    }

    fn unviewed_mut(&mut self) -> &mut dyn Txn {
        &mut *self.inner
    }

    // ----- the values kept by seat -----

    fn store_wide(&self) -> StoreResult<Option<StoreWide>> {
        let Some(mut wide) = self.inner.store_wide()? else {
            return Ok(None);
        };
        if !self.rooted() {
            let seat = self.inner.view_wide(self.view.seat)?.unwrap_or_default();
            wide.s_mean = seat.s_mean;
            wide.s_count = seat.s_count;
            wide.rating_window = seat.rating_window;
            wide.rated_better = seat.rated_better;
            wide.rated_worse = seat.rated_worse;
            wide.t_mean = seat.t_mean;
            wide.t_count = seat.t_count;
            wide.spoken_mean = seat.spoken_mean;
            wide.spoken_count = seat.spoken_count;
        }
        Ok(Some(wide))
    }

    fn put_store_wide(&mut self, row: &StoreWide) -> StoreResult<()> {
        if self.rooted() {
            return self.inner.put_store_wide(row);
        }
        let before = self.inner.store_wide()?;
        let kept = before
            .clone()
            .unwrap_or_else(|| StoreWide::starting(row.h, row.meaning_by.clone()));
        let store = StoreWide {
            s_mean: kept.s_mean,
            s_count: kept.s_count,
            rating_window: kept.rating_window,
            rated_better: kept.rated_better,
            rated_worse: kept.rated_worse,
            t_mean: kept.t_mean,
            t_count: kept.t_count,
            spoken_mean: kept.spoken_mean,
            spoken_count: kept.spoken_count,
            ..row.clone()
        };
        if before.as_ref() != Some(&store) {
            self.inner.put_store_wide(&store)?;
        }
        let held = self.inner.view_wide(self.view.seat)?;
        let mut seat = held.clone().unwrap_or(ViewWide {
            seat: self.view.seat,
            ..ViewWide::default()
        });
        seat.s_mean = row.s_mean;
        seat.s_count = row.s_count;
        seat.rating_window.clone_from(&row.rating_window);
        seat.rated_better = row.rated_better;
        seat.rated_worse = row.rated_worse;
        seat.t_mean = row.t_mean;
        seat.t_count = row.t_count;
        seat.spoken_mean = row.spoken_mean;
        seat.spoken_count = row.spoken_count;
        if held.as_ref() != Some(&seat) {
            self.inner.put_view_wide(&seat)?;
        }
        Ok(())
    }

    // ----- elements -----

    fn element_node(&self, node: NodeId) -> StoreResult<Option<ElementNode>> {
        let Some(row) = self.inner.element_node(node)? else {
            return Ok(None);
        };
        self.lives.borrow_mut().insert(node, Some(row.scope));
        if !self.view.shows(row.scope) {
            return Ok(None);
        }
        self.compose(row).map(Some)
    }

    fn element_nodes(&self, after: Option<NodeId>, limit: usize) -> StoreResult<Vec<ElementNode>> {
        let mut found = Vec::new();
        let mut after = after;
        while found.len() < limit {
            let page = self.inner.element_nodes(after, limit)?;
            let Some(last) = page.last() else { break };
            after = Some(last.node);
            for row in page {
                if found.len() == limit {
                    // The next page begins after the last row given.
                    return Ok(found);
                }
                if self.view.shows(row.scope) {
                    found.push(self.compose(row)?);
                }
            }
        }
        Ok(found)
    }

    fn put_element_node(&mut self, row: &ElementNode) -> StoreResult<()> {
        self.lives.borrow_mut().insert(row.node, Some(row.scope));
        if self.rooted() {
            return self.inner.put_element_node(row);
        }
        // The fields of the element go to its row, which every view that
        // sees it reads. The row's own fields of the view are those of the
        // root seat and are left as they stand.
        let before = self.inner.element_node(row.node)?;
        let mut element = match &before {
            Some(held) => held.clone(),
            None => {
                let mut fresh = row.clone();
                ViewFields::default().onto(&mut fresh);
                fresh.settle_base = self
                    .inner
                    .weight(row.node, PRUNING_NODE)?
                    .map_or(0.0, |entry| entry.weight);
                fresh
            }
        };
        element.kind = row.kind;
        element.current = row.current;
        element.form = row.form;
        element.created = row.created;
        element.pruned_at = row.pruned_at;
        element.checked_weight = row.checked_weight;
        element.scope = row.scope;
        element.shadows = row.shadows;
        element.merged_into = row.merged_into;
        // A state that is not live belongs to the element, and so does
        // coming back from one. A live state is the view's own.
        if !row.state.is_live() || !element.state.is_live() {
            element.state = row.state;
        }
        if before.as_ref() != Some(&element) {
            self.inner.put_element_node(&element)?;
        }
        // The fields of the view go to the record of the seat and to no
        // other (section 31.6).
        let fields = ViewFields::of(row);
        match self.inner.record(self.view.seat, row.node)? {
            Some(mut record) => {
                if record.view != fields {
                    record.view = fields;
                    self.inner.put_record(&record)?;
                }
            }
            None => {
                if fields != ViewFields::default() {
                    self.inner.put_record(&RecordRow {
                        scope: self.view.seat,
                        node: row.node,
                        view: fields,
                        accounts: BTreeMap::new(),
                    })?;
                }
            }
        }
        Ok(())
    }

    // ----- relationship vectors -----

    fn weight(&self, owner: NodeId, target: NodeId) -> StoreResult<Option<WeightEntry>> {
        if self.rooted() {
            return self.inner.weight(owner, target);
        }
        self.effective(owner, target)
    }

    fn row(&self, owner: NodeId) -> StoreResult<Vec<WeightEntry>> {
        if self.rooted() {
            return self.inner.row(owner);
        }
        let mut targets: BTreeSet<NodeId> = BTreeSet::new();
        let mut chain = vec![owner];
        while let Some(of) = self.view.shadow_of.get(&chain[chain.len() - 1]) {
            if chain.len() > SHADOW_DEPTH || chain.contains(of) {
                break;
            }
            chain.push(*of);
        }
        for link in &chain {
            for entry in self.inner.row(*link)? {
                targets.insert(if entry.target == *link {
                    owner
                } else {
                    entry.target
                });
            }
            for entry in self.inner.layers_of(*link)? {
                if self.reads(entry.scope, entry.target) {
                    targets.insert(if entry.target == *link {
                        owner
                    } else {
                        entry.target
                    });
                }
            }
        }
        // A weight to an element counts as a weight to the one that stands
        // in for it.
        let standing_in: Vec<NodeId> = targets
            .iter()
            .filter_map(|target| self.view.shadowed_by.get(target).copied())
            .filter(|by| *by != owner)
            .collect();
        targets.extend(standing_in);
        let mut row = Vec::new();
        for target in targets {
            if let Some(entry) = self.effective(owner, target)? {
                row.push(entry);
            }
        }
        Ok(row)
    }

    fn weights_to(&self, target: NodeId) -> StoreResult<Vec<WeightEntry>> {
        if self.rooted() {
            return self.inner.weights_to(target);
        }
        let mut owners = BTreeSet::new();
        self.owners_into(target, &mut owners, 0)?;
        // An element that stands in for an owner reads what the owner
        // reads.
        let mut more: Vec<NodeId> = owners.iter().copied().collect();
        while let Some(owner) = more.pop() {
            if let Some(by) = self.view.shadowed_by.get(&owner)
                && owners.insert(*by)
            {
                more.push(*by);
            }
        }
        let mut entries = Vec::new();
        for owner in owners {
            if let Some(entry) = self.effective(owner, target)? {
                entries.push(entry);
            }
        }
        Ok(entries)
    }

    fn put_weight(&mut self, entry: &WeightEntry) -> StoreResult<()> {
        if self.rooted() {
            return self.inner.put_weight(entry);
        }
        Err(not_through_a_view("an entry was written"))
    }

    fn delete_row(&mut self, owner: NodeId) -> StoreResult<()> {
        if self.rooted() {
            return self.inner.delete_row(owner);
        }
        Err(not_through_a_view("a row was deleted"))
    }

    // ----- everything else is read and written as the store keeps it -----

    fn calibration(&self) -> StoreResult<Option<Calibration>> {
        self.inner.calibration()
    }

    fn put_calibration(&mut self, row: &Calibration) -> StoreResult<()> {
        self.inner.put_calibration(row)
    }

    fn meta(&self, key: &str) -> StoreResult<Option<String>> {
        self.inner.meta(key)
    }

    fn put_meta(&mut self, key: &str, value: &str) -> StoreResult<()> {
        self.inner.put_meta(key, value)
    }

    fn delete_meta(&mut self, key: &str) -> StoreResult<()> {
        self.inner.delete_meta(key)
    }

    fn node_kind(&self, node: NodeId) -> StoreResult<Option<NodeKind>> {
        self.inner.node_kind(node)
    }

    fn element_version(&self, id: ElementId) -> StoreResult<Option<ElementVersion>> {
        self.inner.element_version(id)
    }

    fn element_versions_of(&self, node: NodeId) -> StoreResult<Vec<ElementVersion>> {
        self.inner.element_versions_of(node)
    }

    fn put_element_version(&mut self, row: &ElementVersion) -> StoreResult<()> {
        self.inner.put_element_version(row)
    }

    fn delete_element_version(&mut self, id: ElementId) -> StoreResult<()> {
        self.inner.delete_element_version(id)
    }

    fn delete_element_node(&mut self, node: NodeId) -> StoreResult<()> {
        self.inner.delete_element_node(node)
    }

    fn element_vector(&self, node: NodeId) -> StoreResult<Option<MeaningVector>> {
        self.inner.element_vector(node)
    }

    fn element_vectors(
        &self,
        after: Option<NodeId>,
        limit: usize,
    ) -> StoreResult<Vec<ElementVectorRow>> {
        self.inner.element_vectors(after, limit)
    }

    fn put_element_vector(&mut self, node: NodeId, vector: &MeaningVector) -> StoreResult<()> {
        self.inner.put_element_vector(node, vector)
    }

    fn delete_element_vector(&mut self, node: NodeId) -> StoreResult<()> {
        self.inner.delete_element_vector(node)
    }

    fn trigger(&self, node: NodeId) -> StoreResult<Option<TriggerRow>> {
        self.inner.trigger(node)
    }

    fn trigger_by_spec(&self, spec: &TriggerSpec) -> StoreResult<Option<TriggerRow>> {
        self.inner.trigger_by_spec(spec)
    }

    fn triggers(&self, of_type: Option<TriggerType>) -> StoreResult<Vec<TriggerRow>> {
        self.inner.triggers(of_type)
    }

    fn put_trigger(&mut self, row: &TriggerRow) -> StoreResult<()> {
        self.inner.put_trigger(row)
    }

    fn situation(&self, id: NodeId) -> StoreResult<Option<SituationRow>> {
        self.inner.situation(id)
    }

    fn situations(&self, after: Option<NodeId>, limit: usize) -> StoreResult<Vec<SituationRow>> {
        self.inner.situations(after, limit)
    }

    fn put_situation(&mut self, row: &SituationRow) -> StoreResult<()> {
        self.inner.put_situation(row)
    }

    fn document(&self, id: DocId) -> StoreResult<Option<DocumentRow>> {
        self.inner.document(id)
    }

    fn document_by_path(&self, path: &str) -> StoreResult<Option<DocumentRow>> {
        self.inner.document_by_path(path)
    }

    fn documents(&self) -> StoreResult<Vec<DocumentRow>> {
        self.inner.documents()
    }

    fn put_document(&mut self, row: &DocumentRow) -> StoreResult<()> {
        self.inner.put_document(row)
    }

    fn delete_document(&mut self, id: DocId) -> StoreResult<()> {
        self.inner.delete_document(id)
    }

    fn chunk(&self, id: ChunkId) -> StoreResult<Option<ChunkRow>> {
        self.inner.chunk(id)
    }

    fn chunks_of_document(&self, doc: DocId) -> StoreResult<Vec<ChunkRow>> {
        self.inner.chunks_of_document(doc)
    }

    fn chunks(&self, after: Option<ChunkId>, limit: usize) -> StoreResult<Vec<ChunkRow>> {
        self.inner.chunks(after, limit)
    }

    fn put_chunk(&mut self, row: &ChunkRow) -> StoreResult<()> {
        self.inner.put_chunk(row)
    }

    fn delete_chunk(&mut self, id: ChunkId) -> StoreResult<()> {
        self.inner.delete_chunk(id)
    }

    fn words_of(&self, holder: Holder) -> StoreResult<Vec<WordRow>> {
        self.inner.words_of(holder)
    }

    fn holders_of_word(&self, kind: WordKind, word: &str) -> StoreResult<Vec<Holder>> {
        self.inner.holders_of_word(kind, word)
    }

    fn put_word(&mut self, row: &WordRow) -> StoreResult<()> {
        self.inner.put_word(row)
    }

    fn delete_words_of(&mut self, holder: Holder) -> StoreResult<()> {
        self.inner.delete_words_of(holder)
    }

    fn pair(&self, a: NodeId, b: NodeId) -> StoreResult<Option<PairRow>> {
        self.inner.pair(a, b)
    }

    fn pairs_of(&self, node: NodeId) -> StoreResult<Vec<PairRow>> {
        self.inner.pairs_of(node)
    }

    fn pairs(&self) -> StoreResult<Vec<PairRow>> {
        self.inner.pairs()
    }

    fn put_pair(&mut self, row: &PairRow) -> StoreResult<()> {
        self.inner.put_pair(row)
    }

    fn delete_pair(&mut self, a: NodeId, b: NodeId) -> StoreResult<()> {
        self.inner.delete_pair(a, b)
    }

    fn session(&self, id: &SessionId) -> StoreResult<Option<SessionRow>> {
        self.inner.session(id)
    }

    fn sessions(&self) -> StoreResult<Vec<SessionRow>> {
        self.inner.sessions()
    }

    fn put_session(&mut self, row: &SessionRow) -> StoreResult<()> {
        self.inner.put_session(row)
    }

    fn turn(&self, number: TurnNo) -> StoreResult<Option<TurnRow>> {
        self.inner.turn(number)
    }

    fn open_turns(&self) -> StoreResult<Vec<TurnRow>> {
        self.inner.open_turns()
    }

    fn put_turn(&mut self, row: &TurnRow) -> StoreResult<()> {
        self.inner.put_turn(row)
    }

    fn actions_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<ActionRecord>> {
        self.inner.actions_of_turn(turn)
    }

    fn put_action(&mut self, row: &ActionRecord) -> StoreResult<()> {
        self.inner.put_action(row)
    }

    fn point(&self, id: PointId) -> StoreResult<Option<PointRecord>> {
        self.inner.point(id)
    }

    fn points_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<PointRecord>> {
        self.inner.points_of_turn(turn)
    }

    fn put_point(&mut self, row: &PointRecord) -> StoreResult<()> {
        self.inner.put_point(row)
    }

    fn report(&self, owner: ReportOwner) -> StoreResult<Option<AttentionReport>> {
        self.inner.report(owner)
    }

    fn put_report(&mut self, owner: ReportOwner, report: &AttentionReport) -> StoreResult<()> {
        self.inner.put_report(owner, report)
    }

    fn round(&self, id: RoundId) -> StoreResult<Option<RoundRow>> {
        self.inner.round(id)
    }

    fn round_by_number(&self, number: RoundNo) -> StoreResult<Option<RoundRow>> {
        self.inner.round_by_number(number)
    }

    fn put_round(&mut self, row: &RoundRow) -> StoreResult<()> {
        self.inner.put_round(row)
    }

    fn rest(&self, node: NodeId, session: &SessionId) -> StoreResult<Option<RestRow>> {
        self.inner.rest(node, session)
    }

    fn rests_of_session(&self, session: &SessionId) -> StoreResult<Vec<RestRow>> {
        self.inner.rests_of_session(session)
    }

    fn put_rest(&mut self, row: &RestRow) -> StoreResult<()> {
        self.inner.put_rest(row)
    }

    fn delete_rest(&mut self, node: NodeId, session: &SessionId) -> StoreResult<()> {
        self.inner.delete_rest(node, session)
    }

    fn pass(&self, id: PassId) -> StoreResult<Option<PassRow>> {
        self.inner.pass(id)
    }

    fn open_pass(&self) -> StoreResult<Option<PassRow>> {
        self.inner.open_pass()
    }

    fn put_pass(&mut self, row: &PassRow) -> StoreResult<()> {
        self.inner.put_pass(row)
    }

    fn occasion(&self, id: OccasionId) -> StoreResult<Option<OccasionRecord>> {
        self.inner.occasion(id)
    }

    fn occasions_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<OccasionRecord>> {
        self.inner.occasions_of_turn(turn)
    }

    fn occasions_of_pass(&self, pass: PassId) -> StoreResult<Vec<OccasionRecord>> {
        self.inner.occasions_of_pass(pass)
    }

    fn occasions_of_node(&self, node: NodeId) -> StoreResult<Vec<OccasionRecord>> {
        self.inner.occasions_of_node(node)
    }

    fn put_occasion(&mut self, row: &OccasionRecord) -> StoreResult<()> {
        self.inner.put_occasion(row)
    }

    fn delete_occasion(&mut self, id: OccasionId) -> StoreResult<()> {
        self.inner.delete_occasion(id)
    }

    fn exposures_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<ExposureRecord>> {
        self.inner.exposures_of_turn(turn)
    }

    fn put_exposure(&mut self, row: &ExposureRecord) -> StoreResult<()> {
        self.inner.put_exposure(row)
    }

    fn commands_of_turn(&self, turn: TurnNo) -> StoreResult<Vec<CommandRecord>> {
        self.inner.commands_of_turn(turn)
    }

    fn commands_of_pass(&self, pass: PassId) -> StoreResult<Vec<CommandRecord>> {
        self.inner.commands_of_pass(pass)
    }

    fn put_command(&mut self, row: &CommandRecord) -> StoreResult<()> {
        self.inner.put_command(row)
    }

    fn request(&self, id: &RequestId) -> StoreResult<Option<RequestRecord>> {
        self.inner.request(id)
    }

    fn put_request(&mut self, row: &RequestRecord) -> StoreResult<()> {
        self.inner.put_request(row)
    }

    fn scope(&self, id: ScopeId) -> StoreResult<Option<ScopeRow>> {
        self.inner.scope(id)
    }

    fn scope_by_name(&self, name: &str) -> StoreResult<Option<ScopeRow>> {
        self.inner.scope_by_name(name)
    }

    fn scopes(&self) -> StoreResult<Vec<ScopeRow>> {
        self.inner.scopes()
    }

    fn put_scope(&mut self, row: &ScopeRow) -> StoreResult<()> {
        self.inner.put_scope(row)
    }

    fn layer(&self, scope: ScopeId, owner: NodeId, target: NodeId) -> StoreResult<Option<f64>> {
        self.inner.layer(scope, owner, target)
    }

    fn layer_row(&self, scope: ScopeId, owner: NodeId) -> StoreResult<Vec<LayerEntry>> {
        self.inner.layer_row(scope, owner)
    }

    fn layers_of(&self, owner: NodeId) -> StoreResult<Vec<LayerEntry>> {
        self.inner.layers_of(owner)
    }

    fn layers_to(&self, target: NodeId) -> StoreResult<Vec<LayerEntry>> {
        self.inner.layers_to(target)
    }

    fn put_layer(&mut self, entry: &LayerEntry) -> StoreResult<()> {
        self.inner.put_layer(entry)
    }

    fn delete_layers_of(&mut self, owner: NodeId) -> StoreResult<()> {
        self.inner.delete_layers_of(owner)
    }

    fn record(&self, scope: ScopeId, node: NodeId) -> StoreResult<Option<RecordRow>> {
        self.inner.record(scope, node)
    }

    fn records_of(&self, node: NodeId) -> StoreResult<Vec<RecordRow>> {
        self.inner.records_of(node)
    }

    fn put_record(&mut self, row: &RecordRow) -> StoreResult<()> {
        self.inner.put_record(row)
    }

    fn delete_records_of(&mut self, node: NodeId) -> StoreResult<()> {
        self.inner.delete_records_of(node)
    }

    fn view_wide(&self, seat: ScopeId) -> StoreResult<Option<ViewWide>> {
        self.inner.view_wide(seat)
    }

    fn view_wides(&self) -> StoreResult<Vec<ViewWide>> {
        self.inner.view_wides()
    }

    fn put_view_wide(&mut self, row: &ViewWide) -> StoreResult<()> {
        self.inner.put_view_wide(row)
    }

    fn count(&self, table: Table) -> StoreResult<u64> {
        self.inner.count(table)
    }

    fn scan(&self, table: Table, offset: u64, limit: usize) -> StoreResult<Vec<Row>> {
        self.inner.scan(table, offset, limit)
    }

    fn put_row(&mut self, row: &Row) -> StoreResult<()> {
        self.inner.put_row(row)
    }
}
