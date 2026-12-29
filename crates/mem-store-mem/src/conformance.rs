// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Checks that any backend of the storage interface must pass
//! (SPEC.md section 22.1, rules 2, 3, 4, 7 and 11).
//!
//! This is a test kit, not part of the store: every function here takes a
//! store that is empty and panics, as a test does, when the store does not
//! behave as the interface says. A backend runs them all from its own tests
//! with [`conformance_tests!`](crate::conformance_tests) and, if it lets
//! writers proceed together, [`conflict_tests!`](crate::conflict_tests).
//!
//! Each transaction here pins its picture with a read straight after it
//! begins, so that the checks also hold for a backend whose picture is
//! taken at the first read.

use mem_types::{
    Account, LayerEntry, RecordRow, ScopeId, ScopeMode, ScopeRow, StackEntry, ViewFields, ViewWide,
};
use mem_types::{
    ActionArg, ActionRecord, AttentionReport, Calibration, ChunkId, ChunkRow, CommandId,
    CommandRecord, ComponentId, ContentHash, DocId, DocumentRow, ElementId, ElementKind,
    ElementNode, ElementVectorRow, ElementVersion, ExposureDetail, ExposureId, ExposureRecord,
    Holder, IdKind, MeaningVector, MetaRow, MovingAverage, NodeId, NodeKind, OccasionId,
    OccasionRecord, PRUNING_NODE, PairRow, PassId, PassRow, PointId, PointRecord, ReportOwner,
    ReportRow, ReportStep, ReportSubject, RequestId, RequestRecord, RestRow, RoundId, RoundNo,
    RoundRow, Row, SessionId, SessionRow, SituationRow, Store, StoreError, StoreResult, StoreWide,
    Table, TriggerRow, TriggerSpec, TriggerType, TurnNo, TurnRow, Txn, WeightEntry, WordKind,
    WordRow,
};

/// Begins a transaction and pins its picture with one read.
fn begin(store: &dyn Store) -> Box<dyn Txn + '_> {
    let txn = store.begin().expect("begin");
    txn.store_wide().expect("first read");
    txn
}

/// Runs one operation to its commit, again from fresh reads for as long as
/// it loses a conflict. Gives how many times it was run again.
fn run_until_committed(
    store: &dyn Store,
    operation: &dyn Fn(&mut dyn Txn) -> StoreResult<()>,
) -> u32 {
    let mut again = 0;
    loop {
        // A writer whose wait for its turn ran out has lost a conflict
        // like any other: nothing of its was acknowledged.
        let done = store
            .begin()
            .and_then(|mut txn| operation(txn.as_mut()).and_then(|()| txn.commit()));
        match done {
            Ok(()) => return again,
            Err(StoreError::Conflict) => {
                again += 1;
                assert!(again < 100_000, "the operation never stopped conflicting");
            }
            Err(other) => panic!("the store failed: {other}"),
        }
    }
}

fn weight(owner: u64, target: u64, w: f64) -> WeightEntry {
    WeightEntry {
        owner: NodeId(owner),
        target: NodeId(target),
        weight: w,
        average: MovingAverage {
            avg: w / 2.0,
            n: 2,
            passed: false,
        },
    }
}

fn vector(by: &str, values: &[f32]) -> MeaningVector {
    MeaningVector {
        by: ComponentId::from(by),
        values: values.to_vec(),
    }
}

fn occasion(id: u64, node: u64, turn: Option<u64>, pass: Option<u64>) -> OccasionRecord {
    OccasionRecord {
        id: OccasionId(id),
        element: ElementId(node),
        node: NodeId(node),
        turn: turn.map(TurnNo),
        pass: pass.map(PassId),
        ..OccasionRecord::default()
    }
}

/// One row of every table, none of them all defaults.
fn sample_rows() -> Vec<Row> {
    vec![
        Row::StoreWide(StoreWide {
            s_mean: 0.25,
            s_count: 4,
            rounds_closed: 22,
            seq: 9,
            ..StoreWide::default()
        }),
        Row::Calibration(Calibration {
            component: ComponentId::from("table"),
            c0: 0.2,
            c1: 0.8,
            file_hash: ContentHash::of_text("calibration"),
            probes: vec![vector("table", &[1.0, 0.0])],
        }),
        Row::Meta(MetaRow {
            key: "last_backup".into(),
            value: "50".into(),
        }),
        Row::ElementVersion(ElementVersion {
            id: ElementId(11),
            node: NodeId(3),
            kind: ElementKind::Procedure,
            gist: "publish through the staging queue".into(),
            triggers: vec![NodeId(2)],
            do_: Some("queue, then promote".into()),
            ..ElementVersion::default()
        }),
        Row::ElementNode(ElementNode {
            node: NodeId(3),
            kind: ElementKind::Procedure,
            current: ElementId(11),
            settle_base: -0.26,
            created: RoundNo(10),
            recent_from: RoundNo(22),
            ..ElementNode::default()
        }),
        Row::ElementVector(ElementVectorRow {
            node: NodeId(3),
            vector: vector("table", &[0.6, 0.8]),
        }),
        Row::Weight(weight(3, 0, -0.26)),
        Row::Trigger(TriggerRow {
            node: NodeId(2),
            spec: TriggerSpec::Keyword("publish".into()),
        }),
        Row::Situation(SituationRow {
            id: NodeId(5),
            input_text: "Publish batch 7 to the archive.".into(),
            action_text: "world submit".into(),
            vector: Some(vector("table", &[1.0, 0.0])),
            created: RoundNo(21),
            last_attended: RoundNo(22),
        }),
        Row::Document(DocumentRow {
            id: DocId(1),
            path: "/work/notes/archive.md".into(),
            file_hash: ContentHash::of_text("file"),
            kept: true,
            marked: false,
        }),
        Row::Chunk(ChunkRow {
            id: ChunkId(7),
            doc: DocId(1),
            heading_path: vec!["Archive".into()],
            number: 1,
            number_under_heading: 1,
            line_start: 1,
            line_end: 4,
            text: "The archive rejects a batch with no manifest checksum.".into(),
            text_hash: ContentHash::of_text("chunk"),
            vector: None,
        }),
        Row::Word(WordRow {
            kind: WordKind::Identifying,
            word: "err_conn_42".into(),
            holder: Holder::Chunk(ChunkId(7)),
        }),
        Row::Pair(PairRow {
            a: NodeId(3),
            b: NodeId(4),
            nearness: 0.8,
            last_drawn: Some(RoundNo(20)),
        }),
        Row::Session(SessionRow {
            id: SessionId::from("s1"),
            turn_count: 3,
            open_turn: Some(TurnNo(30)),
            ..SessionRow::default()
        }),
        Row::Turn(TurnRow {
            number: TurnNo(30),
            session: SessionId::from("s1"),
            round: RoundId(30),
            input_text: "Send last night's batch up to the archive.".into(),
            open: true,
            ..TurnRow::default()
        }),
        Row::Action(ActionRecord {
            turn: TurnNo(30),
            index: 1,
            name: "world".into(),
            args: vec![ActionArg {
                name: "command".into(),
                value: "submit --method staging-queue".into(),
            }],
            ..ActionRecord::default()
        }),
        Row::Point(PointRecord {
            id: PointId(41),
            turn: TurnNo(30),
            index: 1,
            offered: vec![NodeId(3)],
            ..PointRecord::default()
        }),
        Row::Report(ReportRow {
            owner: ReportOwner::Turn(TurnNo(30)),
            report: AttentionReport {
                subject: ReportSubject::Session(SessionId::from("s1")),
                method: "thinking_tokens".into(),
                unit: "tokens".into(),
                steps: vec![ReportStep {
                    number: 1,
                    amount: 720,
                    ..ReportStep::default()
                }],
                total: 720,
            },
        }),
        Row::Round(RoundRow {
            id: RoundId(30),
            number: Some(RoundNo(30)),
            session: SessionId::from("s1"),
            turns: vec![TurnNo(30)],
            closed: true,
            ..RoundRow::default()
        }),
        Row::Rest(RestRow {
            node: NodeId(4),
            session: SessionId::from("s1"),
            rest_until: 8,
        }),
        Row::Pass(PassRow {
            id: PassId(2),
            begun: RoundNo(31),
            open: true,
            ..PassRow::default()
        }),
        Row::Occasion(occasion(51, 3, Some(30), None)),
        Row::Exposure(ExposureRecord {
            id: ExposureId(61),
            turn: Some(TurnNo(30)),
            detail: ExposureDetail::Pending {
                listed: vec![NodeId(4)],
            },
            ..ExposureRecord::default()
        }),
        Row::Command(CommandRecord {
            id: CommandId(71),
            request: RequestId::from("r-1"),
            turn: Some(TurnNo(30)),
            op: "respond".into(),
            names: vec![NodeId(3)],
            ..CommandRecord::default()
        }),
        Row::Request(RequestRecord {
            id: RequestId::from("r-1"),
            reply: r#"{"id":"r-1","ok":true,"result":null}"#.into(),
        }),
        Row::Scope(scope_row(7, "role/bookkeeper")),
        Row::Layer(LayerEntry {
            scope: ScopeId(7),
            owner: NodeId(3),
            target: PRUNING_NODE,
            weight: 0.1 + 0.2,
        }),
        Row::Record(RecordRow {
            scope: ScopeId(7),
            node: NodeId(3),
            view: ViewFields {
                unanswered: 2,
                unanswered_c: 0.7,
                recent_from: Some(RoundNo(4)),
                last_note: Some("kept".into()),
                ..ViewFields::default()
            },
            accounts: [(
                ScopeId(7),
                Account {
                    put: 0.3,
                    settle_base: 0.1,
                    averages: [(
                        PRUNING_NODE,
                        MovingAverage {
                            avg: 0.05,
                            n: 2,
                            passed: true,
                        },
                    )]
                    .into(),
                },
            )]
            .into(),
        }),
        Row::ViewWide(ViewWide {
            seat: ScopeId(7),
            s_mean: 0.125,
            s_count: 3,
            drawn: [(ScopeId(7), 1.5), (ScopeId::ROOT, 0.25)].into(),
            rated_better: 1,
            t_mean: 410.0,
            t_count: 6,
            ..ViewWide::default()
        }),
    ]
}

