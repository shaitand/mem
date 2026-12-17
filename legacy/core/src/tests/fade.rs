// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The fade tool (section 8 with R12, R13, R15, R18, R21 and C6, and
//! live-test.md section 9).

use super::*;

/// A procedure on cue C, placed at `w`, then attended with share `s` in each
/// of `n` rounds that are each a period, rated about usual.
fn attended(n: u32, s: f64, w: f64) -> (Engine, usize) {
    let mut e = rounds();
    let a = procedure(&mut e);
    e.set_prune_weight(a, w);
    for _ in 0..n {
        round(&mut e, &[C], &[cued(a, s)], 0);
    }
    (e, a)
}

#[test]
fn the_fade_tool_takes_back_the_fall_the_strength_and_the_tie_that_attention_added() {
    let (mut e, a) = attended(3, 0.1, 0.5);
    let it = &e.items[a];
    assert!(close(it.strength, 1.3) && close(it.tie(C), 1.3) && close(it.prune_weight, 0.2));
    e.begin_turn(&[C]);
    let log = e.mem_fade(a);
    assert!(log.applied);
    assert!(close(log.away, 0.3) && close(log.gain, 0.3) && log.ties.len() == 1 && close(log.ties[0].1, 0.3));
    let it = &e.items[a];
    assert!(close(it.prune_weight, 0.5), "back where it stood before the window");
    assert!(close(it.strength, 1.0) && close(it.tie(C), 1.0));
    assert_eq!((it.away, it.gain, it.ties[0].gain), (Avg::default(), Avg::default(), Avg::default()), "every average used is reset");
    assert_eq!((it.fades_n, it.period_base), (1, it.prune_weight));
}

#[test]
fn the_fade_tool_never_takes_back_more_than_attention_added_when_there_were_more_than_x_movements() {
    let mut e = rounds();
    let a = procedure(&mut e);
    e.set_prune_weight(a, 5.0);
    let mut want = Avg::default();
    for k in 1..=8 {
        let s = 0.05 * f64::from(k);
        round(&mut e, &[C], &[cued(a, s)], 0);
        want.enter(s, 5);
    }
    assert!(close(e.items[a].strength, 2.8) && close(e.items[a].prune_weight, 3.2));
    assert!(close(want.total(), 1.256), "the running average of the last movements, not a kept list");
    e.begin_turn(&[C]);
    let log = e.mem_fade(a);
    assert!(close(log.gain, 1.256) && close(log.away, 1.256));
    let it = &e.items[a];
    assert!(close(it.strength, 2.8 - 1.256) && it.strength > 1.0, "not below where it stood before the window");
    assert!(close(it.prune_weight, 3.2 + 1.256) && it.prune_weight < 5.0, "and not above it");
    assert!(close(it.tie(C), 2.8 - 1.256) && it.tie(C) > 1.0);
}

#[test]
fn the_fade_tool_cancels_the_attention_of_the_current_period_so_far() {
    let mut e = eng();
    let a = procedure(&mut e);
    e.set_prune_weight(a, 0.5);
    e.end_turn(&[cued(a, 0.2)]);
    assert!(close(e.items[a].period_share(), 0.2));
    e.begin_turn(&[C]);
    e.mem_fade(a);
    assert_eq!(e.items[a].period_share(), 0.0);
    e.end_turn(&[]);
    e.close_period(Some(1));
    let it = &e.items[a];
    assert_eq!((it.strength, it.tie(C), it.prune_weight, it.gain.n, it.away.n), (1.0, 1.0, 0.5, 0, 0));
    assert_eq!(it.last_attended, None, "and it is no more recently attended than before");
}

