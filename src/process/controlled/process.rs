// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Unix child process and its lifetime watchdog channels.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;

use anyhow::Context;
use anyhow::Result;

use super::recorded_identity;
use super::wait_group_stopped;
use super::watchdog;
use crate::process::ProcessSpec;
use crate::process::ProcessStarted;
use crate::process::StopIdentity;
use crate::process::finish_after_stop;

/// Owns a child and the channels needed to stop and observe its process tree.
pub(in crate::process) struct Process {
    /// Child handle retained until its exit status is collected.
    pub(in crate::process) child: Child,
    /// Dedicated process group used for tree-wide termination.
    group: libc::pid_t,
    /// Controller endpoint whose closure asks the watchdog to stop the tree.
    lifetime: Option<UnixStream>,
    /// Watchdog response channel used during startup and cleanup.
    acknowledgement: UnixStream,
    /// Validated platform identity available for safe cleanup retries.
    identity: Option<StopIdentity>,
    /// Whether watchdog acknowledgement and live-resource inspection finished.
    stopped: bool,
}

impl Process {
    /// Builds and starts a child using the process specification and log files.
    ///
    /// # Parameters
    /// * `spec` — executable, arguments, environment and working directory.
    /// * `stdin` — optional prepared input file for the child.
    /// * `stdout` — output file attached to child standard output.
    /// * `stderr` — output file attached to child standard error.
    /// * `raw_tail` — optional Windows script tail, unsupported on Unix.
    ///
    /// # Returns
    /// The process handle retaining the child and watchdog channels.
    ///
    /// # Errors
    /// Returns an error when the specification cannot be spawned.
    pub(in crate::process) fn spawn_spec(
        spec: &ProcessSpec,
        stdin: Option<File>,
        stdout: File,
        stderr: File,
        raw_tail: Option<&OsStr>,
    ) -> Result<Self> {
        anyhow::ensure!(raw_tail.is_none(), "trusted raw scripts are only supported on Windows");
        let mut command = Command::new(&spec.argv[0]);
        command
            .args(&spec.argv[1..])
            .current_dir(&spec.cwd)
            .envs(&spec.env)
            .stdin(stdin.map_or_else(Stdio::null, Stdio::from))
            .stdout(stdout)
            .stderr(stderr);
        Self::spawn(&mut command)
    }
    /// Starts a child with a dedicated group and detached lifetime watchdog.
    ///
    /// # Parameters
    /// * `command` — configured command whose child becomes the group leader.
    ///
    /// # Returns
    /// The process handle after watchdog startup succeeds.
    ///
    /// # Errors
    /// Returns channel setup, spawn, or watchdog handshake failures.
    pub(in crate::process) fn spawn(command: &mut Command) -> Result<Self> {
        // Standard UnixStream creation sets CLOEXEC, including for concurrent
        // spawns.
        let (monitor, lifetime) = UnixStream::pair().context("create process lifetime channel")?;
        let (acknowledgement, ready) = UnixStream::pair().context("create watchdog acknowledgement channel")?;
        acknowledgement.set_read_timeout(Some(Duration::from_secs(5)))?;
        let monitor_fd = monitor.as_raw_fd();
        let lifetime_fd = lifetime.as_raw_fd();
        let acknowledgement_fd = acknowledgement.as_raw_fd();
        let ready_fd = ready.as_raw_fd();
        // Evaluated before fork; the fallback close loop must not query Rust
        // state. SAFETY: sysconf has no pointer arguments or side effects on
        // process descriptors.
        let descriptor_limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
        anyhow::ensure!(
            descriptor_limit > 0 && descriptor_limit <= i32::MAX as libc::c_long,
            "cannot determine watchdog descriptor limit"
        );
        // SAFETY: pre_exec and watchdog operations are restricted to
        // async-signal-safe libc operations and stack values.
        unsafe {
            command.process_group(0).pre_exec(move || {
                if libc::setpgid(0, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                let group = libc::getpid();
                libc::close(lifetime_fd);
                let watcher = libc::fork();
                if watcher < 0 {
                    return Err(io::Error::last_os_error());
                }
                if watcher == 0 {
                    let detached = libc::fork();
                    if detached < 0 {
                        let failure = 0_u8;
                        libc::write(ready_fd, (&failure as *const u8).cast(), 1);
                        libc::_exit(125);
                    }
                    if detached > 0 {
                        libc::_exit(0);
                    }
                    watchdog(monitor_fd, ready_fd, group, descriptor_limit as i32);
                }
                libc::close(monitor_fd);
                libc::close(ready_fd);
                let mut message = 0_u8;
                let received = libc::read(acknowledgement_fd, (&mut message as *mut u8).cast(), 1);
                libc::close(acknowledgement_fd);
                let mut intermediate_status = 0;
                let reaped = libc::waitpid(watcher, &mut intermediate_status, 0);
                if received != 1 || message != 1 || reaped != watcher || intermediate_status != 0 {
                    return Err(io::Error::from_raw_os_error(libc::EIO));
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        let group = child.id() as libc::pid_t;
        let mut process = Self {
            child,
            group,
            lifetime: Some(lifetime),
            acknowledgement,
            identity: None,
            stopped: false,
        };
        let mut anchor = [0_u8; 4];
        process
            .complete_anchor_handshake(&mut anchor)
            .map_err(|error| error.context(ProcessStarted))?;
        Ok(process)
    }
    /// Returns the validated identity retained for possible cleanup retries.
    pub(in crate::process) fn stop_identity(&self) -> Option<StopIdentity> {
        self.identity.clone()
    }
    /// Observes child exit without reaping it, keeping its numeric identity
    /// reserved.
    ///
    /// # Returns
    /// Whether the child has exited while remaining waitable.
    ///
    /// # Errors
    /// Returns an error if the operating system cannot observe child exit.
    pub(in crate::process) fn poll_exit(&mut self) -> Result<bool> {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: only observes our unreaped child, keeping its PID/PGID
        // reserved.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                self.group as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result < 0 {
            return Err(io::Error::last_os_error()).context("observe process without reaping");
        }
        Ok(unsafe { info.si_pid() } != 0)
    }
    /// Reaps the child after process-tree cleanup has completed.
    ///
    /// # Returns
    /// The child's exit status after it has been reaped.
    ///
    /// # Errors
    /// Returns an error if waiting for the child fails.
    pub(in crate::process) fn wait(&mut self) -> Result<std::process::ExitStatus> {
        Ok(self.child.wait()?)
    }
    /// Requests tree termination and waits for the watchdog's final proof.
    ///
    /// # Errors
    /// Returns an error when the watchdog fails or process termination is
    /// unconfirmed.
    pub(in crate::process) fn stop_tree(&mut self) -> Result<()> {
        if self.stopped {
            return Ok(());
        }
        // Closing the coordinator's only endpoint also works when it dies under
        // SIGKILL.
        drop(self.lifetime.take());
        let mut message = [0_u8];
        let acknowledgement = self.acknowledgement.read_exact(&mut message);
        if acknowledgement.is_ok() && message == [1] {
            wait_group_stopped(self.group, Duration::from_secs(5))?;
            self.stopped = true;
            return Ok(());
        }
        // A missing/dead watchdog is an error, but still stop the controlled
        // tree.
        self.kill_group()?;
        acknowledgement.context("wait for process watchdog termination acknowledgement")?;
        anyhow::ensure!(message == [2], "invalid process watchdog acknowledgement");
        wait_group_stopped(self.group, Duration::from_secs(5))?;
        self.stopped = true;
        Ok(())
    }

    /// Reads the watchdog anchor PID and records a reuse-resistant identity.
    ///
    /// # Parameters
    /// * `anchor` — four-byte watchdog PID received from its handshake channel.
    ///
    /// # Errors
    /// Returns the handshake error, retaining any subsequent stop failure
    /// context.
    fn complete_anchor_handshake(&mut self, anchor: &mut [u8; 4]) -> Result<()> {
        let read = self
            .acknowledgement
            .read_exact(anchor)
            .context("read detached group anchor identity");
        if let Err(error) = read {
            let identity = self.stop_identity();
            return finish_after_stop(Err(error), self.stop_tree(), identity);
        }
        let anchor = i32::from_ne_bytes(*anchor);
        self.identity = recorded_identity(self.group, anchor).ok();
        Ok(())
    }

    /// Sends SIGKILL to the dedicated process group while its identity is
    /// owned.
    ///
    /// # Errors
    /// Returns an error when signaling the owned group fails for a reason other
    /// than ESRCH.
    fn kill_group(&self) -> Result<()> {
        // SAFETY: the negative id names only the dedicated child process group.
        if unsafe { libc::kill(-self.group, libc::SIGKILL) } != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error).context("kill child process group");
            }
        }
        Ok(())
    }
}

impl Drop for Process {
    /// Makes a best-effort stop and reaps the child when stop is confirmed.
    fn drop(&mut self) {
        let _ = self.stop_tree();
        let _ = self.child.kill();
        if self.stopped {
            let _ = self.child.wait();
        } else {
            let _ = self.child.try_wait();
        }
    }
}

#[cfg(test)]
mod failure_tests {
    use std::net::Shutdown;
    use std::process::Command;
    use std::process::Stdio;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use super::Process;
    use crate::process::drive_process;
    use crate::process::stop_identity;
    use crate::process::tree_stop_failed;

