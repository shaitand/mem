// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Tests of the rules of sections 5.5, 7.2, 7.3 and 7.4.

use super::*;
use crate::rows;
use crate::testkit::{INPUT, TableMeaning, World, at_cos};
use mem_types::{ActionArg, ComponentId, PRUNING_NODE, TurnNo};

fn read_action(path: &str) -> ActionRecord {
    ActionRecord {
        turn: TurnNo(1),
        index: 1,
        name: "Read".to_owned(),
        args: vec![ActionArg {
            name: "file_path".to_owned(),
            value: path.to_owned(),
        }],
        ..ActionRecord::default()
    }
}

/// Stores a situation with the vector the test component gives `text`.
fn situation(world: &World, text: &str) -> NodeId {
    let vector = world.meaning.vector(text);
    world
        .run(|txn, ids| {
            let node = NodeId(ids.take(IdKind::Node)?);
            txn.put_situation(&SituationRow {
                id: node,
                input_text: text.to_owned(),
                action_text: String::new(),
                vector: vector.clone(),
                created: RoundNo(1),
                last_attended: RoundNo(1),
            })?;
            Ok(node)
        })
        .unwrap()
}

fn update(world: &World, vector: &MeaningVector, context: &mut Vec<ContextEntry>) {
    let env = world.env();
    let txn = world.begin();
    let wide = rows::store_wide(txn.as_ref(), &world.config).unwrap();
    let calibration = rows::calibration_in_use(txn.as_ref(), &env, &wide).unwrap();
    update_situations(
        txn.as_ref(),
        &env,
        calibration.as_ref(),
        &wide,
        Some(vector),
        context,
    )
    .unwrap();
}

fn close(
    world: &World,
    env: &Env<'_>,
    meaning: &PointMeaning,
    context: &mut Vec<ContextEntry>,
) -> Option<ClosedSituation> {
    let mut ids = world.ids();
    let mut txn = world.begin();
    let wide = rows::store_wide(txn.as_ref(), &world.config).unwrap();
    let calibration = rows::calibration_in_use(txn.as_ref(), env, &wide).unwrap();
    let closed = close_situation(
        txn.as_mut(),
        env,
        &mut ids,
        calibration.as_ref(),
        &wide,
        meaning,
        wide.now(),
        context,
    )
    .unwrap();
    txn.commit().unwrap();
    closed
}

#[test]
fn r7_2_1_the_context_vector_is_the_input_and_action_vectors_summed_and_scaled_to_length_1() {
    let world = World::new();
    world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
    world.meaning.set("Read notes/plan.md", &[0.0, 1.0, 0.0]);
    let meaning = prepare_point(&world.env(), INPUT, &[read_action("notes/plan.md")]);
    let vector = meaning.vector.expect("a context vector");
    let half = 0.5_f32.sqrt();
    assert!((vector.values[0] - half).abs() < 1e-6);
    assert!((vector.values[1] - half).abs() < 1e-6);
    assert_eq!(vector.values[2], 0.0);
    assert!(!meaning.failed);
}

#[test]
fn r7_2_2_a_part_that_is_empty_is_left_out() {
    let world = World::new();
    world.meaning.set(INPUT, &[0.0, 0.0, 2.0]);
    let meaning = prepare_point(&world.env(), INPUT, &[]);
    assert_eq!(meaning.vector.unwrap().values, vec![0.0, 0.0, 1.0]);
}

#[test]
fn r7_2_3_a_context_of_fewer_than_sit_min_words_has_no_vector() {
    let world = World::new();
    world.meaning.set("publish batch seven", &[1.0, 0.0, 0.0]);
    // Three words that count; "the" and "to" are on the stop list.
    world
        .meaning
        .set("publish the batch to seven", &[1.0, 0.0, 0.0]);
    assert!(
        prepare_point(&world.env(), "publish batch seven", &[])
            .vector
            .is_none()
    );
    assert!(
        prepare_point(&world.env(), "publish the batch to seven", &[])
            .vector
            .is_none()
    );
    world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
    assert!(prepare_point(&world.env(), INPUT, &[]).vector.is_some());
}

#[test]
fn r6_5_2_a_component_that_fails_at_a_point_gives_no_vector_and_the_point_runs_as_with_none() {
    let world = World::new();
    world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
    world.meaning.fail(true);
    let meaning = prepare_point(&world.env(), INPUT, &[]);
    assert!(meaning.vector.is_none());
    assert!(meaning.failed);
    world.meaning.fail(false);
    assert!(!prepare_point(&world.env(), INPUT, &[]).failed);
}

