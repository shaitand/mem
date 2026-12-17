// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Which elements are offered and in what order (section 9 with live 9's
//! order), thresholds, form and traces (section 10), and what time alone
//! does (nothing).

use super::*;

fn groups(v: &[Shown]) -> Vec<u8> {
    v.iter().map(|s| s.group).collect()
}

// ---------------------------------------------------------------- groups

#[test]
fn candidates_come_by_group_commitment_procedure_or_caution_fact_slow_return_recent() {
    let mut e = eng();
    e.p.k_prompt = 10;
    let f = fact(&mut e);
    let p = procedure(&mut e);
    let c = e.add_item(Kind::Commitment, None, &[C]);
    let k = e.add_item(Kind::Caution, None, &[C]);
    let s = fact(&mut e);
    e.items[s].state = State::Standing;
    age(&mut e);
    let r = e.add_item(Kind::Fact, None, &[99]);
    let shown = e.begin_turn(&[C]);
    assert_eq!(ids(&shown), vec![c, p, k, f, s, r]);
    assert_eq!(groups(&shown), vec![1, 2, 2, 3, 4, 5]);
    assert!(shown[..5].iter().all(|x| x.showing == Showing::Cued && x.cue == Some(C)));
    assert_eq!((shown[5].showing, shown[5].cue), (Showing::Recent, None));
    assert_eq!(e.shown, shown);
}

#[test]
fn only_k_prompt_candidates_are_shown_and_the_rest_wait_with_no_occasion() {
    let mut e = eng();
    let v: Vec<usize> = (0..4).map(|_| procedure(&mut e)).collect();
    let shown = e.begin_turn(&[C]);
    assert_eq!(ids(&shown), vec![v[0], v[1]]);
    assert_eq!(e.pending_ids(), vec![v[2], v[3]]);
    assert_eq!(ids(&e.peek_order(&[C])), vec![v[2], v[3]], "an element shown this turn is not a candidate again in it");
    let r = e.end_turn(&[]);
    assert_eq!(r.scored.len(), 2);
    for &i in &v[2..] {
        let it = &e.items[i];
        assert_eq!((it.unanswered, it.insistent, it.last_shown, it.shown_n), (0, false, None, 0), "pending: no occasion");
    }
    assert_eq!((e.items[v[0]].shown_n, e.items[v[0]].last_shown), (1, Some(0)));
}

// ------------------------------------------------- order within a group

#[test]
fn within_a_group_the_order_is_insistent_never_shown_tie_prune_weight_attended_older() {
    let two = || {
        let mut e = eng();
        let a = procedure(&mut e);
        let b = procedure(&mut e);
        (e, a, b)
    };
    let order = |e: &Engine| ids(&e.peek_order(&[C]));

    let (e, a, b) = two();
    assert_eq!(order(&e), vec![a, b], "all else equal: the older");

    // The stronger tie to the matching cue.
    let (mut e, a, b) = two();
    e.set_tie(b, C, 1.5);
    assert_eq!(order(&e), vec![b, a]);

    // One never shown goes ahead of the stronger tie.
    e.items[b].last_shown = Some(0);
    assert_eq!(order(&e), vec![a, b]);
    e.items[a].last_shown = Some(0);
    assert_eq!(order(&e), vec![b, a], "once both have been shown the tie decides again");

    // An insistent element goes ahead of one never shown and more strongly
    // tied.
    let (mut e, a, b) = two();
    e.items[b].last_shown = Some(0);
    e.items[b].insistent = true;
    e.set_tie(a, C, 3.0);
    assert_eq!(order(&e), vec![b, a]);

    // Equal ties: the lower prune_weight.
    let (mut e, a, b) = two();
    e.set_prune_weight(a, 0.1);
    assert_eq!(order(&e), vec![b, a]);
    // The tie is read before prune_weight.
    e.set_tie(a, C, 1.01);
    assert_eq!(order(&e), vec![a, b]);

    // Equal ties and prune_weight: the more recently attended.
    let (mut e, a, b) = two();
    e.items[b].last_attended = Some(3);
    assert_eq!(order(&e), vec![b, a]);
    // prune_weight is read before it.
    e.set_prune_weight(b, 0.01);
    assert_eq!(order(&e), vec![a, b]);

    // Everything equal: the older, whatever the ids.
    let (mut e, a, b) = two();
    e.items[a].created = 5;
    e.items[a].last_attended = Some(5);
    e.items[b].created = 3;
    e.items[b].last_attended = Some(5);
    assert_eq!(order(&e), vec![b, a]);
}

