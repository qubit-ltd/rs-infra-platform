// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Observed cancellation and timeout state for a controlled child.

/// Captures cancellation and timeout observations made while a child runs.
#[derive(Default)]
pub(super) struct ExecutionState {
    /// Whether the shared cancellation flag ended the wait.
    pub(super) cancelled: bool,
    /// Whether the configured execution deadline ended the wait.
    pub(super) timed_out: bool,
}
