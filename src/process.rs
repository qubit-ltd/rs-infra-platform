// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Controlled test processes and bounded libtest result scanning.

use std::ffi::OsStr;
use std::fs::File;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::Error;
use anyhow::Result;
#[cfg(any(unix, test))]
use anyhow::ensure;

use self::execution_state::ExecutionState;
use self::internal::TreeStopFailed;
use self::internal::open_logs;
use self::internal::prepare_input;
pub(crate) use self::member_identity::MemberIdentity;
use self::process_not_started::ProcessNotStarted;
pub(crate) use self::process_spec::ProcessSpec;
use self::process_started::ProcessStarted;
use self::results::scan_results;
pub(crate) use self::stop_identity::StopIdentity;
use crate::model::ExecutionResult;

// Tracks cancellation and timeout observations while a child runs.
mod execution_state;
// Prepares files before a child can run user code.
mod internal;
// Stores process identities used by platform cleanup implementations.
mod member_identity;
// Marks setup failures that occurred before a child could execute user code.
mod process_not_started;
mod process_spec;
// Marks setup failures that occur after a child starts.
mod process_started;
// Parses bounded libtest output independently from process lifecycle handling.
mod results;
// Stores serialized ownership identities for retryable cleanup.
mod stop_identity;

#[cfg(any(windows, test))]
#[path = "process_windows.rs"]
mod windows_process;

#[cfg(windows)]
use self::windows_process as controlled;

/// Reports whether an execution error requires retaining files until process
/// termination is proven.
///
/// # Parameters
/// * `error` — execution error whose context chain is inspected.
///
/// # Returns
/// `true` when the error carries an unconfirmed process-tree stop marker.
#[must_use]
#[inline]
pub(crate) fn tree_stop_failed(error: &Error) -> bool {
    error.is::<TreeStopFailed>()
}

/// Returns a serializable identity for retrying an unconfirmed tree stop, when
/// OS proof is available.
///
/// # Parameters
/// * `error` — error chain returned by controlled process execution.
///
/// # Returns
/// `Some` when cleanup retained a retryable identity; otherwise `None`.
#[must_use]
#[inline]
pub(crate) fn stop_identity(error: &Error) -> Option<&StopIdentity> {
    error
        .downcast_ref::<TreeStopFailed>()
        .and_then(|failure| failure.identity.as_ref())
}

/// Retries only an owned OS identity; false means identity or live-state proof
/// is still insufficient.
///
/// # Parameters
/// * `identity` — serialized identity retained from an earlier stop failure.
///
/// # Returns
/// `true` only when termination is proven; `false` when ownership or live state
/// cannot be established.
///
/// # Errors
/// Returns an error when the operating system cannot safely inspect the
/// identity.
#[inline]
pub(crate) fn retry_stop(identity: &StopIdentity) -> Result<bool> {
    controlled::retry_stop(identity)
}

/// Identifies failures before user code could execute, allowing callers to
/// revoke an unsent request.
///
/// # Parameters
/// * `error` — setup or execution error returned by the process runner.
///
/// # Returns
/// `true` when the error chain confirms that user code could not have run.
#[must_use]
#[inline]
pub(crate) fn process_not_started(error: &Error) -> bool {
    error.is::<ProcessNotStarted>()
}

/// Tags setup errors that occur before user code can run.
///
/// # Parameters
/// * `error` — owned setup failure to preserve in the error chain.
///
/// # Returns
/// The same failure with a typed marker identifying it as a pre-spawn error.
#[must_use]
fn before_spawn(error: Error) -> Error {
    let message = error.to_string();
    error.context(ProcessNotStarted::new(message))
}

/// Combines the operation result with mandatory process-tree cleanup.
///
/// # Type Parameters
/// * `T` — value returned by the requested process operation.
///
/// # Parameters
/// * `primary` — result of the requested process operation.
/// * `stopped` — result of stopping and observing the child tree.
/// * `identity` — optional owned identity retained for a later retry.
///
/// # Returns
/// The primary value when the operation and cleanup both succeed.
///
/// # Errors
/// Propagates the operation failure and adds an unconfirmed-stop marker when
/// cleanup fails. If both fail, preserves the operation as the primary cause.
fn finish_after_stop<T>(primary: Result<T>, stopped: Result<()>, identity: Option<StopIdentity>) -> Result<T> {
    match stopped {
        Ok(()) => primary,
        Err(stop) => match primary {
            Ok(_) => Err(stop
                .context(TreeStopFailed { identity })
                .context("stop controlled process tree")),
            Err(primary) => Err(primary
                .context(format!("stop controlled process tree also failed: {stop:#}"))
                .context(TreeStopFailed { identity })),
        },
    }
}

/// Validates a macOS process-list byte count before interpreting its entries.
///
/// # Parameters
/// * `bytes` — byte count reported by the process enumeration API.
/// * `known_absent` — whether an independent check proved the group absent.
///
/// # Returns
/// The number of complete PID entries, which can be zero for a proven absent
/// group.
///
/// # Errors
/// Returns an error when the count cannot safely describe a complete PID list.
#[cfg(any(target_os = "macos", test))]
fn observed_pid_count(bytes: i32, known_absent: bool) -> Result<usize> {
    ensure!(
        bytes > 0 || (bytes == 0 && known_absent),
        "zero or failed PID enumeration cannot prove process group stopped"
    );
    ensure!(
        (bytes as usize).is_multiple_of(std::mem::size_of::<i32>()),
        "incomplete process PID enumeration"
    );
    Ok(bytes as usize / std::mem::size_of::<i32>())
}

