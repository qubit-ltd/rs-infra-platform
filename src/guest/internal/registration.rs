// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Persisted guest registration record.

use serde::Deserialize;
use serde::Serialize;

use super::registration_state::RegistrationState;
use crate::model::RunId;

/// Authenticated link between a guest run ID and its allocated run record.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::guest) struct Registration {
    /// Allocated internal run ID, absent while allocation is unresolved.
    pub(in crate::guest) internal_id: Option<RunId>,
    /// Token required to authenticate subsequent guest operations.
    pub(in crate::guest) token: String,
    /// Owner identity bound to the allocated run, when allocation completed.
    pub(in crate::guest) owner: Option<String>,
    /// Durable lifecycle state used to distinguish pending and terminal setup.
    #[serde(default)]
    pub(in crate::guest) state: RegistrationState,
}
