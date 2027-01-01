// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Writing a change to a weight through the view of a seat (SPEC.md
//! sections 31.6 and 31.8).
//!
//! In the root seat a change is written as sections 13 to 16 say, to the
//! element's row, and the code of those sections does it itself. In any
//! other seat [`books`] gives the [`Books`] of the element, and every
//! change goes through them:
//!
//! - it is **shared** among the loaded scopes that see the element, each
//!   taking its part in its own record. The parts sum to the change, and
//!   the seat takes what is left, so the view that earned it reads the
//!   whole of it at once (section 31.12, rule 23);
//! - each part enters the **account** the seat keeps for the scope it went
//!   to, by the rules of section 15, so that a fade call gives each scope
//!   back exactly what this seat put there and nothing another seat did
//!   (rule 24).
//!
//! The root's record of an element is its row of section 5.3, whose
//! averages and `settle_base` are the account of the root seat. A part
//! another seat puts toward the pruning node there moves `settle_base` by
//! the same amount, so the root seat's own account is as it was.

use crate::averages::{enter, lower_average, window};
use crate::view::part;
use mem_types::{
    Account, Config, ContextEntry, ElementNode, FadeTaken, LayerEntry, NodeId, PRUNING_NODE,
    RecordRow, ScopeId, StoreResult, Txn, WeightEntry,
};
use std::collections::{BTreeMap, BTreeSet};

/// Writes what one scope's record holds of an entry.
fn put_part(
    raw: &mut dyn Txn,
    scope: ScopeId,
    owner: NodeId,
    target: NodeId,
    weight: f64,
) -> StoreResult<()> {
    if !scope.is_root() {
        return raw.put_layer(&LayerEntry {
            scope,
            owner,
            target,
            weight,
        });
    }
    let held = raw.weight(owner, target)?;
    let before = held.map_or(0.0, |entry| entry.weight);
    raw.put_weight(&WeightEntry {
        owner,
        target,
        weight,
        average: held.map(|entry| entry.average).unwrap_or_default(),
    })?;
    // The root seat's account of this entry is the entry less
    // `settle_base`. A part that is not the root seat's own leaves it be.
    if target == PRUNING_NODE
        && let Some(mut node) = raw.element_node(owner)?
    {
        node.settle_base += weight - before;
        raw.put_element_node(&node)?;
    }
    Ok(())
}

/// Adds to what one scope's record holds of an entry. An entry other than
/// the one to the pruning node never goes below 0 in any record (section
/// 31.4). Gives what was added.
fn add_part(
    raw: &mut dyn Txn,
    scope: ScopeId,
    owner: NodeId,
    target: NodeId,
    amount: f64,
) -> StoreResult<f64> {
    let before = part(raw, scope, owner, target)?.unwrap_or(0.0);
    let mut after = before + amount;
    if target != PRUNING_NODE {
        after = after.max(0.0);
    }
    put_part(raw, scope, owner, target, after)?;
    Ok(after - before)
}

/// Makes the row of a new element in the record of the scope it lives in
/// (sections 5.3, 19 and 31.4): `prune_weight` at the value given, strength
/// at `S0`, and an entry at 0 for each of its own triggers. An element that
/// shadows another starts every entry at 0 (section 31.3).
pub fn start_row(
    txn: &mut dyn Txn,
    config: &Config,
    node: &ElementNode,
    starting_prune_weight: f64,
    own_triggers: &[NodeId],
) -> StoreResult<()> {
    let raw = txn.unviewed_mut();
    let (prune, strength) = if node.shadows.is_some() {
        (0.0, 0.0)
    } else {
        (starting_prune_weight, config.s0)
    };
    if node.scope.is_root() {
        // The root's record is the row of section 5.3.
        return crate::rows::make_row(raw, config, node.node, starting_prune_weight, own_triggers);
    }
    put_part(raw, node.scope, node.node, PRUNING_NODE, prune)?;
    put_part(raw, node.scope, node.node, node.node, strength)?;
    for trigger in own_triggers {
        put_part(raw, node.scope, node.node, *trigger, 0.0)?;
    }
    Ok(())
}

/// Makes an entry at 0 in the record of the element's own scope where that
/// record has none (sections 5.3 and 19: a trigger a revision adds as own;
/// section 31.3: an element moved to a scope is called there by its own
/// triggers as anywhere). No effective value changes in any view. Gives
/// whether the row had no such entry in this view.
pub fn ensure_entry(txn: &mut dyn Txn, node: &ElementNode, target: NodeId) -> StoreResult<bool> {
    let seen = txn.weight(node.node, target)?.is_some();
    let raw = txn.unviewed_mut();
    if part(raw, node.scope, node.node, target)?.is_none() {
        put_part(raw, node.scope, node.node, target, 0.0)?;
    }
    Ok(!seen)
}

