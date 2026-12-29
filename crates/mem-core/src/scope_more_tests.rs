// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Scopes, through [`Engine`], continued: modes, what a near sibling
//! lends, shadows, pruning across views, moving an element, `all`, and a
//! session whose seat changes (SPEC.md section 31).

use super::scope_tests::{
    PUBLISH, answer_and_close, close_to, dump, engine, open_in, part, record, round_in, scope,
    scope_about, seen, sid, stack, world, write_in,
};
use super::{CallRef, Engine, OpenTurn, Who};
use crate::idle;
use crate::scopes::Held;
use crate::testkit::{INPUT, World, at_cos};
use crate::versions::{ReviseInput, WriteInput};
use mem_types::SearchMode;
use mem_types::{
    ElementKind, ElementState, ErrorCode, IdRef, LayerEntry, MeaningVector, NodeId, PRUNING_NODE,
    Row, ScopeId, ScopeMode, SessionId, Table,
};
use std::collections::BTreeMap;

const QUIET: &str = "nothing that calls anything";

fn code_of<T: std::fmt::Debug>(outcome: mem_types::MemResult<T>) -> ErrorCode {
    match outcome {
        Err(mem_types::MemError::Refused { code, .. }) => code,
        other => panic!("not a refusal: {other:?}"),
    }
}

fn put_part(world: &World, scope: ScopeId, owner: NodeId, target: NodeId, weight: f64) {
    world
        .run(|txn, _| {
            txn.put_layer(&LayerEntry {
                scope,
                owner,
                target,
                weight,
            })?;
            Ok(())
        })
        .unwrap();
}

fn seat_of(world: &World, session: &SessionId) -> ScopeId {
    world.begin().session(session).unwrap().unwrap().seat
}

fn vector(world: &World, values: [f32; 3]) -> Option<MeaningVector> {
    world.meaning.set("about", &values);
    world.meaning.vector("about")
}

/// The rows that belong to one scope: its layer entries and its records.
fn rows_of_scope(world: &World, scope: ScopeId) -> Vec<Row> {
    dump(world, &[Table::Layer, Table::Record])
        .into_iter()
        .filter(|row| match row {
            Row::Layer(entry) => entry.scope == scope,
            Row::Record(record) => record.scope == scope,
            _ => false,
        })
        .collect()
}

// ----- section 31.2: modes -----

#[test]
fn r31_12_29_nothing_changes_in_a_scope_held_read_and_what_is_earned_stays_in_the_seat() {
    let world = world();
    let law = scope(&world, "role/law", &[]);
    scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "role/law",
        ElementKind::Procedure,
        "cite the clause",
        &PUBLISH,
    );
    world.age();
    let reader = sid("reader");
    let names = ["role/law:read", "project/x"];
    open_in(&engine, &reader, &names, QUIET);
    engine.close_turn(&reader, BTreeMap::new()).unwrap();
    let seat = seat_of(&world, &reader);
    let before = rows_of_scope(&world, law);
    let node_before = world.begin().unviewed().element_node(e).unwrap();
    let version_before = world.version(e);
    let read_before = seen(&engine, &reader, e, e);

    // Attention to an element of a scope held `read` is measured and
    // credited as any other; what it earns stays in the seat.
    let closed = round_in(&engine, &reader, &names, &[(id, 600)], 400);
    let g = closed
        .round
        .expect("the round closed")
        .gains
        .iter()
        .find(|(node, _)| *node == e)
        .expect("a gain for the element")
        .1;
    assert!(g > 0.0);
    assert_eq!(rows_of_scope(&world, law), before, "the scope held read");
    assert!(
        close_to(part(&world, seat, e, e), g),
        "all of it in the seat"
    );
    assert!(close_to(seen(&engine, &reader, e, e) - read_before, g));
    // The element's own row is as it was, but for what belongs to the
    // root seat's view of it, which no other seat writes.
    assert_eq!(
        world.begin().unviewed().element_node(e).unwrap(),
        node_before
    );
    assert_eq!(world.version(e), version_before);

    // A fade call gives back what this seat put, and that was all in the
    // seat: the scope held read is still as it was.
    open_in(&engine, &reader, &names, INPUT);
    engine
        .fade(&reader, id, &CallRef::default())
        .expect("a fade call");
    assert_eq!(rows_of_scope(&world, law), before);
    engine.close_turn(&reader, BTreeMap::new()).unwrap();

    // What a mode does not cover is refused with `scope_mode`, which
    // names the scope and the mode.
    open_in(&engine, &reader, &names, QUIET);
    let refused = engine.revise(
        Some(&reader),
        id,
        ReviseInput {
            gist: Some("cite the clause and the page".to_owned()),
            ..ReviseInput::default()
        },
        &CallRef::default(),
    );
    match &refused {
        Err(mem_types::MemError::Refused { code, message }) => {
            assert_eq!(*code, ErrorCode::ScopeMode);
            assert!(
                message.contains("role/law") && message.contains("read"),
                "{message}"
            );
        }
        other => panic!("not a refusal: {other:?}"),
    }
    let written = engine.write(
        Some(&reader),
        WriteInput {
            kind: ElementKind::Fact,
            gist: "a fact for the law scope".to_owned(),
            scope: Some("role/law".to_owned()),
            ..WriteInput::default()
        },
        &CallRef::default(),
    );
    assert_eq!(code_of(written), ErrorCode::ScopeMode);
    assert_eq!(rows_of_scope(&world, law), before);
    assert_eq!(world.version(e), version_before);
}

#[test]
fn r31_2_a_scope_held_weights_takes_its_share_and_no_new_element() {
    let world = world();
    let desk = scope(&world, "role/desk", &[]);
    scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "role/desk",
        ElementKind::Procedure,
        "lock the screen",
        &PUBLISH,
    );
    world.age();
    let session = sid("weights");
    let names = ["role/desk:weights", "project/x"];
    let before = part(&world, desk, e, e);
    let closed = round_in(&engine, &session, &names, &[(id, 600)], 400);
    let g = closed
        .round
        .unwrap()
        .gains
        .iter()
        .find(|(n, _)| *n == e)
        .unwrap()
        .1;
    // With nothing drawn yet the sharers have equal shares.
    assert!(close_to(part(&world, desk, e, e) - before, g / 2.0));
    open_in(&engine, &session, &names, QUIET);
    let written = engine.write(
        Some(&session),
        WriteInput {
            kind: ElementKind::Fact,
            gist: "a fact for the desk scope".to_owned(),
            scope: Some("role/desk".to_owned()),
            ..WriteInput::default()
        },
        &CallRef::default(),
    );
    assert_eq!(code_of(written), ErrorCode::ScopeMode);
}

#[test]
fn r31_12_30_a_mode_does_not_change_what_is_offered() {
    let world = world();
    scope(&world, "role/law", &[]);
    scope(&world, "project/x", &[]);
    let engine = engine(&world);
    write_in(
        &engine,
        "role/law",
        ElementKind::Caution,
        "never quote a draft",
        &PUBLISH,
    );
    write_in(
        &engine,
        "project/x",
        ElementKind::Procedure,
        "tag the release",
        &PUBLISH,
    );
    write_in(
        &engine,
        "root",
        ElementKind::Fact,
        "batches are numbered",
        &PUBLISH,
    );
    world.age();
    let (_, full) = open_in(&engine, &sid("full"), &["role/law", "project/x"], INPUT);
    let (_, weights) = open_in(
        &engine,
        &sid("weights"),
        &["role/law:weights", "project/x"],
        INPUT,
    );
    let (_, read) = open_in(
        &engine,
        &sid("read"),
        &["role/law:read", "project/x"],
        INPUT,
    );
    assert_eq!(full.len(), 3);
    assert_eq!(full, weights);
    assert_eq!(full, read);
    // Two sessions in the same seat hold a scope differently, read the
    // same and are offered the same.
    assert_eq!(seat_of(&world, &sid("full")), seat_of(&world, &sid("read")));
}

#[test]
fn r31_12_26_the_only_refusals_are_an_element_outside_the_view_and_a_mode() {
    let world = world();
    scope(&world, "project/x", &[]);
    scope(&world, "project/y", &[]);
    let engine = engine(&world);
    let (in_y, node_y) = write_in(
        &engine,
        "project/y",
        ElementKind::Procedure,
        "rotate the keys",
        &PUBLISH,
    );
    world.age();
    let session = sid("in-x");
    let (_, offered) = open_in(&engine, &session, &["project/x"], INPUT);
    assert!(!offered.contains(&node_y), "not visible, so not called");
    // An element outside the view is, for the session, as if it were not
    // stored; a command that names it is refused with `out_of_scope`.
    let looked = engine.look(&session, in_y, &CallRef::default());
    assert_eq!(code_of(looked), ErrorCode::OutOfScope);
    let faded = engine.fade(&session, in_y, &CallRef::default());
    assert_eq!(code_of(faded), ErrorCode::OutOfScope);
    let revised = engine.revise(
        Some(&session),
        in_y,
        ReviseInput {
            gist: Some("rotate them weekly".to_owned()),
            ..ReviseInput::default()
        },
        &CallRef::default(),
    );
    assert_eq!(code_of(revised), ErrorCode::OutOfScope);
    // A scope that is not one is `unknown_scope`.
    let nowhere = engine.write(
        Some(&session),
        WriteInput {
            kind: ElementKind::Fact,
            gist: "goes nowhere".to_owned(),
            scope: Some("project/none".to_owned()),
            ..WriteInput::default()
        },
        &CallRef::default(),
    );
    assert_eq!(code_of(nowhere), ErrorCode::UnknownScope);
    // Everything else the session does in its own view is done: nothing
    // is refused on a scope's account.
    let (mine, _) = write_in(
        &engine,
        "project/x",
        ElementKind::Procedure,
        "tag the build",
        &PUBLISH,
    );
    engine
        .look(&session, mine, &CallRef::default())
        .expect("a look");
    engine
        .fade(&session, mine, &CallRef::default())
        .expect("a fade call");
    engine
        .revise(
            Some(&session),
            mine,
            ReviseInput {
                gist: Some("tag the build and sign it".to_owned()),
                ..ReviseInput::default()
            },
            &CallRef::default(),
        )
        .expect("a revision");
}

