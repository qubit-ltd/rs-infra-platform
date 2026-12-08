// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use std::io::Write;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use cap_std::fs::OpenOptions;
use serde::Serialize;

use crate::model::CleanupReport;
use crate::report::SuiteReport;
use crate::run_store::secure_dir;

/// Holds the durable outcome of one complete execution run.
#[derive(Debug, Serialize)]
pub(crate) struct RunSummary {
    /// Version of the serialized summary format.
    pub(crate) version: u32,
    /// Unique identifier assigned to this run.
    pub(crate) run_id: String,
    /// Whether every required suite completed successfully.
    pub(crate) success: bool,
    /// Human-readable overall run state.
    pub(crate) state: String,
    /// Digest of the source snapshot, when one was captured.
    pub(crate) snapshot_digest: Option<String>,
    /// Per-suite execution outcomes.
    pub(crate) suites: Vec<SuiteReport>,
    /// Run-level failures not assigned to an individual suite.
    pub(crate) errors: Vec<String>,
    /// Results of cleanup performed for this run.
    pub(crate) cleanup: CleanupReport,
    /// Directory containing the durable report files.
    pub(crate) report_dir: PathBuf,
    /// Location of artifacts retained for later cleanup, if any.
    pub(crate) retained_path: Option<PathBuf>,
}

impl RunSummary {
    /// Writes and syncs a complete summary before atomically replacing its
    /// predecessor. Reports serialization and filesystem failures with the
    /// durable report path.
    ///
    /// # Returns
    ///
    /// Returns `()` after the complete summary has been durably published.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization, writing, syncing, or publishing the
    /// summary fails.
    pub(crate) fn persist(&self) -> Result<()> {
        let target = self.report_dir.join("summary.json");
        let directory = secure_dir(&self.report_dir, false)
            .with_context(|| format!("open report directory {}", self.report_dir.display()))?;
        let bytes = serde_json::to_vec_pretty(self)?;
        let mut file = directory
            .open_with("summary.json.tmp", OpenOptions::new().write(true).create_new(true))
            .with_context(|| format!("write report {}", target.display()))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        directory
            .rename("summary.json.tmp", &directory, "summary.json")
            .with_context(|| format!("publish report {}", target.display()))?;
        #[cfg(unix)]
        directory.open(".")?.sync_all()?;
        Ok(())
    }

    /// Prints truthful run outcomes; skipped suites never count as executed
    /// tests.
    pub(crate) fn print(&self) {
        for suite in &self.suites {
            println!("{} / {}: {}", suite.platform, suite.suite_id, suite.status);
            for error in &suite.errors {
                eprintln!("  {error}");
            }
        }
        if self
            .suites
            .iter()
            .all(|suite| suite.tests_passed + suite.tests_failed == 0)
        {
            println!("no platform tests executed");
        }
        println!("report: {}", self.report_dir.join("summary.json").display());
        if let Some(path) = &self.retained_path {
            println!(
                "retained artifacts: {}; reclaim with rs-infra-platform clean --run {}",
                path.display(),
                self.run_id
            );
        }
        for error in self.errors.iter().chain(self.cleanup.errors.iter()) {
            eprintln!("{error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::RunSummary;
    use crate::model::CleanupReport;

    #[test]
    fn test_summary_persists_and_prints_complete_outcome() {
        let reports = tempfile::tempdir().expect("report directory");
        let retained = reports.path().join("retained");
        let summary = RunSummary {
            version: 1,
            run_id: "run-id".into(),
            success: false,
            state: "failed".into(),
            snapshot_digest: None,
            suites: Vec::new(),
            errors: vec!["run error".into()],
            cleanup: CleanupReport {
                errors: vec!["cleanup error".into()],
                ..CleanupReport::default()
            },
            report_dir: reports.path().to_path_buf(),
            retained_path: Some(retained.clone()),
        };

        summary.persist().expect("persist summary");
        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(reports.path().join("summary.json")).expect("summary file"))
                .expect("summary JSON");
        assert_eq!(persisted["run_id"], "run-id");
        assert_eq!(persisted["cleanup"]["errors"][0], "cleanup error");

        summary.print();
    }
}
