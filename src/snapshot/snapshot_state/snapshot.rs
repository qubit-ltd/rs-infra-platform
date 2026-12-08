// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Snapshot state and operations for creating or synchronizing isolated trees.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::path::absolute;
use std::process;
use std::time::SystemTime;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use cap_fs_ext::DirExt;
use cap_std::fs::OpenOptions;
use serde::Deserialize;
use serde::Serialize;
use serde_json::to_vec;

use self::internal::manifest::capture_stable_inputs;
use self::internal::manifest::validate_retained_inputs;
use crate::lease::Lease;
use crate::lease::pin_ancestors;
use crate::lease::pin_directory;
use crate::run_store::read_nofollow;
use crate::run_store::secure_dir;
use crate::snapshot::SNAPSHOT_MARKER;
use crate::snapshot::SnapshotEntry;
use crate::snapshot::common_ancestor;
use crate::snapshot::copy_input;
use crate::snapshot::discover_roots;
use crate::snapshot::hex_digest;
use crate::snapshot::inputs;
use crate::snapshot::manifest;
use crate::snapshot::manifest_in_output;
use crate::snapshot::relative_parent;
use crate::snapshot::relocated_manifest;

mod internal;

/// An isolated source tree preserving the shared layout of all local
/// dependencies.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Snapshot {
    /// Canonical destination root containing the copied inputs and ownership
    /// marker.
    pub(crate) root: PathBuf,
    /// Project location beneath the common ancestor of its dependency roots.
    pub(crate) project_relative: PathBuf,
    /// Captured input metadata in stable relative-path order.
    pub(crate) entries: Vec<SnapshotEntry>,
    /// Fingerprint of the serialized captured manifest.
    pub(crate) digest: String,
    /// Token stored in the marker to ensure this process owns the destination.
    owner: String,
}

impl Snapshot {
    /// Copies current nonignored sources and declared project-relative data.
    ///
    /// # Parameters
    ///
    /// * `project` is the Cargo project to capture with its local dependencies.
    /// * `destination` must name a new directory outside every source root.
    /// * `data` lists additional project-relative files or directories to
    ///   include.
    ///
    /// # Returns
    ///
    /// A snapshot containing the copied inputs, their manifest, and its digest.
    ///
    /// # Errors
    ///
    /// Returns an error for unsafe or overlapping paths, unsupported dependency
    /// paths, changing inputs after three attempts, or symlinks that cannot be
    /// safely relocated inside the snapshot.
    #[inline]
    pub(crate) fn create_with_data(project: &Path, destination: &Path, data: &[PathBuf]) -> Result<Self> {
        create_snapshot_with_data(project, destination, data)
    }

