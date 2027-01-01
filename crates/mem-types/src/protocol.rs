// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! A request and its reply as data, and the names of the operations
//! (SPEC.md sections 30.1 and 30.3).
//!
//! Requests and replies are one JSON object per line in UTF-8. The store
//! process, its clients and the part that applies an operation all read and
//! write these shapes. What the arguments of each operation are, and what
//! its result holds, belongs to the part that applies operations.

use crate::error::{ErrorCode, MemError};
use crate::ids::{RequestId, SessionId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The version of the protocol this program speaks; checked at connect
/// (section 22.3). It rises whenever a store process of the program
/// before could not serve a client of this one: 2 with the operations and
/// arguments of sections 31 to 33. A client that meets a store process of
/// another version has it replaced, so a program put in place of an older
/// one never talks to what the older one left running. Where the version
/// did not rise, the client goes by the program the store process names
/// ([`older_program`]).
pub const PROTOCOL_VERSION: u32 = 2;

/// The oldest version a store process of this program still serves. A
/// client of the program before that is still running when the program is
/// replaced (the tool server of a session under way) goes on working:
/// every request of version 1 means the same in version 2.
pub const OLDEST_PROTOCOL: u32 = 1;

/// Whether a store process of this program serves a client of version
/// `v`.
pub fn speaks(v: u64) -> bool {
    (u64::from(OLDEST_PROTOCOL)..=u64::from(PROTOCOL_VERSION)).contains(&v)
}

/// What a store process answers to a greeting that names version `v`:
/// that version where it speaks it, and otherwise its own, which tells
/// the client that the two do not match.
pub fn greeting_answer(v: Option<u64>) -> u64 {
    match v {
        Some(v) if speaks(v) => v,
        _ => u64::from(PROTOCOL_VERSION),
    }
}

/// The version of this program, as its package names it. A store process
/// says it in its answer to a greeting (section 22.3).
pub const PROGRAM: &str = env!("CARGO_PKG_VERSION");

/// The three numbers of a program version: `0.2.2` is `[0, 2, 2]`. Each
/// is written in digits alone. What follows the third number is not read,
/// so a version and a pre-release of it count as the same program.
pub fn program_numbers(version: &str) -> Option<[u64; 3]> {
    fn number(digits: &str) -> Option<u64> {
        (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| digits.parse().ok())
            .flatten()
    }
    let mut parts = version.splitn(3, '.');
    let major = number(parts.next()?)?;
    let minor = number(parts.next()?)?;
    let rest = parts.next()?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let patch = number(&rest[..digits])?;
    Some([major, minor, patch])
}

/// Whether the store process that answered a greeting is of an older
/// program than `mine`, given the `program` of its answer. A store process
/// that names no program is of one from before programs were named, older
/// than any that does. A name that cannot be read is not called older:
/// what is not understood is left running.
pub fn older_program(theirs: Option<&Value>, mine: &str) -> bool {
    let Some(mine) = program_numbers(mine) else {
        return false;
    };
    match theirs {
        None => true,
        Some(theirs) => theirs
            .as_str()
            .and_then(program_numbers)
            .is_some_and(|theirs| theirs < mine),
    }
}

/// A request: `{v, id, session, step, call_id, op, args}` (section 30.1).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// The protocol version of the client.
    pub v: u32,
    /// The client's request id (section 22.1, rule 4).
    pub id: RequestId,
    /// The session, where the request has one (section 30.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// The number of the reply that made the call (section 11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u64>,
    /// The harness's call id, where there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    /// The operation, by the name of section 30.3.
    pub op: String,
    /// Its arguments.
    #[serde(default)]
    pub args: Value,
}

/// Why a request failed: `{code, message}` (section 30.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyError {
    /// The error code.
    pub code: ErrorCode,
    /// Words for a person; no rule reads them.
    pub message: String,
}

/// How a request ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// It was applied; the result (null where the operation gives nothing).
    Done(Value),
    /// It was refused or failed; nothing was changed.
    Failed(ReplyError),
}

