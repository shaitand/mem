// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The idle pass (section 11), with the idle amounts read from measured
//! shares.

use super::*;

fn nothing(_: &Item, _: Stage) -> IdleOutcome {
    IdleOutcome::Nothing
}

#[test]
fn an_idle_pass_runs_only_when_idle_every_periods_have_closed_since_the_last() {
    let mut e = eng();
    e.p.idle_every = 3;
    fact(&mut e);
    assert!(e.idle_due());
    assert!(e.idle_pass(nothing).ran);
    let after = e.clone();
    assert!(!e.idle_due());
    let rep = e.idle_pass(|_, _| IdleOutcome::Attended(1.0));
    assert_eq!(rep, IdleReport::default(), "not due: nothing is reviewed");
    assert_eq!(e, after);
    e.close_period(None);
    e.close_period(None);
    assert!(!e.idle_due());
    e.close_period(None);
    assert!(e.idle_due() && e.idle_pass(nothing).ran);
}

#[test]
fn stage_a_takes_flagged_elements_most_cooled_then_strongest_then_due_commitments_oldest_review_first() {
    let mut e = eng();
    let x = fact(&mut e);
    let y = fact(&mut e);
    let z = fact(&mut e);
    for (i, cooled, strength) in [(x, 1, 5.0), (y, 3, 1.0), (z, 1, 9.0)] {
        e.items[i].flagged = true;
        e.items[i].cooled_n = cooled;
        e.items[i].strength = strength;
    }
    let c1 = e.add_item(Kind::Commitment, None, &[C]);
    let c2 = e.add_item(Kind::Commitment, None, &[C]);
    let c3 = e.add_item(Kind::Commitment, None, &[C]);
    let c4 = e.add_item(Kind::Commitment, None, &[C]);
    e.set_time_cue(c1, 0);
    e.set_time_cue(c2, 0);
    e.set_time_cue(c3, 99);
    e.items[c1].last_reviewed = Some(4);
    e.items[c2].last_reviewed = Some(2);
    for _ in 0..5 {
        e.close_period(None);
    }
    let mut seen = Vec::new();
    let rep = e.idle_pass(|it, stage| {
        seen.push((it.id, stage));
        IdleOutcome::Nothing
    });
    assert_eq!(rep.a, vec![y, z, x, c2, c1]);
    assert!(rep.b.is_empty());
    assert_eq!(&seen[..5], &[(y, Stage::A), (z, Stage::A), (x, Stage::A), (c2, Stage::A), (c1, Stage::A)]);
    let c: Vec<usize> = rep.c_score.iter().chain(&rep.c_cursor).copied().collect();
    assert!(c.contains(&c3) && c.contains(&c4), "a commitment that is not due is reviewed like any other element");
    assert!(seen[5..].iter().all(|s| s.1 == Stage::C));
}

#[test]
fn stage_a_has_a_third_of_the_budget_and_stage_b_a_sixth() {
    let mut e = eng();
    e.p.idle_b = 6;
    e.worse_n = 20;
    e.better_n = 80;
    let v: Vec<usize> = (0..4).map(|_| fact(&mut e)).collect();
    for &i in &v {
        e.items[i].flagged = true;
        e.items[i].v_against = 30;
    }
    let m: Vec<usize> = (0..3).map(|_| fact(&mut e)).collect();
    for &i in &m {
        e.items[i].v_against = 30;
    }
    let rep = e.idle_pass(nothing);
    assert_eq!(rep.a, vec![v[0], v[1]]);
    assert_eq!(rep.b, vec![v[2]], "the first marked element that stage A did not take");
    assert_eq!(rep.c_score.len() + rep.c_cursor.len(), 3, "the rest of the budget");
}

#[test]
fn stage_c_gets_what_stages_a_and_b_left_unused() {
    let mut e = eng();
    e.p.idle_b = 6;
    let f = fact(&mut e);
    e.items[f].flagged = true;
    for _ in 0..9 {
        fact(&mut e);
    }
    let rep = e.idle_pass(nothing);
    assert_eq!(rep.a, vec![f]);
    assert_eq!((rep.c_score.len(), rep.c_cursor.len()), (3, 2), "five places, the odd one by score");
}

