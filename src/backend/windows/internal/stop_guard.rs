// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

use std::process::Child;

/// Owns the QEMU child during shutdown and attempts cleanup when dropped.
pub(in super::super) struct StopGuard {
    /// Owned process handle used to poll, terminate, and reap the QEMU child.
    pub(in super::super) child: Child,
}

impl Drop for StopGuard {
    /// Attempts to terminate the child, then waits for it to exit.
    ///
    /// This may block. Both operations are best effort and their errors are
    /// discarded during drop.
    fn drop(&mut self) {
        // Also runs on an unexpected polling or QMP error after ownership was
        // taken.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