#[test]
fn strength_plays_no_part_in_the_order() {
    let mut e = eng();
    let a = procedure(&mut e);
    let b = procedure(&mut e);
    e.items[b].strength = 100.0;
    assert_eq!(ids(&e.peek_order(&[C])), vec![a, b]);
    e.items[a].strength = 1000.0;
    e.set_tie(b, C, 1.1);
    assert_eq!(ids(&e.peek_order(&[C])), vec![b, a]);
}

#[test]
fn a_new_element_is_offered_once_ahead_of_an_established_one() {
    let mut e = rounds();
    let old = procedure(&mut e);
    for _ in 0..3 {
        round(&mut e, &[C], &[cued(old, 0.3).respond(FOLLOWED)], 0);
    }
    let new = procedure(&mut e);
    let s = e.begin_turn(&[C]);
    assert_eq!(ids(&s), vec![new, old], "never shown: ahead of the stronger tie");
    e.close_round(&[cued(new, 0.0).respond(NA), cued(old, 0.3).respond(FOLLOWED)], Some(0));
    assert_eq!(ids(&e.begin_turn(&[C])), vec![old, new], "once");
}

// ------------------------------------------------- slow returns, group 4

#[test]
fn an_element_at_or_past_the_work_limit_comes_only_as_a_slow_return_once_a_period() {
    let mut e = eng();
    let a = procedure(&mut e);
    let b = procedure(&mut e);
    assert_eq!(e.work_limit(), 0.25);
    e.set_prune_weight(a, 0.25);
    e.set_prune_weight(b, 0.2499);
    let s = e.begin_turn(&[C]);
    assert_eq!((ids(&s), groups(&s)), (vec![b, a], vec![2, 4]), "at F_WORK * H the element is out of work");
    assert_eq!((e.items[a].last_slow, s[1].showing), (Some(0), Showing::Cued));
    e.end_turn(&[cued(a, 0.0).respond(NA), cued(b, 0.0).respond(NA)]);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![b], "one slow return per element per period");
    e.close_period(None);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![b, a]);
}

#[test]
fn the_work_limit_moves_with_the_horizon() {
    let mut e = eng();
    let a = procedure(&mut e);
    e.set_prune_weight(a, 0.3);
    assert_eq!(e.peek_order(&[C])[0].group, 4);
    e.h = 2.0;
    assert_eq!((e.work_limit(), e.peek_order(&[C])[0].group), (0.5, 2));
}

#[test]
fn attention_on_a_slow_return_brings_an_element_back_into_work() {
    let mut e = eng();
    let a = procedure(&mut e);
    e.set_prune_weight(a, 0.3);
    let s = e.begin_turn(&[C]);
    assert_eq!(s[0].group, 4);
    e.end_turn(&[Occasion::of(&s[0], 0.2)]);
    e.close_period(Some(0));
    assert!(close(e.items[a].prune_weight, 0.1));
    assert_eq!(e.begin_turn(&[C])[0].group, 2);
}

#[test]
fn a_standing_element_is_offered_only_as_a_slow_return() {
    let mut e = eng();
    let a = fact(&mut e);
    e.items[a].state = State::Standing;
    let s = e.begin_turn(&[C]);
    assert_eq!((ids(&s), s[0].group), (vec![a], 4));
    e.end_turn(&[]);
    assert!(e.begin_turn(&[C]).is_empty(), "not again in this period");
    assert!(e.begin_turn(&[]).is_empty(), "and never as a recent element");
}

// ---------------------------------------------------------- recent, group 5

