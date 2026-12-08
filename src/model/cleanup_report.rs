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

/// Summarizes cleanup errors, remaining paths, and storage measurements.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CleanupReport {
    /// Paths that remain after cleanup was attempted.
    pub(crate) remaining: Vec<PathBuf>,
    /// Human-readable errors encountered during cleanup.
    pub(crate) errors: Vec<String>,
    /// Bytes reclaimed on the host, when the measurement is available.
    pub(crate) host_reclaimed_bytes: Option<u64>,
    /// Change in available guest storage, when measured.
    pub(crate) guest_available_delta: Option<u64>,
}
