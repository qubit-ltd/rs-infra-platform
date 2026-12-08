// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Suite execution options.

use clap::Args;

use super::SelectionArgs;

/// Configures a check run and its optional cleanup behavior.
#[derive(Debug, Args)]
pub(super) struct CheckArgs {
    /// Platforms, suites, and required host capabilities for the run.
    #[command(flatten)]
    pub(super) selection: SelectionArgs,
    /// Enables cleanup of resources created during the run.
    #[arg(long, conflicts_with = "no_cleanup")]
    pub(super) cleanup: bool,
    /// Disables cleanup of resources created during the run.
    #[arg(long, conflicts_with = "cleanup")]
    pub(super) no_cleanup: bool,
}
