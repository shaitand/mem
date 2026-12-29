// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Reading a transcript file again and again as it grows (SPEC.md
//! section 11, "When reports are sent"; section 30.5).
//!
//! Before every point and every memory command the client sends the
//! report for all replies complete so far. A hook is a new process each
//! time, and a turn can have dozens of them, so the reader keeps its
//! place:
//!
//! - **The position** is a byte offset into the transcript file: the end
//!   of the last whole line taken. It is kept, with the replies of the
//!   turn so far, in a small state file the caller names. Each call reads
//!   only the bytes after it.
//! - **A line still being written** (no line break yet) is not taken and
//!   the position stays before it, unless it is already a whole record.
//! - **A repeated call is harmless.** With no new bytes nothing changes:
//!   the same replies, the same numbers, the same report, and the report
//!   is marked as unchanged.
//! - **The state file is only a short cut.** The hash of the file's first
//!   bytes is kept beside the position; when the file is shorter than the
//!   position or begins differently, it is another file and is read from
//!   its start. When the state file is lost or cannot be used, the
//!   transcript is read from its start and gives the same reply numbers.
//!   It is written under a name of its own and moved into place, so two
//!   hooks at once leave one whole state, not a mixed one.
//!
//! Where the turn begins: at the reply after the last input in the
//! transcript, or where the caller marked it ([`Reader::begin_turn`]) when
//! it opened the turn. Steps are numbered from 1 from there (section 4).

use crate::methods::{auto_method, named_method};
use crate::report::{ReportError, build_report};
use crate::transcript::{Changes, ModelReply, ReadOptions, Transcript};
use mem_types::{AttentionReport, AttentionSetting, BuiltinMethod, ContentHash, ReportSubject};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The version of the state file's form. A state of another version is
/// not used.
pub const STATE_VERSION: u32 = 1;

/// How many of the transcript's first bytes are hashed to know the file
/// again.
pub const HEAD_BYTES: u64 = 4096;

/// How much of the file is read at a time.
const CHUNK: usize = 64 * 1024;

/// Why a transcript or a state file could not be read or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadError {
    /// The transcript file could not be opened or read.
    Transcript {
        /// The file.
        path: PathBuf,
        /// What the system said.
        message: String,
    },
    /// The state file could not be written.
    State {
        /// The file.
        path: PathBuf,
        /// What the system said.
        message: String,
    },
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Transcript { path, message } => {
                write!(
                    f,
                    "cannot read the transcript {}: {message}",
                    path.display()
                )
            }
            ReadError::State { path, message } => {
                write!(
                    f,
                    "cannot write the reader's state {}: {message}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for ReadError {}

/// The method `auto` took for a turn, kept so that every report of the
/// turn uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnMethod {
    /// The first reply of the turn it was taken for.
    pub first_reply: u64,
    /// The method.
    pub method: BuiltinMethod,
}

/// What the reader keeps between calls.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderState {
    /// The version of this form.
    pub version: u32,
    /// How many of the file's first bytes the hash is of.
    pub head_len: u64,
    /// The hash of those bytes; none while nothing has been read.
    pub head_hash: Option<ContentHash>,
    /// The transcript as read so far, with its position.
    pub transcript: Transcript,
    /// The first reply of the turn, where the caller marked it.
    pub turn_mark: Option<u64>,
    /// The method `auto` took for the turn.
    pub turn_method: Option<TurnMethod>,
    /// The hash of the last report built, to tell a caller that a report
    /// is the one it already had.
    pub last_report: Option<ContentHash>,
}

impl Default for ReaderState {
    fn default() -> Self {
        ReaderState {
            version: STATE_VERSION,
            head_len: 0,
            head_hash: None,
            transcript: Transcript::new(),
            turn_mark: None,
            turn_method: None,
            last_report: None,
        }
    }
}

impl ReaderState {
    /// Whether the state can be used: it is of this version and its parts
    /// agree with each other.
    pub fn is_sound(&self) -> bool {
        let position = self.transcript.position();
        self.version == STATE_VERSION
            && self.transcript.is_sound()
            && self.head_len == position.min(HEAD_BYTES)
            && self.head_hash.is_some() == (self.head_len > 0)
            && self
                .turn_mark
                .is_none_or(|mark| mark >= 1 && mark <= self.transcript.last_reply() + 1)
    }

