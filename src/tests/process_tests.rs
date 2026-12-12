// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Tests for the crate-internal process runner.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
#[cfg(unix)]
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;

#[cfg(unix)]
use anyhow::Context;
#[cfg(unix)]
use libc::SIGKILL;
#[cfg(unix)]
use libc::kill;
#[cfg(unix)]
use libc::pid_t;
#[cfg(unix)]
use libc::waitpid;
use serde_json::from_slice;
#[cfg(unix)]
use serde_json::from_value;
#[cfg(unix)]
use serde_json::json;
use serde_json::to_vec;
use tempfile::TempDir;
use tempfile::tempdir;

use crate::process::ProcessSpec;
#[cfg(unix)]
use crate::process::StopIdentity;
use crate::process::process_not_started;
#[cfg(unix)]
use crate::process::retry_stop;
use crate::process::run;
use crate::process::run_with_input;
#[cfg(unix)]
use crate::process::wait_unix_group_stopped;

/// Prepares a temporary directory and command for the ignored child fixture.
pub(crate) fn spec(mode: &str) -> (TempDir, ProcessSpec) {
    let directory = tempdir().expect("create test process directory");
    let spec = ProcessSpec {
        argv: vec![
            std::env::current_exe()
                .expect("locate test executable")
                .to_string_lossy()
                .into_owned(),
            "--exact".into(),
            "tests::process_tests::test_process_fixture".into(),
            "--ignored".into(),
            "--nocapture".into(),
        ],
        cwd: directory.path().into(),
        env: BTreeMap::from([
            (OsString::from("PLATFORM_PROCESS_MODE"), OsString::from(mode)),
            (
                OsString::from("PLATFORM_PROCESS_ROOT"),
                directory.path().as_os_str().into(),
            ),
        ]),
        timeout: Duration::from_secs(5),
        stdout: directory.path().join("stdout.log"),
        stderr: directory.path().join("stderr.log"),
    };
    (directory, spec)
}

// Unix and Windows owner tests launch this entry by its exact libtest name.
#[test]
#[ignore = "executed in a controlled child process"]
fn test_process_fixture() {
    let mode = std::env::var("PLATFORM_PROCESS_MODE").expect("controlled fixture mode");
    let root = std::env::var_os("PLATFORM_PROCESS_ROOT").expect("controlled fixture root");
    let root = Path::new(&root);
    match mode.as_str() {
        #[cfg(unix)]
        "wait-any" => {
            let _child = Command::new(std::env::current_exe().expect("locate test executable"))
                .args([
                    "--exact",
                    "tests::process_tests::test_process_fixture",
                    "--ignored",
                    "--nocapture",
                ])
                .env("PLATFORM_PROCESS_MODE", "zero")
                .spawn()
                .expect("spawn owned child");
            // A program is allowed to reap all of its own children without
            // hidden waiters.
            let mut status = 0;
            while unsafe { waitpid(-1, &mut status, 0) } > 0 {}
            std::process::exit(0);
        }
        "input" => {
            let mut input = Vec::new();
            std::io::stdin().read_to_end(&mut input).expect("read stdin to EOF");
            fs::write(root.join("input.bin"), input).expect("record stdin");
            std::process::exit(0);
        }
        "counts" => {
            println!("test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s");
            println!(
                "test result: FAILED. 1 passed; 2 failed; 3 ignored; 0 measured; 0 filtered out; finished in 0.00s"
            );
            std::process::exit(101);
        }
        "exit-nine" => {
            eprintln!("controlled failure");
            std::process::exit(9);
        }
        "zero" | "ignored" => {
            let ignored = if mode == "ignored" { 4 } else { 0 };
            println!(
                "test result: ok. 0 passed; 0 failed; {ignored} ignored; 0 measured; 0 filtered out; finished in 0.00s"
            );
            std::process::exit(0);
        }
        "compile-error" => {
            eprintln!("error: could not compile fixture");
            std::process::exit(101);
        }
        "argv" => {
            let actual: Vec<_> = std::env::args().skip(5).collect();
            fs::write(root.join("argv.json"), to_vec(&actual).expect("serialize argv")).expect("write argv");
            std::process::exit(0);
        }
        "leaf" => loop {
            fs::write(root.join("heartbeat"), b"alive").expect("write heartbeat");
            thread::sleep(Duration::from_millis(20));
        },
        "tree" | "orphan" => {
            fs::write(root.join("tree.pid"), std::process::id().to_string()).expect("record group leader");
            let mut child = Command::new(std::env::current_exe().expect("locate test executable"))
                .args([
                    "--exact",
                    "tests::process_tests::test_process_fixture",
                    "--ignored",
                    "--nocapture",
                ])
                .env("PLATFORM_PROCESS_MODE", "leaf")
                .spawn()
                .expect("spawn real descendant");
            fs::write(root.join("child.pid"), child.id().to_string()).expect("record descendant");
            println!("descendant started");
            if mode == "orphan" {
                let deadline = Instant::now() + Duration::from_secs(2);
                while !root.join("heartbeat").exists() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                assert!(
                    root.join("heartbeat").exists(),
                    "real descendant must run before its parent exits"
                );
                std::process::exit(0);
            }
            let _ = child.wait();
        }
        "controller" => {
            let child_spec = ProcessSpec {
                argv: vec![
                    std::env::current_exe()
                        .expect("locate test executable")
                        .to_string_lossy()
                        .into_owned(),
                    "--exact".into(),
                    "tests::process_tests::test_process_fixture".into(),
                    "--ignored".into(),
                    "--nocapture".into(),
                ],
                cwd: root.into(),
                env: BTreeMap::from([(OsString::from("PLATFORM_PROCESS_MODE"), OsString::from("tree"))]),
                timeout: Duration::from_secs(30),
                stdout: root.join("nested.stdout"),
                stderr: root.join("nested.stderr"),
            };
            let _ = run(&child_spec, &AtomicBool::new(false));
            std::process::exit(0);
        }
        "stream" => {
            println!("stream-before-exit");
            loop {
                thread::sleep(Duration::from_millis(20));
            }
        }
        other => panic!("unexpected fixture mode: {other}"),
    }
}

