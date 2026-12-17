// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Wiring check of the rules engine (`drain-core`) under the
//! measured-attention arithmetic, with no model in the loop.
//!
//! It checks the five things of section 12, part 1, that must never happen,
//! at the values of section 14, with one round to a period (as the live test
//! runs), and across joint random draws of every parameter. Every share,
//! response and rating is drawn at random, so nothing here says anything
//! about behaviour: the behaviour is what the live test measures.
//!
//! Nothing here reports a duration or a magnitude. What is reported is
//! whether each check held, in how many seeds and parameter draws, and the
//! counts of events that show a check was not empty. The run is
//! deterministic: every seed is a constant below.
//!
//! Usage: `drain-sim [output-file]`. The report goes to standard output and,
//! if a path is given, to that file as well.

use drain_core::*;
use std::fmt::Write as _;

const DRAW_SEED: u64 = 9000;
const CHECK_SEED: u64 = 40_000;
const DEFAULT_SEEDS: u64 = 20;
const CHECK_DRAWS: u64 = 200;
const TOL: f64 = 1e-9;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn f(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.f()
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        self.f() < p
    }
    fn pick<T: Copy>(&mut self, v: &[T]) -> T {
        v[self.below(v.len())]
    }
    /// A factor between 0.25 and 4, uniform in its logarithm.
    fn factor(&mut self) -> f64 {
        0.25 * 16f64.powf(self.f())
    }
    fn count(&mut self, v: usize, min: usize) -> usize {
        ((v as f64 * self.factor()).round() as usize).max(min)
    }
}

/// Every parameter the engine still has, scaled by its own factor between
/// 0.25 and 4.
///
/// ASSUMED: the specifications ask for joint random draws and name no
/// ranges. Counts are rounded and kept at 1 or more (REST and NEAR at 0 or
/// more, IDLE_B at 3 or more so that stage A has a place). Draws that break
/// an ordering the rules rely on are drawn again: F_WORK < F_GIST < F_STUB
/// < 1, H_MIN < H < H_MAX, SAL_DOWN < SAL_UP < 1. Every second draw has one
/// round to a period, as the live test runs; the others scale the period
/// length like any other count.
fn draw_params(rng: &mut Rng, per_round: bool) -> Params {
    let d = Params::default();
    loop {
        let p = Params {
            n_period: if per_round { 1 } else { rng.count(d.n_period as usize, 2) as u32 },
            rate_win: rng.count(d.rate_win, 1),
            s0: d.s0 * rng.factor(),
            t0: d.t0 * rng.factor(),
            x: rng.count(d.x as usize, 1) as u32,
            rescue_quiet: rng.count(d.rescue_quiet as usize, 1) as u32,
            e_pulse: d.e_pulse * rng.factor(),
            a_idle: d.a_idle * rng.factor(),
            r_max: rng.count(d.r_max as usize, 1) as u32,
            lease: rng.count(d.lease as usize, 1) as u32,
            rest: rng.count(d.rest as usize, 0) as u32,
            near: rng.count(d.near as usize, 0) as u32,
            gamma: d.gamma * rng.factor(),
            f_work: d.f_work * rng.factor(),
            f_gist: d.f_gist * rng.factor(),
            f_stub: d.f_stub * rng.factor(),
            h_start: d.h_start * rng.factor(),
            h_min: d.h_min * rng.factor(),
            h_max: d.h_max * rng.factor(),
            h_up: d.h_up * rng.factor(),
            h_down: d.h_down * rng.factor(),
            trace_life: rng.count(d.trace_life as usize, 1) as u32,
            k_prompt: rng.count(d.k_prompt, 1),
            idle_b: rng.count(d.idle_b, 3),
            idle_every: rng.count(d.idle_every as usize, 1) as u32,
            v_min: rng.count(d.v_min as usize, 1) as u32,
            v_margin: d.v_margin * rng.factor(),
            v_z: d.v_z * rng.factor(),
            sal_win: rng.count(d.sal_win, 1),
            sal_min: rng.count(d.sal_min, 1),
            sal_up: d.sal_up * rng.factor(),
            sal_down: d.sal_down * rng.factor(),
        };
        let ok = p.f_work < p.f_gist
            && p.f_gist < p.f_stub
            && p.f_stub < 1.0
            && p.h_min < p.h_start
            && p.h_start < p.h_max
            && p.sal_down < p.sal_up
            && p.sal_up < 1.0;
        if ok {
            return p;
        }
    }
}

const KINDS: [Kind; 4] = [Kind::Fact, Kind::Commitment, Kind::Procedure, Kind::Caution];
const COMPS: [Complied; 3] = [Complied::Yes, Complied::No, Complied::Unknown];
const RESPONSES: [Option<Response>; 11] = [
    None,
    None,
    Some(Response::Note),
    Some(Response::Used),
    Some(Response::Later { periods: None, cue: None }),
    Some(Response::Later { periods: Some(2), cue: None }),
    Some(Response::Resolve),
    Some(Response::Followed),
    Some(Response::Adapted),
    Some(Response::Declined),
    Some(Response::NotApplicable),
];

/// The weights of one element, and what stage D made of it.
#[derive(Clone, Debug, PartialEq)]
struct Weights {
    strength: f64,
    pw: f64,
    ties: Vec<(u32, f64)>,
    form: Form,
    state: State,
}

impl Weights {
    fn same_numbers(&self, o: &Weights) -> bool {
        self.strength == o.strength && self.pw == o.pw && self.ties == o.ties
    }
    fn tie(&self, cue: u32) -> f64 {
        self.ties.iter().find(|t| t.0 == cue).map_or(0.0, |t| t.1)
    }
}

fn weights(e: &Engine, id: usize) -> Weights {
    let it = &e.items[id];
    Weights {
        strength: it.strength,
        pw: it.prune_weight,
        ties: it.ties.iter().map(|t| (t.cue, t.weight)).collect(),
        form: it.form,
        state: it.state,
    }
}

fn all_weights(e: &Engine) -> Vec<Weights> {
    (0..e.items.len()).map(|i| weights(e, i)).collect()
}

/// Random starting weights: strength from S0 up, prune_weight inside work,
/// each own tie from T0 up.
fn random_start(e: &mut Engine, id: usize, rng: &mut Rng) {
    let p = e.p;
    let strength = rng.range(p.s0, 4.0 * p.s0);
    let pw = rng.range(0.0, 0.999 * e.work_limit());
    e.set_start(id, strength, pw);
    let cues: Vec<u32> = e.items[id].ties.iter().map(|t| t.cue).collect();
    for c in cues {
        let w = rng.range(p.t0, 3.0 * p.t0);
        e.set_tie(id, c, w);
    }
}

