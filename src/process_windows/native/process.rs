// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Windows process guard and its containment lifecycle.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::io::FromRawHandle;
use std::os::windows::io::OwnedHandle;
use std::os::windows::process::ExitStatusExt;
use std::process::ExitStatus;
use std::ptr::null;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Foundation::SetLastError;
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::System::JobObjects::CreateJobObjectW;
use windows_sys::Win32::System::JobObjects::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
use windows_sys::Win32::System::JobObjects::JOBOBJECT_EXTENDED_LIMIT_INFORMATION;
use windows_sys::Win32::System::JobObjects::JobObjectExtendedLimitInformation;
use windows_sys::Win32::System::JobObjects::SetInformationJobObject;
use windows_sys::Win32::System::Threading::CREATE_UNICODE_ENVIRONMENT;
use windows_sys::Win32::System::Threading::CreateProcessW;
use windows_sys::Win32::System::Threading::EXTENDED_STARTUPINFO_PRESENT;
use windows_sys::Win32::System::Threading::GetExitCodeProcess;
use windows_sys::Win32::System::Threading::INFINITE;
use windows_sys::Win32::System::Threading::PROC_THREAD_ATTRIBUTE_HANDLE_LIST;
use windows_sys::Win32::System::Threading::PROC_THREAD_ATTRIBUTE_JOB_LIST;
use windows_sys::Win32::System::Threading::PROCESS_INFORMATION;
use windows_sys::Win32::System::Threading::STARTF_USESTDHANDLES;
use windows_sys::Win32::System::Threading::STARTUPINFOEXW;
use windows_sys::Win32::System::Threading::WaitForSingleObject;

use super::super::command_line;
use super::attributes::Attributes;
use super::environment_block;
use super::environment_values;
use super::executable;
use super::host_identity;
use super::inherited;
use super::stop_job;
use super::terminated;
use crate::process::ProcessSpec;
use crate::process::StopIdentity;

/// Owns a Windows child process and its containment job.
///
/// Dropping this guard attempts to stop every process in the job. The
/// identity is retained so a controller can retry stopping the same owned
/// job after its local handle has been lost.
pub(crate) struct Process {
    /// Handle used to wait for and inspect the root child process.
    handle: OwnedHandle,
    /// Kill-on-close job that contains the child and its descendants.
    job: OwnedHandle,
    /// Stable host and job name used by controller stop retries.
    identity: StopIdentity,
    /// Records whether this guard has already stopped its job.
    stopped: bool,
}

