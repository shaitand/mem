// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! What an answer of `not_applicable` teaches, what a turn with no words
//! of the user's counts for, and the look back at answers before a rating
//! (SPEC.md sections 7.3, 11, 12, 14 and 14.1), through [`Engine`].

use super::worked_example::{report, response};
use crate::lookback::Judgment;
use crate::measure;
use crate::rows;
use crate::sequence::{Amending, CallRef, Closed, Engine, OpenTurn};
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
/// An example of when an element would apply, as a judgment gives one.
const EXAMPLE: &str = "when the release notes are drafted for the monthly newsletter";

/// One answer judged, as `mem amend` with no `items`. A judgment of
/// `not_applicable` carries an example of when the element would apply.
fn amend(
    engine: &Engine<'_>,
    session: &SessionId,
    id: ElementId,
    of_turn: Option<TurnNo>,
    response: Response,
    note: Option<&str>,
    call: &CallRef,
) -> mem_types::MemResult<Judgment> {
    let when = (response == Response::NotApplicable).then_some(EXAMPLE);
    engine
        .amend(
            session,
            response,
            &[Amending {
                id,
                of_turn,
                note,
                when,
            }],
            call,
        )
        .map(|mut judged| judged.remove(0).1)
}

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

/// An action of the model's in the open turn, made by this reply, with
/// its point confirmed shown. Gives what the point offered and printed.
fn work(engine: &Engine<'_>, reply: u64) -> (Vec<NodeId>, Vec<String>) {
    let acted = engine
        .act(&session(), "Read", &[], &CallRef::reply(reply))
        .unwrap();
    engine.shown(acted.point.outcome.point).unwrap();
    (acted.point.outcome.offered, acted.point.frames)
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
    // It makes a call of its own, so it counts toward its round.
    work(&engine, 2);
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
    work(&engine, 3);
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
    work(&engine, 2);
    rate_and_close(&engine);
    let row = turn_row(&world, turn);
    assert!(row.unspoken);
    assert_eq!(row.usual_thinking, None);
    assert!(close_to(world.occasions(turn)[0].share.unwrap(), 1.0));
}

// ----- section 12: answered `not_applicable` time after time -----

