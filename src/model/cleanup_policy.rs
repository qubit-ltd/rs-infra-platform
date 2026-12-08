// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Cleanup policy type and its configuration resolution method.

use anyhow::Result;
use serde::Deserialize;
use serde::Serialize;

use crate::cleanup_policy::resolve_cleanup;

/// Selects whether completed run resources are removed automatically.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CleanupPolicy {
    /// Remove run resources when execution finishes.
    Enabled,
    /// Retain run resources for inspection or reuse.
    Disabled,
}

impl CleanupPolicy {
    /// Resolves the run policy, rejecting invalid environment values without a
    /// CLI override.
    ///
    /// # Parameters
    ///
    /// - `cli`: An explicit CLI choice. When absent, `value` is used.
    /// - `value`: The environment value. If absent, cleanup defaults to
    ///   enabled. Supported values are `1`, `true`, `on`, `0`, `false`, and
    ///   `off`, matched case-insensitively.
    ///
    /// # Returns
    ///
    /// The cleanup policy for the run.
    ///
    /// # Errors
    ///
    /// Returns an error when `value` is empty or unsupported and `cli` is
    /// `None`.
    pub(crate) fn resolve(cli: Option<bool>, value: Option<&str>) -> Result<Self> {
        Ok(if resolve_cleanup(cli, value)? {
            Self::Enabled
        } else {
            Self::Disabled
        })
    }
}