#[test]
fn test_counts_real_libtest_summaries() {
    let (_directory, spec) = spec("counts");
    let result = run(&spec, &AtomicBool::new(false)).expect("run counting fixture");
    assert_eq!(
        (result.tests_passed, result.tests_failed, result.tests_ignored),
        (3, 2, 4)
    );
    assert_eq!(result.exit_code, Some(101));
}

#[cfg(unix)]
#[test]
fn test_waitpid_any_does_not_wait_on_watchdog() {
    let (_directory, mut spec) = spec("wait-any");
    spec.timeout = Duration::from_millis(500);
    let result = run(&spec, &AtomicBool::new(false)).expect("run wait-any fixture");
    assert!(!result.timed_out, "target must not inherit the watchdog as its child");
    assert_eq!(result.exit_code, Some(0));
}

#[cfg(unix)]
#[test]
fn test_unconfirmed_live_group_is_an_explicit_error() {
    let (_directory, spec) = spec("stream");
    let mut child = Command::new(&spec.argv[0])
        .args(&spec.argv[1..])
        .envs(&spec.env)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("spawn live group");
    let result = wait_unix_group_stopped(child.id() as pid_t, Duration::ZERO);
    child.kill().expect("stop this test's live group");
    child.wait().expect("reap this test's live group");
    assert!(result.is_err(), "live group must be pending, never reported stopped");
}

#[cfg(unix)]
#[test]
fn test_retry_rejects_unknown_live_group_identity() {
    let (_directory, spec) = spec("stream");
    let mut child = Command::new(&spec.argv[0])
        .args(&spec.argv[1..])
        .envs(&spec.env)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("spawn unrelated live group");
    let pid = child.id() as i32;
    let member = json!({ "pid": pid, "start": "unverified" });
    let result = from_value::<StopIdentity>(json!({
        "mechanism": "Unix",
        "host": "unknown-host",
        "boot": "unknown-boot",
        "group": pid,
        "leader": &member,
        "anchor": &member,
    }))
    .context("decode unknown ownership identity")
    .and_then(|identity| retry_stop(&identity));
    child.kill().expect("stop unrelated test group");
    child.wait().expect("reap unrelated test group");
    assert!(
        !result.expect("refuse unknown ownership"),
        "unknown identity cannot prove this live group stopped"
    );
}

