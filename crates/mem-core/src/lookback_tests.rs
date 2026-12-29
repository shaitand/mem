// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! What an answer of `not_applicable` teaches, what a turn with no words
//! of the user's counts for, and the look back at answers before a rating
//! (SPEC.md sections 7.3, 11, 12, 14 and 14.1), through [`Engine`].

use super::worked_example::{report, response};
use crate::measure;
use crate::rows;
use crate::sequence::{CallRef, Closed, Engine, OpenTurn};
use crate::testkit::{INPUT, World};
use crate::triggers::TriggerInput;
use crate::versions::WriteInput;
use mem_types::{
    Check, CheckSpec, Complied, ElementId, ElementKind, ErrorCode, Expect, MemError, NodeId,
    NodeKind, PRUNING_NODE, Rating, Response, RoundRow, SessionId, TriggerType, TurnNo, TurnRow,
};
use std::collections::BTreeMap;

const PUBLISH: [(TriggerType, &str); 1] = [(TriggerType::Keyword, "publish")];
const NOTICE: &str = "<task-notification>the publish job finished</task-notification>";

fn world(n_round: u64) -> World {
    let mut world = World::new();
    world.config.n_round = n_round;
    world
}

fn engine(world: &World) -> Engine<'_> {
    Engine::new(&world.store, world.env())
}

fn session() -> SessionId {
    SessionId::from("s1")
}

