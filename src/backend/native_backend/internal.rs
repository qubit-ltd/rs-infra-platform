// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Internal command-policy, process-launch, and requirement helpers for the
//! native backend.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::Component;
use std::path::Path;
use std::time::Instant;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;

use crate::executor::cancelled;
use crate::model::CommandSpec;
use crate::model::EnvironmentInfo;
use crate::model::ExecutionResult;
use crate::model::SessionContext;
use crate::model::SuiteSpec;
use crate::process;
use crate::process::ProcessSpec;

/// Validates Cargo-specific restrictions and runs one suite command.
///
/// # Parameters
///
/// * `command` - The configured command and working directory.
/// * `suite` - The suite target and identity used for validation.
/// * `context` - The owned paths and selected toolchain for this run.
/// * `owned_root` - The canonical root that commands must remain within.
/// * `cargo_program` - The configured Cargo executable replacement.
/// * `index` - The command's stable position for naming its logs.
/// * `deadline` - The shared suite deadline.
///
/// # Returns
///
/// The process result and its report paths.
///
/// # Errors
///
/// Returns an error if arguments violate suite restrictions, paths escape the
/// owned snapshot, or the process cannot be started or reported.
pub(super) fn run_command(
    command: &CommandSpec,
    suite: &SuiteSpec,
    context: &SessionContext,
    owned_root: &Path,
    cargo_program: &str,
    index: usize,
    deadline: Instant,
) -> Result<ExecutionResult> {
    let root = owned_root.join(&context.project_relative);
    let argv = prepare_command_argv(command, suite, context, owned_root, &root, cargo_program)?;
    let cwd = root
        .join(&command.cwd)
        .canonicalize()
        .context("resolve snapshot command cwd")?;
    ensure!(cwd.starts_with(owned_root), "command cwd escaped snapshot");
    let mut env = BTreeMap::from([
        (
            OsString::from("CARGO_TARGET_DIR"),
            context.host_run_dir.join("target").into_os_string(),
        ),
        (
            OsString::from("CARGO_BUILD_BUILD_DIR"),
            context.host_run_dir.join("target/build").into_os_string(),
        ),
        (OsString::from("RUSTUP_TOOLCHAIN"), OsString::from(&context.toolchain)),
        (OsString::from("RUSTUP_AUTO_INSTALL"), OsString::from("0")),
    ]);
    for key in ["TMPDIR", "TEMP", "TMP"] {
        env.insert(OsString::from(key), context.host_run_dir.join("tmp").into_os_string());
    }
    let log_stem = format!("command-{index}");
    process::run(
        &ProcessSpec {
            argv,
            cwd,
            env,
            timeout: deadline.saturating_duration_since(Instant::now()),
            stdout: context.report_dir.join(format!("{log_stem}.stdout.log")),
            stderr: context.report_dir.join(format!("{log_stem}.stderr.log")),
        },
        cancelled(),
    )
}

/// Enforces snapshot and output rules and prepares Cargo command arguments.
///
/// # Parameters
///
/// * `command` - The configured command and working directory.
/// * `suite` - The suite target and identity used for validation.
/// * `context` - The owned artifact directory for Cargo output.
/// * `owned_root` - The canonical root that manifest paths must remain within.
/// * `root` - The project directory inside the owned snapshot.
/// * `cargo_program` - The configured Cargo executable replacement.
///
/// # Returns
///
/// A validated argument vector with owned output paths configured.
///
/// # Errors
///
/// Returns an error if Cargo output options, manifest paths, or target
/// arguments violate the suite restrictions.
fn prepare_command_argv(
    command: &CommandSpec,
    suite: &SuiteSpec,
    context: &SessionContext,
    owned_root: &Path,
    root: &Path,
    cargo_program: &str,
) -> Result<Vec<String>> {
    let mut argv = command.argv.clone();
    let program = argv[0].rsplit(['/', '\\']).next().unwrap_or_default();
    let cargo = program.eq_ignore_ascii_case("cargo") || program.eq_ignore_ascii_case("cargo.exe");
    if cargo {
        let option_end = argv.iter().position(|arg| arg == "--").unwrap_or(argv.len());
        let options = &argv[..option_end];
        ensure!(
            !options.iter().any(
                |arg| ["--target-dir", "--build-dir", "--artifact-dir", "--out-dir", "--config"]
                    .iter()
                    .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
            ),
            "suite {} must not redirect Cargo output or configuration",
            suite.id
        );
        for (position, argument) in options.iter().enumerate() {
            let manifest = if argument == "--manifest-path" {
                Some(
                    options
                        .get(position + 1)
                        .context("--manifest-path requires a relative path")?
                        .as_str(),
                )
            } else {
                argument.strip_prefix("--manifest-path=")
            };
            if let Some(manifest) = manifest {
                let path = Path::new(manifest);
                ensure!(
                    !path.is_absolute()
                        && !manifest.contains('\\')
                        && !manifest.contains(':')
                        && !path.components().any(|part| matches!(
                            part,
                            Component::ParentDir | Component::Prefix(_) | Component::RootDir
                        )),
                    "manifest path must remain relative to the snapshot"
                );
                let resolved = root
                    .join(&command.cwd)
                    .join(path)
                    .canonicalize()
                    .context("resolve snapshot manifest")?;
                ensure!(resolved.starts_with(owned_root), "manifest path escapes the snapshot");
            }
        }
        if let Some(target) = &suite.target {
            let mut actual = None;
            for (position, argument) in options.iter().enumerate() {
                let value = if argument == "--target" {
                    Some(
                        options
                            .get(position + 1)
                            .context("--target requires a target triple")?
                            .as_str(),
                    )
                } else {
                    argument.strip_prefix("--target=")
                };
                if let Some(value) = value {
                    ensure!(actual.is_none(), "duplicate Cargo --target arguments");
                    actual = Some(value);
                    ensure!(
                        value == target,
                        "Cargo --target {value} differs from suite target {target}"
                    );
                }
            }
            if actual.is_none()
                && argv
                    .get(1)
                    .is_some_and(|verb| matches!(verb.as_str(), "check" | "build" | "test"))
            {
                argv.splice(option_end..option_end, ["--target".to_owned(), target.clone()]);
            }
        }
        argv[0] = cargo_program.to_owned();
        let position = argv.iter().position(|arg| arg == "--").unwrap_or(argv.len());
        argv.splice(
            position..position,
            [
                "--target-dir".to_owned(),
                context.host_run_dir.join("target").to_string_lossy().into_owned(),
            ],
        );
    }
    Ok(argv)
}

