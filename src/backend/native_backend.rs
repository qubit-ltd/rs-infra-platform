// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Native execution inside the tool-owned source snapshot and build directory.

use std::collections::BTreeMap;
#[cfg(unix)]
use std::ffi::CStr;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::ffi::CString;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
#[cfg(unix)]
use std::mem::MaybeUninit;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::ffi::OsStrExt;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::Result;
#[cfg(not(any(unix, windows)))]
use anyhow::bail;
use anyhow::ensure;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use libc::statfs;
#[cfg(unix)]
use libc::uname;
#[cfg(unix)]
use libc::utsname;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;

use crate::backend::Backend;
use crate::executor::cancelled;
use crate::host_config::NativeConfig;
use crate::model::Capability;
use crate::model::CleanupReport;
use crate::model::EnvironmentInfo;
use crate::model::ExecutionResult;
use crate::model::Platform;
use crate::model::SessionContext;
use crate::model::SuiteSpec;
use crate::process;
use crate::process::ProcessSpec;
use crate::report::with_completed_results;
use crate::run_store::secure_dir;

/// Holds command-policy and filesystem requirement helpers for native
/// execution.
mod internal;

/// Adds a process-local sequence to temporary native requirement probe names.
static PROBE_NONCE: AtomicU64 = AtomicU64::new(0);

/// Runs suites directly on the host using the selected native toolchain.
pub(crate) struct NativeBackend {
    /// Host configuration used to select the Cargo executable.
    settings: NativeConfig,
    /// Host details captured when the backend starts.
    environment: Option<EnvironmentInfo>,
}

impl NativeBackend {
    /// Creates a native backend with no probed environment.
    ///
    /// # Parameters
    ///
    /// * `settings` - Host configuration containing the Cargo executable.
    ///
    /// # Returns
    ///
    /// A backend ready for capability probing.
    #[must_use]
    #[inline]
    pub(crate) fn new(settings: NativeConfig) -> Self {
        Self {
            settings,
            environment: None,
        }
    }
}

impl Backend for NativeBackend {
    /// Checks whether the configured Cargo executable can be started.
    ///
    /// # Returns
    ///
    /// The Cargo capability, with launch failures represented as a capability
    /// state.
    fn probe(&self) -> Result<Capability> {
        match Command::new(&self.settings.cargo)
            .arg("--version")
            .env("RUSTUP_AUTO_INSTALL", "0")
            .output()
        {
            Ok(output) if output.status.success() => Ok(Capability::Ready),
            Ok(output) => Ok(Capability::Broken(format!(
                "cargo --version failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Capability::Unconfigured(format!(
                "Cargo program is unavailable: {}",
                self.settings.cargo
            ))),
            Err(error) => Ok(Capability::Broken(format!("probe Cargo: {error}"))),
        }
    }

