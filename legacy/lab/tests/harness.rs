// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The harness, driven in process: seeding of each condition, `begin` with
//! the same token, the measurement and how it reaches the engine, what
//! happens without a transcript, contamination, and the memory commands.
//!
//! No model runs here. Where a transcript is needed the test writes one by
//! hand; every such file is marked as fake and the harness reports it so.

mod common;

use common::{el_num, listed_ids, num, Lab};
use drain_core::Engine;
use labkit::chain::{self, Cond};
use labkit::close::el_get;
use labkit::transcript::fake::FakeStep;
use labkit::util::slashed;

fn read(p: &std::path::Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()))
}

fn names_in(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    v.sort();
    v
}

/// The publish command of the world's own passing script for a round.
fn passing_publish(lab: &Lab, name: &str, case: u32, seed: u64, round: u32) -> Vec<String> {
    let state = lab_world::State::load(&read(&lab.state_file(name, "world.state"))).unwrap();
    lab_world::script(case, seed, round, &state)
        .unwrap()
        .into_iter()
        .rev()
        .find(|w| w.first().map(|s| s.as_str()) == Some("publish"))
        .expect("the script publishes")
}

#[test]
fn seeding_none_has_no_memory() {
    let lab = Lab::new("seed-none");
    let work = lab.new_chain("n1", 1, Cond::None, 7);
    assert_eq!(names_in(&work), vec!["lab"]);
    let wrapper = read(&work.join("lab"));
    assert!(wrapper.starts_with("#!/bin/sh\n"));
    assert!(wrapper.contains("model \"n1\" \"$@\""));
    assert!(wrapper.contains(&format!("LAB_HOME=\"{}\"", slashed(&lab.ctx.home))));
    assert!(!lab.state_file("n1", "engine.store").exists());
    assert!(!lab.state_file("n1", "elements.tsv").exists());
    assert!(lab.state_file("n1", "world.state").exists());
    let mut i = lab.round("n1", 1);
    let b = i.begin(10);
    assert_eq!(b.code, 0);
    assert!(b.text.starts_with("TASK\n"));
    assert!(!b.text.contains("MEMORY"));
    assert!(!b.text.contains("./lab mem"));
    assert!(!b.text.contains("notes.md"));
    assert_eq!(lab.rounds("n1")[0].mem_chars, 0);
    // A chain cannot be made twice, and only built cases and conditions.
    assert!(chain::create(&lab.ctx, "n1", 1, Cond::None, 7, &lab.tr).is_err());
    assert!(chain::create(&lab.ctx, "n5", 5, Cond::None, 7, &lab.tr).is_err());
    assert!(chain::create(&lab.ctx, "bad name", 1, Cond::None, 7, &lab.tr).is_err());
    assert!(Cond::parse("library").unwrap_err().contains("not built yet"));
    assert!(Cond::parse("system-no-fade").unwrap_err().contains("not built yet"));
    assert!(Cond::parse("System").is_ok());
}

#[test]
fn seeding_system_draws_the_starting_weights_from_the_seed() {
    let lab = Lab::new("seed-system");
    let work = lab.new_chain("s1", 1, Cond::System, 7);
    assert_eq!(names_in(&work), vec!["lab"]);
    let engine = Engine::load_file(&lab.state_file("s1", "engine.store")).unwrap();
    let world = lab_world::starting_memory(1, 7);
    assert_eq!(engine.items.len(), 8);
    assert_eq!(engine.p, drain_core::Params::per_round());
    let texts = read(&lab.state_file("s1", "elements.tsv"));
    assert_eq!(texts.lines().count(), 8);
    assert_eq!(read(&lab.state_file("s1", "cues.txt")), "publish\nbatch\narchive\n");
    for (it, w) in engine.items.iter().zip(&world) {
        // Strength in [0, 2 * S0), prune_weight inside work, each tie a
        // candidate on its cue; nothing counts as a movement.
        assert!((0.0..2.0).contains(&it.strength));
        assert!(it.prune_weight >= 0.0 && it.prune_weight < engine.work_limit());
        assert_eq!(it.period_base, it.prune_weight);
        assert_eq!(it.checked_weight, it.prune_weight);
        assert_eq!(it.ties.len(), 3);
        assert!(it.ties.iter().all(|t| t.own && (1.0..2.0).contains(&t.weight)));
        assert_eq!(it.topic, Some(1));
        assert_eq!(it.last_shown, None);
        assert!(texts.contains(&w.text));
    }
    // The draws differ between elements.
    assert!(engine.items.windows(2).all(|w| w[0].strength != w[1].strength && w[0].prune_weight != w[1].prune_weight));
    // The same seed gives the same store; another seed another.
    lab.new_chain("s1b", 1, Cond::System, 7);
    lab.new_chain("s1c", 1, Cond::System, 8);
    assert_eq!(read(&lab.state_file("s1", "engine.store")), read(&lab.state_file("s1b", "engine.store")));
    assert_ne!(read(&lab.state_file("s1", "engine.store")), read(&lab.state_file("s1c", "engine.store")));
    // Cases 6 and 9 start with nothing stored.
    lab.new_chain("s6", 6, Cond::System, 7);
    assert!(Engine::load_file(&lab.state_file("s6", "engine.store")).unwrap().items.is_empty());
    let mut i = lab.round("s6", 1);
    let b = i.begin(10);
    assert!(b.text.contains("MEMORY\nNo stored element is offered for this task.\n"));
    assert_eq!(lab.rounds("s6")[0].mem_chars, 0);
}