#[test]
fn in_the_round_of_the_call_the_share_up_to_the_call_is_cancelled_and_the_share_after_it_counts() {
    let mut e = rounds();
    let a = procedure(&mut e);
    e.set_prune_weight(a, 0.5);
    e.begin_turn(&[C]);
    e.mem_fade(a);
    let (t, _) = e.close_round(&[cued(a, 0.0).split(0.3, 0.1)], Some(0));
    assert!(close(t.scored[0].counted, 0.1) && t.scored[0].attended);
    let it = &e.items[a];
    assert!(close(it.strength, 1.1) && close(it.tie(C), 1.1) && close(it.prune_weight, 0.4));
    assert_eq!(it.last_attended, Some(0), "attention after the call is attention");
    assert!(close(e.s_mean, 0.4), "the measured share is what the model spent, whatever the call cancelled");

    // The same round with no call: the whole share counts.
    let mut e = rounds();
    let a = procedure(&mut e);
    e.begin_turn(&[C]);
    let (t, _) = e.close_round(&[cued(a, 0.0).split(0.3, 0.1)], Some(0));
    assert!(close(t.scored[0].counted, 0.4) && close(e.items[a].strength, 1.4));
}

#[test]
fn the_correction_made_in_the_round_of_the_fade_call_earns_the_faded_element_nothing() {
    let mut e = rounds();
    let p0 = procedure(&mut e);
    let p1 = procedure(&mut e);
    age(&mut e);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![p0, p1]);
    e.mem_fade(p1);
    let (t, _) = e.close_round(&[cued(p1, 0.3).respond(DECLINED), cued(p0, 0.0).respond(FOLLOWED)], Some(0));
    assert!(!t.scored[0].attended && t.scored[0].passed_over == 0.0);
    let it = &e.items[p1];
    assert_eq!((it.strength, it.tie(C), it.prune_weight), (1.0, 1.0, 0.0));
    assert_eq!((it.last_attended, it.unanswered, it.insistent), (None, 0, false));
    assert_eq!(ids(&e.peek_order(&[C])), vec![p0, p1], "it does not move ahead of an equal, untouched element");
    assert!(e.begin_turn(&[9]).is_empty(), "and it is not shown as a recent element");
}

#[test]
fn after_attention_and_a_fade_in_a_later_period_the_element_is_no_more_present_than_before() {
    let mut e = rounds();
    let p0 = procedure(&mut e);
    let p1 = procedure(&mut e);
    age(&mut e);
    let quiet = cued(p0, 0.0).respond(FOLLOWED).complied(Complied::Yes);
    round(&mut e, &[C], &[cued(p1, 0.3).respond(FOLLOWED), quiet.clone()], 0);
    assert_eq!((e.items[p1].last_attended, e.items[p1].recent_from), (Some(4), 4));
    assert_eq!(ids(&e.begin_turn(&[C])), vec![p1, p0], "its tie earned it the first place");
    let log = e.mem_fade(p1);
    assert!(close(log.gain, 0.3) && close(log.ties[0].1, 0.3));
    e.close_round(&[cued(p1, 0.0).respond(FOLLOWED), quiet], Some(0));
    let it = &e.items[p1];
    assert!(close(it.strength, 1.0) && close(it.tie(C), 1.0) && it.prune_weight == 0.0);
    assert_eq!((it.last_attended, it.recent_from), (None, 0), "as before the window");
    assert_eq!(ids(&e.peek_order(&[C])), vec![p0, p1]);
    assert!(e.begin_turn(&[9]).is_empty(), "not recent on the strength of attention that was taken back");
}

#[test]
fn the_fade_tool_leaves_ties_outside_the_current_context_alone() {
    let mut e = rounds();
    let a = e.add_item(Kind::Procedure, None, &[1, 2]);
    round(&mut e, &[1], &[Occasion::cued(a, 1, 0.2)], 0);
    round(&mut e, &[2], &[Occasion::cued(a, 2, 0.3)], 0);
    e.begin_turn(&[1]);
    let other = e.items[a].ties[1];
    let log = e.mem_fade(a);
    assert_eq!(log.ties.len(), 1);
    assert!(log.ties[0].0 == 1 && close(log.ties[0].1, 0.2));
    assert!(close(e.items[a].tie(1), 1.0));
    assert_eq!(e.items[a].ties[1], other, "the tie to cue 2 and its average are untouched");
    assert!(close(e.items[a].strength, 1.0), "strength is not per circumstance: undone as a whole");
    e.end_turn(&[]);
    e.close_period(Some(0));
    assert_eq!(e.items[a].ties[1], other, "nor does the next close touch it");
    // Later, in the other context, its gain there can be taken back.
    e.begin_turn(&[2]);
    let log = e.mem_fade(a);
    assert!(log.ties[0].0 == 2 && close(log.ties[0].1, 0.3) && close(e.items[a].tie(2), 1.0));
}