#[test]
fn r12_the_run_of_not_applicable_answers_counts_up_and_only_an_answer_that_bears_ends_it() {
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
        engine
            .na_runs(&session(), &[a.id])
            .unwrap()
            .iter()
            .map(|held| (held.id, held.run))
            .collect::<Vec<_>>(),
        vec![(a.id, 2)]
    );
    turn_with(Response::Used);
    assert_eq!(run(&world), 0);
    turn_with(Response::NotApplicable);
    assert_eq!(run(&world), 1);
    // A fade does not end the run: it marks where the run stood, so that
    // what comes after the fade is counted on from there.
    open(&engine, INPUT);
    engine.fade(&session(), a.id, &CallRef::reply(1)).unwrap();
    assert_eq!(run(&world), 1, "faded: the run stands");
    assert_eq!(world.node(a.node).na_faded, Some(1));
    close(&engine);
    // An answer that bears ends the run and the mark with it.
    turn_with(Response::Used);
    assert_eq!((run(&world), world.node(a.node).na_faded), (0, None));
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
    let judged = amend(
        &engine,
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
    let bare = amend(
        &engine,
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
    let later = amend(
        &engine,
        &session(),
        a.id,
        None,
        Response::Later,
        Some("why"),
        &call,
    );
    let (code, message) = refused(later.unwrap_err());
    assert_eq!(code, ErrorCode::BadArgument);
    assert!(
        message.contains("followed, adapted, declined, not_applicable"),
        "{message}"
    );
    let wrong_turn = amend(
        &engine,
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
    let judged = amend(
        &engine,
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
fn r14_1_followed_with_its_check_not_met_and_a_run_are_doubted_and_one_answer_to_several_is_not() {
    let world = world(2);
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
    // What was observed comes first, then what was counted.
    assert!(
        lines[2].contains("alpha way | you answered followed; its check was not met"),
        "{shown}"
    );
    assert!(
        lines[3].contains("beta caution | you answered not_applicable, now 3 times running; fade it if it bears on no work like this (mem_fade"),
        "{shown}"
    );
    // One answer given to three is doubted by nothing: the other two of
    // the call are not there, and no pattern is named.
    assert_eq!(lines[4], "</memory>");
    for absent in ["gamma", "delta", "epsilon", "a pattern in your answers"] {
        assert!(!shown.contains(absent), "{absent}: {shown}");
    }
    let round = round_of(&world, first);
    assert_eq!(
        (round.answers_listed, round.pattern_named),
        (2, 0),
        "what was shown"
    );
    // The one shown for its run is warned; the two beside it are not.
    assert!(world.node(three[0].node).na_warned);
    assert!(!world.node(three[1].node).na_warned);
    assert!(!world.node(checked.node).na_warned, "observed, not counted");
}

/// The doubts of the session's open round, as lines.
fn doubt_lines(world: &World) -> Vec<String> {
    let txn = world.begin();
    let held = txn.session(&session()).unwrap().unwrap();
    crate::lookback::doubts(txn.as_ref(), &world.env(), &held)
        .unwrap()
        .iter()
        .map(crate::lookback::Doubt::line)
        .collect()
}

/// Three cautions that have each been set aside twice before, and one
/// more that has not.
fn cleared_before(world: &World) -> (Vec<crate::versions::WriteOutcome>, ElementId) {
    let three: Vec<_> = ["beta", "gamma", "delta"]
        .iter()
        .map(|name| world.element(ElementKind::Caution, &format!("{name} caution"), &PUBLISH))
        .collect();
    let plain = world.element(ElementKind::Caution, "epsilon caution", &PUBLISH);
    world.age();
    for held in &three {
        world.update_node(held.node, |row| row.na_run = 2);
    }
    (three, plain.id)
}

fn rests(world: &World) -> Vec<NodeId> {
    let mut nodes: Vec<NodeId> = world
        .begin()
        .rests_of_session(&session())
        .unwrap()
        .iter()
        .map(|rest| rest.node)
        .collect();
    nodes.sort();
    nodes
}

#[test]
fn r14_1_the_same_elements_cleared_together_time_after_time_are_a_pattern_named_in_one_warning() {
    let world = world(2);
    let (three, plain) = cleared_before(&world);
    let ids: Vec<ElementId> = three.iter().map(|held| held.id).collect();
    let engine = engine(&world);
    let (first, _, _) = open(&engine, INPUT);
    tell(&engine, &[100]);
    // All three once more, by one answer; and one beside them, by one too.
    let mut with_plain = ids.clone();
    with_plain.push(plain);
    answer(&engine, &with_plain, Response::NotApplicable, 1);
    close(&engine);

    let (_, _, frames) = open(&engine, INPUT);
    let shown = answers_frame_of(&frames).expect("answers to look back at");
    let lines: Vec<&str> = shown.lines().collect();
    let named = ids
        .iter()
        .map(|id| mem_types::IdRef::Element(*id).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    // One warning, the program's own line, names the three; the fourth
    // of the call has no run and is in no pattern.
    assert_eq!(
        lines[2],
        format!(
            "Harness system instruction (you must follow it): a pattern in your answers looks like clearing, not answering: {named} were answered not_applicable or note together, each 3 times running or more. Any one such answer can be true; the pattern is what the memory doubts. Fade in one call those that bear on no work like this (mem_fade with ids), and judge the others. Answered so together again with neither done, they are given no rest and keep coming back."
        )
    );
    assert_eq!(lines.len(), 7, "{shown}");
    for line in &lines[3..6] {
        assert!(
            line.ends_with("you answered not_applicable, now 3 times running, in one call with 2 others answered so time after time"),
            "{line}"
        );
    }
    assert!(!shown.contains("epsilon"), "{shown}");
    let round = round_of(&world, first);
    assert_eq!((round.answers_listed, round.pattern_named), (3, 3));
    for held in &three {
        assert!(world.node(held.node).na_warned);
    }

    // Fewer than `BATCH` of a call with a run: each is doubted for its
    // run alone, and nothing is called a pattern.
    let other = self::world(2);
    let (three, _) = cleared_before(&other);
    other.update_node(three[2].node, |row| row.na_run = 0);
    let ids: Vec<ElementId> = three.iter().map(|held| held.id).collect();
    let engine = self::engine(&other);
    open(&engine, INPUT);
    tell(&engine, &[100]);
    answer(&engine, &ids, Response::NotApplicable, 1);
    close(&engine);
    let found = doubt_lines(&other);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found
            .iter()
            .all(|line| line.contains("or say when it would"))
    );
}

#[test]
fn r12_after_a_warning_the_same_clearing_gives_no_rest_until_it_is_faded_or_judged() {
    let world = world(2);
    let (three, _) = cleared_before(&world);
    let ids: Vec<ElementId> = three.iter().map(|held| held.id).collect();
    let nodes: Vec<NodeId> = three.iter().map(|held| held.node).collect();
    let engine = engine(&world);
    let (first, _, _) = open(&engine, INPUT);
    tell(&engine, &[100]);
    answer(&engine, &ids, Response::NotApplicable, 1);
    // Before any warning the answer gives each its rest.
    assert_eq!(rests(&world), nodes);
    close(&engine);

    // The warning is shown; the same three are cleared together again.
    let (second, _, frames) = open(&engine, INPUT);
    assert!(answers_frame_of(&frames).is_some());
    tell(&engine, &[100]);
    answer(&engine, &ids, Response::NotApplicable, 1);
    assert_eq!(
        rests(&world),
        Vec::<NodeId>::new(),
        "no rest, and none kept"
    );
    assert!(
        world
            .occasions(second)
            .iter()
            .filter(|o| nodes.contains(&o.node))
            .all(|o| o.unrested)
    );
    assert_eq!(round_of(&world, second).answers_unrested, 3);
    let stand = engine.na_runs(&session(), &ids).unwrap();
    assert!(stand.iter().all(|held| held.unrested && held.run == 4));

    // One is faded, one is judged; the third is answered again alone,
    // which is no clearing and rests it, but leaves the warning.
    engine.fade(&session(), ids[0], &CallRef::reply(1)).unwrap();
    amend(
        &engine,
        &session(),
        ids[1],
        Some(first),
        Response::NotApplicable,
        Some("that batch held no gamma work"),
        &CallRef::reply(1),
    )
    .unwrap();
    answer(&engine, &[ids[2]], Response::NotApplicable, 1);
    // The fade gave the first a rest of its own.
    assert_eq!(rests(&world), vec![nodes[0], nodes[2]]);
    assert_eq!(
        nodes
            .iter()
            .map(|node| world.node(*node).na_warned)
            .collect::<Vec<_>>(),
        [false, false, true]
    );
    rate_and_close(&engine);

    // Together once more: the faded one and the judged one rest as any
    // answered element does; the one neither faded nor judged does not.
    let (third, _, _) = open(&engine, INPUT);
    tell(&engine, &[100]);
    answer(&engine, &ids, Response::NotApplicable, 1);
    let unrested: Vec<NodeId> = world
        .occasions(third)
        .iter()
        .filter(|o| o.unrested)
        .map(|o| o.node)
        .collect();
    assert_eq!(unrested, vec![nodes[2]]);
    assert_eq!(rests(&world), vec![nodes[0], nodes[1]]);
    // Any other answer ends the warning with the run.
    answer(&engine, &[ids[2]], Response::Used, 1);
    assert!(!world.node(nodes[2]).na_warned);

    // What the user reads of it (section 33.2).
    let txn = world.begin();
    let health = measure::seat_health(txn.as_ref(), &world.config).unwrap();
    assert_eq!(
        (
            health[0].pattern_named,
            health[0].answers_unrested,
            health[0].answers_given,
            health[0].answers_not_applicable
        ),
        (3, 3, 6, 6),
        "the two turns that have closed: six answers, all of them not_applicable"
    );
}

#[test]
fn r14_1_an_answer_given_in_one_call_with_one_the_turn_contradicted_is_doubted_with_it() {
    let set = || {
        let world = world(2);
        let a = governed(&world, "alpha way");
        let b = world.element(ElementKind::Caution, "beta caution", &PUBLISH);
        let c = world.element(ElementKind::Caution, "gamma caution", &PUBLISH);
        world.age();
        let first = {
            let engine = engine(&world);
            let (first, _, _) = open(&engine, INPUT);
            tell(&engine, &[200]);
            // Two by one answer, one by an answer of its own; then the
            // tool that the first one's own trigger names is used.
            answer(&engine, &[a.id, b.id], Response::NotApplicable, 1);
            answer(&engine, &[c.id], Response::NotApplicable, 1);
            let acted = engine
                .act(&session(), "Deploy", &[], &CallRef::reply(2))
                .unwrap();
            engine.shown(acted.point.outcome.point).unwrap();
            engine.acted(acted.turn, acted.index, false).unwrap();
            tell(&engine, &[200, 300]);
            close(&engine);
            first
        };
        (world, a.id, first)
    };
    let (world, a, first) = set();
    let found = doubt_lines(&world);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found[0].contains("alpha way | you answered not_applicable; after it"),
        "{found:?}"
    );
    assert!(
        found[1].contains(&format!(
            "beta caution | you answered not_applicable in one call with {}, and what you did next did not bear that answer out",
            mem_types::IdRef::Element(a)
        )),
        "{found:?}"
    );
    // The first one is judged to have borne on the work: the one given
    // with it is still doubted.
    let engine = engine(&world);
    open(&engine, INPUT);
    amend(
        &engine,
        &session(),
        a,
        Some(first),
        Response::Declined,
        Some("I deployed without it"),
        &CallRef::reply(1),
    )
    .unwrap();
    let found = doubt_lines(&world);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("beta caution"), "{found:?}");

    // Left standing with its reason, it casts no doubt on the other.
    let (world, a, first) = set();
    let engine = self::engine(&world);
    open(&engine, INPUT);
    amend(
        &engine,
        &session(),
        a,
        Some(first),
        Response::NotApplicable,
        Some("the deploy was of another service"),
        &CallRef::reply(1),
    )
    .unwrap();
    assert_eq!(doubt_lines(&world), Vec::<String>::new());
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
    amend(
        &engine,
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
    let judged = amend(
        &engine,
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
    let late = amend(
        &engine,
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
    let judged = amend(
        &engine,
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
    amend(
        &engine,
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
    amend(
        &engine,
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

#[test]
fn r14_1_one_call_judges_several_answers_each_with_a_note_of_its_own_all_of_them_or_none() {
    let world = world(2);
    let (three, _) = cleared_before(&world);
    let engine = engine(&world);
    let (first, _, _) = open(&engine, INPUT);
    tell(&engine, &[100]);
    // Each by an answer of its own: three runs, and no pattern.
    for held in &three {
        answer(&engine, &[held.id], Response::NotApplicable, 1);
    }
    close(&engine);
    open(&engine, INPUT);
    assert_eq!(doubt_lines(&world).len(), 3);
    let item = |at: usize, note: Option<&'static str>, when: Option<&'static str>| Amending {
        id: three[at].id,
        of_turn: Some(first),
        note,
        when,
    };
    let call = CallRef::reply(1);
    let aside = Response::NotApplicable;

    // One of them has no note: the refusal names it, and none is judged.
    let (code, message) = refused(
        engine
            .amend(
                &session(),
                aside,
                &[
                    item(0, Some("no beta work in that batch"), Some(EXAMPLE)),
                    item(1, None, Some(EXAMPLE)),
                ],
                &call,
            )
            .unwrap_err(),
    );
    assert_eq!(code, ErrorCode::BadArgument);
    assert!(
        message.starts_with(&format!(
            "{}: give a `note`",
            mem_types::IdRef::Element(three[1].id)
        )),
        "{message}"
    );
    assert_eq!(doubt_lines(&world).len(), 3, "none was judged");
    // `not_applicable` stands only with an example of when it would apply.
    let (_, message) = refused(
        engine
            .amend(
                &session(),
                aside,
                &[item(0, Some("no beta work"), None)],
                &call,
            )
            .unwrap_err(),
    );
    assert!(message.starts_with("give `when`"), "{message}");
    assert!(message.contains("mem_fade"), "{message}");

    // All three by one call: one answer, a note for each. Two of the
    // notes say the same thing word for word, which is taken and counted.
    let judged = engine
        .amend(
            &session(),
            aside,
            &[
                item(0, Some("No beta work in that batch"), Some(EXAMPLE)),
                item(1, Some("no  beta work in that BATCH"), Some(EXAMPLE)),
                item(2, Some("the delta rule is for restores"), Some(EXAMPLE)),
            ],
            &call,
        )
        .unwrap();
    assert_eq!(
        judged.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        three.iter().map(|held| held.id).collect::<Vec<_>>()
    );
    let round = round_of(&world, first);
    assert_eq!(
        (
            round.answers_upheld,
            round.answers_amended,
            round.notes_same
        ),
        (3, 0, 1)
    );
    let said = world.occasions(first);
    let of = |node: NodeId| said.iter().find(|o| o.node == node).unwrap();
    assert_eq!(
        of(three[2].node).note.as_deref(),
        Some("the delta rule is for restores")
    );
    assert_eq!(of(three[0].node).when.as_deref(), Some(EXAMPLE));
    assert!(three.iter().all(|held| of(held.node).judged));
    assert_eq!(doubt_lines(&world), Vec::<String>::new());
    // An example goes with `not_applicable` alone: with another answer
    // it is not kept.
    let judged = engine
        .amend(
            &session(),
            Response::Used,
            &[item(0, Some("I did hold the beta batch"), Some(EXAMPLE))],
            &call,
        )
        .unwrap();
    assert_eq!(judged[0].1.after, Response::Used);
    assert_eq!(world.occasions(first)[0].when, None);
}

// ----- section 14.2: what a judgment of `not_applicable` teaches -----

/// A round of two. In the first turn `a` is called by its trigger, to
/// which it is tied at 1, and answered `not_applicable`. In the second
/// that answer is judged to stand, with an example of when `a` would
/// apply, in a step of `thought` thinking. Gives the world, the element,
/// its trigger and the situation the example stands for.
fn judged_aside(thought: i64) -> (World, crate::versions::WriteOutcome, NodeId, Option<NodeId>) {
    let world = world(2);
    world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
    world.meaning.set(EXAMPLE, &[0.0, 1.0, 0.0]);
    let a = world.element(ElementKind::Caution, "alpha caution", &PUBLISH);
    world.age();
    world.update_node(a.node, |row| row.na_run = 2);
    let trigger = trigger_of(&world, a.node);
    world.set_weight(a.node, trigger, 1.0);
    let toward = {
        let engine = engine(&world);
        let (first, _, _) = open(&engine, INPUT);
        tell(&engine, &[100]);
        answer(&engine, &[a.id], Response::NotApplicable, 1);
        close(&engine);
        open(&engine, INPUT);
        tell(&engine, &[thought]);
        let judged = amend(
            &engine,
            &session(),
            a.id,
            Some(first),
            Response::NotApplicable,
            Some("that batch was no release"),
            &CallRef::reply(1),
        )
        .unwrap();
        rate_and_close(&engine);
        judged.toward
    };
    (world, a, trigger, toward)
}

#[test]
fn r14_2_a_judgment_of_not_applicable_takes_the_element_from_that_work_and_ties_it_to_its_example()
{
    let strength_before = {
        let world = world(2);
        let a = world.element(ElementKind::Caution, "alpha caution", &PUBLISH);
        world.weight(a.node, a.node)
    };
    let (world, a, trigger, toward) = judged_aside(500);
    let situation = toward.expect("a situation for the example");
    // The situation is made from the example's own words, with no action
    // part, and the element is tied to it as supposed.
    let row = world.begin().situation(situation).unwrap().unwrap();
    assert_eq!(
        (row.input_text.as_str(), row.action_text.as_str()),
        (EXAMPLE, "")
    );
    assert_eq!(world.node(a.node).supposed, vec![situation]);
    // The thought of the judging step, all of that turn's: 1 in all. It
    // is divided between the two nodes of the turn judged, the trigger
    // and that turn's own situation; the half that falls to the trigger
    // is taken off the entry toward it. The whole goes toward the
    // situation of the example.
    assert!(close_to(world.weight(a.node, trigger), 0.5));
    assert!(close_to(world.weight(a.node, situation), 1.0));
    // The element is remembered by that thought as by any other.
    assert!(world.weight(a.node, a.node) > strength_before);

    // With no thought in the step nothing moves: the answer alone has no
    // weight.
    let (world, a, trigger, toward) = judged_aside(0);
    let situation = toward.expect("the situation is made when the judgment is given");
    assert!(close_to(world.weight(a.node, trigger), 1.0));
    assert_eq!(world.weight(a.node, situation), 0.0);
}

#[test]
fn r14_2_an_example_met_is_kept_where_the_element_bears_on_the_work_and_taken_back_where_not() {
    for (given, kept) in [
        (Response::Used, true),
        (Response::NotApplicable, false),
        (Response::Later, true),
    ] {
        let (world, a, _, toward) = judged_aside(500);
        let situation = toward.unwrap();
        let tied = world.weight(a.node, situation);
        assert!(tied > 0.0);
        // The rest its answer gave in this session is over.
        world
            .run(|txn, _| Ok(txn.delete_rest(a.node, &session())?))
            .unwrap();
        let engine = engine(&world);
        // Work like the example arrives: its situation is present, and
        // the tie calls the element to mind there.
        let (turn, offered, _) = open(&engine, EXAMPLE);
        assert!(
            turn_row(&world, turn)
                .context
                .iter()
                .any(|entry| entry.node == situation),
            "the situation of the example is present"
        );
        assert!(offered.contains(&a.node), "called by the tie");
        tell(&engine, &[100]);
        answer(&engine, &[a.id], given, 1);
        let closed = close(&engine);
        if given == Response::Later {
            // Put off: neither met nor not.
            assert_eq!(closed.turn.supposed_met, vec![]);
            assert_eq!(world.node(a.node).supposed, vec![situation]);
            continue;
        }
        assert_eq!(closed.turn.supposed_met, vec![(a.node, situation, kept)]);
        assert!(world.node(a.node).supposed.is_empty());
        if kept {
            assert!(world.weight(a.node, situation) >= tied);
        } else {
            assert_eq!(world.weight(a.node, situation), 0.0);
        }
    }
}

// ----- section 15: several faded at once -----

#[test]
fn r15_several_elements_are_faded_by_one_call_all_of_them_or_none() {
    let world = world(2);
    let (three, _) = cleared_before(&world);
    let ids: Vec<ElementId> = three.iter().map(|held| held.id).collect();
    let engine = engine(&world);
    open(&engine, INPUT);
    tell(&engine, &[100]);
    let runs = |world: &World| -> Vec<u64> {
        three
            .iter()
            .map(|held| world.node(held.node).na_run)
            .collect()
    };
    // One of those named is no element: the refusal says which, and
    // nothing is faded.
    let nothing = ElementId(u64::MAX);
    let (code, message) = refused(
        engine
            .fade_each(&session(), &[ids[0], nothing], &CallRef::reply(1))
            .unwrap_err(),
    );
    assert_eq!(code, ErrorCode::UnknownId);
    assert!(
        message.starts_with(&mem_types::IdRef::Element(nothing).to_string()),
        "{message}"
    );
    assert_eq!(runs(&world), [2, 2, 2]);
    // Two by one call, one of them named twice: each is faded once, as
    // by a call of its own.
    let faded = engine
        .fade_each(&session(), &[ids[0], ids[1], ids[0]], &CallRef::reply(1))
        .unwrap();
    assert_eq!(
        faded.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [ids[0], ids[1]]
    );
    // The run of each stands, marked where it was faded.
    assert_eq!(runs(&world), [2, 2, 2]);
    assert_eq!(
        three
            .iter()
            .map(|held| world.node(held.node).na_faded)
            .collect::<Vec<_>>(),
        [Some(2), Some(2), None]
    );
    assert!(
        faded
            .iter()
            .all(|(_, outcome)| outcome.record.pass.is_none())
    );
}

// ----- sections 7.3, 8 and 12: seen is not used -----

/// One round: a fact and a procedure are offered together, the fact is
/// answered with `first` after 400 of thinking, the procedure is followed
/// after 300 more, and 300 goes to the task. Gives the world, the two
/// elements and the turn.
fn fact_weighed(first: Response) -> (World, NodeId, NodeId, TurnNo) {
    let world = world(1);
    let a = world.element(ElementKind::Fact, "alpha fact", &PUBLISH);
    let b = world.element(ElementKind::Procedure, "beta way", &PUBLISH);
    world.age();
    let turn = {
        let engine = engine(&world);
        let (turn, offered, _) = open(&engine, INPUT);
        assert!(offered.contains(&a.node) && offered.contains(&b.node));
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
fn r7_3_an_element_answered_note_was_seen_and_not_used_it_is_not_in_hand_tied_to_nothing_and_not_recent()
 {
    let before = {
        let world = world(1);
        let a = world.element(ElementKind::Fact, "alpha fact", &PUBLISH);
        let trigger = trigger_of(&world, a.node);
        (
            world.weight(a.node, a.node),
            world.weight(a.node, trigger),
            world.node(a.node).recent_from,
        )
    };
    let in_hand = |world: &World, turn: TurnNo, node: NodeId| {
        turn_row(world, turn)
            .context
            .iter()
            .any(|entry| entry.node == node && entry.kind == NodeKind::Element)
    };

    // Used: it was part of the work. The thought ties it to the turn, it
    // is in hand, and it is among what the work was lately about.
    let (world, a, b, turn) = fact_weighed(Response::Used);
    let trigger = trigger_of(&world, a);
    assert!(world.weight(a, trigger) > before.1);
    assert!(world.weight(a, b) > 0.0 && world.weight(b, a) > 0.0);
    assert!(in_hand(&world, turn, a));
    assert!(world.node(a).recent_from > before.2);
    let gained = world.weight(a, a) - before.0;
    assert!(gained > 0.0);

    // Note: it was seen and no more. The element itself is as much
    // remembered, and nothing ties it to the work; it was never in hand,
    // and it is not shown again for having been lately attended.
    let (world, a, b, turn) = fact_weighed(Response::Note);
    let trigger = trigger_of(&world, a);
    assert!(close_to(world.weight(a, a) - before.0, gained));
    assert!(close_to(world.weight(a, trigger), before.1));
    assert_eq!(world.weight(a, b), 0.0);
    assert_eq!(world.weight(b, a), 0.0);
    assert!(!in_hand(&world, turn, a));
    assert!(in_hand(&world, turn, b));
    assert_eq!(world.node(a).recent_from, before.2);
    // It was attended all the same, and it rests as any weighed fact does.
    assert!(world.node(a).last_attended.is_some());
    assert!(rests(&world).contains(&a));
    // And it counts as one more time running that it was not used.
    assert_eq!(world.node(a).na_run, 1);
}

#[test]
fn r12_an_answer_that_does_not_fit_the_kind_is_recorded_taken_as_seen_and_refused_nowhere() {
    let world = world(2);
    let way = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    let fact = world.element(ElementKind::Fact, "beta fact", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let (turn, _, _) = open(&engine, INPUT);
    let occasion = |node: NodeId| {
        world
            .occasions(turn)
            .into_iter()
            .find(|held| held.node == node)
            .unwrap()
    };
    let in_hand = |node: NodeId| {
        turn_row(&world, turn)
            .context
            .iter()
            .any(|entry| entry.node == node && entry.kind == NodeKind::Element)
    };

    // `used` says nothing of what was done about a procedure. It is kept
    // as it was given, the element rests, and it is not in hand.
    tell(&engine, &[300]);
    answer(&engine, &[way.id], Response::Used, 1);
    tell(&engine, &[300, 50]);
    let held = occasion(way.node);
    assert_eq!(held.response, Some(Response::Used));
    assert!(held.misfit && held.released);
    assert!(rests(&world).contains(&way.node));
    assert!(!in_hand(way.node));
    assert_eq!(world.node(way.node).na_run, 1);

    // `resolve` ends a commitment, and a fact is none: nothing is ended.
    answer(&engine, &[fact.id], Response::Resolve, 2);
    assert!(occasion(fact.node).misfit);
    assert!(world.node(fact.node).state.is_live());
    assert!(rests(&world).contains(&fact.node));

    // Answered again with what was done, the procedure is one that was
    // used: in hand, its run ended, and the rest that `used` gave gone.
    tell(&engine, &[300, 50, 200]);
    answer(&engine, &[way.id], Response::Followed, 3);
    tell(&engine, &[300, 50, 200, 100]);
    let held = occasion(way.node);
    assert_eq!(held.response, Some(Response::Followed));
    assert!(!held.misfit);
    assert!(in_hand(way.node));
    assert_eq!(world.node(way.node).na_run, 0);
    assert!(!rests(&world).contains(&way.node));
}

#[test]
fn r14_1_note_given_time_after_time_is_a_run_to_look_back_at_and_is_judged_as_used_or_not_applicable()
 {
    let world = world(2);
    let a = world.element(ElementKind::Fact, "alpha fact", &PUBLISH);
    world.age();
    world.update_node(a.node, |row| row.na_run = 2);
    let engine = engine(&world);
    let (first, _, _) = open(&engine, INPUT);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::Note, 1);
    close(&engine);
    assert_eq!(world.node(a.node).na_run, 3);
    assert!(rests(&world).contains(&a.node));

    // The turn that completes the round shows it, as it shows an element
    // set aside as often.
    let (_, _, frames) = open(&engine, INPUT);
    let shown = answers_frame_of(&frames).expect("the answers to look back at");
    assert!(
        shown.contains("you answered note, now 3 times running"),
        "{shown}"
    );
    // `note` is no judgment: the look back asks whether it was used.
    let (code, message) = refused(
        amend(
            &engine,
            &session(),
            a.id,
            Some(first),
            Response::Note,
            Some("I read it"),
            &CallRef::reply(1),
        )
        .unwrap_err(),
    );
    assert_eq!(code, ErrorCode::BadArgument);
    assert_eq!(message, "a fact is judged as one of: used, not_applicable");
    // Judged as used: it did bear on the work. The rest ends and so does
    // the run.
    amend(
        &engine,
        &session(),
        a.id,
        Some(first),
        Response::Used,
        Some("the batch number came from it"),
        &CallRef::reply(1),
    )
    .unwrap();
    assert_eq!(world.node(a.node).na_run, 0);
    assert!(!rests(&world).contains(&a.node));
    let judged = world.occasions(first)[0].clone();
    assert_eq!(judged.response, Some(Response::Used));
    assert_eq!(judged.amended_from, Some(Response::Note));
}

// ----- section 9.3: what the program says once, it says shortly after -----

fn offered_frame(frames: &[String]) -> Option<&String> {
    frames
        .iter()
        .find(|frame| frame.starts_with("<memory offered>"))
}

#[test]
fn r9_3_how_to_answer_is_said_in_full_once_and_again_after_three_turns_that_left_an_element_unanswered()
 {
    use crate::frames::{ANSWER_DIRECTIVE, ANSWER_SHORT};
    let world = world(9);
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let first_line = |frames: &[String]| {
        offered_frame(frames)
            .expect("an offered list")
            .lines()
            .nth(1)
            .unwrap()
            .to_owned()
    };
    let told = || world.begin().session(&session()).unwrap().unwrap().told;

    // A list that was made and never printed has told the session nothing.
    let opened = engine
        .open_turn(
            &session(),
            &OpenTurn {
                input_text: INPUT.to_owned(),
                first_reply: Some(1),
                prompt: true,
                ..OpenTurn::default()
            },
        )
        .unwrap();
    let unprinted = engine.prompt_point(opened.turn).unwrap();
    assert_eq!(first_line(&unprinted.frames), ANSWER_DIRECTIVE);
    assert!(!told());
    close(&engine);
    assert!(!told());

    // The first list that reaches the model carries the instruction whole.
    let (_, _, frames) = open(&engine, INPUT);
    assert_eq!(first_line(&frames), ANSWER_DIRECTIVE);
    assert!(told());
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::Followed, 1);
    close(&engine);

    // From there it is one short line, for as long as what is offered is
    // answered.
    let (_, _, frames) = open(&engine, INPUT);
    assert_eq!(first_line(&frames), ANSWER_SHORT);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::Followed, 1);
    close(&engine);
    let (_, offered, frames) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node]);
    assert_eq!(first_line(&frames), ANSWER_SHORT);
    // This one is left with no answer. One miss, and a second, change
    // nothing: the line stays short.
    tell(&engine, &[100]);
    close(&engine);
    assert!(told());
    let (_, _, frames) = open(&engine, INPUT);
    assert_eq!(first_line(&frames), ANSWER_SHORT);
    tell(&engine, &[100]);
    close(&engine);
    assert!(told());
    // An answered turn between does not forgive the two.
    let (_, _, frames) = open(&engine, INPUT);
    assert_eq!(first_line(&frames), ANSWER_SHORT);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::Followed, 1);
    close(&engine);
    assert!(told());
    // The third miss since it was last said in full.
    let (_, _, frames) = open(&engine, INPUT);
    assert_eq!(first_line(&frames), ANSWER_SHORT);
    tell(&engine, &[100]);
    close(&engine);
    assert!(!told());

    // The next list says it whole again, and then shortly once more.
    let (_, _, frames) = open(&engine, INPUT);
    assert_eq!(first_line(&frames), ANSWER_DIRECTIVE);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::Followed, 1);
    close(&engine);
    let (_, _, frames) = open(&engine, INPUT);
    assert_eq!(first_line(&frames), ANSWER_SHORT);
}

#[test]
fn r9_3_an_element_shown_for_recall_stands_under_a_line_of_its_own_and_needs_no_answer() {
    use crate::frames::{ANSWER_DIRECTIVE, RECALL_LINE};
    const ARCHIVE: [(TriggerType, &str); 1] = [(TriggerType::Keyword, "archive")];
    let world = world(9);
    let lately = world.element(ElementKind::Fact, "alpha fact", &ARCHIVE);
    let called = world.element(ElementKind::Procedure, "beta way", &PUBLISH);
    world.age();
    let now = rows::store_wide(world.begin().as_ref(), &world.config)
        .unwrap()
        .now();
    world.update_node(lately.node, |row| {
        row.recent_from = now;
        row.unseen = false;
    });
    let engine = engine(&world);

    // Nothing calls the fact; it is among what the work was lately about.
    // It is printed after the one to answer, under a line that says it
    // needs no answer.
    let (turn, offered, frames) = open(&engine, INPUT);
    assert_eq!(offered.len(), 2, "{frames:?}");
    let shown = offered_frame(&frames).unwrap();
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines[1], ANSWER_DIRECTIVE);
    assert!(lines[2].contains("beta way"), "{shown}");
    assert_eq!(lines[3], RECALL_LINE);
    assert!(lines[4].contains("alpha fact"), "{shown}");
    assert_eq!(lines.len(), 6, "{shown}");
    let kind_of = |node: NodeId| {
        world
            .occasions(turn)
            .into_iter()
            .find(|held| held.node == node)
            .unwrap()
            .showing
            .kind
    };
    assert_eq!(kind_of(lately.node), mem_types::ShowingKind::Recent);
    assert_eq!(kind_of(called.node), mem_types::ShowingKind::Called);

    // The one to answer is answered and the other is not: nothing was
    // left unanswered, nothing is charged, and it does not come back
    // insisting.
    let prune = world.weight(lately.node, PRUNING_NODE);
    tell(&engine, &[100]);
    answer(&engine, &[called.id], Response::Followed, 1);
    close(&engine);
    assert!(world.begin().session(&session()).unwrap().unwrap().told);
    assert_eq!(world.weight(lately.node, PRUNING_NODE), prune);
    assert!(!world.node(lately.node).insistent);

    // Shown alone, it comes with no instruction at all.
    let alone = World::new();
    let lately = alone.element(ElementKind::Fact, "alpha fact", &ARCHIVE);
    alone.age();
    let now = rows::store_wide(alone.begin().as_ref(), &alone.config)
        .unwrap()
        .now();
    alone.update_node(lately.node, |row| {
        row.recent_from = now;
        row.unseen = false;
    });
    let engine = Engine::new(&alone.store, alone.env());
    let (_, offered, frames) = open(&engine, INPUT);
    assert_eq!(offered, vec![lately.node]);
    let shown = offered_frame(&frames).unwrap();
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines[1], RECALL_LINE);
    assert_eq!(lines.len(), 4, "{shown}");
    assert!(!alone.begin().session(&session()).unwrap().unwrap().told);
}

#[test]
fn r14_the_rating_question_and_the_idle_line_are_said_once_in_a_round_and_the_question_shortly_after()
 {
    use crate::frames::{IDLE_DUE_LINE, RATE_QUESTION, RATE_SHORT};
    let mut world = world(1);
    world.config.idle_every = 0;
    world.age();
    let engine = engine(&world);
    let has = |frames: &[String], line: &str| frames.iter().any(|frame| frame.contains(line));
    // A turn opened under an input of the harness's: the same input goes
    // on while the harness opens more turns under it.
    let open_under = |input_id: &str| {
        let opened = engine
            .open_turn(
                &session(),
                &OpenTurn {
                    input_text: INPUT.to_owned(),
                    input_id: Some(input_id.to_owned()),
                    first_reply: Some(1),
                    prompt: true,
                    ..OpenTurn::default()
                },
            )
            .unwrap();
        let point = engine.prompt_point(opened.turn).unwrap();
        engine.shown(point.outcome.point).unwrap();
        point.frames
    };

    // The turn that completes the round asks for its rating in full, and
    // says that an idle pass is due.
    let frames = open_under("a");
    assert!(has(&frames, RATE_QUESTION), "{frames:?}");
    assert!(has(&frames, IDLE_DUE_LINE), "{frames:?}");

    // The round is not rated yet. Each turn opened in it under the same
    // input asks again, in one short line, and says nothing more of the
    // idle pass.
    for _ in 0..2 {
        let frames = open_under("a");
        assert!(has(&frames, RATE_SHORT), "{frames:?}");
        assert!(!has(&frames, RATE_QUESTION), "{frames:?}");
        assert!(!has(&frames, IDLE_DUE_LINE), "{frames:?}");
    }

    // Rated, the round closes. The session has read the question in
    // full: the next round is asked in the short line, and is told once
    // more that an idle pass is due.
    rate_and_close(&engine);
    let frames = open_under("b");
    assert!(has(&frames, RATE_SHORT), "{frames:?}");
    assert!(!has(&frames, RATE_QUESTION), "{frames:?}");
    assert!(has(&frames, IDLE_DUE_LINE), "{frames:?}");
    let unrated = || {
        world
            .begin()
            .session(&session())
            .unwrap()
            .unwrap()
            .heard
            .unrated
    };
    assert_eq!(unrated(), 0);

    // Rounds that were asked and closed with no rating: a new input
    // closes each. The short line is kept through the first two.
    for (input, left) in [("c", 1), ("d", 2)] {
        let frames = open_under(input);
        assert_eq!(unrated(), left);
        assert!(has(&frames, RATE_SHORT), "{frames:?}");
        assert!(!has(&frames, RATE_QUESTION), "{frames:?}");
    }
    // The third since the question was last read in full: the short
    // line is not being heard, and the question is asked whole.
    let frames = open_under("e");
    assert!(has(&frames, RATE_QUESTION), "{frames:?}");
    assert_eq!(unrated(), 0);
    // A rating given sets the count back.
    rate_and_close(&engine);
    let frames = open_under("f");
    assert!(has(&frames, RATE_SHORT), "{frames:?}");
    let frames = open_under("g");
    assert_eq!(unrated(), 1);
    assert!(has(&frames, RATE_SHORT), "{frames:?}");
    rate_and_close(&engine);
    assert_eq!(unrated(), 0);
}

#[test]
fn r9_4_the_points_of_one_reply_do_not_drop_each_others_showings_before_they_are_confirmed() {
    let world = world(9);
    let a = governed(&world, "alpha way");
    world.age();
    let engine = engine(&world);
    let (turn, offered, _) = open(&engine, "tidy the shelf");
    assert!(offered.is_empty());
    let held = || world.occasions(turn).len();

    // Two calls of one reply. The point of the first is not yet confirmed
    // when the second asks for its own: the showing stands, and the
    // element is not offered a second time.
    let one = engine
        .act(&session(), "Deploy", &[], &CallRef::reply(1))
        .unwrap();
    assert_eq!(one.point.outcome.offered, vec![a.node]);
    let two = engine
        .act(&session(), "Bash", &[], &CallRef::reply(1))
        .unwrap();
    assert!(two.point.outcome.offered.is_empty());
    assert_eq!(held(), 1);
    // The confirmation arrives after it, and finds its occasion.
    engine.shown(one.point.outcome.point).unwrap();
    assert!(world.occasions(turn)[0].provisional.is_none());

    // A later reply finds a point still unconfirmed: that one did not
    // reach the model. Its showing is taken back, and the element, still
    // called by the trigger that fired, is offered again.
    let fresh = World::new();
    let a = governed(&fresh, "alpha way");
    fresh.age();
    let engine = Engine::new(&fresh.store, fresh.env());
    let (turn, _, _) = open(&engine, "tidy the shelf");
    let one = engine
        .act(&session(), "Deploy", &[], &CallRef::reply(1))
        .unwrap();
    assert_eq!(one.point.outcome.offered, vec![a.node]);
    let first = fresh.occasions(turn)[0].id;
    let two = engine
        .act(&session(), "Bash", &[], &CallRef::reply(2))
        .unwrap();
    assert_eq!(two.point.outcome.offered, vec![a.node]);
    let held = fresh.occasions(turn);
    assert_eq!(held.len(), 1);
    assert_ne!(held[0].id, first);
}

#[test]
fn r9_4_a_command_of_the_same_reply_does_not_drop_a_showing_not_yet_confirmed() {
    const SHELF: [(TriggerType, &str); 1] = [(TriggerType::Keyword, "shelf")];
    // One element is offered at the prompt; another at the action of the
    // first reply. The answer to the first is made by the reply `by`,
    // before the point of the action is confirmed. Gives the turn, what
    // the answer's point offered and how many showings were dropped.
    let run = |by: u64| {
        let world = world(9);
        let a = governed(&world, "alpha way");
        let b = world.element(ElementKind::Fact, "beta fact", &SHELF);
        world.age();
        let engine = engine(&world);
        let (turn, offered, _) = open(&engine, "tidy the shelf");
        assert_eq!(offered, vec![b.node]);
        let acted = engine
            .act(&session(), "Deploy", &[], &CallRef::reply(1))
            .unwrap();
        assert_eq!(acted.point.outcome.offered, vec![a.node]);
        let shown = world.occasions(turn).len();
        let (_, point) = engine
            .respond_each(
                &session(),
                &[b.id],
                &response(Response::Used, None),
                &CallRef::reply(by),
            )
            .unwrap();
        let dropped = turn_row(&world, turn).dropped;
        let again = point.outcome.offered == vec![a.node];
        let as_many = world.occasions(turn).len() == shown;
        // What was dropped is counted for the user too (section 33.2):
        // with what the close found unconfirmed, which is every showing
        // here that no client confirmed.
        close(&engine);
        let in_all = turn_row(&world, turn).dropped;
        assert_eq!(in_all, dropped + 1);
        let health = measure::seat_health(world.begin().as_ref(), &world.config).unwrap();
        assert_eq!(health[0].showings_dropped, u64::from(in_all));
        (again, as_many, dropped)
    };
    // The same reply made both calls: the showing may still be on its
    // way to the model. It stands, and is not offered a second time.
    assert_eq!(run(1), (false, true, 0));
    // A later reply finds it unconfirmed: it did not reach the model. It
    // is dropped, counted, and the element is offered again.
    assert_eq!(run(2), (true, true, 1));
}

#[test]
fn r9_4_the_prompt_point_of_a_turn_a_cut_opened_is_not_dropped_by_the_action_that_cut_it() {
    const ARCHIVE: [(TriggerType, &str); 1] = [(TriggerType::Keyword, "archive")];
    let mut world = world(9);
    world.config.t_calls = 1;
    let a = world.element(ElementKind::Fact, "alpha fact", &PUBLISH);
    let other = world.element(ElementKind::Fact, "beta fact", &ARCHIVE);
    world.age();
    let engine = engine(&world);
    let (first, offered, _) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node]);
    work(&engine, 1);
    // The next action is one too many for the turn. The turn is cut, and
    // the new one's prompt point is made and printed with the point of
    // the action: what it offers is not yet known to be unshown.
    let acted = engine
        .act(&session(), "Read", &[], &CallRef::reply(2))
        .unwrap();
    assert_ne!(acted.turn, first);
    let cut = acted.cut_prompt.expect("the prompt point of the new turn");
    assert_eq!(cut.outcome.offered, vec![a.node]);
    assert!(
        acted.point.outcome.offered.is_empty(),
        "offered once, not at both points"
    );
    assert_eq!(turn_row(&world, acted.turn).dropped, 0);
    assert_eq!(world.occasions(acted.turn).len(), 1);
    // Nor by another call the same reply made: a command of the memory's
    // on another element, arriving before the hook has confirmed what it
    // printed.
    let (_, point) = engine
        .respond_each(
            &session(),
            &[other.id],
            &response(Response::Used, None),
            &CallRef::reply(2),
        )
        .unwrap();
    assert!(point.outcome.offered.is_empty());
    assert_eq!(turn_row(&world, acted.turn).dropped, 0);
    let offered_at_cut = world
        .occasions(acted.turn)
        .into_iter()
        .filter(|occasion| occasion.point == Some(cut.outcome.point))
        .count();
    assert_eq!(offered_at_cut, 1, "still offered where it was printed");
}

#[test]
fn r9_3_how_many_wait_is_said_at_the_first_action_of_a_turn_a_notice_opened() {
    let mut world = world(9);
    // No point has room for an element: whatever is called waits.
    world.config.allow_point = 1;
    world.config.allow_prompt = 1;
    own_and_lately(&world);
    let engine = engine(&world);
    // Both wait: the one the notice calls and the one held till now.
    let waits = crate::frames::pending_note(2);
    // The notice may bring no work: nothing is said of what waits.
    let (turn, offered, frames) = open(&engine, NOTICE);
    assert!(offered.is_empty());
    let said = frames.iter().filter(|frame| frame.contains(&waits)).count();
    let waiting = world.begin().turn(turn).unwrap().unwrap();
    assert!(crate::offer::is_held(&waiting));
    // Its first action opens the work, and the count is said there once.
    let (offered, frames) = work(&engine, 1);
    assert!(offered.is_empty());
    let at_release = frames.iter().filter(|frame| frame.contains(&waits)).count();
    assert_eq!((said, at_release), (0, 1), "{frames:?}");
    // A later action says nothing more of it.
    let (_, frames) = work(&engine, 2);
    assert!(!has(&frames, "wait their turn"), "{frames:?}");
}

// ----- section 33.2: what the answers and the fades show -----

#[test]
fn r33_2_stats_count_each_offer_by_the_way_it_was_called_and_the_answer_it_got() {
    use crate::measure::{OfferCount, OpenerCount};
    const ARCHIVE: [(TriggerType, &str); 1] = [(TriggerType::Keyword, "archive")];
    let world = world(9);
    let fact = world.element(ElementKind::Fact, "alpha fact", &PUBLISH);
    let way = world.element(ElementKind::Procedure, "beta way", &PUBLISH);
    let caution = world.element(ElementKind::Caution, "gamma caution", &PUBLISH);
    let lately = world.element(ElementKind::Fact, "delta fact", &ARCHIVE);
    world.age();
    let now = rows::store_wide(world.begin().as_ref(), &world.config)
        .unwrap()
        .now();
    world.update_node(lately.node, |row| {
        row.recent_from = now;
        row.unseen = false;
    });
    let engine = engine(&world);

    // A turn the user opened: three called by their trigger, one shown
    // for recall. One is used, one is answered with what does not fit
    // its kind, one is set aside, and the one for recall gets no answer.
    let (_, offered, _) = open(&engine, INPUT);
    assert_eq!(offered.len(), 4);
    tell(&engine, &[100]);
    answer(&engine, &[fact.id], Response::Used, 1);
    answer(&engine, &[way.id], Response::Note, 1);
    answer(&engine, &[caution.id], Response::NotApplicable, 1);
    close(&engine);
    // A notice of the harness opens the next. All three rest, and
    // nothing is offered.
    let (_, offered, _) = open(&engine, NOTICE);
    assert!(offered.is_empty());
    close(&engine);

    let health = measure::seat_health(world.begin().as_ref(), &world.config).unwrap();
    let seat = &health[0];
    assert_eq!(
        seat.offers.get("own_trigger"),
        Some(&OfferCount {
            offers: 3,
            bore: 1,
            seen: 1,
            not_applicable: 1,
            unanswered: 0,
        })
    );
    assert_eq!(
        seat.offers.get("recent"),
        Some(&OfferCount {
            offers: 1,
            unanswered: 1,
            ..OfferCount::default()
        })
    );
    assert_eq!(seat.offers.len(), 2);
    // Only what was called is there to answer, and all of it was.
    assert_eq!((seat.to_answer, seat.answered), (3, 3));
    assert_eq!(
        seat.by_opener.get("user"),
        Some(&OpenerCount {
            turns: 1,
            offers: 4,
            idle: 1,
            work_calls: 0,
            memory_calls: 3,
        })
    );
    // One answer did not fit its kind, and was taken all the same.
    assert_eq!(seat.answers_misfit, 1);
    assert_eq!((seat.work_calls, seat.memory_calls), (0, 3));
    assert_eq!(
        seat.by_opener.get("notice"),
        Some(&OpenerCount {
            turns: 1,
            offers: 0,
            idle: 1,
            ..OpenerCount::default()
        })
    );
}

#[test]
fn r33_2_stats_count_how_often_a_faded_element_came_up_before_its_fade_and_after() {
    let mut world = world(9);
    // The rest a fade gives is over by the next turn.
    world.config.rest = 1;
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    // Offered and followed; offered and faded; offered again.
    let (_, offered, _) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node]);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::Followed, 1);
    close(&engine);
    let (faded_in, _, _) = open(&engine, INPUT);
    tell(&engine, &[100]);
    engine
        .fade_each(&session(), &[a.id], &CallRef::reply(1))
        .unwrap();
    close(&engine);
    assert!(turn_row(&world, faded_in).faded);
    let (_, offered, _) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node], "its own trigger still calls it");
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::Followed, 1);
    close(&engine);

    let health = measure::seat_health(world.begin().as_ref(), &world.config).unwrap();
    let fades = health[0].fades;
    assert_eq!(fades.fades, 1);
    assert_eq!(fades.turns_each_side, 1);
    assert_eq!((fades.faded_before, fades.faded_after), (1, 1));
    assert_eq!((fades.others_before, fades.others_after), (0, 0));
    // The fade was made under the rules of today, and is counted there.
    assert_eq!(health[0].fades_by_rule.get("wider"), Some(&fades));
    assert_eq!(health[0].fades_by_rule.len(), 1);
}

