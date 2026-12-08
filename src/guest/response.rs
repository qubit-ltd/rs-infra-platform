// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Response frame type for the guest protocol.

use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

/// One protocol response, with either a payload or a bounded error message.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Response {
    /// Protocol revision used by this response.
    pub(crate) protocol_version: u32,
    /// Request identifier copied from the received frame when available.
    pub(crate) request_id: String,
    /// Run identifier copied from the received frame when available.
    pub(crate) run_id: String,
    /// Whether the request completed or returned a usable partial result.
    pub(crate) ok: bool,
    /// Operation result, or JSON null when no result is available.
    pub(crate) payload: Value,
    /// Human-readable failure detail when `ok` is false.
    pub(crate) error: Option<String>,
}