fn random_topic(rng: &mut Rng, topics: u32) -> Option<u32> {
    if rng.chance(0.75) {
        Some(rng.below(topics as usize) as u32)
    } else {
        None
    }
}

fn add_random(e: &mut Engine, rng: &mut Rng, topics: u32, cues: &[u32]) -> usize {
    let mut own = vec![rng.pick(cues)];
    if rng.chance(0.4) {
        own.push(rng.pick(cues));
    }
    let kind = rng.pick(&KINDS);
    let id = e.add_item(kind, random_topic(rng, topics), &own);
    random_start(e, id, rng);
    id
}

/// A random occasion for an element the engine showed: attended with
/// probability `attend`, with any response or none, and any `complied`.
fn random_occ(rng: &mut Rng, s: &Shown, attend: f64) -> Occasion {
    let before = if rng.chance(attend) { rng.range(0.02, 0.6) } else { 0.0 };
    let after = if attend > 0.0 && rng.chance(0.1) { rng.range(0.02, 0.3) } else { 0.0 };
    let mut o = Occasion::of(s, 0.0).split(before, after).complied(rng.pick(&COMPS)).repeating(rng.chance(0.2));
    o.response = rng.pick(&RESPONSES);
    o
}

/// Random occasions for the elements shown, each kept with probability `keep`.
fn random_occs(rng: &mut Rng, shown: &[Shown], keep: f64, attend: f64) -> Vec<Occasion> {
    let mut v = Vec::new();
    for s in shown {
        if rng.chance(keep) {
            v.push(random_occ(rng, s, attend));
        }
    }
    v
}

fn random_rating(rng: &mut Rng) -> Option<i8> {
    rng.pick(&[Some(-1), Some(0), Some(1), None])
}

fn random_outcome(rng: &mut Rng) -> IdleOutcome {
    match rng.below(6) {
        0 => IdleOutcome::Attended(rng.range(0.02, 0.5)),
        1 => IdleOutcome::Standing,
        2 => IdleOutcome::AttendedStanding(rng.range(0.02, 0.5)),
        _ => IdleOutcome::Nothing,
    }
}

/// A non-empty random subset.
fn random_cues(rng: &mut Rng, from: &[u32]) -> Vec<u32> {
    let mut v: Vec<u32> = from.iter().copied().filter(|_| rng.chance(0.5)).collect();
    if v.is_empty() {
        v.push(rng.pick(from));
    }
    v
}

/// Closes unrated periods until nothing made so far is recent.
fn age(e: &mut Engine) {
    for _ in 0..=e.p.near {
        e.close_period(None);
    }
}

/// Being passed over costs nothing until something has been attended
/// (live 9). One element on a cue of its own is attended once, so that the
/// checks below are not empty.
fn prime(e: &mut Engine, rng: &mut Rng) {
    let primer = e.add_item(Kind::Fact, None, &[8]);
    e.begin_turn(&[8]);
    e.end_turn(&[Occasion::cued(primer, 8, rng.range(0.1, 0.6))]);
    e.close_period(Some(0));
    age(e);
}

fn tol(v: f64) -> f64 {
    TOL * (1.0 + v.abs())
}

fn eq(a: f64, b: f64) -> bool {
    (a - b).abs() <= tol(a.abs().max(b.abs()))
}

/// The outcome of one check in one run: the first thing that went wrong, if
/// anything did, and counts of what was exercised.
struct Check {
    fail: Option<String>,
    n: Vec<u64>,
}

impl Check {
    fn new(counts: usize) -> Self {
        Check { fail: None, n: vec![0; counts] }
    }
    fn fail(&mut self, why: impl Into<String>) {
        if self.fail.is_none() {
            self.fail = Some(why.into());
        }
    }
}

// ---------------------------------------------------------------------- N1

/// Showing, time or rarity alone changes a weight.
/// Counts: showings with nothing else; ignored showings on an own cue;
/// quiet periods; rare elements compared; owed idle nudges seen in the quiet
/// periods.
fn n1(p: Params, seed: u64) -> Check {
    let mut rng = Rng(seed);
    let mut e = Engine::new(p);
    let mut c = Check::new(5);
    let fire = [1u32, 2, 3];
    for _ in 0..8 {
        add_random(&mut e, &mut rng, 3, &fire);
    }
    // Rare elements: their one cue never fires.
    let rare: Vec<usize> = (0..4).map(|_| add_random(&mut e, &mut rng, 3, &[9])).collect();
    age(&mut e);
    prime(&mut e, &mut rng);
    let rare_start: Vec<Weights> = rare.iter().map(|&i| weights(&e, i)).collect();

    // Showing with nothing else: no share for anything, any response.
    for _ in 0..80 {
        let cues = random_cues(&mut rng, &fire);
        let before = all_weights(&e);
        let shown = e.begin_turn(&cues);
        if all_weights(&e) != before {
            c.fail("being shown changed a weight");
        }
        c.n[0] += shown.len() as u64;
        let occs = random_occs(&mut rng, &shown, 0.8, 0.0);
        if e.end_turn(&occs).period_due {
            e.close_period(random_rating(&mut rng));
        }
        let after = all_weights(&e);
        for (i, (b, a)) in before.iter().zip(&after).enumerate() {
            let cued = shown.iter().any(|s| s.id == i && s.showing == Showing::Cued);
            if a.strength != b.strength || a.ties != b.ties {
                c.fail("a showing with no attention strengthened an element or a tie");
            }
            if a.pw < b.pw {
                c.fail("prune_weight fell with no attention");
            }
            if !cued && a.pw != b.pw {
                c.fail("an element with no showing on its own cue moved");
            }
            if cued && a.pw > b.pw {
                c.n[1] += 1;
            }
        }
    }

    // Time alone. The thresholds are first applied to what the showings
    // above did; after that, periods close with no occasion at all.
    e.stage_d();
    for _ in 0..60 {
        let before = all_weights(&e);
        e.close_period(random_rating(&mut rng));
        let mid = all_weights(&e);
        for (b, m) in before.iter().zip(&mid) {
            if !m.same_numbers(b) || m.form != b.form || (m.state == State::Pruned) != (b.state == State::Pruned) {
                c.fail("a period close with no occasion changed an element");
            }
        }
        let rep = e.idle_pass(|_, _| IdleOutcome::Nothing);
        let after = all_weights(&e);
        for (i, (m, a)) in mid.iter().zip(&after).enumerate() {
            // The one idle nudge owed for a cooling off that had already
            // happened is not time alone.
            if rep.nudged.contains(&i) {
                c.n[4] += 1;
                if a.strength != m.strength || a.ties != m.ties {
                    c.fail("an idle nudge changed strength or a tie");
                }
            } else if !a.same_numbers(m) || a.form != m.form || (a.state == State::Pruned) != (m.state == State::Pruned) {
                c.fail("an idle pass that drew nothing changed an element that was owed no nudge");
            }
        }
        c.n[2] += 1;
    }

    // Rarity: an element whose cue never fired stands exactly where it
    // started.
    for (k, &i) in rare.iter().enumerate() {
        if weights(&e, i) != rare_start[k] || e.items[i].shown_n != 0 {
            c.fail("a rare element moved");
        }
        c.n[3] += 1;
    }
    c
}

