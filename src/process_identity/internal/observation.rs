// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Result states shared by platform-specific process identity queries.

/// Describes whether a process is live and, if so, its creation identity.
#[must_use]
pub(in crate::process_identity) enum Observation {
    /// The process is live and has this exact creation identity.
    Alive(
        /// The kernel-provided identity used to detect PID reuse.
        String,
    ),
    /// The operating system confirmed that the process has exited.
    Dead,
    /// The process state or creation identity could not be determined.
    Unknown,
}
