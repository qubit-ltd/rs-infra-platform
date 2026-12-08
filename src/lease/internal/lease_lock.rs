// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Explicit release wrapper for an acquired OS file lock.

use std::fs::File;

use fs2::FileExt;

/// Unlocks the descriptor when ownership is dropped.
#[derive(Debug)]
pub(in crate::lease) struct LeaseLock {
    /// Descriptor carrying the exclusive lock.
    pub(in crate::lease) file: File,
}

impl Drop for LeaseLock {
    /// Releases ownership even if another process inherited this description.
    ///
    /// # Parameters
    ///
    /// * `self` — lock wrapper whose descriptor must be explicitly unlocked.
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}
