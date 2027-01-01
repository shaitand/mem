// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The coding of rows: each row type of the storage interface to the column
//! values of its table, and back (SPEC.md sections 4 "Numbers", 22.1
//! rule 10 and 22.2).
//!
//! Nothing here names an engine. A row is written as the same values under
//! every engine, in the order of the table's columns in [`crate::schema`].
//!
//! # The rules
//!
//! - **An id in a key or lookup column** is a whole number from 0 to
//!   2^63 - 1, so that the engine's order of the column is the order of the
//!   ids. A larger id is refused with `Constraint`; it is never wrapped.
//! - **Any other whole number** keeps all its 64 bits. A value above
//!   2^63 - 1 is therefore seen as a negative number by anything that reads
//!   the file directly.
//! - **A double** is stored as a double, bit for bit. A value that is not
//!   finite is refused with `Constraint`: such a value is never a stored
//!   number (section 4).
//! - **A meaning vector** is bytes: four per number, little-endian, in
//!   order. The id of the component that made it is in the column beside it.
//! - **A row with lists or nested records** is written whole as one line of
//!   JSON in `body`, exactly as its record in an export; its key and lookup
//!   columns repeat what the body says. Before such a row is accepted it is
//!   read back from its own text, and refused with `Constraint` if it would
//!   not come back equal.
//! - **Reading** trusts nothing: a column of the wrong class, a flag that is
//!   not 0 or 1, a number out of range, bytes of the wrong length or a body
//!   that does not parse gives `Corrupt`, never a panic.

use crate::driver::{Cols, Value};
use mem_types::{
    ActionRecord, AttentionReport, Calibration, ChunkId, ChunkRow, CommandRecord, ComponentId,
    ContentHash, DocId, DocumentRow, ElementNode, ElementVectorRow, ElementVersion, ExposureRecord,
    Holder, LayerEntry, MeaningVector, MetaRow, MovingAverage, NodeId, OccasionRecord, PairRow,
    PassId, PassRow, PointRecord, RecordRow, ReportOwner, ReportRow, RequestId, RequestRecord,
    RestRow, RoundNo, RoundRow, Row, ScopeId, ScopeRow, SessionId, SessionRow, SituationRow,
    StackEntry, StoreError, StoreResult, StoreWide, Table, TriggerRow, TriggerSpec, TriggerType,
    TurnNo, TurnRow, ViewWide, WallMs, WeightEntry, WordKind, WordRow,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// A column value that owns its text or bytes.
#[derive(Clone, Debug)]
pub(crate) enum Owned {
    /// No value.
    Null,
    /// A whole number.
    Int(i64),
    /// A double.
    Real(f64),
    /// Text.
    Text(String),
    /// Bytes.
    Blob(Vec<u8>),
}

impl Owned {
    /// The value as it is bound to a statement.
    pub(crate) fn as_value(&self) -> Value<'_> {
        match self {
            Owned::Null => Value::Null,
            Owned::Int(n) => Value::Int(*n),
            Owned::Real(x) => Value::Real(*x),
            Owned::Text(text) => Value::Text(text),
            Owned::Blob(bytes) => Value::Blob(bytes),
        }
    }

    /// Whether a stored value is this value: doubles bit for bit.
    pub(crate) fn is(&self, stored: Value<'_>) -> bool {
        match (self, stored) {
            (Owned::Null, Value::Null) => true,
            (Owned::Int(a), Value::Int(b)) => *a == b,
            (Owned::Real(a), Value::Real(b)) => a.to_bits() == b.to_bits(),
            (Owned::Text(a), Value::Text(b)) => a == b,
            (Owned::Blob(a), Value::Blob(b)) => a == b,
            _ => false,
        }
    }
}

/// The values of one row, in the order of its table's columns.
pub(crate) type Cells = Vec<Owned>;

/// The values as they are bound to a statement.
pub(crate) fn bind(cells: &Cells) -> Vec<Value<'_>> {
    cells.iter().map(Owned::as_value).collect()
}

// ---------------------------------------------------------------------
// Writing single values.
// ---------------------------------------------------------------------

/// The greatest id a key or lookup column holds.
pub(crate) const MAX_ID: u64 = i64::MAX.unsigned_abs();

/// An id for a key or lookup column, as a parameter. `None` for an id no
/// row can have: nothing is stored under it.
pub(crate) fn id_param(id: u64) -> Option<i64> {
    i64::try_from(id).ok()
}

/// An id for a key or lookup column.
fn id(id: u64, what: &str) -> StoreResult<Owned> {
    match id_param(id) {
        Some(n) => Ok(Owned::Int(n)),
        None => Err(StoreError::Constraint(format!(
            "the {what} {id} is above the greatest id the store holds ({MAX_ID})"
        ))),
    }
}

fn opt_id(value: Option<u64>, what: &str) -> StoreResult<Owned> {
    value.map_or(Ok(Owned::Null), |n| id(n, what))
}

/// A whole number that is not looked up by: all 64 bits, unchanged.
fn bits(n: u64) -> Owned {
    Owned::Int(i64::from_ne_bytes(n.to_ne_bytes()))
}

fn opt_bits(n: Option<u64>) -> Owned {
    n.map_or(Owned::Null, bits)
}

fn small(n: u32) -> Owned {
    Owned::Int(i64::from(n))
}

fn flag(b: bool) -> Owned {
    Owned::Int(i64::from(b))
}

fn real(x: f64, what: &str) -> StoreResult<Owned> {
    if x.is_finite() {
        Ok(Owned::Real(x))
    } else {
        Err(StoreError::Constraint(format!(
            "the {what} is {x}, which is not a finite number and cannot be stored"
        )))
    }
}

fn text(s: &str) -> Owned {
    Owned::Text(s.to_owned())
}

fn opt_text(s: Option<&str>) -> Owned {
    s.map_or(Owned::Null, text)
}

/// A row as one line of JSON, checked to read back equal.
fn body<T>(row: &T, what: &str) -> StoreResult<Owned>
where
    T: Serialize + DeserializeOwned + PartialEq,
{
    let line = serde_json::to_string(row).map_err(|e| {
        StoreError::Constraint(format!("the {what} cannot be written as a record: {e}"))
    })?;
    // A number that is not finite is written as `null` and would come back
    // as something else, or not at all. Nothing is acknowledged that would
    // not be read back as it was given.
    match serde_json::from_str::<T>(&line) {
        Ok(back) if back == *row => Ok(Owned::Text(line)),
        Ok(_) => Err(StoreError::Constraint(format!(
            "the {what} would not read back as it was written (does it hold a number that is not finite?)"
        ))),
        Err(e) => Err(StoreError::Constraint(format!(
            "the {what} would not read back from its own record: {e}"
        ))),
    }
}

/// The numbers of a vector as bytes: four per number, little-endian.
pub(crate) fn vector_bytes(values: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// The numbers of a vector from its bytes.
pub(crate) fn vector_values(bytes: &[u8], what: &str) -> StoreResult<Vec<f32>> {
    if !bytes.len().is_multiple_of(4) {
        return Err(StoreError::Corrupt(format!(
            "the {what} is {} bytes long, which is not a whole number of numbers",
            bytes.len()
        )));
    }
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|four| f32::from_le_bytes(*four))
        .collect())
}

