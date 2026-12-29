// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Tests of the rules of sections 5.1 to 5.3, 5.7 and 5.9 as `rows`
//! implements them.

use super::*;
use crate::testkit::{World, at_cos};
use mem_types::{ElementId, ElementKind, ErrorCode, MemError, TriggerType};

fn code_of<T: std::fmt::Debug>(result: MemResult<T>) -> ErrorCode {
    match result {
        Err(MemError::Refused { code, .. }) => code,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn r5_2_1_an_id_of_a_superseded_version_is_taken_as_the_node_s_current_version() {
    let world = World::new();
    let written = world.fact("the staging host is db-prod-03");
    let env = world.env();
    let prepared = {
        let txn = world.begin();
        crate::versions::prepare_revise(
            txn.as_ref(),
            &env,
            written.id,
            crate::versions::ReviseInput {
                gist: Some("the staging host is db-prod-04".to_owned()),
                ..Default::default()
            },
        )
        .unwrap()
    };
    let revised = world
        .run(|txn, ids| {
            crate::versions::apply_revise(txn, &env, ids, &prepared, &Default::default())
        })
        .unwrap();
    let txn = world.begin();
    let (node, version) = resolve_element(txn.as_ref(), written.id).unwrap();
    assert_eq!(node.node, written.node);
    assert_eq!(
        version.id, revised.id,
        "the old id names the current version"
    );
    assert_ne!(written.id, revised.id);
}

#[test]
fn r5_2_1_an_id_no_element_has_is_refused_with_unknown_id() {
    let world = World::new();
    let txn = world.begin();
    assert_eq!(
        code_of(resolve_element(txn.as_ref(), ElementId(999))),
        ErrorCode::UnknownId
    );
}

#[test]
fn r5_3_1_prune_weight_is_the_weight_toward_the_pruning_node() {
    let world = World::new();
    let written = world.write(crate::versions::WriteInput {
        gist: "a fact".to_owned(),
        prune_weight: Some(0.125),
        ..Default::default()
    });
    let txn = world.begin();
    assert_eq!(prune_weight(txn.as_ref(), written.node).unwrap(), 0.125);
    assert_eq!(
        weight_of(txn.as_ref(), written.node, PRUNING_NODE).unwrap(),
        0.125
    );
}

#[test]
fn r5_3_2_strength_is_the_weight_toward_itself_and_starts_at_s0() {
    let world = World::new();
    let written = world.fact("a fact");
    let txn = world.begin();
    assert_eq!(
        strength(txn.as_ref(), written.node).unwrap(),
        world.config.s0
    );
}

#[test]
fn r5_3_3_a_new_row_has_an_entry_at_0_for_each_own_trigger_and_nothing_else() {
    let world = World::new();
    let written = world.element(
        ElementKind::Procedure,
        "check the manifest",
        &[
            (TriggerType::Keyword, "publish"),
            (TriggerType::Tool, "Edit"),
        ],
    );
    let own = world.version(written.node).triggers;
    assert_eq!(own.len(), 2);
    let txn = world.begin();
    let row = txn.row(written.node).unwrap();
    assert_eq!(row.len(), 4, "pruning node, itself and two triggers");
    for trigger in &own {
        let entry = txn.weight(written.node, *trigger).unwrap().unwrap();
        assert_eq!(entry.weight, 0.0);
        assert_eq!(entry.average, MovingAverage::default());
    }
}

#[test]
fn r5_3_4_an_entry_the_row_does_not_have_reads_as_0() {
    let world = World::new();
    let a = world.fact("a fact");
    let b = world.fact("another fact");
    let txn = world.begin();
    assert_eq!(weight_of(txn.as_ref(), a.node, b.node).unwrap(), 0.0);
    assert!(txn.weight(a.node, b.node).unwrap().is_none());
}

#[test]
fn r5_3_5_an_existing_entry_is_left_as_it_is_when_an_entry_is_asked_for() {
    let world = World::new();
    let a = world.fact("a fact");
    let b = world.fact("another fact");
    world.set_weight(a.node, b.node, 0.5);
    let mut txn = world.begin();
    assert!(!ensure_entry(txn.as_mut(), a.node, b.node).unwrap());
    assert_eq!(weight_of(txn.as_ref(), a.node, b.node).unwrap(), 0.5);
    assert!(ensure_entry(txn.as_mut(), b.node, a.node).unwrap());
    assert_eq!(
        txn.weight(b.node, a.node)
            .unwrap()
            .map(|entry| entry.weight),
        Some(0.0)
    );
}

#[test]
fn r5_7_1_a_new_store_starts_with_h_and_now_is_one_more_than_the_rounds_closed() {
    let world = World::new();
    let txn = world.begin();
    let wide = store_wide(txn.as_ref(), &world.config).unwrap();
    assert_eq!(wide.h, world.config.h);
    assert_eq!(wide.rounds_closed, 0);
    assert_eq!(wide.now().get(), 1);
    assert_eq!(wide.seq, 0);
    drop(txn);
    world.set_rounds_closed(20);
    let txn = world.begin();
    assert_eq!(
        store_wide(txn.as_ref(), &world.config).unwrap().now().get(),
        21
    );
}

#[test]
fn r5_7_2_the_store_wide_row_is_written_once_at_install() {
    let world = World::new();
    world.set_rounds_closed(7);
    let mut txn = world.begin();
    let again = init_store(txn.as_mut(), &world.config, None).unwrap();
    assert_eq!(again.rounds_closed, 7, "an existing row is left as it is");
    assert!(again.meaning_by.is_some());
}

#[test]
fn r16_in_work_is_prune_weight_below_f_work_times_h() {
    let config = Config::default();
    let line = config.f_work * 2.0;
    assert_eq!(work_line(&config, 2.0), line);
    assert!(in_work(line - 0.001, &config, 2.0));
    assert!(!in_work(line, &config, 2.0));
    assert!(in_work(-1.0, &config, 2.0));
}

#[test]
fn r8_8_an_element_is_recent_while_recent_from_is_at_least_now_less_recent() {
    let config = Config::default();
    let recent = config.recent;
    let node = ElementNode {
        recent_from: RoundNo(10),
        ..ElementNode::default()
    };
    assert!(is_recent(&node, RoundNo(10), &config));
    assert!(is_recent(&node, RoundNo(10 + recent), &config));
    assert!(!is_recent(&node, RoundNo(11 + recent), &config));
}

#[test]
fn r31_4_an_element_a_seat_has_never_met_is_not_recent_there() {
    // A seat with no record of an element has no round to count from:
    // round 0 would read as recent while the store is young.
    let config = Config::default();
    let node = ElementNode {
        recent_from: RoundNo(0),
        unseen: true,
        ..ElementNode::default()
    };
    assert!(!is_recent(&node, RoundNo(1), &config));
    let met = ElementNode {
        unseen: false,
        ..node
    };
    assert!(is_recent(&met, RoundNo(1), &config));
}

#[test]
fn r5_2_created_stands_in_for_an_empty_last_attended() {
    let mut node = new_element_node(NodeId(5), ElementKind::Fact, ElementId(1), RoundNo(9), 0.0);
    assert_eq!(attended_or_created(&node), RoundNo(9));
    node.last_attended = Some(RoundNo(12));
    assert_eq!(attended_or_created(&node), RoundNo(12));
}

#[test]
fn r30_1_an_operation_that_needs_a_live_element_refuses_one_that_is_not() {
    let mut node = new_element_node(
        NodeId(5),
        ElementKind::Commitment,
        ElementId(1),
        RoundNo(1),
        0.0,
    );
    assert!(require_live(&node).is_ok());
    node.state = ElementState::Leased;
    assert!(require_live(&node).is_ok());
    node.state = ElementState::Resolved;
    assert_eq!(code_of(require_live(&node)), ErrorCode::NotLive);
    node.state = ElementState::Pruned;
    assert_eq!(code_of(require_live(&node)), ErrorCode::NotLive);
}

#[test]
fn r5_9_1_a_new_element_is_paired_with_its_alike_k_nearest_at_or_above_near_call() {
    let mut world = World::new();
    world.config.alike_k = 2;
    world.meaning.set("first", &at_cos(1.0));
    world.meaning.set("second", &at_cos(0.9));
    world.meaning.set("third", &at_cos(0.8));
    world.meaning.set("far", &[0.0, 0.0, 1.0]);
    world.meaning.set("new", &at_cos(0.99));
    let first = world.fact("first");
    let second = world.fact("second");
    let third = world.fact("third");
    let far = world.fact("far");
    let new = world.fact("new");
    let txn = world.begin();
    let pairs = txn.pairs_of(new.node).unwrap();
    let others: Vec<NodeId> = pairs
        .iter()
        .map(|pair| {
            assert!(pair.a < pair.b, "a is the lower node");
            assert!(pair.nearness >= world.config.near_call);
            if pair.a == new.node { pair.b } else { pair.a }
        })
        .collect();
    assert_eq!(others.len(), 2, "ALIKE_K nearest only");
    assert!(others.contains(&first.node) && others.contains(&second.node));
    assert!(!others.contains(&third.node) && !others.contains(&far.node));
}

#[test]
fn r5_9_2_a_pair_recorded_again_keeps_its_last_drawn() {
    let world = World::new();
    world.meaning.set("first", &at_cos(1.0));
    world.meaning.set("second", &at_cos(0.9));
    let first = world.fact("first");
    let second = world.fact("second");
    let env = world.env();
    let mut txn = world.begin();
    let mut pair = txn.pair(first.node, second.node).unwrap().unwrap();
    pair.last_drawn = Some(RoundNo(4));
    txn.put_pair(&pair).unwrap();
    let wide = store_wide(txn.as_ref(), &world.config).unwrap();
    let calibration = calibration_in_use(txn.as_ref(), &env, &wide)
        .unwrap()
        .unwrap();
    let vector = txn.element_vector(second.node).unwrap().unwrap();
    record_pairs(txn.as_mut(), &env, &calibration, second.node, &vector).unwrap();
    assert_eq!(
        txn.pair(first.node, second.node)
            .unwrap()
            .unwrap()
            .last_drawn,
        Some(RoundNo(4))
    );
}

#[test]
fn r6_5_meaning_is_not_used_without_a_component_or_with_one_the_store_was_not_computed_for() {
    let world = World::new();
    let txn = world.begin();
    let wide = store_wide(txn.as_ref(), &world.config).unwrap();
    assert!(
        calibration_in_use(txn.as_ref(), &world.env(), &wide)
            .unwrap()
            .is_some()
    );

    let none = crate::testkit::TableMeaning::none();
    let env = Env {
        meaning: &none,
        ..world.env()
    };
    assert!(
        calibration_in_use(txn.as_ref(), &env, &wide)
            .unwrap()
            .is_none()
    );

    let other = crate::testkit::TableMeaning::with_id("another-table");
    let env = Env {
        meaning: &other,
        ..world.env()
    };
    assert!(
        calibration_in_use(txn.as_ref(), &env, &wide)
            .unwrap()
            .is_none(),
        "a replaced component runs as none until mem recompute"
    );
}
