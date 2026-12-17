// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! What measured attention adds (live-test.md section 9), ties (section 4),
//! responses (section 5), the table of section 6, rescue and cooling off.

use super::*;

// ------------------------------------------------ section 5: complied, notes

#[test]
fn complied_follows_the_ordered_table() {
    use Complied::*;
    let f = Some(FOLLOWED);
    assert_eq!(judge_complied(false, f, true, true, true), Unknown, "no check");
    assert_eq!(judge_complied(true, Some(ADAPTED), true, true, true), Unknown, "adapted");
    assert_eq!(judge_complied(true, f, true, true, false), Yes, "seen needs no governed action");
    assert_eq!(judge_complied(true, f, false, false, true), Yes);
    assert_eq!(judge_complied(true, f, false, true, false), No);
    assert_eq!(judge_complied(true, f, true, false, true), No);
    assert_eq!(judge_complied(true, None, true, false, false), Unknown, "nothing governed, nothing seen");
    assert_eq!(judge_complied(true, None, false, false, false), Unknown);
}

#[test]
fn a_note_repeats_last_note_only_after_trimming_lower_casing_and_collapsing_whitespace() {
    assert_eq!(normalise_note("  Not   HERE\tnow "), "not here now");
    assert!(note_repeats(Some("Not  here"), " not here "));
    assert!(!note_repeats(Some("not here"), "not there"));
    assert!(!note_repeats(None, "not here"), "a first note repeats nothing");
    assert!(!note_repeats(Some(""), "   "), "an empty note is no note");
}

#[test]
fn last_note_changes_only_on_a_non_empty_note() {
    assert_eq!(next_last_note(None, "first"), Some("first".to_string()));
    assert_eq!(next_last_note(Some("first".into()), "  "), Some("first".to_string()));
    assert_eq!(next_last_note(Some("first".into()), "second"), Some("second".to_string()));
}

#[test]
fn a_response_applies_only_to_the_kinds_section_5_gives_it() {
    use Kind::*;
    let table = [
        (NOTE, [true, false, false, true]),
        (USED, [true, false, false, true]),
        (LATER, [true, true, true, true]),
        (Response::Resolve, [false, true, false, false]),
        (FOLLOWED, [false, false, true, true]),
        (ADAPTED, [false, false, true, true]),
        (DECLINED, [false, false, true, true]),
        (NA, [false, false, true, true]),
        (Response::Revise, [true, true, true, true]),
    ];
    for (r, want) in table {
        for (k, kind) in [Fact, Commitment, Procedure, Caution].into_iter().enumerate() {
            assert_eq!(r.applies_to(kind), want[k], "{r:?} on {kind:?}");
        }
    }
}

// ------------------------------------- live 9: what measured attention adds

#[test]
fn attention_adds_its_share_to_strength_and_tie_and_takes_it_from_prune_weight_at_the_close() {
    let mut e = eng();
    let a = procedure(&mut e);
    e.set_prune_weight(a, 0.5);
    let r = e.end_turn(&[cued(a, 0.2)]);
    assert!(r.scored[0].attended && close(r.scored[0].counted, 0.2));
    let it = &e.items[a];
    assert_eq!((it.strength, it.tie(C), it.prune_weight), (1.0, 1.0, 0.5), "nothing moves before the close");
    let c = e.close_period(Some(0));
    let it = &e.items[a];
    assert!(close(it.strength, 1.2), "strength += s");
    assert!(close(it.tie(C), 1.2), "tie += s");
    assert!(close(it.prune_weight, 0.3), "prune_weight -= s");
    assert_eq!(c.moved.len(), 1);
    let m = &c.moved[0];
    assert!(m.id == a && close(m.strength, 0.2) && close(m.fall, 0.2) && m.ties.len() == 1 && close(m.ties[0].1, 0.2));
}

#[test]
fn what_attention_adds_is_scaled_by_one_plus_the_surprise_of_the_rating_whatever_its_sign() {
    let run = |earlier: &[i8], r: i8| {
        let mut e = eng();
        for &x in earlier {
            e.close_period(Some(x));
        }
        let a = procedure(&mut e);
        e.set_prune_weight(a, 0.9);
        e.end_turn(&[cued(a, 0.2)]);
        let c = e.close_period(Some(r));
        let it = &e.items[a];
        (c.e, it.strength - 1.0, it.tie(C) - 1.0, 0.9 - it.prune_weight)
    };
    let (e0, s, t, w) = run(&[], 0);
    assert!(e0 == 0.0 && close(s, 0.2) && close(t, 0.2) && close(w, 0.2), "about usual: s alone");
    let (e1, s, t, w) = run(&[], -1);
    assert!(e1 == 1.0 && close(s, 0.4) && close(t, 0.4) && close(w, 0.4), "a first worse-than-usual: s * 2");
    let (e2, s, t, w) = run(&[], 1);
    assert!(e2 == 1.0 && close(s, 0.4) && close(t, 0.4) && close(w, 0.4), "the sign changes nothing here");
    let (e3, s, t, w) = run(&[1, 1, -1], -1);
    assert!(close(e3, 2.0 / 3.0) && close(s, 0.2 * 5.0 / 3.0) && close(t, s) && close(w, s), "s * (1 + 2/3)");
}

#[test]
fn strength_and_ties_are_running_totals_with_no_cap() {
    let mut e = rounds();
    let a = procedure(&mut e);
    for _ in 0..40 {
        round(&mut e, &[C], &[cued(a, 1.0)], 0);
    }
    assert!(close(e.items[a].strength, 41.0) && close(e.items[a].tie(C), 41.0));
}

#[test]
fn prune_weight_does_not_fall_below_zero_and_the_fall_reported_is_the_fall_applied() {
    let mut e = eng();
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.05);
    e.end_turn(&[cued(a, 0.2)]);
    let c = e.close_period(Some(0));
    assert_eq!(e.items[a].prune_weight, 0.0);
    assert!(close(c.moved[0].fall, 0.05) && close(c.moved[0].strength, 0.2));
}

