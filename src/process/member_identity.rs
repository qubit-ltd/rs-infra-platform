// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Reuse-resistant identity for one operating-system process.

/// Captures a process identifier together with its reuse-resistant start token.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MemberIdentity {
    /// Operating-system process identifier.
    pub(super) pid: i32,
    /// Start-time token distinguishing reuse of the same process identifier.
    pub(super) start: String,
}