// ---------------------------------------------------------------------- N2

/// An item that is never shown, or whose cue never fires again, moves
/// toward pruning, other than by the one owed nudge or by `mem_fade`.
/// Counts: elements whose cue stopped; never-shown elements; owed nudges
/// after the stop; of those, cut at that nudge; fade calls after the stop
/// that raised prune_weight; of those, cut at the next stage D.
fn n2(p: Params, seed: u64) -> Check {
    let mut rng = Rng(seed);
    let mut e = Engine::new(p);
    let mut c = Check::new(6);
    let stopping: Vec<usize> = (0..6).map(|_| add_random(&mut e, &mut rng, 3, &[1])).collect();
    let never: Vec<usize> = (0..4).map(|_| add_random(&mut e, &mut rng, 3, &[9])).collect();
    let other: Vec<usize> = (0..6).map(|_| add_random(&mut e, &mut rng, 3, &[2, 3])).collect();
    age(&mut e);
    prime(&mut e, &mut rng);
    let never_start: Vec<Weights> = never.iter().map(|&i| weights(&e, i)).collect();

    // While cue 1 still fires: anything goes. Only this is held back: an
    // idle review of a never-shown element is not attended, so that the
    // check on it can be the strict one: it is exactly where it began.
    for _ in 0..70 {
        let cues = random_cues(&mut rng, &[1, 2, 3]);
        let shown = e.begin_turn(&cues);
        if rng.chance(0.15) {
            let id = if rng.chance(0.5) { rng.pick(&stopping) } else { rng.pick(&other) };
            e.mem_fade(id);
        }
        let mut occs = random_occs(&mut rng, &shown, 0.85, 0.3);
        if rng.chance(0.2) {
            // The stopping elements are never fetched: a fetch would tie
            // them to another cue, and that cue goes on firing.
            occs.push(Occasion::fetched(rng.pick(&other), &cues, rng.range(0.02, 0.4)));
        }
        if e.end_turn(&occs).period_due {
            e.close_period(random_rating(&mut rng));
            if rng.chance(0.4) {
                e.idle_pass(|it, _| if never.contains(&it.id) { IdleOutcome::Nothing } else { random_outcome(&mut rng) });
            }
        }
    }

    // Cue 1 fires for the last time. The open period is closed and the
    // thresholds are applied to what happened while it fired.
    e.close_period(random_rating(&mut rng));
    e.stage_d();
    let mut base: Vec<Weights> = stopping.iter().map(|&i| weights(&e, i)).collect();
    let mut nudges = vec![0u32; stopping.len()];
    let mut nudged_now = vec![false; stopping.len()];
    let mut faded = vec![false; stopping.len()];
    c.n[0] += stopping.iter().filter(|&&i| e.items[i].live()).count() as u64;

    for _ in 0..90 {
        let cues = random_cues(&mut rng, &[2, 3]);
        let shown = e.begin_turn(&cues);
        for s in &shown {
            if stopping.contains(&s.id) && s.showing != Showing::Recent {
                c.fail("an element was shown on a cue that did not fire");
            }
        }
        // A fade call on a stopped element is one of the two ways the
        // statement allows it to move.
        if rng.chance(0.15) {
            let k = rng.below(stopping.len());
            let before = e.items[stopping[k]].prune_weight;
            e.mem_fade(stopping[k]);
            let after = e.items[stopping[k]].prune_weight;
            if after > before {
                c.n[4] += 1;
                faded[k] = true;
                base[k].pw = after;
            }
        }
        let mut occs = random_occs(&mut rng, &shown, 0.85, 0.3);
        if rng.chance(0.2) {
            occs.push(Occasion::fetched(rng.pick(&other), &cues, rng.range(0.02, 0.4)));
        }
        let due = e.end_turn(&occs).period_due;
        if due {
            e.close_period(random_rating(&mut rng));
        }
        for (k, &i) in stopping.iter().enumerate() {
            let now = weights(&e, i);
            if now.pw > base[k].pw + tol(now.pw) {
                c.fail("an element whose cue had stopped moved toward pruning in a round");
            }
            if now.form != base[k].form || (now.state == State::Pruned && base[k].state != State::Pruned) {
                c.fail("an element whose cue had stopped lost form outside an idle pass");
            }
            base[k] = now;
        }
        if due && rng.chance(0.6) {
            let rep = e.idle_pass(|it, _| if never.contains(&it.id) { IdleOutcome::Nothing } else { random_outcome(&mut rng) });
            if !rep.ran {
                continue;
            }
            for (k, &i) in stopping.iter().enumerate() {
                let now = weights(&e, i);
                nudged_now[k] = rep.nudged.contains(&i);
                if nudged_now[k] {
                    nudges[k] += 1;
                    c.n[2] += 1;
                    if nudges[k] > 1 {
                        c.fail("an element whose cue had stopped was nudged twice");
                    }
                } else if now.pw > base[k].pw + tol(now.pw) {
                    c.fail("an element whose cue had stopped moved toward pruning in an idle pass with no nudge owed");
                }
                let cut = now.form != base[k].form || (now.state == State::Pruned && base[k].state != State::Pruned);
                if cut {
                    if nudged_now[k] {
                        c.n[3] += 1;
                    } else if faded[k] {
                        c.n[5] += 1;
                    } else {
                        c.fail("an element whose cue had stopped was cut with neither a nudge nor a fade call");
                    }
                }
                faded[k] = false;
                base[k] = now;
            }
        }
    }

    // Never shown: strict.
    for (k, &i) in never.iter().enumerate() {
        let now = weights(&e, i);
        let s = &never_start[k];
        if e.items[i].shown_n != 0 {
            c.fail("the check itself is broken: an element meant never to be shown was shown");
        }
        if now.pw > s.pw || now.form != s.form || now.state == State::Pruned {
            c.fail("an element that was never shown moved toward pruning");
        }
        c.n[1] += 1;
    }
    c
}