#[test]
fn showing_alone_changes_no_weight() {
    let mut e = primed();
    let a = procedure(&mut e);
    e.set_prune_weight(a, 0.1);
    let before = e.items[a].clone();
    let s = e.begin_turn(&[C]);
    assert_eq!(s[0].id, a);
    let it = &e.items[a];
    assert_eq!(
        (it.strength, it.prune_weight, &it.ties, it.away, it.gain),
        (before.strength, before.prune_weight, &before.ties, before.away, before.gain),
        "being shown moved nothing"
    );
    // The round ends with the element neither attended nor answered: it was
    // passed over, which moves it toward pruning and never strengthens it.
    e.end_turn(&[]);
    e.close_period(Some(1));
    let it = &e.items[a];
    assert_eq!((it.strength, &it.ties), (before.strength, &before.ties));
    assert!(it.prune_weight > 0.1);
}

#[test]
fn a_response_carries_no_weight_of_its_own() {
    for r in RESPONSES {
        // No thinking spent: whatever the response says, nothing is earned.
        let mut e = eng();
        let a = e.add_item(Kind::Caution, None, &[C]);
        e.set_prune_weight(a, 0.2);
        e.end_turn(&[cued(a, 0.0).respond(r)]);
        e.close_period(Some(1));
        let it = &e.items[a];
        assert_eq!((it.strength, it.tie(C), it.prune_weight), (1.0, 1.0, 0.2), "{r:?} with no attention");
        // Thinking spent: the same amounts whatever the response.
        let mut e = eng();
        let a = e.add_item(Kind::Caution, None, &[C]);
        e.set_prune_weight(a, 0.2);
        e.end_turn(&[cued(a, 0.1).respond(r)]);
        e.close_period(Some(0));
        let it = &e.items[a];
        assert!(close(it.strength, 1.1) && close(it.tie(C), 1.1) && close(it.prune_weight, 0.1), "{r:?} with attention");
    }
}

#[test]
fn s_mean_is_the_running_mean_of_the_shares_of_attended_elements() {
    let mut e = eng();
    let (a, b, c) = (fact(&mut e), fact(&mut e), fact(&mut e));
    e.end_turn(&[cued(a, 0.2), cued(b, 0.4), cued(c, 0.0)]);
    assert_eq!((e.s_mean, e.s_n), (0.0, 0), "it takes in a period's shares when the period is closed");
    e.close_period(Some(-1));
    assert!(close(e.s_mean, 0.3) && e.s_n == 2, "not attended is no part of the mean, and the rating does not enter it");
    e.end_turn(&[cued(a, 0.6)]);
    e.close_period(None);
    assert!(close(e.s_mean, 0.4) && e.s_n == 3);
}

#[test]
fn the_thought_spent_on_an_element_that_left_the_live_set_still_enters_s_mean() {
    let mut e = eng();
    let c = e.add_item(Kind::Commitment, None, &[C]);
    e.end_turn(&[cued(c, 0.4).respond(Response::Resolve)]);
    e.close_period(None);
    assert!(close(e.s_mean, 0.4) && e.s_n == 1);
    assert_eq!(e.items[c].strength, 1.0, "the element itself gets no update");
}

#[test]
fn being_passed_over_adds_s_mean_over_one_plus_strength() {
    let mut e = primed();
    let a = fact(&mut e);
    let b = fact(&mut e);
    e.items[b].strength = 3.0;
    let r = e.end_turn(&[cued(a, 0.0), cued(b, 0.0)]);
    assert!(close(e.items[a].prune_weight, 0.2 / 2.0));
    assert!(close(e.items[b].prune_weight, 0.2 / 4.0), "a stronger element moves less");
    assert!(close(r.scored[0].passed_over, 0.1) && !r.scored[0].attended);
    assert_eq!((e.items[a].strength, e.items[a].tie(C), e.items[a].unanswered), (1.0, 1.0, 1));
    e.close_period(Some(1));
    assert!(close(e.items[a].prune_weight, 0.1), "the close adds nothing to an element that was not attended");
}

#[test]
fn until_something_has_been_attended_being_passed_over_adds_nothing_but_is_still_unanswered() {
    let mut e = eng();
    let a = fact(&mut e);
    let r = e.end_turn(&[cued(a, 0.0)]);
    assert_eq!((e.s_n, e.items[a].prune_weight, r.scored[0].passed_over), (0, 0.0, 0.0));
    assert_eq!((e.items[a].unanswered, e.items[a].insistent), (1, true));
}

#[test]
fn being_passed_over_is_priced_by_the_attention_of_periods_already_closed() {
    let mut e = rounds();
    let a = fact(&mut e);
    let b = fact(&mut e);
    e.close_round(&[cued(b, 0.0), cued(a, 0.4)], None);
    assert_eq!(e.items[b].prune_weight, 0.0, "nothing had been attended in a closed period yet");
    e.close_round(&[cued(b, 0.0), cued(a, 0.4)], None);
    assert!(close(e.items[b].prune_weight, 0.4 / 2.0), "priced by the round before");
}

#[test]
fn over_a_period_of_several_rounds_the_share_is_of_the_whole_periods_thinking_and_is_applied_once() {
    let mut e = eng();
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.9);
    e.end_turn(&[cued(a, 0.1)]);
    e.end_turn(&[cued(a, 0.2)]);
    assert!(close(e.items[a].period_share(), 0.3));
    assert_eq!((e.items[a].strength, e.items[a].prune_weight), (1.0, 0.9));
    e.close_period(Some(-1));
    let it = &e.items[a];
    assert!(close(it.strength, 1.3) && close(it.tie(C), 1.3) && close(it.prune_weight, 0.6), "(0.1 + 0.2) / 2 rounds * (1 + 1)");
    assert!(it.gain.n == 1 && close(it.gain.avg, 0.3), "one value per period");
    assert_eq!(it.period_share(), 0.0);
    assert!(close(e.s_mean, 0.15) && e.s_n == 1, "the share of the period, between 0 and 1");
}

