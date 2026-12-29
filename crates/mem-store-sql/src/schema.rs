// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The layout of the store's file: every table, its columns, its key and
//! its indexes; the marker of engine and format; and the schema versions
//! with the steps that lead from each earlier one (SPEC.md sections 22.1,
//! rule 10, and 22.2).
//!
//! Nothing here names an engine. The same layout is created under every
//! engine, from the same text.
//!
//! # How a row is laid out
//!
//! There is one table for each kind of row of the storage interface
//! (`mem_types::Table`, 25 of them) and one more, `store_info`, for the
//! store's own bookkeeping.
//!
//! - Every key, and every field a row is looked up by, is a column of its
//!   own with an index. An id is a whole number from 0 to 2^63 - 1.
//! - A row whose fields are all single values is stored a column per field:
//!   weights and nearnesses as doubles (`REAL`), flags as 0 or 1, counts as
//!   whole numbers.
//! - A meaning vector is stored as bytes, four per number, little-endian,
//!   beside the id of the component that made it.
//! - A row that holds lists or nested records is stored as its key and
//!   lookup columns and, in the column `body`, the whole row as one line of
//!   JSON: the same text as its record in an export.
//!
//! No table is `WITHOUT ROWID`, no column has a `CHECK`, and no index is
//! partial: the layout uses only what both engines of section 22.2 have.

use crate::driver::{Conn, Value};
use mem_types::{IdKind, StoreError, StoreResult, Table};

/// The schema version this program writes and reads. A file with a higher
/// one is not opened (section 22.1, rule 10).
pub const SCHEMA_VERSION: u64 = 2;

/// The format marker written into every store file.
pub(crate) const FORMAT: &str = "mem-store";

/// The store's own table of names and values.
pub(crate) const INFO_TABLE: &str = "store_info";
/// The name under which the engine that made the file is kept.
pub(crate) const INFO_ENGINE: &str = "engine";
/// The name under which the format marker is kept.
pub(crate) const INFO_FORMAT: &str = "format";
/// The name under which the schema version is kept.
pub(crate) const INFO_SCHEMA: &str = "schema_version";

/// The name under which the reserved mark of one kind of id is kept: every
/// id below the mark may have been given out.
pub(crate) fn info_id_mark(kind: IdKind) -> &'static str {
    match kind {
        IdKind::Node => "id_mark.node",
        IdKind::Element => "id_mark.element",
        IdKind::Chunk => "id_mark.chunk",
        IdKind::Document => "id_mark.document",
        IdKind::Turn => "id_mark.turn",
        IdKind::Round => "id_mark.round",
        IdKind::Point => "id_mark.point",
        IdKind::Occasion => "id_mark.occasion",
        IdKind::Pass => "id_mark.pass",
        IdKind::Exposure => "id_mark.exposure",
        IdKind::Command => "id_mark.command",
    }
}

/// A column: its name and what it holds.
pub(crate) struct Column {
    /// The column's name.
    pub name: &'static str,
    /// Its declaration.
    pub decl: &'static str,
}

/// An index over some columns of a table.
pub(crate) struct Index {
    /// The index's name.
    pub name: &'static str,
    /// Its columns, in order.
    pub columns: &'static [&'static str],
    /// Whether no two rows may agree on all of them.
    pub unique: bool,
}

/// One table.
pub(crate) struct TableDef {
    /// The kind of row it holds.
    // Read by the test that holds the order of the layouts to the order of
    // the interface's tables; the program finds a layout by that order.
    #[cfg_attr(not(test), allow(dead_code))]
    pub table: Table,
    /// Its name.
    pub name: &'static str,
    /// Its columns, in the order the coding of rows writes them
    /// ([`crate::codec`]).
    pub columns: &'static [Column],
    /// The columns of its key, in order. A whole table is read in this
    /// order.
    pub key: &'static [&'static str],
    /// Its indexes besides the key.
    pub indexes: &'static [Index],
}

const fn col(name: &'static str, decl: &'static str) -> Column {
    Column { name, decl }
}