    /// The state kept in a file. A file that is missing, cannot be read,
    /// is not a state or is not sound gives the state of a reader that
    /// has read nothing: the transcript is then read from its start.
    pub fn load(path: &Path) -> ReaderState {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<ReaderState>(&bytes).ok())
            .filter(ReaderState::is_sound)
            .unwrap_or_default()
    }
}

/// What one call to [`Reader::advance`] read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Advance {
    /// The replies first met in this call, the replies that gained a
    /// record, and the inputs met.
    pub changes: Changes,
    /// How many bytes were taken.
    pub bytes: u64,
    /// Whether the file was found to be another one and read from its
    /// start.
    pub restarted: bool,
    /// Whether a line still being written was left for the next call.
    pub partial_line: bool,
    /// The number of the last reply in the transcript: what a request
    /// carries as the reply that made the call (section 30.1).
    pub last_reply: u64,
}

/// The report of the turn so far, and what a client needs beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnReport {
    /// The report. `None` under `auto` while no method measures the turn:
    /// there is nothing to report, and a turn with no report is
    /// unmeasured (section 11).
    pub report: Option<AttentionReport>,
    /// The method the report is in.
    pub method: Option<BuiltinMethod>,
    /// The number of the turn's first reply.
    pub first_reply: u64,
    /// The number of the last reply in the transcript.
    pub last_reply: u64,
    /// Whether the report differs from the last one built. A report that
    /// is unchanged need not be sent again; sending it again does no
    /// harm.
    pub changed: bool,
}

/// A transcript file being followed.
#[derive(Clone, Debug)]
pub struct Reader {
    transcript_path: PathBuf,
    state_path: Option<PathBuf>,
    options: ReadOptions,
    state: ReaderState,
}

/// Counts the state files this process has written, for their names.
static WRITES: AtomicU64 = AtomicU64::new(0);

/// The error for a failure on the transcript file.
fn transcript_error(path: &Path, error: std::io::Error) -> ReadError {
    ReadError::Transcript {
        path: path.to_path_buf(),
        message: error.to_string(),
    }
}

/// The hash of the file's first `len` bytes. `None` when the file is
/// shorter.
fn head_hash(file: &mut File, len: u64) -> std::io::Result<Option<ContentHash>> {
    let len = usize::try_from(len.min(HEAD_BYTES)).unwrap_or(0);
    let mut head = vec![0u8; len];
    file.seek(SeekFrom::Start(0))?;
    let mut filled = 0;
    while filled < len {
        match file.read(&mut head[filled..])? {
            0 => return Ok(None),
            n => filled += n,
        }
    }
    Ok(Some(ContentHash::of_bytes(&head)))
}

/// The state file for a transcript, in a folder the caller chooses: a
/// name made from the hash of the transcript's path, so that it holds
/// nothing of the path itself and two transcripts never share one.
pub fn state_file_for(folder: &Path, transcript: &Path) -> PathBuf {
    let hash = ContentHash::of_text(&transcript.to_string_lossy());
    let short = hash.as_str().get(..32).unwrap_or(hash.as_str());
    folder.join(format!("transcript-{short}.json"))
}

/// Reads a whole transcript file, keeping every reply.
pub fn read_file(path: &Path, options: &ReadOptions) -> Result<Transcript, ReadError> {
    let mut file = File::open(path).map_err(|e| transcript_error(path, e))?;
    let mut transcript = Transcript::new();
    let mut chunk = vec![0u8; CHUNK];
    loop {
        match file
            .read(&mut chunk)
            .map_err(|e| transcript_error(path, e))?
        {
            0 => break,
            n => {
                transcript.feed(chunk.get(..n).unwrap_or_default(), options);
            }
        }
    }
    transcript.finish(options);
    Ok(transcript)
}

impl Reader {
    /// Follows a transcript file. With a state file, the reading goes on
    /// from where the last call left it; with none, or with one that
    /// cannot be used, from the start of the transcript. Opening reads
    /// nothing of the transcript: [`Reader::advance`] does.
    pub fn open(
        transcript: impl Into<PathBuf>,
        state_file: Option<PathBuf>,
        options: ReadOptions,
    ) -> Reader {
        let state = state_file
            .as_deref()
            .map(ReaderState::load)
            .unwrap_or_default();
        Reader {
            transcript_path: transcript.into(),
            state_path: state_file,
            options,
            state,
        }
    }

