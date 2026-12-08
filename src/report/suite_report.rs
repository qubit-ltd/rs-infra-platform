// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use serde::Serialize;

use crate::model::EnvironmentInfo;
use crate::model::ExecutionResult;
use crate::model::Platform;

/// Captures one platform suite's execution status and test outcomes.
#[derive(Debug, Serialize)]
pub(crate) struct SuiteReport {
    /// Stable identifier of the configured suite.
    pub(crate) suite_id: String,
    /// Platform on which this suite was selected to run.
    pub(crate) platform: Platform,
    /// Human-readable terminal or intermediate suite state.
    pub(crate) status: String,
    /// Environment details when discovery completed successfully.
    pub(crate) environment: Option<EnvironmentInfo>,
    /// Commands executed as part of this suite.
    pub(crate) commands: Vec<ExecutionResult>,
    /// Number of tests that passed.
    pub(crate) tests_passed: u64,
    /// Number of tests that failed.
    pub(crate) tests_failed: u64,
    /// Number of tests skipped by the test runner.
    pub(crate) tests_ignored: u64,
    /// Human-readable suite-specific errors.
    pub(crate) errors: Vec<String>,
}