/// Checks host metadata against every declared requirement before running
/// probes.
///
/// # Parameters
///
/// * `suite` - Suite declaring the requirements to validate in order.
/// * `environment` - Probed host filesystem and target.
///
/// # Returns
///
/// Success when the requirements are recognized and the host metadata matches.
///
/// # Errors
///
/// Returns an error for the first unknown requirement or unmet NTFS or MSVC
/// condition.
pub(super) fn validate_requirements(suite: &SuiteSpec, environment: &EnvironmentInfo) -> Result<()> {
    for requirement in &suite.requirements {
        ensure!(
            [
                "native-shell",
                "writable-tmpdir",
                "ntfs",
                "msvc",
                "symlink",
                "symlinks",
                "long-path",
                "long-paths"
            ]
            .contains(&requirement.as_str()),
            "unknown native requirement: {requirement}"
        );
        if requirement == "ntfs" {
            ensure!(
                environment.filesystem.to_ascii_lowercase().starts_with("ntfs"),
                "suite requires ntfs; actual filesystem: {}",
                environment.filesystem
            );
        }
        if requirement == "msvc" {
            ensure!(
                cfg!(windows) && environment.target.ends_with("-msvc"),
                "suite requires msvc; actual native target: {}",
                environment.target
            );
        }
    }
    Ok(())
}

/// Checks that the probe workspace supports writing, renaming, and reading a
/// file.
///
/// # Parameters
///
/// * `root` - Owned requirement probe workspace.
/// * `index` - Requirement position used to name the probe file.
///
/// # Returns
///
/// Success when the renamed file contains the original probe bytes.
///
/// # Errors
///
/// Returns an error if a filesystem operation fails or the bytes differ.
pub(super) fn probe_writable_tmpdir(root: &Path, index: usize) -> Result<()> {
    let source = root.join(format!("writable-{index}"));
    let destination = source.with_extension("renamed");
    fs::write(&source, b"native temporary filesystem probe").context("suite requires writable-tmpdir")?;
    fs::rename(&source, &destination).context("suite requires writable temporary rename")?;
    ensure!(
        fs::read(&destination)? == b"native temporary filesystem probe",
        "writable-tmpdir probe roundtrip failed"
    );
    Ok(())
}

/// Checks whether a probe file can be read through a symbolic link.
///
/// # Parameters
///
/// * `root` - Owned requirement probe workspace.
/// * `index` - Requirement position used to name the target and link.
///
/// # Returns
///
/// Success when reading the link path yields the probe bytes.
///
/// # Errors
///
/// Returns an error if a filesystem operation fails or the bytes differ.
pub(super) fn probe_symlink(root: &Path, index: usize) -> Result<()> {
    let source = root.join(format!("symlink-target-{index}"));
    let link = root.join(format!("symlink-{index}"));
    fs::write(&source, b"symlink capability probe")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&source, &link).context("suite requires symlinks")?;
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&source, &link)
        .context("suite requires symlinks; enable the required Windows privilege")?;
    ensure!(
        fs::read(&link)? == b"symlink capability probe",
        "symlink capability probe failed"
    );
    Ok(())
}

/// Checks whether the workspace supports file round trips through a long path.
///
/// # Parameters
///
/// * `root` - Owned requirement probe workspace.
/// * `index` - Requirement position used to name the top-level directory.
///
/// # Returns
///
/// Success when a file at the long path can be written and read back intact.
///
/// # Errors
///
/// Returns an error if a filesystem operation fails or the bytes differ.
pub(super) fn probe_long_path(root: &Path, index: usize) -> Result<()> {
    let mut long = root.join(format!("long-path-{index}"));
    for _ in 0..5 {
        long.push("long-path-component-".repeat(4));
    }
    fs::create_dir_all(&long).context("suite requires long-paths")?;
    let file = long.join("probe.txt");
    fs::write(&file, b"long path capability probe").context("suite requires long-path file writes")?;
    ensure!(
        fs::read(file)? == b"long path capability probe",
        "long-path capability probe failed"
    );
    Ok(())
}
