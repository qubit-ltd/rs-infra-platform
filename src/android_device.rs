// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Standalone, dependency-free Android process supervisor, embedded by the
//! host.

use std::env;
use std::ffi::c_void;
use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::Read;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

unsafe extern "C" {
    /// Acquires or releases a nonblocking advisory lock on an open descriptor.
    ///
    /// # Parameters
    ///
    /// * `fd` is the open file descriptor to lock.
    /// * `operation` selects the lock operation and nonblocking mode.
    ///
    /// # Returns
    ///
    /// Returns zero on success and -1 when the lock operation fails.
    fn flock(fd: i32, operation: i32) -> i32;
    /// Sends a signal to a process or, for a negative ID, a process group.
    ///
    /// # Parameters
    ///
    /// * `pid` is a process ID, or a negative process-group ID.
    /// * `signal` is the signal number to send.
    ///
    /// # Returns
    ///
    /// Returns zero on success and -1 when the signal cannot be sent.
    fn kill(pid: i32, signal: i32) -> i32;
    /// Replaces the current process's handler for a signal number.
    ///
    /// # Parameters
    ///
    /// * `number` is the signal number whose handler is replaced.
    /// * `handler` is the platform handler value to install.
    ///
    /// # Returns
    ///
    /// Returns the previous handler value.
    ///
    /// # Safety
    ///
    /// `handler` must be a platform-valid handler value for `number`.
    fn signal(number: i32, handler: usize) -> usize;
    /// Observes child status without reaping the child when `WNOWAIT` is set.
    ///
    /// # Parameters
    ///
    /// * `kind` selects the process selector kind.
    /// * `pid` is the process or process-group selector value.
    /// * `info` points to writable ABI-compatible status storage.
    /// * `options` selects wait behavior, including whether to reap the child.
    ///
    /// # Returns
    ///
    /// Returns zero when status inspection succeeds and -1 on failure.
    ///
    /// # Safety
    ///
    /// `info` must point to writable storage large enough for the platform
    /// status structure.
    fn waitid(kind: i32, pid: u32, info: *mut c_void, options: i32) -> i32;
    /// Creates a child process; used only from the pre-exec hook.
    ///
    /// # Returns
    ///
    /// Returns the child ID in the parent, zero in the child, or -1 on failure.
    ///
    /// # Safety
    ///
    /// Call only from the registered pre-exec hook, where the child path uses
    /// async-signal-safe operations.
    fn fork() -> i32;
    /// Reads a process resource limit into Linux/Bionic ABI storage.
    ///
    /// # Parameters
    ///
    /// * `resource` selects the resource limit to read.
    /// * `limit` points to writable ABI-compatible limit storage.
    ///
    /// # Returns
    ///
    /// Returns zero on success and -1 when the limit cannot be read.
    ///
    /// # Safety
    ///
    /// `limit` must point to writable storage for the platform resource-limit
    /// structure.
    fn getrlimit(resource: i32, limit: *mut RLimit) -> i32;
    /// Closes a raw descriptor in the post-fork child.
    ///
    /// # Parameters
    ///
    /// * `fd` is the descriptor to close.
    ///
    /// # Returns
    ///
    /// Returns zero on success and -1 when closing the descriptor fails.
    fn close(fd: i32) -> i32;
    /// Reads bytes from a raw descriptor in the post-fork child.
    ///
    /// # Parameters
    ///
    /// * `fd` is the descriptor to read from.
    /// * `buffer` points to writable storage for the bytes.
    /// * `length` is the maximum number of bytes to read.
    ///
    /// # Returns
    ///
    /// Returns the number of bytes read, zero at end of file, or -1 on failure.
    ///
    /// # Safety
    ///
    /// `buffer` must be writable for `length` bytes when `length` is nonzero.
    fn read(fd: i32, buffer: *mut c_void, length: usize) -> isize;
    /// Returns the process group ID of the calling process.
    ///
    /// # Returns
    ///
    /// Returns the calling process's process-group ID.
    fn getpgrp() -> i32;
    /// Exits immediately without running Rust destructors.
    ///
    /// # Parameters
    ///
    /// * `status` is the process exit status.
    fn _exit(status: i32) -> !;
}