#[test]
fn the_call_cancels_nothing_that_the_open_period_earned_for_a_tie_outside_the_context() {
    let mut e = eng();
    let a = e.add_item(Kind::Procedure, None, &[1, 2]);
    e.end_turn(&[Occasion::cued(a, 2, 0.2)]);
    e.begin_turn(&[1]);
    e.mem_fade(a);
    e.end_turn(&[Occasion::cued(a, 1, 0.3)]);
    e.close_period(Some(0));
    let it = &e.items[a];
    assert!(close(it.tie(2), 1.1), "earned on cue 2 earlier in the period: applied as usual (0.2 of one round in two)");
    assert_eq!(it.tie(1), 1.0, "the tie to the context of the call gains nothing");
    assert_eq!((it.strength, it.gain.n), (1.0, 0), "and the element's strength gains nothing");
}

#[test]
fn a_second_fade_call_in_a_row_changes_nothing() {
    let (mut e, a) = attended(3, 0.1, 0.5);
    e.begin_turn(&[C]);
    e.mem_fade(a);
    let after = e.items[a].clone();
    let log = e.mem_fade(a);
    assert_eq!((log.away, log.gain), (0.0, 0.0));
    assert!(log.ties.iter().all(|t| t.1 == 0.0));
    let mut want = after;
    want.fades_n = 2;
    assert_eq!(e.items[a], want);
}

#[test]
fn the_fade_tool_changes_no_weight_of_an_element_with_no_recent_attention() {
    let mut e = eng();
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.2);
    e.set_tie(a, C, 4.0);
    e.items[a].strength = 6.0;
    e.begin_turn(&[C]);
    let log = e.mem_fade(a);
    assert!(log.applied);
    let it = &e.items[a];
    assert_eq!((it.prune_weight, it.strength, it.tie(C)), (0.2, 6.0, 4.0));
}

#[test]
fn the_fade_tool_is_not_clamped_at_the_threshold() {
    let mut e = eng();
    let a = fact(&mut e);
    e.set_start(a, 1.0, 2.4);
    for _ in 0..3 {
        e.end_turn(&[cued(a, 0.3)]);
        e.close_period(Some(0));
    }
    e.stage_d();
    assert!(close(e.items[a].prune_weight, 1.5));
    assert_eq!((e.items[a].state, e.items[a].form), (State::Active, Form::Full));
    e.begin_turn(&[C]);
    e.mem_fade(a);
    assert!(close(e.items[a].prune_weight, 2.4), "past the pruning threshold of 2.0");
    assert_eq!((e.items[a].state, e.items[a].form), (State::Active, Form::Full), "the call itself deletes nothing");
    e.end_turn(&[]);
    e.idle_pass(|_, _| IdleOutcome::Nothing);
    assert_eq!(e.items[a].state, State::Pruned, "section 10 applies at the next idle pass as usual");
}

#[test]
fn the_fade_tool_does_nothing_to_an_element_that_is_not_live() {
    for state in [State::Resolved, State::Superseded, State::Pruned] {
        let (mut e, a) = attended(2, 0.2, 0.5);
        e.items[a].state = state;
        e.items[a].insistent = true;
        e.begin_turn(&[C]);
        let before = e.clone();
        let log = e.mem_fade(a);
        assert_eq!(log, FadeLog::default(), "{state:?}");
        assert_eq!(e, before);
    }
    let (mut e, _) = attended(1, 0.2, 0.5);
    let before = e.clone();
    assert!(!e.mem_fade(99).applied, "an element that does not exist");
    assert_eq!(e, before);
}