impl Process {
    /// Starts a process in a kill-on-close job with only controlled stdio.
    ///
    /// Environment overrides from `spec` replace inherited values without
    /// regard to ASCII key case. A supplied raw tail is accepted only for
    /// the validated trusted `cmd.exe /u /d /s /c` invocation.
    ///
    /// # Parameters
    ///
    /// `spec` supplies arguments, directory, environment, and output paths;
    /// the file arguments supply controlled standard streams. `raw_tail`,
    /// when present, is a trusted script tail.
    ///
    /// # Returns
    ///
    /// Returns a process guard that owns the child handle and containment
    /// job.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid inputs, failed Windows API calls, or
    /// process creation failures.
    pub(crate) fn spawn_spec(
        spec: &ProcessSpec,
        stdin: Option<File>,
        stdout: File,
        stderr: File,
        raw_tail: Option<&OsStr>,
    ) -> Result<Self> {
        let mut entries: Vec<_> = std::env::vars_os()
            .map(|(key, value)| (key.encode_wide().collect(), value.encode_wide().collect()))
            .collect();
        entries.extend(
            spec.env
                .iter()
                .map(|(key, value)| (key.encode_wide().collect(), value.encode_wide().collect())),
        );
        let environment = environment_values(&entries)?;
        let environment_block = environment_block(&environment);
        let cwd = std::fs::canonicalize(&spec.cwd).context("resolve Windows process directory")?;
        let executable = executable(&spec.argv[0], &cwd, &environment)?;
        if raw_tail.is_some() {
            let trusted = spec.argv.len() == 5
                && spec.argv[1..]
                    .iter()
                    .zip(["/u", "/d", "/s", "/c"])
                    .all(|(actual, expected)| actual.eq_ignore_ascii_case(expected));
            ensure!(
                trusted
                    && executable
                        .file_name()
                        .is_some_and(|name| name.to_str().is_some_and(|value| value.eq_ignore_ascii_case("cmd.exe"))),
                "trusted raw scripts require cmd.exe /u /d /s /c"
            );
        }
        let arguments: Vec<_> = spec.argv[1..]
            .iter()
            .map(|argument| argument.encode_utf16().collect())
            .collect();
        let raw_tail: Option<Vec<_>> = raw_tail.map(|tail| tail.encode_wide().collect());
        let executable_units: Vec<_> = executable.as_os_str().encode_wide().collect();
        let mut command_line = command_line(&executable_units, &arguments, raw_tail.as_deref())?;
        let application = terminated(executable.as_os_str())?;
        let cwd = terminated(cwd.as_os_str())?;
        let stdin = match stdin {
            Some(stdin) => stdin,
            None => File::open("NUL").context("open Windows null stdin")?,
        };
        let stdin = inherited(&stdin)?;
        let stdout = inherited(&stdout)?;
        let stderr = inherited(&stderr)?;
        let handles = [stdin.as_raw_handle(), stdout.as_raw_handle(), stderr.as_raw_handle()];
        let mut nonce = [0_u8; 32];
        getrandom::fill(&mut nonce)
            .map_err(|error| anyhow::anyhow!("generate process job ownership nonce: {error}"))?;
        let name = format!(
            "Global\\rs-infra-platform-{}",
            nonce.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
        );
        let identity = StopIdentity::Windows {
            host: host_identity()?,
            job: name.clone(),
        };
        let name = terminated(OsStr::new(&name))?;
        // SAFETY: the job handle is non-inheritable. A random global name
        // permits owned retries across controller sessions; a preexisting
        // object is never reused.
        unsafe {
            SetLastError(0);
        }
        let job = unsafe { CreateJobObjectW(null(), name.as_ptr()) };
        let job_error = unsafe { GetLastError() };
        if job.is_null() {
            return Err(io::Error::last_os_error()).context("create atomic process job");
        }
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        ensure!(
            job_error != ERROR_ALREADY_EXISTS,
            "owned process job name already exists"
        );
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error()).context("configure atomic process job");
        }
        let jobs = [job.as_raw_handle()];
        let mut attributes = Attributes::new()?;
        attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = handles[0];
        startup.StartupInfo.hStdOutput = handles[1];
        startup.StartupInfo.hStdError = handles[2];
        startup.lpAttributeList = attributes.pointer();
        let mut info = PROCESS_INFORMATION::default();
        // SAFETY: every mutable/immutable UTF16 buffer and attribute array
        // remains alive; JOB_LIST associates containment before any user
        // instruction can execute. Only the three explicitly listed stdio
        // handles are inherited, never the job ownership handle.
        let created = unsafe {
            CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                environment_block.as_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        };
        if created == 0 {
            return Err(io::Error::last_os_error()).context("CreateProcessW with atomic Job Object");
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
        let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
        drop(thread);
        Ok(Self {
            handle,
            job,
            identity,
            stopped: false,
        })
    }

    /// Clones the identity required to retry stopping this owned job.
    ///
    /// # Returns
    ///
    /// Returns `Some` with this process's Windows stop identity. The
    /// `Option` return preserves the shared backend contract; Windows always
    /// returns `Some`, while other backends may return `None`.
    #[must_use]
    pub(crate) fn stop_identity(&self) -> Option<StopIdentity> {
        Some(self.identity.clone())
    }

    /// Checks whether the root process has exited without waiting.
    ///
    /// Returns `false` on timeout and an error if Windows cannot query the
    /// process handle.
    ///
    /// # Returns
    ///
    /// `true` means the root child exited; `false` means it is still
    /// running.
    ///
    /// # Errors
    ///
    /// Returns an error if the process handle cannot be queried.
    pub(crate) fn poll_exit(&mut self) -> Result<bool> {
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()).context("poll atomic Windows process"),
        }
    }

    /// Waits for the root process and returns its Windows exit status.
    ///
    /// This does not itself stop other members of the containment job.
    ///
    /// # Returns
    ///
    /// Returns the root process's exit status after it terminates.
    ///
    /// # Errors
    ///
    /// Returns an error if waiting for the process or reading its exit code
    /// fails.
    pub(crate) fn wait(&mut self) -> Result<ExitStatus> {
        ensure!(
            unsafe { WaitForSingleObject(self.handle.as_raw_handle(), INFINITE) } == WAIT_OBJECT_0,
            "wait for atomic Windows process failed"
        );
        let mut code = 0;
        if unsafe { GetExitCodeProcess(self.handle.as_raw_handle(), &mut code) } == 0 {
            return Err(io::Error::last_os_error()).context("read Windows process exit status");
        }
        Ok(ExitStatus::from_raw(code))
    }

    /// Stops all members of the process job and waits for confirmed exit.
    ///
    /// Repeated calls after a successful stop are no-ops; failure leaves the
    /// guard eligible for a retry.
    ///
    /// # Errors
    ///
    /// Returns an error if Windows cannot terminate the job or confirm that
    /// all of its processes have exited.
    pub(crate) fn stop_tree(&mut self) -> Result<()> {
        if self.stopped {
            return Ok(());
        }
        stop_job(&self.job)?;
        self.stopped = true;
        Ok(())
    }
}