/// Several vectors in one run of bytes (the probes of a calibration): the
/// count; then for each the length of its component id in bytes, the id,
/// the count of its numbers, and the numbers. Every count is four bytes,
/// little-endian.
fn probes_bytes(probes: &[MeaningVector]) -> StoreResult<Vec<u8>> {
    fn count(n: usize, out: &mut Vec<u8>) -> StoreResult<()> {
        let n = u32::try_from(n)
            .map_err(|_| StoreError::Constraint("a calibration probe is too large".into()))?;
        out.extend_from_slice(&n.to_le_bytes());
        Ok(())
    }
    let mut out = Vec::new();
    count(probes.len(), &mut out)?;
    for probe in probes {
        count(probe.by.0.len(), &mut out)?;
        out.extend_from_slice(probe.by.0.as_bytes());
        count(probe.values.len(), &mut out)?;
        out.extend_from_slice(&vector_bytes(&probe.values));
    }
    Ok(out)
}

/// Reads counts and runs of bytes off the front of some bytes.
struct Unframe<'a> {
    rest: &'a [u8],
}

impl<'a> Unframe<'a> {
    fn short() -> StoreError {
        StoreError::Corrupt("the calibration probes end before they are whole".into())
    }

    fn take(&mut self, n: usize) -> StoreResult<&'a [u8]> {
        if self.rest.len() < n {
            return Err(Self::short());
        }
        let (head, tail) = self.rest.split_at(n);
        self.rest = tail;
        Ok(head)
    }

    fn count(&mut self) -> StoreResult<usize> {
        let four = self.take(4)?;
        let n = u32::from_le_bytes([four[0], four[1], four[2], four[3]]);
        usize::try_from(n).map_err(|_| Self::short())
    }
}

fn probes_from(bytes: &[u8]) -> StoreResult<Vec<MeaningVector>> {
    let mut frame = Unframe { rest: bytes };
    let probes = frame.count()?;
    let mut out = Vec::new();
    for _ in 0..probes {
        let by_len = frame.count()?;
        let by = std::str::from_utf8(frame.take(by_len)?)
            .map_err(|e| {
                StoreError::Corrupt(format!(
                    "a calibration probe's component id is not text: {e}"
                ))
            })?
            .to_owned();
        let numbers = frame.count()?;
        let length = numbers.checked_mul(4).ok_or_else(Unframe::short)?;
        let values = vector_values(frame.take(length)?, "calibration probe")?;
        out.push(MeaningVector {
            by: ComponentId(by),
            values,
        });
    }
    if !frame.rest.is_empty() {
        return Err(StoreError::Corrupt(
            "the calibration probes have bytes left over".into(),
        ));
    }
    Ok(out)
}

// ---------------------------------------------------------------------
// Reading single values.
// ---------------------------------------------------------------------

fn wrong(index: usize, wanted: &str, found: Value<'_>) -> StoreError {
    let class = match found {
        Value::Null => "nothing",
        Value::Int(_) => "a whole number",
        Value::Real(_) => "a double",
        Value::Text(_) => "text",
        Value::Blob(_) => "bytes",
    };
    StoreError::Corrupt(format!(
        "column {index} holds {class} where {wanted} belongs"
    ))
}

/// A whole number.
pub(crate) fn int(cols: &dyn Cols, index: usize) -> StoreResult<i64> {
    match cols.get(index)? {
        Value::Int(n) => Ok(n),
        other => Err(wrong(index, "a whole number", other)),
    }
}

fn opt_int(cols: &dyn Cols, index: usize) -> StoreResult<Option<i64>> {
    match cols.get(index)? {
        Value::Null => Ok(None),
        Value::Int(n) => Ok(Some(n)),
        other => Err(wrong(index, "a whole number or nothing", other)),
    }
}

/// An id of a key or lookup column.
fn get_id(cols: &dyn Cols, index: usize) -> StoreResult<u64> {
    let n = int(cols, index)?;
    u64::try_from(n)
        .map_err(|_| StoreError::Corrupt(format!("column {index} holds the id {n}, below 0")))
}

fn get_bits(cols: &dyn Cols, index: usize) -> StoreResult<u64> {
    Ok(u64::from_ne_bytes(int(cols, index)?.to_ne_bytes()))
}

fn get_opt_bits(cols: &dyn Cols, index: usize) -> StoreResult<Option<u64>> {
    Ok(opt_int(cols, index)?.map(|n| u64::from_ne_bytes(n.to_ne_bytes())))
}

fn get_small(cols: &dyn Cols, index: usize) -> StoreResult<u32> {
    let n = int(cols, index)?;
    u32::try_from(n)
        .map_err(|_| StoreError::Corrupt(format!("column {index} holds {n}, out of range")))
}

fn get_flag(cols: &dyn Cols, index: usize) -> StoreResult<bool> {
    match int(cols, index)? {
        0 => Ok(false),
        1 => Ok(true),
        n => Err(StoreError::Corrupt(format!(
            "column {index} holds {n} where 0 or 1 belongs"
        ))),
    }
}

fn get_real(cols: &dyn Cols, index: usize) -> StoreResult<f64> {
    match cols.get(index)? {
        Value::Real(x) => Ok(x),
        other => Err(wrong(index, "a double", other)),
    }
}

/// Text.
pub(crate) fn text_at(cols: &dyn Cols, index: usize) -> StoreResult<&str> {
    match cols.get(index)? {
        Value::Text(s) => Ok(s),
        other => Err(wrong(index, "text", other)),
    }
}

fn get_opt_text(cols: &dyn Cols, index: usize) -> StoreResult<Option<&str>> {
    match cols.get(index)? {
        Value::Null => Ok(None),
        Value::Text(s) => Ok(Some(s)),
        other => Err(wrong(index, "text or nothing", other)),
    }
}

fn get_bytes(cols: &dyn Cols, index: usize) -> StoreResult<&[u8]> {
    match cols.get(index)? {
        Value::Blob(b) => Ok(b),
        other => Err(wrong(index, "bytes", other)),
    }
}

fn get_opt_bytes(cols: &dyn Cols, index: usize) -> StoreResult<Option<&[u8]>> {
    match cols.get(index)? {
        Value::Null => Ok(None),
        Value::Blob(b) => Ok(Some(b)),
        other => Err(wrong(index, "bytes or nothing", other)),
    }
}

fn get_body<T: DeserializeOwned>(cols: &dyn Cols, index: usize, what: &str) -> StoreResult<T> {
    serde_json::from_str(text_at(cols, index)?)
        .map_err(|e| StoreError::Corrupt(format!("the stored {what} cannot be read: {e}")))
}

