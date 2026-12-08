// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Values returned by retained-run allocation.

use std::path::PathBuf;

use super::ReuseLease;
use crate::run_store::RunRecord;
use crate::snapshot::Snapshot;

/// Holds a selected run and the leases required to keep its report publication
/// safe.
pub(crate) struct Allocation {
    /// The run record whose lease remains held for this allocation.
    pub(crate) record: RunRecord,
    /// The synchronized source snapshot, or `None` when a new run was created.
    pub(crate) snapshot: Option<Snapshot>,
    /// The immutable report directory assigned to this attempt.
    pub(crate) report_dir: PathBuf,
    /// Keeps source synchronization and registration protected until
    /// publication ends.
    pub(crate) reuse: ReuseLease,
}
