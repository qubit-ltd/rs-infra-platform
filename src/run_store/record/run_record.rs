// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Durable run record and its persistence operations.

use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use cap_fs_ext::DirExt;
use cap_std::fs::OpenOptions;
use serde::Deserialize;
use serde::Serialize;
use serde_json::to_vec_pretty;

use super::super::EnvironmentLease;
use super::super::RunState;
use super::super::now_ms;
use super::super::open_store;
use super::super::unique_id;
use super::super::validate_run_id;
use crate::lease::FileIdentity;
use crate::lease::Lease;
use crate::model::CleanupPolicy;
use crate::model::RunId;
use crate::process_identity::host_id;
use crate::process_identity::owner_alive as recorded_owner_alive;

/// Stores the ownership and cleanup state needed to recover a run.
///
/// A record may own a live run lease in memory. The lease and the store root
/// are omitted from serialization.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunRecord {
    /// Identifier used to locate this run's records, artifacts, and reports.
    pub(crate) run_id: RunId,
    /// Opaque ownership token stored beside the run's disposable artifacts.
    pub(crate) owner: String,
    /// Stable identity of the host that created the run, when available.
    pub(crate) host_id: Option<String>,
    /// Stable identity of the host boot session, when available.
    pub(crate) boot_id: Option<String>,
    /// Process ID of the run owner at record creation.
    pub(crate) pid: u32,
    /// Start identity used to distinguish a reused process ID, when available.
    pub(crate) process_start: Option<String>,
    /// Timestamp of the last durable heartbeat, in Unix milliseconds.
    pub(crate) heartbeat_unix_ms: u64,
    /// Cleanup policy selected when the run was created.
    pub(crate) policy: CleanupPolicy,
    /// Current durable lifecycle state.
    pub(crate) state: RunState,
    /// Backend environments associated with this run.
    pub(crate) environments: Vec<EnvironmentLease>,
    /// Paths recorded for snapshot restoration or cleanup.
    pub(crate) snapshot_manifest: Vec<PathBuf>,
    /// Guest paths whose cleanup remains pending.
    pub(crate) pending_guest: Vec<PathBuf>,
    /// Identity of the cleanup directory, when captured.
    #[serde(default)]
    pub(crate) cleanup_directory_identity: Option<FileIdentity>,
    /// Whether removal of the ownership marker remains pending.
    #[serde(default)]
    pub(crate) marker_removal_pending: bool,
    /// Absolute root of the store; omitted from durable serialization.
    #[serde(skip)]
    pub(crate) root: PathBuf,
    /// Live run lease; omitted from durable serialization.
    #[serde(skip)]
    pub(crate) lease: Option<Lease>,
}

impl RunRecord {
    /// Reports whether this machine owns the registration's stable host
    /// identity.
    ///
    /// # Returns
    ///
    /// `true` when the record's host identity matches this machine.
    #[must_use]
    #[inline]
    pub(crate) fn is_local_host(&self) -> bool {
        self.host_id.is_some() && self.host_id == host_id()
    }

    /// Computes the disposable host directory from the store root and run ID.
    ///
    /// # Returns
    ///
    /// An owned path under the store's `runs` directory.
    #[must_use]
    pub(crate) fn run_dir(&self) -> PathBuf {
        self.root.join("runs").join(&self.run_id.0)
    }

    /// Computes the report directory that cleanup preserves.
    ///
    /// # Returns
    ///
    /// An owned path under the store's `reports` directory.
    #[must_use]
    pub(crate) fn report_dir(&self) -> PathBuf {
        self.root.join("reports").join(&self.run_id.0)
    }

    /// Checks whether the recorded owner is still running on this host.
    ///
    /// # Returns
    ///
    /// * `Some(true)` confirms the original process is still alive.
    /// * `Some(false)` confirms the original process is gone.
    /// * `None` means its status cannot be established safely, so recovery
    ///   skips it.
    #[must_use]
    #[inline]
    pub(crate) fn owner_alive(&self) -> Option<bool> {
        recorded_owner_alive(
            self.host_id.as_deref(),
            self.boot_id.as_deref(),
            self.pid,
            self.process_start.as_deref(),
        )
    }

    /// Atomically replaces the JSON record after syncing its temporary file.
    /// On Unix, also syncs the records directory after the replacement.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid ID or attached lease, an unsafe store,
    /// a serialization failure, or a filesystem failure. A Unix directory sync
    /// error can occur after the replacement is already visible.
    pub(crate) fn persist(&self) -> Result<()> {
        validate_run_id(&self.run_id)?;
        if let Some(lease) = &self.lease {
            lease.require_run(&self.run_id.0)?;
        }
        let directory = open_store(&self.root)?;
        let records = directory.open_dir_nofollow("records")?;
        let temporary = format!("{}.{}.tmp", self.run_id.0, unique_id());
        let bytes = to_vec_pretty(self)?;
        let mut file = records.open_with(&temporary, OpenOptions::new().write(true).create_new(true))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        records.rename(&temporary, &records, format!("{}.json", self.run_id.0))?;
        #[cfg(unix)]
        records.open(".")?.sync_all()?;
        Ok(())
    }

    /// Updates the in-memory heartbeat and persists the record.
    ///
    /// # Errors
    ///
    /// Propagates errors from [`Self::persist`]. The in-memory timestamp stays
    /// updated even if persistence fails.
    pub(crate) fn heartbeat(&mut self) -> Result<()> {
        self.heartbeat_unix_ms = now_ms();
        self.persist()
    }
}
