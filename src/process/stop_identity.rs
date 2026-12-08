// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Serialized ownership identity used to retry process-tree cleanup.

use super::MemberIdentity;

/// Identifies the operating-system resources owned by a controlled process.
///
/// The identity is serialized so cleanup can be retried after a controller
/// interruption; platform identifiers are validated before they are used.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(tag = "mechanism", deny_unknown_fields)]
pub(crate) enum StopIdentity {
    /// Unix process group identity tied to this host and boot instance.
    Unix {
        /// Stable host identifier used to reject identities from another host.
        host: String,
        /// Boot identifier used to reject identities from another boot.
        boot: String,
        /// Dedicated process group number.
        group: i32,
        /// Recorded identity of the original group leader.
        leader: MemberIdentity,
        /// Recorded identity of the detached lifetime anchor.
        anchor: MemberIdentity,
    },
    /// Windows job object identity tied to its creating host.
    Windows {
        /// Stable host identifier used to reject identities from another host.
        host: String,
        /// Named job object identifier.
        job: String,
    },
}