#[test]
fn a_share_that_is_not_between_zero_and_one_is_read_as_the_nearest_bound() {
    let mut e = eng();
    let (a, b, c, d) = (fact(&mut e), fact(&mut e), fact(&mut e), fact(&mut e));
    let r = e.end_turn(&[cued(a, -0.5), cued(b, f64::NAN), cued(c, 7.0), cued(d, 0.0).split(0.8, 0.9)]);
    let counted: Vec<f64> = r.scored.iter().map(|s| s.counted).collect();
    assert_eq!(counted, vec![0.0, 0.0, 1.0, 1.0]);
    assert!(!r.scored[0].attended && !r.scored[1].attended);
}

#[test]
fn several_occasions_for_one_element_are_merged_into_one() {
    let mut e = eng();
    let a = fact(&mut e);
    let r = e.end_turn(&[cued(a, 0.1), Occasion::fetched(a, &[7], 0.2).respond(USED)]);
    assert_eq!(r.scored.len(), 1);
    assert!(close(r.scored[0].counted, 0.3));
    assert!(e.items[a].rest_until > 0, "the response was applied");
    e.close_period(Some(0));
    assert!(e.s_n == 1 && close(e.s_mean, 0.3), "one element, one share");
    assert!(close(e.items[a].strength, 1.3) && close(e.items[a].tie(C), 1.3) && close(e.items[a].tie(7), 0.3));
}

#[test]
fn an_element_shown_and_not_mentioned_by_the_harness_was_passed_over() {
    let mut e = primed();
    let a = procedure(&mut e);
    let b = procedure(&mut e);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![a, b]);
    let r = e.end_turn(&[cued(a, 0.3)]);
    assert_eq!(r.scored.len(), 2);
    assert!(close(e.items[b].prune_weight, 0.2 / 2.0));
    assert_eq!((e.items[b].unanswered, e.items[b].insistent), (1, true));
    assert!(e.shown.is_empty(), "the round is over");
    e.end_turn(&[]);
    assert_eq!(e.items[b].unanswered, 1, "a second end of turn does not count the same showing again");
}

#[test]
fn the_result_does_not_depend_on_the_order_of_the_occasions() {
    let build = |rev: bool| {
        let mut e = eng();
        let ids: Vec<usize> = (0..5).map(|_| e.add_item(Kind::Procedure, Some(3), &[C])).collect();
        e.end_turn(&[cued(ids[0], 0.5)]);
        for _ in 0..11 {
            e.close_period(None);
        }
        for &i in &ids {
            e.set_prune_weight(i, 0.6);
        }
        let mut occs = vec![
            cued(ids[0], 0.25),
            cued(ids[1], 0.0).complied(Complied::No),
            cued(ids[2], 0.75).respond(FOLLOWED),
            cued(ids[3], 0.0).respond(LATER),
            cued(ids[4], 0.5),
        ];
        if rev {
            occs.reverse();
        }
        e.end_turn(&occs);
        e.close_period(Some(1));
        e
    };
    let (x, y) = (build(false), build(true));
    for (a, b) in x.items.iter().zip(&y.items) {
        assert!(close(a.prune_weight, b.prune_weight) && close(a.strength, b.strength) && close(a.tie(C), b.tie(C)));
        assert_eq!((a.state, a.unanswered, a.miss_run, a.insistent), (b.state, b.unanswered, b.miss_run, b.insistent));
    }
    assert!(close(x.s_mean, y.s_mean));
}

// --------------------------------------------------------- section 4: ties

#[test]
fn an_own_cue_starts_at_t0_and_an_element_is_a_candidate_only_while_its_tie_is_at_least_t0() {
    let mut e = Engine::new(Params { t0: 0.6, ..Params::default() });
    let a = e.add_item(Kind::Fact, None, &[C, 2, 2]);
    age(&mut e);
    assert_eq!(e.items[a].ties.len(), 2, "a cue given twice is one tie");
    assert!(e.items[a].ties.iter().all(|t| t.weight == 0.6 && t.own));
    assert_eq!(ids(&e.peek_order(&[C])), vec![a]);
    e.set_tie(a, C, 0.5999);
    assert!(e.peek_order(&[C]).is_empty(), "just under T0 = 0.6");
    assert_eq!(ids(&e.peek_order(&[2])), vec![a], "its other cue still brings it up");
    e.set_tie(a, C, 0.6);
    assert_eq!(ids(&e.peek_order(&[C])), vec![a]);
}

#[test]
fn attention_strengthens_only_the_cue_that_brought_the_element_up() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, None, &[1, 2]);
    e.end_turn(&[Occasion::cued(a, 2, 0.3)]);
    e.close_period(Some(0));
    assert!(close(e.items[a].tie(2), 1.3));
    assert_eq!(e.items[a].tie(1), 1.0);
}

#[test]
fn a_recent_showing_strengthens_no_tie() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, None, &[99]);
    let s = e.begin_turn(&[C]);
    assert_eq!((s[0].id, s[0].showing), (a, Showing::Recent));
    let mut o = e.occasion(a).share(0.3);
    assert!(o.showing == Showing::Recent && o.cues.is_empty());
    // Even if the harness names the round's context for it.
    o.cues = vec![C];
    e.end_turn(&[o]);
    e.close_period(Some(0));
    let it = &e.items[a];
    assert_eq!((it.ties.len(), it.tie(99), it.tie(C)), (1, 1.0, 0.0));
    assert!(close(it.strength, 1.3), "the attention still counts for the element itself");
}