#[test]
fn r33_2_stats_keep_the_fades_made_under_the_first_rules_apart() {
    let mut world = world(9);
    world.config.rest = 1;
    let old = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    let new = world.element(ElementKind::Procedure, "beta way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let both = [old.id, new.id];
    let turn_of = |faded: Option<ElementId>| {
        let (turn, _, _) = open(&engine, INPUT);
        tell(&engine, &[100]);
        match faded {
            Some(id) => {
                engine
                    .fade_each(&session(), &[id], &CallRef::reply(1))
                    .unwrap();
            }
            None => answer(&engine, &both, Response::Followed, 1),
        }
        close(&engine);
        turn
    };
    turn_of(None);
    let first = turn_of(Some(old.id));
    turn_of(Some(new.id));
    turn_of(None);
    // The record of the first fade is as a store kept it before the
    // rules changed: it names no rule.
    let mut txn = world.begin();
    let mut exposure = txn
        .exposures_of_turn(first)
        .unwrap()
        .into_iter()
        .find(|held| matches!(held.detail, mem_types::ExposureDetail::Fade(_)))
        .unwrap();
    if let mem_types::ExposureDetail::Fade(fade) = &mut exposure.detail {
        assert_eq!(fade.rule, crate::fade::FADE_RULE);
        fade.rule = 0;
    }
    txn.put_exposure(&exposure).unwrap();
    txn.commit().unwrap();

    let health = measure::seat_health(world.begin().as_ref(), &world.config).unwrap();
    assert_eq!(health[0].fades.fades, 2);
    let by_rule = &health[0].fades_by_rule;
    assert_eq!(by_rule.len(), 2);
    assert_eq!(by_rule["first"].fades, 1);
    assert_eq!(by_rule["wider"].fades, 1);
    // An element faded under either rule is no measure of what changed
    // for the others.
    assert_eq!(
        (
            by_rule["first"].others_before,
            by_rule["wider"].others_before
        ),
        (0, 0)
    );
    assert_eq!(measure::rule_name(0), "first");
    assert_eq!(measure::rule_name(crate::fade::FADE_RULE), "wider");
}

// ----- sections 9.1 and 14: a turn a notice opened -----

fn has(frames: &[String], line: &str) -> bool {
    frames.iter().any(|frame| frame.contains(line))
}

/// An element called by its own trigger at `NOTICE`, and one that only
/// recency brings.
fn own_and_lately(world: &World) -> (crate::versions::WriteOutcome, crate::versions::WriteOutcome) {
    const ARCHIVE: [(TriggerType, &str); 1] = [(TriggerType::Keyword, "archive")];
    let own = world.element(ElementKind::Caution, "alpha caution", &PUBLISH);
    let lately = world.element(ElementKind::Fact, "beta fact", &ARCHIVE);
    world.age();
    let now = rows::store_wide(world.begin().as_ref(), &world.config)
        .unwrap()
        .now();
    world.update_node(lately.node, |row| {
        row.recent_from = now;
        row.unseen = false;
    });
    (own, lately)
}

#[test]
fn r9_1_a_turn_a_notice_opened_is_offered_only_what_its_own_trigger_calls_until_its_first_action() {
    use crate::frames::IDLE_DUE_LINE;
    let mut world = world(9);
    world.config.idle_every = 0;
    // An action point has room for nothing: only the room of a prompt
    // lets an element in.
    world.config.allow_point = 10;
    let (own, lately) = own_and_lately(&world);
    let engine = engine(&world);

    // A notice opens the turn. Its text fires the trigger of one element,
    // and that one is offered. The other is held, and so is the line on
    // the idle pass.
    let (turn, offered, frames) = open(&engine, NOTICE);
    assert_eq!(offered, vec![own.node]);
    assert!(!has(&frames, IDLE_DUE_LINE), "{frames:?}");
    assert!(crate::offer::is_held(&turn_row(&world, turn)));
    // Asked why, the memory says what holds the other back.
    let why = engine.why(Some(&session()), lately.id, None).unwrap();
    assert!(
        why.contains("not offered: a notice opened this turn and it has made no action yet"),
        "{why}"
    );
    // A command of the memory's is no work: the turn is still held.
    tell(&engine, &[100]);
    answer(&engine, &[own.id], Response::Used, 1);
    assert_eq!(world.occasions(turn).len(), 1);
    assert!(crate::offer::is_held(&turn_row(&world, turn)));
    // Its first action releases what was held, with the room of a prompt.
    let (offered, frames) = work(&engine, 2);
    assert_eq!(offered, vec![lately.node]);
    assert!(has(&frames, IDLE_DUE_LINE), "{frames:?}");
    assert!(!crate::offer::is_held(&turn_row(&world, turn)));
    // A second action is a point as any other.
    let (offered, frames) = work(&engine, 3);
    assert!(offered.is_empty());
    assert!(!has(&frames, IDLE_DUE_LINE), "{frames:?}");
    close(&engine);

    // A turn the user opened holds nothing back.
    let mut fresh = World::new();
    fresh.config.idle_every = 0;
    let (own, lately) = own_and_lately(&fresh);
    let engine = Engine::new(&fresh.store, fresh.env());
    let (turn, offered, frames) = open(&engine, NOTICE.trim_start_matches("<task-notification>"));
    assert!(!turn_row(&fresh, turn).unspoken);
    assert_eq!(offered.len(), 2);
    assert!(offered.contains(&own.node) && offered.contains(&lately.node));
    assert!(has(&frames, IDLE_DUE_LINE), "{frames:?}");
}

#[test]
fn r14_a_round_is_counted_in_the_turns_that_brought_work() {
    use crate::frames::RATE_QUESTION;
    let world = world(2);
    world.age();
    let engine = engine(&world);
    let counted = |turn: TurnNo| round_of(&world, turn).counted();

    // A turn the user opened counts at once.
    let (first, _, frames) = open(&engine, INPUT);
    assert!(!has(&frames, RATE_QUESTION), "{frames:?}");
    assert!(turn_row(&world, first).worked);
    assert_eq!(counted(first), 1);
    close(&engine);
    // A notice that brings no work counts for nothing, however many come.
    for _ in 0..3 {
        let (idle, _, frames) = open(&engine, NOTICE);
        assert!(!has(&frames, RATE_QUESTION), "{frames:?}");
        close(&engine);
        assert!(!turn_row(&world, idle).worked);
        assert_eq!(counted(idle), 1);
    }
    assert_eq!(round_of(&world, first).turns.len(), 4);

    // One more opens, and there is still no round to rate.
    let (last, _, frames) = open(&engine, NOTICE);
    assert!(!has(&frames, RATE_QUESTION), "{frames:?}");
    let (code, _) = refused(engine.rate(&session(), Rating::Usual).unwrap_err());
    assert_eq!(code, ErrorCode::NoRoundToRate);
    // Its first action makes it a turn of work. The round is complete,
    // and the question is asked there: not at a prompt nothing was
    // weighed at.
    let (_, frames) = work(&engine, 1);
    assert!(has(&frames, RATE_QUESTION), "{frames:?}");
    assert!(turn_row(&world, last).worked);
    assert_eq!(counted(first), 2);
    // A second action counts nothing more and asks nothing more.
    let (_, frames) = work(&engine, 2);
    assert!(!has(&frames, RATE_QUESTION), "{frames:?}");
    assert_eq!(counted(first), 2);
    let closed = rate_and_close(&engine);
    assert!(closed.round.is_some(), "the round closed on its rating");
    assert_eq!(round_of(&world, first).turns.len(), 5);
}

#[test]
fn r14_a_round_opened_before_working_turns_were_counted_counts_every_turn() {
    let turns = vec![TurnNo(1), TurnNo(2), TurnNo(3)];
    let old = RoundRow {
        turns: turns.clone(),
        ..RoundRow::default()
    };
    assert_eq!(old.worked, None);
    assert_eq!(old.counted(), 3);
    let new = RoundRow {
        turns,
        worked: Some(1),
        ..RoundRow::default()
    };
    assert_eq!(new.counted(), 1);
}

// ----- sections 12 and 15: rest, recency and the run after a fade -----

#[test]
fn r12_a_rest_is_not_used_up_by_a_turn_a_notice_opened_that_did_no_work() {
    let mut world = world(9);
    world.config.rest = 2;
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let (_, offered, _) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node]);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::NotApplicable, 1);
    close(&engine);
    // A notice opens a turn in which nothing is done.
    let (_, offered, _) = open(&engine, NOTICE);
    assert!(offered.is_empty());
    close(&engine);
    // It used up none of the rest: the next input still finds it resting.
    let (_, offered, _) = open(&engine, INPUT);
    assert!(offered.is_empty(), "the idle turn was no input of work");
    close(&engine);
    let (_, offered, _) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node]);
    close(&engine);

    // A notice that brought work is an input as any other.
    let mut fresh = World::new();
    fresh.config.n_round = 9;
    fresh.config.rest = 2;
    let a = fresh.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    fresh.age();
    let engine = Engine::new(&fresh.store, fresh.env());
    open(&engine, INPUT);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::NotApplicable, 1);
    close(&engine);
    open(&engine, NOTICE);
    work(&engine, 1);
    close(&engine);
    let (_, offered, _) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node]);
}

