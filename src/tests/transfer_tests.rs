// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Tests for the crate-internal Windows transfer manifest contract.

use crate::transfer::Entry;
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
}