#[test]
fn r31_12_22_a_session_changes_no_record_of_a_scope_it_does_not_load_or_that_does_not_see() {
    let world = world();
    let desktop = scope(&world, "role/desktop", &[]);
    let budget = scope(&world, "role/budget", &[]);
    let books = scope(&world, "role/books", &[]);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Procedure,
        "wipe a disk",
        &PUBLISH,
    );
    let (_, in_books) = write_in(
        &engine,
        "role/books",
        ElementKind::Fact,
        "the ledger is in cents",
        &PUBLISH,
    );
    world.age();
    let before_books = rows_of_scope(&world, books);
    let before_budget = rows_of_scope(&world, budget);
    let before_root: Vec<Row> = dump(&world, &[Table::Weight]);
    let admin = sid("admin");
    let names = ["role/desktop", "role/budget"];
    let closed = round_in(&engine, &admin, &names, &[(id, 600)], 400);
    assert!(
        closed
            .round
            .unwrap()
            .gains
            .iter()
            .any(|(node, _)| *node == e)
    );
    // role/books is not loaded; role/budget is loaded and does not see
    // the element; the root sees nothing of it either.
    assert_eq!(rows_of_scope(&world, books), before_books);
    assert_eq!(rows_of_scope(&world, budget), before_budget);
    assert_eq!(dump(&world, &[Table::Weight]), before_root);
    assert!(part(&world, desktop, e, e) > 0.0);
    // The seat's own record is where the fields of its view went.
    let seat = seat_of(&world, &admin);
    assert!(record(&world, seat, e).is_some());
    assert!(record(&world, budget, e).is_none());
    assert!(record(&world, seat, in_books).is_none());
}

// ----- section 31.7: near siblings -----

struct Siblings {
    near: ScopeId,
    far: ScopeId,
    element: NodeId,
    trigger: NodeId,
}

/// `role/a`, a sibling near to it and one far from it, and an element of
/// the root that the near sibling has learned to call on `publish`.
fn siblings(world: &World) -> Siblings {
    let about_a = vector(world, [1.0, 0.0, 0.0]);
    scope_about(world, "role/a", "keeping desktops", about_a, &[]);
    let about_near = vector(world, at_cos(0.95));
    let near = scope_about(world, "role/near", "keeping laptops", about_near, &[]);
    let about_far = vector(world, at_cos(0.0));
    let far = scope_about(world, "role/far", "keeping the books", about_far, &[]);
    let engine = engine(world);
    let (_, element) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "wipe a disk",
        &PUBLISH,
    );
    let trigger = world.version(element).triggers[0];
    put_part(world, near, element, trigger, 0.8);
    put_part(world, near, element, element, 5.0);
    put_part(world, near, element, PRUNING_NODE, -3.0);
    put_part(world, far, element, trigger, 0.9);
    Siblings {
        near,
        far,
        element,
        trigger,
    }
}

#[test]
fn r31_7_a_near_sibling_lends_its_entries_by_its_presence_and_a_far_one_nothing() {
    let world = world();
    let made = siblings(&world);
    let engine = engine(&world);
    let session = sid("in-a");
    open_in(&engine, &session, &["role/a"], QUIET);
    let view = engine
        .read_as(Who::Session(&session), |txn| Ok(txn.view().cloned()))
        .unwrap()
        .expect("a view");
    assert_eq!(view.lenders.len(), 1, "{:?}", view.lenders);
    let lender = &view.lenders[0];
    assert_eq!(lender.sibling, made.near);
    assert!(lender.presence >= world.config.near_call && lender.presence <= 1.0);
    assert!(!view.lenders.iter().any(|lender| lender.sibling == made.far));
    // The entry to a trigger is lent, multiplied by the presence.
    let read = seen(&engine, &session, made.element, made.trigger);
    assert!(close_to(read, lender.presence * 0.8), "{read}");
    // No strength is lent and nothing toward the pruning node: the
    // element reads what its own scope holds.
    let own_strength = part(&world, ScopeId::ROOT, made.element, made.element);
    assert!(close_to(
        seen(&engine, &session, made.element, made.element),
        own_strength
    ));
    let own_prune = part(&world, ScopeId::ROOT, made.element, PRUNING_NODE);
    assert!(close_to(
        seen(&engine, &session, made.element, PRUNING_NODE),
        own_prune
    ));
    // A session seated in the sibling itself reads its own records whole.
    let other = sid("in-near");
    open_in(&engine, &other, &["role/near"], QUIET);
    assert!(close_to(
        seen(&engine, &other, made.element, made.trigger),
        0.8
    ));
    // A sibling that is loaded lends nothing: it is read as itself.
    let both = sid("both");
    open_in(&engine, &both, &["role/a", "role/near"], QUIET);
    assert!(close_to(
        seen(&engine, &both, made.element, made.trigger),
        0.8
    ));
}

#[test]
fn r31_12_27_what_a_sibling_lends_is_stored_nowhere_and_is_read_as_it_stands() {
    let world = world();
    let made = siblings(&world);
    let engine = engine(&world);
    let session = sid("in-a");
    let (_, offered) = open_in(&engine, &session, &["role/a"], INPUT);
    assert!(offered.contains(&made.element));
    let seat = seat_of(&world, &session);
    let presence = engine
        .read_as(Who::Session(&session), |txn| Ok(txn.view().cloned()))
        .unwrap()
        .unwrap()
        .lenders[0]
        .presence;
    // The borrower's own records hold nothing of what was lent.
    assert_eq!(part(&world, seat, made.element, made.trigger), 0.0);
    assert!(!dump(&world, &[Table::Layer]).iter().any(|row| matches!(
        row,
        Row::Layer(entry) if entry.scope == seat && entry.target == made.trigger
    )));
    // It is read at each point from the sibling's records as they stand:
    // never copied, so a change there is read here at once.
    put_part(&world, made.near, made.element, made.trigger, 0.2);
    let read = seen(&engine, &session, made.element, made.trigger);
    assert!(close_to(read, presence * 0.2), "{read}");
    // What the seat earns is written on top of what is lent, in its own
    // record, and the sibling's record is as it was.
    let id = world.version(made.element).id;
    let near_before = part(&world, made.near, made.element, made.trigger);
    answer_and_close(&engine, &session, &[(id, 600)], 400);
    assert_eq!(
        part(&world, made.near, made.element, made.trigger),
        near_before
    );
    let own = part(&world, ScopeId::ROOT, made.element, made.trigger)
        + part(&world, seat, made.element, made.trigger);
    open_in(&engine, &session, &["role/a"], QUIET);
    let read = seen(&engine, &session, made.element, made.trigger);
    assert!(close_to(read, own + presence * 0.2), "{read} of {own}");
}

#[test]
fn r31_7_with_no_about_or_no_meaning_component_nothing_is_lent() {
    let world = world();
    scope(&world, "role/a", &[]);
    let near = scope(&world, "role/near", &[]);
    let engine = engine(&world);
    let (_, element) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "wipe a disk",
        &PUBLISH,
    );
    let trigger = world.version(element).triggers[0];
    put_part(&world, near, element, trigger, 0.8);
    let session = sid("in-a");
    open_in(&engine, &session, &["role/a"], QUIET);
    let view = engine
        .read_as(Who::Session(&session), |txn| Ok(txn.view().cloned()))
        .unwrap()
        .unwrap();
    assert!(view.lenders.is_empty());
    assert_eq!(seen(&engine, &session, element, trigger), 0.0);
}

// ----- section 31.3: shadowing, moving, `all` -----

