// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Behaviour of the second half of the engine, through [`Engine`]: the
//! charges and cooling off of a turn close, regret, the pulls on return,
//! the round close, the fade tool, the pruning lines and the idle pass
//! (SPEC.md sections 11 to 17).

use super::worked_example::{report, response};
use crate::attribution::{check_report, take_pass_report};
use crate::idle::{self, PassCall};
use crate::rows;
use crate::sequence::{CallRef, Closed, Engine, OpenTurn};
use crate::testkit::{INPUT, World, at_cos};
use mem_types::{
    AttentionReport, ComponentId, ElementForm, ElementKind, ElementState, ErrorCode, IdleStage,
    MeaningVector, MovingAverage, NodeId, PRUNING_NODE, Rating, ReportStep, ReportSubject,
    Response, RoundNo, SessionId, ShowingKind, SituationRow, StepCall, Store, StoreWide,
    TriggerType, TurnNo, WallMs,
};
use std::collections::BTreeMap;

const PUBLISH: [(TriggerType, &str); 1] = [(TriggerType::Keyword, "publish")];

fn world() -> World {
    let mut world = World::new();
    world.config.n_round = 1;
    world
}

fn engine(world: &World) -> Engine<'_> {
    Engine::new(&world.store, world.env())
}

fn session() -> SessionId {
    SessionId::from("s1")
}

fn set_wide(world: &World, change: impl FnOnce(&mut StoreWide)) {
    let mut txn = world.begin();
    let mut wide = rows::store_wide(txn.as_ref(), &world.config).unwrap();
    change(&mut wide);
    txn.put_store_wide(&wide).unwrap();
    txn.commit().unwrap();
}

fn wide(world: &World) -> StoreWide {
    rows::store_wide(world.begin().as_ref(), &world.config).unwrap()
}

/// Sets `prune_weight` with `settle_base` and `checked_weight` beside it,
/// as for an element written with that value.
fn set_prune(world: &World, node: NodeId, weight: f64) {
    world.set_weight(node, PRUNING_NODE, weight);
    world.update_node(node, |row| {
        row.settle_base = weight;
        row.checked_weight = weight;
    });
}

fn prune(world: &World, node: NodeId) -> f64 {
    world.weight(node, PRUNING_NODE)
}

