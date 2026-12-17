// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The store on disk against the checks every backend of the storage
//! interface must pass (SPEC.md section 22.1), under both settings of
//! `store_sync`.
//!
//! The checks of `conflict_tests!` are not run: each of them holds two
//! writing transactions open at once on one thread, and SQLite takes one
//! writer at a time. What this store does instead is checked in
//! `tests/concurrency.rs`.

mod common;

/// Every commit pressed to disk.
mod store_sync_full {
    use super::common::TempStore;
    use mem_types::StoreSyncSetting;

    mem_store_mem::conformance_tests!(TempStore::new(StoreSyncSetting::Full));
}

/// The log pressed to disk only when it is folded into the file.
mod store_sync_normal {
    use super::common::TempStore;
    use mem_types::StoreSyncSetting;

    mem_store_mem::conformance_tests!(TempStore::new(StoreSyncSetting::Normal));
}
