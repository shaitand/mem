// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Scopes, through [`Engine`]: the seat of a session, what it sees, how
//! what it earns is shared, what a fade call gives back, what near siblings
//! lend, modes, shadows and pruning across views (SPEC.md section 31).

use super::worked_example::{report, response};
use super::{CallRef, Closed, Engine, OpenTurn, Who};
use crate::scopes::{self, Named, NewScope, Scopes};
use crate::testkit::{INPUT, World, at_cos};
use crate::versions::WriteInput;
use mem_types::{
    ElementId, ElementKind, ErrorCode, MeaningVector, NodeId, PRUNING_NODE, Rating, RecordRow,
    Response, Row, ScopeId, ScopeMode, SessionId, Table, TriggerType, TurnNo, ViewWide,
};
use std::collections::BTreeMap;

pub(super) const PUBLISH: [(TriggerType, &str); 1] = [(TriggerType::Keyword, "publish")];

pub(super) fn world() -> World {
    let mut world = World::new();
    world.config.n_round = 1;
    world
}

pub(super) fn engine(world: &World) -> Engine<'_> {
    Engine::new(&world.store, world.env())
}

pub(super) fn sid(name: &str) -> SessionId {
    SessionId::from(name)
}

pub(super) fn close_to(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

/// Makes a plain scope under the root, or under the parents named.
pub(super) fn scope(world: &World, name: &str, parents: &[&str]) -> ScopeId {
    scope_about(world, name, "", None, parents)
}

/// Makes a plain scope with what it is for and the vector of that line.
pub(super) fn scope_about(
    world: &World,
    name: &str,
    about: &str,
    vector: Option<MeaningVector>,
    parents: &[&str],
) -> ScopeId {
    world
        .run(|txn, _| {
            scopes::add(
                txn,
                &world.config,
                &NewScope {
                    name: name.to_owned(),
                    about: about.to_owned(),
                    about_vector: vector.clone(),
                    parents: parents.iter().map(|parent| (*parent).to_owned()).collect(),
                    mode: None,
                },
            )
        })
        .expect("a new scope")
        .id
}

#[allow(dead_code)]
pub(super) fn scope_id(world: &World, name: &str) -> ScopeId {
    Scopes::read(world.begin().as_ref())
        .unwrap()
        .named(name)
        .unwrap_or_else(|| panic!("no scope named {name}"))
        .id
}

pub(super) fn stack(names: &[&str]) -> Option<Vec<Named>> {
    Some(
        names
            .iter()
            .map(|name| Named::parse(name).expect("a stack entry"))
            .collect(),
    )
}

/// Writes an element in a scope, as a command of the user's outside any
/// session.
pub(super) fn write_in(
    engine: &Engine<'_>,
    scope_name: &str,
    kind: ElementKind,
    gist: &str,
    triggers: &[(TriggerType, &str)],
) -> (ElementId, NodeId) {
    let seat = engine.scope_named(scope_name).expect("the scope").id;
    let procedure_like = kind.is_procedure_like();
    let outcome = engine
        .seated(seat)
        .write(
            None,
            WriteInput {
                kind,
                gist: gist.to_owned(),
                do_: procedure_like.then(|| format!("do {gist}")),
                why: procedure_like.then(|| format!("why {gist}")),
                triggers: triggers
                    .iter()
                    .map(|(kind, pattern)| crate::triggers::TriggerInput {
                        kind: *kind,
                        pattern: (*pattern).to_owned(),
                    })
                    .collect(),
                scope: Some(scope_name.to_owned()),
                ..WriteInput::default()
            },
            &CallRef::default(),
        )
        .expect("a write in a scope");
    (outcome.id, outcome.node)
}

/// Opens a turn of a session with a stack; gives the turn and what was
/// offered at the prompt point, confirmed shown.
pub(super) fn open_in(
    engine: &Engine<'_>,
    session: &SessionId,
    names: &[&str],
    input: &str,
) -> (TurnNo, Vec<NodeId>) {
    let opened = engine
        .open_turn(
            session,
            &OpenTurn {
                input_text: input.to_owned(),
                first_reply: Some(1),
                stack: stack(names),
                prompt: true,
                ..OpenTurn::default()
            },
        )
        .expect("a turn");
    let point = engine.prompt_point(opened.turn).expect("the prompt point");
    engine.shown(point.outcome.point).expect("shown");
    (opened.turn, point.outcome.offered)
}

/// One round of a session: it answers each of `answered` in a step of its
/// own with that much thinking, thinks `rest` more, rates the round usual
/// and closes the turn.
pub(super) fn round_in(
    engine: &Engine<'_>,
    session: &SessionId,
    names: &[&str],
    answered: &[(ElementId, i64)],
    rest: i64,
) -> Closed {
    open_in(engine, session, names, INPUT);
    answer_and_close(engine, session, answered, rest)
}

pub(super) fn answer_and_close(
    engine: &Engine<'_>,
    session: &SessionId,
    answered: &[(ElementId, i64)],
    rest: i64,
) -> Closed {
    let mut amounts: Vec<i64> = Vec::new();
    for (id, amount) in answered {
        amounts.push(*amount);
        engine
            .report(session, &report(session, &amounts))
            .expect("a report");
        let (_, point) = engine
            .respond(
                session,
                *id,
                &response(Response::Followed, None),
                &CallRef::reply(amounts.len() as u64),
            )
            .expect("a response");
        engine.shown(point.outcome.point).expect("shown");
    }
    amounts.push(rest);
    engine
        .report(session, &report(session, &amounts))
        .expect("the last report");
    engine.rate(session, Rating::Usual).expect("a rating");
    engine
        .close_turn(session, BTreeMap::new())
        .expect("the turn closes")
}

/// What one scope's record holds of an entry; 0 where it has none.
pub(super) fn part(world: &World, scope: ScopeId, owner: NodeId, target: NodeId) -> f64 {
    crate::view::part(world.begin().as_ref(), scope, owner, target)
        .unwrap()
        .unwrap_or(0.0)
}

/// The effective value of an entry in the view of a session.
pub(super) fn seen(engine: &Engine<'_>, session: &SessionId, owner: NodeId, target: NodeId) -> f64 {
    engine
        .read_as(Who::Session(session), |txn| {
            Ok(txn.weight(owner, target)?.map_or(0.0, |entry| entry.weight))
        })
        .unwrap()
}

pub(super) fn record(world: &World, seat: ScopeId, node: NodeId) -> Option<RecordRow> {
    world.begin().record(seat, node).unwrap()
}

pub(super) fn set_drawn(world: &World, seat: ScopeId, drawn: &[(ScopeId, f64)]) {
    world
        .run(|txn, _| {
            let mut wide = txn.view_wide(seat)?.unwrap_or(ViewWide {
                seat,
                ..ViewWide::default()
            });
            wide.drawn = drawn.iter().copied().collect();
            txn.put_view_wide(&wide)?;
            Ok(())
        })
        .unwrap();
}

/// Every row of every table, for comparing two stores or two moments.
pub(super) fn dump(world: &World, tables: &[Table]) -> Vec<Row> {
    let txn = world.begin();
    let mut rows = Vec::new();
    for table in tables {
        let count = usize::try_from(txn.count(*table).unwrap()).unwrap();
        rows.extend(txn.scan(*table, 0, count.max(1)).unwrap());
    }
    rows
}

/// The three roles of section 31.8 and the two seats over them.
struct Roles {
    desktop: ScopeId,
    budget: ScopeId,
    books: ScopeId,
}

const ADMIN: [&str; 2] = ["role/desktop", "role/budget"];
const KEEPER: [&str; 2] = ["role/desktop", "role/books"];

fn roles(world: &World) -> Roles {
    Roles {
        desktop: scope(world, "role/desktop", &[]),
        budget: scope(world, "role/budget", &[]),
        books: scope(world, "role/books", &[]),
    }
}

// ----- section 31.1 and 31.2: scopes and seats -----

#[test]
fn r31_1_a_name_is_letters_digits_and_four_marks_and_is_its_own() {
    let world = world();
    scope(&world, "role/desk-top_1.a", &[]);
    for bad in ["", "two words", "a+b", "a:b", &"x".repeat(65)] {
        let refused = world
            .run(|txn, _| {
                scopes::add(
                    txn,
                    &world.config,
                    &NewScope {
                        name: bad.to_owned(),
                        ..NewScope::default()
                    },
                )
            })
            .unwrap_err();
        assert_eq!(refused.code(), Some(ErrorCode::BadArgument), "{bad:?}");
    }
    let twice = world
        .run(|txn, _| {
            scopes::add(
                txn,
                &world.config,
                &NewScope {
                    name: "role/desk-top_1.a".to_owned(),
                    ..NewScope::default()
                },
            )
        })
        .unwrap_err();
    assert_eq!(twice.code(), Some(ErrorCode::BadArgument));
    let orphan = world
        .run(|txn, _| {
            scopes::add(
                txn,
                &world.config,
                &NewScope {
                    name: "child".to_owned(),
                    parents: vec!["nowhere".to_owned()],
                    ..NewScope::default()
                },
            )
        })
        .unwrap_err();
    assert_eq!(orphan.code(), Some(ErrorCode::UnknownScope));
}

#[test]
fn r31_1_the_closure_of_a_plain_scope_is_itself_and_its_ancestors() {
    let world = world();
    let team = scope(&world, "team", &[]);
    let role = scope(&world, "team/role", &["team"]);
    let other = scope(&world, "other", &[]);
    let scopes = Scopes::read(world.begin().as_ref()).unwrap();
    assert_eq!(
        scopes.closure(role).into_iter().collect::<Vec<_>>(),
        vec![ScopeId::ROOT, team, role]
    );
    assert!(scopes.is_under(role, team) && scopes.is_under(role, ScopeId::ROOT));
    assert!(!scopes.is_under(team, role) && !scopes.is_under(role, other));
    assert_eq!(
        scopes.closure(ScopeId::ROOT).len(),
        1,
        "the root has no parent"
    );
}

#[test]
fn r31_2_one_scope_held_full_is_the_seat_and_two_make_a_combined_scope() {
    let world = world();
    let roles = roles(&world);
    let engine = engine(&world);
    let one = sid("one");
    open_in(&engine, &one, &["role/desktop"], INPUT);
    let row = world.begin().session(&one).unwrap().unwrap();
    assert_eq!(row.seat, roles.desktop);
    assert_eq!(row.stack.len(), 1);

    // Two: the combined scope is named by its members in name order,
    // whatever the order they were named in.
    let two = sid("two");
    open_in(&engine, &two, &ADMIN, INPUT);
    let seat = world.begin().session(&two).unwrap().unwrap().seat;
    let scopes = Scopes::read(world.begin().as_ref()).unwrap();
    let combined = scopes.get(seat).unwrap();
    assert_eq!(combined.name, "role/budget+role/desktop");
    assert_eq!(combined.members, vec![roles.budget, roles.desktop]);
    assert_eq!(
        scopes.closure(seat).into_iter().collect::<Vec<_>>(),
        vec![ScopeId::ROOT, roles.desktop, roles.budget, seat]
    );
    let again = sid("again");
    open_in(&engine, &again, &["role/budget", "role/desktop"], INPUT);
    assert_eq!(
        world.begin().session(&again).unwrap().unwrap().seat,
        seat,
        "the same members make the same scope"
    );
}

#[test]
fn r31_2_a_named_scope_inside_another_is_dropped_from_the_seat_and_loaded_anyway() {
    let world = world();
    let team = scope(&world, "team", &[]);
    let role = scope(&world, "team/role", &["team"]);
    let engine = engine(&world);
    let session = sid("s");
    open_in(&engine, &session, &["team", "team/role"], INPUT);
    let row = world.begin().session(&session).unwrap().unwrap();
    assert_eq!(
        row.seat, role,
        "the wider one is in the closure of the narrower"
    );
    assert_eq!(row.stack.len(), 2, "the stack keeps both names");
    let view = engine
        .read_as(Who::Session(&session), |txn| Ok(txn.view().cloned()))
        .unwrap()
        .unwrap();
    assert!(view.loads(team) && view.loads(role) && view.loads(ScopeId::ROOT));
}

#[test]
fn r31_2_a_seat_held_in_less_than_full_is_a_combined_scope_of_one() {
    let world = world();
    let roles = roles(&world);
    let engine = engine(&world);
    let session = sid("s");
    open_in(&engine, &session, &["role/desktop:read"], INPUT);
    let seat = world.begin().session(&session).unwrap().unwrap().seat;
    assert_ne!(seat, roles.desktop);
    let scopes = Scopes::read(world.begin().as_ref()).unwrap();
    assert_eq!(scopes.get(seat).unwrap().name, "role/desktop+");
    let view = engine
        .read_as(Who::Session(&session), |txn| Ok(txn.view().cloned()))
        .unwrap()
        .unwrap();
    assert_eq!(view.mode_of(seat), Some(ScopeMode::Full), "its own place");
    assert_eq!(view.mode_of(roles.desktop), Some(ScopeMode::Read));
}

#[test]
fn r31_2_a_name_that_is_no_scope_is_left_out_and_nothing_fails() {
    let world = world();
    let roles = roles(&world);
    let engine = engine(&world);
    let session = sid("s");
    let opened = engine
        .open_turn(
            &session,
            &OpenTurn {
                input_text: INPUT.to_owned(),
                stack: stack(&["role/nobody", "role/desktop", "role/desktop"]),
                prompt: true,
                ..OpenTurn::default()
            },
        )
        .unwrap();
    assert_eq!(opened.left_out.len(), 1);
    assert!(opened.left_out[0].starts_with("role/nobody"));
    assert_eq!(
        world.begin().session(&session).unwrap().unwrap().seat,
        roles.desktop,
        "a name given twice counts once"
    );
}

#[test]
fn r31_2_a_stack_names_at_most_stack_max_scopes() {
    let world = world();
    for name in ["a", "b", "c", "d", "e"] {
        scope(&world, name, &[]);
    }
    let engine = engine(&world);
    let opened = engine
        .open_turn(
            &sid("s"),
            &OpenTurn {
                input_text: INPUT.to_owned(),
                stack: stack(&["a", "b", "c", "d", "e"]),
                prompt: true,
                ..OpenTurn::default()
            },
        )
        .unwrap();
    assert_eq!(opened.left_out.len(), 1, "STACK_MAX is 4");
    assert!(opened.left_out[0].starts_with("e:"));
}

#[test]
fn r31_2_precedence_is_the_narrower_then_the_earlier_named_then_the_name() {
    let world = world();
    let roles = roles(&world);
    let engine = engine(&world);
    let session = sid("s");
    open_in(&engine, &session, &["role/desktop", "role/budget"], INPUT);
    let seat = world.begin().session(&session).unwrap().unwrap().seat;
    let view = engine
        .read_as(Who::Session(&session), |txn| Ok(txn.view().cloned()))
        .unwrap()
        .unwrap();
    let order: Vec<ScopeId> = view.loaded.iter().map(|loaded| loaded.scope).collect();
    assert_eq!(
        order,
        vec![seat, roles.desktop, roles.budget, ScopeId::ROOT]
    );
}

#[test]
fn r31_2_a_session_with_no_stack_sits_in_the_root_and_keeps_its_seat_between_turns() {
    let world = world();
    let roles = roles(&world);
    let engine = engine(&world);
    let plain = sid("plain");
    let opened = engine
        .open_turn(
            &plain,
            &OpenTurn {
                input_text: INPUT.to_owned(),
                prompt: true,
                ..OpenTurn::default()
            },
        )
        .unwrap();
    assert_eq!(
        world.begin().session(&plain).unwrap().unwrap().seat,
        ScopeId::ROOT
    );
    assert_eq!(
        world.begin().turn(opened.turn).unwrap().unwrap().seat,
        ScopeId::ROOT
    );

    let seated = sid("seated");
    open_in(&engine, &seated, &["role/desktop"], INPUT);
    engine.close_turn(&seated, BTreeMap::new()).unwrap();
    // The next turn names no stack: the seat stays.
    let next = engine
        .open_turn(
            &seated,
            &OpenTurn {
                input_text: "another input entirely".to_owned(),
                prompt: true,
                ..OpenTurn::default()
            },
        )
        .unwrap();
    assert_eq!(
        world.begin().session(&seated).unwrap().unwrap().seat,
        roles.desktop
    );
    assert_eq!(
        world.begin().turn(next.turn).unwrap().unwrap().seat,
        roles.desktop
    );
}

// ----- section 31.3: where an element lives -----

#[test]
fn r31_3_an_element_goes_to_the_seat_and_is_visible_only_where_its_scope_is_loaded() {
    let world = world();
    roles(&world);
    let engine = engine(&world);
    let (id, node) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Procedure,
        "wipe a disk",
        &PUBLISH,
    );
    world.age();

    let admin = sid("admin");
    let (_, offered) = open_in(&engine, &admin, &ADMIN, INPUT);
    assert!(offered.contains(&node), "the seat loads role/desktop");

    let budget = sid("budget");
    let (_, offered) = open_in(&engine, &budget, &["role/budget"], INPUT);
    assert!(!offered.contains(&node), "a sibling does not load it");
    let plain = sid("plain");
    let (_, offered) = open_in(&engine, &plain, &[], INPUT);
    assert!(!offered.contains(&node), "nor does the root");

    // For a session that does not load its scope it is as if not stored,
    // and a command that names it is refused with `out_of_scope`.
    let refused = engine
        .respond(
            &budget,
            id,
            &response(Response::Followed, None),
            &CallRef::reply(1),
        )
        .unwrap_err();
    assert_eq!(refused.code(), Some(ErrorCode::OutOfScope));
    assert!(refused.to_string().contains("role/desktop"));
    let listed = engine.list(Some(&budget), 1, &CallRef::reply(1)).unwrap();
    assert!(listed.listed.is_empty());
    let all = engine
        .showing_all()
        .list(Some(&budget), 1, &CallRef::reply(1))
        .unwrap();
    assert_eq!(all.listed.len(), 1);
    assert!(all.frame.contains("scope role/desktop"), "{}", all.frame);
}