#[test]
fn a_fetched_element_gains_a_tie_from_zero_to_every_cue_of_the_context_and_is_offered_there_from_t0() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, None, &[99]);
    age(&mut e);
    assert!(e.begin_turn(&[1, 2]).is_empty());
    let o = e.occasion(a).share(0.4);
    assert_eq!((o.showing, o.cues.clone()), (Showing::Fetched, vec![1, 2]), "not shown: fetched, in the round's context");
    e.end_turn(&[o]);
    e.close_period(Some(-1));
    let it = &e.items[a];
    assert!(close(it.tie(1), 0.8) && close(it.tie(2), 0.8), "from 0, by s * (1 + e) = 0.4 * 2");
    assert!(it.ties.iter().filter(|t| t.cue != 99).all(|t| !t.own));
    assert_eq!(it.tie(99), 1.0, "its own cue was not in the context");
    let on_cue = |e: &Engine, c: u32| -> Vec<usize> { e.peek_order(&[c]).iter().filter(|s| s.showing == Showing::Cued).map(|s| s.id).collect() };
    assert!(on_cue(&e, 1).is_empty(), "0.8 is under T0: it comes up there only as a recent element");
    assert_eq!(e.peek_order(&[1])[0].showing, Showing::Recent);
    e.end_turn(&[Occasion::fetched(a, &[1], 0.4)]);
    e.close_period(Some(0));
    assert!(close(e.items[a].tie(1), 1.2));
    assert_eq!(on_cue(&e, 1), vec![a], "its gains there have reached T0");
    assert!(on_cue(&e, 2).is_empty());
}

#[test]
fn ties_never_weaken_with_time() {
    let mut e = eng();
    let a = fact(&mut e);
    e.end_turn(&[cued(a, 0.7)]);
    e.close_period(Some(0));
    let tie = e.items[a].tie(C);
    for _ in 0..50 {
        e.close_period(Some(1));
        e.idle_pass(|_, _| IdleOutcome::Nothing);
    }
    assert_eq!(e.items[a].tie(C), tie);
    assert!(close(tie, 1.7));
}

#[test]
fn when_several_cues_match_the_strongest_tie_is_the_cue_that_brought_the_element_up() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, None, &[1, 2]);
    e.set_tie(a, 2, 1.5);
    let s = e.begin_turn(&[1, 2]);
    assert_eq!((s[0].id, s[0].cue), (a, Some(2)));
    assert_eq!(e.occasion(a).cues, vec![2], "and it is the one attention strengthens");
}

// ---------------------------------------------------- section 5: responses

#[test]
fn a_note_on_a_fact_gives_a_rest_of_rest_turns_while_its_cue_keeps_matching() {
    let mut e = eng();
    e.p.n_period = 100;
    let a = fact(&mut e);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![a]);
    e.end_turn(&[cued(a, 0.0).respond(NOTE)]);
    for turn in 1..=5 {
        assert!(e.begin_turn(&[C]).is_empty(), "turn {turn}: resting");
        e.end_turn(&[]);
    }
    assert_eq!(ids(&e.begin_turn(&[C])), vec![a], "REST = 5 further turns have passed");
}

#[test]
fn a_rest_ends_after_a_turn_in_which_none_of_the_elements_cues_matched() {
    let mut e = eng();
    let a = fact(&mut e);
    age(&mut e);
    e.begin_turn(&[C]);
    e.end_turn(&[cued(a, 0.0).respond(USED)]);
    assert!(e.begin_turn(&[C]).is_empty());
    e.end_turn(&[]);
    assert!(e.begin_turn(&[9]).is_empty());
    e.end_turn(&[]);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![a], "a turn passed without its cue");
}

#[test]
fn the_turn_of_the_response_itself_does_not_end_a_rest() {
    let mut e = eng();
    let a = fact(&mut e);
    age(&mut e);
    // Fetched and noted in a turn on another cue.
    e.begin_turn(&[9]);
    e.end_turn(&[Occasion::fetched(a, &[9], 0.0).respond(NOTE)]);
    assert!(e.begin_turn(&[C]).is_empty(), "the rest holds on the next turn, on its own cue");
    e.end_turn(&[]);
    e.begin_turn(&[9]);
    e.end_turn(&[]);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![a]);
}

#[test]
fn a_procedure_response_releases_for_this_turn_only() {
    let mut e = eng();
    let p = procedure(&mut e);
    e.begin_turn(&[C]);
    e.end_turn(&[cued(p, 0.0).respond(DECLINED)]);
    assert_eq!(e.items[p].rest_until, 0);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![p], "a candidate again on the next turn its cue matches");
}

#[test]
fn a_response_that_does_not_apply_to_the_kind_changes_no_state_gives_no_rest_and_carries_no_weight() {
    let mut e = primed();
    let f = fact(&mut e);
    let g = fact(&mut e);
    let p = procedure(&mut e);
    e.end_turn(&[cued(f, 0.0).respond(FOLLOWED), cued(g, 0.0).respond(Response::Resolve), cued(p, 0.0).respond(NOTE)]);
    for i in [f, g, p] {
        let it = &e.items[i];
        assert_eq!((it.state, it.rest_until, it.strength, it.tie(C)), (State::Active, 0, 1.0, 1.0), "item {i}");
        assert!(close(it.prune_weight, 0.1) && it.unanswered == 1, "no thought was measured: it was passed over like any other");
        assert!(!it.insistent, "it is a response all the same: the occasion is released");
    }
}

#[test]
fn resolve_resolves_a_commitment_and_a_resolved_element_gets_no_update() {
    let mut e = eng();
    let c = e.add_item(Kind::Commitment, None, &[C]);
    e.end_turn(&[cued(c, 0.5).respond(Response::Resolve)]);
    assert_eq!(e.items[c].state, State::Resolved);
    e.close_period(Some(-1));
    let it = &e.items[c];
    assert_eq!((it.strength, it.tie(C), it.v_against, it.gain.n), (1.0, 1.0, 0, 0), "it left the live set during the period");
    assert!(e.begin_turn(&[C]).is_empty());
}