// ---------------------------------------------------------------- N3 and N4

const FADE_CASES: [&str; 10] = [
    "after the period closes, a window of at most X periods (everything back exactly)",
    "before the period closes (prune_weight back at its value at the start of the period)",
    "twice in a row (the second call changes nothing)",
    "no recent attention (nothing changes)",
    "a fall, a later drift toward pruning, then the call (back to the value before the fall, not that plus the drift)",
    "after an idle review, and after an idle nudge",
    "a second cue outside the context (untouched at the call and at the next close)",
    "more than X periods of attention (the bound only)",
    "attention after a call, then a second call (back where the first call left it)",
    "random mix of all of these",
];

/// The moving averages of an element are all empty: no window is open.
fn window_empty(it: &Item) -> bool {
    it.away.n == 0 && it.gain.n == 0 && it.ties.iter().all(|t| t.gain.n == 0)
}

/// One element `t` with two cues (1 and 2), some neighbours, and a record
/// of where `t` stood before its window opened.
///
/// "Before the window" is where the element stood when its moving averages
/// were last all empty. "Worse off" (N3) is: prune_weight above that value
/// plus what being passed over and the idle nudge added since; or strength
/// below it; or any tie below it.
struct Bench {
    e: Engine,
    t: usize,
    others: Vec<usize>,
    rng: Rng,
    base: Weights,
    rises: f64,
    // Section 12 as worded: the highest prune_weight seen since the
    // previous call on `t` (or since it was written), and where `t` stood
    // at that call.
    peak: f64,
    last: Weights,
    calls: u64,
    n3: Option<String>,
    n4: Option<String>,
}

impl Bench {
    fn new(p: Params, seed: u64) -> Self {
        let mut rng = Rng(seed);
        let mut e = Engine::new(p);
        let kind = rng.pick(&KINDS);
        let t = e.add_item(kind, Some(0), &[1, 2]);
        random_start(&mut e, t, &mut rng);
        let mut others = Vec::new();
        for k in 0..5 {
            let topic = if k < 3 { Some(0) } else { random_topic(&mut rng, 3) };
            let cues = random_cues(&mut rng, &[1, 2, 3]);
            let kind = rng.pick(&KINDS);
            let id = e.add_item(kind, topic, &cues);
            random_start(&mut e, id, &mut rng);
            others.push(id);
        }
        age(&mut e);
        prime(&mut e, &mut rng);
        let base = weights(&e, t);
        let (peak, last) = (base.pw, base.clone());
        Bench { e, t, others, rng, base, rises: 0.0, peak, last, calls: 0, n3: None, n4: None }
    }

    fn fail3(&mut self, why: &str) {
        if self.n3.is_none() {
            self.n3 = Some(why.to_string());
        }
    }

    fn fail4(&mut self, why: &str) {
        if self.n4.is_none() {
            self.n4 = Some(why.to_string());
        }
    }

    fn pw(&self) -> f64 {
        self.e.items[self.t].prune_weight
    }

    fn sync(&mut self) {
        self.peak = self.peak.max(self.pw());
        if window_empty(&self.e.items[self.t]) {
            self.base = weights(&self.e, self.t);
            self.rises = 0.0;
        }
    }

    fn open(&mut self, cues: &[u32]) -> Vec<Shown> {
        self.e.begin_turn(cues)
    }

    fn shut(&mut self, occs: &[Occasion]) -> TurnReport {
        let before = self.pw();
        let rep = self.e.end_turn(occs);
        for s in &rep.scored {
            if s.id == self.t {
                self.rises += s.passed_over;
                if s.regret {
                    // A trace that got real attention is restored at F_WORK * H
                    // for the new H. That is the rule of section 10 and no
                    // doing of the fade tool; where it lands above the weight
                    // the trace had, the difference is not held against it.
                    self.rises += (self.e.work_limit() - before).max(0.0);
                }
            }
        }
        self.sync();
        rep
    }

    fn close(&mut self) {
        let r = random_rating(&mut self.rng);
        self.e.close_period(r);
        self.sync();
    }

    /// A round on one cue in which `t` gets this share of the thinking.
    fn attend(&mut self, cue: u32, s: f64) {
        self.open(&[cue]);
        let o = Occasion::cued(self.t, cue, s);
        self.shut(&[o]);
    }

    /// A round on one cue in which `t` is shown and neither attended nor
    /// answered.
    fn pass_over(&mut self, cue: u32) {
        self.attend(cue, 0.0);
    }

    fn make_idle_due(&mut self) {
        while !self.e.idle_due() {
            self.e.close_period(None);
        }
        self.sync();
    }

    fn idle<F: FnMut(&Item, Stage) -> IdleOutcome>(&mut self, review: F) -> IdleReport {
        let before = self.pw();
        let rep = self.e.idle_pass(review);
        if rep.nudged.contains(&self.t) {
            self.rises += self.pw() - before;
        }
        self.sync();
        rep
    }