#[test]
fn r31_3_a_write_in_a_session_goes_to_its_seat_unless_it_names_a_loaded_scope() {
    let world = world();
    let roles = roles(&world);
    let engine = engine(&world);
    let admin = sid("admin");
    open_in(&engine, &admin, &ADMIN, INPUT);
    let seat = world.begin().session(&admin).unwrap().unwrap().seat;
    let fact = |gist: &str, scope: Option<&str>, default_scope: Option<&str>| WriteInput {
        gist: gist.to_owned(),
        scope: scope.map(str::to_owned),
        default_scope: default_scope.map(str::to_owned),
        ..WriteInput::default()
    };
    let own = engine
        .write(
            Some(&admin),
            fact("kept where two roles meet", None, None),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(
        world.begin().element_node(own.node).unwrap().unwrap().scope,
        seat
    );
    let named = engine
        .write(
            Some(&admin),
            fact("true of every desktop", Some("role/desktop"), None),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(
        world
            .begin()
            .element_node(named.node)
            .unwrap()
            .unwrap()
            .scope,
        roles.desktop
    );
    // The project's write scope is taken where the write names none.
    let by_project = engine
        .write(
            Some(&admin),
            fact("a budget line", None, Some("role/budget")),
            &CallRef::reply(1),
        )
        .unwrap();
    assert_eq!(
        world
            .begin()
            .element_node(by_project.node)
            .unwrap()
            .unwrap()
            .scope,
        roles.budget
    );
    // A scope the session does not load is refused, and so is an unknown
    // one.
    let outside = engine
        .write(
            Some(&admin),
            fact("x", Some("role/books"), None),
            &CallRef::reply(1),
        )
        .unwrap_err();
    assert_eq!(outside.code(), Some(ErrorCode::OutOfScope));
    let unknown = engine
        .write(
            Some(&admin),
            fact("x", Some("role/none"), None),
            &CallRef::reply(1),
        )
        .unwrap_err();
    assert_eq!(unknown.code(), Some(ErrorCode::UnknownScope));
    // The record of the element's own scope starts as section 5.3 says.
    assert_eq!(
        part(&world, roles.desktop, named.node, named.node),
        world.config.s0
    );
    assert_eq!(part(&world, ScopeId::ROOT, named.node, named.node), 0.0);
}

// ----- section 31.8: sharing what is earned -----

#[test]
fn r31_8_the_example_the_administrator_and_the_bookkeeper_share_by_what_each_has_drawn() {
    let world = world();
    let roles = roles(&world);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Procedure,
        "wipe a disk",
        &PUBLISH,
    );
    world.age();
    let admin = sid("admin");
    let keeper = sid("keeper");
    open_in(&engine, &admin, &ADMIN, "nothing that calls anything");
    engine.close_turn(&admin, BTreeMap::new()).unwrap();
    open_in(&engine, &keeper, &KEEPER, "nothing that calls anything");
    engine.close_turn(&keeper, BTreeMap::new()).unwrap();
    let admin_seat = world.begin().session(&admin).unwrap().unwrap().seat;
    let keeper_seat = world.begin().session(&keeper).unwrap().unwrap().seat;
    set_drawn(
        &world,
        admin_seat,
        &[
            (roles.desktop, 14.0),
            (roles.budget, 4.0),
            (admin_seat, 2.0),
        ],
    );
    set_drawn(
        &world,
        keeper_seat,
        &[
            (roles.desktop, 2.0),
            (roles.books, 17.0),
            (keeper_seat, 1.0),
        ],
    );
    let third = sid("third");
    let before_desktop = part(&world, roles.desktop, e, e);
    let before_admin = seen(&engine, &admin, e, e);
    let before_keeper = seen(&engine, &keeper, e, e);

    let closed = round_in(&engine, &admin, &ADMIN, &[(id, 600)], 400);
    let g = closed
        .round
        .expect("the round closed")
        .gains
        .iter()
        .find(|(node, _)| *node == e)
        .expect("a gain for E")
        .1;
    assert!(g > 0.0);
    // 0.7 of it to the record of role/desktop, the rest kept in the seat.
    let to_desktop = part(&world, roles.desktop, e, e) - before_desktop;
    let kept = part(&world, admin_seat, e, e);
    assert!(close_to(to_desktop, 0.7 * g), "{to_desktop} of {g}");
    assert!(close_to(kept, 0.3 * g), "{kept} of {g}");
    assert!(
        close_to(to_desktop + kept, g),
        "the parts sum to the change"
    );
    assert_eq!(
        part(&world, roles.budget, e, e),
        0.0,
        "budget does not see E"
    );
    assert_eq!(part(&world, ScopeId::ROOT, e, e), 0.0, "nor does the root");
    assert!(
        close_to(seen(&engine, &admin, e, e) - before_admin, g),
        "the view that earned it reads the whole of it at once"
    );
    // The entry toward the pruning node falls by the same, shared alike.
    assert!(close_to(
        part(&world, roles.desktop, e, PRUNING_NODE),
        -0.7 * g
    ));
    assert!(close_to(
        part(&world, admin_seat, e, PRUNING_NODE),
        -0.3 * g
    ));

    // The bookkeeper: 0.1 to role/desktop.
    let desktop_now = part(&world, roles.desktop, e, e);
    let closed = round_in(&engine, &keeper, &KEEPER, &[(id, 600)], 400);
    let g2 = closed
        .round
        .unwrap()
        .gains
        .iter()
        .find(|(node, _)| *node == e)
        .unwrap()
        .1;
    assert!(close_to(
        part(&world, roles.desktop, e, e) - desktop_now,
        0.1 * g2
    ));
    assert!(close_to(part(&world, keeper_seat, e, e), 0.9 * g2));
    // Each reads its own gain whole and what the other put in the scope
    // they share; a third seat reads only what the shared scope took.
    assert!(close_to(
        seen(&engine, &admin, e, e) - before_admin,
        g + 0.1 * g2
    ));
    assert!(close_to(
        seen(&engine, &keeper, e, e) - before_keeper,
        g2 + 0.7 * g
    ));
    open_in(
        &engine,
        &third,
        &["role/desktop"],
        "nothing that calls anything",
    );
    assert!(close_to(
        seen(&engine, &third, e, e) - before_desktop,
        0.7 * g + 0.1 * g2
    ));
}

#[test]
fn r31_8_an_element_that_lives_in_the_seat_has_one_sharer() {
    let world = world();
    let roles = roles(&world);
    let engine = engine(&world);
    let admin = sid("admin");
    open_in(&engine, &admin, &ADMIN, "nothing that calls anything");
    engine.close_turn(&admin, BTreeMap::new()).unwrap();
    let seat = world.begin().session(&admin).unwrap().unwrap().seat;
    let (id, e) = write_in(
        &engine,
        "role/budget+role/desktop",
        ElementKind::Procedure,
        "charge the desktop to the budget",
        &PUBLISH,
    );
    world.age();
    let before = part(&world, seat, e, e);
    let closed = round_in(&engine, &admin, &ADMIN, &[(id, 600)], 400);
    let g = closed.round.unwrap().gains[0].1;
    assert!(
        close_to(part(&world, seat, e, e) - before, g),
        "all of it stays"
    );
    for other in [roles.desktop, roles.budget, ScopeId::ROOT] {
        assert_eq!(part(&world, other, e, e), 0.0);
        assert_eq!(part(&world, other, e, PRUNING_NODE), 0.0);
    }
}

#[test]
fn r31_8_drawn_takes_the_share_of_each_measured_occasion_for_the_scope_of_its_element() {
    let world = world();
    let roles = roles(&world);
    let engine = engine(&world);
    let (id, _) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Procedure,
        "wipe a disk",
        &PUBLISH,
    );
    world.age();
    let admin = sid("admin");
    round_in(&engine, &admin, &ADMIN, &[(id, 600)], 400);
    let seat = world.begin().session(&admin).unwrap().unwrap().seat;
    let wide = world.begin().view_wide(seat).unwrap().unwrap();
    let drawn = wide.drawn.get(&roles.desktop).copied().unwrap_or(0.0);
    assert!(close_to(drawn, 0.6), "600 of 1000 measured: {drawn}");
    assert_eq!(wide.s_count, 1, "s_mean is kept by seat");
    assert!(close_to(wide.s_mean, 0.6));
    // The store-wide values of the root seat are untouched.
    let store = crate::rows::store_wide(world.begin().as_ref(), &world.config).unwrap();
    assert_eq!(store.s_count, 0);
}