impl Drop for Process {
    /// Makes a best-effort stop when the process guard is released.
    fn drop(&mut self) {
        let _ = self.stop_tree();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::fs::File;
    use std::os::windows::io::AsRawHandle;
    use std::time::Duration;

    use windows_sys::Win32::System::JobObjects::IsProcessInJob;

    use super::super::retry_stop;
    use super::Process;
    use crate::process::ProcessSpec;

    #[test]
    fn test_create_assigns_job_and_reopens_owned_stop_identity() {
        let root = tempfile::tempdir().expect("create atomic Job test root");
        let spec = ProcessSpec {
            argv: vec![
                std::env::current_exe()
                    .expect("locate fixture executable")
                    .to_string_lossy()
                    .into_owned(),
                "--exact".into(),
                "tests::process_tests::test_process_fixture".into(),
                "--ignored".into(),
                "--nocapture".into(),
            ],
            cwd: root.path().into(),
            env: BTreeMap::from([
                (OsString::from("PLATFORM_PROCESS_MODE"), OsString::from("stream")),
                (OsString::from("PLATFORM_PROCESS_ROOT"), root.path().as_os_str().into()),
            ]),
            timeout: Duration::from_secs(5),
            stdout: root.path().join("stdout"),
            stderr: root.path().join("stderr"),
        };
        let mut process = Process::spawn_spec(
            &spec,
            None,
            File::create(&spec.stdout).expect("create stdout"),
            File::create(&spec.stderr).expect("create stderr"),
            None,
        )
        .expect("create process atomically in Job");
        let mut contained = 0;
        assert_ne!(
            unsafe {
                IsProcessInJob(
                    process.handle.as_raw_handle(),
                    process.job.as_raw_handle(),
                    &mut contained,
                )
            },
            0
        );
        assert_ne!(
            contained, 0,
            "process must already belong to the Job returned by creation"
        );
        let identity = process.stop_identity().expect("capture named Job identity");
        assert!(retry_stop(&identity).expect("reopen and stop the owned Job"));
        process.stop_tree().expect("confirm Job members are gone");
        process.wait().expect("observe stopped process");
    }
}