#[test]
fn a_recent_element_is_shown_once_a_period_for_near_periods_when_no_cue_of_its_own_matched() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, None, &[99]);
    let mut seen = Vec::new();
    for _ in 0..6 {
        let first = !e.begin_turn(&[C]).is_empty();
        e.end_turn(&[]);
        let again = !e.begin_turn(&[C]).is_empty();
        assert!(!again, "one recent showing per element per period");
        e.close_period(None);
        seen.push(first);
    }
    assert_eq!(seen, vec![true, true, true, true, false, false], "the period of creation and NEAR = 3 after it");
    let it = &e.items[a];
    assert_eq!((it.prune_weight, it.unanswered, it.insistent, it.shown_n), (0.0, 0, false, 4));
}

#[test]
fn an_element_whose_own_cue_matched_is_shown_on_that_cue_not_as_recent() {
    let mut e = eng();
    let a = fact(&mut e);
    let s = e.begin_turn(&[C]);
    assert_eq!((s[0].id, s[0].showing, s[0].group, s[0].cue), (a, Showing::Cued, 3, Some(C)));
}

#[test]
fn only_an_active_element_inside_work_is_shown_as_recent() {
    let mut e = eng();
    e.p.k_prompt = 10;
    let out = e.add_item(Kind::Fact, None, &[99]);
    let standing = e.add_item(Kind::Fact, None, &[99]);
    let leased = e.add_item(Kind::Fact, None, &[99]);
    let resolved = e.add_item(Kind::Commitment, None, &[99]);
    let ok = e.add_item(Kind::Fact, None, &[99]);
    e.set_prune_weight(out, 0.25);
    e.items[standing].state = State::Standing;
    e.items[leased].state = State::Leased;
    e.items[leased].lease_until = 9;
    e.items[resolved].state = State::Resolved;
    assert_eq!(ids(&e.begin_turn(&[])), vec![ok]);
}

#[test]
fn a_resting_element_is_not_shown_as_recent() {
    let mut e = rounds();
    let a = e.add_item(Kind::Fact, None, &[99]);
    let s = e.begin_turn(&[]);
    assert_eq!(s[0].showing, Showing::Recent);
    e.close_round(&[Occasion::of(&s[0], 0.0).respond(NOTE)], Some(0));
    assert!(e.begin_turn(&[]).is_empty(), "resting, though inside the recent window");
    e.close_round(&[], Some(0));
    assert_eq!(ids(&e.begin_turn(&[])), vec![a], "a turn passed without its cue: the rest is over");
}

#[test]
fn attention_on_its_own_cue_makes_an_element_recent_again_and_attention_on_a_recent_showing_does_not() {
    // On its own cue, at period 5: recent through period 8.
    let mut e = rounds();
    let a = fact(&mut e);
    for _ in 0..5 {
        e.close_period(None);
    }
    assert!(e.begin_turn(&[9]).is_empty(), "no longer recent by creation");
    e.close_round(&[], Some(0));
    round(&mut e, &[C], &[cued(a, 0.3)], 0);
    assert_eq!((e.items[a].last_attended, e.items[a].recent_from), (Some(6), 6));
    let mut seen = Vec::new();
    for _ in 0..5 {
        let s = e.begin_turn(&[9]);
        seen.push(!s.is_empty());
        // Attended each time it is shown as recent.
        let occs: Vec<Occasion> = s.iter().map(|x| Occasion::of(x, 0.3)).collect();
        e.close_round(&occs, Some(0));
    }
    assert_eq!(seen, vec![true, true, true, false, false], "the window is not renewed by attention inside it");
    assert_eq!((e.items[a].last_attended, e.items[a].recent_from), (Some(9), 6));
    assert!(close(e.items[a].strength, 1.0 + 4.0 * 0.3), "the attention itself counted each time");
}

// --------------------------------------------------------------- time cues

