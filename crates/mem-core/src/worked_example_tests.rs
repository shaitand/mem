// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The worked example of SPEC.md section 29, replayed through the engine
//! and checked figure by figure. The nearness values and the thinking
//! tokens are the inputs the section gives; everything else must follow
//! from the rules.

use crate::Env;
use crate::responses::ResponseInput;
use crate::rows;
use crate::sequence::{CallRef, Engine, OpenTurn};
use crate::testkit::TestWords;
use crate::triggers::TriggerInput;
use crate::versions::WriteInput;
use mem_store_mem::MemStore;
use mem_types::{
    AttentionReport, BeforeWindow, BuiltinMethod, Calibration, ComponentId, Config, ElementId,
    ElementKind, ElementNode, EmbedUse, IdKind, MeaningComponent, MeaningFailure, MeaningVector,
    MovingAverage, NodeId, PRUNING_NODE, Rating, ReportStep, ReportSubject, Response, RoundNo,
    SessionId, ShowingKind, Store, TriggerSpec, TriggerType, TurnNo, UNIT_TOKENS,
};
use std::collections::BTreeMap;

const BY: &str = "scripted";
const DIMS: usize = 16;

// What each text stands for. The first rule whose words a text holds names
// it; inputs come first, because the input of round 22 quotes the fact.
const I21: usize = 0;
const I22: usize = 1;
const I30: usize = 2;
const OTHER: usize = 3;
const ACTION: usize = 4;
const P1: usize = 5;
const P2: usize = 6;
const F1: usize = 7;
const RULES: [(&str, usize); 8] = [
    ("publish batch 7", I21),
    ("publish batch 8", I22),
    ("send last night", I30),
    ("unrelated", OTHER),
    ("world", ACTION),
    ("direct upload", P1),
    ("staging queue", P2),
    ("manifest checksum", F1),
];

/// A meaning component whose nearness between any two texts is given by
/// the example, not computed.
struct Scripted {
    near: BTreeMap<(usize, usize), f64>,
}

impl Scripted {
    fn new() -> Self {
        let mut near = BTreeMap::new();
        for (a, b, value) in [
            (I21, P1, 0.8),
            (I21, P2, 0.7),
            (I21, F1, 0.4),
            (I22, P1, 0.7),
            (I22, P2, 0.7),
            (I22, F1, 0.8),
            (I22, I21, 1.0),
            (I30, P1, 0.7),
            (I30, P2, 0.6),
            (I30, F1, 0.3),
            (I30, I21, 0.8),
            (P1, P2, 0.8),
            (P1, F1, 0.2),
            (P2, F1, 0.2),
        ] {
            near.insert((a.min(b), a.max(b)), value);
        }
        Scripted { near }
    }

    fn index(vector: &MeaningVector) -> usize {
        vector.values.iter().position(|v| *v > 0.5).unwrap_or(DIMS)
    }
}

impl MeaningComponent for Scripted {
    fn id(&self) -> Option<ComponentId> {
        Some(ComponentId::from(BY))
    }
    fn dimensions(&self) -> usize {
        DIMS
    }
    fn embed(
        &self,
        texts: &[&str],
        _used_for: EmbedUse,
    ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
        Ok(texts
            .iter()
            .map(|text| {
                let lower = text.to_lowercase();
                let (_, index) = RULES.iter().find(|(words, _)| lower.contains(words))?;
                let mut values = vec![0.0f32; DIMS];
                values[*index] = 1.0;
                Some(MeaningVector {
                    by: ComponentId::from(BY),
                    values,
                })
            })
            .collect())
    }
    // The context of a point is its input text; the action text does not
    // move it in the example.
    fn combine(&self, parts: &[&MeaningVector]) -> Option<MeaningVector> {
        parts.first().map(|part| (*part).clone())
    }
    fn near(&self, _c: &Calibration, a: &MeaningVector, b: &MeaningVector) -> f64 {
        let (a, b) = (Self::index(a), Self::index(b));
        if a == b {
            return 1.0;
        }
        self.near.get(&(a.min(b), a.max(b))).copied().unwrap_or(0.0)
    }
}

