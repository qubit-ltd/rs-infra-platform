// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Persistent lifecycle states for durable run records.

use serde::Deserialize;
use serde::Serialize;

/// Persistent states survive process crashes and retain explicit opt-out runs.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RunState {
    /// The run is active and may still own disposable artifacts.
    Active,
    /// Cleanup has started but has not completed.
    Finalizing,
    /// The run's artifacts are intentionally retained by policy.
    Retained,
    /// Cleanup is incomplete and requires a later retry.
    CleanupPending,
    /// Cleanup completed and the run's disposable artifacts were removed.
    Cleaned,
}