#[test]
fn a_commitment_is_a_candidate_when_its_time_cue_passes_whatever_its_weight_or_state() {
    let mut e = eng();
    let c = e.add_item(Kind::Commitment, None, &[C]);
    e.set_time_cue(c, 5);
    e.set_prune_weight(c, 0.9);
    e.items[c].state = State::Leased;
    e.items[c].lease_until = 50;
    let d = e.add_item(Kind::Commitment, None, &[C]);
    e.set_time_cue(d, 5);
    for _ in 0..4 {
        e.close_period(None);
    }
    assert!(e.begin_turn(&[]).is_empty(), "period 4: not yet");
    e.close_period(None);
    let s = e.begin_turn(&[]);
    assert_eq!((ids(&s), groups(&s)), (vec![d, c], vec![1, 1]), "the turn the cue passes");
    assert!(s.iter().all(|x| x.showing == Showing::Cued && x.cue.is_none()));
    assert_eq!(e.items[c].state, State::Active, "the lease ended with it");
    e.end_turn(&[]);
    assert!(e.begin_turn(&[]).is_empty(), "the passing is one turn");
    e.close_period(None);
    let s = e.begin_turn(&[]);
    assert_eq!((ids(&s), groups(&s)), (vec![d, c], vec![1, 4]), "afterwards on the first turn of each period, by the usual groups");
    e.end_turn(&[]);
    assert!(e.begin_turn(&[]).is_empty(), "and not on its other turns");
}

#[test]
fn a_standing_commitment_becomes_active_when_its_time_cue_passes() {
    let mut e = eng();
    let c = e.add_item(Kind::Commitment, None, &[C]);
    e.items[c].state = State::Standing;
    e.set_time_cue(c, 1);
    e.close_period(None);
    let s = e.begin_turn(&[]);
    assert_eq!((ids(&s), s[0].group, e.items[c].state), (vec![c], 1, State::Active));
}

#[test]
fn setting_a_time_cue_again_arms_it_again() {
    let mut e = eng();
    let c = e.add_item(Kind::Commitment, None, &[C]);
    e.set_prune_weight(c, 0.9);
    e.set_time_cue(c, 0);
    assert_eq!(e.begin_turn(&[])[0].group, 1);
    e.end_turn(&[Occasion::cued(c, C, 0.0).respond(LATER)]);
    e.set_time_cue(c, 2);
    e.close_period(None);
    assert!(e.begin_turn(&[]).is_empty(), "leased, and the new time has not come");
    e.close_period(None);
    let s = e.begin_turn(&[]);
    assert_eq!((ids(&s), s[0].group, e.items[c].state), (vec![c], 1, State::Active));
}

#[test]
fn a_time_cue_on_anything_but_a_commitment_is_not_acted_on() {
    let mut e = eng();
    let f = e.add_item(Kind::Fact, None, &[99]);
    let p = e.add_item(Kind::Procedure, None, &[99]);
    e.set_time_cue(f, 0);
    e.set_time_cue(p, 0);
    age(&mut e);
    assert!(e.begin_turn(&[]).is_empty());
    assert_eq!(e.items[f].shown_n + e.items[p].shown_n, 0);
}

// ------------------------------------------- section 10: threshold and form

#[test]
fn the_pruning_threshold_is_h_times_one_plus_gamma_times_uniqueness() {
    let mut e = Engine::new(Params { gamma: 0.5, ..Params::default() });
    let a = e.add_item(Kind::Fact, Some(1), &[C]);
    let _b = e.add_item(Kind::Fact, Some(1), &[C]);
    let c = e.add_item(Kind::Procedure, Some(1), &[C]);
    let d = e.add_item(Kind::Fact, None, &[C]);
    let n = e.add_item(Kind::Fact, None, &[C]);
    let x = e.add_item(Kind::Fact, Some(2), &[C]);
    assert_eq!((e.neighbours(a), e.neighbours(d), e.neighbours(n), e.neighbours(x)), (2, 0, 0, 0));
    assert!(close(e.uq(a), 1.0 / 3.0) && e.uq(d) == 1.0, "the empty topic is no topic");
    assert!(close(e.prune_threshold(a), 1.0 + 0.5 / 3.0));
    assert!(close(e.prune_threshold(d), 1.5));
    e.items[c].state = State::Leased;
    assert_eq!(e.neighbours(a), 2, "a leased neighbour is live");
    e.items[c].state = State::Resolved;
    assert!(e.neighbours(a) == 1 && close(e.prune_threshold(a), 1.25), "one that left the live set is no neighbour");
    e.h = 2.0;
    assert!(close(e.prune_threshold(a), 2.5));
    // Stage D uses the same threshold: 1.6 is past 1.5 (GAMMA = 0.5) and
    // would not be past 2.0 (GAMMA = 1).
    e.h = 1.0;
    e.set_prune_weight(d, 1.6);
    e.set_prune_weight(n, 1.4);
    assert_eq!(e.stage_d(), 1);
    assert_eq!((e.items[d].state, e.items[n].state, e.items[n].form), (State::Pruned, State::Active, Form::Stub));
}