#[test]
fn the_fade_tool_does_not_undo_a_later_drift_toward_pruning_whichever_side_of_the_close_it_falls() {
    let run = |close_first: bool| {
        let mut e = eng();
        let a = fact(&mut e);
        e.set_prune_weight(a, 0.4);
        e.end_turn(&[cued(a, 0.3)]);
        e.close_period(Some(0));
        e.end_turn(&[cued(a, 0.0)]);
        e.end_turn(&[cued(a, 0.0)]);
        assert!(close(e.items[a].prune_weight, 0.1 + 2.0 * 0.3 / 2.3));
        if close_first {
            e.close_period(Some(0));
        }
        e.begin_turn(&[C]);
        e.mem_fade(a);
        e.items[a].prune_weight
    };
    assert!(close(run(true), 0.4), "after the close: back to where it stood, not that plus the rise");
    assert!(close(run(false), 0.4), "before the close: the same");
}

#[test]
fn the_fade_tool_never_leaves_the_element_worse_off_after_an_idle_nudge() {
    let run = |close_first: bool| {
        let mut e = eng();
        let a = fact(&mut e);
        e.set_start(a, 1.0, 0.4);
        e.end_turn(&[cued(a, 0.3)]);
        e.close_period(Some(0));
        e.items[a].flagged = true;
        let rep = e.idle_pass(|_, _| IdleOutcome::Nothing);
        assert_eq!(rep.nudged, vec![a]);
        assert!(close(e.items[a].prune_weight, 0.1 + 0.2 / 2.3), "A_IDLE / (1 + strength)");
        if close_first {
            e.close_period(Some(0));
        }
        e.begin_turn(&[C]);
        e.mem_fade(a);
        e.items[a].prune_weight
    };
    assert!(close(run(false), 0.4), "0.4 before the window; the nudge is not added on top of it");
    assert!(close(run(true), 0.4));
}

#[test]
fn the_fade_tool_takes_an_own_tie_no_lower_than_t0_another_no_lower_than_zero_and_strength_no_lower_than_zero() {
    let mut e = eng();
    let a = fact(&mut e);
    e.end_turn(&[Occasion::fetched(a, &[7], 0.3)]);
    e.close_period(Some(0));
    assert!(close(e.items[a].tie(7), 0.3) && !e.items[a].ties[1].own);
    // Averages that claim more than the weights hold, as rounding in
    // `avg * n` can by a hair.
    let it = &mut e.items[a];
    it.ties[0].weight = 1.3;
    it.ties[0].gain = Avg { avg: 0.5, n: 2 };
    it.ties[1].gain = Avg { avg: 0.5, n: 2 };
    it.strength = 0.8;
    it.gain = Avg { avg: 0.5, n: 2 };
    e.begin_turn(&[C, 7]);
    let log = e.mem_fade(a);
    let it = &e.items[a];
    assert_eq!(it.tie(C), 1.0, "its own cue: it stays a candidate there");
    assert_eq!(it.tie(7), 0.0);
    assert_eq!(it.strength, 0.0);
    assert!(close(log.ties[0].1, 0.3) && close(log.ties[1].1, 0.3) && close(log.gain, 0.8), "the log holds what was taken");
    e.end_turn(&[]);
    assert_eq!(ids(&e.peek_order(&[C])), vec![a]);
}

#[test]
fn the_fade_tool_changes_no_other_element_and_nothing_else_in_the_engine() {
    let mut e = rounds();
    let a = e.add_item(Kind::Procedure, Some(1), &[C, 2]);
    let b = e.add_item(Kind::Procedure, Some(1), &[C, 2]);
    let c = e.add_item(Kind::Fact, Some(1), &[C]);
    for k in 0..4 {
        round(&mut e, &[C, 2], &[cued(a, 0.2), cued(b, 0.1), Occasion::fetched(c, &[C, 2], 0.1)], (k % 3) - 1);
    }
    e.begin_turn(&[C]);
    let before = e.clone();
    let log = e.mem_fade(a);
    assert!(log.applied && log.gain > 0.0);
    let mut want = before.clone();
    want.items[a] = e.items[a].clone();
    assert_eq!(e, want, "nothing but the element named: no other element, no clock, no mean, no topic record");
    assert_eq!(e.items[a].tie(2), before.items[a].tie(2), "and of its own ties only the one in the context");
    assert!(e.items[a].tie(C) < before.items[a].tie(C));
}

