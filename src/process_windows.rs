// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Windows command encoding and atomic process containment.

use anyhow::Result;
use anyhow::ensure;

// The parent loads this module through #[path], so child paths are relative
// to src/ rather than src/process_windows/.
#[path = "process_windows/environment.rs"]
mod environment;

use self::environment::environment_block;
use self::environment::environment_values;

/// Reports whether Windows has confirmed that a job contains no active process.
///
/// A missing job or accounting result is not proof of termination; only an
/// explicit zero active-process count establishes that condition.
///
/// # Parameters
///
/// `active` is the active-process count returned by Windows, or `None` when no
/// accounting result is available.
///
/// # Returns
///
/// Returns `true` only when Windows explicitly reports zero active processes.
#[must_use]
#[inline]
fn job_termination_proven(active: Option<u32>) -> bool {
    active == Some(0)
}

/// Encodes a Windows executable and arguments using the CRT quoting rules.
///
/// `raw_tail` is reserved for a trusted script command tail and is appended
/// verbatim after the validated command options. Inputs must not contain NUL;
/// the returned UTF-16 command line is NUL-terminated and limited to 32,767
/// code units.
///
/// # Parameters
///
/// `executable` is the UTF-16 executable path; `arguments` are the UTF-16 argv
/// entries excluding the executable; `raw_tail` is an optional trusted script
/// tail appended verbatim.
///
/// # Returns
///
/// Returns a NUL-terminated UTF-16 command line.
///
/// # Errors
///
/// Returns an error when inputs contain invalid NUL/quote data or exceed the
/// Windows command-line limit.
fn command_line(executable: &[u16], arguments: &[Vec<u16>], raw_tail: Option<&[u16]>) -> Result<Vec<u16>> {
    ensure!(
        !executable.contains(&0) && !executable.contains(&34),
        "invalid executable name"
    );
    let mut result = vec![34];
    result.extend(executable);
    result.push(34);
    for argument in arguments {
        ensure!(!argument.contains(&0), "NUL in Windows process argument");
        if raw_tail.is_some() {
            ensure!(
                !argument.is_empty() && argument.iter().all(|unit| (33..=126).contains(unit) && *unit != 34),
                "invalid trusted cmd option"
            );
            result.push(32);
            result.extend(argument);
            continue;
        }
        result.extend([32, 34]);
        let mut slashes = 0;
        for &unit in argument {
            if unit == 92 {
                slashes += 1;
                continue;
            }
            result.extend(std::iter::repeat_n(
                92,
                if unit == 34 { 2 * slashes + 1 } else { slashes },
            ));
            result.push(unit);
            slashes = 0;
        }
        result.extend(std::iter::repeat_n(92, slashes * 2));
        result.push(34);
    }
    if let Some(tail) = raw_tail {
        ensure!(!tail.contains(&0), "NUL in trusted Windows script");
        result.push(32);
        result.extend(tail);
    }
    result.push(0);
    ensure!(
        result.len() <= 32767,
        "Windows process command line exceeds 32767 UTF16 units"
    );
    Ok(result)
}

#[cfg(windows)]
pub(super) use native::Process;
#[cfg(windows)]
pub(super) use native::retry_stop;

#[cfg(windows)]
#[path = "process_windows/native"]
mod native {
    use std::ffi::OsStr;
    use std::ffi::OsString;
    use std::fs::File;
    use std::io;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::io::FromRawHandle;
    use std::os::windows::io::OwnedHandle;
    use std::path::Path;
    use std::path::PathBuf;
    use std::ptr::null_mut;
    use std::thread;
    use std::time::Duration;
    use std::time::Instant;

    use anyhow::Context;
    use anyhow::Result;
    use anyhow::bail;
    use anyhow::ensure;
    use windows_sys::Win32::Foundation::DUPLICATE_SAME_ACCESS;
    use windows_sys::Win32::Foundation::DuplicateHandle;
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::System::JobObjects::JOBOBJECT_BASIC_ACCOUNTING_INFORMATION;
    use windows_sys::Win32::System::JobObjects::JobObjectBasicAccountingInformation;
    use windows_sys::Win32::System::JobObjects::OpenJobObjectW;
    use windows_sys::Win32::System::JobObjects::QueryInformationJobObject;
    use windows_sys::Win32::System::JobObjects::TerminateJobObject;
    use windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    use windows_sys::Win32::System::Registry::RRF_RT_REG_SZ;
    use windows_sys::Win32::System::Registry::RRF_SUBKEY_WOW6464KEY;
    use windows_sys::Win32::System::Registry::RegGetValueW;
    use windows_sys::Win32::System::SystemServices::JOB_OBJECT_QUERY;
    use windows_sys::Win32::System::SystemServices::JOB_OBJECT_TERMINATE;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    use super::environment::Environment;
    use super::environment_block;
    use super::environment_values;
    use crate::process::StopIdentity;

    mod attributes;
    mod process;

