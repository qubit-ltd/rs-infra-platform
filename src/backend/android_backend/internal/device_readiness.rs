// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Startup probes for the selected Android device.

use std::process::Child;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;

use super::android_config::AndroidConfig;
use super::child_exited;
use crate::android_runner::RunnerContext;
use crate::android_runner::adb;
use crate::android_runner::adb_expected;
use crate::executor::cancelled;

/// Polls the Android boot property and then checks that the remote shell
/// responds.
///
/// # Parameters
///
/// * `runner` — selected Android device and ADB connection.
/// * `emulator` — owned process to observe without reaping, if present.
/// * `timeout_seconds` — deadline checked after each unsuccessful probe.
///
/// # Errors
///
/// Returns an error on cancellation, child observation failure, early child
/// exit, or a boot or shell readiness timeout.
pub(super) fn wait_for_boot(runner: &RunnerContext, emulator: Option<&Child>, timeout_seconds: u64) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(timeout_seconds);
    loop {
        ensure!(!cancelled().load(Ordering::Relaxed), "Android startup cancelled");
        if let Some(emulator) = emulator {
            ensure!(
                !child_exited(emulator)?,
                "Android Emulator exited before boot completion"
            );
        }
        let boot = adb(
            runner,
            &["shell".into(), "-T".into(), "getprop sys.boot_completed".into()],
            Duration::from_secs(3),
        );
        let ready = boot.is_ok_and(|bytes| String::from_utf8_lossy(&bytes).trim() == "1")
            && adb(
                runner,
                &["shell".into(), "-T".into(), "printf rs-infra-shell-ready".into()],
                Duration::from_secs(3),
            )
            .is_ok_and(|bytes| bytes == b"rs-infra-shell-ready");
        if ready {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "Android boot/shell readiness timeout");
        thread::sleep(Duration::from_millis(100));
    }
}

/// Waits for the registered device to accept shell commands during recovery.
///
/// # Parameters
///
/// * `runner` — saved ADB connection for the registered device.
/// * `timeout_seconds` — deadline checked after each unsuccessful probe.
///
/// # Errors
///
/// Returns an error if the shell probe does not succeed before the reconnect
/// deadline.
pub(super) fn wait_for_reconnect(runner: &RunnerContext, timeout_seconds: u64) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(timeout_seconds);
    loop {
        if adb(
            runner,
            &["shell".into(), "-T".into(), "printf rs-infra-shell-ready".into()],
            Duration::from_secs(3),
        )
        .is_ok_and(|value| value == b"rs-infra-shell-ready")
        {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "registered Android device reconnect timeout");
        thread::sleep(Duration::from_millis(100));
    }
}

/// Queries the selected device for its primary CPU ABI and platform API level.
///
/// # Parameters
///
/// * `runner` — selected Android device and ADB connection.
///
/// # Returns
///
/// The trimmed primary CPU ABI and parsed numeric API level, in that order.
///
/// # Errors
///
/// Returns an error if a property query fails, its output is invalid UTF-8, or
/// the API level cannot be parsed.
fn read_device_abi_and_api(runner: &RunnerContext) -> Result<(String, u32)> {
    let properties = |name: &str| -> Result<String> {
        Ok(String::from_utf8(adb(
            runner,
            &["shell".into(), "-T".into(), format!("getprop {name}")],
            Duration::from_secs(5),
        )?)?
        .trim()
        .to_owned())
    };
    let device_abi = properties("ro.product.cpu.abi")?;
    let device_api = properties("ro.build.version.sdk")?
        .parse()
        .context("invalid device API")?;
    Ok((device_abi, device_api))
}

/// Verifies the booted device's ABI, API level, and ADB shell exit reporting.
///
/// # Parameters
///
/// * `runner` — selected device and ADB connection.
/// * `settings` — compilation ABI and minimum API required by the session.
///
/// # Returns
///
/// The observed device ABI and API level.
///
/// # Errors
///
/// Returns an error if a probe fails or the device lacks a required capability.
pub(super) fn verify_device(runner: &RunnerContext, settings: &AndroidConfig) -> Result<(String, u32)> {
    let (device_abi, device_api) = read_device_abi_and_api(runner)?;
    ensure!(
        device_abi == settings.abi,
        "Android device ABI {device_abi} does not match {}",
        settings.abi
    );
    ensure!(
        device_api >= settings.api,
        "Android device API {device_api} is below compilation API {}",
        settings.api
    );
    let features = adb(runner, &["features".into()], Duration::from_secs(5))?;
    ensure!(
        String::from_utf8_lossy(&features)
            .split([',', '\n', '\r'])
            .any(|feature| feature == "shell_v2"),
        "Android adb shell_v2 required"
    );
    adb_expected(
        runner,
        &["shell".into(), "-T".into(), "exit 9".into()],
        Duration::from_secs(5),
        9,
    )?;
    Ok((device_abi, device_api))
}