#[test]
fn r31_3_a_shadow_stands_in_place_of_the_wider_element_and_follows_what_it_learns() {
    let world = world();
    let project = scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (wide_id, wide) = write_in(
        &engine,
        "root",
        ElementKind::Caution,
        "do not publish on a Friday",
        &PUBLISH,
    );
    world.age();
    let narrow = engine
        .seated(project)
        .write(
            None,
            WriteInput {
                kind: ElementKind::Caution,
                gist: "here, do not publish before the audit".to_owned(),
                do_: Some("wait for the audit".to_owned()),
                why: Some("the audit freezes the ledger".to_owned()),
                triggers: vec![crate::triggers::TriggerInput {
                    kind: PUBLISH[0].0,
                    pattern: PUBLISH[0].1.to_owned(),
                }],
                scope: Some("project/x".to_owned()),
                shadows: Some(wide_id),
                ..WriteInput::default()
            },
            &CallRef::default(),
        )
        .expect("a shadow");
    world.age();
    // Its own entries start at 0, the entry to itself included.
    assert_eq!(part(&world, project, narrow.node, narrow.node), 0.0);
    assert_eq!(part(&world, project, narrow.node, PRUNING_NODE), 0.0);
    // In a view that sees both, the wider one is not called and not
    // offered; the narrower reads what the wider reads and adds its own.
    let inside = sid("inside");
    let (_, offered) = open_in(&engine, &inside, &["project/x"], INPUT);
    assert!(offered.contains(&narrow.node), "{offered:?}");
    assert!(!offered.contains(&wide), "{offered:?}");
    let wide_strength = part(&world, ScopeId::ROOT, wide, wide);
    assert!(wide_strength > 0.0);
    assert!(close_to(
        seen(&engine, &inside, narrow.node, narrow.node),
        wide_strength
    ));
    // A list marks the wider one as shadowed by the new one.
    let listed = engine.list(Some(&inside), 1, &CallRef::default()).unwrap();
    let line = listed
        .frame
        .lines()
        .find(|line| line.contains("do not publish on a Friday"))
        .expect("the wider element is listed");
    assert!(
        line.contains(&format!("shadowed by {}", narrow.id)),
        "{line}"
    );
    // What the wider scope learns about the wider element, the narrower
    // one goes on following.
    world.set_weight(wide, wide, wide_strength + 0.75);
    assert!(close_to(
        seen(&engine, &inside, narrow.node, narrow.node),
        wide_strength + 0.75
    ));
    // Being shadowed moves the wider element nowhere: a view that does
    // not see the shadow is offered it as before.
    let outside = sid("outside");
    let (_, offered) = open_in(&engine, &outside, &[], INPUT);
    assert!(offered.contains(&wide));
    assert!(!offered.contains(&narrow.node));
    // A shadow is of the same kind, and of an element of a wider scope.
    let wrong_kind = engine.seated(project).write(
        None,
        WriteInput {
            kind: ElementKind::Fact,
            gist: "a fact cannot shadow a caution".to_owned(),
            scope: Some("project/x".to_owned()),
            shadows: Some(wide_id),
            ..WriteInput::default()
        },
        &CallRef::default(),
    );
    assert_eq!(code_of(wrong_kind), ErrorCode::BadArgument);
}

#[test]
fn r31_3_a_revision_that_names_a_scope_moves_the_element_and_changes_nothing_else() {
    let world = world();
    let project = scope(&world, "project/x", &[]);
    let other = scope(&world, "project/y", &[]);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "project/x",
        ElementKind::Procedure,
        "tag the release",
        &PUBLISH,
    );
    world.age();
    let session = sid("mover");
    let names = ["project/x", "project/y"];
    round_in(&engine, &session, &names, &[(id, 600)], 400);
    let layers_before = dump(&world, &[Table::Layer]);
    let version_before = world.version(e);
    open_in(&engine, &session, &names, QUIET);
    let (revised, _) = engine
        .revise(
            Some(&session),
            id,
            ReviseInput {
                scope: Some("project/y".to_owned()),
                ..ReviseInput::default()
            },
            &CallRef::default(),
        )
        .expect("a move");
    assert_eq!(revised.node, e);
    assert_eq!(
        world
            .begin()
            .unviewed()
            .element_node(e)
            .unwrap()
            .unwrap()
            .scope,
        other
    );
    // All its versions go with it, and nothing else changes: the records
    // of the scope it left are in place and do nothing. Its new scope has
    // an entry at 0 for each of its own triggers, which changes no value.
    assert_eq!(world.version(e).gist, version_before.gist);
    let trigger = world.version(e).triggers[0];
    let layers_after: Vec<Row> = dump(&world, &[Table::Layer])
        .into_iter()
        .filter(|row| !matches!(row, Row::Layer(entry) if entry.scope == other))
        .collect();
    assert_eq!(layers_after, layers_before);
    assert_eq!(
        crate::view::part(world.begin().as_ref(), other, e, trigger).unwrap(),
        Some(0.0)
    );
    assert_eq!(part(&world, other, e, e), 0.0);
    assert!(part(&world, project, e, e) > 0.0);
    engine.close_turn(&session, BTreeMap::new()).unwrap();
    // It is now visible where its new scope is loaded and nowhere else.
    let in_x = sid("in-x");
    let (_, offered) = open_in(&engine, &in_x, &["project/x"], INPUT);
    assert!(!offered.contains(&e));
    let in_y = sid("in-y");
    let (_, offered) = open_in(&engine, &in_y, &["project/y"], INPUT);
    assert!(
        offered.contains(&e),
        "{}",
        engine.why(Some(&in_y), id, None).unwrap()
    );
    // The record project/x kept is not loaded there, so it adds nothing.
    assert!(close_to(
        seen(&engine, &in_y, e, e),
        part(&world, other, e, e)
    ));
}

#[test]
fn r31_3_all_shows_every_element_of_the_store_each_marked_with_its_scope() {
    let world = world();
    scope(&world, "project/x", &[]);
    scope(&world, "project/y", &[]);
    let engine = engine(&world);
    let (mine, _) = write_in(
        &engine,
        "project/x",
        ElementKind::Fact,
        "the ledger is in cents",
        &[],
    );
    let (theirs, _) = write_in(
        &engine,
        "project/y",
        ElementKind::Fact,
        "the ledger is in pence",
        &[],
    );
    world.age();
    let session = sid("in-x");
    open_in(&engine, &session, &["project/x"], QUIET);
    let call = CallRef::default();
    let listed = engine.list(Some(&session), 1, &call).unwrap();
    assert_eq!(listed.listed, vec![IdRef::Element(mine)]);
    let wide = engine.showing_all();
    let listed = wide.list(Some(&session), 1, &call).unwrap();
    assert_eq!(
        listed.listed,
        vec![IdRef::Element(mine), IdRef::Element(theirs)]
    );
    let line = listed
        .frame
        .lines()
        .find(|line| line.contains("pence"))
        .expect("the element of the other scope");
    assert!(line.contains("project/y"), "{line}");
    assert!(
        !listed
            .frame
            .lines()
            .any(|l| l.contains("cents") && l.contains("project/x"))
    );
    // A search finds only what is visible, and with `all` everything.
    let found = engine
        .search(
            Some(&session),
            "ledger",
            SearchMode::Exact,
            1,
            &Default::default(),
            &call,
        )
        .unwrap();
    assert_eq!(found.total, 1, "{}", found.frame);
    let found = wide
        .search(
            Some(&session),
            "ledger",
            SearchMode::Exact,
            1,
            &Default::default(),
            &call,
        )
        .unwrap();
    assert_eq!(found.total, 2, "{}", found.frame);
    // A look at one outside the view is refused, and with `all` it reads.
    assert_eq!(
        code_of(engine.look(&session, theirs, &call)),
        ErrorCode::OutOfScope
    );
    let looked = wide.look(&session, theirs, &call).expect("a look with all");
    assert!(looked.frame.contains("pence"), "{}", looked.frame);
}

// ----- section 31.4: recency belongs to the view -----

#[test]
fn r31_4_an_element_is_recent_only_in_the_view_that_wrote_it_or_attended_it() {
    let world = world();
    scope(&world, "role/desktop", &[]);
    scope(&world, "role/budget", &[]);
    scope(&world, "role/books", &[]);
    let engine = engine(&world);
    let (_, e) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Fact,
        "disks are wiped twice",
        &[],
    );
    let fields = |session: &SessionId| {
        engine
            .read_as(Who::Session(session), |txn| {
                Ok(txn.element_node(e)?.expect("visible"))
            })
            .unwrap()
    };
    let admin = sid("admin");
    open_in(&engine, &admin, &["role/desktop", "role/budget"], QUIET);
    let there = fields(&admin);
    // In a view that has never shown it, it counts as never shown, and
    // is not recent.
    assert!(there.unseen);
    assert_eq!(there.last_shown, None);
    assert_eq!(there.last_attended, None);
    // The view that wrote it has it from the round it was written in.
    let desktop = sid("desktop");
    open_in(&engine, &desktop, &["role/desktop"], QUIET);
    let here = fields(&desktop);
    assert!(!here.unseen);
}

// ----- section 31.9: pruning across views -----

#[test]
fn r31_12_25_stage_d_deletes_nothing_that_some_view_holds_below_the_line() {
    let world = world();
    let desktop = scope(&world, "role/desktop", &[]);
    scope(&world, "role/budget", &[]);
    let engine = engine(&world);
    let (_, held) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Fact,
        "held by one view",
        &[],
    );
    let (_, gone) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Fact,
        "held by none",
        &[],
    );
    let admin = sid("admin");
    open_in(&engine, &admin, &["role/desktop", "role/budget"], QUIET);
    engine.close_turn(&admin, BTreeMap::new()).unwrap();
    let seat = seat_of(&world, &admin);
    world.set_rounds_closed(50);
    // Sole carriers: the lines are 1.0, 1.5 and 2.0. In the view seated
    // in the element's own scope both are past the last line.
    put_part(&world, desktop, held, PRUNING_NODE, 2.1);
    put_part(&world, desktop, gone, PRUNING_NODE, 2.1);
    // The administrator's seat holds one of them well inside the line:
    // its own part of the entry is of the other sign.
    put_part(&world, seat, held, PRUNING_NODE, -1.6);
    let in_admin = seen(&engine, &admin, held, PRUNING_NODE);
    assert!(close_to(in_admin, 0.5), "{in_admin}");
    let outcome = world
        .run(|txn, ids| idle::run_without_reviews(txn, &world.env(), ids))
        .unwrap();
    assert_eq!(outcome.stage_d.pruned, vec![gone]);
    assert!(outcome.stage_d.to_gist.is_empty() && outcome.stage_d.to_stub.is_empty());
    let kept = world
        .begin()
        .unviewed()
        .element_node(held)
        .unwrap()
        .unwrap();
    assert_eq!(kept.state, ElementState::Active);
    assert_eq!(kept.form, mem_types::ElementForm::Full);
    // Rarity in one place is no ground to forget: it is still out of
    // work where it was, and in work where it is held.
    let lone = sid("desktop-alone");
    open_in(&engine, &lone, &["role/desktop"], QUIET);
    assert!(close_to(seen(&engine, &lone, held, PRUNING_NODE), 2.1));
}

