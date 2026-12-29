// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Every statement the store runs, as text (SPEC.md section 22.2: "the
//! schema, the queries and the export are then the same on both").
//!
//! The text is built once, from the layout in [`crate::schema`], so a
//! statement cannot name a column the table does not have or bind its values
//! in another order than the coding of rows writes them. Values are never
//! part of the text: every one is a parameter (`?1`, `?2`, …).
//!
//! Nothing here names an engine. The statements keep to what both engines of
//! section 22.2 run: plain `SELECT`, `DELETE`, and `INSERT … ON CONFLICT`.

use crate::schema::{self, INFO_TABLE, TableDef};
use mem_types::Table;
use std::sync::LazyLock;

/// The statements every table has.
pub(crate) struct TableSql {
    /// Writes a whole row, replacing the row with the same key. Its
    /// parameters are the table's columns in order.
    pub put: String,
    /// The row with a key. Its parameters are the key's columns in order.
    pub get: String,
    /// Deletes the row with a key.
    pub delete: String,
    /// `?1` rows in key order, after the first `?2`.
    pub scan: String,
    /// Every row in key order.
    pub all: String,
    /// How many rows there are.
    pub count: String,
    /// `?2` rows in key order whose first key column is above `?1`.
    pub after: String,
    /// The greatest value of the first key column.
    pub max_key: String,
}

fn column_list(def: &TableDef) -> String {
    let names: Vec<&str> = def.columns.iter().map(|c| c.name).collect();
    names.join(", ")
}

/// `SELECT <every column> FROM <table> <rest>`.
fn select(table: Table, rest: &str) -> String {
    let def = schema::def(table);
    format!("SELECT {} FROM {} {rest}", column_list(def), def.name)
}

fn build(def: &TableDef) -> TableSql {
    let name = def.name;
    let columns = column_list(def);
    let marks: Vec<String> = (1..=def.columns.len()).map(|n| format!("?{n}")).collect();
    let key = def.key.join(", ");
    let updates: Vec<String> = def
        .columns
        .iter()
        .filter(|c| !def.key.contains(&c.name))
        .map(|c| format!("{0} = excluded.{0}", c.name))
        .collect();
    let on_conflict = if updates.is_empty() {
        "DO NOTHING".to_owned()
    } else {
        format!("DO UPDATE SET {}", updates.join(", "))
    };
    let by_key: Vec<String> = def
        .key
        .iter()
        .enumerate()
        .map(|(n, column)| format!("{column} = ?{}", n + 1))
        .collect();
    let by_key = by_key.join(" AND ");
    let first = def.key[0];
    TableSql {
        put: format!(
            "INSERT INTO {name} ({columns}) VALUES ({}) ON CONFLICT ({key}) {on_conflict}",
            marks.join(", ")
        ),
        get: format!("SELECT {columns} FROM {name} WHERE {by_key}"),
        delete: format!("DELETE FROM {name} WHERE {by_key}"),
        scan: format!("SELECT {columns} FROM {name} ORDER BY {key} LIMIT ?1 OFFSET ?2"),
        all: format!("SELECT {columns} FROM {name} ORDER BY {key}"),
        count: format!("SELECT COUNT(*) FROM {name}"),
        after: format!("SELECT {columns} FROM {name} WHERE {first} > ?1 ORDER BY {first} LIMIT ?2"),
        max_key: format!("SELECT MAX({first}) FROM {name}"),
    }
}

static TABLE_SQL: LazyLock<Vec<TableSql>> =
    LazyLock::new(|| schema::TABLES.iter().map(build).collect());

/// The statements of one table.
pub(crate) fn of(table: Table) -> &'static TableSql {
    &TABLE_SQL[schema::position(table)]
}