const fn index(name: &'static str, columns: &'static [&'static str]) -> Index {
    Index {
        name,
        columns,
        unique: false,
    }
}

const fn unique(name: &'static str, columns: &'static [&'static str]) -> Index {
    Index {
        name,
        columns,
        unique: true,
    }
}

const INT: &str = "INTEGER NOT NULL";
const INT_OR_NONE: &str = "INTEGER";
const REAL: &str = "REAL NOT NULL";
const TEXT: &str = "TEXT NOT NULL";
const TEXT_OR_NONE: &str = "TEXT";
const BYTES: &str = "BLOB NOT NULL";
const BYTES_OR_NONE: &str = "BLOB";

/// Every table, in the order of `Table::ALL`.
pub(crate) static TABLES: [TableDef; 29] = [
    TableDef {
        table: Table::StoreWide,
        name: "store_wide",
        columns: &[col("id", INT), col("body", TEXT)],
        key: &["id"],
        indexes: &[],
    },
    TableDef {
        table: Table::Calibration,
        name: "calibration",
        columns: &[
            col("id", INT),
            col("component", TEXT),
            col("c0", REAL),
            col("c1", REAL),
            col("file_hash", TEXT),
            col("probes", BYTES),
        ],
        key: &["id"],
        indexes: &[],
    },
    TableDef {
        table: Table::Meta,
        name: "meta",
        columns: &[col("name", TEXT), col("value", TEXT)],
        key: &["name"],
        indexes: &[],
    },
    TableDef {
        table: Table::ElementVersion,
        name: "element_versions",
        columns: &[col("id", INT), col("node", INT), col("body", TEXT)],
        key: &["id"],
        indexes: &[index("element_versions_by_node", &["node", "id"])],
    },
    TableDef {
        table: Table::ElementNode,
        name: "element_nodes",
        columns: &[col("node", INT), col("body", TEXT)],
        key: &["node"],
        indexes: &[],
    },
    TableDef {
        table: Table::ElementVector,
        name: "element_vectors",
        columns: &[col("node", INT), col("made_by", TEXT), col("vector", BYTES)],
        key: &["node"],
        indexes: &[],
    },
    TableDef {
        table: Table::Weight,
        name: "weights",
        columns: &[
            col("owner", INT),
            col("target", INT),
            col("weight", REAL),
            col("avg", REAL),
            col("n", INT),
            col("passed", INT),
        ],
        key: &["owner", "target"],
        // Section 22.1, rule 11: rows are found by the node they point at.
        indexes: &[index("weights_by_target", &["target", "owner"])],
    },
    TableDef {
        table: Table::Trigger,
        name: "triggers",
        columns: &[
            col("node", INT),
            col("trigger_type", INT),
            col("form", INT),
            col("pattern", TEXT),
        ],
        key: &["node"],
        indexes: &[
            // Section 5.4: a trigger's type and pattern is one node.
            unique("triggers_by_spec", &["trigger_type", "form", "pattern"]),
            index("triggers_by_type", &["trigger_type", "node"]),
        ],
    },
    TableDef {
        table: Table::Situation,
        name: "situations",
        columns: &[
            col("id", INT),
            col("input_text", TEXT),
            col("action_text", TEXT),
            col("created", INT),
            col("last_attended", INT),
            col("vector_by", TEXT_OR_NONE),
            col("vector", BYTES_OR_NONE),
        ],
        key: &["id"],
        indexes: &[],
    },
    TableDef {
        table: Table::Document,
        name: "documents",
        columns: &[
            col("id", INT),
            col("path", TEXT),
            col("file_hash", TEXT),
            col("kept", INT),
            col("marked", INT),
        ],
        key: &["id"],
        indexes: &[unique("documents_by_path", &["path"])],
    },
    TableDef {
        table: Table::Chunk,
        name: "chunks",
        columns: &[
            col("id", INT),
            col("doc", INT),
            col("number", INT),
            col("number_under_heading", INT),
            col("line_start", INT),
            col("line_end", INT),
            col("heading_path", TEXT),
            col("text", TEXT),
            col("text_hash", TEXT),
            col("vector_by", TEXT_OR_NONE),
            col("vector", BYTES_OR_NONE),
        ],
        key: &["id"],
        indexes: &[index("chunks_by_document", &["doc", "number", "id"])],
    },
    TableDef {
        table: Table::Word,
        name: "words",
        columns: &[
            col("kind", INT),
            col("word", TEXT),
            col("holder_kind", INT),
            col("holder_id", INT),
        ],
        key: &["kind", "word", "holder_kind", "holder_id"],
        indexes: &[index(
            "words_by_holder",
            &["holder_kind", "holder_id", "kind", "word"],
        )],
    },
    TableDef {
        table: Table::Pair,
        name: "pairs",
        columns: &[
            col("a", INT),
            col("b", INT),
            col("nearness", REAL),
            col("last_drawn", INT_OR_NONE),
        ],
        key: &["a", "b"],
        indexes: &[index("pairs_by_b", &["b", "a"])],
    },
    TableDef {
        table: Table::Session,
        name: "sessions",
        columns: &[
            col("id", TEXT),
            col("turn_count", INT),
            col("open_round", INT_OR_NONE),
            col("open_turn", INT_OR_NONE),
            col("last_turn", INT_OR_NONE),
            col("ended", INT),
            col("last_request", INT),
            col("working_folder", TEXT_OR_NONE),
            col("seat", INT_OR_NONE),
            col("stack", TEXT_OR_NONE),
        ],
        key: &["id"],
        indexes: &[],
    },
    TableDef {
        table: Table::Turn,
        name: "turns",
        columns: &[col("number", INT), col("open", INT), col("body", TEXT)],
        key: &["number"],
        indexes: &[index("turns_by_open", &["open", "number"])],
    },
    TableDef {
        table: Table::Action,
        name: "actions",
        columns: &[col("turn", INT), col("idx", INT), col("body", TEXT)],
        key: &["turn", "idx"],
        indexes: &[],
    },
    TableDef {
        table: Table::Point,
        name: "points",
        columns: &[col("id", INT), col("turn", INT), col("body", TEXT)],
        key: &["id"],
        indexes: &[index("points_by_turn", &["turn", "id"])],
    },
    TableDef {
        table: Table::Report,
        name: "reports",
        columns: &[
            col("owner_kind", INT),
            col("owner_id", INT),
            col("body", TEXT),
        ],
        key: &["owner_kind", "owner_id"],
        indexes: &[],
    },
    TableDef {
        table: Table::Round,
        name: "rounds",
        columns: &[
            col("id", INT),
            col("number", INT_OR_NONE),
            col("body", TEXT),
        ],
        key: &["id"],
        // One record per round number; a round not yet closed has none.
        indexes: &[unique("rounds_by_number", &["number"])],
    },
    TableDef {
        table: Table::Rest,
        name: "rests",
        columns: &[
            col("session", TEXT),
            col("node", INT),
            col("rest_until", INT),
        ],
        key: &["session", "node"],
        indexes: &[],
    },
    TableDef {
        table: Table::Pass,
        name: "passes",
        columns: &[col("id", INT), col("open", INT), col("body", TEXT)],
        key: &["id"],
        indexes: &[index("passes_by_open", &["open", "id"])],
    },
    TableDef {
        table: Table::Occasion,
        name: "occasions",
        columns: &[
            col("id", INT),
            col("node", INT),
            col("turn", INT_OR_NONE),
            col("pass", INT_OR_NONE),
            col("body", TEXT),
        ],
        key: &["id"],
        indexes: &[
            index("occasions_by_turn", &["turn", "id"]),
            index("occasions_by_pass", &["pass", "id"]),
            index("occasions_by_node", &["node", "id"]),
        ],
    },
    TableDef {
        table: Table::Exposure,
        name: "exposures",
        columns: &[col("id", INT), col("turn", INT_OR_NONE), col("body", TEXT)],
        key: &["id"],
        indexes: &[index("exposures_by_turn", &["turn", "id"])],
    },
    TableDef {
        table: Table::Command,
        name: "commands",
        columns: &[
            col("id", INT),
            col("turn", INT_OR_NONE),
            col("pass", INT_OR_NONE),
            col("body", TEXT),
        ],
        key: &["id"],
        indexes: &[
            index("commands_by_turn", &["turn", "id"]),
            index("commands_by_pass", &["pass", "id"]),
        ],
    },
    TableDef {
        table: Table::Request,
        name: "requests",
        columns: &[col("id", TEXT), col("reply", TEXT)],
        key: &["id"],
        indexes: &[],
    },
    TableDef {
        table: Table::Scope,
        name: "scopes",
        columns: &[col("id", INT), col("name", TEXT), col("body", TEXT)],
        key: &["id"],
        indexes: &[unique("scopes_by_name", &["name"])],
    },
    TableDef {
        table: Table::Layer,
        name: "layers",
        columns: &[
            col("owner", INT),
            col("scope", INT),
            col("target", INT),
            col("weight", REAL),
        ],
        key: &["owner", "scope", "target"],
        indexes: &[index("layers_by_target", &["target", "scope", "owner"])],
    },
    TableDef {
        table: Table::Record,
        name: "records",
        columns: &[col("node", INT), col("scope", INT), col("body", TEXT)],
        key: &["node", "scope"],
        indexes: &[],
    },
    TableDef {
        table: Table::ViewWide,
        name: "view_wides",
        columns: &[col("seat", INT), col("body", TEXT)],
        key: &["seat"],
        indexes: &[],
    },
];

/// The place of a table in [`TABLES`] and in `Table::ALL`.
pub(crate) fn position(table: Table) -> usize {
    match table {
        Table::StoreWide => 0,
        Table::Calibration => 1,
        Table::Meta => 2,
        Table::ElementVersion => 3,
        Table::ElementNode => 4,
        Table::ElementVector => 5,
        Table::Weight => 6,
        Table::Trigger => 7,
        Table::Situation => 8,
        Table::Document => 9,
        Table::Chunk => 10,
        Table::Word => 11,
        Table::Pair => 12,
        Table::Session => 13,
        Table::Turn => 14,
        Table::Action => 15,
        Table::Point => 16,
        Table::Report => 17,
        Table::Round => 18,
        Table::Rest => 19,
        Table::Pass => 20,
        Table::Occasion => 21,
        Table::Exposure => 22,
        Table::Command => 23,
        Table::Request => 24,
        Table::Scope => 25,
        Table::Layer => 26,
        Table::Record => 27,
        Table::ViewWide => 28,
    }
}

/// The layout of one table.
pub(crate) fn def(table: Table) -> &'static TableDef {
    &TABLES[position(table)]
}

/// The statements that create one table and its indexes.
fn create_table(def: &TableDef, out: &mut String) {
    use std::fmt::Write as _;
    let columns: Vec<String> = def
        .columns
        .iter()
        .map(|c| format!("{} {}", c.name, c.decl))
        .collect();
    // Writing to a String cannot fail.
    let _ = writeln!(
        out,
        "CREATE TABLE {} ({}, PRIMARY KEY ({}));",
        def.name,
        columns.join(", "),
        def.key.join(", ")
    );
    for index in def.indexes {
        let _ = writeln!(
            out,
            "CREATE {}INDEX {} ON {} ({});",
            if index.unique { "UNIQUE " } else { "" },
            index.name,
            def.name,
            index.columns.join(", ")
        );
    }
}

/// The statements that create the whole layout of [`SCHEMA_VERSION`] in an
/// empty database.
pub(crate) fn create_script() -> String {
    let mut out = format!(
        "CREATE TABLE {INFO_TABLE} (name TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (name));\n"
    );
    for def in &TABLES {
        create_table(def, &mut out);
    }
    out
}

/// Creates the current layout. The caller holds a writing transaction.
fn create_current(conn: &mut dyn Conn) -> StoreResult<()> {
    conn.run_script(&create_script())
}

/// One step of a migration: from one schema version to a later one. It runs
/// inside one transaction together with the change of the stored version,
/// so a store is never left between two versions.
pub(crate) struct Migration {
    /// The version the step starts from.
    pub from: u64,
    /// The version it leaves.
    pub to: u64,
    /// The work, through the driver boundary so that it is the same under
    /// every engine.
    pub run: fn(&mut dyn Conn) -> StoreResult<()>,
}

/// The versions a program knows: how to create the newest, and how to reach
/// it from each earlier one.
pub(crate) struct SchemaPlan {
    /// The newest version, which the program reads and writes.
    pub current: u64,
    /// Creates the layout of `current` in an empty database.
    pub create: fn(&mut dyn Conn) -> StoreResult<()>,
    /// The steps, in any order. There must be one starting from every
    /// version below `current` that a file can have.
    pub migrations: &'static [Migration],
}

/// The tables version 2 added: scopes, and what each scope holds (section
/// 31.4).
const ADDED_IN_2: [Table; 4] = [Table::Scope, Table::Layer, Table::Record, Table::ViewWide];

/// The statements that bring a store of version 1 to version 2: the four
/// tables of scopes, and the seat and stack of a session. Nothing that a
/// version 1 store holds is rewritten: it is the record of the root scope
/// and the view of the root seat, as it stands (section 31.12, rule 21).
pub(crate) fn script_1_to_2() -> String {
    let mut out = String::new();
    for table in ADDED_IN_2 {
        create_table(def(table), &mut out);
    }
    let sessions = def(Table::Session).name;
    for column in ["seat", "stack"] {
        let decl = def(Table::Session)
            .columns
            .iter()
            .find(|c| c.name == column)
            .map_or("", |c| c.decl);
        out.push_str(&format!(
            "ALTER TABLE {sessions} ADD COLUMN {column} {decl};\n"
        ));
    }
    out
}

fn from_1_to_2(conn: &mut dyn Conn) -> StoreResult<()> {
    conn.run_script(&script_1_to_2())
}

/// The plan of this program: version 2, reached from version 1 by one
/// step. The next version adds its step here.
pub(crate) static PLAN: SchemaPlan = SchemaPlan {
    current: SCHEMA_VERSION,
    create: create_current,
    migrations: &[Migration {
        from: 1,
        to: 2,
        run: from_1_to_2,
    }],
};

/// What a store file says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Marker {
    /// The engine that made it.
    pub engine: String,
    /// Its format marker.
    pub format: String,
    /// Its schema version.
    pub schema: u64,
}

