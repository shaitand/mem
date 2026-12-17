// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The period close: the rating and its surprise (live-test.md section 9),
//! valence, the mark and salience (section 7), the moving averages
//! (section 8).

use super::*;

// ------------------------------------------------------ rating and surprise

#[test]
fn the_surprise_is_one_minus_the_share_of_earlier_ratings_that_gave_the_same_answer() {
    let mut e = eng();
    let c = e.close_period(Some(0));
    assert_eq!((c.q, c.e), (0.0, 0.0), "about usual carries no surprise");
    let c = e.close_period(Some(-1));
    assert_eq!((c.q, c.e), (0.0, 1.0), "the first worse-than-usual: no earlier rating gave it");
    let c = e.close_period(Some(-1));
    assert_eq!((c.q, c.e), (0.5, 0.5), "one of the two earlier ratings");
    let c = e.close_period(Some(1));
    assert_eq!((c.q, c.e), (0.0, 1.0));
    let c = e.close_period(Some(-1));
    assert_eq!((c.q, c.e), (0.5, 0.5), "two of four");
    let c = e.close_period(Some(0));
    assert_eq!((c.q, c.e), (0.2, 0.0), "about usual is 0 whatever its share");
    assert_eq!((e.last_q, e.last_e), (0.2, 0.0));
    assert_eq!(e.surprise(1), (1.0 / 6.0, 5.0 / 6.0), "what a better-than-usual would carry now");
}

#[test]
fn an_answer_the_rater_gives_nearly_every_time_carries_little_weight() {
    let mut e = eng();
    for _ in 0..19 {
        e.close_period(Some(1));
    }
    let c = e.close_period(Some(1));
    assert_eq!(c.e, 0.0, "the same answer as every time before");
    let c = e.close_period(Some(-1));
    assert_eq!(c.e, 1.0, "the unusual answer carries its whole weight");
}

#[test]
fn there_is_no_warm_up() {
    let mut e = eng();
    let p = procedure(&mut e);
    e.end_turn(&[cued(p, 0.1).respond(FOLLOWED)]);
    let c = e.close_period(Some(-1));
    assert_eq!(c.e, 1.0, "the first rated period counts in full");
    assert!(close(e.items[p].strength, 1.2));
    assert_eq!(e.items[p].v_against, 1);
}

#[test]
fn surprise_looks_only_at_the_previous_rate_win_ratings() {
    let mut e = eng();
    e.p.rate_win = 4;
    for r in [1, 1, 1, 1, -1, -1, -1, -1] {
        e.close_period(Some(r));
    }
    let c = e.close_period(Some(1));
    assert_eq!((c.q, c.e), (0.0, 1.0), "the four better-than-usual have left the window");
}

#[test]
fn a_missing_rating_acts_as_zero_and_counts_in_no_baseline() {
    let mut e = eng();
    let f = fact(&mut e);
    e.close_period(Some(-1));
    e.end_turn(&[cued(f, 0.1)]);
    let c = e.close_period(None);
    assert_eq!((c.q, c.e), (0.0, 0.0));
    assert!(close(e.items[f].strength, 1.1), "the attention itself still counts");
    assert_eq!((e.items[f].v_for, e.items[f].v_against), (0, 0));
    assert_eq!((e.rated_n, e.worse_n, e.better_n), (1, 1, 0));
    let c = e.close_period(Some(-1));
    assert_eq!(c.q, 1.0, "the unrated period is no part of the share");
}

#[test]
fn begin_turn_closes_a_period_the_harness_did_not_close_with_no_rating() {
    let mut e = eng();
    let a = fact(&mut e);
    e.begin_turn(&[C]);
    e.end_turn(&[cued(a, 0.1)]);
    for _ in 0..9 {
        e.begin_turn(&[]);
        assert!(!e.end_turn(&[]).period_due || e.turn == 10);
    }
    assert_eq!((e.turn, e.period, e.items[a].strength), (10, 0, 1.0), "the period's last turn is over");
    e.begin_turn(&[]);
    assert_eq!((e.period, e.rated_n), (1, 0));
    assert!(close(e.items[a].strength, 1.01), "a tenth of one round in ten");
}

#[test]
fn the_last_turn_of_a_period_says_that_the_close_is_due() {
    let mut e = eng();
    e.p.n_period = 3;
    let due: Vec<bool> = (0..6).map(|_| e.end_turn(&[]).period_due).collect();
    assert_eq!(due, vec![false, false, true, false, false, true]);
}

