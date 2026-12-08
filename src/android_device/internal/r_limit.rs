// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
/// Linux/Bionic resource-limit layout passed to `getrlimit` through FFI.
#[repr(C)]
struct RLimit {
    /// Current soft limit in the platform's `rlim_t` representation.
    current: usize,
    /// Maximum hard limit in the platform's `rlim_t` representation.
    maximum: usize,
}