    /// Reads what the transcript has gained since the last call.
    pub fn advance(&mut self) -> Result<Advance, ReadError> {
        self.advance_within(None)
    }

    /// [`Reader::advance`], reading no further than the file's first
    /// `limit` bytes: the transcript as it was when it had that length,
    /// for an event that is taken up after the transcript has grown
    /// (section 22.4). A line the limit cuts is left as a line still
    /// being written. A reader that had already read past the limit reads
    /// the file again from its start.
    pub fn advance_within(&mut self, limit: Option<u64>) -> Result<Advance, ReadError> {
        let path = self.transcript_path.clone();
        let fail = |e| transcript_error(&path, e);
        let mut file = File::open(&path).map_err(fail)?;
        let whole = file.metadata().map_err(fail)?.len();
        let len = limit.map_or(whole, |limit| limit.min(whole));

        // A part of a line held from an earlier call in this process is
        // read again from the file.
        self.state.transcript.drop_partial();
        let before = self.state.transcript.position();
        let same = before == 0
            || (len >= before
                && head_hash(&mut file, self.state.head_len).map_err(fail)?
                    == self.state.head_hash);
        let restarted = !same;
        if restarted {
            self.state = ReaderState::default();
        }
        let start = self.state.transcript.position();

        file.seek(SeekFrom::Start(start)).map_err(fail)?;
        let mut changes = Changes::default();
        let mut chunk = vec![0u8; CHUNK];
        // With no limit the file is read to its end, wherever that is by
        // then; with one, to the limit and no further.
        let mut left = limit.map(|_| len.saturating_sub(start));
        loop {
            let want = left.map_or(chunk.len(), |left| {
                chunk.len().min(usize::try_from(left).unwrap_or(usize::MAX))
            });
            if want == 0 {
                break;
            }
            match file
                .read(chunk.get_mut(..want).unwrap_or_default())
                .map_err(fail)?
            {
                0 => break,
                n => {
                    let bytes = chunk.get(..n).unwrap_or_default();
                    changes.merge(self.state.transcript.feed(bytes, &self.options));
                    if let Some(left) = left.as_mut() {
                        *left = left.saturating_sub(u64::try_from(n).unwrap_or(u64::MAX));
                    }
                }
            }
        }
        let (at_end, partial_line) = self.state.transcript.finish(&self.options);
        changes.merge(at_end);

        let position = self.state.transcript.position();
        let head_len = position.min(HEAD_BYTES);
        if head_len != self.state.head_len {
            match head_hash(&mut file, head_len).map_err(fail)? {
                Some(hash) if head_len > 0 => {
                    self.state.head_len = head_len;
                    self.state.head_hash = Some(hash);
                }
                // The file shrank under the reading: it is known again
                // only by being read from its start next time.
                _ => self.state = ReaderState::default(),
            }
        }

        let first = self.turn_first();
        self.state.transcript.forget_before(first);
        Ok(Advance {
            changes,
            bytes: position.saturating_sub(start),
            restarted,
            partial_line,
            last_reply: self.state.transcript.last_reply(),
        })
    }

    /// Reads the transcript again from its start, keeping where the turn
    /// was marked to begin. For a turn whose first replies are no longer
    /// kept ([`ReportError::NotKept`]).
    pub fn reread(&mut self) -> Result<Advance, ReadError> {
        let mark = self.state.turn_mark;
        let method = self.state.turn_method;
        self.state = ReaderState {
            turn_mark: mark,
            turn_method: method,
            ..ReaderState::default()
        };
        let mut advance = self.advance()?;
        // The mark may lie past the end of a file that was replaced.
        if mark.is_some_and(|mark| mark > self.state.transcript.last_reply() + 1) {
            self.state.turn_mark = None;
            advance = self.reread()?;
        }
        Ok(advance)
    }

    /// The transcript as read so far.
    pub fn transcript(&self) -> &Transcript {
        &self.state.transcript
    }

    /// What the reader keeps between calls.
    pub fn state(&self) -> &ReaderState {
        &self.state
    }

    /// The number of the turn's first reply: where the caller marked it,
    /// else the reply after the last input in the transcript.
    pub fn turn_first(&self) -> u64 {
        self.state
            .turn_mark
            .unwrap_or_else(|| self.state.transcript.first_reply_after_last_input())
    }

