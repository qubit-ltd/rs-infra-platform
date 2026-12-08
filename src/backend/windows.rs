// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! QEMU/KVM Windows lifecycle and fixed-command SSH guest transport.

#[path = "windows_backend.rs"]
mod windows_backend;

pub(crate) use self::windows_backend::WindowsBackend;
pub(crate) use self::windows_backend::recover_cleanup;
pub(crate) use self::windows_backend::recover_stop;
