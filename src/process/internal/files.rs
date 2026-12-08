// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! File preparation before starting a controlled child.

use std::fs::File;
use std::io::Seek;
use std::io::Write;
use std::path::Path;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use tempfile::tempfile_in;

use crate::process::ProcessSpec;

/// Validates the command and creates its two output logs in stream order.
///
/// # Parameters
/// * `spec` — command line and destination paths.
///
/// # Returns
/// Owned stdout and stderr handles, in that order, for transfer to the child.
///
/// # Errors
/// Returns an error for empty argv, equal paths, or a failed file creation.
/// If stderr creation fails, the stdout file has already been created.
pub(in crate::process) fn open_logs(spec: &ProcessSpec) -> Result<(File, File)> {
    ensure!(!spec.argv.is_empty(), "process argv must not be empty");
    ensure!(
        spec.stdout != spec.stderr,
        "stdout and stderr must use distinct log files"
    );
    let stdout = File::create(&spec.stdout).context("create process stdout log")?;
    let stderr = File::create(&spec.stderr).context("create process stderr log")?;
    Ok((stdout, stderr))
}

/// Buffers finite stdin in a temporary file so the parent never waits on a
/// pipe.
///
/// # Parameters
/// * `stdout` — log path whose parent hosts the temporary file, defaulting to
///   the current directory if the path has no parent component.
/// * `input` — exact bytes made available to the child.
///
/// # Returns
/// An owned temporary file positioned at its beginning for transfer to stdin.
///
/// # Errors
/// Returns an error when creating, writing, or rewinding the file fails.
pub(in crate::process) fn prepare_input(stdout: &Path, input: &[u8]) -> Result<File> {
    let directory = stdout
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut stdin = tempfile_in(directory).context("create controlled process input")?;
    stdin.write_all(input).context("write controlled process input")?;
    stdin.rewind().context("rewind controlled process input")?;
    Ok(stdin)
}