    /// Marks that a turn opens now: its first reply is the next one the
    /// transcript gains. The content of earlier replies is let go. Call
    /// it after the last report of the turn before, when the turn is
    /// opened. Returns the number of the turn's first reply.
    pub fn begin_turn(&mut self) -> u64 {
        let first = self.state.transcript.last_reply() + 1;
        self.set_turn_first(first);
        first
    }

    /// Marks the number of the turn's first reply, as the store has it
    /// (the turn record's `first_reply`). A number past the next reply is
    /// taken as the next reply.
    pub fn set_turn_first(&mut self, first_reply: u64) {
        let first = first_reply.clamp(1, self.state.transcript.last_reply() + 1);
        if self.state.turn_mark != Some(first) {
            self.state.turn_method = None;
            self.state.last_report = None;
        }
        self.state.turn_mark = Some(first);
        self.state.transcript.forget_before(first);
    }

    /// Takes the mark away: the turn begins after the last input again.
    pub fn clear_turn_mark(&mut self) {
        self.state.turn_mark = None;
    }

    /// The replies of the turn so far, in order: every reply read, the
    /// one that makes the present call included. `None` when the content
    /// of the turn's first replies is no longer kept.
    pub fn turn_replies(&self) -> Option<&[ModelReply]> {
        self.state.transcript.replies_from(self.turn_first())
    }

    /// The attention report of the turn so far (section 11).
    ///
    /// The method is the round's where the caller knows it (a round uses
    /// one method), else the one the configuration names, else under
    /// `auto` the first of the three that measures the turn. What `auto`
    /// took is kept for the rest of the turn, so that two reports of one
    /// turn never differ in method.
    pub fn report(
        &mut self,
        subject: ReportSubject,
        setting: AttentionSetting,
        round_method: Option<BuiltinMethod>,
    ) -> Result<TurnReport, ReportError> {
        let first_reply = self.turn_first();
        let transcript = &self.state.transcript;
        let replies = transcript
            .replies_from(first_reply)
            .ok_or(ReportError::NotKept {
                first_reply,
                kept_from: transcript.kept_from(),
            })?;
        let fixed = round_method.or_else(|| named_method(setting));
        let kept = self
            .state
            .turn_method
            .filter(|taken| taken.first_reply == first_reply)
            .map(|taken| taken.method);
        let method = fixed.or(kept).or_else(|| auto_method(replies));
        let report = match method {
            Some(method) => Some(build_report(subject, method, replies)?),
            None => None,
        };
        let digest = report
            .as_ref()
            .and_then(|report| serde_json::to_vec(report).ok())
            .map(|bytes| ContentHash::of_bytes(&bytes));
        let changed = digest.is_some() && digest != self.state.last_report;
        let last_reply = transcript.last_reply();
        if fixed.is_none() {
            self.state.turn_method = method.map(|method| TurnMethod {
                first_reply,
                method,
            });
        }
        if digest.is_some() {
            self.state.last_report = digest;
        }
        Ok(TurnReport {
            report,
            method,
            first_reply,
            last_reply,
            changed,
        })
    }

    /// Writes the state to its file, whole: under a name of its own
    /// first, then moved into place. With no state file it does nothing.
    pub fn save(&self) -> Result<(), ReadError> {
        let Some(path) = &self.state_path else {
            return Ok(());
        };
        let fail = |message: String| ReadError::State {
            path: path.clone(),
            message,
        };
        let bytes = serde_json::to_vec(&self.state).map_err(|e| fail(e.to_string()))?;
        if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder).map_err(|e| fail(e.to_string()))?;
        }
        let mut name = path.as_os_str().to_owned();
        name.push(format!(
            ".{}.{}.tmp",
            std::process::id(),
            WRITES.fetch_add(1, Ordering::Relaxed)
        ));
        let temporary = PathBuf::from(name);
        let written =
            std::fs::write(&temporary, &bytes).and_then(|()| std::fs::rename(&temporary, path));
        if let Err(error) = written {
            // Leave nothing behind; the state is only a short cut.
            let _ = std::fs::remove_file(&temporary);
            return Err(fail(error.to_string()));
        }
        Ok(())
    }
}
