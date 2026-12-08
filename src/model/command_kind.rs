// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use serde::Deserialize;
use serde::Serialize;

/// Classifies a command in a configured test suite.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CommandKind {
    /// Checks source or configuration without producing a build artifact.
    Check,
    /// Compiles the project or a selected target.
    Build,
    /// Runs the project's tests.
    Test,
}
