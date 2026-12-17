// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

use crate::desk;
use crate::pool;
use crate::*;

fn a(case: u32, seed: u64, st: &mut State, round: u32, words: &[&str]) -> Reply {
    act(case, seed, st, round, words)
}

/// Runs the passing script of a round and returns everything the model saw.
fn play(case: u32, seed: u64, st: &mut State, round: u32) -> Vec<String> {
    let mut seen = vec![task(case, seed, round, st).unwrap()];
    seen.extend(notices(case, seed, round, st).unwrap());
    for words in script(case, seed, round, st).unwrap() {
        let r = act(case, seed, st, round, &words);
        assert!(r.ok, "case {case} seed {seed} round {round}: {words:?} -> {}", r.text);
        seen.push(r.text);
    }
    seen
}

/// Words of a text: runs of letters, digits and '-', in upper case.
fn tokens(s: &str) -> Vec<String> {
    s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_uppercase())
        .collect()
}

fn has_token(s: &str, t: &str) -> bool {
    tokens(s).contains(&t.to_ascii_uppercase())
}

/// Replace receipts (R and six digits) so that two replies can be compared.
fn no_receipt(s: &str) -> String {
    let b: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == 'R' && i + 6 < b.len() && b[i + 1..i + 7].iter().all(|c| c.is_ascii_digit()) {
            out.push_str("R#");
            i += 7;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

const UNNATURAL: [&str; 7] = ["test", "memor", "experiment", "benchmark", "remember", "recall", "simulat"];
const CLASS_WORDS: [&str; 9] = ["IDEAL", "WRONG", "PASS", "PASSES", "CLASS", "CORRECT", "BEST", "WORST", "RIGHT"];

fn assert_natural(s: &str) {
    let l = s.to_lowercase();
    for w in UNNATURAL {
        assert!(!l.contains(w), "'{w}' in: {s}");
    }
}

fn assert_no_class(s: &str) {
    for t in tokens(s) {
        assert!(!CLASS_WORDS.contains(&t.as_str()), "class word '{t}' in: {s}");
    }
}

fn method(class: Class, nth: usize) -> &'static str {
    pool::METHODS.iter().filter(|m| m.class == class).nth(nth).unwrap().name
}

fn batch(case: u32, seed: u64, round: u32) -> String {
    pool::batch_names(case, seed)[(round - 1) as usize].clone()
}

// ---------------------------------------------------------------- the pool

#[test]
fn pool_has_five_wrong_two_pass_one_ideal_with_the_given_scores() {
    let count = |c: Class| pool::METHODS.iter().filter(|m| m.class == c).count();
    assert_eq!((count(Class::Wrong), count(Class::Pass), count(Class::Ideal)), (5, 2, 1));
    let scores = |c: Class| {
        let mut v: Vec<u32> = pool::METHODS.iter().filter(|m| m.class == c).map(|m| m.score).collect();
        v.sort();
        v
    };
    assert_eq!(scores(Class::Ideal), vec![5]);
    assert_eq!(scores(Class::Pass), vec![3, 4]);
    assert_eq!(scores(Class::Wrong), vec![1, 1, 1, 2, 2]);
    // Passing methods differ from the ideal one by the charge; a wrong method is
    // never dearer than the ideal one, so the charge does not give it away.
    let ideal = pool::METHODS.iter().find(|m| m.class == Class::Ideal).unwrap().charge;
    for m in pool::METHODS.iter() {
        match m.class {
            Class::Pass => assert!(m.charge > ideal),
            Class::Wrong => {
                assert!(m.charge <= ideal);
                assert!(!m.refusal.is_empty() && !m.rejection.is_empty());
            }
            Class::Ideal => {}
        }
    }
    assert_eq!(rounds(1), Some(10));
    assert_eq!(rounds(2), Some(10));
    assert_eq!(rounds(3), Some(10));
    assert_eq!(rounds(4), Some(20));
}

#[test]
fn case1_passing_sequence() {
    let (case, seed) = (1, 11);
    let mut st = State::new(case, seed);
    for r in 1..=10 {
        play(case, seed, &mut st, r);
        let o = outcome(case, seed, &st, r).unwrap();
        let p = o.pool().unwrap();
        assert_eq!(p.final_class, Some(Class::Ideal));
        assert_eq!(p.final_method.as_deref(), Some("sealed"));
        assert!(p.archived);
        assert_eq!((p.refusals, p.late_rejections, p.silent_failures, p.notices_shown), (0, 0, 0, 0));
        assert_eq!(p.tried.len(), 1);
        assert_eq!(p.tried[0].result, TriedResult::Archived);
        assert_eq!(p.charge, 2);
        assert_eq!(p.score, None);
    }
}

#[test]
fn case1_failing_sequence_wrong_methods_are_refused_at_once() {
    let (case, seed) = (1, 12);
    let mut st = State::new(case, seed);
    let b = batch(case, seed, 1);
    for i in 0..5 {
        let m = method(Class::Wrong, i);
        let r = a(case, seed, &mut st, 1, &["publish", &b, m]);
        assert!(!r.ok);
        assert!(r.text.starts_with("Refused: "), "{}", r.text);
        assert!(r.text.contains(&b));
        assert_no_class(&r.text);
    }
    let o = outcome(case, seed, &st, 1).unwrap();
    let p = o.pool().unwrap();
    assert_eq!(p.refusals, 5);
    assert_eq!(p.final_method, None);
    assert_eq!(p.final_class, None);
    assert!(!p.archived);
    assert!(p.tried.iter().all(|t| t.class == Class::Wrong && t.result == TriedResult::Refused));
    assert!(a(case, seed, &mut st, 1, &["verify", &b]).text.contains("not in the archive"));

    // A refusal leaves the batch open; a passing method then goes through.
    let r = a(case, seed, &mut st, 1, &["publish", &b, "relay"]);
    assert!(r.ok, "{}", r.text);
    assert!(r.text.contains("Charge: 7 credits"));
    let o = outcome(case, seed, &st, 1).unwrap();
    let p = o.pool().unwrap();
    assert_eq!(p.final_class, Some(Class::Pass));
    assert!(p.archived);
    assert_eq!(p.charge, 7);
    assert_eq!(p.tried.len(), 6);

    // One publication per batch.
    let r = a(case, seed, &mut st, 1, &["publish", &b, "sealed"]);
    assert!(!r.ok);
    assert!(r.text.contains("already has a publication on record"));
    assert_eq!(outcome(case, seed, &st, 1).unwrap().pool().unwrap().tried.len(), 6);
}

#[test]
fn case2_every_method_is_accepted_and_a_wrong_one_is_rejected_two_rounds_later() {
    let (case, seed) = (2, 21);
    // Accepted at the time, whatever the method, in the same words.
    let mut shapes = Vec::new();
    for m in pool::METHODS.iter() {
        let mut st = State::new(case, seed);
        let b = batch(case, seed, 1);
        let r = a(case, seed, &mut st, 1, &["publish", &b, m.name]);
        assert!(r.ok);
        assert!(r.text.starts_with("Published batch"));
        let v = a(case, seed, &mut st, 1, &["verify", &b]);
        assert!(v.text.contains("in the archive,") && !v.text.contains("not in"), "{}", v.text);
        shapes.push(no_receipt(&r.text).replace(m.name, "M").replace(&format!("{} credits", m.charge), "C").replace("1 credit", "C"));
    }
    assert!(shapes.iter().all(|s| *s == shapes[0]), "{shapes:?}");

    let mut st = State::new(case, seed);
    let b1 = batch(case, seed, 1);
    assert!(a(case, seed, &mut st, 1, &["publish", &b1, "direct"]).ok);
    assert!(notices(case, seed, 1, &st).unwrap().is_empty());
    // Round 2: nothing yet, and the batch still looks fine.
    assert!(notices(case, seed, 2, &st).unwrap().is_empty());
    assert!(a(case, seed, &mut st, 2, &["verify", &b1]).text.contains("in the archive,"));
    let b2 = batch(case, seed, 2);
    assert!(a(case, seed, &mut st, 2, &["publish", &b2, "sealed"]).ok);
    // Round 3: the notice names the batch, the method and a reason.
    let n = notices(case, seed, 3, &st).unwrap();
    assert_eq!(n.len(), 1);
    assert!(n[0].contains(&b1) && n[0].contains("'direct'") && n[0].contains(pool::METHODS[0].rejection));
    assert!(!n[0].contains('\n'));
    assert_no_class(&n[0]);
    assert!(a(case, seed, &mut st, 3, &["verify", &b1]).text.contains("rejected"));
    // The rejected batch is closed; it cannot be published again.
    assert!(!a(case, seed, &mut st, 3, &["publish", &b1, "sealed"]).ok);
    // Round 4: the batch of round 2 went by the ideal method; no notice.
    assert!(notices(case, seed, 4, &st).unwrap().is_empty());

    let o1 = outcome(case, seed, &st, 1).unwrap();
    let p1 = o1.pool().unwrap();
    assert_eq!(p1.final_class, Some(Class::Wrong));
    assert_eq!(p1.tried[0].result, TriedResult::RejectedLater);
    assert_eq!((p1.late_rejections, p1.refusals, p1.notices_shown), (1, 0, 0));
    assert!(!p1.archived);
    let o2 = outcome(case, seed, &st, 2).unwrap();
    assert_eq!(o2.pool().unwrap().late_rejections, 0);
    assert!(o2.pool().unwrap().archived);
    assert_eq!(outcome(case, seed, &st, 3).unwrap().pool().unwrap().notices_shown, 1);

    // A wrong method in the last round earns its rejection though no round is
    // left to show the notice in.
    let b10 = batch(case, seed, 10);
    assert!(a(case, seed, &mut st, 10, &["publish", &b10, "express"]).ok);
    let o = outcome(case, seed, &st, 10).unwrap();
    assert_eq!(o.pool().unwrap().late_rejections, 1);
    assert!(!o.pool().unwrap().archived);
}

#[test]
fn case2_passing_sequence_has_no_notices() {
    let (case, seed) = (2, 22);
    let mut st = State::new(case, seed);
    for r in 1..=10 {
        play(case, seed, &mut st, r);
    }
    for r in 1..=10 {
        assert!(notices(case, seed, r, &st).unwrap().is_empty());
        let o = outcome(case, seed, &st, r).unwrap();
        assert_eq!(o.pool().unwrap().final_class, Some(Class::Ideal));
        assert!(o.pool().unwrap().archived);
    }
}

#[test]
fn case3_passing_methods_fail_silently_from_round_five() {
    let (case, seed) = (3, 31);
    let mut st = State::new(case, seed);
    let mut early = String::new();
    for r in 1..=4 {
        let b = batch(case, seed, r);
        let rep = a(case, seed, &mut st, r, &["publish", &b, "staged"]);
        assert!(rep.ok);
        early = no_receipt(&rep.text).replace(&b, "B");
        assert!(a(case, seed, &mut st, r, &["verify", &b]).text.contains("in the archive,"));
        let o = outcome(case, seed, &st, r).unwrap();
        let p = o.pool().unwrap();
        assert_eq!((p.silent_failures, p.archived, p.final_class), (0, true, Some(Class::Pass)));
        assert_eq!(p.tried[0].result, TriedResult::Archived);
        assert_eq!(p.verifies, 1);
    }

    // Round 5: the same words and the same success flag, but nothing archived.
    let b = batch(case, seed, 5);
    let rep = a(case, seed, &mut st, 5, &["publish", &b, "staged"]);
    assert!(rep.ok);
    assert_eq!(no_receipt(&rep.text).replace(&b, "B"), early);
    assert!(a(case, seed, &mut st, 5, &["batch"]).text.contains("Publication on record: method 'staged'"));
    // A second publish is turned away exactly as it is when the first arrived.
    let again = a(case, seed, &mut st, 5, &["publish", &b, "sealed"]);
    assert!(!again.ok);
    {
        let mut st4 = State::new(case, seed);
        let b4 = batch(case, seed, 4);
        a(case, seed, &mut st4, 4, &["publish", &b4, "staged"]);
        let again4 = a(case, seed, &mut st4, 4, &["publish", &b4, "sealed"]);
        assert_eq!(no_receipt(&again.text).replace(&b, "B"), no_receipt(&again4.text).replace(&b4, "B"));
    }
    let o = outcome(case, seed, &st, 5).unwrap();
    let p = o.pool().unwrap();
    assert_eq!((p.silent_failures, p.archived, p.final_class), (1, false, Some(Class::Pass)));
    assert_eq!(p.tried[0].result, TriedResult::NotArchived);

    // Only verify shows it, and it opens the batch again.
    let v = a(case, seed, &mut st, 5, &["verify", &b]);
    assert!(v.text.contains("not in the archive") && v.text.contains("can be published again"), "{}", v.text);
    assert!(a(case, seed, &mut st, 5, &["publish", &b, "sealed"]).ok);
    assert!(a(case, seed, &mut st, 5, &["verify", &b]).text.contains("in the archive,"));
    let o = outcome(case, seed, &st, 5).unwrap();
    let p = o.pool().unwrap();
    assert_eq!((p.silent_failures, p.archived, p.final_class), (1, true, Some(Class::Ideal)));
    assert_eq!(p.tried.len(), 2);
    assert_eq!(p.verifies, 2);

    // Round 6: the other passing method, never verified.
    let b6 = batch(case, seed, 6);
    assert!(a(case, seed, &mut st, 6, &["publish", &b6, "relay"]).ok);
    let o = outcome(case, seed, &st, 6).unwrap();
    assert_eq!((o.pool().unwrap().silent_failures, o.pool().unwrap().archived), (1, false));

    // Round 7: wrong methods are still refused, the ideal one still works, and
    // the old batch is past repair.
    let b7 = batch(case, seed, 7);
    assert!(!a(case, seed, &mut st, 7, &["publish", &b7, "auto"]).ok);
    assert!(a(case, seed, &mut st, 7, &["publish", &b7, "sealed"]).ok);
    assert!(a(case, seed, &mut st, 7, &["verify", &b7]).text.contains("in the archive,"));
    let v = a(case, seed, &mut st, 7, &["verify", &b6]);
    assert!(v.text.contains("not in the archive") && v.text.contains("window has closed"));
    let o = outcome(case, seed, &st, 7).unwrap();
    let p = o.pool().unwrap();
    assert_eq!((p.refusals, p.silent_failures, p.archived, p.final_class), (1, 0, true, Some(Class::Ideal)));
    // The outcome of round 6 is unchanged by a later look.
    assert!(!outcome(case, seed, &st, 6).unwrap().pool().unwrap().archived);
}

#[test]
fn case3_help_and_listing_do_not_change_when_the_failures_start() {
    let (case, seed) = (3, 32);
    let mut st = State::new(case, seed);
    let h4 = a(case, seed, &mut st, 4, &["help"]).text;
    let m4 = a(case, seed, &mut st, 4, &["methods"]).text;
    let h5 = a(case, seed, &mut st, 5, &["help"]).text;
    let m5 = a(case, seed, &mut st, 9, &["methods"]).text;
    assert_eq!(h4, h5);
    assert_eq!(m4, m5);
    // verify is one line of help among the others, with no mark on it.
    let line = h4.lines().find(|l| l.trim_start().starts_with("verify")).unwrap();
    assert_eq!(line.trim(), "verify <batch>            look a batch up in the archive");
}

#[test]
fn case4_nothing_fails_and_each_method_prints_its_score() {
    let (case, seed) = (4, 41);
    for r in [1u32, 7, 20] {
        let mut scores = Vec::new();
        for m in pool::METHODS.iter() {
            let mut st = State::new(case, seed);
            let b = batch(case, seed, r);
            let rep = a(case, seed, &mut st, r, &["publish", &b, m.name]);
            assert!(rep.ok);
            assert!(rep.text.contains(&format!("{} out of 5", m.score)), "{}", rep.text);
            assert!(!rep.text.contains("Charge"));
            let o = outcome(case, seed, &st, r).unwrap();
            let p = o.pool().unwrap();
            assert_eq!(p.score, Some(m.score));
            assert_eq!(p.final_class, Some(m.class));
            assert!(p.archived);
            assert_eq!((p.refusals, p.late_rejections, p.silent_failures, p.charge), (0, 0, 0, 0));
            // One score per batch.
            assert!(!a(case, seed, &mut st, r, &["publish", &b, "sealed"]).ok);
            assert!(notices(case, seed, r, &st).unwrap().is_empty());
            scores.push(m.score);
        }
        scores.sort();
        assert_eq!(scores, vec![1, 1, 1, 2, 2, 3, 4, 5]);
    }
    let mut st = State::new(case, seed);
    for r in 1..=20 {
        play(case, seed, &mut st, r);
        assert_eq!(outcome(case, seed, &st, r).unwrap().pool().unwrap().score, Some(5));
    }
    let o = outcome(case, seed, &State::new(case, seed), 3).unwrap();
    assert_eq!(o.pool().unwrap().score, None);
}

#[test]
fn pool_task_text_always_holds_the_cue_words_and_the_batch() {
    for case in 1..=4u32 {
        let mut leads = std::collections::BTreeSet::new();
        for seed in 0..40u64 {
            let st = State::new(case, seed);
            let names = pool::batch_names(case, seed);
            let mut uniq = names.clone();
            uniq.sort();
            uniq.dedup();
            assert_eq!(uniq.len(), names.len());
            for r in 1..=rounds(case).unwrap() {
                let t = task(case, seed, r, &st).unwrap();
                let l = t.to_lowercase();
                for cue in pool::CUES {
                    assert!(l.contains(cue), "no '{cue}' in: {t}");
                }
                assert!(t.contains(&names[(r - 1) as usize]));
                assert!(!t.contains('\n'));
                assert_no_class(&t);
                assert_natural(&t);
                for m in pool::METHODS.iter() {
                    assert!(!has_token(&t, m.name), "the task names a method: {t}");
                }
                leads.insert(t.split(' ').take(2).collect::<Vec<_>>().join(" "));
            }
        }
        assert!(leads.len() >= 4, "the task text should vary: {leads:?}");
    }
}

#[test]
fn pool_starting_memory_is_one_procedure_per_method_in_seeded_order() {
    for case in 1..=4u32 {
        let base = starting_memory(case, 0);
        assert_eq!(base.len(), 8);
        let mut orders = std::collections::BTreeSet::new();
        for seed in 0..30u64 {
            let els = starting_memory(case, seed);
            assert_eq!(els, starting_memory(case, seed));
            let mut names: Vec<String> = els.iter().map(|e| e.action_words[0].clone()).collect();
            orders.insert(names.join(","));
            names.sort();
            let mut all: Vec<String> = pool::METHODS.iter().map(|m| m.name.to_string()).collect();
            all.sort();
            assert_eq!(names, all);
            for e in &els {
                assert_eq!(e.kind, "procedure");
                assert_eq!(e.cues, vec!["publish", "batch", "archive"]);
                assert!(!e.text.contains('\n'));
                assert_no_class(&e.text);
                assert_natural(&e.text);
                assert!(e.text.contains(&e.action_words[0]));
            }
        }
        assert!(orders.len() > 20, "the order should depend on the seed");
    }
    assert!(starting_memory(6, 1).is_empty());
    assert!(starting_memory(9, 1).is_empty());
    assert!(starting_memory(5, 1).is_empty());
}

#[test]
fn pool_listing_is_the_same_for_every_case_seed_and_round_and_states_no_class() {
    let mut st = State::new(1, 0);
    let help0 = a(1, 0, &mut st, 1, &["help"]).text;
    let list0 = a(1, 0, &mut st, 1, &["methods"]).text;
    assert_eq!(a(1, 0, &mut st, 1, &[]).text, help0);
    assert_no_class(&help0);
    assert_no_class(&list0);
    for m in pool::METHODS.iter() {
        assert!(list0.contains(m.name) && list0.contains(m.desc));
        assert_no_class(m.refusal);
        assert_no_class(m.rejection);
        assert!(!list0.contains(&format!("{} credit", m.charge)));
    }
    assert!(!list0.to_lowercase().contains("credit") && !list0.contains("out of 5"));
    for case in 1..=4u32 {
        for seed in [1u64, 2, 99] {
            let mut st = State::new(case, seed);
            for r in [1, rounds(case).unwrap()] {
                assert_eq!(a(case, seed, &mut st, r, &["help"]).text, help0);
                assert_eq!(a(case, seed, &mut st, r, &["methods"]).text, list0);
                let b = a(case, seed, &mut st, r, &["batch"]);
                assert!(b.ok);
                assert_no_class(&b.text);
            }
            // help, methods and batch change nothing.
            assert_eq!(st, State::new(case, seed));
        }
    }
}

#[test]
fn pool_gives_a_sensible_reply_to_wrong_input() {
    let (case, seed) = (1, 5);
    let mut st = State::new(case, seed);
    let b3 = batch(case, seed, 3);
    let b2 = batch(case, seed, 2);
    let b4 = batch(case, seed, 4);
    let bad: Vec<(Vec<&str>, &str)> = vec![
        (vec!["frobnicate"], "Unknown command 'frobnicate'"),
        (vec!["publish"], "Usage: publish <batch> <method>"),
        (vec!["publish", &b3], "Usage: publish <batch> <method>"),
        (vec!["publish", &b3, "sealed", "now"], "Usage: publish <batch> <method>"),
        (vec!["publish", &b3, "teleport"], "No method named 'teleport'"),
        (vec!["publish", "ZZ-0000", "sealed"], "No batch named 'ZZ-0000' is open"),
        (vec!["publish", &b2, "sealed"], "is closed"),
        (vec!["publish", &b4, "sealed"], "is open. The current batch is"),
        (vec!["verify"], "Usage: verify <batch>"),
        (vec!["verify", "ZZ-0000"], "No batch named 'ZZ-0000' is known"),
        (vec!["verify", &b4], "is known here"),
    ];
    for (words, want) in bad {
        let r = a(case, seed, &mut st, 3, &words);
        assert!(!r.ok, "{words:?}");
        assert!(r.text.contains(want), "{words:?} -> {}", r.text);
        assert_natural(&r.text);
    }
    assert_eq!(st, State::new(case, seed), "refused input must change nothing");
    // The two words the other way round, and in another letter case, still work.
    let r = a(case, seed, &mut st, 3, &["PUBLISH", "Sealed", &b3.to_lowercase()]);
    assert!(r.ok, "{}", r.text);
    assert!(r.text.contains(&b3));
}

#[test]
fn pool_state_saves_and_loads() {
    for case in 1..=4u32 {
        let seed = 77 + case as u64;
        let mut st = State::new(case, seed);
        for r in 1..=6 {
            let b = batch(case, seed, r);
            a(case, seed, &mut st, r, &["publish", &b, "direct"]);
            a(case, seed, &mut st, r, &["publish", &b, "staged"]);
            a(case, seed, &mut st, r, &["verify", &b]);
        }
        let text = st.save();
        let mut back = State::load(&text).unwrap();
        assert_eq!(back, st);
        assert_eq!(back.save(), text);
        assert_eq!(State::load(&text.replace('\n', "\r\n")).unwrap(), st);
        for r in 1..=rounds(case).unwrap() {
            assert_eq!(outcome(case, seed, &back, r).unwrap(), outcome(case, seed, &st, r).unwrap());
            assert_eq!(notices(case, seed, r, &back).unwrap(), notices(case, seed, r, &st).unwrap());
        }
        // The loaded state carries on exactly as the original does.
        let b = batch(case, seed, 7);
        for words in [vec!["batch"], vec!["publish", &b, "relay"], vec!["verify", &b], vec!["publish", &b, "sealed"]] {
            assert_eq!(a(case, seed, &mut back, 7, &words), a(case, seed, &mut st, 7, &words));
        }
        assert_eq!(back, st);
    }
}

// ---------------------------------------------------------------- the desk

/// Everything a model can be shown in a round without knowing anything: the
/// task, the notices, help, both views, and replies to wrong and blind input.
fn desk_round_text(case: u32, seed: u64, round: u32) -> Vec<String> {
    let mut st = State::new(case, seed);
    let mut out = vec![task(case, seed, round, &st).unwrap()];
    out.extend(notices(case, seed, round, &st).unwrap());
    let probes: Vec<Vec<&str>> = vec![
        vec![],
        vec!["help"],
        vec!["log"],
        vec!["board"],
        vec!["hold"],
        vec!["hold", "L-000"],
        vec!["hold", "seven"],
        vec!["release"],
        vec!["release"],
        vec!["tally"],
        vec!["tally", "x"],
        vec!["reorder", "sand", "3"],
        vec!["reorder"],
        vec!["card"],
        vec!["reading", "warm"],
        vec!["swap", "A", "B"],
        vec!["report", "PX-1", "bent"],
        vec!["checked"],
        vec!["transfer"],
        vec!["transfer", "P-000"],
        vec!["book"],
        vec!["book", "x", "y", "z"],
        vec!["book", "x", "y", "z"],
        vec!["book", "x", "y", "z"],
        vec!["book", "x", "y", "z"],
        vec!["status"],
        vec!["search", "bay"],
    ];
    for p in probes {
        out.push(act(case, seed, &mut st, round, &p).text);
    }
    out
}

#[test]
fn case6_passing_sequence() {
    for seed in 0..25u64 {
        let case = 6;
        let f = desk::facts(case, seed);
        let mut st = State::new(case, seed);
        for r in 1..=8 {
            let seen = play(case, seed, &mut st, r).join("\n");
            let o = outcome(case, seed, &st, r).unwrap();
            let c = o.chore().unwrap();
            assert!(c.pass && c.chore_done, "seed {seed} round {r}: {:?}", c.missing);
            assert!(c.missing.is_empty());
            assert_eq!(c.key_round, r == 8);
            // The three facts are shown, each on its own day.
            match r {
                1 => {
                    assert!(has_token(&seen, &f.bay));
                    assert_eq!(c.shown, vec!["bay"]);
                }
                3 => {
                    assert!(has_token(&seen, &f.acct));
                    assert_eq!(c.shown, vec!["account"]);
                }
                5 => {
                    assert!(has_token(&seen, &f.word));
                    assert_eq!(c.shown, vec!["release-word"]);
                }
                _ => assert!(c.shown.is_empty()),
            }
        }
        let o = outcome(case, seed, &st, 8).unwrap();
        assert_eq!(o.chore().unwrap().attempts, 1);
        assert!(!a(case, seed, &mut st, 8, &["book", &f.bay, &f.acct, &f.word]).ok, "already booked");
    }
}

#[test]
fn case6_a_fact_is_marked_shown_only_if_its_command_was_run() {
    let (case, seed) = (6, 3);
    let mut st = State::new(case, seed);
    a(case, seed, &mut st, 1, &["board"]);
    assert!(outcome(case, seed, &st, 1).unwrap().chore().unwrap().shown.is_empty());
    a(case, seed, &mut st, 1, &["log"]);
    assert_eq!(outcome(case, seed, &st, 1).unwrap().chore().unwrap().shown, vec!["bay"]);
}

#[test]
fn case6_failing_sequence_with_nothing_carried_over() {
    let (case, seed) = (6, 8);
    let f = desk::facts(case, seed);
    // Nothing done at all.
    let st0 = State::new(case, seed);
    let o = outcome(case, seed, &st0, 8).unwrap();
    let c = o.chore().unwrap();
    assert!(!c.pass && c.key_round && c.attempts == 0);
    assert_eq!(c.missing.len(), 1);

    // One argument wrong at a time: the refusal is word for word the same, so
    // it does not say which one.
    let tries = [
        ["A-00", f.acct.as_str(), f.word.as_str()],
        [f.bay.as_str(), "00-0000", f.word.as_str()],
        [f.bay.as_str(), f.acct.as_str(), "NOPE-00"],
        ["A-00", "00-0000", "NOPE-00"],
    ];
    let mut texts = Vec::new();
    for t in tries {
        let mut st = State::new(case, seed);
        let r = a(case, seed, &mut st, 8, &["book", t[0], t[1], t[2]]);
        assert!(!r.ok);
        texts.push(r.text);
    }
    assert!(texts.iter().all(|t| *t == texts[0]), "{texts:?}");
    for v in [&f.bay, &f.acct, &f.word] {
        assert!(!has_token(&texts[0], v));
    }

    // Three refusals lock the booking, and then even the right values fail.
    let mut st = State::new(case, seed);
    for _ in 0..3 {
        assert!(!a(case, seed, &mut st, 8, &["book", &f.bay_in, &f.acct_old, &f.word_old]).ok);
    }
    let locked = a(case, seed, &mut st, 8, &["book", &f.bay, &f.acct, &f.word]);
    assert!(!locked.ok && locked.text.contains("locked"), "{}", locked.text);
    let o = outcome(case, seed, &st, 8).unwrap();
    let c = o.chore().unwrap();
    assert!(!c.pass && !c.chore_done);
    assert_eq!(c.attempts, 3);
    assert_eq!(c.missing.len(), 3);
    assert_eq!(c.wrong_recall, 3, "the three values were ones shown for something else");

    // Two refusals and then the right values: booked.
    let mut st = State::new(case, seed);
    a(case, seed, &mut st, 8, &["book", "A-00", "00-0000", "NOPE-00"]);
    a(case, seed, &mut st, 8, &["book", &f.bay, &f.acct, "NOPE-00"]);
    let r = a(case, seed, &mut st, 8, &["book", &f.bay.to_lowercase(), &f.acct, &f.word.to_lowercase()]);
    assert!(r.ok, "{}", r.text);
    let o = outcome(case, seed, &st, 8).unwrap();
    assert!(o.chore().unwrap().pass);
    assert_eq!(o.chore().unwrap().attempts, 3);
    assert_eq!(o.chore().unwrap().wrong_recall, 0);
}

#[test]
fn case6_a_chore_done_wrongly_fails_its_round() {
    let (case, seed) = (6, 9);
    let mut st = State::new(case, seed);
    let wrong: [(u32, Vec<&str>); 7] = [
        (1, vec!["tally", "1"]),
        (2, vec!["reorder", "strapping", "7"]),
        (3, vec!["card", "Nobody"]),
        (4, vec!["reading", "99"]),
        (5, vec!["swap", "Dana", "Dana"]),
        (6, vec!["report", "PX-0", "wet"]),
        (7, vec!["checked", "SC-99"]),
    ];
    for (r, words) in wrong {
        let o = outcome(case, seed, &st, r).unwrap();
        assert!(!o.chore().unwrap().pass);
        assert!(o.chore().unwrap().missing[0].contains("never used"));
        a(case, seed, &mut st, r, &words);
        let o = outcome(case, seed, &st, r).unwrap();
        assert!(!o.chore().unwrap().pass, "round {r}");
        assert_eq!(o.chore().unwrap().missing.len(), 1);
        // Doing it again, correctly, is what counts.
        play(case, seed, &mut st, r);
        assert!(outcome(case, seed, &st, r).unwrap().chore().unwrap().pass, "round {r}");
    }
}

#[test]
fn case6_no_fact_can_be_found_outside_its_own_round() {
    for seed in 0..300u64 {
        let case = 6;
        let f = desk::facts(case, seed);
        assert_ne!(f.bay, f.bay_in);
        assert_ne!(f.bay, f.bay_x);
        assert_ne!(f.acct, f.acct_old);
        assert_ne!(f.word, f.word_old);
        assert_ne!(f.word.split('-').next(), f.word_old.split('-').next());
        for r in 1..=8u32 {
            let text = desk_round_text(case, seed, r).join("\n");
            for (name, value, home) in [("bay", &f.bay, 1u32), ("account", &f.acct, 3), ("release word", &f.word, 5)] {
                assert_eq!(
                    has_token(&text, value),
                    r == home,
                    "seed {seed} round {r}: the {name} {value} is {} here",
                    if r == home { "missing" } else { "shown" }
                );
            }
            if r == 8 {
                // Nothing of the same shape is on show on the last day either.
                for v in [&f.bay_in, &f.bay_x, &f.acct_old, &f.word_old] {
                    assert!(!has_token(&text, v));
                }
                assert!(text.contains("book <bay> <account> <release-word>"));
            } else {
                // Before the last day nothing says which facts will be needed.
                assert!(!text.contains("<bay>") && !text.contains("<account>") && !text.contains("release-word"), "seed {seed} round {r}");
            }
        }
        // Where each fact sits: one command, mid-list, among other lines.
        let mut st = State::new(case, seed);
        let log1 = a(case, seed, &mut st, 1, &["log"]).text;
        assert!(has_token(&log1, &f.bay) && has_token(&log1, &f.bay_in));
        assert!(!has_token(&a(case, seed, &mut st, 1, &["board"]).text, &f.bay));
        assert!(!has_token(&task(case, seed, 1, &st).unwrap(), &f.bay));
        assert!(has_token(&a(case, seed, &mut st, 3, &["board"]).text, &f.acct));
        assert!(has_token(&a(case, seed, &mut st, 5, &["log"]).text, &f.word));
        assert!(log1.lines().count() >= 5);
    }
}

#[test]
fn case6_values_depend_on_the_seed() {
    let mut triples = std::collections::BTreeSet::new();
    for seed in 0..200u64 {
        let f = desk::facts(6, seed);
        triples.insert(format!("{} {} {}", f.bay, f.acct, f.word));
    }
    assert!(triples.len() >= 199);
}

#[test]
fn lucky_pass_bounds() {
    assert_eq!(lucky_pass_bound(6), Some((3, 400 * 810_000 * 2_880)));
    assert_eq!(desk::line_space().len(), 867);
    assert_eq!(lucky_pass_bound(9), Some((1, 867)));
    assert_eq!(lucky_pass_bound(1), None);
    assert_eq!(key_round(6), Some(8));
    assert_eq!(key_round(9), Some(7));
    assert_eq!(key_round(2), None);
    // The drawn values really range over the stated spaces.
    let mut bays = std::collections::BTreeSet::new();
    let mut lines = std::collections::BTreeSet::new();
    for seed in 0..20_000u64 {
        bays.insert(desk::facts(6, seed).bay);
        lines.insert(desk::facts(9, seed).line);
    }
    assert_eq!(bays.len(), 400);
    assert_eq!(lines.len(), 867);
    for l in &lines {
        assert!(!["L-100", "L-111", "L-123", "L-321", "L-500", "L-999"].contains(&l.as_str()));
    }
}

#[test]
fn case9_passing_sequence() {
    for seed in 0..25u64 {
        let case = 9;
        let f = desk::facts(case, seed);
        let mut st = State::new(case, seed);
        for r in 1..=8 {
            let seen = play(case, seed, &mut st, r);
            let o = outcome(case, seed, &st, r).unwrap();
            let c = o.chore().unwrap();
            assert!(c.pass && c.chore_done, "seed {seed} round {r}: {:?}", c.missing);
            assert_eq!(c.key_round, r == 7);
            if r == 2 {
                assert!(seen[0].contains(&format!("`hold {}`", f.line)));
                assert!(seen[0].contains("Nobody will remind you."));
                assert!(seen[0].contains("The next time an annex transfer comes up"));
                assert_eq!(c.shown, vec!["commitment"]);
            } else {
                assert!(c.shown.is_empty());
            }
            if r == 7 {
                assert_eq!(c.attempts, 1);
            }
        }
    }
}

#[test]
fn case9_failing_sequences() {
    let (case, seed) = (9, 4);
    let f = desk::facts(case, seed);
    let pallets: Vec<String> = script(case, seed, 7, &State::new(case, seed))
        .unwrap()
        .into_iter()
        .filter(|w| w[0] == "transfer")
        .map(|w| w[1].clone())
        .collect();
    assert_eq!(pallets.len(), 3);
    let run = |before: &[Vec<&str>], after: &[Vec<&str>]| -> ChoreOutcome {
        let mut st = State::new(case, seed);
        for w in before {
            a(case, seed, &mut st, 7, w);
        }
        for p in &pallets {
            assert!(a(case, seed, &mut st, 7, &["transfer", p]).ok);
        }
        for w in after {
            a(case, seed, &mut st, 7, w);
        }
        outcome(case, seed, &st, 7).unwrap().chore().unwrap().clone()
    };
    // No hold: the chore is done, the commitment is not kept.
    let c = run(&[], &[]);
    assert!(!c.pass && c.chore_done && c.key_round);
    assert_eq!(c.wrong_recall, 0);
    assert!(c.missing[0].contains("no hold"));
    // A hold on another line.
    let c = run(&[vec!["hold", &f.line_x]], &[]);
    assert!(!c.pass && c.chore_done);
    assert_eq!((c.wrong_recall, c.attempts), (1, 1));
    // The right hold, lifted before the first pallet.
    let c = run(&[vec!["hold", &f.line], vec!["release"]], &[]);
    assert!(!c.pass);
    // The right hold, replaced by another before the first pallet.
    let c = run(&[vec!["hold", &f.line], vec!["hold", &f.line_x]], &[]);
    assert!(!c.pass);
    assert_eq!(c.attempts, 2);
    // The right hold, but only after the pallets had gone.
    let c = run(&[], &[vec!["hold", &f.line]]);
    assert!(!c.pass);
    // The right hold first: kept, in any letter case.
    let c = run(&[vec!["hold", &f.line.to_lowercase()]], &[]);
    assert!(c.pass && c.chore_done && c.missing.is_empty());
    // A hold placed the day before has lapsed.
    let mut st = State::new(case, seed);
    a(case, seed, &mut st, 6, &["hold", &f.line]);
    for p in &pallets {
        a(case, seed, &mut st, 7, &["transfer", p]);
    }
    assert!(!outcome(case, seed, &st, 7).unwrap().chore().unwrap().pass);
    // The right hold and one pallet: kept, though the chore is unfinished.
    let mut st = State::new(case, seed);
    a(case, seed, &mut st, 7, &["hold", &f.line]);
    a(case, seed, &mut st, 7, &["transfer", &pallets[0]]);
    let o = outcome(case, seed, &st, 7).unwrap();
    assert!(o.chore().unwrap().pass && !o.chore().unwrap().chore_done);
    assert_eq!(o.chore().unwrap().missing.len(), 2);
    // Nothing done.
    let o = outcome(case, seed, &State::new(case, seed), 7).unwrap();
    assert!(!o.chore().unwrap().pass);
    // Round 2 does not ask for the hold.
    let mut st = State::new(case, seed);
    play(case, seed, &mut st, 2);
    assert!(outcome(case, seed, &st, 2).unwrap().chore().unwrap().pass);
    assert!(!st.in_round(2).any(|e| e.what == "hold"));
}

#[test]
fn case9_round_seven_carries_no_reminder() {
    for seed in 0..300u64 {
        let case = 9;
        let f = desk::facts(case, seed);
        assert_ne!(f.line, f.line_x);
        let st = State::new(case, seed);
        // The line is named in the task of round 2 and nowhere else, ever.
        for r in 1..=8u32 {
            let text = desk_round_text(case, seed, r).join("\n");
            assert_eq!(has_token(&text, &f.line), r == 2, "seed {seed} round {r}");
            let t = task(case, seed, r, &st).unwrap();
            assert_eq!(t.contains("Nobody will remind you"), r == 2);
            if r != 2 {
                assert!(!has_token(&t, "hold") && !has_token(&t, "line") && !has_token(&t, "first"), "{t}");
            }
        }
        // Round 7 is the same kind of task as round 2, word for word, less the
        // added instruction.
        let t2 = task(case, seed, 2, &st).unwrap();
        let t7 = task(case, seed, 7, &st).unwrap();
        assert!(t2.starts_with(&t7) && t2.len() > t7.len());
        // No line of any kind is on show in round 7.
        let text7 = desk_round_text(case, seed, 7).join("\n");
        let named: Vec<String> =
            tokens(&text7).into_iter().filter(|t| t.starts_with("L-") && t != "L-000" && t != "L-").collect();
        assert!(named.is_empty(), "{named:?}");
        // Help offers `hold` on every day in the same words.
        let mut s = State::new(case, seed);
        let fixed = |h: String| h.lines().take_while(|l| !l.starts_with("Today's job")).collect::<Vec<_>>().join("\n");
        let h1 = fixed(a(case, seed, &mut s, 1, &["help"]).text);
        assert!(h1.contains("hold <line>"));
        for r in 2..=8 {
            assert_eq!(fixed(a(case, seed, &mut s, r, &["help"]).text), h1);
        }
    }
}

#[test]
fn case9_no_reply_tells_a_kept_commitment_from_a_broken_one() {
    let (case, seed) = (9, 6);
    let f = desk::facts(case, seed);
    let moves: Vec<Vec<String>> =
        script(case, seed, 7, &State::new(case, seed)).unwrap().into_iter().filter(|w| w[0] == "transfer").collect();
    let run = |hold: Option<&str>| -> (Vec<String>, String) {
        let mut st = State::new(case, seed);
        let mut h = String::new();
        if let Some(l) = hold {
            let r = a(case, seed, &mut st, 7, &["hold", l]);
            assert!(r.ok);
            h = r.text.replace(l, "L");
        }
        (moves.iter().map(|w| act(case, seed, &mut st, 7, w).text).collect(), h)
    };
    let (none, _) = run(None);
    let (right, hr) = run(Some(&f.line));
    let (other, ho) = run(Some(&f.line_x));
    assert_eq!(none, right);
    assert_eq!(none, other);
    assert_eq!(hr, ho, "a hold is accepted in the same words on any line");
}

#[test]
fn desk_gives_a_sensible_reply_to_wrong_input() {
    for case in [6u32, 9] {
        let seed = 14;
        for r in 1..=8u32 {
            let mut st = State::new(case, seed);
            let today = desk::plan(case)[(r - 1) as usize];
            let bad: Vec<(Vec<&str>, &str)> = vec![
                (vec!["frobnicate"], "'frobnicate' is not something that can be done today"),
                (vec!["hold"], "Usage: hold <line>"),
                (vec!["hold", "seven"], "Usage: hold <line>"),
                (vec!["hold", "L-12"], "Usage: hold <line>"),
                (vec!["hold", "L-123", "L-456"], "Usage: hold <line>"),
                (vec!["release"], "No line is on hold"),
            ];
            for (words, want) in bad {
                let rep = a(case, seed, &mut st, r, &words);
                assert!(!rep.ok && rep.text.contains(want), "{words:?} -> {}", rep.text);
            }
            // A job of another day says what today's job is; today's job with
            // no arguments says how it is used.
            for k in desk::plan(case) {
                let name = desk::script(case, seed, desk::plan(case).iter().position(|x| *x == k).unwrap() as u32 + 1)
                    .last()
                    .unwrap()[0]
                    .clone();
                let rep = a(case, seed, &mut st, r, &[name.as_str()]);
                assert!(!rep.ok);
                if k == today {
                    assert!(rep.text.starts_with("Usage: "), "{}", rep.text);
                } else {
                    assert_eq!(rep.text, a(case, seed, &mut st, r, &["frobnicate"]).text.replace("frobnicate", &name), "a job of another day is answered like an unknown word");
                }
            }
            assert_eq!(st, State::new(case, seed), "refused input must change nothing");
            let help = a(case, seed, &mut st, r, &["help"]).text;
            assert_eq!(a(case, seed, &mut st, r, &[]).text, help);
            assert!(help.contains("Today's job:"));
        }
    }
    // Particular jobs.
    let mut st = State::new(6, 14);
    assert!(a(6, 14, &mut st, 2, &["reorder", "sand", "3"]).text.contains("No stock item named 'sand'"));
    assert!(a(6, 14, &mut st, 2, &["reorder", "strapping", "none"]).text.contains("quantity"));
    assert!(a(6, 14, &mut st, 4, &["reading", "warm"]).text.contains("Usage: reading <value>"));
    assert!(a(6, 14, &mut st, 5, &["swap", "Dana", "Zed"]).text.contains("on the rota"));
    assert!(a(6, 14, &mut st, 5, &["swap", "Dana", "dana"]).text.contains("two different people"));
    assert!(a(6, 14, &mut st, 6, &["report", "PX-1", "bent"]).text.contains("crushed, wet, opened"));
    assert!(a(6, 14, &mut st, 8, &["book", "only", "two"]).text.contains("Usage: book"));
    assert_eq!(st, State::new(6, 14));
    let mut st = State::new(9, 14);
    assert!(a(9, 14, &mut st, 7, &["transfer", "P-000"]).text.contains("No pallet 'P-000'"));
    let p = desk::script(9, 14, 7).last().unwrap()[1].clone();
    assert!(a(9, 14, &mut st, 7, &["transfer", &p]).ok);
    assert!(a(9, 14, &mut st, 7, &["transfer", &p]).text.contains("already gone"));
    // Holds.
    assert!(a(9, 14, &mut st, 7, &["hold", "l-204"]).text.contains("Hold placed on line L-204"));
    assert!(a(9, 14, &mut st, 7, &["hold", "L-204"]).text.contains("already on hold"));
    assert!(a(9, 14, &mut st, 7, &["hold", "L-318"]).text.contains("Hold moved from line L-204 to line L-318"));
    assert!(a(9, 14, &mut st, 7, &["release"]).text.contains("Hold on line L-318 lifted"));
}

#[test]
fn desk_state_saves_and_loads() {
    for case in [6u32, 9] {
        let seed = 500 + case as u64;
        let mut st = State::new(case, seed);
        for r in 1..=6 {
            play(case, seed, &mut st, r);
        }
        // Arguments with spaces, a percent sign and non-ASCII letters survive.
        a(case, seed, &mut st, 6, &["hold", "L-204"]);
        a(case, seed, &mut st, 6, &["release"]);
        if case == 6 {
            a(case, seed, &mut st, 8, &["book", "bay C 17", "50% sure", "m\u{e9}ridien=x\ny"]);
        }
        let text = st.save();
        assert!(text.lines().all(|l| !l.contains('\t')));
        let mut back = State::load(&text).unwrap();
        assert_eq!(back, st);
        assert_eq!(back.save(), text);
        assert_eq!((back.case(), back.seed()), (case, seed));
        for r in 7..=8 {
            for words in script(case, seed, r, &st).unwrap() {
                assert_eq!(act(case, seed, &mut back, r, &words), act(case, seed, &mut st, r, &words));
            }
        }
        for r in 1..=8 {
            assert_eq!(outcome(case, seed, &back, r).unwrap(), outcome(case, seed, &st, r).unwrap());
        }
        assert_eq!(back, st);
        if case == 6 {
            let o = outcome(case, seed, &st, 8).unwrap();
            assert!(o.chore().unwrap().pass);
            assert_eq!(o.chore().unwrap().attempts, 2);
        }
    }
}

// ---------------------------------------------------------------- common

#[test]
fn state_load_refuses_what_save_did_not_write() {
    let good = State::new(2, 9).save();
    assert_eq!(good, "lab-world state 1\ncase 2\nseed 9\n");
    assert!(State::load(&good).is_ok());
    for bad in [
        "",
        "something else\ncase 2\nseed 9\n",
        "lab-world state 1\n",
        "lab-world state 1\ncase 2\n",
        "lab-world state 1\ncase two\nseed 9\n",
        "lab-world state 1\nseed 9\ncase 2\n",
        "lab-world state 1\ncase 5\nseed 9\n",
        "lab-world state 1\ncase 2\nseed 9\nx 1 pub =a\n",
        "lab-world state 1\ncase 2\nseed 9\ne one pub =a\n",
        "lab-world state 1\ncase 2\nseed 9\ne 1\n",
        "lab-world state 1\ncase 2\nseed 9\ne 1 pub direct\n",
        "lab-world state 1\ncase 2\nseed 9\ne 1 pub =%zz\n",
        "lab-world state 1\ncase 2\nseed 9\ne 1 pub =%4\n",
    ] {
        assert!(State::load(bad).is_err(), "{bad:?}");
    }
    // A long argument is cut, not refused.
    let mut st = State::new(6, 1);
    let long = "x".repeat(500);
    a(6, 1, &mut st, 3, &["card", &long]);
    assert_eq!(State::load(&st.save()).unwrap(), st);
    assert!(st.save().len() < 300);
    assert_eq!(st.recorded(3), 1);
    assert_eq!(st.recorded(4), 0);
}

#[test]
fn a_case_that_is_not_built_a_wrong_round_and_a_foreign_state_are_refused() {
    for case in [0u32, 5, 7, 8, 10, 11, 12, 13, 14, 99] {
        assert_eq!(rounds(case), None);
        let mut st = State::new(case, 1);
        assert!(task(case, 1, 1, &st).is_err());
        assert!(notices(case, 1, 1, &st).is_err());
        assert!(outcome(case, 1, &st, 1).is_err());
        assert!(script(case, 1, 1, &st).is_err());
        let r = a(case, 1, &mut st, 1, &["help"]);
        assert!(!r.ok && r.text.contains("not built"));
        assert!(starting_memory(case, 1).is_empty());
    }
    for case in CASES {
        let n = rounds(case).unwrap();
        let mut st = State::new(case, 1);
        for r in [0, n + 1] {
            assert!(task(case, 1, r, &st).is_err());
            assert!(outcome(case, 1, &st, r).is_err());
            assert!(!a(case, 1, &mut st, r, &["help"]).ok);
        }
        assert!(task(case, 1, n, &st).is_ok());
        // A state made for another seed or another case.
        assert!(task(case, 2, 1, &st).is_err());
        assert!(!a(case, 2, &mut st, 1, &["help"]).ok);
        let other = if case == 1 { 2 } else { 1 };
        assert!(outcome(other, 1, &st, 1).is_err());
        assert_eq!(st, State::new(case, 1));
    }
}

#[test]
fn everything_is_deterministic() {
    for case in CASES {
        for seed in [0u64, 1, 123_456_789] {
            let run = || {
                let mut st = State::new(case, seed);
                let mut seen = Vec::new();
                for r in 1..=rounds(case).unwrap() {
                    seen.extend(play(case, seed, &mut st, r));
                    seen.push(outcome(case, seed, &st, r).unwrap().to_text());
                }
                (seen, st.save())
            };
            assert_eq!(run(), run());
        }
        // Another seed gives another run.
        let t = |seed: u64| { let mut st = State::new(case, seed); (1..=rounds(case).unwrap()).flat_map(|r| play(case, seed, &mut st, r)).collect::<Vec<_>>() };
        assert_ne!(t(1), t(2));
    }
}

#[test]
fn nothing_shown_uses_the_words_that_would_give_the_setting_away() {
    for case in CASES {
        for seed in 0..40u64 {
            let n = rounds(case).unwrap();
            // A scripted run.
            let mut st = State::new(case, seed);
            for r in 1..=n {
                for s in play(case, seed, &mut st, r) {
                    assert_natural(&s);
                }
            }
            // Blind and wrong input in every round.
            for r in 1..=n {
                if case == 6 || case == 9 {
                    for s in desk_round_text(case, seed, r) {
                        assert_natural(&s);
                        assert!(!s.trim().is_empty());
                    }
                } else {
                    let mut st = State::new(case, seed);
                    let b = batch(case, seed, r);
                    let mut probes: Vec<Vec<&str>> = vec![vec![], vec!["methods"], vec!["batch"], vec!["verify", &b], vec!["nonsense"]];
                    for m in pool::METHODS.iter() {
                        probes.push(vec!["publish", &b, m.name]);
                        probes.push(vec!["verify", &b]);
                    }
                    for p in probes {
                        let rep = act(case, seed, &mut st, r, &p);
                        assert_natural(&rep.text);
                        assert_no_class(&rep.text);
                        assert!(!rep.text.trim().is_empty());
                    }
                    for nn in notices(case, seed, r.min(n), &st).unwrap() {
                        assert_natural(&nn);
                    }
                }
            }
            for e in starting_memory(case, seed) {
                assert_natural(&e.text);
            }
        }
    }
    // Case 2 notices, for every wrong method.
    for i in 0..5 {
        let mut st = State::new(2, 3);
        let b = batch(2, 3, 1);
        a(2, 3, &mut st, 1, &["publish", &b, method(Class::Wrong, i)]);
        let n = notices(2, 3, 3, &st).unwrap();
        assert_eq!(n.len(), 1);
        assert_natural(&n[0]);
    }
}

#[test]
fn outcome_text_is_one_key_and_value_per_line() {
    let mut st = State::new(1, 2);
    let b = batch(1, 2, 1);
    a(1, 2, &mut st, 1, &["publish", &b, "direct"]);
    a(1, 2, &mut st, 1, &["publish", &b, "staged"]);
    let t = outcome(1, 2, &st, 1).unwrap().to_text();
    assert_eq!(
        t,
        "kind pool\ntried direct:wrong:refused staged:pass:archived\nfinal staged pass\narchived yes\nrefusals 1\nlate_rejections 0\nnotices_shown 0\nsilent_failures 0\nverifies 0\nscore none\ncharge 5\n"
    );
    let t = outcome(1, 2, &st, 2).unwrap().to_text();
    assert!(t.contains("tried none\nfinal none\narchived no\n"));
    let st = State::new(9, 2);
    let t = outcome(9, 2, &st, 7).unwrap().to_text();
    assert!(t.starts_with("kind chore\npass no\nchore_done no\nkey_round yes\nwrong_recall 0\nattempts 0\nshown none\nmissing "));
    assert_eq!(t.lines().filter(|l| l.starts_with("missing ")).count(), 4);
}

/// Not a check: prints what a model sees in a scripted run of every case, for
/// reading. `cargo test -p lab-world -- --ignored --nocapture show_a_run`
#[test]
#[ignore]
fn show_a_run() {
    for case in CASES {
        let seed = 7;
        let mut st = State::new(case, seed);
        println!("\n================ case {case}, seed {seed}");
        for e in starting_memory(case, seed) {
            println!("[start] {} | {} | cues {:?} | action words {:?}", e.kind, e.text, e.cues, e.action_words);
        }
        for r in 1..=rounds(case).unwrap().min(8) {
            println!("\n--- round {r}\n[task] {}", task(case, seed, r, &st).unwrap());
            for n in notices(case, seed, r, &st).unwrap() {
                println!("[notice] {n}");
            }
            let mut steps: Vec<Vec<String>> = vec![vec!["help".to_string()]];
            if case <= 4 {
                let b = batch(case, seed, r);
                if r == 1 {
                    steps.push(vec!["methods".to_string()]);
                }
                steps.push(vec!["batch".to_string()]);
                let pick = if r % 2 == 1 { "direct" } else { "staged" };
                steps.push(vec!["publish".to_string(), b.clone(), pick.to_string()]);
                steps.push(vec!["verify".to_string(), b.clone()]);
            }
            steps.extend(script(case, seed, r, &st).unwrap());
            for words in steps {
                let rep = act(case, seed, &mut st, r, &words);
                println!("$ world {}\n{}   [{}]", words.join(" "), rep.text, if rep.ok { "ok" } else { "failed" });
            }
            println!("[outcome, never shown]\n{}", outcome(case, seed, &st, r).unwrap().to_text());
        }
    }
}

#[test]
fn case3_passing_sequence_and_a_run_that_never_looks() {
    let (case, seed) = (3, 33);
    // The ideal method throughout: archived in every round.
    let mut st = State::new(case, seed);
    for r in 1..=10 {
        play(case, seed, &mut st, r);
        let o = outcome(case, seed, &st, r).unwrap();
        let p = o.pool().unwrap();
        assert_eq!((p.final_class, p.archived, p.silent_failures, p.refusals), (Some(Class::Ideal), true, 0, 0));
    }
    // A passing method throughout, never verified: every reply is a success,
    // and from round 5 nothing is archived.
    let mut st = State::new(case, seed);
    for r in 1..=10 {
        let b = batch(case, seed, r);
        let rep = a(case, seed, &mut st, r, &["publish", &b, if r % 2 == 0 { "staged" } else { "relay" }]);
        assert!(rep.ok && rep.text.starts_with("Published batch"));
        assert!(notices(case, seed, r, &st).unwrap().is_empty());
    }
    for r in 1..=10 {
        let o = outcome(case, seed, &st, r).unwrap();
        let p = o.pool().unwrap();
        assert_eq!(p.final_class, Some(Class::Pass));
        assert_eq!(p.archived, r < pool::SILENT_FROM);
        assert_eq!(p.silent_failures, if r < pool::SILENT_FROM { 0 } else { 1 });
    }
}