/// Runs one supervisor operation and reports protocol failures to stderr.
fn main() {
    if let Err(error) = dispatch() {
        eprintln!("android supervisor: {error}");
        std::process::exit(70);
    }
}

/// Creates an invalid-input error for malformed supervisor requests or state.
///
/// # Parameters
///
/// * `message` describes the malformed input or state.
///
/// # Returns
///
/// Returns an `InvalidInput` error containing the supplied message.
#[must_use]
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
/// Checks that a run identifier uses the bounded protocol-safe alphabet.
///
/// # Parameters
///
/// * `value` is the identifier to validate.
///
/// # Returns
///
/// Returns whether the identifier is nonempty, bounded, and uses the allowed
/// alphabet.
#[must_use]
#[inline]
fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 100 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
/// Checks that a token contains exactly `length` ASCII hexadecimal bytes.
///
/// # Parameters
///
/// * `value` is the token to validate.
/// * `length` is the required byte length.
///
/// # Returns
///
/// Returns whether the token has the requested length and contains only
/// hexadecimal bytes.
#[must_use]
#[inline]
fn hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|b| b.is_ascii_hexdigit())
}
/// Rejects paths that do not resolve to a real directory rather than a symlink.
///
/// # Parameters
///
/// * `path` is the directory path to inspect.
///
/// # Errors
///
/// Returns an I/O error when metadata cannot be read or the path is unsafe.
fn safe_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid("directory is a symlink or not a directory"));
    }
    Ok(())
}
/// Opens and nonblockingly locks a lease file, returning its live descriptor.
///
/// # Parameters
///
/// * `path` is the lease file path to open.
/// * `exclusive` selects an exclusive lock when true and a shared lock
///   otherwise.
///
/// # Returns
///
/// Returns the open file whose descriptor holds the requested lock.
///
/// # Errors
///
/// Returns an I/O error when opening or acquiring the advisory lock fails.
fn locked(path: &Path, exclusive: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    // SAFETY: the descriptor belongs to a live File; LOCK_NB avoids waiting on
    // active runs.
    if unsafe { flock(file.as_raw_fd(), if exclusive { 2 | 4 } else { 1 | 4 }) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}
/// Verifies that a run directory's owner marker matches the supplied token.
///
/// # Parameters
///
/// * `root` is the run directory containing the owner marker.
/// * `token` is the expected owner token.
///
/// # Errors
///
/// Returns an I/O error when the marker is unreadable, unsafe, or mismatched.
fn owner(root: &Path, token: &str) -> io::Result<()> {
    safe_directory(root)?;
    let marker = root.join(".owner");
    if fs::symlink_metadata(&marker)?.file_type().is_symlink() || fs::read_to_string(marker)? != token {
        return Err(invalid("owner token mismatch"));
    }
    Ok(())
}
/// Validates command-line identity and performs the requested supervisor
/// action.
///
/// # Errors
///
/// Returns an I/O error for malformed arguments, unsafe state, or failed
/// filesystem and process operations.
fn dispatch() -> io::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 3 || args.len() > 4 {
        return Err(invalid("expected operation run-id token [invocation]"));
    }
    let op = &args[0];
    let id = &args[1];
    let token = &args[2];
    if !valid_id(id) || !hex(token, 64) {
        return Err(invalid("invalid run identity"));
    }
    #[cfg(supervisor_host_test)]
    let base = PathBuf::from(env::var_os("RS_INFRA_ANDROID_DEVICE_BASE").ok_or_else(|| invalid("test root missing"))?);
    #[cfg(not(supervisor_host_test))]
    let base = PathBuf::from("/data/local/tmp/rs-infra-platform");
    safe_directory(&base)?;
    let root = base.join(id);
    safe_directory(&root)?;
    if op == "init" {
        initialize(&root, token)?;
        return Ok(());
    }
    owner(&root, token)?;
    let _root_lock = locked(&root.join(".lease"), op == "clean")?;
    if op == "clean" {
        return clean(&root);
    }
    let invocation = args
        .get(3)
        .filter(|v| hex(v, 32))
        .ok_or_else(|| invalid("invalid invocation identity"))?;
    let directory = root.join(invocation);
    if op == "prepare" {
        prepare(&directory)?;
        return Ok(());
    }
    safe_directory(&directory)?;
    if op == "cancel" {
        return cancel(&directory);
    }
    if op != "run" {
        return Err(invalid("unknown operation"));
    }
    run_invocation(&directory)
}