#[test]
fn r31_12_23_the_parts_of_every_change_sum_to_it_and_the_view_reads_all_of_it() {
    let world = world();
    let roles = roles(&world);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "root",
        ElementKind::Procedure,
        "wipe a disk",
        &PUBLISH,
    );
    let (other_id, other) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Procedure,
        "image a disk",
        &PUBLISH,
    );
    world.age();
    let admin = sid("admin");
    open_in(&engine, &admin, &ADMIN, "nothing that calls anything");
    engine.close_turn(&admin, BTreeMap::new()).unwrap();
    let seat = world.begin().session(&admin).unwrap().unwrap().seat;
    // Shares that do not divide evenly.
    set_drawn(
        &world,
        seat,
        &[
            (roles.desktop, 1.0),
            (roles.budget, 1.0),
            (ScopeId::ROOT, 1.0),
            (seat, 4.0),
        ],
    );
    let all = [seat, roles.desktop, roles.budget, ScopeId::ROOT];
    let targets = [e, other, PRUNING_NODE];
    let sum = |owner: NodeId, target: NodeId| -> f64 {
        all.iter()
            .map(|scope| part(&world, *scope, owner, target))
            .sum()
    };
    let mut before = BTreeMap::new();
    for owner in [e, other] {
        for target in targets {
            before.insert(
                (owner, target),
                (sum(owner, target), seen(&engine, &admin, owner, target)),
            );
        }
    }
    round_in(&engine, &admin, &ADMIN, &[(id, 700), (other_id, 200)], 100);
    let mut moved = 0;
    for owner in [e, other] {
        for target in targets {
            let (sum_before, seen_before) = before[&(owner, target)];
            let in_records = sum(owner, target) - sum_before;
            let in_view = seen(&engine, &admin, owner, target) - seen_before;
            assert!(
                (in_records - in_view).abs() <= 1e-12 * in_view.abs().max(1.0),
                "{owner:?} to {target:?}: {in_records} in the records, {in_view} in the view"
            );
            if in_view != 0.0 {
                moved += 1;
            }
        }
    }
    assert!(
        moved >= 5,
        "strength, pruning and the entries to each other moved: {moved}"
    );
    // E lives in the root: all four loaded scopes see it and share.
    assert!(part(&world, roles.budget, e, e) > 0.0);
    // The other lives in role/desktop: budget and the root do not see it.
    assert_eq!(part(&world, roles.budget, other, other), 0.0);
    assert_eq!(part(&world, ScopeId::ROOT, other, other), 0.0);
}

