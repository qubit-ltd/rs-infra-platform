// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Durable registration record for Android session recovery.

use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use super::android_config::AndroidConfig;
use super::identity::Identity;
use crate::android_runner::RunnerContext;

/// Durable recovery state for one Android execution environment.
///
/// The backend persists this record in a private file so recovery can resume
/// cleanup after the original session exits. It contains the runner token.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AndroidRegistration {
    /// Format version used to validate persisted registration records.
    pub(super) version: u32,
    /// Shared host storage root leased by this environment.
    pub(super) storage_root: PathBuf,
    /// Durable owner lifecycle state label.
    pub(super) owner_state: String,
    /// Runner paths, serial, and token required for recovery operations.
    pub(super) runner: RunnerContext,
    /// Validated Android machine settings used by the run.
    pub(super) settings: AndroidConfig,
    /// Rust toolchain identifier used to build the helper.
    pub(super) toolchain: String,
    /// Whether this session uses an owned AVD instead of a borrowed device.
    pub(super) owned: bool,
    /// Whether owned shutdown still requires confirmation.
    pub(super) owned_stop_pending: bool,
    /// Whether guest-side artifacts still require cleanup.
    pub(super) guest_cleanup_pending: bool,
    /// Most recent bootstrap phase persisted for recovery.
    pub(super) bootstrap: String,
    /// Token correlating stop requests with this owner generation.
    pub(super) generation: String,
    /// Identity of the supervising owner process, when recorded.
    pub(super) guard: Option<Identity>,
    /// Identity of the emulator process, when recorded.
    pub(super) emulator: Option<Identity>,
    /// Identity of the lifetime anchor process, when recorded.
    pub(super) anchor: Option<Identity>,
}
