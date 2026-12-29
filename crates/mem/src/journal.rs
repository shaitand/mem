// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The journal of hook events (SPEC.md section 22.4): what a hook leaves
//! in the store's folder when the store process did not take its event in
//! time, for the store process to take up before it serves anything later.
//!
//! One entry is one file in the folder `journal` of the store. Its name
//! begins with the moment of the event, so the names in order are the
//! events in order. An entry is written whole under another name and then
//! moved into place, so a reader never meets half of one.

use serde_json::{Value, json};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The folder of the journal among a store's own files.
pub const FOLDER: &str = "journal";

/// How many entries a journal holds at most (`JOURNAL_MAX`). A hook that
/// finds it full leaves its event out.
pub const MOST: usize = 4096;

/// How long an entry is kept (`JOURNAL_KEEP`), in milliseconds: one that is
/// older when the store process comes to it is dropped and counted.
pub const KEPT_FOR_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// What every entry's file name ends with.
const ENDING: &str = ".json";

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// The moment now, in milliseconds since 1970.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// One event of a hook, as it was when it happened.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// A name no other entry of this machine has. The requests that must
    /// be done once carry it in their ids, so that the hook and the store
    /// process can both make them and the store does each once.
    pub id: String,
    /// The event, as the command line names it.
    pub event: String,
    /// When the event happened, in milliseconds since 1970.
    pub at_ms: u64,
    /// How long the session's transcript was then, in bytes, where the
    /// event names a transcript.
    pub transcript_len: Option<u64>,
    /// Where the session sits, as the hook's own surroundings said at the
    /// event: the store process has other surroundings.
    pub seat: Value,
    /// The input the harness gave the hook.
    pub input: Value,
}

impl Entry {
    /// An entry for an event that happens now.
    pub fn new(event: &str, input: &Value, seat: Value) -> Entry {
        let at_ms = now_ms();
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        // A transcript that is named and not yet written has no length:
        // whatever it holds later came after the event.
        let transcript_len = input["transcript_path"]
            .as_str()
            .map(|path| std::fs::metadata(path).map_or(0, |file| file.len()));
        Entry {
            id: format!("j{}-{at_ms}-{nanos}-{count}", std::process::id()),
            event: event.to_owned(),
            at_ms,
            transcript_len,
            seat,
            input: input.clone(),
        }
    }

    fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "event": self.event,
            "at_ms": self.at_ms,
            "transcript_len": self.transcript_len,
            "seat": self.seat,
            "input": self.input,
        })
    }

    fn from_value(value: &Value) -> Option<Entry> {
        let id = value["id"].as_str()?;
        // The id goes into file names and request ids: nothing but what
        // this program writes there is taken.
        if id.is_empty()
            || id.len() > 96
            || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return None;
        }
        Some(Entry {
            id: id.to_owned(),
            event: value["event"].as_str()?.to_owned(),
            at_ms: value["at_ms"].as_u64()?,
            transcript_len: value["transcript_len"].as_u64(),
            seat: value.get("seat").cloned().unwrap_or(Value::Null),
            input: value
                .get("input")
                .filter(|input| input.is_object())?
                .clone(),
        })
    }

    /// The name of the entry's file: the moment first, so that names in
    /// order are events in order.
    pub(crate) fn file_name(&self) -> String {
        format!("{:013}-{}{ENDING}", self.at_ms, self.id)
    }
}

/// The journal's folder in a store's folder.
pub fn folder_of(store: &Path) -> PathBuf {
    store.join(FOLDER)
}

/// The entries that wait in a store's folder, oldest first.
pub fn waiting(store: &Path) -> Vec<PathBuf> {
    let Ok(listed) = std::fs::read_dir(folder_of(store)) else {
        return Vec::new();
    };
    let mut entries: Vec<PathBuf> = listed
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| !name.starts_with('.') && name.ends_with(ENDING))
        })
        .collect();
    entries.sort();
    entries
}

/// Whether any entry waits. Asked before every request, so it does as
/// little as it can: a store with no journal folder has none.
pub fn any(store: &Path) -> bool {
    std::fs::read_dir(folder_of(store)).is_ok_and(|listed| {
        listed.filter_map(Result::ok).any(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| !name.starts_with('.') && name.ends_with(ENDING))
        })
    })
}

/// Writes an entry into a store's journal. Gives `false`, and writes
/// nothing, when the entry is longer than `max_bytes` or the journal is
/// full.
pub fn write(store: &Path, entry: &Entry, max_bytes: u64) -> io::Result<bool> {
    let mut line = entry.to_value().to_string();
    line.push('\n');
    if u64::try_from(line.len()).unwrap_or(u64::MAX) > max_bytes {
        return Ok(false);
    }
    let folder = folder_of(store);
    std::fs::create_dir_all(&folder)?;
    if waiting(store).len() >= MOST {
        return Ok(false);
    }
    let name = entry.file_name();
    let unfinished = folder.join(format!(".{name}.tmp"));
    {
        let mut file = std::fs::File::create(&unfinished)?;
        file.write_all(line.as_bytes())?;
        // On the disk before it has its name: an entry that can be seen
        // is whole, whatever happens to the machine.
        file.sync_all()?;
    }
    match std::fs::rename(&unfinished, folder.join(name)) {
        Ok(()) => Ok(true),
        Err(error) => {
            let _ = std::fs::remove_file(&unfinished);
            Err(error)
        }
    }
}

