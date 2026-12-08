// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

use serde::Deserialize;
use serde::Serialize;

/// Records the identity needed to distinguish an owned VM from a reused PID.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct OwnedVm {
    /// Host identity on which QEMU was started, if available.
    pub(in super::super) host_id: Option<String>,
    /// Boot identity on which QEMU was started, if available.
    pub(in super::super) boot_id: Option<String>,
    /// QEMU process identifier, absent if startup ended before it was recorded.
    pub(in super::super) pid: Option<u32>,
    /// Process start marker protecting against PID reuse.
    pub(in super::super) process_start: Option<String>,
    /// QEMU UUID used to verify the control socket owner.
    pub(in super::super) uuid: String,
}
