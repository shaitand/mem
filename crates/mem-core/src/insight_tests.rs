// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Growing from experience and seeing why, through [`Engine`]: the marks
//! of a turn, stage E, what a lesson starts with, merging, the same
//! lesson in two scopes, `why`, and measurement health (SPEC.md sections
//! 32 and 33).

use super::scope_tests::{
    PUBLISH, close_to, dump, engine, open_in, part, scope, seen, sid, world, write_in,
};
use super::worked_example::{report, response};
use super::{CallRef, Engine};
use crate::episodes;
use crate::measure;
use crate::testkit::{INPUT, World, at_cos};
use crate::versions::{ReviseInput, WriteInput};
use mem_types::{
    ElementId, ElementKind, ElementState, ErrorCode, IdRef, IdleStage, MemError, NodeId,
    PRUNING_NODE, Rating, Response, Row, ScopeId, SessionId, StoreWide, Table, TriggerType, TurnNo,
    TurnRow,
};
use std::collections::BTreeMap;

const QUIET: &str = "nothing that calls anything";

fn code_of<T: std::fmt::Debug>(outcome: mem_types::MemResult<T>) -> ErrorCode {
    match outcome {
        Err(MemError::Refused { code, .. }) => code,
        other => panic!("not a refusal: {other:?}"),
    }
}

fn turn_row(world: &World, turn: TurnNo) -> TurnRow {
    world.begin().turn(turn).unwrap().expect("the turn")
}

/// One turn of a session that is a round of its own: it answers each of
/// `answered` in a step of its own with that much thinking, thinks `rest`
/// more, rates the round as given and closes the turn.
fn turn(
    engine: &Engine<'_>,
    session: &SessionId,
    names: &[&str],
    input: &str,
    answered: &[(ElementId, i64)],
    rest: i64,
    rating: Rating,
) -> TurnNo {
    let (number, _) = open_in(engine, session, names, input);
    let mut amounts: Vec<i64> = Vec::new();
    for (id, amount) in answered {
        amounts.push(*amount);
        engine.report(session, &report(session, &amounts)).unwrap();
        let (_, point) = engine
            .respond(
                session,
                *id,
                &response(Response::Followed, None),
                &CallRef::reply(amounts.len() as u64),
            )
            .expect("a response");
        engine.shown(point.outcome.point).unwrap();
    }
    amounts.push(rest);
    engine.report(session, &report(session, &amounts)).unwrap();
    engine.rate(session, rating).expect("a rating");
    engine
        .close_turn(session, BTreeMap::new())
        .expect("the turn closes");
    number
}

fn act(engine: &Engine<'_>, session: &SessionId, tool: &str, failed: bool) {
    let acted = engine
        .act(
            session,
            tool,
            &[("command".to_owned(), "make".to_owned())],
            &CallRef::default(),
        )
        .expect("an action");
    engine
        .acted(acted.turn, acted.index, failed)
        .expect("acted");
}

/// Runs a whole idle pass of a session; gives every review it showed.
fn pass_of(
    engine: &Engine<'_>,
    session: &SessionId,
    mut at: impl FnMut(&crate::idle::ReviewShown),
) -> crate::idle::PassOutcome {
    let call = CallRef::default();
    engine
        .idle_begin(Some(session), &call)
        .expect("a pass begins");
    while let Some(shown) = engine
        .idle_next(Some(session), &call)
        .expect("the next review")
    {
        at(&shown);
    }
    engine
        .idle_end(Some(session), &call)
        .expect("the pass ends")
}

// ----- section 32.1: marks -----

#[test]
fn r32_1_effort_is_a_measured_turns_thinking_against_the_mean_of_its_seat_before_it() {
    let world = world();
    scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let s = sid("worker");
    // The first measured turn has no mean to be above; the second equals
    // it; the third is three times it.
    let first = turn(&engine, &s, &[], QUIET, &[], 1000, Rating::Usual);
    let second = turn(&engine, &s, &[], QUIET, &[], 1000, Rating::Usual);
    let third = turn(&engine, &s, &[], QUIET, &[], 3000, Rating::Usual);
    assert_eq!(turn_row(&world, first).effort, None);
    assert_eq!(turn_row(&world, second).effort, None);
    let ratio = turn_row(&world, third).effort.expect("a mark");
    assert!(close_to(ratio, 3.0), "{ratio}");
    assert!(!episodes::has_mark(&turn_row(&world, second)));
    // The mean is kept by seat, and takes each measured turn in after it
    // was compared.
    let wide = world.begin().store_wide().unwrap().unwrap();
    assert_eq!(wide.t_count, 3);
    assert!(close_to(wide.t_mean, 5000.0 / 3.0));
    // Another seat has its own: the same thinking there is its first.
    let other = sid("elsewhere");
    let there = turn(
        &engine,
        &other,
        &["project/x"],
        QUIET,
        &[],
        3000,
        Rating::Usual,
    );
    assert_eq!(turn_row(&world, there).effort, None);
    let seat = world.begin().session(&other).unwrap().unwrap().seat;
    let view = world
        .begin()
        .view_wide(seat)
        .unwrap()
        .expect("the seat's own");
    assert_eq!((view.t_count, view.t_mean), (1, 3000.0));
    assert_eq!(world.begin().store_wide().unwrap().unwrap().t_count, 3);
    // A turn that was not measured takes no such mark and moves no mean.
    let (unmeasured, _) = open_in(&engine, &s, &[], QUIET);
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    assert_eq!(turn_row(&world, unmeasured).effort, None);
    assert_eq!(world.begin().store_wide().unwrap().unwrap().t_count, 3);
}

#[test]
fn r32_1_rated_marks_the_turns_of_a_round_closed_better_or_worse_with_its_e() {
    let world = world();
    let engine = engine(&world);
    let s = sid("rater");
    let usual = turn(&engine, &s, &[], QUIET, &[], 500, Rating::Usual);
    let worse = turn(&engine, &s, &[], QUIET, &[], 500, Rating::Worse);
    let better = turn(&engine, &s, &[], QUIET, &[], 500, Rating::Better);
    assert_eq!(turn_row(&world, usual).rated, None);
    let (rating, e) = turn_row(&world, worse).rated.expect("rated worse");
    assert_eq!(rating, Rating::Worse);
    assert!(e >= 0.0);
    assert_eq!(
        turn_row(&world, better).rated.expect("rated better").0,
        Rating::Better
    );
}

#[test]
fn r32_1_cut_in_marks_a_turn_closed_by_the_next_prompt_on_a_new_input() {
    let world = world();
    let engine = engine(&world);
    let s = sid("interrupted");
    let (first, _) = open_in(&engine, &s, &[], "start the long job");
    // The user speaks before the model has finished.
    let (second, _) = open_in(&engine, &s, &[], "stop, do the short one");
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    assert!(turn_row(&world, first).cut_in);
    assert!(!turn_row(&world, second).cut_in, "the model stopped");
    assert!(episodes::has_mark(&turn_row(&world, first)));
}

