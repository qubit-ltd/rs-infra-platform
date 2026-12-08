// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Tests cleanup policy defaults, precedence, and invalid values.

use crate::cleanup_policy::resolve_cleanup;

#[test]
fn test_cleanup_defaults_and_precedence() {
    assert!(resolve_cleanup(None, None).expect("default"));
    assert!(!resolve_cleanup(None, Some("OFF")).expect("environment"));
    assert!(resolve_cleanup(Some(true), Some("0")).expect("CLI"));
    assert!(!resolve_cleanup(Some(false), Some("invalid")).expect("CLI override"));
    assert!(resolve_cleanup(None, Some("")).is_err());
    assert!(resolve_cleanup(None, Some("sometimes")).is_err());
}
