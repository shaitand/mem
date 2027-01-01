// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Moving averages and settling (SPEC.md section 15, the part before the fade
//! tool).
//!
//! Everything attention adds to an element is tracked so that it can be
//! undone. No list of movements is kept: only movements enter a moving
//! average. The tracked quantities of an element are the fall in
//! `prune_weight` (`away`, the average of the entry toward the pruning
//! node), the gain in strength (`gain`, the average of the entry toward the
//! element itself), and the gain in each other entry of its row.

use mem_types::{ElementNode, MovingAverage, NodeId, PRUNING_NODE, StoreResult, Txn, WeightEntry};

/// Enters one value into a moving average (section 15, "Entering a value").
/// A value enters only if it is greater than 0: a quantity that did not move
/// does not dilute its own average.
///
/// - while `n < X`: `avg = (avg × n + value) / (n + 1)`, and `n + 1`;
/// - after that: `avg += (value - avg) / X`, `n` stays at `X`, and the
///   average is marked `passed`.
pub fn enter(average: &mut MovingAverage, value: f64, x: u64) {
    // A NaN is kept out too.
    if value.is_nan() || value <= 0.0 {
        return;
    }
    let x = x.max(1);
    if average.n < x {
        let n = average.n as f64;
        average.avg = (average.avg * n + value) / (n + 1.0);
        average.n += 1;
    } else {
        average.avg += (value - average.avg) / x as f64;
        average.n = x;
        average.passed = true;
    }
}

/// The window of an average: `avg × n`, what the fade tool takes back
/// (section 15, "The window").
pub fn window(average: &MovingAverage) -> f64 {
    average.avg * average.n as f64
}

/// Takes an amount off an entry that attention had added to, not below 0
/// (section 14.2). What is taken leaves the entry's window with it, so
/// that a fade call does not take it back a second time. Gives what was
/// taken.
pub fn lower(entry: &mut WeightEntry, amount: f64) -> f64 {
    let taken = amount.min(entry.weight.max(0.0));
    if taken.is_nan() || taken <= 0.0 {
        return 0.0;
    }
    entry.weight -= taken;
    lower_average(&mut entry.average, taken);
    taken
}

/// Takes an amount out of the window of a moving average, not below 0.
pub fn lower_average(average: &mut MovingAverage, taken: f64) {
    if average.n > 0 {
        average.avg = (average.avg - taken / average.n as f64).max(0.0);
    }
}

/// The entry of a row, or an entry at 0 where the row has none.
pub fn entry_or_zero(txn: &dyn Txn, owner: NodeId, target: NodeId) -> StoreResult<WeightEntry> {
    Ok(txn.weight(owner, target)?.unwrap_or(WeightEntry {
        owner,
        target,
        weight: 0.0,
        average: MovingAverage::default(),
    }))
}

/// Settles an element (section 15, "Settling"), on the entry toward the
/// pruning node and the node row it is handed; the caller writes both.
///
/// If `prune_weight` is above `settle_base` by `t` and `away.n > 0`,
/// `away.avg` is lowered by `t / away.n`, not below 0: a drift toward
/// pruning is not undone twice. If it is below, the difference is the value
/// entered in `away`. Then `settle_base = prune_weight`.
pub fn settle_in_place(prune: &mut WeightEntry, node: &mut ElementNode, x: u64) {
    let difference = prune.weight - node.settle_base;
    if difference > 0.0 {
        if prune.average.n > 0 {
            prune.average.avg = (prune.average.avg - difference / prune.average.n as f64).max(0.0);
        }
    } else if difference < 0.0 {
        enter(&mut prune.average, -difference, x);
    }
    node.settle_base = prune.weight;
}

/// Settles an element against the store: reads the entry toward the pruning
/// node, settles, and writes the entry back when it changed. The node row is
/// changed in place and written by the caller.
pub fn settle(txn: &mut dyn Txn, node: &mut ElementNode, x: u64) -> StoreResult<()> {
    let mut prune = entry_or_zero(txn, node.node, PRUNING_NODE)?;
    if prune.weight == node.settle_base {
        return Ok(());
    }
    let before = prune;
    settle_in_place(&mut prune, node, x);
    if prune != before {
        txn.put_weight(&prune)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn average(avg: f64, n: u64, passed: bool) -> MovingAverage {
        MovingAverage { avg, n, passed }
    }

    #[test]
    fn r15_entering_1_only_a_value_above_0_enters() {
        let mut a = average(2.0, 2, false);
        enter(&mut a, 0.0, 5);
        enter(&mut a, -1.0, 5);
        enter(&mut a, f64::NAN, 5);
        assert_eq!(a, average(2.0, 2, false));
    }

    #[test]
    fn r15_window_1_until_passed_the_window_is_exactly_the_sum_entered() {
        let mut a = MovingAverage::default();
        for value in [0.25, 0.5, 1.0, 0.125] {
            enter(&mut a, value, 5);
        }
        assert_eq!(a.n, 4);
        assert!(!a.passed);
        assert_eq!(window(&a), 1.875);
    }

    #[test]
    fn r15_entering_3_after_x_values_the_count_stays_and_the_average_is_marked_passed() {
        let mut a = MovingAverage::default();
        for _ in 0..3 {
            enter(&mut a, 1.0, 3);
        }
        assert_eq!((a.n, a.passed), (3, false));
        enter(&mut a, 4.0, 3);
        assert_eq!((a.n, a.passed), (3, true));
        assert_eq!(a.avg, 2.0);
        // Each new entry counts whole and what was held is scaled by 1 - 1/X.
        assert_eq!(window(&a), 4.0 + 3.0 * (1.0 - 1.0 / 3.0));
    }

    #[test]
    fn r15_window_2_once_passed_the_window_is_never_more_than_everything_entered() {
        let mut a = MovingAverage::default();
        let mut entered = 0.0;
        for i in 0..40u32 {
            let value = f64::from(i % 7 + 1) * 0.1;
            entered += value;
            enter(&mut a, value, 5);
            assert!(window(&a) <= entered + 1e-12);
        }
        assert!(a.passed);
    }

    #[test]
    fn r15_settling_1_a_fall_enters_away_and_a_rise_lowers_it_not_below_0() {
        let mut prune = WeightEntry {
            weight: -0.5,
            ..WeightEntry::default()
        };
        let mut node = ElementNode::default();
        settle_in_place(&mut prune, &mut node, 5);
        assert_eq!(prune.average, average(0.5, 1, false));
        assert_eq!(node.settle_base, -0.5);

        // A drift toward pruning of 0.2 is taken out of what can be undone.
        prune.weight = -0.3;
        settle_in_place(&mut prune, &mut node, 5);
        assert!((window(&prune.average) - 0.3).abs() < 1e-12);
        assert_eq!(node.settle_base, -0.3);

        // A larger drift empties the average and goes no further.
        prune.weight = 2.0;
        settle_in_place(&mut prune, &mut node, 5);
        assert_eq!(prune.average.avg, 0.0);
        assert_eq!(node.settle_base, 2.0);
    }

    #[test]
    fn r15_settling_2_settling_twice_changes_nothing_more() {
        let mut prune = WeightEntry {
            weight: -1.0,
            ..WeightEntry::default()
        };
        let mut node = ElementNode::default();
        settle_in_place(&mut prune, &mut node, 5);
        let (after, base) = (prune, node.settle_base);
        settle_in_place(&mut prune, &mut node, 5);
        assert_eq!((prune, node.settle_base), (after, base));
    }
}