// ----- section 31.2: a session whose seat changes, and none at all -----

#[test]
fn r31_2_a_round_still_open_when_the_seat_changes_closes_first_in_the_seat_it_was_measured_in() {
    let mut world = World::new();
    world.config.n_round = 3;
    scope(&world, "project/x", &[]);
    scope(&world, "project/y", &[]);
    let engine = Engine::new(&world.store, world.env());
    let session = sid("moves");
    open_in(&engine, &session, &["project/x"], QUIET);
    engine.close_turn(&session, BTreeMap::new()).unwrap();
    let first_seat = seat_of(&world, &session);
    let round = world
        .begin()
        .session(&session)
        .unwrap()
        .unwrap()
        .open_round
        .expect("a round");
    assert!(!world.begin().round(round).unwrap().unwrap().closed);
    // The next prompt names another stack: the open round closes first,
    // unrated, and the new turn begins a round in the new seat.
    let opened = engine
        .open_turn(
            &session,
            &OpenTurn {
                input_text: QUIET.to_owned(),
                first_reply: Some(1),
                stack: stack(&["project/y"]),
                ..OpenTurn::default()
            },
        )
        .unwrap();
    let closed = opened.round_closed_before.expect("the round closed");
    assert_eq!(closed.rating, None);
    assert!(world.begin().round(round).unwrap().unwrap().closed);
    assert_ne!(seat_of(&world, &session), first_seat);
    assert_ne!(opened.round, round);
    // The turn of the old seat keeps the seat it was made in.
    let turns: Vec<ScopeId> = dump(&world, &[Table::Turn])
        .into_iter()
        .filter_map(|row| match row {
            Row::Turn(turn) => Some(turn.seat),
            _ => None,
        })
        .collect();
    assert_eq!(turns, vec![first_seat, seat_of(&world, &session)]);
}

#[test]
fn r31_2_a_stack_given_empty_in_a_store_with_no_scope_writes_no_scope_row() {
    let world = world();
    let engine = engine(&world);
    let session = sid("plain");
    engine
        .open_turn(
            &session,
            &OpenTurn {
                input_text: INPUT.to_owned(),
                first_reply: Some(1),
                stack: Some(Vec::new()),
                ..OpenTurn::default()
            },
        )
        .unwrap();
    engine.close_turn(&session, BTreeMap::new()).unwrap();
    let txn = world.begin();
    for table in [Table::Scope, Table::Layer, Table::Record, Table::ViewWide] {
        assert_eq!(txn.count(table).unwrap(), 0, "{table:?}");
    }
    assert_eq!(seat_of(&world, &session), ScopeId::ROOT);
}

#[test]
fn r31_2_a_command_outside_any_session_sits_where_it_says_and_is_held_to_no_mode() {
    let world = world();
    let law = world
        .run(|txn, _| {
            crate::scopes::add(
                txn,
                &world.config,
                &crate::scopes::NewScope {
                    name: "role/law".to_owned(),
                    about: String::new(),
                    about_vector: None,
                    parents: Vec::new(),
                    mode: Some(ScopeMode::Read),
                },
            )
        })
        .unwrap()
        .id;
    let engine = engine(&world);
    // The scope's own mode is `read`, and a session that names no mode
    // holds it so. The user's own command, outside any session, writes
    // there all the same.
    let written = engine
        .seated(law)
        .write(
            None,
            WriteInput {
                kind: ElementKind::Fact,
                gist: "contracts are kept seven years".to_owned(),
                ..WriteInput::default()
            },
            &CallRef::default(),
        )
        .expect("the user's write");
    assert_eq!(
        world
            .begin()
            .unviewed()
            .element_node(written.node)
            .unwrap()
            .unwrap()
            .scope,
        law
    );
    let view = engine
        .read_as(Who::Seat(law, &[]), |txn| Ok(txn.view().cloned()))
        .unwrap()
        .expect("a view");
    let _ = Held::Free;
    assert_eq!(view.seat, law);
    // Outside a session and with no seat named, a command reads the root
    // and nothing of any scope.
    let listed = engine.list(None, 1, &CallRef::default()).unwrap();
    assert!(listed.listed.is_empty());
    let listed = engine
        .seated(law)
        .list(None, 1, &CallRef::default())
        .unwrap();
    assert_eq!(listed.listed, vec![IdRef::Element(written.id)]);
}

// ----- section 31.2: a store from before scopes joined as a scope -----

#[test]
fn r31_2_a_store_joined_becomes_one_scope_with_what_it_had_earned_as_that_scopes_record() {
    // The store joined: no scope of its own, two elements, and a seat
    // that has answered one of them.
    let old = world();
    let (old_id, old_called, old_fact) = {
        let engine = engine(&old);
        let (id, called) = write_in(
            &engine,
            "root",
            ElementKind::Procedure,
            "tag the release",
            &PUBLISH,
        );
        let (_, fact) = write_in(&engine, "root", ElementKind::Fact, "tags are signed", &[]);
        old.age();
        round_in(&engine, &sid("then"), &[], &[(id, 800)], 200);
        (id, called, fact)
    };
    let strength = old.weight(old_called, old_called);
    let prune = old.weight(old_called, PRUNING_NODE);
    let fact_strength = old.weight(old_fact, old_fact);
    assert!(strength > fact_strength, "the answered one earned more");
    let rows = dump(&old, Table::ALL.as_slice());

    // The store joined into has an element and a scope of its own.
    let new = world();
    scope(&new, "project/other", &[]);
    let engine = engine(&new);
    let (own_id, own) = write_in(
        &engine,
        "root",
        ElementKind::Fact,
        "what was here before",
        &[],
    );
    let before = rows_of_scope(&new, ScopeId::ROOT);
    let root_weights = dump(&new, &[Table::Weight]);

    let joined = engine
        .join(&rows, "project/old", "the old store")
        .expect("a join");
    assert_eq!(joined.elements, 2);
    let into = engine.scope_named("project/old").unwrap().id;

    // Ids are given anew: what was here keeps its own.
    let nodes: Vec<mem_types::ElementNode> = dump(&new, &[Table::ElementNode])
        .into_iter()
        .filter_map(|row| match row {
            Row::ElementNode(node) => Some(node),
            _ => None,
        })
        .collect();
    assert_eq!(nodes.len(), 3);
    assert_eq!(new.version(own).gist, "what was here before");
    assert_eq!(new.version(own).id, own_id);
    let brought: Vec<&mem_types::ElementNode> =
        nodes.iter().filter(|node| node.scope == into).collect();
    assert_eq!(brought.len(), 2);
    let called = brought
        .iter()
        .find(|node| new.version(node.node).gist == "tag the release")
        .expect("the procedure")
        .node;
    let fact = brought
        .iter()
        .find(|node| new.version(node.node).gist == "tags are signed")
        .expect("the fact")
        .node;
    assert_ne!(called, own);
    assert_ne!(
        new.version(called).id,
        old_id,
        "an id of the old store names nothing of its own here"
    );

    // What the old store had earned is the record of the new scope, and
    // of no other: the root's rows are as they were.
    assert!(close_to(part(&new, into, called, called), strength));
    assert!(close_to(part(&new, into, called, PRUNING_NODE), prune));
    assert!(close_to(part(&new, into, fact, fact), fact_strength));
    assert_eq!(part(&new, ScopeId::ROOT, called, called), 0.0);
    assert_eq!(dump(&new, &[Table::Weight]), root_weights);
    assert_eq!(rows_of_scope(&new, ScopeId::ROOT), before);
    // History stays behind: no turn, occasion or round came with it.
    assert!(dump(&new, &[Table::Turn, Table::Occasion, Table::Round]).is_empty());

    // A session in the scope is called by the same trigger and reads the
    // same strength; one elsewhere never meets it.
    // This store is younger than the one joined: what had long stopped
    // being recent there is not made recent here by that.
    let inside = sid("inside");
    let (_, offered) = open_in(&engine, &inside, &["project/old"], INPUT);
    assert_eq!(offered, vec![called]);
    assert!(close_to(seen(&engine, &inside, called, called), strength));
    let outside = sid("outside");
    let (_, offered) = open_in(&engine, &outside, &["project/other"], INPUT);
    assert!(offered.is_empty(), "{offered:?}");
    let (_, offered) = open_in(&engine, &sid("in-the-root"), &[], INPUT);
    assert_eq!(
        offered,
        vec![own],
        "only the root's own, written there just now"
    );

    // The moving averages came with the weights, as the scope's own
    // account: a fade call there takes back what attention added in the
    // old store, from that scope's record and no other.
    let account = record(&new, into, called)
        .expect("a record in the scope")
        .accounts
        .get(&into)
        .cloned()
        .expect("the seat's own account");
    assert!(account.averages.values().any(|average| average.n > 0));
    let taken = engine
        .fade(&inside, new.version(called).id, &CallRef::default())
        .expect("a fade call");
    assert!(taken.record.strength_taken > 0.0, "{:?}", taken.record);
    assert!(close_to(
        part(&new, into, called, called),
        strength - taken.record.strength_taken
    ));
    assert_eq!(dump(&new, &[Table::Weight]), root_weights);
}