    /// A `mem_fade` call with both checks on it. N4: nothing but the named
    /// element changes, and of its ties only those to cues of the current
    /// context. N3 (for `t`): not worse off than before the window.
    fn fade(&mut self, id: usize) -> FadeLog {
        let before = self.e.clone();
        let ctx: Vec<u32> = if self.e.in_turn() { self.e.context.clone() } else { Vec::new() };
        let log = self.e.mem_fade(id);
        self.calls += 1;
        let mut want = before.clone();
        want.items[id] = self.e.items[id].clone();
        if self.e != want {
            self.fail4("the call changed something other than the element named");
        }
        let (a, b) = (self.e.items[id].clone(), &before.items[id]);
        if a.ties.len() != b.ties.len() || a.ties.iter().zip(&b.ties).any(|(x, y)| !ctx.contains(&x.cue) && x != y) {
            self.fail4("the call changed a tie outside the current context");
        }
        if a.state != b.state || a.form != b.form || a.kind != b.kind || a.topic != b.topic {
            self.fail4("the call changed what the element is");
        }
        if id == self.t {
            // The bound as section 12 words it.
            self.peak = self.peak.max(b.prune_weight);
            if a.prune_weight > self.peak + tol(a.prune_weight) {
                self.fail3("prune_weight ended above its highest value since the previous call");
            }
            if a.strength < self.last.strength - tol(a.strength) {
                self.fail3("strength ended below its value at the previous call");
            }
            // ASSUMED: for a tie, "that point" is the previous call that
            // used that tie (its cue was in the context then), or when the
            // element was written. A tie's average is reset only by a call
            // that uses it (section 8, steps 5 and 6), so a call in one
            // context leaves the gains of another to be taken back by a
            // later call there, and against the previous call of any
            // context the sentence of section 12 would not hold.
            for &c in &ctx {
                if a.tie(c) < self.last.tie(c) - tol(a.tie(c)) {
                    self.fail3("a tie used ended below its value at the previous call that used it");
                }
            }
            self.peak = a.prune_weight;
            self.last.strength = a.strength;
            for &c in &ctx {
                let w = a.tie(c);
                match self.last.ties.iter_mut().find(|t| t.0 == c) {
                    Some(t) => t.1 = w,
                    None => self.last.ties.push((c, w)),
                }
            }
            // The same bound read against the window, which is tighter
            // where the element was passed over inside it.
            if a.prune_weight > self.base.pw + self.rises + tol(a.prune_weight) {
                self.fail3("prune_weight ended above where it stood before the window");
            }
            if a.strength < self.base.strength - tol(a.strength) {
                self.fail3("strength ended below where it stood before the window");
            }
            let base_ties = self.base.ties.clone();
            for (c, w) in base_ties {
                if a.tie(c) < w - tol(w) {
                    self.fail3("a tie ended below where it stood before the window");
                }
            }
            self.sync();
        }
        log
    }

    /// The exact undo, for a window of at most X movements.
    fn expect_back(&mut self, start: &Weights, pw: f64, cues: &[u32], at: &str) {
        let now = weights(&self.e, self.t);
        if !eq(now.pw, pw) {
            self.fail3(&format!("{at}: prune_weight is not back where it stood"));
        }
        if !eq(now.strength, start.strength) {
            self.fail3(&format!("{at}: strength is not back where it stood"));
        }
        for &c in cues {
            if !eq(now.tie(c), start.tie(c)) {
                self.fail3(&format!("{at}: a tie in the context is not back where it stood"));
            }
        }
    }

    fn share(&mut self) -> f64 {
        self.rng.range(0.05, 0.6)
    }
}

fn fade_case(case: usize, p: Params, seed: u64) -> Bench {
    let mut b = Bench::new(p, seed);
    let t = b.t;
    let start = weights(&b.e, t);
    match case {
        0 => {
            let k = 1 + b.rng.below(p.x.min(4) as usize);
            for _ in 0..k {
                let s = b.share();
                b.attend(1, s);
                b.close();
            }
            b.open(&[1]);
            b.fade(t);
            b.expect_back(&start, start.pw, &[1, 2], "after the period closes");
            b.shut(&[]);
            b.close();
            b.expect_back(&start, start.pw, &[1, 2], "after the period closes, at the next close");
        }
        1 => {
            // Perhaps one closed period of attention first; then a period
            // holding only real attention, and the call before it closes.
            if b.rng.chance(0.5) && p.x >= 2 {
                let s = b.share();
                b.attend(1, s);
                b.close();
            }
            let s = b.share();
            if p.n_period >= 2 {
                b.attend(1, s);
                b.open(&[1]);
                b.fade(t);
                b.shut(&[]);
            } else {
                // One round to a period: the attention before the call is
                // in the round of the call.
                b.open(&[1]);
                b.fade(t);
                let o = Occasion::cued(t, 1, 0.0).split(s, 0.0);
                b.shut(&[o]);
            }
            b.expect_back(&start, start.pw, &[1, 2], "before the period closes");
            b.close();
            b.expect_back(&start, start.pw, &[1, 2], "before the period closes, after the close");
        }
        2 => {
            let s = b.share();
            b.attend(1, s);
            b.close();
            b.open(&[1]);
            b.fade(t);
            let once = weights(&b.e, t);
            let log = b.fade(t);
            if weights(&b.e, t) != once || log.away != 0.0 || log.gain != 0.0 {
                b.fail3("a second call in a row changed a weight");
            }
            b.shut(&[]);
            b.close();
            b.open(&[1]);
            b.fade(t);
            if weights(&b.e, t) != once {
                b.fail3("a later call with nothing in between changed a weight");
            }
        }
        3 => {
            b.open(&[1, 2]);
            b.fade(t);
            if weights(&b.e, t) != start {
                b.fail3("a call on an element with no recent attention changed a weight");
            }
        }
        4 => {
            let s = b.rng.range(0.05, 0.4);
            b.attend(1, s);
            b.close();
            for _ in 0..1 + b.rng.below(2) {
                b.pass_over(1);
            }
            if b.rng.chance(0.5) {
                b.close();
            }
            b.open(&[1]);
            let at_call = b.pw();
            b.fade(t);
            if b.e.items[t].live() {
                b.expect_back(&start, start.pw.max(at_call), &[1, 2], "after a drift toward pruning");
            }
        }
        5 => {
            // An attended idle review, then the call. The element is
            // flagged, as after a cooling off, so that stage A takes it.
            b.e.items[t].flagged = true;
            b.e.items[t].cooled_n += 1000;
            b.make_idle_due();
            let s = b.rng.range(0.05, 0.5);
            let rep = b.idle(|it, _| if it.id == t { IdleOutcome::Attended(s) } else { IdleOutcome::Nothing });
            if !rep.a.contains(&t) {
                b.fail3("the bench element was not reviewed");
            }
            b.open(&[1]);
            b.fade(t);
            b.expect_back(&start, start.pw, &[1, 2], "after an attended idle review");
            b.shut(&[]);
            b.close();
            // A fall, the idle nudge, then the call.
            let start = weights(&b.e, t);
            let s = b.share();
            b.attend(1, s);
            b.close();
            b.e.items[t].flagged = true;
            b.make_idle_due();
            let rep = b.idle(|_, _| IdleOutcome::Nothing);
            if !rep.nudged.contains(&t) {
                b.fail3("the bench element was not nudged");
            }
            b.open(&[1]);
            let at_call = b.pw();
            b.fade(t);
            if b.e.items[t].live() {
                b.expect_back(&start, start.pw.max(at_call), &[1, 2], "after an idle nudge");
            }
        }
        6 => {
            let (s2, s1) = (b.share(), b.share());
            b.attend(2, s2);
            b.close();
            b.attend(1, s1);
            b.close();
            // With more than one round to a period: something earned on cue
            // 2 in the open period as well.
            let open_gain = p.n_period >= 2;
            if open_gain {
                let s = b.share();
                b.attend(2, s);
            }
            b.open(&[1]);
            let tie2 = b.e.items[t].tie(2);
            let mut twin = b.e.clone();
            b.fade(t);
            if b.e.items[t].tie(2) != tie2 {
                b.fail4("the call changed the tie to a cue outside the context");
            }
            if p.x >= 2 {
                // Two periods of attention: exact only if the window holds both.
                b.expect_back(&start, start.pw, &[1], "with a second cue outside the context");
            }
            // The same engine without the call: at the next close the tie
            // outside the context must come out the same in both.
            let r = random_rating(&mut b.rng);
            b.shut(&[]);
            b.e.close_period(r);
            b.sync();
            twin.end_turn(&[]);
            twin.close_period(r);
            if b.e.items[t].tie(2) != twin.items[t].tie(2) {
                b.fail4("the call changed what the next close gave a tie outside the context");
            }
            if open_gain && b.e.items[t].tie(2) <= tie2 {
                b.fail4("the gain a tie outside the context had earned in the open period was lost");
            }
        }
        7 => {
            let k = p.x as usize + 1 + b.rng.below(3);
            for _ in 0..k {
                let s = b.share();
                b.attend(1, s);
                b.close();
            }
            b.open(&[1]);
            let before = weights(&b.e, t);
            b.fade(t);
            let now = weights(&b.e, t);
            if now.strength >= before.strength || now.tie(1) >= before.tie(1) {
                b.fail3("a call after a long window took nothing back");
            }
        }
        8 => {
            let s = b.share();
            b.attend(1, s);
            b.close();
            b.open(&[1]);
            b.fade(t);
            b.shut(&[]);
            let first = weights(&b.e, t);
            // What is earned after the call is counted from where the call
            // left the element, whether or not the period has closed since.
            let s = b.share();
            b.attend(1, s);
            b.close();
            b.open(&[1]);
            b.fade(t);
            b.expect_back(&first, first.pw, &[1, 2], "attention after a call, then a second call");
        }
        _ => {
            for _ in 0..60 {
                let cues = random_cues(&mut b.rng, &[1, 2, 3]);
                let shown = b.open(&cues);
                let mut faded = false;
                if b.rng.chance(0.2) {
                    b.fade(t);
                    faded = true;
                }
                if b.rng.chance(0.1) {
                    let o = b.rng.pick(&b.others.clone());
                    b.fade(o);
                }
                let mut occs = random_occs(&mut b.rng, &shown, 0.8, 0.4);
                if b.rng.chance(0.5) {
                    // The element is also fetched, shown or not.
                    let (s, after) = (b.share(), if faded { b.rng.range(0.0, 0.3) } else { 0.0 });
                    occs.push(Occasion::fetched(t, &cues, 0.0).split(s, after));
                }
                let due = b.shut(&occs).period_due;
                if due || b.rng.chance(0.2) {
                    b.close();
                    if b.rng.chance(0.4) && b.e.idle_due() {
                        let mut r = Rng(b.rng.next());
                        b.idle(|_, _| random_outcome(&mut r));
                    }
                }
                if b.rng.chance(0.1) {
                    // Between rounds.
                    b.fade(t);
                }
            }
        }
    }
    b
}

