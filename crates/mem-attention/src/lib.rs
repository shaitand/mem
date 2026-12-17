// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The attention part of the memory and reminder system (SPEC.md
//! section 27, "Attention"; section numbers below are sections of SPEC.md).
//!
//! It reads a model's transcript and reports each step's amount and text as
//! the `AttentionReport` of `mem-types` (section 11). It measures and
//! reports; the attribution of a step's thinking to elements is done by the
//! store from the report and its own log. Any other harness may report the
//! same fields without this crate, and [`report::accept_report`] holds such
//! a report against section 11.
//!
//! Attention is measured from what the model really did, never assigned:
//! every amount here is a figure the harness recorded for a reply, or a
//! count of text the reply holds.
//!
//! The mechanism has no safety, permission or enforcement function of any
//! kind (section 2, principle 4).
//!
//! Where each part of section 11 is implemented:
//!
//! | Part | Module |
//! |---|---|
//! | Reading a transcript: records, replies, their numbers and calls | [`transcript`] |
//! | Which call is a memory command and which an action (section 30.3) | [`calls`] |
//! | Methods, and `auto` | [`methods`] |
//! | The tokeniser of `thinking_text` and `step_tokens` | [`tokeniser`] |
//! | The attention report; the refusals of a report | [`report`] |
//! | When reports are sent: following a transcript file as it grows | [`reader`] |
//! | Synthetic transcripts for tests | [`fixture`] |
//!
//! What a hook does with it (section 30.5), in a process of its own each
//! time:
//!
//! ```no_run
//! use mem_attention::reader::{Reader, state_file_for};
//! use mem_attention::transcript::ReadOptions;
//! use mem_types::{AttentionSetting, ReportSubject, SessionId};
//! use std::path::Path;
//!
//! let transcript = Path::new("session.jsonl");
//! let state = state_file_for(Path::new("state"), transcript);
//! let mut reader = Reader::open(transcript, Some(state), ReadOptions::default());
//! let read = reader.advance()?;
//! let subject = ReportSubject::Session(SessionId::from("session"));
//! let turn = reader.report(subject, AttentionSetting::Auto, None)?;
//! // `turn.report` goes to the store before the request; `read.last_reply`
//! // is the request's `step`.
//! reader.save()?;
//! # let _ = (read, turn);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]

pub mod calls;
pub mod fixture;
pub mod methods;
pub mod reader;
pub mod report;
pub mod tokeniser;
pub mod transcript;