#[test]
fn r32_1_failed_then_done_marks_a_failed_action_followed_by_one_of_the_same_tool_that_was_not() {
    let mut world = World::new();
    world.config.n_round = 2;
    let engine = Engine::new(&world.store, world.env());
    let s = sid("retries");
    // Failed and then done, in one turn.
    let (both, _) = open_in(&engine, &s, &[], "build it");
    act(&engine, &s, "Bash", true);
    act(&engine, &s, "Bash", false);
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    assert!(turn_row(&world, both).failed_then_done);
    engine.rate(&s, Rating::Usual).ok();
    // Failed in one turn of a round and done in the next: the turn that
    // failed takes the mark when the later one closes.
    let t = sid("across");
    let (failed, _) = open_in(&engine, &t, &[], "build it");
    act(&engine, &t, "Bash", true);
    engine.close_turn(&t, BTreeMap::new()).unwrap();
    assert!(!turn_row(&world, failed).failed_then_done);
    let (done, _) = open_in(&engine, &t, &[], "again");
    act(&engine, &t, "Bash", false);
    engine.close_turn(&t, BTreeMap::new()).unwrap();
    assert!(turn_row(&world, failed).failed_then_done);
    assert!(!turn_row(&world, done).failed_then_done);
    // A failure that nothing followed, and one followed by another tool,
    // are no such mark.
    let u = sid("gives-up");
    let (alone, _) = open_in(&engine, &u, &[], "build it");
    act(&engine, &u, "Bash", true);
    act(&engine, &u, "Edit", false);
    engine.close_turn(&u, BTreeMap::new()).unwrap();
    assert!(!turn_row(&world, alone).failed_then_done);
}

#[test]
fn r32_1_faded_marks_a_turn_in_which_a_fade_call_was_made() {
    let world = world();
    let engine = engine(&world);
    let (id, _) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "tag the release",
        &PUBLISH,
    );
    world.age();
    let s = sid("fader");
    let (plain, _) = open_in(&engine, &s, &[], INPUT);
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    let (faded, _) = open_in(&engine, &s, &[], INPUT);
    engine
        .fade(&s, id, &CallRef::default())
        .expect("a fade call");
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    assert!(!turn_row(&world, plain).faded);
    assert!(turn_row(&world, faded).faded);
}

#[test]
fn r32_6_32_a_mark_changes_no_weight() {
    // Two runs that differ only in the marks of their turns: in one an
    // action is reported as failed and the turn is cut in.
    let run = |marked: bool| {
        let world = world();
        let engine = engine(&world);
        let (id, e) = write_in(
            &engine,
            "root",
            ElementKind::Procedure,
            "tag the release",
            &PUBLISH,
        );
        world.age();
        let s = sid("runner");
        open_in(&engine, &s, &[], INPUT);
        act(&engine, &s, "Bash", marked);
        act(&engine, &s, "Bash", false);
        engine.report(&s, &report(&s, &[600])).unwrap();
        let (_, point) = engine
            .respond(
                &s,
                id,
                &response(Response::Followed, None),
                &CallRef::reply(1),
            )
            .unwrap();
        engine.shown(point.outcome.point).unwrap();
        engine.report(&s, &report(&s, &[600, 400])).unwrap();
        engine.rate(&s, Rating::Usual).unwrap();
        let first = world
            .begin()
            .session(&s)
            .unwrap()
            .unwrap()
            .last_turn
            .unwrap();
        if marked {
            // Closed by the next prompt on a new input.
            open_in(&engine, &s, &[], "something else now");
        } else {
            engine.close_turn(&s, BTreeMap::new()).unwrap();
            open_in(&engine, &s, &[], "something else now");
        }
        engine.close_turn(&s, BTreeMap::new()).unwrap();
        let row = turn_row(&world, first);
        assert_eq!(row.failed_then_done, marked);
        assert_eq!(row.cut_in, marked);
        let weights = dump(&world, &[Table::Weight]);
        (weights, world.weight(e, e), world.weight(e, PRUNING_NODE))
    };
    let plain = run(false);
    let marked = run(true);
    assert_eq!(plain.0, marked.0);
    assert_eq!((plain.1, plain.2), (marked.1, marked.2));
}

// ----- section 32.2: stage E -----

#[test]
fn r32_2_stage_e_orders_episodes_by_what_most_deserves_a_second_look() {
    let row = |number: u64, change: &dyn Fn(&mut TurnRow)| {
        let mut turn = TurnRow {
            number: TurnNo(number),
            ..TurnRow::default()
        };
        change(&mut turn);
        turn
    };
    let mut turns = vec![
        row(1, &|_| {}),
        row(2, &|t| t.rated = Some((Rating::Better, 0.9))),
        row(3, &|t| t.effort = Some(2.0)),
        row(4, &|t| t.effort = Some(3.0)),
        row(5, &|t| t.faded = true),
        row(6, &|t| t.failed_then_done = true),
        row(7, &|t| t.cut_in = true),
        row(8, &|t| t.rated = Some((Rating::Worse, 0.2))),
        row(9, &|t| t.rated = Some((Rating::Worse, 0.5))),
        row(10, &|_| {}),
        row(11, &|t| t.rated = Some((Rating::Better, 0.3))),
    ];
    turns.sort_by(episodes::order);
    let order: Vec<u64> = turns.iter().map(|turn| turn.number.get()).collect();
    // Rated worse by the larger e; cut in; failed then done; faded; the
    // larger effort; rated better by the larger e; the later turn.
    assert_eq!(order, [9, 8, 7, 6, 5, 4, 3, 2, 11, 10, 1]);
}

/// A store with one episode: a turn rated worse in which an element was
/// answered and more thinking was spent on the task itself.
struct Lived {
    world: World,
    session: SessionId,
    episode: TurnNo,
    element: NodeId,
}

fn lived() -> Lived {
    let mut world = world();
    // A pass may begin whenever it is asked for.
    world.config.idle_every = 0;
    let session = sid("learner");
    let (episode, element) = {
        let engine = engine(&world);
        let (id, element) = write_in(
            &engine,
            "root",
            ElementKind::Procedure,
            "tag the release",
            &PUBLISH,
        );
        world.age();
        // A usual turn first, so that the rater has rated before.
        turn(&engine, &session, &[], QUIET, &[], 500, Rating::Usual);
        let (episode, _) = open_in(&engine, &session, &[], INPUT);
        act(&engine, &session, "Bash", true);
        act(&engine, &session, "Bash", false);
        engine.report(&session, &report(&session, &[400])).unwrap();
        let (_, point) = engine
            .respond(
                &session,
                id,
                &response(Response::Followed, None),
                &CallRef::reply(1),
            )
            .unwrap();
        engine.shown(point.outcome.point).unwrap();
        engine
            .report(&session, &report(&session, &[400, 1600]))
            .unwrap();
        engine.rate(&session, Rating::Worse).unwrap();
        engine.close_turn(&session, BTreeMap::new()).unwrap();
        (episode, element)
    };
    Lived {
        world,
        session,
        episode,
        element,
    }
}

