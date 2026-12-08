// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Storage settings for the machine configuration.

use std::path::PathBuf;

use serde::Deserialize;

/// Selects the persistent state directory used by the coordinator.
///
/// An empty root asks the host configuration loader to choose a per-user
/// platform default; a configured root must be absolute.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StorageConfig {
    /// Absolute directory used for persistent coordinator state.
    #[serde(default)]
    pub(crate) root: PathBuf,
}
