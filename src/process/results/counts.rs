// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

/// Accumulates complete libtest summary counts from the stdout log.
#[derive(Default)]
pub(in crate::process) struct Counts {
    /// Number of passed tests reported by complete summaries.
    pub(in crate::process) passed: u64,
    /// Number of failed tests reported by complete summaries.
    pub(in crate::process) failed: u64,
    /// Number of ignored tests reported by complete summaries.
    pub(in crate::process) ignored: u64,
}
