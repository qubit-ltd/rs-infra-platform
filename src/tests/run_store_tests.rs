// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Tests durable run-store registration boundaries.

use crate::model::CleanupPolicy;
use crate::run_store::RunStore;

#[test]
fn test_create_separates_records_reports_and_artifacts() {
    let root = tempfile::tempdir().expect("store fixture");
    let run = RunStore::create(root.path(), CleanupPolicy::Enabled).expect("create run");
    assert!(run.run_dir().join(".rs-infra-platform-owner").is_file());
    assert!(run.report_dir().is_dir());
    assert!(
        root.path()
            .join("records")
            .join(format!("{}.json", run.run_id.0))
            .is_file()
    );
}
