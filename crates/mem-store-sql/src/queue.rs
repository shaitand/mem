// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The line of writers (SPEC.md sections 22.1, rule 3, and 22.2): under an
//! engine that takes one writer at a time, write transactions are taken in
//! the order they arrive and none is starved.
//!
//! The engine's own lock gives no order: a writer that asks again at the
//! wrong moments can be passed over for seconds. So the store hands out the
//! turn to write itself. Each writer takes a ticket when it arrives and is
//! served when every earlier ticket has been served or has given up. Only
//! the writer whose turn it is touches the engine's write lock, so that lock
//! is never contested.
//!
//! A wait is bounded. A writer that is not served within the bound leaves
//! the line and is told so; the store reports that as a conflict, and the
//! operation is run again.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// Why a writer was not given its turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The turn is held by this very thread: waiting could never end.
    SameThread,
    /// The bound on the wait passed.
    TimedOut,
}

/// What the line has done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct QueueStats {
    /// How many turns were given.
    pub turns: u64,
    /// The longest any writer waited for its turn.
    pub longest_wait: Duration,
    /// How many writers left the line because their wait passed the bound.
    pub gave_up: u64,
}

struct State {
    /// The ticket the next arrival takes.
    next_ticket: u64,
    /// The tickets waiting, the earliest first.
    waiting: VecDeque<u64>,
    /// The thread whose turn it is, if it is anyone's.
    holder: Option<ThreadId>,
    stats: QueueStats,
}

/// The line of writers of one store.
pub(crate) struct WriterQueue {
    state: Mutex<State>,
    changed: Condvar,
}

/// The turn to write. It is given back when this is dropped.
pub(crate) struct Turn<'q> {
    queue: &'q WriterQueue,
}

impl WriterQueue {
    pub(crate) fn new() -> Self {
        WriterQueue {
            state: Mutex::new(State {
                next_ticket: 0,
                waiting: VecDeque::new(),
                holder: None,
                stats: QueueStats::default(),
            }),
            changed: Condvar::new(),
        }
    }

    /// The lock. Nothing done under it can panic half way, so the state
    /// behind a poisoned lock is still whole.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Joins the line and waits for the turn to write, at most `wait`.
    pub(crate) fn take(&self, wait: Duration) -> Result<Turn<'_>, Refused> {
        let me = std::thread::current().id();
        let arrived = Instant::now();
        let mut state = self.lock();
        if state.holder == Some(me) {
            return Err(Refused::SameThread);
        }
        let ticket = state.next_ticket;
        state.next_ticket = state.next_ticket.wrapping_add(1);
        state.waiting.push_back(ticket);
        loop {
            if state.holder.is_none() && state.waiting.front() == Some(&ticket) {
                state.waiting.pop_front();
                state.holder = Some(me);
                state.stats.turns += 1;
                state.stats.longest_wait = state.stats.longest_wait.max(arrived.elapsed());
                return Ok(Turn { queue: self });
            }
            let Some(left) = wait.checked_sub(arrived.elapsed()) else {
                state.waiting.retain(|waiting| *waiting != ticket);
                state.stats.gave_up += 1;
                state.stats.longest_wait = state.stats.longest_wait.max(arrived.elapsed());
                drop(state);
                // The one behind may now be at the front.
                self.changed.notify_all();
                return Err(Refused::TimedOut);
            };
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Whether the turn to write is held by the calling thread.
    pub(crate) fn held_by_this_thread(&self) -> bool {
        self.lock().holder == Some(std::thread::current().id())
    }

    /// What the line has done so far.
    pub(crate) fn stats(&self) -> QueueStats {
        self.lock().stats
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.queue.lock().holder = None;
        self.queue.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn r22_1_3_writers_are_taken_in_the_order_they_arrive() {
        let queue = Arc::new(WriterQueue::new());
        let order = Arc::new(Mutex::new(Vec::new()));
        // Hold the turn while the others arrive one by one.
        let first = queue.take(LONG).unwrap();
        let mut threads = Vec::new();
        for n in 0..12_usize {
            let theirs = Arc::clone(&queue);
            let order = Arc::clone(&order);
            threads.push(std::thread::spawn(move || {
                let turn = theirs.take(LONG).unwrap();
                order.lock().unwrap().push(n);
                drop(turn);
            }));
            // Wait until this one is in the line before the next arrives.
            while queue.lock().waiting.len() != n + 1 {
                std::thread::yield_now();
            }
        }
        drop(first);
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(*order.lock().unwrap(), (0..12).collect::<Vec<_>>());
        assert_eq!(queue.stats().turns, 13);
        assert_eq!(queue.stats().gave_up, 0);
    }

    #[test]
    fn r22_1_3_only_one_writer_has_the_turn_at_a_time() {
        let queue = Arc::new(WriterQueue::new());
        let inside = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for _ in 0..8 {
            let queue = Arc::clone(&queue);
            let inside = Arc::clone(&inside);
            threads.push(std::thread::spawn(move || {
                for _ in 0..200 {
                    let turn = queue.take(LONG).unwrap();
                    assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0);
                    std::thread::yield_now();
                    assert_eq!(inside.fetch_sub(1, Ordering::SeqCst), 1);
                    drop(turn);
                }
            }));
        }
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(queue.stats().turns, 1600);
    }

    #[test]
    fn r22_1_3_a_wait_is_bounded_and_the_one_behind_is_still_served() {
        let queue = Arc::new(WriterQueue::new());
        let held = queue.take(LONG).unwrap();
        let patient = {
            let queue = Arc::clone(&queue);
            std::thread::spawn(move || {
                // Arrives second, gives up.
                let short = queue.take(Duration::from_millis(50));
                assert_eq!(short.err(), Some(Refused::TimedOut));
            })
        };
        while queue.lock().waiting.is_empty() {
            std::thread::yield_now();
        }
        let behind = {
            let queue = Arc::clone(&queue);
            std::thread::spawn(move || queue.take(LONG).map(drop))
        };
        patient.join().unwrap();
        assert_eq!(queue.stats().gave_up, 1);
        drop(held);
        assert_eq!(behind.join().unwrap(), Ok(()));
        assert!(queue.stats().longest_wait >= Duration::from_millis(50));
    }

    #[test]
    fn a_thread_that_holds_the_turn_is_told_at_once_that_it_cannot_wait_for_it() {
        let queue = WriterQueue::new();
        let held = queue.take(LONG).unwrap();
        assert!(queue.held_by_this_thread());
        let started = Instant::now();
        assert_eq!(queue.take(LONG).err(), Some(Refused::SameThread));
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(held);
        assert!(!queue.held_by_this_thread());
        assert!(queue.take(LONG).is_ok());
    }
}