/// A vector from the two columns that hold it; `None` when both are empty.
fn get_opt_vector(
    cols: &dyn Cols,
    by: usize,
    bytes: usize,
    what: &str,
) -> StoreResult<Option<MeaningVector>> {
    match (get_opt_text(cols, by)?, get_opt_bytes(cols, bytes)?) {
        (None, None) => Ok(None),
        (Some(by), Some(bytes)) => Ok(Some(MeaningVector {
            by: ComponentId(by.to_owned()),
            values: vector_values(bytes, what)?,
        })),
        _ => Err(StoreError::Corrupt(format!(
            "the {what} has its component without its numbers, or the reverse"
        ))),
    }
}

fn opt_vector(vector: Option<&MeaningVector>) -> (Owned, Owned) {
    match vector {
        Some(v) => (text(&v.by.0), Owned::Blob(vector_bytes(&v.values))),
        None => (Owned::Null, Owned::Null),
    }
}

// ---------------------------------------------------------------------
// The small codes.
// ---------------------------------------------------------------------

/// The code of a trigger type in the column `trigger_type`.
pub(crate) fn trigger_type_code(t: TriggerType) -> i64 {
    match t {
        TriggerType::Keyword => 0,
        TriggerType::Path => 1,
        TriggerType::Tool => 2,
        TriggerType::Time => 3,
    }
}

/// A trigger's identity as the three columns that hold it: its type, its
/// form (0, or 1 for the literal path of a document) and its pattern as
/// text. A time is written as the decimal digits of its round.
pub(crate) fn trigger_spec_cells(spec: &TriggerSpec) -> (i64, i64, String) {
    let code = trigger_type_code(spec.trigger_type());
    match spec {
        TriggerSpec::Keyword(p) | TriggerSpec::Path(p) | TriggerSpec::Tool(p) => {
            (code, 0, p.clone())
        }
        TriggerSpec::DocumentPath(p) => (code, 1, p.clone()),
        TriggerSpec::Time(round) => (code, 0, round.0.to_string()),
    }
}

fn trigger_spec_from(code: i64, form: i64, pattern: &str) -> StoreResult<TriggerSpec> {
    Ok(match (code, form) {
        (0, 0) => TriggerSpec::Keyword(pattern.to_owned()),
        (1, 0) => TriggerSpec::Path(pattern.to_owned()),
        (1, 1) => TriggerSpec::DocumentPath(pattern.to_owned()),
        (2, 0) => TriggerSpec::Tool(pattern.to_owned()),
        (3, 0) => {
            // Only plain digits: `u64::from_str` alone would also take a sign.
            let plain = !pattern.is_empty() && pattern.bytes().all(|b| b.is_ascii_digit());
            let round = pattern.parse::<u64>().ok().filter(|_| plain);
            TriggerSpec::Time(RoundNo(round.ok_or_else(|| {
                StoreError::Corrupt(format!("a time trigger holds {pattern:?}, not a round"))
            })?))
        }
        _ => {
            return Err(StoreError::Corrupt(format!(
                "a trigger has type {code} and form {form}, which is no trigger"
            )));
        }
    })
}

/// The code of a word kind in the column `kind`. The codes rise in the
/// order of the kinds.
pub(crate) fn word_kind_code(kind: WordKind) -> i64 {
    match kind {
        WordKind::Word => 0,
        WordKind::Identifying => 1,
    }
}

fn word_kind_from(code: i64) -> StoreResult<WordKind> {
    match code {
        0 => Ok(WordKind::Word),
        1 => Ok(WordKind::Identifying),
        _ => Err(StoreError::Corrupt(format!("{code} is no kind of word"))),
    }
}

/// A holder as its kind code and its number. The codes rise in the order of
/// the holders: an element comes before a chunk.
pub(crate) fn holder_cells(holder: Holder) -> (i64, u64) {
    match holder {
        Holder::Element(node) => (0, node.0),
        Holder::Chunk(chunk) => (1, chunk.0),
    }
}

fn holder_from(code: i64, number: u64) -> StoreResult<Holder> {
    match code {
        0 => Ok(Holder::Element(NodeId(number))),
        1 => Ok(Holder::Chunk(ChunkId(number))),
        _ => Err(StoreError::Corrupt(format!("{code} is no kind of holder"))),
    }
}

/// The owner of a report as its kind code and its number. The codes rise in
/// the order of the owners: a turn comes before a pass.
pub(crate) fn report_owner_cells(owner: ReportOwner) -> (i64, u64) {
    match owner {
        ReportOwner::Turn(turn) => (0, turn.0),
        ReportOwner::Pass(pass) => (1, pass.0),
    }
}

fn report_owner_from(code: i64, number: u64) -> StoreResult<ReportOwner> {
    match code {
        0 => Ok(ReportOwner::Turn(TurnNo(number))),
        1 => Ok(ReportOwner::Pass(PassId(number))),
        _ => Err(StoreError::Corrupt(format!(
            "{code} is no kind of report owner"
        ))),
    }
}

/// The two nodes of a pair, the lower first.
pub(crate) fn pair_key(a: NodeId, b: NodeId) -> (NodeId, NodeId) {
    if a <= b { (a, b) } else { (b, a) }
}

// ---------------------------------------------------------------------
// Each row type.
// ---------------------------------------------------------------------

/// The key of the one row of a one-row table.
pub(crate) const ONLY_ROW: i64 = 1;

pub(crate) fn store_wide_cells(row: &StoreWide) -> StoreResult<Cells> {
    Ok(vec![Owned::Int(ONLY_ROW), body(row, "store-wide row")?])
}

pub(crate) fn store_wide_from(cols: &dyn Cols) -> StoreResult<StoreWide> {
    get_body(cols, 1, "store-wide row")
}

pub(crate) fn calibration_cells(row: &Calibration) -> StoreResult<Cells> {
    Ok(vec![
        Owned::Int(ONLY_ROW),
        text(&row.component.0),
        real(row.c0, "calibration's c0")?,
        real(row.c1, "calibration's c1")?,
        text(&row.file_hash.0),
        Owned::Blob(probes_bytes(&row.probes)?),
    ])
}

pub(crate) fn calibration_from(cols: &dyn Cols) -> StoreResult<Calibration> {
    Ok(Calibration {
        component: ComponentId(text_at(cols, 1)?.to_owned()),
        c0: get_real(cols, 2)?,
        c1: get_real(cols, 3)?,
        file_hash: ContentHash(text_at(cols, 4)?.to_owned()),
        probes: probes_from(get_bytes(cols, 5)?)?,
    })
}

pub(crate) fn meta_cells(key: &str, value: &str) -> Cells {
    vec![text(key), text(value)]
}

pub(crate) fn meta_from(cols: &dyn Cols) -> StoreResult<MetaRow> {
    Ok(MetaRow {
        key: text_at(cols, 0)?.to_owned(),
        value: text_at(cols, 1)?.to_owned(),
    })
}

pub(crate) fn element_version_cells(row: &ElementVersion) -> StoreResult<Cells> {
    Ok(vec![
        id(row.id.0, "element id")?,
        id(row.node.0, "node")?,
        body(row, "element version")?,
    ])
}

pub(crate) fn element_version_from(cols: &dyn Cols) -> StoreResult<ElementVersion> {
    get_body(cols, 2, "element version")
}