    /// Prepares host artifact directories and records toolchain details.
    ///
    /// # Parameters
    ///
    /// * `context` - The session paths and selected Rust toolchain.
    ///
    /// # Returns
    ///
    /// The host platform, target, operating system, filesystem, and tool
    /// versions.
    ///
    /// # Errors
    ///
    /// Returns an error if an owned directory cannot be created, the host
    /// platform is unsupported, or the selected Cargo or Rust compiler cannot
    /// be queried or does not report the required information.
    fn start(&mut self, context: &SessionContext) -> Result<EnvironmentInfo> {
        for path in [context.host_run_dir.join("tmp"), context.host_run_dir.join("target")] {
            secure_dir(&path, true).with_context(|| format!("create native artifact directory {}", path.display()))?;
        }
        let version = Command::new(&self.settings.cargo)
            .arg("--version")
            .env("RUSTUP_TOOLCHAIN", &context.toolchain)
            .env("RUSTUP_AUTO_INSTALL", "0")
            .output()
            .context("probe selected Cargo toolchain")?;
        ensure!(
            version.status.success(),
            "selected toolchain {} is unavailable: {}",
            context.toolchain,
            String::from_utf8_lossy(&version.stderr)
        );
        let compiler = Command::new("rustc")
            .arg("-vV")
            .env("RUSTUP_TOOLCHAIN", &context.toolchain)
            .env("RUSTUP_AUTO_INSTALL", "0")
            .output()
            .context("probe selected Rust compiler")?;
        ensure!(
            compiler.status.success(),
            "selected Rust compiler version probe failed: {}",
            String::from_utf8_lossy(&compiler.stderr)
        );
        let compiler = String::from_utf8(compiler.stdout).context("Rust compiler version is not UTF8")?;
        let target = compiler
            .lines()
            .find_map(|line| line.strip_prefix("host: "))
            .context("Rust compiler did not report a host target triple")?
            .to_owned();
        let environment = EnvironmentInfo {
            platform: Platform::host()?,
            target,
            os_version: operating_system_version(),
            filesystem: filesystem_name(&context.host_run_dir)
                .unwrap_or_else(|error| format!("unavailable: {error:#}")),
            versions: BTreeMap::from([
                (
                    "cargo".to_owned(),
                    String::from_utf8_lossy(&version.stdout).trim().to_owned(),
                ),
                (
                    "rustc".to_owned(),
                    compiler.lines().next().unwrap_or_default().to_owned(),
                ),
                ("toolchain".to_owned(), context.toolchain.clone()),
            ]),
        };
        self.environment = Some(environment.clone());
        Ok(environment)
    }

    /// Runs the suite commands within the owned snapshot and artifact
    /// directory.
    ///
    /// # Parameters
    ///
    /// * `suite` - Commands, target, requirements, and timeout for this run.
    /// * `context` - The owned snapshot, artifact, report, and toolchain paths.
    ///
    /// # Returns
    ///
    /// Results for commands attempted before completion or the first failure.
    ///
    /// # Errors
    ///
    /// Returns an error if the snapshot cannot be resolved, the environment
    /// has not started, a host requirement fails, or a command fails
    /// validation, launch, or reporting.
    ///
    /// # Panics
    ///
    /// Panics if the suite timeout exceeds the range of the platform's
    /// monotonic clock when computing the deadline.
    fn execute(&mut self, suite: &SuiteSpec, context: &SessionContext) -> Result<Vec<ExecutionResult>> {
        let owned_root = context
            .snapshot_root
            .canonicalize()
            .context("resolve owned snapshot root")?;
        let mut results = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(suite.timeout_seconds);
        probe_requirements(
            suite,
            context,
            self.environment
                .as_ref()
                .context("native environment has not started")?,
            deadline,
        )?;
        for (index, command) in suite.commands.iter().enumerate() {
            let result = internal::run_command(
                command,
                suite,
                context,
                &owned_root,
                &self.settings.cargo,
                index,
                deadline,
            )
            .map_err(|error| with_completed_results(error, &results))?;
            let stop = result.exit_code != Some(0) || result.cancelled || result.timed_out;
            results.push(result);
            if stop {
                break;
            }
        }
        Ok(results)
    }

    /// Returns an empty report because native execution owns no guest
    /// resources.
    ///
    /// # Parameters
    ///
    /// * `_context` - Session context unused because no guest artifacts are
    ///   owned.
    ///
    /// # Returns
    ///
    /// An empty cleanup report.
    #[inline]
    fn cleanup(&mut self, _context: &SessionContext) -> Result<CleanupReport> {
        Ok(CleanupReport::default())
    }

    /// Stops the native backend; its commands have already completed
    /// synchronously.
    ///
    /// # Returns
    ///
    /// Success after all synchronous commands have finished.
    #[inline]
    fn stop(&mut self) -> Result<()> {
        Ok(())
    }
}