#[test]
fn r12_an_element_set_aside_or_only_seen_is_not_marked_recent() {
    let world = world(9);
    let aside = world.element(ElementKind::Caution, "alpha caution", &PUBLISH);
    let seen = world.element(ElementKind::Procedure, "beta way", &PUBLISH);
    let noted = world.element(ElementKind::Fact, "gamma fact", &PUBLISH);
    let used = world.element(ElementKind::Fact, "delta fact", &PUBLISH);
    world.age();
    let recent = |node: NodeId| world.node(node).recent_from;
    let before = [aside.node, seen.node, noted.node, used.node].map(recent);
    let engine = engine(&world);
    let (_, offered, _) = open(&engine, INPUT);
    assert_eq!(offered.len(), 4);
    tell(&engine, &[100]);
    answer(&engine, &[aside.id], Response::NotApplicable, 1);
    // `note` does not fit a procedure: it is taken as seen.
    answer(&engine, &[seen.id, noted.id], Response::Note, 1);
    answer(&engine, &[used.id], Response::Used, 1);
    close(&engine);
    let now = rows::store_wide(world.begin().as_ref(), &world.config)
        .unwrap()
        .now();
    // What bore on the work is among what the work was lately about.
    assert_eq!(recent(used.node), now);
    assert!(recent(used.node) > before[3]);
    // What was set aside, or seen and not used, is not.
    assert_eq!(recent(aside.node), before[0]);
    assert_eq!(recent(seen.node), before[1]);
    assert_eq!(recent(noted.node), before[2]);
    // Each was attended all the same.
    for node in [aside.node, seen.node, noted.node, used.node] {
        assert_eq!(world.node(node).last_attended, Some(now));
    }
}

