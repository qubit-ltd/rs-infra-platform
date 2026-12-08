// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Gated launch of a registered Emulator child.

use std::env::current_exe;
use std::fs::File;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;

use anyhow::Context;
use anyhow::Result;

use super::identity::Identity;
use super::registration::AndroidRegistration;
use super::update_registration;

/// Starts the child stage and opens its gate after persisting its identity.
///
/// # Parameters
///
/// * `path` — registration record passed to the child and updated before
///   launch.
/// * `registration` — saved session state that supplies the log directory.
///
/// # Returns
///
/// The child handle, which retains the open stdin lifetime pipe.
///
/// # Errors
///
/// Returns an error if spawning, recording the identity, or opening the gate
/// fails.
pub(super) fn launch_registered_child(path: &Path, registration: &AndroidRegistration) -> Result<Child> {
    let mut child = Command::new(current_exe()?)
        .args(["android-owner", "--context"])
        .arg(path)
        .arg("--child")
        .stdin(Stdio::piped())
        .stdout(File::create(
            registration.runner.report_dir.join("emulator.stdout.log"),
        )?)
        .stderr(File::create(
            registration.runner.report_dir.join("emulator.stderr.log"),
        )?)
        .process_group(0)
        .spawn()?;
    let identity = Identity::current(child.id())?;
    update_registration(path, |value| {
        value.emulator = Some(identity);
        value.anchor = None;
    })?;
    child
        .stdin
        .as_mut()
        .context("Android child gate missing")?
        .write_all(b"G")?;
    Ok(child)
}
