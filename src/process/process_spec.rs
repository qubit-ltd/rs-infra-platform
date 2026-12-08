// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Configuration and output contract for one controlled child invocation.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

/// Describes one controlled child invocation and its output contract.
pub(crate) struct ProcessSpec {
    /// Executable followed by its literal argument vector.
    pub(crate) argv: Vec<String>,
    /// Working directory used for the child.
    pub(crate) cwd: PathBuf,
    /// Environment overrides applied on top of the inherited environment.
    pub(crate) env: BTreeMap<OsString, OsString>,
    /// Maximum duration before the process tree is stopped.
    pub(crate) timeout: Duration,
    /// File receiving streamed standard output.
    pub(crate) stdout: PathBuf,
    /// File receiving streamed standard error.
    pub(crate) stderr: PathBuf,
}