#[test]
fn later_leases_for_the_stated_periods_or_lease_by_default() {
    let mut e = eng();
    let (a, b, c, d) = (fact(&mut e), fact(&mut e), fact(&mut e), fact(&mut e));
    e.close_period(None);
    e.end_turn(&[
        cued(a, 0.0).respond(LATER),
        cued(b, 0.0).respond(Response::Later { periods: Some(2), cue: Some(7) }),
        cued(c, 0.0).respond(Response::Later { periods: Some(0), cue: None }),
        cued(d, 0.0).respond(Response::Later { periods: Some(1), cue: None }),
    ]);
    assert_eq!((e.items[a].state, e.items[a].lease_until, e.items[a].lease_cue), (State::Leased, 1 + 5, None));
    assert_eq!((e.items[b].state, e.items[b].lease_until, e.items[b].lease_cue), (State::Leased, 3, Some(7)));
    e.close_period(None);
    assert_eq!((e.items[c].state, e.items[d].state), (State::Active, State::Active), "later(0) is later(1)");
    assert_eq!(e.items[b].state, State::Leased);
}

#[test]
fn a_lease_ends_at_the_start_of_period_lease_until_and_not_before() {
    let mut e = eng();
    let a = fact(&mut e);
    e.end_turn(&[cued(a, 0.0).respond(Response::Later { periods: Some(3), cue: None })]);
    e.close_period(None);
    e.close_period(None);
    assert_eq!((e.period, e.items[a].state), (2, State::Leased));
    assert!(e.begin_turn(&[C]).is_empty(), "a leased element is not shown");
    e.close_period(None);
    assert_eq!((e.period, e.items[a].state), (3, State::Active));
    assert_eq!(ids(&e.begin_turn(&[C])), vec![a]);
}

#[test]
fn a_lease_ends_in_the_turn_its_lease_cue_matches_at_the_prompt_point_or_at_a_tool_point() {
    let lease = Response::Later { periods: Some(50), cue: Some(7) };
    let mut e = eng();
    let a = fact(&mut e);
    e.end_turn(&[cued(a, 0.0).respond(lease)]);
    assert!(e.begin_turn(&[C]).is_empty());
    e.end_turn(&[]);
    assert_eq!(ids(&e.begin_turn(&[7, C])), vec![a], "active again, and shown since its own cue matched too");
    assert_eq!((e.items[a].state, e.items[a].lease_cue), (State::Active, None));

    let mut e = eng();
    let a = fact(&mut e);
    e.end_turn(&[cued(a, 0.0).respond(lease)]);
    assert!(e.begin_turn(&[C]).is_empty());
    e.add_context(7);
    assert_eq!((e.items[a].state, e.items[a].lease_cue), (State::Active, None), "the cue matched at a tool point");
    assert_eq!(e.context, vec![C, 7]);
}

#[test]
fn a_standing_element_that_was_leased_is_active_when_the_lease_ends() {
    let mut e = eng();
    let a = fact(&mut e);
    e.items[a].state = State::Standing;
    e.end_turn(&[cued(a, 0.0).respond(Response::Later { periods: Some(1), cue: None })]);
    assert_eq!(e.items[a].state, State::Leased);
    e.close_period(None);
    assert_eq!(e.items[a].state, State::Active);
}

#[test]
fn a_bare_later_quiets_an_element_that_is_still_recent() {
    let mut e = eng();
    let a = e.add_item(Kind::Commitment, None, &[99]);
    let s = e.begin_turn(&[]);
    assert_eq!((s[0].id, s[0].group), (a, 5));
    e.end_turn(&[e.occasion(a).respond(LATER)]);
    assert_eq!(e.items[a].state, State::Leased);
    for _ in 0..3 {
        e.close_period(None);
        assert!(e.begin_turn(&[]).is_empty(), "leased: not shown as recent, though inside the NEAR window");
        e.end_turn(&[]);
    }
}

#[test]
fn a_resolved_commitment_is_not_shown_as_recent() {
    let mut e = eng();
    let a = e.add_item(Kind::Commitment, None, &[99]);
    e.end_turn(&[Occasion::cued(a, 99, 0.3).respond(Response::Resolve)]);
    assert!(e.begin_turn(&[]).is_empty());
}

#[test]
fn ignoring_a_cued_showing_makes_the_element_insistent_and_it_goes_first_in_its_group() {
    let mut e = eng();
    let x = procedure(&mut e);
    let y = procedure(&mut e);
    e.set_tie(y, C, 1.5);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![y, x]);
    e.end_turn(&[cued(y, 0.0).respond(DECLINED)]);
    assert!(e.items[x].insistent && !e.items[y].insistent);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![x, y], "ahead of the stronger tie");
}

#[test]
fn any_response_even_a_bare_one_clears_insistent() {
    for r in RESPONSES {
        let mut e = eng();
        let a = e.add_item(Kind::Caution, None, &[C]);
        e.end_turn(&[cued(a, 0.0)]);
        assert!(e.items[a].insistent);
        e.end_turn(&[cued(a, 0.0).respond(r)]);
        assert!(!e.items[a].insistent, "{r:?}");
    }
}

#[test]
fn no_response_on_a_showing_that_was_not_on_the_elements_own_cue_does_not_make_it_insistent() {
    let mut e = eng();
    let a = fact(&mut e);
    e.end_turn(&[Occasion::recent(a, 0.0)]);
    e.end_turn(&[Occasion::fetched(a, &[C], 0.0)]);
    assert!(!e.items[a].insistent);
}

#[test]
fn doing_it_right_without_saying_so_neither_makes_an_element_insistent_nor_leaves_it_so() {
    let mut e = eng();
    let p = procedure(&mut e);
    e.end_turn(&[cued(p, 0.0).complied(Complied::Yes)]);
    assert!(!e.items[p].insistent);
    e.end_turn(&[cued(p, 0.0).complied(Complied::No)]);
    assert!(e.items[p].insistent);
    e.end_turn(&[cued(p, 0.0).complied(Complied::Yes)]);
    assert!(!e.items[p].insistent, "ignored once, then done right in silence");
}

#[test]
fn attention_with_no_response_neither_sets_nor_clears_insistent() {
    let mut e = eng();
    let a = fact(&mut e);
    let b = fact(&mut e);
    e.end_turn(&[cued(a, 0.0), cued(b, 0.1)]);
    assert!(e.items[a].insistent && !e.items[b].insistent, "attended with no response: not set");
    e.end_turn(&[cued(a, 0.1)]);
    assert!(e.items[a].insistent, "only a response, a check seen to pass or a fade call clears it");
    assert_eq!(e.items[a].rest_until, 0, "and only a response gives a rest");
    e.end_turn(&[cued(a, 0.0).respond(LATER)]);
    assert!(!e.items[a].insistent, "any response clears it, a bare one included");
}

