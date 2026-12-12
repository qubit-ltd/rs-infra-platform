// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Tests failure reporting and cleanup through the coordinator's backend seam.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use anyhow::Error;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use serde_json::Value;
use serde_json::from_slice;
use serde_json::to_value;
use sha2::Digest;
use sha2::Sha256;
use tempfile::tempdir;

use crate::backend::Backend;
use crate::executor::BackendFactory;
use crate::executor::Selection;
use crate::executor::execute_project_with_factory;
use crate::host_config::HostConfig;
use crate::model::Capability;
use crate::model::CleanupReport;
use crate::model::EnvironmentInfo;
use crate::model::ExecutionResult;
use crate::model::Platform;
use crate::model::RunId;
use crate::model::SessionContext;
use crate::model::SuiteSpec;
use crate::plan::Route;
use crate::process::StopIdentity;
use crate::report::with_completed_results;
use crate::run_store::RunState;
use crate::run_store::RunStore;

struct FailingBackend {
    platform: Platform,
    mode: String,
    stop_marker: Option<PathBuf>,
    execution_failure: Option<Error>,
}

impl Backend for FailingBackend {
    fn probe(&self) -> Result<Capability> {
        match self.mode.as_str() {
            "probe-error" => bail!("probe transport failed"),
            "broken" => Ok(Capability::Broken("broken fixture".into())),
            _ => Ok(Capability::Ready),
        }
    }

    fn start(&mut self, context: &SessionContext) -> Result<EnvironmentInfo> {
        self.stop_marker = Some(context.report_dir.join("stop-called"));
        if self.mode == "start-error" {
            bail!("fixture startup failed after allocation");
        }
        Ok(EnvironmentInfo {
            platform: self.platform,
            target: "fixture-target".into(),
            os_version: "fixture-host".into(),
            filesystem: "fixture-filesystem".into(),
            versions: BTreeMap::new(),
        })
    }

    fn execute(&mut self, _: &SuiteSpec, context: &SessionContext) -> Result<Vec<ExecutionResult>> {
        if let Some(error) = self.execution_failure.take() {
            return Err(error);
        }
        let completed = ExecutionResult {
            exit_code: Some(0),
            timed_out: false,
            cancelled: false,
            tests_passed: 2,
            tests_failed: 0,
            tests_ignored: 0,
            stdout: context.report_dir.join("complete.stdout"),
            stderr: context.report_dir.join("complete.stderr"),
        };
        Err(with_completed_results(
            anyhow!("fixture transport failed after first command"),
            &[completed],
        ))
    }

    fn cleanup(&mut self, context: &SessionContext) -> Result<CleanupReport> {
        fs::write(context.report_dir.join("cleanup-called"), [])?;
        if self.mode == "cleanup-error" {
            bail!("fixture cleanup I/O failed");
        }
        if self.mode == "cleanup-report" {
            return Ok(CleanupReport {
                errors: vec!["fixture reports cleanup failure".into()],
                ..CleanupReport::default()
            });
        }
        if self.mode == "cleanup-remaining" {
            return Ok(CleanupReport {
                remaining: vec![context.report_dir.join("remaining-resource")],
                ..CleanupReport::default()
            });
        }
        Ok(CleanupReport::default())
    }

    fn stop(&mut self) -> Result<()> {
        if let Some(marker) = &self.stop_marker {
            fs::write(marker, [])?;
        }
        if self.mode == "stop-error" {
            bail!("fixture stop failed");
        }
        Ok(())
    }
}

fn backend(platform: Platform, route: Route, settings: &HostConfig) -> Result<Box<dyn Backend>> {
    assert_eq!(route, Route::Native);
    if settings.native.cargo == "factory-error" {
        bail!("fixture factory rejected backend");
    }
    Ok(Box::new(FailingBackend {
        platform,
        mode: settings.native.cargo.clone(),
        stop_marker: None,
        execution_failure: None,
    }))
}

#[test]
fn test_coordinator_reports_backend_failures_and_preserves_completed_work() {
    run_isolated_executor_fixture("tests::executor_tests::test_backend_failure_fixture");
}

pub(crate) fn failing_execution_backend(platform: Platform, error: Error) -> Box<dyn Backend> {
    Box::new(FailingBackend {
        platform,
        mode: String::new(),
        stop_marker: None,
        execution_failure: Some(error),
    })
}

