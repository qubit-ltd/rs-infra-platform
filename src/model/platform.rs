// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use std::fmt::Display;
use std::fmt::Formatter;
use std::fmt::Result as FmtResult;

use clap::ValueEnum;
use serde::Deserialize;
use serde::Serialize;

/// Identifies an operating system supported by the platform runner.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Platform {
    /// Linux host or guest platform.
    Linux,
    /// Windows host or guest platform.
    Windows,
    /// Android guest platform.
    Android,
    /// macOS host platform.
    Macos,
}

impl Display for Platform {
    /// Writes the stable lowercase platform label.
    ///
    /// # Parameters
    ///
    /// - `formatter`: Destination for the formatted label.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` when the label is written, or the formatter's error.
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str(match self {
            Self::Linux => "linux",
            Self::Windows => "windows",
            Self::Android => "android",
            Self::Macos => "macos",
        })
    }
}

impl Platform {
    /// Returns the current host, or an error for an unsupported host OS.
    pub(crate) fn host() -> anyhow::Result<Self> {
        match std::env::consts::OS {
            "linux" => Ok(Self::Linux),
            "windows" => Ok(Self::Windows),
            "macos" => Ok(Self::Macos),
            os => anyhow::bail!("unsupported host operating system: {os}"),
        }
    }
}
