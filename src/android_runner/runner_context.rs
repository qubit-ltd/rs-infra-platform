// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Private configuration shared by the host-side Android runner operations.

use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

/// Holds the validated paths, identity, and limits for one Android test run.
///
/// The context is serialized to an owner-only file and rejected when its
/// protocol fields or paths do not satisfy the runner's constraints.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunnerContext {
    /// Wire protocol version expected by the host runner and device helper.
    pub(crate) protocol_version: u32,
    /// Run-scoped identifier used in remote directory names.
    pub(crate) run_id: String,
    /// Secret used to authenticate supervisor operations on the device.
    pub(crate) token: String,
    /// Fixed adb device serial selected for this run.
    pub(crate) serial: String,
    /// Absolute path to the adb executable.
    pub(crate) adb: PathBuf,
    /// Absolute path to the readelf executable.
    pub(crate) readelf: PathBuf,
    /// Directory containing deployable Android NDK runtime libraries.
    pub(crate) ndk_libraries: PathBuf,
    /// Shared-library names provided by the Android system image.
    pub(crate) system_libraries: Vec<String>,
    /// Android target triple used to validate executable and library ABIs.
    pub(crate) target: String,
    /// Host directory used for per-invocation staging and adb output.
    pub(crate) local_root: PathBuf,
    /// Host directory where device results and logs are archived.
    pub(crate) report_dir: PathBuf,
    /// Project root against which relative test data paths are resolved.
    pub(crate) project_root: PathBuf,
    /// Relative project data paths copied into the device work directory.
    pub(crate) data: Vec<PathBuf>,
    /// Maximum device-side test runtime in seconds.
    pub(crate) timeout_seconds: u64,
}
