// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! What the unit tests of this crate share: a store in memory with its
//! starting rows, a meaning component whose vectors a test sets by hand, and
//! word rules small enough to check by eye.

use crate::records::Origin;
use crate::transaction::{self, IdPool};
use crate::triggers::TriggerInput;
use crate::versions::{self, WriteInput, WriteOutcome};
use crate::{Env, rows};
use mem_store_mem::MemStore;
use mem_types::{
    Calibration, ComponentId, Config, ElementKind, ElementNode, ElementVersion, EmbedUse,
    MeaningComponent, MeaningFailure, MeaningVector, MemResult, NodeId, OccasionRecord, Store,
    TriggerType, TurnNo, Txn, WeightEntry, WordRules,
};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// The id of the test component.
pub(crate) const COMPONENT: &str = "test-table";

/// A meaning component whose vector for each text is set by the test. A
/// text it was not given has no vector. Nearness is the cosine itself
/// (the calibration of [`World`] has `c0 = 0` and `c1 = 1`).
pub(crate) struct TableMeaning {
    id: Option<ComponentId>,
    table: Mutex<BTreeMap<String, Vec<f32>>>,
    fail: AtomicBool,
}

impl TableMeaning {
    pub(crate) fn new() -> Self {
        TableMeaning {
            id: Some(ComponentId::from(COMPONENT)),
            table: Mutex::new(BTreeMap::new()),
            fail: AtomicBool::new(false),
        }
    }

    /// The form "none": no vectors.
    pub(crate) fn none() -> Self {
        TableMeaning {
            id: None,
            ..TableMeaning::new()
        }
    }

    /// A component with another id, as after a replacement.
    pub(crate) fn with_id(id: &str) -> Self {
        TableMeaning {
            id: Some(ComponentId::from(id)),
            ..TableMeaning::new()
        }
    }

    /// Sets the vector of a text. It is scaled to length 1.
    pub(crate) fn set(&self, text: &str, values: &[f32]) {
        let length = values
            .iter()
            .map(|v| f64::from(*v) * f64::from(*v))
            .sum::<f64>()
            .sqrt();
        let unit = values
            .iter()
            .map(|v| (f64::from(*v) / length) as f32)
            .collect();
        self.table
            .lock()
            .expect("the test table")
            .insert(text.to_owned(), unit);
    }

    /// Makes every later call fail, or succeed again.
    pub(crate) fn fail(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
    }

    /// The vector of a text as the component would give it.
    pub(crate) fn vector(&self, text: &str) -> Option<MeaningVector> {
        let by = self.id.clone()?;
        let values = self
            .table
            .lock()
            .expect("the test table")
            .get(text)?
            .clone();
        Some(MeaningVector { by, values })
    }
}

impl MeaningComponent for TableMeaning {
    fn id(&self) -> Option<ComponentId> {
        self.id.clone()
    }

    fn dimensions(&self) -> usize {
        if self.id.is_some() { 3 } else { 0 }
    }

    fn embed(
        &self,
        texts: &[&str],
        _used_for: EmbedUse,
    ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(MeaningFailure {
                message: "the test server is down".to_owned(),
            });
        }
        Ok(texts.iter().map(|text| self.vector(text)).collect())
    }
}

/// A unit vector in the plane at a given cosine to `[1, 0, 0]`.
pub(crate) fn at_cos(cos: f32) -> [f32; 3] {
    [cos, (1.0 - cos * cos).max(0.0).sqrt(), 0.0]
}

/// Word rules in the manner of section 6.4, with a short stop list.
pub(crate) struct TestWords;

const STOP: [&str; 12] = [
    "the", "a", "an", "to", "of", "and", "is", "with", "no", "by", "then", "in",
];

impl WordRules for TestWords {
    fn words(&self, text: &str) -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|word| !word.is_empty() && !STOP.contains(word))
            .map(str::to_owned)
            .collect()
    }

    fn identifying_words(&self, text: &str) -> Vec<String> {
        let mut found = Vec::new();
        for run in text.split_whitespace() {
            let backticked = run.len() > 2 && run.starts_with('`') && run.ends_with('`');
            let run = run.trim_matches(|c: char| !(c.is_alphanumeric() || c == '_'));
            let count = run.chars().count();
            if count < 3 || STOP.contains(&run.to_lowercase().as_str()) {
                continue;
            }
            let chars: Vec<char> = run.chars().collect();
            let inner = chars[1..count - 1]
                .iter()
                .any(|c| matches!(c, '_' | '-' | '.' | '/' | '\\' | ':' | '@' | '#'));
            let camel = chars
                .windows(2)
                .any(|pair| pair[0].is_lowercase() && pair[1].is_uppercase());
            let letter = chars.iter().any(|c| c.is_alphabetic());
            let digit = chars.iter().any(|c| c.is_ascii_digit());
            let all_caps = letter && chars.iter().all(|c| c.is_uppercase());
            let digits = chars.iter().all(|c| c.is_ascii_digit());
            if inner || camel || (letter && digit) || all_caps || digits || backticked {
                found.push(run.to_lowercase());
            }
        }
        found
    }
}

/// A store in memory with its starting rows, the default chosen values, a
/// hand-set meaning component and the test word rules.
pub(crate) struct World {
    pub(crate) store: MemStore,
    pub(crate) config: Config,
    pub(crate) meaning: TableMeaning,
    pub(crate) words: TestWords,
}

