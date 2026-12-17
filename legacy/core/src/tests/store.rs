// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Versions (section 3 with R10), the plain-text save and load of the whole
//! store, and the bounds that hold however the engine is driven.

use super::*;

// ------------------------------------------------------------------ versions

#[test]
fn a_new_version_inherits_the_weights_and_starts_its_own_evidence() {
    let mut e = eng();
    let a = procedure(&mut e);
    e.set_prune_weight(a, 0.6);
    e.end_turn(&[cued(a, 0.2).respond(FOLLOWED)]);
    e.close_period(Some(-1));
    {
        let it = &mut e.items[a];
        it.flagged = true;
        it.insistent = true;
        it.unanswered = 2;
        it.miss_run = 1;
        it.form = Form::Gist;
        it.salience = 1;
    }
    let old = e.items[a].clone();
    assert!(close(old.strength, 1.4) && close(old.prune_weight, 0.2) && old.v_against == 1);
    let b = e.revise(a, None).unwrap();
    assert_eq!((b, e.current(a), e.current(b)), (1, b, b));
    let (o, n) = (&e.items[a], &e.items[b]);
    assert_eq!((o.state, o.next, o.prev), (State::Superseded, Some(b), None), "the old version is kept, superseded");
    assert_eq!((n.id, n.state, n.prev, n.next, n.kind, n.topic), (b, State::Active, Some(a), None, old.kind, old.topic));
    assert_eq!((n.strength, n.prune_weight, n.period_base, &n.ties, n.away, n.gain), (old.strength, old.prune_weight, old.period_base, &old.ties, old.away, old.gain));
    assert_eq!((n.form, n.salience, n.created, n.last_attended, n.checked_weight), (Form::Gist, 1, old.created, old.last_attended, old.checked_weight));
    assert_eq!((n.flagged, n.insistent), (true, true), "inherited");
    assert_eq!((n.v_for, n.v_against, n.unanswered, n.miss_run), (0, 0, 0, 0), "its own evidence starts at nothing");
    assert_eq!((o.v_against, o.strength), (1, old.strength), "the old version keeps what it had");
}

#[test]
fn revising_goes_to_the_newest_version_and_only_a_live_element_can_be_revised() {
    let mut e = eng();
    let a = fact(&mut e);
    let b = e.revise(a, None).unwrap();
    let c = e.revise(a, None).unwrap();
    assert_eq!((e.items[c].prev, e.items[b].next, e.current(a)), (Some(b), Some(c), c));
    assert_eq!((e.items[a].state, e.items[b].state, e.items[c].state), (State::Superseded, State::Superseded, State::Active));
    e.items[c].state = State::Resolved;
    let before = e.clone();
    assert_eq!(e.revise(a, None), None);
    assert_eq!(e.revise(77, None), None, "an element that does not exist");
    assert_eq!(e, before);
}

#[test]
fn a_revision_of_a_leased_or_standing_element_is_active() {
    let mut e = eng();
    let a = fact(&mut e);
    e.end_turn(&[cued(a, 0.0).respond(Response::Later { periods: Some(9), cue: Some(4) })]);
    let b = e.revise(a, None).unwrap();
    assert_eq!((e.items[b].state, e.items[b].lease_until, e.items[b].lease_cue), (State::Active, 0, None));
}

#[test]
fn the_attention_of_the_period_given_to_the_old_version_counts_for_the_new_one() {
    let mut e = eng();
    let a = procedure(&mut e);
    e.end_turn(&[cued(a, 0.3).respond(FOLLOWED)]);
    let b = e.revise(a, None).unwrap();
    e.close_period(Some(1));
    assert!(close(e.items[b].strength, 1.6) && close(e.items[b].tie(C), 1.6) && e.items[b].v_for == 1);
    assert_eq!((e.items[a].strength, e.items[a].tie(C), e.items[a].v_for), (1.0, 1.0, 0), "not for both");
}