/// A reply: `{id, ok, result}` or `{id, ok, error: {code, message}}`
/// (section 30.1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "ReplyWire", into = "ReplyWire")]
pub struct Reply {
    /// The id of the request this answers.
    pub id: RequestId,
    /// How the request ended.
    pub outcome: Outcome,
}

impl Reply {
    /// The reply to a request that was applied.
    pub fn done(id: RequestId, result: Value) -> Self {
        Reply {
            id,
            outcome: Outcome::Done(result),
        }
    }

    /// The reply to a request that was refused or failed.
    pub fn failed(id: RequestId, code: ErrorCode, message: impl Into<String>) -> Self {
        Reply {
            id,
            outcome: Outcome::Failed(ReplyError {
                code,
                message: message.into(),
            }),
        }
    }

    /// The reply for an error that has a code of section 30.1. An error of
    /// the store that has none gives `None`: section 30.1 has no code for
    /// it, and the caller decides what the client is told.
    pub fn of_error(id: RequestId, error: &MemError) -> Option<Self> {
        // The code has a field of its own in the reply: the message is
        // what was refused, without the code written in front of it.
        let message = match error {
            MemError::Refused { message, .. } => message.clone(),
            MemError::Store(store) => store.to_string(),
        };
        error.code().map(|code| Reply::failed(id, code, message))
    }

    /// Whether the request was applied.
    pub fn ok(&self) -> bool {
        matches!(self.outcome, Outcome::Done(_))
    }
}

/// A reply as it is written on the line.
#[derive(Serialize, Deserialize)]
struct ReplyWire {
    id: RequestId,
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<ReplyError>,
}

impl From<Reply> for ReplyWire {
    fn from(reply: Reply) -> Self {
        match reply.outcome {
            Outcome::Done(result) => ReplyWire {
                id: reply.id,
                ok: true,
                result: Some(result),
                error: None,
            },
            Outcome::Failed(error) => ReplyWire {
                id: reply.id,
                ok: false,
                result: None,
                error: Some(error),
            },
        }
    }
}

impl TryFrom<ReplyWire> for Reply {
    type Error = String;

    fn try_from(wire: ReplyWire) -> Result<Self, String> {
        let outcome = match (wire.ok, wire.error) {
            // A result of null reads as absent; both mean "nothing".
            (true, None) => Outcome::Done(wire.result.unwrap_or(Value::Null)),
            (false, Some(error)) => Outcome::Failed(error),
            (true, Some(_)) => return Err("a reply with ok true carries an error".into()),
            (false, None) => return Err("a reply with ok false carries no error".into()),
        };
        Ok(Reply {
            id: wire.id,
            outcome,
        })
    }
}

/// Whom an operation is for (the three tables of section 30.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Audience {
    /// The model: given by the command line and as a server tool.
    Model,
    /// The harness: the hook commands and any other harness.
    Harness,
    /// The user.
    User,
}

/// The operations of section 30.3.
///
/// `idle` covers `begin`, `next`, `keep` and `end` for the model and `run`
/// for the harness; which one is meant is in the arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Operation {
    /// `write`: a new element (section 19).
    Write,
    /// `look`: one element or chunk (section 10).
    Look,
    /// `search`: the query (section 10).
    Search,
    /// `respond`: a response of section 12 other than `revise`.
    Respond,
    /// `revise`: a new version (section 19).
    Revise,
    /// `fade`: the fade tool (section 15).
    Fade,
    /// `list`: the flat view (section 10).
    List,
    /// `pending`: the pending list (section 9.5).
    Pending,
    /// `rate`: the rating of a round (section 14).
    Rate,
    /// `amend`: the judgment of an answer looked back at (section 14.1).
    Amend,
    /// `index`: a document into reference chunks (section 18).
    Index,
    /// `idle`: the idle pass (section 17).
    Idle,
    /// `scope` (section 31.10).
    Scope,
    /// `merge` (section 32.4).
    Merge,
    /// `why` (section 33.1).
    Why,
    /// `open-turn`.
    OpenTurn,
    /// `point`: a prompt point or an action point (section 9).
    Point,
    /// `shown`: a point's frames reached the model (section 9.4).
    Shown,
    /// `acted`: an action was done (section 12).
    Acted,
    /// `report`: an attention report (section 11).
    Report,
    /// `close-turn` (section 13).
    CloseTurn,
    /// `end-session`.
    EndSession,
    /// `compacted`: the harness shortened the session's context (section
    /// 9.3).
    Compacted,
    /// `serve`: the store process (section 22.3).
    Serve,
    /// `recompute` (section 6.6).
    Recompute,
    /// `stats`.
    Stats,
    /// `health`.
    Health,
    /// `backup` (section 22.1, rule 10).
    Backup,
    /// `export` (section 22.1, rule 10).
    Export,
    /// `import` (section 22.1, rule 10).
    Import,
    /// `config`: prints the values in effect.
    Config,
}