#[test]
fn stage_c_takes_half_by_strength_times_time_unattended_and_half_by_oldest_review() {
    let mut e = eng();
    e.p.idle_b = 6;
    let strengths = [1.0, 8.0, 2.0, 7.0, 3.0, 6.0, 4.0, 5.0];
    for s in strengths {
        let i = fact(&mut e);
        e.items[i].strength = s;
    }
    for _ in 0..10 {
        e.close_period(None);
    }
    for (i, reviewed) in [(0, 9), (2, 3), (6, 5), (7, 1)] {
        e.items[i].last_reviewed = Some(reviewed);
    }
    let rep = e.idle_pass(nothing);
    assert_eq!(rep.c_score, vec![1, 3, 5], "8 * 10, 7 * 10, 6 * 10");
    assert_eq!(rep.c_cursor, vec![4, 7, 2], "never reviewed (made at 0), reviewed at 1, at 3");
    for i in [1, 3, 5, 4, 7, 2] {
        assert_eq!(e.items[i].last_reviewed, Some(10));
    }
    assert_eq!((e.items[0].last_reviewed, e.items[6].last_reviewed), (Some(9), Some(5)), "not picked: not reviewed");
    // The time is counted from the later of the last attention and the
    // last review: recent attention lowers the score.
    e.close_period(None);
    e.end_turn(&[cued(3, 0.1)]);
    e.close_period(None);
    let rep = e.idle_pass(nothing);
    assert_eq!(rep.c_score, vec![6, 1, 5], "4 * 7, 8 * 2, 6 * 2; element 3, attended one period ago, scores 7.1 * 1");
    assert_eq!(rep.c_cursor, vec![0, 2, 3], "reviewed at 9, then the first of those reviewed at 10");
}

#[test]
fn nothing_drawn_from_a_flagged_element_nudges_it_once_and_settles_it() {
    let mut e = primed();
    let a = fact(&mut e);
    for _ in 0..3 {
        e.end_turn(&[cued(a, 0.0)]);
    }
    assert!(e.items[a].flagged && close(e.items[a].prune_weight, 0.3));
    e.p.a_idle = 0.3;
    let rep = e.idle_pass(nothing);
    assert_eq!(rep.nudged, vec![a]);
    let it = &e.items[a];
    assert!(close(it.prune_weight, 0.3 + 0.3 / 2.0), "A_IDLE / (1 + strength), whatever s_mean is");
    assert_eq!((it.flagged, it.period_base, it.last_reviewed), (false, it.prune_weight, Some(0)));
    e.close_period(None);
    let rep = e.idle_pass(nothing);
    assert!(rep.nudged.is_empty(), "once per cooling off");
    assert!(close(e.items[a].prune_weight, 0.45));
}

#[test]
fn nothing_drawn_from_an_element_that_is_not_flagged_changes_nothing() {
    let mut e = primed();
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.2);
    e.close_period(Some(0));
    let before = e.clone();
    let rep = e.idle_pass(|_, _| IdleOutcome::Nothing);
    assert!(rep.ran && rep.nudged.is_empty() && rep.pruned == 0);
    let mut want = before.items.clone();
    for it in want.iter_mut() {
        it.last_reviewed = Some(1);
        it.checked_weight = it.prune_weight;
    }
    assert_eq!(e.items, want, "only the record of the review, and of stage D having looked");
}

#[test]
fn an_attended_review_moves_the_element_by_its_measured_share_at_once() {
    let mut e = primed();
    let a = fact(&mut e);
    e.close_period(None);
    e.close_period(None);
    e.set_prune_weight(a, 0.5);
    e.items[a].flagged = true;
    e.items[a].unanswered = 2;
    let (mean, n) = (e.s_mean, e.s_n);
    let rep = e.idle_pass(|it, _| if it.id == a { IdleOutcome::Attended(0.3) } else { IdleOutcome::Nothing });
    assert!(rep.nudged.is_empty());
    let it = &e.items[a];
    assert!(close(it.prune_weight, 0.2) && close(it.strength, 1.3));
    assert!(it.away.n == 1 && close(it.away.avg, 0.3) && it.gain.n == 1 && close(it.gain.avg, 0.3));
    assert_eq!((it.flagged, it.unanswered, it.last_attended, it.tie(C)), (false, 0, Some(2), 1.0));
    assert_eq!((e.s_mean, e.s_n), (mean, n), "a review is no round of work: its share is no part of the mean");
    e.close_period(Some(-1));
    let it = &e.items[a];
    assert!(close(it.prune_weight, 0.2) && close(it.strength, 1.3) && it.away.n == 1, "the close does not count it again");
    assert_eq!(it.v_against, 0, "and a review is no evidence about the period");
}

#[test]
fn the_fade_tool_takes_back_what_an_attended_review_added() {
    let mut e = eng();
    let a = fact(&mut e);
    age(&mut e);
    e.set_prune_weight(a, 0.5);
    e.idle_pass(|_, _| IdleOutcome::Attended(0.3));
    e.close_period(None);
    e.begin_turn(&[C]);
    e.mem_fade(a);
    let it = &e.items[a];
    assert!(close(it.prune_weight, 0.5) && close(it.strength, 1.0));
    assert_eq!((it.last_attended, it.recent_from), (None, 0));
}

