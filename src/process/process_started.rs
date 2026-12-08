// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Typed marker for setup failures after a child process has started.

use std::error::Error;
use std::fmt::Display;
use std::fmt::Formatter;
use std::fmt::Result;

/// Marks setup failures that occurred after the child could execute code.
#[derive(Debug)]
pub(super) struct ProcessStarted;

impl Display for ProcessStarted {
    /// Writes a stable description of a post-spawn setup failure.
    ///
    /// # Parameters
    ///
    /// - `formatter`: The formatter that receives the description.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` when the description is written successfully.
    ///
    /// # Errors
    ///
    /// Returns the formatting error if the destination rejects the write.
    fn fmt(&self, formatter: &mut Formatter<'_>) -> Result {
        formatter.write_str("process started before setup failed")
    }
}

impl Error for ProcessStarted {}

#[cfg(test)]
mod tests {
    use super::ProcessStarted;

    #[test]
    fn test_process_started_error_has_stable_display() {
        assert_eq!(ProcessStarted.to_string(), "process started before setup failed");
    }
}