    /// Updates manifested inputs while preserving artifacts and unknown files.
    ///
    /// # Parameters
    ///
    /// * `project` is the original Cargo project whose dependencies are
    ///   captured.
    /// * `data` lists additional project-relative inputs to include.
    /// * `lease` authorizes reuse of this snapshot for the canonical project.
    ///
    /// # Returns
    ///
    /// A refreshed snapshot containing the synchronized manifest and digest.
    ///
    /// # Errors
    ///
    /// Returns an error if ownership, layout, manifest safety, source
    /// stability, or the reuse lease cannot be validated. Failure leaves
    /// original sources untouched.
    pub(crate) fn synchronize(&self, project: &Path, data: &[PathBuf], lease: &Lease) -> Result<Self> {
        let project = project.canonicalize()?;
        lease.require_reuse(&project)?;
        let _ancestor_pins = pin_ancestors(&self.root)?;
        let output = secure_dir(&self.root, false)?;
        let _output_pin = pin_directory(&output)?;
        ensure!(
            read_nofollow(&output, SNAPSHOT_MARKER)? == self.owner.as_bytes(),
            "snapshot ownership marker mismatch"
        );
        let roots = discover_roots(&project)?;
        let snapshot_root = self.root.canonicalize().context("resolve retained snapshot root")?;
        ensure!(
            roots
                .iter()
                .all(|root| !snapshot_root.starts_with(root) && !root.starts_with(&snapshot_root)),
            "retained snapshot overlaps original workspace"
        );
        let common = common_ancestor(&roots)?;
        ensure!(
            project.strip_prefix(&common)? == self.project_relative,
            "dependency layout changed; create a new snapshot"
        );
        let before = inputs(&roots, &project, &common, data)?;
        let source_before = manifest(&before)?;
        let entries = relocated_manifest(&source_before, &roots, &common)?;
        let old: BTreeSet<_> = self.entries.iter().map(|entry| entry.relative_path.clone()).collect();
        validate_retained_inputs(&output, &old, &before)?;
        for relative in &old {
            lease.validate()?;
            let parent = relative_parent(&output, relative, false)?;
            let name = relative.file_name().context("manifest input has no file name")?;
            match parent.remove_file(name) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        for ((_, source), entry) in before.iter().zip(&entries) {
            lease.validate()?;
            copy_input(source, &output, entry)?;
        }
        let after = inputs(&roots, &project, &common, data)?;
        let source_after = manifest(&after)?;
        ensure!(
            discover_roots(&project)? == roots
                && source_after == source_before
                && relocated_manifest(&source_after, &roots, &common)? == entries
                && manifest_in_output(&output, &entries)? == entries,
            "source changed during retained synchronization"
        );
        let digest = hex_digest(&to_vec(&entries)?);
        Ok(Self {
            root: self.root.clone(),
            project_relative: self.project_relative.clone(),
            entries,
            digest,
            owner: self.owner.clone(),
        })
    }
}

/// Creates and marks the destination, then captures a verified source tree.
///
/// # Parameters
///
/// * `project` is the Cargo project to capture with its local dependencies.
/// * `destination` names a new directory outside all source roots.
/// * `data` lists additional project-relative inputs to capture.
///
/// # Returns
///
/// The snapshot with its canonical destination, manifest, and digest.
///
/// # Errors
///
/// Returns an error if the source layout or destination is unsafe, a filesystem
/// operation fails, or the inputs cannot be captured consistently.
fn create_snapshot_with_data(project: &Path, destination: &Path, data: &[PathBuf]) -> Result<Snapshot> {
    let project = project.canonicalize().context("resolve source project")?;
    let roots = discover_roots(&project)?;
    let common = common_ancestor(&roots)?;
    let destination = absolute(destination)?;
    let parent = destination.parent().context("snapshot destination has no parent")?;
    secure_dir(parent, false)?;
    let destination = parent
        .canonicalize()
        .context("resolve snapshot parent")?
        .join(destination.file_name().context("snapshot destination has no name")?);
    ensure!(
        roots
            .iter()
            .all(|root| !destination.starts_with(root) && !root.starts_with(&destination)),
        "snapshot destination overlaps source workspace"
    );
    let parent = destination.parent().context("snapshot destination has no parent")?;
    let _ancestor_pins = pin_ancestors(parent)?;
    let parent_handle = secure_dir(parent, false)?;
    let name = destination.file_name().context("snapshot destination has no name")?;
    parent_handle
        .create_dir(name)
        .context("snapshot destination must be a new directory")?;
    let output = parent_handle.open_dir_nofollow(name)?;
    let _output_pin = pin_directory(&output)?;
    let owner = format!(
        "rs-infra-platform-snapshot-v1-{}-{:?}",
        process::id(),
        SystemTime::now()
    );
    let mut marker = output.open_with(SNAPSHOT_MARKER, OpenOptions::new().write(true).create_new(true))?;
    marker.write_all(owner.as_bytes())?;
    marker.sync_all()?;
    let entries = capture_stable_inputs(&output, &roots, &project, &common, data)?;
    let digest = hex_digest(&to_vec(&entries)?);
    Ok(Snapshot {
        root: destination,
        project_relative: project.strip_prefix(common)?.to_owned(),
        entries,
        digest,
        owner,
    })
}
