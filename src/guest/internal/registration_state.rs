// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Lifecycle states persisted with a guest registration.

use serde::Deserialize;
use serde::Serialize;

/// Durable state of registration creation and rollback.
#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::guest) enum RegistrationState {
    /// Registration is durable but allocation or preparation is incomplete.
    Preparing,
    /// The run is allocated and ready for guest operations.
    #[default]
    Active,
    /// Preparation failed and cleanup completed, leaving no active run.
    Rolledback,
}