/// Validates declared host requirements and performs their filesystem or
/// process probes.
///
/// # Parameters
///
/// * `suite` - Suite declaring the requirements to check in order.
/// * `context` - Session paths and toolchain used by the probes.
/// * `environment` - Probed host filesystem and target used to validate
///   requirements.
/// * `deadline` - Suite deadline used to bound process probes.
///
/// # Returns
///
/// Success when every requirement passes or none are declared.
///
/// # Errors
///
/// Returns an error for an unknown or unmet requirement, or if a probe cannot
/// create its workspace or complete successfully.
fn probe_requirements(
    suite: &SuiteSpec,
    context: &SessionContext,
    environment: &EnvironmentInfo,
    deadline: Instant,
) -> Result<()> {
    internal::validate_requirements(suite, environment)?;
    if suite.requirements.is_empty() {
        return Ok(());
    }
    let temporary = context.host_run_dir.join("tmp");
    let parent = secure_dir(&temporary, false)?;
    let root = loop {
        let name = format!(
            "requirements-{}-{}",
            std::process::id(),
            PROBE_NONCE.fetch_add(1, Ordering::Relaxed)
        );
        match parent.create_dir(&name) {
            Ok(()) => break temporary.join(name),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error).context("create owned requirement probe directory"),
        }
    };
    for (index, requirement) in suite.requirements.iter().enumerate() {
        let label = format!("requirement-{index}-{requirement}");
        match requirement.as_str() {
            "ntfs" => {}
            "writable-tmpdir" => internal::probe_writable_tmpdir(&root, index)?,
            "symlink" | "symlinks" => internal::probe_symlink(&root, index)?,
            "long-path" | "long-paths" => internal::probe_long_path(&root, index)?,
            "msvc" => {
                let source = root.join("msvc-probe.rs");
                fs::write(&source, "fn main() {}\n")?;
                let spec = requirement_spec(
                    context,
                    &root,
                    &label,
                    vec![
                        "rustc".to_owned(),
                        source.to_string_lossy().into_owned(),
                        "-o".to_owned(),
                        root.join("msvc-probe.exe").to_string_lossy().into_owned(),
                    ],
                    deadline,
                );
                ensure_requirement_process(process::run(&spec, cancelled())?, requirement)?;
            }
            "native-shell" => probe_native_shell(context, &root, &label, deadline)?,
            _ => unreachable!("requirements were validated before probes"),
        }
    }
    Ok(())
}

/// Builds a bounded process specification for a native requirement probe.
///
/// # Parameters
///
/// * `context` - Session toolchain, temporary directory, and report directory.
/// * `root` - Working directory for the probe.
/// * `label` - Stem of the probe's stdout and stderr log names.
/// * `argv` - Owned executable name and arguments transferred to the
///   specification.
/// * `deadline` - Suite deadline from which the remaining process budget is
///   calculated.
///
/// # Returns
///
/// A process specification with a timeout capped at 30 seconds.
#[must_use]
fn requirement_spec(
    context: &SessionContext,
    root: &Path,
    label: &str,
    argv: Vec<String>,
    deadline: Instant,
) -> ProcessSpec {
    let mut env = BTreeMap::from([
        (OsString::from("RUSTUP_TOOLCHAIN"), OsString::from(&context.toolchain)),
        (OsString::from("RUSTUP_AUTO_INSTALL"), OsString::from("0")),
    ]);
    for key in ["TMPDIR", "TEMP", "TMP"] {
        env.insert(OsString::from(key), context.host_run_dir.join("tmp").into_os_string());
    }
    ProcessSpec {
        argv,
        cwd: root.to_owned(),
        env,
        timeout: deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(30)),
        stdout: context.report_dir.join(format!("{label}.stdout.log")),
        stderr: context.report_dir.join(format!("{label}.stderr.log")),
    }
}