/// The books of one element in a seat other than the root: how a change is
/// shared, and the seat's accounts of what it put where.
#[derive(Clone, Debug, PartialEq)]
pub struct Books {
    seat: ScopeId,
    node: NodeId,
    /// The sharers with their shares, the seat first.
    shares: Vec<(ScopeId, f64)>,
}

/// The books of an element in the view of the transaction. Nothing in the
/// root seat, and nothing with no view: the row of section 5.3 is then
/// written as sections 13 to 16 say.
pub fn books(txn: &dyn Txn, node: &ElementNode) -> Option<Books> {
    let view = txn.view().filter(|view| !view.seat.is_root())?;
    Some(Books {
        seat: view.seat,
        node: node.node,
        shares: view.shares(node.scope),
    })
}

/// Settles what an element moved since it was last settled: account by
/// account in the books of a seat (section 31.6), and on the row of
/// section 5.3 where the view has none. Every place that settles goes
/// through here or through the books it already holds: the row's own
/// settling writes an entry, which no view of a seat lets through.
pub fn settle(txn: &mut dyn Txn, node: &mut ElementNode, x: u64) -> StoreResult<()> {
    match books(txn, node) {
        Some(books) => books.settle(txn, x),
        None => crate::averages::settle(txn, node, x),
    }
}

/// The books of the element with a node id, read from the store only where
/// the view has books at all.
pub fn books_of(txn: &dyn Txn, node: NodeId) -> StoreResult<Option<Books>> {
    if !txn.view().is_some_and(|view| !view.seat.is_root()) {
        return Ok(None);
    }
    Ok(txn
        .unviewed()
        .element_node(node)?
        .and_then(|element| books(txn, &element)))
}

/// What a fade call took through the books of one element.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Undone {
    /// What went back toward the pruning node.
    pub prune_added: f64,
    /// What strength lost.
    pub strength_taken: f64,
    /// What each entry toward a node of `F` lost.
    pub entries_taken: Vec<FadeTaken>,
    /// Whether any `gain` average had passed its window.
    pub gain_passed: bool,
}

impl Books {
    /// The sharers with their shares, the seat first (section 31.8).
    pub fn shares(&self) -> &[(ScopeId, f64)] {
        &self.shares
    }

    /// The parts of a change, one for each sharer. The seat takes what the
    /// others leave, so the parts sum to the change.
    fn parts(&self, amount: f64) -> Vec<(ScopeId, f64)> {
        let mut parts: Vec<(ScopeId, f64)> = Vec::with_capacity(self.shares.len());
        let mut given = 0.0;
        for (scope, share) in self.shares.iter().skip(1) {
            let part = amount * share;
            given += part;
            parts.push((*scope, part));
        }
        parts.insert(0, (self.seat, amount - given));
        parts
    }

    /// Whether the calling session changes the record of a scope now: the
    /// scope shares in what the session does to this element. An account
    /// stays when the session that calls holds its scope `read` (the mode
    /// is the session's, the account the seat's), and when the element
    /// was moved to where that scope no longer sees it; such an account is
    /// left as it is, its averages with it (section 31.12, rules 22 and
    /// 29).
    fn writes(&self, scope: ScopeId) -> bool {
        self.shares.iter().any(|(sharer, _)| *sharer == scope)
    }

    fn record(&self, raw: &dyn Txn) -> StoreResult<RecordRow> {
        Ok(raw.record(self.seat, self.node)?.unwrap_or(RecordRow {
            scope: self.seat,
            node: self.node,
            ..RecordRow::default()
        }))
    }

    /// What attention adds to one entry (section 14, step 3; section 17):
    /// each sharer's record takes its part, and each part enters the
    /// average of the seat's account for that scope (section 15).
    pub fn gain(&self, txn: &mut dyn Txn, target: NodeId, amount: f64, x: u64) -> StoreResult<()> {
        let raw = txn.unviewed_mut();
        let mut record = self.record(raw)?;
        for (scope, amount) in self.parts(amount) {
            let added = add_part(raw, scope, self.node, target, amount)?;
            let account = record.accounts.entry(scope).or_default();
            enter(account.averages.entry(target).or_default(), added, x);
        }
        raw.put_record(&record)
    }