/// Creates or verifies the owner marker for a run directory.
///
/// # Parameters
///
/// * `root` is the already validated run directory.
/// * `token` is the owner token to persist or verify.
///
/// # Errors
///
/// Returns an I/O error when the owner marker or directory cannot be
/// synchronized.
fn initialize(root: &Path, token: &str) -> io::Result<()> {
    if root.join(".owner").exists() {
        owner(root, token)?;
        File::open(root.join(".owner"))?.sync_all()?;
        File::open(root)?.sync_all()?;
        return Ok(());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join(".owner"))?;
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    File::open(root)?.sync_all()?;
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Removes a run directory only after confirming every invocation is complete.
///
/// # Parameters
///
/// * `root` is the owned run directory to inspect and remove.
///
/// # Errors
///
/// Returns an I/O error if an invocation is incomplete or filesystem access
/// fails.
fn clean(root: &Path) -> io::Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && (entry.path().join("execution-intent").exists() || entry.path().join("group").exists())
            && !safe_completion(&entry.path())?
        {
            return Err(invalid(
                "incomplete supervisor result; cleanup forbidden until process stop is confirmed",
            ));
        }
    }
    // remove_dir_all does not follow symlinks and uses fd-relative recursion on
    // Unix.
    fs::remove_dir_all(root)
}

/// Creates the work, temporary, and library directories for an invocation.
///
/// # Parameters
///
/// * `directory` is the new invocation directory.
///
/// # Errors
///
/// Returns an I/O error if any directory cannot be created.
fn prepare(directory: &Path) -> io::Result<()> {
    fs::create_dir(directory)?;
    for name in ["work", "tmp", "lib"] {
        fs::create_dir(directory.join(name))?;
    }
    Ok(())
}

