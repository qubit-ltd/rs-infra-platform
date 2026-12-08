// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Validation and serialization for Windows process environments.

use std::collections::BTreeMap;

use anyhow::Result;
use anyhow::ensure;

/// Stores Windows environment entries by an ASCII case-folded UTF-16 key.
///
/// Each value retains the original key spelling and UTF-16 value for block
/// serialization. The key normalization matches Windows environment lookup.
pub(super) type Environment = BTreeMap<Vec<u16>, (Vec<u16>, Vec<u16>)>;

/// Validates and case-folds UTF-16 environment entries for Windows creation.
///
/// Names are nonempty ASCII (apart from the supported hidden drive entry),
/// values cannot contain NUL, and later case-insensitive duplicates override
/// earlier entries.
///
/// # Parameters
///
/// `entries` contains UTF-16 environment key/value pairs in override order.
///
/// # Returns
///
/// Returns the validated environment keyed by ASCII case-folded names.
///
/// # Errors
///
/// Returns an error when a name or value violates Windows environment rules.
pub(super) fn environment_values(entries: &[(Vec<u16>, Vec<u16>)]) -> Result<Environment> {
    let mut values = BTreeMap::new();
    for (key, value) in entries {
        ensure!(
            !key.is_empty() && key.iter().all(|unit| (1..=127).contains(unit)) && !value.contains(&0),
            "Windows environment names must be nonempty ASCII without NUL; values must not contain NUL"
        );
        let hidden_drive = key.len() == 3 && key[0] == 61 && (key[1] as u8).is_ascii_alphabetic() && key[2] == 58;
        ensure!(!key.contains(&61) || hidden_drive, "invalid Windows environment name");
        let folded = key
            .iter()
            .map(|unit| (*unit as u8).to_ascii_uppercase() as u16)
            .collect();
        values.insert(folded, (key.clone(), value.clone()));
    }
    Ok(values)
}

/// Serializes validated environment entries into a double-NUL-terminated block.
///
/// The empty environment is represented by two NUL code units, as required by
/// the Windows process creation API.
///
/// # Parameters
///
/// `values` contains validated, normalized Windows environment entries.
///
/// # Returns
///
/// Returns the serialized environment block, including its required final NUL.
#[must_use]
pub(super) fn environment_block(values: &Environment) -> Vec<u16> {
    let mut block = Vec::new();
    for (key, value) in values.values() {
        block.extend(key);
        block.push(61);
        block.extend(value);
        block.push(0);
    }
    block.push(0);
    if values.is_empty() {
        block.push(0);
    }
    block
}