#[test]
fn an_attended_review_cannot_take_prune_weight_below_zero_and_its_share_is_read_as_a_share() {
    let mut e = eng();
    let a = fact(&mut e);
    let b = fact(&mut e);
    e.set_prune_weight(a, 0.1);
    e.set_prune_weight(b, 3.0);
    e.items[b].checked_weight = 3.0;
    e.idle_pass(|it, _| IdleOutcome::Attended(if it.id == a { 0.3 } else { 7.0 }));
    let it = &e.items[a];
    assert!(it.prune_weight == 0.0 && close(it.away.avg, 0.1) && close(it.strength, 1.3) && close(it.period_base, 0.0));
    let it = &e.items[b];
    assert!(close(it.prune_weight, 2.0) && close(it.strength, 2.0), "a share is at most 1");
}

#[test]
fn an_attended_review_is_the_topics_last_attention_and_gives_no_rescue_pull() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, Some(1), &[C]);
    let b = e.add_item(Kind::Fact, Some(1), &[C]);
    e.end_turn(&[cued(a, 0.1)]);
    for _ in 0..12 {
        e.close_period(None);
    }
    e.set_prune_weight(b, 0.3);
    e.idle_pass(|it, _| if it.id == a { IdleOutcome::Attended(0.2) } else { IdleOutcome::Nothing });
    assert_eq!(e.items[b].prune_weight, 0.3, "no pull: that needs an occasion");
    assert_eq!(e.topic_last_attended(1), Some(12));
    let r = e.end_turn(&[cued(a, 0.1)]);
    assert!(!r.scored[0].rescued && e.items[b].prune_weight == 0.3, "the topic is no longer quiet");
}

#[test]
fn a_standing_outcome_in_stage_a_makes_the_element_standing_and_ends_its_cooling_off_lease() {
    let mut e = eng();
    let a = fact(&mut e);
    for _ in 0..3 {
        e.end_turn(&[cued(a, 0.0)]);
    }
    assert_eq!((e.items[a].state, e.items[a].lease_until, e.items[a].flagged), (State::Leased, 5, true));
    let rep = e.idle_pass(|_, _| IdleOutcome::Standing);
    assert!(rep.a == vec![a] && rep.nudged.is_empty());
    let it = &e.items[a];
    assert_eq!((it.state, it.lease_until, it.lease_cue, it.flagged, it.prune_weight), (State::Standing, 0, None, false, 0.0));
    for _ in 0..8 {
        e.close_period(None);
    }
    assert_eq!(e.items[a].state, State::Standing, "the end of the old lease does not make it active again");
    assert_eq!(e.begin_turn(&[C])[0].group, 4);
}

#[test]
fn a_standing_outcome_is_not_honoured_outside_stage_a_or_for_a_commitment_not_yet_due() {
    let mut e = primed();
    let plain = fact(&mut e);
    let c = e.add_item(Kind::Commitment, None, &[C]);
    e.set_time_cue(c, 50);
    e.items[c].flagged = true;
    let due = e.add_item(Kind::Commitment, None, &[C]);
    e.set_time_cue(due, 0);
    let rep = e.idle_pass(|_, _| IdleOutcome::Standing);
    assert_eq!(rep.a, vec![c, due]);
    assert_eq!(e.items[plain].state, State::Active, "stage C: counts as nothing drawn");
    assert_eq!((e.items[c].state, e.items[c].flagged), (State::Active, false), "not yet due: nothing drawn, so the nudge");
    assert!(rep.nudged == vec![c] && close(e.items[c].prune_weight, 0.1));
    assert_eq!(e.items[due].state, State::Standing, "its time has come: it may stand");
}

#[test]
fn an_attended_review_does_not_make_the_element_recent() {
    let mut e = eng();
    let a = fact(&mut e);
    age(&mut e);
    e.idle_pass(|_, _| IdleOutcome::Attended(0.3));
    assert_eq!((e.items[a].last_attended, e.items[a].recent_from), (Some(4), 0));
    assert!(e.begin_turn(&[9]).is_empty(), "a review is no showing: nothing is shown as recent on the strength of it");
}