fn close_to(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// Opens a turn with the prompt point confirmed shown; gives the turn and
/// what was offered.
fn open(engine: &Engine<'_>, input: &str) -> (TurnNo, Vec<NodeId>) {
    let opened = engine
        .open_turn(
            &session(),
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
    (opened.turn, point.outcome.offered)
}

/// Rates the round `usual` and closes the turn, which closes the round.
fn close(engine: &Engine<'_>) -> Closed {
    engine.rate(&session(), Rating::Usual).unwrap();
    engine.close_turn(&session(), BTreeMap::new()).unwrap()
}

/// One round in which the model responds to each of `answered` in its own
/// step with that much thinking, then thinks `rest` more on the task.
fn round_with(engine: &Engine<'_>, answered: &[(mem_types::ElementId, i64)], rest: i64) -> Closed {
    open(engine, INPUT);
    let mut amounts: Vec<i64> = Vec::new();
    for (id, amount) in answered {
        amounts.push(*amount);
        engine
            .report(&session(), &report(&session(), &amounts))
            .unwrap();
        let (_, point) = engine
            .respond(
                &session(),
                *id,
                &response(Response::Followed, None),
                &CallRef::reply(amounts.len() as u64),
            )
            .unwrap();
        engine.shown(point.outcome.point).unwrap();
    }
    amounts.push(rest);
    engine
        .report(&session(), &report(&session(), &amounts))
        .unwrap();
    close(engine)
}

// ----- section 11 -----

#[test]
fn r11_report_a_report_out_of_order_negative_or_not_summing_is_refused() {
    let good = report(&session(), &[5, 7]);
    assert!(check_report(&good).is_ok());
    let mut out_of_order = good.clone();
    out_of_order.steps[1].number = 3;
    let mut negative = good.clone();
    negative.steps[0].amount = -5;
    negative.total = 2;
    let mut wrong_total = good.clone();
    wrong_total.total = 13;
    for bad in [out_of_order, negative, wrong_total] {
        assert_eq!(
            check_report(&bad).unwrap_err().code(),
            Some(ErrorCode::RefusedReport)
        );
    }
}

#[test]
fn r11_methods_a_round_uses_one_method_and_a_report_by_another_is_refused() {
    let mut world = world();
    world.config.n_round = 2;
    let engine = engine(&world);
    open(&engine, INPUT);
    engine
        .report(&session(), &report(&session(), &[100]))
        .unwrap();
    let mut other = report(&session(), &[100, 50]);
    other.method = "step_tokens".to_owned();
    assert_eq!(
        engine.report(&session(), &other).unwrap_err().code(),
        Some(ErrorCode::RefusedReport)
    );
}

#[test]
fn r11_attribution_a_step_is_split_equally_and_thinking_on_no_element_belongs_to_none() {
    let world = world();
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    let b = world.element(ElementKind::Procedure, "beta way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let (turn, _) = open(&engine, INPUT);
    // One step names both; a second names neither.
    engine
        .report(&session(), &report(&session(), &[600, 400]))
        .unwrap();
    engine
        .command(&session(), "look", &[a.node, b.node], &CallRef::reply(1))
        .unwrap();
    let occasions = world.occasions(turn);
    for node in [a.node, b.node] {
        let occasion = occasions.iter().find(|o| o.node == node).unwrap();
        assert_eq!(occasion.attention.amount, 300.0);
        assert_eq!(occasion.attention.parts.len(), 1);
    }
    let row = world.begin().turn(turn).unwrap().unwrap();
    assert_eq!(
        row.total_thinking, 1000,
        "the total is the whole of the turn's thought"
    );
    assert!(
        row.context.iter().any(|entry| entry.node == a.node),
        "in hand"
    );
}

#[test]
fn r11_attribution_2_a_step_whose_text_holds_the_id_or_an_identifying_word_operates_on_it() {
    let world = world();
    let a = world.element(
        ElementKind::Fact,
        "the HNSW index needs ef_search raised",
        &PUBLISH,
    );
    let b = world.element(ElementKind::Fact, "batches go out on a weekday", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let (turn, offered) = open(&engine, INPUT);
    assert_eq!(offered.len(), 2);
    let mut with_text = report(&session(), &[200, 300, 500]);
    with_text.steps[0].text = Some("so ef_search matters for this one".to_owned());
    with_text.steps[1].text = Some(format!("what about e{} here", b.id.get()));
    with_text.steps[2].text = Some("just getting on with the task".to_owned());
    engine.report(&session(), &with_text).unwrap();
    let occasions = world.occasions(turn);
    let of = |node: NodeId| {
        occasions
            .iter()
            .find(|o| o.node == node)
            .unwrap()
            .attention
            .amount
    };
    assert_eq!(of(a.node), 200.0, "by an identifying word of its gist");
    assert_eq!(of(b.node), 300.0, "by its id");
    // Being shown counts for nothing: the third step belongs to none.
}

#[test]
fn r11_attribution_3_thinking_from_a_showing_to_its_answer_belongs_to_the_element() {
    let world = world();
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let (turn, offered) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node]);
    // The model weighs it in two replies and answers in a third that
    // carries no thinking of its own.
    engine
        .report(&session(), &report(&session(), &[300, 200, 0]))
        .unwrap();
    let attention = |world: &World| world.occasions(turn)[0].attention.clone();
    assert_eq!(attention(&world).amount, 0.0, "shown, and not yet answered");
    engine
        .respond(
            &session(),
            a.id,
            &response(Response::Followed, None),
            &CallRef::reply(3),
        )
        .unwrap();
    // What comes after the answer is spent on the task.
    engine
        .report(&session(), &report(&session(), &[300, 200, 0, 500]))
        .unwrap();
    let attention = attention(&world);
    assert_eq!(attention.amount, 500.0);
    let steps: Vec<u64> = attention.parts.iter().map(|part| part.step).collect();
    assert_eq!(steps, vec![1, 2]);
}

#[test]
fn r11_attribution_3_elements_shown_together_split_a_step_and_one_never_answered_takes_none() {
    let world = world();
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    let b = world.element(ElementKind::Procedure, "beta way", &PUBLISH);
    let c = world.element(ElementKind::Procedure, "gamma way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let (turn, offered) = open(&engine, INPUT);
    assert_eq!(offered.len(), 3);
    // A is answered in step 1, B in step 2, C not at all.
    for (id, reply) in [(a.id, 1), (b.id, 2)] {
        engine
            .respond(
                &session(),
                id,
                &response(Response::Followed, None),
                &CallRef::reply(reply),
            )
            .unwrap();
    }
    engine
        .report(&session(), &report(&session(), &[400, 300, 300]))
        .unwrap();
    let occasions = world.occasions(turn);
    let of = |node: NodeId| {
        occasions
            .iter()
            .find(|o| o.node == node)
            .unwrap()
            .attention
            .amount
    };
    assert_eq!(
        of(a.node),
        200.0,
        "half of the step both were before the model in"
    );
    assert_eq!(
        of(b.node),
        500.0,
        "the other half, and all of the next step"
    );
    assert_eq!(of(c.node), 0.0, "an element left unanswered takes nothing");
}

#[test]
fn r11_attribution_3_a_showing_at_an_action_counts_from_the_next_step_and_is_placed_by_call_id() {
    let world = world();
    let a = world.element(
        ElementKind::Caution,
        "tabs are four spaces in this tree",
        &[(TriggerType::Tool, "Edit")],
    );
    world.age();
    let engine = engine(&world);
    let (turn, offered) = open(&engine, INPUT);
    assert!(offered.is_empty(), "nothing in the prompt calls it");
    // The harness numbers neither call when it is made: the report, read
    // from the finished transcript, places both.
    let call = |id: &str| CallRef {
        call_id: Some(id.to_owned()),
        ..CallRef::default()
    };
    let acted = engine
        .act(
            &session(),
            "Edit",
            &[("file_path".to_owned(), "src/a.rs".to_owned())],
            &call("call-1"),
        )
        .unwrap();
    assert_eq!(acted.point.outcome.offered, vec![a.node]);
    engine.shown(acted.point.outcome.point).unwrap();
    engine
        .respond(
            &session(),
            a.id,
            &response(Response::Followed, None),
            &call("call-2"),
        )
        .unwrap();
    let mut read = report(&session(), &[100, 300, 0]);
    for (step, id) in [(0, "call-1"), (2, "call-2")] {
        read.steps[step].calls.push(StepCall {
            reply: step as u64 + 1,
            call_id: Some(id.to_owned()),
        });
    }
    engine.report(&session(), &read).unwrap();
    let attention = world.occasions(turn)[0].attention.clone();
    assert_eq!(
        attention.amount, 300.0,
        "the step that made the action came before the showing"
    );
}

#[test]
fn r11_attribution_3_an_element_the_model_reached_itself_takes_only_the_steps_that_name_it() {
    let world = world();
    let a = world.element(
        ElementKind::Fact,
        "the archive closes at noon",
        &[(TriggerType::Keyword, "zebra")],
    );
    world.age();
    let engine = engine(&world);
    let (turn, offered) = open(&engine, INPUT);
    assert!(offered.is_empty());
    engine.look(&session(), a.id, &CallRef::reply(1)).unwrap();
    engine
        .respond(
            &session(),
            a.id,
            &response(Response::Used, None),
            &CallRef::reply(3),
        )
        .unwrap();
    engine
        .report(&session(), &report(&session(), &[100, 200, 50]))
        .unwrap();
    let occasion = world.occasions(turn)[0].clone();
    assert_eq!(occasion.showing.kind, ShowingKind::Fetched);
    assert_eq!(occasion.attention.amount, 150.0);
}

// ----- section 13 -----

#[test]
fn r13_5_passed_over_is_charged_and_a_typical_act_of_attention_is_not() {
    let world = world();
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    let b = world.element(ElementKind::Procedure, "beta way", &PUBLISH);
    world.age();
    set_wide(&world, |wide| {
        wide.s_mean = 0.3;
        wide.s_count = 1;
    });
    let engine = engine(&world);
    let closed = round_with(&engine, &[(a.id, 300)], 700);
    assert_eq!(closed.turn.attended, vec![a.node]);
    assert_eq!(closed.turn.passed_over, vec![b.node]);
    // B: `c × s_mean / (1 + strength)` with a full call.
    assert!(close_to(prune(&world, b.node), 0.3 / 2.0));
    let row = world.node(b.node);
    assert_eq!((row.unanswered, row.miss_run, row.insistent), (1, 1, true));
    assert_eq!(row.sal_seen, vec![true]);
    // A: attended at a typical act: no charge; the round close takes off g.
    assert!(close_to(prune(&world, a.node), -0.3));
    assert_eq!(world.node(a.node).sal_seen, vec![false]);
}

#[test]
fn r13_5_attention_below_a_typical_act_is_charged_by_the_shortfall() {
    let world = world();
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    set_wide(&world, |wide| {
        wide.s_mean = 0.5;
        wide.s_count = 1;
    });
    let engine = engine(&world);
    let closed = round_with(&engine, &[(a.id, 100)], 900);
    let charge = (0.5 - 0.1) / 2.0;
    assert_eq!(closed.turn.charged.len(), 1);
    assert!(close_to(closed.turn.charged[0].1, charge));
    assert!(close_to(prune(&world, a.node), charge - 0.1));
}

#[test]
fn r13_a_guess_is_charged_only_so_far() {
    for (strength, capped) in [(2.0, true), (1.0, false)] {
        let world = world();
        world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
        world.meaning.set("old fact", &at_cos(0.9));
        let fact = world.fact("old fact");
        world.age();
        world.set_weight(fact.node, fact.node, strength);
        set_prune(&world, fact.node, 0.2);
        set_wide(&world, |wide| {
            wide.s_mean = 1.0;
            wide.s_count = 1;
        });
        let engine = engine(&world);
        let (turn, offered) = open(&engine, INPUT);
        assert_eq!(offered, vec![fact.node], "called by meaning alone");
        let c = world.occasions(turn)[0].showing.c;
        assert!((c - 0.45).abs() < 1e-6, "MEANING_CHARGE × nearness");
        engine
            .report(&session(), &report(&session(), &[1000]))
            .unwrap();
        close(&engine);
        // Above S0 a guess moves an element no further than the work line.
        let expected = if capped {
            world.config.f_work
        } else {
            0.2 + c / 2.0
        };
        assert!(
            close_to(prune(&world, fact.node), expected),
            "with strength {strength} the charge leaves {}",
            prune(&world, fact.node)
        );
    }
}

#[test]
fn r13_cooling_off_a_missed_procedure_is_made_more_noticeable_before_it_is_rested() {
    let world = world();
    let fact = world.element(ElementKind::Fact, "a fact nobody uses", &PUBLISH);
    let way = world.element(ElementKind::Procedure, "a way nobody follows", &PUBLISH);
    world.age();
    let engine = engine(&world);
    for _ in 0..world.config.r_max {
        open(&engine, INPUT);
        engine
            .report(&session(), &report(&session(), &[1000]))
            .unwrap();
        close(&engine);
    }
    let row = world.node(way.node);
    assert_eq!(row.salience, 1);
    assert_eq!((row.unanswered, row.miss_run, row.flagged), (0, 0, false));
    assert_eq!(row.state, ElementState::Active);
    let row = world.node(fact.node);
    assert!(row.flagged);
    assert_eq!((row.unanswered, row.cooled_n), (0, 1));
    assert!(close_to(row.flag_strength, 1.0));
    assert_eq!(row.state, ElementState::Leased);
    assert_eq!(row.lease_c, Some(1.0));
    let now = wide(&world).now();
    assert_eq!(
        row.lease_until,
        Some(RoundNo(now.get() - 1 + world.config.lease)),
        "the lease runs LEASE rounds from the round it cooled off in"
    );
}

#[test]
fn r11_unmeasured_a_turn_with_no_report_charges_nothing() {
    let world = world();
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    set_wide(&world, |wide| {
        wide.s_mean = 0.5;
        wide.s_count = 1;
    });
    let engine = engine(&world);
    open(&engine, INPUT);
    let closed = close(&engine);
    assert!(!closed.turn.measured);
    let row = world.node(a.node);
    assert_eq!((row.unanswered, row.insistent), (0, false));
    assert_eq!(prune(&world, a.node), 0.0);
    assert_eq!(
        wide(&world).s_count,
        1,
        "it adds nothing at the round close"
    );
}

#[test]
fn r13_an_abandoned_turn_makes_no_charge_and_does_not_set_insistent() {
    let world = world();
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    set_wide(&world, |wide| {
        wide.s_mean = 0.5;
        wide.s_count = 1;
    });
    let engine = engine(&world);
    let (turn, _) = open(&engine, INPUT);
    engine
        .report(&session(), &report(&session(), &[1000]))
        .unwrap();
    let stale = engine
        .close_abandoned(WallMs(world.config.stale_after + 1))
        .unwrap();
    assert_eq!(stale, vec![turn]);
    let row = world.node(a.node);
    assert_eq!((row.unanswered, row.insistent), (0, false));
    assert_eq!(prune(&world, a.node), 0.0);
    assert!(world.begin().turn(turn).unwrap().unwrap().abandoned);
}

#[test]
fn r16_regret_an_attended_trace_is_restored_and_the_horizon_rises() {
    let world = world();
    let fact = world.element(ElementKind::Fact, "a fact pruned too soon", &PUBLISH);
    world.age();
    let now = wide(&world).now();
    set_prune(&world, fact.node, 2.5);
    world.update_node(fact.node, |row| {
        row.state = ElementState::Pruned;
        row.form = ElementForm::Stub;
        row.pruned_at = Some(now);
    });
    let engine = engine(&world);
    let (_, offered) = open(&engine, INPUT);
    assert_eq!(
        offered,
        vec![fact.node],
        "a trace is called like any element"
    );
    engine
        .report(&session(), &report(&session(), &[500]))
        .unwrap();
    engine
        .command(&session(), "look", &[fact.node], &CallRef::reply(1))
        .unwrap();
    engine
        .report(&session(), &report(&session(), &[500, 500]))
        .unwrap();
    let closed = close(&engine);
    assert_eq!(closed.turn.regrets, vec![fact.node]);
    let h = wide(&world).h;
    assert!(close_to(h, 1.0 + world.config.h_up));
    let row = world.node(fact.node);
    assert_eq!(
        (row.state, row.form, row.pruned_at),
        (ElementState::Active, ElementForm::Stub, None)
    );
    // Restored at the work line, then below it by what the attention added.
    assert!(close_to(
        prune(&world, fact.node),
        world.config.f_work * h - 0.5
    ));
    assert!(rows::in_work(prune(&world, fact.node), &world.config, h));
}

#[test]
fn r13_7_the_return_to_a_quiet_situation_pulls_what_was_learned_there_back() {
    let world = world();
    world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
    let shown = world.element(ElementKind::Procedure, "the way in hand", &PUBLISH);
    let learned = world.fact("something learned here long ago");
    let elsewhere = world.fact("something learned elsewhere");
    world.age();
    let now = wide(&world).now();
    // A situation like this one, last attended long ago.
    let situation = NodeId(world.store.next_id(mem_types::IdKind::Node).unwrap());
    {
        let mut txn = world.begin();
        txn.put_situation(&SituationRow {
            id: situation,
            input_text: INPUT.to_owned(),
            action_text: String::new(),
            vector: Some(MeaningVector {
                by: ComponentId::from(crate::testkit::COMPONENT),
                values: vec![1.0, 0.0, 0.0],
            }),
            created: RoundNo(1),
            last_attended: RoundNo(now.get() - world.config.rescue_quiet),
        })
        .unwrap();
        txn.commit().unwrap();
    }
    world.set_weight(learned.node, situation, 0.4);
    // Both have drifted toward pruning while the situation was away.
    set_prune(&world, learned.node, 0.2);
    set_prune(&world, elsewhere.node, 0.2);
    set_wide(&world, |wide| {
        wide.s_mean = 0.3;
        wide.s_count = 1;
    });
    let engine = engine(&world);
    let (turn, offered) = open(&engine, INPUT);
    assert_eq!(offered, vec![shown.node], "ring 0 is offered; ring 1 waits");
    engine
        .report(&session(), &report(&session(), &[400, 600]))
        .unwrap();
    engine
        .command(&session(), "look", &[shown.node], &CallRef::reply(1))
        .unwrap();
    assert!(
        !world.occasions(turn).iter().any(|o| o.node == learned.node),
        "it has no occasion in this turn"
    );
    let closed = close(&engine);
    // It falls by min(E_PULSE × s_mean, presence × weight), not below 0.
    assert_eq!(closed.turn.pulled.len(), 1);
    assert_eq!(closed.turn.pulled[0].0, learned.node);
    assert!(close_to(closed.turn.pulled[0].1, 0.2));
    assert_eq!(prune(&world, learned.node), 0.0);
    assert_eq!(
        world.node(learned.node).settle_base,
        0.0,
        "a pull is left out of away"
    );
    assert_eq!(
        prune(&world, elsewhere.node),
        0.2,
        "no weight to the situation, no pull"
    );
    // A situation in continuous use gives no pulls.
    set_prune(&world, learned.node, 0.2);
    open(&engine, INPUT);
    engine
        .report(&session(), &report(&session(), &[400, 600]))
        .unwrap();
    engine
        .command(&session(), "look", &[shown.node], &CallRef::reply(1))
        .unwrap();
    assert!(close(&engine).turn.pulled.is_empty());
}

// ----- section 14 -----

#[test]
fn r14_2_a_rating_the_rater_gives_nearly_every_time_carries_little_weight() {
    use crate::round_close::surprise;
    assert_eq!(surprise(&[], Rating::Usual), 0.0);
    assert_eq!(surprise(&[], Rating::Better), 1.0);
    let mostly_better = [
        Rating::Better,
        Rating::Better,
        Rating::Better,
        Rating::Worse,
    ];
    assert_eq!(surprise(&mostly_better, Rating::Better), 0.25);
    assert_eq!(surprise(&mostly_better, Rating::Worse), 0.75);
    assert_eq!(surprise(&mostly_better, Rating::Usual), 0.0);
}

#[test]
fn r14_3_a_surprising_rating_scales_what_attention_adds_whatever_its_sign() {
    for rating in [Rating::Better, Rating::Worse] {
        let world = world();
        let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
        world.age();
        let engine = engine(&world);
        open(&engine, INPUT);
        engine
            .report(&session(), &report(&session(), &[400]))
            .unwrap();
        engine
            .respond(
                &session(),
                a.id,
                &response(Response::Followed, None),
                &CallRef::reply(1),
            )
            .unwrap();
        engine
            .report(&session(), &report(&session(), &[400, 600]))
            .unwrap();
        engine.rate(&session(), rating).unwrap();
        let closed = engine.close_turn(&session(), BTreeMap::new()).unwrap();
        let round = closed.round.unwrap();
        assert_eq!(round.e, 1.0, "the window was empty");
        // g = share × (1 + e): the sign of the outcome does not enter.
        assert!(close_to(world.weight(a.node, a.node), 1.0 + 0.8));
        assert!(close_to(prune(&world, a.node), -0.8));
        let row = world.node(a.node);
        match rating {
            Rating::Better => assert_eq!((row.v_for, row.v_against), (1, 0)),
            _ => assert_eq!((row.v_for, row.v_against), (0, 1)),
        }
    }
}

#[test]
fn r14_1_a_round_with_no_rating_closes_before_the_next_turn_opens() {
    let world = world();
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    open(&engine, INPUT);
    engine
        .report(&session(), &report(&session(), &[400]))
        .unwrap();
    engine
        .respond(
            &session(),
            a.id,
            &response(Response::Followed, None),
            &CallRef::reply(1),
        )
        .unwrap();
    engine
        .report(&session(), &report(&session(), &[400, 600]))
        .unwrap();
    let closed = engine.close_turn(&session(), BTreeMap::new()).unwrap();
    assert!(
        closed.round.is_none(),
        "no rating is held, so the round waits"
    );
    let before = wide(&world).rounds_closed;
    let opened = engine
        .open_turn(
            &session(),
            &OpenTurn {
                input_text: INPUT.into(),
                prompt: true,
                ..OpenTurn::default()
            },
        )
        .unwrap();
    let round = opened
        .round_closed_before
        .expect("closed as its own transaction");
    assert_eq!((round.rating, round.e), (None, 0.0));
    assert_eq!(wide(&world).rounds_closed, before + 1);
    assert!(
        wide(&world).rating_window.is_empty(),
        "a missing rating is left out"
    );
    assert!(close_to(world.weight(a.node, a.node), 1.4));
    // A rating at any other time is refused.
    let mut world2 = World::new();
    world2.config.n_round = 3;
    let engine2 = Engine::new(&world2.store, world2.env());
    engine2
        .open_turn(
            &session(),
            &OpenTurn {
                input_text: INPUT.into(),
                prompt: true,
                ..OpenTurn::default()
            },
        )
        .unwrap();
    assert_eq!(
        engine2.rate(&session(), Rating::Usual).unwrap_err().code(),
        Some(ErrorCode::NoRoundToRate)
    );
}

#[test]
fn r14_6_valence_marks_an_element_for_review_and_changes_no_weight() {
    let mut world = world();
    world.config.v_min = 3;
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    // Rounds are usually rated better.
    set_wide(&world, |wide| {
        wide.rated_better = 99;
        wide.rated_worse = 1;
    });
    let engine = engine(&world);
    let mut marked_at = None;
    for round in 1..=3 {
        open(&engine, INPUT);
        engine
            .report(&session(), &report(&session(), &[400]))
            .unwrap();
        engine
            .respond(
                &session(),
                a.id,
                &response(Response::Followed, None),
                &CallRef::reply(1),
            )
            .unwrap();
        engine
            .report(&session(), &report(&session(), &[400, 600]))
            .unwrap();
        engine.rate(&session(), Rating::Worse).unwrap();
        let closed = engine.close_turn(&session(), BTreeMap::new()).unwrap();
        if closed.round.unwrap().marked.contains(&a.node) {
            marked_at.get_or_insert(round);
        }
    }
    assert_eq!(marked_at, Some(3), "marked once V_MIN rounds have counted");
    let row = world.node(a.node);
    assert!(row.marked);
    assert_eq!((row.v_for, row.v_against), (0, 3));
    assert!(
        world.weight(a.node, a.node) > 1.0,
        "its strength still grew with attention"
    );
}

// ----- section 15 -----

#[test]
fn r15_fade_undoes_what_attention_added_in_the_window_and_the_better_choice_then_comes_first() {
    let mut world = world();
    // The rest a fade gives is over by the next turn.
    world.config.rest = 1;
    let old = world.element(ElementKind::Procedure, "the old way", &PUBLISH);
    let better = world.element(ElementKind::Procedure, "the better way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    // Three rounds in which the old way gets most of the thought.
    for _ in 0..3 {
        // The better way is answered first and quickly; the old way is
        // before the model through both steps and is answered last.
        round_with(&engine, &[(better.id, 200), (old.id, 500)], 300);
    }
    assert!(close_to(world.weight(old.node, old.node), 1.0 + 3.0 * 0.6));
    assert!(close_to(prune(&world, old.node), -1.8));
    let (_, offered) = open(&engine, INPUT);
    assert_eq!(
        offered,
        vec![old.node, better.node],
        "the old way has earned more here"
    );
    // The correction: the better way is followed, then the old one faded.
    engine
        .report(&session(), &report(&session(), &[300]))
        .unwrap();
    engine
        .respond(
            &session(),
            better.id,
            &response(Response::Followed, None),
            &CallRef::reply(1),
        )
        .unwrap();
    engine
        .report(&session(), &report(&session(), &[300, 100]))
        .unwrap();
    let better_before = (
        world.weight(better.node, better.node),
        prune(&world, better.node),
    );
    let fade = engine.fade(&session(), old.id, &CallRef::reply(2)).unwrap();
    // Whatever attention added in the window, the tool takes back, and
    // nothing more.
    assert!(close_to(fade.record.prune_added, 1.8));
    assert!(close_to(fade.record.strength_taken, 1.8));
    assert!(close_to(prune(&world, old.node), 0.0));
    assert!(close_to(world.weight(old.node, old.node), 1.0));
    assert_eq!(
        (
            world.weight(better.node, better.node),
            prune(&world, better.node)
        ),
        better_before,
        "no other element is touched"
    );
    // A second call finds the window empty.
    let again = engine.fade(&session(), old.id, &CallRef::reply(2)).unwrap();
    assert_eq!(again.record.prune_added, 0.0);
    assert_eq!(again.record.strength_taken, 0.0);
    assert!(close_to(prune(&world, old.node), 0.0));
    engine
        .report(&session(), &report(&session(), &[300, 100, 600]))
        .unwrap();
    close(&engine);
    assert!(
        close_to(world.weight(old.node, old.node), 1.0),
        "its cancelled attention added nothing"
    );
    assert!(
        world.weight(better.node, better.node) > better_before.0,
        "the better way kept its own"
    );
    // The old way is not erased: its rest over, it is still called. The
    // better one comes before it.
    let (_, offered) = open(&engine, INPUT);
    assert_eq!(offered, vec![better.node, old.node]);
}

#[test]
fn r15_bound_past_the_window_the_call_never_takes_back_more_than_attention_added() {
    let mut world = world();
    world.config.x = 2;
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    for amount in [900, 100, 500, 300, 200] {
        round_with(&engine, &[(a.id, amount)], 1000 - amount);
    }
    let added = 0.9 + 0.1 + 0.5 + 0.3 + 0.2;
    assert!(close_to(world.weight(a.node, a.node), 1.0 + added));
    let away = world
        .begin()
        .weight(a.node, PRUNING_NODE)
        .unwrap()
        .unwrap()
        .average;
    assert!(away.passed);
    open(&engine, INPUT);
    let fade = engine.fade(&session(), a.id, &CallRef::reply(1)).unwrap();
    assert!(fade.record.prune_added > 0.0);
    assert!(fade.record.prune_added <= added + 1e-12);
    assert!(
        prune(&world, a.node) <= 1e-12,
        "not above where it stood when it was written"
    );
    assert!(
        world.weight(a.node, a.node) >= 1.0 - 1e-12,
        "strength not below its starting value"
    );
    let entry = world.begin().weight(a.node, PRUNING_NODE).unwrap().unwrap();
    assert_eq!(entry.average, MovingAverage::default());
    assert_eq!(world.node(a.node).settle_base, entry.weight);
}

// ----- section 16 -----

#[test]
fn r16_an_element_that_is_never_called_is_never_moved_toward_pruning() {
    let world = world();
    let rare = world.fact("the launch codes are in the red binder");
    world.set_rounds_closed(100_000);
    let outcome = world
        .run(|txn, ids| idle::run_without_reviews(txn, &world.env(), ids))
        .unwrap();
    assert_eq!(outcome.stage_d, crate::pruning::StageD::default());
    let row = world.node(rare.node);
    assert_eq!(
        (row.state, row.form),
        (ElementState::Active, ElementForm::Full)
    );
    assert_eq!(prune(&world, rare.node), 0.0);
}

#[test]
fn r16_the_lines_are_applied_by_stage_d_only_when_the_weight_itself_has_risen() {
    let world = world();
    let gist = world.fact("loses its body");
    let stub = world.fact("becomes a stub");
    let gone = world.fact("is pruned");
    let held = world.fact("was checked already");
    world.set_rounds_closed(50);
    // Sole carriers: uq = 1, so the lines are 1.0, 1.5 and 2.0.
    world.set_weight(gist.node, PRUNING_NODE, 1.1);
    world.set_weight(stub.node, PRUNING_NODE, 1.6);
    world.set_weight(gone.node, PRUNING_NODE, 2.1);
    set_prune(&world, held.node, 2.1);
    let outcome = world
        .run(|txn, ids| idle::run_without_reviews(txn, &world.env(), ids))
        .unwrap();
    assert_eq!(outcome.stage_d.to_gist, vec![gist.node]);
    assert_eq!(outcome.stage_d.to_stub, vec![stub.node]);
    assert_eq!(outcome.stage_d.pruned, vec![gone.node]);
    assert_eq!(world.node(gist.node).form, ElementForm::Gist);
    assert_eq!(world.node(stub.node).form, ElementForm::Stub);
    let row = world.node(gone.node);
    assert_eq!(
        (row.state, row.pruned_at),
        (ElementState::Pruned, Some(RoundNo(51)))
    );
    assert_eq!(
        world.version(gone.node).gist,
        "is pruned",
        "the stub is kept as a trace"
    );
    // A change in H alone never deletes anything.
    let row = world.node(held.node);
    assert_eq!(
        (row.state, row.form),
        (ElementState::Active, ElementForm::Full)
    );
    assert_eq!(world.node(gist.node).checked_weight, 1.1);
}

#[test]
fn r17_stage_d_the_last_carrier_of_a_meaning_is_judged_as_a_sole_carrier() {
    let world = world();
    world.meaning.set("first carrier", &[1.0, 0.0, 0.0]);
    world.meaning.set("second carrier", &[1.0, 0.0, 0.0]);
    let first = world.fact("first carrier");
    let second = world.fact("second carrier");
    world.set_rounds_closed(50);
    // With one neighbour each, uq = 0.5 and the prune line is 1.5.
    world.set_weight(first.node, PRUNING_NODE, 1.6);
    world.set_weight(second.node, PRUNING_NODE, 1.6);
    let outcome = world
        .run(|txn, ids| idle::run_without_reviews(txn, &world.env(), ids))
        .unwrap();
    assert_eq!(
        outcome.stage_d.pruned,
        vec![first.node],
        "the lower id first where two are equal"
    );
    let row = world.node(second.node);
    assert_eq!(
        row.state,
        ElementState::Active,
        "alone now, its line is 2.0"
    );
    assert_eq!(row.form, ElementForm::Stub);
}

#[test]
fn r16_a_trace_expires_after_trace_life_and_the_horizon_falls() {
    let mut world = world();
    world.config.trace_life = 10;
    let fact = world.fact("a trace nobody came back for");
    world.update_node(fact.node, |row| {
        row.state = ElementState::Pruned;
        row.form = ElementForm::Stub;
        row.pruned_at = Some(RoundNo(5));
    });
    world.set_rounds_closed(14);
    let outcome = world
        .run(|txn, ids| idle::run_without_reviews(txn, &world.env(), ids))
        .unwrap();
    assert_eq!(outcome.stage_d.deleted, vec![fact.node]);
    assert!(world.begin().element_node(fact.node).unwrap().is_none());
    assert!(world.begin().row(fact.node).unwrap().is_empty());
    assert!(close_to(wide(&world).h, 1.0 - world.config.h_down));
}

// ----- section 17 -----

#[test]
fn r17_only_a_flag_leads_to_a_nudge_and_a_pair_attended_together_gains_weights_to_each_other() {
    let mut world = world();
    world.config.idle_b = 12;
    world.meaning.set("twin one", &[1.0, 0.0, 0.0]);
    world.meaning.set("twin two", &[1.0, 0.0, 0.0]);
    let flagged = world.fact("flagged and left alone");
    let plain = world.fact("picked and left alone");
    let one = world.fact("twin one");
    let two = world.fact("twin two");
    world.age();
    world.update_node(flagged.node, |row| {
        row.flagged = true;
        row.flag_strength = 1.0;
        row.cooled_n = 1;
    });
    set_wide(&world, |wide| {
        wide.s_mean = 0.4;
        wide.s_count = 1;
    });
    let env = world.env();
    let call = |reply: u64| PassCall {
        session: None,
        reply: Some(reply),
        call_id: None,
    };
    let pass = world
        .run(|txn, ids| idle::begin(txn, &env, ids, &call(0)))
        .unwrap();
    let stages: Vec<(IdleStage, Vec<NodeId>)> = pass
        .selection
        .iter()
        .map(|place| (place.stage, place.nodes.clone()))
        .collect();
    assert_eq!(
        stages[0],
        (IdleStage::A, vec![flagged.node]),
        "flagged elements come first"
    );
    assert!(stages.contains(&(IdleStage::Pair, vec![one.node, two.node])));
    assert!(stages.contains(&(IdleStage::C, vec![plain.node])));
    // Review every place; think only about the twins.
    let mut reply = 0;
    let mut steps: Vec<ReportStep> = Vec::new();
    while let Some(shown) = {
        reply += 1;
        world
            .run(|txn, ids| idle::next(txn, &env, ids, &call(reply)))
            .unwrap()
    } {
        assert!(shown.frame.starts_with("<memory review>"));
        let text = if shown.stage == IdleStage::Pair {
            Some(format!(
                "e{} and e{} say the same thing",
                one.id.get(),
                two.id.get()
            ))
        } else {
            None
        };
        // The review is the steps after this `next`: the reply that makes
        // the following call.
        steps.push(ReportStep {
            number: reply,
            amount: if text.is_some() { 600 } else { 200 },
            calls: Vec::new(),
            text,
        });
    }
    // The steps are numbered within the pass: the step of the first `next`
    // itself belongs to no review.
    let mut all = vec![ReportStep {
        number: 1,
        amount: 0,
        calls: Vec::new(),
        text: None,
    }];
    for (at, mut step) in steps.into_iter().enumerate() {
        step.number = at as u64 + 2;
        all.push(step);
    }
    let total = all.iter().map(|step| step.amount).sum();
    let pass_report = AttentionReport {
        subject: ReportSubject::Pass(pass.id),
        method: "thinking_tokens".into(),
        unit: "tokens".into(),
        steps: all,
        total,
    };
    world
        .run(|txn, _| take_pass_report(txn, &env, &pass, &pass_report).map(|_| ()))
        .unwrap();
    let before = wide(&world);
    let outcome = world
        .run(|txn, ids| idle::end(txn, &env, ids, &call(reply + 1), &BTreeMap::new()))
        .unwrap();
    // Flagged, reviewed, not attended: one nudge, and the flag is cleared.
    assert_eq!(outcome.nudged.len(), 1);
    assert!(close_to(prune(&world, flagged.node), 1.0 * 1.0 * 0.4 / 2.0));
    assert!(!world.node(flagged.node).flagged);
    // Picked, not flagged, not attended: nothing changes.
    assert_eq!(prune(&world, plain.node), 0.0);
    assert_eq!(world.weight(plain.node, plain.node), 1.0);
    // The pair, attended together: each gains, and each gains a weight to
    // the other.
    let share = 300.0 / total as f64;
    for (a, b) in [(one.node, two.node), (two.node, one.node)] {
        assert!(close_to(world.weight(a, a), 1.0 + share));
        assert!(close_to(prune(&world, a), -share));
        assert!(close_to(world.weight(a, b), share));
        assert_eq!(world.node(a).last_reviewed, Some(before.now()));
    }
    let after = wide(&world);
    assert_eq!(
        after.s_mean, before.s_mean,
        "s_mean is not changed by the pass"
    );
    assert_eq!(after.last_idle, after.rounds_closed);
    assert!(world.begin().open_pass().unwrap().is_none());
    // Not due again until a round has closed.
    assert_eq!(
        world
            .run(|txn, ids| idle::begin(txn, &env, ids, &call(0)))
            .unwrap_err()
            .code(),
        Some(ErrorCode::NotDue)
    );
}

#[test]
fn r17_attention_3_in_a_review_thinking_from_the_showing_to_the_answer_belongs_to_the_element() {
    let mut world = world();
    world.config.idle_b = 12;
    let reviewed = world.fact("reviewed and answered");
    world.age();
    world.update_node(reviewed.node, |row| {
        row.flagged = true;
        row.flag_strength = 1.0;
        row.cooled_n = 1;
    });
    let env = world.env();
    let call = |reply: u64| PassCall {
        session: None,
        reply: Some(reply),
        call_id: None,
    };
    let pass = world
        .run(|txn, ids| idle::begin(txn, &env, ids, &call(0)))
        .unwrap();
    let shown = world
        .run(|txn, ids| idle::next(txn, &env, ids, &call(1)))
        .unwrap()
        .expect("one place to review");
    assert!(shown.frame.contains(&format!("e{}", reviewed.id.get())));
    // The model thinks in the reply after the showing and answers in a
    // later one that carries no thinking.
    engine(&world)
        .respond_in_pass(
            None,
            reviewed.id,
            &response(Response::Note, None),
            &CallRef::reply(3),
        )
        .unwrap();
    let steps = [0, 300, 0, 100]
        .iter()
        .enumerate()
        .map(|(at, amount)| ReportStep {
            number: at as u64 + 1,
            amount: *amount,
            calls: Vec::new(),
            text: None,
        })
        .collect();
    let pass_report = AttentionReport {
        subject: ReportSubject::Pass(pass.id),
        method: "thinking_tokens".into(),
        unit: "tokens".into(),
        steps,
        total: 400,
    };
    world
        .run(|txn, _| take_pass_report(txn, &env, &pass, &pass_report).map(|_| ()))
        .unwrap();
    let occasions = world.begin().occasions_of_pass(pass.id).unwrap();
    assert_eq!(occasions.len(), 1);
    assert_eq!(
        occasions[0].attention.amount, 300.0,
        "the step after the answer is not the element's"
    );
}

#[test]
fn r22_1_9_a_stopped_process_does_not_end_a_session_and_silence_does() {
    let mut world = World::new();
    world.config.n_round = 3;
    let engine = Engine::new(&world.store, world.env());
    let open = |wall: u64| {
        engine
            .open_turn(
                &session(),
                &OpenTurn {
                    input_text: INPUT.into(),
                    wall: WallMs(wall),
                    prompt: true,
                    ..OpenTurn::default()
                },
            )
            .unwrap()
    };
    let row = || world.begin().session(&session()).unwrap().unwrap();

    // The process stops after each turn. The turn closes; the round stays.
    open(1);
    assert!(engine.end_session(&session()).unwrap().is_none());
    let first = row();
    assert!(!first.ended && first.open_turn.is_none());
    let round = first.open_round.expect("the round stays open");
    open(2);
    assert_eq!(row().open_round, Some(round));
    engine.end_session(&session()).unwrap();

    // The third turn completes the same round, so the rating is asked for,
    // and it can still be given after the process has stopped again.
    let third = open(3);
    let point = engine.prompt_point(third.turn).unwrap();
    assert!(point.frames.iter().any(|frame| frame.contains("mem rate")));
    engine.end_session(&session()).unwrap();
    let before = wide(&world).rounds_closed;
    let rated = engine.rate(&session(), Rating::Better).unwrap();
    assert_eq!(rated.map(|round| round.rating), Some(Some(Rating::Better)));
    assert_eq!(wide(&world).rounds_closed, before + 1);

    // A new round opens, the process stops, and the session goes silent.
    // One moment short of `STALE_AFTER` nothing happens; at it, the session
    // is ended and its round closes with no rating.
    open(10);
    engine.end_session(&session()).unwrap();
    let stale = world.config.stale_after;
    assert!(
        engine
            .close_abandoned(WallMs(10 + stale - 1))
            .unwrap()
            .is_empty()
    );
    assert_eq!(wide(&world).rounds_closed, before + 1);
    assert!(!row().ended);
    engine.close_abandoned(WallMs(10 + stale)).unwrap();
    assert_eq!(wide(&world).rounds_closed, before + 2);
    let last = row();
    assert!(last.ended && last.open_round.is_none());

    // A later request under the same id opens a new round.
    open(20 + stale);
    assert!(!row().ended && row().open_round.is_some());
}

#[test]
fn r12_a_long_run_cut_into_turns_does_not_use_up_a_rest() {
    let mut world = world();
    world.config.t_calls = 1;
    let a = world.element(ElementKind::Fact, "alpha fact", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let (_, offered) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node]);
    engine
        .respond(
            &session(),
            a.id,
            &response(Response::NotApplicable, None),
            &CallRef::reply(1),
        )
        .unwrap();
    let until = || {
        world
            .begin()
            .rest(a.node, &session())
            .unwrap()
            .map(|rest| rest.rest_until)
    };
    let count = || {
        world
            .begin()
            .session(&session())
            .unwrap()
            .unwrap()
            .turn_count
    };
    let left = until().unwrap() - count();
    // Three actions: the second and the third each cut the turn.
    for _ in 0..3 {
        engine
            .act(&session(), "Bash", &[], &CallRef::reply(1))
            .unwrap();
    }
    assert_eq!(count(), 3);
    assert_eq!(until().unwrap() - count(), left, "the cuts took nothing");
}

#[test]
fn r14_a_rating_asked_for_is_taken_while_the_same_input_goes_on() {
    let world = world();
    let engine = engine(&world);
    let open = |input_id: &str| {
        let opened = engine
            .open_turn(
                &session(),
                &OpenTurn {
                    input_text: INPUT.into(),
                    input_id: Some(input_id.into()),
                    prompt: true,
                    ..OpenTurn::default()
                },
            )
            .unwrap();
        let asked = engine
            .prompt_point(opened.turn)
            .unwrap()
            .frames
            .iter()
            .any(|frame| frame.contains("mem rate"));
        (opened, asked)
    };
    // The round is complete with its first turn, and the rating is asked.
    let (_, asked) = open("a");
    assert!(asked);
    // The harness opens two more turns under the same input before the
    // model answers. The round is not closed under it, it is asked again,
    // and the answer is taken.
    let before = wide(&world).rounds_closed;
    for _ in 0..2 {
        let (opened, asked) = open("a");
        assert!(opened.round_closed_before.is_none());
        assert!(asked);
    }
    assert_eq!(wide(&world).rounds_closed, before);
    assert!(engine.rate(&session(), Rating::Better).unwrap().is_none());
    let closed = engine.close_turn(&session(), BTreeMap::new()).unwrap();
    assert_eq!(
        closed.round.map(|round| round.rating),
        Some(Some(Rating::Better))
    );
    // Left unanswered, the round closes unrated when a new input opens.
    let (_, asked) = open("b");
    assert!(asked);
    let (opened, _) = open("c");
    assert_eq!(
        opened.round_closed_before.map(|round| round.rating),
        Some(None)
    );
}
