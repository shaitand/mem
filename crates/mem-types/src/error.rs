// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Errors (SPEC.md sections 22.1 and 30.1).
//!
//! [`ErrorCode`] is the table of section 30.1 and nothing more. A failure of
//! the store itself that the table has no code for (the file cannot be read,
//! a stored row cannot be understood) is a [`StoreError`] and is carried
//! through [`MemError::Store`]; the part that writes replies decides how to
//! word it.

use serde::{Deserialize, Serialize};
use std::fmt;

/// The error codes of a reply (section 30.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// No element, chunk, point or pass has that id.
    UnknownId,
    /// The operation needs a live element.
    NotLive,
    /// The operation needs a session and the request has none.
    NoSession,
    /// A rating outside the time of section 14.
    NoRoundToRate,
    /// An idle pass that cannot start.
    NotDue,
    /// An idle command with no pass open.
    NoPass,
    /// An attention report that breaks section 11.
    RefusedReport,
    /// A missing or malformed argument; a response unknown to section 12.
    BadArgument,
    /// Over a size limit of section 24.
    TooLarge,
    /// A path outside the allowed folders.
    OutsideAllowed,
    /// An import into a store that holds anything.
    StoreNotEmpty,
    /// The file's schema is newer than the program.
    StoreTooNew,
    /// The file was made by the other engine (section 22.2).
    WrongEngine,
    /// Retries ran out (section 22.1, rule 3).
    Conflict,
    /// A name that no scope of the store has (section 31.10).
    UnknownScope,
    /// An element outside the view of the session (section 31.3).
    OutOfScope,
    /// A command the session's mode in a scope does not cover
    /// (section 31.3).
    ScopeMode,
}

impl ErrorCode {
    /// Every code, in the order of the table of section 30.1.
    pub const ALL: [ErrorCode; 17] = [
        ErrorCode::UnknownId,
        ErrorCode::NotLive,
        ErrorCode::NoSession,
        ErrorCode::NoRoundToRate,
        ErrorCode::NotDue,
        ErrorCode::NoPass,
        ErrorCode::RefusedReport,
        ErrorCode::BadArgument,
        ErrorCode::TooLarge,
        ErrorCode::OutsideAllowed,
        ErrorCode::StoreNotEmpty,
        ErrorCode::StoreTooNew,
        ErrorCode::WrongEngine,
        ErrorCode::Conflict,
        ErrorCode::UnknownScope,
        ErrorCode::OutOfScope,
        ErrorCode::ScopeMode,
    ];

    /// The code as it is written in a reply.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::UnknownId => "unknown_id",
            ErrorCode::NotLive => "not_live",
            ErrorCode::NoSession => "no_session",
            ErrorCode::NoRoundToRate => "no_round_to_rate",
            ErrorCode::NotDue => "not_due",
            ErrorCode::NoPass => "no_pass",
            ErrorCode::RefusedReport => "refused_report",
            ErrorCode::BadArgument => "bad_argument",
            ErrorCode::TooLarge => "too_large",
            ErrorCode::OutsideAllowed => "outside_allowed",
            ErrorCode::StoreNotEmpty => "store_not_empty",
            ErrorCode::StoreTooNew => "store_too_new",
            ErrorCode::WrongEngine => "wrong_engine",
            ErrorCode::Conflict => "conflict",
            ErrorCode::UnknownScope => "unknown_scope",
            ErrorCode::OutOfScope => "out_of_scope",
            ErrorCode::ScopeMode => "scope_mode",
        }
    }

    /// The code with this text, if there is one.
    pub fn from_code(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == text)
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A failure of the storage interface (section 22).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// The transaction lost a conflict with another writer. Nothing it wrote
    /// was kept. The operation is to be run again from fresh reads
    /// (section 22.1, rule 3). A backend may report it from any read or
    /// write, or from the commit.
    Conflict,
    /// The file's schema is newer than the program (section 22.1, rule 10).
    TooNew {
        /// The schema version found in the file.
        found: u64,
        /// The newest schema version this program knows.
        supported: u64,
    },
    /// The file was made by the other engine (section 22.2).
    WrongEngine {
        /// The engine the file's marker names.
        found: String,
    },
    /// A stored row could not be understood.
    Corrupt(String),
    /// A write that would break the shape of the store: a second trigger
    /// with the same type and pattern, a second document with the same path,
    /// a second round with the same number. The caller has a fault; nothing
    /// was written by the call.
    Constraint(String),
    /// The engine underneath failed: the file could not be read or written.
    Engine(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Conflict => {
                f.write_str("the transaction lost a conflict with another writer")
            }
            StoreError::TooNew { found, supported } => write!(
                f,
                "the store has schema {found}, newer than the newest this program knows ({supported})"
            ),
            StoreError::WrongEngine { found } => {
                write!(f, "the store file was made by the engine {found}")
            }
            StoreError::Corrupt(what) => write!(f, "a stored row could not be understood: {what}"),
            StoreError::Constraint(what) => write!(f, "the write was refused by the store: {what}"),
            StoreError::Engine(what) => write!(f, "the store engine failed: {what}"),
        }
    }
}

