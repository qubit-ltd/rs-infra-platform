// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Backend placeholder for routes unsupported by the current host.

use anyhow::Result;
use anyhow::bail;

use crate::backend::Backend;
use crate::model::Capability;
use crate::model::CleanupReport;
use crate::model::EnvironmentInfo;
use crate::model::ExecutionResult;
use crate::model::SessionContext;
use crate::model::SuiteSpec;

/// Reports unsupported capability and refuses to start or execute a suite.
pub(in crate::executor) struct UnavailableBackend {
    /// Capability explaining why this host cannot run the requested platform.
    capability: Capability,
}

impl UnavailableBackend {
    /// Creates a placeholder for an unsupported host route.
    ///
    /// # Parameters
    ///
    /// * `capability` is the capability determined by host routing. The
    ///   placeholder stores it for subsequent probes.
    ///
    /// # Returns
    ///
    /// A backend placeholder that reports the supplied capability.
    #[must_use]
    #[inline]
    pub(in crate::executor) fn new(capability: Capability) -> Self {
        Self { capability }
    }
}

impl Backend for UnavailableBackend {
    /// Reports the host routing decision without probing the host again.
    ///
    /// # Returns
    ///
    /// Always succeeds with a clone of the stored capability.
    #[inline]
    fn probe(&self) -> Result<Capability> {
        Ok(self.capability.clone())
    }

    /// Rejects startup because this backend has no runnable environment.
    ///
    /// # Parameters
    ///
    /// * `_context` is the session context supplied by the coordinator.
    ///
    /// # Errors
    ///
    /// Always returns an error because this placeholder cannot start.
    fn start(&mut self, _context: &SessionContext) -> Result<EnvironmentInfo> {
        bail!("unavailable backend cannot start")
    }

    /// Rejects suite execution because this backend has no runnable
    /// environment.
    ///
    /// # Parameters
    ///
    /// * `_suite` is the suite selected by the coordinator.
    /// * `_context` is the session context supplied by the coordinator.
    ///
    /// # Errors
    ///
    /// Always returns an error because this placeholder cannot execute.
    fn execute(&mut self, _suite: &SuiteSpec, _context: &SessionContext) -> Result<Vec<ExecutionResult>> {
        bail!("unavailable backend cannot execute")
    }

    /// Skips resource cleanup because this placeholder owns no run artifacts.
    ///
    /// # Parameters
    ///
    /// * `_context` is the session context supplied by the coordinator.
    ///
    /// # Returns
    ///
    /// Always succeeds with an empty cleanup report.
    #[inline]
    fn cleanup(&mut self, _context: &SessionContext) -> Result<CleanupReport> {
        Ok(CleanupReport::default())
    }

    /// Confirms stopping because this placeholder never starts a process.
    ///
    /// # Returns
    ///
    /// Always succeeds without stopping a process.
    #[inline]
    fn stop(&mut self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::UnavailableBackend;
    use crate::backend::Backend;
    use crate::model::Capability;
    use crate::model::CleanupPolicy;
    use crate::model::Platform;
    use crate::model::RunId;
    use crate::model::SessionContext;
    use crate::model::SuiteSpec;

    #[test]
    fn test_unsupported_route_reports_capability_and_refuses_execution() {
        let context = SessionContext {
            run_id: RunId("unsupported-run".into()),
            host_run_dir: PathBuf::from("host-run"),
            snapshot_root: PathBuf::from("snapshot"),
            project_relative: PathBuf::from("."),
            report_dir: PathBuf::from("reports"),
            toolchain: "stable".into(),
            cleanup: CleanupPolicy::Enabled,
        };
        let suite = SuiteSpec {
            id: "unsupported-suite".into(),
            platforms: vec![Platform::Linux],
            target: None,
            commands: Vec::new(),
            timeout_seconds: 1,
            minimum_tests: 0,
            requirements: Vec::new(),
            data: Vec::new(),
        };
        let capability = Capability::Unsupported("test route".into());
        let mut backend = UnavailableBackend::new(capability.clone());

        assert!(
            matches!(backend.probe().expect("capability"), Capability::Unsupported(value) if value == "test route")
        );
        assert!(backend.start(&context).is_err());
        assert!(backend.execute(&suite, &context).is_err());
        assert!(backend.cleanup(&context).expect("cleanup").errors.is_empty());
        backend.stop().expect("stop");
    }
}
