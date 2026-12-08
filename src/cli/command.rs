// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Supported command-line operations.

use clap::Subcommand;

use super::AndroidOwnerArgs;
use super::AndroidRunnerArgs;
use super::CheckArgs;
use super::CleanArgs;
use super::SelectionArgs;
use super::SetupArgs;

/// Represents a user-facing or internal coordinator operation.
#[derive(Debug, Subcommand)]
pub(super) enum Command {
    /// Reports host capability and project configuration status.
    Doctor,
    /// Prints the selected suite execution plan.
    Plan(
        /// Platform and suite filters used to build the plan.
        SelectionArgs,
    ),
    /// Executes selected suites and reports their results.
    Check(
        /// Selection and cleanup settings for the execution.
        CheckArgs,
    ),
    /// Prints preparation guidance for selected platforms.
    Setup(
        /// Platforms for which preparation guidance is requested.
        SetupArgs,
    ),
    /// Removes a registered run or recovers stale runs.
    Clean(
        /// Run identifier or stale-run recovery selection.
        CleanArgs,
    ),
    /// Serves the internal guest protocol.
    #[command(hide = true)]
    Guest,
    /// Runs the internal Android command forwarding process.
    #[command(hide = true)]
    AndroidRunner(
        /// Argument vector forwarded to the runner.
        AndroidRunnerArgs,
    ),
    /// Manages the internal Android emulator owner process.
    #[command(hide = true)]
    AndroidOwner(
        /// Context path and child-process role for the owner.
        AndroidOwnerArgs,
    ),
}