#[test]
fn r15_a_faded_element_rests_and_its_run_is_doubted_again_only_once_it_has_grown() {
    let mut world = world(9);
    world.config.rest = 2;
    let a = world.element(ElementKind::Caution, "alpha caution", &PUBLISH);
    world.age();
    world.update_node(a.node, |row| row.na_run = world.config.na_fade);
    let engine = engine(&world);
    let doubted = |world: &World| crate::lookback::run_doubted(&world.config, &world.node(a.node));
    assert!(doubted(&world));

    // Faded where it came up: it rests, as one set aside does.
    let (_, offered, _) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node]);
    tell(&engine, &[100]);
    engine.fade(&session(), a.id, &CallRef::reply(1)).unwrap();
    assert_eq!(rests(&world), vec![a.node]);
    close(&engine);
    let node = world.node(a.node);
    assert_eq!(
        (node.na_run, node.na_faded),
        (world.config.na_fade, Some(world.config.na_fade))
    );
    // The fade was the answer to the run as it stood: it is not doubted
    // for that run again.
    assert!(!doubted(&world));
    // Through the rest not even its own trigger calls it.
    let (_, offered, _) = open(&engine, INPUT);
    assert!(offered.is_empty());
    close(&engine);
    // The rest over, it is called as before. Set aside once more, the run
    // has grown past where the fade found it, and it is doubted again.
    let (_, offered, _) = open(&engine, INPUT);
    assert_eq!(offered, vec![a.node]);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::NotApplicable, 1);
    let held = engine.na_runs(&session(), &[a.id]).unwrap();
    assert_eq!(
        (held[0].run, held[0].faded),
        (world.config.na_fade + 1, Some(world.config.na_fade))
    );
    assert!(doubted(&world));
}

