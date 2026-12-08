// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Process identity behavior tests that use crate-internal contracts.

use std::io::Read;
use std::process::Command;
use std::process::Stdio;

use crate::process_identity::boot_id;
use crate::process_identity::host_id;
use crate::process_identity::owner_alive;
use crate::process_identity::process_start;

#[test]
fn test_foreign_or_unknown_host_remains_unknown() {
    assert_eq!(owner_alive(None, None, std::process::id(), None), None);
    assert_eq!(
        owner_alive(Some("foreign-host-fixture"), None, std::process::id(), None),
        None
    );
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn test_self_is_alive_and_reused_identity_is_dead() {
    let host = host_id().expect("host identity");
    let boot = boot_id();
    let pid = std::process::id();
    let start = process_start(pid).expect("current process start identity");
    assert_eq!(owner_alive(Some(&host), boot.as_deref(), pid, Some(&start)), Some(true));
    assert_eq!(
        owner_alive(Some(&host), boot.as_deref(), pid, Some("different-start")),
        Some(false)
    );
    assert_eq!(owner_alive(Some(&host), boot.as_deref(), pid, None), None);
    assert_eq!(owner_alive(Some(&host), None, pid, Some(&start)), Some(true));
    assert_eq!(owner_alive(Some(&host), boot.as_deref(), 0, Some(&start)), None);
    if boot.is_some() {
        assert_eq!(
            owner_alive(Some(&host), Some("previous-boot-fixture"), pid, Some(&start)),
            Some(false)
        );
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn test_exited_child_is_dead() {
    let host = host_id().expect("host identity");
    let boot = boot_id();
    let mut child = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--ignored", "test_process_fixture_wait"])
        .env("RS_INFRA_IDENTITY_TEST_FIXTURE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn identity fixture");
    let pid = child.id();
    let start = process_start(pid).expect("child process start identity");
    assert_eq!(owner_alive(Some(&host), boot.as_deref(), pid, Some(&start)), Some(true));
    drop(child.stdin.take());
    assert!(child.wait().expect("wait fixture").success());
    assert_eq!(
        owner_alive(Some(&host), boot.as_deref(), pid, Some(&start)),
        Some(false)
    );
}

#[test]
#[ignore = "subprocess fixture waits for its parent to close stdin"]
fn test_process_fixture_wait() {
    if std::env::var_os("RS_INFRA_IDENTITY_TEST_FIXTURE").is_none() {
        return;
    }
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).expect("read fixture stdin");
}