/// Reads one value of the store's own table.
pub(crate) fn info_get(conn: &mut dyn Conn, name: &str) -> StoreResult<Option<String>> {
    let mut found = None;
    conn.query(
        &crate::sql::lookups().info_get,
        &[Value::Text(name)],
        &mut |cols| {
            found = Some(crate::codec::text_at(cols, 0)?.to_owned());
            Ok(())
        },
    )?;
    Ok(found)
}

/// Writes one value of the store's own table.
pub(crate) fn info_put(conn: &mut dyn Conn, name: &str, value: &str) -> StoreResult<()> {
    conn.execute(
        &crate::sql::lookups().info_put,
        &[Value::Text(name), Value::Text(value)],
    )?;
    Ok(())
}

/// Reads the marker of an existing database. Gives `None` for a database
/// with nothing in it at all (a store whose creation never committed), and
/// an error for a database that is something else.
pub(crate) fn read_marker(conn: &mut dyn Conn) -> StoreResult<Option<Marker>> {
    let lookups = crate::sql::lookups();
    let mut objects = 0_i64;
    conn.query(&lookups.schema_objects, &[], &mut |cols| {
        objects = crate::codec::int(cols, 0)?;
        Ok(())
    })?;
    if objects == 0 {
        return Ok(None);
    }
    let mut has_info = 0_i64;
    conn.query(
        &lookups.schema_has_table,
        &[Value::Text("table"), Value::Text(INFO_TABLE)],
        &mut |cols| {
            has_info = crate::codec::int(cols, 0)?;
            Ok(())
        },
    )?;
    if has_info == 0 {
        return Err(not_a_store("it has no table of the store's own"));
    }
    let engine = info_get(conn, INFO_ENGINE)?.ok_or_else(|| not_a_store("no engine marker"))?;
    let format = info_get(conn, INFO_FORMAT)?.ok_or_else(|| not_a_store("no format marker"))?;
    let schema = info_get(conn, INFO_SCHEMA)?.ok_or_else(|| not_a_store("no schema version"))?;
    let schema = schema.parse::<u64>().map_err(|_| {
        StoreError::Corrupt(format!("the schema version {schema:?} is not a number"))
    })?;
    Ok(Some(Marker {
        engine,
        format,
        schema,
    }))
}

