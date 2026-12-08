// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Lease ownership and manifest publication for retained runs.

use std::path::Path;

use anyhow::Context;
use anyhow::Result;
use serde_json::to_vec_pretty;

use super::internal::registration::Registration;
use super::write_json;
use crate::lease::Lease;
use crate::run_store::RunRecord;
use crate::snapshot::Snapshot;

/// Serializes retained source synchronization and keeps its tuple registration.
pub(crate) struct ReuseLease {
    /// Holds the exclusive lease for the project/environment/toolchain tuple.
    pub(super) _lease: Lease,
    /// Stores the durable identity and current attempt for this retained run.
    pub(super) registration: Registration,
}

impl ReuseLease {
    /// Publishes the synchronized manifest before advancing the durable attempt
    /// index.
    ///
    /// # Parameters
    ///
    /// * `record` is the retained run record with its run lease attached.
    /// * `report_dir` is the immutable directory assigned to this attempt.
    /// * `snapshot` is the manifest produced by source synchronization.
    ///
    /// # Returns
    ///
    /// Returns `()` after both manifests are published successfully.
    ///
    /// # Errors
    ///
    /// Returns an error if the run lease is missing, either lease fails
    /// validation, or serialization or publication fails. The snapshot may
    /// already have been published if writing the registration fails.
    pub(crate) fn save_snapshot(&self, record: &RunRecord, report_dir: &Path, snapshot: &Snapshot) -> Result<()> {
        self._lease.require_reuse(&self.registration.project)?;
        record
            .lease
            .as_ref()
            .context("retained run lease missing")?
            .require_run(&record.run_id.0)?;
        write_json(report_dir, "snapshot.json", &to_vec_pretty(snapshot)?)?;
        write_json(&record.report_dir(), "reuse.json", &to_vec_pretty(&self.registration)?)
    }
}
