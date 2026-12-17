// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Tests of the rules of section 8 and of the "Unasked" and combining
//! rules of section 6.4.

use super::*;
use crate::context::make_present;
use crate::testkit::{COMPONENT, World, at_cos};
use mem_types::{ComponentId, ElementState, IdKind, SituationRow, TriggerType};

/// The calls of every element against a context, a context vector and the
/// identifying words of a context text.
fn calls(
    world: &World,
    context: &[ContextEntry],
    vector: Option<&[f32]>,
    identifying: &[&str],
) -> BTreeMap<NodeId, Call> {
    let env = world.env();
    let txn = world.begin();
    let wide = rows::store_wide(txn.as_ref(), &world.config).unwrap();
    let calibration = rows::calibration_in_use(txn.as_ref(), &env, &wide).unwrap();
    let vector = vector.map(|values| MeaningVector {
        by: ComponentId::from(COMPONENT),
        values: values.to_vec(),
    });
    let identifying: Vec<String> = identifying.iter().map(|word| (*word).to_owned()).collect();
    compute_calls(
        txn.as_ref(),
        &env,
        &PointView {
            now: wide.now(),
            context,
            vector: vector.as_ref(),
            identifying: &identifying,
            calibration: calibration.as_ref(),
        },
    )
    .unwrap()
}

fn present(entries: &[(NodeId, NodeKind, f64)]) -> Vec<ContextEntry> {
    let mut context = Vec::new();
    for (node, kind, presence) in entries {
        make_present(&mut context, *node, *kind, *presence);
    }
    context
}

fn situation(world: &World) -> NodeId {
    world
        .run(|txn, ids| {
            let node = NodeId(ids.take(IdKind::Node)?);
            txn.put_situation(&SituationRow {
                id: node,
                ..SituationRow::default()
            })?;
            Ok(node)
        })
        .unwrap()
}

#[test]
fn r8_1_an_own_trigger_that_fired_calls_the_element_in_full_into_ring_0() {
    let world = World::new();
    let written = world.element(
        ElementKind::Procedure,
        "check the manifest",
        &[(TriggerType::Keyword, "publish")],
    );
    world.age();
    let trigger = world.version(written.node).triggers[0];
    let found = calls(
        &world,
        &present(&[(trigger, NodeKind::Trigger, 1.0)]),
        None,
        &[],
    );
    let call = &found[&written.node];
    assert!(call.own);
    assert!(call.full());
    assert_eq!(call.ring, Some(0));
    assert_eq!(call.rel, 0.0, "the entry is at 0: nothing is earned yet");
    assert!(calls(&world, &[], None, &[]).is_empty(), "nothing fired");
}

#[test]
fn r8_2_trig_is_the_sum_of_the_row_s_weights_to_the_triggers_that_fired() {
    let world = World::new();
    let owner = world.element(
        ElementKind::Procedure,
        "check the manifest",
        &[
            (TriggerType::Keyword, "publish"),
            (TriggerType::Tool, "Edit"),
        ],
    );
    let other = world.fact("the manifest lists every file");
    world.age();
    let triggers = world.version(owner.node).triggers;
    world.set_weight(other.node, triggers[0], 0.25);
    world.set_weight(other.node, triggers[1], 0.5);
    let context = present(&[
        (triggers[0], NodeKind::Trigger, 1.0),
        (triggers[1], NodeKind::Trigger, 1.0),
    ]);
    let found = calls(&world, &context, None, &[]);
    let call = &found[&other.node];
    assert_eq!(call.trig, 0.75);
    assert!(!call.own, "the triggers are another element's");
    assert_eq!(call.ring, Some(0));
    assert!(call.full());
    let one = calls(
        &world,
        &present(&[(triggers[1], NodeKind::Trigger, 1.0)]),
        None,
        &[],
    );
    assert_eq!(one[&other.node].trig, 0.5);
}