#[test]
fn r6_5_3_with_no_component_there_is_no_context_vector() {
    let world = World::without_meaning();
    let meaning = prepare_point(&world.env(), INPUT, &[]);
    assert!(meaning.vector.is_none());
    assert!(!meaning.failed);
}

#[test]
fn r7_1_the_identifying_words_of_the_context_text_are_kept_each_once() {
    let world = World::new();
    let meaning = prepare_point(
        &world.env(),
        "ERR_CONN_42 again: err_conn_42 on db-prod-03",
        &[],
    );
    assert_eq!(meaning.identifying, vec!["db-prod-03", "err_conn_42"]);
}

#[test]
fn r7_3_1_a_node_once_present_stays_and_keeps_its_largest_presence() {
    let mut context = Vec::new();
    make_present(&mut context, NodeId(9), NodeKind::Situation, 0.6);
    make_present(&mut context, NodeId(4), NodeKind::Trigger, 1.0);
    make_present(&mut context, NodeId(9), NodeKind::Situation, 0.4);
    assert_eq!(presence_of(&context, NodeId(9)), Some(0.6));
    make_present(&mut context, NodeId(9), NodeKind::Situation, 0.8);
    assert_eq!(presence_of(&context, NodeId(9)), Some(0.8));
    let nodes: Vec<NodeId> = context.iter().map(|entry| entry.node).collect();
    assert_eq!(
        nodes,
        vec![NodeId(4), NodeId(9)],
        "kept in order of node id"
    );
    assert_eq!(presence_of(&context, NodeId(5)), None);
}

#[test]
fn r5_1_the_pruning_node_is_never_in_a_context() {
    let mut context = Vec::new();
    make_present(&mut context, PRUNING_NODE, NodeKind::Pruning, 1.0);
    make_present(&mut context, PRUNING_NODE, NodeKind::Element, 1.0);
    assert!(context.is_empty());
}

#[test]
fn r7_3_3_a_situation_is_present_with_its_nearness_once_that_reaches_near_call() {
    let world = World::new();
    world.meaning.set("near situation", &at_cos(0.7));
    world.meaning.set("far situation", &at_cos(0.3));
    let near = situation(&world, "near situation");
    let far = situation(&world, "far situation");
    let vector = MeaningVector {
        by: ComponentId::from(crate::testkit::COMPONENT),
        values: vec![1.0, 0.0, 0.0],
    };
    let mut context = Vec::new();
    update(&world, &vector, &mut context);
    let presence = presence_of(&context, near).expect("present");
    assert!((presence - 0.7).abs() < 1e-6);
    assert_eq!(presence_of(&context, far), None, "below NEAR_CALL");
}

#[test]
fn r7_3_4_at_most_sit_k_situations_become_present_nearest_first() {
    let mut world = World::new();
    world.config.sit_k = 2;
    let mut made = Vec::new();
    for (name, cos) in [("s60", 0.6), ("s90", 0.9), ("s80", 0.8)] {
        world.meaning.set(name, &at_cos(cos));
        made.push(situation(&world, name));
    }
    let vector = MeaningVector {
        by: ComponentId::from(crate::testkit::COMPONENT),
        values: vec![1.0, 0.0, 0.0],
    };
    let mut context = Vec::new();
    update(&world, &vector, &mut context);
    assert_eq!(presence_of(&context, made[0]), None, "the third nearest");
    assert!(presence_of(&context, made[1]).is_some());
    assert!(presence_of(&context, made[2]).is_some());
}

#[test]
fn r7_3_5_the_presence_of_a_situation_is_the_largest_nearness_so_far_in_the_turn() {
    let world = World::new();
    world.meaning.set("the situation", &[1.0, 0.0, 0.0]);
    let node = situation(&world, "the situation");
    let by = ComponentId::from(crate::testkit::COMPONENT);
    let mut context = Vec::new();
    for (cos, expected) in [(0.6_f32, 0.6_f64), (0.9, 0.9), (0.2, 0.9)] {
        let vector = MeaningVector {
            by: by.clone(),
            values: at_cos(cos).to_vec(),
        };
        update(&world, &vector, &mut context);
        let presence = presence_of(&context, node).unwrap();
        assert!(
            (presence - expected).abs() < 1e-6,
            "{presence} vs {expected}"
        );
    }
}

