// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Durable ownership information for a run-scoped execution environment.

use serde::Deserialize;
use serde::Serialize;

/// Records ownership and shutdown status for one run-scoped environment.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnvironmentLease {
    /// Stable backend key used to identify the environment.
    pub(crate) key: String,
    /// Whether this run created and therefore owns the environment.
    pub(crate) owned: bool,
    /// Whether shutdown of the environment has completed.
    pub(crate) stopped: bool,
}