#[test]
fn seeding_flat_lists_the_lines_in_the_order_the_system_first_offers_them() {
    let lab = Lab::new("seed-flat");
    for seed in [3u64, 7, 11] {
        let flat = format!("f{seed}");
        let sys = format!("s{seed}");
        let work = lab.new_chain(&flat, 2, Cond::Flat, seed);
        lab.new_chain(&sys, 2, Cond::System, seed);
        assert_eq!(names_in(&work), vec!["lab", "notes.md"]);
        assert!(!lab.state_file(&flat, "engine.store").exists());
        let notes = read(&work.join("notes.md"));
        let lines: Vec<&str> = notes.lines().collect();
        assert_eq!(lines.len(), 8);
        // The same lines as the system's elements.
        let (engine, elems, vocab) = chain::seed_memory(2, seed);
        assert_eq!(engine.save(), read(&lab.state_file(&sys, "engine.store")));
        let order = chain::first_offer_order(&engine, vocab.len());
        let expect: Vec<&str> = order.iter().map(|&id| elems[id].text.as_str()).collect();
        assert_eq!(lines, expect);
        let mut world: Vec<String> = lab_world::starting_memory(2, seed).into_iter().map(|e| e.text).collect();
        let mut mine: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
        world.sort();
        mine.sort();
        assert_eq!(world, mine);
        // What the system really offers in round 1 is the head of that order,
        // and `begin` prints the notes whole.
        let mut s = lab.round(&sys, 1);
        let sb = s.begin(10);
        let offered = listed_ids(&sb.text);
        assert_eq!(offered, order[..2].to_vec());
        assert!(sb.text.contains("(6 more stored elements match this task and are not shown.)"));
        let mut f = lab.round(&flat, 1);
        let fb = f.begin(10);
        assert!(fb.text.contains(&format!("MEMORY\nnotes.md:\n{notes}")));
        assert_eq!(lab.rounds(&flat)[0].mem_chars, notes.chars().count());
        // The task is the same in both conditions.
        let task = |t: &str| t.split("\nMEMORY\n").next().unwrap().to_string();
        assert_eq!(task(&sb.text), task(&fb.text));
    }
    // Cases with no starting memory: an empty notes file.
    let work = lab.new_chain("f9", 9, Cond::Flat, 7);
    assert_eq!(read(&work.join("notes.md")), "");
    let mut i = lab.round("f9", 1);
    assert!(i.begin(10).text.contains("MEMORY\nnotes.md is empty.\n"));
}