    pub(crate) use process::Process;

    /// Reads and normalizes the Windows machine identifier used to scope jobs.
    ///
    /// Registry failures and malformed identifiers are returned to prevent a
    /// stop identity from being trusted on an unknown host.
    fn host_identity() -> Result<String> {
        let key: Vec<_> = "SOFTWARE\\Microsoft\\Cryptography\0".encode_utf16().collect();
        let name: Vec<_> = "MachineGuid\0".encode_utf16().collect();
        let mut buffer = [0_u16; 128];
        let mut bytes = std::mem::size_of_val(&buffer) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
                null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32)).context("read Windows process owner MachineGuid");
        }
        let host = String::from_utf16(&buffer[..bytes as usize / 2])?
            .trim_end_matches('\0')
            .to_ascii_lowercase();
        ensure!(
            !host.is_empty() && host.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-'),
            "invalid Windows process owner MachineGuid"
        );
        Ok(host)
    }

    /// Reopens and stops a process job identified by a prior stop identity.
    ///
    /// Returns `false` when the identity is not a Windows identity, belongs to
    /// another host, or does not name this crate's job format. A missing job
    /// also returns `false` because its absence does not prove termination.
    /// Registry and Windows API failures are returned.
    ///
    /// # Parameters
    ///
    /// `identity` is the previously recorded Windows host and job name.
    ///
    /// # Returns
    ///
    /// `true` means the matching job was reopened and stopped. `false` means
    /// the identity did not establish an owned job that needs stopping.
    ///
    /// # Errors
    ///
    /// Returns an error if the host identity cannot be verified or Windows
    /// cannot reopen or stop the job.
    pub(crate) fn retry_stop(identity: &StopIdentity) -> Result<bool> {
        let StopIdentity::Windows { host, job } = identity else {
            return Ok(false);
        };
        if *host != host_identity()? {
            return Ok(false);
        }
        let Some(nonce) = job.strip_prefix("Global\\rs-infra-platform-") else {
            return Ok(false);
        };
        if nonce.len() != 64 || !nonce.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Ok(false);
        }
        let name = terminated(OsStr::new(job))?;
        let handle = unsafe { OpenJobObjectW(JOB_OBJECT_QUERY | JOB_OBJECT_TERMINATE, 0, name.as_ptr()) };
        if handle.is_null() {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) {
                return Ok(super::job_termination_proven(None));
            }
            return Err(error).context("reopen owned process job for stop retry");
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        stop_job(&handle)?;
        Ok(true)
    }

    /// Terminates a job and waits until Windows reports no active members.
    ///
    /// The wait is bounded to five seconds; timeout or API failure is returned
    /// so callers do not mistake a requested termination for completed stop.
    ///
    /// # Parameters
    ///
    /// `job` is the owned Windows job whose processes must be terminated.
    ///
    /// # Returns
    ///
    /// Returns `()` after Windows confirms that no job members remain.
    ///
    /// # Errors
    ///
    /// Returns an error if termination, accounting queries, or the bounded wait
    /// fails.
    fn stop_job(job: &OwnedHandle) -> Result<()> {
        if unsafe { TerminateJobObject(job.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error()).context("terminate atomic process job");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            if unsafe {
                QueryInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error()).context("query atomic process job termination");
            }
            if super::job_termination_proven(Some(info.ActiveProcesses)) {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "atomic job processes are still alive; termination pending"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Duplicates a controlled stdio file into an owned inheritable handle.
    ///
    /// # Parameters
    ///
    /// `file` is the source standard stream handle; it remains borrowed.
    ///
    /// # Returns
    ///
    /// Returns ownership of an inheritable duplicate of `file`.
    ///
    /// # Errors
    ///
    /// Returns an error if Windows cannot duplicate the handle.
    fn inherited(file: &File) -> Result<OwnedHandle> {
        let mut duplicate = null_mut();
        // SAFETY: source is borrowed; only the new handle becomes owned and
        // inheritable.
        if unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                file.as_raw_handle(),
                GetCurrentProcess(),
                &mut duplicate,
                0,
                1,
                DUPLICATE_SAME_ACCESS,
            )
        } == 0
        {
            return Err(io::Error::last_os_error()).context("duplicate controlled stdio handle");
        }
        Ok(unsafe { OwnedHandle::from_raw_handle(duplicate) })
    }

    /// Encodes a Windows string as NUL-terminated UTF-16, rejecting interior
    /// NUL.
    ///
    /// # Parameters
    ///
    /// `value` is the Windows string to encode.
    ///
    /// # Returns
    ///
    /// Returns the encoded string with one trailing NUL code unit.
    ///
    /// # Errors
    ///
    /// Returns an error if `value` contains an interior NUL.
    fn terminated(value: &OsStr) -> Result<Vec<u16>> {
        let mut value: Vec<_> = value.encode_wide().collect();
        ensure!(!value.contains(&0), "NUL in Windows path");
        value.push(0);
        Ok(value)
    }

    /// Resolves a supported native executable through the controlled directory.
    ///
    /// Relative paths use `cwd`; bare names search the supplied Windows PATH.
    /// Only `.exe` executables are accepted.
    ///
    /// # Parameters
    ///
    /// `program` is the requested executable name; `cwd` resolves relative
    /// paths; `environment` supplies the validated Windows PATH value.
    ///
    /// # Returns
    ///
    /// Returns the canonical path of the first matching native executable.
    ///
    /// # Errors
    ///
    /// Returns an error when the name is unsupported, PATH is unavailable, or
    /// no matching executable can be resolved.
    fn executable(program: &str, cwd: &Path, environment: &Environment) -> Result<PathBuf> {
        ensure!(
            !program.is_empty() && !program.contains('\0'),
            "invalid Windows executable"
        );
        let program = Path::new(program);
        let explicit = program.is_absolute() || program.components().count() > 1;
        ensure!(
            !program.has_root() || program.is_absolute(),
            "root-relative Windows executables are unsupported"
        );
        if let Some(std::path::Component::Prefix(_)) = program.components().next() {
            ensure!(
                program.is_absolute(),
                "drive-relative Windows executables are unsupported"
            );
        }
        let mut names = vec![program.to_owned()];
        if program.extension().is_none() {
            names.push(program.with_extension("exe"));
        }
        for name in &names {
            if let Some(extension) = name.extension() {
                ensure!(
                    extension
                        .to_str()
                        .is_some_and(|value| value.eq_ignore_ascii_case("exe")),
                    "only native .exe programs are supported; use the trusted cmd script API for controlled scripts"
                );
            }
        }
        let directories: Vec<PathBuf> = if explicit {
            vec![cwd.to_owned()]
        } else {
            let (_, path) = environment
                .get(&"PATH".encode_utf16().collect::<Vec<_>>())
                .context("Windows PATH is not configured")?;
            std::env::split_paths(&OsString::from_wide(path))
                .map(|path| if path.is_absolute() { path } else { cwd.join(path) })
                .collect()
        };
        for directory in directories {
            for name in &names {
                let candidate = directory.join(name);
                if candidate.is_file() {
                    return std::fs::canonicalize(candidate).context("resolve Windows executable");
                }
            }
        }
        bail!(
            "Windows executable was not found in controlled PATH: {}",
            program.display()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::command_line;
    use super::environment_block;
    use super::environment_values;

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    #[test]
    fn test_crt_command_line_preserves_quotes_empty_and_trailing_slashes() {
        let encoded = command_line(
            &wide("C:\\Program Files\\tool.exe"),
            &[wide(""), wide("a b"), wide("a\"b"), wide("tail\\")],
            None,
        )
        .expect("encode CRT argv");
        assert_eq!(
            String::from_utf16(&encoded[..encoded.len() - 1]).expect("UTF16"),
            "\"C:\\Program Files\\tool.exe\" \"\" \"a b\" \"a\\\"b\" \"tail\\\\\""
        );
    }

    #[test]
    fn test_trusted_script_tail_is_appended_verbatim() {
        let tail = wide("\"\"C:\\A B\\init.cmd\" > \"C:\\C D\\env\"\"");
        let encoded = command_line(
            &wide("cmd.exe"),
            &[wide("/u"), wide("/d"), wide("/s"), wide("/c")],
            Some(&tail),
        )
        .expect("encode trusted cmd tail");
        let expected = wide("\"cmd.exe\" /u /d /s /c ");
        assert!(encoded.starts_with(&expected));
        assert_eq!(&encoded[expected.len()..encoded.len() - 1], tail);
    }

    #[test]
    fn test_environment_overrides_are_case_insensitive_and_double_nul() {
        let entries = [
            (wide("Path"), wide("old")),
            (wide("PATH"), wide("new")),
            (wide("EMPTY"), vec![]),
        ];
        let environment = environment_values(&entries).expect("merge environment");
        let block = environment_block(&environment);
        assert_eq!(String::from_utf16(&block).expect("UTF16"), "EMPTY=\0PATH=new\0\0");
        assert_eq!(environment_block(&environment_values(&[]).expect("empty env")), [0, 0]);
    }

    #[test]
    fn test_unsupported_or_invalid_inputs_are_explicit_errors() {
        assert!(command_line(&wide("tool.exe"), &[vec![65, 0, 66]], None).is_err());
        assert!(command_line(&wide("tool.exe"), &[vec![65; 32768]], None).is_err());
        assert!(environment_values(&[(wide("invalid=name"), wide("value"))]).is_err());
        assert!(environment_values(&[(wide("中文"), wide("value"))]).is_err());
    }

    #[test]
    fn test_missing_job_name_is_not_proof_that_members_finished() {
        assert!(!super::job_termination_proven(None));
        assert!(!super::job_termination_proven(Some(1)));
        assert!(super::job_termination_proven(Some(0)));
    }
}