/// N3: the fade tool leaves an item worse off than it was before the
/// window. N4: the fade tool changes any item other than the one named, or
/// a tie outside the current context, now or at the next close.
/// Count (both): fade calls checked.
fn n34(p: Params, seed: u64) -> (Check, Check, [(bool, bool); 10]) {
    let (mut c3, mut c4) = (Check::new(1), Check::new(1));
    let mut by_case = [(true, true); 10];
    for (k, name) in FADE_CASES.iter().enumerate() {
        let b = fade_case(k, p, seed.wrapping_mul(31).wrapping_add(k as u64));
        c3.n[0] += b.calls;
        c4.n[0] += b.calls;
        if let Some(why) = b.n3 {
            by_case[k].0 = false;
            c3.fail(format!("case '{name}': {why}"));
        }
        if let Some(why) = b.n4 {
            by_case[k].1 = false;
            c4.fail(format!("case '{name}': {why}"));
        }
    }
    (c3, c4, by_case)
}

// ---------------------------------------------------------------------- N5

/// What the thresholds, read now, would make of an element at its weight.
fn implied(e: &Engine, id: usize) -> (Form, bool) {
    let m = e.prune_threshold(id);
    let w = e.items[id].prune_weight;
    if w >= m {
        (Form::Stub, true)
    } else if w >= e.p.f_stub * m {
        (Form::Stub, false)
    } else if w >= e.p.f_gist * m {
        (Form::Gist, false)
    } else {
        (Form::Full, false)
    }
}

