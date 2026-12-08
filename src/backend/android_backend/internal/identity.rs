// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Exact process identities used by Android owner recovery.

#[cfg(unix)]
use anyhow::Context;
#[cfg(unix)]
use anyhow::Result;
use serde::Deserialize;
use serde::Serialize;

use crate::process_identity;

/// Process identity persisted to avoid signaling a reused process identifier.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Identity {
    /// Numeric process identifier recorded for the owner.
    pub(super) pid: u32,
    /// Host-specific process start token used to detect identifier reuse.
    start: String,
    /// Stable host identity associated with the owner process.
    host: String,
    /// Optional boot identity that further scopes the process identifier.
    boot: Option<String>,
}

impl Identity {
    /// Reads the owner process's exact start token and the local host and boot
    /// identities.
    ///
    /// # Parameters
    ///
    /// - `pid`: The operating-system process identifier of the owner to
    ///   inspect.
    ///
    /// # Returns
    ///
    /// The identity to persist, with no boot token when the boot identity is
    /// unavailable.
    ///
    /// # Errors
    ///
    /// Returns an error if the process start token or the local host identity
    /// is unavailable.
    #[cfg(unix)]
    pub(super) fn current(pid: u32) -> Result<Self> {
        Ok(Self {
            pid,
            start: process_identity::process_start(pid).context("exact Android owner creation identity unavailable")?,
            host: process_identity::host_id().context("Android owner host identity unavailable")?,
            boot: process_identity::boot_id(),
        })
    }

    /// Checks the persisted identity against the local host and current process
    /// state.
    ///
    /// # Returns
    ///
    /// - `Some(true)` confirms that the same process is alive.
    /// - `Some(false)` indicates process exit, PID reuse, or a different known
    ///   boot session.
    /// - `None` means the recorded identity or current liveness could not be
    ///   verified.
    #[must_use]
    #[inline]
    pub(super) fn alive(&self) -> Option<bool> {
        process_identity::owner_alive(Some(&self.host), self.boot.as_deref(), self.pid, Some(&self.start))
    }
}
