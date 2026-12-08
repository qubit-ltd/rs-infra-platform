// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Selection state passed from the CLI to the execution coordinator.

use crate::model::Platform;

/// Records the platforms, suites, requirements, and cleanup choice for a run.
#[derive(Debug, Default)]
pub(crate) struct Selection {
    /// Platforms requested for execution; an empty list uses the plan defaults.
    pub(crate) platforms: Vec<Platform>,
    /// Suite identifiers selected for execution; an empty list uses all suites.
    pub(crate) suites: Vec<String>,
    /// Platforms whose selected suites must execute rather than be skipped.
    pub(crate) required: Vec<Platform>,
    /// CLI cleanup override; `None` allows the environment setting to apply.
    pub(crate) cleanup: Option<bool>,
}