fn close_to(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// Opens a turn at a prompt with this text; gives the turn, what was
/// offered and the frames printed.
fn open(engine: &Engine<'_>, input: &str) -> (TurnNo, Vec<NodeId>, Vec<String>) {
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
    (opened.turn, point.outcome.offered, point.frames)
}

fn tell(engine: &Engine<'_>, amounts: &[i64]) {
    engine
        .report(&session(), &report(&session(), amounts))
        .unwrap();
}

fn answer(engine: &Engine<'_>, ids: &[ElementId], given: Response, reply: u64) {
    let (_, point) = engine
        .respond_each(
            &session(),
            ids,
            &response(given, None),
            &CallRef::reply(reply),
        )
        .unwrap();
    engine.shown(point.outcome.point).unwrap();
}

fn close(engine: &Engine<'_>) -> Closed {
    engine.close_turn(&session(), BTreeMap::new()).unwrap()
}

fn rate_and_close(engine: &Engine<'_>) -> Closed {
    engine.rate(&session(), Rating::Usual).unwrap();
    close(engine)
}

fn turn_row(world: &World, turn: TurnNo) -> TurnRow {
    world.begin().turn(turn).unwrap().unwrap()
}

fn round_of(world: &World, turn: TurnNo) -> RoundRow {
    let txn = world.begin();
    let row = txn.turn(turn).unwrap().unwrap();
    txn.round(row.round).unwrap().unwrap()
}

fn trigger_of(world: &World, node: NodeId) -> NodeId {
    world.version(node).triggers[0]
}

fn refused(error: MemError) -> (ErrorCode, String) {
    match error {
        MemError::Refused { code, message } => (code, message),
        other => panic!("not a refusal: {other:?}"),
    }
}

// ----- sections 7.3 and 14: `not_applicable` adds to no other entry -----

/// One round: `a` and `b` are offered together, `a` is answered with
/// `first` after 400 of thinking, `b` is followed after 300 more, and 300
/// goes to the task. Gives the world, the two elements and the turn.
fn two_weighed(first: Response) -> (World, NodeId, NodeId, TurnNo) {
    let world = world(1);
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    let b = world.element(ElementKind::Procedure, "beta way", &PUBLISH);
    world.age();
    let turn = {
        let engine = engine(&world);
        let (turn, offered, _) = open(&engine, INPUT);
        assert_eq!(offered, vec![a.node, b.node]);
        tell(&engine, &[400]);
        answer(&engine, &[a.id], first, 1);
        tell(&engine, &[400, 300]);
        answer(&engine, &[b.id], Response::Followed, 2);
        tell(&engine, &[400, 300, 300]);
        rate_and_close(&engine);
        turn
    };
    (world, a.node, b.node, turn)
}

#[test]
fn r14_3_attention_to_an_element_answered_not_applicable_strengthens_it_and_ties_it_to_nothing() {
    let before = {
        let world = world(1);
        let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
        let trigger = trigger_of(&world, a.node);
        (
            world.weight(a.node, a.node),
            world.weight(a.node, PRUNING_NODE),
            world.weight(a.node, trigger),
        )
    };

    // Declined: it applied, and the thought ties it to the work.
    let (world, a, b, turn) = two_weighed(Response::Declined);
    let trigger = trigger_of(&world, a);
    let attention = world
        .occasions(turn)
        .iter()
        .find(|o| o.node == a)
        .unwrap()
        .attention
        .amount;
    assert_eq!(attention, 200.0, "the first step is split between the two");
    assert!(world.weight(a, a) > before.0);
    assert!(world.weight(a, trigger) > before.2);
    assert!(world.weight(a, b) > 0.0 && world.weight(b, a) > 0.0);
    let gained = world.weight(a, a) - before.0;
    let to_trigger = world.weight(b, trigger);

    // Not applicable: the same thought makes the element itself as much
    // remembered, and ties it to nothing of the turn; nor is it part of
    // what the other element was weighed in.
    let (world, a, b, turn) = two_weighed(Response::NotApplicable);
    let trigger = trigger_of(&world, a);
    assert!(close_to(world.weight(a, a) - before.0, gained));
    assert!(world.weight(a, PRUNING_NODE) < before.1);
    assert!(close_to(world.weight(a, trigger), before.2));
    assert_eq!(world.weight(a, b), 0.0);
    assert_eq!(world.weight(b, a), 0.0);
    // What `b` gained is all its trigger's now: more than when `a` shared it.
    assert!(world.weight(b, trigger) > to_trigger);
    // It was never in hand in the turn.
    let context = turn_row(&world, turn).context;
    assert!(
        context
            .iter()
            .any(|entry| entry.node == b && entry.kind == NodeKind::Element)
    );
    assert!(!context.iter().any(|entry| entry.node == a));
}

#[test]
fn r7_3_an_element_in_hand_leaves_the_hand_when_it_is_answered_not_applicable() {
    let world = world(1);
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let (turn, _, _) = open(&engine, INPUT);
    // The model reaches it itself and thinks on it: in hand.
    tell(&engine, &[300]);
    engine.look(&session(), a.id, &CallRef::reply(1)).unwrap();
    tell(&engine, &[300, 100]);
    let in_hand = |world: &World| {
        turn_row(world, turn)
            .context
            .iter()
            .any(|entry| entry.node == a.node && entry.kind == NodeKind::Element)
    };
    assert!(in_hand(&world));
    answer(&engine, &[a.id], Response::NotApplicable, 2);
    assert!(!in_hand(&world), "it has no bearing on this work");
    // A later report does not bring it back.
    tell(&engine, &[300, 100, 50]);
    assert!(!in_hand(&world));
}

// ----- section 11: the share of a turn with no words of the user's -----

#[test]
fn r11_share_a_turn_the_user_did_not_open_is_held_to_what_a_usual_turn_takes() {
    let world = world(1);
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let share = |world: &World, turn: TurnNo| world.occasions(turn)[0].share.unwrap();
    let wide = |world: &World| rows::store_wide(world.begin().as_ref(), &world.config).unwrap();

    // A turn the user opened: 1000 of thinking, 400 of it on the element.
    let (first, _, _) = open(&engine, INPUT);
    tell(&engine, &[400]);
    answer(&engine, &[a.id], Response::Followed, 1);
    tell(&engine, &[400, 600]);
    rate_and_close(&engine);
    assert!(!turn_row(&world, first).unspoken);
    assert!(close_to(share(&world, first), 0.4));
    assert_eq!(
        (wide(&world).spoken_mean, wide(&world).spoken_count),
        (1000.0, 1)
    );

    // A notice of the harness opens a turn that takes 100 in all, every
    // bit of it on the element. Of its own turn that is everything; of a
    // usual turn it is a tenth, and that is what it counts for.
    let strength = world.weight(a.node, a.node);
    let (notice, offered, _) = open(&engine, NOTICE);
    assert_eq!(offered, vec![a.node]);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::Followed, 1);
    let closed = rate_and_close(&engine);
    let row = turn_row(&world, notice);
    assert!(row.unspoken);
    assert_eq!(row.usual_thinking, Some(1000.0));
    assert!(close_to(share(&world, notice), 0.1));
    let e = closed.round.unwrap().e;
    assert!(close_to(
        world.weight(a.node, a.node) - strength,
        0.1 * (1.0 + e)
    ));
    // The notice is no measure of what a usual turn takes.
    assert_eq!(
        (wide(&world).spoken_mean, wide(&world).spoken_count),
        (1000.0, 1)
    );

    // A short remark of the user's is weighed whole: it is theirs.
    let (remark, _, _) = open(&engine, "publish it");
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::Followed, 1);
    rate_and_close(&engine);
    let row = turn_row(&world, remark);
    assert!(!row.unspoken);
    assert_eq!(row.usual_thinking, None);
    assert!(close_to(share(&world, remark), 1.0));
    assert_eq!(
        (wide(&world).spoken_mean, wide(&world).spoken_count),
        (550.0, 2)
    );

    // A notice that took more thought than a usual turn is taken by its own.
    let (long, _, _) = open(&engine, NOTICE);
    tell(&engine, &[500]);
    answer(&engine, &[a.id], Response::Followed, 1);
    tell(&engine, &[500, 1500]);
    rate_and_close(&engine);
    assert_eq!(turn_row(&world, long).usual_thinking, Some(550.0));
    assert!(close_to(share(&world, long), 0.25));
}

