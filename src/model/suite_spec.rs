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

use super::CommandSpec;
use super::Platform;

/// Defines the commands and platform constraints for one test suite.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SuiteSpec {
    /// Stable identifier used in reports and run records.
    pub(crate) id: String,
    /// Platforms on which the suite may run.
    pub(crate) platforms: Vec<Platform>,
    /// Optional target triple passed to suite commands.
    pub(crate) target: Option<String>,
    /// Commands executed in their configured order.
    pub(crate) commands: Vec<CommandSpec>,
    /// Maximum allowed duration for each command, in seconds.
    pub(crate) timeout_seconds: u64,
    /// Minimum number of tests that must be discovered.
    pub(crate) minimum_tests: u64,
    /// Additional environment or tool requirements for the suite.
    #[serde(default)]
    pub(crate) requirements: Vec<String>,
    /// Project-relative files copied or made available to the suite.
    #[serde(default)]
    pub(crate) data: Vec<PathBuf>,
}