/// What a waiting file turned out to hold.
#[derive(Debug, PartialEq)]
pub enum Found {
    /// An entry.
    Entry(Entry),
    /// Nothing any more: its hook came to the end of its work and took
    /// it away.
    Gone,
    /// Something that is no entry.
    NoEntry,
}

/// What a waiting file holds. One that another program has open for a
/// moment is tried again before it is given up as no entry.
pub fn find(path: &Path) -> Found {
    let mut tries = 0;
    let bytes = loop {
        match std::fs::read(path) {
            Ok(bytes) => break bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Found::Gone,
            Err(_) if tries < 3 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(_) => return Found::NoEntry,
        }
    };
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| Entry::from_value(&value))
        .map_or(Found::NoEntry, Found::Entry)
}

/// The entry in a file, or `None` when the file does not hold one.
pub fn read(path: &Path) -> Option<Entry> {
    match find(path) {
        Found::Entry(entry) => Some(entry),
        Found::Gone | Found::NoEntry => None,
    }
}

/// Takes an entry's file away.
pub fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Takes an entry away from a store's journal, if it is still there.
pub fn remove_entry(store: &Path, entry: &Entry) {
    remove(&folder_of(store).join(entry.file_name()));
}

/// Takes away what a writer that died left half written, once it is
/// plainly not being written any more.
pub fn sweep(store: &Path) {
    let Ok(listed) = std::fs::read_dir(folder_of(store)) else {
        return;
    };
    for entry in listed.filter_map(Result::ok) {
        let unfinished = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with('.') && name.ends_with(".tmp"));
        let old = entry
            .metadata()
            .ok()
            .and_then(|file| file.modified().ok())
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age.as_secs() >= 60);
        if unfinished && old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "mem-journal-{name}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("a folder for the test");
        folder
    }

    fn entry_at(at_ms: u64, session: &str) -> Entry {
        let mut entry = Entry::new(
            "post-tool",
            &json!({ "session_id": session, "tool_name": "Read" }),
            json!({ "stack": ["p"] }),
        );
        entry.at_ms = at_ms;
        entry
    }

    #[test]
    fn r22_4_an_entry_is_read_back_as_it_was_written_and_entries_come_oldest_first() {
        let store = store("order");
        assert!(!any(&store));
        assert!(waiting(&store).is_empty());
        let late = entry_at(2_000, "s");
        let early = entry_at(1_000, "s");
        assert!(write(&store, &late, 1 << 20).expect("written"));
        assert!(write(&store, &early, 1 << 20).expect("written"));
        assert!(any(&store));
        let found = waiting(&store);
        assert_eq!(found.len(), 2);
        assert_eq!(read(&found[0]), Some(early.clone()));
        assert_eq!(read(&found[1]), Some(late.clone()));
        // Two entries are never one, whatever the moment.
        assert_ne!(early.id, late.id);
        remove_entry(&store, &early);
        assert_eq!(waiting(&store).len(), 1);
        remove(&found[1]);
        assert!(!any(&store));
        let _ = std::fs::remove_dir_all(store);
    }

    #[test]
    fn r22_4_an_entry_too_long_is_left_out_and_a_file_that_is_no_entry_is_none() {
        let store = store("bounds");
        let entry = entry_at(1_000, "s");
        assert!(!write(&store, &entry, 16).expect("no error"));
        assert!(!any(&store));
        // What is not an entry is not read as one: a file of something
        // else, an entry with no input, an id that is not this program's.
        let folder = folder_of(&store);
        std::fs::create_dir_all(&folder).expect("the folder");
        let odd = folder.join("0000000000001-x.json");
        std::fs::write(&odd, b"not json").expect("written");
        assert_eq!(read(&odd), None);
        std::fs::write(&odd, br#"{"id":"a","event":"stop","at_ms":1}"#).expect("written");
        assert_eq!(read(&odd), None);
        std::fs::write(
            &odd,
            br#"{"id":"../a","event":"stop","at_ms":1,"input":{}}"#,
        )
        .expect("written");
        assert_eq!(read(&odd), None);
        std::fs::write(&odd, br#"{"id":"a-1","event":"stop","at_ms":1,"input":{}}"#)
            .expect("written");
        assert_eq!(read(&odd).map(|entry| entry.id), Some("a-1".to_owned()));
        // A half-written file is no entry, and is not listed.
        std::fs::write(folder.join(".0000000000002-y.json.tmp"), b"{").expect("written");
        assert_eq!(waiting(&store), vec![odd]);
        // One just written is left alone: its writer may be alive.
        sweep(&store);
        assert!(folder.join(".0000000000002-y.json.tmp").exists());
        let _ = std::fs::remove_dir_all(store);
    }

    #[test]
    fn r22_4_a_full_journal_takes_no_more() {
        let store = store("full");
        let folder = folder_of(&store);
        std::fs::create_dir_all(&folder).expect("the folder");
        for n in 0..MOST {
            std::fs::write(folder.join(format!("{n:013}-f{n}.json")), b"{}").expect("written");
        }
        assert!(!write(&store, &entry_at(9, "s"), 1 << 20).expect("no error"));
        assert_eq!(waiting(&store).len(), MOST);
        let _ = std::fs::remove_dir_all(store);
    }
}