#[test]
fn r8_3_hand_is_the_sum_of_the_row_s_weights_to_the_other_elements_in_hand() {
    let world = World::new();
    let a = world.fact("first fact");
    let b = world.fact("second fact");
    let c = world.fact("third fact");
    world.age();
    world.set_weight(c.node, a.node, 0.5);
    world.set_weight(c.node, b.node, 0.25);
    let context = present(&[
        (a.node, NodeKind::Element, 1.0),
        (b.node, NodeKind::Element, 1.0),
        (c.node, NodeKind::Element, 1.0),
    ]);
    let found = calls(&world, &context, None, &[]);
    assert_eq!(found[&c.node].hand, 0.75);
    assert_eq!(found[&c.node].ring, Some(0));
    // Strength, the weight of an element toward itself, is not a relation.
    assert!(!found.contains_key(&a.node));
}

#[test]
fn r8_4_sit_is_the_sum_of_presence_times_weight_over_the_situations_present() {
    let world = World::new();
    let a = world.fact("first fact");
    world.age();
    let s1 = situation(&world);
    let s2 = situation(&world);
    world.set_weight(a.node, s1, 0.5);
    world.set_weight(a.node, s2, 1.0);
    let context = present(&[
        (s1, NodeKind::Situation, 0.5),
        (s2, NodeKind::Situation, 0.25),
    ]);
    let found = calls(&world, &context, None, &[]);
    let call = &found[&a.node];
    assert_eq!(call.sit, 0.5);
    assert_eq!(call.rel, 0.5);
    assert_eq!(call.ring, Some(1), "a relation to a situation is ring 1");
    assert!(call.full(), "rel above 0 is a full call");
}

#[test]
fn r8_5_rel_is_trig_plus_hand_plus_sit_and_never_holds_nearness() {
    let world = World::new();
    world.meaning.set("first fact", &at_cos(0.9));
    let a = world.fact("first fact");
    let b = world.fact("second fact");
    let t = world.element(
        ElementKind::Procedure,
        "a procedure",
        &[(TriggerType::Keyword, "publish")],
    );
    world.age();
    let trigger = world.version(t.node).triggers[0];
    let s = situation(&world);
    world.set_weight(a.node, trigger, 0.125);
    world.set_weight(a.node, b.node, 0.25);
    world.set_weight(a.node, s, 0.5);
    let context = present(&[
        (trigger, NodeKind::Trigger, 1.0),
        (b.node, NodeKind::Element, 1.0),
        (s, NodeKind::Situation, 1.0),
    ]);
    let found = calls(&world, &context, Some(&[1.0, 0.0, 0.0]), &[]);
    let call = &found[&a.node];
    assert_eq!(call.rel, 0.875);
    assert!((call.near - 0.9).abs() < 1e-6);
    assert_eq!(
        call.order_rel(),
        0.875,
        "nearness is another key, never added"
    );
}

#[test]
fn r8_6_an_element_whose_nearness_is_at_least_near_call_is_called_by_meaning_into_ring_1() {
    let world = World::new();
    world.meaning.set("near fact", &at_cos(0.5));
    world.meaning.set("far fact", &at_cos(0.49));
    let near = world.fact("near fact");
    let far = world.fact("far fact");
    world.age();
    let found = calls(&world, &[], Some(&[1.0, 0.0, 0.0]), &[]);
    let call = &found[&near.node];
    assert_eq!(call.ring, Some(1));
    assert!(!call.full(), "by meaning alone the call is not full");
    assert!(call.ways(&world.config).meaning);
    assert!(!found.contains_key(&far.node));
}

#[test]
fn r8_7_the_nearness_of_an_element_is_also_taken_to_each_element_in_hand() {
    let world = World::new();
    world.meaning.set("in hand", &[0.0, 1.0, 0.0]);
    world.meaning.set("like it", &[0.0, 0.9, 0.1]);
    let hand = world.fact("in hand");
    let like = world.fact("like it");
    world.age();
    let context = present(&[(hand.node, NodeKind::Element, 1.0)]);
    let found = calls(&world, &context, Some(&[1.0, 0.0, 0.0]), &[]);
    let call = &found[&like.node];
    assert!(call.near > 0.9, "near the element in hand, not the context");
    assert_eq!(call.ring, Some(1));
    assert!(
        !found.get(&hand.node).is_some_and(|call| call.called()),
        "an element is not near to itself"
    );
}