#[test]
fn r32_2_an_episode_is_shown_once_in_a_review_frame_from_the_turns_record() {
    let lived = lived();
    let engine = engine(&lived.world);
    let row = turn_row(&lived.world, lived.episode);
    assert!(row.failed_then_done && row.rated.is_some());
    assert_eq!(row.reviewed, None);
    let mut shown = Vec::new();
    let outcome = pass_of(&engine, &lived.session, |review| {
        if review.stage == IdleStage::E {
            shown.push((
                review.turn,
                review.nodes.clone(),
                review.frame.clone(),
                review.occasions.len(),
            ));
        }
    });
    assert_eq!(shown.len(), 1, "one episode, shown once");
    let (turn, nodes, frame, occasions) = &shown[0];
    assert_eq!(*turn, Some(lived.episode));
    // Its input, its actions in order, each element that had an occasion
    // with the response given and its share, its marks and its rating.
    assert!(frame.starts_with("<memory review"), "{frame}");
    assert!(
        frame.contains(&format!("episode t{}", lived.episode.get())),
        "{frame}"
    );
    assert!(frame.contains(&format!("input: {INPUT}")), "{frame}");
    let failed = frame.find("Bash [failed]").expect("the failed action");
    let done = frame
        .rfind("  Bash command=make")
        .expect("the action that was done");
    assert!(failed < done, "{frame}");
    assert!(frame.contains("tag the release"), "{frame}");
    assert!(frame.contains("response followed"), "{frame}");
    assert!(frame.contains("rated worse"), "{frame}");
    assert!(frame.contains("failed then done"), "{frame}");
    // Each element printed gets an occasion of the review.
    assert_eq!(nodes, &vec![lived.element]);
    assert_eq!(*occasions, 1);
    // An episode shown is reviewed, whatever was done with it: nothing
    // was written, so nothing is given, and no later pass shows it.
    assert_eq!(
        turn_row(&lived.world, lived.episode).reviewed,
        Some(outcome.pass)
    );
    assert!(outcome.lessons.is_empty());
    assert!(!turn_row(&lived.world, lived.episode).spent);
    let mut again = 0;
    pass_of(&engine, &lived.session, |review| {
        again += usize::from(review.stage == IdleStage::E);
    });
    assert_eq!(again, 0);
}

// ----- section 32.3: what a lesson starts with -----

#[test]
fn r32_3_a_lesson_starts_with_the_thinking_no_element_took_and_r32_6_31_it_is_given_once() {
    let lived = lived();
    let world = &lived.world;
    let engine = engine(world);
    let call = CallRef::default();
    let row = turn_row(world, lived.episode);
    let (_, e) = row.rated.expect("the round was rated");
    let free = episodes::free_share(world.begin().as_ref(), &row).unwrap();
    assert!(free > 0.0 && free < 1.0, "{free}");
    let whole = free * (1.0 + e);
    let lesson = |gist: &str| WriteInput {
        kind: ElementKind::Caution,
        gist: gist.to_owned(),
        do_: Some("run the build before tagging".to_owned()),
        why: Some("the tag is public".to_owned()),
        sources: vec![IdRef::Turn(lived.episode)],
        ..WriteInput::default()
    };
    engine.idle_begin(Some(&lived.session), &call).unwrap();
    let mut written = Vec::new();
    while let Some(shown) = engine.idle_next(Some(&lived.session), &call).unwrap() {
        if shown.stage == IdleStage::E {
            for gist in ["build before the tag", "a failed build is run again whole"] {
                written.push(
                    engine
                        .write(Some(&lived.session), lesson(gist), &call)
                        .expect("a lesson"),
                );
            }
        }
    }
    assert_eq!(written.len(), 2);
    let before: Vec<f64> = written
        .iter()
        .map(|w| world.weight(w.node, w.node))
        .collect();
    let prune_before: Vec<f64> = written
        .iter()
        .map(|w| world.weight(w.node, PRUNING_NODE))
        .collect();
    let outcome = engine.idle_end(Some(&lived.session), &call).unwrap();
    // `g = (free / T) × (1 + e)`, divided equally among the elements
    // written from the episode in this review.
    assert_eq!(outcome.lessons.len(), 2);
    let given: f64 = outcome.lessons.iter().map(|(_, _, g)| g).sum();
    assert!(close_to(given, whole), "{given} of {whole}");
    for (index, lesson) in written.iter().enumerate() {
        let (turn, node, g) = outcome.lessons[index];
        assert_eq!((turn, node), (lived.episode, lesson.node));
        assert!(close_to(g, whole / 2.0));
        // Applied as a gain is: to strength, and off the entry toward the
        // pruning node.
        assert!(close_to(
            world.weight(lesson.node, lesson.node) - before[index],
            g
        ));
        assert!(close_to(
            prune_before[index] - world.weight(lesson.node, PRUNING_NODE),
            g
        ));
        // It enters the moving averages, so a fade call can take it back.
        let entry = world
            .begin()
            .weight(lesson.node, lesson.node)
            .unwrap()
            .unwrap();
        assert!(entry.average.n > 0);
        // The round was rated worse: one count of valence against.
        let node = world.node(lesson.node);
        assert_eq!((node.v_for, node.v_against), (0, 1));
        // It is tied to the circumstances it was learned in: the nodes of
        // the episode's context hold some of it.
        let tied: f64 = dump(world, &[Table::Weight])
            .iter()
            .filter_map(|row| match row {
                Row::Weight(entry)
                    if entry.owner == lesson.node
                        && entry.target != lesson.node
                        && entry.target != PRUNING_NODE =>
                {
                    Some(entry.weight)
                }
                _ => None,
            })
            .sum();
        assert!(tied > 0.0);
        // The turn is kept as its source.
        assert!(world.version(lesson.node).sources.iter().any(
            |source| matches!(source, mem_types::Source::Turn { turn } if *turn == lived.episode)
        ));
    }
    // The turn is spent: its free thinking is given once. An element
    // written from it later takes the turn as a source and nothing more.
    assert!(turn_row(world, lived.episode).spent);
    open_in(&engine, &lived.session, &[], QUIET);
    let later = engine
        .write(
            Some(&lived.session),
            lesson("a third thing from that day"),
            &call,
        )
        .expect("a later write");
    engine.close_turn(&lived.session, BTreeMap::new()).unwrap();
    let later_strength = world.weight(later.node, later.node);
    let outcome = pass_of(&engine, &lived.session, |_| {});
    assert!(outcome.lessons.is_empty());
    assert!(close_to(
        world.weight(later.node, later.node),
        later_strength
    ));
    // A turn that is no closed turn of the store is no source.
    open_in(&engine, &lived.session, &[], QUIET);
    let unknown = engine.write(
        Some(&lived.session),
        WriteInput {
            kind: ElementKind::Fact,
            gist: "from a turn that never was".to_owned(),
            sources: vec![IdRef::Turn(TurnNo(9_999))],
            ..WriteInput::default()
        },
        &call,
    );
    assert_eq!(code_of(unknown), ErrorCode::UnknownId);
}

// ----- section 32.4: merging -----

