// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! What the program does with files: the allowed folders, reading a
//! document, the export format, and the `file_contains` checks a turn
//! close tests (SPEC.md sections 12, 18, 22.1 and 30.4).

use mem_core::triggers::{glob_match, normal_path};
use mem_types::{
    Config, ContentHash, ErrorCode, MemError, MemResult, Row, Store, StoreError, Table,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

/// The first line of an export.
const EXPORT_FORMAT: u64 = 1;

/// A JSON value as one text that is the same however its keys were
/// ordered: what two processes compare to tell that they were given the
/// same arguments.
pub fn canonical_text(value: &Value) -> String {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let ordered: BTreeMap<&String, Value> = map
                    .iter()
                    .map(|(key, value)| (key, sorted(value)))
                    .collect();
                let mut out = Map::new();
                for (key, value) in ordered {
                    out.insert(key.clone(), value);
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    sorted(value).to_string()
}

/// The normal form of a path on this machine (section 5.4).
pub fn normal(path: &str, working_folder: Option<&str>) -> String {
    normal_path(path, working_folder, cfg!(windows))
}

/// A path made whole against the working folder and left in the case it
/// was written in: the name a new file or folder is made under. Its
/// normal form, which is what is compared, may differ from it in case.
pub fn as_written(path: &str, working_folder: Option<&str>) -> String {
    normal_path(path, working_folder, false)
}

/// The allowed folders in normal form: those the configuration lists, or
/// the working folder where it lists none (section 30.4).
pub fn allowed_folders(config: &Config, working_folder: Option<&str>) -> Vec<String> {
    if config.allowed_folders.is_empty() {
        return working_folder
            .map(|folder| normal(folder, None))
            .into_iter()
            .collect();
    }
    config
        .allowed_folders
        .iter()
        .map(|folder| normal(folder, working_folder))
        .collect()
}

fn lies_in(folder: &str, path: &str) -> bool {
    let folder = folder.trim_end_matches('/');
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// A path with every link in it followed, in normal form: of the file
/// where it exists, else of its folder with its name.
fn real(path: &str) -> Option<String> {
    let given = Path::new(path);
    let found = match std::fs::canonicalize(given) {
        Ok(found) => found,
        Err(_) => std::fs::canonicalize(given.parent()?)
            .ok()?
            .join(given.file_name()?),
    };
    let text = found.to_string_lossy().into_owned();
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned(),
    };
    Some(normal(&text, None))
}

/// Whether a path in normal form lies inside one of the allowed folders,
/// both as it is written and with its links followed: a link inside an
/// allowed folder does not lead the program out of it.
pub fn is_allowed(path: &str, allowed: &[String]) -> bool {
    if !allowed.iter().any(|folder| lies_in(folder, path)) {
        return false;
    }
    match real(path) {
        None => true,
        Some(found) => allowed.iter().any(|folder| {
            let folder = real(folder).unwrap_or_else(|| folder.clone());
            lies_in(&folder, &found)
        }),
    }
}

fn bad(message: impl Into<String>) -> MemError {
    MemError::refused(ErrorCode::BadArgument, message)
}

/// The text of a document and the hash of its file (section 18): refused
/// when it is not a file, is over `DOC_MAX`, or is not valid UTF-8.
pub fn read_document(path: &str, doc_max: u64) -> MemResult<(String, ContentHash)> {
    let meta = std::fs::metadata(path).map_err(|error| bad(format!("{path}: {error}")))?;
    if !meta.is_file() {
        return Err(bad(format!("{path} is not a file")));
    }
    if meta.len() > doc_max {
        return Err(MemError::refused(
            ErrorCode::TooLarge,
            format!("{path} is over DOC_MAX ({doc_max} bytes)"),
        ));
    }
    let bytes = std::fs::read(path).map_err(|error| bad(format!("{path}: {error}")))?;
    let file_hash = ContentHash::of_bytes(&bytes);
    let text = String::from_utf8(bytes).map_err(|_| bad(format!("{path} is not valid UTF-8")))?;
    Ok((text, file_hash))
}

/// The hash of a file, if it can be read.
pub fn hash_of(path: &str) -> Option<ContentHash> {
    std::fs::read(path)
        .ok()
        .map(|bytes| ContentHash::of_bytes(&bytes))
}

fn io_error(path: &str, error: &std::io::Error) -> MemError {
    bad(format!("{path}: {error}"))
}

/// Writes every row of a store to a new file, one record on a line, as it
/// stood at one moment. The first line says which format it is.
pub fn export(store: &dyn Store, path: &str, batch: usize) -> MemResult<u64> {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| io_error(path, &error))?;
    let mut out = BufWriter::new(file);
    let written = (|| -> MemResult<u64> {
        let txn = store.begin_read()?;
        writeln!(out, "{}", json!({ "mem_export": EXPORT_FORMAT }))
            .map_err(|error| io_error(path, &error))?;
        let mut rows = 0u64;
        for table in Table::ALL {
            let mut offset = 0u64;
            loop {
                let page = txn.scan(table, offset, batch)?;
                for row in &page {
                    let line = serde_json::to_string(row)
                        .map_err(|error| bad(format!("a row does not print: {error}")))?;
                    writeln!(out, "{line}").map_err(|error| io_error(path, &error))?;
                }
                rows += page.len() as u64;
                offset += page.len() as u64;
                if page.len() < batch {
                    break;
                }
            }
        }
        out.flush().map_err(|error| io_error(path, &error))?;
        Ok(rows)
    })();
    if written.is_err() {
        drop(out);
        let _ = std::fs::remove_file(path);
    }
    written
}

/// Reads an export into a store that holds nothing, in batches. A store
/// that holds anything is refused with `store_not_empty`; the rows a new
/// store starts with (its store-wide row and its calibration) are not
/// "anything", and the export's take their place.
pub fn import(store: &dyn Store, path: &str, batch: usize) -> MemResult<u64> {
    {
        let txn = store.begin_read()?;
        for table in Table::ALL {
            if matches!(table, Table::StoreWide | Table::Calibration | Table::Meta) {
                continue;
            }
            if txn.count(table)? > 0 {
                return Err(MemError::refused(
                    ErrorCode::StoreNotEmpty,
                    "the store already holds something",
                ));
            }
        }
    }
    let mut rows = 0u64;
    let mut pending: Vec<Row> = Vec::with_capacity(batch);
    let put = |pending: &mut Vec<Row>| -> MemResult<()> {
        if pending.is_empty() {
            return Ok(());
        }
        let mut txn = store.begin_write()?;
        for row in pending.iter() {
            txn.put_row(row)?;
        }
        txn.commit()?;
        pending.clear();
        Ok(())
    };
    each_row(path, |row| {
        pending.push(row);
        rows += 1;
        if pending.len() >= batch {
            put(&mut pending)?;
        }
        Ok(())
    })?;
    put(&mut pending)?;
    Ok(rows)
}

/// Reads an export, a row at a time. A file that is no export of this
/// program's is refused, and a line that is no row is an error that names
/// the line.
fn each_row(path: &str, mut each: impl FnMut(Row) -> MemResult<()>) -> MemResult<()> {
    let file = std::fs::File::open(path).map_err(|error| io_error(path, &error))?;
    let mut lines = BufReader::new(file).lines();
    let first = lines
        .next()
        .transpose()
        .map_err(|error| io_error(path, &error))?
        .unwrap_or_default();
    let format = serde_json::from_str::<Value>(&first)
        .ok()
        .and_then(|value| value["mem_export"].as_u64());
    if format != Some(EXPORT_FORMAT) {
        return Err(bad(format!("{path} is not an export this program reads")));
    }
    for (number, line) in lines.enumerate() {
        let line = line.map_err(|error| io_error(path, &error))?;
        if line.trim().is_empty() {
            continue;
        }
        let row: Row = serde_json::from_str(&line).map_err(|error| {
            MemError::Store(StoreError::Corrupt(format!(
                "{path}, line {}: {error}",
                number + 2
            )))
        })?;
        each(row)?;
    }
    Ok(())
}

/// Every row of an export (section 31.2: `mem store join` reads the store
/// it joins from its export).
pub fn read_rows(path: &str) -> MemResult<Vec<Row>> {
    let mut rows = Vec::new();
    each_row(path, |row| {
        rows.push(row);
        Ok(())
    })?;
    Ok(rows)
}

/// Tests the `file_contains` checks of a turn (section 12): each over the
/// files inside the allowed folders that an action of the turn touched and
/// that match its glob. A file not touched in the turn is not read. Gives,
/// by element id, `made`, `not_made`, or `not_evaluated` where no such
/// file could be read or the pattern is not one.
///
/// `asked` is what the store process answered: `checks` (each with `id`,
/// `glob` and `regex`), `touched` and `allowed`, the paths in normal form.
pub fn test_checks(asked: &Value, doc_max: u64, regex_max: u64) -> Value {
    let texts = |key: &str| -> Vec<String> {
        asked[key]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let touched = texts("touched");
    let allowed = texts("allowed");
    let mut results = Map::new();
    for check in asked["checks"].as_array().into_iter().flatten() {
        let (Some(id), Some(glob), Some(pattern)) = (
            check["id"].as_str(),
            check["glob"].as_str(),
            check["regex"].as_str(),
        ) else {
            continue;
        };
        let too_long = u64::try_from(pattern.chars().count()).unwrap_or(u64::MAX) > regex_max;
        let compiled = if too_long {
            None
        } else {
            regex::Regex::new(pattern).ok()
        };
        let mut read_any = false;
        let mut made = false;
        if let Some(compiled) = &compiled {
            for path in &touched {
                if !glob_match(glob, path) || !is_allowed(path, &allowed) {
                    continue;
                }
                if let Ok((text, _)) = read_document(path, doc_max) {
                    read_any = true;
                    if compiled.is_match(&text) {
                        made = true;
                        break;
                    }
                }
            }
        }
        let result = match (read_any, made) {
            (_, true) => "made",
            (true, false) => "not_made",
            (false, false) => "not_evaluated",
        };
        results.insert(id.to_owned(), json!(result));
    }
    Value::Object(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r30_2_the_same_arguments_give_the_same_text_whatever_their_order() {
        let a = json!({ "b": 1, "a": { "y": [1, { "q": 1, "p": 2 }], "x": null } });
        let b: Value =
            serde_json::from_str(r#"{"a":{"x":null,"y":[1,{"p":2,"q":1}]},"b":1}"#).expect("json");
        assert_eq!(canonical_text(&a), canonical_text(&b));
        assert_ne!(canonical_text(&a), canonical_text(&json!({ "b": 2 })));
    }

    #[test]
    fn r30_4_only_paths_inside_an_allowed_folder_are_allowed() {
        let allowed = vec!["/work/notes".to_owned()];
        assert!(is_allowed("/work/notes/a.md", &allowed));
        assert!(is_allowed("/work/notes/deep/a.md", &allowed));
        assert!(!is_allowed("/work/notes", &allowed));
        assert!(!is_allowed("/work/notes-old/a.md", &allowed));
        assert!(!is_allowed("/work/other/a.md", &allowed));
        assert!(!is_allowed("/work/notes/a.md", &[]));
    }

    #[test]
    fn r30_4_with_no_folder_listed_the_working_folder_is_the_allowed_one() {
        let config = Config::default();
        assert_eq!(allowed_folders(&config, None), Vec::<String>::new());
        let listed = allowed_folders(&config, Some("/work/here"));
        assert_eq!(listed.len(), 1);
        assert!(is_allowed(&normal("x.md", Some("/work/here")), &listed));
    }
}