pub(crate) fn element_node_cells(row: &ElementNode) -> StoreResult<Cells> {
    Ok(vec![id(row.node.0, "node")?, body(row, "element node")?])
}

pub(crate) fn element_node_from(cols: &dyn Cols) -> StoreResult<ElementNode> {
    get_body(cols, 1, "element node")
}

pub(crate) fn element_vector_cells(node: NodeId, vector: &MeaningVector) -> StoreResult<Cells> {
    Ok(vec![
        id(node.0, "node")?,
        text(&vector.by.0),
        Owned::Blob(vector_bytes(&vector.values)),
    ])
}

pub(crate) fn element_vector_from(cols: &dyn Cols) -> StoreResult<ElementVectorRow> {
    Ok(ElementVectorRow {
        node: NodeId(get_id(cols, 0)?),
        vector: MeaningVector {
            by: ComponentId(text_at(cols, 1)?.to_owned()),
            values: vector_values(get_bytes(cols, 2)?, "meaning vector of an element")?,
        },
    })
}

pub(crate) fn weight_cells(row: &WeightEntry) -> StoreResult<Cells> {
    Ok(vec![
        id(row.owner.0, "owner of a weight")?,
        id(row.target.0, "target of a weight")?,
        real(row.weight, "weight")?,
        real(row.average.avg, "average of a weight")?,
        bits(row.average.n),
        flag(row.average.passed),
    ])
}

pub(crate) fn weight_from(cols: &dyn Cols) -> StoreResult<WeightEntry> {
    Ok(WeightEntry {
        owner: NodeId(get_id(cols, 0)?),
        target: NodeId(get_id(cols, 1)?),
        weight: get_real(cols, 2)?,
        average: MovingAverage {
            avg: get_real(cols, 3)?,
            n: get_bits(cols, 4)?,
            passed: get_flag(cols, 5)?,
        },
    })
}

pub(crate) fn trigger_cells(row: &TriggerRow) -> StoreResult<Cells> {
    let (code, form, pattern) = trigger_spec_cells(&row.spec);
    Ok(vec![
        id(row.node.0, "node")?,
        Owned::Int(code),
        Owned::Int(form),
        Owned::Text(pattern),
    ])
}

pub(crate) fn trigger_from(cols: &dyn Cols) -> StoreResult<TriggerRow> {
    Ok(TriggerRow {
        node: NodeId(get_id(cols, 0)?),
        spec: trigger_spec_from(int(cols, 1)?, int(cols, 2)?, text_at(cols, 3)?)?,
    })
}

pub(crate) fn situation_cells(row: &SituationRow) -> StoreResult<Cells> {
    let (by, vector) = opt_vector(row.vector.as_ref());
    Ok(vec![
        id(row.id.0, "node")?,
        text(&row.input_text),
        text(&row.action_text),
        bits(row.created.0),
        bits(row.last_attended.0),
        by,
        vector,
    ])
}

pub(crate) fn situation_from(cols: &dyn Cols) -> StoreResult<SituationRow> {
    Ok(SituationRow {
        id: NodeId(get_id(cols, 0)?),
        input_text: text_at(cols, 1)?.to_owned(),
        action_text: text_at(cols, 2)?.to_owned(),
        created: RoundNo(get_bits(cols, 3)?),
        last_attended: RoundNo(get_bits(cols, 4)?),
        vector: get_opt_vector(cols, 5, 6, "meaning vector of a situation")?,
    })
}

pub(crate) fn document_cells(row: &DocumentRow) -> StoreResult<Cells> {
    Ok(vec![
        id(row.id.0, "document id")?,
        text(&row.path),
        text(&row.file_hash.0),
        flag(row.kept),
        flag(row.marked),
    ])
}

pub(crate) fn document_from(cols: &dyn Cols) -> StoreResult<DocumentRow> {
    Ok(DocumentRow {
        id: DocId(get_id(cols, 0)?),
        path: text_at(cols, 1)?.to_owned(),
        file_hash: ContentHash(text_at(cols, 2)?.to_owned()),
        kept: get_flag(cols, 3)?,
        marked: get_flag(cols, 4)?,
    })
}

pub(crate) fn chunk_cells(row: &ChunkRow) -> StoreResult<Cells> {
    let (by, vector) = opt_vector(row.vector.as_ref());
    Ok(vec![
        id(row.id.0, "chunk id")?,
        id(row.doc.0, "document id")?,
        small(row.number),
        small(row.number_under_heading),
        small(row.line_start),
        small(row.line_end),
        body(&row.heading_path, "heading path of a chunk")?,
        text(&row.text),
        text(&row.text_hash.0),
        by,
        vector,
    ])
}

pub(crate) fn chunk_from(cols: &dyn Cols) -> StoreResult<ChunkRow> {
    Ok(ChunkRow {
        id: ChunkId(get_id(cols, 0)?),
        doc: DocId(get_id(cols, 1)?),
        number: get_small(cols, 2)?,
        number_under_heading: get_small(cols, 3)?,
        line_start: get_small(cols, 4)?,
        line_end: get_small(cols, 5)?,
        heading_path: get_body(cols, 6, "heading path of a chunk")?,
        text: text_at(cols, 7)?.to_owned(),
        text_hash: ContentHash(text_at(cols, 8)?.to_owned()),
        vector: get_opt_vector(cols, 9, 10, "meaning vector of a chunk")?,
    })
}

pub(crate) fn word_cells(row: &WordRow) -> StoreResult<Cells> {
    let (holder_kind, holder) = holder_cells(row.holder);
    Ok(vec![
        Owned::Int(word_kind_code(row.kind)),
        text(&row.word),
        Owned::Int(holder_kind),
        id(holder, "holder of a word")?,
    ])
}

pub(crate) fn word_from(cols: &dyn Cols) -> StoreResult<WordRow> {
    Ok(WordRow {
        kind: word_kind_from(int(cols, 0)?)?,
        word: text_at(cols, 1)?.to_owned(),
        holder: holder_from(int(cols, 2)?, get_id(cols, 3)?)?,
    })
}

pub(crate) fn pair_cells(row: &PairRow) -> StoreResult<Cells> {
    let (a, b) = pair_key(row.a, row.b);
    Ok(vec![
        id(a.0, "node of a pair")?,
        id(b.0, "node of a pair")?,
        real(row.nearness, "nearness of a pair")?,
        opt_bits(row.last_drawn.map(|round| round.0)),
    ])
}

pub(crate) fn pair_from(cols: &dyn Cols) -> StoreResult<PairRow> {
    Ok(PairRow {
        a: NodeId(get_id(cols, 0)?),
        b: NodeId(get_id(cols, 1)?),
        nearness: get_real(cols, 2)?,
        last_drawn: get_opt_bits(cols, 3)?.map(RoundNo),
    })
}

