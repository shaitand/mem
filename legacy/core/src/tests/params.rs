// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Every chosen value that remains is read from `Params`, not from the
//! value section 14 happens to give it. Each test sets values away from
//! their defaults and fails if the engine goes on using the default.

use super::*;

fn with(f: impl FnOnce(&mut Params)) -> Engine {
    let mut p = Params::default();
    f(&mut p);
    Engine::new(p)
}

#[test]
fn starting_strength_and_horizon_come_from_the_parameters() {
    let mut e = with(|p| {
        p.s0 = 2.5;
        p.h_start = 2.0;
        p.f_work = 0.4;
    });
    let a = fact(&mut e);
    assert_eq!((e.items[a].strength, e.h, e.work_limit()), (2.5, 2.0, 0.8));
    e.set_prune_weight(a, 0.7);
    assert_eq!(e.peek_order(&[C])[0].group, 3, "inside work at F_WORK = 0.4 and H = 2");
}

#[test]
fn the_window_length_x_is_the_most_values_an_elements_averages_count() {
    let mut e = with(|p| p.x = 2);
    let a = fact(&mut e);
    for s in [0.1, 0.1, 0.4] {
        e.end_turn(&[cued(a, s)]);
        e.close_period(Some(0));
    }
    let it = &e.items[a];
    assert!(it.gain.n == 2 && close(it.gain.avg, 0.25), "0.1, then 0.1 + (0.4 - 0.1) / 2");
    assert!(it.ties[0].gain.n == 2 && close(it.ties[0].gain.avg, 0.25));
    e.begin_turn(&[C]);
    let log = e.mem_fade(a);
    assert!(close(log.gain, 0.5) && close(e.items[a].strength, 1.1), "it takes back two periods' worth, not three");

    // The same window for what an idle review adds.
    let mut e = with(|p| p.x = 1);
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.9);
    for s in [0.1, 0.3] {
        e.idle_pass(|_, _| IdleOutcome::Attended(s));
        e.close_period(None);
    }
    let it = &e.items[a];
    assert!(it.gain.n == 1 && close(it.gain.avg, 0.3) && it.away.n == 1 && close(it.away.avg, 0.3));
}

#[test]
fn rescue_uses_its_own_quiet_time_and_pull() {
    let mut e = with(|p| {
        p.rescue_quiet = 3;
        p.e_pulse = 0.1;
    });
    let a = e.add_item(Kind::Fact, Some(1), &[C]);
    let b = e.add_item(Kind::Fact, Some(1), &[C]);
    e.end_turn(&[cued(a, 0.1)]);
    for _ in 0..3 {
        e.close_period(None);
    }
    e.set_prune_weight(b, 0.5);
    let r = e.end_turn(&[cued(a, 0.1)]);
    assert!(r.scored[0].rescued && close(e.items[b].prune_weight, 0.4));
}

#[test]
fn cooling_off_lease_rest_and_recency_use_their_own_counts() {
    let mut e = with(|p| {
        p.r_max = 2;
        p.lease = 2;
        p.rest = 1;
        p.near = 1;
        p.n_period = 100;
        p.k_prompt = 10;
    });
    // R_MAX and LEASE.
    let a = fact(&mut e);
    e.end_turn(&[cued(a, 0.0)]);
    let r = e.end_turn(&[cued(a, 0.0)]);
    assert_eq!((r.scored[0].cooling, e.items[a].state, e.items[a].lease_until), (Cooling::Rested, State::Leased, 2));
    let b = fact(&mut e);
    e.end_turn(&[cued(b, 0.0).respond(LATER)]);
    assert_eq!(e.items[b].lease_until, 2, "a bare later");
    // REST: one further turn.
    let c = fact(&mut e);
    e.begin_turn(&[C]);
    e.end_turn(&[cued(c, 0.0).respond(NOTE)]);
    assert!(!ids(&e.begin_turn(&[C])).contains(&c));
    e.end_turn(&[]);
    assert!(ids(&e.begin_turn(&[C])).contains(&c));
    e.end_turn(&[cued(c, 0.0).respond(NOTE)]);
    // NEAR: the period of creation and one more.
    let d = e.add_item(Kind::Fact, None, &[99]);
    assert!(ids(&e.begin_turn(&[])).contains(&d));
    e.close_period(None);
    assert!(ids(&e.begin_turn(&[])).contains(&d));
    e.close_period(None);
    assert!(!ids(&e.begin_turn(&[])).contains(&d));
}