/// Observes an already owned Unix group until every task has released its live
/// process resources. Never sends signals; returns an error when state cannot
/// be inspected or the timeout expires.
///
/// # Parameters
/// * `group` — dedicated process group identifier, greater than one.
/// * `timeout` — maximum time to wait for live members to disappear.
///
/// # Errors
/// Returns an error for an invalid group, inspection failure, or expired
/// timeout.
///
/// # Panics
/// Panics if the timeout cannot be represented as a deadline.
#[cfg(unix)]
pub(crate) fn wait_unix_group_stopped(group: i32, timeout: Duration) -> Result<()> {
    ensure!(group > 1, "invalid process group for termination observation");
    controlled::wait_group_stopped(group, timeout)
}

/// Runs argv directly with streaming file output and stops ordinary descendants
/// on every exit. Environment entries override inherited values. The caller
/// owns directories and log retention. Unix process groups do not contain
/// children that deliberately create a new session. Windows associates the
/// entire tree with a Job Object atomically during creation. Returns errors for
/// invalid arguments, log IO, spawn, wait, or process-tree termination
/// failures.
///
/// # Parameters
/// * `spec` — executable, arguments, environment, working directory, timeout,
///   and output paths.
/// * `cancelled` — shared flag observed while waiting for the child.
///
/// # Returns
/// The observed exit code, cancellation/timeout state, result counts, and log
/// paths.
///
/// # Errors
/// Returns setup, spawn, wait, log-reading, or process-tree cleanup failures.
#[inline]
pub(crate) fn run(spec: &ProcessSpec, cancelled: &AtomicBool) -> Result<ExecutionResult> {
    run_inner(spec, cancelled, None, None)
}

/// Runs a trusted VS environment helper through cmd.exe /u /d /s /c with a
/// verbatim script tail. Callers must generate the script themselves; suite
/// arguments must use `run` instead.
///
/// # Parameters
/// * `spec` — process configuration; `argv` supplies the command executable.
/// * `script` — trusted script text passed verbatim to `cmd.exe`.
/// * `cancelled` — shared cancellation flag observed during execution.
///
/// # Returns
/// The exit status, cancellation and timeout state, test counts, and output
/// paths.
///
/// # Errors
/// Returns command setup, spawn, execution, or cleanup failures.
#[cfg(windows)]
#[inline]
pub(crate) fn run_windows_script(
    spec: &ProcessSpec,
    script: &OsStr,
    cancelled: &AtomicBool,
) -> Result<ExecutionResult> {
    run_inner(spec, cancelled, None, Some(script))
}

/// Provides finite stdin bytes using a temporary file, so an unread pipe cannot
/// block cancellation. The temporary file is owned by this call and removed
/// automatically; errors include temporary IO.
///
/// # Parameters
/// * `spec` — process configuration and output paths.
/// * `cancelled` — shared cancellation flag observed during execution.
/// * `input` — exact bytes supplied on standard input.
///
/// # Returns
/// The observed execution result and output log paths.
///
/// # Errors
/// Returns temporary-file, setup, spawn, execution, or cleanup failures.
pub(crate) fn run_with_input(spec: &ProcessSpec, cancelled: &AtomicBool, input: &[u8]) -> Result<ExecutionResult> {
    let stdin = prepare_input(&spec.stdout, input).map_err(before_spawn)?;
    run_inner(spec, cancelled, Some(stdin), None)
}

/// Performs shared process setup and execution for the public crate-internal
/// entry points.
///
/// Opens the logs before checking the initial cancellation flag. After a
/// successful spawn, it stops the process tree and reaps the child before
/// opening the stdout log for result scanning.
///
/// # Parameters
/// * `spec` — process configuration and output destinations.
/// * `cancelled` — shared cancellation flag.
/// * `stdin` — optional owned input file already positioned at its beginning.
/// * `raw_tail` — optional Windows command script passed verbatim.
///
/// # Returns
/// The exit code, execution state, parsed test counts, and output file paths.
///
/// # Errors
/// Returns setup, spawn, wait, log-reading, or process-tree cleanup failures.
fn run_inner(
    spec: &ProcessSpec,
    cancelled: &AtomicBool,
    stdin: Option<File>,
    raw_tail: Option<&OsStr>,
) -> Result<ExecutionResult> {
    let (stdout, stderr) = open_logs(spec).map_err(before_spawn)?;
    let mut result = ExecutionResult {
        exit_code: None,
        timed_out: false,
        cancelled: cancelled.load(Ordering::Relaxed),
        tests_passed: 0,
        tests_failed: 0,
        tests_ignored: 0,
        stdout: spec.stdout.clone(),
        stderr: spec.stderr.clone(),
    };
    if result.cancelled {
        return Ok(result);
    }
    let mut process = controlled::Process::spawn_spec(spec, stdin, stdout, stderr, raw_tail)
        .map_err(|error| {
            if error.is::<ProcessStarted>() || tree_stop_failed(&error) {
                error
            } else {
                before_spawn(error)
            }
        })
        .context("spawn controlled process")?;
    let state = drive_process(&mut process, cancelled, spec.timeout)?;
    result.cancelled = state.cancelled;
    result.timed_out = state.timed_out;
    let status = process.wait().context("reap controlled process")?;
    result.exit_code = status.code();
    let counts = scan_results(File::open(&spec.stdout).context("open stdout for test results")?)?;
    result.tests_passed = counts.passed;
    result.tests_failed = counts.failed;
    result.tests_ignored = counts.ignored;
    Ok(result)
}