    /// What a judgment takes off one entry (section 14.2): each sharer's
    /// record gives up its part, not below 0, and that part leaves the
    /// window of the seat's account for that scope. Gives what was taken.
    pub fn lower(&self, txn: &mut dyn Txn, target: NodeId, amount: f64) -> StoreResult<f64> {
        let raw = txn.unviewed_mut();
        let mut record = self.record(raw)?;
        let mut taken = 0.0;
        for (scope, amount) in self.parts(amount) {
            if amount.is_nan() || amount <= 0.0 {
                continue;
            }
            let given = -add_part(raw, scope, self.node, target, -amount)?;
            if given > 0.0 {
                if let Some(average) = record
                    .accounts
                    .get_mut(&scope)
                    .and_then(|account| account.averages.get_mut(&target))
                {
                    lower_average(average, given);
                }
                taken += given;
            }
        }
        raw.put_record(&record)?;
        Ok(taken)
    }

    /// A change to the entry toward the pruning node that is not a pull: a
    /// charge, or what attention takes off (sections 13 and 14). Each part
    /// is added to `put` in the account of the scope it went to.
    pub fn prune(&self, txn: &mut dyn Txn, amount: f64) -> StoreResult<()> {
        let raw = txn.unviewed_mut();
        let mut record = self.record(raw)?;
        for (scope, amount) in self.parts(amount) {
            let added = add_part(raw, scope, self.node, PRUNING_NODE, amount)?;
            record.accounts.entry(scope).or_default().put += added;
        }
        raw.put_record(&record)
    }

    /// A pull on return (section 13, step 7). It is not attention: `put`
    /// and `settle_base` fall alike, so it never enters `away`.
    pub fn pull(&self, txn: &mut dyn Txn, fell: f64) -> StoreResult<()> {
        let raw = txn.unviewed_mut();
        let mut record = self.record(raw)?;
        for (scope, amount) in self.parts(-fell) {
            let added = add_part(raw, scope, self.node, PRUNING_NODE, amount)?;
            let account = record.accounts.entry(scope).or_default();
            account.put += added;
            account.settle_base += added;
        }
        raw.put_record(&record)
    }

    /// Settles every account the seat has for the element (section 15,
    /// "Settling"), reading `put` where that section reads `prune_weight`.
    pub fn settle(&self, txn: &mut dyn Txn, x: u64) -> StoreResult<()> {
        let raw = txn.unviewed_mut();
        let mut record = self.record(raw)?;
        let before = record.clone();
        for account in record.accounts.values_mut() {
            settle_account(account, x);
        }
        if record != before {
            raw.put_record(&record)?;
        }
        Ok(())
    }

    /// Steps 3 to 7 of a fade call (section 15), account by account. What
    /// each step takes is taken from the record of that account's scope,
    /// so each scope gets back exactly what this seat put there during the
    /// window (section 31.6).
    pub fn undo_window(
        &self,
        txn: &mut dyn Txn,
        f: &[ContextEntry],
        x: u64,
    ) -> StoreResult<Undone> {
        let raw = txn.unviewed_mut();
        let mut record = self.record(raw)?;
        let mut undone = Undone::default();
        let mut taken: BTreeMap<NodeId, f64> = BTreeMap::new();
        for (scope, account) in &mut record.accounts {
            if !self.writes(*scope) {
                continue;
            }
            // 3. Settle.
            settle_account(account, x);
            // 4. Toward the pruning node: back by what attention took off.
            let away = account.averages.remove(&PRUNING_NODE).unwrap_or_default();
            let back = window(&away);
            if back != 0.0 {
                let added = add_part(raw, *scope, self.node, PRUNING_NODE, back)?;
                account.put += added;
                undone.prune_added += added;
            }
            // 5. Strength, not below 0.
            let gain = account.averages.remove(&self.node).unwrap_or_default();
            undone.gain_passed |= gain.passed;
            let held = part(raw, *scope, self.node, self.node)?.unwrap_or(0.0);
            let amount = window(&gain).min(held.max(0.0));
            if amount != 0.0 {
                add_part(raw, *scope, self.node, self.node, -amount)?;
                undone.strength_taken += amount;
            }
            // 6 and 7. Each entry toward a node of `F`, by its own window,
            // not below 0; its average is emptied.
            for present in f {
                if present.node == self.node || present.node == PRUNING_NODE {
                    continue;
                }
                let Some(average) = account.averages.remove(&present.node) else {
                    continue;
                };
                let held = part(raw, *scope, self.node, present.node)?.unwrap_or(0.0);
                let amount = window(&average).min(held.max(0.0));
                if amount != 0.0 {
                    add_part(raw, *scope, self.node, present.node, -amount)?;
                }
                *taken.entry(present.node).or_default() += amount;
            }
            // 7. `settle_base = put`.
            account.settle_base = account.put;
        }
        undone.entries_taken = taken
            .into_iter()
            .map(|(target, amount)| FadeTaken { target, amount })
            .collect();
        raw.put_record(&record)?;
        Ok(undone)
    }