#[test]
fn r31_2_only_a_store_with_no_scope_of_its_own_is_joined_and_never_as_the_root() {
    let old = world();
    {
        let engine = engine(&old);
        write_in(&engine, "root", ElementKind::Fact, "tags are signed", &[]);
    }
    let rows = dump(&old, Table::ALL.as_slice());
    let new = world();
    let engine = engine(&new);
    let before = dump(&new, Table::ALL.as_slice());
    assert_eq!(
        code_of(engine.join(&rows, "root", "the old store")),
        ErrorCode::BadArgument
    );
    // A store that has scopes is not one scope.
    let scoped = world();
    scope(&scoped, "project/x", &[]);
    let scoped_rows = dump(&scoped, Table::ALL.as_slice());
    assert_eq!(
        code_of(engine.join(&scoped_rows, "project/old", "a store with scopes")),
        ErrorCode::BadArgument
    );
    // An export with no store-wide row is no store.
    assert_eq!(
        code_of(engine.join(&[], "project/older", "no store")),
        ErrorCode::BadArgument
    );
    // A refusal leaves no element behind.
    let after: Vec<Row> = dump(&new, Table::ALL.as_slice())
        .into_iter()
        .filter(|row| !matches!(row, Row::Scope(_)))
        .collect();
    let before: Vec<Row> = before
        .into_iter()
        .filter(|row| !matches!(row, Row::Scope(_)))
        .collect();
    assert_eq!(after, before);
}

// ----- section 31.2: `scope use` -----

#[test]
fn r31_2_scope_use_holds_for_the_session_from_its_next_prompt_until_it_is_given_back() {
    let world = world();
    let x = scope(&world, "project/x", &[]);
    let y = scope(&world, "project/y", &[]);
    let engine = engine(&world);
    let s = sid("chooser");
    let named = |name: &str| crate::scopes::Named {
        name: name.to_owned(),
        mode: None,
    };
    // The client says project/x at every prompt.
    open_in(&engine, &s, &["project/x"], QUIET);
    assert_eq!(seat_of(&world, &s), x);
    // The change is for the next prompt, not this turn.
    let said = engine.scope_use(&s, &[named("project/y")], &[]).unwrap();
    assert!(said[0].contains("project/y"), "{said:?}");
    assert_eq!(seat_of(&world, &s), x);
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    // From then on it holds, whatever the client gives.
    for _ in 0..2 {
        open_in(&engine, &s, &["project/x"], QUIET);
        assert_eq!(seat_of(&world, &s), y);
        engine.close_turn(&s, BTreeMap::new()).unwrap();
    }
    // Another session of the same client is where the client says.
    let other = sid("another");
    open_in(&engine, &other, &["project/x"], QUIET);
    assert_eq!(seat_of(&world, &other), x);
    engine.close_turn(&other, BTreeMap::new()).unwrap();
    // The root can be named, and is a seat like any other.
    open_in(&engine, &s, &["project/x"], QUIET);
    engine.scope_use(&s, &[named("root")], &[]).unwrap();
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    open_in(&engine, &s, &["project/x"], QUIET);
    assert_eq!(seat_of(&world, &s), ScopeId::ROOT);
    // With no name the stack is the client's to give again.
    let said = engine.scope_use(&s, &[], &[]).unwrap();
    assert!(said[0].contains("the project's again"), "{said:?}");
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    open_in(&engine, &s, &["project/x"], QUIET);
    assert_eq!(seat_of(&world, &s), x);
    // A name that is no scope, a combined scope, and too many names are
    // refused, and the stack stays as it was.
    assert_eq!(
        code_of(engine.scope_use(&s, &[named("no/such")], &[])),
        ErrorCode::UnknownScope
    );
    let many: Vec<crate::scopes::Named> = (0..=world.config.stack_max)
        .map(|n| named(&format!("project/n{n}")))
        .collect();
    assert_eq!(
        code_of(engine.scope_use(&s, &many, &[])),
        ErrorCode::BadArgument
    );
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    open_in(&engine, &s, &["project/x"], QUIET);
    assert_eq!(seat_of(&world, &s), x);
}

// ----- found in review: a pass in a seat, modes, moves and shadows -----

fn pass_steps(pass: mem_types::PassId, amounts: &[i64]) -> mem_types::AttentionReport {
    mem_types::AttentionReport {
        subject: mem_types::ReportSubject::Pass(pass),
        method: "thinking_tokens".into(),
        unit: "tokens".into(),
        steps: amounts
            .iter()
            .enumerate()
            .map(|(at, amount)| mem_types::ReportStep {
                number: at as u64 + 1,
                amount: *amount,
                calls: Vec::new(),
                text: None,
            })
            .collect(),
        total: amounts.iter().sum(),
    }
}