struct Example {
    store: MemStore,
    config: Config,
    meaning: Scripted,
    words: TestWords,
}

struct Ids {
    p1: (ElementId, NodeId),
    p2: (ElementId, NodeId),
    f1: (ElementId, NodeId),
    k: NodeId,
}

fn near_to(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-9
}

macro_rules! assert_near {
    ($actual:expr, $expected:expr) => {
        let (actual, expected): (f64, f64) = ($actual, $expected);
        assert!(
            near_to(actual, expected),
            "{} is {actual}, and the example gives {expected}",
            stringify!($actual)
        );
    };
}

impl Example {
    fn new() -> Self {
        let example = Example {
            store: MemStore::new(),
            config: Config {
                n_round: 1,
                ..Config::default()
            },
            meaning: Scripted::new(),
            words: TestWords,
        };
        let mut txn = example.store.begin().unwrap();
        rows::init_store(txn.as_mut(), &example.config, Some(ComponentId::from(BY))).unwrap();
        txn.put_calibration(&Calibration {
            component: ComponentId::from(BY),
            c0: 0.0,
            c1: 1.0,
            ..Calibration::default()
        })
        .unwrap();
        txn.commit().unwrap();
        example
    }

    fn engine(&self) -> Engine<'_> {
        Engine::new(
            &self.store,
            Env {
                config: &self.config,
                meaning: &self.meaning,
                words: &self.words,
                windows_paths: false,
            },
        )
    }

    fn set_rounds_closed(&self, rounds: u64) {
        let mut txn = self.store.begin().unwrap();
        let mut wide = rows::store_wide(txn.as_ref(), &self.config).unwrap();
        wide.rounds_closed = rounds;
        txn.put_store_wide(&wide).unwrap();
        txn.commit().unwrap();
    }

    fn write(
        &self,
        kind: ElementKind,
        gist: &str,
        keyword: Option<&str>,
        prune: f64,
    ) -> (ElementId, NodeId) {
        let procedure = kind.is_procedure_like();
        let outcome = self
            .engine()
            .write(
                None,
                WriteInput {
                    kind,
                    gist: gist.to_owned(),
                    do_: procedure.then(|| "carry it out as written".to_owned()),
                    why: procedure.then(|| "it is how batches go up".to_owned()),
                    triggers: keyword
                        .iter()
                        .map(|pattern| TriggerInput {
                            kind: TriggerType::Keyword,
                            pattern: (*pattern).to_owned(),
                        })
                        .collect(),
                    prune_weight: Some(prune),
                    ..WriteInput::default()
                },
                &CallRef::default(),
            )
            .unwrap();
        (outcome.id, outcome.node)
    }

    /// The start of section 29: three elements written in round 10, shown
    /// as `recent` in rounds 11 to 13, and 20 turns and rounds behind.
    fn start(&self) -> Ids {
        self.set_rounds_closed(9);
        let p1 = self.write(
            ElementKind::Procedure,
            "publish by direct upload",
            Some("publish"),
            0.10,
        );
        let p2 = self.write(
            ElementKind::Procedure,
            "publish through the staging queue, then promote",
            Some("publish"),
            0.04,
        );
        let f1 = self.write(
            ElementKind::Fact,
            "the archive rejects a batch with no manifest checksum",
            None,
            0.06,
        );
        let mut txn = self.store.begin().unwrap();
        for (_, node) in [p1, p2, f1] {
            let mut row = txn.element_node(node).unwrap().unwrap();
            row.last_shown = Some(TurnNo(13));
            row.last_slow = Some(RoundNo(13));
            txn.put_element_node(&row).unwrap();
        }
        let k = txn
            .trigger_by_spec(&TriggerSpec::Keyword("publish".into()))
            .unwrap()
            .expect("the trigger K")
            .node;
        txn.commit().unwrap();
        self.set_rounds_closed(20);
        // Turn numbers and round numbers agree: the next turn is 21.
        while self.store.next_id(IdKind::Turn).unwrap() < 20 {}
        Ids { p1, p2, f1, k }
    }

    fn node(&self, node: NodeId) -> ElementNode {
        let txn = self.store.begin().unwrap();
        txn.element_node(node).unwrap().unwrap()
    }

    fn weight(&self, owner: NodeId, target: NodeId) -> Option<(f64, MovingAverage)> {
        let txn = self.store.begin().unwrap();
        txn.weight(owner, target)
            .unwrap()
            .map(|entry| (entry.weight, entry.average))
    }

    fn prune(&self, node: NodeId) -> f64 {
        self.weight(node, PRUNING_NODE).unwrap().0
    }

    fn strength(&self, node: NodeId) -> f64 {
        self.weight(node, node).unwrap().0
    }

    fn wide(&self) -> mem_types::StoreWide {
        let txn = self.store.begin().unwrap();
        rows::store_wide(txn.as_ref(), &self.config).unwrap()
    }
}

