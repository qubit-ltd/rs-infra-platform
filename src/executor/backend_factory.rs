// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Backend constructor callback used by the execution coordinator.

use anyhow::Result;

use crate::backend::Backend;
use crate::host_config::HostConfig;
use crate::model::Platform;
use crate::plan::Route;

/// Constructs an unstarted backend for a platform, route, and host settings.
pub(crate) type BackendFactory = fn(Platform, Route, &HostConfig) -> Result<Box<dyn Backend>>;