// ----------------------------------- section 6: when an occasion is scored

#[test]
fn doing_it_right_without_saying_so_changes_nothing() {
    let mut e = primed();
    let p = procedure(&mut e);
    let q = procedure(&mut e);
    let r = e.end_turn(&[cued(p, 0.0).complied(Complied::Yes), cued(q, 0.0).complied(Complied::Unknown)]);
    assert_eq!((e.items[p].prune_weight, e.items[p].unanswered, r.scored[0].miss), (0.0, 0, false));
    assert!(close(e.items[q].prune_weight, 0.1) && e.items[q].unanswered == 1, "control: with no evidence it is passed over");
}

#[test]
fn a_response_with_no_thought_measured_is_a_passing_over_unless_the_check_was_seen_to_pass() {
    let mut e = primed();
    let (p, q, r, s, t) = (procedure(&mut e), procedure(&mut e), procedure(&mut e), procedure(&mut e), procedure(&mut e));
    let rep = e.end_turn(&[
        cued(p, 0.0).respond(FOLLOWED),
        cued(q, 0.0).respond(ADAPTED).complied(Complied::Yes),
        cued(r, 0.0).respond(FOLLOWED).complied(Complied::No),
        cued(s, 0.0).respond(DECLINED),
        cued(t, 0.0).respond(FOLLOWED).complied(Complied::Yes),
    ]);
    for i in [p, q, r, s] {
        assert!(close(e.items[i].prune_weight, 0.1) && e.items[i].unanswered == 1, "item {i}");
    }
    assert!(!rep.scored[1].miss && rep.scored[2].miss, "adapted has complied unknown by the table, whatever was observed");
    assert_eq!((e.items[t].prune_weight, e.items[t].unanswered), (0.0, 0), "done right, with no thought measured on it");
    assert_eq!(e.items[p].strength, 1.0, "and a rubber stamp earns nothing");
}

#[test]
fn an_ignored_recent_showing_changes_nothing() {
    let mut e = primed();
    let a = fact(&mut e);
    e.end_turn(&[Occasion::recent(a, 0.0)]);
    assert_eq!((e.items[a].prune_weight, e.items[a].unanswered), (0.0, 0));
}

#[test]
fn an_ignored_standing_element_changes_nothing() {
    let mut e = primed();
    let a = fact(&mut e);
    e.items[a].state = State::Standing;
    e.end_turn(&[cued(a, 0.0)]);
    assert_eq!((e.items[a].prune_weight, e.items[a].unanswered, e.items[a].state), (0.0, 0, State::Standing));
    // The response's state change comes before the table: once leased it is
    // no longer standing, and with no thought measured it was passed over.
    e.end_turn(&[cued(a, 0.0).respond(LATER)]);
    assert!(close(e.items[a].prune_weight, 0.1) && e.items[a].unanswered == 1 && e.items[a].state == State::Leased);
}

#[test]
fn a_fetched_element_that_is_not_attended_changes_nothing() {
    let mut e = primed();
    let a = fact(&mut e);
    for _ in 0..4 {
        e.end_turn(&[Occasion::fetched(a, &[C], 0.0).respond(NOTE)]);
    }
    let it = &e.items[a];
    assert_eq!((it.prune_weight, it.unanswered, it.flagged, it.state), (0.0, 0, false, State::Active));
    assert!(it.rest_until > 0, "the note still gives its rest");
}

#[test]
fn an_unattended_cued_occasion_is_unanswered_and_a_miss_adds_to_miss_run() {
    let mut e = primed();
    e.p.r_max = 100;
    let p = procedure(&mut e);
    let r = e.end_turn(&[miss(p)]);
    assert!(r.scored[0].miss);
    e.end_turn(&[cued(p, 0.0).respond(NA)]);
    e.end_turn(&[miss(p)]);
    assert_eq!((e.items[p].unanswered, e.items[p].miss_run), (3, 2));
    assert!(close(e.items[p].prune_weight, 0.3));
}

#[test]
fn attention_ends_the_run_of_unanswered_occasions_and_forgets_its_misses() {
    let mut e = primed();
    let p = procedure(&mut e);
    e.end_turn(&[miss(p)]);
    e.end_turn(&[miss(p)]);
    e.end_turn(&[cued(p, 0.05)]);
    assert_eq!((e.items[p].unanswered, e.items[p].miss_run), (0, 0));
    // Three unanswered occasions with no miss among them: rested, not made
    // louder, because the earlier misses are forgotten.
    for _ in 0..3 {
        e.end_turn(&[cued(p, 0.0).respond(NA)]);
    }
    assert_eq!((e.items[p].salience, e.items[p].flagged), (0, true));
}

#[test]
fn attention_sets_last_attended_and_returns_a_standing_element_to_active() {
    let mut e = eng();
    let a = fact(&mut e);
    e.items[a].state = State::Standing;
    e.close_period(None);
    e.close_period(None);
    assert_eq!(e.items[a].last_attended, None);
    e.end_turn(&[cued(a, 0.0)]);
    assert_eq!((e.items[a].last_attended, e.items[a].state), (None, State::Standing), "not attended: neither");
    e.end_turn(&[cued(a, 0.01)]);
    assert_eq!((e.items[a].last_attended, e.items[a].state), (Some(2), State::Active));
}

