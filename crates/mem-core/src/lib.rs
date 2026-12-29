// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The engine of the memory and reminder system (SPEC.md section 27,
//! "Engine"; section numbers below are sections of SPEC.md).
//!
//! Everything here is arithmetic over rows read through the storage
//! interface of `mem-types`, the chosen values, and what the caller hands
//! in: a meaning component, the word rules, the text of a request, an
//! attention report, the pieces of a document already read. This crate
//! opens no file, no pipe and no connection, and reads no clock: wall time
//! arrives as an argument (section 22.1, rule 9).
//!
//! Each operation of section 30.3 is one function of the stored state and
//! its own inputs, applied in one transaction and run again from fresh
//! reads when its commit loses a conflict (section 22.1, rules 2 and 3).
//!
//! The mechanism has no safety, permission or enforcement function of any
//! kind (section 2, principle 4). Nothing here judges, blocks or approves.
//!
//! Where each section is implemented:
//!
//! | Section | Module |
//! |---|---|
//! | 5.1, 5.2, 5.3, 5.7, 5.9 | [`rows`] |
//! | 5.4 | [`triggers`] |
//! | 5.5, 7.2, 7.3, 7.4 | [`context`] |
//! | 5.6, 18 (what is stored) | [`reference`] |
//! | 5.8, 20.1, 22.1 rule 9 | [`sequence`] |
//! | 6.2 | [`vector_text`] |
//! | 6.4 (unasked), 6.5, 8 | [`calling`] |
//! | 6.6 (what is stored) | [`recompute`] |
//! | 7.1 | [`context_text`] |
//! | 9.1, 9.2, 9.4, 9.5, 9.6 | [`offer`] |
//! | 9.3 | [`frames`] |
//! | 6.4 (asked), 10 | [`query`] |
//! | 11 (the store's side) | [`attribution`] |
//! | 12 | [`responses`] |
//! | 13 | [`turn_close`] |
//! | 14 | [`round_close`] |
//! | 15 (averages, settling) | [`averages`] |
//! | 15 (the fade tool), 20.2 | [`fade`] |
//! | 16 | [`pruning`] |
//! | 17, 20.3 | [`idle`] |
//! | 19 | [`versions`] |
//! | 21 | [`records`] |
//! | 22.1 rules 2 to 8 | [`transaction`] |
//! | 30.1, 30.2, 30.3 | [`ops`] |

#![forbid(unsafe_code)]

pub mod attribution;
pub mod averages;
pub mod calling;
pub mod context;
pub mod context_text;
pub mod episodes;
pub mod fade;
pub mod frames;
pub mod idle;
pub mod join;
pub mod lookback;
pub mod measure;
pub mod merge;
pub mod notice;
pub mod offer;
pub mod ops;
pub mod pruning;
pub mod query;
pub mod recompute;
pub mod records;
pub mod reference;
pub mod responses;
pub mod round_close;
pub mod rows;
pub mod scopes;
pub mod sequence;
pub mod shared;
pub mod transaction;
pub mod triggers;
pub mod turn_close;
pub mod vector_text;
pub mod versions;
pub mod view;
pub mod why;

#[cfg(test)]
pub(crate) mod testkit;

use mem_types::{Config, MeaningComponent, WordRules};

/// What every rule of the engine is handed besides the store: the chosen
/// values, the meaning component, the word rules of the exact-word index,
/// and how paths are compared. The engine holds none of them itself.
#[derive(Clone, Copy)]
pub struct Env<'a> {
    /// The chosen values (section 24) and the other keys of the
    /// configuration (section 30.4).
    pub config: &'a Config,
    /// The meaning component in use (section 6.1). Every nearness is read
    /// through it.
    pub meaning: &'a dyn MeaningComponent,
    /// How text is split into words and identifying words (section 6.4).
    pub words: &'a dyn WordRules,
    /// Whether paths are compared without regard to case, as on Windows
    /// (section 5.4, "Paths").
    pub windows_paths: bool,
}