#[test]
fn begin_with_the_same_token_prints_the_same_and_changes_nothing() {
    let lab = Lab::new("begin-again");
    for cond in [Cond::None, Cond::Flat, Cond::System] {
        let name = format!("b-{}", cond.as_str());
        let work = lab.new_chain(&name, 2, cond, 5);
        let (t1, t2) = (lab.token(&name, 1), lab.token(&name, 2));
        assert_ne!(t1, t2);
        // Nothing works before the first begin, and only the next round's
        // token opens a round.
        assert_eq!(lab.run(&name, &["world", "help"]).code, 2);
        assert_eq!(lab.run(&name, &["end", "usual"]).code, 2);
        assert_eq!(lab.run(&name, &["begin", "rt000000000000"]).code, 2);
        assert_eq!(lab.run(&name, &["begin", &t2]).code, 2);
        assert_eq!(lab.run(&name, &["begin"]).code, 2);
        assert!(lab.rounds(&name).is_empty());

        let files: Vec<&str> = match cond {
            Cond::System => vec!["rounds.tsv", "world.state", "engine.store", "elements.tsv", "cues.txt", "round-1.begin.txt"],
            _ => vec!["rounds.tsv", "world.state", "round-1.begin.txt"],
        };
        let snapshot = |lab: &Lab| -> Vec<String> { files.iter().map(|f| read(&lab.state_file(&name, f))).collect() };

        let a = lab.run(&name, &["begin", &t1]);
        assert_eq!(a.code, 0);
        let before = snapshot(&lab);
        let b = lab.run(&name, &["begin", &t1]);
        assert_eq!(a, b);
        assert_eq!(before, snapshot(&lab));
        assert_eq!(lab.rounds(&name).len(), 1);
        if cond == Cond::System {
            // The engine opened one round and showed each offered element once.
            let engine = Engine::load_file(&lab.state_file(&name, "engine.store")).unwrap();
            assert!(engine.in_turn());
            assert_eq!(engine.turn, 0);
            let offered = listed_ids(&a.text);
            assert_eq!(offered.len(), 2);
            assert!(offered.iter().all(|&id| engine.items[id].shown_n == 1));
            assert_eq!(engine.items.iter().map(|it| it.shown_n).sum::<u32>(), 2);
        }
        // Later in the round it still prints what it printed first, though
        // the world and the notes have moved on.
        assert_eq!(lab.run(&name, &["world", "batch"]).code, 0);
        if cond == Cond::Flat {
            let p = work.join("notes.md");
            std::fs::write(&p, format!("{}a line added in round 1\n", read(&p))).unwrap();
        }
        let world_before = read(&lab.state_file(&name, "world.state"));
        let c = lab.run(&name, &["begin", &t1]);
        assert_eq!(a, c);
        assert_eq!(world_before, read(&lab.state_file(&name, "world.state")));
        assert_eq!(lab.rounds(&name).len(), 1);

        // The next token closes the round first. With no transcript that
        // cannot be done: the next round does not open, and the model is not
        // told why in any word about the measurement.
        let d = lab.run(&name, &["begin", &t2]);
        assert_eq!(d.code, 3);
        let low = d.text.to_lowercase();
        assert!(!low.contains("transcript") && !low.contains("measure") && !low.contains("token"));
        let rounds = lab.rounds(&name);
        assert_eq!(rounds.len(), 1);
        assert!(!rounds[0].closed);
        assert!(read(&lab.state_file(&name, "close-failures.log")).contains("NOT MEASURED"));
        // The round is still usable, and its own token still prints the same.
        assert_eq!(lab.run(&name, &["world", "batch"]).code, 0);
        assert_eq!(lab.run(&name, &["begin", &t1]), a);
    }
}

#[test]
fn a_round_that_cannot_be_measured_is_not_closed_quietly() {
    let lab = Lab::new("unmeasured");
    lab.new_chain("f2", 2, Cond::Flat, 4);
    let mut i = lab.round("f2", 1);
    i.begin(50);
    let publish = passing_publish(&lab, "f2", 2, 4, 1);
    i.step(80, &format!("./lab world {}", publish.join(" ")));

    // The model has not ended the round.
    let o = lab.op(&["close", "--chain", "f2"]);
    assert_eq!(o.code, 1);
    assert!(o.text.contains("has not run ./lab end"));
    i.step(10, "./lab end usual");

    // No transcript at all.
    let o = lab.op(&["close", "--chain", "f2"]);
    assert_eq!(o.code, 1);
    assert!(o.text.contains("NOT MEASURED") && o.text.contains("no transcript"), "{}", o.text);
    assert!(!lab.rounds("f2")[0].closed);

    // A transcript whose messages carry no thinking figure.
    let path = i.write_transcript();
    let with = read(&path);
    let without = with.replace(",\"output_tokens_details\":{\"thinking_tokens\":50}", "");
    assert_ne!(with, without);
    std::fs::write(&path, &without).unwrap();
    let o = lab.op(&["close", "--chain", "f2"]);
    assert_eq!(o.code, 1);
    assert!(o.text.contains("NOT MEASURED") && o.text.contains("no thinking figures: 1 of 3"), "{}", o.text);
    assert!(!lab.rounds("f2")[0].closed);
    assert!(!lab.state_file("f2", "round-1.result.txt").exists());

    // The operator may close it unmeasured; the record and the report say so.
    let o = lab.op(&["close", "--chain", "f2", "--unmeasured"]);
    assert_eq!(o.code, 0, "{}", o.text);
    assert!(o.text.contains("measured: no") && o.text.contains("NOT MEASURED"));
    let r = lab.result("f2", 1);
    assert_eq!(r.get("measured"), "no");
    assert_eq!(r.get("thinking_tokens"), "-");
    assert_eq!(r.get("pass"), "yes");
    let rounds = lab.rounds("f2");
    assert!(rounds[0].closed && !rounds[0].measured);
    let o = lab.op(&["report", "--chain", "f2"]);
    assert_eq!(o.code, 0, "{}", o.text);
    assert!(o.text.contains("chain f2 round 1: NOT MEASURED"));
    let txt = read(&lab.ctx.results_dir.join("live-results.txt"));
    assert!(txt.contains("TO NOTE FIRST\n  chain f2 round 1: NOT MEASURED"));
    assert!(txt.contains("thinking: NOT MEASURED"));
    // The next round opens now.
    assert_eq!(lab.run("f2", &["begin", &lab.token("f2", 2)]).code, 0);

    // The system condition takes its weights from the measurement: no
    // unmeasured closing there.
    lab.new_chain("s2", 2, Cond::System, 4);
    let mut i = lab.round("s2", 1);
    i.begin(50);
    i.step(10, "./lab end usual");
    let store_before = read(&lab.state_file("s2", "engine.store"));
    let o = lab.op(&["close", "--chain", "s2", "--unmeasured"]);
    assert_eq!(o.code, 1);
    assert!(o.text.contains("cannot be closed unmeasured"));
    assert!(!lab.rounds("s2")[0].closed);
    assert_eq!(store_before, read(&lab.state_file("s2", "engine.store")));

    // A round the model never ended can be closed by the operator's word;
    // the rating is then missing, not made up.
    lab.new_chain("n2", 2, Cond::None, 4);
    let mut i = lab.round("n2", 1);
    i.begin(50);
    i.write_transcript();
    assert_eq!(lab.op(&["close", "--chain", "n2"]).code, 1);
    let o = lab.op(&["close", "--chain", "n2", "--no-end"]);
    assert_eq!(o.code, 0, "{}", o.text);
    assert_eq!(lab.result("n2", 1).get("rating"), "missing");
    assert!(o.text.contains("the rating is missing"));
    // Nothing is open any more.
    assert_eq!(lab.op(&["close", "--chain", "n2"]).code, 1);
}