/// Flags an element in the view of a seat, as cooling off there does.
fn flag_in(world: &World, seat: ScopeId, node: NodeId) {
    world
        .run(|txn, _| {
            let mut record = txn
                .record(seat, node)?
                .unwrap_or_else(|| mem_types::RecordRow {
                    scope: seat,
                    node,
                    ..mem_types::RecordRow::default()
                });
            record.view.state = ElementState::Active;
            record.view.flagged = true;
            record.view.flag_strength = 1.0;
            record.view.cooled_n = 1;
            txn.put_record(&record)?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn r31_6_an_idle_pass_in_a_seat_credits_and_nudges_through_the_books_of_the_seat() {
    let mut world = world();
    world.config.idle_every = 0;
    let x = scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (first_id, first) = write_in(
        &engine,
        "project/x",
        ElementKind::Fact,
        "the ledger closes monthly",
        &[],
    );
    let (second_id, second) = write_in(
        &engine,
        "project/x",
        ElementKind::Fact,
        "invoices are numbered by year",
        &[],
    );
    world.age();
    let s = sid("reviewer");
    let names = ["project/x"];
    round_in(&engine, &s, &names, &[], 100);
    // Both were attended in this seat before, so each stands below 0
    // toward the pruning node here, and both have cooled off since.
    for node in [first, second] {
        put_part(&world, x, node, PRUNING_NODE, -0.5);
        flag_in(&world, x, node);
    }
    // The seat's own mean share, which sizes a nudge.
    world
        .run(|txn, _| {
            let mut wide = txn.view_wide(x)?.unwrap_or(mem_types::ViewWide {
                seat: x,
                ..mem_types::ViewWide::default()
            });
            wide.s_mean = 0.4;
            txn.put_view_wide(&wide)?;
            Ok(())
        })
        .unwrap();
    let root_rows = dump(&world, &[Table::Weight]);

    let call = CallRef::reply;
    let pass = engine.idle_begin(Some(&s), &call(0)).expect("a pass");
    let shown = engine
        .idle_next(Some(&s), &call(1))
        .unwrap()
        .expect("a first review");
    let (credited_id, credited, nudged) = if shown.frame.contains(&format!("e{} ", first_id.get()))
    {
        (first_id, first, second)
    } else {
        (second_id, second, first)
    };
    // The model thinks about the first and answers it; the second is
    // shown and passed without a thought.
    engine
        .respond_in_pass(
            Some(&s),
            credited_id,
            &super::worked_example::response(mem_types::Response::Note, None),
            &call(3),
        )
        .expect("an answer in the review");
    assert!(engine.idle_next(Some(&s), &call(4)).unwrap().is_some());
    assert!(engine.idle_next(Some(&s), &call(5)).unwrap().is_none());
    engine
        .any_report(&pass_steps(pass, &[0, 300, 0, 0, 0]))
        .expect("the report of the pass");
    let strength_before = part(&world, x, credited, credited);
    let nudged_before = part(&world, x, nudged, PRUNING_NODE);
    // Every command of the pass carries the seat of the pass.
    let commands = world.begin().commands_of_pass(pass).unwrap();
    assert!(commands.len() >= 5);
    assert!(commands.iter().all(|command| command.seat == x));

    let outcome = engine
        .idle_end(Some(&s), &call(6))
        .expect("the pass ends in a seat that is not the root");
    assert!(world.begin().open_pass().unwrap().is_none());
    let attended: Vec<NodeId> = outcome.attended.iter().map(|(node, _)| *node).collect();
    assert_eq!(attended, vec![credited]);
    let g = outcome.attended[0].1;
    assert!(g > 0.0);
    // The gain is in the record of the seat, strength up and the entry
    // toward the pruning node down, and nothing of it is in the root's.
    assert!(close_to(
        part(&world, x, credited, credited) - strength_before,
        g
    ));
    assert!(close_to(part(&world, x, credited, PRUNING_NODE), -0.5 - g));
    // The one passed by was flagged: it is nudged once, in the seat, and
    // the flag is cleared.
    let nudges: Vec<NodeId> = outcome.nudged.iter().map(|(node, _)| *node).collect();
    assert_eq!(nudges, vec![nudged]);
    assert!(part(&world, x, nudged, PRUNING_NODE) > nudged_before);
    for node in [credited, nudged] {
        let record = record(&world, x, node).expect("the record of the seat");
        assert!(!record.view.flagged);
        // Settled account by account: nothing is left to settle.
        for account in record.accounts.values() {
            assert!(close_to(account.settle_base, account.put));
        }
    }
    assert_eq!(dump(&world, &[Table::Weight]), root_rows);
    // A pass can begin again: nothing was left open.
    round_in(&engine, &s, &names, &[], 100);
    engine
        .idle_begin(Some(&s), &call(0))
        .expect("the next pass");
    engine.idle_end(Some(&s), &call(1)).expect("and its end");
}

#[test]
fn r31_6_an_open_pass_lends_its_view_to_no_other_session() {
    let mut world = world();
    world.config.idle_every = 0;
    scope(&world, "project/x", &[]);
    let y = scope(&world, "project/y", &[]);
    let engine = engine(&world);
    let (in_x, _) = write_in(&engine, "project/x", ElementKind::Fact, "a fact of x", &[]);
    let (in_y, node_y) = write_in(&engine, "project/y", ElementKind::Fact, "a fact of y", &[]);
    world.age();
    let a = sid("in-x");
    let b = sid("in-y");
    round_in(&engine, &a, &["project/x"], &[], 100);
    engine
        .idle_begin(Some(&a), &CallRef::default())
        .expect("a pass of the session in x");
    // Another session works on while the pass is open (section 17). Its
    // commands are read in its own view, not in the pass's.
    open_in(&engine, &b, &["project/y"], QUIET);
    let said_better = |gist: &str| ReviseInput {
        gist: Some(gist.to_owned()),
        ..ReviseInput::default()
    };
    let (revised, _) = engine
        .revise(
            Some(&b),
            in_y,
            said_better("a fact of y, said better"),
            &CallRef::reply(1),
        )
        .expect("an element of its own seat");
    assert_eq!(revised.node, node_y);
    assert_eq!(world.node(node_y).scope, y);
    assert_eq!(world.version(node_y).gist, "a fact of y, said better");
    assert_eq!(
        code_of(engine.revise(
            Some(&b),
            in_x,
            said_better("not its to say"),
            &CallRef::reply(2)
        )),
        ErrorCode::OutOfScope
    );
    // What the turn made carries the seat of its session, not the pass's.
    let seats: Vec<ScopeId> = dump(&world, &[Table::Command])
        .into_iter()
        .filter_map(|row| match row {
            Row::Command(command) if command.session.as_ref() == Some(&b) => Some(command.seat),
            _ => None,
        })
        .collect();
    assert!(!seats.is_empty());
    assert!(seats.iter().all(|seat| *seat == y), "{seats:?}");
    engine.close_turn(&b, BTreeMap::new()).unwrap();
    // The pass keeps its own view to the end.
    engine
        .look_outside_turn(Some(&a), in_x, &CallRef::default())
        .expect("the pass sees its seat");
    assert_eq!(
        code_of(engine.look_outside_turn(Some(&a), in_y, &CallRef::default())),
        ErrorCode::OutOfScope
    );
    engine
        .idle_end(Some(&a), &CallRef::default())
        .expect("the pass ends");
}

#[test]
fn r31_3_resolving_an_element_needs_its_scope_held_full() {
    let world = world();
    scope(&world, "role/law", &[]);
    scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "role/law",
        ElementKind::Commitment,
        "file the return by March",
        &PUBLISH,
    );
    world.age();
    let s = sid("clerk");
    let resolve = super::worked_example::response(mem_types::Response::Resolve, None);
    for held in ["role/law:read", "role/law:weights"] {
        open_in(&engine, &s, &[held, "project/x"], QUIET);
        let before = dump(&world, &[Table::ElementNode, Table::Occasion]);
        assert_eq!(
            code_of(engine.respond(&s, id, &resolve, &CallRef::reply(1))),
            ErrorCode::ScopeMode,
            "{held}"
        );
        // Refused whole: no occasion was opened and the element is as it
        // was, for this view and every other.
        assert_eq!(dump(&world, &[Table::ElementNode, Table::Occasion]), before);
        assert_eq!(world.node(e).state, ElementState::Active);
        // Any other answer is the session's to give.
        engine
            .respond(
                &s,
                id,
                &super::worked_example::response(mem_types::Response::Later, None),
                &CallRef::reply(2),
            )
            .expect("later is an answer of the view");
        engine.close_turn(&s, BTreeMap::new()).unwrap();
    }
    let full = sid("counsel");
    open_in(&engine, &full, &["role/law", "project/x"], QUIET);
    engine
        .respond(&full, id, &resolve, &CallRef::reply(1))
        .expect("held full");
    assert_eq!(world.node(e).state, ElementState::Resolved);
}

#[test]
fn r31_9_a_record_left_behind_by_a_move_takes_no_part_in_what_stage_d_reads() {
    let world = world();
    let x = scope(&world, "project/x", &[]);
    let y = scope(&world, "project/y", &[]);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "project/x",
        ElementKind::Procedure,
        "tag the release",
        &PUBLISH,
    );
    world.age();
    let s = sid("mover");
    let names = ["project/x", "project/y"];
    round_in(&engine, &s, &names, &[(id, 600)], 400);
    open_in(&engine, &s, &names, QUIET);
    engine
        .revise(
            Some(&s),
            id,
            ReviseInput {
                scope: Some("project/y".to_owned()),
                ..ReviseInput::default()
            },
            &CallRef::default(),
        )
        .expect("a move");
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    // What project/x held of it is left in place, and does nothing.
    assert!(
        dump(&world, &[Table::Layer])
            .iter()
            .any(|row| matches!(row, Row::Layer(entry) if entry.scope == x && entry.owner == e))
    );
    let least = || {
        let txn = world.begin();
        let scopes = crate::scopes::Scopes::read(txn.as_ref()).unwrap();
        crate::shared::least_prune_weight(txn.as_ref(), &scopes, &world.node(e)).unwrap()
    };
    // Every view that sees it now holds it far toward the pruning node.
    let seat = seat_of(&world, &s);
    let held: f64 = [seat, y]
        .iter()
        .map(|scope| part(&world, *scope, e, PRUNING_NODE))
        .sum();
    put_part(
        &world,
        y,
        e,
        PRUNING_NODE,
        40.0 - held + part(&world, y, e, PRUNING_NODE),
    );
    let read = least();
    assert!(
        close_to(read, 40.0) || read >= 40.0 - 1e-9,
        "the scope it left holds nothing of it: {read}"
    );
    assert!(read > 0.0);
}

#[test]
fn r31_9_stage_d_reads_a_shadow_as_its_views_do_with_what_it_shadows() {
    let world = world();
    let x = scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (wide_id, wide) = write_in(
        &engine,
        "root",
        ElementKind::Caution,
        "do not publish on a Friday",
        &PUBLISH,
    );
    world.age();
    let narrow = engine
        .seated(x)
        .write(
            None,
            WriteInput {
                kind: ElementKind::Caution,
                gist: "here, do not publish before the audit".to_owned(),
                do_: Some("wait for the audit".to_owned()),
                why: Some("the audit freezes the ledger".to_owned()),
                scope: Some("project/x".to_owned()),
                shadows: Some(wide_id),
                ..WriteInput::default()
            },
            &CallRef::default(),
        )
        .expect("a shadow");
    world.age();
    // The wider one is well attended; the shadow's own entry has risen.
    world
        .run(|txn, _| {
            let mut entry = txn
                .weight(wide, PRUNING_NODE)?
                .unwrap_or(mem_types::WeightEntry {
                    owner: wide,
                    target: PRUNING_NODE,
                    ..mem_types::WeightEntry::default()
                });
            entry.weight = -30.0;
            txn.put_weight(&entry)?;
            Ok(())
        })
        .unwrap();
    put_part(&world, x, narrow.node, PRUNING_NODE, 5.0);
    let inside = sid("inside");
    open_in(&engine, &inside, &["project/x"], QUIET);
    let viewed = seen(&engine, &inside, narrow.node, PRUNING_NODE);
    assert!(close_to(viewed, -25.0), "{viewed}");
    let txn = world.begin();
    let scopes = crate::scopes::Scopes::read(txn.as_ref()).unwrap();
    let least =
        crate::shared::least_prune_weight(txn.as_ref(), &scopes, &world.node(narrow.node)).unwrap();
    assert!(
        close_to(least, viewed),
        "stage D reads what the view holds: {least} and {viewed}"
    );
}

#[test]
fn r31_5_a_weight_between_two_shadowed_elements_is_read_once() {
    let world = world();
    let x = scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (p_id, p) = write_in(
        &engine,
        "root",
        ElementKind::Fact,
        "the ledger is in euros",
        &[],
    );
    let (s_id, s) = write_in(
        &engine,
        "root",
        ElementKind::Fact,
        "the bank is in Lyon",
        &[],
    );
    world.age();
    let shadow = |of, gist: &str| {
        engine
            .seated(x)
            .write(
                None,
                WriteInput {
                    kind: ElementKind::Fact,
                    gist: gist.to_owned(),
                    scope: Some("project/x".to_owned()),
                    shadows: Some(of),
                    ..WriteInput::default()
                },
                &CallRef::default(),
            )
            .expect("a shadow")
            .node
    };
    let o = shadow(p_id, "here the ledger is in francs");
    let n = shadow(s_id, "here the bank is in Geneva");
    world
        .run(|txn, _| {
            txn.put_weight(&mem_types::WeightEntry {
                owner: p,
                target: s,
                weight: 0.75,
                ..mem_types::WeightEntry::default()
            })?;
            Ok(())
        })
        .unwrap();
    let inside = sid("inside");
    open_in(&engine, &inside, &["project/x"], QUIET);
    // The one stands in for its owner, the other for its target: the one
    // weight the two wider elements hold is read once.
    assert!(close_to(seen(&engine, &inside, o, n), 0.75));
    // And an entry of the shadow's own to the wider target adds to it.
    put_part(&world, x, o, s, 0.25);
    assert!(close_to(seen(&engine, &inside, o, n), 1.0));
}

#[test]
fn r31_12_29_a_fade_by_a_session_that_holds_a_scope_read_leaves_that_scope_as_it_was() {
    let world = world();
    let law = scope(&world, "role/law", &[]);
    scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "role/law",
        ElementKind::Procedure,
        "cite the clause",
        &PUBLISH,
    );
    world.age();
    // Two sessions of one seat: the mode is the session's, the seat's
    // accounts are shared. The first holds the role's scope `weights` and
    // earns there.
    let writer = sid("writer");
    let reader = sid("reader");
    let started_with = part(&world, law, e, e);
    round_in(
        &engine,
        &writer,
        &["role/law:weights", "project/x"],
        &[(id, 600)],
        400,
    );
    open_in(&engine, &reader, &["role/law:read", "project/x"], INPUT);
    assert_eq!(seat_of(&world, &writer), seat_of(&world, &reader));
    let seat = seat_of(&world, &reader);
    assert!(
        record(&world, seat, e)
            .expect("the record of the seat")
            .accounts
            .contains_key(&law),
        "the seat has an account for the scope the first session earned in"
    );
    let before = rows_of_scope(&world, law);
    assert!(part(&world, law, e, e) > started_with);
    // The second fades the element: the scope it holds `read` is as it
    // was, and the account kept for it is untouched.
    let account_before = record(&world, seat, e).unwrap().accounts[&law].clone();
    engine
        .fade(&reader, id, &CallRef::default())
        .expect("a fade call");
    engine.close_turn(&reader, BTreeMap::new()).unwrap();
    assert_eq!(rows_of_scope(&world, law), before);
    assert_eq!(
        record(&world, seat, e).unwrap().accounts[&law],
        account_before
    );
    // The session that holds it `weights` can still take back what the
    // seat put there.
    open_in(&engine, &writer, &["role/law:weights", "project/x"], INPUT);
    engine
        .fade(&writer, id, &CallRef::default())
        .expect("a fade call");
    engine.close_turn(&writer, BTreeMap::new()).unwrap();
    assert!(close_to(part(&world, law, e, e), started_with));
}

