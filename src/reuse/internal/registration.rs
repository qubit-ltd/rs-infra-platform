// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Durable registration metadata for a retained run.

use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

/// Identifies the project tuple and report attempt associated with a retained
/// run.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::reuse) struct Registration {
    /// Serialization format version used to reject unsupported metadata.
    pub(in crate::reuse) version: u32,
    /// Canonical project path that must match before the run can be reused.
    pub(in crate::reuse) project: PathBuf,
    /// Environment identifier that forms part of the reuse key.
    pub(in crate::reuse) environment: String,
    /// Toolchain identifier that forms part of the reuse key.
    pub(in crate::reuse) toolchain: String,
    /// Durable report attempt number, incremented for each successful
    /// reuse.
    pub(in crate::reuse) attempt: u64,
}
