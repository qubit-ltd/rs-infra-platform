// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use serde::Serialize;

/// Describes how a host can provide a requested target platform.
#[must_use = "the selected route determines which environment executes a suite"]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Route {
    /// Runs the suite directly on the matching host platform.
    Native,
    /// Runs a Windows target from a Linux host through a virtual machine.
    WindowsVm,
    /// Runs an Android target from a Linux or macOS host through an emulator.
    AndroidEmulator,
    /// Indicates that this host cannot provide the requested target.
    Unsupported,
}
