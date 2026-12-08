// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

//! Private configuration, recovery state, and monitor transport for the Windows
//! backend.

mod owned_vm;
mod qmp;
mod session;
mod settings;
mod stop_guard;

pub(super) use self::owned_vm::OwnedVm;
pub(super) use self::qmp::qmp;
pub(super) use self::session::Session;
pub(super) use self::settings::Settings;
pub(super) use self::stop_guard::StopGuard;
