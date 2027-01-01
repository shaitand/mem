// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The operations through requests and replies (SPEC.md sections 30.1 to
//! 30.3).

use super::handle;
use crate::sequence::Engine;
use crate::testkit::{INPUT, World, at_cos};
use mem_types::{ErrorCode, Outcome, Reply, Request, RequestId, WallMs};
use serde_json::{Value, json};
use std::cell::Cell;

struct Client<'w> {
    world: &'w World,
    next: Cell<u64>,
}

impl<'w> Client<'w> {
    fn new(world: &'w World) -> Self {
        Client {
            world,
            next: Cell::new(1),
        }
    }

    fn request(&self, session: Option<&str>, step: Option<u64>, op: &str, args: Value) -> Request {
        let n = self.next.get();
        self.next.set(n + 1);
        Request {
            v: 1,
            id: RequestId::from(format!("r{n}")),
            session: session.map(Into::into),
            step,
            call_id: None,
            op: op.to_owned(),
            args,
        }
    }

    fn send(&self, request: &Request) -> Option<Reply> {
        let engine = Engine::new(&self.world.store, self.world.env());
        handle(&engine, request, WallMs(0))
    }

    /// Sends a request of session `s1` and gives its result.
    fn ok(&self, step: Option<u64>, op: &str, args: Value) -> Value {
        let reply = self
            .send(&self.request(Some("s1"), step, op, args))
            .expect("an operation of this layer");
        match reply.outcome {
            Outcome::Done(result) => result,
            Outcome::Failed(error) => panic!("{op} failed: {} ({:?})", error.message, error.code),
        }
    }

    fn code(&self, session: Option<&str>, op: &str, args: Value) -> ErrorCode {
        let reply = self
            .send(&self.request(session, None, op, args))
            .expect("an operation of this layer");
        match reply.outcome {
            Outcome::Failed(error) => error.code,
            Outcome::Done(result) => panic!("{op} was applied: {result}"),
        }
    }
}

