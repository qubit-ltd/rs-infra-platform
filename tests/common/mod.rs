// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
pub fn build_toolchain() -> String {
    let defaults: toml::Table = include_str!("../../.infra/tools/defaults.toml")
        .parse()
        .expect("parse repository toolchain defaults");
    defaults
        .get("build_toolchain")
        .and_then(toml::Value::as_str)
        .expect("build_toolchain in repository defaults")
        .to_owned()
}
