// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use super::OwnedVm;
use crate::model::SessionContext;

/// Durable state needed to resume guest cleanup and owned-VM shutdown.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Session {
    /// Run context persisted for the guest cleanup request.
    pub(in super::super) context: SessionContext,
    /// Authentication token reused by recovery requests.
    pub(in super::super) token: String,
    /// Image path identifying the configured VM.
    pub(in super::super) image: PathBuf,
    /// QMP socket path identifying the configured VM.
    pub(in super::super) qmp_socket: PathBuf,
    /// SSH alias identifying the configured guest.
    pub(in super::super) ssh_alias: String,
    /// Whether guest artifacts may remain registered.
    #[serde(alias = "pending")]
    pub(in super::super) guest_pending: bool,
    /// Whether shutdown of a VM owned by this process remains pending.
    #[serde(default)]
    pub(in super::super) owned_stop_pending: bool,
    /// Process identity required to stop the owned VM safely.
    #[serde(default)]
    pub(in super::super) owned: Option<OwnedVm>,
}
