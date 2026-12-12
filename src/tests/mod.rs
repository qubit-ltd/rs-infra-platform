// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Crate-internal tests that exercise behavior through `pub(crate)` contracts.

mod backend;
mod cleanup_policy_tests;
pub(crate) mod executor_tests;
mod lease_tests;
mod plan_tests;
mod process_identity_tests;
pub(crate) mod process_tests;
mod run_store_tests;
mod snapshot_tests;
mod transfer_tests;

pub(crate) fn build_toolchain() -> String {
    let defaults: toml::Table = include_str!("../../.infra/tools/defaults.toml")
        .parse()
        .expect("parse repository toolchain defaults");
    defaults
        .get("build_toolchain")
        .and_then(toml::Value::as_str)
        .expect("build_toolchain in repository defaults")
        .to_owned()
}