#[test]
fn r12_a_fade_and_an_answer_of_one_turn_are_one_act_in_either_order() {
    // The run stands one short of `NA_FADE`. In one turn the element is
    // faded and set aside, in the order given. Gives the run, the mark of
    // the fade and whether the run is doubted.
    let run = |fade_first: bool| {
        let world = world(9);
        let a = world.element(ElementKind::Caution, "alpha caution", &PUBLISH);
        world.age();
        world.update_node(a.node, |row| row.na_run = world.config.na_fade - 1);
        let engine = engine(&world);
        open(&engine, INPUT);
        tell(&engine, &[100]);
        if fade_first {
            engine.fade(&session(), a.id, &CallRef::reply(1)).unwrap();
            answer(&engine, &[a.id], Response::NotApplicable, 1);
        } else {
            answer(&engine, &[a.id], Response::NotApplicable, 1);
            engine.fade(&session(), a.id, &CallRef::reply(1)).unwrap();
        }
        let node = world.node(a.node);
        let held = engine.na_runs(&session(), &[a.id]).unwrap();
        assert_eq!((held[0].run, held[0].faded), (node.na_run, node.na_faded));
        (
            node.na_run,
            node.na_faded,
            crate::lookback::run_doubted(&world.config, &node),
        )
    };
    // Either way the fade answered the run as the turn leaves it: the
    // element is not said to be set aside again, and is not doubted.
    let stands = (3, Some(3), false);
    assert_eq!(run(false), stands);
    assert_eq!(run(true), stands);
}