// ---------------------------------------------------------------------
// Checks for every backend.
// ---------------------------------------------------------------------

/// Rule 2: nothing a transaction wrote is seen by another until it commits,
/// and all of it is seen afterwards.
pub fn r22_1_2_writes_are_invisible_until_commit(store: &dyn Store) {
    let mut writer = begin(store);
    writer.put_meta("k", "v").unwrap();
    writer.put_weight(&weight(1, 0, 0.1)).unwrap();
    writer.put_session(&SessionRow::default()).unwrap();
    assert_eq!(
        writer.meta("k").unwrap().as_deref(),
        Some("v"),
        "its own write"
    );

    let reader = begin(store);
    assert_eq!(reader.meta("k").unwrap(), None);
    assert_eq!(reader.weight(NodeId(1), PRUNING_NODE).unwrap(), None);
    assert!(reader.sessions().unwrap().is_empty());
    reader.roll_back().unwrap();

    writer.commit().unwrap();
    let after = begin(store);
    assert_eq!(after.meta("k").unwrap().as_deref(), Some("v"));
    assert_eq!(
        after.weight(NodeId(1), PRUNING_NODE).unwrap(),
        Some(weight(1, 0, 0.1))
    );
    assert_eq!(after.sessions().unwrap().len(), 1);
}

/// Rule 2: a roll back discards every write of the transaction.
pub fn r22_1_2_roll_back_discards_every_write(store: &dyn Store) {
    let mut setup = begin(store);
    setup.put_meta("kept", "old").unwrap();
    setup.commit().unwrap();

    let mut txn = begin(store);
    txn.put_meta("kept", "new").unwrap();
    txn.put_meta("added", "x").unwrap();
    txn.put_store_wide(&StoreWide::default()).unwrap();
    txn.put_occasion(&occasion(1, 1, Some(1), None)).unwrap();
    txn.roll_back().unwrap();

    let after = begin(store);
    assert_eq!(after.meta("kept").unwrap().as_deref(), Some("old"));
    assert_eq!(after.meta("added").unwrap(), None);
    assert_eq!(after.store_wide().unwrap(), None);
    assert!(after.occasions_of_turn(TurnNo(1)).unwrap().is_empty());
}

/// Rule 2: a transaction that is dropped without a commit leaves nothing.
pub fn r22_1_2_a_dropped_transaction_discards_every_write(store: &dyn Store) {
    {
        let mut txn = begin(store);
        txn.put_meta("k", "v").unwrap();
        txn.put_trigger(&TriggerRow {
            node: NodeId(1),
            spec: TriggerSpec::Tool("Bash".into()),
        })
        .unwrap();
    }
    let after = begin(store);
    assert_eq!(after.meta("k").unwrap(), None);
    assert_eq!(after.trigger(NodeId(1)).unwrap(), None);
    assert_eq!(after.count(Table::Trigger).unwrap(), 0);
}

/// Rule 3: a transaction reads the store as it stood when it began, whatever
/// commits afterwards.
pub fn r22_1_3_a_transaction_reads_the_picture_it_began_with(store: &dyn Store) {
    let mut setup = begin(store);
    setup.put_meta("k", "old").unwrap();
    setup.put_weight(&weight(1, 0, 0.1)).unwrap();
    setup.put_weight(&weight(2, 0, 0.2)).unwrap();
    setup.commit().unwrap();

    let early = begin(store);
    let mut later = begin(store);
    later.put_meta("k", "new").unwrap();
    later.put_weight(&weight(1, 0, 0.9)).unwrap();
    later.put_weight(&weight(3, 0, 0.3)).unwrap();
    later.delete_row(NodeId(2)).unwrap();
    later.commit().unwrap();

    assert_eq!(early.meta("k").unwrap().as_deref(), Some("old"));
    assert_eq!(
        early.weights_to(PRUNING_NODE).unwrap(),
        [weight(1, 0, 0.1), weight(2, 0, 0.2)]
    );
    assert_eq!(early.count(Table::Weight).unwrap(), 2);
    early.roll_back().unwrap();

    let fresh = begin(store);
    assert_eq!(fresh.meta("k").unwrap().as_deref(), Some("new"));
    assert_eq!(
        fresh.weights_to(PRUNING_NODE).unwrap(),
        [weight(1, 0, 0.9), weight(3, 0, 0.3)]
    );
}

/// Rule 4: the record of a request commits with the operation itself, or not
/// at all, and a repeated request finds it.
pub fn r22_1_4_a_request_is_remembered_with_its_effect_or_not_at_all(store: &dyn Store) {
    let id = RequestId::from("req-7");
    let record = RequestRecord {
        id: id.clone(),
        reply: r#"{"id":"req-7","ok":true,"result":"e1"}"#.into(),
    };

    let mut failed = begin(store);
    failed.put_meta("effect", "applied").unwrap();
    failed.put_request(&record).unwrap();
    failed.roll_back().unwrap();
    let check = begin(store);
    assert_eq!(check.request(&id).unwrap(), None);
    assert_eq!(check.meta("effect").unwrap(), None);
    check.roll_back().unwrap();

    let mut done = begin(store);
    done.put_meta("effect", "applied").unwrap();
    done.put_request(&record).unwrap();
    done.commit().unwrap();
    let again = begin(store);
    assert_eq!(again.request(&id).unwrap(), Some(record));
    assert_eq!(again.meta("effect").unwrap().as_deref(), Some("applied"));
    assert_eq!(again.request(&RequestId::from("req-8")).unwrap(), None);
}

/// Rule 11: the entries that point at a node are found by that node, and
/// follow every write and deletion of the rows.
pub fn r22_1_11_rows_are_found_by_target_node(store: &dyn Store) {
    let mut txn = begin(store);
    // Three elements (10, 11, 12) with weights to a situation (5), to the
    // pruning node, to themselves and to each other.
    for entry in [
        weight(10, 0, 0.1),
        weight(10, 10, 1.3),
        weight(10, 5, 0.15),
        weight(11, 0, -0.26),
        weight(11, 11, 1.66),
        weight(11, 5, 0.235),
        weight(11, 10, 0.075),
        weight(12, 0, 0.06),
        weight(12, 10, 0.0375),
    ] {
        txn.put_weight(&entry).unwrap();
    }
    let to_situation = txn.weights_to(NodeId(5)).unwrap();
    assert_eq!(to_situation, [weight(10, 5, 0.15), weight(11, 5, 0.235)]);
    let to_ten = txn.weights_to(NodeId(10)).unwrap();
    assert_eq!(
        to_ten,
        [
            weight(10, 10, 1.3),
            weight(11, 10, 0.075),
            weight(12, 10, 0.0375)
        ]
    );
    assert_eq!(txn.weights_to(PRUNING_NODE).unwrap().len(), 3);
    assert!(txn.weights_to(NodeId(99)).unwrap().is_empty());
    txn.commit().unwrap();

    let mut txn = begin(store);
    // A changed weight is found with its new value, once.
    txn.put_weight(&weight(11, 5, 0.5)).unwrap();
    assert_eq!(
        txn.weights_to(NodeId(5)).unwrap(),
        [weight(10, 5, 0.15), weight(11, 5, 0.5)]
    );
    // Deleting a row removes its entries from every target, and leaves the
    // entries of other rows that point at the deleted element.
    txn.delete_row(NodeId(10)).unwrap();
    assert_eq!(txn.weights_to(NodeId(5)).unwrap(), [weight(11, 5, 0.5)]);
    assert_eq!(
        txn.weights_to(NodeId(10)).unwrap(),
        [weight(11, 10, 0.075), weight(12, 10, 0.0375)]
    );
    assert!(txn.row(NodeId(10)).unwrap().is_empty());
    assert_eq!(
        txn.row(NodeId(11)).unwrap(),
        [
            weight(11, 0, -0.26),
            weight(11, 5, 0.5),
            weight(11, 10, 0.075),
            weight(11, 11, 1.66)
        ]
    );
    txn.commit().unwrap();

    let after = begin(store);
    assert_eq!(after.weights_to(NodeId(5)).unwrap(), [weight(11, 5, 0.5)]);
    assert_eq!(after.weights_to(PRUNING_NODE).unwrap().len(), 2);
}

/// Section 5.3: a weight and its average are stored bit for bit.
pub fn r5_3_a_weight_is_kept_bit_for_bit(store: &dyn Store) {
    let values = [
        -0.105_581_395_348_837_2_f64,
        0.1 + 0.2,
        5e-324,
        -0.0,
        1.0 / 3.0,
        f64::MAX,
    ];
    let mut txn = begin(store);
    for (i, v) in values.iter().enumerate() {
        txn.put_weight(&WeightEntry {
            owner: NodeId(1),
            target: NodeId(i as u64),
            weight: *v,
            average: MovingAverage {
                avg: *v,
                n: 5,
                passed: true,
            },
        })
        .unwrap();
    }
    txn.commit().unwrap();
    let after = begin(store);
    for (i, v) in values.iter().enumerate() {
        let entry = after.weight(NodeId(1), NodeId(i as u64)).unwrap().unwrap();
        assert_eq!(entry.weight.to_bits(), v.to_bits());
        assert_eq!(entry.average.avg.to_bits(), v.to_bits());
        assert_eq!((entry.average.n, entry.average.passed), (5, true));
    }
}