impl std::error::Error for StoreError {}

/// An operation that did not succeed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemError {
    /// The operation was refused with one of the codes of section 30.1, and
    /// changed nothing.
    Refused {
        /// The code.
        code: ErrorCode,
        /// One line for the reader of the reply.
        message: String,
    },
    /// The store failed underneath the operation.
    Store(StoreError),
}

impl MemError {
    /// A refusal with this code and message.
    pub fn refused(code: ErrorCode, message: impl Into<String>) -> Self {
        MemError::Refused {
            code,
            message: message.into(),
        }
    }

    /// The code of section 30.1 this error is reported with, if it has one.
    /// A store failure with no code in that table gives `None`.
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            MemError::Refused { code, .. } => Some(*code),
            MemError::Store(StoreError::Conflict) => Some(ErrorCode::Conflict),
            MemError::Store(StoreError::TooNew { .. }) => Some(ErrorCode::StoreTooNew),
            MemError::Store(StoreError::WrongEngine { .. }) => Some(ErrorCode::WrongEngine),
            MemError::Store(
                StoreError::Corrupt(_) | StoreError::Constraint(_) | StoreError::Engine(_),
            ) => None,
        }
    }
}

impl fmt::Display for MemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MemError::Refused { code, message } => write!(f, "{code}: {message}"),
            MemError::Store(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for MemError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            MemError::Refused { .. } => None,
            MemError::Store(e) => Some(e),
        }
    }
}

impl From<StoreError> for MemError {
    fn from(e: StoreError) -> Self {
        MemError::Store(e)
    }
}

/// The result of an operation of the memory.
pub type MemResult<T> = Result<T, MemError>;

/// The result of a call on the storage interface.
pub type StoreResult<T> = Result<T, StoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r30_1_the_error_codes_are_those_of_the_table_and_no_other() {
        let expected = [
            "unknown_id",
            "not_live",
            "no_session",
            "no_round_to_rate",
            "not_due",
            "no_pass",
            "refused_report",
            "bad_argument",
            "too_large",
            "outside_allowed",
            "store_not_empty",
            "store_too_new",
            "wrong_engine",
            "conflict",
            "unknown_scope",
            "out_of_scope",
            "scope_mode",
        ];
        let actual: Vec<_> = ErrorCode::ALL.iter().map(|c| c.as_str()).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn r30_1_a_code_is_written_in_a_reply_as_its_own_word() {
        for code in ErrorCode::ALL {
            let json = serde_json::to_string(&code).unwrap();
            assert_eq!(json, format!("\"{}\"", code.as_str()));
            assert_eq!(ErrorCode::from_code(code.as_str()), Some(code));
            assert_eq!(code.to_string(), code.as_str());
        }
        assert_eq!(ErrorCode::from_code("denied"), None);
    }

    #[test]
    fn r22_1_3_a_lost_conflict_is_reported_as_conflict() {
        let e: MemError = StoreError::Conflict.into();
        assert_eq!(e.code(), Some(ErrorCode::Conflict));
    }

    #[test]
    fn r22_1_10_a_store_too_new_or_of_the_other_engine_has_its_own_code() {
        let too_new: MemError = StoreError::TooNew {
            found: 9,
            supported: 3,
        }
        .into();
        assert_eq!(too_new.code(), Some(ErrorCode::StoreTooNew));
        let wrong: MemError = StoreError::WrongEngine {
            found: "turso".into(),
        }
        .into();
        assert_eq!(wrong.code(), Some(ErrorCode::WrongEngine));
    }

    #[test]
    fn a_store_failure_outside_the_table_is_given_no_code_it_does_not_have() {
        let e: MemError = StoreError::Engine("disk full".into()).into();
        assert_eq!(e.code(), None);
        let e: MemError = StoreError::Corrupt("row 3".into()).into();
        assert_eq!(e.code(), None);
        let refused = MemError::refused(ErrorCode::NotLive, "the element is resolved");
        assert_eq!(refused.code(), Some(ErrorCode::NotLive));
        assert_eq!(refused.to_string(), "not_live: the element is resolved");
    }
}
