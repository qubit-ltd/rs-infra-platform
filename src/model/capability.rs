// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use serde::Deserialize;
use serde::Serialize;

/// Reports whether a backend can serve its configured platform.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) enum Capability {
    /// The backend is configured and ready.
    Ready,
    /// Required backend configuration is absent.
    Unconfigured(
        /// Explains which configuration is missing.
        String,
    ),
    /// The requested operation is unavailable on this host.
    Unsupported(
        /// Explains the unsupported operation or platform.
        String,
    ),
    /// Backend initialization or probing failed.
    Broken(
        /// Describes the failure encountered by the backend.
        String,
    ),
}