impl Operation {
    /// Every operation, in the order of section 30.3.
    pub const ALL: [Operation; 31] = [
        Operation::Write,
        Operation::Look,
        Operation::Search,
        Operation::Respond,
        Operation::Revise,
        Operation::Fade,
        Operation::List,
        Operation::Pending,
        Operation::Rate,
        Operation::Amend,
        Operation::Index,
        Operation::Idle,
        Operation::Scope,
        Operation::Merge,
        Operation::Why,
        Operation::OpenTurn,
        Operation::Point,
        Operation::Shown,
        Operation::Acted,
        Operation::Report,
        Operation::CloseTurn,
        Operation::EndSession,
        Operation::Compacted,
        Operation::Serve,
        Operation::Recompute,
        Operation::Stats,
        Operation::Health,
        Operation::Backup,
        Operation::Export,
        Operation::Import,
        Operation::Config,
    ];

    /// The name of section 30.3: what follows `mem` on the command line and
    /// what a request carries as `op`.
    pub fn as_str(self) -> &'static str {
        match self {
            Operation::Write => "write",
            Operation::Look => "look",
            Operation::Search => "search",
            Operation::Respond => "respond",
            Operation::Revise => "revise",
            Operation::Fade => "fade",
            Operation::List => "list",
            Operation::Pending => "pending",
            Operation::Rate => "rate",
            Operation::Amend => "amend",
            Operation::Index => "index",
            Operation::Idle => "idle",
            Operation::Scope => "scope",
            Operation::Merge => "merge",
            Operation::Why => "why",
            Operation::OpenTurn => "open-turn",
            Operation::Point => "point",
            Operation::Shown => "shown",
            Operation::Acted => "acted",
            Operation::Report => "report",
            Operation::CloseTurn => "close-turn",
            Operation::EndSession => "end-session",
            Operation::Compacted => "compacted",
            Operation::Serve => "serve",
            Operation::Recompute => "recompute",
            Operation::Stats => "stats",
            Operation::Health => "health",
            Operation::Backup => "backup",
            Operation::Export => "export",
            Operation::Import => "import",
            Operation::Config => "config",
        }
    }

    /// The operation with this name, if section 30.3 has one.
    pub fn from_name(name: &str) -> Option<Operation> {
        Operation::ALL.into_iter().find(|op| op.as_str() == name)
    }

    /// Whom the operation is for. `idle` is listed for the model; its `run`
    /// form is for the harness.
    pub fn audience(self) -> Audience {
        match self {
            Operation::Write
            | Operation::Look
            | Operation::Search
            | Operation::Respond
            | Operation::Revise
            | Operation::Fade
            | Operation::List
            | Operation::Pending
            | Operation::Rate
            | Operation::Amend
            | Operation::Index
            | Operation::Idle
            | Operation::Scope
            | Operation::Merge
            | Operation::Why => Audience::Model,
            Operation::OpenTurn
            | Operation::Point
            | Operation::Shown
            | Operation::Acted
            | Operation::Report
            | Operation::CloseTurn
            | Operation::EndSession
            | Operation::Compacted => Audience::Harness,
            Operation::Serve
            | Operation::Recompute
            | Operation::Stats
            | Operation::Health
            | Operation::Backup
            | Operation::Export
            | Operation::Import
            | Operation::Config => Audience::User,
        }
    }

    /// The name of the server tool that gives this operation to the model:
    /// `mem_<operation>`. Only the model's operations are tools.
    pub fn tool_name(self) -> Option<String> {
        (self.audience() == Audience::Model).then(|| format!("mem_{}", self.as_str()))
    }
}

