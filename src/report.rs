// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Durable execution summaries, separate from disposable build artifacts.

mod error_context;
mod internal;
mod run_summary;
mod suite_report;

pub(crate) use self::error_context::completed_results;
pub(crate) use self::error_context::with_completed_results;
pub(crate) use self::run_summary::RunSummary;
pub(crate) use self::suite_report::SuiteReport;
