// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use serde::Serialize;

use super::Route;
use crate::model::Platform;

/// Records one suite and platform selection in an execution plan.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct PlanEntry {
    /// Identifies the selected suite in project configuration.
    pub(crate) suite_id: String,
    /// Names the target platform selected for this suite.
    pub(crate) platform: Platform,
    /// Selects the host environment used to run this target.
    pub(crate) route: Route,
    /// Indicates that the caller required this platform explicitly.
    pub(crate) required: bool,
}