#[test]
fn form_fractions_and_the_horizons_steps_and_bounds_come_from_the_parameters() {
    let mut e = with(|p| {
        p.f_work = 0.2;
        p.f_gist = 0.3;
        p.f_stub = 0.6;
        p.h_up = 0.3;
        p.h_down = 0.05;
        p.h_min = 0.93;
        p.h_max = 1.2;
        p.trace_life = 2;
    });
    let (a, b, c, d) = (fact(&mut e), fact(&mut e), fact(&mut e), fact(&mut e));
    e.set_prune_weight(a, 0.6);
    e.set_prune_weight(b, 1.2);
    e.set_prune_weight(c, 2.0);
    e.set_prune_weight(d, 2.0);
    assert_eq!(e.stage_d(), 2);
    assert_eq!((e.items[a].form, e.items[b].form), (Form::Gist, Form::Stub), "M = 2: gist from 0.6, stub from 1.2");
    age(&mut e);
    assert!(close(e.h, 0.93) && e.unmissed == 2, "two traces gone at TRACE_LIFE = 2: 1 - 0.05, then held at H_MIN");
    // A regret: H_UP, held at H_MAX.
    let t = fact(&mut e);
    e.set_prune_weight(t, 9.0);
    e.stage_d();
    e.end_turn(&[cued(t, 0.2)]);
    assert!(close(e.h, 1.2) && e.regrets == 1, "0.93 + 0.3, held at H_MAX");
    assert!(close(e.items[t].prune_weight, 0.2 * 1.2), "restored at F_WORK * H");
}

#[test]
fn the_marked_test_uses_its_own_least_count_and_chance_band() {
    let mut e = with(|p| p.v_min = 3);
    let a = fact(&mut e);
    e.worse_n = 10;
    e.better_n = 90;
    e.items[a].v_against = 3;
    assert!(e.is_marked(a), "3 of 3 against a base of 0.1, with V_MIN = 3");
    e.p.v_min = 4;
    assert!(!e.is_marked(a));

    let mut e = with(|p| p.v_z = 0.5);
    let a = fact(&mut e);
    e.worse_n = 20;
    e.better_n = 80;
    e.items[a].v_against = 8;
    e.items[a].v_for = 8;
    assert!(e.is_marked(a), "a gap of 0.3 is inside the band at V_Z = 3 and outside it at 0.5");
}

#[test]
fn salience_uses_its_own_counts_and_rates() {
    let clean = |id: usize| cued(id, 0.05).respond(FOLLOWED).complied(Complied::Yes);
    let run = |f: &dyn Fn(&mut Params), start: u8, pattern: &[bool]| {
        let mut e = with(|p| {
            p.r_max = 100;
            f(p);
        });
        let a = procedure(&mut e);
        e.items[a].salience = start;
        for &m in pattern {
            e.end_turn(&[if m { miss(a) } else { clean(a) }]);
        }
        e.close_period(Some(0));
        e.items[a].salience
    };
    assert_eq!(run(&|p| p.sal_min = 2, 0, &[true, true]), 1, "two occasions are enough at SAL_MIN = 2");
    assert_eq!(run(&|p| p.sal_up = 0.7, 0, &[true, false, true, false, true]), 0, "3 in 5 is not above SAL_UP = 0.7");
    assert_eq!(run(&|p| p.sal_win = 3, 1, &[false, false, false]), 0, "three clean occasions at SAL_WIN = 3");
    assert_eq!(run(&|p| p.sal_win = 3, 1, &[true, false, false, false]), 0, "the miss rate is over the last SAL_WIN occasions");
    let one_in_ten = [true, false, false, false, false, false, false, false, false, false];
    assert_eq!(run(&|p| p.sal_down = 0.3, 1, &one_in_ten), 0, "1 in 10 is below SAL_DOWN = 0.3");
    assert_eq!(run(&|_| {}, 1, &one_in_ten), 1, "and is not below the 0.1 of section 14");
}