#[test]
fn r8_8_recency_is_not_a_call() {
    let world = World::new();
    let fresh = world.fact("a fresh fact");
    let found = calls(&world, &[], None, &[]);
    let call = &found[&fresh.node];
    assert!(call.recent);
    assert!(!call.called());
    assert_eq!(call.ring, None);
    assert!(!call.full());
    world.age();
    assert!(calls(&world, &[], None, &[]).is_empty());
}

#[test]
fn r8_9_calls_are_worked_out_for_every_element_whatever_its_state() {
    let world = World::new();
    let written = world.element(
        ElementKind::Commitment,
        "send the report",
        &[(TriggerType::Keyword, "report")],
    );
    world.age();
    let trigger = world.version(written.node).triggers[0];
    let context = present(&[(trigger, NodeKind::Trigger, 1.0)]);
    for state in [
        ElementState::Leased,
        ElementState::Standing,
        ElementState::Resolved,
        ElementState::Pruned,
    ] {
        world.update_node(written.node, |node| node.state = state);
        let found = calls(&world, &context, None, &[]);
        assert_eq!(found[&written.node].ring, Some(0), "{state:?}");
    }
}

#[test]
fn r8_10_ring_2_is_what_is_called_through_the_front_of_ring_1_by_weight_or_by_meaning() {
    let world = World::new();
    world.meaning.set("front", &[0.0, 1.0, 0.0]);
    world.meaning.set("alike", &[0.0, 0.8, 0.6]);
    world.meaning.set("unlike", &[0.0, 0.0, 1.0]);
    let front = world.fact("front");
    let by_weight = world.fact("by weight");
    let alike = world.fact("alike");
    let unlike = world.fact("unlike");
    let placed_already = world.fact("placed already");
    world.age();
    world.set_weight(by_weight.node, front.node, 0.25);
    world.set_weight(placed_already.node, front.node, 0.5);
    let env = world.env();
    let txn = world.begin();
    let wide = rows::store_wide(txn.as_ref(), &world.config).unwrap();
    let calibration = rows::calibration_in_use(txn.as_ref(), &env, &wide).unwrap();
    let view = PointView {
        now: wide.now(),
        context: &[],
        vector: None,
        identifying: &[],
        calibration: calibration.as_ref(),
    };
    let placed: BTreeSet<NodeId> = [front.node, placed_already.node].into();
    let found = ring2_calls(txn.as_ref(), &env, &view, &[front.node], &placed).unwrap();
    let nodes: Vec<NodeId> = found.iter().map(|call| call.node.node).collect();
    assert!(nodes.contains(&by_weight.node));
    assert!(nodes.contains(&alike.node));
    assert!(!nodes.contains(&unlike.node));
    assert!(
        !nodes.contains(&placed_already.node),
        "already in ring 0 or 1"
    );
    let weighted = found
        .iter()
        .find(|call| call.node.node == by_weight.node)
        .unwrap();
    assert_eq!(weighted.ring, Some(2));
    assert_eq!(weighted.order_rel(), 0.25, "the sum of those weights");
    assert!(!weighted.full());
    let near = found
        .iter()
        .find(|call| call.node.node == alike.node)
        .unwrap();
    assert!(
        (near.near - 0.8).abs() < 1e-6,
        "the largest of those nearnesses"
    );
    assert!(near.ways(&world.config).through_ring1);
}

