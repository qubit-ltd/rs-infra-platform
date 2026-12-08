// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

use std::path::PathBuf;

use anyhow::Result;
use anyhow::ensure;
use serde::Deserialize;
use serde::Serialize;

/// Holds the QEMU, guest, SSH, resource, and timeout settings parsed from
/// the `[windows]` table.
///
/// Deserialization rejects unknown keys and supplies defaults for optional
/// fields. The backend validates the parsed settings before use.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Settings {
    /// Absolute path to the QEMU executable.
    pub(in super::super) qemu: PathBuf,
    /// Absolute path to the Windows disk image.
    pub(in super::super) image: PathBuf,
    /// Absolute path to the dedicated QMP Unix socket.
    pub(in super::super) qmp_socket: PathBuf,
    /// SSH configuration alias used to reach the guest.
    pub(in super::super) ssh_alias: String,
    /// Configured guest root that must match the root reported at registration.
    pub(in super::super) guest_root: String,
    /// SSH client executable, defaulting to `ssh`.
    #[serde(default = "default_ssh")]
    pub(in super::super) ssh: PathBuf,
    /// Guest memory allocation in mebibytes.
    #[serde(default = "default_memory")]
    pub(in super::super) memory_mib: u32,
    /// Number of virtual CPUs assigned to QEMU.
    #[serde(default = "default_cpus")]
    pub(in super::super) cpus: u16,
    /// Host port forwarded to guest SSH.
    #[serde(default = "default_port")]
    pub(in super::super) ssh_port: u16,
    /// Maximum guest startup wait in seconds.
    #[serde(default = "default_startup")]
    pub(in super::super) startup_timeout_seconds: u64,
    /// Maximum graceful shutdown wait in seconds.
    #[serde(default = "default_shutdown")]
    pub(in super::super) shutdown_timeout_seconds: u64,
}

impl Settings {
    /// Checks the settings required to start a VM and connect to its guest.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid SSH alias, VM path, socket location,
    /// resource limit, timeout, or guest root.
    pub(in super::super) fn validate(&self) -> Result<()> {
        ensure!(
            !self.ssh_alias.is_empty()
                && self
                    .ssh_alias
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                && !self.ssh_alias.starts_with('-'),
            "invalid Windows SSH host alias"
        );
        ensure!(
            self.qemu.is_absolute() && self.image.is_absolute() && self.qmp_socket.is_absolute(),
            "Windows image and QMP socket must be absolute paths"
        );
        ensure!(
            self.qmp_socket.file_name().is_some_and(|name| name == "windows.qmp")
                && !self.qmp_socket.to_string_lossy().contains(',')
                && self.qmp_socket.as_os_str().len() < 100,
            "QMP socket must be named windows.qmp in a dedicated tool directory"
        );
        ensure!(
            self.memory_mib >= 512
                && self.cpus > 0
                && self.ssh_port > 0
                && self.startup_timeout_seconds > 0
                && self.shutdown_timeout_seconds > 0,
            "invalid Windows resource or timeout setting"
        );
        ensure!(
            !self.guest_root.is_empty() && !self.guest_root.contains('\0'),
            "invalid configured guest root"
        );
        Ok(())
    }
}

/// Supplies the default executable name for SSH.
///
/// # Returns
///
/// An owned path containing the bare executable name `ssh`.
#[must_use]
fn default_ssh() -> PathBuf {
    "ssh".into()
}

/// Supplies the default guest memory allocation in mebibytes.
///
/// # Returns
///
/// A guest memory allocation of 4096 MiB.
#[must_use]
#[inline]
fn default_memory() -> u32 {
    4096
}

/// Supplies the default virtual CPU count.
///
/// # Returns
///
/// Two virtual CPUs.
#[must_use]
#[inline]
fn default_cpus() -> u16 {
    2
}

/// Supplies the default host port forwarded to guest SSH.
///
/// # Returns
///
/// Host port 2222.
#[must_use]
#[inline]
fn default_port() -> u16 {
    2222
}

/// Supplies the default guest startup timeout in seconds.
///
/// # Returns
///
/// A startup timeout of 180 seconds.
#[must_use]
#[inline]
fn default_startup() -> u64 {
    180
}

/// Supplies the default graceful shutdown timeout in seconds.
///
/// # Returns
///
/// A graceful shutdown timeout of 60 seconds.
#[must_use]
#[inline]
fn default_shutdown() -> u64 {
    60
}