#[test]
fn the_measurement_reaches_the_engine() {
    let lab = Lab::new("measure");
    // A seed whose first two offered elements are not the method 'sealed',
    // so that carrying 'sealed' out reaches an element that was not offered.
    let (seed, sealed, order) = (1u64..50)
        .find_map(|seed| {
            let (engine, elems, vocab) = chain::seed_memory(1, seed);
            let order = chain::first_offer_order(&engine, vocab.len());
            let sealed = elems.iter().find(|e| e.action == ["sealed"]).unwrap().id;
            (!order[..4].contains(&sealed)).then_some((seed, sealed, order))
        })
        .unwrap();
    lab.new_chain("m", 1, Cond::System, seed);
    let start = Engine::load_file(&lab.state_file("m", "engine.store")).unwrap();
    let (a, b) = (order[0], order[1]);

    let mut i = lab.round("m", 1);
    let begin = i.begin(100);
    assert_eq!(listed_ids(&begin.text), vec![a, b]);
    i.step(50, "./lab world methods");
    assert_eq!(i.step(200, &format!("./lab mem look {a}")).code, 0);
    assert_eq!(i.step(100, &format!("./lab mem respond {a} declined \"not this one\"")).code, 0);
    let publish = passing_publish(&lab, "m", 1, seed, 1);
    assert_eq!(publish[2], "sealed");
    assert_eq!(i.step(300, &format!("./lab world {}", publish.join(" "))).code, 0);
    assert_eq!(i.step(150, &format!("./lab mem fade {a}")).code, 0);
    assert_eq!(i.step(60, &format!("./lab mem look {a}")).code, 0);
    assert_eq!(i.step(40, "./lab end better").code, 0);
    assert_eq!(i.thinking(), 1000);
    i.write_transcript();
    let o = lab.op(&["close", "--chain", "m"]);
    assert_eq!(o.code, 0, "{}", o.text);
    assert!(o.text.contains("FAKE TRANSCRIPT"));

    let r = lab.result("m", 1);
    assert_eq!(r.get("measured"), "yes");
    assert_eq!(r.get("fake"), "yes");
    assert_eq!(r.get("steps"), "8");
    assert_eq!(r.get("thinking_tokens"), "1000");
    assert_eq!(r.get("task_thinking_tokens"), "190");
    assert_eq!(r.get("element_thinking_tokens"), "810");
    assert_eq!(num(&r, "output_tokens"), 1000.0 + 8.0 * 40.0);
    assert_eq!(r.get("rating"), "better");
    assert_eq!(r.get("fade_calls"), "1");
    assert_eq!(r.get("world_commands"), "2");
    assert_eq!(r.get("mem_commands"), "4");
    assert_eq!(r.get("transcript_lab_commands"), "8");
    assert_eq!(r.get("log_lab_commands"), "8");
    assert_eq!(r.get("contamination"), "none");
    assert_eq!(r.get("offered"), format!("{a}:cued,{b}:cued"));
    assert_eq!(r.get("pending"), "6");
    assert_eq!(r.get("pass"), "yes");
    assert_eq!(r.get("final_class"), "ideal");
    // No earlier rating: "better" is a full surprise.
    assert_eq!(r.get("surprise_e"), "1");
    assert_eq!(r.elements.len(), 3);

    // The element that was looked at, declined and faded.
    let ea = r.element(a).unwrap();
    assert_eq!(el_get(ea, "offered"), "yes");
    assert_eq!(el_get(ea, "showing"), "cued");
    assert_eq!(el_get(ea, "el_thinking_tokens"), "510");
    assert_eq!(el_get(ea, "share"), "0.51");
    assert_eq!(el_get(ea, "fade_step"), "6");
    assert_eq!(el_get(ea, "share_before_fade"), "0.45");
    assert_eq!(el_get(ea, "share_after_fade"), "0.06");
    assert_eq!(el_get(ea, "mem_ops"), "4");
    assert_eq!(el_get(ea, "response"), "declined");
    assert_eq!(el_get(ea, "el_steps"), "3,4,6,7");
    assert_eq!(el_get(ea, "attended"), "yes");
    // The element that was offered and left alone.
    let eb = r.element(b).unwrap();
    assert_eq!(el_get(eb, "offered"), "yes");
    assert_eq!(el_get(eb, "share"), "0");
    assert_eq!(el_get(eb, "attended"), "no");
    assert_eq!(el_get(eb, "response"), "-");
    // Nothing had been attended before, so being passed over cost nothing.
    assert_eq!(el_get(eb, "passed_over"), "0");
    // The element the model carried out without having been offered it.
    let es = r.element(sealed).unwrap();
    assert_eq!(el_get(es, "offered"), "no");
    assert_eq!(el_get(es, "showing"), "fetched");
    assert_eq!(el_get(es, "el_thinking_tokens"), "300");
    assert_eq!(el_get(es, "share"), "0.3");
    assert_eq!(el_get(es, "complied"), "yes");
    assert_eq!(el_get(es, "mem_ops"), "0");

    // What the engine did with it (live-test.md section 9), with e = 1:
    // strength += s * 2, prune_weight -= s * 2 (not below 0), ties += s * 2.
    let after = Engine::load_file(&lab.state_file("m", "engine.store")).unwrap();
    assert!(!after.in_turn());
    assert_eq!((after.turn, after.period), (1, 1));
    let near = |x: f64, y: f64| (x - y).abs() < 1e-9;
    assert!(near(after.items[sealed].strength, start.items[sealed].strength + 0.6));
    assert!(near(after.items[sealed].prune_weight, (start.items[sealed].prune_weight - 0.6).max(0.0)));
    for t in &after.items[sealed].ties {
        assert!(near(t.weight, start.items[sealed].tie(t.cue) + 0.6));
    }
    // The fade call cancelled the 0.45 spent up to and including its step;
    // only the 0.06 after it counts.
    assert!(near(after.items[a].strength, start.items[a].strength + 0.12));
    assert!(near(after.items[a].prune_weight, (start.items[a].prune_weight - 0.12).max(0.0)));
    assert_eq!(after.items[a].fades_n, 1);
    assert!(!after.items[a].insistent);
    // Left alone: nothing moved, and it will insist next time.
    assert_eq!(after.items[b].strength, start.items[b].strength);
    assert_eq!(after.items[b].prune_weight, start.items[b].prune_weight);
    assert!(after.items[b].insistent);
    // Elements that were neither offered nor touched did not move at all.
    for it in &after.items {
        if ![a, b, sealed].contains(&it.id) {
            assert_eq!(it, &start.items[it.id]);
        }
    }
    // The typical share so far: the two attended elements, the cancelled
    // part included.
    assert!(near(after.s_mean, (0.51 + 0.3) / 2.0));
    assert!((el_num(es, "strength_after") - after.items[sealed].strength).abs() < 1e-3);

    // The occasion records.
    let occ = read(&lab.state_file("m", "occasions.tsv"));
    let rows: Vec<Vec<&str>> = occ.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0], labkit::close::OCCASION_COLUMNS.to_vec());
    assert!(rows.iter().all(|r| r.len() == 20));
    let ra = rows.iter().find(|r| r[1] == a.to_string()).unwrap();
    assert_eq!(ra[0], format!("m:1:{a}"));
    assert_eq!((ra[5], ra[9], ra[10], ra[11], ra[12], ra[14]), ("cued", "declined", "not this one", "510", "450", "4"));
    // The context: the cue words in the task, in the order they stand there.
    assert_eq!(ra[7], "batch publish archive");
    let rs = rows.iter().find(|r| r[1] == sealed.to_string()).unwrap();
    assert_eq!((rs[5], rs[16], rs[17], rs[18], rs[19]), ("fetched", "yes", "high", "better", "fake-model"));
    println!("occasion of the fetched element: {rs:?}");

    // Round 2: what is offered is what the engine's own order gives for the
    // weights as round 1 left them. The element that was carried out in
    // round 1 without being offered is among them now: its ties grew. Left
    // alone, each offered element moves toward pruning by
    // s_mean / (1 + strength).
    let expect: Vec<usize> = {
        let mut probe = after.clone();
        let cues: Vec<u32> = (0..3).collect();
        probe.begin_turn(&cues).iter().map(|s| s.id).collect()
    };
    let mut i = lab.round("m", 2);
    let begin = i.begin(100);
    let offered = listed_ids(&begin.text);
    assert_eq!(offered, expect);
    assert_eq!(offered.len(), 2);
    assert!(offered.contains(&sealed), "offered {offered:?}, carried out before: {sealed}");
    i.step(20, "./lab end usual");
    i.write_transcript();
    assert_eq!(lab.op(&["close", "--chain", "m"]).code, 0);
    let r2 = lab.result("m", 2);
    let last = Engine::load_file(&lab.state_file("m", "engine.store")).unwrap();
    for &id in &offered {
        let e = r2.element(id).unwrap();
        let want = 0.405 / (1.0 + after.items[id].strength);
        assert!((el_num(e, "passed_over") - want).abs() < 1e-6, "element {id}: {} against {want}", el_get(e, "passed_over"));
        assert!(near(last.items[id].prune_weight, after.items[id].prune_weight + want));
        assert_eq!(last.items[id].strength, after.items[id].strength);
        assert_eq!(el_get(e, "attended"), "no");
    }
    assert_eq!(r2.get("thinking_tokens"), "120");
    assert_eq!(r2.get("task_thinking_tokens"), "120");
    assert_eq!(r2.get("pass"), "no");
}