/// Section 4: ids start at 1, rise, are never given twice, are not given
/// back by a roll back, and never repeat an id a committed row already has.
pub fn r4_2_ids_rise_and_are_never_given_twice(store: &dyn Store) {
    for kind in IdKind::ALL {
        assert_eq!(store.next_id(kind).unwrap(), 1, "{kind:?}");
        assert_eq!(store.next_id(kind).unwrap(), 2, "{kind:?}");
    }
    let mut txn = begin(store);
    let turn = store.next_id(IdKind::Turn).unwrap();
    assert_eq!(turn, 3);
    txn.put_turn(&TurnRow {
        number: TurnNo(turn),
        ..TurnRow::default()
    })
    .unwrap();
    txn.roll_back().unwrap();
    assert_eq!(store.next_id(IdKind::Turn).unwrap(), 4, "not given back");

    // Rows that arrive with ids of their own, as an import brings them.
    let mut import = begin(store);
    import
        .put_turn(&TurnRow {
            number: TurnNo(500),
            ..TurnRow::default()
        })
        .unwrap();
    import
        .put_situation(&SituationRow {
            id: NodeId(900),
            ..SituationRow::default()
        })
        .unwrap();
    import
        .put_trigger(&TriggerRow {
            node: NodeId(40),
            spec: TriggerSpec::Tool("Read".into()),
        })
        .unwrap();
    import.put_occasion(&occasion(77, 1, None, None)).unwrap();
    import.commit().unwrap();
    assert_eq!(store.next_id(IdKind::Turn).unwrap(), 501);
    assert_eq!(
        store.next_id(IdKind::Node).unwrap(),
        901,
        "one space for all nodes"
    );
    assert_eq!(store.next_id(IdKind::Occasion).unwrap(), 78);
    assert_eq!(
        store.next_id(IdKind::Pass).unwrap(),
        3,
        "untouched kinds go on"
    );
}

/// Every table keeps the row that was put, gives it back through `scan`,
/// counts it, and replaces it when a row with the same key is put again.
pub fn every_table_keeps_what_was_put(store: &dyn Store) {
    let rows = sample_rows();
    assert_eq!(rows.len(), Table::ALL.len());
    let mut txn = begin(store);
    for table in Table::ALL {
        assert_eq!(txn.count(table).unwrap(), 0, "{table:?} of an empty store");
        assert!(txn.scan(table, 0, 10).unwrap().is_empty());
    }
    for row in &rows {
        txn.put_row(row).unwrap();
        // Put twice: the same key replaces, it does not add.
        txn.put_row(row).unwrap();
    }
    for row in &rows {
        assert_eq!(txn.count(row.table()).unwrap(), 1, "{:?}", row.table());
        assert_eq!(
            txn.scan(row.table(), 0, 10).unwrap(),
            std::slice::from_ref(row)
        );
    }
    txn.commit().unwrap();

    let after = begin(store);
    for row in &rows {
        assert_eq!(after.count(row.table()).unwrap(), 1, "{:?}", row.table());
        assert_eq!(
            after.scan(row.table(), 0, 10).unwrap(),
            std::slice::from_ref(row),
            "{:?} after commit",
            row.table()
        );
        assert!(after.scan(row.table(), 1, 10).unwrap().is_empty());
        assert!(after.scan(row.table(), 0, 0).unwrap().is_empty());
    }
    // The typed reads give the same rows.
    assert_eq!(
        after.store_wide().unwrap().map(Row::StoreWide),
        Some(rows[0].clone())
    );
    assert_eq!(
        after.calibration().unwrap().map(Row::Calibration),
        Some(rows[1].clone())
    );
    assert_eq!(after.meta("last_backup").unwrap().as_deref(), Some("50"));
    assert_eq!(
        after
            .element_version(ElementId(11))
            .unwrap()
            .map(Row::ElementVersion),
        Some(rows[3].clone())
    );
    assert_eq!(
        after.element_node(NodeId(3)).unwrap().map(Row::ElementNode),
        Some(rows[4].clone())
    );
    assert_eq!(
        after.element_vector(NodeId(3)).unwrap(),
        Some(vector("table", &[0.6, 0.8]))
    );
    assert_eq!(
        after.situation(NodeId(5)).unwrap().map(Row::Situation),
        Some(rows[8].clone())
    );
    assert_eq!(
        after.document(DocId(1)).unwrap().map(Row::Document),
        Some(rows[9].clone())
    );
    assert_eq!(
        after.chunk(ChunkId(7)).unwrap().map(Row::Chunk),
        Some(rows[10].clone())
    );
    assert_eq!(
        after
            .session(&SessionId::from("s1"))
            .unwrap()
            .map(Row::Session),
        Some(rows[13].clone())
    );
    assert_eq!(
        after.turn(TurnNo(30)).unwrap().map(Row::Turn),
        Some(rows[14].clone())
    );
    assert_eq!(
        after.point(PointId(41)).unwrap().map(Row::Point),
        Some(rows[16].clone())
    );
    assert_eq!(
        after.round(RoundId(30)).unwrap().map(Row::Round),
        Some(rows[18].clone())
    );
    assert_eq!(
        after
            .rest(NodeId(4), &SessionId::from("s1"))
            .unwrap()
            .map(Row::Rest),
        Some(rows[19].clone())
    );
    assert_eq!(
        after.pass(PassId(2)).unwrap().map(Row::Pass),
        Some(rows[20].clone())
    );
    assert_eq!(
        after.occasion(OccasionId(51)).unwrap().map(Row::Occasion),
        Some(rows[21].clone())
    );
}

