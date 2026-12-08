// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Store initialization and run registration operations.

use std::io::Write;
use std::path::Path;
use std::path::absolute;
use std::process::id as current_process_id;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use cap_fs_ext::DirExt;
use cap_std::fs::OpenOptions;
use serde_json::from_slice;

use crate::lease::Lease;
use crate::model::CleanupPolicy;
use crate::model::RunId;
use crate::process_identity::boot_id;
use crate::process_identity::host_id;
use crate::process_identity::process_start;
use crate::run_store::OWNER_MARKER;
use crate::run_store::RunRecord;
use crate::run_store::RunState;
use crate::run_store::create_child;
use crate::run_store::initialize;
use crate::run_store::now_ms;
use crate::run_store::open_store;
use crate::run_store::read_nofollow;
use crate::run_store::secure_dir;
use crate::run_store::unique_id;
use crate::run_store::validate_run_id;

/// Manages durable run registrations in a tool-owned state directory.
///
/// Registrations live separately from disposable run artifacts. Creating a
/// registration acquires its live lease, while loading one leaves lease
/// acquisition to the caller.
pub(crate) struct RunStore;

impl RunStore {
    /// Creates a marked run, durable record, separate report directory, and
    /// live lease. Rejects symlinked state paths, unsafe roots, and
    /// unmarked nonempty directories.
    ///
    /// # Parameters
    ///
    /// * `root` is the state directory for the new run.
    /// * `policy` determines whether cleanup may remove the run's artifacts.
    ///
    /// # Errors
    ///
    /// Returns an error when the store cannot be safely opened, the run cannot
    /// be registered, or its durable record cannot be persisted.
    ///
    /// # Returns
    ///
    /// The initialized run record with its live lease attached.
    pub(crate) fn create(root: &Path, policy: CleanupPolicy) -> Result<RunRecord> {
        Self::initialize(root)?;
        let directory = open_store(root)?;
        let root = absolute(root)?;
        let run_id = RunId(unique_id());
        let lease = Lease::acquire(&root, &format!("run:{}", run_id.0))?;
        let owner = format!("rs-infra-platform-v1:{}:{}", run_id.0, unique_id());
        let runs = directory.open_dir_nofollow("runs")?;
        runs.create_dir(&run_id.0)?;
        let run = runs.open_dir_nofollow(&run_id.0)?;
        let mut marker = run.open_with(OWNER_MARKER, OpenOptions::new().write(true).create_new(true))?;
        marker.write_all(owner.as_bytes())?;
        marker.sync_all()?;
        let reports = directory.open_dir_nofollow("reports")?;
        reports.create_dir(&run_id.0)?;
        let record = RunRecord {
            run_id,
            owner,
            host_id: host_id(),
            boot_id: boot_id(),
            pid: current_process_id(),
            process_start: process_start(current_process_id()),
            heartbeat_unix_ms: now_ms(),
            policy,
            state: RunState::Active,
            environments: Vec::new(),
            snapshot_manifest: Vec::new(),
            pending_guest: Vec::new(),
            cleanup_directory_identity: None,
            marker_removal_pending: false,
            root,
            lease: Some(lease),
        };
        record.persist()?;
        Ok(record)
    }

    /// Loads a validated record without acquiring its lease or mutating the
    /// store. Returns an error for unregistered IDs, mismatched records, or
    /// unsafe store paths.
    ///
    /// # Parameters
    ///
    /// * `root` is the marked state directory to read.
    /// * `id` identifies the registered run.
    ///
    /// # Errors
    ///
    /// Returns an error when the ID is invalid, the store is unsafe, or its
    /// durable record is missing or inconsistent.
    ///
    /// # Returns
    ///
    /// The validated record without an acquired live lease.
    pub(crate) fn load(root: &Path, id: &RunId) -> Result<RunRecord> {
        validate_run_id(id)?;
        let directory = open_store(root)?;
        let records = directory.open_dir_nofollow("records")?;
        let bytes = read_nofollow(&records, &format!("{}.json", id.0))?;
        let mut record: RunRecord = from_slice(&bytes).context("parse durable run record")?;
        ensure!(record.run_id == *id, "run record ID does not match its registration");
        ensure!(
            record.owner.starts_with(&format!("rs-infra-platform-v1:{}:", id.0)),
            "invalid ownership registration"
        );
        record.root = absolute(root)?;
        Ok(record)
    }

    /// Initializes a marked store without registering a run or acquiring a
    /// run lease. Rejects symlinked roots and unmarked nonempty directories.
    ///
    /// # Parameters
    ///
    /// * `root` is the state directory to initialize.
    ///
    /// # Errors
    ///
    /// Returns an error when the state path is unsafe or the store cannot be
    /// initialized.
    pub(crate) fn initialize(root: &Path) -> Result<()> {
        let directory = secure_dir(root, true)?;
        initialize(&directory)?;
        for name in ["records", "runs", "reports", "locks"] {
            create_child(&directory, name)?;
        }
        Ok(())
    }
}