/// A change in H or in neighbours alone deletes anything.
/// Counts: elements cut or pruned by their own weight at the start;
/// element-steps at which a threshold had moved below an untouched
/// element's weight; control: elements cut once their own weight rose.
fn n5(p: Params, seed: u64) -> Check {
    let mut rng = Rng(seed);
    let mut e = Engine::new(p);
    let mut c = Check::new(3);
    let top = p.h_start * (1.0 + p.gamma);
    for _ in 0..24 {
        let (kind, topic) = (rng.pick(&KINDS), random_topic(&mut rng, 4));
        let id = e.add_item(kind, topic, &[1]);
        let w = rng.range(0.0, 1.3 * top);
        e.set_prune_weight(id, w);
    }
    e.stage_d();
    c.n[0] += e.items.iter().filter(|it| it.form != Form::Full || it.state == State::Pruned).count() as u64;
    let n0 = e.items.len();
    let snap = all_weights(&e);
    let mut touched = vec![false; n0];

    for step in 0..40 {
        match rng.below(4) {
            0 => e.h = rng.range(p.h_min, p.h_max),
            1 => {
                // A new neighbour.
                let kind = rng.pick(&KINDS);
                e.add_item(kind, Some(rng.below(4) as u32), &[1]);
            }
            2 => {
                // A neighbour leaves the live set. That element itself is
                // touched and is left out of the comparison.
                let i = rng.below(n0);
                if e.items[i].live() {
                    e.items[i].state = State::Resolved;
                    touched[i] = true;
                }
            }
            _ => {
                e.close_period(random_rating(&mut rng));
            }
        }
        if step % 2 == 0 {
            e.stage_d();
        } else {
            e.idle_pass(|_, _| IdleOutcome::Nothing);
        }
        for i in 0..n0 {
            if touched[i] {
                continue;
            }
            let now = weights(&e, i);
            if now.form != snap[i].form || now.state != snap[i].state {
                c.fail("a change in H or in neighbours alone cut or pruned an element");
            }
            if e.items[i].live() {
                let (form, prune) = implied(&e, i);
                if prune || form > now.form {
                    c.n[1] += 1;
                }
            }
        }
    }

    // Control: the thresholds do bite once an element's own weight rises,
    // however little.
    for i in 0..n0 {
        if touched[i] || !e.items[i].live() {
            continue;
        }
        let w = e.items[i].prune_weight;
        e.set_prune_weight(i, w + 1e-6 * (1.0 + w));
        let (form, prune) = implied(&e, i);
        let before = weights(&e, i);
        if !(prune || form > before.form) {
            continue;
        }
        e.stage_d();
        let now = weights(&e, i);
        let cut = if prune { now.state == State::Pruned } else { now.form == form && now.state == before.state };
        if cut {
            c.n[2] += 1;
        } else {
            c.fail("control: an element whose own weight rose past a threshold was not cut");
        }
    }
    c
}

// ------------------------------------------------------------------ report

/// One set of parameters to run a check under.
struct Run {
    p: Params,
    seed: u64,
    what: String,
}

struct Tally {
    held: u64,
    runs: u64,
    first_fail: Option<String>,
    n: Vec<u64>,
}

impl Tally {
    fn new() -> Self {
        Tally { held: 0, runs: 0, first_fail: None, n: Vec::new() }
    }
    fn add(&mut self, c: &Check, run: &Run) {
        self.runs += 1;
        if self.n.len() < c.n.len() {
            self.n.resize(c.n.len(), 0);
        }
        match &c.fail {
            None => {
                self.held += 1;
                for (a, b) in self.n.iter_mut().zip(&c.n) {
                    *a += b;
                }
            }
            Some(why) => {
                if self.first_fail.is_none() {
                    self.first_fail = Some(format!("{}: {}", run.what, why));
                }
            }
        }
    }
    fn count(&self, k: usize) -> u64 {
        self.n.get(k).copied().unwrap_or(0)
    }
}

const SETS: [&str; 3] = [
    "section 14 values, ten rounds to a period",
    "section 14 values, one round to a period",
    "random parameter draws",
];

fn runs() -> [Vec<Run>; 3] {
    let seeds = |p: Params, what: &str| -> Vec<Run> {
        (0..DEFAULT_SEEDS).map(|k| Run { p, seed: CHECK_SEED + k, what: format!("{what}, seed {k}") }).collect()
    };
    let mut rng = Rng(DRAW_SEED);
    let draws = (0..CHECK_DRAWS)
        .map(|k| {
            let p = draw_params(&mut rng, k % 2 == 1);
            Run { p, seed: CHECK_SEED + 1000 + k, what: format!("draw {k}: {p:?}") }
        })
        .collect();
    [seeds(Params::default(), SETS[0]), seeds(Params::per_round(), SETS[1]), draws]
}

struct Report {
    text: String,
    failed: u32,
}

impl Report {
    fn line(&mut self, s: &str) {
        self.text.push_str(s);
        self.text.push('\n');
    }

    fn verdicts(&mut self, title: &str, t: &[Tally; 3]) {
        self.line("");
        self.line(title);
        for (k, set) in SETS.iter().enumerate() {
            let word = if t[k].held == t[k].runs { "HELD" } else { "DID NOT HOLD" };
            let unit = if k == 2 { "draws" } else { "seeds" };
            let _ = writeln!(self.text, "    {set}: {word} in {} of {} {unit}", t[k].held, t[k].runs);
            if t[k].held != t[k].runs {
                self.failed += 1;
            }
        }
        let first = t.iter().find_map(|x| x.first_fail.clone()).unwrap_or_else(|| "none".to_string());
        let _ = writeln!(self.text, "      first failure: {first}");
    }

    fn counts(&mut self, label: &str, t: &[Tally; 3], k: usize) {
        let _ = writeln!(
            self.text,
            "    {label}: {} and {} at the section 14 values, {} in the draws",
            t[0].count(k),
            t[1].count(k),
            t[2].count(k)
        );
    }
}

fn tally(sets: &[Vec<Run>; 3], check: &dyn Fn(Params, u64) -> Check) -> [Tally; 3] {
    let mut out = [Tally::new(), Tally::new(), Tally::new()];
    for (k, set) in sets.iter().enumerate() {
        for run in set {
            out[k].add(&check(run.p, run.seed), run);
        }
    }
    out
}

