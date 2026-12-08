// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use crate::model::ExecutionResult;

/// Retains outcomes that completed before an infrastructure failure.
#[derive(Debug)]
pub(in crate::report) struct CompletedCommands {
    /// Commands completed before the failure occurred.
    pub(in crate::report) results: Vec<ExecutionResult>,
}

impl std::fmt::Display for CompletedCommands {
    /// Formats a concise description of the completed command count.
    ///
    /// # Parameters
    ///
    /// * `formatter` receives the formatted infrastructure failure context.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` after the context has been formatted.
    ///
    /// # Errors
    ///
    /// Returns the formatter's error if it cannot accept the output.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "infrastructure failure after {} completed commands",
            self.results.len()
        )
    }
}