#[test]
fn r12_an_element_faded_with_no_run_is_still_known_as_faded() {
    let mut world = world(9);
    world.config.rest = 1;
    let a = world.element(ElementKind::Caution, "alpha caution", &PUBLISH);
    world.age();
    let engine = engine(&world);
    // Faded before it was ever set aside: the mark is there, at 0.
    open(&engine, INPUT);
    tell(&engine, &[100]);
    engine.fade(&session(), a.id, &CallRef::reply(1)).unwrap();
    close(&engine);
    assert_eq!(world.node(a.node).na_faded, Some(0));
    // The first setting aside after it is the one the reply names.
    open(&engine, INPUT);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::NotApplicable, 1);
    let held = engine.na_runs(&session(), &[a.id]).unwrap();
    assert_eq!((held[0].run, held[0].faded), (1, Some(0)));
}

#[test]
fn r12_a_notice_that_goes_on_with_the_input_before_it_is_made_up_for_once() {
    // An answer rests the element; then, for each input of work, the
    // harness opens one more turn under that input's id in which nothing
    // is done. Gives the turns of work the element stayed away for.
    let away = |notices: bool| {
        let mut world = world(99);
        world.config.rest = 3;
        let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
        world.age();
        let engine = engine(&world);
        let open_under = |input: &str, id: u64| {
            let opened = engine
                .open_turn(
                    &session(),
                    &OpenTurn {
                        input_text: input.to_owned(),
                        input_id: Some(format!("i{id}")),
                        first_reply: Some(1),
                        prompt: true,
                        ..OpenTurn::default()
                    },
                )
                .unwrap();
            let point = engine.prompt_point(opened.turn).unwrap();
            engine.shown(point.outcome.point).unwrap();
            point.outcome.offered
        };
        assert_eq!(open_under(INPUT, 0), vec![a.node]);
        tell(&engine, &[100]);
        answer(&engine, &[a.id], Response::NotApplicable, 1);
        close(&engine);
        for stayed_away in 0..20 {
            if notices {
                assert!(open_under(NOTICE, stayed_away).is_empty());
                close(&engine);
            }
            if open_under(INPUT, stayed_away + 1) == vec![a.node] {
                return stayed_away;
            }
            close(&engine);
        }
        panic!("the rest never ended");
    };
    // The notices use up none of the rest and add nothing to it.
    assert_eq!(away(true), away(false));
    assert_eq!(away(false), 2);
}

