// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Platform and suite selection options.

use clap::Args;

use crate::model::Platform;

/// Selects platforms and suites, with optional platform requirements.
#[derive(Debug, Args)]
pub(super) struct SelectionArgs {
    /// Platforms to include; an empty list selects configured defaults.
    #[arg(long, value_delimiter = ',')]
    pub(super) platform: Vec<Platform>,
    /// Suite identifiers to include; an empty list selects configured suites.
    #[arg(long, value_delimiter = ',')]
    pub(super) suite: Vec<String>,
    /// Platforms that must be executable for the command to proceed.
    #[arg(long, value_delimiter = ',')]
    pub(super) require: Vec<Platform>,
}