#[test]
fn a_period_closed_early_moves_the_clock_to_the_start_of_the_next() {
    let mut e = eng();
    e.end_turn(&[]);
    e.close_period(None);
    assert_eq!((e.period, e.turn), (1, 10));
    let mut r = rounds();
    for k in 1..=4u32 {
        round(&mut r, &[], &[], 0);
        assert_eq!((r.period, r.turn), (k, u64::from(k)), "one round to a period: the two count together");
    }
}

// -------------------------------------------------- section 7: valence, mark

#[test]
fn an_element_that_left_the_live_set_during_the_period_gets_no_update() {
    let mut e = eng();
    let a = fact(&mut e);
    e.end_turn(&[cued(a, 0.3)]);
    e.items[a].state = State::Superseded;
    e.close_period(Some(-1));
    let it = &e.items[a];
    assert_eq!((it.strength, it.tie(C), it.v_against, it.gain.n), (1.0, 1.0, 0, 0));
    e.items[a].state = State::Active;
    e.close_period(Some(-1));
    assert_eq!(e.items[a].strength, 1.0, "and the period's attention is not carried into the next");
}

#[test]
fn valence_counts_once_a_period_whatever_the_number_of_occasions() {
    let mut e = eng();
    let p = procedure(&mut e);
    for _ in 0..4 {
        e.end_turn(&[cued(p, 0.1).respond(FOLLOWED)]);
    }
    e.close_period(Some(-1));
    assert_eq!((e.items[p].v_for, e.items[p].v_against), (0, 1));
    e.end_turn(&[cued(p, 0.0).respond(ADAPTED)]);
    e.close_period(Some(1));
    assert_eq!((e.items[p].v_for, e.items[p].v_against), (1, 1), "adapted counts, attended or not");
    e.end_turn(&[cued(p, 0.1).respond(FOLLOWED)]);
    e.close_period(Some(0));
    assert_eq!((e.items[p].v_for, e.items[p].v_against), (1, 1), "a usual period adds no count");
}

#[test]
fn a_procedure_counts_valence_if_followed_or_adapted_and_a_caution_also_if_used() {
    let count = |kind: Kind, r: Option<Response>, s: f64| {
        let mut e = eng();
        let a = e.add_item(kind, None, &[C]);
        let mut o = cued(a, s);
        o.response = r;
        e.end_turn(&[o]);
        e.close_period(Some(-1));
        e.items[a].v_against
    };
    assert_eq!(count(Kind::Procedure, Some(FOLLOWED), 0.1), 1);
    assert_eq!(count(Kind::Procedure, Some(ADAPTED), 0.1), 1);
    assert_eq!(count(Kind::Procedure, Some(USED), 0.1), 0, "used is not a response to a procedure");
    assert_eq!(count(Kind::Caution, Some(USED), 0.1), 1);
    assert_eq!(count(Kind::Caution, Some(FOLLOWED), 0.1), 1);
    assert_eq!(count(Kind::Procedure, Some(DECLINED), 0.5), 0, "a decline, however considered, is not doing it");
    assert_eq!(count(Kind::Procedure, None, 0.5), 0, "attention alone is not doing it");
    assert_eq!(count(Kind::Caution, Some(NOTE), 0.5), 0);
}

#[test]
fn facts_and_commitments_count_valence_when_attended() {
    let mut e = eng();
    let f = fact(&mut e);
    let g = fact(&mut e);
    let c = e.add_item(Kind::Commitment, None, &[C]);
    e.end_turn(&[cued(f, 0.1), cued(g, 0.0).respond(USED), cued(c, 0.1)]);
    e.close_period(Some(1));
    assert_eq!(e.items[f].v_for, 1);
    assert_eq!(e.items[g].v_for, 0, "a response with no attention is no evidence");
    assert_eq!(e.items[c].v_for, 1, "a commitment counts by attention, not by followed");
}

#[test]
fn the_marked_test_needs_v_min_counts_and_a_gap_beyond_margin_and_chance() {
    let mut e = eng();
    let a = fact(&mut e);
    e.worse_n = 20;
    e.better_n = 80;
    e.items[a].v_against = 7;
    assert!(!e.is_marked(a), "fewer than V_MIN counts");
    e.items[a].v_against = 8;
    assert!(e.is_marked(a), "8 of 8 against a base of 0.2: gap 0.8 > max(0.2, 0.424)");
    e.items[a].v_for = 8;
    assert!(!e.is_marked(a), "0.5 - 0.2 = 0.3 is inside the chance band of 3 * sqrt(0.16 / 16) = 0.3");
    // The margin alone: base 0.7, 850 of 1000 against. The gap 0.15 is far
    // beyond the chance band (0.043) and below V_MARGIN = 0.20.
    e.worse_n = 70;
    e.better_n = 30;
    e.items[a].v_against = 850;
    e.items[a].v_for = 150;
    assert!(!e.is_marked(a), "beyond chance, but inside the margin");
    e.p.v_margin = 0.1;
    assert!(e.is_marked(a), "with a margin of 0.1 the same counts mark it");
    e.worse_n = 0;
    e.better_n = 0;
    assert!(!e.is_marked(a), "no period rated better or worse: no base");
}

