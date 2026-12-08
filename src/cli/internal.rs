// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Private command handlers for CLI dispatch.

use std::path::Path;
use std::process::exit;

use anyhow::Result;
use anyhow::bail;
use serde_json::Value;
use serde_json::to_string_pretty;
use serde_json::to_value;

use super::CheckArgs;
use super::Command;
use super::SelectionArgs;
use crate::config::ProjectConfig;
use crate::executor;
use crate::executor::Selection;
use crate::host_config::HostConfig;
use crate::model::Capability;
use crate::model::Platform;
use crate::model::RunId;
use crate::plan::ExecutionPlan;
use crate::plan::build_plan;
use crate::plan::route;

mod cli;

pub(super) use self::cli::Cli;

/// Routes a parsed command to its dedicated handler.
///
/// The Android runner and owner commands exit the process with the handler's
/// exit code when the handler succeeds.
///
/// # Parameters
///
/// - `cli`: Parsed options whose selected command determines the handler.
///
/// # Returns
///
/// Returns success after the selected command completes.
///
/// # Errors
///
/// Returns errors produced by the selected command handler.
///
/// # Panics
///
/// Panics if a handler fails to write to standard output or standard error.
pub(super) fn dispatch_command(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Doctor => doctor(&cli.project)?,
        Command::Plan(selection) => print_plan(&cli.project, selection)?,
        Command::Check(args) => check(&cli.project, args)?,
        Command::Setup(args) => print_setup(args.platform),
        Command::Clean(args) => clean(args.run)?,
        Command::Guest => crate::guest::run()?,
        Command::AndroidRunner(args) => exit(crate::android_runner::run(&args.argv)?),
        Command::AndroidOwner(args) => exit(crate::backend::android::emulator_owner(&args.context, args.child)?),
    }
    Ok(())
}

/// Reports project configuration and the readiness of each supported backend.
///
/// # Parameters
///
/// - `project`: Project root used to locate and validate platform
///   configuration.
///
/// # Returns
///
/// Returns success after reporting configuration and backend readiness.
///
/// # Errors
///
/// Returns host detection, configuration, backend construction, or probe
/// errors. Reports broken capabilities together after probing all platforms.
///
/// # Panics
///
/// Panics if standard output cannot be written.
fn doctor(project: &Path) -> Result<()> {
    println!(
        "diagnostic: host={}; no installation or environment startup performed",
        Platform::host()?
    );
    let path = project.join(".infra/platform/platform.toml");
    if path.exists() {
        ProjectConfig::load(project)?;
        println!("project configuration: valid");
    } else {
        println!("project configuration: unconfigured ({})", path.display());
    }
    let settings = HostConfig::load()?;
    let host = Platform::host()?;
    let mut broken = Vec::new();
    for platform in [Platform::Linux, Platform::Windows, Platform::Macos, Platform::Android] {
        match executor::backend_for(platform, route(host, platform), &settings)?.probe()? {
            Capability::Ready => println!("{platform}: ready"),
            Capability::Unconfigured(reason) | Capability::Unsupported(reason) => {
                println!("WARN+SKIP {platform}: {reason}")
            }
            Capability::Broken(reason) => {
                println!("ERROR {platform}: {reason}");
                broken.push(reason);
            }
        }
    }
    if !broken.is_empty() {
        bail!("broken platform capabilities: {}", broken.join("; "));
    }
    Ok(())
}

/// Builds a plan, enriches its entries with runtime capability and suite data,
/// and prints the resulting JSON document.
///
/// # Parameters
///
/// - `project`: Project root from which suite configuration is loaded.
/// - `selection`: Platform and suite filters used to construct the plan.
///
/// # Returns
///
/// Returns success after printing the enriched plan.
///
/// # Errors
///
/// Returns configuration, plan construction, backend probe, cleanup policy
/// resolution, or serialization errors.
///
/// # Panics
///
/// Panics if standard output cannot be written.
fn print_plan(project: &Path, selection: SelectionArgs) -> Result<()> {
    let config = ProjectConfig::load(project)?;
    let plan = build_plan(
        &config,
        Platform::host()?,
        &selection.platform,
        &selection.suite,
        &selection.require,
    )?;
    let settings = HostConfig::load()?;
    let mut value = enrich_plan_entries(&plan, &config, &settings)?;
    value["cleanup"] = to_value(executor::cleanup_policy(None)?)?;
    println!("{}", to_string_pretty(&value)?);
    Ok(())
}