/// The error for a database that is not a store of this program.
pub(crate) fn not_a_store(why: &str) -> StoreError {
    StoreError::Corrupt(format!(
        "the file is a database but not a memory store: {why}"
    ))
}

/// Creates a new store in an empty database: the layout, the marker of
/// engine and format, and the schema version, in one transaction.
pub(crate) fn create_store(
    conn: &mut dyn Conn,
    engine: &str,
    plan: &SchemaPlan,
) -> StoreResult<()> {
    in_transaction(conn, &mut |conn| {
        (plan.create)(conn)?;
        info_put(conn, INFO_ENGINE, engine)?;
        info_put(conn, INFO_FORMAT, FORMAT)?;
        info_put(conn, INFO_SCHEMA, &plan.current.to_string())
    })
}

/// Brings a store from schema `found` to the plan's current version, one
/// step and one transaction at a time. If a step fails, the store stays at
/// the version before that step, whole.
pub(crate) fn migrate(conn: &mut dyn Conn, found: u64, plan: &SchemaPlan) -> StoreResult<()> {
    let mut version = found;
    while version < plan.current {
        let Some(step) = plan.migrations.iter().find(|step| step.from == version) else {
            return Err(StoreError::Engine(format!(
                "this program has no migration from schema version {version}"
            )));
        };
        if step.to <= step.from || step.to > plan.current {
            return Err(StoreError::Engine(format!(
                "the migration from schema version {} leads to {}, which is not a later version this program knows",
                step.from, step.to
            )));
        }
        in_transaction(conn, &mut |conn| {
            (step.run)(conn)?;
            info_put(conn, INFO_SCHEMA, &step.to.to_string())
        })?;
        version = step.to;
    }
    Ok(())
}

