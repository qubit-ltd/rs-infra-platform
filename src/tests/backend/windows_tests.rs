// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Tests for Windows backend behavior available through crate-level APIs.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;

use serde_json::json;

use crate::backend::Backend;
use crate::backend::windows::WindowsBackend;
use crate::lease::Lease;
use crate::model::Capability;
use crate::model::CleanupPolicy;
use crate::model::CommandKind;
use crate::model::CommandSpec;
use crate::model::RunId;
use crate::model::SessionContext;
use crate::model::SuiteSpec;

/// Creates a fake SSH transport and context without mutating private backend
/// state.
fn backend(root: &Path, script: &str) -> (WindowsBackend, SessionContext) {
    fs::write(root.join("base image.qcow2"), "disposable test image").expect("image fixture");
    let ssh = root.join("fake ssh");
    fs::write(&ssh, format!("#!/usr/bin/python3\n{script}")).expect("fake SSH");
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).expect("executable SSH");
    let value = toml::Value::try_from(json!({
        "qemu": "/usr/bin/qemu-system-x86_64",
        "image": root.join("base image.qcow2"),
        "qmp_socket": root.join("qmp/windows.qmp"),
        "ssh_alias": "windows-test",
        "guest_root": "C:\\infra",
        "ssh": ssh
    }))
    .expect("settings");
    let backend = WindowsBackend::from_table(Some(&value)).expect("backend");
    let context = SessionContext {
        run_id: RunId("aabb".into()),
        host_run_dir: root.into(),
        snapshot_root: root.join("snapshot"),
        project_relative: "project".into(),
        report_dir: root.into(),
        toolchain: "stable".into(),
        cleanup: CleanupPolicy::Enabled,
    };
    (backend, context)
}

#[test]
fn test_unconfigured_differs_from_invalid_config() {
    assert!(matches!(
        WindowsBackend::from_table(None)
            .expect("unconfigured")
            .probe()
            .expect("probe"),
        Capability::Unconfigured(_)
    ));
    let root = tempfile::tempdir_in("/tmp").expect("fixture");
    let mut settings = toml::Value::try_from(json!({
        "qemu": "/usr/bin/qemu-system-x86_64",
        "image": root.path().join("missing-image"),
        "qmp_socket": root.path().join("qmp/windows.qmp"),
        "ssh_alias": "-oProxyCommand=bad",
        "guest_root": "C:\\infra"
    }))
    .expect("settings");
    assert!(
        WindowsBackend::from_table(Some(&settings)).is_err(),
        "option-like SSH alias"
    );
    settings["ssh_alias"] = "windows-test".into();
    let configured = WindowsBackend::from_table(Some(&settings))
        .expect("valid configuration")
        .probe()
        .expect("configured probe");
    if cfg!(target_os = "linux") {
        assert!(matches!(configured, Capability::Broken(_)));
    } else {
        assert!(matches!(configured, Capability::Unsupported(_)));
    }
    settings
        .as_table_mut()
        .expect("table")
        .insert("typo".into(), true.into());
    assert!(
        WindowsBackend::from_table(Some(&settings)).is_err(),
        "unknown settings key"
    );
}