#[test]
fn an_occasion_handed_over_for_the_old_version_goes_to_the_new_one_which_is_not_shown_twice() {
    let mut e = eng();
    let a = procedure(&mut e);
    age(&mut e);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![a]);
    let b = e.revise(a, None).unwrap();
    assert!(e.peek_order(&[C]).is_empty(), "the new version counts as shown in the turn it is made");
    let o = e.occasion(b);
    assert_eq!((o.showing, o.cues.clone()), (Showing::Cued, vec![C]), "it came up as the version it replaced did");
    let r = e.end_turn(&[cued(a, 0.3)]);
    assert_eq!((r.scored.len(), r.scored[0].id), (1, b));
    assert!(r.unscored.is_empty());
    e.close_period(Some(0));
    assert!(close(e.items[b].strength, 1.3) && e.items[a].strength == 1.0);
    assert_eq!(ids(&e.begin_turn(&[C])), vec![b], "and the old version is never offered again");
    assert_eq!(e.items[a].shown_n, 1);
}

#[test]
fn a_revision_may_replace_the_cues_and_keeps_the_tie_to_a_cue_it_keeps() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, None, &[1, 2]);
    e.set_tie(a, 1, 1.7);
    e.end_turn(&[Occasion::fetched(a, &[5], 0.4)]);
    e.close_period(Some(0));
    assert!(close(e.items[a].tie(5), 0.4));
    let b = e.revise(a, Some(&[1, 3, 5, 3])).unwrap();
    let n = &e.items[b];
    assert_eq!(n.ties.len(), 3);
    assert!(n.tie(1) == 1.7 && n.tie(3) == 1.0 && n.tie(2) == 0.0);
    assert_eq!(n.tie(5), 1.0, "an acquired tie below T0 that becomes an own cue is raised to T0");
    assert!(n.ties.iter().all(|t| t.own), "each is now one of its own cues");
    assert!(e.peek_order(&[2]).is_empty());
    assert_eq!(e.items[a].ties.len(), 3, "the old version is kept as it was");
}

#[test]
fn the_fade_tool_does_nothing_to_a_superseded_version() {
    let mut e = rounds();
    let a = procedure(&mut e);
    round(&mut e, &[C], &[cued(a, 0.3)], 0);
    let b = e.revise(a, None).unwrap();
    e.begin_turn(&[C]);
    let before = e.clone();
    assert!(!e.mem_fade(a).applied);
    assert_eq!(e, before);
    let log = e.mem_fade(e.current(a));
    assert!(log.applied && close(log.gain, 0.3) && close(e.items[b].strength, 1.0), "the window was inherited");
}

// ------------------------------------------------------------- save and load

/// A small generator, so the driving below is the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
}

const KINDS: [Kind; 4] = [Kind::Fact, Kind::Commitment, Kind::Procedure, Kind::Caution];

fn random_cues(rng: &mut Rng) -> Vec<u32> {
    (1..=4).filter(|_| rng.chance(0.4)).collect()
}

/// Opens a round and does what a model might do inside it.
fn open_round(e: &mut Engine, rng: &mut Rng) -> Vec<Shown> {
    if e.items.iter().filter(|it| it.live()).count() < 14 && rng.chance(0.3) {
        let topic = if rng.chance(0.7) { Some(rng.below(3) as u32) } else { None };
        let mut cues = random_cues(rng);
        cues.push(1 + rng.below(4) as u32);
        let id = e.add_item(KINDS[rng.below(4)], topic, &cues);
        if rng.chance(0.3) {
            e.set_time_cue(id, e.period + rng.below(4) as u32);
        }
    }
    let cues = random_cues(rng);
    let shown = e.begin_turn(&cues);
    if rng.chance(0.3) {
        e.add_context(1 + rng.below(5) as u32);
    }
    if !e.items.is_empty() && rng.chance(0.25) {
        e.mem_fade(rng.below(e.items.len()));
    }
    if !e.items.is_empty() && rng.chance(0.05) {
        let cues = random_cues(rng);
        let id = rng.below(e.items.len());
        e.revise(id, if rng.chance(0.5) { Some(&cues) } else { None });
    }
    shown
}

