// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
/// Stops an invocation's process group on early return while ownership remains.
struct GroupGuard(
    /// Process-group ID owned by this invocation, or `None` after confirmation.
    Option<i32>,
);

impl Drop for GroupGuard {
    /// Sends SIGKILL if normal completion did not release the process group.
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = stop_group(group, 9);
        }
    }
}