pub(super) fn report(session: &SessionId, amounts: &[i64]) -> AttentionReport {
    AttentionReport {
        subject: ReportSubject::Session(session.clone()),
        method: BuiltinMethod::ThinkingTokens.as_str().to_owned(),
        unit: UNIT_TOKENS.to_owned(),
        steps: amounts
            .iter()
            .enumerate()
            .map(|(at, amount)| ReportStep {
                number: at as u64 + 1,
                amount: *amount,
                calls: Vec::new(),
                text: None,
            })
            .collect(),
        total: amounts.iter().sum(),
    }
}

pub(super) fn response(response: Response, note: Option<&str>) -> ResponseInput {
    ResponseInput {
        response,
        note: note.map(str::to_owned),
        rounds: None,
        trigger: None,
        step: None,
        together: 1,
        call: None,
    }
}

fn average(avg: f64, n: u64) -> MovingAverage {
    MovingAverage {
        avg,
        n,
        passed: false,
    }
}

fn assert_average(actual: MovingAverage, expected: MovingAverage) {
    assert_eq!((actual.n, actual.passed), (expected.n, expected.passed));
    assert!(
        near_to(actual.avg, expected.avg),
        "an average is {} and the example gives {}",
        actual.avg,
        expected.avg
    );
}

/// Opens a turn, computes its prompt point and confirms it shown.
fn open(
    engine: &Engine<'_>,
    session: &SessionId,
    input: &str,
) -> (TurnNo, Vec<NodeId>, usize, Vec<String>) {
    let opened = engine
        .open_turn(
            session,
            &OpenTurn {
                input_text: input.to_owned(),
                first_reply: Some(1),
                prompt: true,
                ..OpenTurn::default()
            },
        )
        .unwrap();
    let point = engine.prompt_point(opened.turn).unwrap();
    engine.shown(point.outcome.point).unwrap();
    (
        opened.turn,
        point.outcome.offered,
        point.outcome.pending.len(),
        point.frames,
    )
}

/// The last step of every turn of the example: the action, then `mem rate
/// usual`, then the turn close, which closes the round with the held
/// rating.
fn finish(engine: &Engine<'_>, session: &SessionId, amounts: &[i64], method: &str) {
    engine.report(session, &report(session, amounts)).unwrap();
    let reply = amounts.len() as u64;
    let acted = engine
        .act(
            session,
            "world",
            &[("command".to_owned(), format!("submit --method {method}"))],
            &CallRef::reply(reply),
        )
        .unwrap();
    engine.shown(acted.point.outcome.point).unwrap();
    engine
        .command(session, "rate", &[], &CallRef::reply(reply))
        .unwrap();
    assert_eq!(engine.rate(session, Rating::Usual).unwrap(), None, "held");
    let closed = engine.close_turn(session, BTreeMap::new()).unwrap();
    let round = closed.round.expect("the round closes when the turn closes");
    assert_eq!(round.e, 0.0);
}