/// The stack of a session as its column holds it: the stack, the one
/// `scope use` named for the next prompt, and whether the stack is the
/// session's own. A body written before the last was kept reads as false.
#[derive(PartialEq, serde::Serialize, serde::Deserialize)]
struct SessionStack(
    Vec<StackEntry>,
    Option<Vec<StackEntry>>,
    #[serde(default)] bool,
    // Whether the session has been told how to answer, and the round in
    // which it was last told that an idle pass is due. A body written
    // before these were kept reads as not told.
    #[serde(default)] bool,
    #[serde(default)] Option<u64>,
    // What else it has been told in full, and let lapse since.
    #[serde(default)] mem_types::Heard,
);

/// The column of a session's row that holds its stack.
const SESSION_STACK: usize = 9;

/// Whether a stored body of a session's stack says what this one says,
/// whatever number of parts it was written with.
fn same_stack(cell: &Owned, stored: Value<'_>) -> bool {
    let (Owned::Text(now), Value::Text(then)) = (cell, stored) else {
        return false;
    };
    match (
        serde_json::from_str::<SessionStack>(now),
        serde_json::from_str::<SessionStack>(then),
    ) {
        (Ok(now), Ok(then)) => now == then,
        _ => false,
    }
}

pub(crate) fn session_cells(row: &SessionRow) -> StoreResult<Cells> {
    // Every field is named, so a field added to the row cannot be left out
    // of the table without this ceasing to compile.
    let SessionRow {
        id,
        turn_count,
        open_round,
        open_turn,
        last_turn,
        ended,
        last_request,
        working_folder,
        seat,
        stack,
        next_stack,
        own_stack,
        told,
        idle_told,
        heard,
    } = row;
    Ok(vec![
        text(&id.0),
        bits(*turn_count),
        opt_bits(open_round.map(|round| round.0)),
        opt_bits(open_turn.map(|turn| turn.0)),
        opt_bits(last_turn.map(|turn| turn.0)),
        flag(*ended),
        bits(last_request.0),
        opt_text(working_folder.as_deref()),
        if seat.is_root() {
            Owned::Null
        } else {
            opt_id(Some(seat.0), "seat")?
        },
        if stack.is_empty()
            && next_stack.is_none()
            && !own_stack
            && !told
            && idle_told.is_none()
            && heard.is_nothing()
        {
            Owned::Null
        } else {
            body(
                &SessionStack(
                    stack.clone(),
                    next_stack.clone(),
                    *own_stack,
                    *told,
                    idle_told.map(|round| round.0),
                    *heard,
                ),
                "stack of a session",
            )?
        },
    ])
}

pub(crate) fn session_from(cols: &dyn Cols) -> StoreResult<SessionRow> {
    let SessionStack(stack, next_stack, own_stack, told, idle_told, heard) =
        match get_opt_text(cols, 9)? {
            Some(_) => get_body(cols, 9, "stack of a session")?,
            None => SessionStack(
                Vec::new(),
                None,
                false,
                false,
                None,
                mem_types::Heard::default(),
            ),
        };
    Ok(SessionRow {
        id: SessionId(text_at(cols, 0)?.to_owned()),
        turn_count: get_bits(cols, 1)?,
        open_round: get_opt_bits(cols, 2)?.map(mem_types::RoundId),
        open_turn: get_opt_bits(cols, 3)?.map(TurnNo),
        last_turn: get_opt_bits(cols, 4)?.map(TurnNo),
        ended: get_flag(cols, 5)?,
        last_request: WallMs(get_bits(cols, 6)?),
        working_folder: get_opt_text(cols, 7)?.map(str::to_owned),
        seat: match opt_int(cols, 8)? {
            Some(_) => ScopeId(get_id(cols, 8)?),
            None => ScopeId::ROOT,
        },
        stack,
        next_stack,
        own_stack,
        told,
        idle_told: idle_told.map(mem_types::RoundId),
        heard,
    })
}

pub(crate) fn turn_cells(row: &TurnRow) -> StoreResult<Cells> {
    Ok(vec![
        id(row.number.0, "turn number")?,
        flag(row.open),
        body(row, "turn")?,
    ])
}

pub(crate) fn turn_from(cols: &dyn Cols) -> StoreResult<TurnRow> {
    get_body(cols, 2, "turn")
}

pub(crate) fn action_cells(row: &ActionRecord) -> StoreResult<Cells> {
    Ok(vec![
        id(row.turn.0, "turn number")?,
        small(row.index),
        body(row, "action")?,
    ])
}

pub(crate) fn action_from(cols: &dyn Cols) -> StoreResult<ActionRecord> {
    get_body(cols, 2, "action")
}

pub(crate) fn point_cells(row: &PointRecord) -> StoreResult<Cells> {
    Ok(vec![
        id(row.id.0, "point id")?,
        id(row.turn.0, "turn number")?,
        body(row, "point")?,
    ])
}

pub(crate) fn point_from(cols: &dyn Cols) -> StoreResult<PointRecord> {
    get_body(cols, 2, "point")
}

pub(crate) fn report_cells(owner: ReportOwner, report: &AttentionReport) -> StoreResult<Cells> {
    let (kind, number) = report_owner_cells(owner);
    Ok(vec![
        Owned::Int(kind),
        id(number, "owner of a report")?,
        body(report, "attention report")?,
    ])
}

pub(crate) fn report_from(cols: &dyn Cols) -> StoreResult<ReportRow> {
    Ok(ReportRow {
        owner: report_owner_from(int(cols, 0)?, get_id(cols, 1)?)?,
        report: get_body(cols, 2, "attention report")?,
    })
}

pub(crate) fn round_cells(row: &RoundRow) -> StoreResult<Cells> {
    Ok(vec![
        id(row.id.0, "round id")?,
        opt_id(row.number.map(|round| round.0), "round number")?,
        body(row, "round")?,
    ])
}

pub(crate) fn round_from(cols: &dyn Cols) -> StoreResult<RoundRow> {
    get_body(cols, 2, "round")
}

pub(crate) fn rest_cells(row: &RestRow) -> StoreResult<Cells> {
    Ok(vec![
        text(&row.session.0),
        id(row.node.0, "node")?,
        bits(row.rest_until),
    ])
}

pub(crate) fn rest_from(cols: &dyn Cols) -> StoreResult<RestRow> {
    Ok(RestRow {
        session: SessionId(text_at(cols, 0)?.to_owned()),
        node: NodeId(get_id(cols, 1)?),
        rest_until: get_bits(cols, 2)?,
    })
}

pub(crate) fn pass_cells(row: &PassRow) -> StoreResult<Cells> {
    Ok(vec![
        id(row.id.0, "pass id")?,
        flag(row.open),
        body(row, "idle pass")?,
    ])
}

pub(crate) fn pass_from(cols: &dyn Cols) -> StoreResult<PassRow> {
    get_body(cols, 2, "idle pass")
}

pub(crate) fn occasion_cells(row: &OccasionRecord) -> StoreResult<Cells> {
    Ok(vec![
        id(row.id.0, "occasion id")?,
        id(row.node.0, "node")?,
        opt_id(row.turn.map(|turn| turn.0), "turn number")?,
        opt_id(row.pass.map(|pass| pass.0), "pass id")?,
        body(row, "occasion record")?,
    ])
}