#[test]
fn r31_2_a_stack_asked_with_scope_use_waits_for_a_prompt() {
    let world = world();
    let x = scope(&world, "project/x", &[]);
    let y = scope(&world, "project/y", &[]);
    let engine = engine(&world);
    let s = sid("chooser");
    open_in(&engine, &s, &["project/x"], INPUT);
    engine
        .scope_use(
            &s,
            &[crate::scopes::Named {
                name: "project/y".to_owned(),
                mode: None,
            }],
            &[],
        )
        .unwrap();
    // A long run cut in two, and a turn a command opens, are not prompts:
    // the work on the same input stays in the seat it began in.
    for cut in [true, false] {
        engine
            .open_turn(
                &s,
                &OpenTurn {
                    input_text: INPUT.to_owned(),
                    first_reply: Some(2),
                    cut,
                    ..OpenTurn::default()
                },
            )
            .expect("a turn that no prompt opened");
        assert_eq!(seat_of(&world, &s), x, "cut: {cut}");
    }
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    // The next prompt takes it.
    open_in(&engine, &s, &["project/x"], QUIET);
    assert_eq!(seat_of(&world, &s), y);
}

// ----- found in review: a join made once, where a write goes, stats -----

#[test]
fn r31_2_a_store_is_joined_once_and_a_second_join_of_it_brings_nothing() {
    let old = world();
    {
        let engine = engine(&old);
        write_in(
            &engine,
            "root",
            ElementKind::Fact,
            "tags are signed",
            &PUBLISH,
        );
        write_in(
            &engine,
            "root",
            ElementKind::Fact,
            "builds are nightly",
            &[],
        );
    }
    let rows = dump(&old, Table::ALL.as_slice());
    let new = world();
    let engine = engine(&new);
    assert!(engine.joined_before("the old store").unwrap().is_none());
    let first = engine
        .join(&rows, "project/old", "the old store")
        .expect("a join");
    assert_eq!((first.elements, first.again), (2, false));
    // The scope holds that the store was joined, with what it brought.
    let into = engine.scope_named("project/old").unwrap();
    assert_eq!(into.joined, vec![first.note("the old store")]);
    let (scope, before) = engine
        .joined_before("the old store")
        .unwrap()
        .expect("the join is held");
    assert_eq!(scope, "project/old");
    assert!(before.again);
    // Asked again, whatever scope it names, nothing is brought and the
    // answer is the first one's.
    let held = dump(&new, Table::ALL.as_slice());
    for scope in ["project/old", "project/elsewhere"] {
        let again = engine
            .join(&rows, scope, "the old store")
            .expect("a join asked again");
        assert!(again.again);
        assert_eq!(
            (again.elements, again.triggers, again.weights),
            (first.elements, first.triggers, first.weights)
        );
    }
    let after: Vec<Row> = dump(&new, Table::ALL.as_slice())
        .into_iter()
        .filter(|row| !matches!(row, Row::Scope(scope) if scope.name == "project/elsewhere"))
        .collect();
    assert_eq!(after, held);
    // A join names the store joined; another store is another join.
    assert_eq!(
        code_of(engine.join(&rows, "project/old", "  ")),
        ErrorCode::BadArgument
    );
    let other = engine
        .join(&rows, "project/other", "another store")
        .expect("another store");
    assert_eq!((other.elements, other.again), (2, false));
}

