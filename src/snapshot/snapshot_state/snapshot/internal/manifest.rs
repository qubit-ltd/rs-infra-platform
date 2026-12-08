// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Source stability and retained manifest checks.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use cap_std::fs::Dir;

use crate::snapshot::SNAPSHOT_MARKER;
use crate::snapshot::SnapshotEntry;
use crate::snapshot::copy_input;
use crate::snapshot::discover_roots;
use crate::snapshot::excluded;
use crate::snapshot::inputs;
use crate::snapshot::manifest;
use crate::snapshot::manifest_in_output;
use crate::snapshot::relocated_manifest;
use crate::snapshot::safe_relative;

/// Copies inputs and checks that the source and destination manifests agree.
/// Removes only the current attempt's inputs before retrying a mismatch.
///
/// # Parameters
///
/// * `output` is the pinned capability directory receiving the copied inputs.
/// * `roots` lists the resolved project and local dependency roots.
/// * `project` is the canonical project root.
/// * `common` is the shared root used to map snapshot paths.
/// * `data` lists additional project-relative inputs to capture.
///
/// # Returns
///
/// The relocated manifest verified against the destination contents.
///
/// # Errors
///
/// Returns an error for changes to the dependency graph, three mismatched
/// attempts, or a failure to enumerate, copy, verify, or remove inputs.
pub(in crate::snapshot::snapshot_state::snapshot) fn capture_stable_inputs(
    output: &Dir,
    roots: &[PathBuf],
    project: &Path,
    common: &Path,
    data: &[PathBuf],
) -> Result<Vec<SnapshotEntry>> {
    for _attempt in 0..3 {
        let before = inputs(roots, project, common, data)?;
        let source_before = manifest(&before)?;
        let entries_before = relocated_manifest(&source_before, roots, common)?;
        for ((_, source), entry) in before.iter().zip(&entries_before) {
            copy_input(source, output, entry)?;
        }
        let after = inputs(roots, project, common, data)?;
        ensure!(
            discover_roots(project)?.as_slice() == roots,
            "dependency graph changed during snapshot creation"
        );
        let source_after = manifest(&after)?;
        let entries_after = relocated_manifest(&source_after, roots, common)?;
        let copied = manifest_in_output(output, &entries_before)?;
        if source_before == source_after && entries_before == entries_after && copied == entries_before {
            return Ok(entries_before);
        }
        // Only entries written by this attempt are removed.
        for entry in entries_before {
            output
                .remove_file(&entry.relative_path)
                .with_context(|| format!("remove unstable snapshot input {}", entry.relative_path.display()))?;
        }
    }
    bail!("source inputs changed during all three snapshot attempts")
}

/// Checks retained paths and detects collisions before managed inputs are
/// removed.
///
/// # Parameters
///
/// * `output` is the retained snapshot directory.
/// * `old` contains the relative paths managed by the previous manifest.
/// * `before` maps the newly captured relative paths to their source paths.
///
/// # Errors
///
/// Returns an error for an unsafe relative path, a collision with an unmanaged
/// file, or a failed metadata lookup other than a missing new path.
pub(in crate::snapshot::snapshot_state::snapshot) fn validate_retained_inputs(
    output: &Dir,
    old: &BTreeSet<PathBuf>,
    before: &BTreeMap<PathBuf, PathBuf>,
) -> Result<()> {
    for path in old.iter().chain(before.keys()) {
        ensure!(
            safe_relative(path) && !excluded(path) && path != Path::new(SNAPSHOT_MARKER),
            "unsafe retained manifest input"
        );
    }
    for relative in before.keys().filter(|path| !old.contains(*path)) {
        match output.symlink_metadata(relative) {
            Ok(_) => bail!(
                "new input collides with an unknown retained file: {}",
                relative.display()
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
