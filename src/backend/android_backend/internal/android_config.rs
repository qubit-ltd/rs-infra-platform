// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Private configuration for Android SDK, NDK, and device selection.

use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

/// Machine-level settings used to build and run Android workloads.
///
/// Optional fields select exactly one borrowed device serial or owned AVD;
/// defaults supply the API level, ABI, emulator port, timeout, and Cargo tool.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AndroidConfig {
    /// Absolute root of the Android SDK installation.
    pub(super) sdk_root: PathBuf,
    /// Installed NDK version directory name.
    pub(super) ndk_version: String,
    /// Android platform API level, defaulting to the supported latest level.
    #[serde(default = "default_api")]
    pub(super) api: u32,
    /// Android ABI triple selector, defaulted for the host architecture.
    #[serde(default = "default_abi")]
    pub(super) abi: String,
    /// Serial of a borrowed device; mutually exclusive with `avd`.
    pub(super) serial: Option<String>,
    /// Name of an owned AVD; mutually exclusive with `serial`.
    pub(super) avd: Option<String>,
    /// AVD directory, defaulted from the Android user environment if absent.
    pub(super) avd_home: Option<PathBuf>,
    /// Even console port reserved for the selected emulator.
    #[serde(default = "default_port")]
    pub(super) emulator_port: u16,
    /// Maximum emulator boot wait in seconds.
    #[serde(default = "default_boot_timeout")]
    pub(super) boot_timeout_seconds: u64,
    /// Cargo executable used for the Android build.
    #[serde(default = "default_cargo")]
    pub(super) cargo: String,
}

/// Supplies the default Android API level.
fn default_api() -> u32 {
    35
}

/// Selects the host-appropriate Android ABI default.
fn default_abi() -> String {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "arm64-v8a"
    } else {
        "x86_64"
    }
    .into()
}

/// Supplies the default emulator console port.
fn default_port() -> u16 {
    5580
}

/// Supplies the default emulator boot timeout in seconds.
fn default_boot_timeout() -> u64 {
    180
}

/// Supplies the default Cargo executable name.
fn default_cargo() -> String {
    "cargo".into()
}
