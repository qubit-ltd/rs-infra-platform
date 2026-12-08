// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use super::CommandKind;

/// Describes one process invocation in a suite.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CommandSpec {
    /// The kind of work performed by this invocation.
    pub(crate) kind: CommandKind,
    /// Executable and arguments, with the executable at index zero.
    pub(crate) argv: Vec<String>,
    /// Working directory used to resolve this invocation.
    pub(crate) cwd: PathBuf,
}