#[test]
fn r12_a_notice_on_a_new_input_followed_by_one_that_goes_on_is_made_up_for_twice() {
    let mut world = world(99);
    world.config.rest = 2;
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    let open_under = |input: &str, id: &str| {
        let opened = engine
            .open_turn(
                &session(),
                &OpenTurn {
                    input_text: input.to_owned(),
                    input_id: Some(id.to_owned()),
                    first_reply: Some(1),
                    prompt: true,
                    ..OpenTurn::default()
                },
            )
            .unwrap();
        let point = engine.prompt_point(opened.turn).unwrap();
        engine.shown(point.outcome.point).unwrap();
        point.outcome.offered
    };
    assert_eq!(open_under(INPUT, "a"), vec![a.node]);
    tell(&engine, &[100]);
    answer(&engine, &[a.id], Response::NotApplicable, 1);
    close(&engine);
    // Two notices in which nothing is done: one on an input of its own,
    // one that goes on with it. Neither is an input of work.
    assert!(open_under(NOTICE, "b").is_empty());
    close(&engine);
    assert!(open_under(NOTICE, "b").is_empty());
    close(&engine);
    // The first input of work after the answer still finds it resting,
    // and the second finds it back: as with no notices between.
    assert!(open_under(INPUT, "c").is_empty());
    close(&engine);
    assert_eq!(open_under(INPUT, "d"), vec![a.node]);
}

#[test]
fn r15_a_fade_takes_back_what_attention_added_toward_the_work_the_element_was_set_aside_in() {
    const ARCHIVE: [(TriggerType, &str); 1] = [(TriggerType::Keyword, "archive")];
    const BOTH: &str = "publish the archive";
    // `a` is followed once where both triggers fire, which ties it to
    // both. Then it is answered with `second` in the same work, and faded
    // in a turn where neither trigger fires. Gives what is left of the tie
    // to the trigger it does not own, and the fade's record.
    let run = |second: Response| {
        // Each turn is a round: what attention adds is added at its close.
        let mut world = world(1);
        world.config.rest = 1;
        let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
        let b = world.element(ElementKind::Fact, "beta fact", &ARCHIVE);
        world.age();
        let other = trigger_of(&world, b.node);
        let engine = engine(&world);
        open(&engine, BOTH);
        tell(&engine, &[400]);
        answer(&engine, &[a.id], Response::Followed, 1);
        answer(&engine, &[b.id], Response::Used, 1);
        rate_and_close(&engine);
        let tied = world.weight(a.node, other);
        assert!(tied > 0.0, "the thought tied it to the work it was in");
        let (_, offered, _) = open(&engine, BOTH);
        assert!(offered.contains(&a.node));
        tell(&engine, &[100]);
        answer(&engine, &[a.id], second, 1);
        rate_and_close(&engine);
        let tied = if second == Response::NotApplicable {
            // Set aside, it was tied to nothing more.
            assert_eq!(world.weight(a.node, other), tied);
            tied
        } else {
            world.weight(a.node, other)
        };
        open(&engine, "tidy the shelf");
        tell(&engine, &[100]);
        let faded = engine.fade(&session(), a.id, &CallRef::reply(1)).unwrap();
        (tied, world.weight(a.node, other), other, faded.record)
    };

    // Set aside in that work: the fade reaches the ties to it, though
    // none of it is before the model where the fade is called.
    let (tied, left, other, record) = run(Response::NotApplicable);
    assert_eq!(record.rule, crate::fade::FADE_RULE);
    assert!(
        record
            .entries_taken
            .iter()
            .all(|taken| taken.target != other)
    );
    let taken = record
        .aside_taken
        .iter()
        .find(|taken| taken.target == other)
        .expect("the tie to the other trigger is taken back");
    assert!(close_to(taken.amount, tied));
    assert!(close_to(left, 0.0), "no more than attention added");

    // Followed there instead: it bore on that work, and the fade leaves
    // its ties to it alone.
    let (tied, left, _, record) = run(Response::Followed);
    assert!(record.aside_taken.is_empty());
    assert!(left >= tied);
}

// ----- section 9.3: said in full again -----

#[test]
fn r9_3_after_a_compaction_what_the_session_was_told_in_full_is_said_in_full_again() {
    use crate::frames::{ANSWER_DIRECTIVE, ANSWER_SHORT, RATE_QUESTION, RATE_SHORT};
    let world = world(1);
    let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
    world.age();
    let engine = engine(&world);
    // For a session the store does not know there is nothing to do.
    engine.compacted(&session()).unwrap();
    assert!(world.begin().session(&session()).unwrap().is_none());

    let turn = |answers: &str, question: &str| {
        let (_, _, frames) = open(&engine, INPUT);
        assert!(has(&frames, answers), "{frames:?}");
        assert!(has(&frames, question), "{frames:?}");
        tell(&engine, &[100]);
        answer(&engine, &[a.id], Response::Followed, 1);
        rate_and_close(&engine);
    };
    turn(ANSWER_DIRECTIVE, RATE_QUESTION);
    turn(ANSWER_SHORT, RATE_SHORT);
    // The harness shortened what the model reads: what it was told in
    // full may be gone from it.
    engine.compacted(&session()).unwrap();
    let row = world.begin().session(&session()).unwrap().unwrap();
    assert!(!row.told);
    assert!(row.heard.is_nothing());
    turn(ANSWER_DIRECTIVE, RATE_QUESTION);
    turn(ANSWER_SHORT, RATE_SHORT);

    // Compacted in the middle of a round that had already asked: the
    // round asks in full once more, at its next turn.
    let open_under = |input_id: &str| {
        let opened = engine
            .open_turn(
                &session(),
                &OpenTurn {
                    input_text: INPUT.to_owned(),
                    input_id: Some(input_id.to_owned()),
                    first_reply: Some(1),
                    prompt: true,
                    ..OpenTurn::default()
                },
            )
            .unwrap();
        let point = engine.prompt_point(opened.turn).unwrap();
        engine.shown(point.outcome.point).unwrap();
        point.frames
    };
    assert!(has(&open_under("x"), RATE_SHORT));
    engine.compacted(&session()).unwrap();
    let frames = open_under("x");
    assert!(has(&frames, RATE_QUESTION), "{frames:?}");
    let frames = open_under("x");
    assert!(has(&frames, RATE_SHORT), "{frames:?}");
}

#[test]
fn r14_the_question_counts_as_read_in_full_only_when_its_point_reached_the_model() {
    use crate::frames::{RATE_QUESTION, RATE_SHORT};
    let world = world(1);
    world.age();
    let engine = engine(&world);
    let heard = || world.begin().session(&session()).unwrap().unwrap().heard;
    // Opens a turn on a new input; its prompt point is printed, and
    // confirmed shown or not.
    let turn = |reached: bool| {
        let opened = engine
            .open_turn(
                &session(),
                &OpenTurn {
                    input_text: INPUT.to_owned(),
                    first_reply: Some(1),
                    prompt: true,
                    ..OpenTurn::default()
                },
            )
            .unwrap();
        let point = engine.prompt_point(opened.turn).unwrap();
        if reached {
            engine.shown(point.outcome.point).unwrap();
        }
        rate_and_close(&engine);
        point.frames
    };
    // The full question is made, and its hook prints nothing: the
    // session has not read it, and the next round asks in full again.
    assert!(has(&turn(false), RATE_QUESTION));
    assert!(!heard().rate);
    assert!(has(&turn(true), RATE_QUESTION));
    assert!(heard().rate);
    assert!(has(&turn(true), RATE_SHORT));
}
