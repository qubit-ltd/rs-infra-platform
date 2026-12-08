// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Manifest entry metadata for one captured source input.

use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

/// Describes one input by its snapshot-relative path and captured metadata.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct SnapshotEntry {
    /// Location within the shared snapshot layout; it must remain relative.
    pub(crate) relative_path: PathBuf,
    /// Content fingerprint, including the original target bytes for symlinks.
    pub(crate) digest: String,
    /// Stored link target, rewritten to remain inside the isolated snapshot.
    pub(crate) symlink_target: Option<PathBuf>,
    /// Whether the source file had an executable bit on Unix hosts.
    pub(crate) executable: bool,
}