fn part1() -> Report {
    let sets = runs();
    let mut r = Report { text: String::new(), failed: 0 };
    r.line("WIRING CHECK OF THE ENGINE. This is not a result about behaviour: no model took part, and every share of attention, response and rating below was drawn at random.");
    r.line("");
    r.line("Attention-drain memory, rules v4 (measured attention, live-test.md section 9): the engine's own invariants");
    r.line("==================================================================================================================");
    r.line("What this run shows: that the engine, as built, never does the five things section 12 (part 1) says");
    r.line("must never happen, at the values of section 14 and when every parameter is drawn at random. Whether");
    r.line("the memory changes what a model does is the question of the live test, and nothing here bears on it.");
    r.line("Nothing below is a duration or a magnitude. The counts under each check are numbers of events that");
    r.line("were checked, summed over the seeds or draws that held; they show only that a check was not empty.");
    r.line("");
    r.line("Parameters: the values of section 14 with ten rounds to a period, the same with one round to a period");
    r.line("(as the live test runs), and joint random draws in which every parameter the engine still has is");
    r.line("multiplied by its own factor between 0.25 and 4 (uniform in the logarithm). Draws are redrawn until");
    r.line("F_WORK < F_GIST < F_STUB < 1, H_MIN < H < H_MAX and SAL_DOWN < SAL_UP < 1. Every second draw has one");
    r.line("round to a period. There are no gain constants or caps left to draw.");
    r.line("Inputs: shares between 0 and 0.6 of a round's thinking, any response or none, any outcome of a");
    r.line("check, ratings of -1, 0, +1 or missing, all at random. Starting weights are random.");

    let t = tally(&sets, &n1);
    r.verdicts("N1. Must never happen: showing, time or rarity alone changes a weight.", &t);
    r.counts("showings with nothing else", &t, 0);
    r.counts("showings on an element's own cue that were ignored and moved it toward pruning", &t, 1);
    r.counts("quiet periods", &t, 2);
    r.counts("rare elements compared", &t, 3);
    r.counts("idle nudges owed for an earlier cooling off, seen in the quiet periods", &t, 4);
    r.line("    Read as: being shown never strengthens (strength and ties do not move, prune_weight does not");
    r.line("    fall), and being shown changes nothing at the moment of showing. An element shown on its own cue");
    r.line("    and given no attention does move toward pruning: that is the rule, and it is the lack of attention");
    r.line("    that moves it, not the showing. An element with no showing on its own cue does not move. Over");
    r.line("    periods with no occasion nothing moves, whatever the ratings, except the one idle nudge owed for");
    r.line("    a cooling off that had already happened. An element whose cue never fired is exactly where it began.");

    let t = tally(&sets, &n2);
    r.verdicts(
        "N2. Must never happen: an item that is never shown, or whose cue never fires again, moves toward pruning,\n    other than by the one idle nudge owed for a cooling off that had already happened, or by mem_fade.",
        &t,
    );
    r.counts("elements whose cue stopped, followed afterwards", &t, 0);
    r.counts("never-shown elements compared", &t, 1);
    r.counts("owed idle nudges given after the cue stopped (never more than one per element)", &t, 2);
    r.counts("  of those, the element lost form or was pruned at that nudge", &t, 3);
    r.counts("mem_fade calls after the cue stopped that raised prune_weight", &t, 4);
    r.counts("  of those, the element lost form or was pruned at the next idle pass", &t, 5);
    r.line("    Read as: the statement is checked as worded, with its two exceptions. After its cue's last firing");
    r.line("    (and after the thresholds had been applied once to what happened while it fired) an element's");
    r.line("    prune_weight rose only at an owed nudge or at a mem_fade call, and it lost form or was pruned only");
    r.line("    at the idle pass that followed one of those two. For an element never shown the check is strict:");
    r.line("    nothing about it moved toward pruning at all.");

    let mut t3 = [Tally::new(), Tally::new(), Tally::new()];
    let mut t4 = [Tally::new(), Tally::new(), Tally::new()];
    let mut by_case = [[(0u64, 0u64); 10]; 3];
    for (k, set) in sets.iter().enumerate() {
        for run in set {
            let (c3, c4, cases) = n34(run.p, run.seed);
            t3[k].add(&c3, run);
            t4[k].add(&c4, run);
            for (j, held) in cases.iter().enumerate() {
                by_case[k][j].0 += u64::from(held.0);
                by_case[k][j].1 += u64::from(held.1);
            }
        }
    }
    r.verdicts("N3. Must never happen: after a mem_fade call, prune_weight is above its highest value since the previous\n    call on the item (or since it was written), or strength or a tie used is below its value at that point.", &t3);
    r.counts("fade calls checked", &t3, 0);
    r.line("    The statement is checked as worded at every call, with one reading: for a tie, 'that point' is");
    r.line("    the previous call that used that tie. Against the previous call in any context it does not hold,");
    r.line("    and is not meant to: a call in one context leaves the gains of another to a later call there.");
    r.line("    It is also checked against the window: where");
    r.line("    the element stood when its moving averages were last all empty, plus what being passed over and");
    r.line("    the idle nudge added since. For a window of at most X movements the undo is");
    r.line("    also checked to be exact (every case below but the long window and the random mix); past X there");
    r.line("    is no exact figure, only the bound, so a tool that took back too little there would not show here.");
    r.line("    by case, runs in which it held (the two section 14 sets, then the draws):");
    for (j, name) in FADE_CASES.iter().enumerate() {
        let _ = writeln!(
            r.text,
            "      {name}: {} of {}, {} of {}, {} of {}",
            by_case[0][j].0, t3[0].runs, by_case[1][j].0, t3[1].runs, by_case[2][j].0, t3[2].runs
        );
    }
    r.verdicts(
        "N4. Must never happen: the fade tool changes any item other than the one named, or a tie outside the\n    current context, now or at the next close.",
        &t4,
    );
    r.counts("fade calls checked", &t4, 0);
    r.line("    At every call the whole store is compared before and after: nothing but the named element may");
    r.line("    differ, and of its ties only those to cues of the current context. In the second-cue case the same");
    r.line("    store is also run on without the call, and the tie outside the context must come out the same at");
    r.line("    the next close in both.");
    r.line("    by case, runs in which it held (the two section 14 sets, then the draws):");
    for (j, name) in FADE_CASES.iter().enumerate() {
        let _ = writeln!(
            r.text,
            "      {name}: {} of {}, {} of {}, {} of {}",
            by_case[0][j].1, t4[0].runs, by_case[1][j].1, t4[1].runs, by_case[2][j].1, t4[2].runs
        );
    }

    let t = tally(&sets, &n5);
    r.verdicts("N5. Must never happen: a change in H or in neighbours alone deletes anything.", &t);
    r.counts("elements cut or pruned by their own weight at the start", &t, 0);
    r.counts("element-steps at which a threshold had moved below an untouched element's weight", &t, 1);
    r.counts("control: elements cut once their own weight rose", &t, 2);

    r.line("");
    if r.failed == 0 {
        r.line("Summary: all five held in every seed and every draw. This says the engine is wired as the rules");
        r.line("state. It says nothing about whether the predicted behaviour appears: that is for the live test.");
    } else {
        let _ = writeln!(r.text, "Summary: {} of the 15 verdict lines above DID NOT HOLD. See the first failure under each.", r.failed);
    }
    r
}

fn main() {
    let report = part1();
    print!("{}", report.text);
    if let Some(path) = std::env::args().nth(1) {
        if let Err(err) = std::fs::write(&path, &report.text) {
            eprintln!("could not write {path}: {err}");
            std::process::exit(2);
        }
    }
    if report.failed != 0 {
        std::process::exit(1);
    }
}
