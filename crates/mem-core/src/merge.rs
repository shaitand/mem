// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! `mem merge KEEP DROP` (SPEC.md section 32.4): two elements that say one
//! thing become one, and nothing either earned is lost (section 23, rule
//! 33).

use crate::rows;
use crate::scopes::{self, Scopes};
use crate::shared;
use mem_types::{
    ElementId, ElementNode, ElementState, ErrorCode, Holder, MemError, MemResult, NodeId, Txn,
};

fn bad(message: impl Into<String>) -> MemError {
    MemError::refused(ErrorCode::BadArgument, message)
}

/// The two elements of a merge, checked: both visible and live, two
/// elements of one kind, `keep` visible wherever `drop` is, and the scopes
/// of both held `full`.
pub fn check(
    txn: &dyn Txn,
    keep: ElementId,
    drop: ElementId,
) -> MemResult<(ElementNode, ElementNode)> {
    let (keep, _) = rows::resolve_element(txn, keep)?;
    let (drop, _) = rows::resolve_element(txn, drop)?;
    if keep.node == drop.node {
        return Err(bad("a merge names two elements"));
    }
    rows::require_live(&keep)?;
    rows::require_live(&drop)?;
    if keep.kind != drop.kind {
        return Err(bad(format!(
            "a {} cannot be merged into a {}",
            drop.kind.as_str(),
            keep.kind.as_str()
        )));
    }
    let all = Scopes::read(txn)?;
    if !all.closure(drop.scope).contains(&keep.scope) {
        return Err(bad(format!(
            "the element kept must be visible wherever the other is: {} is not seen from {}",
            all.name_of(keep.scope),
            all.name_of(drop.scope)
        )));
    }
    scopes::require_full(txn, keep.scope)?;
    scopes::require_full(txn, drop.scope)?;
    Ok((keep, drop))
}

/// Merges `drop` into `keep`: in each scope that has a record for `drop`
/// its entries are added to `keep`'s record there, strength to strength,
/// and the entry toward the pruning node becomes the lesser of the two;
/// a weight another element holds to `drop` counts as a weight to `keep`;
/// `drop` becomes `superseded` and names `keep`. Gives the node kept.
pub fn apply(txn: &mut dyn Txn, keep: ElementId, drop: ElementId) -> MemResult<NodeId> {
    let (keep, drop) = check(txn, keep, drop)?;
    shared::merge_records(txn, keep.node, drop.node)?;
    // What found `drop` by meaning or by words finds `keep` from now on.
    let raw = txn.unviewed_mut();
    for pair in raw.pairs_of(drop.node)? {
        raw.delete_pair(pair.a, pair.b)?;
    }
    raw.delete_words_of(Holder::Element(drop.node))?;
    raw.delete_element_vector(drop.node)?;
    for mut version in raw.element_versions_of(drop.node)? {
        if !version.superseded {
            version.superseded = true;
            raw.put_element_version(&version)?;
        }
    }
    // The node row is written whole: the element is the same in every
    // view, and the view fields kept for it went with its records.
    let mut row = raw.element_node(drop.node)?.unwrap_or_else(|| drop.clone());
    row.state = ElementState::Superseded;
    row.merged_into = Some(keep.node);
    row.flagged = false;
    row.marked = false;
    row.lease_until = None;
    row.lease_trigger = None;
    row.lease_c = None;
    raw.put_element_node(&row)?;
    scopes::forget(txn, drop.node)?;
    Ok(keep.node)
}