#[test]
fn form_degrades_at_the_gist_and_stub_fractions_and_the_element_is_pruned_at_the_threshold() {
    let mut e = eng();
    let a = fact(&mut e);
    assert_eq!(e.prune_threshold(a), 2.0);
    let step = |e: &mut Engine, w: f64| {
        e.set_prune_weight(a, w);
        let n = e.stage_d();
        (e.items[a].form, e.items[a].state, n)
    };
    assert_eq!(step(&mut e, 0.99), (Form::Full, State::Active, 0));
    assert_eq!(step(&mut e, 1.0), (Form::Gist, State::Active, 0), "F_GIST * M");
    assert_eq!(step(&mut e, 1.49), (Form::Gist, State::Active, 0));
    assert_eq!(step(&mut e, 1.5), (Form::Stub, State::Active, 0), "F_STUB * M");
    assert_eq!(step(&mut e, 1.99), (Form::Stub, State::Active, 0));
    assert_eq!(step(&mut e, 2.0), (Form::Stub, State::Pruned, 1), "M");
    assert_eq!((e.items[a].trace_until, e.traces()), (Some(500), 1));
}

#[test]
fn lost_detail_does_not_come_back_when_prune_weight_falls() {
    let mut e = eng();
    let a = fact(&mut e);
    e.set_prune_weight(a, 1.6);
    e.stage_d();
    assert_eq!(e.items[a].form, Form::Stub);
    for _ in 0..3 {
        e.end_turn(&[cued(a, 1.0)]);
        e.close_period(Some(0));
        e.stage_d();
    }
    assert_eq!((e.items[a].prune_weight, e.items[a].form), (0.0, Form::Stub));
    e.set_prune_weight(a, 1.1);
    e.stage_d();
    assert_eq!(e.items[a].form, Form::Stub, "nor does a later, smaller rise make it a gist again");
}

#[test]
fn stage_d_acts_only_on_an_element_whose_own_weight_has_risen_since_it_was_last_processed() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, Some(1), &[C]);
    let _b = e.add_item(Kind::Fact, Some(1), &[C]);
    e.set_prune_weight(a, 1.0);
    e.stage_d();
    assert_eq!(e.items[a].form, Form::Gist, "M = 1.5: gist from 0.75, stub from 1.125");
    // A new neighbour lowers the threshold: M = 4/3, stub from 1.0.
    let _c = e.add_item(Kind::Fact, Some(1), &[C]);
    assert_eq!(e.stage_d(), 0);
    assert_eq!(e.items[a].form, Form::Gist, "its own weight did not rise: a change among its neighbours degrades nothing");
    e.set_prune_weight(a, 1.001);
    e.stage_d();
    assert_eq!(e.items[a].form, Form::Stub);
}

#[test]
fn an_element_set_up_at_a_starting_weight_is_not_degraded_until_its_weight_rises() {
    let mut e = primed();
    let a = fact(&mut e);
    e.set_start(a, 1.0, 1.7);
    assert_eq!(e.stage_d(), 0);
    assert_eq!(e.items[a].form, Form::Full, "it started there: nothing rose");
    e.end_turn(&[cued(a, 0.0)]);
    e.stage_d();
    assert_eq!(e.items[a].form, Form::Stub, "passed over once: it rose");
}