pub(crate) fn occasion_from(cols: &dyn Cols) -> StoreResult<OccasionRecord> {
    get_body(cols, 4, "occasion record")
}

pub(crate) fn exposure_cells(row: &ExposureRecord) -> StoreResult<Cells> {
    Ok(vec![
        id(row.id.0, "exposure id")?,
        opt_id(row.turn.map(|turn| turn.0), "turn number")?,
        body(row, "exposure record")?,
    ])
}

pub(crate) fn exposure_from(cols: &dyn Cols) -> StoreResult<ExposureRecord> {
    get_body(cols, 2, "exposure record")
}

pub(crate) fn command_cells(row: &CommandRecord) -> StoreResult<Cells> {
    Ok(vec![
        id(row.id.0, "command id")?,
        opt_id(row.turn.map(|turn| turn.0), "turn number")?,
        opt_id(row.pass.map(|pass| pass.0), "pass id")?,
        body(row, "command-log entry")?,
    ])
}

pub(crate) fn command_from(cols: &dyn Cols) -> StoreResult<CommandRecord> {
    get_body(cols, 3, "command-log entry")
}

pub(crate) fn request_cells(row: &RequestRecord) -> Cells {
    vec![text(&row.id.0), text(&row.reply)]
}

pub(crate) fn request_from(cols: &dyn Cols) -> StoreResult<RequestRecord> {
    Ok(RequestRecord {
        id: RequestId(text_at(cols, 0)?.to_owned()),
        reply: text_at(cols, 1)?.to_owned(),
    })
}

pub(crate) fn scope_cells(row: &ScopeRow) -> StoreResult<Cells> {
    Ok(vec![
        id(row.id.0, "scope id")?,
        text(&row.name),
        body(row, "scope")?,
    ])
}

pub(crate) fn scope_from(cols: &dyn Cols) -> StoreResult<ScopeRow> {
    get_body(cols, 2, "scope")
}

pub(crate) fn layer_cells(row: &LayerEntry) -> StoreResult<Cells> {
    Ok(vec![
        id(row.owner.0, "owner of an entry")?,
        id(row.scope.0, "scope of an entry")?,
        id(row.target.0, "target of an entry")?,
        real(row.weight, "weight of an entry of a scope")?,
    ])
}

pub(crate) fn layer_from(cols: &dyn Cols) -> StoreResult<LayerEntry> {
    Ok(LayerEntry {
        owner: NodeId(get_id(cols, 0)?),
        scope: ScopeId(get_id(cols, 1)?),
        target: NodeId(get_id(cols, 2)?),
        weight: get_real(cols, 3)?,
    })
}

pub(crate) fn record_cells(row: &RecordRow) -> StoreResult<Cells> {
    Ok(vec![
        id(row.node.0, "node of a record")?,
        id(row.scope.0, "scope of a record")?,
        body(row, "record of a scope")?,
    ])
}

pub(crate) fn record_from(cols: &dyn Cols) -> StoreResult<RecordRow> {
    get_body(cols, 2, "record of a scope")
}

pub(crate) fn view_wide_cells(row: &ViewWide) -> StoreResult<Cells> {
    Ok(vec![
        id(row.seat.0, "seat")?,
        body(row, "values of a seat")?,
    ])
}

pub(crate) fn view_wide_from(cols: &dyn Cols) -> StoreResult<ViewWide> {
    get_body(cols, 1, "values of a seat")
}

// ---------------------------------------------------------------------
// Any row.
// ---------------------------------------------------------------------

/// The values of any row, in the order of its table's columns.
pub(crate) fn cells(row: &Row) -> StoreResult<Cells> {
    match row {
        Row::StoreWide(r) => store_wide_cells(r),
        Row::Calibration(r) => calibration_cells(r),
        Row::Meta(r) => Ok(meta_cells(&r.key, &r.value)),
        Row::ElementVersion(r) => element_version_cells(r),
        Row::ElementNode(r) => element_node_cells(r),
        Row::ElementVector(r) => element_vector_cells(r.node, &r.vector),
        Row::Weight(r) => weight_cells(r),
        Row::Trigger(r) => trigger_cells(r),
        Row::Situation(r) => situation_cells(r),
        Row::Document(r) => document_cells(r),
        Row::Chunk(r) => chunk_cells(r),
        Row::Word(r) => word_cells(r),
        Row::Pair(r) => pair_cells(r),
        Row::Session(r) => session_cells(r),
        Row::Turn(r) => turn_cells(r),
        Row::Action(r) => action_cells(r),
        Row::Point(r) => point_cells(r),
        Row::Report(r) => report_cells(r.owner, &r.report),
        Row::Round(r) => round_cells(r),
        Row::Rest(r) => rest_cells(r),
        Row::Pass(r) => pass_cells(r),
        Row::Occasion(r) => occasion_cells(r),
        Row::Exposure(r) => exposure_cells(r),
        Row::Command(r) => command_cells(r),
        Row::Request(r) => Ok(request_cells(r)),
        Row::Scope(r) => scope_cells(r),
        Row::Layer(r) => layer_cells(r),
        Row::Record(r) => record_cells(r),
        Row::ViewWide(r) => view_wide_cells(r),
    }
}

/// A row of a table from all its columns, in the table's order.
pub(crate) fn row_from(table: Table, cols: &dyn Cols) -> StoreResult<Row> {
    Ok(match table {
        Table::StoreWide => Row::StoreWide(store_wide_from(cols)?),
        Table::Calibration => Row::Calibration(calibration_from(cols)?),
        Table::Meta => Row::Meta(meta_from(cols)?),
        Table::ElementVersion => Row::ElementVersion(element_version_from(cols)?),
        Table::ElementNode => Row::ElementNode(element_node_from(cols)?),
        Table::ElementVector => Row::ElementVector(element_vector_from(cols)?),
        Table::Weight => Row::Weight(weight_from(cols)?),
        Table::Trigger => Row::Trigger(trigger_from(cols)?),
        Table::Situation => Row::Situation(situation_from(cols)?),
        Table::Document => Row::Document(document_from(cols)?),
        Table::Chunk => Row::Chunk(chunk_from(cols)?),
        Table::Word => Row::Word(word_from(cols)?),
        Table::Pair => Row::Pair(pair_from(cols)?),
        Table::Session => Row::Session(session_from(cols)?),
        Table::Turn => Row::Turn(turn_from(cols)?),
        Table::Action => Row::Action(action_from(cols)?),
        Table::Point => Row::Point(point_from(cols)?),
        Table::Report => Row::Report(report_from(cols)?),
        Table::Round => Row::Round(round_from(cols)?),
        Table::Rest => Row::Rest(rest_from(cols)?),
        Table::Pass => Row::Pass(pass_from(cols)?),
        Table::Occasion => Row::Occasion(occasion_from(cols)?),
        Table::Exposure => Row::Exposure(exposure_from(cols)?),
        Table::Command => Row::Command(command_from(cols)?),
        Table::Request => Row::Request(request_from(cols)?),
        Table::Scope => Row::Scope(scope_from(cols)?),
        Table::Layer => Row::Layer(layer_from(cols)?),
        Table::Record => Row::Record(record_from(cols)?),
        Table::ViewWide => Row::ViewWide(view_wide_from(cols)?),
    })
}

