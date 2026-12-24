// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The operations through requests and replies (SPEC.md sections 30.1 to
//! 30.3).

use super::handle;
use crate::sequence::Engine;
use crate::testkit::{INPUT, World};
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