// ------------------------------------------------------- section 7: salience

/// A quick, right, attended occasion: not a miss.
fn clean(id: usize) -> Occasion {
    cued(id, 0.05).respond(FOLLOWED).complied(Complied::Yes)
}

#[test]
fn salience_rises_when_the_miss_rate_over_enough_occasions_is_above_sal_up() {
    let run = |pattern: &[bool]| {
        let mut e = eng();
        e.p.r_max = 100;
        let p = procedure(&mut e);
        for &m in pattern {
            e.end_turn(&[if m { miss(p) } else { clean(p) }]);
        }
        e.close_period(Some(0));
        e.items[p].salience
    };
    assert_eq!(run(&[true, false, true, false, true]), 1, "3 misses in 5");
    assert_eq!(run(&[true, false, true, false, false]), 0, "2 in 5 is 0.4, not above SAL_UP");
    assert_eq!(run(&[true, true, true, true]), 0, "4 occasions are fewer than SAL_MIN");
}

#[test]
fn salience_falls_after_sal_win_occasions_with_a_miss_rate_below_sal_down() {
    let run = |misses: usize, total: usize| {
        let mut e = eng();
        e.p.r_max = 100;
        let p = procedure(&mut e);
        e.items[p].salience = 1;
        for k in 0..total {
            e.end_turn(&[if k < misses { miss(p) } else { clean(p) }]);
        }
        e.close_period(Some(0));
        e.items[p].salience
    };
    assert_eq!(run(0, 10), 0);
    assert_eq!(run(0, 9), 1, "fewer than SAL_WIN occasions");
    assert_eq!(run(1, 10), 1, "1 in 10 is 0.1, not below SAL_DOWN");
}

#[test]
fn occasions_that_were_not_cued_do_not_count_toward_salience() {
    let mut e = eng();
    e.p.r_max = 100;
    let p = procedure(&mut e);
    for _ in 0..5 {
        e.end_turn(&[Occasion::recent(p, 0.0).complied(Complied::No)]);
        e.end_turn(&[clean(p)]);
    }
    e.close_period(Some(0));
    assert_eq!(e.items[p].salience, 0, "five cued occasions, none a miss");
}

#[test]
fn salience_does_not_change_at_a_close_in_which_the_element_had_no_cued_occasion() {
    let mut e = eng();
    e.p.r_max = 100;
    let p = procedure(&mut e);
    e.items[p].salience = 1;
    for _ in 0..10 {
        e.end_turn(&[clean(p)]);
    }
    // The ten clean occasions would lower salience at this close. Take the
    // cued occasion away from the period and they must not.
    e.items[p].p_cued = false;
    e.end_turn(&[Occasion::recent(p, 0.1)]);
    e.close_period(Some(0));
    assert_eq!(e.items[p].salience, 1, "a period with only a recent occasion");
    e.end_turn(&[clean(p)]);
    e.close_period(Some(0));
    assert_eq!(e.items[p].salience, 0, "the next cued occasion's close applies it");
}

#[test]
fn a_change_of_salience_by_either_route_restarts_the_count() {
    let mut e = eng();
    let p = procedure(&mut e);
    for _ in 0..3 {
        e.end_turn(&[miss(p)]);
    }
    assert_eq!(e.items[p].salience, 1, "raised by cooling off");
    for o in [clean(p), miss(p), clean(p), miss(p)] {
        e.end_turn(&[o]);
    }
    e.close_period(Some(0));
    assert_eq!(e.items[p].salience, 1, "four occasions since the change: 2 misses in 4 cannot raise it yet");
    e.end_turn(&[miss(p)]);
    e.close_period(Some(0));
    assert_eq!(e.items[p].salience, 2, "five occasions since the change, 3 of them misses");
}

#[test]
fn salience_may_fall_rise_and_fall_again_with_no_hold_and_no_flag() {
    let mut e = eng();
    e.p.r_max = 100;
    let p = procedure(&mut e);
    e.items[p].salience = 1;
    let mut seen = Vec::new();
    for period in 0..3 {
        if period == 1 {
            for m in [true, false, true, false, true] {
                e.end_turn(&[if m { miss(p) } else { clean(p) }]);
            }
        } else {
            for _ in 0..10 {
                e.end_turn(&[clean(p)]);
            }
        }
        e.close_period(Some(0));
        seen.push(e.items[p].salience);
    }
    assert_eq!(seen, vec![0, 1, 0]);
    assert!(!e.items[p].flagged);
}

