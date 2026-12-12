// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Tests for the crate-internal Windows transfer manifest contract.

use std::collections::BTreeMap;
use std::fs;

use crate::transfer::Entry;
use crate::transfer::digest_file;
use crate::transfer::manifest;
use crate::transfer::validate_manifest;

fn file(path: &str) -> Entry {
    Entry {
        path: path.into(),
        directory: false,
        size: 0,
        digest: "00".repeat(32),
    }
}

#[test]
fn test_windows_manifest_rejects_unsafe_names_and_aliases() {
    for name in [
        "../escape",
        "/absolute",
        "C:/file",
        "a\\b",
        "aux.txt",
        "name.",
        "file:ads",
        "space ",
    ] {
        assert!(validate_manifest(&[file(name)]).is_err(), "must reject {name}");
    }
    assert!(validate_manifest(&[file("Src/lib.rs"), file("src/LIB.rs")]).is_err());
    assert!(validate_manifest(&[file("same"), file("same")]).is_err());
    assert!(validate_manifest(&[file("a/b"), file("a/b/c")]).is_err());
}

#[test]
fn test_windows_manifest_rejects_device_aliases_and_accepts_similar_filenames() {
    for name in ["nested/com1.log", "lpt².txt", "CONOUT$.log"] {
        let error = validate_manifest(&[file(name)]).expect_err("reserved device alias");
        assert!(error.to_string().contains("Windows reserved"), "{name}: {error}");
    }
    validate_manifest(&[file("nested/com10.log"), file("lpt0.txt"), file("console.log")])
        .expect("similar names are normal files");
}

#[test]
fn test_windows_manifest_requires_a_sha256_digest_for_each_file() {
    for digest in ["00".repeat(31), format!("{}g", "0".repeat(63))] {
        let entry = Entry {
            digest,
            ..file("artifact.bin")
        };
        let error = validate_manifest(&[entry]).expect_err("invalid SHA-256");
        assert_eq!(error.to_string(), "invalid file digest");
    }
    let entry = Entry {
        directory: true,
        digest: String::new(),
        ..file("artifacts")
    };
    validate_manifest(&[entry]).expect("directories have no file bytes to hash");
}

#[test]
fn test_manifest_recurses_and_hashes_snapshot_files() {
    let root = tempfile::tempdir().expect("snapshot root");
    fs::create_dir(root.path().join("nested")).expect("nested directory");
    fs::write(root.path().join("nested/value.txt"), b"snapshot bytes").expect("snapshot file");

    let entries = manifest(root.path()).expect("manifest");
    let entries: BTreeMap<_, _> = entries.into_iter().map(|entry| (entry.path.clone(), entry)).collect();
    assert_eq!(entries.len(), 2);
    assert!(entries["nested"].directory);
    assert_eq!(entries["nested/value.txt"].size, 14);
    assert_eq!(
        entries["nested/value.txt"].digest,
        digest_file(&root.path().join("nested/value.txt")).expect("file digest")
    );
}

#[test]
#[cfg(unix)]
fn test_manifest_rejects_symlink_entries() {
    let root = tempfile::tempdir().expect("snapshot root");
    std::os::unix::fs::symlink("missing-target", root.path().join("link")).expect("symlink");

    let error = manifest(root.path()).expect_err("symlinks have no transfer representation");
    assert!(error.to_string().contains("does not support snapshot symlinks"));
}

#[test]
fn test_digest_file_reports_missing_input() {
    let root = tempfile::tempdir().expect("snapshot root");

    assert!(digest_file(&root.path().join("missing")).is_err());
}