/// Polls a child until exit, cancellation, or timeout, then stops its tree.
///
/// # Parameters
/// * `process` — controlled child whose exit and process tree are observed.
/// * `cancelled` — shared cancellation flag checked between polls.
/// * `timeout` — maximum duration to wait for child exit.
///
/// # Returns
/// The observed cancellation and timeout state.
///
/// # Errors
/// Returns polling or process-tree termination failures.
fn drive_process(
    process: &mut controlled::Process,
    cancelled: &AtomicBool,
    timeout: Duration,
) -> Result<ExecutionState> {
    let primary = observe_process(process, cancelled, timeout);
    // Even successful parents may leave children running and holding log or
    // target files.
    let identity = process.stop_identity();
    finish_after_stop(primary, process.stop_tree(), identity)
}

/// Polls the child and records the cancellation or timeout condition that ends
/// observation.
///
/// # Parameters
/// * `process` — controlled child whose exit state is polled.
/// * `cancelled` — shared cancellation flag checked between polls.
/// * `timeout` — maximum duration to wait for child exit.
///
/// # Returns
/// The observed cancellation and timeout state.
///
/// # Errors
/// Returns an error when polling the child fails.
fn observe_process(
    process: &mut controlled::Process,
    cancelled: &AtomicBool,
    timeout: Duration,
) -> Result<ExecutionState> {
    let mut result = ExecutionState::default();
    let start = Instant::now();
    loop {
        if cancelled.load(Ordering::Relaxed) {
            result.cancelled = true;
            break;
        }
        if process.poll_exit().context("poll controlled process")? {
            break;
        }
        if start.elapsed() >= timeout {
            result.timed_out = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(result)
}

#[cfg(unix)]
mod controlled {
    // Stores reuse-resistant process observations returned by platform queries.
    mod member_state;
    mod process;

    use std::io;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    use std::path::Path;
    use std::ptr::null_mut;
    use std::thread;
    use std::time::Duration;
    use std::time::Instant;

    use anyhow::Context;
    use anyhow::Result;
    #[cfg(not(target_os = "macos"))]
    use anyhow::bail;
    use anyhow::ensure;
    use libc::_exit;
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", test))]
    use libc::ESRCH;
    #[cfg(target_os = "macos")]
    use libc::PROC_PIDTBSDINFO;
    use libc::SIG_SETMASK;
    use libc::SIGKILL;
    #[cfg(target_os = "linux")]
    use libc::SYS_close_range;
    #[cfg(target_os = "macos")]
    use libc::SZOMB;
    use libc::close;
    use libc::fork;
    #[cfg(target_os = "macos")]
    use libc::gethostuuid;
    use libc::kill;
    use libc::pid_t;
    use libc::pipe;
    #[cfg(target_os = "macos")]
    use libc::proc_bsdinfo;
    #[cfg(target_os = "macos")]
    use libc::proc_listpids;
    #[cfg(target_os = "macos")]
    use libc::proc_pidinfo;
    use libc::read;
    use libc::setsid;
    use libc::sigfillset;
    use libc::sigprocmask;
    use libc::sigset_t;
    #[cfg(target_os = "linux")]
    use libc::syscall;
    #[cfg(target_os = "macos")]
    use libc::sysctlbyname;
    #[cfg(target_os = "macos")]
    use libc::timespec;
    use libc::waitpid;
    use libc::write;

    use self::member_state::MemberState;
    pub(super) use self::process::Process;
    use super::MemberIdentity;
    use super::StopIdentity;

    /// Retries observation only when the retained identity belongs to this
    /// host.
    ///
    /// # Parameters
    /// * `identity` — serialized process identity retained after a stop
    ///   failure.
    ///
    /// # Returns
    /// `true` only when termination is proven; otherwise `false`.
    ///
    /// # Errors
    /// Returns an error when the host or process state cannot be inspected.
    pub(super) fn retry_stop(identity: &StopIdentity) -> Result<bool> {
        let StopIdentity::Unix {
            host,
            boot,
            group,
            leader,
            anchor,
        } = identity
        else {
            return Ok(false);
        };
        if *host != host_identity()? {
            return Ok(false);
        }
        if *boot != boot_identity()? {
            return Ok(true);
        }
        if *group <= 1 || leader.pid != *group || anchor.pid <= 1 || anchor.pid == *group {
            return Ok(false);
        }
        if !group_has_live_members(*group)? {
            return Ok(true);
        }
        // Recovery does not own a continuous anchor lifetime: observation never
        // authorizes a later numeric killpg after the original watcher could
        // have reaped that anchor.
        Ok(false)
    }

    /// Treats missing processes and ESRCH as proof that a process disappeared.
    ///
    /// # Parameters
    /// * `error` — operating-system error returned while inspecting a process.
    ///
    /// # Returns
    /// `true` for a missing process; otherwise `false`.
    #[cfg(any(target_os = "linux", target_os = "android", test))]
    #[must_use]
    #[inline]
    fn process_disappeared(error: &io::Error) -> bool {
        error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(ESRCH)
    }

    /// Detects live sibling threads hidden behind a zombie group leader.
    ///
    /// # Parameters
    /// * `fields` — whitespace fields following the command name in `/proc`
    ///   stat.
    ///
    /// # Returns
    /// Whether a zombie leader still reports sibling threads.
    ///
    /// # Errors
    /// Returns an error when the stat record omits or malforms its thread
    /// count.
    #[cfg(any(target_os = "linux", target_os = "android", test))]
    fn zombie_leader_has_threads(fields: &[&str]) -> Result<bool> {
        if !matches!(fields.first(), Some(&"Z" | &"X" | &"x")) {
            return Ok(false);
        }
        let threads: u32 = fields.get(17).context("missing process thread count")?.parse()?;
        // Linux can hide /proc/PID/task once the main thread exits even while
        // siblings live.
        Ok(threads > 1)
    }

    /// Reads a process start token and group from its procfs stat record.
    ///
    /// # Parameters
    /// * `pid` — process identifier queried in procfs.
    ///
    /// # Returns
    /// The process identity, or `None` if the process disappeared.
    ///
    /// # Errors
    /// Returns an error when procfs data is inaccessible or malformed.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn member_state(pid: i32) -> Result<Option<MemberState>> {
        let stat = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat,
            Err(error) if process_disappeared(&error) => return Ok(None),
            Err(error) => return Err(error).context("read recorded process identity"),
        };
        let (_, fields) = stat.rsplit_once(')').context("malformed recorded process stat")?;
        let fields: Vec<_> = fields.split_whitespace().collect();
        let group = fields.get(2).context("missing recorded process group")?.parse()?;
        let start = fields
            .get(19)
            .context("missing recorded process start time")?
            .to_string();
        Ok(Some(MemberState { start, group }))
    }

    /// Reads a process start token and group from the macOS process table.
    ///
    /// # Parameters
    /// * `pid` — process identifier queried through the process table.
    ///
    /// # Returns
    /// The process identity, or `None` if the process disappeared.
    ///
    /// # Errors
    /// Returns an error when the process table call fails or returns incomplete
    /// data.
    #[cfg(target_os = "macos")]
    fn member_state(pid: i32) -> Result<Option<MemberState>> {
        let info = macos_process_info(
            pid,
            "read recorded macOS process identity",
            "incomplete recorded macOS process identity",
        )?;
        Ok(info.map(|info| MemberState {
            start: format!("{}:{}", info.pbi_start_tvsec, info.pbi_start_tvusec),
            group: info.pbi_pgid as i32,
        }))
    }

    /// Reads the machine identifier used to bind a retry identity to this host.
    ///
    /// The Linux and Android machine ID is stable across reboots and is paired
    /// with `boot_identity` so a saved process identity cannot be reused
    /// after reboot.
    ///
    /// # Returns
    /// The machine ID with surrounding whitespace removed.
    ///
    /// # Errors
    /// Returns an error when the machine ID file cannot be read.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn host_identity() -> Result<String> {
        Ok(std::fs::read_to_string("/etc/machine-id")
            .context("read process owner machine identity")?
            .trim()
            .to_owned())
    }

    /// Reads the boot identifier used to reject identities from an earlier
    /// boot.
    ///
    /// Linux and Android expose this identifier through procfs; it is paired
    /// with the machine ID when validating a saved process identity.
    ///
    /// # Returns
    /// The current boot ID with surrounding whitespace removed.
    ///
    /// # Errors
    /// Returns an error when procfs cannot provide the boot identifier.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn boot_identity() -> Result<String> {
        Ok(std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .context("read process owner boot identity")?
            .trim()
            .to_owned())
    }

    /// Reads the host UUID used to bind a retry identity to this machine.
    ///
    /// macOS supplies the UUID through `gethostuuid`; the bounded system call
    /// avoids waiting indefinitely for host identity lookup.
    ///
    /// # Returns
    /// The host UUID encoded as lowercase hexadecimal without separators.
    ///
    /// # Errors
    /// Returns an error when the system call cannot retrieve the host UUID.
    #[cfg(target_os = "macos")]
    fn host_identity() -> Result<String> {
        let mut uuid = [0_u8; 16];
        let timeout = timespec { tv_sec: 1, tv_nsec: 0 };
        if unsafe { gethostuuid(uuid.as_mut_ptr(), &timeout) } != 0 {
            return Err(io::Error::last_os_error()).context("read macOS process owner UUID");
        }
        Ok(uuid.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    /// Reads the boot session UUID used to reject stale retry identities.
    ///
    /// macOS exposes the current boot session through `kern.bootsessionuuid`.
    /// This value prevents a saved process identity from crossing reboots.
    ///
    /// # Returns
    /// The current boot session UUID with trailing NUL bytes removed.
    ///
    /// # Errors
    /// Returns an error when sysctl fails or the returned bytes are not UTF-8.
    #[cfg(target_os = "macos")]
    fn boot_identity() -> Result<String> {
        let mut bytes = [0_u8; 128];
        let mut size = bytes.len();
        if unsafe {
            sysctlbyname(
                c"kern.bootsessionuuid".as_ptr(),
                bytes.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } != 0
        {
            return Err(io::Error::last_os_error()).context("read macOS process owner boot UUID");
        }
        Ok(std::str::from_utf8(&bytes[..size])?.trim_end_matches('\0').to_owned())
    }

    /// Reports that process identity inspection is unsupported on this Unix.
    ///
    /// # Parameters
    /// * `_pid` — process identifier, unused because this platform has no
    ///   inspector.
    ///
    /// # Returns
    /// No identity is returned on this unsupported platform.
    ///
    /// # Errors
    /// Always returns an unsupported-platform error.
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
    fn member_state(_pid: i32) -> Result<Option<MemberState>> {
        bail!("process identity unsupported on this Unix")
    }
    /// Reports that machine identity inspection is unsupported on this Unix.
    ///
    /// Platforms other than Linux, Android, and macOS have no implemented
    /// stable host identifier for validating retry ownership.
    ///
    /// # Returns
    /// No identity is returned because inspection is unsupported.
    ///
    /// # Errors
    /// Always returns an unsupported-platform error.
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
    fn host_identity() -> Result<String> {
        bail!("machine identity unsupported on this Unix")
    }
    /// Reports that boot identity inspection is unsupported on this Unix.
    ///
    /// Platforms other than Linux, Android, and macOS have no implemented
    /// boot identifier for rejecting stale retry ownership.
    ///
    /// # Returns
    /// No identity is returned because inspection is unsupported.
    ///
    /// # Errors
    /// Always returns an unsupported-platform error.
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
    fn boot_identity() -> Result<String> {
        bail!("boot identity unsupported on this Unix")
    }

    /// Captures both group leader and watchdog anchor identities for safe
    /// retries.
    ///
    /// # Parameters
    /// * `group` — dedicated process group and leader identifier.
    /// * `anchor` — watchdog anchor process identifier.
    ///
    /// # Returns
    /// The host-bound identity used to validate later stop retries.
    ///
    /// # Errors
    /// Returns an error when either process identity cannot be captured or
    /// validated.
    fn recorded_identity(group: i32, anchor: i32) -> Result<StopIdentity> {
        let leader = member_state(group)?.context("process leader identity disappeared")?;
        let member = member_state(anchor)?.context("process anchor identity disappeared")?;
        ensure!(
            member.group == group && leader.group == group,
            "process group identity changed during startup"
        );
        let host = host_identity()?;
        let boot = boot_identity()?;
        ensure!(!host.is_empty() && !boot.is_empty(), "empty process owner identity");
        Ok(StopIdentity::Unix {
            host,
            boot,
            group,
            leader: MemberIdentity {
                pid: group,
                start: leader.start,
            },
            anchor: MemberIdentity {
                pid: anchor,
                start: member.start,
            },
        })
    }

    /// Waits until inspection proves that a process group has no live members.
    ///
    /// # Parameters
    /// * `group` — process group identifier inspected for live members.
    /// * `timeout` — maximum duration to wait for all members to disappear.
    ///
    /// # Errors
    /// Returns an error if inspection fails or live members remain past the
    /// timeout.
    ///
    /// # Panics
    /// Panics if adding the timeout to the current instant overflows.
    pub(super) fn wait_group_stopped(group: pid_t, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if !group_has_live_members(group)? {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "live process group {group} still holds resources; termination pending"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Scans procfs for live processes and threads that still belong to a
    /// group.
    ///
    /// # Parameters
    /// * `group` — process group identifier being inspected.
    ///
    /// # Returns
    /// Whether a non-zombie process or thread remains in the group.
    ///
    /// # Errors
    /// Returns an error when process or thread state cannot be inspected.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn group_has_live_members(group: pid_t) -> Result<bool> {
        for entry in std::fs::read_dir("/proc").context("enumerate processes before cleanup")? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().parse::<u32>().is_err() {
                continue;
            }
            let stat = match std::fs::read_to_string(entry.path().join("stat")) {
                Ok(stat) => stat,
                Err(error) if process_disappeared(&error) => continue,
                Err(error) => return Err(error).context("inspect process group before cleanup"),
            };
            let Some((_, fields)) = stat.rsplit_once(')') else {
                bail!("malformed process stat");
            };
            let fields: Vec<_> = fields.split_whitespace().collect();
            if fields.get(2).and_then(|field| field.parse::<i32>().ok()) != Some(group) {
                continue;
            }
            if zombie_leader_has_threads(&fields)? {
                return Ok(true);
            }
            if process_has_live_threads(&entry.path())? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Checks whether any thread still holds resources in a group member.
    ///
    /// # Parameters
    /// * `process` — procfs directory of the group member being inspected.
    ///
    /// # Returns
    /// Whether a thread is live, including siblings of a zombie main thread.
    /// Returns false if the process disappears before enumeration.
    ///
    /// # Errors
    /// Returns an error if procfs cannot enumerate or inspect the threads.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn process_has_live_threads(process: &Path) -> Result<bool> {
        let tasks = match std::fs::read_dir(process.join("task")) {
            Ok(tasks) => tasks,
            Err(error) if process_disappeared(&error) => return Ok(false),
            Err(error) => return Err(error).context("enumerate process threads before cleanup"),
        };
        for task in tasks {
            let stat = match std::fs::read_to_string(task?.path().join("stat")) {
                Ok(stat) => stat,
                Err(error) if process_disappeared(&error) => continue,
                Err(error) => return Err(error).context("inspect process thread before cleanup"),
            };
            let state = stat
                .rsplit_once(')')
                .and_then(|(_, fields)| fields.split_whitespace().next());
            if !matches!(state, Some("Z" | "X" | "x")) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Uses the process table to find non-zombie members of a process group.
    ///
    /// # Parameters
    /// * `group` — process group identifier being inspected.
    ///
    /// # Returns
    /// Whether a non-zombie process remains in the group.
    ///
    /// # Errors
    /// Returns an error when the process table cannot be inspected safely.
    #[cfg(target_os = "macos")]
    fn group_has_live_members(group: pid_t) -> Result<bool> {
        const PROC_PGRP_ONLY: u32 = 2;
        let mut capacity = 128;
        loop {
            let mut pids = vec![0_i32; capacity];
            let bytes = (pids.len() * std::mem::size_of::<i32>()) as i32;
            // SAFETY: the output buffer is properly aligned and sized for the
            // requested PID list.
            let used = unsafe { proc_listpids(PROC_PGRP_ONLY, group as u32, pids.as_mut_ptr().cast(), bytes) };
            let known_absent =
                used == 0 && unsafe { kill(-group, 0) } < 0 && io::Error::last_os_error().raw_os_error() == Some(ESRCH);
            let count = super::observed_pid_count(used, known_absent)?;
            if used >= bytes {
                capacity *= 2;
                ensure!(capacity <= 1_048_576, "process group exceeds inspection limit");
                continue;
            }
            pids.truncate(count);
            for pid in pids.into_iter().filter(|pid| *pid > 0) {
                if is_live_group_member(pid, group)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
    }

    /// Checks that an enumerated macOS PID still names a live member of the
    /// group.
    ///
    /// # Parameters
    /// * `pid` — positive process identifier from the process table.
    /// * `group` — group the process must still belong to.
    ///
    /// # Returns
    /// Whether the member still exists in the group and is not a zombie.
    ///
    /// # Errors
    /// Returns an error when process inspection fails or yields an incomplete
    /// record.
    #[cfg(target_os = "macos")]
    #[inline]
    fn is_live_group_member(pid: pid_t, group: pid_t) -> Result<bool> {
        let info = macos_process_info(
            pid,
            "inspect process before cleanup",
            "incomplete process state before cleanup",
        )?;
        Ok(info.is_some_and(|info| info.pbi_pgid == group as u32 && info.pbi_status != SZOMB))
    }

    /// Reads one complete BSD process-table record for identity or liveness
    /// checks.
    ///
    /// # Parameters
    /// * `pid` — process identifier queried through the process table.
    /// * `read_error` — context attached to a failed OS lookup.
    /// * `incomplete_error` — diagnostic for a record with the wrong byte
    ///   count.
    ///
    /// # Returns
    /// `Some` for a complete record and `None` when the process disappeared.
    ///
    /// # Errors
    /// Returns an error for other lookup failures or an incomplete record.
    #[cfg(target_os = "macos")]
    fn macos_process_info(
        pid: pid_t,
        read_error: &'static str,
        incomplete_error: &'static str,
    ) -> Result<Option<proc_bsdinfo>> {
        // SAFETY: the record's integer fields and arrays permit zero
        // initialization.
        let mut info: proc_bsdinfo = unsafe { std::mem::zeroed() };
        let expected = std::mem::size_of::<proc_bsdinfo>() as i32;
        // SAFETY: info is a correctly sized initialized output structure.
        let used = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut proc_bsdinfo).cast(),
                expected,
            )
        };
        if used == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ESRCH) {
                return Ok(None);
            }
            return Err(error).context(read_error);
        }
        ensure!(used == expected, incomplete_error);
        Ok(Some(info))
    }

    /// Reports that process-group state inspection is unsupported on this Unix.
    ///
    /// # Parameters
    /// * `_group` — process group identifier, unused on this platform.
    ///
    /// # Returns
    /// No process state is returned on this unsupported platform.
    ///
    /// # Errors
    /// Always returns an unsupported-platform error.
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
    fn group_has_live_members(_group: pid_t) -> Result<bool> {
        bail!("process group termination inspection unsupported on this Unix")
    }

    /// Holds the group's identity and stops its members when the controller
    /// closes the lifetime channel. Runs after fork using only libc and stack
    /// data.
    ///
    /// # Parameters
    /// * `monitor` — lifetime channel monitored by the watchdog.
    /// * `ready` — response channel shared with the process coordinator.
    /// * `group` — dedicated process group to terminate on controller loss.
    /// * `descriptor_limit` — upper bound used to close inherited descriptors.
    ///
    /// # Returns
    /// Never returns to the caller; terminates the watchdog process with
    /// `_exit`.
    ///
    /// # Safety
    /// Must run only in the post-fork child. Its operations must remain limited
    /// to async-signal-safe libc calls and initialized stack data.
    unsafe fn watchdog(monitor: i32, ready: i32, group: pid_t, descriptor_limit: i32) -> ! {
        // SAFETY: all pointers refer to initialized stack data; every operation
        // below is async-signal-safe. No Rust IO, allocation, destructors,
        // locks, or unwinding occur.
        unsafe {
            let mut signals: sigset_t = std::mem::zeroed();
            sigfillset(&mut signals);
            sigprocmask(SIG_SETMASK, &signals, null_mut());
            // The anchor reserves the target PGID even if init reaps the leader
            // after controller death.
            let mut anchor_lifetime = [0_i32; 2];
            if pipe(anchor_lifetime.as_mut_ptr()) != 0 {
                _exit(125);
            }
            let anchor = fork();
            if anchor < 0 {
                _exit(125);
            }
            if anchor == 0 {
                close_inherited_descriptors(anchor_lifetime[0], -1, -1, descriptor_limit);
                let mut byte = 0_u8;
                while read(anchor_lifetime[0], (&mut byte as *mut u8).cast(), 1) > 0 {}
                kill(-group, SIGKILL);
                _exit(0);
            }
            if setsid() < 0 {
                let failure = 0_u8;
                write(ready, (&failure as *const u8).cast(), 1);
                _exit(125);
            }
            close_inherited_descriptors(monitor, ready, anchor_lifetime[1], descriptor_limit);
            let success = 1_u8;
            if write(ready, (&success as *const u8).cast(), 1) != 1 {
                kill(-group, SIGKILL);
                _exit(125);
            }
            if write(ready, (&anchor as *const pid_t).cast(), std::mem::size_of::<pid_t>()) != 4 {
                kill(-group, SIGKILL);
                _exit(125);
            }
            let mut byte = 0_u8;
            while read(monitor, (&mut byte as *mut u8).cast(), 1) > 0 {}
            let response = if kill(-group, SIGKILL) == 0 { 1_u8 } else { 2_u8 };
            // No later killpg is permitted after releasing the anchor's group
            // identity.
            let mut status = 0;
            waitpid(anchor, &mut status, 0);
            write(ready, (&response as *const u8).cast(), 1);
            _exit(0);
        }
    }

    /// Closes inherited descriptors other than the watchdog's required
    /// channels.
    ///
    /// # Parameters
    /// * `monitor` — watchdog lifetime channel preserved across descriptor
    ///   cleanup.
    /// * `ready` — startup and completion response channel preserved for the
    ///   controller.
    /// * `anchor` — anchor lifetime channel preserved for the watchdog.
    /// * `descriptor_limit` — exclusive upper bound for fallback descriptor
    ///   closing.
    ///
    /// # Safety
    /// Must be called in the post-fork child before the retained channels are
    /// used. No Rust-managed handles may be used after their descriptors
    /// are closed.
    unsafe fn close_inherited_descriptors(monitor: i32, ready: i32, anchor: i32, descriptor_limit: i32) {
        // SAFETY: preserve the supplied watchdog channels. Other inherited
        // descriptors, including stdout/stderr and the Rust exec handshake
        // writer, are unused in this post-fork child.
        unsafe {
            #[cfg(target_os = "linux")]
            {
                let mut start = 0_u32;
                let mut success = true;
                loop {
                    let mut next = u32::MAX;
                    for kept in [monitor, ready, anchor] {
                        if kept >= 0 && kept as u32 >= start {
                            next = next.min(kept as u32);
                        }
                    }
                    if next > start && syscall(SYS_close_range, start, next - 1, 0_u32) != 0 {
                        success = false;
                    }
                    if next == u32::MAX {
                        if syscall(SYS_close_range, u32::MAX, u32::MAX, 0_u32) != 0 {
                            success = false;
                        }
                        break;
                    }
                    start = next + 1;
                }
                if success {
                    return;
                }
            }
            for descriptor in 0..descriptor_limit {
                if descriptor != monitor && descriptor != ready && descriptor != anchor {
                    close(descriptor);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    #[cfg(unix)]
    use std::process::Command;
    #[cfg(unix)]
    use std::thread;
    #[cfg(unix)]
    use std::time::Duration;
    #[cfg(unix)]
    use std::time::Instant;

    use anyhow::anyhow;
    #[cfg(unix)]
    use libc::P_PID;
    #[cfg(unix)]
    use libc::WEXITED;
    #[cfg(unix)]
    use libc::WNOHANG;
    #[cfg(unix)]
    use libc::WNOWAIT;
    #[cfg(unix)]
    use libc::id_t;
    #[cfg(unix)]
    use libc::pid_t;
    #[cfg(unix)]
    use libc::siginfo_t;
    #[cfg(unix)]
    use libc::waitid;
    #[cfg(unix)]
    use serde_json::from_slice;
    use serde_json::to_value;
    #[cfg(unix)]
    use serde_json::to_vec;
    use tempfile::tempdir;

    use super::scan_results;
    use crate::tests::executor_tests::assert_process_guard;
    use crate::tests::executor_tests::failing_execution_backend;
    use crate::tests::executor_tests::run_isolated_executor_fixture;
    #[cfg(unix)]
    use crate::tests::process_tests::spec;

    #[test]
    fn test_stop_error_retains_identity_through_outer_context() {
        let identity = super::StopIdentity::Windows {
            host: "fixture-host".into(),
            job: "fixture-job".into(),
        };
        let error = anyhow!("termination pending")
            .context(super::TreeStopFailed {
                identity: Some(identity),
            })
            .context("outer backend context");
        assert!(super::tree_stop_failed(&error));
        let identity = super::stop_identity(&error).expect("typed stop identity survives contexts");
        let encoded = to_value(identity).expect("serialize retained identity");
        assert_eq!(encoded["job"], "fixture-job");
        assert!(!super::tree_stop_failed(&anyhow!("unrelated execution error")));
    }

    #[test]
    fn test_executor_keeps_artifacts_when_process_stop_is_unconfirmed() {
        run_isolated_executor_fixture("process::tests::test_unconfirmed_stop_fixture");
    }

    #[test]
    #[ignore = "executed with isolated machine settings by the process guard test"]
    fn test_unconfirmed_stop_fixture() {
        fn identity() -> super::StopIdentity {
            super::StopIdentity::Windows {
                host: "fixture-host".into(),
                job: "fixture-job".into(),
            }
        }

        assert_process_guard(
            "known-process",
            |platform, _, _| {
                let error = anyhow!("fixture could not confirm termination").context(super::TreeStopFailed {
                    identity: Some(identity()),
                });
                Ok(failing_execution_backend(platform, error))
            },
            Some(identity()),
        );
        assert_process_guard(
            "unknown-process",
            |platform, _, _| {
                let error =
                    anyhow!("fixture could not identify tree").context(super::TreeStopFailed { identity: None });
                Ok(failing_execution_backend(platform, error))
            },
            None,
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_exit_observation_keeps_group_leader_waitable() {
        let (_directory, spec) = spec("zero");
        let mut command = Command::new(&spec.argv[0]);
        command
            .args(&spec.argv[1..])
            .envs(&spec.env)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let mut process = super::controlled::Process::spawn(&mut command).expect("spawn pinned leader");
        let deadline = Instant::now() + Duration::from_secs(2);
        while !process.poll_exit().expect("observe exit") && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let mut info: siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: inspect our own child without reaping it, preserving its PID
        // and PGID identity.
        let observed = unsafe {
            waitid(
                P_PID,
                process.child.id() as id_t,
                &mut info,
                WEXITED | WNOWAIT | WNOHANG,
            )
        };
        assert_eq!(observed, 0, "polling must leave the leader available for final wait");
        assert_eq!(unsafe { info.si_pid() }, process.child.id() as pid_t);
    }

    #[cfg(unix)]
    #[test]
    fn test_stop_identity_survives_serialization_and_retries_owned_group() {
        let (_directory, spec) = spec("stream");
        let mut command = Command::new(&spec.argv[0]);
        command
            .args(&spec.argv[1..])
            .envs(&spec.env)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let mut process = super::controlled::Process::spawn(&mut command).expect("spawn recoverable group");
        let identity = process
            .stop_identity()
            .expect("capture leader and anchor startup identity");
        let encoded = to_vec(&identity).expect("serialize stop identity");
        let identity = from_slice(&encoded).expect("deserialize stop identity");
        assert!(!super::retry_stop(&identity).expect("observe owned live group without killing"));
        assert!(!process.poll_exit().expect("observation must not kill the owned group"));
        process.stop_tree().expect("confirm owned group stopped");
        process.wait().expect("reap owned group leader");
        assert!(super::retry_stop(&identity).expect("already stopped group is idempotent"));
    }

    #[test]
    fn test_parser_rejects_incomplete_summaries() {
        let directory = tempdir().expect("create parser test directory");
        let log = directory.path().join("log");
        fs::write(
            &log,
            b"test result: ok. 9 passed; 0 failed; 0 ignored; compiler output\n",
        )
        .expect("write malformed log");
        let counts = scan_results(fs::File::open(log).expect("open malformed log")).expect("scan malformed log");
        assert_eq!(counts.passed, 0);
    }

    #[test]
    fn test_parser_skips_oversized_and_non_utf8_lines() {
        let directory = tempdir().expect("create parser test directory");
        let log = directory.path().join("log");
        let mut contents = vec![b'x'; 128 * 1024];
        contents.extend_from_slice(b"\n\xff\ncompiler test result: ok. 99 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n");
        contents.extend_from_slice(
            b"test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s",
        );
        fs::write(&log, contents).expect("write unstructured log");
        let counts = scan_results(fs::File::open(log).expect("open unstructured log")).expect("scan bounded lines");
        assert_eq!((counts.passed, counts.failed, counts.ignored), (2, 0, 1));
    }

    #[test]
    fn test_zero_pid_list_requires_independent_absence_proof() {
        assert!(
            super::observed_pid_count(0, false).is_err(),
            "zero can mean a failed macOS system call"
        );
        assert_eq!(
            super::observed_pid_count(0, true).expect("independently absent group"),
            0
        );
    }
}
