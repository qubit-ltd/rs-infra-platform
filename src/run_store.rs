// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Durable ownership records kept outside disposable run artifacts.

use std::io::ErrorKind;
use std::io::Read;
use std::io::Write;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use cap_fs_ext::DirExt;
use cap_fs_ext::FollowSymlinks;
use cap_fs_ext::OpenOptionsFollowExt;
use cap_std::fs::Dir;
use cap_std::fs::OpenOptions;

use crate::model::RunId;

mod environment_lease;
mod record;
mod run_state;
mod store;

pub(crate) use self::environment_lease::EnvironmentLease;
pub(crate) use self::record::RunRecord;
pub(crate) use self::run_state::RunState;
pub(crate) use self::store::RunStore;

/// File name of the ownership marker stored beside disposable run artifacts.
pub(crate) const OWNER_MARKER: &str = ".rs-infra-platform-owner";
/// File name of the marker that identifies an initialized state store.
const STORE_MARKER: &str = ".rs-infra-platform-store";
/// Serialized version expected in the state-store marker file.
const STORE_VERSION: &str = "rs-infra-platform-store-v1\n";
/// Process-local counter that prevents identifier collisions within one
/// process.
static NONCE: AtomicU64 = AtomicU64::new(0);

/// Rejects separators, traversal, and values outside the generated run-ID
/// alphabet.
///
/// # Parameters
///
/// * `id` is the identifier whose path-safe encoding is checked.
///
/// # Errors
///
/// Returns an error when the ID is empty, too long, or contains a character
/// outside the accepted hexadecimal and hyphen alphabet.
pub(crate) fn validate_run_id(id: &RunId) -> Result<()> {
    ensure!(
        !id.0.is_empty() && id.0.len() <= 128 && id.0.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-'),
        "invalid run ID"
    );
    Ok(())
}

/// Opens each directory component with no-follow semantics and retains its
/// handle. Rejects filesystem roots, parent traversal, symlinks, and
/// non-directory components.
///
/// # Parameters
///
/// * `path` is the directory path to open.
/// * `create` enables creation of missing path components.
///
/// # Errors
///
/// Returns an error when the path contains unsafe components or cannot be
/// opened as a directory.
///
/// # Returns
///
/// The securely opened directory handle.
pub(crate) fn secure_dir(path: &Path, create: bool) -> Result<Dir> {
    let absolute = std::path::absolute(path)?;
    let mut anchor = PathBuf::new();
    let mut names = Vec::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => anchor.push(prefix.as_os_str()),
            Component::RootDir => anchor.push(component.as_os_str()),
            Component::Normal(name) => names.push(name.to_owned()),
            Component::CurDir => {}
            Component::ParentDir => bail!("parent traversal is not allowed in tool state paths"),
        }
    }
    ensure!(!names.is_empty(), "refusing filesystem root as tool state directory");
    let mut directory = Dir::open_ambient_dir(anchor, cap_std::ambient_authority())?;
    for name in names {
        if create {
            match directory.create_dir(&name) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        directory = directory
            .open_dir_nofollow(&name)
            .with_context(|| format!("unsafe tool state component: {}", name.to_string_lossy()))?;
    }
    Ok(directory)
}

/// Opens only a marked store; does not adopt unmarked directories during
/// cleanup.
///
/// # Parameters
///
/// * `root` is the store root whose marker must be validated.
///
/// # Errors
///
/// Returns an error when the root is unsafe or its store marker is missing or
/// invalid.
///
/// # Returns
///
/// The validated store directory handle.
pub(crate) fn open_store(root: &Path) -> Result<Dir> {
    let directory = secure_dir(root, false)?;
    ensure!(
        read_nofollow(&directory, STORE_MARKER)? == STORE_VERSION.as_bytes(),
        "state store marker mismatch"
    );
    Ok(directory)
}

/// Reads an ordinary file relative to an already validated parent without
/// following links.
///
/// # Parameters
///
/// * `directory` is the validated parent directory.
/// * `name` is the ordinary file name to read.
///
/// # Errors
///
/// Returns an error when the file cannot be safely opened or read as a regular
/// file.
///
/// # Returns
///
/// The complete contents of the regular file.
pub(crate) fn read_nofollow(directory: &Dir, name: &str) -> Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let mut file = directory.open_with(name, &options)?;
    ensure!(file.metadata()?.is_file(), "expected a regular registration file");
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Creates or validates the store marker without adopting nonempty directories.
///
/// # Parameters
///
/// * `directory` is the securely opened store directory whose marker is
///   checked.
///
/// # Errors
///
/// Returns an error when the existing marker is invalid or the directory cannot
/// be safely initialized.
fn initialize(directory: &Dir) -> Result<()> {
    match directory.symlink_metadata(STORE_MARKER) {
        Ok(_) => ensure!(
            read_nofollow(directory, STORE_MARKER)? == STORE_VERSION.as_bytes(),
            "state store marker mismatch"
        ),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            ensure!(
                directory.entries()?.next().is_none(),
                "refusing to adopt nonempty unmarked state directory"
            );
            let mut marker = directory.open_with(STORE_MARKER, OpenOptions::new().write(true).create_new(true))?;
            marker.write_all(STORE_VERSION.as_bytes())?;
            marker.sync_all()?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// Creates a child directory if needed and verifies it can be opened safely.
///
/// # Parameters
///
/// * `directory` is the securely opened parent directory.
/// * `name` is the child directory name to create or validate.
///
/// # Errors
///
/// Returns an error when the directory cannot be created or opened safely.
fn create_child(directory: &Dir, name: &str) -> Result<()> {
    match directory.create_dir(name) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    directory.open_dir_nofollow(name)?;
    Ok(())
}

/// Generates a process-local unique identifier from time, PID, and an atomic
/// nonce.
fn unique_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{nanos:x}-{:x}-{:x}",
        std::process::id(),
        NONCE.fetch_add(1, Ordering::Relaxed)
    )
}

/// Returns the current Unix timestamp in milliseconds, saturating on overflow.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}