// ----- section 31.6: accounts and the fade call -----

#[test]
fn r31_12_24_a_fade_call_takes_from_each_scope_only_what_the_calling_seat_put_there() {
    // Two runs that differ only in what another seat added to the same
    // records take the same amounts.
    let run = |with_keeper: bool| -> (f64, f64, f64, f64) {
        let world = world();
        let roles = roles(&world);
        let engine = engine(&world);
        let (id, e) = write_in(
            &engine,
            "role/desktop",
            ElementKind::Procedure,
            "wipe a disk",
            &PUBLISH,
        );
        world.age();
        let admin = sid("admin");
        let keeper = sid("keeper");
        open_in(&engine, &admin, &ADMIN, "nothing that calls anything");
        engine.close_turn(&admin, BTreeMap::new()).unwrap();
        let seat = world.begin().session(&admin).unwrap().unwrap().seat;
        set_drawn(
            &world,
            seat,
            &[(roles.desktop, 14.0), (roles.budget, 4.0), (seat, 2.0)],
        );
        let start = part(&world, roles.desktop, e, e);
        let closed = round_in(&engine, &admin, &ADMIN, &[(id, 600)], 400);
        let g = closed.round.unwrap().gains[0].1;
        let mut keeper_put = 0.0;
        if with_keeper {
            let at = part(&world, roles.desktop, e, e);
            round_in(&engine, &keeper, &KEEPER, &[(id, 600)], 400);
            keeper_put = part(&world, roles.desktop, e, e) - at;
            assert!(keeper_put > 0.0);
        }
        // The administrator fades E in its next turn.
        open_in(&engine, &admin, &ADMIN, INPUT);
        engine.report(&admin, &report(&admin, &[50])).unwrap();
        let fade = engine.fade(&admin, id, &CallRef::reply(1)).unwrap();
        let desktop_after = part(&world, roles.desktop, e, e);
        let seat_after = part(&world, seat, e, e);
        assert!(
            close_to(desktop_after, start + keeper_put),
            "role/desktop is back to its start, plus what the other seat put there"
        );
        assert!(
            close_to(seat_after, 0.0),
            "the seat's own part is given back"
        );
        assert!(close_to(fade.record.strength_taken, g));
        (
            fade.record.strength_taken,
            fade.record.prune_added,
            start + keeper_put - desktop_after,
            part(&world, roles.desktop, e, PRUNING_NODE),
        )
    };
    let (taken_alone, added_alone, _, prune_alone) = run(false);
    let (taken_shared, added_shared, _, prune_shared) = run(true);
    assert!(close_to(taken_alone, taken_shared));
    assert!(close_to(added_alone, added_shared));
    assert!(
        close_to(prune_alone, 0.0),
        "what attention took off is put back"
    );
    assert!(prune_shared < 0.0, "what the other seat took off stays off");
}