#[test]
fn test_input_preserves_bytes_and_reaches_eof() {
    let (directory, spec) = spec("input");
    let input = b"{\"argv\":[\"a b\",\"$()\"]}\n\0\xff";
    let result = run_with_input(&spec, &AtomicBool::new(false), input).expect("run input fixture");
    assert_eq!(result.exit_code, Some(0));
    assert_eq!(
        fs::read(directory.path().join("input.bin")).expect("read saved stdin"),
        input
    );
}

#[test]
fn test_preexisting_cancellation_does_not_spawn() {
    let (directory, spec) = spec("input");
    let result = run(&spec, &AtomicBool::new(true)).expect("return preexisting cancellation");
    assert!(result.cancelled);
    assert_eq!(result.exit_code, None);
    assert!(!directory.path().join("input.bin").exists());
}

#[test]
fn test_log_failure_prevents_spawn() {
    let (directory, mut spec) = spec("input");
    spec.stderr = directory.path().into();
    let error = run(&spec, &AtomicBool::new(false)).expect_err("stderr directory must be rejected");
    assert!(error.to_string().contains("create process stderr log"));
    assert!(process_not_started(&error));
    assert!(!directory.path().join("input.bin").exists());
}

#[test]
fn test_spawn_failure_retains_context() {
    let (_directory, mut spec) = spec("input");
    spec.argv[0] = spec.cwd.join("missing-executable").to_string_lossy().into_owned();
    let error = run(&spec, &AtomicBool::new(false)).expect_err("missing executable must fail");
    assert!(error.to_string().contains("spawn controlled process"));
    assert!(process_not_started(&error));
}

#[test]
fn test_input_preparation_error_is_before_spawn() {
    let (directory, mut spec) = spec("input");
    spec.stdout = directory.path().join("missing-parent/stdout");
    let error = run_with_input(&spec, &AtomicBool::new(false), b"request").expect_err("missing input storage parent");
    assert!(process_not_started(&error));
    assert!(!directory.path().join("input.bin").exists());
}

#[test]
fn test_unread_large_input_does_not_block_timeout() {
    let (_directory, mut spec) = spec("stream");
    spec.timeout = Duration::from_millis(150);
    let result =
        run_with_input(&spec, &AtomicBool::new(false), &vec![b'x'; 4 * 1024 * 1024]).expect("run unread input fixture");
    assert!(result.timed_out);
}

#[test]
fn test_preserves_exit_nine_and_stderr() {
    let (_directory, spec) = spec("exit-nine");
    let result = run(&spec, &AtomicBool::new(false)).expect("run failed fixture");
    assert_eq!(result.exit_code, Some(9));
    assert!(
        fs::read_to_string(&spec.stderr)
            .expect("read stderr")
            .contains("controlled failure")
    );
}

#[test]
fn test_zero_and_ignored_do_not_claim_execution() {
    for (mode, ignored) in [("zero", 0), ("ignored", 4), ("compile-error", 0)] {
        let (_directory, spec) = spec(mode);
        let result = run(&spec, &AtomicBool::new(false)).expect("run empty fixture");
        assert_eq!(result.tests_passed + result.tests_failed, 0, "{mode}");
        assert_eq!(result.tests_ignored, ignored, "{mode}");
        assert_eq!(result.exit_code, Some(if mode == "compile-error" { 101 } else { 0 }));
    }
}

#[test]
fn test_argv_boundaries_are_preserved() {
    let (directory, mut spec) = spec("argv");
    let arguments = [
        "space value",
        "quote\"value",
        "$(touch should-not-exist)",
        "semi;colon",
        "中文",
        "",
    ];
    // libtest rejects unknown positional arguments, so pass them after its
    // separator.
    spec.argv.push("--".into());
    spec.argv.extend(arguments.iter().map(|argument| (*argument).into()));
    let result = run(&spec, &AtomicBool::new(false)).expect("run argv fixture");
    assert_eq!(result.exit_code, Some(0));
    let actual: Vec<String> =
        from_slice(&fs::read(directory.path().join("argv.json")).expect("read argv")).expect("parse argv");
    let expected: Vec<_> = std::iter::once("--").chain(arguments).map(str::to_owned).collect();
    assert_eq!(actual, expected);
}