#[test]
fn test_borrowed_stop_never_contacts_qmp() {
    let root = tempfile::tempdir_in("/tmp").expect("fixture");
    let (mut backend, _) = backend(root.path(), "");
    let socket = root.path().join("qmp/windows.qmp");
    fs::create_dir_all(socket.parent().expect("parent")).expect("socket directory");
    let listener = UnixListener::bind(&socket).expect("borrowed socket");
    listener.set_nonblocking(true).expect("nonblocking listener");
    backend.stop().expect("borrowed stop");
    assert_eq!(
        listener.accept().expect_err("must not shut borrowed VM down").kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn test_ssh_keeps_untrusted_suite_argv_in_stdin_and_preserves_exit_nine() {
    let root = tempfile::tempdir_in("/tmp").expect("fixture");
    let script = r#"import sys,json,pathlib
r=json.load(sys.stdin)
with open('captured.jsonl','a') as f: f.write(json.dumps({'argv':sys.argv[1:],'request':r})+'\n')
p={'results':[{'exit_code':9,'timed_out':False,'cancelled':False,'tests_passed':0,'tests_failed':1,'tests_ignored':0,'stdout':'C:\\reports\\case.stdout','stderr':'C:\\reports\\case.stderr'}]} if r['op']=='execute' else {'data':list(b'log {"ok":true}'), 'eof':True}
print(json.dumps({'protocol_version':1,'request_id':r['request_id'],'run_id':r['run_id'],'ok':True,'payload':p,'error':None}))
"#;
    let (mut backend, context) = backend(root.path(), script);
    let malicious = "space ' \" ; $(touch bad)";
    let suite = SuiteSpec {
        id: "suite".into(),
        platforms: vec![],
        target: None,
        commands: vec![CommandSpec {
            kind: CommandKind::Test,
            argv: vec!["cargo".into(), malicious.into()],
            cwd: ".".into(),
        }],
        timeout_seconds: 1,
        minimum_tests: 1,
        requirements: vec![],
        data: vec![],
    };
    let results = backend.execute(&suite, &context).expect("execute structured response");
    assert_eq!(results[0].exit_code, Some(9));
    let capture = fs::read_to_string(root.path().join("captured.jsonl")).expect("captured SSH");
    let first: serde_json::Value =
        serde_json::from_str(capture.lines().next().expect("capture line")).expect("capture JSON");
    assert_eq!(
        first["argv"].as_array().expect("argv").last().expect("fixed command"),
        "rs-infra-platform guest"
    );
    assert!(!first["argv"].to_string().contains("touch bad"));
    assert_eq!(first["request"]["suite"]["commands"][0]["argv"][1], malicious);
    assert_eq!(
        fs::read_to_string(&results[0].stdout).expect("downloaded log"),
        "log {\"ok\":true}"
    );
}

#[test]
fn test_vm_lease_contention_prevents_start() {
    let root = tempfile::tempdir_in(fs::canonicalize("/tmp").expect("temporary directory")).expect("fixture");
    let (mut backend, context) = backend(root.path(), "");
    let parent = root.path().join("qmp");
    fs::create_dir_all(&parent).expect("QMP root");
    fs::write(parent.join(".rs-infra-platform-qmp"), "windows-qmp-v1\n").expect("QMP owner marker");
    let _lease = Lease::acquire(&parent, "windows:qmp").expect("first coordinator");
    let error = backend.start(&context).expect_err("second coordinator must be refused");
    assert!(format!("{error:#}").contains("lease already held"));
}

#[test]
fn test_host_preserves_partial_guest_results_and_archives_logs_before_infra_error() {
    let root = tempfile::tempdir_in("/tmp").expect("partial guest response fixture");
    let script = r#"import sys,json
r=json.load(sys.stdin)
p={'results':[{'exit_code':0,'timed_out':False,'cancelled':False,'tests_passed':1,'tests_failed':0,'tests_ignored':0,'stdout':'C:\\reports\\first.stdout','stderr':'C:\\reports\\first.stderr'}],'infrastructure_error':'spawn failed: missing guest program'} if r['op']=='execute' else {'data':list(b'first command log'),'eof':True}
print(json.dumps({'protocol_version':1,'request_id':r['request_id'],'run_id':r['run_id'],'ok':True,'payload':p,'error':None}))
"#;
    let (mut backend, context) = backend(root.path(), script);
    let suite = SuiteSpec {
        id: "partial".into(),
        platforms: vec![],
        target: None,
        commands: vec![
            CommandSpec {
                kind: CommandKind::Test,
                argv: vec!["test-program".into()],
                cwd: ".".into(),
            },
            CommandSpec {
                kind: CommandKind::Test,
                argv: vec!["missing-program".into()],
                cwd: ".".into(),
            },
        ],
        timeout_seconds: 10,
        minimum_tests: 1,
        requirements: vec![],
        data: vec![],
    };
    let error = backend
        .execute(&suite, &context)
        .expect_err("partial protocol payload must remain an infrastructure failure");
    let completed = crate::report::completed_results(&error).expect("host error must retain completed results");
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].tests_passed, 1);
    assert_eq!(
        fs::read_to_string(&completed[0].stdout).expect("archived stdout"),
        "first command log"
    );
    assert!(format!("{error:#}").contains("missing guest program"));
}