#[test]
fn r32_6_33_a_merge_loses_no_attention() {
    let world = world();
    let engine = engine(&world);
    let (keep_id, keep) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "tag the release after the build",
        &PUBLISH,
    );
    let (drop_id, drop) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "build first, then tag",
        &[(TriggerType::Keyword, "tag")],
    );
    let (_, third) = write_in(&engine, "root", ElementKind::Fact, "tags are signed", &[]);
    let publish = world.version(keep).triggers[0];
    let tag = world.version(drop).triggers[0];
    world.set_weight(keep, publish, 0.5);
    world.set_weight(drop, publish, 0.25);
    world.set_weight(drop, tag, 0.4);
    world.set_weight(keep, keep, 1.5);
    world.set_weight(drop, drop, 0.75);
    world.set_weight(keep, PRUNING_NODE, 0.3);
    world.set_weight(drop, PRUNING_NODE, 0.1);
    world.set_weight(keep, drop, 0.2);
    world.set_weight(drop, keep, 0.6);
    world.set_weight(drop, third, 0.35);
    world.set_weight(third, drop, 0.45);
    world.age();
    let merged = engine
        .merge(None, keep_id, drop_id, None, &CallRef::default())
        .expect("a merge");
    assert_eq!(merged.node, keep);
    // Strength is the sum of the two; every entry of DROP to a node other
    // than KEEP is in KEEP's record; the entry toward the pruning node is
    // the lesser; entries of either to the other are dropped.
    assert!(close_to(world.weight(keep, keep), 2.25));
    assert!(close_to(world.weight(keep, publish), 0.75));
    assert!(close_to(world.weight(keep, tag), 0.4));
    assert!(close_to(world.weight(keep, third), 0.35));
    assert!(close_to(world.weight(keep, PRUNING_NODE), 0.1));
    assert!(world.begin().weight(keep, drop).unwrap().is_none());
    assert!(world.begin().weight(drop, keep).unwrap().is_none());
    // A weight another element holds to DROP counts as a weight to KEEP.
    assert!(close_to(world.weight(third, keep), 0.45));
    // DROP is superseded and names KEEP; its id is taken as KEEP from now
    // on, in any command.
    let gone = world.node(drop);
    assert_eq!(gone.state, ElementState::Superseded);
    assert_eq!(gone.merged_into, Some(keep));
    let s = sid("after");
    open_in(&engine, &s, &[], QUIET);
    let looked = engine
        .look(&s, drop_id, &CallRef::default())
        .expect("a look by the old id");
    assert!(
        looked.frame.contains("tag the release after the build"),
        "{}",
        looked.frame
    );
    engine
        .respond(
            &s,
            drop_id,
            &response(Response::Followed, None),
            &CallRef::reply(1),
        )
        .expect("an answer by the old id");
    assert!(
        world
            .occasions(
                world
                    .begin()
                    .session(&s)
                    .unwrap()
                    .unwrap()
                    .last_turn
                    .unwrap()
            )
            .iter()
            .any(|occasion| occasion.node == keep)
    );
    // The trigger that called DROP calls KEEP now.
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    world.age();
    let (_, offered) = open_in(&engine, &s, &[], "tag it");
    assert!(offered.contains(&keep), "{offered:?}");
    assert!(!offered.contains(&drop));
}

#[test]
fn r32_4_a_merge_takes_two_live_elements_of_one_kind_with_keep_visible_wherever_drop_is() {
    let world = world();
    let project = scope(&world, "project/x", &[]);
    scope(&world, "project/y", &[]);
    let engine = engine(&world);
    let (wide_id, wide) = write_in(&engine, "root", ElementKind::Fact, "money is in cents", &[]);
    let (narrow_id, narrow) = write_in(
        &engine,
        "project/x",
        ElementKind::Fact,
        "amounts are whole cents",
        &[],
    );
    let (other_id, _) = write_in(
        &engine,
        "project/y",
        ElementKind::Fact,
        "cents, never floats",
        &[],
    );
    let (caution_id, _) = write_in(
        &engine,
        "project/x",
        ElementKind::Caution,
        "never use floats for money",
        &[],
    );
    world.age();
    let s = sid("merger");
    let names = ["project/x"];
    // What the seat has earned for the narrow one is kept under the wide
    // one, in the same scope.
    super::scope_tests::round_in(&engine, &s, &names, &[], 100);
    open_in(&engine, &s, &names, QUIET);
    let seat = world.begin().session(&s).unwrap().unwrap().seat;
    assert_eq!(seat, project);
    let call = CallRef::default();
    // KEEP must be visible wherever DROP is.
    assert_eq!(
        code_of(engine.merge(Some(&s), narrow_id, wide_id, None, &call)),
        ErrorCode::BadArgument
    );
    // Of one kind.
    assert_eq!(
        code_of(engine.merge(Some(&s), narrow_id, caution_id, None, &call)),
        ErrorCode::BadArgument
    );
    // Both visible.
    assert_eq!(
        code_of(engine.merge(Some(&s), wide_id, other_id, None, &call)),
        ErrorCode::OutOfScope
    );
    // An element is not merged into itself.
    assert_eq!(
        code_of(engine.merge(Some(&s), wide_id, wide_id, None, &call)),
        ErrorCode::BadArgument
    );
    let narrow_strength = part(&world, project, narrow, narrow);
    let wide_before = seen(&engine, &s, wide, wide);
    let merged = engine
        .merge(
            Some(&s),
            wide_id,
            narrow_id,
            Some(ReviseInput {
                gist: Some("money is kept in whole cents".to_owned()),
                ..ReviseInput::default()
            }),
            &call,
        )
        .expect("a merge into the wider element");
    assert_eq!(merged.node, wide);
    // The record of DROP in its scope is added to KEEP's record there:
    // the view that held both reads the sum.
    assert!(close_to(part(&world, project, wide, wide), narrow_strength));
    assert!(close_to(
        seen(&engine, &s, wide, wide),
        wide_before + narrow_strength
    ));
    // KEEP is revised with the fields given.
    assert_eq!(world.version(wide).gist, "money is kept in whole cents");
    // A merged element is not merged again.
    assert_eq!(
        world
            .begin()
            .unviewed()
            .element_node(narrow)
            .unwrap()
            .unwrap()
            .merged_into,
        Some(wide)
    );
    // The merge is an action of the turn, and names KEEP.
    let last = world
        .begin()
        .session(&s)
        .unwrap()
        .unwrap()
        .last_turn
        .unwrap();
    assert!(
        world
            .occasions(last)
            .iter()
            .any(|occasion| occasion.node == wide)
    );
}

// ----- section 32.5: the same lesson in two scopes -----