/// Checks one stored row against its own coding: it must be readable, and
/// written again it must give exactly the columns that are stored, so that
/// a key or lookup column cannot disagree with the row it leads to. Gives
/// what is wrong, if anything is.
pub(crate) fn check_stored(table: Table, cols: &dyn Cols) -> Option<String> {
    let row = match row_from(table, cols) {
        Ok(row) => row,
        Err(e) => return Some(e.to_string()),
    };
    let again = match cells(&row) {
        Ok(again) => again,
        Err(e) => return Some(e.to_string()),
    };
    if again.len() != cols.len() {
        return Some(format!(
            "the row has {} columns where {} belong",
            cols.len(),
            again.len()
        ));
    }
    for (index, cell) in again.iter().enumerate() {
        match cols.get(index) {
            Ok(stored) if cell.is(stored) => {}
            // A session's stack written by an older program holds fewer
            // parts: it agrees where it reads as the same.
            Ok(stored)
                if table == Table::Session
                    && index == SESSION_STACK
                    && same_stack(cell, stored) => {}
            Ok(_) => {
                return Some(format!(
                    "column {} ({}) does not agree with the row it belongs to",
                    index,
                    crate::schema::def(table).columns[index].name
                ));
            }
            Err(e) => return Some(e.to_string()),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row of values as the driver would hand it over.
    struct Stored(Cells);

    impl Cols for Stored {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn get(&self, index: usize) -> StoreResult<Value<'_>> {
            self.0
                .get(index)
                .map(Owned::as_value)
                .ok_or_else(|| StoreError::Corrupt(format!("no column {index}")))
        }
    }

    #[test]
    fn r31_2_a_session_keeps_its_stack_and_one_stored_before_the_stack_was_its_own_reads() {
        let entry = StackEntry {
            scope: ScopeId(4),
            mode: Some(mem_types::ScopeMode::Weights),
        };
        let row = SessionRow {
            id: SessionId("s".to_owned()),
            seat: ScopeId(7),
            stack: vec![entry],
            next_stack: Some(vec![entry]),
            own_stack: true,
            told: true,
            idle_told: Some(mem_types::RoundId(12)),
            heard: mem_types::Heard {
                missed: 2,
                rate: true,
                look: false,
                unrated: 1,
            },
            ..SessionRow::default()
        };
        let cells = session_cells(&row).unwrap();
        assert_eq!(session_from(&Stored(cells.clone())).unwrap(), row);
        let Owned::Text(line) = &cells[9] else {
            panic!("the stack is a body");
        };
        // A body of three parts, as it was written before a session kept
        // what it had been told: it reads as told nothing.
        let three = line
            .strip_suffix(",true,12,{\"missed\":2,\"rate\":true,\"look\":false,\"unrated\":1}]")
            .expect("the parts a session is told by")
            .to_owned()
            + "]";
        let mut earlier = cells.clone();
        earlier[9] = Owned::Text(three.clone());
        let read = session_from(&Stored(earlier.clone())).unwrap();
        assert!(read.own_stack);
        assert_eq!((read.told, read.idle_told), (false, None));
        // The shorter body is no fault in the store: the check of stored
        // rows takes it as it reads. A body that cannot be read is one.
        assert_eq!(check_stored(Table::Session, &Stored(cells.clone())), None);
        assert_eq!(check_stored(Table::Session, &Stored(earlier.clone())), None);
        let mut broken = earlier;
        broken[9] = Owned::Text(three.replacen('[', "", 1));
        assert!(check_stored(Table::Session, &Stored(broken)).is_some());
        // A body of two parts, as it was written before a session could
        // hold its stack as its own.
        let old = three
            .strip_suffix(",true]")
            .expect("the last part")
            .to_owned()
            + "]";
        let mut before = cells;
        before[9] = Owned::Text(old);
        let read = session_from(&Stored(before)).unwrap();
        assert!(!read.own_stack);
        assert_eq!(
            (read.stack, read.next_stack),
            (row.stack.clone(), row.next_stack.clone())
        );
        // A session told how to answer keeps that with no stack at all.
        let told = SessionRow {
            id: SessionId("t".to_owned()),
            told: true,
            ..SessionRow::default()
        };
        let cells = session_cells(&told).unwrap();
        assert_eq!(session_from(&Stored(cells)).unwrap(), told);
        // A session in the root with no stack keeps the column empty.
        let plain = SessionRow {
            id: SessionId("p".to_owned()),
            ..SessionRow::default()
        };
        let cells = session_cells(&plain).unwrap();
        assert!(matches!(cells[9], Owned::Null));
        assert_eq!(session_from(&Stored(cells)).unwrap(), plain);
    }

    #[test]
    fn r22_2_a_vector_is_four_bytes_a_number_little_endian() {
        let bytes = vector_bytes(&[1.0, -2.5, f32::MIN_POSITIVE]);
        assert_eq!(bytes.len(), 12);
        assert_eq!(
            &bytes[0..4],
            &[0x00, 0x00, 0x80, 0x3f],
            "1.0 as IEEE 754, low byte first"
        );
        assert_eq!(&bytes[4..8], &(-2.5_f32).to_le_bytes());
        let back = vector_values(&bytes, "test").unwrap();
        assert_eq!(back, [1.0, -2.5, f32::MIN_POSITIVE]);
        // Every bit pattern comes back, also those that are not numbers.
        let odd = [f32::NAN, -0.0, f32::INFINITY, f32::from_bits(0x7fc0_1234)];
        let back = vector_values(&vector_bytes(&odd), "test").unwrap();
        for (a, b) in odd.iter().zip(&back) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
        assert!(matches!(
            vector_values(&[0, 0, 0], "test"),
            Err(StoreError::Corrupt(_))
        ));
    }

    #[test]
    fn calibration_probes_come_back_and_damaged_bytes_are_corrupt_not_a_panic() {
        let probes = vec![
            MeaningVector {
                by: ComponentId::from("server http://h:1 model-ü 3"),
                values: vec![0.25, -1.0, 3.5],
            },
            MeaningVector {
                by: ComponentId::from(""),
                values: Vec::new(),
            },
        ];
        let bytes = probes_bytes(&probes).unwrap();
        assert_eq!(probes_from(&bytes).unwrap(), probes);
        assert_eq!(probes_from(&probes_bytes(&[]).unwrap()).unwrap(), []);
        // Every way of cutting the bytes short, and a tail too many.
        for cut in 0..bytes.len() {
            assert!(
                matches!(probes_from(&bytes[..cut]), Err(StoreError::Corrupt(_))),
                "cut at {cut}"
            );
        }
        let mut long = bytes.clone();
        long.push(0);
        assert!(matches!(probes_from(&long), Err(StoreError::Corrupt(_))));
        // A count far larger than the bytes that follow.
        assert!(matches!(
            probes_from(&[255, 255, 255, 255, 1, 0, 0, 0]),
            Err(StoreError::Corrupt(_))
        ));
    }

    #[test]
    fn r5_4_a_trigger_s_identity_is_its_type_form_and_pattern() {
        let specs = [
            TriggerSpec::Keyword("publish".into()),
            TriggerSpec::Path("notes/a*.md".into()),
            TriggerSpec::DocumentPath("notes/a*.md".into()),
            TriggerSpec::Tool("publish".into()),
            TriggerSpec::Time(RoundNo(40)),
            TriggerSpec::Time(RoundNo(u64::MAX)),
        ];
        let mut seen = Vec::new();
        for spec in &specs {
            let (code, form, pattern) = trigger_spec_cells(spec);
            assert_eq!(&trigger_spec_from(code, form, &pattern).unwrap(), spec);
            seen.push((code, form, pattern));
        }
        let count = seen.len();
        seen.sort();
        seen.dedup();
        assert_eq!(
            seen.len(),
            count,
            "different triggers, different identities"
        );
        for (code, form, pattern) in [
            (3, 0, "+4"),
            (3, 0, ""),
            (3, 0, "x"),
            (0, 1, "a"),
            (9, 0, "a"),
        ] {
            assert!(
                matches!(
                    trigger_spec_from(code, form, pattern),
                    Err(StoreError::Corrupt(_))
                ),
                "{code} {form} {pattern:?}"
            );
        }
    }

    #[test]
    fn the_small_codes_rise_in_the_order_of_what_they_stand_for() {
        assert!(word_kind_code(WordKind::Word) < word_kind_code(WordKind::Identifying));
        assert!(WordKind::Word < WordKind::Identifying);
        let element = Holder::Element(NodeId(9));
        let chunk = Holder::Chunk(ChunkId(4));
        assert!(element < chunk);
        assert!(holder_cells(element).0 < holder_cells(chunk).0);
        let turn = ReportOwner::Turn(TurnNo(9));
        let pass = ReportOwner::Pass(PassId(2));
        assert!(turn < pass);
        assert!(report_owner_cells(turn).0 < report_owner_cells(pass).0);
    }

    #[test]
    fn r4_a_number_that_is_not_finite_is_refused_wherever_it_sits() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let weight = WeightEntry {
                weight: bad,
                ..WeightEntry::default()
            };
            assert!(matches!(
                weight_cells(&weight),
                Err(StoreError::Constraint(_))
            ));
            // In a body, where JSON has no way to write it.
            let node = ElementNode {
                settle_base: bad,
                ..ElementNode::default()
            };
            assert!(matches!(
                element_node_cells(&node),
                Err(StoreError::Constraint(_))
            ));
            // In a field that may be empty, where it would come back empty.
            let occasion = OccasionRecord {
                share: Some(bad),
                ..OccasionRecord::default()
            };
            assert!(matches!(
                occasion_cells(&occasion),
                Err(StoreError::Constraint(_))
            ));
        }
    }

    #[test]
    fn an_id_above_the_greatest_the_store_holds_is_refused_not_wrapped() {
        assert_eq!(id_param(MAX_ID), Some(i64::MAX));
        assert_eq!(id_param(MAX_ID + 1), None);
        let weight = WeightEntry {
            owner: NodeId(MAX_ID + 1),
            ..WeightEntry::default()
        };
        assert!(matches!(
            weight_cells(&weight),
            Err(StoreError::Constraint(_))
        ));
        let greatest = WeightEntry {
            owner: NodeId(MAX_ID),
            target: NodeId(MAX_ID),
            ..WeightEntry::default()
        };
        let cells = weight_cells(&greatest).unwrap();
        assert_eq!(weight_from(&Stored(cells)).unwrap(), greatest);
    }

    #[test]
    fn a_whole_number_that_is_not_an_id_keeps_all_its_bits() {
        let rest = RestRow {
            node: NodeId(1),
            session: SessionId::from("s"),
            rest_until: u64::MAX,
        };
        let cells = rest_cells(&rest).unwrap();
        assert_eq!(rest_from(&Stored(cells)).unwrap(), rest);
    }

    #[test]
    fn a_column_of_the_wrong_class_is_corrupt_not_a_panic() {
        let good = weight_cells(&WeightEntry::default()).unwrap();
        for index in 0..good.len() {
            for wrong in [
                Owned::Null,
                Owned::Text("x".into()),
                Owned::Blob(vec![1]),
                Owned::Int(-7),
                Owned::Real(0.5),
            ] {
                let mut cells = good.clone();
                let same_class =
                    std::mem::discriminant(&cells[index]) == std::mem::discriminant(&wrong);
                cells[index] = wrong;
                let read = weight_from(&Stored(cells));
                if same_class {
                    continue;
                }
                assert!(
                    matches!(read, Err(StoreError::Corrupt(_))),
                    "{index}: {read:?}"
                );
            }
        }
        // A flag that is neither 0 nor 1, an id below 0.
        let mut cells = good.clone();
        cells[5] = Owned::Int(2);
        assert!(matches!(
            weight_from(&Stored(cells)),
            Err(StoreError::Corrupt(_))
        ));
        let mut cells = good.clone();
        cells[0] = Owned::Int(-1);
        assert!(matches!(
            weight_from(&Stored(cells)),
            Err(StoreError::Corrupt(_))
        ));
        // A row with a column missing.
        let mut cells = good;
        cells.pop();
        assert!(matches!(
            weight_from(&Stored(cells)),
            Err(StoreError::Corrupt(_))
        ));
        // A body that is not a record.
        let broken = Stored(vec![Owned::Int(1), Owned::Text("{not json".into())]);
        assert!(matches!(
            element_node_from(&broken),
            Err(StoreError::Corrupt(_))
        ));
    }

    #[test]
    fn a_stored_row_is_checked_against_its_own_coding() {
        let occasion = OccasionRecord {
            id: mem_types::OccasionId(5),
            node: NodeId(3),
            turn: Some(TurnNo(2)),
            ..OccasionRecord::default()
        };
        let good = occasion_cells(&occasion).unwrap();
        assert_eq!(check_stored(Table::Occasion, &Stored(good.clone())), None);
        // The lookup column says another node than the body does.
        let mut moved = good.clone();
        moved[1] = Owned::Int(4);
        let found = check_stored(Table::Occasion, &Stored(moved)).unwrap();
        assert!(found.contains("node"), "{found}");
        let mut unreadable = good;
        unreadable[4] = Owned::Text("[]".into());
        assert!(check_stored(Table::Occasion, &Stored(unreadable)).is_some());
    }

    #[test]
    fn a_pair_is_written_with_its_lower_node_first() {
        let cells = pair_cells(&PairRow {
            a: NodeId(7),
            b: NodeId(3),
            nearness: 0.8,
            last_drawn: None,
        })
        .unwrap();
        let back = pair_from(&Stored(cells)).unwrap();
        assert_eq!((back.a, back.b), (NodeId(3), NodeId(7)));
    }
}
