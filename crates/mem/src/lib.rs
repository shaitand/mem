// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The memory program (SPEC.md sections 22.3 and 30): one executable,
//! `mem`, that is the store process, the command line, each session's
//! tool server and the hook commands.

pub mod cli;
pub mod client;
pub mod drive;
pub mod files;
pub mod home;
pub mod hook;
pub mod join;
pub mod journal;
pub mod mcp;
pub mod pipe;
pub mod serve;
pub mod tools;
