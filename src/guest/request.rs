// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Request frame type for the guest protocol.

use serde::Deserialize;
use serde::Serialize;

use crate::model::CleanupPolicy;
use crate::model::SuiteSpec;
use crate::transfer::Entry;

/// One decoded, bounded request sent to the platform guest.
///
/// Optional fields are interpreted according to `op`; dispatch rejects fields
/// that do not belong to that operation.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    /// Protocol revision required by the receiver.
    pub(crate) protocol_version: u32,
    /// Unique request identifier used for receipts and log names.
    pub(crate) request_id: String,
    /// Caller-visible identifier for the run registration.
    pub(crate) run_id: String,
    /// Hexadecimal token authenticating access to the registration.
    pub(crate) lease_token: String,
    /// Operation selected from the guest protocol's supported operations.
    pub(crate) op: String,
    /// Optional operation-specific action, such as `start`, `chunk`, or `seal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) action: Option<String>,
    /// Snapshot manifest supplied when preparing a run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) manifest: Option<Vec<Entry>>,
    /// Snapshot-relative path for a chunk or log read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    /// Byte offset for a chunk upload or log read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) offset: Option<u64>,
    /// Bytes for a snapshot chunk upload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) data: Option<Vec<u8>>,
    /// Commands and platform requirements for guest execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) suite: Option<SuiteSpec>,
    /// Project directory within the uploaded snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) project_relative: Option<String>,
    /// Rust toolchain selector inserted into Cargo invocations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) toolchain: Option<String>,
    /// Cleanup policy applied to a newly allocated run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cleanup: Option<CleanupPolicy>,
}