/// Ends the round with random measurements, closes the period when it is
/// due, and sometimes runs an idle pass.
fn end_round(e: &mut Engine, rng: &mut Rng, shown: &[Shown]) {
    let mut occs = Vec::new();
    for s in shown {
        if rng.chance(0.7) {
            let share = if rng.chance(0.2) { rng.unit() * 0.4 } else { 0.0 };
            let mut o = Occasion::of(s, 0.0).split(share, if rng.chance(0.1) { rng.unit() * 0.3 } else { 0.0 });
            if rng.chance(0.5) {
                o = o.respond(RESPONSES[rng.below(RESPONSES.len())]);
            }
            o = o.complied([Complied::Yes, Complied::No, Complied::Unknown][rng.below(3)]).repeating(rng.chance(0.2));
            occs.push(o);
        }
    }
    if !e.items.is_empty() && rng.chance(0.15) {
        let id = rng.below(e.items.len());
        occs.push(e.occasion(id).share(rng.unit() * 0.2));
    }
    let rep = e.end_turn(&occs);
    if rep.period_due {
        let rating = [Some(-1), Some(0), Some(1), None][rng.below(4)];
        e.close_period(rating);
        if rng.chance(0.5) {
            e.idle_pass(|_, _| match rng.below(12) {
                0 => IdleOutcome::Attended(rng.unit() * 0.3),
                1 => IdleOutcome::Standing,
                _ => IdleOutcome::Nothing,
            });
        }
    }
}

fn drive(e: &mut Engine, rng: &mut Rng, n: usize) {
    for _ in 0..n {
        let shown = open_round(e, rng);
        end_round(e, rng, &shown);
    }
}

/// An engine with a busy history: pass-overs past the threshold, so that
/// forms, traces and regrets all occur.
fn busy(seed: u64, n_period: u32, n: usize) -> (Engine, Rng) {
    let mut e = Engine::new(Params { n_period, trace_life: 6, h_start: 0.6, gamma: 0.3, k_prompt: 3, ..Params::default() });
    let mut rng = Rng(seed);
    drive(&mut e, &mut rng, n);
    (e, rng)
}

#[test]
fn the_random_driving_used_below_reaches_every_part_of_the_store() {
    let (e, _) = busy(7, 3, 400);
    let any = |f: &dyn Fn(&Item) -> bool| e.items.iter().any(|it| f(it));
    assert!(e.items.len() >= 20 && e.rated_n > 0 && e.s_n > 0);
    assert!(any(&|it| it.state == State::Pruned) && any(&|it| it.state == State::Superseded));
    assert!(any(&|it| it.state == State::Resolved) && any(&|it| it.form != Form::Full));
    assert!(any(&|it| it.away.n > 0) && any(&|it| it.gain.n > 0) && any(&|it| it.fades_n > 0));
    assert!(any(&|it| it.ties.iter().any(|t| !t.own)) && any(&|it| it.salience > 0 || it.cooled_n > 0));
    assert!(e.regrets + e.unmissed > 0, "traces came and went");
}

#[test]
fn a_saved_store_loads_to_an_engine_equal_in_every_field_at_any_moment() {
    for seed in [1, 2, 3] {
        let (mut e, mut rng) = busy(seed, 3, 150);
        for _ in 0..60 {
            // Between rounds.
            let text = e.save();
            let back = Engine::load(&text).expect("a store this engine wrote");
            assert_eq!(back, e);
            assert_eq!(back.save(), text, "and saving it again gives the same text");
            // Inside a round: elements shown, a context, perhaps a fade call
            // made and a version written.
            let shown = open_round(&mut e, &mut rng);
            let text = e.save();
            let back = Engine::load(&text).expect("a store saved inside a round");
            assert_eq!(back, e);
            assert_eq!((back.in_turn(), &back.shown, &back.context), (true, &shown, &e.context));
            assert_eq!(back.save(), text);
            end_round(&mut e, &mut rng, &shown);
        }
    }
}

#[test]
fn a_loaded_engine_goes_on_exactly_as_the_one_that_was_saved() {
    let (mut e, _) = busy(11, 1, 200);
    let shown = open_round(&mut e, &mut Rng(5));
    let mut back = Engine::load(&e.save()).unwrap();
    let (mut r1, mut r2) = (Rng(99), Rng(99));
    end_round(&mut e, &mut r1, &shown);
    end_round(&mut back, &mut r2, &shown);
    drive(&mut e, &mut r1, 200);
    drive(&mut back, &mut r2, 200);
    assert_eq!(back, e);
    assert_eq!(back.save(), e.save());
}

