// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use std::collections::BTreeMap;

use serde::Deserialize;
use serde::Serialize;

use super::Platform;

/// Describes the environment discovered after a backend starts.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnvironmentInfo {
    /// Platform reported by the running host or guest.
    pub(crate) platform: Platform,
    /// Target triple or platform identifier reported by the environment.
    pub(crate) target: String,
    /// Human-readable operating system version.
    pub(crate) os_version: String,
    /// Filesystem type or capability description.
    pub(crate) filesystem: String,
    /// Named tool and runtime versions discovered in the environment.
    pub(crate) versions: BTreeMap<String, String>,
}
