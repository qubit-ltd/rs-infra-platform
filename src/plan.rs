// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Side-effect-free platform selection and host-to-environment routing.

use anyhow::Result;
use anyhow::ensure;

pub(crate) use self::execution_plan::ExecutionPlan;
pub(crate) use self::plan_entry::PlanEntry;
pub(crate) use self::route::Route;
use crate::config::ProjectConfig;
use crate::model::Platform;

mod execution_plan;
mod plan_entry;
mod route;

/// Resolves a host/target pair without probing or starting the environment.
///
/// # Parameters
///
/// - `host`: The platform running the coordinator.
/// - `target`: The platform requested by a suite.
///
/// # Returns
///
/// The route that can provide the target from the host, or `Unsupported` when
/// no supported environment is available.
#[inline]
pub(crate) fn route(host: Platform, target: Platform) -> Route {
    match (host, target) {
        (left, right) if left == right && left != Platform::Android => Route::Native,
        (Platform::Linux, Platform::Windows) => Route::WindowsVm,
        (Platform::Linux | Platform::Macos, Platform::Android) => Route::AndroidEmulator,
        _ => Route::Unsupported,
    }
}

/// Builds a read-only plan, rejecting unknown suite filters and required
/// platforms excluded by the chosen suites or platform filter.
///
/// # Parameters
///
/// - `config`: The validated project suite configuration.
/// - `host`: The platform running the coordinator.
/// - `platforms`: An optional allowlist of platforms to include.
/// - `suites`: An optional allowlist of suite identifiers to include.
/// - `required`: Platforms that must appear in the resulting plan.
///
/// # Returns
///
/// The versioned plan containing all selected suite-platform entries.
///
/// # Errors
///
/// Returns an error if a requested suite is unknown or a required platform is
/// absent after applying the suite and platform filters.
pub(crate) fn build_plan(
    config: &ProjectConfig,
    host: Platform,
    platforms: &[Platform],
    suites: &[String],
    required: &[Platform],
) -> Result<ExecutionPlan> {
    for id in suites {
        ensure!(config.suites.iter().any(|suite| &suite.id == id), "unknown suite: {id}");
    }
    let entries: Vec<PlanEntry> = config
        .suites
        .iter()
        .filter(|suite| suites.is_empty() || suites.contains(&suite.id))
        .flat_map(|suite| {
            suite
                .platforms
                .iter()
                .filter(|platform| platforms.is_empty() || platforms.contains(platform))
                .map(|platform| PlanEntry {
                    suite_id: suite.id.clone(),
                    platform: *platform,
                    route: route(host, *platform),
                    required: required.contains(platform),
                })
        })
        .collect();
    for platform in required {
        ensure!(
            entries.iter().any(|entry| entry.platform == *platform),
            "required platform {platform} is absent from selected suites"
        );
    }
    Ok(ExecutionPlan {
        version: 1,
        host,
        entries,
    })
}