#[test]
fn r32_5_two_scopes_that_meet_pair_their_like_elements_and_two_that_meet_only_at_the_root_do_not() {
    let world = world();
    scope(&world, "team/ops", &[]);
    scope(&world, "role/a", &["team/ops"]);
    scope(&world, "role/b", &["team/ops"]);
    scope(&world, "project/x", &[]);
    scope(&world, "project/y", &[]);
    for gist in [
        "wipe a disk twice",
        "disks are wiped two times",
        "wipe twice here",
        "two wipes there",
    ] {
        world.meaning.set(gist, &[1.0, 0.0, 0.0]);
    }
    let engine = engine(&world);
    let (_, in_a) = write_in(
        &engine,
        "role/a",
        ElementKind::Fact,
        "wipe a disk twice",
        &[],
    );
    let (id_b, in_b) = write_in(
        &engine,
        "role/b",
        ElementKind::Fact,
        "disks are wiped two times",
        &[],
    );
    let (_, in_x) = write_in(
        &engine,
        "project/x",
        ElementKind::Fact,
        "wipe twice here",
        &[],
    );
    let (_, in_y) = write_in(
        &engine,
        "project/y",
        ElementKind::Fact,
        "two wipes there",
        &[],
    );
    // role/a and role/b meet in team/ops: the two make a pair. The two
    // projects have only the root in common: no pair, though they say
    // the same.
    let txn = world.begin();
    assert!(txn.unviewed().pair(in_a, in_b).unwrap().is_some());
    assert!(txn.unviewed().pair(in_x, in_y).unwrap().is_none());
    assert!(txn.unviewed().pair(in_a, in_x).unwrap().is_none());
    drop(txn);
    world.age();
    // A pass whose view sees one of the two and loads the meeting scope
    // draws it: both are printed, the unseen one marked with its scope.
    let s = sid("in-a");
    open_in(&engine, &s, &["role/a"], QUIET);
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    let mut pairs = Vec::new();
    pass_of(&engine, &s, |review| {
        if review.stage == IdleStage::Pair {
            pairs.push((
                review.nodes.clone(),
                review.unseen,
                review.frame.clone(),
                review.occasions.len(),
            ));
        }
    });
    assert_eq!(pairs.len(), 1, "{pairs:?}");
    let (nodes, unseen, frame, occasions) = &pairs[0];
    assert_eq!(nodes, &vec![in_a]);
    assert_eq!(*unseen, Some(in_b));
    assert!(frame.contains("wipe a disk twice"), "{frame}");
    assert!(frame.contains("disks are wiped two times"), "{frame}");
    assert!(frame.contains("role/b"), "{frame}");
    // The unseen one gets no occasion and no weight: it is exposure.
    assert_eq!(*occasions, 1);
    assert!(dump(&world, &[Table::Record])
        .iter()
        .all(|row| !matches!(row, Row::Record(record) if record.node == in_b && record.scope != ScopeId(0) && record.scope == world.begin().session(&s).unwrap().unwrap().seat)));
    // Outside its own view the unseen one is still not there to be named.
    open_in(&engine, &s, &["role/a"], QUIET);
    assert_eq!(
        code_of(engine.look(&s, id_b, &CallRef::default())),
        ErrorCode::OutOfScope
    );
}

// ----- section 33.1: why -----

#[test]
fn r33_1_why_says_where_an_element_stands_what_called_it_and_what_came_before_it() {
    let world = world();
    scope(&world, "project/x", &[]);
    scope(&world, "project/y", &[]);
    let engine = engine(&world);
    let (first_id, first) = write_in(
        &engine,
        "project/x",
        ElementKind::Caution,
        "do not publish on a Friday",
        &PUBLISH,
    );
    let (second_id, second) = write_in(
        &engine,
        "root",
        ElementKind::Fact,
        "batches are numbered",
        &PUBLISH,
    );
    let (quiet_id, _) = write_in(
        &engine,
        "project/x",
        ElementKind::Fact,
        "the office is closed in August",
        &[(TriggerType::Keyword, "august")],
    );
    let (other_id, _) = write_in(
        &engine,
        "project/y",
        ElementKind::Fact,
        "elsewhere entirely",
        &PUBLISH,
    );
    world.age();
    let s = sid("asks");
    let (turn_no, offered) = open_in(&engine, &s, &["project/x"], INPUT);
    assert_eq!(offered, vec![first, second]);
    let before = dump(&world, Table::ALL.as_slice());

    let why = engine.why(Some(&s), first_id, None).unwrap();
    assert!(why.starts_with("<memory why"), "{why}");
    assert!(why.contains("scope: project/x"), "{why}");
    assert!(why.contains("in work"), "{why}");
    assert!(why.contains("call:"), "{why}");
    assert!(why.contains("offered"), "{why}");
    assert!(!why.contains("not offered"), "{why}");
    // The one behind names the first key it came behind on.
    let behind = engine.why(Some(&s), second_id, None).unwrap();
    assert!(behind.contains("behind"), "{behind}");
    assert!(behind.contains(&first_id.to_string()), "{behind}");
    // One that nothing called says so.
    let quiet = engine.why(Some(&s), quiet_id, None).unwrap();
    assert!(quiet.contains("call: none"), "{quiet}");
    assert!(quiet.contains("not offered"), "{quiet}");
    // One outside the view is said to be outside it; nothing is refused.
    let outside = engine.why(Some(&s), other_id, None).unwrap();
    assert!(outside.contains("project/y"), "{outside}");
    assert!(outside.contains("not visible in this view"), "{outside}");
    // It changes nothing.
    assert_eq!(dump(&world, Table::ALL.as_slice()), before);

    // A past turn is answered from its record.
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    open_in(&engine, &s, &["project/x"], QUIET);
    let past = engine.why(Some(&s), first_id, Some(turn_no)).unwrap();
    assert!(past.contains(&format!("t{}", turn_no.get())), "{past}");
    assert!(past.contains("offered"), "{past}");
    let never = engine.why(Some(&s), quiet_id, Some(turn_no)).unwrap();
    assert!(
        never.contains("not offered") || never.contains("no showing"),
        "{never}"
    );
    // A turn that is none, and an id that is none.
    assert_eq!(
        code_of(engine.why(Some(&s), first_id, Some(TurnNo(9_999)))),
        ErrorCode::UnknownId
    );
    assert_eq!(
        code_of(engine.why(Some(&s), ElementId(9_999), None)),
        ErrorCode::UnknownId
    );
}

// ----- section 33.2: measurement health -----

#[test]
fn r33_2_a_seat_whose_turns_mostly_go_unmeasured_is_warned_of_and_nothing_fails() {
    let world = world();
    scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let measured = sid("measured");
    let silent = sid("silent");
    for _ in 0..3 {
        turn(&engine, &measured, &[], QUIET, &[], 500, Rating::Usual);
    }
    for _ in 0..3 {
        open_in(&engine, &silent, &["project/x"], QUIET);
        engine.close_turn(&silent, BTreeMap::new()).unwrap();
    }
    turn(
        &engine,
        &silent,
        &["project/x"],
        QUIET,
        &[],
        500,
        Rating::Usual,
    );
    let health = measure::seat_health(world.begin().as_ref(), &world.config).unwrap();
    assert_eq!(health.len(), 2);
    let root = health
        .iter()
        .find(|seat| seat.seat == "root")
        .expect("the root seat");
    assert_eq!((root.turns, root.measured, root.unmeasured), (3, 3, 0));
    assert_eq!(root.warning, None);
    let project = health
        .iter()
        .find(|seat| seat.seat == "project/x")
        .expect("the project's seat");
    assert_eq!(
        (project.turns, project.measured, project.unmeasured),
        (4, 1, 3)
    );
    let warning = project.warning.as_ref().expect("a warning");
    assert!(warning.contains("project/x"), "{warning}");
    assert_eq!(measure::warnings(&health), vec![warning.clone()]);
    // Only the last `HEALTH_WIN` closed turns of a seat count.
    let mut config = world.config.clone();
    config.health_win = 1;
    let recent = measure::seat_health(world.begin().as_ref(), &config).unwrap();
    let project = recent.iter().find(|seat| seat.seat == "project/x").unwrap();
    assert_eq!((project.turns, project.unmeasured), (1, 0));
    assert_eq!(project.warning, None);
}