#[test]
fn r31_6_a_field_of_the_view_is_written_in_the_record_of_the_seat_and_no_other() {
    let world = world();
    roles(&world);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Procedure,
        "wipe a disk",
        &PUBLISH,
    );
    world.age();
    let base = world.node(e);
    let admin = sid("admin");
    round_in(&engine, &admin, &ADMIN, &[(id, 600)], 400);
    let seat = world.begin().session(&admin).unwrap().unwrap().seat;
    let mine = record(&world, seat, e).expect("the seat has a record");
    assert!(mine.view.last_attended.is_some());
    assert!(mine.view.last_shown.is_some());
    assert!(mine.view.recent_from.is_some());
    // The node row keeps the fields of the root seat: untouched.
    let after = world.node(e);
    assert_eq!(after.last_attended, base.last_attended);
    assert_eq!(after.last_shown, base.last_shown);
    assert_eq!(after.recent_from, base.recent_from);
    // Another seat that sees E has met nothing of it.
    let keeper = sid("keeper");
    open_in(
        &engine,
        &keeper,
        &["role/desktop", "role/books"],
        "nothing that calls anything",
    );
    let theirs = engine
        .read_as(Who::Session(&keeper), |txn| Ok(txn.element_node(e)?))
        .unwrap()
        .unwrap();
    assert!(theirs.last_attended.is_none() && theirs.last_shown.is_none());
    assert!(
        theirs.unseen,
        "it is recent only in the view that wrote or attended it"
    );
}