#[test]
fn r29_the_worked_example_follows_from_the_rules() {
    let example = Example::new();
    let ids = example.start();
    let engine = example.engine();
    let session = SessionId::from("s1");
    let (p1, p2, f1, k) = (ids.p1.1, ids.p2.1, ids.f1.1, ids.k);

    // ----- Start -----
    for (node, prune) in [(p1, 0.10), (p2, 0.04), (f1, 0.06)] {
        assert_near!(example.strength(node), 1.0);
        assert_near!(example.prune(node), prune);
        assert_near!(example.node(node).settle_base, prune);
        assert_eq!(example.node(node).recent_from, RoundNo(10));
    }
    assert_eq!(example.weight(p1, k).unwrap().0, 0.0);
    assert_eq!(example.weight(f1, k), None);

    // ----- Round 21: one procedure is attended -----
    let (turn, offered, pending, frames) =
        open(&engine, &session, "Publish batch 7 to the archive.");
    assert_eq!(turn, TurnNo(21));
    assert_eq!(offered, vec![p1, p2], "ring 0 by own trigger; P1 is nearer");
    assert_eq!(pending, 0, "F1 is below NEAR_CALL and is not called");
    assert!(
        frames.iter().any(|frame| frame.contains("mem rate")),
        "each turn is the last of its round, so the prompt carries the rating question"
    );
    {
        let txn = example.store.begin().unwrap();
        for occasion in txn.occasions_of_turn(turn).unwrap() {
            assert_eq!(occasion.showing.c, 1.0, "each call is full");
            assert_eq!(occasion.showing.ring, Some(0));
        }
    }
    engine.report(&session, &report(&session, &[600])).unwrap();
    let (_, point) = engine
        .respond(
            &session,
            ids.p1.0,
            &response(Response::Followed, None),
            &CallRef::reply(1),
        )
        .unwrap();
    engine.shown(point.outcome.point).unwrap();
    finish(&engine, &session, &[600, 1400], "direct-upload");

    let s1 = {
        let txn = example.store.begin().unwrap();
        let situations = txn.situations(None, 10).unwrap();
        assert_eq!(situations.len(), 1, "S1 is created at the close");
        assert_eq!(situations[0].created, RoundNo(21));
        situations[0].id
    };
    assert_near!(example.strength(p1), 1.30);
    assert_near!(example.prune(p1), -0.20);
    assert_near!(example.weight(p1, k).unwrap().0, 0.15);
    assert_near!(example.weight(p1, s1).unwrap().0, 0.15);
    assert_average(example.weight(p1, p1).unwrap().1, average(0.30, 1));
    assert_average(example.weight(p1, k).unwrap().1, average(0.15, 1));
    assert_average(example.weight(p1, s1).unwrap().1, average(0.15, 1));
    assert_average(
        example.weight(p1, PRUNING_NODE).unwrap().1,
        average(0.30, 1),
    );
    let row = example.node(p1);
    assert_near!(row.settle_base, -0.20);
    assert_eq!(
        (row.last_attended, row.recent_from),
        (Some(RoundNo(21)), RoundNo(21))
    );
    assert_eq!(
        row.before_window,
        Some(BeforeWindow {
            last_attended: None,
            recent_from: RoundNo(10),
            unseen: false,
        })
    );
    assert_eq!((row.unanswered, row.insistent), (0, false));
    assert_eq!(row.last_shown, Some(TurnNo(21)));
    // P2 was passed over on a full call, with `s_mean` still 0.
    let row = example.node(p2);
    assert_near!(example.prune(p2), 0.04);
    assert_near!(example.strength(p2), 1.0);
    assert_eq!((row.unanswered, row.insistent), (1, true));
    assert_near!(row.unanswered_c, 1.0);
    assert_near!(row.unanswered_top, 1.0);
    assert_eq!(row.miss_run, 0, "not a miss: its neighbour P1 was measured");
    assert_eq!((row.last_attended, row.recent_from), (None, RoundNo(10)));
    assert_eq!(example.weight(p2, s1), None);
    assert_eq!(example.node(f1).last_shown, Some(TurnNo(13)));
    let wide = example.wide();
    assert_near!(wide.s_mean, 0.30);
    assert_eq!((wide.s_count, wide.rounds_closed), (1, 21));

    // ----- Round 22: a correction, a fade call, the fact attended once -----
    let (turn, offered, pending, frames) = open(
        &engine,
        &session,
        "Publish batch 8. Notice: batch 7 was rejected: no manifest checksum.",
    );
    assert_eq!(turn, TurnNo(22));
    assert_eq!(offered, vec![p2, p1], "P2 is insistent, so P2 first");
    assert_eq!(pending, 1, "F1 waits in ring 1");
    assert!(frames[0].contains("1 more wait their turn"));
    // The program's own line on how to answer stands first wherever there
    // is an element to answer; the elements follow, then the note.
    let lines: Vec<&str> = frames[0].lines().collect();
    assert_eq!(lines[0], "<memory offered>");
    // One element went unanswered in round 21. One miss is not yet a
    // reason to say in full again how to answer.
    assert_eq!(lines[1], crate::frames::ANSWER_SHORT);
    assert!(lines[2].contains(" procedure: "), "{}", lines[2]);
    assert_eq!(lines.len(), 6, "{lines:?}");
    // Step 1.
    engine.report(&session, &report(&session, &[200])).unwrap();
    let (_, point) = engine
        .respond(
            &session,
            ids.p1.0,
            &response(
                Response::Declined,
                Some("batch 7 was rejected after a direct upload"),
            ),
            &CallRef::reply(1),
        )
        .unwrap();
    assert!(
        point.outcome.offered.is_empty(),
        "P2 is still unanswered: ring 1 stays shut"
    );
    // A list that offers nothing is not printed: how many wait was said
    // with the list at the prompt.
    assert_eq!(point.outcome.pending.len(), 1);
    assert!(point.outcome.frame.is_none());
    engine.shown(point.outcome.point).unwrap();
    // Step 2: a query names no element.
    engine
        .report(&session, &report(&session, &[200, 100]))
        .unwrap();
    engine
        .command(&session, "search", &[], &CallRef::reply(2))
        .unwrap();
    // Step 3: a look opens a `fetched` occasion.
    engine
        .report(&session, &report(&session, &[200, 100, 600]))
        .unwrap();
    let looked = engine.look(&session, ids.f1.0, &CallRef::reply(3)).unwrap();
    assert!(looked.occasion.is_some());
    // Step 4.
    engine
        .report(&session, &report(&session, &[200, 100, 600, 100]))
        .unwrap();
    let (_, point) = engine
        .respond(
            &session,
            ids.p2.0,
            &response(Response::Followed, None),
            &CallRef::reply(4),
        )
        .unwrap();
    assert!(
        point.outcome.offered.is_empty(),
        "nothing new can be offered"
    );
    engine.shown(point.outcome.point).unwrap();
    // Step 5: the fade call.
    engine
        .report(&session, &report(&session, &[200, 100, 600, 100, 400]))
        .unwrap();
    let fade = engine.fade(&session, ids.p1.0, &CallRef::reply(5)).unwrap();
    let mut f: Vec<NodeId> = fade.record.context.iter().map(|entry| entry.node).collect();
    f.sort();
    let mut expected_f = vec![k, s1, f1, p2];
    expected_f.sort();
    assert_eq!(f, expected_f, "F is K, S1, and F1 and P2 in hand");
    assert_eq!(fade.record.k, 5);
    assert_near!(fade.record.prune_added, 0.30);
    assert_near!(fade.record.strength_taken, 0.30);
    assert_eq!(
        fade.record.entries_taken.len(),
        2,
        "P1 has entries to K and S1 only"
    );
    // P1 is as it was before round 21, with an entry to S1 that stands at 0.
    assert_near!(example.prune(p1), 0.10);
    assert_near!(example.strength(p1), 1.00);
    assert_near!(example.weight(p1, k).unwrap().0, 0.0);
    assert_near!(example.weight(p1, s1).unwrap().0, 0.0);
    for target in [PRUNING_NODE, p1, k, s1] {
        assert_eq!(
            example.weight(p1, target).unwrap().1,
            MovingAverage::default()
        );
    }
    let row = example.node(p1);
    assert_near!(row.settle_base, 0.10);
    assert_eq!((row.last_attended, row.recent_from), (None, RoundNo(10)));
    assert_eq!(row.before_window, None);
    // Step 6 and the closes.
    finish(
        &engine,
        &session,
        &[200, 100, 600, 100, 400, 600],
        "staging-queue",
    );
    {
        let txn = example.store.begin().unwrap();
        let occasions = txn.occasions_of_turn(turn).unwrap();
        let of = |node: NodeId| occasions.iter().find(|o| o.node == node).unwrap().clone();
        let cancelled = of(p1);
        assert_near!(cancelled.attention.amount, 500.0);
        assert_near!(cancelled.attention.cancelled, 500.0);
        assert_near!(cancelled.share.unwrap(), 0.0);
        assert_eq!(of(f1).showing.kind, ShowingKind::Fetched);
        assert_near!(of(p2).share.unwrap(), 0.30);
        let context = txn.turn(turn).unwrap().unwrap().context;
        let mut present: Vec<NodeId> = context.iter().map(|entry| entry.node).collect();
        present.sort();
        let mut expected = vec![k, s1, p1, p2, f1];
        expected.sort();
        assert_eq!(
            present, expected,
            "P1 is in hand though its attention was cancelled"
        );
        assert_eq!(txn.situations(None, 10).unwrap().len(), 1, "S1 is reused");
    }
    // After round 22.
    assert_near!(example.strength(p1), 1.00);
    assert_near!(example.prune(p1), 0.10);
    assert_near!(example.node(p1).settle_base, 0.10);
    assert_eq!(example.weight(p1, p2), None);
    assert_eq!(example.weight(p1, f1), None);
    assert_near!(example.strength(p2), 1.30);
    assert_near!(example.prune(p2), -0.26);
    assert_near!(example.node(p2).settle_base, -0.26);
    for target in [k, s1, p1, f1] {
        let (weight, held) = example.weight(p2, target).unwrap();
        assert_near!(weight, 0.075);
        assert_average(held, average(0.075, 1));
    }
    assert_near!(example.strength(f1), 1.15);
    assert_near!(example.prune(f1), -0.09);
    assert_near!(example.node(f1).settle_base, -0.09);
    for target in [k, s1, p1, p2] {
        let (weight, held) = example.weight(f1, target).unwrap();
        assert_near!(weight, 0.0375);
        assert_average(held, average(0.0375, 1));
    }
    assert_average(
        example.weight(p2, PRUNING_NODE).unwrap().1,
        average(0.30, 1),
    );
    assert_average(example.weight(p2, p2).unwrap().1, average(0.30, 1));
    assert_average(
        example.weight(f1, PRUNING_NODE).unwrap().1,
        average(0.15, 1),
    );
    assert_average(example.weight(f1, f1).unwrap().1, average(0.15, 1));
    for node in [p1, p2, f1] {
        let row = example.node(node);
        assert_eq!((row.unanswered, row.insistent), (0, false));
        assert_eq!(row.last_shown, Some(TurnNo(22)));
    }
    assert_eq!(example.node(p1).last_attended, None);
    assert_eq!(example.node(p1).recent_from, RoundNo(10));
    for node in [p2, f1] {
        let row = example.node(node);
        assert_eq!(
            (row.last_attended, row.recent_from),
            (Some(RoundNo(22)), RoundNo(22))
        );
        assert_eq!(
            row.before_window,
            Some(BeforeWindow {
                last_attended: None,
                recent_from: RoundNo(10),
                unseen: false,
            })
        );
    }
    let wide = example.wide();
    assert_near!(wide.s_mean, 0.25);
    assert_eq!((wide.s_count, wide.rounds_closed), (4, 22));

    // ----- Rounds 23 to 29: other work, in other circumstances -----
    let weights_before = (
        example.prune(p1),
        example.prune(p2),
        example.prune(f1),
        example.strength(p2),
        example.strength(f1),
    );
    for round in 23..=29u64 {
        let (_, offered, _, _) = open(
            &engine,
            &session,
            "unrelated chores for another desk entirely",
        );
        if round <= 25 {
            let mut shown = offered.clone();
            shown.sort();
            let mut expected = vec![p2, f1];
            expected.sort();
            assert_eq!(
                shown, expected,
                "P2 and F1 are shown once as recent in round {round}"
            );
        } else {
            assert!(
                offered.is_empty(),
                "nothing is called or recent in round {round}"
            );
        }
        finish(&engine, &session, &[1000], "nothing");
    }
    assert_eq!(
        weights_before,
        (
            example.prune(p1),
            example.prune(p2),
            example.prune(f1),
            example.strength(p2),
            example.strength(f1),
        ),
        "a recent showing cannot be passed over, and showing changes no weight"
    );
    for node in [p2, f1] {
        let row = example.node(node);
        assert_eq!(row.last_shown, Some(TurnNo(25)));
        assert_eq!(row.last_slow, Some(RoundNo(25)));
    }
    let wide = example.wide();
    assert_near!(wide.s_mean, 0.25);
    assert_eq!((wide.s_count, wide.rounds_closed), (4, 29));
    assert_near!(wide.h, 1.0);

    // ----- Round 30: the same situation, in other words -----
    let (turn, offered, pending, frames) = open(
        &engine,
        &session,
        "Send last night's batch up to the archive.",
    );
    assert_eq!(turn, TurnNo(30));
    assert_eq!(
        offered,
        vec![p2],
        "P2 is offered, alone: attention earned outranks wording"
    );
    assert_eq!(pending, 2, "F1, then P1");
    assert!(frames[0].contains("2 more wait their turn"));
    engine.report(&session, &report(&session, &[720])).unwrap();
    let (_, point) = engine
        .respond(
            &session,
            ids.p2.0,
            &response(Response::Followed, None),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(
        point.outcome.offered,
        vec![f1],
        "F1 is called by its weight to P2 in hand"
    );
    engine.shown(point.outcome.point).unwrap();
    engine
        .report(&session, &report(&session, &[720, 180]))
        .unwrap();
    let (_, point) = engine
        .respond(
            &session,
            ids.f1.0,
            &response(Response::Used, None),
            &CallRef::reply(2),
        )
        .unwrap();
    assert_eq!(
        point.outcome.offered,
        vec![p1],
        "P1 is offered by meaning alone"
    );
    engine.shown(point.outcome.point).unwrap();
    {
        let txn = example.store.begin().unwrap();
        let occasions = txn.occasions_of_turn(turn).unwrap();
        let of = |node: NodeId| occasions.iter().find(|o| o.node == node).unwrap().clone();
        assert_eq!(of(p2).showing.ring, Some(1));
        assert_eq!(of(f1).showing.ring, Some(0));
        assert_near!(of(f1).showing.c, 1.0);
        assert_eq!(of(p1).showing.ring, Some(1));
        assert_near!(of(p1).showing.c, 0.4);
    }
    finish(&engine, &session, &[720, 180, 1100], "staging-queue");

    // After round 30.
    assert_near!(example.strength(p1), 1.00);
    assert_near!(example.prune(p1), 0.15);
    assert_near!(example.node(p1).settle_base, 0.15);
    assert_eq!(
        example.weight(p1, PRUNING_NODE).unwrap().1,
        MovingAverage::default()
    );
    let row = example.node(p1);
    assert_eq!((row.unanswered, row.insistent, row.miss_run), (1, true, 0));
    assert_near!(row.unanswered_c, 0.4);
    assert_near!(row.unanswered_top, 0.4);
    assert_eq!((row.last_attended, row.recent_from), (None, RoundNo(10)));
    assert_eq!(row.before_window, None);
    assert!(rows::in_work(example.prune(p1), &example.config, 1.0));

    assert_near!(example.strength(p2), 1.66);
    assert_near!(example.prune(p2), -0.62);
    assert_near!(example.node(p2).settle_base, -0.62);
    assert_near!(example.weight(p2, k).unwrap().0, 0.075);
    assert_near!(example.weight(p2, s1).unwrap().0, 0.235);
    assert_near!(example.weight(p2, p1).unwrap().0, 0.075);
    assert_near!(example.weight(p2, f1).unwrap().0, 0.275);
    assert_average(
        example.weight(p2, PRUNING_NODE).unwrap().1,
        average(0.33, 2),
    );
    assert_average(example.weight(p2, p2).unwrap().1, average(0.33, 2));
    assert_average(example.weight(p2, k).unwrap().1, average(0.075, 1));
    assert_average(example.weight(p2, s1).unwrap().1, average(0.1175, 2));
    assert_average(example.weight(p2, p1).unwrap().1, average(0.075, 1));
    assert_average(example.weight(p2, f1).unwrap().1, average(0.1375, 2));

    let charged = -0.09 + (0.25 - 0.09) / (1.0 + 1.15);
    assert_near!(example.strength(f1), 1.24);
    assert_near!(example.prune(f1), charged - 0.09);
    assert!((example.prune(f1) - -0.1055813).abs() < 1e-7);
    assert_near!(example.node(f1).settle_base, charged - 0.09);
    assert_near!(example.weight(f1, k).unwrap().0, 0.0375);
    assert_near!(example.weight(f1, s1).unwrap().0, 0.0775);
    assert_near!(example.weight(f1, p1).unwrap().0, 0.0375);
    assert_near!(example.weight(f1, p2).unwrap().0, 0.0875);
    let away = example.weight(f1, PRUNING_NODE).unwrap().1;
    assert_eq!(away.n, 2);
    assert!((away.avg - 0.0827906).abs() < 1e-7);
    assert_average(example.weight(f1, f1).unwrap().1, average(0.12, 2));
    assert_average(example.weight(f1, k).unwrap().1, average(0.0375, 1));
    assert_average(example.weight(f1, s1).unwrap().1, average(0.03875, 2));
    assert_average(example.weight(f1, p1).unwrap().1, average(0.0375, 1));
    assert_average(example.weight(f1, p2).unwrap().1, average(0.04375, 2));
    for node in [p2, f1] {
        let row = example.node(node);
        assert_eq!((row.unanswered, row.insistent), (0, false));
        assert_eq!(
            (row.last_attended, row.recent_from),
            (Some(RoundNo(30)), RoundNo(30))
        );
        assert_eq!(row.last_shown, Some(TurnNo(30)));
    }
    {
        let txn = example.store.begin().unwrap();
        assert!(
            txn.rest(f1, &session).unwrap().is_some(),
            "F1 is at rest in this session"
        );
        let s1_row = txn.situation(s1).unwrap().unwrap();
        assert_eq!(
            (s1_row.created, s1_row.last_attended),
            (RoundNo(21), RoundNo(30))
        );
    }
    let wide = example.wide();
    assert!((wide.s_mean - 0.2416666).abs() < 1e-7);
    assert_eq!((wide.s_count, wide.rounds_closed), (6, 30));
    assert_near!(wide.h, 1.0);

    // A fade call on F1 now would add `away.avg × away.n` and leave its
    // `prune_weight` at 0.06, where it stood when it was written.
    let away = example.weight(f1, PRUNING_NODE).unwrap().1;
    assert_near!(example.prune(f1) + away.avg * away.n as f64, 0.06);
}
