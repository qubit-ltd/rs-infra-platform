// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Typed marker for failures that occurred before child execution began.

use std::error::Error;
use std::fmt;
use std::fmt::Display;
use std::fmt::Formatter;

/// Retains setup failure text so callers can distinguish pre-spawn errors.
#[derive(Debug)]
pub(super) struct ProcessNotStarted {
    /// Original failure text preserved for caller diagnostics.
    message: String,
}

impl ProcessNotStarted {
    /// Preserves the original failure text when marking a pre-spawn error.
    ///
    /// # Parameters
    /// * `message` — diagnostic text of the original setup failure.
    ///
    /// # Returns
    /// The marker to attach to that failure's context chain.
    #[must_use]
    #[inline]
    pub(super) fn new(message: String) -> Self {
        Self { message }
    }
}

impl Display for ProcessNotStarted {
    /// Writes the original setup failure retained by this marker.
    ///
    /// # Parameters
    /// * `formatter` — destination for the retained message.
    ///
    /// # Errors
    /// Propagates a failure writing to the formatter.
    #[inline]
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for ProcessNotStarted {}
