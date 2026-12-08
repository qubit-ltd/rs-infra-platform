// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Result record returned by the Android device supervisor.

use serde::Serialize;

/// Represents a completed device process outcome before host-side conversion.
#[derive(Debug, Serialize)]
pub(crate) struct DeviceResult {
    /// Process exit code, absent when the process terminated by signal.
    pub(crate) exit_code: Option<i32>,
    /// Terminating signal, absent when the process exited normally.
    pub(crate) signal: Option<i32>,
    /// Whether the device-side timeout stopped the test process.
    pub(crate) timed_out: bool,
    /// Whether the supervisor reports that the invocation was cancelled.
    pub(crate) cancelled: bool,
}