/// The statements that find rows by something other than their whole key,
/// and the statements on the store's own table.
pub(crate) struct Lookups {
    /// A value of the store's own table, by name.
    pub info_get: String,
    /// Writes a value of the store's own table.
    pub info_put: String,
    /// How many tables and indexes the database has.
    pub schema_objects: String,
    /// Whether the database has an object of type `?1` named `?2`.
    pub schema_has_table: String,
    /// Whether a node is an element.
    pub node_is_element: String,
    /// Whether a node is a trigger.
    pub node_is_trigger: String,
    /// Whether a node is a situation.
    pub node_is_situation: String,
    /// The versions of an element, by id.
    pub versions_of_node: String,
    /// The row of an element, by target.
    pub weights_row: String,
    /// The entries that point at a node, by owner (section 22.1, rule 11).
    pub weights_to: String,
    /// Deletes the row of an element.
    pub delete_weights_row: String,
    /// The trigger with a type, form and pattern.
    pub trigger_by_spec: String,
    /// The triggers of one type, by node.
    pub triggers_of_type: String,
    /// The document with a path.
    pub document_by_path: String,
    /// The chunks of a document, in document order.
    pub chunks_of_document: String,
    /// The index rows of a holder, by kind and word.
    pub words_of_holder: String,
    /// The holders of a word of one kind, in order.
    pub holders_of_word: String,
    /// Deletes the index rows of a holder.
    pub delete_words_of_holder: String,
    /// The pairs a node is the higher node of, by the lower.
    pub pairs_below: String,
    /// The pairs a node is the lower node of, by the higher.
    pub pairs_above: String,
    /// The turns whose `open` is `?1`, by number.
    pub turns_by_open: String,
    /// The actions of a turn, in order.
    pub actions_of_turn: String,
    /// The points of a turn, by id.
    pub points_of_turn: String,
    /// The round with a number.
    pub round_by_number: String,
    /// The rests a session gave, by node.
    pub rests_of_session: String,
    /// The first `?2` passes whose `open` is `?1`, by id.
    pub pass_by_open: String,
    /// The occasions of a turn, by id.
    pub occasions_of_turn: String,
    /// The occasions of a pass, by id.
    pub occasions_of_pass: String,
    /// The occasions of an element, by id.
    pub occasions_of_node: String,
    /// The exposure records of a turn, by id.
    pub exposures_of_turn: String,
    /// The command-log entries of a turn, by id.
    pub commands_of_turn: String,
    /// The command-log entries of a pass, by id.
    pub commands_of_pass: String,
    /// The scope with a name.
    pub scope_by_name: String,
    /// The entries one scope holds for an element, by target.
    pub layer_row: String,
    /// The entries every scope holds for an element, by scope and target.
    pub layers_of: String,
    /// The entries of every scope that point at a node, by scope and
    /// owner.
    pub layers_to: String,
    /// Deletes every entry every scope holds for an element.
    pub delete_layers_of: String,
    /// The records of an element, by scope.
    pub records_of: String,
    /// Deletes every record of an element.
    pub delete_records_of: String,
}

static LOOKUPS: LazyLock<Lookups> = LazyLock::new(|| {
    let name = |table| schema::def(table).name;
    Lookups {
        info_get: format!("SELECT value FROM {INFO_TABLE} WHERE name = ?1"),
        info_put: format!(
            "INSERT INTO {INFO_TABLE} (name, value) VALUES (?1, ?2) \
             ON CONFLICT (name) DO UPDATE SET value = excluded.value"
        ),
        schema_objects: "SELECT COUNT(*) FROM sqlite_master".to_owned(),
        schema_has_table: "SELECT COUNT(*) FROM sqlite_master WHERE type = ?1 AND name = ?2"
            .to_owned(),
        node_is_element: format!(
            "SELECT node FROM {} WHERE node = ?1",
            name(Table::ElementNode)
        ),
        node_is_trigger: format!("SELECT node FROM {} WHERE node = ?1", name(Table::Trigger)),
        node_is_situation: format!("SELECT id FROM {} WHERE id = ?1", name(Table::Situation)),
        versions_of_node: select(Table::ElementVersion, "WHERE node = ?1 ORDER BY id"),
        weights_row: select(Table::Weight, "WHERE owner = ?1 ORDER BY target"),
        weights_to: select(Table::Weight, "WHERE target = ?1 ORDER BY owner"),
        delete_weights_row: format!("DELETE FROM {} WHERE owner = ?1", name(Table::Weight)),
        trigger_by_spec: select(
            Table::Trigger,
            "WHERE trigger_type = ?1 AND form = ?2 AND pattern = ?3",
        ),
        triggers_of_type: select(Table::Trigger, "WHERE trigger_type = ?1 ORDER BY node"),
        document_by_path: select(Table::Document, "WHERE path = ?1"),
        chunks_of_document: select(Table::Chunk, "WHERE doc = ?1 ORDER BY number, id"),
        words_of_holder: select(
            Table::Word,
            "WHERE holder_kind = ?1 AND holder_id = ?2 ORDER BY kind, word",
        ),
        holders_of_word: select(
            Table::Word,
            "WHERE kind = ?1 AND word = ?2 ORDER BY holder_kind, holder_id",
        ),
        delete_words_of_holder: format!(
            "DELETE FROM {} WHERE holder_kind = ?1 AND holder_id = ?2",
            name(Table::Word)
        ),
        pairs_below: select(Table::Pair, "WHERE b = ?1 AND a < ?1 ORDER BY a"),
        pairs_above: select(Table::Pair, "WHERE a = ?1 ORDER BY b"),
        turns_by_open: select(Table::Turn, "WHERE open = ?1 ORDER BY number"),
        actions_of_turn: select(Table::Action, "WHERE turn = ?1 ORDER BY idx"),
        points_of_turn: select(Table::Point, "WHERE turn = ?1 ORDER BY id"),
        round_by_number: select(Table::Round, "WHERE number = ?1"),
        rests_of_session: select(Table::Rest, "WHERE session = ?1 ORDER BY node"),
        pass_by_open: select(Table::Pass, "WHERE open = ?1 ORDER BY id LIMIT ?2"),
        occasions_of_turn: select(Table::Occasion, "WHERE turn = ?1 ORDER BY id"),
        occasions_of_pass: select(Table::Occasion, "WHERE pass = ?1 ORDER BY id"),
        occasions_of_node: select(Table::Occasion, "WHERE node = ?1 ORDER BY id"),
        exposures_of_turn: select(Table::Exposure, "WHERE turn = ?1 ORDER BY id"),
        commands_of_turn: select(Table::Command, "WHERE turn = ?1 ORDER BY id"),
        commands_of_pass: select(Table::Command, "WHERE pass = ?1 ORDER BY id"),
        scope_by_name: select(Table::Scope, "WHERE name = ?1"),
        layer_row: select(
            Table::Layer,
            "WHERE owner = ?1 AND scope = ?2 ORDER BY target",
        ),
        layers_of: select(Table::Layer, "WHERE owner = ?1 ORDER BY scope, target"),
        layers_to: select(Table::Layer, "WHERE target = ?1 ORDER BY scope, owner"),
        delete_layers_of: format!("DELETE FROM {} WHERE owner = ?1", name(Table::Layer)),
        records_of: select(Table::Record, "WHERE node = ?1 ORDER BY scope"),
        delete_records_of: format!("DELETE FROM {} WHERE node = ?1", name(Table::Record)),
    }
});