#[test]
fn every_number_is_written_so_that_it_reads_back_to_the_same_bits() {
    let mut e = eng();
    let a = e.add_item(Kind::Fact, Some(u32::MAX), &[C, u32::MAX]);
    let awkward = [0.1 + 0.2, 1e-300, f64::MAX, 1.0 / 3.0, f64::MIN_POSITIVE / 4.0, -0.0, 123456789.123456789, 5e-324];
    e.items[a].strength = awkward[0];
    e.items[a].prune_weight = awkward[1];
    e.items[a].ties[0].weight = awkward[2];
    e.s_mean = awkward[3];
    e.h = awkward[4];
    e.items[a].period_base = awkward[5];
    e.items[a].away = Avg { avg: awkward[6], n: u32::MAX };
    e.items[a].ties[1].gain.avg = awkward[7];
    e.turn = u64::MAX;
    e.items[a].rest_until = u64::MAX - 1;
    e.p.sal_up = 0.1 + 0.7;
    let back = Engine::load(&e.save()).unwrap();
    let it = &back.items[a];
    let got = [it.strength, it.prune_weight, it.ties[0].weight, back.s_mean, back.h, it.period_base, it.away.avg, it.ties[1].gain.avg];
    for (g, w) in got.iter().zip(&awkward) {
        assert_eq!(g.to_bits(), w.to_bits(), "{w:?}");
    }
    assert_eq!(back, e);
}

#[test]
fn a_store_goes_to_a_file_and_back() {
    let (e, _) = busy(21, 1, 120);
    let dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let path = dir.join(format!("drain-core-store-test-{}.txt", std::process::id()));
    e.save_file(&path).unwrap();
    let mut tmp = path.clone().into_os_string();
    tmp.push(".tmp");
    assert!(!std::path::Path::new(&tmp).exists(), "the temporary file was renamed over the store");
    // Saving over an existing store replaces it.
    e.save_file(&path).unwrap();
    let back = Engine::load_file(&path);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(back.unwrap(), e);
    assert_eq!(text, e.save());
    assert!(Engine::load_file(&path).is_err(), "no file: an error, not an empty store");
}

#[test]
fn the_store_is_plain_text_with_one_section_per_element() {
    let mut e = eng();
    let a = procedure(&mut e);
    e.end_turn(&[cued(a, 0.25)]);
    let text = e.save();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("drain-core store 2"));
    assert_eq!(lines.next(), Some("[params]"));
    for want in ["n_period=10", "[engine]", "items=1", "turn=1", "period_rounds=1", "s_mean=0.0", "[item 0]", "kind=procedure", "strength=1.0", "p_s=0.25", "p_m=0.25", "topic=-", "ties=1:1.0:1:0.0:0"] {
        assert!(text.lines().any(|l| l == want), "no line '{want}'");
    }
    assert!(text.is_ascii() && text.ends_with('\n'));
}

#[test]
fn a_load_refuses_text_that_is_not_a_whole_store_of_this_engine() {
    let (e, _) = busy(31, 2, 40);
    let text = e.save();
    assert!(Engine::load(&text).is_ok());
    let err = |t: String| Engine::load(&t).expect_err("refused");

    assert!(err(String::new()).contains("empty"));
    assert!(err(text.replacen("drain-core store 2", "drain-core store 1", 1)).contains("not a store"));
    assert!(err("{\"items\": []}".to_string()).contains("not a store"));

    let without = |key: &str| {
        let mut done = false;
        text.lines()
            .filter(|l| {
                let hit = !done && l.starts_with(key);
                done |= hit;
                !hit
            })
            .map(|l| format!("{l}\n"))
            .collect::<String>()
    };
    assert!(err(without("s_mean=")).contains("'s_mean' is missing"));
    assert!(err(without("t0=")).contains("'t0' is missing"));
    assert!(err(without("period_base=")).contains("'period_base' is missing"));

    assert!(err(text.replacen("[engine]\n", "[engine]\nbogus=1\n", 1)).contains("unknown key 'bogus'"));
    assert!(err(text.replacen("[item 0]\n", "[item 0]\ndepth=considered\n", 1)).contains("unknown key 'depth'"));
    assert!(err(text.replacen("[params]\n", "[params]\ng_considered=0.5\n", 1)).contains("unknown key"));
    assert!(err(text.replacen("[engine]\n", "[engine]\nturn=3\n", 1)).contains("'turn' is given twice"));

    let n = e.items.len();
    assert!(err(text.replacen(&format!("items={n}\n"), &format!("items={}\n", n + 1), 1)).contains("items"));
    assert!(err(text.replacen("[item 1]", "[item 7]", 1)).contains("expected [item 1]"));
    assert!(err(text.replacen("kind=", "kind=fish", 1)).contains("not a value for 'kind'"));
    assert!(err(text.replacen("strength=", "strength=x", 1)).contains("not a value for 'strength'"));
    assert!(err(text.replacen("[engine]\n", "", 1)).contains("[params] and [engine]"));
    assert!(err(format!("{text}loose words\n")).contains("neither a section nor key=value"));
    // Half a file: the run that wrote it died.
    let half = &text[..text.len() / 2];
    assert!(Engine::load(half).is_err());
}

