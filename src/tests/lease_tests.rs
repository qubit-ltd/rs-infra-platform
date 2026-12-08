// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Lease behavior tests that need crate-internal construction.

use crate::lease::Lease;

#[test]
fn test_exclusive_lease_releases_on_drop() {
    let root = tempfile::tempdir().expect("lease fixture");
    let first = Lease::acquire(root.path(), "environment-vm").expect("first lease");
    assert!(Lease::acquire(root.path(), "environment-vm").is_err());
    drop(first);
    Lease::acquire(root.path(), "environment-vm").expect("released lease");
}

#[cfg(unix)]
#[test]
fn test_replacing_lock_file_or_directory_does_not_create_second_lease() {
    use std::fs;

    let root = tempfile::tempdir().expect("replacement fixture");
    let first = Lease::acquire(root.path(), "environment-vm").expect("original lease");
    let lock = fs::read_dir(root.path().join("locks"))
        .expect("lock directory")
        .map(|entry| entry.expect("lock entry").path())
        .find(|path| path.extension().is_some_and(|extension| extension == "lock"))
        .expect("lock file");
    fs::rename(&lock, lock.with_extension("held")).expect("replace fixture lock inode");
    assert!(Lease::acquire(root.path(), "environment-vm").is_err());
    fs::rename(root.path().join("locks"), root.path().join("old-locks")).expect("replace fixture lock directory");
    fs::create_dir(root.path().join("locks")).expect("new lock directory");
    assert!(Lease::acquire(root.path(), "environment-vm").is_err());
    drop(first);
}
