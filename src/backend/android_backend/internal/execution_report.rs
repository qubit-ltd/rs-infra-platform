// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Classification and persistence of Android command outcomes.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Result;
use anyhow::ensure;
use serde_json::json;
use serde_json::to_vec_pretty;

use crate::model::ExecutionResult;

/// Writes the command outcome using artifacts that appeared during execution.
///
/// # Parameters
///
/// * `report_dir` — directory containing runner artifacts and command reports.
/// * `previous` — paths already present before the command ran.
/// * `index` — command index used in the report filename.
/// * `result` — host command outcome used when classifying the artifacts.
///
/// # Errors
///
/// Returns an error if artifacts cannot be read or the report cannot be
/// written. Runner infrastructure failures are returned after their report is
/// written.
pub(super) fn report_command(
    report_dir: &Path,
    previous: &BTreeSet<PathBuf>,
    index: usize,
    result: &ExecutionResult,
) -> Result<()> {
    let mut runner_errors = Vec::new();
    let mut device_results = Vec::new();
    for entry in fs::read_dir(report_dir)? {
        let path = entry?.path();
        if previous.contains(&path) {
            continue;
        }
        if path.extension().is_some_and(|extension| extension == "error") {
            runner_errors.push(fs::read_to_string(path)?);
        } else if path.extension().is_some_and(|extension| extension == "json")
            && path.file_stem().is_some_and(|name| {
                name.to_string_lossy()
                    .strip_prefix("android-")
                    .is_some_and(|suffix| suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit()))
            })
        {
            device_results.push(path);
        }
    }
    let category = if !runner_errors.is_empty() {
        "runner_infrastructure_error"
    } else if result.timed_out || result.cancelled {
        "host_timeout_or_cancel"
    } else if !device_results.is_empty() {
        "device_test_result"
    } else if result.exit_code != Some(0) {
        "cargo_compilation_or_command_error"
    } else {
        "compile_only"
    };
    fs::write(
        report_dir.join(format!("android-command-{index}.json")),
        to_vec_pretty(&json!({
            "category": category,
            "cargo_exit_code": result.exit_code,
            "device_result_files": device_results,
            "runner_errors": runner_errors,
        }))?,
    )?;
    ensure!(
        runner_errors.is_empty(),
        "Android runner infrastructure failure: {}",
        runner_errors.join("; ")
    );
    Ok(())
}