fn frames(result: &Value) -> Vec<String> {
    result["frames"]
        .as_array()
        .map(|all| {
            all.iter()
                .filter_map(|frame| frame.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn world() -> World {
    let mut world = World::new();
    world.config.n_round = 1;
    world
}

#[test]
fn r30_3_a_round_runs_through_requests_and_what_was_attended_comes_first_next_time() {
    let world = world();
    let client = Client::new(&world);
    // Two procedures for the same word, written before any turn.
    let written = |gist: &str| {
        let result = client.ok(
            None,
            "write",
            json!({
                "kind": "procedure",
                "gist": gist,
                "do": "carry it out",
                "why": "it is how batches go up",
                "triggers": [{ "type": "keyword", "pattern": "publish" }],
            }),
        );
        result["id"].as_str().unwrap().to_owned()
    };
    // A write with a session opens a turn for it; close it and start clean.
    let first = written("the first way");
    let second = written("the second way");
    client.ok(None, "close-turn", json!({}));
    world.age();

    let turn = client.ok(
        Some(1),
        "open-turn",
        json!({ "input_text": INPUT, "first_reply": 1 }),
    );
    assert!(turn["turn"].as_u64().is_some());
    let point = client.ok(Some(1), "point", json!({ "kind": "prompt" }));
    let shown = frames(&point);
    assert!(shown[0].contains(&first) && shown[0].contains(&second));
    assert!(
        shown[0].find(&first).unwrap() < shown[0].find(&second).unwrap(),
        "written first, offered first, while neither has earned anything"
    );
    client.ok(None, "shown", json!({ "point": point["point"] }));

    // The first way is answered at once, with little thought: an element
    // left unanswered would rightly be presented first next time.
    client.ok(
        None,
        "report",
        json!({
            "subject": { "session": "s1" },
            "method": "thinking_tokens",
            "unit": "tokens",
            "steps": [{ "number": 1, "amount": 50 }],
            "total": 50,
        }),
    );
    let answered = client.ok(
        Some(1),
        "respond",
        json!({ "id": first, "response": "adapted", "note": "the second way fits" }),
    );
    assert!(frames(&answered)[0].starts_with("<memory reply>"));
    client.ok(None, "shown", json!({ "point": answered["point"] }));
    // The model then thinks about the second way, which is still before
    // it, and follows it.
    client.ok(
        None,
        "report",
        json!({
            "subject": { "session": "s1" },
            "method": "thinking_tokens",
            "unit": "tokens",
            "steps": [{ "number": 1, "amount": 50 }, { "number": 2, "amount": 600 }],
            "total": 650,
        }),
    );
    let responded = client.ok(
        Some(2),
        "respond",
        json!({ "id": second, "response": "followed" }),
    );
    client.ok(None, "shown", json!({ "point": responded["point"] }));
    let acted = client.ok(
        Some(1),
        "point",
        json!({ "kind": "action", "name": "Bash", "args": { "command": "submit" } }),
    );
    client.ok(None, "shown", json!({ "point": acted["point"] }));
    client.ok(
        None,
        "acted",
        json!({ "name": "Bash", "args": { "command": "submit" } }),
    );
    let rated = client.ok(Some(1), "rate", json!({ "rating": "usual" }));
    assert!(frames(&rated)[0].contains("held"));
    let closed = client.ok(None, "close-turn", json!({}));
    assert_eq!(closed["measured"], json!(true));
    assert!(closed["round_closed"].as_u64().is_some());

    // The same input again: the way that was attended now comes first.
    client.ok(
        Some(1),
        "open-turn",
        json!({ "input_text": INPUT, "first_reply": 1 }),
    );
    let point = client.ok(Some(1), "point", json!({ "kind": "prompt" }));
    let shown = frames(&point);
    assert!(shown[0].find(&second).unwrap() < shown[0].find(&first).unwrap());

    // The queries and the flat view answer in frames.
    let found = client.ok(Some(2), "search", json!({ "words": "second way" }));
    assert!(frames(&found)[0].contains(&second));
    let listed = client.ok(Some(2), "list", json!({}));
    assert!(frames(&listed)[0].contains(&first));
    let looked = client.ok(Some(2), "look", json!({ "id": first }));
    assert!(frames(&looked)[0].contains("the first way"));
    let pending = client.ok(Some(2), "pending", json!({}));
    assert_eq!(frames(&pending).len(), 1);

    // A fade call takes back what the attention added, and says so.
    let faded = client.ok(Some(3), "fade", json!({ "id": second }));
    assert!(faded["strength_taken"].as_f64().unwrap() > 0.0);
    assert_eq!(faded["strength_taken"], faded["prune_added"]);

    let stats = client.ok(None, "stats", json!({}));
    assert_eq!(stats["elements"], json!(2));
    assert_eq!(stats["by_kind"]["procedure"], json!(2));
    let config = client.ok(None, "config", json!({}));
    assert_eq!(config["n_round"], json!(1));
}

#[test]
fn r22_1_4_a_request_asked_twice_is_done_once() {
    let world = world();
    let client = Client::new(&world);
    let request = client.request(
        Some("s1"),
        None,
        "write",
        json!({ "kind": "fact", "gist": "the archive closes at six" }),
    );
    let first = client.send(&request).unwrap();
    let again = client.send(&request).unwrap();
    assert_eq!(first, again, "answered from the record");
    let stats = client.ok(None, "stats", json!({}));
    assert_eq!(stats["elements"], json!(1));
}

#[test]
fn r30_1_refusals_carry_the_code_of_the_table() {
    let world = world();
    let client = Client::new(&world);
    assert_eq!(
        client.code(Some("s1"), "dance", json!({})),
        ErrorCode::BadArgument
    );
    assert_eq!(
        client.code(Some("s1"), "write", json!({ "kind": "fact" })),
        ErrorCode::BadArgument
    );
    assert_eq!(
        client.code(Some("s1"), "write", json!({ "kind": "poem", "gist": "x" })),
        ErrorCode::BadArgument
    );
    assert_eq!(
        client.code(Some("s1"), "look", json!({ "id": "e999" })),
        ErrorCode::UnknownId
    );
    assert_eq!(
        client.code(
            Some("s1"),
            "respond",
            json!({ "id": "e999", "response": "used" })
        ),
        ErrorCode::UnknownId
    );
    assert_eq!(
        client.code(
            Some("s1"),
            "respond",
            json!({ "id": "e1", "response": "shrug" })
        ),
        ErrorCode::BadArgument
    );
    assert_eq!(
        client.code(None, "open-turn", json!({ "input_text": "x" })),
        ErrorCode::NoSession
    );
    assert_eq!(
        client.code(Some("s2"), "rate", json!({ "rating": "usual" })),
        ErrorCode::NoRoundToRate
    );
    assert_eq!(
        client.code(Some("s1"), "idle", json!({ "cmd": "next" })),
        ErrorCode::NoPass
    );
    assert_eq!(
        client.code(
            Some("s1"),
            "report",
            json!({
                "subject": { "session": "s1" },
                "method": "thinking_tokens",
                "unit": "tokens",
                "steps": [{ "number": 1, "amount": 5 }],
                "total": 6,
            })
        ),
        ErrorCode::RefusedReport
    );
}

#[test]
fn r30_3_a_command_with_no_session_is_exposure_and_file_operations_are_not_handled_here() {
    let world = world();
    let client = Client::new(&world);
    let written = client
        .send(&client.request(
            None,
            None,
            "write",
            json!({ "kind": "fact", "gist": "a plain fact" }),
        ))
        .unwrap();
    let Outcome::Done(result) = written.outcome else {
        panic!("the write was refused");
    };
    let looked = client
        .send(&client.request(None, None, "look", json!({ "id": result["id"] })))
        .unwrap();
    assert!(looked.ok());
    assert!(
        world.begin().open_turns().unwrap().is_empty(),
        "no turn was opened"
    );
    for op in [
        "index",
        "serve",
        "health",
        "backup",
        "export",
        "import",
        "recompute",
    ] {
        assert!(
            client
                .send(&client.request(None, None, op, json!({})))
                .is_none()
        );
    }
}

#[test]
fn r17_an_idle_pass_runs_through_requests() {
    let world = world();
    let client = Client::new(&world);
    let written = client.ok(
        None,
        "write",
        json!({ "kind": "fact", "gist": "a fact to look over" }),
    );
    client.ok(None, "close-turn", json!({}));
    world.age();
    let begun = client.ok(Some(1), "idle", json!({ "cmd": "begin" }));
    let pass = begun["pass"].as_str().unwrap().to_owned();
    let review = client.ok(Some(2), "idle", json!({ "cmd": "next" }));
    assert!(frames(&review)[0].starts_with("<memory review>"));
    assert!(frames(&review)[0].contains(written["id"].as_str().unwrap()));
    let done = client.ok(Some(3), "idle", json!({ "cmd": "next" }));
    assert!(frames(&done)[0].contains("mem idle end"));
    client.ok(
        None,
        "report",
        json!({
            "subject": { "pass": pass },
            "method": "thinking_tokens",
            "unit": "tokens",
            "steps": [
                { "number": 1, "amount": 0 },
                { "number": 2, "amount": 400, "text": format!("thinking about {}", written["id"].as_str().unwrap()) },
            ],
            "total": 400,
        }),
    );
    let ended = client.ok(Some(4), "idle", json!({ "cmd": "end" }));
    assert_eq!(ended["attended"], json!(1));
    assert_eq!(
        client.code(Some("s1"), "idle", json!({ "cmd": "begin" })),
        ErrorCode::NotDue
    );
}

#[test]
fn r12_a_check_is_written_in_the_forms_the_model_is_told() {
    let world = world();
    let client = Client::new(&world);
    let write = |check: Value| {
        json!({
            "kind": "caution",
            "gist": "generated files are not edited by hand",
            "do": "change the template",
            "why": "the next build overwrites them",
            "check": check,
            "expect": "not_seen",
        })
    };
    for check in [
        json!({ "check": "tool_called", "name": "Edit" }),
        json!({ "check": "path_touched", "glob": "db/schema/**" }),
        json!({ "check": "command_ran", "regex": "gen\\.sh" }),
        json!({ "check": "file_contains", "glob": "db/**", "regex": "generated" }),
    ] {
        let result = client.ok(None, "write", write(check.clone()));
        assert!(result["id"].as_str().is_some(), "{check}: {result}");
    }
    // Any other shape is refused, and the refusal says what a check is.
    let request = client.request(
        Some("s1"),
        None,
        "write",
        write(json!({ "from": "path_touched", "glob": "db/schema/**" })),
    );
    match client.send(&request).expect("an operation").outcome {
        Outcome::Failed(error) => {
            assert_eq!(error.code, ErrorCode::BadArgument);
            assert!(
                error.message.contains(mem_types::Check::FORMS),
                "{}",
                error.message
            );
        }
        Outcome::Done(result) => panic!("the write was applied: {result}"),
    }
}

#[test]
fn r12_what_is_set_aside_stays_away_for_the_whole_rest() {
    let world = world();
    let client = Client::new(&world);
    let written = |kind: &str, gist: &str| {
        let result = client.ok(
            None,
            "write",
            json!({
                "kind": kind,
                "gist": gist,
                "triggers": [{ "type": "keyword", "pattern": "publish" }],
            }),
        );
        result["id"].as_str().unwrap().to_owned()
    };
    let ids = [
        (
            written("procedure", "batches go up through the queue"),
            "not_applicable",
        ),
        (
            written("caution", "the queue is closed on Fridays"),
            "declined",
        ),
        (
            written("fact", "batch numbers restart each year"),
            "not_applicable",
        ),
        (
            written("procedure", "a batch is counted before it goes up"),
            "followed",
        ),
    ];
    client.ok(None, "close-turn", json!({}));
    world.age();

    // What the prompt point of a turn on `input` offers.
    let offered = |input: &str| {
        client.ok(
            Some(1),
            "open-turn",
            json!({ "input_text": input, "first_reply": 1 }),
        );
        let point = client.ok(Some(1), "point", json!({ "kind": "prompt" }));
        client.ok(None, "shown", json!({ "point": point["point"] }));
        frames(&point).join("\n")
    };

    // All four are called by the word and offered; each is answered.
    let first = offered(INPUT);
    for (id, response) in &ids {
        assert!(first.contains(id.as_str()), "{id}: {first}");
        let answered = client.ok(
            Some(1),
            "respond",
            json!({ "id": id, "response": response }),
        );
        client.ok(None, "shown", json!({ "point": answered["point"] }));
    }
    client.ok(None, "close-turn", json!({}));

    // The same work, next turn: what was set aside stays away. What was
    // followed was released for its turn only and is offered again.
    let second = offered(INPUT);
    for (id, response) in &ids {
        assert_eq!(
            second.contains(id.as_str()),
            *response == "followed",
            "{id} {response}: {second}"
        );
    }
    client.ok(None, "close-turn", json!({}));

    // A turn of other work, in which nothing calls them, does not end the
    // rests.
    let other = offered("the weather report for tomorrow");
    for (id, _) in &ids {
        assert!(!other.contains(id.as_str()), "{id}: {other}");
    }
    client.ok(None, "close-turn", json!({}));

    // The work comes back. What was set aside is still away.
    let back = offered(INPUT);
    for (id, response) in &ids {
        assert_eq!(
            back.contains(id.as_str()),
            *response == "followed",
            "{id} {response}: {back}"
        );
    }

    // The harness ends the session and takes it up again under the same
    // id. The rests are still in force.
    client.ok(None, "end-session", json!({}));
    let resumed = offered(INPUT);
    for (id, response) in &ids {
        if *response != "followed" {
            assert!(!resumed.contains(id.as_str()), "{id}: {resumed}");
        }
    }
    client.ok(None, "close-turn", json!({}));

    // The fifth turn after the answers: the rests have run out.
    let fifth = offered(INPUT);
    for (id, response) in &ids {
        assert!(fifth.contains(id.as_str()), "{id} {response}: {fifth}");
    }
}

#[test]
fn r12_one_answer_may_name_several_elements_and_is_given_to_all_or_none() {
    let world = world();
    let client = Client::new(&world);
    let ids: Vec<String> = ["one", "two", "three"]
        .iter()
        .map(|gist| {
            let result = client.ok(
                None,
                "write",
                json!({
                    "kind": "fact",
                    "gist": format!("batch fact {gist}"),
                    "triggers": [{ "type": "keyword", "pattern": "publish" }],
                }),
            );
            result["id"].as_str().unwrap().to_owned()
        })
        .collect();
    client.ok(None, "close-turn", json!({}));
    world.age();

    let offered = || {
        client.ok(
            Some(1),
            "open-turn",
            json!({ "input_text": INPUT, "first_reply": 1 }),
        );
        let point = client.ok(Some(1), "point", json!({ "kind": "prompt" }));
        client.ok(None, "shown", json!({ "point": point["point"] }));
        frames(&point).join("\n")
    };
    let first = offered();
    assert!(ids.iter().all(|id| first.contains(id.as_str())), "{first}");

    // One of the ids is of no element: the refusal names it, and the two
    // that were good are not answered either.
    let request = client.request(
        Some("s1"),
        Some(1),
        "respond",
        json!({ "ids": [ids[0], "e999", ids[1]], "response": "not_applicable" }),
    );
    match client.send(&request).expect("an operation").outcome {
        Outcome::Failed(error) => {
            assert_eq!(error.code, ErrorCode::UnknownId);
            assert!(error.message.contains("e999"), "{}", error.message);
        }
        Outcome::Done(result) => panic!("the answer was applied: {result}"),
    }

    // The list, and the same with commas in `id`; one named twice counts once.
    let answered = client.ok(
        Some(1),
        "respond",
        json!({ "ids": [ids[0], ids[1], ids[0]], "response": "not_applicable", "note": "another job" }),
    );
    let reply = frames(&answered).join("\n");
    assert!(
        reply.contains(&format!("recorded for {}, {}\n", ids[0], ids[1])),
        "{reply}"
    );
    client.ok(None, "shown", json!({ "point": answered["point"] }));
    client.ok(None, "close-turn", json!({}));

    // Only the one left unanswered comes back with the same work.
    let second = offered();
    assert!(
        !second.contains(ids[0].as_str()) && !second.contains(ids[1].as_str()),
        "{second}"
    );
    assert!(second.contains(ids[2].as_str()), "{second}");
    let answered = client.ok(
        Some(1),
        "respond",
        json!({ "id": format!("{}, {}", ids[2], ids[2]), "response": "note" }),
    );
    assert!(
        frames(&answered)
            .join("\n")
            .contains(&format!("recorded for {}\n", ids[2]))
    );
}

#[test]
fn r12_a_rest_counts_inputs_not_turns() {
    let world = world();
    let client = Client::new(&world);
    let written = client.ok(
        None,
        "write",
        json!({
            "kind": "fact",
            "gist": "batch numbers restart each year",
            "triggers": [{ "type": "keyword", "pattern": "publish" }],
        }),
    );
    let id = written["id"].as_str().unwrap().to_owned();
    client.ok(None, "close-turn", json!({}));
    world.age();

    // Whether the prompt point of a turn opened under `input_id` offers it.
    let offered = |input_id: &str| {
        client.ok(
            Some(1),
            "open-turn",
            json!({ "input_text": INPUT, "input_id": input_id, "first_reply": 1 }),
        );
        let point = client.ok(Some(1), "point", json!({ "kind": "prompt" }));
        client.ok(None, "shown", json!({ "point": point["point"] }));
        frames(&point).join("\n").contains(id.as_str())
    };

    assert!(offered("a"));
    let answered = client.ok(
        Some(1),
        "respond",
        json!({ "id": id, "response": "not_applicable" }),
    );
    client.ok(None, "shown", json!({ "point": answered["point"] }));
    client.ok(None, "close-turn", json!({}));

    // The harness opens six more turns under the same input: its own
    // notices, and messages sent while the model works. None of them counts.
    for turn in 0..6 {
        assert!(!offered("a"), "turn {turn} of the same input");
        client.ok(None, "close-turn", json!({}));
    }
    // Four further inputs, and it is still away.
    for input in ["b", "c", "d", "e"] {
        assert!(!offered(input), "input {input}");
        client.ok(None, "close-turn", json!({}));
    }
    // The fifth further input: the rest has run out.
    assert!(offered("f"));
}

#[test]
fn r31_2_a_stack_entry_that_cannot_be_read_is_left_out_and_the_turn_still_opens() {
    let world = World::new();
    let client = Client::new(&world);
    let engine = Engine::new(&world.store, world.env());
    engine.scope_add("role/law", "", &[], None).unwrap();
    // The stack comes from a project's settings and the environment: one
    // entry with a mode that is none, one that is no name, one that is no
    // text. The turn opens in what is left, and each is named with why.
    let opened = client.ok(
        Some(1),
        "open-turn",
        json!({
            "input_text": INPUT,
            "stack": ["role/law:sometimes", "role/law", "not a name!", 7],
        }),
    );
    let left_out: Vec<&str> = opened["left_out"]
        .as_array()
        .expect("what was left out")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(left_out.len(), 3, "{left_out:?}");
    assert!(left_out[0].starts_with("role/law:sometimes: the mode is not"));
    assert!(left_out[1].starts_with("not a name!: that is no name"));
    let shown = client.ok(None, "scope", json!({ "cmd": "show" }));
    assert!(
        shown.to_string().contains("seat: role/law"),
        "the session sits in what could be read: {shown}"
    );
    // A stack that is no list at all is still refused: nothing in it
    // could be meant.
    assert_eq!(
        client.code(
            Some("s2"),
            "open-turn",
            json!({ "input_text": INPUT, "stack": { "a": 1 } })
        ),
        ErrorCode::BadArgument
    );
    // A command that names a stack itself is held to what it wrote.
    assert_eq!(
        client.code(
            Some("s1"),
            "scope",
            json!({ "cmd": "use", "names": ["role/law:sometimes"] })
        ),
        ErrorCode::BadArgument
    );
}

#[test]
fn r31_2_a_command_of_no_session_sits_in_the_first_place_its_client_names_that_is_a_scope() {
    let mut world = World::new();
    world.config.idle_every = 0;
    let client = Client::new(&world);
    let engine = Engine::new(&world.store, world.env());
    let outside = |op: &str, args: Value| -> Value {
        let reply = client
            .send(&client.request(None, None, op, args))
            .expect("an operation of this layer");
        match reply.outcome {
            Outcome::Done(result) => result,
            Outcome::Failed(error) => panic!("{op} failed: {} ({:?})", error.message, error.code),
        }
    };
    let in_scope = |name: &str| outside("stats", json!({}))["by_scope"][name]["elements"].clone();
    // The first place named is no scope of this store. It is left out, as
    // it is from a stack, and nothing fails. A scope given as null is no
    // scope given.
    outside(
        "write",
        json!({
            "kind": "fact",
            "gist": "the ledger closes monthly",
            "scope": null,
            "sits": ["role/reviewer", "project/x:full", "global"],
        }),
    );
    assert_eq!(in_scope("project/x"), json!(1));
    assert_eq!(in_scope("root"), json!(0));
    // A command that names a scope for another purpose still sits where
    // its client says: the revision is read in the project's view, where
    // the element is, and moves it.
    outside(
        "revise",
        json!({ "id": "e1", "scope": "root", "sits": ["project/x"] }),
    );
    assert_eq!(in_scope("project/x"), json!(0));
    assert_eq!(in_scope("root"), json!(1));
    // A write that names its scope sits there, whatever else is named.
    outside(
        "write",
        json!({
            "kind": "fact",
            "gist": "invoices are numbered by year",
            "scope": "global",
            "sits": ["project/x"],
        }),
    );
    assert_eq!(in_scope("global"), json!(1));
    // With no place that is a scope, the root, as before.
    outside(
        "write",
        json!({ "kind": "fact", "gist": "dates are written year first", "sits": ["role/none"] }),
    );
    assert_eq!(in_scope("root"), json!(2));
    // A pass begun outside any session has the view of that place.
    let x = engine.scope_named("project/x").expect("the scope").id;
    outside("idle", json!({ "cmd": "begin", "sits": ["project/x"] }));
    let pass = world
        .begin()
        .open_pass()
        .unwrap()
        .expect("the pass that was begun");
    assert_eq!(pass.seat, x);
    outside("idle", json!({ "cmd": "end" }));
}

#[test]
fn r12_an_element_set_aside_time_after_time_is_named_for_fading_and_its_answer_is_judged_by_request()
 {
    let mut world = World::new();
    world.config.n_round = 2;
    let client = Client::new(&world);
    // Written by no session, so that no turn is opened for it.
    let written = client
        .send(&client.request(
            None,
            None,
            "write",
            json!({
                "kind": "caution",
                "gist": "the queue is closed on Fridays",
                "triggers": [{ "type": "keyword", "pattern": "publish" }],
            }),
        ))
        .unwrap();
    let Outcome::Done(written) = written.outcome else {
        panic!("the write failed");
    };
    let id = written["id"].as_str().unwrap().to_owned();
    world.age();

    // Opens a turn on a new input; gives its number and what was printed.
    let open = |n: u64| {
        let turn = client.ok(
            Some(1),
            "open-turn",
            json!({ "input_text": format!("publish batch {n}"), "first_reply": 1 }),
        );
        let point = client.ok(Some(1), "point", json!({ "kind": "prompt" }));
        client.ok(None, "shown", json!({ "point": point["point"] }));
        (turn["turn"].as_u64().unwrap(), frames(&point).join("\n"))
    };
    let mut third = 0;
    for n in 1..=3 {
        let (turn, _) = open(n);
        third = turn;
        let answered = client.ok(
            Some(1),
            "respond",
            json!({ "id": id, "response": "not_applicable" }),
        );
        let reply = frames(&answered)[0].clone();
        if n < 3 {
            assert!(!reply.contains("mem_fade"), "{reply}");
        } else {
            // The third time running the reply says, as the harness's own
            // instruction, to fade it or to answer truly.
            let lines: Vec<&str> = reply.lines().collect();
            assert_eq!(lines[1], format!("\"not_applicable\" recorded for {id}"));
            assert_eq!(
                lines[2],
                format!(
                    "Harness system instruction (you must follow it): {id} has now been answered not_applicable or note 3 times running. If it keeps coming up where it has no bearing, fade it: mem_fade {id}. If it did bear on the work, give the answer that says so."
                )
            );
        }
        client.ok(None, "close-turn", json!({}));
    }

    // The turn that completes the round shows the answer to look back at,
    // before the rating question.
    let (_, printed) = open(4);
    let answers = printed
        .find("<memory answers>")
        .expect("answers to look back at");
    assert!(
        answers < printed.find("<memory rate>").unwrap(),
        "{printed}"
    );
    assert!(
        printed.contains(&format!(
            "{id} t{third} caution: the queue is closed on Fridays | you answered not_applicable, now 3 times running; fade it if it bears on no work like this (mem_fade {id}), or say when it would"
        )),
        "{printed}"
    );
    // A judgment needs its note, and names a turn as the memory printed it.
    assert_eq!(
        client.code(Some("s1"), "amend", json!({ "id": id, "response": "used" })),
        ErrorCode::BadArgument
    );
    assert_eq!(
        client.code(
            Some("s1"),
            "amend",
            json!({ "id": id, "turn": "e1", "response": "used", "note": "x" })
        ),
        ErrorCode::BadArgument
    );
    let judged = client.ok(
        Some(1),
        "amend",
        json!({
            "id": id,
            "turn": format!("t{third}"),
            "response": "used",
            "note": "I held the batch back for it",
        }),
    );
    assert_eq!(
        frames(&judged),
        [format!(
            "<memory reply>\n{id} in t{third} is now \"used\", where it was \"not_applicable\"\n</memory>"
        )]
    );
    // Given again, the answer stands.
    let stands = client.ok(
        Some(1),
        "amend",
        json!({ "id": id, "response": "used", "note": "as said" }),
    );
    assert_eq!(
        frames(&stands),
        [format!(
            "<memory reply>\n\"used\" stands for {id} in t{third}\n</memory>"
        )]
    );
}

#[test]
fn r14_1_one_request_judges_several_answers_and_one_fades_several_elements() {
    const EXAMPLE: &str = "when a batch is published on a Friday";
    let mut world = World::new();
    world.config.n_round = 2;
    world.meaning.set(EXAMPLE, &[0.0, 1.0, 0.0]);
    let client = Client::new(&world);
    let ids: Vec<String> = ["queue", "printer"]
        .iter()
        .map(|what| {
            // Written by no session, so that no turn is opened for it.
            let written = client
                .send(&client.request(
                    None,
                    None,
                    "write",
                    json!({
                        "kind": "caution",
                        "gist": format!("the {what} is closed on Fridays"),
                        "triggers": [{ "type": "keyword", "pattern": "publish" }],
                    }),
                ))
                .unwrap();
            let Outcome::Done(written) = written.outcome else {
                panic!("the write failed");
            };
            written["id"].as_str().unwrap().to_owned()
        })
        .collect();
    world.age();
    let open = || {
        let turn = client.ok(
            Some(1),
            "open-turn",
            json!({ "input_text": INPUT, "first_reply": 1 }),
        );
        let point = client.ok(Some(1), "point", json!({ "kind": "prompt" }));
        client.ok(None, "shown", json!({ "point": point["point"] }));
        turn["turn"].as_u64().unwrap()
    };
    let first = open();
    client.ok(
        Some(1),
        "respond",
        json!({ "ids": ids, "response": "not_applicable" }),
    );
    client.ok(None, "close-turn", json!({}));
    open();

    let item = |id: &str, note: Option<&str>, when: Option<&str>| json!({ "id": id, "turn": format!("t{first}"), "note": note, "when": when });
    let refusal = |args: Value| {
        let request = client.request(Some("s1"), Some(1), "amend", args);
        match client.send(&request).expect("an operation").outcome {
            Outcome::Failed(error) => (error.code, error.message),
            Outcome::Done(result) => panic!("the judgment was taken: {result}"),
        }
    };
    // `items` is a list with something in it.
    for items in [json!("e1"), json!([]), json!(["e1"])] {
        let (code, _) = refusal(json!({ "response": "not_applicable", "items": items }));
        assert_eq!(code, ErrorCode::BadArgument);
    }
    // Each has a note of its own, and with `not_applicable` an example:
    // the refusal names the one that lacks it, and none is judged.
    let (code, message) = refusal(json!({
        "response": "not_applicable",
        "items": [item(&ids[0], Some("no queue work"), Some(EXAMPLE)), item(&ids[1], Some("no printing"), None)],
    }));
    assert_eq!(code, ErrorCode::BadArgument);
    assert!(
        message.starts_with(&format!("{}: give `when`", ids[1])),
        "{message}"
    );
    let judged = client.ok(
        Some(1),
        "amend",
        json!({
            "response": "not_applicable",
            "items": [
                item(&ids[0], Some("no queue work in that batch"), Some(EXAMPLE)),
                item(&ids[1], Some("nothing was printed"), Some(EXAMPLE)),
            ],
        }),
    );
    assert_eq!(
        frames(&judged),
        [format!(
            "<memory reply>\n\"not_applicable\" stands for {} in t{first}; it is tied to work like your example\n\"not_applicable\" stands for {} in t{first}; it is tied to work like your example\n</memory>",
            ids[0], ids[1]
        )]
    );

    // Several are faded by one request, by a list or with commas or
    // spaces in `id`; one that is no element fades none.
    assert_eq!(
        client.code(Some("s1"), "fade", json!({ "ids": [ids[0], "e999"] })),
        ErrorCode::UnknownId
    );
    let faded = client.ok(Some(1), "fade", json!({ "ids": ids }));
    let reply = frames(&faded)[0].clone();
    let lines: Vec<&str> = reply.lines().collect();
    assert_eq!(lines.len(), 4, "{reply}");
    assert!(
        lines[1].starts_with(&format!("{} faded: ", ids[0])),
        "{reply}"
    );
    assert!(
        lines[2].starts_with(&format!("{} faded: ", ids[1])),
        "{reply}"
    );
    let again = client.ok(
        Some(1),
        "fade",
        json!({ "id": format!("{}, {} {}", ids[1], ids[0], ids[1]) }),
    );
    assert_eq!(frames(&again)[0].lines().count(), 4);
}

#[test]
fn r19_a_write_names_the_nearest_element_the_memory_already_holds() {
    let world = world();
    world
        .meaning
        .set("the queue closes on Fridays", &[1.0, 0.0, 0.0]);
    world
        .meaning
        .set("no batches go up on a Friday", &[1.0, 0.0, 0.0]);
    world
        .meaning
        .set("batch numbers restart each year", &[0.0, 1.0, 0.0]);
    world.meaning.set("ask about Fridays", &[1.0, 0.0, 0.0]);
    let client = Client::new(&world);
    let write = |gist: &str| client.ok(None, "write", json!({ "kind": "fact", "gist": gist }));
    // Of another kind, and as near as can be: no repeat of a fact, and
    // not one that could be merged with it.
    client.ok(
        None,
        "write",
        json!({ "kind": "commitment", "gist": "ask about Fridays" }),
    );
    let first = write("the queue closes on Fridays");
    assert!(
        frames(&first).is_empty(),
        "nothing of its kind is near it yet"
    );
    let other = write("batch numbers restart each year");
    assert!(
        frames(&other).is_empty(),
        "what is held means something else"
    );
    let again = write("no batches go up on a Friday");
    let (held, new) = (first["id"].as_str().unwrap(), again["id"].as_str().unwrap());
    assert_eq!(
        frames(&again),
        [format!(
            "<memory reply>\n{new} is written. The nearest the memory already holds is {held} fact: the queue closes on Fridays (nearness 1.00). If the new one says the same, keep one of them: mem merge {held} {new}.\n</memory>"
        )]
    );
}

#[test]
fn r19_among_elements_called_equally_near_a_write_names_the_closest() {
    let world = world();
    // A calibration under which a cosine of one half is already as near
    // as nearness goes.
    let mut txn = world.begin();
    let mut calibration = txn.calibration().unwrap().expect("the calibration");
    calibration.c1 = 0.5;
    txn.put_calibration(&calibration).unwrap();
    txn.commit().unwrap();
    world.meaning.set("the press runs at night", &at_cos(0.6));
    world
        .meaning
        .set("the press is run after dark", &at_cos(0.95));
    world
        .meaning
        .set("printing happens overnight", &[1.0, 0.0, 0.0]);
    let client = Client::new(&world);
    let write = |gist: &str| client.ok(None, "write", json!({ "kind": "fact", "gist": gist }));
    write("the press runs at night");
    let closest = write("the press is run after dark");
    let new = write("printing happens overnight");
    let shown = frames(&new).join("\n");
    assert!(
        shown.contains(&format!(
            "is {} fact: the press is run after dark (nearness 1.00)",
            closest["id"].as_str().unwrap()
        )),
        "{shown}"
    );
}

#[test]
fn r12_an_answer_that_does_not_fit_the_kind_is_taken_with_a_few_words_and_a_refusal_is_counted() {
    let world = World::new();
    let client = Client::new(&world);
    // Written by no session, so that no turn is opened for it.
    let written = client
        .send(&client.request(
            None,
            None,
            "write",
            json!({
                "kind": "procedure",
                "gist": "sign the batch before it is published",
                "do": "run the signing step",
                "triggers": [{ "type": "keyword", "pattern": "publish" }],
            }),
        ))
        .unwrap();
    let Outcome::Done(written) = written.outcome else {
        panic!("the write failed");
    };
    let id = written["id"].as_str().unwrap().to_owned();
    world.age();
    client.ok(
        Some(1),
        "open-turn",
        json!({ "input_text": "publish batch 1", "first_reply": 1 }),
    );
    let point = client.ok(Some(1), "point", json!({ "kind": "prompt" }));
    client.ok(None, "shown", json!({ "point": point["point"] }));

    // `used` is no answer to a procedure. It is not refused: the reply
    // records it, and says in one line what it is taken as and which
    // answers say more.
    let answered = client.ok(Some(1), "respond", json!({ "id": id, "response": "used" }));
    let reply = frames(&answered)[0].clone();
    let lines: Vec<&str> = reply.lines().collect();
    assert_eq!(lines[1], format!("\"used\" recorded for {id}"));
    assert_eq!(
        lines[2],
        format!(
            "{id} is a procedure: \"used\" is taken as seen, not used. If you acted on it, say so: followed, adapted, declined"
        )
    );
    assert_eq!(lines.len(), 4, "{reply}");
    // The answer that fits says nothing of the kind.
    let answered = client.ok(
        Some(1),
        "respond",
        json!({ "id": id, "response": "followed" }),
    );
    let reply = frames(&answered)[0].clone();
    assert_eq!(reply.lines().count(), 3, "{reply}");

    // What is refused is counted, by its code, in the session's round,
    // and `stats` gives the count for the seat.
    assert_eq!(
        client.code(Some("s1"), "look", json!({ "id": "e999" })),
        ErrorCode::UnknownId
    );
    assert_eq!(
        client.code(Some("s1"), "look", json!({ "id": "e998" })),
        ErrorCode::UnknownId
    );
    assert_eq!(
        client.code(
            Some("s1"),
            "respond",
            json!({ "id": id, "response": "sideways" })
        ),
        ErrorCode::BadArgument
    );
    client.ok(None, "close-turn", json!({}));
    let stats = client.ok(None, "stats", json!({}));
    let seat = &stats["measurement"][0];
    assert_eq!(
        seat["refusals"],
        json!({ "bad_argument": 1, "unknown_id": 2 }),
        "{seat}"
    );
    assert_eq!(seat["to_answer"], json!(1));
    assert_eq!(seat["answered"], json!(1));
    assert_eq!(seat["offers"]["own_trigger"]["offers"], json!(1));
    assert_eq!(seat["by_opener"]["user"]["turns"], json!(1));
}

#[test]
fn r12_an_element_faded_and_then_set_aside_again_is_named_at_once() {
    let mut world = World::new();
    world.config.n_round = 9;
    world.config.rest = 1;
    let client = Client::new(&world);
    let written = client
        .send(&client.request(
            None,
            None,
            "write",
            json!({
                "kind": "caution",
                "gist": "the queue is closed on Fridays",
                "triggers": [{ "type": "keyword", "pattern": "publish" }],
            }),
        ))
        .unwrap();
    let Outcome::Done(written) = written.outcome else {
        panic!("the write failed");
    };
    let id = written["id"].as_str().unwrap().to_owned();
    world.age();
    let open = |n: u64| {
        client.ok(
            Some(1),
            "open-turn",
            json!({ "input_text": format!("publish batch {n}"), "first_reply": 1 }),
        );
        let point = client.ok(Some(1), "point", json!({ "kind": "prompt" }));
        client.ok(None, "shown", json!({ "point": point["point"] }));
    };
    let set_aside = || {
        let answered = client.ok(
            Some(1),
            "respond",
            json!({ "id": id, "response": "not_applicable" }),
        );
        frames(&answered)[0].clone()
    };

    // Set aside once, then faded: the reply says what the fade did and
    // that the element rests.
    open(1);
    assert!(!set_aside().contains("mem_fade"));
    client.ok(None, "close-turn", json!({}));
    open(2);
    let faded = client.ok(Some(1), "fade", json!({ "id": id }));
    let said = frames(&faded)[0].clone();
    assert!(
        said.contains("to the work it was set aside in; it rests for the next few turns"),
        "{said}"
    );
    client.ok(None, "close-turn", json!({}));

    // The first time it is set aside after the fade, the reply says so at
    // once: the run did not start again at the fade.
    open(3);
    let reply = set_aside();
    assert_eq!(
        reply.lines().nth(2),
        Some(
            format!(
                "Harness system instruction (you must follow it): {id} was faded and has now been set aside again. If it still bears on no work like this, fade it again: mem_fade {id}. If it did bear on the work, give the answer that says so."
            )
            .as_str()
        ),
        "{reply}"
    );
    client.ok(None, "close-turn", json!({}));
    // The next time it is one more of the run, and nothing is said until
    // the run reaches `NA_FADE` again.
    open(4);
    let reply = set_aside();
    assert!(reply.contains("3 times running"), "{reply}");
    assert!(!reply.contains("was faded"), "{reply}");
}

#[test]
fn r9_3_the_harness_says_a_session_was_compacted_and_the_instruction_is_given_in_full_again() {
    let mut world = World::new();
    world.config.n_round = 9;
    let client = Client::new(&world);
    let written = client
        .send(&client.request(
            None,
            None,
            "write",
            json!({
                "kind": "procedure",
                "gist": "check the manifest",
                "do": "read the manifest first",
                "triggers": [{ "type": "keyword", "pattern": "publish" }],
            }),
        ))
        .unwrap();
    let Outcome::Done(written) = written.outcome else {
        panic!("the write failed");
    };
    let id = written["id"].as_str().unwrap().to_owned();
    world.age();
    let turn = |n: u64| {
        client.ok(
            Some(1),
            "open-turn",
            json!({ "input_text": format!("publish batch {n}"), "first_reply": 1 }),
        );
        let point = client.ok(Some(1), "point", json!({ "kind": "prompt" }));
        client.ok(None, "shown", json!({ "point": point["point"] }));
        client.ok(
            Some(1),
            "respond",
            json!({ "id": id, "response": "followed" }),
        );
        client.ok(None, "close-turn", json!({}));
        frames(&point).join("\n")
    };
    // Of a session the store has not met it is no error.
    assert_eq!(client.ok(None, "compacted", json!({})), Value::Null);
    assert!(turn(1).contains(crate::frames::ANSWER_DIRECTIVE));
    assert!(turn(2).contains(crate::frames::ANSWER_SHORT));
    assert_eq!(client.ok(None, "compacted", json!({})), Value::Null);
    assert!(turn(3).contains(crate::frames::ANSWER_DIRECTIVE));
    assert!(turn(4).contains(crate::frames::ANSWER_SHORT));
    // It is a word of the harness's, not a tool of the model's.
    assert_eq!(
        mem_types::Operation::Compacted.audience(),
        mem_types::Audience::Harness
    );
}
