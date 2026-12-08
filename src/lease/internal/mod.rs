// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Private implementation types used by lease ownership.

mod authority;
mod lease_lock;

pub(super) use self::authority::Authority;
pub(super) use self::lease_lock::LeaseLock;