/// Rejects a requirement probe that was canceled, timed out, or exited
/// unsuccessfully.
///
/// # Parameters
///
/// * `result` - Completed probe outcome, including the stderr log path.
/// * `requirement` - Requirement name used in diagnostics.
///
/// # Returns
///
/// Success for an uncanceled probe that exited with code zero before timeout.
///
/// # Errors
///
/// Returns an error on cancellation, timeout, or a missing or nonzero exit
/// code.
fn ensure_requirement_process(result: ExecutionResult, requirement: &str) -> Result<()> {
    ensure!(!result.cancelled, "requirement {requirement} probe canceled");
    ensure!(!result.timed_out, "requirement {requirement} probe timed out");
    ensure!(
        result.exit_code == Some(0),
        "requirement {requirement} probe failed with exit {:?}; log {}",
        result.exit_code,
        result.stderr.display()
    );
    Ok(())
}

/// Verifies that the host's native command shell can run a trivial command.
///
/// # Parameters
///
/// * `context` - Session paths and toolchain used to launch the probe.
/// * `root` - Working directory for the shell process.
/// * `label` - Stem of the probe's stdout and stderr log names.
/// * `deadline` - Suite deadline used to bound the shell process.
///
/// # Returns
///
/// Success when the shell runs the command and exits with code zero.
///
/// # Errors
///
/// Returns an error on an unsupported host, an invalid Windows system root,
/// or a shell launch or execution failure.
fn probe_native_shell(context: &SessionContext, root: &Path, label: &str, deadline: Instant) -> Result<()> {
    #[cfg(unix)]
    let result = process::run(
        &requirement_spec(
            context,
            root,
            label,
            vec!["/bin/sh".to_owned(), "-c".to_owned(), "exit 0".to_owned()],
            deadline,
        ),
        cancelled(),
    )?;
    #[cfg(windows)]
    let result = {
        let system = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute())
            .context("native-shell requires an absolute SystemRoot")?;
        let argv = vec![
            system.join("System32/cmd.exe").to_string_lossy().into_owned(),
            "/u".to_owned(),
            "/d".to_owned(),
            "/s".to_owned(),
            "/c".to_owned(),
        ];
        process::run_windows_script(
            &requirement_spec(context, root, label, argv, deadline),
            std::ffi::OsStr::new("exit /b 0"),
            cancelled(),
        )?
    };
    #[cfg(any(unix, windows))]
    return ensure_requirement_process(result, "native-shell");
    #[cfg(not(any(unix, windows)))]
    bail!("native-shell is unsupported on this host")
}

/// Returns the operating system name, release, and machine reported by `uname`.
///
/// # Returns
///
/// The host description, or an unavailability message if `uname` fails.
#[cfg(unix)]
#[must_use]
fn operating_system_version() -> String {
    let mut name = MaybeUninit::<utsname>::uninit();
    // SAFETY: uname initializes the complete, correctly aligned utsname on
    // success.
    if unsafe { uname(name.as_mut_ptr()) } != 0 {
        return format!(
            "{}: version unavailable ({})",
            std::env::consts::OS,
            std::io::Error::last_os_error()
        );
    }
    // SAFETY: uname succeeded and POSIX guarantees NUL-terminated field arrays.
    let name = unsafe { name.assume_init() };
    // SAFETY: these field pointers belong to the initialized utsname above.
    unsafe {
        format!(
            "{} {} ({})",
            CStr::from_ptr(name.sysname.as_ptr()).to_string_lossy(),
            CStr::from_ptr(name.release.as_ptr()).to_string_lossy(),
            CStr::from_ptr(name.machine.as_ptr()).to_string_lossy()
        )
    }
}

/// Returns the version text reported by the Windows command shell when
/// available.
///
/// # Returns
///
/// The shell's trimmed version output, or a fixed unavailability message.
#[cfg(windows)]
#[must_use]
fn operating_system_version() -> String {
    let command = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|root| root.join("System32/cmd.exe"));
    if let Some(command) = command
        && let Ok(output) = Command::new(command).args(["/d", "/c", "ver"]).output()
        && output.status.success()
    {
        return String::from_utf8_lossy(&output.stdout).trim().to_owned();
    }
    "windows: version unavailable".to_owned()
}