#[test]
fn r8_11_the_strength_of_a_showing_is_the_first_row_of_the_table_that_applies() {
    let config = Config::default();
    assert_eq!(
        call_strength(&config, ShowingKind::Recent, 0, true, 0.9),
        0.0
    );
    assert_eq!(
        call_strength(&config, ShowingKind::Fetched, 0, true, 0.9),
        0.0
    );
    assert_eq!(
        call_strength(&config, ShowingKind::Called, 0, true, 0.2),
        1.0
    );
    assert_eq!(
        call_strength(&config, ShowingKind::Called, 1, true, 0.2),
        1.0
    );
    assert_eq!(
        call_strength(&config, ShowingKind::Called, 1, false, 0.8),
        config.meaning_charge * 0.8
    );
    assert_eq!(
        call_strength(&config, ShowingKind::Called, 2, false, 0.8),
        0.0
    );
}

#[test]
fn r6_4_4_an_identifying_word_of_the_context_calls_the_element_that_holds_the_same_whole_run() {
    let world = World::new();
    let holder = world.fact("ERR_CONN_42 means the pool is exhausted");
    let part = world.fact("the conn pool has 42 slots");
    world.age();
    let found = calls(&world, &[], None, &["err_conn_42"]);
    let call = &found[&holder.node];
    assert!(call.exact);
    assert_eq!(call.near, world.config.exact_near);
    assert_eq!(call.ring, Some(1));
    assert!(call.ways(&world.config).exact_words);
    assert!(!found.contains_key(&part.node), "its parts do not count");
    // Ordinary words do not call an element unasked.
    assert!(calls(&world, &[], None, &["pool"]).is_empty());
}

#[test]
fn r6_4_6_a_call_by_exact_words_counts_as_nearness_exact_near_and_the_largest_is_kept() {
    let world = World::new();
    world.meaning.set("HNSW index notes", &at_cos(0.95));
    world.meaning.set("HNSW build flags", &at_cos(0.1));
    let nearer = world.fact("HNSW index notes");
    let exact_only = world.fact("HNSW build flags");
    world.age();
    let found = calls(&world, &[], Some(&[1.0, 0.0, 0.0]), &["hnsw"]);
    assert!((found[&nearer.node].near - 0.95).abs() < 1e-6);
    assert_eq!(found[&exact_only.node].near, world.config.exact_near);
    assert_eq!(
        found[&exact_only.node].rel, 0.0,
        "never added to a learned weight"
    );
}

#[test]
fn r6_5_1_with_no_component_nothing_is_called_by_meaning_except_by_exact_words() {
    let world = World::without_meaning();
    let holder = world.fact("ERR_CONN_42 means the pool is exhausted");
    let related = world.fact("the pool is small");
    let triggered = world.element(
        ElementKind::Caution,
        "do not resize the pool",
        &[(TriggerType::Keyword, "resize")],
    );
    world.age();
    let trigger = world.version(triggered.node).triggers[0];
    world.set_weight(related.node, trigger, 0.5);
    let context = present(&[(trigger, NodeKind::Trigger, 1.0)]);
    let found = calls(&world, &context, Some(&[1.0, 0.0, 0.0]), &["err_conn_42"]);
    assert_eq!(found[&holder.node].ring, Some(1), "exact words still call");
    assert_eq!(
        found[&triggered.node].ring,
        Some(0),
        "triggers work as written"
    );
    assert_eq!(found[&related.node].trig, 0.5, "relations work as written");
}

#[test]
fn r5_4_4_a_time_trigger_calls_its_commitment_once_in_a_round() {
    let world = World::new();
    let written = world.element(
        ElementKind::Commitment,
        "send the report",
        &[(TriggerType::Time, "5")],
    );
    world.set_rounds_closed(9);
    let trigger = world.version(written.node).triggers[0];
    let context = present(&[(trigger, NodeKind::Trigger, 1.0)]);
    let found = calls(&world, &context, None, &[]);
    assert!(found[&written.node].own);
    assert!(found[&written.node].time_fired);
    world.update_node(written.node, |node| node.time_fired = Some(RoundNo(10)));
    let found = calls(&world, &context, None, &[]);
    assert!(
        !found.get(&written.node).is_some_and(|call| call.own),
        "it has fired in this round already"
    );
    world.set_rounds_closed(10);
    let found = calls(&world, &context, None, &[]);
    assert!(
        found[&written.node].own,
        "and fires once in each later round"
    );
}