#[test]
fn after_a_fade_the_better_choice_comes_before_the_faded_one_and_keeps_what_it_earned() {
    let mut e = rounds();
    let old = procedure(&mut e);
    let better = procedure(&mut e);
    age(&mut e);
    for _ in 0..3 {
        round(&mut e, &[C], &[cued(old, 0.2).respond(FOLLOWED), cued(better, 0.0).complied(Complied::Yes)], 0);
    }
    assert!(close(e.items[old].tie(C), 1.6));
    assert_eq!(ids(&e.begin_turn(&[C])), vec![old, better]);
    // The correction: the model thinks about the old choice, fades it, and
    // works with the better one.
    e.mem_fade(old);
    e.close_round(&[cued(old, 0.2).respond(DECLINED), cued(better, 0.3).respond(FOLLOWED)], Some(0));
    assert!(close(e.items[old].tie(C), 1.0) && close(e.items[old].strength, 1.0), "the old one lost the benefit");
    assert!(close(e.items[better].tie(C), 1.3) && close(e.items[better].strength, 1.3), "the better one kept its own");
    assert_eq!(e.items[old].state, State::Active, "the old element is not erased");
    assert_eq!(ids(&e.begin_turn(&[C])), vec![better, old]);
}

#[test]
fn the_fade_tool_clears_insistent_and_the_occasion_it_cancels_does_not_set_it_again() {
    let mut e = eng();
    let a = procedure(&mut e);
    e.begin_turn(&[C]);
    e.end_turn(&[]);
    assert!(e.items[a].insistent);
    e.begin_turn(&[C]);
    e.mem_fade(a);
    assert!(!e.items[a].insistent, "cleared by the call");
    e.end_turn(&[]);
    assert!(!e.items[a].insistent, "answered only with the fade tool: not shown first next time");
    assert_eq!(e.items[a].unanswered, 1, "the cancelled occasion is no change either way");
}

#[test]
fn a_fall_earned_after_the_call_in_the_same_period_is_entered_at_the_close() {
    let mut e = eng();
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.9);
    e.end_turn(&[cued(a, 0.3)]);
    e.close_period(Some(0));
    e.begin_turn(&[C]);
    let log = e.mem_fade(a);
    assert!(close(log.away, 0.3) && close(e.items[a].prune_weight, 0.9));
    e.end_turn(&[cued(a, 0.0).split(0.0, 0.2)]);
    e.close_period(Some(0));
    let it = &e.items[a];
    assert!(close(it.prune_weight, 0.7));
    assert!(it.away.n == 1 && close(it.away.avg, 0.2), "counted from where the call left the element");
    assert!(it.gain.n == 1 && close(it.gain.avg, 0.2));
}

#[test]
fn a_fade_call_between_rounds_touches_no_tie_and_cancels_nothing_of_the_round_that_follows() {
    let (mut e, a) = attended(1, 0.2, 0.5);
    assert!(!e.in_turn());
    let log = e.mem_fade(a);
    assert!(log.ties.is_empty() && close(log.gain, 0.2) && close(log.away, 0.2));
    assert!(close(e.items[a].tie(C), 1.2), "no round is open: there is no current context");
    let (t, _) = round(&mut e, &[C], &[cued(a, 0.2)], 0);
    assert!(close(t.scored[0].counted, 0.2), "the next round's attention is not cancelled");
    assert!(close(e.items[a].strength, 1.2));
}

