// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Stable identities for opened filesystem objects.

use std::fs::File;

use anyhow::Result;
use cap_fs_ext::MetadataExt;
use cap_std::fs::Dir;
use serde::Deserialize;
use serde::Serialize;

/// Identifies a filesystem object using metadata from an open handle.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct FileIdentity {
    /// Device number reported by the opened object's metadata.
    device: u64,
    /// Inode number reported by the opened object's metadata.
    inode: u64,
}

impl FileIdentity {
    /// Returns the stable identity of an opened directory.
    ///
    /// # Parameters
    ///
    /// * `directory` — open directory whose identity is queried.
    ///
    /// # Returns
    ///
    /// Returns the device and inode numbers read from the open directory.
    ///
    /// # Errors
    ///
    /// Returns the metadata I/O error if the directory cannot be inspected.
    pub(crate) fn directory(directory: &Dir) -> Result<Self> {
        let metadata = directory.dir_metadata()?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    /// Returns the stable identity of an opened file descriptor.
    ///
    /// # Parameters
    ///
    /// * `file` — file whose descriptor is cloned for metadata inspection.
    ///
    /// # Returns
    ///
    /// Returns the device and inode numbers read from the cloned descriptor.
    ///
    /// # Errors
    ///
    /// Returns an error if cloning the descriptor or reading metadata fails.
    pub(super) fn file(file: &File) -> Result<Self> {
        let metadata = cap_std::fs::File::from_std(file.try_clone()?).metadata()?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
}
