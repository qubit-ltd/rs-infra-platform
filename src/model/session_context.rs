// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use super::CleanupPolicy;
use super::RunId;

/// Carries run paths and policy from orchestration code to a backend.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionContext {
    /// Identifier used for this run's persistent records.
    pub(crate) run_id: RunId,
    /// Host-side directory containing transient run data.
    pub(crate) host_run_dir: PathBuf,
    /// Root directory containing the run's project snapshot.
    pub(crate) snapshot_root: PathBuf,
    /// Path to the project relative to the snapshot root.
    pub(crate) project_relative: PathBuf,
    /// Directory where this run writes its reports.
    pub(crate) report_dir: PathBuf,
    /// Toolchain selected for the run.
    pub(crate) toolchain: String,
    /// Policy applied when the run's resources are cleaned up.
    pub(crate) cleanup: CleanupPolicy,
}