pub(crate) fn run_isolated_executor_fixture(name: &str) {
    let root = tempdir().expect("coordinator fixture");
    let project = root.path().join("project");
    fs::create_dir_all(project.join("src")).expect("source directory");
    fs::create_dir_all(project.join(".infra/platform")).expect("suite directory");
    fs::create_dir_all(project.join(".infra/tools")).expect("toolchain directory");
    fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"executor-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("fixture manifest");
    fs::write(project.join("src/lib.rs"), "").expect("fixture library");
    fs::write(
        project.join(".infra/tools/defaults.toml"),
        "build_toolchain = \"fixture-toolchain\"\n",
    )
    .expect("configured toolchain");
    fs::write(
        project.join(".infra/platform/platform.toml"),
        format!(
            "version = 1\n[[suites]]\nid = \"fault\"\nplatforms = [\"{}\"]\ntimeout_seconds = 60\nminimum_tests = 1\n[[suites.commands]]\nkind = \"test\"\nargv = [\"cargo\", \"test\"]\ncwd = \".\"\n",
            std::env::consts::OS,
        ),
    )
    .expect("fixture suite");

    // Run the fixture in a child so its machine configuration is isolated from
    // other tests and from the user's configuration.
    let output = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", name, "--ignored", "--nocapture"])
        .env("PLATFORM_EXECUTOR_ROOT", root.path())
        .env("RS_INFRA_PLATFORM_CONFIG", root.path().join("machine.toml"))
        .output()
        .expect("run isolated coordinator fixture");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

fn machine_config(root: &Path, mode: &str) -> PathBuf {
    let store = root.join(mode);
    fs::write(
        root.join("machine.toml"),
        format!("[storage]\nroot = {store:?}\n[native]\ncargo = \"{mode}\"\n"),
    )
    .expect("write fixture machine config");
    store
}

pub(crate) fn assert_process_guard(mode: &str, factory: BackendFactory, expected_identity: Option<StopIdentity>) {
    let root = PathBuf::from(std::env::var_os("PLATFORM_EXECUTOR_ROOT").expect("fixture directory"));
    let selection = Selection {
        cleanup: Some(true),
        ..Selection::default()
    };
    let store = machine_config(&root, mode);
    let summary = execute_project_with_factory(&root.join("project"), &selection, factory).expect("run coordinator");
    assert!(!summary.success);
    assert_eq!(summary.suites[0].status, "infrastructure_failed");
    let entry_dir = summary.report_dir.join("entry-0");
    assert!(
        !entry_dir.join("cleanup-called").exists(),
        "cleanup must wait for process stop"
    );
    assert!(
        entry_dir.join("stop-called").is_file(),
        "backend stop remains mandatory"
    );
    let record = RunStore::load(&store, &RunId(summary.run_id)).expect("durable process guard");
    assert_eq!(record.state, RunState::CleanupPending);
    assert!(record.run_dir().is_dir(), "uncertain stop must retain the run");
    let [guard] = record.environments.as_slice() else {
        panic!("the unconfirmed tree must have exactly one durable guard");
    };
    assert!(guard.owned);
    assert!(!guard.stopped);
    let (registration, digest) = guard.key.rsplit_once(":sha256=").expect("registered process guard");
    let relative = registration.strip_prefix("process-tree:").expect("process tree guard");
    let relative = Path::new(relative);
    assert_eq!(relative.parent(), Some(Path::new("entry-0")));
    let metadata = summary.report_dir.join(relative);
    if let Some(expected_identity) = expected_identity {
        let bytes = fs::read(metadata).expect("durable stop identity");
        let expected = to_value(expected_identity).expect("expected identity JSON");
        assert_eq!(from_slice::<Value>(&bytes).expect("parse stop identity"), expected);
        let actual: String = Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(digest, actual);
    } else {
        assert_eq!(digest, "missing-identity");
        assert!(!metadata.exists());
    }
}

#[test]
#[ignore = "executed with isolated machine settings by the coordinator test"]
fn test_backend_failure_fixture() {
    let root = PathBuf::from(std::env::var_os("PLATFORM_EXECUTOR_ROOT").expect("fixture directory"));
    let selection = Selection {
        cleanup: Some(true),
        ..Selection::default()
    };
    for (mode, message) in [
        (
            "factory-error",
            "backend configuration: fixture factory rejected backend",
        ),
        ("probe-error", "capability probe: probe transport failed"),
        ("broken", "broken fixture"),
        ("start-error", "fixture startup failed after allocation"),
        ("cleanup-error", "fixture transport failed after first command"),
        ("cleanup-report", "fixture transport failed after first command"),
        ("cleanup-remaining", "fixture transport failed after first command"),
        ("stop-error", "fixture transport failed after first command"),
    ] {
        let store = machine_config(&root, mode);
        let summary =
            execute_project_with_factory(&root.join("project"), &selection, backend).expect("run coordinator");
        assert!(!summary.success, "{mode}");
        let durable: Value = from_slice(&fs::read(summary.report_dir.join("summary.json")).expect("durable report"))
            .expect("parse report");
        assert_eq!(durable, to_value(&summary).expect("serialize result"), "{mode}");
        assert_eq!(summary.state, "finished", "{mode}");
        assert_eq!(summary.suites.len(), 1, "{mode}");
        let suite = &summary.suites[0];
        assert_eq!(suite.status, "infrastructure_failed", "{mode}");
        assert!(
            suite.errors.iter().any(|error| error.contains(message)),
            "{mode}: {:?}",
            suite.errors
        );

        let entered_backend = !matches!(mode, "factory-error" | "probe-error" | "broken");
        let entry_dir = summary.report_dir.join("entry-0");
        assert_eq!(entry_dir.join("cleanup-called").is_file(), entered_backend, "{mode}");
        assert_eq!(entry_dir.join("stop-called").is_file(), entered_backend, "{mode}");
        let has_completed = entered_backend && mode != "start-error";
        assert_eq!(suite.commands.len(), usize::from(has_completed), "{mode}");
        assert_eq!(suite.tests_passed, if has_completed { 2 } else { 0 }, "{mode}");

        let record = RunStore::load(&store, &RunId(summary.run_id)).expect("durable registration");
        let pending_path = match mode {
            "cleanup-error" | "cleanup-report" | "stop-error" => Some(entry_dir),
            "cleanup-remaining" => Some(entry_dir.join("remaining-resource")),
            _ => None,
        };
        if let Some(pending_path) = pending_path {
            assert_eq!(record.state, RunState::CleanupPending, "{mode}");
            assert_eq!(record.pending_guest, vec![pending_path], "{mode}");
        } else {
            assert_eq!(record.state, RunState::Cleaned, "{mode}");
            assert!(record.pending_guest.is_empty(), "{mode}");
        }
        assert!(
            !record.run_dir().exists(),
            "temporary host files must be removed: {mode}"
        );
    }
}
