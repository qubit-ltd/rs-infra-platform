// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Command-line contracts and initial dispatch for the platform coordinator.

use anyhow::Result;
use anyhow::bail;
use clap::Parser;

use crate::model::Platform;

mod android_owner_args;
mod android_runner_args;
mod check_args;
mod clean_args;
mod command;
mod internal;
mod selection_args;
mod setup_args;

use self::android_owner_args::AndroidOwnerArgs;
use self::android_runner_args::AndroidRunnerArgs;
use self::check_args::CheckArgs;
use self::clean_args::CleanArgs;
use self::command::Command;
use self::internal::Cli;
use self::selection_args::SelectionArgs;
use self::setup_args::SetupArgs;

/// Parses process arguments and runs the requested command.
///
/// # Returns
///
/// Returns success after the selected command completes.
///
/// # Errors
///
/// Returns argument parsing, configuration, capability, execution, or cleanup
/// errors to the process entry point.
pub fn run() -> Result<()> {
    dispatch(Cli::parse())
}

/// Dispatches read-only diagnostics or the owned-run execution lifecycle.
/// Returns selected-suite, execution, report, and cleanup failures to the CLI.
///
/// # Parameters
///
/// - `cli`: Parsed command-line options that select the project and operation.
///
/// # Returns
///
/// Returns success when the selected operation completes.
///
/// # Errors
///
/// Returns errors from configuration, capability checks, execution, reporting,
/// or cleanup.
fn dispatch(cli: Cli) -> Result<()> {
    let required = match &cli.command {
        Command::Check(args) => Some(args.selection.require.as_slice()),
        Command::Plan(args) => Some(args.require.as_slice()),
        Command::Doctor => Some([].as_slice()),
        _ => None,
    };
    if let Some(required) = required
        && supported_host(Platform::host(), required)?.is_none()
    {
        println!("no platform tests executed");
        return Ok(());
    }
    internal::dispatch_command(cli)
}

/// Resolves whether a host can satisfy the requested platform requirements.
///
/// Unsupported hosts are skipped when no platform is required; otherwise the
/// host error is returned to prevent silently omitting a required check.
///
/// # Parameters
///
/// - `host`: Host detection result, preserved so optional checks can skip an
///   unsupported host while required checks report its error.
/// - `required`: Platforms that the selected operation requires; an empty slice
///   permits skipping when host detection fails.
///
/// # Returns
///
/// Returns `Some` with the detected platform when supported, or `None` when an
/// unsupported host is allowed to skip optional checks.
///
/// # Errors
///
/// Returns the host detection error when at least one platform is required.
fn supported_host(host: Result<Platform>, required: &[Platform]) -> Result<Option<Platform>> {
    match host {
        Ok(host) => Ok(Some(host)),
        Err(error) if required.is_empty() => {
            eprintln!("WARN+SKIP: {error}");
            Ok(None)
        }
        Err(error) => bail!("required platform cannot execute: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use crate::cli::supported_host;
    use crate::model::Platform;

    #[test]
    fn test_unknown_host_skips_unless_a_platform_is_required() {
        assert!(
            supported_host(
                Err(anyhow::anyhow!("unsupported host operating system: fixture-os")),
                &[]
            )
            .expect("optional unsupported host")
            .is_none()
        );
        let error = supported_host(
            Err(anyhow::anyhow!("unsupported host operating system: fixture-os")),
            &[Platform::Linux],
        )
        .expect_err("required platform cannot run on unknown host");
        assert!(error.to_string().contains("required platform"));
    }
}