#[test]
fn an_element_still_inside_the_window_of_its_creation_stays_recent_after_a_fade() {
    let mut e = rounds();
    let a = e.add_item(Kind::Fact, None, &[99]);
    let s = e.begin_turn(&[]);
    assert_eq!((s[0].id, s[0].group), (a, 5));
    e.mem_fade(a);
    e.close_round(&[], Some(0));
    assert_eq!(ids(&e.begin_turn(&[])), vec![a], "creation is not attention: there is nothing of it to take back");
}

#[test]
fn attention_that_the_call_cancelled_gives_no_rescue_pull_and_is_not_the_topics_last_attention() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, Some(1), &[C]);
    let b = e.add_item(Kind::Fact, Some(1), &[C]);
    let c = e.add_item(Kind::Fact, Some(1), &[C]);
    e.end_turn(&[cued(a, 0.1), cued(c, 0.1)]);
    for _ in 0..12 {
        e.close_period(None);
    }
    e.set_prune_weight(b, 0.3);
    // Control: without the call, attention returning to the quiet topic
    // pulls its neighbour back.
    let mut control = e.clone();
    control.begin_turn(&[C]);
    let r = control.end_turn(&[cued(a, 0.3), cued(b, 0.0).complied(Complied::Yes)]);
    assert!(r.scored[0].rescued && close(control.items[b].prune_weight, 0.05));
    e.begin_turn(&[C]);
    e.mem_fade(a);
    let r = e.end_turn(&[cued(a, 0.3), cued(b, 0.0).complied(Complied::Yes)]);
    assert!(!r.scored[0].rescued);
    assert_eq!(e.items[b].prune_weight, 0.3, "no pull");
    assert_eq!(e.topic_last_attended(1), Some(0), "the topic's last attention is still the other element's");
    assert_eq!(e.items[a].last_attended, None);
}

#[test]
fn the_call_cancels_attention_and_not_what_was_done_so_valence_still_counts_a_followed_procedure() {
    let run = |kind: Kind, fade: bool| {
        let mut e = rounds();
        let p = e.add_item(kind, None, &[C]);
        e.begin_turn(&[C]);
        if fade {
            e.mem_fade(p);
        }
        let r = if kind == Kind::Procedure { FOLLOWED } else { NOTE };
        e.close_round(&[cued(p, 0.2).respond(r)], Some(-1));
        e.items[p].v_against
    };
    assert_eq!((run(Kind::Procedure, false), run(Kind::Procedure, true)), (1, 1));
    assert_eq!((run(Kind::Fact, false), run(Kind::Fact, true)), (1, 0), "a fact counts by being attended, and it was not");
}

#[test]
fn attention_earlier_in_the_period_earns_nothing_after_the_call_and_what_was_done_still_counts_for_valence() {
    let run = |fade: bool| {
        let mut e = eng();
        let p = procedure(&mut e);
        e.end_turn(&[cued(p, 0.2).respond(FOLLOWED)]);
        e.begin_turn(&[C]);
        if fade {
            e.mem_fade(p);
        }
        e.end_turn(&[cued(p, 0.0).respond(NA)]);
        e.close_period(Some(-1));
        (e.items[p].v_against, e.items[p].strength)
    };
    let (with, without) = (run(true), run(false));
    assert!(without.0 == 1 && close(without.1, 1.2), "0.2 of one round in two, with a surprise of 1");
    assert!(with.0 == 1 && with.1 == 1.0, "the period's attention was taken back; that it was followed stands");
}

#[test]
fn the_fade_call_settles_the_element_first_so_a_fall_not_yet_entered_is_taken_back_too() {
    // Attention lowers prune_weight only where the element is settled at
    // once, so the engine itself never leaves a fall waiting. Step 2 of
    // section 8 is checked on a store brought there some other way.
    let mut e = eng();
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.5);
    e.items[a].prune_weight = 0.2;
    e.begin_turn(&[C]);
    let log = e.mem_fade(a);
    assert!(close(log.away, 0.3));
    assert!(close(e.items[a].prune_weight, 0.5) && e.items[a].period_base == e.items[a].prune_weight);
    assert_eq!(e.items[a].away, Avg::default());
}
