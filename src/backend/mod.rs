// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Backend implementations for native and guest environments.

pub(crate) mod android_backend;
mod contract;
pub(crate) mod native_backend;
pub(crate) mod windows;

pub(crate) use self::android_backend as android;
pub(crate) use self::contract::Backend;
pub(crate) use self::native_backend as native;
