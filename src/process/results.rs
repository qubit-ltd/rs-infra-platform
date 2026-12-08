// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Bounded parsing of libtest summaries from a child stdout log.

use std::fs::File;
use std::io::BufRead;
use std::io::BufReader;

use anyhow::Context;
use anyhow::Result;

mod counts;

pub(super) use self::counts::Counts;

/// Reads bounded log lines and accumulates valid libtest summaries.
///
/// Lines longer than 16 KiB, including any terminating newline, are skipped.
/// The file is closed when scanning finishes.
///
/// # Parameters
///
/// * `file` - The open child stdout log, consumed from its current position.
///
/// # Returns
///
/// The total passed, failed, and ignored counts from all accepted summaries.
///
/// # Errors
///
/// Returns an error if reading the log fails or any count overflows.
pub(super) fn scan_results(file: File) -> Result<Counts> {
    let mut reader = BufReader::new(file);
    let mut counts = Counts::default();
    let mut line = Vec::new();
    let mut oversized = false;
    loop {
        let buffer = reader.fill_buf().context("read test result log")?;
        if buffer.is_empty() {
            if !oversized {
                add_summary(&line, &mut counts)?;
            }
            break;
        }
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let length = newline.map_or(buffer.len(), |index| index + 1);
        if !oversized && line.len() + length <= 16 * 1024 {
            line.extend_from_slice(&buffer[..length]);
        } else {
            oversized = true;
            line.clear();
        }
        reader.consume(length);
        if newline.is_some() {
            if !oversized {
                add_summary(&line, &mut counts)?;
            }
            line.clear();
            oversized = false;
        }
    }
    Ok(counts)
}

/// Parses one complete summary line, ignoring malformed or unrelated output.
///
/// # Parameters
///
/// * `line` - The bytes of one log line, with or without a trailing newline.
/// * `total` - The accumulated counts to update for a valid summary.
///
/// # Returns
///
/// Returns `Ok(())` after adding a valid summary or skipping an invalid line.
///
/// # Errors
///
/// Returns an error if a count overflows. Counts are updated in passed, failed,
/// and ignored order, so earlier counts may already have changed on error.
fn add_summary(line: &[u8], total: &mut Counts) -> Result<()> {
    let Ok(line) = std::str::from_utf8(line) else {
        return Ok(());
    };
    let Some(summary) = line.trim_end().strip_prefix("test result: ") else {
        return Ok(());
    };
    let Some((status, fields)) = summary.split_once(". ") else {
        return Ok(());
    };
    if status != "ok" && status != "FAILED" {
        return Ok(());
    }
    let mut fields = fields.split(';');
    let mut counter = |suffix: &str| fields.next()?.trim().strip_suffix(suffix)?.parse::<u64>().ok();
    let (Some(passed), Some(failed), Some(ignored)) = (counter(" passed"), counter(" failed"), counter(" ignored"))
    else {
        return Ok(());
    };
    if counter(" measured").is_none() || counter(" filtered out").is_none() {
        return Ok(());
    }
    let Some(duration) = fields
        .next()
        .and_then(|field| field.trim().strip_prefix("finished in "))
        .and_then(|duration| duration.strip_suffix('s'))
        .and_then(|duration| duration.parse::<f64>().ok())
    else {
        return Ok(());
    };
    if !duration.is_finite() || duration < 0.0 || fields.next().is_some() {
        return Ok(());
    }
    total.passed = total
        .passed
        .checked_add(passed)
        .context("libtest passed count overflow")?;
    total.failed = total
        .failed
        .checked_add(failed)
        .context("libtest failed count overflow")?;
    total.ignored = total
        .ignored
        .checked_add(ignored)
        .context("libtest ignored count overflow")?;
    Ok(())
}
