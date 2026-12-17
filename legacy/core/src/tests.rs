// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! One test per rule, each named for the behaviour it pins and written to
//! fail if the rule is broken. Numbers in the assertions follow from the
//! values of section 14 and from the shares the test itself hands over.
//!
//! `attention`: what measured attention adds, ties, responses, the table of
//! section 6, rescue, cooling off. `period`: rating, valence, salience and
//! the moving averages. `fade`: the fade tool. `surfacing`: order, groups,
//! thresholds, traces. `idle`: the idle pass. `store`: versions, save and
//! load, bounds. `params`: every chosen value is read from `Params`.

use super::*;

mod attention;
mod fade;
mod idle;
mod params;
mod period;
mod store;
mod surfacing;

const C: u32 = 1;
const NOTE: Response = Response::Note;
const USED: Response = Response::Used;
const FOLLOWED: Response = Response::Followed;
const ADAPTED: Response = Response::Adapted;
const DECLINED: Response = Response::Declined;
const NA: Response = Response::NotApplicable;
const LATER: Response = Response::Later { periods: None, cue: None };
const RESPONSES: [Response; 9] = [NOTE, USED, LATER, Response::Resolve, FOLLOWED, ADAPTED, DECLINED, NA, Response::Revise];

/// The values of section 14: ten turns to a period.
fn eng() -> Engine {
    Engine::new(Params::default())
}

/// One round to a period, as the live test runs.
fn rounds() -> Engine {
    Engine::new(Params::per_round())
}

/// An engine in which something was attended in a period already closed, so
/// that being passed over costs: `s_mean` is 0.2, and an element of strength
/// 1 that is passed over moves by 0.1.
fn primed() -> Engine {
    let mut e = eng();
    e.add_item(Kind::Fact, None, &[90]);
    e.s_mean = 0.2;
    e.s_n = 1;
    e
}

fn fact(e: &mut Engine) -> usize {
    e.add_item(Kind::Fact, None, &[C])
}

fn procedure(e: &mut Engine) -> usize {
    e.add_item(Kind::Procedure, None, &[C])
}

/// Shown on cue C, with this share of the round's thinking.
fn cued(id: usize, s: f64) -> Occasion {
    Occasion::cued(id, C, s)
}

/// Shown on cue C and not attended, with a failed check: a miss for a
/// procedure.
fn miss(id: usize) -> Occasion {
    cued(id, 0.0).complied(Complied::No)
}

fn ids(v: &[Shown]) -> Vec<usize> {
    v.iter().map(|s| s.id).collect()
}

/// Closes enough unrated periods that nothing made so far is still recent.
fn age(e: &mut Engine) {
    for _ in 0..=e.p.near {
        e.close_period(None);
    }
}

/// One round on these cues that is also one period.
fn round(e: &mut Engine, cues: &[u32], occs: &[Occasion], r: i8) -> (TurnReport, Closed) {
    e.begin_turn(cues);
    e.close_round(occs, Some(r))
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}
