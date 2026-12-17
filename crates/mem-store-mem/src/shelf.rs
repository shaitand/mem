// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! One table held in memory, and one transaction's view of it
//! (SPEC.md section 22.1, rules 2 and 3).
//!
//! A [`Shelf`] is the committed rows of a table. A transaction takes an
//! [`Overlay`] of it when it begins: a shared, unchanging picture of the rows
//! as they stood, plus the transaction's own changes on top. Nothing reaches
//! the shelf until the transaction commits.
//!
//! A conflict is found by row: the shelf remembers, for each key, the stamp
//! of the commit that last wrote it. A transaction that wrote a key whose
//! stamp is later than the moment the transaction began has lost.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::collections::btree_map;
use std::iter::Peekable;
use std::ops::RangeBounds;
use std::sync::Arc;

/// The committed rows of one table.
pub(crate) struct Shelf<K, V> {
    rows: Arc<BTreeMap<K, V>>,
    /// For each key written since the store was last quiet, the stamp of the
    /// commit that last wrote or deleted it.
    stamps: BTreeMap<K, u64>,
}

impl<K, V> Default for Shelf<K, V> {
    fn default() -> Self {
        Shelf {
            rows: Arc::new(BTreeMap::new()),
            stamps: BTreeMap::new(),
        }
    }
}

impl<K: Ord + Clone, V: Clone> Shelf<K, V> {
    /// A transaction's view: the rows as they stand now, and no changes.
    pub(crate) fn overlay(&self) -> Overlay<K, V> {
        Overlay {
            base: Arc::clone(&self.rows),
            changes: BTreeMap::new(),
        }
    }

    /// Whether a commit after `since` wrote a key this overlay also wrote.
    pub(crate) fn conflicts_with(&self, overlay: &Overlay<K, V>, since: u64) -> bool {
        overlay
            .changes
            .keys()
            .any(|key| self.stamps.get(key).is_some_and(|stamp| *stamp > since))
    }

    /// Makes an overlay's changes the committed rows, under this stamp.
    pub(crate) fn apply(&mut self, overlay: Overlay<K, V>, stamp: u64) {
        if overlay.changes.is_empty() {
            return;
        }
        // Copies the table only if a transaction still reads the old rows.
        let rows = Arc::make_mut(&mut self.rows);
        for (key, change) in overlay.changes {
            match change {
                Some(value) => {
                    rows.insert(key.clone(), value);
                }
                None => {
                    rows.remove(&key);
                }
            }
            self.stamps.insert(key, stamp);
        }
    }

    /// Forgets the stamps. Right only when no transaction is open: one that
    /// begins later cannot lose to a commit made before it began.
    pub(crate) fn forget_stamps(&mut self) {
        self.stamps.clear();
    }

    /// The greatest committed key.
    pub(crate) fn last_key(&self) -> Option<&K> {
        self.rows.keys().next_back()
    }

    /// How many stamps are held. For tests.
    #[cfg(test)]
    pub(crate) fn stamps_held(&self) -> usize {
        self.stamps.len()
    }
}

/// One transaction's view of one table: the rows as they stood when it
/// began, with its own writes and deletions on top.
pub(crate) struct Overlay<K, V> {
    base: Arc<BTreeMap<K, V>>,
    /// `Some` is a row written; `None` is a row deleted.
    changes: BTreeMap<K, Option<V>>,
}

impl<K, V> Default for Overlay<K, V> {
    /// A view of an empty table with no changes: what is left behind when a
    /// transaction's view is taken out of it to be committed.
    fn default() -> Self {
        Overlay {
            base: Arc::new(BTreeMap::new()),
            changes: BTreeMap::new(),
        }
    }
}

impl<K: Ord + Clone, V: Clone> Overlay<K, V> {
    /// The row with this key, as the transaction sees it.
    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        match self.changes.get(key) {
            Some(change) => change.as_ref(),
            None => self.base.get(key),
        }
    }

    /// Writes a row.
    pub(crate) fn put(&mut self, key: K, value: V) {
        self.changes.insert(key, Some(value));
    }

    /// Deletes a row. Deleting a row that is not there changes nothing and
    /// is not counted as a write.
    pub(crate) fn delete(&mut self, key: &K) {
        if self.get(key).is_some() {
            self.changes.insert(key.clone(), None);
        }
    }

    /// The rows whose keys lie in a range, in ascending order of key.
    pub(crate) fn range<R>(&self, range: R) -> Merged<'_, K, V>
    where
        R: RangeBounds<K> + Clone,
    {
        Merged {
            base: self.base.range(range.clone()).peekable(),
            changes: self.changes.range(range).peekable(),
        }
    }

    /// Every row, in ascending order of key.
    pub(crate) fn iter(&self) -> Merged<'_, K, V> {
        self.range(..)
    }

    /// The rows after a key (or from the start), in ascending order.
    pub(crate) fn after(&self, after: Option<&K>) -> Merged<'_, K, V> {
        match after {
            Some(key) => self.range((
                std::ops::Bound::Excluded(key.clone()),
                std::ops::Bound::Unbounded,
            )),
            None => self.iter(),
        }
    }
}