/// Requests cancellation and waits for the supervisor lease to be released.
///
/// # Parameters
///
/// * `directory` is the validated invocation directory to cancel.
///
/// # Errors
///
/// Returns an I/O error if completion cannot be confirmed before the deadline.
fn cancel(directory: &Path) -> io::Result<()> {
    File::create(directory.join("cancel"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match locked(&directory.join(".lease"), true) {
            Ok(_lease) => {
                if (directory.join("execution-intent").exists() || directory.join("group").exists())
                    && !safe_completion(directory)?
                {
                    return Err(invalid(
                        "supervisor lost before completion; process-group cancellation cannot be confirmed",
                    ));
                }
                return Ok(());
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        if Instant::now() >= deadline {
            return Err(invalid("cancel acknowledgement timed out; cleanup forbidden"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Runs the requested process and persists its completion result.
///
/// # Parameters
///
/// * `directory` is the validated invocation directory containing its request.
///
/// # Errors
///
/// Returns an I/O error when process setup, supervision, or result persistence
/// fails.
fn run_invocation(directory: &Path) -> io::Result<()> {
    let _invocation_lock = locked(&directory.join(".lease"), true)?;
    if directory.join("result").exists() {
        return Err(invalid("invocation already completed"));
    }
    let (timeout, arguments) = request(&directory.join("request"))?;
    let binary = directory.join("test");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
    let stdout = File::create(directory.join("stdout"))?;
    let stderr = File::create(directory.join("stderr"))?;
    // adbd sends SIGHUP to the direct shell on transport loss. The supervisor
    // must outlive that connection so device timeout/cancel remains
    // authoritative. SAFETY: SIG_IGN is the platform-defined handler value 1
    // for SIGHUP.
    unsafe {
        signal(1, 1);
    }
    fs::write(directory.join("boot"), fs::read("/proc/sys/kernel/random/boot_id")?)?;
    let intent = File::create(directory.join("execution-intent"))?;
    intent.sync_all()?;
    let mut limits = RLimit { current: 0, maximum: 0 };
    // RLIMIT_NOFILE=7 and rlim_t=unsigned long are fixed by Linux/Bionic's
    // resource ABI.
    if unsafe { getrlimit(7, &mut limits) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let descriptor_limit = i32::try_from(limits.current).map_err(|_| invalid("descriptor limit out of range"))?;
    let (lifetime_read, lifetime_write) = UnixStream::pair()?;
    let read_fd = lifetime_read.as_raw_fd();
    let write_fd = lifetime_write.as_raw_fd();
    let mut command = Command::new(&binary);
    command
        .args(arguments)
        .current_dir(directory.join("work"))
        .env("TMPDIR", directory.join("tmp"))
        .env("LD_LIBRARY_PATH", directory.join("lib"))
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .process_group(0);
    // SAFETY: resetting a signal handler is async-signal-safe in the child
    // before exec.
    unsafe {
        command.pre_exec(move || {
            signal(1, 0);
            let anchor = fork();
            if anchor < 0 {
                return Err(io::Error::last_os_error());
            }
            if anchor == 0 {
                // Includes Rust's post-fork exec-error pipe, which did not
                // exist when pre_exec was registered. Retaining it would
                // deadlock spawn.
                for fd in 1..descriptor_limit {
                    if fd != read_fd {
                        close(fd);
                    }
                }
                let mut byte = 0_u8;
                while read(read_fd, (&mut byte as *mut u8).cast(), 1) > 0 {}
                kill(-getpgrp(), 9);
                _exit(71);
            }
            close(read_fd);
            close(write_fd);
            Ok(())
        });
    }
    let child = command.spawn();
    drop(lifetime_read);
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            fs::write(directory.join("result.tmp"), format!("RSPAD001\nspawn\n{error}\n"))?;
            fs::rename(directory.join("result.tmp"), directory.join("result"))?;
            return Ok(());
        }
    };
    let group = child.id() as i32;
    let mut guard = GroupGuard(Some(group));
    fs::write(directory.join("group"), group.to_string())?;
    let (status, timed_out, cancelled) =
        supervise_child(directory, &mut child, group, timeout, &mut guard, lifetime_write)?;
    let result = format!(
        "RSPAD001\nexit\n{}\n{}\n{}\n{}\n",
        status.code().unwrap_or(-1),
        status.signal().unwrap_or(0),
        u8::from(timed_out),
        u8::from(cancelled)
    );
    let mut file = File::create(directory.join("result.tmp"))?;
    file.write_all(result.as_bytes())?;
    file.sync_all()?;
    fs::rename(directory.join("result.tmp"), directory.join("result"))?;
    Ok(())
}

/// Monitors a child and confirms that its process group has stopped.
///
/// # Parameters
///
/// * `directory` contains the cancellation marker and stop confirmation file.
/// * `child` is the spawned process whose exit status must be collected.
/// * `group` is the dedicated process-group ID to stop and inspect.
/// * `timeout` is the maximum allowed runtime before timeout termination.
/// * `guard` retains emergency group cleanup until normal stop is confirmed.
/// * `lifetime_write` keeps the post-fork anchor alive until group shutdown.
///
/// # Returns
///
/// Returns the child's exit status, whether it timed out, and whether
/// cancellation was requested.
///
/// # Errors
///
/// Returns an I/O error if child state, process termination, or stop
/// persistence fails.
fn supervise_child(
    directory: &Path,
    child: &mut std::process::Child,
    group: i32,
    timeout: Duration,
    guard: &mut GroupGuard,
    lifetime_write: UnixStream,
) -> io::Result<(std::process::ExitStatus, bool, bool)> {
    let started = Instant::now();
    let mut timed_out = false;
    let mut cancelled = false;
    loop {
        if child_exited(group as u32)? {
            break;
        }
        cancelled = directory.join("cancel").exists();
        timed_out = started.elapsed() >= timeout;
        if cancelled || timed_out {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    // The group is owned by this invocation. Ordinary descendants are stopped
    // on success too. SAFETY: negative child pid addresses the dedicated
    // process group created before exec.
    stop_group(group, 15)?;
    thread::sleep(Duration::from_millis(100));
    // SAFETY: the same owned process group may contain descendants after its
    // leader exits.
    stop_group(group, 9)?;
    wait_group_stopped(group)?;
    let mut stopped = File::create(directory.join("group-stopped"))?;
    stopped.write_all(b"no live group members\n")?;
    stopped.sync_all()?;
    guard.0 = None;
    let status = child.wait()?;
    drop(lifetime_write);
    Ok((status, timed_out, cancelled))
}

/// Signals an invocation-owned process group, treating an empty group as
/// stopped.
///
/// # Parameters
///
/// * `group` is the process-group ID owned by the invocation.
/// * `signal` is the signal number to send to that group.
///
/// # Errors
///
/// Returns an I/O error if signaling fails for a reason other than an empty
/// process group.
fn stop_group(group: i32, signal: i32) -> io::Result<()> {
    // SAFETY: group was created for this child by process_group(0) before exec.
    if unsafe { kill(-group, signal) } != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(3) {
            return Err(error);
        } // ESRCH: group already empty.
    }
    Ok(())
}

/// Decodes a bounded request file into a timeout and UTF-8 process arguments.
///
/// # Parameters
///
/// * `path` is the bounded request file to decode.
///
/// # Returns
///
/// Returns the request timeout and its decoded process arguments.
///
/// # Errors
///
/// Returns an I/O error for unreadable, truncated, oversized, malformed, or
/// invalid UTF-8 request data.
fn request(path: &Path) -> io::Result<(Duration, Vec<String>)> {
    let metadata = fs::metadata(path)?;
    if metadata.len() > 4 * 1024 * 1024 {
        return Err(invalid("request exceeds 4 MiB"));
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    let mut cursor = bytes.as_slice();
    if take(&mut cursor, 8)? != b"RSPAD001" {
        return Err(invalid("protocol version mismatch"));
    }
    let timeout = u64::from_le_bytes(take(&mut cursor, 8)?.try_into().map_err(|_| invalid("timeout"))?);
    if timeout == 0 || timeout > 86_400_000 {
        return Err(invalid("timeout out of range"));
    }
    let count = u32::from_le_bytes(take(&mut cursor, 4)?.try_into().map_err(|_| invalid("argc"))?);
    if count > 1024 {
        return Err(invalid("too many arguments"));
    }
    let mut args = Vec::new();
    for _ in 0..count {
        let length = u32::from_le_bytes(
            take(&mut cursor, 4)?
                .try_into()
                .map_err(|_| invalid("argument length"))?,
        ) as usize;
        if length > 1024 * 1024 {
            return Err(invalid("argument too large"));
        }
        let value = take(&mut cursor, length)?;
        if value.contains(&0) {
            return Err(invalid("NUL in argument"));
        }
        args.push(String::from_utf8(value.to_vec()).map_err(|_| invalid("argument is not UTF-8"))?);
    }
    if !cursor.is_empty() {
        return Err(invalid("trailing protocol bytes"));
    }
    Ok((Duration::from_millis(timeout), args))
}
/// Removes a bounded prefix from a protocol cursor without copying its bytes.
///
/// # Parameters
///
/// * `cursor` is the remaining protocol byte slice, advanced on success.
/// * `length` is the number of bytes to remove from its prefix.
///
/// # Returns
///
/// Returns the removed prefix while advancing the cursor to the remaining
/// bytes.
///
/// # Errors
///
/// Returns an invalid-input error if the requested prefix exceeds the cursor.
fn take<'a>(cursor: &mut &'a [u8], length: usize) -> io::Result<&'a [u8]> {
    if length > cursor.len() {
        return Err(invalid("truncated request"));
    }
    let (head, tail) = cursor.split_at(length);
    *cursor = tail;
    Ok(head)
}

/// Checks a child without reaping it, preserving the later `wait` operation.
///
/// # Parameters
///
/// * `pid` is the child process ID to inspect without reaping.
///
/// # Returns
///
/// Returns true when the child has exited and false while it remains running.
///
/// # Errors
///
/// Returns an I/O error if `waitid` fails or its status storage is malformed.
fn child_exited(pid: u32) -> io::Result<bool> {
    let mut info = SigInfo([0; 128]);
    // SAFETY: aligned, correctly sized siginfo storage; WNOWAIT keeps our child
    // unreaped.
    if unsafe { waitid(1, pid, info.0.as_mut_ptr().cast(), 4 | 1 | 0x01000000) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(i32::from_ne_bytes(info.0[..4].try_into().map_err(|_| invalid("siginfo signo"))?) != 0)
}
/// Waits until `/proc` shows no live task in the group, with a bounded
/// deadline.
///
/// # Parameters
///
/// * `group` is the process-group ID whose tasks must have stopped.
///
/// # Errors
///
/// Returns an I/O error when process state cannot be inspected or live members
/// remain past the deadline.
fn wait_group_stopped(group: i32) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut live = false;
        for entry in fs::read_dir("/proc")? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().parse::<u32>().is_err() {
                continue;
            }
            let stat = match fs::read_to_string(entry.path().join("stat")) {
                Ok(value) => value,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let fields = stat
                .rsplit_once(')')
                .ok_or_else(|| invalid("malformed process stat"))?
                .1
                .split_whitespace()
                .collect::<Vec<_>>();
            if fields.get(2).and_then(|value| value.parse::<i32>().ok()) != Some(group) {
                continue;
            }
            let tasks = match fs::read_dir(entry.path().join("task")) {
                Ok(value) => value,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            for task in tasks {
                let stat = match fs::read_to_string(task?.path().join("stat")) {
                    Ok(value) => value,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                };
                if !matches!(
                    stat.rsplit_once(')')
                        .and_then(|(_, fields)| fields.split_whitespace().next()),
                    Some("Z" | "X" | "x")
                ) {
                    live = true;
                }
            }
        }
        if !live {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(invalid("live process-group members remain; completion forbidden"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}
/// Determines whether completion is recorded or a reboot invalidated old state.
///
/// # Parameters
///
/// * `directory` is the invocation directory whose completion state is checked.
///
/// # Returns
///
/// Returns true when completion is recorded or a reboot invalidated the prior
/// state.
///
/// # Errors
///
/// Returns an I/O error when persisted completion or boot identity cannot be
/// read.
fn safe_completion(directory: &Path) -> io::Result<bool> {
    if directory.join("result").exists() || directory.join("group-stopped").exists() {
        return Ok(true);
    }
    let original = match fs::read(directory.join("boot")) {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let current = fs::read("/proc/sys/kernel/random/boot_id")?;
    Ok(!original.is_empty() && !current.is_empty() && original != current)
}