/// Runs `work` in one writing transaction: all of it is kept, or none.
pub(crate) fn in_transaction(
    conn: &mut dyn Conn,
    work: &mut dyn FnMut(&mut dyn Conn) -> StoreResult<()>,
) -> StoreResult<()> {
    conn.begin(crate::driver::TxnMode::Write)?;
    match work(conn).and_then(|()| conn.commit()) {
        Ok(()) => Ok(()),
        Err(error) => {
            // The first error is the one to report; a roll back that fails
            // too leaves the transaction to be dropped with the connection.
            let _ = conn.roll_back();
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_one_table_for_each_kind_of_row_in_the_order_of_the_interface() {
        assert_eq!(TABLES.len(), Table::ALL.len());
        for (place, table) in Table::ALL.into_iter().enumerate() {
            assert_eq!(position(table), place);
            assert_eq!(def(table).table, table);
        }
        let mut names: Vec<&str> = TABLES.iter().map(|def| def.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 29, "every table has a name of its own");
    }

    #[test]
    fn every_key_and_every_indexed_column_is_a_column_of_its_table() {
        let mut index_names = Vec::new();
        for def in &TABLES {
            let has = |name: &str| def.columns.iter().any(|c| c.name == name);
            assert!(!def.key.is_empty(), "{}", def.name);
            for key in def.key {
                assert!(has(key), "{}.{key}", def.name);
            }
            for index in def.indexes {
                index_names.push(index.name);
                for column in index.columns {
                    assert!(has(column), "{}.{column}", def.name);
                }
            }
        }
        let count = index_names.len();
        index_names.sort_unstable();
        index_names.dedup();
        assert_eq!(
            index_names.len(),
            count,
            "every index has a name of its own"
        );
    }

    #[test]
    fn r22_1_11_the_relationship_table_has_an_index_by_target() {
        let weights = def(Table::Weight);
        assert_eq!(weights.key, ["owner", "target"]);
        assert!(
            weights
                .indexes
                .iter()
                .any(|index| index.columns == ["target", "owner"])
        );
    }

    #[test]
    fn the_layout_uses_only_what_both_engines_have() {
        let script = create_script().to_uppercase();
        for unwanted in [
            "WITHOUT ROWID",
            "CHECK",
            "WHERE",
            "FOREIGN",
            "AUTOINCREMENT",
        ] {
            assert!(!script.contains(unwanted), "{unwanted}");
        }
        assert_eq!(script.matches("CREATE TABLE").count(), 30);
    }

    #[test]
    fn every_kind_of_id_has_a_mark_of_its_own() {
        let mut names: Vec<&str> = IdKind::ALL.into_iter().map(info_id_mark).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), IdKind::ALL.len());
    }
}