// ------------------------------------------- section 8: the moving averages

#[test]
fn a_moving_average_is_exact_up_to_x_values_and_then_moves_by_one_xth() {
    let mut a = Avg::default();
    for v in [1.0, 2.0, 3.0] {
        a.enter(v, 5);
    }
    assert!(close(a.avg, 2.0) && a.n == 3 && close(a.total(), 6.0));
    a.enter(4.0, 5);
    a.enter(5.0, 5);
    assert!(close(a.avg, 3.0) && a.n == 5);
    a.enter(8.0, 5);
    assert!(close(a.avg, 4.0) && a.n == 5, "3 + (8 - 3) / 5, and the count stays at X");
    assert!(a.total() < 1.0 + 2.0 + 3.0 + 4.0 + 5.0 + 8.0, "never more than the sum of what entered");
}

#[test]
fn a_value_enters_an_average_only_if_it_is_greater_than_zero() {
    let mut a = Avg::default();
    a.enter(2.0, 5);
    for v in [0.0, -1.0, 1e-13, f64::NAN, f64::INFINITY] {
        a.enter(v, 5);
    }
    assert_eq!((a.avg, a.n), (2.0, 1), "a quantity that did not move does not dilute its own average");
}

#[test]
fn the_drift_rule_lowers_the_average_by_the_rise_over_its_count_not_below_zero() {
    let mut a = Avg { avg: 0.3, n: 3 };
    a.drift(0.3);
    assert!(close(a.avg, 0.2) && a.n == 3 && close(a.total(), 0.6), "the total falls by exactly the rise");
    a.drift(9.0);
    assert_eq!((a.avg, a.n), (0.0, 3));
    let mut b = Avg::default();
    b.drift(1.0);
    assert_eq!(b, Avg::default(), "nothing stored: nothing to take off");
}

#[test]
fn a_period_close_enters_the_fall_the_gain_and_each_tie_gain_and_a_quiet_period_enters_nothing() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, None, &[1, 2]);
    e.set_prune_weight(a, 0.9);
    e.end_turn(&[Occasion::cued(a, 1, 0.2)]);
    e.close_period(Some(0));
    let it = &e.items[a];
    assert!(close(it.away.avg, 0.2) && it.away.n == 1);
    assert!(close(it.gain.avg, 0.2) && it.gain.n == 1);
    assert!(close(it.ties[0].gain.avg, 0.2) && it.ties[0].gain.n == 1);
    assert_eq!(it.ties[1].gain.n, 0, "the tie that gained nothing");
    assert!(close(it.period_base, 0.7), "settled at the close");
    for _ in 0..7 {
        e.close_period(Some(1));
    }
    let it = &e.items[a];
    assert_eq!((it.away.n, it.gain.n, it.ties[0].gain.n), (1, 1, 1), "quiet periods enter nothing");
    assert!(close(it.away.avg, 0.2));
}

#[test]
fn the_fall_entered_is_the_fall_actually_applied() {
    let mut e = eng();
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.05);
    e.end_turn(&[cued(a, 0.3)]);
    e.close_period(Some(0));
    let it = &e.items[a];
    assert!(close(it.away.avg, 0.05) && it.away.n == 1, "the floor at 0 cut the rest off");
    assert!(close(it.gain.avg, 0.3), "strength has no floor to meet");
}

#[test]
fn a_rise_since_the_element_was_last_settled_is_taken_off_the_stored_fall() {
    let mut e = eng();
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.9);
    e.end_turn(&[cued(a, 0.3)]);
    e.close_period(Some(0));
    assert!(close(e.items[a].away.total(), 0.3));
    // Passed over twice in the next period: s_mean = 0.3, strength 1.3.
    e.end_turn(&[cued(a, 0.0)]);
    e.end_turn(&[cued(a, 0.0)]);
    let rise = 2.0 * 0.3 / 2.3;
    assert!(close(e.items[a].prune_weight, 0.6 + rise));
    e.close_period(Some(0));
    assert!(close(e.items[a].away.total(), 0.3 - rise), "a later drift toward pruning is not undone twice");
    assert_eq!(e.items[a].away.n, 1);
}

#[test]
fn a_period_with_a_rise_and_a_larger_fall_enters_the_net_fall() {
    let mut e = primed();
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.9);
    e.end_turn(&[cued(a, 0.0)]);
    e.end_turn(&[cued(a, 0.6)]);
    e.close_period(Some(0));
    let it = &e.items[a];
    assert!(close(it.prune_weight, 0.9 + 0.1 - 0.3), "0.6 of one round in two");
    assert!(close(it.away.avg, 0.2) && it.away.n == 1);
}
