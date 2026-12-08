// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Bounded command exchange over a QEMU monitor socket.

#[cfg(unix)]
use std::io::BufRead;
#[cfg(unix)]
use std::io::BufReader;
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::Path;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
#[cfg(unix)]
use anyhow::ensure;
use serde_json::Value;
#[cfg(unix)]
use serde_json::from_slice;
#[cfg(unix)]
use serde_json::json;

/// Sends a QMP operation and validates its response identity and return frame.
///
/// # Parameters
///
/// * `path` — Unix socket path of the QMP endpoint.
/// * `operation` — QMP command to execute after capability negotiation.
///
/// # Returns
///
/// The command's QMP return value.
///
/// # Errors
///
/// Returns an error for socket, framing, identity, or QMP command failures.
#[cfg(unix)]
pub(in super::super) fn qmp(path: &Path, operation: &str) -> Result<Value> {
    let stream = UnixStream::connect(path).context("connect owned QMP socket")?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let greeting = qmp_frame(&mut reader)?;
    ensure!(greeting.get("QMP").is_some(), "missing QMP greeting");
    let mut writer = stream;
    writeln!(writer, "{}", json!({"execute":"qmp_capabilities","id":"capabilities"}))?;
    let _ = qmp_response(&mut reader, "capabilities")?;
    writeln!(writer, "{}", json!({"execute":operation,"id":"command"}))?;
    let Some(response) = qmp_response(&mut reader, "command")? else {
        bail!("missing QMP command response");
    };
    response.get("return").cloned().context("missing QMP return")
}

/// Skips asynchronous events and checks the first response against the request.
///
/// # Parameters
///
/// * `reader` — Buffered monitor stream after sending the request.
/// * `id` — Expected response identifier.
///
/// # Returns
///
/// `Some` with the matching success response, or `None` after 128 event frames.
///
/// # Errors
///
/// Returns an error if a frame is unreadable or reports failure or a wrong ID.
#[cfg(unix)]
fn qmp_response(reader: &mut BufReader<UnixStream>, id: &str) -> Result<Option<Value>> {
    for _ in 0..128 {
        let frame = qmp_frame(reader)?;
        if frame.get("event").is_some() {
            continue;
        }
        ensure!(frame["id"] == id, "QMP response identity mismatch");
        ensure!(frame.get("error").is_none(), "QMP command error: {frame}");
        return Ok(Some(frame));
    }
    Ok(None)
}

/// Reads and parses one bounded newline-delimited QMP frame.
///
/// # Parameters
///
/// * `reader` — Buffered stream positioned at the start of a QMP frame.
///
/// # Returns
///
/// The parsed JSON frame.
///
/// # Errors
///
/// Returns an error for EOF, oversized frames, I/O failure, or invalid JSON.
#[cfg(unix)]
fn qmp_frame(reader: &mut BufReader<UnixStream>) -> Result<Value> {
    let mut bytes = Vec::new();
    let count = reader.take(64 * 1024 + 1).read_until(b'\n', &mut bytes)?;
    ensure!(
        count > 0 && count <= 64 * 1024 && bytes.last() == Some(&b'\n'),
        "missing or oversized QMP frame"
    );
    from_slice(&bytes).context("invalid QMP JSON frame")
}

/// Reports that QMP Unix sockets are unavailable on this platform.
///
/// # Parameters
///
/// * `_path` — Requested socket path, unused on this platform.
/// * `_operation` — Requested QMP operation, unavailable on this platform.
///
/// # Errors
///
/// Always returns an error because Unix QMP sockets are unavailable.
#[cfg(not(unix))]
pub(in super::super) fn qmp(_path: &Path, _operation: &str) -> Result<Value> {
    bail!("QMP Unix sockets require a Linux host")
}
