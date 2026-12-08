// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! One file or directory recorded in a validated transfer snapshot.

use serde::Deserialize;
use serde::Serialize;

/// Describes one regular file or directory from the frozen host snapshot.
///
/// Its fields preserve the portable relative path, entry kind, byte length,
/// and SHA-256 digest used by the transfer protocol.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    /// Slash-delimited path relative to the snapshot root.
    pub(crate) path: String,
    /// Whether this entry represents a directory rather than a regular file.
    pub(crate) directory: bool,
    /// Metadata length in bytes for the recorded filesystem entry.
    pub(crate) size: u64,
    /// Lowercase hexadecimal SHA-256 digest, or empty for directories.
    pub(crate) digest: String,
}