#[test]
fn r33_2_a_seat_whose_measured_turns_offer_elements_and_credit_none_is_warned_of() {
    let world = world();
    scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (id, _) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "tag the release",
        &PUBLISH,
    );
    world.age();
    // In the root each turn answers the element, with thinking spent on it.
    let answers = sid("answers");
    turn(
        &engine,
        &answers,
        &[],
        INPUT,
        &[(id, 600)],
        200,
        Rating::Usual,
    );
    // In the project the element is offered and every turn is measured,
    // and the thinking is spent on the task: the element is never answered.
    let silent = sid("offered-and-silent");
    for _ in 0..2 {
        let (_, offered) = open_in(&engine, &silent, &["project/x"], INPUT);
        assert!(!offered.is_empty());
        engine.report(&silent, &report(&silent, &[500])).unwrap();
        engine.close_turn(&silent, BTreeMap::new()).unwrap();
    }
    let health = measure::seat_health(world.begin().as_ref(), &world.config).unwrap();
    let root = health.iter().find(|seat| seat.seat == "root").unwrap();
    assert_eq!(
        (root.measured_and_offered, root.offered_and_credited_none),
        (1, 0)
    );
    assert_eq!(root.warning, None);
    assert_eq!(root.by_method.values().sum::<u64>(), root.measured);
    let project = health.iter().find(|seat| seat.seat == "project/x").unwrap();
    assert_eq!(project.unmeasured, 0, "{project:?}");
    assert_eq!(
        (
            project.measured_and_offered,
            project.offered_and_credited_none
        ),
        (2, 2),
        "{project:?}"
    );
    let warning = project.warning.as_ref().expect("a warning");
    assert!(warning.contains("credited none"), "{warning}");
}

#[test]
fn r32_1_a_store_wide_row_from_before_the_mean_reads_as_none_and_writes_none_while_it_is_zero() {
    let wide = StoreWide::starting(0.25, None);
    let text = serde_json::to_string(&wide).unwrap();
    assert!(
        !text.contains("t_mean") && !text.contains("t_count"),
        "{text}"
    );
    let read: StoreWide = serde_json::from_str(&text).unwrap();
    assert_eq!(read, wide);
    let mut later = wide;
    later.t_mean = 1200.0;
    later.t_count = 3;
    let text = serde_json::to_string(&later).unwrap();
    assert!(
        text.contains("\"t_mean\":1200.0") && text.contains("\"t_count\":3"),
        "{text}"
    );
    assert_eq!(serde_json::from_str::<StoreWide>(&text).unwrap(), later);
}

// ----- found in review: what a merge leaves behind, and review numbers -----

#[test]
fn r32_4_a_merge_closes_what_stood_open_for_the_element_merged_away() {
    let world = world();
    let engine = engine(&world);
    let (keep_id, keep) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "tag the release after the build",
        &PUBLISH,
    );
    let (drop_id, drop) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "build first, then tag the release",
        &PUBLISH,
    );
    world.age();
    world
        .run(|txn, _| {
            let mut wide = crate::rows::store_wide(txn, &world.config)?;
            wide.s_mean = 0.4;
            txn.put_store_wide(&wide)?;
            Ok(())
        })
        .unwrap();
    let s = sid("merger");
    let (turn_no, offered) = open_in(&engine, &s, &[], INPUT);
    assert!(
        offered.contains(&keep) && offered.contains(&drop),
        "{offered:?}"
    );
    // Merged without answering the one merged away: its id is the kept
    // element's from now on, so no answer could reach its occasion.
    engine.report(&s, &report(&s, &[300])).unwrap();
    engine
        .merge(Some(&s), keep_id, drop_id, None, &CallRef::reply(1))
        .expect("a merge");
    let of_drop = world
        .occasions(turn_no)
        .into_iter()
        .find(|occasion| occasion.node == drop)
        .expect("the occasion of the element merged away");
    assert!(of_drop.released);
    assert_eq!(of_drop.response, None);
    engine.report(&s, &report(&s, &[300, 200])).unwrap();
    let closed = engine.close_turn(&s, BTreeMap::new()).unwrap();
    // The close charges it nothing and counts nothing against it: what it
    // held went to the element kept, and no row is made for it again.
    assert!(!closed.turn.passed_over.contains(&drop));
    assert!(closed.turn.charged.iter().all(|(node, _)| *node != drop));
    assert!(world.begin().row(drop).unwrap().is_empty());
    let gone = world.node(drop);
    assert_eq!((gone.unanswered, gone.insistent), (0, false));
    assert_eq!(gone.merged_into, Some(keep));
}

#[test]
fn r32_4_what_is_earned_after_a_merge_goes_to_the_element_kept_and_none_to_the_one_merged_away() {
    let world = world();
    let engine = engine(&world);
    let procedure = |gist: &str| write_in(&engine, "root", ElementKind::Procedure, gist, &PUBLISH);
    let (keep_id, keep) = procedure("tag the release after the build");
    let (drop_id, drop) = procedure("build first, then tag the release");
    let (third_id, third) = procedure("sign the tag");
    world.age();
    // A mean share above what any of the three will have, so that each
    // element attended is charged at the close of the turn.
    world
        .run(|txn, _| {
            let mut wide = crate::rows::store_wide(txn, &world.config)?;
            wide.s_mean = 0.9;
            txn.put_store_wide(&wide)?;
            Ok(())
        })
        .unwrap();
    let s = sid("merger");
    open_in(&engine, &s, &[], INPUT);
    // All three are answered with thinking, so all three are in hand and
    // in the context of the turn. Then two of them are made one.
    let mut amounts: Vec<i64> = Vec::new();
    for id in [keep_id, drop_id, third_id] {
        amounts.push(300);
        engine.report(&s, &report(&s, &amounts)).unwrap();
        let (_, point) = engine
            .respond(
                &s,
                id,
                &response(Response::Followed, None),
                &CallRef::reply(amounts.len() as u64),
            )
            .unwrap();
        engine.shown(point.outcome.point).unwrap();
    }
    let strength_before = world.weight(keep, keep) + world.weight(drop, drop);
    amounts.push(100);
    engine.report(&s, &report(&s, &amounts)).unwrap();
    engine
        .merge(Some(&s), keep_id, drop_id, None, &CallRef::reply(4))
        .expect("a merge");
    engine.rate(&s, Rating::Usual).unwrap();
    let closed = engine.close_turn(&s, BTreeMap::new()).unwrap();
    let round = closed.round.expect("the round closed");
    // The one kept and the third are charged; the one merged away, which
    // was attended too, is charged nothing and counted nowhere.
    assert!(closed.turn.charged.iter().any(|(node, _)| *node == third));
    assert!(closed.turn.charged.iter().all(|(node, _)| *node != drop));
    assert!(!closed.turn.attended.contains(&drop));
    // No entry is made from or to the node merged away.
    for row in dump(&world, &[Table::Weight]) {
        if let Row::Weight(entry) = row {
            assert!(entry.owner != drop && entry.target != drop, "{entry:?}");
        }
    }
    // What the third earned toward the two is all toward the one kept.
    assert!(world.weight(third, keep) > 0.0);
    // What was measured on the one merged away, before the merge, is the
    // kept element's: nothing measured in the round is lost.
    let gains: BTreeMap<NodeId, f64> = round.gains.iter().copied().collect();
    assert!(!gains.contains_key(&drop));
    let total: f64 = amounts.iter().sum::<i64>() as f64;
    let measured_on_both = world
        .occasions(
            world
                .begin()
                .session(&s)
                .unwrap()
                .unwrap()
                .last_turn
                .unwrap(),
        )
        .iter()
        .filter(|occasion| occasion.node == keep || occasion.node == drop)
        .map(|occasion| occasion.attention.amount - occasion.attention.cancelled)
        .sum::<f64>();
    assert!(
        measured_on_both > 300.0,
        "some of it was measured on the one merged away: {measured_on_both}"
    );
    assert!(close_to(
        gains[&keep],
        measured_on_both / total * (1.0 + round.e)
    ));
    assert!(close_to(
        world.weight(keep, keep),
        strength_before + gains[&keep]
    ));
}