/// `scan` gives the rows of a table in the order of its key, page by page.
pub fn scan_pages_through_a_table_in_key_order(store: &dyn Store) {
    let mut txn = begin(store);
    // Put out of order.
    for n in [5_u64, 1, 4, 2, 3] {
        txn.put_occasion(&occasion(n, 1, Some(1), None)).unwrap();
        txn.put_weight(&weight(n, 0, n as f64)).unwrap();
        txn.put_weight(&weight(1, n, n as f64)).unwrap();
    }
    txn.commit().unwrap();
    let txn = begin(store);
    let ids = |rows: Vec<Row>| -> Vec<u64> {
        rows.into_iter()
            .map(|row| match row {
                Row::Occasion(o) => o.id.0,
                other => panic!("not an occasion: {other:?}"),
            })
            .collect()
    };
    assert_eq!(ids(txn.scan(Table::Occasion, 0, 2).unwrap()), [1, 2]);
    assert_eq!(ids(txn.scan(Table::Occasion, 2, 2).unwrap()), [3, 4]);
    assert_eq!(ids(txn.scan(Table::Occasion, 4, 2).unwrap()), [5]);
    assert!(txn.scan(Table::Occasion, 5, 2).unwrap().is_empty());
    assert_eq!(txn.count(Table::Occasion).unwrap(), 5);
    // Weights are in order of owner, then target.
    let keys: Vec<(u64, u64)> = txn
        .scan(Table::Weight, 0, 100)
        .unwrap()
        .into_iter()
        .map(|row| match row {
            Row::Weight(w) => (w.owner.0, w.target.0),
            other => panic!("not a weight: {other:?}"),
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(keys, sorted);
    assert_eq!(keys.len(), 10);
}

/// Section 5.1: a node is the pruning node, an element, a trigger or a
/// situation; one that is not stored has no kind.
pub fn r5_1_a_node_has_the_kind_of_the_row_that_holds_it(store: &dyn Store) {
    let mut txn = begin(store);
    txn.put_element_node(&ElementNode {
        node: NodeId(1),
        ..ElementNode::default()
    })
    .unwrap();
    txn.put_trigger(&TriggerRow {
        node: NodeId(2),
        spec: TriggerSpec::Keyword("publish".into()),
    })
    .unwrap();
    txn.put_situation(&SituationRow {
        id: NodeId(3),
        ..SituationRow::default()
    })
    .unwrap();
    assert_eq!(
        txn.node_kind(PRUNING_NODE).unwrap(),
        Some(NodeKind::Pruning)
    );
    assert_eq!(txn.node_kind(NodeId(1)).unwrap(), Some(NodeKind::Element));
    assert_eq!(txn.node_kind(NodeId(2)).unwrap(), Some(NodeKind::Trigger));
    assert_eq!(txn.node_kind(NodeId(3)).unwrap(), Some(NodeKind::Situation));
    assert_eq!(txn.node_kind(NodeId(4)).unwrap(), None);
    // An expired trace: the node is gone, and has no kind any more.
    txn.delete_element_node(NodeId(1)).unwrap();
    assert_eq!(txn.node_kind(NodeId(1)).unwrap(), None);
}

/// Sections 5.2 and 19: versions are found by node; nodes and vectors are
/// read in pages in the order written; a trace can be deleted whole.
pub fn elements_are_read_by_version_by_node_and_in_pages(store: &dyn Store) {
    let mut txn = begin(store);
    for node in 1..=5_u64 {
        txn.put_element_node(&ElementNode {
            node: NodeId(node),
            current: ElementId(node * 10 + 1),
            ..ElementNode::default()
        })
        .unwrap();
        txn.put_element_vector(NodeId(node), &vector("table", &[node as f32, 1.0]))
            .unwrap();
        for version in [node * 10 + 1, node * 10] {
            txn.put_element_version(&ElementVersion {
                id: ElementId(version),
                node: NodeId(node),
                superseded: version % 10 == 0,
                ..ElementVersion::default()
            })
            .unwrap();
        }
    }
    txn.commit().unwrap();

    let mut txn = begin(store);
    let versions = txn.element_versions_of(NodeId(3)).unwrap();
    assert_eq!(
        versions.iter().map(|v| v.id.0).collect::<Vec<_>>(),
        [30, 31]
    );
    assert!(txn.element_versions_of(NodeId(9)).unwrap().is_empty());
    let page = |txn: &dyn Txn, after: Option<u64>, limit| -> Vec<u64> {
        txn.element_nodes(after.map(NodeId), limit)
            .unwrap()
            .iter()
            .map(|n| n.node.0)
            .collect()
    };
    assert_eq!(page(txn.as_ref(), None, 2), [1, 2]);
    assert_eq!(page(txn.as_ref(), Some(2), 2), [3, 4]);
    assert_eq!(page(txn.as_ref(), Some(4), 2), [5]);
    assert!(page(txn.as_ref(), Some(5), 2).is_empty());
    assert_eq!(page(txn.as_ref(), None, usize::MAX), [1, 2, 3, 4, 5]);
    let vectors = txn.element_vectors(Some(NodeId(3)), 10).unwrap();
    assert_eq!(vectors.iter().map(|v| v.node.0).collect::<Vec<_>>(), [4, 5]);
    assert_eq!(vectors[0].vector, vector("table", &[4.0, 1.0]));

    // Deleting a trace: its versions, node row and vector go.
    txn.delete_element_version(ElementId(30)).unwrap();
    txn.delete_element_version(ElementId(31)).unwrap();
    txn.delete_element_node(NodeId(3)).unwrap();
    txn.delete_element_vector(NodeId(3)).unwrap();
    assert!(txn.element_versions_of(NodeId(3)).unwrap().is_empty());
    assert_eq!(txn.element_node(NodeId(3)).unwrap(), None);
    assert_eq!(txn.element_vector(NodeId(3)).unwrap(), None);
    assert_eq!(page(txn.as_ref(), None, usize::MAX), [1, 2, 4, 5]);
    // Deleting what is not there does nothing.
    txn.delete_element_version(ElementId(999)).unwrap();
    txn.delete_element_node(NodeId(999)).unwrap();
    txn.delete_element_vector(NodeId(999)).unwrap();
    assert_eq!(txn.count(Table::ElementVersion).unwrap(), 8);
}

/// Section 5.4: a trigger is found by its type and pattern, and no two
/// trigger nodes can have the same identity.
pub fn r5_4_a_trigger_is_found_by_type_and_pattern_and_is_one_node(store: &dyn Store) {
    let keyword = TriggerSpec::Keyword("publish".into());
    let tool = TriggerSpec::Tool("publish".into());
    let mut txn = begin(store);
    txn.put_trigger(&TriggerRow {
        node: NodeId(1),
        spec: keyword.clone(),
    })
    .unwrap();
    txn.put_trigger(&TriggerRow {
        node: NodeId(2),
        spec: tool.clone(),
    })
    .unwrap();
    txn.put_trigger(&TriggerRow {
        node: NodeId(3),
        spec: TriggerSpec::Time(RoundNo(40)),
    })
    .unwrap();
    assert_eq!(
        txn.trigger_by_spec(&keyword).unwrap().map(|t| t.node),
        Some(NodeId(1))
    );
    assert_eq!(
        txn.trigger_by_spec(&tool).unwrap().map(|t| t.node),
        Some(NodeId(2))
    );
    assert_eq!(
        txn.trigger_by_spec(&TriggerSpec::Keyword("archive".into()))
            .unwrap(),
        None
    );
    assert_eq!(txn.triggers(None).unwrap().len(), 3);
    let tools = txn.triggers(Some(TriggerType::Tool)).unwrap();
    assert_eq!(tools.iter().map(|t| t.node.0).collect::<Vec<_>>(), [2]);
    assert!(txn.triggers(Some(TriggerType::Path)).unwrap().is_empty());

    // A second node with the same identity is refused, and writes nothing.
    let refused = txn.put_trigger(&TriggerRow {
        node: NodeId(9),
        spec: keyword.clone(),
    });
    assert!(
        matches!(refused, Err(StoreError::Constraint(_))),
        "{refused:?}"
    );
    assert_eq!(txn.trigger(NodeId(9)).unwrap(), None);
    // Putting the same row again is not a second node.
    txn.put_trigger(&TriggerRow {
        node: NodeId(1),
        spec: keyword.clone(),
    })
    .unwrap();
    txn.commit().unwrap();

    let after = begin(store);
    assert_eq!(
        after.trigger_by_spec(&keyword).unwrap().map(|t| t.node),
        Some(NodeId(1))
    );
    assert_eq!(after.count(Table::Trigger).unwrap(), 3);
}

/// Sections 5.6 and 18: a document is found by its path; its chunks come in
/// document order and follow a re-index.
pub fn documents_and_chunks_follow_an_index_and_a_re_index(store: &dyn Store) {
    let doc = |id: u64, path: &str| DocumentRow {
        id: DocId(id),
        path: path.into(),
        file_hash: ContentHash::of_text(path),
        kept: false,
        marked: false,
    };
    let chunk = |id: u64, doc: u64, number: u32| ChunkRow {
        id: ChunkId(id),
        doc: DocId(doc),
        number,
        text: format!("chunk {id}"),
        ..ChunkRow::default()
    };
    let mut txn = begin(store);
    txn.put_document(&doc(1, "/w/a.md")).unwrap();
    txn.put_document(&doc(2, "/w/b.md")).unwrap();
    // Chunk ids are not in document order.
    txn.put_chunk(&chunk(30, 1, 2)).unwrap();
    txn.put_chunk(&chunk(10, 1, 3)).unwrap();
    txn.put_chunk(&chunk(20, 1, 1)).unwrap();
    txn.put_chunk(&chunk(40, 2, 1)).unwrap();
    let order = |txn: &dyn Txn, doc: u64| -> Vec<u64> {
        txn.chunks_of_document(DocId(doc))
            .unwrap()
            .iter()
            .map(|c| c.id.0)
            .collect()
    };
    assert_eq!(order(txn.as_ref(), 1), [20, 30, 10]);
    assert_eq!(order(txn.as_ref(), 2), [40]);
    assert_eq!(
        txn.document_by_path("/w/b.md").unwrap().map(|d| d.id),
        Some(DocId(2))
    );
    assert_eq!(txn.document_by_path("/w/c.md").unwrap(), None);
    assert_eq!(txn.documents().unwrap().len(), 2);
    let pages: Vec<u64> = txn
        .chunks(Some(ChunkId(10)), 2)
        .unwrap()
        .iter()
        .map(|c| c.id.0)
        .collect();
    assert_eq!(pages, [20, 30]);

    // A second document with the same path is refused.
    let refused = txn.put_document(&doc(3, "/w/a.md"));
    assert!(
        matches!(refused, Err(StoreError::Constraint(_))),
        "{refused:?}"
    );
    txn.commit().unwrap();

    // Indexing again: a chunk goes, one moves, the document is marked.
    let mut txn = begin(store);
    txn.delete_chunk(ChunkId(30)).unwrap();
    txn.put_chunk(&chunk(10, 1, 2)).unwrap();
    txn.put_document(&DocumentRow {
        marked: true,
        ..doc(1, "/w/a.md")
    })
    .unwrap();
    assert_eq!(order(txn.as_ref(), 1), [20, 10]);
    assert_eq!(txn.chunk(ChunkId(30)).unwrap(), None);
    // Removing a document from the index, and renaming another.
    txn.delete_chunk(ChunkId(40)).unwrap();
    txn.delete_document(DocId(2)).unwrap();
    txn.put_document(&doc(1, "/w/renamed.md")).unwrap();
    txn.commit().unwrap();

    let after = begin(store);
    assert_eq!(after.document_by_path("/w/b.md").unwrap(), None);
    assert_eq!(after.document_by_path("/w/a.md").unwrap(), None);
    assert_eq!(
        after
            .document_by_path("/w/renamed.md")
            .unwrap()
            .map(|d| d.id),
        Some(DocId(1))
    );
    assert!(order(after.as_ref(), 2).is_empty());
    assert_eq!(order(after.as_ref(), 1), [20, 10]);
    assert_eq!(after.count(Table::Chunk).unwrap(), 2);
}

/// Section 6.4: the index maps each word to the elements and chunks that
/// hold it, a plain word apart from an identifying word, and the rows of one
/// holder can be replaced.
pub fn r6_4_the_word_index_maps_words_to_holders_and_back(store: &dyn Store) {
    let element = Holder::Element(NodeId(4));
    let other = Holder::Element(NodeId(9));
    let chunk = Holder::Chunk(ChunkId(4));
    let row = |kind, word: &str, holder| WordRow {
        kind,
        word: word.into(),
        holder,
    };
    let mut txn = begin(store);
    for r in [
        row(WordKind::Word, "archive", element),
        row(WordKind::Word, "archive", chunk),
        row(WordKind::Word, "archive", other),
        row(WordKind::Word, "checksum", element),
        row(WordKind::Identifying, "err_conn_42", element),
        row(WordKind::Identifying, "err_conn_42", chunk),
        row(WordKind::Word, "err_conn_42", chunk),
        // A longer word with the same start must not be confused with it.
        row(WordKind::Word, "archives", other),
    ] {
        txn.put_word(&r).unwrap();
    }
    txn.commit().unwrap();

    let mut txn = begin(store);
    assert_eq!(
        txn.holders_of_word(WordKind::Word, "archive").unwrap(),
        [element, other, chunk]
    );
    assert_eq!(
        txn.holders_of_word(WordKind::Identifying, "err_conn_42")
            .unwrap(),
        [element, chunk]
    );
    assert_eq!(
        txn.holders_of_word(WordKind::Word, "err_conn_42").unwrap(),
        [chunk]
    );
    assert!(
        txn.holders_of_word(WordKind::Identifying, "archive")
            .unwrap()
            .is_empty()
    );
    assert!(
        txn.holders_of_word(WordKind::Word, "arch")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        txn.words_of(element).unwrap(),
        [
            row(WordKind::Word, "archive", element),
            row(WordKind::Word, "checksum", element),
            row(WordKind::Identifying, "err_conn_42", element),
        ]
    );
    // An element and a chunk with the same number are different holders.
    assert_eq!(txn.words_of(chunk).unwrap().len(), 3);

    // A revision: the element's rows are replaced.
    txn.delete_words_of(element).unwrap();
    txn.put_word(&row(WordKind::Word, "manifest", element))
        .unwrap();
    assert_eq!(
        txn.words_of(element).unwrap(),
        [row(WordKind::Word, "manifest", element)]
    );
    assert_eq!(
        txn.holders_of_word(WordKind::Word, "archive").unwrap(),
        [other, chunk]
    );
    assert_eq!(
        txn.holders_of_word(WordKind::Identifying, "err_conn_42")
            .unwrap(),
        [chunk]
    );
    txn.delete_words_of(Holder::Element(NodeId(77))).unwrap();
    txn.commit().unwrap();
    assert_eq!(begin(store).count(Table::Word).unwrap(), 6);
}

/// Section 5.9: a pair is one row whichever way round its nodes are given.
pub fn r5_9_a_pair_is_one_row_either_way_round(store: &dyn Store) {
    let pair = |a: u64, b: u64, nearness: f64| PairRow {
        a: NodeId(a),
        b: NodeId(b),
        nearness,
        last_drawn: None,
    };
    let mut txn = begin(store);
    txn.put_pair(&pair(7, 3, 0.8)).unwrap();
    txn.put_pair(&pair(3, 9, 0.6)).unwrap();
    txn.put_pair(&pair(1, 3, 0.7)).unwrap();
    txn.put_pair(&pair(1, 9, 0.5)).unwrap();
    assert_eq!(
        txn.pair(NodeId(3), NodeId(7)).unwrap(),
        Some(pair(3, 7, 0.8))
    );
    assert_eq!(
        txn.pair(NodeId(7), NodeId(3)).unwrap(),
        Some(pair(3, 7, 0.8))
    );
    assert_eq!(txn.pair(NodeId(7), NodeId(9)).unwrap(), None);
    assert_eq!(
        txn.pairs_of(NodeId(3)).unwrap(),
        [pair(1, 3, 0.7), pair(3, 7, 0.8), pair(3, 9, 0.6)]
    );
    assert_eq!(txn.pairs().unwrap().len(), 4);
    // Written again the other way round: the same row, with the new values.
    txn.put_pair(&PairRow {
        last_drawn: Some(RoundNo(12)),
        ..pair(7, 3, 0.8)
    })
    .unwrap();
    assert_eq!(txn.pairs().unwrap().len(), 4);
    assert_eq!(
        txn.pair(NodeId(7), NodeId(3))
            .unwrap()
            .and_then(|p| p.last_drawn),
        Some(RoundNo(12))
    );
    txn.delete_pair(NodeId(9), NodeId(3)).unwrap();
    assert_eq!(
        txn.pairs_of(NodeId(3))
            .unwrap()
            .iter()
            .map(|p| (p.a.0, p.b.0))
            .collect::<Vec<_>>(),
        [(1, 3), (3, 7)]
    );
    assert_eq!(txn.pairs_of(NodeId(9)).unwrap(), [pair(1, 9, 0.5)]);
    txn.delete_pair(NodeId(50), NodeId(51)).unwrap();
    txn.commit().unwrap();
    assert_eq!(begin(store).count(Table::Pair).unwrap(), 3);
}

/// Section 5.8: sessions, turns with their actions, points and reports, and
/// rounds are read back by the keys the engine uses.
pub fn r5_8_turns_rounds_and_what_hangs_on_them_are_read_back(store: &dyn Store) {
    let turn = |number: u64, session: &str, open: bool| TurnRow {
        number: TurnNo(number),
        session: SessionId::from(session),
        open,
        ..TurnRow::default()
    };
    let mut txn = begin(store);
    txn.put_session(&SessionRow {
        id: SessionId::from("b"),
        ..SessionRow::default()
    })
    .unwrap();
    txn.put_session(&SessionRow {
        id: SessionId::from("a"),
        open_turn: Some(TurnNo(2)),
        ..SessionRow::default()
    })
    .unwrap();
    txn.put_turn(&turn(1, "a", false)).unwrap();
    txn.put_turn(&turn(2, "a", true)).unwrap();
    txn.put_turn(&turn(3, "b", true)).unwrap();
    for (index, name) in [(2_u32, "Edit"), (1, "Read"), (3, "Bash")] {
        txn.put_action(&ActionRecord {
            turn: TurnNo(2),
            index,
            name: name.into(),
            ..ActionRecord::default()
        })
        .unwrap();
    }
    txn.put_action(&ActionRecord {
        turn: TurnNo(3),
        index: 1,
        name: "Grep".into(),
        ..ActionRecord::default()
    })
    .unwrap();
    for (id, turn_no) in [(12_u64, 2_u64), (10, 2), (11, 3)] {
        txn.put_point(&PointRecord {
            id: PointId(id),
            turn: TurnNo(turn_no),
            ..PointRecord::default()
        })
        .unwrap();
    }
    let report = |total: i64| AttentionReport {
        total,
        ..AttentionReport::default()
    };
    txn.put_report(ReportOwner::Turn(TurnNo(2)), &report(100))
        .unwrap();
    txn.put_report(ReportOwner::Pass(PassId(2)), &report(7))
        .unwrap();
    txn.commit().unwrap();

    let mut txn = begin(store);
    assert_eq!(
        txn.sessions()
            .unwrap()
            .iter()
            .map(|s| s.id.0.clone())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert_eq!(
        txn.open_turns()
            .unwrap()
            .iter()
            .map(|t| t.number.0)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(
        txn.actions_of_turn(TurnNo(2))
            .unwrap()
            .iter()
            .map(|a| a.name.clone())
            .collect::<Vec<_>>(),
        ["Read", "Edit", "Bash"]
    );
    assert!(txn.actions_of_turn(TurnNo(1)).unwrap().is_empty());
    assert_eq!(
        txn.points_of_turn(TurnNo(2))
            .unwrap()
            .iter()
            .map(|p| p.id.0)
            .collect::<Vec<_>>(),
        [10, 12]
    );
    assert_eq!(
        txn.report(ReportOwner::Turn(TurnNo(2))).unwrap(),
        Some(report(100))
    );
    // A turn and a pass with the same number have different reports.
    assert_eq!(
        txn.report(ReportOwner::Pass(PassId(2))).unwrap(),
        Some(report(7))
    );
    assert_eq!(txn.report(ReportOwner::Turn(TurnNo(3))).unwrap(), None);

    // A later report replaces the earlier one; a point is confirmed shown;
    // a turn closes and is no longer among the open ones.
    txn.put_report(ReportOwner::Turn(TurnNo(2)), &report(250))
        .unwrap();
    txn.put_point(&PointRecord {
        id: PointId(10),
        turn: TurnNo(2),
        shown: true,
        ..PointRecord::default()
    })
    .unwrap();
    txn.put_turn(&turn(2, "a", false)).unwrap();
    assert_eq!(
        txn.report(ReportOwner::Turn(TurnNo(2))).unwrap(),
        Some(report(250))
    );
    assert_eq!(txn.point(PointId(10)).unwrap().map(|p| p.shown), Some(true));
    assert_eq!(txn.points_of_turn(TurnNo(2)).unwrap().len(), 2);
    assert_eq!(
        txn.open_turns()
            .unwrap()
            .iter()
            .map(|t| t.number.0)
            .collect::<Vec<_>>(),
        [3]
    );
    assert_eq!(txn.turn(TurnNo(2)).unwrap().map(|t| t.open), Some(false));

    // Rounds: found by number once they have one, and one record per number.
    let round = |id: u64, number: Option<u64>| RoundRow {
        id: RoundId(id),
        number: number.map(RoundNo),
        closed: number.is_some(),
        ..RoundRow::default()
    };
    txn.put_round(&round(1, None)).unwrap();
    txn.put_round(&round(2, None)).unwrap();
    assert_eq!(txn.round_by_number(RoundNo(1)).unwrap(), None);
    txn.put_round(&round(2, Some(1))).unwrap();
    assert_eq!(
        txn.round_by_number(RoundNo(1)).unwrap().map(|r| r.id),
        Some(RoundId(2))
    );
    let refused = txn.put_round(&round(1, Some(1)));
    assert!(
        matches!(refused, Err(StoreError::Constraint(_))),
        "{refused:?}"
    );
    txn.put_round(&round(1, Some(2))).unwrap();
    assert_eq!(
        txn.round_by_number(RoundNo(2)).unwrap().map(|r| r.id),
        Some(RoundId(1))
    );
    assert_eq!(txn.round(RoundId(1)).unwrap().map(|r| r.closed), Some(true));
    txn.commit().unwrap();
    assert_eq!(
        begin(store)
            .round_by_number(RoundNo(1))
            .unwrap()
            .map(|r| r.id),
        Some(RoundId(2))
    );
}

/// Section 5.8: a rest is one per element and session; the open idle pass is
/// found without knowing its id.
pub fn r5_8_rests_are_per_element_and_session_and_the_open_pass_is_found(store: &dyn Store) {
    let rest = |node: u64, session: &str, until: u64| RestRow {
        node: NodeId(node),
        session: SessionId::from(session),
        rest_until: until,
    };
    let a = SessionId::from("a");
    let ab = SessionId::from("ab");
    let mut txn = begin(store);
    txn.put_rest(&rest(5, "a", 8)).unwrap();
    txn.put_rest(&rest(3, "a", 6)).unwrap();
    txn.put_rest(&rest(5, "ab", 9)).unwrap();
    assert_eq!(
        txn.rests_of_session(&a).unwrap(),
        [rest(3, "a", 6), rest(5, "a", 8)]
    );
    assert_eq!(txn.rests_of_session(&ab).unwrap(), [rest(5, "ab", 9)]);
    assert_eq!(txn.rest(NodeId(5), &a).unwrap(), Some(rest(5, "a", 8)));
    assert_eq!(txn.rest(NodeId(3), &ab).unwrap(), None);
    // Given again: the one rest of that element and session is replaced.
    txn.put_rest(&rest(5, "a", 12)).unwrap();
    assert_eq!(txn.rests_of_session(&a).unwrap().len(), 2);
    assert_eq!(
        txn.rest(NodeId(5), &a).unwrap().map(|r| r.rest_until),
        Some(12)
    );
    txn.delete_rest(NodeId(5), &a).unwrap();
    txn.delete_rest(NodeId(99), &a).unwrap();
    assert_eq!(txn.rests_of_session(&a).unwrap(), [rest(3, "a", 6)]);
    assert_eq!(
        txn.rest(NodeId(5), &ab).unwrap(),
        Some(rest(5, "ab", 9)),
        "another session"
    );

    let pass = |id: u64, open: bool| PassRow {
        id: PassId(id),
        open,
        ..PassRow::default()
    };
    assert_eq!(txn.open_pass().unwrap(), None);
    txn.put_pass(&pass(1, false)).unwrap();
    txn.put_pass(&pass(2, true)).unwrap();
    assert_eq!(txn.open_pass().unwrap().map(|p| p.id), Some(PassId(2)));
    txn.put_pass(&pass(2, false)).unwrap();
    assert_eq!(txn.open_pass().unwrap(), None);
    assert_eq!(txn.pass(PassId(2)).unwrap(), Some(pass(2, false)));
    txn.commit().unwrap();
}

/// Section 21: occasion, exposure and command records are found by turn, by
/// pass and by element, in the order they were made; a provisional occasion
/// can be deleted.
pub fn r21_records_are_found_by_turn_pass_and_element(store: &dyn Store) {
    let mut txn = begin(store);
    txn.put_occasion(&occasion(3, 10, Some(1), None)).unwrap();
    txn.put_occasion(&occasion(1, 11, Some(1), None)).unwrap();
    txn.put_occasion(&occasion(2, 10, Some(2), None)).unwrap();
    txn.put_occasion(&occasion(4, 10, None, Some(1))).unwrap();
    txn.put_occasion(&occasion(5, 12, None, Some(1))).unwrap();
    let ids = |rows: Vec<OccasionRecord>| rows.iter().map(|o| o.id.0).collect::<Vec<_>>();
    assert_eq!(ids(txn.occasions_of_turn(TurnNo(1)).unwrap()), [1, 3]);
    assert_eq!(ids(txn.occasions_of_turn(TurnNo(2)).unwrap()), [2]);
    // Turn 1 and pass 1 are different places.
    assert_eq!(ids(txn.occasions_of_pass(PassId(1)).unwrap()), [4, 5]);
    assert_eq!(ids(txn.occasions_of_node(NodeId(10)).unwrap()), [2, 3, 4]);
    assert!(txn.occasions_of_node(NodeId(99)).unwrap().is_empty());

    // An occasion is updated in place: found once, with the new values.
    let mut answered = occasion(3, 10, Some(1), None);
    answered.released = true;
    answered.share = Some(0.3);
    txn.put_occasion(&answered).unwrap();
    assert_eq!(ids(txn.occasions_of_turn(TurnNo(1)).unwrap()), [1, 3]);
    assert_eq!(txn.occasion(OccasionId(3)).unwrap(), Some(answered));

    // A point never confirmed shown: its occasion is treated as never
    // opened.
    txn.delete_occasion(OccasionId(1)).unwrap();
    txn.delete_occasion(OccasionId(999)).unwrap();
    assert_eq!(ids(txn.occasions_of_turn(TurnNo(1)).unwrap()), [3]);
    assert!(txn.occasions_of_node(NodeId(11)).unwrap().is_empty());
    assert_eq!(txn.occasion(OccasionId(1)).unwrap(), None);

    let exposure = |id: u64, turn: Option<u64>| ExposureRecord {
        id: ExposureId(id),
        turn: turn.map(TurnNo),
        ..ExposureRecord::default()
    };
    txn.put_exposure(&exposure(2, Some(1))).unwrap();
    txn.put_exposure(&exposure(1, Some(1))).unwrap();
    txn.put_exposure(&exposure(3, None)).unwrap();
    assert_eq!(
        txn.exposures_of_turn(TurnNo(1))
            .unwrap()
            .iter()
            .map(|e| e.id.0)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(
        txn.count(Table::Exposure).unwrap(),
        3,
        "one with no turn is kept too"
    );

    let command = |id: u64, turn: Option<u64>, pass: Option<u64>| CommandRecord {
        id: CommandId(id),
        turn: turn.map(TurnNo),
        pass: pass.map(PassId),
        op: "look".into(),
        ..CommandRecord::default()
    };
    txn.put_command(&command(1, Some(1), None)).unwrap();
    txn.put_command(&command(2, Some(1), None)).unwrap();
    txn.put_command(&command(3, None, Some(1))).unwrap();
    txn.put_command(&command(4, Some(2), None)).unwrap();
    let ids = |rows: Vec<CommandRecord>| rows.iter().map(|c| c.id.0).collect::<Vec<_>>();
    assert_eq!(ids(txn.commands_of_turn(TurnNo(1)).unwrap()), [1, 2]);
    assert_eq!(ids(txn.commands_of_pass(PassId(1)).unwrap()), [3]);
    // A step that moved to an idle pass: the entry follows it.
    txn.put_command(&command(2, None, Some(1))).unwrap();
    assert_eq!(ids(txn.commands_of_turn(TurnNo(1)).unwrap()), [1]);
    assert_eq!(ids(txn.commands_of_pass(PassId(1)).unwrap()), [2, 3]);
    txn.commit().unwrap();

    let after = begin(store);
    assert_eq!(after.count(Table::Occasion).unwrap(), 4);
    assert_eq!(after.count(Table::Command).unwrap(), 4);
}

/// The store's own keys and values, and the one-row tables.
pub fn meta_and_the_one_row_tables_are_replaced_in_place(store: &dyn Store) {
    let mut txn = begin(store);
    assert_eq!(txn.store_wide().unwrap(), None);
    assert_eq!(txn.calibration().unwrap(), None);
    txn.put_store_wide(&StoreWide::default()).unwrap();
    let mut row = txn.store_wide().unwrap().unwrap();
    row.seq += 1;
    row.rating_window.push(mem_types::Rating::Better);
    txn.put_store_wide(&row).unwrap();
    assert_eq!(txn.store_wide().unwrap(), Some(row.clone()));
    assert_eq!(txn.count(Table::StoreWide).unwrap(), 1);
    txn.put_meta("a", "1").unwrap();
    txn.put_meta("a", "2").unwrap();
    txn.put_meta("b", "3").unwrap();
    assert_eq!(txn.meta("a").unwrap().as_deref(), Some("2"));
    txn.delete_meta("b").unwrap();
    txn.delete_meta("never").unwrap();
    assert_eq!(txn.meta("b").unwrap(), None);
    assert_eq!(txn.count(Table::Meta).unwrap(), 1);
    txn.commit().unwrap();
    assert_eq!(begin(store).store_wide().unwrap(), Some(row));
}

/// Rules 3 and 7 under load: eight writers at once, each raising `seq` and
/// writing a row of its own, running again whenever they lose a conflict.
/// Every acknowledged write is there afterwards and `seq` counts each once.
pub fn r22_1_7_many_writers_lose_no_acknowledged_write(store: &dyn Store) {
    const WRITERS: u64 = 8;
    const EACH: u64 = 40;
    let mut setup = begin(store);
    setup.put_store_wide(&StoreWide::default()).unwrap();
    setup.commit().unwrap();

    std::thread::scope(|scope| {
        for writer in 0..WRITERS {
            scope.spawn(move || {
                for i in 0..EACH {
                    run_until_committed(store, &|txn| {
                        let mut row = txn.store_wide()?.ok_or_else(|| {
                            StoreError::Corrupt("the store-wide row is gone".into())
                        })?;
                        row.seq += 1;
                        txn.put_store_wide(&row)?;
                        // The seq it was given names its own row.
                        txn.put_meta(&format!("seq-{}", row.seq), &format!("{writer}-{i}"))?;
                        txn.put_weight(&weight(writer + 1, i + 100, 1.0))
                    });
                }
            });
        }
    });

    let after = begin(store);
    assert_eq!(after.store_wide().unwrap().unwrap().seq, WRITERS * EACH);
    // Each seq from 1 to the last was taken by exactly one committed
    // operation: the result is that of applying them singly in seq order.
    assert_eq!(after.count(Table::Meta).unwrap(), WRITERS * EACH);
    for seq in 1..=WRITERS * EACH {
        assert!(
            after.meta(&format!("seq-{seq}")).unwrap().is_some(),
            "seq {seq}"
        );
    }
    assert_eq!(after.count(Table::Weight).unwrap(), WRITERS * EACH);
}

// ---------------------------------------------------------------------
// Checks for a backend that lets writers proceed together.
// ---------------------------------------------------------------------

/// Rule 3: two transactions that wrote the same row conflict. The second to
/// commit fails with `Conflict`, and none of its writes is kept: not the
/// row in dispute and not any other (rule 2: whole or not at all).
pub fn r22_1_3_two_transactions_that_wrote_the_same_row_conflict(store: &dyn Store) {
    let mut setup = begin(store);
    setup.put_weight(&weight(1, 0, 0.1)).unwrap();
    setup.commit().unwrap();

    let mut first = begin(store);
    let mut second = begin(store);
    first.put_weight(&weight(1, 0, 0.2)).unwrap();
    second.put_weight(&weight(1, 0, 0.3)).unwrap();
    second.put_meta("second", "also wrote this").unwrap();
    second.put_weight(&weight(2, 0, 0.5)).unwrap();
    first.commit().unwrap();
    assert_eq!(second.commit(), Err(StoreError::Conflict));

    let after = begin(store);
    assert_eq!(
        after.weight(NodeId(1), PRUNING_NODE).unwrap(),
        Some(weight(1, 0, 0.2))
    );
    assert_eq!(
        after.meta("second").unwrap(),
        None,
        "no part of the loser is kept"
    );
    assert_eq!(after.weight(NodeId(2), PRUNING_NODE).unwrap(), None);
    assert_eq!(after.weights_to(PRUNING_NODE).unwrap().len(), 1);
}

/// Rule 3: transactions that wrote different rows both commit.
pub fn r22_1_3_transactions_that_wrote_different_rows_both_commit(store: &dyn Store) {
    let mut first = begin(store);
    let mut second = begin(store);
    first.put_weight(&weight(1, 0, 0.1)).unwrap();
    first.put_occasion(&occasion(1, 1, Some(1), None)).unwrap();
    second.put_weight(&weight(2, 0, 0.2)).unwrap();
    second.put_occasion(&occasion(2, 2, Some(1), None)).unwrap();
    first.commit().unwrap();
    second.commit().unwrap();
    let after = begin(store);
    assert_eq!(after.weights_to(PRUNING_NODE).unwrap().len(), 2);
    assert_eq!(after.occasions_of_turn(TurnNo(1)).unwrap().len(), 2);
}

/// Rule 3: a transaction that only read does not conflict, and does not make
/// a writer conflict.
pub fn r22_1_3_a_reader_never_conflicts(store: &dyn Store) {
    let mut setup = begin(store);
    setup.put_meta("k", "old").unwrap();
    setup.commit().unwrap();
    let reader = begin(store);
    let mut writer = begin(store);
    assert_eq!(reader.meta("k").unwrap().as_deref(), Some("old"));
    writer.put_meta("k", "new").unwrap();
    writer.commit().unwrap();
    assert_eq!(reader.commit(), Ok(()));
}

/// Rule 3: an operation that lost a conflict, run again from fresh reads,
/// commits, and the result is that of the two applied one after the other.
pub fn r22_1_3_an_operation_run_again_from_fresh_reads_commits(store: &dyn Store) {
    let mut setup = begin(store);
    setup.put_weight(&weight(1, 1, 1.0)).unwrap();
    setup.commit().unwrap();
    // The operation: add 0.25 to the strength of element 1.
    let add = |txn: &mut dyn Txn| -> StoreResult<()> {
        let mut entry = txn
            .weight(NodeId(1), NodeId(1))?
            .ok_or_else(|| StoreError::Corrupt("the entry is gone".into()))?;
        entry.weight += 0.25;
        txn.put_weight(&entry)
    };

    let mut first = begin(store);
    let mut second = begin(store);
    add(first.as_mut()).unwrap();
    add(second.as_mut()).unwrap();
    first.commit().unwrap();
    assert_eq!(second.commit(), Err(StoreError::Conflict));
    // Run again: it reads 1.25, not the 1.0 it read the first time.
    let again = run_until_committed(store, &add);
    assert_eq!(again, 0, "nothing else is writing now");
    let after = begin(store);
    let entry = after.weight(NodeId(1), NodeId(1)).unwrap().unwrap();
    assert_eq!(entry.weight, 1.5);
}

/// Rule 7: any two operations that change what is learned write the
/// store-wide row, so they conflict even when every other row they wrote is
/// different, and they commit one after the other.
pub fn r22_1_7_two_operations_that_raise_seq_conflict(store: &dyn Store) {
    let mut setup = begin(store);
    setup.put_store_wide(&StoreWide::default()).unwrap();
    setup.commit().unwrap();
    let learn = |txn: &mut dyn Txn, element: u64| -> StoreResult<()> {
        let mut row = txn
            .store_wide()?
            .ok_or_else(|| StoreError::Corrupt("the store-wide row is gone".into()))?;
        row.seq += 1;
        txn.put_store_wide(&row)?;
        // Otherwise they touch different elements.
        txn.put_weight(&weight(element, element, row.seq as f64))
    };
    let mut first = begin(store);
    let mut second = begin(store);
    learn(first.as_mut(), 1).unwrap();
    learn(second.as_mut(), 2).unwrap();
    first.commit().unwrap();
    assert_eq!(second.commit(), Err(StoreError::Conflict));
    run_until_committed(store, &|txn| learn(txn, 2));

    let after = begin(store);
    assert_eq!(after.store_wide().unwrap().unwrap().seq, 2);
    // Each saw the seq left by the one before it: applied singly, in order.
    assert_eq!(
        after.weight(NodeId(1), NodeId(1)).unwrap().unwrap().weight,
        1.0
    );
    assert_eq!(
        after.weight(NodeId(2), NodeId(2)).unwrap().unwrap().weight,
        2.0
    );

    // An operation that does not change what is learned (a point, a
    // response, a report, a query) does not write that row, and runs
    // together with one that does.
    let mut learner = begin(store);
    let mut point = begin(store);
    learn(learner.as_mut(), 3).unwrap();
    let seq_read = point.store_wide().unwrap().unwrap().seq;
    point
        .put_command(&CommandRecord {
            id: CommandId(1),
            op: "point".into(),
            seq_read,
            ..CommandRecord::default()
        })
        .unwrap();
    learner.commit().unwrap();
    assert_eq!(point.commit(), Ok(()));
}

/// Rule 3: two transactions that each make the same trigger under a
/// different node cannot both commit: a trigger's type and pattern is one
/// node (section 5.4).
pub fn r22_1_3_two_transactions_cannot_both_make_the_same_trigger(store: &dyn Store) {
    let spec = TriggerSpec::Keyword("publish".into());
    let mut first = begin(store);
    let mut second = begin(store);
    first
        .put_trigger(&TriggerRow {
            node: NodeId(1),
            spec: spec.clone(),
        })
        .unwrap();
    second
        .put_trigger(&TriggerRow {
            node: NodeId(2),
            spec: spec.clone(),
        })
        .unwrap();
    first.commit().unwrap();
    assert_eq!(second.commit(), Err(StoreError::Conflict));
    let after = begin(store);
    assert_eq!(
        after.trigger_by_spec(&spec).unwrap().map(|t| t.node),
        Some(NodeId(1))
    );
    assert_eq!(after.count(Table::Trigger).unwrap(), 1);
}

fn scope_row(id: u64, name: &str) -> ScopeRow {
    ScopeRow {
        id: ScopeId(id),
        name: name.into(),
        about: "keeps the books".into(),
        about_vector: Some(vector("table", &[0.6, 0.8])),
        parents: vec![ScopeId(2)],
        members: Vec::new(),
        mode: ScopeMode::Weights,
        created: RoundNo(3),
        joined: vec![mem_types::JoinNote {
            from: "an older store".into(),
            elements: 4,
            triggers: 2,
            situations: 1,
            weights: 9,
            vectors: true,
        }],
    }
}

/// Section 31.1: a scope is found by its id and by its name, and no two
/// scopes have one name.
pub fn r31_1_a_scope_is_found_by_id_and_by_name_and_its_name_is_its_own(store: &dyn Store) {
    let mut txn = begin(store);
    assert!(txn.scopes().unwrap().is_empty());
    assert_eq!(
        txn.scope(ScopeId::ROOT).unwrap(),
        None,
        "the root is not stored"
    );
    let books = scope_row(7, "role/bookkeeper");
    let desk = ScopeRow {
        about_vector: None,
        parents: Vec::new(),
        ..scope_row(4, "role/desktop")
    };
    txn.put_scope(&books).unwrap();
    txn.put_scope(&desk).unwrap();
    assert_eq!(
        txn.put_scope(&scope_row(9, "role/desktop")).unwrap_err(),
        StoreError::Constraint("the scope name \"role/desktop\" is taken".into())
    );
    txn.commit().unwrap();

    let mut txn = begin(store);
    assert_eq!(txn.scopes().unwrap(), [desk.clone(), books.clone()]);
    assert_eq!(txn.scope(ScopeId(7)).unwrap(), Some(books.clone()));
    assert_eq!(txn.scope_by_name("role/desktop").unwrap(), Some(desk));
    assert_eq!(txn.scope_by_name("role/none").unwrap(), None);
    // A scope written again under another name leaves the old name free.
    let renamed = ScopeRow {
        name: "role/books".into(),
        ..books
    };
    txn.put_scope(&renamed).unwrap();
    assert_eq!(txn.scope_by_name("role/bookkeeper").unwrap(), None);
    assert_eq!(txn.scope_by_name("role/books").unwrap(), Some(renamed));
    assert_eq!(txn.count(Table::Scope).unwrap(), 2);
}

/// Section 31.4: the entries a scope holds for an element are kept bit for
/// bit, apart from those of every other scope and from the root's, and are
/// found by the node they point at without reading every row.
pub fn r31_4_each_scope_keeps_its_own_entries_and_they_are_found_by_target(store: &dyn Store) {
    let entry = |scope: u64, owner: u64, target: u64, weight: f64| LayerEntry {
        scope: ScopeId(scope),
        owner: NodeId(owner),
        target: NodeId(target),
        weight,
    };
    let mut txn = begin(store);
    txn.put_weight(&weight(3, 0, 0.5)).unwrap();
    let put = [
        entry(7, 3, 9, -0.25),
        entry(7, 3, 0, 0.1 + 0.2),
        entry(4, 3, 9, 1.0e-300),
        entry(7, 5, 9, 2.0),
        entry(4, 6, 8, 0.75),
    ];
    for row in &put {
        txn.put_layer(row).unwrap();
    }
    txn.commit().unwrap();

    let mut txn = begin(store);
    assert_eq!(
        txn.layer(ScopeId(7), NodeId(3), NodeId(0))
            .unwrap()
            .map(f64::to_bits),
        Some((0.1_f64 + 0.2).to_bits())
    );
    assert_eq!(txn.layer(ScopeId(4), NodeId(3), NodeId(0)).unwrap(), None);
    assert_eq!(
        txn.layer(ScopeId(7), NodeId(3), NodeId(u64::MAX)).unwrap(),
        None
    );
    assert_eq!(
        txn.layer_row(ScopeId(7), NodeId(3)).unwrap(),
        [entry(7, 3, 0, 0.1 + 0.2), entry(7, 3, 9, -0.25)]
    );
    assert_eq!(
        txn.layers_of(NodeId(3)).unwrap(),
        [
            entry(4, 3, 9, 1.0e-300),
            entry(7, 3, 0, 0.1 + 0.2),
            entry(7, 3, 9, -0.25)
        ]
    );
    assert_eq!(
        txn.layers_to(NodeId(9)).unwrap(),
        [
            entry(4, 3, 9, 1.0e-300),
            entry(7, 3, 9, -0.25),
            entry(7, 5, 9, 2.0)
        ]
    );
    assert!(txn.layers_to(NodeId(77)).unwrap().is_empty());
    // The root's own entry is another row, untouched.
    assert_eq!(
        txn.weight(NodeId(3), NodeId(0)).unwrap(),
        Some(weight(3, 0, 0.5))
    );
    assert_eq!(txn.weights_to(NodeId(9)).unwrap(), []);

    // The same key replaces; deleting an element's entries leaves the rest.
    txn.put_layer(&entry(7, 3, 9, 0.5)).unwrap();
    assert_eq!(
        txn.layer(ScopeId(7), NodeId(3), NodeId(9)).unwrap(),
        Some(0.5)
    );
    assert_eq!(txn.count(Table::Layer).unwrap(), 5);
    txn.delete_layers_of(NodeId(3)).unwrap();
    assert!(txn.layers_of(NodeId(3)).unwrap().is_empty());
    assert_eq!(txn.layers_to(NodeId(9)).unwrap(), [entry(7, 5, 9, 2.0)]);
    assert_eq!(txn.count(Table::Layer).unwrap(), 2);
    assert_eq!(
        txn.weight(NodeId(3), NodeId(0)).unwrap(),
        Some(weight(3, 0, 0.5))
    );
    txn.delete_layers_of(NodeId(u64::MAX)).unwrap();
}

/// Section 31.4: a scope keeps one record for an element, and a seat one
/// row of its own values.
pub fn r31_4_a_record_is_kept_per_scope_and_element_and_a_seat_has_its_own_values(
    store: &dyn Store,
) {
    let record = |scope: u64, node: u64, unanswered: u64| RecordRow {
        scope: ScopeId(scope),
        node: NodeId(node),
        view: ViewFields {
            unanswered,
            ..ViewFields::default()
        },
        accounts: [(
            ScopeId::ROOT,
            Account {
                put: -0.125,
                settle_base: 0.5,
                averages: [(NodeId(node), MovingAverage::default())].into(),
            },
        )]
        .into(),
    };
    let mut txn = begin(store);
    for row in [record(7, 3, 1), record(4, 3, 2), record(7, 5, 3)] {
        txn.put_record(&row).unwrap();
    }
    let wide = |seat: u64, s_count: u64| ViewWide {
        seat: ScopeId(seat),
        s_mean: 0.5,
        s_count,
        ..ViewWide::default()
    };
    txn.put_view_wide(&wide(7, 1)).unwrap();
    txn.put_view_wide(&wide(4, 2)).unwrap();
    txn.commit().unwrap();

    let mut txn = begin(store);
    assert_eq!(
        txn.record(ScopeId(7), NodeId(3)).unwrap(),
        Some(record(7, 3, 1))
    );
    assert_eq!(txn.record(ScopeId(9), NodeId(3)).unwrap(), None);
    assert_eq!(
        txn.records_of(NodeId(3)).unwrap(),
        [record(4, 3, 2), record(7, 3, 1)]
    );
    txn.put_record(&record(7, 3, 8)).unwrap();
    assert_eq!(
        txn.record(ScopeId(7), NodeId(3)).unwrap(),
        Some(record(7, 3, 8))
    );
    assert_eq!(txn.count(Table::Record).unwrap(), 3);
    txn.delete_records_of(NodeId(3)).unwrap();
    assert!(txn.records_of(NodeId(3)).unwrap().is_empty());
    assert_eq!(txn.records_of(NodeId(5)).unwrap(), [record(7, 5, 3)]);

    assert_eq!(txn.view_wide(ScopeId(4)).unwrap(), Some(wide(4, 2)));
    assert_eq!(txn.view_wide(ScopeId::ROOT).unwrap(), None);
    assert_eq!(txn.view_wides().unwrap(), [wide(4, 2), wide(7, 1)]);
    txn.put_view_wide(&wide(4, 9)).unwrap();
    assert_eq!(txn.view_wides().unwrap(), [wide(4, 9), wide(7, 1)]);
    // A backend stores what the root holds and knows no view.
    assert!(txn.view().is_none());
    assert!(txn.unviewed().view().is_none());
    assert_eq!(txn.unviewed_mut().count(Table::ViewWide).unwrap(), 2);
}

/// Section 31.2: a session keeps its seat and its stack.
pub fn r31_2_a_session_keeps_its_seat_and_its_stack(store: &dyn Store) {
    let seated = SessionRow {
        id: SessionId::from("seated"),
        seat: ScopeId(7),
        stack: vec![
            StackEntry {
                scope: ScopeId(7),
                mode: None,
            },
            StackEntry {
                scope: ScopeId(4),
                mode: Some(ScopeMode::Read),
            },
        ],
        ..SessionRow::default()
    };
    let plain = SessionRow {
        id: SessionId::from("plain"),
        ..SessionRow::default()
    };
    let mut txn = begin(store);
    txn.put_session(&seated).unwrap();
    txn.put_session(&plain).unwrap();
    txn.commit().unwrap();
    let txn = begin(store);
    assert_eq!(txn.session(&seated.id).unwrap(), Some(seated));
    assert_eq!(txn.session(&plain.id).unwrap(), Some(plain));
}

/// Runs every check of [`conformance`](crate::conformance) that holds for
/// any backend, one test each. `$make` is an expression that gives a new,
/// empty store implementing `mem_types::Store`.
#[macro_export]
macro_rules! conformance_tests {
    ($make:expr) => {
        $crate::conformance_tests!(@each $make;
            r22_1_2_writes_are_invisible_until_commit,
            r22_1_2_roll_back_discards_every_write,
            r22_1_2_a_dropped_transaction_discards_every_write,
            r22_1_3_a_transaction_reads_the_picture_it_began_with,
            r22_1_4_a_request_is_remembered_with_its_effect_or_not_at_all,
            r22_1_11_rows_are_found_by_target_node,
            r5_3_a_weight_is_kept_bit_for_bit,
            r4_2_ids_rise_and_are_never_given_twice,
            every_table_keeps_what_was_put,
            scan_pages_through_a_table_in_key_order,
            r5_1_a_node_has_the_kind_of_the_row_that_holds_it,
            elements_are_read_by_version_by_node_and_in_pages,
            r5_4_a_trigger_is_found_by_type_and_pattern_and_is_one_node,
            documents_and_chunks_follow_an_index_and_a_re_index,
            r6_4_the_word_index_maps_words_to_holders_and_back,
            r5_9_a_pair_is_one_row_either_way_round,
            r5_8_turns_rounds_and_what_hangs_on_them_are_read_back,
            r5_8_rests_are_per_element_and_session_and_the_open_pass_is_found,
            r21_records_are_found_by_turn_pass_and_element,
            meta_and_the_one_row_tables_are_replaced_in_place,
            r31_1_a_scope_is_found_by_id_and_by_name_and_its_name_is_its_own,
            r31_4_each_scope_keeps_its_own_entries_and_they_are_found_by_target,
            r31_4_a_record_is_kept_per_scope_and_element_and_a_seat_has_its_own_values,
            r31_2_a_session_keeps_its_seat_and_its_stack,
            r22_1_7_many_writers_lose_no_acknowledged_write,
        );
    };
    (@each $make:expr; $($name:ident),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                let store = $make;
                $crate::conformance::$name(&store);
            }
        )*
    };
}

/// Runs the checks of [`conformance`](crate::conformance) that hold only for
/// a backend that lets writers proceed together and finds conflicts at
/// commit (section 22.1, rule 3), one test each. Each of them holds two
/// writing transactions open at once on one thread, which a backend that
/// takes writers one at a time cannot do.
#[macro_export]
macro_rules! conflict_tests {
    ($make:expr) => {
        $crate::conformance_tests!(@each $make;
            r22_1_3_two_transactions_that_wrote_the_same_row_conflict,
            r22_1_3_transactions_that_wrote_different_rows_both_commit,
            r22_1_3_a_reader_never_conflicts,
            r22_1_3_an_operation_run_again_from_fresh_reads_commits,
            r22_1_7_two_operations_that_raise_seq_conflict,
            r22_1_3_two_transactions_cannot_both_make_the_same_trigger,
        );
    };
}