#[test]
fn a_miss_needs_no_attention_and_a_failed_check_and_has_two_exceptions() {
    let one = |kind: Kind, o: Occasion| {
        let mut e = eng();
        let a = e.add_item(kind, Some(1), &[C]);
        e.end_turn(&[Occasion { id: a, ..o }]).scored[0].miss
    };
    let base = cued(0, 0.0).complied(Complied::No);
    assert!(one(Kind::Procedure, base.clone()));
    assert!(one(Kind::Caution, base.clone()), "cautions too");
    assert!(!one(Kind::Fact, base.clone()), "procedures and cautions only");
    assert!(!one(Kind::Procedure, base.clone().share(0.1)), "attended");
    assert!(!one(Kind::Procedure, cued(0, 0.0)), "complied unknown");
    assert!(!one(Kind::Procedure, cued(0, 0.0).complied(Complied::Yes)));
    // Standing decline: declined or not_applicable with a note that repeats
    // last_note.
    assert!(!one(Kind::Procedure, base.clone().respond(DECLINED).repeating(true)));
    assert!(!one(Kind::Procedure, base.clone().respond(NA).repeating(true)));
    assert!(one(Kind::Procedure, base.clone().respond(DECLINED)), "a decline with a new or no note");
    assert!(one(Kind::Procedure, base.clone().respond(FOLLOWED).repeating(true)), "only a decline can stand");

    // Replacement: another procedure or caution with the same non-empty
    // topic, shown on the same cue in the same turn, was attended.
    let pair = |topic_a: Option<u32>, topic_b: Option<u32>, kind_b: Kind, other: Occasion| {
        let mut e = eng();
        let a = e.add_item(Kind::Procedure, topic_a, &[C, 2]);
        let b = e.add_item(kind_b, topic_b, &[C, 2]);
        e.end_turn(&[Occasion { id: b, ..other }, miss(a)]).scored[1].miss
    };
    assert!(!pair(Some(1), Some(1), Kind::Caution, cued(0, 0.2)), "replaced");
    assert!(pair(Some(1), Some(1), Kind::Caution, cued(0, 0.0).respond(FOLLOWED)), "the other was not attended");
    assert!(pair(Some(1), Some(2), Kind::Caution, cued(0, 0.2)), "another topic");
    assert!(pair(None, None, Kind::Caution, cued(0, 0.2)), "the empty topic is no topic");
    assert!(pair(Some(1), Some(1), Kind::Fact, cued(0, 0.2)), "a fact replaces nothing");
    assert!(pair(Some(1), Some(1), Kind::Caution, Occasion::cued(0, 2, 0.2)), "shown on another cue");
    assert!(pair(Some(1), Some(1), Kind::Caution, Occasion::fetched(0, &[C], 0.2)), "fetched, not shown");
}

#[test]
fn an_adapted_occasion_is_never_a_miss_whatever_complied_is_passed() {
    let mut e = primed();
    let p = procedure(&mut e);
    let r = e.end_turn(&[cued(p, 0.0).respond(ADAPTED).complied(Complied::No)]);
    assert!(!r.scored[0].miss);
    assert_eq!(e.items[p].miss_run, 0);
}

// ------------------------------------------------ section 6: rescue on return

/// Three facts of topic 1 on cue C.
fn topic_of_three() -> (Engine, usize, usize, usize) {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, Some(1), &[C]);
    let b = e.add_item(Kind::Fact, Some(1), &[C]);
    let c = e.add_item(Kind::Fact, Some(1), &[C]);
    (e, a, b, c)
}

#[test]
fn a_topic_never_attended_before_is_not_a_return() {
    let (mut e, a, b, _) = topic_of_three();
    for _ in 0..30 {
        e.close_period(None);
    }
    e.set_prune_weight(b, 0.2);
    let r = e.end_turn(&[cued(a, 0.3)]);
    assert!(!r.scored[0].rescued);
    assert_eq!(e.items[b].prune_weight, 0.2);
    assert_eq!(e.topic_last_attended(1), Some(30));
}

#[test]
fn rescue_pulls_every_live_element_of_the_topic_not_attended_in_that_turn_when_attention_returns() {
    let run = |quiet: u32| {
        let (mut e, a, b, c) = topic_of_three();
        let d = e.add_item(Kind::Fact, Some(1), &[C]);
        let other = e.add_item(Kind::Fact, Some(2), &[C]);
        e.end_turn(&[cued(a, 0.1)]);
        for _ in 0..quiet {
            e.close_period(None);
        }
        e.set_prune_weight(a, 0.5);
        e.set_prune_weight(b, 0.2);
        e.set_prune_weight(c, 0.6);
        e.set_prune_weight(d, 0.5);
        e.set_prune_weight(other, 0.5);
        e.items[c].state = State::Leased;
        e.items[d].state = State::Resolved;
        let r = e.end_turn(&[cued(a, 0.1)]);
        let w = |i: usize| e.items[i].prune_weight;
        (r.scored[0].rescued, w(a), w(b), w(c), w(d), w(other))
    };
    let (rescued, a, b, c, d, other) = run(10);
    assert!(rescued);
    assert_eq!(a, 0.5, "not the attended element itself: its own change comes at the close");
    assert_eq!(b, 0.0, "by E_PULSE = 0.25, not below 0");
    assert!(close(c, 0.35), "a leased neighbour is live");
    assert_eq!((d, other), (0.5, 0.5), "not a resolved element, and not another topic");
    let (rescued, _, b, c, _, _) = run(9);
    assert!(!rescued && b == 0.2 && c == 0.6, "one period short of RESCUE_QUIET");
}

#[test]
fn a_topic_in_continuous_use_gives_no_pulls() {
    let (mut e, a, b, _) = topic_of_three();
    e.set_prune_weight(b, 0.2);
    for _ in 0..30 {
        let r = e.end_turn(&[cued(a, 0.1)]);
        assert!(!r.scored[0].rescued);
        e.close_period(None);
    }
    assert_eq!(e.items[b].prune_weight, 0.2);
}