#[test]
fn r32_4_a_merge_takes_the_lesser_toward_pruning_where_the_kept_element_has_no_entry() {
    let world = world();
    let x = scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let pair = |gist: &str, toward: f64| {
        let (keep_id, keep) = write_in(&engine, "root", ElementKind::Fact, gist, &[]);
        let (drop_id, drop) = write_in(
            &engine,
            "project/x",
            ElementKind::Fact,
            &format!("{gist}, said again"),
            &[],
        );
        world
            .run(|txn, _| {
                txn.put_layer(&mem_types::LayerEntry {
                    scope: x,
                    owner: drop,
                    target: PRUNING_NODE,
                    weight: toward,
                })?;
                Ok(())
            })
            .unwrap();
        (keep_id, keep, drop_id)
    };
    let (charged_keep_id, charged_keep, charged_drop_id) = pair("the ledger is in euros", 2.0);
    let (held_keep_id, held_keep, held_drop_id) = pair("the bank is in Lyon", -1.5);
    world.age();
    let s = sid("merger");
    open_in(&engine, &s, &["project/x"], QUIET);
    let in_view_before = seen(&engine, &s, charged_keep, PRUNING_NODE);
    engine
        .merge(
            Some(&s),
            charged_keep_id,
            charged_drop_id,
            None,
            &CallRef::reply(1),
        )
        .expect("a merge");
    engine
        .merge(
            Some(&s),
            held_keep_id,
            held_drop_id,
            None,
            &CallRef::reply(2),
        )
        .expect("a merge");
    // No entry reads as 0: the lesser of 0 and what the other was charged
    // is 0, so the element kept is not moved toward pruning.
    assert_eq!(part(&world, x, charged_keep, PRUNING_NODE), 0.0);
    assert!(close_to(
        seen(&engine, &s, charged_keep, PRUNING_NODE),
        in_view_before
    ));
    // The lesser of 0 and what attention took off the other is that.
    assert!(close_to(part(&world, x, held_keep, PRUNING_NODE), -1.5));
}

#[test]
fn r32_4_a_merge_with_fields_is_refused_whole_or_done_whole_and_moves_nothing() {
    let world = world();
    scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (keep_id, keep) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "tag the release after the build",
        &PUBLISH,
    );
    let (drop_id, drop) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "build first, then tag the release",
        &PUBLISH,
    );
    world.age();
    let s = sid("merger");
    open_in(&engine, &s, &["project/x"], QUIET);
    let before = dump(
        &world,
        &[Table::ElementNode, Table::ElementVersion, Table::Weight],
    );
    // A merge moves nothing.
    assert_eq!(
        code_of(engine.merge(
            Some(&s),
            keep_id,
            drop_id,
            Some(ReviseInput {
                scope: Some("project/x".to_owned()),
                ..ReviseInput::default()
            }),
            &CallRef::reply(1),
        )),
        ErrorCode::BadArgument
    );
    // Fields the revision would refuse are refused before the merge.
    assert_eq!(
        code_of(engine.merge(
            Some(&s),
            keep_id,
            drop_id,
            Some(ReviseInput {
                gist: Some("   ".to_owned()),
                ..ReviseInput::default()
            }),
            &CallRef::reply(2),
        )),
        ErrorCode::BadArgument
    );
    // So is what only the making of the revision finds: a source nothing
    // has. Nothing is merged.
    assert_eq!(
        code_of(engine.merge(
            Some(&s),
            keep_id,
            drop_id,
            Some(ReviseInput {
                sources: Some(vec![IdRef::Element(ElementId(9_999))]),
                ..ReviseInput::default()
            }),
            &CallRef::reply(2),
        )),
        ErrorCode::UnknownId
    );
    assert_eq!(
        dump(
            &world,
            &[Table::ElementNode, Table::ElementVersion, Table::Weight]
        ),
        before
    );
    assert_eq!(world.node(drop).merged_into, None);
    // With fields that stand, the two are one and it reads as revised.
    let merged = engine
        .merge(
            Some(&s),
            keep_id,
            drop_id,
            Some(ReviseInput {
                gist: Some("build, then tag the release".to_owned()),
                ..ReviseInput::default()
            }),
            &CallRef::reply(3),
        )
        .expect("a merge with fields");
    assert_eq!(merged.node, keep);
    assert_eq!(world.version(keep).gist, "build, then tag the release");
    assert_eq!(world.node(drop).merged_into, Some(keep));
    // The point the revision made offers nothing merged away.
    if let Some(point) = merged.point {
        assert!(!point.outcome.offered.contains(&drop));
    }
}

