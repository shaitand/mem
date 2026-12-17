// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The meaning part of the memory and reminder system (SPEC.md section 27,
//! "Meaning"; section numbers below are sections of SPEC.md).
//!
//! A meaning component is a replaceable function from text to a unit
//! vector, with an id. Each form here implements the `MeaningComponent`
//! trait of `mem-types`; the engine sees only that trait. This crate also
//! holds the calibration that turns a cosine into a nearness, the text
//! rules of the exact-word index (the `WordRules` trait of `mem-types`),
//! and the splitting of a document into reference chunks.
//!
//! The program contacts no address that is not written in its
//! configuration (section 6.1). The mechanism has no safety, permission or
//! enforcement function of any kind (section 2, principle 4).
//!
//! Where each section is implemented:
//!
//! | Section | Module |
//! |---|---|
//! | 6.1 and 6.5, built-in | [`builtin`] |
//! | 6.1 and 6.5, configured server | [`server`] |
//! | 6.1 and 6.5, none | [`none`] |
//! | 6.1 (a refused vector), 30.4 `meaning` | [`select`] |
//! | 6.3 | [`calibration`] |
//! | 6.4 (words, identifying words) | [`words`] |
//! | 18, rules 1 and 2 | [`chunks`] |

#![forbid(unsafe_code)]

pub mod builtin;
pub mod calibration;
pub mod chunks;
pub mod none;
pub mod select;
pub mod server;
pub mod words;

pub use builtin::{BUILTIN_TABLE_HASH, BuiltinError, BuiltinTable};
pub use calibration::{
    CalibrationError, CalibrationFile, CalibrationValues, SHIPPED_CALIBRATION_HASH, calibrate,
    calibration_is_current,
};
pub use chunks::{split_document, text_hash};
pub use none::NoMeaning;
pub use select::{Checked, MeaningForm, SelectError, Selected, select};
pub use server::{
    ProbeOutcome, ServerComponent, ServerLimits, check_probes, server_component_id, server_id_parts,
};
pub use words::{STOP_LIST, TextRules, is_stop_word};