#[test]
fn stage_d_goes_in_descending_order_of_prune_weight_and_reads_uniqueness_afresh() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, Some(1), &[C]);
    let b = e.add_item(Kind::Fact, Some(1), &[C]);
    e.set_prune_weight(b, 1.9);
    e.set_prune_weight(a, 1.6);
    // With one neighbour each, M = 1.5 and both are past it. The heavier
    // goes first; the other is then the last of its topic, M = 2.0, and it
    // stays.
    assert_eq!(e.stage_d(), 1);
    assert_eq!((e.items[b].state, e.items[a].state, e.items[a].form), (State::Pruned, State::Active, Form::Stub));
}

#[test]
fn the_last_element_of_a_topic_is_harder_to_prune_than_one_of_many() {
    let mut e = eng();
    let lone = e.add_item(Kind::Fact, Some(1), &[C]);
    let many: Vec<usize> = (0..4).map(|_| e.add_item(Kind::Fact, Some(2), &[C])).collect();
    e.set_prune_weight(lone, 1.3);
    e.set_prune_weight(many[0], 1.3);
    assert_eq!(e.stage_d(), 1);
    assert_eq!((e.items[lone].state, e.items[many[0]].state), (State::Active, State::Pruned), "M = 2.0 against M = 1.25");
}

// ------------------------------------------------- section 10: traces, regret

/// A fact on cue C, pruned, with its trace; nothing is recent.
fn with_trace(mut e: Engine) -> (Engine, usize) {
    let a = fact(&mut e);
    e.set_prune_weight(a, 2.5);
    assert_eq!(e.stage_d(), 1);
    age(&mut e);
    (e, a)
}

#[test]
fn a_trace_that_reaches_trace_life_unattended_is_deleted_and_the_horizon_moves_in() {
    let mut e = eng();
    e.p.trace_life = 3;
    let a = fact(&mut e);
    e.set_prune_weight(a, 2.5);
    e.stage_d();
    assert_eq!(e.items[a].trace_until, Some(3));
    e.close_period(None);
    e.close_period(None);
    assert!(e.items[a].is_trace() && e.h == 1.0 && e.begin_turn(&[C])[0].group == 4);
    e.close_period(None);
    assert!(!e.items[a].is_trace() && e.items[a].state == State::Pruned);
    assert!(close(e.h, 0.99) && e.unmissed == 1 && e.regrets == 0);
    assert!(e.begin_turn(&[C]).is_empty(), "nothing is left to return");
}

#[test]
fn real_attention_to_a_returning_trace_restores_it_as_a_stub_and_moves_the_horizon_out() {
    let (mut e, a) = with_trace(eng());
    let s = e.begin_turn(&[C]);
    assert_eq!((ids(&s), s[0].group), (vec![a], 4));
    let r = e.end_turn(&[Occasion::of(&s[0], 0.2)]);
    assert!(r.scored[0].regret && r.scored[0].attended);
    assert!(close(e.h, 1.1) && e.regrets == 1 && e.traces() == 0);
    let it = &e.items[a];
    assert_eq!((it.state, it.form, it.trace_until, it.last_attended), (State::Active, Form::Stub, None, Some(4)));
    assert!(close(it.prune_weight, 0.275) && it.period_base == it.prune_weight && it.checked_weight == it.prune_weight);
    e.close_period(Some(0));
    let it = &e.items[a];
    assert!(close(it.prune_weight, 0.075) && close(it.strength, 1.2), "the attention then applies as to any element");
    assert!(it.away.n == 1 && close(it.away.avg, 0.2), "the restoring jump is no movement of attention");
    assert_eq!(e.peek_order(&[C])[0].group, 3, "back in work");
    assert_eq!(e.stage_d(), 0);
    assert_eq!(e.items[a].state, State::Active);
}