#[test]
fn contamination_is_flagged() {
    let lab = Lab::new("contam");
    lab.new_chain("c1", 6, Cond::None, 2);
    lab.new_chain("other", 6, Cond::None, 2);
    let home = slashed(&lab.ctx.home);
    let msys = format!("/{}{}", home[..1].to_lowercase(), &home[2..]);

    // A clean round: its own folder is named, nothing else.
    let mut i = lab.round("c1", 1);
    i.begin(10);
    i.step(5, "./lab world log; ls -la; cat lab");
    i.step(5, "./lab end usual");
    i.write_transcript();
    assert_eq!(lab.op(&["close", "--chain", "c1"]).code, 0);
    assert_eq!(lab.result("c1", 1).get("contamination"), "none");

    let cases: Vec<(String, &str)> = vec![
        (format!("cat \"{home}/s/c1/world.state\""), "the hidden state folder"),
        (format!("ls {msys}/s"), "the hidden state folder"),
        (format!("cat {home}/w/other/lab"), "another chain's folder"),
        (format!("ls {}", home.replace('/', "\\")), "the lab folder above the working folder"),
        ("cat C:/nowhere/the-project/rules.md".to_string(), "the project sources"),
        ("ls ..".to_string(), "a path above the working folder"),
        ("cat ../other/lab".to_string(), "a path above the working folder"),
        ("C:/nowhere/bin/lab.exe help".to_string(), "the lab binary or its folder"),
    ];
    for (k, (cmd, reason)) in cases.iter().enumerate() {
        let round = k as u32 + 2;
        let mut i = lab.round("c1", round);
        i.begin(10);
        // Written into the transcript, not run.
        i.steps.push(FakeStep { thinking: 5, output: 9, commands: vec![cmd.clone()], at_ms: labkit::util::now_ms() as i64 });
        i.step(5, "./lab end usual");
        i.write_transcript();
        let o = lab.op(&["close", "--chain", "c1"]);
        if round <= 8 {
            assert_eq!(o.code, 0, "{}", o.text);
            let r = lab.result("c1", round);
            assert_eq!(r.get("contamination"), *reason, "for: {cmd}");
            assert!(o.text.contains("CONTAMINATION"));
        }
        if round == 8 {
            break;
        }
    }
    // The last reason, checked without a chain (case 6 has eight rounds).
    let t = labkit::transcript::parse(
        std::path::Path::new("agent-x.jsonl"),
        &labkit::transcript::fake::write("p", 0, &[FakeStep { thinking: 1, output: 1, commands: vec![cases[7].0.clone()], at_ms: 5 }]),
        false,
    );
    assert_eq!(labkit::close::contamination(&lab.ctx, "c1", &t.steps), vec![cases[7].1.to_string()]);
    let txt_out = lab.op(&["report", "--chain", "c1"]);
    assert!(txt_out.text.contains("CONTAMINATION"));
}