#[test]
fn r31_12_21_a_session_in_the_root_of_a_store_with_no_scope_writes_no_scope_row() {
    // The same work, by a session that names no stack and by one that
    // names an empty stack: every stored row is the same, and no row of a
    // scope, a layer, a record or a seat is written.
    let run = |names: Option<&[&str]>| -> Vec<Row> {
        let world = world();
        let a = world.element(ElementKind::Procedure, "alpha way", &PUBLISH);
        let b = world.element(ElementKind::Fact, "beta fact", &PUBLISH);
        world.age();
        let engine = engine(&world);
        let session = sid("s1");
        for round in 0..3 {
            let opened = engine
                .open_turn(
                    &session,
                    &OpenTurn {
                        input_text: INPUT.to_owned(),
                        first_reply: Some(1),
                        stack: names.and_then(stack),
                        prompt: true,
                        ..OpenTurn::default()
                    },
                )
                .unwrap();
            let point = engine.prompt_point(opened.turn).unwrap();
            engine.shown(point.outcome.point).unwrap();
            if round == 2 {
                engine.report(&session, &report(&session, &[40])).unwrap();
                engine.fade(&session, a.id, &CallRef::reply(1)).unwrap();
                engine.rate(&session, Rating::Usual).unwrap();
                engine.close_turn(&session, BTreeMap::new()).unwrap();
            } else {
                answer_and_close(&engine, &session, &[(a.id, 500), (b.id, 300)], 200);
            }
        }
        for table in [Table::Scope, Table::Layer, Table::Record, Table::ViewWide] {
            assert_eq!(world.begin().count(table).unwrap(), 0, "{table:?}");
        }
        dump(&world, &Table::ALL)
    };
    let plain = run(None);
    let empty = run(Some(&[]));
    assert_eq!(plain.len(), empty.len());
    for (a, b) in plain.iter().zip(&empty) {
        assert_eq!(a, b);
    }
}

