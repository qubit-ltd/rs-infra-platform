// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use anyhow::Error;

use crate::model::ExecutionResult;
use crate::report::internal::completed_commands::CompletedCommands;

/// Adds completed outcomes as a thin context while preserving the original
/// typed error chain, including process-stop and transport identity markers.
///
/// # Parameters
///
/// * `error` is the original failure whose typed chain must remain intact.
/// * `results` contains outcomes completed before the failure.
///
/// # Returns
///
/// The original failure enriched with the completed outcomes.
#[must_use]
pub(crate) fn with_completed_results(error: Error, results: &[ExecutionResult]) -> Error {
    error.context(CompletedCommands {
        results: results.to_vec(),
    })
}

/// Reads completed outcomes from an infrastructure failure without consuming
/// it.
///
/// # Parameters
///
/// * `error` is the failure carrying the completed command context.
///
/// # Returns
///
/// `Some` contains outcomes completed before the failure; `None` means the
/// error has no completed-command context.
pub(crate) fn completed_results(error: &Error) -> Option<&[ExecutionResult]> {
    error
        .downcast_ref::<CompletedCommands>()
        .map(|completed| completed.results.as_slice())
}
