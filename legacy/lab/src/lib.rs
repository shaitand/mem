// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The harness of the live test (`live-test.md`): it joins the rules engine
//! (`drain-core`), the scripted worlds (`lab-world`), the baseline memories
//! and the measurement.
//!
//! A chain is one run of one case in one memory condition: a sequence of
//! rounds, each done by a fresh model instance that runs `./lab` in the
//! chain's working folder. The harness scripts the world and never the model:
//! it prints what the world and the memory provide, does what the model's
//! commands ask, and afterwards measures from the instance's transcript how
//! much thinking went to which element.
//!
//! - `chain`: the two folders of a chain and what is kept in them; seeding.
//! - `model`: the model's commands (`begin`, `world`, `end`, `mem`).
//! - `transcript`, `json`, `shell`: reading a transcript and its commands.
//! - `attribute`: thinking tokens to elements, by step.
//! - `close`: closing a round, which is the measurement.
//! - `report`: `live-results.tsv` and `live-results.txt`.
//! - `prompt`: the instructions for a model instance.
//! - `cli`: the command line.

pub mod attribute;
pub mod chain;
pub mod cli;
pub mod close;
pub mod json;
pub mod model;
pub mod prompt;
pub mod report;
pub mod rng;
pub mod shell;
pub mod transcript;
pub mod util;