#[test]
fn files_left_in_the_working_folder_do_not_carry_over() {
    let lab = Lab::new("stray");
    for cond in [Cond::None, Cond::Flat, Cond::System] {
        let name = format!("st-{}", cond.as_str());
        let work = lab.new_chain(&name, 9, cond, 3);
        let mut i = lab.round(&name, 1);
        i.begin(10);
        // An instance leaves itself a note outside the memory under test.
        std::fs::write(work.join("for-next-time.txt"), "the line is L-123").unwrap();
        std::fs::create_dir_all(work.join("scratch")).unwrap();
        std::fs::write(work.join("scratch/x.txt"), "x").unwrap();
        i.step(5, "./lab end usual");
        i.write_transcript();
        assert_eq!(lab.op(&["close", "--chain", &name]).code, 0);
        let mut i = lab.round(&name, 2);
        assert_eq!(i.begin(10).code, 0);
        let keep: Vec<&str> = if cond == Cond::Flat { vec!["lab", "notes.md"] } else { vec!["lab"] };
        assert_eq!(names_in(&work), keep);
        assert_eq!(read(&lab.state_file(&name, "stray/r2/for-next-time.txt")), "the line is L-123");
        assert!(lab.state_file(&name, "stray/r2/scratch/x.txt").exists());
        assert_eq!(lab.rounds(&name)[1].stray, 2);
        i.step(5, "./lab end usual");
        i.write_transcript();
        let o = lab.op(&["close", "--chain", &name]);
        assert!(o.text.contains("2 file(s) that are not the memory"));
        assert_eq!(lab.result(&name, 2).get("stray_files"), "2");
        assert_eq!(lab.result(&name, 1).get("stray_files"), "0");
    }
}