#[test]
fn r31_3_a_session_that_sits_in_its_project_and_global_alone_writes_to_the_project() {
    let world = world();
    let x = scope(&world, "project/x", &[]);
    scope(&world, "global", &[]);
    scope(&world, "role/reviewer", &[]);
    let engine = engine(&world);
    let fact = |gist: &str| WriteInput {
        gist: gist.to_owned(),
        // What the client says of the project, whatever the session loads.
        project_scope: Some("project/x".to_owned()),
        ..WriteInput::default()
    };
    let scope_of = |node: NodeId| world.node(node).scope;
    // The project's scope and `global`, and nothing else: loading
    // `global` does not move what the project learns out of the project.
    let plain = sid("plain");
    open_in(&engine, &plain, &["project/x", "global"], QUIET);
    let written = engine
        .write(
            Some(&plain),
            fact("the ledger is in euros"),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(scope_of(written.node), x);
    // A session that loads a role as well sits in a narrower seat, and
    // what it writes stays there: no other role of the project sees it.
    let reviewer = sid("reviewer");
    open_in(
        &engine,
        &reviewer,
        &["role/reviewer", "project/x", "global"],
        QUIET,
    );
    let seat = seat_of(&world, &reviewer);
    assert_ne!(seat, x);
    let written = engine
        .write(
            Some(&reviewer),
            fact("this reviewer prefers short diffs"),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(scope_of(written.node), seat);
    // The project's scope alone is its own seat.
    let alone = sid("alone");
    open_in(&engine, &alone, &["project/x"], QUIET);
    let written = engine
        .write(
            Some(&alone),
            fact("invoices are numbered"),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(scope_of(written.node), x);
    // Held less than `full`, the project's scope takes no new element.
    let reader = sid("reader");
    open_in(&engine, &reader, &["project/x:weights", "global"], QUIET);
    let written = engine
        .write(
            Some(&reader),
            fact("a note of the reader's"),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(scope_of(written.node), seat_of(&world, &reader));
}

#[test]
fn r31_10_stats_gives_the_counts_of_section_30_3_for_each_scope() {
    let world = world();
    let x = scope(&world, "project/x", &[]);
    scope(&world, "project/y", &[]);
    let engine = engine(&world);
    write_in(
        &engine,
        "root",
        ElementKind::Fact,
        "a fact of the root",
        &[],
    );
    let (_, leased) = write_in(
        &engine,
        "project/x",
        ElementKind::Procedure,
        "tag the release",
        &PUBLISH,
    );
    let (_, flagged) = write_in(
        &engine,
        "project/x",
        ElementKind::Caution,
        "do not publish on a Friday",
        &PUBLISH,
    );
    write_in(&engine, "project/y", ElementKind::Fact, "a fact of y", &[]);
    // What a seat keeps of an element is in that seat's record: one is
    // leased there, one is flagged and marked there.
    world
        .run(|txn, _| {
            for (node, state, mark) in [
                (leased, ElementState::Leased, false),
                (flagged, ElementState::Active, true),
            ] {
                let mut record = txn.record(x, node)?.unwrap_or(mem_types::RecordRow {
                    scope: x,
                    node,
                    ..mem_types::RecordRow::default()
                });
                record.view.state = state;
                record.view.flagged = mark;
                record.view.marked = mark;
                txn.put_record(&record)?;
            }
            Ok(())
        })
        .unwrap();
    let stats = engine.stats().unwrap();
    assert_eq!(stats["elements"], 4);
    assert_eq!(stats["flagged"], 1);
    assert_eq!(stats["marked"], 1);
    let of_x = &stats["by_scope"]["project/x"];
    assert_eq!(of_x["elements"], 2, "{stats}");
    assert_eq!(of_x["live"], 2);
    assert_eq!(of_x["by_kind"]["procedure"], 1);
    assert_eq!(of_x["by_kind"]["caution"], 1);
    assert_eq!(of_x["by_state"]["leased"], 1);
    assert_eq!(of_x["by_state"]["active"], 1);
    assert_eq!(of_x["by_form"]["full"], 2);
    assert_eq!(of_x["flagged"], 1);
    assert_eq!(of_x["marked"], 1);
    let of_y = &stats["by_scope"]["project/y"];
    assert_eq!(of_y["elements"], 1);
    assert_eq!(of_y["by_kind"]["fact"], 1);
    assert_eq!(of_y["flagged"], 0);
    assert_eq!(stats["by_scope"]["root"]["elements"], 1);
    // The parts add up to the whole.
    let total: u64 = stats["by_scope"]
        .as_object()
        .unwrap()
        .values()
        .map(|scope| scope["elements"].as_u64().unwrap())
        .sum();
    assert_eq!(total, 4);
}

// ----- found in the second review -----

#[test]
fn r31_3_a_review_resolves_nothing_whose_scope_is_not_held_full_whatever_its_kind() {
    let mut world = world();
    world.config.idle_every = 0;
    scope(&world, "role/law", &[]);
    scope(&world, "project/x", &[]);
    let engine = engine(&world);
    // A fact: in work `resolve` is no answer to one, in a review it ends
    // any element.
    let (id, e) = write_in(
        &engine,
        "role/law",
        ElementKind::Fact,
        "returns are filed by March",
        &[],
    );
    world.age();
    let s = sid("clerk");
    let names = ["role/law:weights", "project/x"];
    round_in(&engine, &s, &names, &[], 100);
    let seat = seat_of(&world, &s);
    put_part(&world, seat, e, PRUNING_NODE, -0.5);
    flag_in(&world, seat, e);
    let call = CallRef::reply;
    engine.idle_begin(Some(&s), &call(0)).expect("a pass");
    let shown = engine
        .idle_next(Some(&s), &call(1))
        .unwrap()
        .expect("a review");
    assert!(
        shown.frame.contains(&format!("e{} ", id.get())),
        "{}",
        shown.frame
    );
    let before = dump(&world, &[Table::ElementNode, Table::Occasion]);
    assert_eq!(
        code_of(engine.respond_in_pass(
            Some(&s),
            id,
            &super::worked_example::response(mem_types::Response::Resolve, None),
            &call(2),
        )),
        ErrorCode::ScopeMode
    );
    assert_eq!(dump(&world, &[Table::ElementNode, Table::Occasion]), before);
    assert_eq!(world.node(e).state, ElementState::Active);
    engine
        .respond_in_pass(
            Some(&s),
            id,
            &super::worked_example::response(mem_types::Response::Later, None),
            &call(3),
        )
        .expect("later is an answer of the view");
    engine.idle_end(Some(&s), &call(4)).expect("the pass ends");
    assert_eq!(world.node(e).state, ElementState::Active);
}

#[test]
fn r31_10_a_pass_begun_in_a_turn_leaves_its_mark_there_with_the_seat_it_was_made_in() {
    let mut world = world();
    world.config.idle_every = 0;
    let x = scope(&world, "project/x", &[]);
    let engine = engine(&world);
    write_in(
        &engine,
        "project/x",
        ElementKind::Fact,
        "the ledger closes monthly",
        &[],
    );
    world.age();
    let s = sid("reviewer");
    round_in(&engine, &s, &["project/x"], &[], 100);
    let (turn_no, _) = open_in(&engine, &s, &["project/x"], QUIET);
    let pass = engine
        .idle_begin(Some(&s), &CallRef::reply(1))
        .expect("a pass");
    engine
        .idle_end(Some(&s), &CallRef::reply(2))
        .expect("the pass ends");
    let of_turn = world.begin().commands_of_turn(turn_no).unwrap();
    let of_pass = world.begin().commands_of_pass(pass).unwrap();
    assert!(of_turn.iter().any(|c| c.op == "idle begin"), "{of_turn:?}");
    assert!(!of_pass.is_empty());
    for command in of_turn.iter().chain(&of_pass) {
        if command.op.starts_with("idle") {
            assert_eq!(command.seat, x, "{command:?}");
        }
    }
}

#[test]
fn r32_4_what_a_review_measured_on_an_element_merged_away_in_it_is_the_kept_elements() {
    let mut world = world();
    world.config.idle_every = 0;
    let x = scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (first_id, first) = write_in(
        &engine,
        "project/x",
        ElementKind::Fact,
        "the ledger closes monthly",
        &[],
    );
    let (second_id, second) = write_in(
        &engine,
        "project/x",
        ElementKind::Fact,
        "the ledger is closed each month",
        &[],
    );
    world.age();
    let s = sid("reviewer");
    round_in(&engine, &s, &["project/x"], &[], 100);
    for node in [first, second] {
        put_part(&world, x, node, PRUNING_NODE, -0.5);
        flag_in(&world, x, node);
    }
    let call = CallRef::reply;
    let pass = engine.idle_begin(Some(&s), &call(0)).expect("a pass");
    let shown = engine
        .idle_next(Some(&s), &call(1))
        .unwrap()
        .expect("a first review");
    // The one under review is thought about and then merged into the
    // other, which is not under review here.
    let (drop_id, drop, keep_id, keep) = if shown.frame.contains(&format!("e{} ", first_id.get())) {
        (first_id, first, second_id, second)
    } else {
        (second_id, second, first_id, first)
    };
    let strength_before = part(&world, x, keep, keep) + part(&world, x, drop, drop);
    // It is merged without being answered, and the step that merges it
    // is the one that thought: that step operates on the one merged away
    // as much as on the one kept, which has no place in this review.
    engine
        .merge(Some(&s), keep_id, drop_id, None, &call(2))
        .expect("a merge in the review");
    while engine.idle_next(Some(&s), &call(3)).unwrap().is_some() {}
    engine
        .any_report(&pass_steps(pass, &[0, 300, 0, 0]))
        .expect("the report of the pass");
    let outcome = engine.idle_end(Some(&s), &call(4)).expect("the pass ends");
    // All the pass measured was measured on the one merged away. It is
    // credited, whole, to the one kept.
    assert!(
        outcome.attended.iter().all(|(node, _)| *node != drop),
        "{:?}",
        outcome.attended
    );
    let credited: f64 = outcome
        .attended
        .iter()
        .filter(|(node, _)| *node == keep)
        .map(|(_, g)| *g)
        .sum();
    assert!(close_to(credited, 1.0), "{:?}", outcome.attended);
    assert!(close_to(
        part(&world, x, keep, keep),
        strength_before + credited
    ));
    assert!(record(&world, x, drop).is_none());
}

#[test]
fn r32_4_the_close_of_a_turn_keeps_nothing_in_a_seat_for_an_element_merged_away_in_it() {
    let world = world();
    let x = scope(&world, "project/x", &[]);
    let engine = engine(&world);
    let (keep_id, keep) = write_in(
        &engine,
        "project/x",
        ElementKind::Procedure,
        "tag the release after the build",
        &PUBLISH,
    );
    let (drop_id, drop) = write_in(
        &engine,
        "project/x",
        ElementKind::Procedure,
        "build first, then tag the release",
        &PUBLISH,
    );
    world.age();
    let s = sid("merger");
    let (_, offered) = open_in(&engine, &s, &["project/x"], INPUT);
    assert!(
        offered.contains(&keep) && offered.contains(&drop),
        "{offered:?}"
    );
    engine
        .report(&s, &super::worked_example::report(&s, &[300]))
        .unwrap();
    engine
        .merge(Some(&s), keep_id, drop_id, None, &CallRef::reply(1))
        .expect("a merge");
    assert!(record(&world, x, drop).is_none());
    engine.close_turn(&s, BTreeMap::new()).unwrap();
    // The record of the one merged away went with the merge, and the
    // close makes none again.
    assert!(record(&world, x, drop).is_none());
    assert!(record(&world, x, keep).is_some());
}

#[test]
fn r17_a_pass_waits_for_the_sessions_of_its_own_seat_and_for_no_other() {
    let mut world = world();
    world.config.idle_every = 0;
    scope(&world, "project/x", &[]);
    scope(&world, "project/y", &[]);
    let engine = engine(&world);
    world.age();
    let a = sid("in-x");
    let beside = sid("also-in-x");
    let elsewhere = sid("in-y");
    // A session of another seat is at work, its turn open.
    open_in(&engine, &elsewhere, &["project/y"], QUIET);
    // The seat of x is idle all the same: the line that offers a pass is
    // printed at its prompt, and nothing says a pass cannot start.
    let opened = engine
        .open_turn(
            &a,
            &OpenTurn {
                input_text: QUIET.to_owned(),
                first_reply: Some(1),
                stack: stack(&["project/x"]),
                prompt: true,
                ..OpenTurn::default()
            },
        )
        .expect("a turn");
    let point = engine.prompt_point(opened.turn).expect("the prompt point");
    assert!(
        point
            .frames
            .iter()
            .any(|frame| frame.contains(crate::frames::IDLE_DUE_LINE)),
        "{:?}",
        point.frames
    );
    engine.shown(point.outcome.point).expect("shown");
    assert_eq!(engine.idle_due(Some(&a)).unwrap(), None);
    // A second session of the seat of x opens a turn: that seat is at
    // work, and its pass waits.
    open_in(&engine, &beside, &["project/x"], QUIET);
    assert_eq!(
        engine.idle_due(Some(&a)).unwrap(),
        Some("a turn is open in another session of this seat")
    );
    assert_eq!(
        engine
            .idle_begin(Some(&a), &CallRef::reply(1))
            .unwrap_err()
            .code(),
        Some(ErrorCode::NotDue)
    );
    // The session of y is held up by neither: nobody else sits there.
    assert_eq!(engine.idle_due(Some(&elsewhere)).unwrap(), None);
    // When the other session of x has closed its turn the pass begins,
    // with the turn in y still open.
    answer_and_close(&engine, &beside, &[], 100);
    engine
        .idle_begin(Some(&a), &CallRef::reply(1))
        .expect("a pass of the seat of x");
    assert!(
        world
            .begin()
            .open_turns()
            .unwrap()
            .iter()
            .any(|turn| turn.session == elsewhere)
    );
}