    /// Step 6 of a fade call for one more node of `F`, found when the call
    /// is completed at the turn close. Gives what was taken, or nothing
    /// where no account holds an average for the entry.
    pub fn undo_entry(&self, txn: &mut dyn Txn, target: NodeId) -> StoreResult<Option<f64>> {
        let raw = txn.unviewed_mut();
        let mut record = self.record(raw)?;
        let mut taken = None;
        for (scope, account) in &mut record.accounts {
            if !self.writes(*scope) {
                continue;
            }
            let Some(average) = account.averages.remove(&target) else {
                continue;
            };
            let held = part(raw, *scope, self.node, target)?.unwrap_or(0.0);
            let amount = window(&average).min(held.max(0.0));
            if amount != 0.0 {
                add_part(raw, *scope, self.node, target, -amount)?;
            }
            *taken.get_or_insert(0.0) += amount;
        }
        if taken.is_some() {
            raw.put_record(&record)?;
        }
        Ok(taken)
    }

    /// A regret (sections 16 and 31.6): the seat's own part of the entry
    /// toward the pruning node is set so that the effective `prune_weight`
    /// in this view is `line`. Nothing waits to be settled afterwards.
    pub fn regret(&self, txn: &mut dyn Txn, line: f64) -> StoreResult<()> {
        let effective = txn
            .weight(self.node, PRUNING_NODE)?
            .map_or(0.0, |entry| entry.weight);
        let raw = txn.unviewed_mut();
        let mut record = self.record(raw)?;
        let added = add_part(raw, self.seat, self.node, PRUNING_NODE, line - effective)?;
        record.accounts.entry(self.seat).or_default().put += added;
        for account in record.accounts.values_mut() {
            account.settle_base = account.put;
        }
        raw.put_record(&record)
    }
}

/// Settles one account (section 15, "Settling"): if `put` is above
/// `settle_base` by `t` and `away.n > 0`, `away.avg` is lowered by `t /
/// away.n`, not below 0; if it is below, the difference is the value
/// entered in `away`. Then `settle_base = put`.
fn settle_account(account: &mut Account, x: u64) {
    let difference = account.put - account.settle_base;
    if difference > 0.0 {
        if let Some(away) = account.averages.get_mut(&PRUNING_NODE)
            && away.n > 0
        {
            away.avg = (away.avg - difference / away.n as f64).max(0.0);
        }
    } else if difference < 0.0 {
        enter(
            account.averages.entry(PRUNING_NODE).or_default(),
            -difference,
            x,
        );
    }
    account.settle_base = account.put;
}

/// Takes every entry `owner` holds to `target` out of every record, and
/// leaves its other entries as they are, each with its moving average.
fn forget_entries_to(raw: &mut dyn Txn, owner: NodeId, target: NodeId) -> StoreResult<()> {
    let row = raw.row(owner)?;
    if row.iter().any(|entry| entry.target == target) {
        raw.delete_row(owner)?;
        for entry in row.iter().filter(|entry| entry.target != target) {
            raw.put_weight(entry)?;
        }
    }
    let layers = raw.layers_of(owner)?;
    if layers.iter().any(|entry| entry.target == target) {
        raw.delete_layers_of(owner)?;
        for entry in layers.iter().filter(|entry| entry.target != target) {
            raw.put_layer(entry)?;
        }
    }
    Ok(())
}