/// Checks that a descendant ran and stopped updating its heartbeat file.
fn assert_descendant_stopped(directory: &Path) {
    let heartbeat = directory.join("heartbeat");
    thread::sleep(Duration::from_millis(80));
    let first = fs::metadata(&heartbeat)
        .expect("descendant heartbeat existed")
        .modified()
        .expect("heartbeat timestamp");
    thread::sleep(Duration::from_millis(120));
    let last = fs::metadata(&heartbeat)
        .expect("heartbeat retained")
        .modified()
        .expect("heartbeat timestamp");
    assert_eq!(first, last, "ordinary descendant must stop writing before run returns");
}

#[test]
fn test_timeout_stops_real_descendant() {
    let (directory, mut spec) = spec("tree");
    spec.timeout = Duration::from_millis(400);
    let result = run(&spec, &AtomicBool::new(false)).expect("run timed out tree");
    assert!(result.timed_out);
    assert!(!result.cancelled);
    assert_descendant_stopped(directory.path());
}

#[test]
fn test_cancellation_stops_real_descendant() {
    let (directory, spec) = spec("tree");
    let cancelled = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !directory.path().join("heartbeat").exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            cancelled.store(true, Ordering::Relaxed);
        });
        let result = run(&spec, &cancelled).expect("run cancelled tree");
        assert!(result.cancelled);
        assert!(!result.timed_out);
    });
    assert_descendant_stopped(directory.path());
}

#[test]
fn test_successful_parent_still_stops_descendant() {
    let (directory, spec) = spec("orphan");
    let result = run(&spec, &AtomicBool::new(false)).expect("run parent exiting early");
    assert_eq!(result.exit_code, Some(0));
    assert!(directory.path().join("child.pid").exists());
    assert_descendant_stopped(directory.path());
}

#[cfg(unix)]
#[test]
fn test_controller_sigkill_stops_real_grandchild() {
    let (directory, spec) = spec("controller");
    let mut controller = Command::new(&spec.argv[0])
        .args(&spec.argv[1..])
        .envs(&spec.env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn independent controller");
    let heartbeat = directory.path().join("heartbeat");
    let deadline = Instant::now() + Duration::from_secs(3);
    while !heartbeat.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    controller.kill().expect("SIGKILL independent controller");
    controller.wait().expect("reap killed controller");
    assert!(
        heartbeat.exists(),
        "real grandchild must run before killing its controller"
    );
    thread::sleep(Duration::from_millis(100));
    let first = fs::metadata(&heartbeat)
        .expect("heartbeat existed")
        .modified()
        .expect("heartbeat time");
    thread::sleep(Duration::from_millis(150));
    let last = fs::metadata(&heartbeat)
        .expect("heartbeat retained")
        .modified()
        .expect("heartbeat time");
    // Always stop this test's own controlled tree, including the expected RED
    // run.
    let group: i32 = fs::read_to_string(directory.path().join("tree.pid"))
        .expect("read controlled group identity")
        .parse()
        .expect("parse controlled group identity");
    // SAFETY: this id was produced by our own nested run, whose leader set its
    // process group.
    unsafe {
        kill(-group, SIGKILL);
    }
    assert_eq!(
        first, last,
        "controller SIGKILL must stop its ordinary test grandchildren"
    );
}

#[test]
fn test_stdout_is_streamed_before_exit() {
    let (_directory, spec) = spec("stream");
    let cancelled = AtomicBool::new(false);
    thread::scope(|scope| {
        let running = scope.spawn(|| run(&spec, &cancelled));
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut observed = false;
        while Instant::now() < deadline {
            if fs::read_to_string(&spec.stdout).is_ok_and(|text| text.contains("stream-before-exit")) {
                observed = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        cancelled.store(true, Ordering::Relaxed);
        assert!(
            running
                .join()
                .expect("join process thread")
                .expect("run streaming fixture")
                .cancelled
        );
        assert!(observed, "stdout must reach disk while process remains running");
    });
}
