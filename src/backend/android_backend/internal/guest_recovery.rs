// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Ownership verification and cleanup of a reconnected Android guest.

use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use anyhow::ensure;

use super::AndroidBackend;
use super::registration::AndroidRegistration;
use super::update_registration;
use crate::android_runner;
use crate::backend::Backend;
use crate::model::CleanupPolicy;
use crate::model::RunId;
use crate::model::SessionContext;

/// Clears pending guest state after verifying the registered root's ownership.
///
/// # Parameters
///
/// * `backend` — reconnected Android backend holding the device lease.
/// * `path` — durable registration to update if the guest root is already
///   absent.
/// * `registration` — saved runner and toolchain settings for the guest.
///
/// # Errors
///
/// Returns an error if the ownership probe fails, the marker does not match,
/// or pending cleanup cannot be completed or recorded.
pub(super) fn clean_registered_guest(
    backend: &mut AndroidBackend,
    path: &Path,
    registration: &AndroidRegistration,
) -> Result<()> {
    let remote = android_runner::device_root(&registration.runner);
    let state = format!(
        "if test ! -e {remote}; then printf absent; elif test ! -L {remote} && test ! -L {remote}/.owner && test \"$(cat {remote}/.owner)\" = {}; then printf owned; else printf unowned; fi",
        registration.runner.token
    );
    let status = android_runner::adb(
        &registration.runner,
        &["shell".into(), "-T".into(), state],
        Duration::from_secs(10),
    )?;
    if status == b"absent" {
        update_registration(path, |value| {
            value.guest_cleanup_pending = false;
            value.bootstrap = "cleaned".into();
        })?;
        backend.remote_created = false;
        return Ok(());
    }
    ensure!(
        status == b"owned",
        "registered Android root has no matching owner marker; cleanup refused"
    );
    let report = backend.cleanup(&SessionContext {
        run_id: RunId(registration.runner.run_id.clone()),
        host_run_dir: registration.runner.local_root.clone(),
        snapshot_root: registration.runner.project_root.clone(),
        project_relative: PathBuf::new(),
        report_dir: registration.runner.report_dir.clone(),
        toolchain: registration.toolchain.clone(),
        cleanup: CleanupPolicy::Enabled,
    })?;
    ensure!(report.errors.is_empty(), "{}", report.errors.join("; "));
    Ok(())
}