    fn fixture(mode: &str) -> (tempfile::TempDir, Process) {
        let root = tempfile::tempdir().expect("create process failure fixture");
        let mut command = Command::new(std::env::current_exe().expect("locate fixture executable"));
        command
            .args([
                "--exact",
                "tests::process_tests::test_process_fixture",
                "--ignored",
                "--nocapture",
            ])
            .env("PLATFORM_PROCESS_MODE", mode)
            .env("PLATFORM_PROCESS_ROOT", root.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        (
            root,
            Process::spawn(&mut command).expect("spawn real process for error path"),
        )
    }

    #[test]
    fn test_poll_error_preserves_primary_and_typed_stop_failure() {
        let (_root, mut process) = fixture("zero");
        process.child.wait().expect("force ECHILD after external reaping");
        process
            .acknowledgement
            .shutdown(Shutdown::Read)
            .expect("force acknowledgement failure");
        let error = drive_process(&mut process, &AtomicBool::new(false), Duration::from_secs(1))
            .err()
            .expect("poll must fail");
        assert!(
            tree_stop_failed(&error),
            "failed finally stop must retain its typed guard"
        );
        assert!(
            stop_identity(&error).is_some(),
            "available identity must survive poll failure"
        );
        let message = format!("{error:#}");
        assert!(message.contains("observe process without reaping"));
        assert!(message.contains("acknowledgement"));
    }

    #[test]
    fn test_handshake_error_preserves_primary_and_typed_stop_failure() {
        let (_root, mut process) = fixture("stream");
        process
            .acknowledgement
            .shutdown(Shutdown::Read)
            .expect("force handshake and stop acknowledgement failures");
        let error = process
            .complete_anchor_handshake(&mut [0_u8; 4])
            .expect_err("handshake must fail");
        assert!(
            tree_stop_failed(&error),
            "spawned target must not escape failed-stop guard"
        );
        assert!(stop_identity(&error).is_some());
        assert!(!crate::process::process_not_started(&error));
        assert!(format!("{error:#}").contains("read detached group anchor identity"));
    }

    #[test]
    fn test_proc_esrch_means_disappeared_without_hiding_permission_errors() {
        assert!(super::super::process_disappeared(&std::io::Error::from_raw_os_error(
            libc::ESRCH
        )));
        assert!(super::super::process_disappeared(&std::io::Error::from_raw_os_error(
            libc::ENOENT
        )));
        assert!(!super::super::process_disappeared(&std::io::Error::from_raw_os_error(
            libc::EACCES
        )));
    }

    #[test]
    fn test_zombie_leader_does_not_hide_remaining_threads() {
        let mut fields = vec!["0"; 20];
        fields[0] = "Z";
        fields[17] = "2";
        assert!(super::super::zombie_leader_has_threads(&fields).expect("parse zombie thread count"));
        fields[17] = "1";
        assert!(!super::super::zombie_leader_has_threads(&fields).expect("sole zombie released resources"));
    }
}