/// The lookup statements.
pub(crate) fn lookups() -> &'static Lookups {
    &LOOKUPS
}

/// The statements that must find their rows from a key or an index and
/// never by reading a whole table: every read and deletion by key, every
/// page, every lookup. For the tests of an engine.
#[cfg(test)]
pub(crate) fn keyed_statements() -> Vec<&'static str> {
    let mut all = Vec::new();
    for table in Table::ALL {
        let sql = of(table);
        all.extend([sql.get.as_str(), sql.delete.as_str(), sql.after.as_str()]);
    }
    let l = lookups();
    all.extend(
        [
            &l.info_get,
            &l.node_is_element,
            &l.node_is_trigger,
            &l.node_is_situation,
            &l.versions_of_node,
            &l.weights_row,
            &l.weights_to,
            &l.delete_weights_row,
            &l.trigger_by_spec,
            &l.triggers_of_type,
            &l.document_by_path,
            &l.chunks_of_document,
            &l.words_of_holder,
            &l.holders_of_word,
            &l.delete_words_of_holder,
            &l.pairs_below,
            &l.pairs_above,
            &l.turns_by_open,
            &l.actions_of_turn,
            &l.points_of_turn,
            &l.round_by_number,
            &l.rests_of_session,
            &l.pass_by_open,
            &l.occasions_of_turn,
            &l.occasions_of_pass,
            &l.occasions_of_node,
            &l.exposures_of_turn,
            &l.commands_of_turn,
            &l.commands_of_pass,
            &l.scope_by_name,
            &l.layer_row,
            &l.layers_of,
            &l.layers_to,
            &l.delete_layers_of,
            &l.records_of,
            &l.delete_records_of,
        ]
        .map(String::as_str),
    );
    all
}

/// Every statement the store runs. For the tests of an engine.
#[cfg(test)]
pub(crate) fn all_statements() -> Vec<&'static str> {
    let mut all = keyed_statements();
    for table in Table::ALL {
        let sql = of(table);
        all.extend([
            sql.put.as_str(),
            sql.scan.as_str(),
            sql.all.as_str(),
            sql.count.as_str(),
            sql.max_key.as_str(),
        ]);
    }
    let l = lookups();
    all.extend([&l.info_put, &l.schema_objects, &l.schema_has_table].map(String::as_str));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_put_binds_every_column_in_order_and_replaces_by_key() {
        assert_eq!(
            of(Table::Weight).put,
            "INSERT INTO weights (owner, target, weight, avg, n, passed) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (owner, target) \
             DO UPDATE SET weight = excluded.weight, avg = excluded.avg, \
             n = excluded.n, passed = excluded.passed"
        );
        // A table that is all key has nothing to replace.
        assert!(of(Table::Word).put.ends_with("DO NOTHING"));
    }

    #[test]
    fn a_page_is_asked_for_by_key_and_limit() {
        assert_eq!(
            of(Table::ElementNode).after,
            "SELECT node, body FROM element_nodes WHERE node > ?1 ORDER BY node LIMIT ?2"
        );
        assert_eq!(
            of(Table::Rest).get,
            "SELECT session, node, rest_until FROM rests WHERE session = ?1 AND node = ?2"
        );
    }

    #[test]
    fn r22_1_11_rows_by_target_are_asked_for_by_target() {
        assert_eq!(
            lookups().weights_to,
            "SELECT owner, target, weight, avg, n, passed FROM weights \
             WHERE target = ?1 ORDER BY owner"
        );
    }

    #[test]
    fn no_statement_has_a_value_in_its_text() {
        for statement in all_statements() {
            assert!(!statement.contains('\''), "{statement}");
            assert!(!statement.contains('"'), "{statement}");
            // The only digits are those of parameter marks and of the two
            // calibration columns.
            let bare = statement.replace("c0", "").replace("c1", "");
            let mut previous = ' ';
            for c in bare.chars() {
                if c.is_ascii_digit() {
                    assert!(
                        previous == '?' || previous.is_ascii_digit(),
                        "a number in the text of: {statement}"
                    );
                }
                previous = c;
            }
        }
    }
}
