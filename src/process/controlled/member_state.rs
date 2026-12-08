// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Reuse-resistant operating-system observation for one process group member.

/// Records a process start token and group reported by the host operating
/// system.
pub(super) struct MemberState {
    /// Token used to reject reuse of the same numeric PID.
    pub(super) start: String,
    /// Process group reported for the recorded process.
    pub(super) group: i32,
}