#[test]
fn r7_4_2_a_stored_situation_at_least_sit_reuse_near_is_reused() {
    let world = World::new();
    world.meaning.set("the situation", &at_cos(0.8));
    world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
    let node = situation(&world, "the situation");
    let env = world.env();
    let meaning = prepare_point(&env, INPUT, &[]);
    let mut context = Vec::new();
    let closed = close(&world, &env, &meaning, &mut context).expect("a situation");
    assert_eq!(closed.node, node);
    assert!(!closed.created);
    assert!((closed.presence - 0.8).abs() < 1e-6);
    assert_eq!(presence_of(&context, node), Some(closed.presence));
    let txn = world.begin();
    assert_eq!(txn.situations(None, 10).unwrap().len(), 1, "none was made");
}

#[test]
fn r7_4_3_otherwise_a_new_situation_is_created_from_the_closing_context_with_presence_1() {
    let world = World::new();
    world.meaning.set("the situation", &at_cos(0.7));
    world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
    let old = situation(&world, "the situation");
    let env = world.env();
    let meaning = prepare_point(&env, INPUT, &[]);
    let mut context = Vec::new();
    let closed = close(&world, &env, &meaning, &mut context).expect("a situation");
    assert!(closed.created, "0.7 is below SIT_REUSE");
    assert_ne!(closed.node, old);
    assert_eq!(closed.presence, 1.0);
    assert_eq!(presence_of(&context, closed.node), Some(1.0));
    let txn = world.begin();
    let row = txn.situation(closed.node).unwrap().unwrap();
    assert_eq!(row.input_text, INPUT);
    assert_eq!(row.action_text, "");
    assert_eq!(row.vector, meaning.vector);
    assert_eq!(
        txn.node_kind(closed.node).unwrap(),
        Some(NodeKind::Situation)
    );
}

#[test]
fn r7_4_4_a_context_with_no_vector_finds_and_creates_no_situation() {
    let world = World::new();
    let env = world.env();
    let meaning = prepare_point(&env, "too short", &[]);
    let mut context = Vec::new();
    assert!(close(&world, &env, &meaning, &mut context).is_none());
    let txn = world.begin();
    assert!(txn.situations(None, 10).unwrap().is_empty());
}

#[test]
fn r6_5_4_with_no_component_stored_situations_are_kept_and_do_nothing() {
    let world = World::new();
    world.meaning.set("the situation", &[1.0, 0.0, 0.0]);
    world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
    let node = situation(&world, "the situation");
    let none = TableMeaning::none();
    let env = Env {
        meaning: &none,
        ..world.env()
    };
    let meaning = prepare_point(&env, INPUT, &[]);
    let mut context = Vec::new();
    assert!(close(&world, &env, &meaning, &mut context).is_none());
    assert!(context.is_empty());
    let txn = world.begin();
    assert!(txn.situation(node).unwrap().is_some(), "kept");
}

#[test]
fn r6_6_7_no_situation_is_found_or_created_while_a_stored_one_carries_another_component_s_id() {
    let world = World::new();
    world.meaning.set("the situation", &[1.0, 0.0, 0.0]);
    world.meaning.set(INPUT, &[1.0, 0.0, 0.0]);
    let node = situation(&world, "the situation");
    // A second situation still carries the id of an earlier component.
    world
        .run(|txn, ids| {
            txn.put_situation(&SituationRow {
                id: NodeId(ids.take(IdKind::Node)?),
                input_text: "an older one".to_owned(),
                vector: Some(MeaningVector {
                    by: ComponentId::from("an-earlier-table"),
                    values: vec![1.0, 0.0, 0.0],
                }),
                ..SituationRow::default()
            })?;
            Ok(())
        })
        .unwrap();
    let env = world.env();
    let meaning = prepare_point(&env, INPUT, &[]);
    let mut context = Vec::new();
    update(&world, meaning.vector.as_ref().unwrap(), &mut context);
    assert_eq!(presence_of(&context, node), None, "none is found");
    assert!(close(&world, &env, &meaning, &mut context).is_none());
    let txn = world.begin();
    assert_eq!(
        txn.situations(None, 10).unwrap().len(),
        2,
        "none is created"
    );
}
