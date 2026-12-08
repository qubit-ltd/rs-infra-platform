// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Argument validation and target selection for Android Cargo invocations.

use std::path::Path;

use anyhow::Result;
use anyhow::ensure;

/// Validates a suite command and inserts the Android target settings before
/// any arguments forwarded to the executable under test.
///
/// # Parameters
///
/// * `argv` — owned suite command, including its original program name.
/// * `cargo` — configured host Cargo executable.
/// * `target` — selected Rust target triple.
/// * `host_run_dir` — host session directory for Android build artifacts.
/// * `runner_array` — serialized TOML array for the Cargo runner override.
///
/// # Returns
///
/// Arguments for the configured Cargo executable, with the Android runner,
/// target, and artifact directory selected.
///
/// # Errors
///
/// Returns an error if the command is not Cargo, overrides target or build
/// settings, or requests tests without explicitly excluding doctests.
pub(super) fn cargo_arguments(
    mut argv: Vec<String>,
    cargo: &str,
    target: &str,
    host_run_dir: &Path,
    runner_array: &str,
) -> Result<Vec<String>> {
    ensure!(
        argv.first()
            .is_some_and(|program| program.rsplit(['/', '\\']).next() == Some("cargo")),
        "Android suites require Cargo commands"
    );
    ensure!(
        !argv.iter().any(|arg| [
            "--doc",
            "--target",
            "--target-dir",
            "--config",
            "--manifest-path",
            "--build-dir"
        ]
        .iter()
        .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))),
        "Android suite must not override target/configuration or request unsupported doctests"
    );
    if argv.iter().any(|arg| arg == "test") {
        ensure!(
            argv.iter().any(|arg| [
                "--lib",
                "--tests",
                "--test",
                "--bins",
                "--bin",
                "--examples",
                "--example",
                "--all-targets"
            ]
            .iter()
            .any(|selector| arg == selector || arg.starts_with(&format!("{selector}=")))),
            "Android cargo test needs explicit --lib/--tests/--test selection; cross-target doctests unsupported"
        );
    }
    argv[0] = cargo.to_owned();
    let split = argv.iter().position(|arg| arg == "--").unwrap_or(argv.len());
    argv.splice(
        split..split,
        [
            "--target".into(),
            target.to_owned(),
            "--target-dir".into(),
            host_run_dir.join("target-android").to_string_lossy().into_owned(),
            "--config".into(),
            format!("target.{target}.runner={runner_array}"),
        ],
    );
    Ok(argv)
}