/// The rows of a table as a transaction sees them: the picture it began
/// with, merged with its own changes.
pub(crate) struct Merged<'a, K, V> {
    base: Peekable<btree_map::Range<'a, K, V>>,
    changes: Peekable<btree_map::Range<'a, K, Option<V>>>,
}

impl<'a, K: Ord, V> Iterator for Merged<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match (self.base.peek(), self.changes.peek()) {
                (None, None) => return None,
                (Some(_), None) => return self.base.next(),
                (None, Some(_)) => {}
                (Some((base_key, _)), Some((change_key, _))) => match base_key.cmp(change_key) {
                    Ordering::Less => return self.base.next(),
                    Ordering::Equal => {
                        // The change stands in place of the old row.
                        self.base.next();
                    }
                    Ordering::Greater => {}
                },
            }
            if let Some((key, Some(value))) = self.changes.next() {
                return Some((key, value));
            }
            // The change was a deletion: go on to the next key.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shelf_of(rows: &[(u32, &str)]) -> Shelf<u32, String> {
        let mut shelf = Shelf::default();
        let mut first = shelf.overlay();
        for (k, v) in rows {
            first.put(*k, (*v).to_owned());
        }
        shelf.apply(first, 1);
        shelf
    }

    fn seen(overlay: &Overlay<u32, String>) -> Vec<(u32, String)> {
        overlay.iter().map(|(k, v)| (*k, v.clone())).collect()
    }

    #[test]
    fn r22_1_3_an_overlay_keeps_the_picture_it_began_with() {
        let mut shelf = shelf_of(&[(1, "a"), (2, "b")]);
        let early = shelf.overlay();
        let mut later = shelf.overlay();
        later.put(2, "changed".to_owned());
        later.put(3, "c".to_owned());
        later.delete(&1);
        shelf.apply(later, 2);
        assert_eq!(seen(&early), [(1, "a".to_owned()), (2, "b".to_owned())]);
        assert_eq!(early.get(&3), None);
        let fresh = shelf.overlay();
        assert_eq!(
            seen(&fresh),
            [(2, "changed".to_owned()), (3, "c".to_owned())]
        );
    }

    #[test]
    fn r22_1_2_an_overlay_s_own_writes_are_seen_by_it_and_by_no_other() {
        let shelf = shelf_of(&[(1, "a"), (3, "c"), (5, "e")]);
        let mut mine = shelf.overlay();
        let other = shelf.overlay();
        mine.put(2, "b".to_owned());
        mine.put(3, "C".to_owned());
        mine.delete(&5);
        mine.put(6, "f".to_owned());
        assert_eq!(
            seen(&mine),
            [
                (1, "a".to_owned()),
                (2, "b".to_owned()),
                (3, "C".to_owned()),
                (6, "f".to_owned())
            ]
        );
        assert_eq!(mine.get(&5), None);
        assert_eq!(mine.get(&3).map(String::as_str), Some("C"));
        assert_eq!(
            seen(&other),
            [
                (1, "a".to_owned()),
                (3, "c".to_owned()),
                (5, "e".to_owned())
            ]
        );
    }

    #[test]
    fn a_row_deleted_and_written_again_is_there_and_a_row_written_and_deleted_is_not() {
        let shelf = shelf_of(&[(1, "a")]);
        let mut o = shelf.overlay();
        o.delete(&1);
        assert_eq!(seen(&o), []);
        o.put(1, "again".to_owned());
        assert_eq!(seen(&o), [(1, "again".to_owned())]);
        o.put(2, "new".to_owned());
        o.delete(&2);
        assert_eq!(seen(&o), [(1, "again".to_owned())]);
    }

    #[test]
    fn ranges_and_pages_merge_both_sides_in_key_order() {
        let shelf = shelf_of(&[(10, "a"), (20, "b"), (30, "c"), (40, "d")]);
        let mut o = shelf.overlay();
        o.put(25, "x".to_owned());
        o.delete(&30);
        o.put(45, "y".to_owned());
        let keys = |it: Merged<'_, u32, String>| it.map(|(k, _)| *k).collect::<Vec<_>>();
        assert_eq!(keys(o.range(20..=40)), [20, 25, 40]);
        assert_eq!(keys(o.range(21..30)), [25]);
        assert_eq!(keys(o.after(Some(&20))), [25, 40, 45]);
        assert!(keys(o.after(Some(&45))).is_empty());
        assert_eq!(keys(o.after(None)), [10, 20, 25, 40, 45]);
        assert_eq!(o.after(None).take(2).count(), 2);
    }

    #[test]
    fn r22_1_3_a_conflict_is_a_key_written_by_a_commit_made_after_the_overlay_began() {
        let mut shelf = shelf_of(&[(1, "a"), (2, "b")]);
        // Both begin when the last commit had stamp 1.
        let mut first = shelf.overlay();
        let mut second = shelf.overlay();
        let mut third = shelf.overlay();
        first.put(1, "first".to_owned());
        second.put(1, "second".to_owned());
        third.put(2, "third".to_owned());
        assert!(!shelf.conflicts_with(&first, 1));
        shelf.apply(first, 2);
        assert!(shelf.conflicts_with(&second, 1), "the same row");
        assert!(!shelf.conflicts_with(&third, 1), "another row");
        // A transaction that begins after that commit does not lose to it.
        let mut fourth = shelf.overlay();
        fourth.put(1, "fourth".to_owned());
        assert!(!shelf.conflicts_with(&fourth, 2));
    }

    #[test]
    fn r22_1_3_deleting_and_writing_the_same_row_conflict_too() {
        let mut shelf = shelf_of(&[(1, "a")]);
        let mut deleter = shelf.overlay();
        let mut writer = shelf.overlay();
        deleter.delete(&1);
        writer.put(1, "kept".to_owned());
        shelf.apply(deleter, 2);
        assert!(shelf.conflicts_with(&writer, 1));
    }

    #[test]
    fn deleting_a_row_that_is_not_there_is_not_a_write() {
        let mut shelf = shelf_of(&[(1, "a")]);
        let mut idle = shelf.overlay();
        idle.delete(&9);
        let mut writer = shelf.overlay();
        writer.put(9, "new".to_owned());
        shelf.apply(writer, 2);
        assert!(!shelf.conflicts_with(&idle, 1));
    }

    #[test]
    fn stamps_can_be_forgotten_when_the_store_is_quiet() {
        let mut shelf = shelf_of(&[(1, "a")]);
        assert_eq!(shelf.stamps_held(), 1);
        shelf.forget_stamps();
        assert_eq!(shelf.stamps_held(), 0);
        assert_eq!(shelf.last_key(), Some(&1));
    }

    /// The overlay against a plain map, over a long fixed sequence of writes
    /// and deletions: whatever is done, both must list the same rows.
    #[test]
    fn an_overlay_agrees_with_a_plain_map_over_many_changes() {
        let mut shelf = shelf_of(&[(3, "base"), (8, "base"), (13, "base"), (21, "base")]);
        let mut model: BTreeMap<u32, String> = shelf
            .overlay()
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut next = || {
            // A fixed xorshift sequence: the test is the same every run.
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..40 {
            let mut overlay = shelf.overlay();
            for _ in 0..25 {
                let key = (next() % 24) as u32;
                if next() % 3 == 0 {
                    overlay.delete(&key);
                    model.remove(&key);
                } else {
                    let value = format!("v{}", next() % 1000);
                    overlay.put(key, value.clone());
                    model.insert(key, value);
                }
                let listed: Vec<_> = overlay.iter().map(|(k, v)| (*k, v.clone())).collect();
                let expected: Vec<_> = model.iter().map(|(k, v)| (*k, v.clone())).collect();
                assert_eq!(listed, expected);
                let low = (next() % 24) as u32;
                let high = low + (next() % 8) as u32;
                let ranged: Vec<_> = overlay.range(low..=high).map(|(k, _)| *k).collect();
                let expected: Vec<_> = model.range(low..=high).map(|(k, _)| *k).collect();
                assert_eq!(ranged, expected);
                assert_eq!(overlay.get(&key), model.get(&key));
            }
            shelf.apply(overlay, round + 2);
            let committed: Vec<_> = shelf
                .overlay()
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect();
            let expected: Vec<_> = model.iter().map(|(k, v)| (*k, v.clone())).collect();
            assert_eq!(committed, expected);
        }
    }
}