#[test]
fn a_review_can_be_attended_and_keep_the_element_as_a_standing_concern() {
    let mut e = eng();
    let a = fact(&mut e);
    e.set_prune_weight(a, 0.5);
    e.items[a].flagged = true;
    e.items[a].state = State::Leased;
    e.items[a].lease_until = 5;
    let rep = e.idle_pass(|_, _| IdleOutcome::AttendedStanding(0.2));
    assert_eq!(rep.a, vec![a]);
    let it = &e.items[a];
    assert_eq!((it.state, it.flagged, it.lease_until, it.last_attended), (State::Standing, false, 0, Some(0)));
    assert!(close(it.strength, 1.2) && close(it.prune_weight, 0.3) && rep.nudged.is_empty(), "both rows apply");
    // Reviewed again outside stage A, attended: it is not kept standing.
    e.close_period(None);
    let rep = e.idle_pass(|_, _| IdleOutcome::AttendedStanding(0.1));
    assert_eq!((rep.c_score.clone(), e.items[a].state), (vec![a], State::Active));
}

#[test]
fn an_attended_review_returns_a_standing_element_to_active() {
    let mut e = eng();
    let a = fact(&mut e);
    e.items[a].state = State::Standing;
    e.idle_pass(|_, _| IdleOutcome::Attended(0.1));
    assert_eq!(e.items[a].state, State::Active);
}

#[test]
fn stage_b_reviews_marked_elements_and_starts_their_valence_afresh_whatever_was_drawn() {
    for productive in [false, true] {
        let mut e = eng();
        e.worse_n = 20;
        e.better_n = 80;
        let m = procedure(&mut e);
        e.items[m].v_for = 3;
        e.items[m].v_against = 30;
        e.set_prune_weight(m, 0.2);
        let u = procedure(&mut e);
        e.items[u].v_for = 3;
        e.items[u].v_against = 4;
        assert!(e.is_marked(m) && !e.is_marked(u));
        let mut stages = Vec::new();
        let rep = e.idle_pass(|it, stage| {
            stages.push((it.id, stage));
            if productive {
                IdleOutcome::Attended(0.1)
            } else {
                IdleOutcome::Nothing
            }
        });
        assert_eq!(rep.b, vec![m]);
        assert_eq!(stages, vec![(m, Stage::B), (u, Stage::C)]);
        assert_eq!((e.items[m].v_for, e.items[m].v_against), (0, 0), "both counts, productive or not");
        assert_eq!((e.items[u].v_for, e.items[u].v_against), (3, 4), "an element that is not marked keeps its counts");
        assert!(!e.is_marked(m));
        if !productive {
            assert_eq!((e.items[m].prune_weight, e.items[m].strength), (0.2, 1.0), "left as it was");
        }
    }
}

#[test]
fn a_flagged_element_reviewed_in_stage_b_is_not_nudged_and_keeps_its_flag() {
    let mut e = primed();
    e.p.idle_b = 6;
    e.worse_n = 20;
    e.better_n = 80;
    let v: Vec<usize> = (0..3).map(|_| fact(&mut e)).collect();
    for &i in &v {
        e.items[i].flagged = true;
        e.items[i].v_against = 30;
    }
    let rep = e.idle_pass(nothing);
    assert_eq!((rep.a.clone(), rep.b.clone(), rep.nudged.clone()), (vec![v[0], v[1]], vec![v[2]], vec![v[0], v[1]]));
    let it = &e.items[v[2]];
    assert_eq!((it.prune_weight, it.flagged, it.v_against), (0.0, true, 0));
    e.close_period(None);
    let rep = e.idle_pass(nothing);
    assert_eq!((rep.a, rep.nudged), (vec![v[2]], vec![v[2]]), "its turn in stage A comes at a later pass");
}

#[test]
fn the_idle_pass_ends_with_stage_d() {
    let mut e = primed();
    let a = fact(&mut e);
    e.set_prune_weight(a, 1.95);
    e.items[a].flagged = true;
    let rep = e.idle_pass(nothing);
    assert_eq!((rep.nudged, rep.pruned), (vec![a], 1), "the nudge took it past the threshold in the same pass");
    assert!(e.items[a].is_trace());
}

#[test]
fn elements_that_are_not_live_are_not_reviewed() {
    let mut e = eng();
    let a = fact(&mut e);
    let b = fact(&mut e);
    let c = e.add_item(Kind::Commitment, None, &[C]);
    e.items[a].state = State::Resolved;
    e.items[a].flagged = true;
    e.set_prune_weight(b, 9.0);
    e.stage_d();
    e.items[c].state = State::Superseded;
    e.set_time_cue(c, 0);
    let live = fact(&mut e);
    let mut seen = Vec::new();
    e.idle_pass(|it, _| {
        seen.push(it.id);
        IdleOutcome::Attended(0.5)
    });
    assert_eq!(seen, vec![live]);
    assert_eq!((e.items[a].strength, e.items[b].strength, e.items[c].strength), (1.0, 1.0, 1.0));
}