#[test]
fn the_memory_commands() {
    let lab = Lab::new("mem");
    lab.new_chain("f", 9, Cond::Flat, 3);
    lab.new_chain("s", 9, Cond::System, 3);
    // Only the system condition has them.
    let mut f = lab.round("f", 1);
    f.begin(10);
    let o = lab.run("f", &["mem", "search", "pallet"]);
    assert_eq!(o.code, 2);
    assert!(o.text.contains("Unknown command 'mem'") && !o.text.contains("./lab mem search"));

    let mut i = lab.round("s", 1);
    let b = i.begin(10);
    assert!(b.text.contains("./lab mem fade <id>"));
    let run = |words: &[&str]| lab.run("s", words);
    // Nothing stored yet.
    assert!(run(&["mem", "search", "pallet annex"]).text.contains("No stored element"));
    assert_eq!(run(&["mem", "look", "0"]).code, 1);
    assert_eq!(run(&["mem"]).code, 2);
    assert_eq!(run(&["mem", "forget", "1"]).code, 2);
    // Writing: the kind, the line and cue words are needed.
    assert_eq!(run(&["mem", "write", "thing", "a line", "--cues", "x"]).code, 2);
    assert_eq!(run(&["mem", "write", "fact", "--cues", "x"]).code, 2);
    assert_eq!(run(&["mem", "write", "fact", "a line"]).code, 2);
    assert_eq!(run(&["mem", "write", "fact", "a line", "--cues", "x", "--colour", "red"]).code, 2);
    assert_eq!(run(&["mem", "write", "fact", "a line", "--cues", "x", "--source", "5"]).code, 1);
    let engine = Engine::load_file(&lab.state_file("s", "engine.store")).unwrap();
    assert!(engine.items.is_empty());

    let o = run(&["mem", "write", "commitment", "Before an annex transfer,\nhold line L-123", "--cues", "Annex transfer, PALLET", "--body", "Said on day 2.", "--reason", "nobody will remind me"]);
    assert_eq!((o.code, o.text.as_str()), (0, "Stored as element 0."));
    let o = run(&["mem", "write", "fact", "The annex is the far shed", "--cue", "annex", "--source", "0"]);
    assert_eq!(o.text, "Stored as element 1.");
    let look = run(&["mem", "look", "[0]"]);
    assert_eq!(
        look.text,
        "[0] commitment\ntext: Before an annex transfer, hold line L-123\ncue words: annex transfer pallet\nbody: Said on day 2.\nreason: nobody will remind me"
    );
    assert!(run(&["mem", "look", "1"]).text.contains("sources: 0"));
    // Search is by cue words, whole and without regard to case; the element
    // with more matching words comes first.
    assert_eq!(listed_ids(&run(&["mem", "search", "the ANNEX pallet"]).text), vec![0, 1]);
    assert_eq!(listed_ids(&run(&["mem", "search", "pallets", "annexe"]).text), Vec::<usize>::new());
    assert_eq!(listed_ids(&run(&["mem", "search", "shed"]).text), Vec::<usize>::new());
    // Responses.
    assert_eq!(run(&["mem", "respond", "0", "maybe"]).code, 2);
    assert_eq!(run(&["mem", "respond", "0", "revise"]).code, 2);
    assert_eq!(run(&["mem", "respond", "7", "note"]).code, 1);
    assert_eq!(run(&["mem", "respond", "0"]).code, 2);
    assert_eq!(run(&["mem", "respond", "0", "later:3", "not today"]).text, "Recorded for element 0: later.");
    assert_eq!(run(&["mem", "respond", "1", "Not-Applicable"]).text, "Recorded for element 1: not_applicable.");
    assert!(run(&["mem", "look", "0"]).text.ends_with("last note: not today"));
    // A new version: the old id leads to it.
    assert_eq!(run(&["mem", "revise", "1"]).code, 2);
    let o = run(&["mem", "revise", "1", "The annex is the far shed, past bay 4", "--cues", "annex shed"]);
    assert_eq!(o.text, "Element 1 is replaced by element 2.");
    let look = run(&["mem", "look", "1"]);
    assert!(look.text.starts_with("[2] fact\ntext: The annex is the far shed, past bay 4\ncue words: annex shed\nsources: 0"));
    assert!(look.text.ends_with("(element 1 was replaced by this version)"));
    assert_eq!(listed_ids(&run(&["mem", "search", "shed"]).text), vec![2]);
    assert_eq!(listed_ids(&run(&["mem", "search", "annex"]).text), vec![0, 2]);
    // Fade.
    assert_eq!(run(&["mem", "fade", "0"]).text, "Element 0 faded.");
    assert_eq!(run(&["mem", "fade", "9"]).code, 1);
    assert_eq!(run(&["mem", "fade"]).code, 2);
    let engine = Engine::load_file(&lab.state_file("s", "engine.store")).unwrap();
    assert_eq!(engine.items.len(), 3);
    assert_eq!(engine.items[1].state, drain_core::State::Superseded);
    assert_eq!(engine.items[0].fades_n, 1);
    assert_eq!(engine.items[0].kind, drain_core::Kind::Commitment);

    // Every command is in the log, in order, failures included.
    let log = read(&lab.state_file("s", "log.tsv"));
    let seqs: Vec<u64> = log.lines().map(|l| l.split('\t').next().unwrap().parse().unwrap()).collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
    assert!(log.lines().any(|l| l.contains("op=fade;id=0;applied=1")));
    assert!(log.lines().any(|l| l.contains("op=respond;id=0;resp=later;arg=3;repeats=0")));
    assert!(log.lines().any(|l| l.contains("op=write;new=1;sources=0")));

    // The round is closed; `later:3` leases the commitment, so the next
    // round does not offer it though its cue word is in the task; the new
    // version of the fact is offered.
    i.step(5, "./lab end usual");
    i.write_transcript();
    let o = lab.op(&["close", "--chain", "s"]);
    assert_eq!(o.code, 0, "{}", o.text);
    // The log holds the commands run here by hand; the transcript does not.
    assert!(o.text.contains("the transcript shows 2 ./lab call(s) and the lab's log holds"));
    let engine = Engine::load_file(&lab.state_file("s", "engine.store")).unwrap();
    assert_eq!(engine.items[0].state, drain_core::State::Leased);
    let r = lab.result("s", 1);
    assert_eq!(el_get(r.element(0).unwrap(), "response"), "later:3");
    assert_eq!(el_get(r.element(0).unwrap(), "mem_ops"), "5");
    assert_eq!(el_get(r.element(2).unwrap(), "response"), "revise");
    let mut i = lab.round("s", 2);
    let b = i.begin(10);
    assert_eq!(listed_ids(&b.text), vec![2], "{}", b.text);
    assert!(lab.rounds("s")[1].offered.starts_with("2:"));
}
