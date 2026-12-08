// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Parsed top-level CLI options.

use std::path::PathBuf;

use clap::Parser;

use crate::cli::Command;

/// Selects the project directory and one command for the coordinator.
#[derive(Debug, Parser)]
#[command(version, about = "Run project platform suites in local environments")]
pub(in crate::cli) struct Cli {
    /// Project root used to load configuration and run suites.
    #[arg(long, global = true, default_value = ".")]
    pub(in crate::cli) project: PathBuf,
    /// Operation to perform after parsing the shared project option.
    #[command(subcommand)]
    pub(in crate::cli) command: Command,
}
