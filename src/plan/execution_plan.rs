// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use serde::Serialize;

use super::PlanEntry;
use crate::model::Platform;

/// Contains the selected host and ordered suite-platform entries.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ExecutionPlan {
    /// Identifies the serialized plan format version.
    pub(crate) version: u32,
    /// Records the host platform used to resolve each route.
    pub(crate) host: Platform,
    /// Lists the selected suite-platform pairs in configuration order.
    pub(crate) entries: Vec<PlanEntry>,
}
