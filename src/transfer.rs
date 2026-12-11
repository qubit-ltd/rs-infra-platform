// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Validated, checksummed Windows snapshot transfer without archive extraction.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::Path;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use sha2::Digest;
use sha2::Sha256;

/// Defines the manifest record used by the transfer protocol.
mod entry;

pub(crate) use self::entry::Entry;

/// Rejects traversal, NTFS aliases, reserved names, and case-insensitive
/// collisions. Links have no transfer representation and are rejected while
/// enumerating the snapshot.
///
/// # Parameters
///
/// * `entries` — manifest records to validate, including file digests.
///
/// # Returns
///
/// Returns `()` when every entry satisfies the transfer manifest contract.
///
/// # Errors
///
/// Returns an error when a path is unsafe, duplicated under Windows
/// case-insensitive comparison, has an invalid digest, or conflicts with a
/// file used as a parent directory.
pub(crate) fn validate_manifest(entries: &[Entry]) -> Result<()> {
    ensure!(entries.len() <= 100_000, "snapshot manifest exceeds entry limit");
    let mut seen = BTreeSet::new();
    let mut files = BTreeSet::new();
    for entry in entries {
        validate_path(&entry.path)?;
        let key = entry.path.to_uppercase();
        ensure!(
            seen.insert(key.clone()),
            "Windows case-insensitive path collision: {}",
            entry.path
        );
        if !entry.directory {
            ensure!(
                entry.digest.len() == 64 && entry.digest.bytes().all(|c| c.is_ascii_hexdigit()),
                "invalid file digest"
            );
            files.insert(key);
        }
    }
    for entry in entries {
        let mut parent = entry.path.as_str();
        while let Some((path, _)) = parent.rsplit_once('/') {
            ensure!(!files.contains(&path.to_uppercase()), "file is also a parent directory");
            parent = path;
        }
    }
    Ok(())
}

/// Validates the protocol's portable slash-delimited relative path.
/// Returns errors for all Windows special syntax, reserved names, or traversal.
///
/// # Parameters
///
/// * `path` — a UTF-8, slash-delimited path relative to the transfer root.
///
/// # Returns
///
/// Returns `()` when the path is valid for the transfer protocol.
///
/// # Errors
///
/// Returns an error for empty or oversized paths, invalid components, Windows
/// special characters, trailing dots or spaces, and reserved device names.
pub(crate) fn validate_path(path: &str) -> Result<()> {
    ensure!(!path.is_empty() && path.len() <= 30_000, "invalid relative path length");
    for part in path.split('/') {
        ensure!(
            !part.is_empty() && part != "." && part != "..",
            "invalid relative path component"
        );
        ensure!(!part.ends_with([' ', '.']), "Windows trailing dot or space");
        ensure!(
            !part.chars().any(|c| c < ' ' || "<>:\\\"|?*".contains(c)),
            "Windows illegal filename character"
        );
        let stem = part.split('.').next().unwrap_or_default().to_uppercase();
        ensure!(
            !["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()),
            "Windows reserved filename"
        );
        ensure!(
            !(stem.starts_with("COM") || stem.starts_with("LPT"))
                || !["1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"].contains(&&stem[3..]),
            "Windows reserved device name"
        );
    }
    Ok(())
}

/// Enumerates only regular files/directories and hashes their actual snapshot
/// bytes. Returns errors for links, non-UTF-8 names, special files, or unsafe
/// NTFS layouts.
///
/// # Parameters
///
/// * `root` — the directory whose current contents form the transfer snapshot.
///
/// # Returns
///
/// Returns one entry per regular file or directory, with regular files hashed
/// from their contents.
///
/// # Errors
///
/// Returns an error when enumeration, metadata access, path conversion,
/// validation, or hashing fails.
pub(crate) fn manifest(root: &Path) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    collect(root, root, &mut entries)?;
    validate_manifest(&entries)?;
    Ok(entries)
}

/// Adds one directory level and its descendants to the snapshot manifest.
///
/// # Parameters
///
/// * `root` — the snapshot root used to produce relative entry paths.
/// * `directory` — the directory currently being enumerated.
/// * `entries` — the manifest vector receiving discovered entries.
///
/// # Returns
///
/// Returns `()` after all entries in the directory subtree are appended.
///
/// # Errors
///
/// Returns an error for directory I/O failures, unsupported file types,
/// symlinks, non-UTF-8 names, or file hashing failures.
fn collect(root: &Path, directory: &Path, entries: &mut Vec<Entry>) -> Result<()> {
    for child in fs::read_dir(directory).context("read source snapshot")? {
        let child = child?;
        let path = child.path();
        let metadata = fs::symlink_metadata(&path)?;
        ensure!(
            !metadata.file_type().is_symlink(),
            "Windows transfer does not support snapshot symlinks: {}",
            path.display()
        );
        ensure!(
            metadata.is_dir() || metadata.is_file(),
            "unsupported snapshot file type"
        );
        let relative = path
            .strip_prefix(root)?
            .components()
            .map(|component| component.as_os_str().to_str().context("snapshot filename is not UTF-8"))
            .collect::<Result<Vec<_>>>()?
            .join("/");
        entries.push(Entry {
            path: relative,
            directory: metadata.is_dir(),
            size: metadata.len(),
            digest: if metadata.is_file() {
                digest_file(&path)?
            } else {
                String::new()
            },
        });
        if metadata.is_dir() {
            collect(root, &path, entries)?;
        }
    }
    Ok(())
}

/// Streams a SHA-256 digest without allocating a complete source or log file.
///
/// # Parameters
///
/// * `path` — the regular file whose contents are hashed.
///
/// # Returns
///
/// Returns the digest as 64 lowercase hexadecimal characters.
///
/// # Errors
///
/// Returns an error when opening or reading the file fails.
pub(crate) fn digest_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut bytes = [0; 64 * 1024];
    loop {
        let count = file.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    Ok(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}
