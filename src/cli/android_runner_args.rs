// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Internal Android runner forwarding options.

use clap::Args;

/// Holds the required argument vector forwarded to the Android runner.
#[derive(Debug, Args)]
pub(super) struct AndroidRunnerArgs {
    /// Arguments passed unchanged to the Android runner process.
    #[arg(trailing_var_arg = true, required = true, allow_hyphen_values = true)]
    pub(super) argv: Vec<String>,
}