#[test]
fn r31_10_every_record_keeps_the_seat_it_was_made_in() {
    let world = world();
    roles(&world);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Procedure,
        "wipe a disk",
        &PUBLISH,
    );
    world.age();
    let admin = sid("admin");
    let (turn, _) = open_in(&engine, &admin, &ADMIN, INPUT);
    let seat = world.begin().session(&admin).unwrap().unwrap().seat;
    engine.look(&admin, id, &CallRef::reply(1)).unwrap();
    let txn = world.begin();
    let occasion = txn
        .occasions_of_turn(turn)
        .unwrap()
        .into_iter()
        .find(|occasion| occasion.node == e)
        .unwrap();
    assert_eq!(occasion.seat, seat);
    assert_eq!(txn.turn(turn).unwrap().unwrap().seat, seat);
    let commands = dump(&world, &[Table::Command]);
    assert!(!commands.is_empty());
    for row in commands {
        let Row::Command(command) = row else {
            panic!("a command row")
        };
        assert_eq!(command.seat, seat);
    }
    for row in dump(&world, &[Table::Exposure]) {
        let Row::Exposure(exposure) = row else {
            panic!("an exposure row")
        };
        assert_eq!(exposure.seat, seat);
    }
    let _ = at_cos;
}

// ----- section 14.2 in a seat -----