#[test]
fn r17_a_place_passed_by_takes_no_review_number() {
    let mut world = world();
    world.config.idle_every = 0;
    world.config.idle_b = 12;
    let engine = engine(&world);
    let mut ids: BTreeMap<NodeId, ElementId> = BTreeMap::new();
    for gist in [
        "the ledger is in euros",
        "the bank is in Lyon",
        "invoices are numbered",
    ] {
        let (id, node) = write_in(&engine, "root", ElementKind::Fact, gist, &[]);
        ids.insert(node, id);
    }
    world.age();
    for node in ids.keys() {
        world.update_node(*node, |row| {
            row.flagged = true;
            row.flag_strength = 1.0;
            row.cooled_n = 1;
        });
    }
    let call = CallRef::reply;
    let pass = engine.idle_begin(None, &call(0)).expect("a pass");
    let places: Vec<NodeId> = world
        .begin()
        .open_pass()
        .unwrap()
        .expect("the open pass")
        .selection
        .iter()
        .map(|place| place.nodes[0])
        .collect();
    assert_eq!(places.len(), 3);
    let first = engine.idle_next(None, &call(1)).unwrap().expect("a review");
    assert_eq!(first.review, 1);
    // In the first review the element of the second place is merged into
    // the one under review: the second place has nothing left to show.
    engine
        .merge(None, ids[&places[0]], ids[&places[1]], None, &call(2))
        .expect("a merge in a review");
    let second = engine.idle_next(None, &call(3)).unwrap().expect("a review");
    assert_eq!(
        second.review, 2,
        "a review is numbered by the reviews shown"
    );
    assert!(second.frame.contains(&format!("{} ", ids[&places[2]])));
    // The model thinks about what it is shown and answers it.
    engine
        .respond_in_pass(
            None,
            ids[&places[2]],
            &response(Response::Note, None),
            &call(5),
        )
        .expect("an answer in the review");
    assert!(engine.idle_next(None, &call(6)).unwrap().is_none());
    let steps = [0, 0, 0, 300, 0, 0]
        .iter()
        .enumerate()
        .map(|(at, amount)| mem_types::ReportStep {
            number: at as u64 + 1,
            amount: *amount,
            calls: Vec::new(),
            text: None,
        })
        .collect();
    engine
        .any_report(&mem_types::AttentionReport {
            subject: mem_types::ReportSubject::Pass(pass),
            method: "thinking_tokens".into(),
            unit: "tokens".into(),
            steps,
            total: 300,
        })
        .unwrap();
    let outcome = engine.idle_end(None, &call(7)).expect("the pass ends");
    // The thinking after the second showing is the third element's.
    let attended: Vec<NodeId> = outcome.attended.iter().map(|(node, _)| *node).collect();
    assert_eq!(attended, vec![places[2]]);
    assert!(outcome.nudged.iter().all(|(node, _)| *node != places[2]));
}

#[test]
fn r33_1_why_names_the_ring_limit_where_it_is_what_keeps_an_element_back() {
    let mut world = world();
    world.config.ring_max = 0;
    world.meaning.set(QUIET, &[1.0, 0.0, 0.0]);
    world
        .meaning
        .set("the office is closed in August", &at_cos(0.9));
    let engine = engine(&world);
    // Called by meaning alone: ring 1, which RING_MAX 0 does not open.
    let (near_id, _) = write_in(
        &engine,
        "root",
        ElementKind::Fact,
        "the office is closed in August",
        &[],
    );
    // And one that nothing calls: ring 2 is not looked in either.
    let (far_id, _) = write_in(
        &engine,
        "root",
        ElementKind::Fact,
        "batches are numbered",
        &[],
    );
    world.age();
    let s = sid("asks");
    let (_, offered) = open_in(&engine, &s, &[], QUIET);
    assert!(offered.is_empty(), "{offered:?}");
    let why = engine.why(Some(&s), near_id, None).unwrap();
    assert!(why.contains("call: ring 1"), "{why}");
    assert!(
        why.contains("ring 1 does not open during work: RING_MAX is 0"),
        "{why}"
    );
    let none = engine.why(Some(&s), far_id, None).unwrap();
    assert!(
        none.contains("ring 2 is not looked in: RING_MAX is 0"),
        "{none}"
    );
}

#[test]
fn r32_4_what_was_measured_on_an_element_before_it_was_merged_away_is_not_lost() {
    let world = world();
    let engine = engine(&world);
    let procedure = |gist: &str| write_in(&engine, "root", ElementKind::Procedure, gist, &PUBLISH);
    let (keep_id, keep) = procedure("tag the release after the build");
    let (drop_id, drop) = procedure("build first, then tag the release");
    world.age();
    let s = sid("merger");
    let (turn_no, offered) = open_in(&engine, &s, &[], INPUT);
    assert!(
        offered.contains(&keep) && offered.contains(&drop),
        "{offered:?}"
    );
    // A step of thinking whose text names the one that is then merged
    // away, and the merge, which names the one kept and no other. No
    // command names the one merged away: it was live until the step that
    // ended it.
    let mut steps = report(&s, &[300, 100]);
    steps.steps[0].text = Some(format!("e{} says it again", drop_id.get()));
    engine.report(&s, &steps).unwrap();
    engine
        .merge(Some(&s), keep_id, drop_id, None, &CallRef::reply(2))
        .expect("a merge");
    let measured = |node: NodeId| {
        world
            .occasions(turn_no)
            .into_iter()
            .filter(|occasion| occasion.node == node)
            .map(|occasion| occasion.attention.amount)
            .sum::<f64>()
    };
    assert!(close_to(measured(drop), 300.0), "{}", measured(drop));
    assert!(close_to(measured(keep), 100.0), "{}", measured(keep));
    engine.rate(&s, Rating::Usual).unwrap();
    let closed = engine.close_turn(&s, BTreeMap::new()).unwrap();
    let round = closed.round.expect("the round closed");
    let gains: BTreeMap<NodeId, f64> = round.gains.iter().copied().collect();
    assert!(!gains.contains_key(&drop));
    // All of the turn was measured on the two, and all of it is the kept
    // element's.
    assert!(close_to(gains[&keep], 1.0 + round.e));
}

#[test]
fn r32_4_a_merge_made_in_a_pass_leaves_what_the_turn_set_aside_had_measured() {
    let mut world = world();
    world.config.idle_every = 0;
    let engine = engine(&world);
    let procedure = |gist: &str| write_in(&engine, "root", ElementKind::Procedure, gist, &PUBLISH);
    let (keep_id, keep) = procedure("tag the release after the build");
    let (drop_id, drop) = procedure("build first, then tag the release");
    world.age();
    let s = sid("merger");
    let (turn_no, offered) = open_in(&engine, &s, &[], INPUT);
    assert!(
        offered.contains(&keep) && offered.contains(&drop),
        "{offered:?}"
    );
    // A step of the turn thinks about the one that will be merged away.
    // The same reply begins a pass, which sets the turn aside, and the
    // merge is made in the pass: no command of the turn ends the element.
    let mut steps = report(&s, &[300]);
    steps.steps[0].text = Some(format!("e{} says it again", drop_id.get()));
    engine.report(&s, &steps).unwrap();
    let measured = |node: NodeId| {
        world
            .occasions(turn_no)
            .into_iter()
            .filter(|occasion| occasion.node == node)
            .map(|occasion| occasion.attention.amount)
            .sum::<f64>()
    };
    assert!(close_to(measured(drop), 300.0), "{}", measured(drop));
    engine
        .idle_begin(Some(&s), &CallRef::reply(1))
        .expect("a pass begun in the turn");
    engine
        .merge(Some(&s), keep_id, drop_id, None, &CallRef::reply(2))
        .expect("a merge in the pass");
    engine
        .idle_end(Some(&s), &CallRef::reply(3))
        .expect("the pass ends");
    // The turn is attributed again, at its next report and at its close.
    // What it measured on the element while it was live stands.
    engine.report(&s, &steps).unwrap();
    assert!(close_to(measured(drop), 300.0), "{}", measured(drop));
    engine.rate(&s, Rating::Usual).unwrap();
    let closed = engine.close_turn(&s, BTreeMap::new()).unwrap();
    assert!(close_to(measured(drop), 300.0), "{}", measured(drop));
    let round = closed.round.expect("the round closed");
    let gains: BTreeMap<NodeId, f64> = round.gains.iter().copied().collect();
    assert!(!gains.contains_key(&drop));
    assert!(
        gains.get(&keep).is_some_and(|gain| *gain > 0.0),
        "{gains:?}"
    );
}
