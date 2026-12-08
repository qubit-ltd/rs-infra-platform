// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use crate::model::Platform;
use crate::plan::Route;
use crate::plan::route;

#[test]
fn test_all_host_target_routes() {
    for host in [Platform::Linux, Platform::Windows, Platform::Macos] {
        for target in [Platform::Linux, Platform::Windows, Platform::Macos, Platform::Android] {
            let expected = match (host, target) {
                (left, right) if left == right => Route::Native,
                (Platform::Linux, Platform::Windows) => Route::WindowsVm,
                (Platform::Linux | Platform::Macos, Platform::Android) => Route::AndroidEmulator,
                _ => Route::Unsupported,
            };
            assert_eq!(route(host, target), expected, "host={host}, target={target}");
        }
    }
}
