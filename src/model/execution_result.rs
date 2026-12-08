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

/// Captures the process status, test counts, and output paths for a command.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExecutionResult {
    /// Exit status, or `None` when the process did not produce one.
    pub(crate) exit_code: Option<i32>,
    /// Whether the command exceeded its configured time limit.
    pub(crate) timed_out: bool,
    /// Whether cancellation stopped the command.
    pub(crate) cancelled: bool,
    /// Number of tests reported as passing.
    pub(crate) tests_passed: u64,
    /// Number of tests reported as failing.
    pub(crate) tests_failed: u64,
    /// Number of tests reported as ignored.
    pub(crate) tests_ignored: u64,
    /// File containing captured standard output.
    pub(crate) stdout: PathBuf,
    /// File containing captured standard error.
    pub(crate) stderr: PathBuf,
}
