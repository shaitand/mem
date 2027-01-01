// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! What two or more parts of the memory and reminder system share, and
//! nothing else (SPEC.md is the single authority; section numbers below are
//! its sections).
//!
//! - [`ids`]: the id of every stored thing (sections 4, 5.1, 21).
//! - [`num`]: the number representation (section 4, "Numbers").
//! - [`node`]: node kinds, contexts, relationship-vector entries, triggers
//!   and situations as stored (sections 5.1, 5.3, 5.4, 5.5, 7.3).
//! - [`element`]: an element's version row and node row (sections 5.2, 19).
//! - [`reference`]: documents, reference chunks, the rows of the exact-word
//!   index, and the content hash (sections 5.6, 6.4, 18).
//! - [`records`]: the store-wide row and the records of sessions, turns,
//!   rounds, rests, passes, pairs, occasions, exposure, the command log and
//!   requests (sections 5.7, 5.8, 5.9, 21, 22.1).
//! - [`attention`]: the attention report as data (section 11).
//! - [`meaning`]: the trait of a meaning component, and how a calibration is
//!   applied to give a nearness (sections 6.1, 6.3, 7.2).
//! - [`config`]: the chosen values with defaults, valid ranges and joint
//!   rules, and the other keys of the configuration (sections 24, 30.4).
//! - [`error`]: the error codes of a reply and the errors of the storage
//!   interface (sections 22.1, 30.1).
//! - [`protocol`]: a request and its reply as data, and the names of the
//!   operations (sections 30.1, 30.3).
//! - [`words`]: the text rules of the exact-word index as an interface
//!   (section 6.4).
//! - [`storage`]: the storage interface every backend implements
//!   (section 22).
//!
//! No rule of behaviour lives here: nothing in this crate decides when a
//! weight changes, who is called or what is offered. The mechanism has no
//! safety, permission or enforcement function of any kind (section 2,
//! principle 4), and no type here carries one.

#![forbid(unsafe_code)]

pub mod attention;
pub mod config;
pub mod element;
pub mod error;
pub mod ids;
pub mod meaning;
pub mod node;
pub mod num;
pub mod protocol;
pub mod records;
pub mod reference;
pub mod scope;
pub mod storage;
pub mod words;

pub use attention::{
    AttentionReport, BuiltinMethod, ReportStep, ReportSubject, StepCall, UNIT_TOKENS,
};
pub use config::{
    AttentionSetting, Config, ConfigIssue, EngineSetting, MeaningSetting, ReportsSetting,
    StoreSyncSetting, ValueSpec, value_specs,
};
pub use element::{
    BeforeWindow, Check, CheckSpec, ElementForm, ElementKind, ElementNode, ElementState,
    ElementVersion, Expect, Source,
};
pub use error::{ErrorCode, MemError, MemResult, StoreError, StoreResult};
pub use ids::{
    ChunkId, CommandId, ComponentId, DocId, ElementId, ExposureId, IdParseError, IdRef, NodeId,
    OccasionId, PRUNING_NODE, PassId, PointId, RequestId, RoundId, RoundNo, ScopeId, SessionId,
    TurnNo,
};
pub use meaning::{
    Calibration, EmbedUse, MeaningComponent, MeaningFailure, MeaningVector, calibrated_near,
    cosine, dot, sum_to_unit,
};
pub use node::{
    ContextEntry, MovingAverage, NodeKind, SituationRow, TriggerRow, TriggerSpec, TriggerType,
    WeightEntry,
};
pub use num::{Nearness, Share, Thinking, WallMs, Weight, export_decimal, parse_decimal};
pub use protocol::{
    Audience, OLDEST_PROTOCOL, Operation, Outcome, PROGRAM, PROTOCOL_VERSION, Reply, ReplyError,
    Request, greeting_answer, older_program, program_numbers, speaks,
};
pub use records::{
    ActionArg, ActionRecord, AttentionPart, CallWays, CommandRecord, Complied, Confidence,
    ElementVectorRow, ExposureDetail, ExposureRecord, FadeRecord, FadeTaken, Heard, IdleStage,
    InputRef, JudgedAt, Lesson, MetaRow, OccasionAttention, OccasionRecord, OccasionSource,
    PairRow, PassPlace, PassRow, PendingEntry, PointKind, PointRecord, Rating, ReportOwner,
    ReportRow, RequestRecord, Response, RestRow, ReviewRecord, RoundRow, SearchMode, SessionRow,
    Showing, ShowingKind, ShownUndo, StoreWide, TurnRow,
};
pub use reference::{
    ChunkIdentity, ChunkPiece, ChunkRow, ContentHash, DocumentRow, Holder, WordKind, WordRow,
};
pub use scope::{
    Account, JoinNote, LayerEntry, Lender, Loaded, RecordRow, ScopeMode, ScopeRow, StackEntry,
    View, ViewFields, ViewWide,
};
pub use storage::{IdKind, Row, Store, Table, Txn};
pub use words::WordRules;
