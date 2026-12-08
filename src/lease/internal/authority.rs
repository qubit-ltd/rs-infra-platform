// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Identity record binding a lease store to its lock directory.

use serde::Deserialize;
use serde::Serialize;

use crate::lease::FileIdentity;

/// Records the filesystem identities that authorize lease registration.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(in crate::lease) struct Authority {
    /// Identity of the lease store directory.
    pub(in crate::lease) store: FileIdentity,
    /// Identity of the lock directory inside the store.
    pub(in crate::lease) locks: FileIdentity,
}
