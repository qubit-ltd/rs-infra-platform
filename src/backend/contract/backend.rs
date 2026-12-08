// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Shared backend lifecycle contract.

use anyhow::Result;

use crate::model::Capability;
use crate::model::CleanupReport;
use crate::model::EnvironmentInfo;
use crate::model::ExecutionResult;
use crate::model::SessionContext;
use crate::model::SuiteSpec;

/// Implementations receive machine-specific settings in their constructors.
pub(crate) trait Backend {
    /// Reports readiness without installing tools or starting environments.
    ///
    /// # Returns
    ///
    /// The current readiness assessment for this backend.
    ///
    /// # Errors
    ///
    /// Returns an error if the backend cannot produce a readiness assessment.
    fn probe(&self) -> Result<Capability>;
    /// Prepares this run and returns its actual environment; startup errors are
    /// fatal.
    ///
    /// # Parameters
    ///
    /// * `context` — the run context containing paths and execution settings.
    ///
    /// # Returns
    ///
    /// The environment created for this run.
    ///
    /// # Errors
    ///
    /// Returns an error if the environment cannot be started.
    fn start(&mut self, context: &SessionContext) -> Result<EnvironmentInfo>;
    /// Executes suite commands and records their actual outcomes and log paths.
    ///
    /// # Parameters
    ///
    /// * `suite` — the commands and expectations to execute.
    /// * `context` — the run context containing paths and execution settings.
    ///
    /// # Returns
    ///
    /// The outcome and log path for each executed command.
    ///
    /// # Errors
    ///
    /// Returns an error if the backend cannot execute or record the suite.
    fn execute(&mut self, suite: &SuiteSpec, context: &SessionContext) -> Result<Vec<ExecutionResult>>;
    /// Removes only owned run artifacts, preserving cleanup failures in the
    /// report.
    ///
    /// # Parameters
    ///
    /// * `context` — the run context identifying this backend's owned
    ///   artifacts.
    ///
    /// # Returns
    ///
    /// A report of cleanup outcomes, including failures that could be recorded.
    ///
    /// # Errors
    ///
    /// Returns an error if the backend cannot produce a cleanup report.
    fn cleanup(&mut self, context: &SessionContext) -> Result<CleanupReport>;
    /// Stops environments started by this tool, including when cleanup is
    /// disabled.
    ///
    /// # Errors
    ///
    /// Returns an error if a started environment cannot be stopped.
    fn stop(&mut self) -> Result<()>;
}