#[test]
fn two_returns_to_one_quiet_topic_in_one_turn_pull_the_others_once_and_not_each_other() {
    let (mut e, a, b, c) = topic_of_three();
    e.end_turn(&[cued(a, 0.1)]);
    for _ in 0..12 {
        e.close_period(None);
    }
    for i in [a, b, c] {
        e.set_prune_weight(i, 0.6);
    }
    let r = e.end_turn(&[cued(a, 0.1), cued(b, 0.1)]);
    assert!(r.scored[0].rescued && r.scored[1].rescued);
    assert!(close(e.items[c].prune_weight, 0.35), "once in the turn");
    assert_eq!((e.items[a].prune_weight, e.items[b].prune_weight), (0.6, 0.6), "attended in that turn: not pulled");
    assert_eq!(e.topic_last_attended(1), Some(12));
    let r = e.end_turn(&[cued(c, 0.1)]);
    assert!(!r.scored[0].rescued, "the topic is no longer quiet");
}

#[test]
fn a_rescue_pull_is_no_attention_to_the_neighbour_so_the_fade_tool_does_not_take_it_back() {
    let (mut e, a, b, _) = topic_of_three();
    e.end_turn(&[cued(a, 0.1)]);
    for _ in 0..12 {
        e.close_period(None);
    }
    e.set_prune_weight(b, 0.3);
    e.end_turn(&[cued(a, 0.1)]);
    assert!(close(e.items[b].prune_weight, 0.05) && close(e.items[b].period_base, 0.05));
    e.close_period(Some(0));
    assert_eq!(e.items[b].away.n, 0, "the pull entered no average");
    e.begin_turn(&[C]);
    let log = e.mem_fade(b);
    assert_eq!(log.away, 0.0);
    assert!(close(e.items[b].prune_weight, 0.05), "the rescue stands");
}

// -------------------------------------------------- section 6: cooling off

#[test]
fn r_max_unanswered_cued_occasions_cool_the_element_off_on_a_lease() {
    let mut e = eng();
    let a = fact(&mut e);
    e.close_period(None);
    assert_eq!(e.end_turn(&[cued(a, 0.0)]).scored[0].cooling, Cooling::None);
    assert_eq!(e.end_turn(&[cued(a, 0.0).respond(NOTE)]).scored[0].cooling, Cooling::None);
    let r = e.end_turn(&[cued(a, 0.0)]);
    assert_eq!(r.scored[0].cooling, Cooling::Rested);
    let it = &e.items[a];
    assert_eq!((it.flagged, it.cooled_n, it.state, it.lease_until, it.unanswered), (true, 1, State::Leased, 1 + 5, 0));
}

#[test]
fn a_cooled_off_element_returns_by_itself_when_the_lease_ends() {
    let mut e = eng();
    let a = fact(&mut e);
    for _ in 0..3 {
        e.end_turn(&[cued(a, 0.0)]);
    }
    for _ in 0..4 {
        e.close_period(None);
        assert_eq!(e.items[a].state, State::Leased);
    }
    e.close_period(None);
    assert_eq!(e.items[a].state, State::Active);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![a]);
}

#[test]
fn a_missed_procedure_is_made_louder_twice_before_it_is_rested() {
    let mut e = eng();
    let p = procedure(&mut e);
    let mut seen = Vec::new();
    for _ in 0..9 {
        let r = e.end_turn(&[miss(p)]);
        seen.push(r.scored[0].cooling);
    }
    use Cooling::*;
    assert_eq!(seen, vec![None, None, Louder, None, None, Louder, None, None, Rested]);
    assert_eq!((e.items[p].salience, e.items[p].flagged, e.items[p].state), (2, true, State::Leased));
}

#[test]
fn a_procedure_ignored_without_a_miss_is_rested_not_made_louder() {
    let mut e = eng();
    let p = procedure(&mut e);
    for _ in 0..3 {
        e.end_turn(&[cued(p, 0.0)]);
    }
    assert_eq!((e.items[p].salience, e.items[p].flagged, e.items[p].state), (0, true, State::Leased));
}

#[test]
fn a_replaced_procedure_moves_toward_pruning_and_is_not_made_louder() {
    let mut e = primed();
    let p = e.add_item(Kind::Procedure, Some(1), &[C]);
    let q = e.add_item(Kind::Procedure, Some(1), &[C]);
    let before = e.s_mean;
    let mut last = Cooling::None;
    for _ in 0..3 {
        let r = e.end_turn(&[miss(p), cued(q, 0.2)]);
        assert!(!r.scored[0].miss, "the choice made in its place counts as its replacement");
        last = r.scored[0].cooling;
    }
    assert!(close(e.s_mean, before));
    assert!(close(e.items[p].prune_weight, 0.3), "three times s_mean / (1 + strength)");
    assert_eq!((last, e.items[p].salience, e.items[p].flagged), (Cooling::Rested, 0, true));
}

#[test]
fn cooling_off_keeps_a_lease_the_model_has_just_set() {
    let mut e = eng();
    let a = fact(&mut e);
    e.end_turn(&[cued(a, 0.0)]);
    e.end_turn(&[cued(a, 0.0)]);
    let r = e.end_turn(&[cued(a, 0.0).respond(Response::Later { periods: Some(9), cue: Some(4) })]);
    assert_eq!(r.scored[0].cooling, Cooling::Rested);
    let it = &e.items[a];
    assert_eq!((it.flagged, it.state, it.lease_until, it.lease_cue), (true, State::Leased, 9, Some(4)));
}

#[test]
fn a_trace_does_not_cool_off_however_often_its_slow_return_is_ignored() {
    let mut e = primed();
    let a = fact(&mut e);
    e.set_prune_weight(a, 2.5);
    e.stage_d();
    age(&mut e);
    assert!(e.items[a].is_trace());
    let before = e.items[a].clone();
    for _ in 0..5 {
        let s = e.begin_turn(&[C]);
        assert_eq!((s[0].id, s[0].group), (a, 4));
        let r = e.end_turn(&[]);
        assert!(r.scored.is_empty() && r.unscored == vec![a], "access to a trace changes nothing");
        e.close_period(None);
    }
    let it = &e.items[a];
    assert_eq!((it.flagged, it.cooled_n, it.unanswered, it.insistent), (false, 0, 0, false));
    assert_eq!((it.prune_weight, it.state), (before.prune_weight, State::Pruned));
}
