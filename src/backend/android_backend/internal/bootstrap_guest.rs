// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Durable setup of the guest workspace for a new Android session.

use std::time::Duration;

use anyhow::Context;
use anyhow::Result;

use super::AndroidBackend;
use super::update_registration;
use crate::android_runner;
use crate::android_runner::RunnerContext;

impl AndroidBackend {
    /// Records the cleanup obligation before creating the guest workspace and
    /// installing its supervisor.
    ///
    /// # Parameters
    ///
    /// * `runner` — selected device and ownership token for the workspace.
    /// * `toolchain` — Rust toolchain used to build the guest supervisor.
    ///
    /// # Errors
    ///
    /// Returns an error if compilation, registration, or guest setup fails.
    pub(super) fn bootstrap_guest(&mut self, runner: &RunnerContext, toolchain: &str) -> Result<()> {
        self.build_helper(runner, toolchain)?;
        let remote = android_runner::device_root(runner);
        let bootstrap = format!(
            "trap '' HUP; umask 077; test ! -L /data/local/tmp/rs-infra-platform && mkdir -p /data/local/tmp/rs-infra-platform && mkdir {remote} && (set -C; printf '%s' {} > {remote}/.owner) && sync",
            runner.token
        );
        update_registration(self.registration.as_ref().context("registration missing")?, |value| {
            value.guest_cleanup_pending = true;
            value.bootstrap = "root_intent".into();
        })?;
        self.remote_created = true;
        android_runner::adb(
            runner,
            &["shell".into(), "-T".into(), bootstrap],
            Duration::from_secs(10),
        )?;
        update_registration(self.registration.as_ref().context("registration missing")?, |value| {
            value.bootstrap = "root_created".into()
        })?;
        self.install_helper()?;
        Ok(())
    }
}