impl World {
    /// A new store whose component is the test table, calibrated so that
    /// nearness is the cosine.
    pub(crate) fn new() -> Self {
        let world = World {
            store: MemStore::new(),
            config: Config::default(),
            meaning: TableMeaning::new(),
            words: TestWords,
        };
        let mut txn = world.begin();
        rows::init_store(
            txn.as_mut(),
            &world.config,
            Some(ComponentId::from(COMPONENT)),
        )
        .expect("the starting row");
        txn.put_calibration(&Calibration {
            component: ComponentId::from(COMPONENT),
            c0: 0.0,
            c1: 1.0,
            ..Calibration::default()
        })
        .expect("the calibration");
        txn.commit().expect("the first commit");
        world
    }

    /// A new store that runs with no meaning component.
    pub(crate) fn without_meaning() -> Self {
        let world = World {
            store: MemStore::new(),
            config: Config::default(),
            meaning: TableMeaning::none(),
            words: TestWords,
        };
        let mut txn = world.begin();
        rows::init_store(txn.as_mut(), &world.config, None).expect("the starting row");
        txn.commit().expect("the first commit");
        world
    }

    pub(crate) fn env(&self) -> Env<'_> {
        Env {
            config: &self.config,
            meaning: &self.meaning,
            words: &self.words,
            windows_paths: false,
        }
    }

    pub(crate) fn ids(&self) -> IdPool<'_> {
        IdPool::new(&self.store)
    }

    pub(crate) fn begin(&self) -> Box<dyn Txn + '_> {
        self.store.begin().expect("a transaction")
    }

    /// Sets `rounds_closed`, so that `now` is one more.
    pub(crate) fn set_rounds_closed(&self, rounds: u64) {
        let mut txn = self.begin();
        let mut wide = rows::store_wide(txn.as_ref(), &self.config).expect("the store-wide row");
        wide.rounds_closed = rounds;
        txn.put_store_wide(&wide).expect("the store-wide row");
        txn.commit().expect("commit");
    }
}

/// The words of a context that the tests give a vector to, so that a turn
/// has a context vector: four words that are not on the stop list.
pub(crate) const INPUT: &str = "publish batch seven today";

impl World {
    /// Writes an element with no session: no occasion is opened.
    pub(crate) fn write(&self, input: WriteInput) -> WriteOutcome {
        let env = self.env();
        let prepared = versions::prepare_write(&env, input).expect("a write that passes");
        let mut ids = self.ids();
        transaction::run(&self.store, &self.config, &mut ids, |txn, ids| {
            versions::apply_write(txn, &env, ids, &prepared, &Origin::default())
        })
        .expect("the write")
    }

    /// Writes a fact with this gist.
    pub(crate) fn fact(&self, gist: &str) -> WriteOutcome {
        self.write(WriteInput {
            gist: gist.to_owned(),
            ..WriteInput::default()
        })
    }

    /// Writes an element of a kind with triggers.
    pub(crate) fn element(
        &self,
        kind: ElementKind,
        gist: &str,
        triggers: &[(TriggerType, &str)],
    ) -> WriteOutcome {
        let procedure_like = kind.is_procedure_like();
        self.write(WriteInput {
            kind,
            gist: gist.to_owned(),
            do_: procedure_like.then(|| format!("do {gist}")),
            why: procedure_like.then(|| format!("why {gist}")),
            triggers: triggers
                .iter()
                .map(|(kind, pattern)| TriggerInput {
                    kind: *kind,
                    pattern: (*pattern).to_owned(),
                })
                .collect(),
            ..WriteInput::default()
        })
    }

    /// The node row of an element.
    pub(crate) fn node(&self, node: NodeId) -> ElementNode {
        let txn = self.begin();
        txn.element_node(node)
            .expect("the node")
            .expect("a stored element")
    }

    /// The current version of an element.
    pub(crate) fn version(&self, node: NodeId) -> ElementVersion {
        let txn = self.begin();
        let row = txn
            .element_node(node)
            .expect("the node")
            .expect("a stored element");
        rows::current_version(txn.as_ref(), &row).expect("the current version")
    }

    /// Changes the node row of an element.
    pub(crate) fn update_node(&self, node: NodeId, change: impl FnOnce(&mut ElementNode)) {
        let mut row = self.node(node);
        change(&mut row);
        let mut txn = self.begin();
        txn.put_element_node(&row).expect("the node");
        txn.commit().expect("commit");
    }

    /// Sets one weight of a row, as the close of a round will.
    pub(crate) fn set_weight(&self, owner: NodeId, target: NodeId, weight: f64) {
        let mut txn = self.begin();
        let mut entry = txn
            .weight(owner, target)
            .expect("the entry")
            .unwrap_or(WeightEntry {
                owner,
                target,
                ..WeightEntry::default()
            });
        entry.weight = weight;
        txn.put_weight(&entry).expect("the entry");
        txn.commit().expect("commit");
    }

    /// One weight of a row; 0 where there is no entry.
    pub(crate) fn weight(&self, owner: NodeId, target: NodeId) -> f64 {
        let txn = self.begin();
        rows::weight_of(txn.as_ref(), owner, target).expect("the entry")
    }

    /// The occasions of a turn.
    pub(crate) fn occasions(&self, turn: TurnNo) -> Vec<OccasionRecord> {
        let txn = self.begin();
        txn.occasions_of_turn(turn).expect("the occasions")
    }

    /// Makes every element written so far old enough not to be recent.
    pub(crate) fn age(&self) {
        let closed = {
            let txn = self.begin();
            rows::store_wide(txn.as_ref(), &self.config)
                .expect("the store-wide row")
                .rounds_closed
        };
        self.set_rounds_closed(closed + self.config.recent + 10);
    }

    /// Runs a piece of work in one committed transaction.
    pub(crate) fn run<T>(
        &self,
        work: impl FnMut(&mut dyn Txn, &mut IdPool<'_>) -> MemResult<T>,
    ) -> MemResult<T> {
        let mut ids = self.ids();
        transaction::run(&self.store, &self.config, &mut ids, work)
    }
}