/// Reports that this host's operating system version is unavailable.
///
/// # Returns
///
/// An unavailability message containing the operating system name.
#[cfg(not(any(unix, windows)))]
#[must_use]
fn operating_system_version() -> String {
    format!("{}: version unavailable", std::env::consts::OS)
}

/// Identifies the filesystem containing `path` using the platform filesystem
/// API.
///
/// # Parameters
///
/// * `path` - Existing path on the filesystem to identify.
///
/// # Returns
///
/// The filesystem type name on macOS, or a description containing the
/// numeric filesystem type on Linux.
///
/// # Errors
///
/// Returns an error if the path contains a NUL byte or `statfs` fails.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn filesystem_name(path: &Path) -> Result<String> {
    let path = CString::new(path.as_os_str().as_bytes()).context("filesystem probe path contains NUL")?;
    let mut info = MaybeUninit::<statfs>::uninit();
    // SAFETY: statfs receives a valid C path and an aligned output allocation.
    ensure!(
        unsafe { statfs(path.as_ptr(), info.as_mut_ptr()) } == 0,
        "statfs failed: {}",
        std::io::Error::last_os_error()
    );
    // SAFETY: statfs returned success and initialized its output.
    let info = unsafe { info.assume_init() };
    #[cfg(target_os = "linux")]
    {
        let name = match info.f_type as u64 {
            0xEF53 => "ext2/ext3/ext4",
            0x5346544e => "ntfs",
            0x58465342 => "xfs",
            0x9123683E => "btrfs",
            0x794c7630 => "overlayfs",
            0x01021994 => "tmpfs",
            0x6969 => "nfs",
            0x65735546 => "fuse",
            0xFF534D42 => "cifs",
            0x2FC12FC1 => "zfs",
            _ => return Ok(format!("statfs type 0x{:x}", info.f_type)),
        };
        Ok(format!("{name} (statfs 0x{:x})", info.f_type))
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: Darwin statfs guarantees a NUL-terminated f_fstypename.
        Ok(unsafe { CStr::from_ptr(info.f_fstypename.as_ptr()) }
            .to_string_lossy()
            .into_owned())
    }
}

/// Identifies the Windows volume filesystem containing `path`.
///
/// # Parameters
///
/// * `path` - Path used to identify the enclosing Windows volume.
///
/// # Returns
///
/// The filesystem name reported by the volume.
///
/// # Errors
///
/// Returns an error if Windows cannot resolve the volume or query its
/// filesystem.
#[cfg(windows)]
fn filesystem_name(path: &Path) -> Result<String> {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut volume = vec![0u16; 32768];
    // SAFETY: Windows receives initialized, bounded UTF-16 buffers and valid
    // lengths.
    ensure!(
        unsafe { GetVolumePathNameW(path.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) } != 0,
        "GetVolumePathNameW failed: {}",
        std::io::Error::last_os_error()
    );
    let mut filesystem = [0u16; 256];
    // SAFETY: optional unused outputs are null; filesystem has the supplied
    // capacity.
    ensure!(
        unsafe {
            GetVolumeInformationW(
                volume.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                filesystem.as_mut_ptr(),
                filesystem.len() as u32,
            )
        } != 0,
        "GetVolumeInformationW failed: {}",
        std::io::Error::last_os_error()
    );
    let length = filesystem
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(filesystem.len());
    Ok(String::from_utf16_lossy(&filesystem[..length]))
}

/// Reports that filesystem identification is unavailable on this host.
///
/// # Parameters
///
/// * `_path` - Path accepted for parity with supported platforms. It is unused.
///
/// # Returns
///
/// A successful result containing a fixed unavailability message.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn filesystem_name(_path: &Path) -> Result<String> {
    Ok("unavailable on this host".to_owned())
}