/// Moves what every scope holds for one element into the records of
/// another (section 32.4): every entry to a trigger, a situation or
/// another element is added to the same entry of `keep`; strength is added
/// to strength; the entry toward the pruning node becomes the lesser of
/// the two. Entries of either to the other are dropped, and so are the
/// accounts and view fields kept for `drop`.
pub fn merge_records(txn: &mut dyn Txn, keep: NodeId, drop: NodeId) -> StoreResult<()> {
    let raw = txn.unviewed_mut();
    // The root's record: the rows of section 5.3.
    let mut by_scope: BTreeMap<ScopeId, Vec<(NodeId, f64)>> = BTreeMap::new();
    for entry in raw.row(drop)? {
        by_scope
            .entry(ScopeId::ROOT)
            .or_default()
            .push((entry.target, entry.weight));
    }
    for entry in raw.layers_of(drop)? {
        by_scope
            .entry(entry.scope)
            .or_default()
            .push((entry.target, entry.weight));
    }
    for (scope, entries) in by_scope {
        for (target, weight) in entries {
            if target == keep {
                continue;
            }
            if target == PRUNING_NODE {
                // No entry reads as 0 (section 31.4): the lesser of the
                // two never moves the element kept toward pruning.
                let held = part(raw, scope, keep, PRUNING_NODE)?;
                let lesser = held.unwrap_or(0.0).min(weight);
                if held.is_some() || lesser != 0.0 {
                    put_part(raw, scope, keep, PRUNING_NODE, lesser)?;
                }
            } else {
                let to = if target == drop { keep } else { target };
                let held = part(raw, scope, keep, to)?.unwrap_or(0.0);
                put_part(raw, scope, keep, to, held + weight)?;
            }
        }
    }
    // What `keep` held to `drop` is dropped, in every record.
    let mut holders: BTreeSet<NodeId> = BTreeSet::from([keep]);
    // A weight another element holds to `drop` counts from now on as a
    // weight to `keep`.
    for entry in raw.weights_to(drop)? {
        if entry.owner == drop || entry.owner == keep {
            continue;
        }
        let held = part(raw, ScopeId::ROOT, entry.owner, keep)?.unwrap_or(0.0);
        put_part(raw, ScopeId::ROOT, entry.owner, keep, held + entry.weight)?;
        holders.insert(entry.owner);
    }
    for entry in raw.layers_to(drop)? {
        if entry.owner == drop || entry.owner == keep {
            continue;
        }
        let held = part(raw, entry.scope, entry.owner, keep)?.unwrap_or(0.0);
        put_part(raw, entry.scope, entry.owner, keep, held + entry.weight)?;
        holders.insert(entry.owner);
    }
    for holder in holders {
        forget_entries_to(raw, holder, drop)?;
    }
    raw.delete_row(drop)?;
    raw.delete_layers_of(drop)?;
    raw.delete_records_of(drop)?;
    Ok(())
}

/// What the view seated in a scope with this closure reads toward the
/// pruning node for an element it sees: what the record of each loaded
/// scope that sees the element holds, and for an element that shadows
/// another what the same view reads for that one (section 31.5). No sibling
/// lends toward the pruning node.
fn prune_weight_seated(
    raw: &dyn Txn,
    scopes: &crate::scopes::Scopes,
    closure: &BTreeSet<ScopeId>,
    node: &ElementNode,
    depth: usize,
) -> StoreResult<f64> {
    let mut sum = 0.0;
    for loaded in closure {
        // Only a scope that sees the element holds a part of it.
        if scopes.closure(*loaded).contains(&node.scope) {
            sum += part(raw, *loaded, node.node, PRUNING_NODE)?.unwrap_or(0.0);
        }
    }
    if depth < crate::scopes::SHADOW_DEPTH
        && let Some(of) = node.shadows
        && let Some(shadowed) = raw.element_node(of)?
    {
        sum += prune_weight_seated(raw, scopes, closure, &shadowed, depth + 1)?;
    }
    Ok(sum)
}

/// The least effective `prune_weight` of an element among the views that
/// see it: those seated in its own scope and in every scope that has a
/// record for it (section 31.9). Stage D reads this, so that an element
/// loses nothing while any view holds it below the line (section 31.12,
/// rule 25). A record left in a scope that no longer sees the element,
/// after it was moved, takes no part: it does nothing (section 31.3).
pub fn least_prune_weight(
    txn: &dyn Txn,
    scopes: &crate::scopes::Scopes,
    node: &ElementNode,
) -> StoreResult<f64> {
    let raw = txn.unviewed();
    let mut seats: Vec<ScopeId> = vec![node.scope];
    for record in raw.records_of(node.node)? {
        seats.push(record.scope);
    }
    for entry in raw.layers_of(node.node)? {
        seats.push(entry.scope);
    }
    seats.sort_unstable();
    seats.dedup();
    let mut least: Option<f64> = None;
    for seat in seats {
        let closure = scopes.closure(seat);
        if !closure.contains(&node.scope) {
            continue;
        }
        let sum = prune_weight_seated(raw, scopes, &closure, node, 0)?;
        least = Some(least.map_or(sum, |held: f64| held.min(sum)));
    }
    Ok(least.unwrap_or(0.0))
}