impl std::fmt::Display for Operation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::StoreError;
    use serde_json::json;

    #[test]
    fn r30_1_2_a_request_is_one_object_with_the_seven_fields() {
        let line = r#"{"v":2,"id":"r-9","session":"s1","step":4,"call_id":"toolu_1","op":"respond","args":{"id":"e12","response":"used"}}"#;
        let request: Request = serde_json::from_str(line).unwrap();
        assert_eq!(request.v, PROTOCOL_VERSION);
        assert_eq!(request.id, RequestId::from("r-9"));
        assert_eq!(request.session, Some(SessionId::from("s1")));
        assert_eq!(request.step, Some(4));
        assert_eq!(request.call_id.as_deref(), Some("toolu_1"));
        assert_eq!(Operation::from_name(&request.op), Some(Operation::Respond));
        assert_eq!(request.args["response"], "used");
        // Written again it is the same line: one object, no line break.
        let again = serde_json::to_string(&request).unwrap();
        assert_eq!(again, line);
        assert!(!again.contains('\n'));
        // A request need have no session, step, call id or arguments.
        let bare: Request = serde_json::from_str(r#"{"v":2,"id":"r-1","op":"stats"}"#).unwrap();
        assert_eq!((bare.session, bare.step, bare.call_id), (None, None, None));
        assert_eq!(bare.args, Value::Null);
        // One with no id or no operation is not a request.
        assert!(serde_json::from_str::<Request>(r#"{"v":2,"op":"stats"}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"v":2,"id":"r-1"}"#).is_err());
    }

    #[test]
    fn r30_1_3_a_reply_carries_a_result_or_an_error_and_never_both() {
        let done = Reply::done(RequestId::from("r-9"), json!("e13"));
        assert!(done.ok());
        let line = serde_json::to_string(&done).unwrap();
        assert_eq!(line, r#"{"id":"r-9","ok":true,"result":"e13"}"#);
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), done);

        // An operation that gives nothing still has a result on the line.
        let nothing = Reply::done(RequestId::from("r-2"), Value::Null);
        let line = serde_json::to_string(&nothing).unwrap();
        assert_eq!(line, r#"{"id":"r-2","ok":true,"result":null}"#);
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), nothing);

        let failed = Reply::failed(RequestId::from("r-3"), ErrorCode::NotLive, "e4 is pruned");
        assert!(!failed.ok());
        let line = serde_json::to_string(&failed).unwrap();
        assert_eq!(
            line,
            r#"{"id":"r-3","ok":false,"error":{"code":"not_live","message":"e4 is pruned"}}"#
        );
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), failed);

        // Neither shape: refused when read.
        for bad in [
            r#"{"id":"r","ok":false}"#,
            r#"{"id":"r","ok":true,"error":{"code":"conflict","message":""}}"#,
            r#"{"id":"r","ok":false,"error":{"code":"no_such_code","message":""}}"#,
        ] {
            assert!(serde_json::from_str::<Reply>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn r22_3_a_store_process_serves_its_own_version_and_the_one_before() {
        assert!(speaks(u64::from(PROTOCOL_VERSION)));
        assert!(speaks(u64::from(OLDEST_PROTOCOL)));
        assert!(!speaks(0));
        assert!(!speaks(u64::from(PROTOCOL_VERSION) + 1));
        // A client is answered in its own version where that is spoken,
        // so it does not take the store process for another program's.
        assert_eq!(greeting_answer(Some(1)), 1);
        assert_eq!(greeting_answer(Some(2)), 2);
        // Any other greeting is answered with this program's version,
        // which the client sees is not its own.
        assert_eq!(greeting_answer(Some(99)), u64::from(PROTOCOL_VERSION));
        assert_eq!(greeting_answer(None), u64::from(PROTOCOL_VERSION));
    }

    #[test]
    fn r22_3_a_store_process_of_an_older_program_is_told_from_one_as_new_or_newer() {
        use serde_json::json;
        assert_eq!(program_numbers("0.2.2"), Some([0, 2, 2]));
        assert_eq!(program_numbers("1.10.3-rc.1"), Some([1, 10, 3]));
        assert_eq!(program_numbers("1.10.3+build.7"), Some([1, 10, 3]));
        assert_eq!(program_numbers("1.2.3.4"), Some([1, 2, 3]));
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.",
            "1.2.x",
            "a.b.c",
            "1..3",
            "-1.2.3",
            "+1.2.3",
            "1.+2.3",
            "1.2.+3",
            " 1.2.3",
            "1. 2.3",
            "99999999999999999999.0.0",
            "0.0.99999999999999999999",
            "１.2.3",
        ] {
            assert_eq!(program_numbers(bad), None, "{bad}");
        }
        // The program of this build is one that can be read.
        assert!(program_numbers(PROGRAM).is_some(), "{PROGRAM}");

        // Older by any of the three numbers, compared as numbers.
        for older in ["0.2.1", "0.1.9", "0.2.9", "0.9.99"] {
            assert!(older_program(Some(&json!(older)), "0.10.0"), "{older}");
        }
        // The same program, and a newer one, are not.
        for not_older in ["0.10.0", "0.10.1", "0.11.0", "1.0.0", "0.10.0-rc.1"] {
            assert!(
                !older_program(Some(&json!(not_older)), "0.10.0"),
                "{not_older}"
            );
        }
        // One that names no program is from before programs were named.
        assert!(older_program(None, "0.2.2"));
        // A name that cannot be read is left alone, whatever its shape.
        for unread in [json!("soon"), json!(3), json!(null), json!(["0.1.0"])] {
            assert!(!older_program(Some(&unread), "0.2.2"), "{unread}");
        }
        // A program that cannot read its own name takes over from nobody.
        assert!(!older_program(None, "unnamed"));
        assert!(!older_program(Some(&json!("0.0.1")), "unnamed"));
    }

    #[test]
    fn r30_1_13_an_error_with_a_code_becomes_a_failed_reply() {
        let id = RequestId::from("r-1");
        let refused = MemError::refused(ErrorCode::UnknownId, "no element e99");
        let reply = Reply::of_error(id.clone(), &refused).unwrap();
        assert_eq!(
            reply.outcome,
            Outcome::Failed(ReplyError {
                code: ErrorCode::UnknownId,
                message: "no element e99".to_owned(),
            })
        );
        // Retries that ran out are the code `conflict`.
        let conflict = MemError::from(StoreError::Conflict);
        let reply = Reply::of_error(id.clone(), &conflict).unwrap();
        assert!(matches!(
            reply.outcome,
            Outcome::Failed(ReplyError {
                code: ErrorCode::Conflict,
                ..
            })
        ));
        // A failure of the engine has no code in section 30.1.
        let engine = MemError::from(StoreError::Engine("disk".into()));
        assert_eq!(Reply::of_error(id, &engine), None);
    }

    #[test]
    fn r30_3_every_operation_has_one_name_and_only_the_models_are_tools() {
        let mut names: Vec<&str> = Operation::ALL.iter().map(|op| op.as_str()).collect();
        for op in Operation::ALL {
            assert_eq!(Operation::from_name(op.as_str()), Some(op));
            assert_eq!(op.to_string(), op.as_str());
        }
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Operation::ALL.len());
        assert_eq!(Operation::from_name("delete"), None);
        assert_eq!(
            Operation::from_name("open_turn"),
            None,
            "the name is open-turn"
        );

        let tools: Vec<String> = Operation::ALL
            .iter()
            .filter_map(|op| op.tool_name())
            .collect();
        assert_eq!(
            tools,
            [
                "mem_write",
                "mem_look",
                "mem_search",
                "mem_respond",
                "mem_revise",
                "mem_fade",
                "mem_list",
                "mem_pending",
                "mem_rate",
                "mem_amend",
                "mem_index",
                "mem_idle",
                "mem_scope",
                "mem_merge",
                "mem_why"
            ]
        );
        assert_eq!(Operation::OpenTurn.audience(), Audience::Harness);
        assert_eq!(Operation::Health.audience(), Audience::User);
        assert_eq!(Operation::Point.tool_name(), None);
    }
}
