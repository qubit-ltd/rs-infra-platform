// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Command-line entry point for local platform CI.

use std::process::ExitCode;

/// Runs the platform command-line workflow and maps its result to a process
/// exit code.
///
/// Errors are printed to standard error with their chained context before
/// returning the failure status; successful runs return the platform's
/// canonical success status.
fn main() -> ExitCode {
    match qubit_infra_platform::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}