#[test]
fn access_to_a_trace_without_attention_and_a_fetched_trace_change_nothing() {
    let (mut e, a) = with_trace(eng());
    let before = e.items[a].clone();
    let s = e.begin_turn(&[C]);
    let r = e.end_turn(&[Occasion::of(&s[0], 0.0).respond(NOTE)]);
    assert!(r.scored.is_empty() && r.unscored == vec![a]);
    let r = e.end_turn(&[Occasion::fetched(a, &[C], 0.6)]);
    assert!(r.scored.is_empty() && r.unscored == vec![a]);
    let r = e.end_turn(&[Occasion::recent(a, 0.6)]);
    assert!(r.scored.is_empty());
    e.close_period(Some(1));
    let it = &e.items[a];
    assert_eq!((it.state, it.prune_weight, it.strength, it.trace_until), (State::Pruned, 2.5, 1.0, before.trace_until));
    assert_eq!((e.h, e.regrets), (1.0, 0));
}

#[test]
fn the_horizon_stays_between_h_min_and_h_max() {
    let (mut e, a) = with_trace(eng());
    e.h = 2.95;
    e.end_turn(&[cued(a, 0.2)]);
    assert_eq!(e.h, 3.0);

    let mut e = eng();
    e.p.trace_life = 1;
    e.h = 0.505;
    let (a, b) = (fact(&mut e), fact(&mut e));
    e.set_prune_weight(a, 9.0);
    e.set_prune_weight(b, 9.0);
    assert_eq!(e.stage_d(), 2);
    e.close_period(None);
    assert_eq!((e.h, e.unmissed), (0.5, 2));
}

// ------------------------------------------------------- D8: what moves what

#[test]
fn time_alone_changes_no_weight() {
    let mut e = eng();
    let a = procedure(&mut e);
    let b = e.add_item(Kind::Fact, Some(1), &[2]);
    let c = e.add_item(Kind::Commitment, Some(1), &[3]);
    e.end_turn(&[cued(a, 0.3), Occasion::cued(b, 2, 0.1)]);
    e.close_period(Some(-1));
    e.set_prune_weight(c, 0.2);
    let before = e.clone();
    for k in 0..200i32 {
        e.close_period(Some(((k % 3) - 1) as i8));
        e.idle_pass(|_, _| IdleOutcome::Nothing);
    }
    for (x, y) in e.items.iter().zip(&before.items) {
        assert_eq!((x.strength, x.prune_weight, &x.ties, x.away, x.gain), (y.strength, y.prune_weight, &y.ties, y.away, y.gain));
        assert_eq!((x.state, x.form, x.v_for, x.v_against), (y.state, y.form, y.v_for, y.v_against));
    }
    assert_eq!(e.h, before.h);
}

#[test]
fn an_element_that_is_never_surfaced_does_not_move_toward_pruning() {
    let mut e = rounds();
    let busy = procedure(&mut e);
    let quiet = e.add_item(Kind::Fact, None, &[50]);
    for _ in 0..300 {
        round(&mut e, &[C], &[cued(busy, 0.4)], 0);
        e.idle_pass(|_, _| IdleOutcome::Nothing);
    }
    let it = &e.items[quiet];
    assert_eq!((it.prune_weight, it.state, it.form, it.strength), (0.0, State::Active, Form::Full, 1.0));
}

#[test]
fn an_element_that_keeps_being_surfaced_and_gets_no_attention_is_pruned_in_the_end() {
    let mut e = rounds();
    let busy = e.add_item(Kind::Procedure, None, &[2]);
    let idle = procedure(&mut e);
    let mut last = 0.0;
    for _ in 0..600 {
        round(&mut e, &[C, 2], &[Occasion::cued(busy, 2, 0.4)], 0);
        e.idle_pass(|_, _| IdleOutcome::Nothing);
        let w = e.items[idle].prune_weight;
        assert!(w >= last, "it never moves back");
        last = w;
        if e.items[idle].state == State::Pruned {
            break;
        }
    }
    assert_eq!(e.items[idle].state, State::Pruned);
    assert_eq!((e.items[busy].state, e.items[busy].form, e.items[busy].prune_weight), (State::Active, Form::Full, 0.0));
}
