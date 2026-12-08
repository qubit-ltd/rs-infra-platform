// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Internal platform configuration and execution contracts.

mod capability;
mod cleanup_policy;
mod cleanup_report;
mod command_kind;
mod command_spec;
mod environment_info;
mod execution_result;
mod platform;
mod run_id;
mod session_context;
mod suite_spec;

pub(crate) use capability::Capability;
pub(crate) use cleanup_policy::CleanupPolicy;
pub(crate) use cleanup_report::CleanupReport;
pub(crate) use command_kind::CommandKind;
pub(crate) use command_spec::CommandSpec;
pub(crate) use environment_info::EnvironmentInfo;
pub(crate) use execution_result::ExecutionResult;
pub(crate) use platform::Platform;
pub(crate) use run_id::RunId;
pub(crate) use session_context::SessionContext;
pub(crate) use suite_spec::SuiteSpec;