// -------------------------------------------------------------------- bounds

#[test]
fn however_the_engine_is_driven_its_quantities_stay_inside_their_bounds() {
    for (seed, n_period) in [(41, 1), (42, 3), (43, 10)] {
        let mut e = Engine::new(Params { n_period, trace_life: 6, h_start: 0.6, gamma: 0.3, k_prompt: 3, ..Params::default() });
        let mut rng = Rng(seed);
        let mut forms: Vec<Form> = Vec::new();
        let mut gone: Vec<bool> = Vec::new();
        for round in 0..500 {
            let shown = open_round(&mut e, &mut rng);
            assert!(shown.len() <= e.p.k_prompt);
            end_round(&mut e, &mut rng, &shown);
            let at = format!("seed {seed}, round {round}");
            assert!(e.h >= e.p.h_min && e.h <= e.p.h_max, "{at}");
            assert!((0.0..=1.0).contains(&e.s_mean) && (0.0..=1.0).contains(&e.last_q) && (0.0..=1.0).contains(&e.last_e), "{at}");
            for it in &e.items {
                let at = format!("{at}, item {}", it.id);
                assert!(it.prune_weight >= 0.0 && it.prune_weight.is_finite(), "{at}");
                assert!(it.strength >= 0.0 && it.strength.is_finite(), "{at}");
                assert!(it.period_share() >= 0.0, "{at}");
                for t in &it.ties {
                    assert!(t.weight >= if t.own { e.p.t0 } else { 0.0 }, "{at}: tie to {}", t.cue);
                    assert!(t.gain.n <= e.p.x && t.gain.avg >= 0.0, "{at}");
                }
                assert!(it.away.n <= e.p.x && it.gain.n <= e.p.x && it.away.avg >= 0.0 && it.gain.avg >= 0.0, "{at}");
                // Only live elements cool off: one that a response just took out
                // of the live set keeps its count.
                assert!((it.unanswered < e.p.r_max || !it.live()) && it.miss_run <= it.unanswered && it.salience <= 2, "{at}");
                assert_eq!(it.state == State::Superseded, it.next.is_some(), "{at}");
                if let Some(n) = it.next {
                    assert_eq!(e.items[n].prev, Some(it.id), "{at}");
                }
                assert!(it.trace_until.is_none() || it.state == State::Pruned, "{at}");
                // Lost detail never comes back, and an element that was
                // resolved or superseded stays so.
                match forms.get(it.id) {
                    Some(&f) => {
                        assert!(it.form >= f, "{at}");
                        assert!(!gone[it.id] || matches!(it.state, State::Resolved | State::Superseded), "{at}");
                    }
                    None => {
                        forms.push(it.form);
                        gone.push(false);
                    }
                }
                forms[it.id] = it.form;
                gone[it.id] = matches!(it.state, State::Resolved | State::Superseded);
            }
        }
    }
}

#[test]
fn a_fade_call_never_leaves_an_element_stronger_or_further_from_pruning_than_it_found_it() {
    let (mut e, mut rng) = busy(51, 2, 100);
    for _ in 0..400 {
        let shown = open_round(&mut e, &mut rng);
        for id in 0..e.items.len() {
            if rng.chance(0.2) {
                let before = e.items[id].clone();
                let others = e.clone();
                let log = e.mem_fade(id);
                let it = &e.items[id];
                assert!(it.strength <= before.strength && it.prune_weight >= before.prune_weight);
                for (t, b) in it.ties.iter().zip(&before.ties) {
                    assert!(t.weight <= b.weight);
                    assert!(e.context.contains(&t.cue) || t == b, "a tie outside the context is untouched");
                }
                assert_eq!(log.applied, before.live());
                let mut want = others;
                want.items[id] = it.clone();
                assert_eq!(e, want, "and nothing else in the store moved");
            }
        }
        end_round(&mut e, &mut rng, &shown);
    }
}
