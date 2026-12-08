// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Internal Android emulator owner options.

use std::path::PathBuf;

use clap::Args;

/// Identifies the owner context and process role for emulator management.
#[derive(Debug, Args)]
pub(super) struct AndroidOwnerArgs {
    /// Path to the serialized owner context.
    #[arg(long)]
    pub(super) context: PathBuf,
    /// Runs as a child process rather than the top-level owner.
    #[arg(long)]
    pub(super) child: bool,
}