#[test]
fn r11_share_a_named_prefix_marks_a_notice_and_with_no_usual_turn_yet_nothing_is_held() {
    let mut world = world(1);
    world.config.notice_prefixes = vec!["[from Ted]".to_owned()];
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    // No turn of the user's has been measured: there is nothing to hold
    // the notice to.
    let (turn, _, _) = open(&engine, "[from Ted] publish is done");
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::Followed, 1);
    rate_and_close(&engine);
    let row = turn_row(&world, turn);
    assert!(row.unspoken);
    assert_eq!(row.usual_thinking, None);
    assert!(close_to(world.occasions(turn)[0].share.unwrap(), 1.0));
}

// ----- section 12: answered `not_applicable` time after time -----

#[test]
fn r12_the_run_of_not_applicable_answers_counts_up_and_any_other_answer_or_a_fade_ends_it() {
    let mut world = world(1);
    world.config.rest = 1;
    let a = world.element(ElementKind::Caution, "alpha caution", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let run = |world: &World| world.node(a.node).na_run;
    let turn_with = |given: Response| {
        open(&engine, INPUT);
        tell(&engine, &[100]);
        engine
            .respond(&session(), a.id, &response(given, None), &CallRef::reply(1))
            .unwrap();
        rate_and_close(&engine);
    };
    turn_with(Response::NotApplicable);
    turn_with(Response::NotApplicable);
    assert_eq!(run(&world), 2);
    assert_eq!(
        engine.na_runs(&session(), &[a.id]).unwrap(),
        vec![(a.id, 2)]
    );
    turn_with(Response::Used);
    assert_eq!(run(&world), 0);
    turn_with(Response::NotApplicable);
    assert_eq!(run(&world), 1);
    open(&engine, INPUT);
    engine.fade(&session(), a.id, &CallRef::reply(1)).unwrap();
    assert_eq!(run(&world), 0, "faded: the run is done");
}

// ----- section 14.1: looking back at answers -----

/// An element with a keyword trigger and a tool trigger of its own, and a
/// check that the tool `Verify` was called.
fn governed(world: &World, gist: &str) -> crate::versions::WriteOutcome {
    world.write(WriteInput {
        kind: ElementKind::Procedure,
        gist: gist.to_owned(),
        do_: Some(format!("do {gist}")),
        why: Some(format!("why {gist}")),
        triggers: vec![
            TriggerInput {
                kind: TriggerType::Keyword,
                pattern: "publish".to_owned(),
            },
            TriggerInput {
                kind: TriggerType::Tool,
                pattern: "Deploy".to_owned(),
            },
        ],
        check: Some(CheckSpec {
            check: Check::ToolCalled {
                name: "Verify".to_owned(),
            },
            expect: Expect::Seen,
        }),
        ..WriteInput::default()
    })
}

/// The first turn of a round of two: the element is offered, answered
/// with `given` after 200 of thinking, and then the tool its own trigger
/// names is used. Gives the turn.
fn answered_then_deployed(engine: &Engine<'_>, id: ElementId, given: Response) -> TurnNo {
    let (turn, _, frames) = open(engine, INPUT);
    assert!(
        frames
            .iter()
            .all(|frame| !frame.starts_with("<memory answers>"))
    );
    tell(engine, &[200]);
    answer(engine, &[id], given, 1);
    let acted = engine
        .act(&session(), "Deploy", &[], &CallRef::reply(2))
        .unwrap();
    engine.shown(acted.point.outcome.point).unwrap();
    engine.acted(acted.turn, acted.index, false).unwrap();
    tell(engine, &[200, 300]);
    close(engine);
    turn
}

fn answers_frame_of(frames: &[String]) -> Option<&String> {
    frames
        .iter()
        .find(|frame| frame.starts_with("<memory answers>"))
}

#[test]
fn r14_1_an_answer_the_memory_doubts_is_shown_before_the_rating_and_its_correction_is_what_is_learned()
 {
    let world = world(2);
    let a = governed(&world, "alpha way");
    world.age();
    let engine = engine(&world);
    let keyword = trigger_of(&world, a.node);
    let before = world.weight(a.node, keyword);
    let first = answered_then_deployed(&engine, a.id, Response::NotApplicable);
    let said = world.occasions(first)[0].clone();
    assert_eq!(said.response, Some(Response::NotApplicable));
    assert!(
        said.action_ref.is_some(),
        "its own trigger fired on what was then done"
    );
    assert!(world.begin().rest(a.node, &session()).unwrap().is_some());

    // The turn that completes the round: the answer is shown, before the
    // rating question, with why it is doubted.
    let (second, offered, frames) = open(&engine, INPUT);
    assert!(offered.is_empty(), "it rests");
    let shown = answers_frame_of(&frames).expect("the answers to look back at");
    let rate = frames.iter().position(|f| f.starts_with("<memory rate>"));
    let answers = frames
        .iter()
        .position(|f| f.starts_with("<memory answers>"));
    assert!(answers < rate, "{frames:?}");
    let lines: Vec<&str> = shown.lines().collect();
    assert!(
        lines[1].starts_with(crate::frames::DIRECTIVE_OPENING),
        "{shown}"
    );
    assert!(lines[1].contains("mem_amend"), "{shown}");
    assert_eq!(
        lines[2],
        format!(
            "{} t{} procedure: alpha way | you answered not_applicable; after it, in that turn, you used Deploy on what its own trigger names",
            mem_types::IdRef::Element(a.id),
            first.get()
        )
    );
    assert_eq!(round_of(&world, first).answers_listed, 1);

    // The model looks back, thinks, and says what was true.
    tell(&engine, &[300]);
    let judged = engine
        .amend(
            &session(),
            a.id,
            None,
            Response::Declined,
            Some("I deployed without the dry run it asks for"),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(
        (judged.turn, judged.before, judged.after),
        (first, Response::NotApplicable, Response::Declined)
    );
    let stands = world.occasions(first)[0].clone();
    assert_eq!(stands.response, Some(Response::Declined));
    assert_eq!(stands.amended_from, Some(Response::NotApplicable));
    assert!(stands.judged);
    assert_eq!(
        stands.note.as_deref(),
        Some("I deployed without the dry run it asks for")
    );
    assert!(
        world.begin().rest(a.node, &session()).unwrap().is_none(),
        "the rest a false answer gave is over"
    );
    assert_eq!(world.node(a.node).na_run, 0);
    let round = round_of(&world, first);
    assert_eq!((round.answers_amended, round.answers_upheld), (1, 0));
    // The thought of the judgment is the element's, and belongs with the
    // turn judged.
    tell(&engine, &[300, 200]);
    let judging = world.occasions(second)[0].clone();
    assert_eq!(judging.node, a.node);
    assert_eq!(judging.context_of, Some(first));
    assert_eq!(judging.attention.amount, 300.0);
    // Judged once: it is not shown again.
    let again = engine.prompt_point(second).unwrap();
    assert!(answers_frame_of(&again.frames).is_none());

    rate_and_close(&engine);
    // The round is learned from by the answer as it stands: the element
    // is tied to what the first turn was about.
    assert!(world.weight(a.node, keyword) > before);
    assert_eq!(round_of(&world, first).answers_unthought, 0);
}

#[test]
fn r14_1_an_answer_that_was_true_is_given_again_and_stands_and_still_ties_the_element_to_nothing() {
    let world = world(2);
    let a = governed(&world, "alpha way");
    world.age();
    let engine = engine(&world);
    let keyword = trigger_of(&world, a.node);
    let before = (world.weight(a.node, keyword), world.weight(a.node, a.node));
    let first = answered_then_deployed(&engine, a.id, Response::NotApplicable);
    let (second, _, frames) = open(&engine, INPUT);
    assert!(answers_frame_of(&frames).is_some());

    // A judgment says something: with no note it is refused, and so is an
    // answer that is no judgment of what was done.
    let call = CallRef::reply(1);
    let bare = engine.amend(
        &session(),
        a.id,
        None,
        Response::NotApplicable,
        Some("  "),
        &call,
    );
    let (code, message) = refused(bare.unwrap_err());
    assert_eq!(code, ErrorCode::BadArgument);
    assert!(message.contains("note"), "{message}");
    let later = engine.amend(&session(), a.id, None, Response::Later, Some("why"), &call);
    let (code, message) = refused(later.unwrap_err());
    assert_eq!(code, ErrorCode::BadArgument);
    assert!(
        message.contains("followed, adapted, declined, not_applicable"),
        "{message}"
    );
    let wrong_turn = engine.amend(
        &session(),
        a.id,
        Some(second),
        Response::Declined,
        Some("why"),
        &call,
    );
    assert_eq!(refused(wrong_turn.unwrap_err()).0, ErrorCode::BadArgument);
    assert!(
        !world.occasions(first)[0].judged,
        "a refusal changes nothing"
    );

    tell(&engine, &[300]);
    let judged = engine
        .amend(
            &session(),
            a.id,
            Some(first),
            Response::NotApplicable,
            Some("the deploy was of another service"),
            &call,
        )
        .unwrap();
    assert_eq!(
        (judged.before, judged.after),
        (Response::NotApplicable, Response::NotApplicable)
    );
    let stands = world.occasions(first)[0].clone();
    assert_eq!(stands.response, Some(Response::NotApplicable));
    assert_eq!(stands.amended_from, None);
    assert!(stands.judged);
    assert!(world.begin().rest(a.node, &session()).unwrap().is_some());
    let round = round_of(&world, first);
    assert_eq!((round.answers_amended, round.answers_upheld), (0, 1));
    tell(&engine, &[300, 200]);
    // Looked back at, and thought about: that is no part of the work of
    // this turn, and does not put the element in hand.
    assert_eq!(world.occasions(second)[0].attention.amount, 300.0);
    assert!(
        !turn_row(&world, second)
            .context
            .iter()
            .any(|entry| entry.node == a.node)
    );
    rate_and_close(&engine);
    // The thought spent, in the turn and on looking back, makes the
    // element itself more remembered; it had no bearing, so nothing ties
    // it to either turn.
    assert!(world.weight(a.node, a.node) > before.1);
    assert!(close_to(world.weight(a.node, keyword), before.0));
}

#[test]
fn r14_1_followed_with_its_check_not_met_and_answers_given_in_a_batch_or_a_run_are_doubted() {
    let mut world = world(2);
    world.config.look_back = 2;
    let checked = governed(&world, "alpha way");
    let three: Vec<_> = ["beta", "gamma", "delta"]
        .iter()
        .map(|name| world.element(ElementKind::Caution, &format!("{name} caution"), &PUBLISH))
        .collect();
    let plain = world.element(ElementKind::Caution, "epsilon caution", &PUBLISH);
    world.age();
    // One of the three has been set aside twice before.
    world.update_node(three[0].node, |row| row.na_run = 2);
    let engine = engine(&world);
    let (first, offered, _) = open(&engine, INPUT);
    assert_eq!(offered.len(), 5);
    tell(&engine, &[100]);
    // Followed; then what it governs is done, and the tool its check
    // names is never called.
    answer(&engine, &[checked.id], Response::Followed, 1);
    let acted = engine
        .act(&session(), "Deploy", &[], &CallRef::reply(1))
        .unwrap();
    engine.shown(acted.point.outcome.point).unwrap();
    engine.acted(acted.turn, acted.index, false).unwrap();
    let ids: Vec<ElementId> = three.iter().map(|w| w.id).collect();
    answer(&engine, &ids, Response::NotApplicable, 1);
    // One answer of `not_applicable` on its own is doubted by nothing.
    answer(&engine, &[plain.id], Response::NotApplicable, 1);
    close(&engine);
    let said = world.occasions(first);
    let of = |node: NodeId| said.iter().find(|o| o.node == node).unwrap();
    assert_eq!(of(checked.node).complied, Complied::No);
    assert_eq!(of(three[1].node).answered_with, 3);
    assert_eq!(of(plain.node).answered_with, 1);

    let (_, _, frames) = open(&engine, INPUT);
    let shown = answers_frame_of(&frames).expect("answers to look back at");
    let lines: Vec<&str> = shown.lines().collect();
    // What was observed comes first, then what was counted; the list is
    // bounded and says how many it left out.
    assert!(
        lines[2].contains("alpha way | you answered followed; its check was not met"),
        "{shown}"
    );
    assert!(
        lines[3].contains("beta caution | you answered not_applicable, now 3 times running; if that is true, fade it: mem_fade"),
        "{shown}"
    );
    assert_eq!(lines[4], "2 more are not shown");
    assert_eq!(lines[5], "</memory>");
    assert!(!shown.contains("epsilon"), "{shown}");
    assert_eq!(round_of(&world, first).answers_listed, 2, "what was shown");

    // With room for all, the two answered in the batch are there too.
    let all = crate::lookback::doubts(
        world.begin().as_ref(),
        &world.env(),
        &world.begin().session(&session()).unwrap().unwrap(),
    )
    .unwrap();
    let last: Vec<String> = all.iter().map(crate::lookback::Doubt::line).collect();
    assert_eq!(last.len(), 4);
    assert!(
        last[2].ends_with("you answered not_applicable to 3 elements in one call"),
        "{last:?}"
    );
    assert!(
        last[3].ends_with("you answered not_applicable to 3 elements in one call"),
        "{last:?}"
    );
}

#[test]
fn r14_1_a_judgment_that_took_no_measured_thought_is_counted_and_reported() {
    let world = world(2);
    let a = governed(&world, "alpha way");
    world.age();
    let engine = engine(&world);
    let first = answered_then_deployed(&engine, a.id, Response::NotApplicable);
    open(&engine, INPUT);
    // The reply that judges carries no thinking at all.
    tell(&engine, &[0]);
    engine
        .amend(
            &session(),
            a.id,
            None,
            Response::NotApplicable,
            Some("fine"),
            &CallRef::reply(1),
        )
        .unwrap();
    tell(&engine, &[0, 400]);
    rate_and_close(&engine);
    let round = round_of(&world, first);
    assert_eq!(
        (
            round.answers_listed,
            round.answers_upheld,
            round.answers_unthought
        ),
        (1, 1, 1)
    );
    let health = measure::seat_health(world.begin().as_ref(), &world.config).unwrap();
    assert_eq!(health.len(), 1);
    assert_eq!(
        (
            health[0].answers_shown,
            health[0].answers_changed,
            health[0].answers_stood,
            health[0].answers_unthought
        ),
        (1, 0, 1, 1)
    );
    let warning = health[0].warning.clone().expect("a warning");
    assert!(
        warning.contains("judged with no measured thought: 1 of 1"),
        "{warning}"
    );
}

#[test]
fn r14_1_with_nothing_doubted_no_answers_are_shown_and_an_answer_may_be_judged_between_turns() {
    let world = world(2);
    let a = world.element(ElementKind::Caution, "alpha caution", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let (first, _, _) = open(&engine, INPUT);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::NotApplicable, 1);
    close(&engine);
    let (_, _, frames) = open(&engine, INPUT);
    assert!(answers_frame_of(&frames).is_none(), "{frames:?}");
    assert!(
        frames
            .iter()
            .any(|frame| frame.starts_with("<memory rate>"))
    );
    close(&engine);
    // After the round's last turn has closed and before it is rated, an
    // answer may still be judged: no turn is open, and none is opened.
    let judged = engine
        .amend(
            &session(),
            a.id,
            Some(first),
            Response::Used,
            Some("I did hold back the release on it"),
            &CallRef::default(),
        )
        .unwrap();
    assert_eq!(judged.after, Response::Used);
    assert!(engine.outside_turn(Some(&session())).unwrap());
    assert_eq!(world.occasions(first)[0].response, Some(Response::Used));
    engine.rate(&session(), Rating::Usual).unwrap();
    // The round is closed: there is nothing left to look back at.
    let late = engine.amend(
        &session(),
        a.id,
        Some(first),
        Response::NotApplicable,
        Some("no"),
        &CallRef::default(),
    );
    assert_eq!(refused(late.unwrap_err()).0, ErrorCode::BadArgument);
}

#[test]
fn r14_1_a_judgment_leaves_what_was_answered_since_as_it_is() {
    let world = world(2);
    let a = governed(&world, "alpha way");
    world.age();
    let engine = engine(&world);
    let first = answered_then_deployed(&engine, a.id, Response::NotApplicable);
    open(&engine, INPUT);
    // In the turn now open it is set aside again, truly this time; then
    // the earlier answer is corrected.
    tell(&engine, &[100]);
    engine
        .respond(
            &session(),
            a.id,
            &response(Response::NotApplicable, None),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(world.node(a.node).na_run, 2);
    let judged = engine
        .amend(
            &session(),
            a.id,
            None,
            Response::Declined,
            Some("I deployed without the check"),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(
        judged.turn, first,
        "the answer of the open turn is not what is judged"
    );
    // The rest stands: the later answer gave it. The run is what has been
    // answered since the one corrected.
    assert!(world.begin().rest(a.node, &session()).unwrap().is_some());
    assert_eq!(world.node(a.node).na_run, 1);
    assert_eq!(judged.na_run, 1);
    // Judged again, the answer is counted once.
    engine
        .amend(
            &session(),
            a.id,
            Some(first),
            Response::Declined,
            Some("as said"),
            &CallRef::reply(1),
        )
        .unwrap();
    let round = round_of(&world, first);
    assert_eq!((round.answers_amended, round.answers_upheld), (1, 0));
}

#[test]
fn r14_1_a_count_is_doubted_once_and_a_judged_one_is_settled() {
    let mut world = world(3);
    world.config.na_fade = 2;
    world.config.rest = 1;
    let a = world.element(ElementKind::Caution, "alpha caution", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let mut turns = Vec::new();
    for _ in 0..2 {
        let (turn, _, _) = open(&engine, INPUT);
        turns.push(turn);
        tell(&engine, &[100]);
        engine
            .respond(
                &session(),
                a.id,
                &response(Response::NotApplicable, None),
                &CallRef::reply(1),
            )
            .unwrap();
        close(&engine);
    }
    let (third, _, frames) = open(&engine, INPUT);
    let shown = answers_frame_of(&frames).expect("answers to look back at");
    // Listed once, at the latest answer.
    assert_eq!(shown.lines().count(), 4, "{shown}");
    assert!(
        shown.contains(&format!("t{} caution", turns[1].get())),
        "{shown}"
    );
    engine
        .amend(
            &session(),
            a.id,
            None,
            Response::NotApplicable,
            Some("another queue altogether"),
            &CallRef::reply(1),
        )
        .unwrap();
    // The doubt was the count, and it has been answered: the earlier
    // answer of the same run is not brought up in its place.
    let again = engine.prompt_point(third).unwrap();
    assert!(
        answers_frame_of(&again.frames).is_none(),
        "{:?}",
        again.frames
    );
}

#[test]
fn r14_1_naming_an_element_twice_is_no_batch_and_the_action_it_was_shown_at_is_no_evidence() {
    let world = world(2);
    // Called by its tool alone: it is shown at the action, and the action
    // then goes ahead.
    let at_action = world.element(
        ElementKind::Caution,
        "alpha caution",
        &[(TriggerType::Tool, "Deploy")],
    );
    let named = world.element(ElementKind::Caution, "beta caution", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let (first, offered, _) = open(&engine, INPUT);
    assert_eq!(offered, vec![named.node]);
    tell(&engine, &[100]);
    answer(
        &engine,
        &[named.id, named.id, named.id],
        Response::NotApplicable,
        1,
    );
    let acted = engine
        .act(&session(), "Deploy", &[], &CallRef::reply(1))
        .unwrap();
    assert_eq!(acted.point.outcome.offered, vec![at_action.node]);
    engine.shown(acted.point.outcome.point).unwrap();
    answer(&engine, &[at_action.id], Response::NotApplicable, 1);
    engine.acted(acted.turn, acted.index, false).unwrap();
    close(&engine);
    let said = world.occasions(first);
    let of = |node: NodeId| said.iter().find(|o| o.node == node).unwrap();
    assert_eq!(of(named.node).answered_with, 1);
    assert!(of(at_action.node).action_ref.is_some());
    let (_, _, frames) = open(&engine, INPUT);
    assert!(answers_frame_of(&frames).is_none(), "{frames:?}");
}

#[test]
fn r14_3_an_element_merged_since_the_turn_is_one_node_of_its_context() {
    let world = world(2);
    // Written in this order, so that the kept element's node comes before
    // the others of the turn's context.
    world.element(ElementKind::Fact, "first of all", &PUBLISH);
    let keep = world.element(
        ElementKind::Procedure,
        "the kept way",
        &[(TriggerType::Keyword, "elsewhere")],
    );
    let c = world.element(ElementKind::Procedure, "gamma way", &PUBLISH);
    let drop = world.element(ElementKind::Procedure, "the dropped way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let trigger = trigger_of(&world, c.node);
    let before = world.weight(c.node, trigger);
    open(&engine, INPUT);
    tell(&engine, &[300]);
    answer(&engine, &[c.id], Response::Followed, 1);
    tell(&engine, &[300, 300]);
    answer(&engine, &[drop.id], Response::Followed, 2);
    tell(&engine, &[300, 300, 400]);
    close(&engine);
    engine
        .merge(None, keep.id, drop.id, None, &CallRef::default())
        .expect("a merge");
    open(&engine, "nothing of this");
    rate_and_close(&engine);
    // What `c` gained is shared among the nodes of its turn's context,
    // and the merged element is one of them, once: it takes what the
    // trigger takes.
    let to_trigger = world.weight(c.node, trigger) - before;
    assert!(to_trigger > 0.0);
    assert!(
        close_to(world.weight(c.node, keep.node), to_trigger),
        "{} and {to_trigger}",
        world.weight(c.node, keep.node)
    );
}
