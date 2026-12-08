// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Private implementation modules for controlled processes.

// Prepares the owned input and output handles before process creation.
mod files;
// Preserves typed details for unconfirmed process-tree cleanup.
mod tree_stop_failed;

pub(super) use self::files::open_logs;
pub(super) use self::files::prepare_input;
pub(super) use self::tree_stop_failed::TreeStopFailed;
