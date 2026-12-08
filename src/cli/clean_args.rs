// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Registered-run cleanup options.

use clap::Args;

/// Selects one registered run or stale-run recovery for cleanup.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub(super) struct CleanArgs {
    /// Identifier of the specific run to remove.
    #[arg(long)]
    pub(super) run: Option<String>,
    /// Recovers all stale registered runs.
    #[arg(long)]
    pub(super) stale: bool,
}
