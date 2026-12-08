// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Native execution settings for the machine configuration.

use serde::Deserialize;

/// Selects the executable used to run native build commands.
///
/// The configured value must not be blank; when omitted, the executable name
/// defaults to `cargo` and is resolved through the process environment.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeConfig {
    /// Program name or path used to launch Cargo commands.
    #[serde(default = "default_cargo")]
    pub(crate) cargo: String,
}

/// Supplies the conventional executable name when configuration omits it.
///
/// # Returns
///
/// Returns the conventional executable name, `cargo`.
fn default_cargo() -> String {
    "cargo".to_owned()
}

impl Default for NativeConfig {
    /// Creates settings that invoke the `cargo` executable by name.
    ///
    /// # Returns
    ///
    /// Returns settings whose `cargo` field is `cargo`.
    fn default() -> Self {
        Self { cargo: default_cargo() }
    }
}