#[test]
fn r14_2_in_a_seat_a_judgment_takes_from_the_scopes_that_share_the_element_and_marks_the_seat() {
    const EXAMPLE: &str = "when a disk leaves the building";
    let mut world = world();
    world.config.n_round = 2;
    world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
    world.meaning.set(EXAMPLE, &[0.0, 1.0, 0.0]);
    let roles = roles(&world);
    let engine = engine(&world);
    let (id, e) = write_in(
        &engine,
        "role/desktop",
        ElementKind::Caution,
        "wipe a disk before it leaves",
        &PUBLISH,
    );
    world.age();
    let trigger = world.version(e).triggers[0];
    let admin = sid("admin");
    let answer = |given: Response, thought: i64| {
        engine.report(&admin, &report(&admin, &[thought])).unwrap();
        let (_, point) = engine
            .respond(&admin, id, &response(given, None), &CallRef::reply(1))
            .unwrap();
        engine.shown(point.outcome.point).unwrap();
    };
    let rate_and_close = || {
        engine.rate(&admin, Rating::Usual).unwrap();
        engine.close_turn(&admin, BTreeMap::new()).unwrap()
    };

    // A round in which the element bears on the work: the seat's thought
    // ties it to its trigger, shared with the scope it lives in.
    open_in(&engine, &admin, &ADMIN, INPUT);
    answer(Response::Used, 600);
    engine.close_turn(&admin, BTreeMap::new()).unwrap();
    open_in(&engine, &admin, &ADMIN, INPUT);
    answer(Response::Used, 600);
    rate_and_close();
    let seat = world.begin().session(&admin).unwrap().unwrap().seat;
    let all = [seat, roles.desktop, roles.budget, ScopeId::ROOT];
    let parts = |target: NodeId| all.map(|scope| part(&world, scope, e, target));
    let tied = seen(&engine, &admin, e, trigger);
    let before = parts(trigger);
    assert!(tied > 0.0 && before[0] > 0.0 && before[1] > 0.0);

    // A round in which it is set aside, and that answer is judged to
    // stand, with an example of when it would apply.
    let (aside, _) = open_in(&engine, &admin, &ADMIN, INPUT);
    answer(Response::NotApplicable, 100);
    engine.close_turn(&admin, BTreeMap::new()).unwrap();
    open_in(&engine, &admin, &ADMIN, INPUT);
    engine.report(&admin, &report(&admin, &[500])).unwrap();
    let judged = engine
        .amend(
            &admin,
            Response::NotApplicable,
            &[super::Amending {
                id,
                of_turn: Some(aside),
                note: Some("no disk was touched in that batch"),
                when: Some(EXAMPLE),
            }],
            &CallRef::reply(1),
        )
        .unwrap();
    let situation = judged[0].1.toward.expect("a situation for the example");
    // The supposition is the seat's own: the element's row has none.
    assert_eq!(
        record(&world, seat, e).unwrap().view.supposed,
        vec![situation]
    );
    assert!(world.node(e).supposed.is_empty());
    let closed = rate_and_close().round.expect("the round closes");

    let taken: f64 = closed
        .lowered
        .iter()
        .filter(|(node, target, _)| *node == e && *target == trigger)
        .map(|(_, _, amount)| *amount)
        .sum();
    assert!(taken > 0.0, "{:?}", closed.lowered);
    // The view reads all of what was taken, and the parts of the scopes
    // that share the element give it up between them, none below 0.
    assert!(close_to(tied - seen(&engine, &admin, e, trigger), taken));
    let after = parts(trigger);
    let given_up: f64 = before.iter().zip(&after).map(|(was, is)| was - is).sum();
    assert!(close_to(given_up, taken), "{before:?} {after:?}");
    assert!(after.iter().all(|part| *part >= 0.0), "{after:?}");
    // Each sharer gives up its share of it, as it took its share of what
    // was gained (section 31.8); none gains by it.
    assert!(
        after[0] <= before[0] && after[1] <= before[1],
        "{before:?} {after:?}"
    );
    // Scopes that do not see the element hold nothing of it.
    assert_eq!((after[2], after[3]), (0.0, 0.0));
    // The whole of the thought goes toward the situation of the example.
    let toward: f64 = parts(situation).iter().sum();
    assert!(toward > taken, "{toward} toward, {taken} taken");
    assert!(close_to(seen(&engine, &admin, e, situation), toward));
}
