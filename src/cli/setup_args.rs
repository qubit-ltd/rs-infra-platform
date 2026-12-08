// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Platform preparation options.

use clap::Args;

use crate::model::Platform;

/// Selects platforms for which setup guidance is printed.
#[derive(Debug, Args)]
pub(super) struct SetupArgs {
    /// Platforms to describe; an empty list includes every supported platform.
    #[arg(long, value_delimiter = ',')]
    pub(super) platform: Vec<Platform>,
}
