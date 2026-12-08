// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Typed marker for cleanup failures that have not proved process termination.

use std::error::Error;
use std::fmt::Display;
use std::fmt::Formatter;
use std::fmt::Result as FmtResult;

use crate::process::StopIdentity;

/// Marks cleanup errors for which termination has not yet been proven.
#[derive(Debug)]
pub(in crate::process) struct TreeStopFailed {
    /// `Some` holds the identity retained for a cleanup retry. `None` means
    /// no retryable identity was retained.
    pub(in crate::process) identity: Option<StopIdentity>,
}

impl Display for TreeStopFailed {
    /// Formats the stable summary used for an unconfirmed process-tree stop.
    ///
    /// # Parameters
    ///
    /// * `formatter` — receives the fixed summary without the retained
    ///   identity.
    ///
    /// # Returns
    ///
    /// `Ok(())` when the formatter accepts the summary.
    ///
    /// # Errors
    ///
    /// Propagates the formatting error if writing the summary fails.
    #[inline]
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str("process tree termination remains unconfirmed")
    }
}

impl Error for TreeStopFailed {}