/// Serializes the plan and adds current backend capabilities and suite
/// configuration to its entries in plan order.
///
/// # Parameters
///
/// - `plan`: The selected suite-platform entries and their backend routes.
/// - `config`: The project configuration used to build the plan. The first
///   matching suite supplies commands and target data for each entry.
/// - `settings`: Host configuration for probing each entry's backend.
///
/// # Returns
///
/// Returns the JSON plan with enriched entries.
///
/// # Errors
///
/// Returns a backend construction, probe, or serialization error.
fn enrich_plan_entries(plan: &ExecutionPlan, config: &ProjectConfig, settings: &HostConfig) -> Result<Value> {
    let mut value = to_value(plan)?;
    for (entry, output) in plan
        .entries
        .iter()
        .zip(value["entries"].as_array_mut().into_iter().flatten())
    {
        let capability = executor::backend_for(entry.platform, entry.route, settings)?.probe()?;
        output["capability"] = to_value(capability)?;
        if let Some(suite) = config.suites.iter().find(|suite| suite.id == entry.suite_id) {
            output["commands"] = to_value(&suite.commands)?;
            output["target"] = to_value(&suite.target)?;
        }
    }
    Ok(value)
}

/// Executes the requested suites and reports unsuccessful run details as an
/// error.
///
/// # Parameters
///
/// - `project`: Project root used for suite execution.
/// - `args`: Suite filters and cleanup preferences selected by the caller.
///
/// # Returns
///
/// Returns success when every selected suite succeeds.
///
/// # Errors
///
/// Returns execution errors or an error describing a failed run and its report.
///
/// # Panics
///
/// Panics if writing the run summary to standard output or standard error
/// fails.
fn check(project: &Path, args: CheckArgs) -> Result<()> {
    let summary = executor::execute_project(
        project,
        &Selection {
            platforms: args.selection.platform,
            suites: args.selection.suite,
            required: args.selection.require,
            cleanup: if args.cleanup {
                Some(true)
            } else if args.no_cleanup {
                Some(false)
            } else {
                None
            },
        },
    )?;
    summary.print();
    if !summary.success {
        bail!(
            "platform run {} failed; report {}",
            summary.run_id,
            summary.report_dir.join("summary.json").display()
        );
    }
    Ok(())
}

/// Prints setup guidance for the selected platforms.
///
/// # Parameters
///
/// - `platforms`: Platforms to describe; an empty vector selects all supported
///   platforms.
///
/// # Panics
///
/// Panics if standard output cannot be written.
fn print_setup(platforms: Vec<Platform>) {
    let platforms = if platforms.is_empty() {
        vec![Platform::Linux, Platform::Windows, Platform::Macos, Platform::Android]
    } else {
        platforms
    };
    for platform in platforms {
        match platform {
            Platform::Windows => println!(
                "windows: manual preparation required: install VM image, MSVC Rust, build tools, OpenSSH and guest runner"
            ),
            Platform::Android => {
                println!("android: prepare SDK, NDK, matching emulator ABI and AVD; accept vendor licenses manually")
            }
            Platform::Linux | Platform::Macos => {
                println!("{platform}: prepare the shared Rust toolchain and suite requirements")
            }
        }
    }
}

/// Cleans the selected run or recovers stale runs and reports cleanup failures.
///
/// # Parameters
///
/// - `run`: Optional registered run identifier; `None` selects stale-run
///   recovery.
///
/// # Returns
///
/// Returns success after cleanup completes.
///
/// # Errors
///
/// Returns host configuration, registry, cleanup, or recovery errors. Errors
/// reported by completed cleanup operations are combined into one error.
///
/// # Panics
///
/// Panics if standard output cannot be written.
fn clean(run: Option<String>) -> Result<()> {
    let settings = HostConfig::load()?;
    let reports = if let Some(id) = run {
        vec![executor::clean_registered_run(&settings, &RunId(id), true)?]
    } else {
        executor::recover_registered_runs(&settings)?
    };
    let mut errors = Vec::new();
    for report in reports {
        for path in &report.remaining {
            println!("remaining: {}", path.display());
        }
        errors.extend(report.errors);
    }
    if !errors.is_empty() {
        bail!("cleanup failed: {}", errors.join("; "));
    }
    println!("cleanup complete");
    Ok(())
}
