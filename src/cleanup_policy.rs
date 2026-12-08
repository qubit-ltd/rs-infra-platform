// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Resolves the coordinator's cleanup policy before starting any environment.

use anyhow::Result;

/// Resolves the cleanup setting, giving an explicit CLI choice precedence over
/// the environment.
///
/// # Parameters
///
/// - `cli`: An explicit CLI choice. When absent, the environment value is used.
/// - `value`: The environment value. The supported values are `1`, `true`,
///   `on`, `0`, `false`, and `off`, matched case-insensitively. An absent value
///   enables cleanup by default.
///
/// # Returns
///
/// Whether cleanup is enabled for the run.
///
/// # Errors
///
/// Returns an error when the environment value is empty or unsupported and
/// there is no explicit CLI choice.
pub(crate) fn resolve_cleanup(cli: Option<bool>, value: Option<&str>) -> Result<bool> {
    if let Some(enabled) = cli {
        return Ok(enabled);
    }
    match value {
        None => Ok(true),
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" => Ok(true),
            "0" | "false" | "off" => Ok(false),
            _ => anyhow::bail!("invalid RS_INFRA_PLATFORM_CLEANUP value: {raw:?}"),
        },
    }
}
