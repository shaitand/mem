// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The in-memory store against the checks every backend of the storage
//! interface must pass (SPEC.md section 22.1), and against those for a
//! backend that lets writers proceed together.

use mem_store_mem::MemStore;

mem_store_mem::conformance_tests!(MemStore::new());
mem_store_mem::conflict_tests!(MemStore::new());
