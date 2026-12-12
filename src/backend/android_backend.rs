// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Android NDK compilation and explicitly selected Emulator/device lifecycle.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::env::current_exe;
use std::env::var_os;
use std::ffi::OsString;
use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
#[cfg(unix)]
use std::io::Error as IoError;
use std::io::Read;
use std::io::Result as IoResult;
use std::io::Write;
#[cfg(unix)]
use std::io::stdin;
#[cfg(unix)]
use std::mem::zeroed;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;
#[cfg(unix)]
use std::process::Stdio;
#[cfg(unix)]
use std::process::id;
#[cfg(unix)]
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use fs2::FileExt;
#[cfg(unix)]
use libc::_exit as exit_child;
#[cfg(unix)]
use libc::ESRCH;
#[cfg(unix)]
use libc::O_NOFOLLOW;
#[cfg(unix)]
use libc::P_PID;
#[cfg(unix)]
use libc::SIGKILL;
#[cfg(unix)]
use libc::SIGTERM;
#[cfg(unix)]
use libc::WEXITED;
#[cfg(unix)]
use libc::WNOHANG;
#[cfg(unix)]
use libc::WNOWAIT;
#[cfg(unix)]
use libc::close as close_fd;
#[cfg(unix)]
use libc::fork;
#[cfg(unix)]
use libc::geteuid;
#[cfg(unix)]
use libc::getpgrp;
#[cfg(unix)]
use libc::kill;
#[cfg(unix)]
use libc::read as read_fd;
#[cfg(unix)]
use libc::siginfo_t;
#[cfg(unix)]
use libc::waitid;
use serde_json::from_slice;
use serde_json::to_vec_pretty;
use toml::Value as TomlValue;

use self::android_config::AndroidConfig;
use self::cargo_arguments::cargo_arguments;
use self::device_readiness::verify_device;
use self::device_readiness::wait_for_boot;
use self::device_readiness::wait_for_reconnect;
use self::execution_report::report_command;
use self::guest_recovery::clean_registered_guest;
#[cfg(unix)]
use self::identity::Identity;
#[cfg(unix)]
use self::launch_registered_child::launch_registered_child;
use self::registration::AndroidRegistration;
use crate::android_runner;
use crate::android_runner::RunnerContext;
use crate::backend::Backend;
use crate::executor::cancelled;
use crate::lease::Lease;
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

#[path = "android_backend/internal/android_config.rs"]
mod android_config;
// Implements durable guest workspace setup for AndroidBackend.
#[path = "android_backend/internal/bootstrap_guest.rs"]
mod bootstrap_guest;
#[path = "android_backend/internal/cargo_arguments.rs"]
mod cargo_arguments;
#[path = "android_backend/internal/device_readiness.rs"]
mod device_readiness;
#[path = "android_backend/internal/execution_report.rs"]
mod execution_report;
#[path = "android_backend/internal/guest_recovery.rs"]
mod guest_recovery;
#[path = "android_backend/internal/identity.rs"]
mod identity;
#[cfg(unix)]
#[path = "android_backend/internal/launch_registered_child.rs"]
mod launch_registered_child;
#[path = "android_backend/internal/android_registration.rs"]
mod registration;

/// Owns one Android build session and its selected emulator or device state.
pub(crate) struct AndroidBackend {
    /// Validated machine configuration, absent when Android is unconfigured.
    settings: Option<AndroidConfig>,
    /// Runner paths and device context established when the session starts.
    runner: Option<RunnerContext>,
    /// Spawned Emulator owner process, when this backend owns an AVD.
    emulator: Option<Child>,
    /// Lock preventing conflicting work on the selected device.
    lease: Option<Lease>,
    /// Whether this session created remote Android state that needs cleanup.
    remote_created: bool,
    /// Durable registration used to recover cleanup and owner shutdown.
    registration: Option<PathBuf>,
}

impl AndroidBackend {
    /// Parses only the Android machine table. Missing settings are
    /// unconfigured; unknown keys, ambiguous device selection and invalid
    /// API/ABI are errors.
    ///
    /// # Parameters
    ///
    /// * `table` — optional Android machine table to deserialize and validate.
    ///
    /// # Errors
    ///
    /// Returns an error when the table is malformed or violates an Android
    /// configuration constraint.
    ///
    /// # Returns
    ///
    /// A backend with validated settings, or an unconfigured backend when the
    /// table is absent.
    pub(crate) fn from_table(table: Option<&TomlValue>) -> Result<Self> {
        let settings = table
            .map(|table| {
                table
                    .clone()
                    .try_into::<AndroidConfig>()
                    .context("parse Android configuration")
            })
            .transpose()?;
        if let Some(settings) = &settings {
            validate_settings(settings)?;
        }
        Ok(Self {
            settings,
            runner: None,
            emulator: None,
            lease: None,
            remote_created: false,
            registration: None,
        })
    }

    /// Borrows validated settings or reports that Android is unconfigured.
    ///
    /// # Errors
    ///
    /// Returns an error when this backend has no Android settings.
    ///
    /// # Returns
    ///
    /// The validated Android settings borrowed from this backend.
    #[inline]
    fn settings(&self) -> Result<&AndroidConfig> {
        self.settings.as_ref().context("Android is unconfigured")
    }

    /// Resolves the configured NDK directory beneath the SDK root.
    ///
    /// # Errors
    ///
    /// Returns an error when Android is unconfigured.
    ///
    /// # Returns
    ///
    /// The configured NDK directory path.
    fn ndk(&self) -> Result<PathBuf> {
        let settings = self.settings()?;
        Ok(settings.sdk_root.join("ndk").join(&settings.ndk_version))
    }
    /// Resolves the host prebuilt LLVM toolchain directory within the NDK.
    ///
    /// # Errors
    ///
    /// Returns an error when Android is unconfigured.
    ///
    /// # Returns
    ///
    /// The host-specific prebuilt LLVM directory path.
    fn llvm(&self) -> Result<PathBuf> {
        Ok(self
            .ndk()?
            .join("toolchains/llvm/prebuilt")
            .join(if cfg!(target_os = "macos") {
                "darwin-x86_64"
            } else {
                "linux-x86_64"
            }))
    }

    /// Resolves the configured or environment-derived AVD storage directory.
    ///
    /// # Errors
    ///
    /// Returns an error when Android is unconfigured or neither the settings
    /// nor the host environment supplies an AVD home.
    ///
    /// # Returns
    ///
    /// The directory containing Android virtual devices.
    fn avd_home(&self) -> Result<PathBuf> {
        if let Some(path) = &self.settings()?.avd_home {
            return Ok(path.clone());
        }
        if let Some(path) = var_os("ANDROID_AVD_HOME") {
            return Ok(path.into());
        }
        Ok(PathBuf::from(var_os("HOME").context("HOME missing for Android AVD lookup")?).join(".android/avd"))
    }
    /// Resolves the ABI-specific Clang linker, selecting C++ mode when asked.
    ///
    /// # Parameters
    ///
    /// * `cxx` — whether to resolve the C++ linker instead of the C linker.
    ///
    /// # Errors
    ///
    /// Returns an error when Android settings are unavailable or the ABI is
    /// unsupported.
    ///
    /// # Returns
    ///
    /// The ABI-specific C or C++ linker path.
    fn linker(&self, cxx: bool) -> Result<PathBuf> {
        let settings = self.settings()?;
        let triple = if settings.abi == "armeabi-v7a" {
            "armv7a-linux-androideabi"
        } else {
            target(&settings.abi)?
        };
        Ok(self.llvm()?.join("bin").join(format!(
            "{triple}{}-{}",
            settings.api,
            if cxx { "clang++" } else { "clang" }
        )))
    }
    /// Resolves the NDK system library directory for the configured API and
    /// ABI.
    ///
    /// # Errors
    ///
    /// Returns an error when Android settings are unavailable or the ABI is
    /// unsupported.
    ///
    /// # Returns
    ///
    /// The configured API and ABI system library directory.
    fn system_dir(&self) -> Result<PathBuf> {
        let settings = self.settings()?;
        let triple = if settings.abi == "armeabi-v7a" {
            "arm-linux-androideabi"
        } else {
            target(&settings.abi)?
        };
        Ok(self
            .llvm()?
            .join("sysroot/usr/lib")
            .join(triple)
            .join(settings.api.to_string()))
    }
    /// Confirms required SDK/NDK tools and the configured target sysroot exist.
    ///
    /// # Errors
    ///
    /// Returns an error when a required tool, SDK property, or AVD setting is
    /// missing or inconsistent.
    fn check_tools(&self) -> Result<()> {
        let settings = self.settings()?;
        ensure!(
            cfg!(any(target_os = "linux", target_os = "macos")),
            "Android host is unsupported"
        );
        let properties = fs::read_to_string(self.ndk()?.join("source.properties"))
            .context("read configured NDK source.properties")?;
        ensure!(
            properties.lines().any(|line| line
                .split_once('=')
                .is_some_and(|(key, value)| key.trim() == "Pkg.Revision" && value.trim() == settings.ndk_version)),
            "configured Android NDK version mismatch"
        );
        for path in [
            settings.sdk_root.join("platform-tools/adb"),
            self.llvm()?.join("bin/llvm-readelf"),
            self.linker(false)?,
            self.linker(true)?,
            self.llvm()?.join("bin/llvm-ar"),
        ] {
            ensure!(path.is_file(), "configured Android tool missing: {}", path.display());
        }
        ensure!(
            self.system_dir()?.is_dir(),
            "NDK API/ABI system library directory missing"
        );
        let adb = Command::new(settings.sdk_root.join("platform-tools/adb"))
            .arg("version")
            .output()
            .context("probe adb version")?;
        ensure!(adb.status.success(), "configured adb version probe failed");
        if let Some(avd) = &settings.avd {
            self.check_avd(settings, avd)?;
        }
        Ok(())
    }

    /// Verifies the configured AVD executable, ABI, and system image API.
    ///
    /// # Parameters
    ///
    /// * `settings` — validated Android settings for the selected device.
    /// * `avd` — configured AVD name whose host image is checked.
    ///
    /// # Errors
    ///
    /// Returns an error when the emulator tools, AVD configuration, ABI, or
    /// system image API are missing or inconsistent.
    fn check_avd(&self, settings: &AndroidConfig, avd: &str) -> Result<()> {
        let emulator = settings.sdk_root.join("emulator/emulator");
        ensure!(emulator.is_file(), "configured Android emulator missing");
        for args in [["-version"].as_slice(), ["-accel-check"].as_slice()] {
            let output = Command::new(&emulator)
                .args(args)
                .output()
                .context("probe Android emulator/acceleration")?;
            ensure!(
                output.status.success(),
                "Android emulator {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let config = fs::read_to_string(self.avd_home()?.join(format!("{avd}.avd/config.ini")))
            .context("read configured AVD config.ini")?;
        let property = |key: &str| {
            config.lines().find_map(|line| {
                let (name, value) = line.split_once('=')?;
                (name.trim() == key).then_some(value.trim())
            })
        };
        ensure!(
            property("abi.type") == Some(settings.abi.as_str()),
            "AVD ABI does not match android.abi"
        );
        let image = property("image.sysdir.1").context("AVD image.sysdir.1 missing")?;
        let image_properties = fs::read_to_string(settings.sdk_root.join(image).join("source.properties"))
            .context("read Android image source.properties")?;
        ensure!(
            image_properties.lines().any(|line| line
                .split_once('=')
                .is_some_and(|(key, value)| key.trim() == "AndroidVersion.ApiLevel"
                    && value.trim().parse::<u32>().is_ok_and(|api| api >= settings.api))),
            "AVD image API is lower than Android compilation API"
        );
        Ok(())
    }
    /// Cancels active remote invocations when this session created them.
    ///
    /// # Errors
    ///
    /// Returns an error if local invocation state cannot be read or
    /// cancellation of a prepared invocation fails.
    fn cancel_invocations(&self) -> Result<()> {
        if !self.remote_created {
            return Ok(());
        }
        let Some(context) = &self.runner else {
            return Ok(());
        };
        let mut errors = Vec::new();
        for entry in fs::read_dir(&context.local_root)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() && entry.path().join("prepared").is_file() {
                let invocation = entry.file_name().to_string_lossy().into_owned();
                if let Err(error) =
                    android_runner::helper(context, "cancel", Some(&invocation), Duration::from_secs(15))
                {
                    errors.push(format!("{invocation}: {error:#}"));
                }
            }
        }
        ensure!(errors.is_empty(), "Android cancellation failed: {}", errors.join("; "));
        Ok(())
    }
}

impl AndroidBackend {
    /// Builds the supervisor helper used to gate and own an Android emulator.
    ///
    /// # Parameters
    ///
    /// * `runner` — paths and target information for this Android session.
    /// * `toolchain` — Rust toolchain used to compile the supervisor.
    ///
    /// # Errors
    ///
    /// Returns an error if source writing, compilation, or linker resolution
    /// fails.
    ///
    /// # Returns
    ///
    /// The compiled supervisor helper path.
    fn build_helper(&self, runner: &RunnerContext, toolchain: &str) -> Result<PathBuf> {
        let helper_source = runner.local_root.join("supervisor.rs");
        fs::write(
            &helper_source,
            concat!(
                include_str!("../android_device.rs"),
                "\n",
                include_str!("../android_device/internal/group_guard.rs"),
                "\n",
                include_str!("../android_device/internal/sig_info.rs"),
                "\n",
                include_str!("../android_device/internal/r_limit.rs"),
            ),
        )?;
        let helper_binary = runner.local_root.join("supervisor");
        let compiled = process::run(
            &ProcessSpec {
                argv: vec![
                    "rustc".into(),
                    "--edition=2024".into(),
                    "-O".into(),
                    "--target".into(),
                    runner.target.clone(),
                    "-C".into(),
                    format!("linker={}", self.linker(false)?.display()),
                    helper_source.to_string_lossy().into_owned(),
                    "-o".into(),
                    helper_binary.to_string_lossy().into_owned(),
                ],
                cwd: runner.local_root.clone(),
                env: BTreeMap::from([(OsString::from("RUSTUP_TOOLCHAIN"), OsString::from(toolchain))]),
                timeout: Duration::from_secs(120),
                stdout: runner.report_dir.join("android-helper-build.stdout.log"),
                stderr: runner.report_dir.join("android-helper-build.stderr.log"),
            },
            cancelled(),
        )?;
        ensure!(
            compiled.exit_code == Some(0) && !compiled.timed_out && !compiled.cancelled,
            "Android supervisor compilation failed; install Rust target {} for toolchain {}; see {}",
            runner.target,
            toolchain,
            compiled.stderr.display()
        );
        Ok(helper_binary)
    }

    /// Launches an owned AVD through the registered supervisor process.
    ///
    /// # Errors
    ///
    /// Returns an error if owner registration, launch, readiness, or startup
    /// confirmation fails.
    fn launch_owned(&mut self) -> Result<()> {
        #[cfg(not(unix))]
        {
            bail!("Android owner requires Unix");
        }
        #[cfg(unix)]
        {
            let path = self
                .registration
                .as_ref()
                .context("Android registration missing")?
                .clone();
            let generation = android_runner::random_hex(16)?;
            let registration = update_registration(&path, |value| {
                value.generation = generation;
                value.guard = None;
                value.emulator = None;
                value.anchor = None;
                value.owner_state = "intent".into();
                value.owned_stop_pending = true;
            })?;
            let child = Command::new(current_exe()?)
                .args(["android-owner", "--context"])
                .arg(&path)
                .stdin(Stdio::piped())
                .stdout(File::create(
                    registration.runner.report_dir.join("android-owner.stdout.log"),
                )?)
                .stderr(File::create(
                    registration.runner.report_dir.join("android-owner.stderr.log"),
                )?)
                .process_group(0)
                .spawn()?;
            self.emulator = Some(child);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let registered = read_registration(&path)?;
                let child = self.emulator.as_mut().context("Android owner handle missing")?;
                if registered
                    .guard
                    .as_ref()
                    .is_some_and(|identity| identity.pid == child.id())
                    && registered.owner_state == "owner_ready"
                {
                    child
                        .stdin
                        .as_mut()
                        .context("Android owner gate missing")?
                        .write_all(b"G")?;
                    return Ok(());
                }
                ensure!(!child_exited(child)?, "Android owner exited before launch permission");
                ensure!(Instant::now() < deadline, "Android owner registration timeout");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    /// Installs the supervisor helper on the selected remote Android device.
    ///
    /// # Errors
    ///
    /// Returns an error if device ownership cannot be verified or helper
    /// installation and registration updates fail.
    fn install_helper(&self) -> Result<()> {
        let path = self.registration.as_ref().context("Android registration missing")?;
        let registration = read_registration(path)?;
        let runner = self.runner.as_ref().context("Android session missing")?;
        let remote = android_runner::device_root(runner);
        // The marker exists before upload/chmod/init, so every later bootstrap
        // phase can retry.
        let verify = format!(
            "test ! -L {remote} && test ! -L {remote}/.owner && test \"$(cat {remote}/.owner)\" = {}",
            runner.token
        );
        android_runner::adb(runner, &["shell".into(), "-T".into(), verify], Duration::from_secs(10))?;
        let existing = runner.local_root.join("supervisor");
        let helper = if existing.is_file() {
            existing
        } else {
            self.build_helper(runner, &registration.toolchain)?
        };
        android_runner::adb(
            runner,
            &[
                "push".into(),
                helper.to_string_lossy().into_owned(),
                format!("{remote}/supervisor"),
            ],
            Duration::from_secs(120),
        )?;
        update_registration(path, |value| value.bootstrap = "helper_uploaded".into())?;
        android_runner::adb(
            runner,
            &["shell".into(), "-T".into(), format!("chmod 700 {remote}/supervisor")],
            Duration::from_secs(10),
        )?;
        android_runner::helper(runner, "init", None, Duration::from_secs(10))?;
        update_registration(path, |value| value.bootstrap = "ready".into())?;
        Ok(())
    }

    /// Builds the host environment and Cargo runner override for one suite.
    ///
    /// # Parameters
    ///
    /// * `runner` — configured Android target and session paths.
    /// * `context` — host run directory and toolchain for this execution.
    ///
    /// # Errors
    ///
    /// Returns an error if the runner context cannot be written, the current
    /// executable cannot be resolved, or linker paths cannot be constructed.
    ///
    /// # Returns
    ///
    /// The environment variables and TOML array value used to launch the
    /// Android Cargo runner.
    fn execution_environment(
        &self,
        runner: &RunnerContext,
        context: &SessionContext,
    ) -> Result<(BTreeMap<OsString, OsString>, String)> {
        let context_path = runner.local_root.join("cargo-context.json");
        android_runner::write_context(&context_path, runner)?;
        let executable = current_exe()?.canonicalize()?;
        let mut env = BTreeMap::from([
            (
                OsString::from("RS_INFRA_ANDROID_CONTEXT"),
                context_path.into_os_string(),
            ),
            (OsString::from("RUSTUP_TOOLCHAIN"), OsString::from(&context.toolchain)),
            (
                OsString::from("CARGO_TARGET_DIR"),
                context.host_run_dir.join("target-android").into_os_string(),
            ),
        ]);
        let target_key = runner.target.replace('-', "_");
        env.insert(
            OsString::from(format!("CARGO_TARGET_{}_LINKER", target_key.to_ascii_uppercase())),
            self.linker(false)?.into_os_string(),
        );
        // Cargo string runners split on spaces. Use its TOML array override for
        // paths containing spaces.
        let runner_array = TomlValue::Array(vec![
            TomlValue::String(executable.to_string_lossy().into_owned()),
            TomlValue::String("android-runner".into()),
        ])
        .to_string();
        let cc = self.linker(false)?;
        let cxx = self.linker(true)?;
        let ar = self.llvm()?.join("bin/llvm-ar");
        for suffix in [runner.target.clone(), target_key] {
            for (key, value) in [("CC", &cc), ("CXX", &cxx), ("AR", &ar)] {
                env.insert(OsString::from(format!("{key}_{suffix}")), value.as_os_str().to_owned());
            }
        }
        Ok((env, runner_array))
    }
}

impl Backend for AndroidBackend {
    /// Reports whether the Android toolchain and selected device are available.
    ///
    /// # Returns
    ///
    /// Always returns a capability assessment in `Ok`. Tool probe failures are
    /// represented as `Capability::Broken`.
    fn probe(&self) -> Result<Capability> {
        if self.settings.is_none() {
            return Ok(Capability::Unconfigured(
                "Android SDK/NDK and fixed serial or AVD are not configured".into(),
            ));
        }
        match self.check_tools() {
            Ok(()) => Ok(Capability::Ready),
            Err(error) => Ok(Capability::Broken(format!("{error:#}"))),
        }
    }

    /// Starts the selected Android session and prepares its build environment.
    ///
    /// Acquires a device lease, records recovery state, and starts an emulator
    /// only when an owned AVD is configured. If setup fails after the lease is
    /// acquired, the backend retains it until shutdown or drop.
    ///
    /// # Parameters
    ///
    /// * `context` — host run paths and toolchain information for this session.
    ///
    /// # Errors
    ///
    /// Returns an error if validation, device setup, or session initialization
    /// fails.
    ///
    /// # Returns
    ///
    /// The Android environment information for the started session.
    fn start(&mut self, context: &SessionContext) -> Result<EnvironmentInfo> {
        self.check_tools()?;
        let settings = self.settings()?.clone();
        let serial = settings
            .serial
            .clone()
            .unwrap_or_else(|| format!("emulator-{}", settings.emulator_port));
        let storage = context
            .host_run_dir
            .parent()
            .and_then(Path::parent)
            .context("Android run storage root unavailable")?;
        self.lease = Some(Lease::acquire(storage, &format!("android:{serial}"))?);
        let local_root = context
            .host_run_dir
            .join(format!("android-{}", android_runner::random_hex(8)?));
        fs::create_dir(&local_root)?;
        let mut system_libraries = Vec::new();
        for entry in fs::read_dir(self.system_dir()?)? {
            let entry = entry?;
            if entry.path().extension().is_some_and(|extension| extension == "so") {
                system_libraries.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        let runner = RunnerContext {
            protocol_version: 1,
            run_id: format!("{}-{}", context.run_id.0, android_runner::random_hex(8)?),
            token: android_runner::random_hex(32)?,
            serial,
            adb: settings.sdk_root.join("platform-tools/adb"),
            readelf: self.llvm()?.join("bin/llvm-readelf"),
            ndk_libraries: self
                .system_dir()?
                .parent()
                .context("NDK library root missing")?
                .to_path_buf(),
            system_libraries,
            target: target(&settings.abi)?.to_owned(),
            local_root: local_root.clone(),
            report_dir: context.report_dir.clone(),
            project_root: context.snapshot_root.join(&context.project_relative),
            data: Vec::new(),
            timeout_seconds: 60,
        };
        self.runner = Some(runner.clone());
        let registration_path = registration_path(&context.report_dir);
        android_runner::write_context(&context.report_dir.join("android-session.json"), &runner)?;
        save_registration(
            &registration_path,
            &AndroidRegistration {
                version: 1,
                storage_root: storage.to_path_buf(),
                owner_state: "intent".into(),
                runner: runner.clone(),
                settings: settings.clone(),
                toolchain: context.toolchain.clone(),
                owned: settings.avd.is_some(),
                owned_stop_pending: settings.avd.is_some(),
                guest_cleanup_pending: false,
                bootstrap: "not_started".into(),
                generation: android_runner::random_hex(16)?,
                guard: None,
                emulator: None,
                anchor: None,
            },
        )?;
        self.registration = Some(registration_path);
        if settings.avd.is_some() {
            ensure!(
                android_runner::adb(&runner, &["get-state".into()], Duration::from_secs(5)).is_err(),
                "configured owned Emulator serial is already active; use android.serial to borrow"
            );
            self.launch_owned()?;
        }
        wait_for_boot(&runner, self.emulator.as_ref(), settings.boot_timeout_seconds)?;
        let (device_abi, device_api) = verify_device(&runner, &settings)?;
        self.bootstrap_guest(&runner, &context.toolchain)?;
        Ok(EnvironmentInfo {
            platform: Platform::Android,
            target: runner.target,
            os_version: format!("Android API {device_api}"),
            filesystem: "Android native shell filesystem (/data/local/tmp); APK permissions not exercised".into(),
            versions: BTreeMap::from([
                ("ndk".into(), settings.ndk_version),
                ("abi".into(), device_abi),
                ("serial".into(), runner.serial),
                ("compile_api".into(), settings.api.to_string()),
            ]),
        })
    }

    /// Builds and executes a suite on the configured Android target.
    ///
    /// # Parameters
    ///
    /// * `suite` — suite timeout, target, requirements, and test data.
    /// * `context` — host paths and toolchain information for the execution.
    ///
    /// # Errors
    ///
    /// Returns an error if the suite is invalid or its Android invocation
    /// fails.
    ///
    /// # Returns
    ///
    /// One execution result for each attempted suite item, in execution order.
    fn execute(&mut self, suite: &SuiteSpec, context: &SessionContext) -> Result<Vec<ExecutionResult>> {
        let settings = self.settings()?.clone();
        let mut runner = self.runner.clone().context("Android not started")?;
        validate_suite(suite, &runner)?;
        runner.timeout_seconds = suite.timeout_seconds;
        runner.data = suite.data.clone();
        let (env, runner_array) = self.execution_environment(&runner, context)?;
        let mut results = Vec::new();
        let execution = (|| -> Result<()> {
            for (index, command) in suite.commands.iter().enumerate() {
                let argv = cargo_arguments(
                    command.argv.clone(),
                    &settings.cargo,
                    &runner.target,
                    &context.host_run_dir,
                    &runner_array,
                )?;
                let cwd = runner.project_root.join(&command.cwd).canonicalize()?;
                ensure!(
                    cwd.starts_with(&context.snapshot_root),
                    "Android command cwd escaped source snapshot"
                );
                let previous: BTreeSet<_> = fs::read_dir(&context.report_dir)?
                    .map(|entry| entry.map(|entry| entry.path()))
                    .collect::<IoResult<_>>()?;
                let result = process::run(
                    &ProcessSpec {
                        argv,
                        cwd,
                        env: env.clone(),
                        timeout: Duration::from_secs(suite.timeout_seconds),
                        stdout: context.report_dir.join(format!("{}-{index}.stdout.log", suite.id)),
                        stderr: context.report_dir.join(format!("{}-{index}.stderr.log", suite.id)),
                    },
                    cancelled(),
                )?;
                if result.timed_out || result.cancelled {
                    self.cancel_invocations()?;
                }
                report_command(&context.report_dir, &previous, index, &result)?;
                let failed = result.exit_code != Some(0) || result.timed_out || result.cancelled;
                results.push(result);
                if failed {
                    break;
                }
            }
            Ok(())
        })();
        execution.map_err(|error| with_completed_results(error, &results))?;
        Ok(results)
    }

    /// Removes remote session artifacts and reports cleanup outcomes.
    ///
    /// # Parameters
    ///
    /// * `_context` — backend context retained for the shared lifecycle
    ///   contract.
    ///
    /// # Errors
    ///
    /// Returns an error if cancellation or cleanup setup fails; remote cleanup
    /// failures are represented in the returned report.
    ///
    /// # Returns
    ///
    /// Cleanup details, including any remote paths and errors that remain.
    fn cleanup(&mut self, _context: &SessionContext) -> Result<CleanupReport> {
        if !self.remote_created {
            return Ok(CleanupReport::default());
        }
        if let Some(path) = &self.registration
            && read_registration(path)?.bootstrap != "ready"
        {
            self.install_helper()?;
        }
        self.cancel_invocations()?;
        let runner = self.runner.as_ref().context("Android session missing")?;
        match android_runner::helper(runner, "clean", None, Duration::from_secs(30)) {
            Ok(()) => {
                self.remote_created = false;
                if let Some(path) = &self.registration {
                    update_registration(path, |value| {
                        value.guest_cleanup_pending = false;
                        value.bootstrap = "cleaned".into();
                    })?;
                }
                fs::write(
                    runner.report_dir.join("android-session.cleaned"),
                    b"device cleanup confirmed\n",
                )?;
                Ok(CleanupReport::default())
            }
            Err(error) => Ok(CleanupReport {
                remaining: vec![PathBuf::from(android_runner::device_root(runner))],
                errors: vec![format!("Android cleanup pending: {error:#}")],
                ..CleanupReport::default()
            }),
        }
    }

    /// Cancels active work and confirms shutdown of any owned emulator.
    ///
    /// Releases the device lease after the cancellation and shutdown attempts,
    /// even when either attempt fails.
    ///
    /// # Errors
    ///
    /// Returns an error if cancellation or owned-process shutdown cannot be
    /// confirmed.
    fn stop(&mut self) -> Result<()> {
        let cancellation = self.cancel_invocations();
        let stopped = if let Some(path) = &self.registration {
            stop_registration(path, self.emulator.as_mut())
        } else {
            Ok(())
        };
        if let Some(mut guard) = self.emulator.take()
            && child_exited(&guard).unwrap_or(false)
        {
            let _ = guard.wait();
        }
        self.lease.take();
        cancellation?;
        stopped
    }
}

/// Maps a configured Android ABI name to its Rust target triple.
///
/// # Parameters
///
/// * `abi` — Android ABI identifier from the validated configuration.
///
/// # Errors
///
/// Returns an error when `abi` is not supported.
///
/// # Returns
///
/// The Rust target triple corresponding to `abi`.
fn target(abi: &str) -> Result<&'static str> {
    match abi {
        "x86_64" => Ok("x86_64-linux-android"),
        "arm64-v8a" => Ok("aarch64-linux-android"),
        "armeabi-v7a" => Ok("armv7-linux-androideabi"),
        "x86" => Ok("i686-linux-android"),
        _ => bail!("unsupported Android ABI {abi}"),
    }
}

/// Validates machine settings before the backend acquires a device lease.
///
/// # Parameters
///
/// * `settings` — deserialized Android settings with defaults applied.
///
/// # Errors
///
/// Returns an error for invalid SDK paths, device selection, tool settings,
/// or unsupported target settings.
fn validate_settings(settings: &AndroidConfig) -> Result<()> {
    ensure!(settings.sdk_root.is_absolute(), "android.sdk_root must be absolute");
    ensure!(
        android_runner::valid_id(&settings.ndk_version)
            || settings
                .ndk_version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
        "invalid Android NDK version"
    );
    ensure!(
        settings.serial.is_some() != settings.avd.is_some(),
        "configure exactly one of android.serial (borrowed) or android.avd (owned)"
    );
    ensure!(
        settings.serial.as_deref().is_none_or(android_runner::valid_serial),
        "invalid Android serial"
    );
    ensure!(
        settings.avd.as_deref().is_none_or(|name| {
            !name.is_empty()
                && name.len() <= 100
                && !name.starts_with('-')
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        }),
        "invalid Android AVD name"
    );
    ensure!(
        settings.avd_home.as_ref().is_none_or(|path| path.is_absolute()),
        "android.avd_home must be absolute"
    );
    ensure!(
        (21..=35).contains(&settings.api),
        "Android API must be in tested NDK range 21..=35"
    );
    ensure!(
        (5554..=5682).contains(&settings.emulator_port) && settings.emulator_port.is_multiple_of(2),
        "Android emulator_port must be an even console port 5554..=5682"
    );
    ensure!(
        (1..=3600).contains(&settings.boot_timeout_seconds),
        "Android boot timeout must be in 1..=3600 seconds"
    );
    ensure!(!settings.cargo.is_empty(), "Android cargo program missing");
    target(&settings.abi)?;
    Ok(())
}

/// Validates suite settings against the configured Android execution target.
///
/// # Parameters
///
/// * `suite` — suite timeout, target, and requested capabilities.
/// * `runner` — configured target against which the suite is checked.
///
/// # Errors
///
/// Returns an error when the timeout, target, or requirements are unsupported.
///
/// # Returns
///
/// Success when all suite settings are supported by the Android target.
fn validate_suite(suite: &SuiteSpec, runner: &RunnerContext) -> Result<()> {
    ensure!(
        (1..=86400).contains(&suite.timeout_seconds),
        "Android suite timeout must be in 1..=86400 seconds"
    );
    ensure!(
        suite.target.as_ref().is_none_or(|value| value == &runner.target),
        "suite target does not match configured Android ABI target {}",
        runner.target
    );
    for requirement in &suite.requirements {
        ensure!(
            ["native-shell", "writable-tmpdir"].contains(&requirement.as_str()),
            "unsupported Android requirement {requirement}; cross-target doctests are unsupported"
        );
    }
    Ok(())
}

/// Cancels registered device tests and stops provably owned Emulator instances,
/// preserving guest and host artifacts and keeping borrowed devices running.
/// Unconfirmed cancellation on borrowed devices or unknown owned process
/// identities return errors so durable recovery obligations remain pending.
///
/// # Parameters
///
/// * `report_dir` — directory containing durable per-run Android registrations.
/// * `_table` — retained configuration argument; recovery uses saved settings.
///
/// # Errors
///
/// Returns an error if cancellation or confirmed owned-process shutdown fails.
///
/// # Returns
///
/// Success when all pending cancellation and owned-process shutdown obligations
/// are confirmed.
pub(crate) fn recover_stop(report_dir: &Path, _table: Option<&TomlValue>) -> Result<()> {
    if !report_dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(report_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = registration_path(&entry.path());
        if path.exists() {
            let registration = read_registration(&path)?;
            let value = TomlValue::try_from(&registration.settings)?;
            let mut backend = AndroidBackend::from_table(Some(&value))?;
            backend.runner = Some(registration.runner.clone());
            backend.remote_created = registration.bootstrap != "cleaned";
            backend.lease = Some(Lease::acquire(
                &registration.storage_root,
                &format!("android:{}", registration.runner.serial),
            )?);
            let cancellation = backend.cancel_invocations();
            let stopped = stop_registration(&path, None);
            // Confirmed owned shutdown also proves its tests stopped when the
            // transport disappeared before cancellation could acknowledge it.
            if registration.owned && stopped.is_ok() {
                continue;
            }
            match (cancellation, stopped) {
                (Ok(()), Ok(())) => {}
                (Err(cancel), Err(stop)) => {
                    bail!("Android test cancellation: {cancel:#}; environment stop: {stop:#}")
                }
                (Err(error), _) | (_, Err(error)) => return Err(error),
            }
        }
    }
    Ok(())
}

/// Recovers registered guest cleanup and then independently confirms owned
/// stop. A recorded owned AVD is relaunched through the same gated owner as
/// normal runs. Borrowed devices are never started or stopped by this path.
///
/// # Parameters
///
/// * `report_dir` — directory containing durable per-run Android registrations.
/// * `_table` — retained configuration argument; recovery uses saved settings.
///
/// # Errors
///
/// Returns an error if owned shutdown or pending guest cleanup cannot complete.
///
/// # Returns
///
/// Success when every recorded environment has completed its pending cleanup.
pub(crate) fn recover_cleanup(report_dir: &Path, _table: Option<&TomlValue>) -> Result<()> {
    if !report_dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(report_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = registration_path(&entry.path());
        if !path.exists() {
            continue;
        }
        stop_registration(&path, None)?;
        let mut registration = read_registration(&path)?;
        if !registration.guest_cleanup_pending {
            continue;
        }
        let scratch = entry
            .path()
            .join(format!("android-recovery-{}", android_runner::random_hex(8)?));
        fs::create_dir(&scratch)?;
        registration = update_registration(&path, |value| value.runner.local_root = scratch)?;
        let value = TomlValue::try_from(&registration.settings)?;
        let mut backend = AndroidBackend::from_table(Some(&value))?;
        backend.runner = Some(registration.runner.clone());
        backend.registration = Some(path.clone());
        backend.remote_created = true;
        backend.lease = Some(Lease::acquire(
            &registration.storage_root,
            &format!("android:{}", registration.runner.serial),
        )?);
        let cleaned = (|| -> Result<()> {
            if registration.owned {
                ensure!(
                    android_runner::adb(&registration.runner, &["get-state".into()], Duration::from_secs(5)).is_err(),
                    "recorded owned serial is occupied by an unowned environment"
                );
                backend.launch_owned()?;
            }
            wait_for_reconnect(&registration.runner, registration.settings.boot_timeout_seconds)?;
            clean_registered_guest(&mut backend, &path, &registration)
        })();
        let stopped = backend.stop();
        match (cleaned, stopped) {
            (Ok(()), Ok(())) => {}
            (Err(clean), Err(stop)) => {
                bail!("Android guest cleanup: {clean:#}; environment stop: {stop:#}")
            }
            (Err(error), _) | (_, Err(error)) => return Err(error),
        }
    }
    Ok(())
}

/// Builds the durable registration filename within a run directory.
///
/// # Parameters
///
/// * `directory` — run directory that owns the registration record.
///
/// # Returns
///
/// The path to the Android environment registration file.
#[must_use]
fn registration_path(directory: &Path) -> PathBuf {
    directory.join("android-environment.json")
}

/// Creates restrictive open options for private registration and lock files.
///
/// # Returns
///
/// Read/write options with Unix-only owner permissions and no-follow behavior.
#[must_use]
#[inline]
fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        options.mode(0o600).custom_flags(O_NOFOLLOW);
    }
    options
}
/// Reads and validates a bounded, private Android registration record.
///
/// # Parameters
///
/// * `path` — registration file to read.
///
/// # Errors
///
/// Returns an error if the file is inaccessible, oversized, or invalid.
///
/// # Returns
///
/// The validated durable registration record.
fn read_registration(path: &Path) -> Result<AndroidRegistration> {
    let mut file = private_options()
        .open(path)
        .context("open private Android environment registration")?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= 1024 * 1024,
        "invalid Android environment registration"
    );
    #[cfg(unix)]
    {
        ensure!(
            metadata.permissions().mode() & 0o077 == 0 && metadata.uid() == unsafe { geteuid() },
            "Android registration must be private and locally owned"
        );
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let value: AndroidRegistration = from_slice(&bytes)?;
    ensure!(
        value.version == 1 && android_runner::valid_id(&value.runner.run_id),
        "invalid Android environment registration version/identity"
    );
    Ok(value)
}
/// Atomically writes a registration record and synchronizes its directory.
///
/// # Parameters
///
/// * `path` — destination registration file.
/// * `registration` — state to serialize and persist.
///
/// # Errors
///
/// Returns an error if serialization, writing, synchronization, or replacement
/// fails.
fn save_registration(path: &Path, registration: &AndroidRegistration) -> Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", android_runner::random_hex(8)?));
    let mut file = private_options().create_new(true).open(&temporary)?;
    file.write_all(&to_vec_pretty(registration)?)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    File::open(path.parent().context("registration parent missing")?)?.sync_all()?;
    Ok(())
}
/// Locks the record, applies one update, and persists the resulting state.
///
/// # Parameters
///
/// * `path` — registration file to lock and update.
/// * `change` — mutation applied to the loaded registration while the record
///   lock is held.
///
/// # Errors
///
/// Returns an error if locking, reading, or persisting the registration fails.
///
/// # Returns
///
/// The updated registration after it has been durably saved.
fn update_registration(path: &Path, change: impl FnOnce(&mut AndroidRegistration)) -> Result<AndroidRegistration> {
    let lock = private_options()
        .create(true)
        .truncate(false)
        .open(path.with_extension("record-lock"))?;
    lock.lock_exclusive()?;
    let mut value = read_registration(path)?;
    change(&mut value);
    save_registration(path, &value)?;
    Ok(value)
}
/// Persists a stop request tagged with the registration generation.
///
/// # Parameters
///
/// * `path` — registration file whose owner should stop.
/// * `registration` — current state used to tag the request.
///
/// # Errors
///
/// Returns an error if the request cannot be written or synchronized.
fn stop_request(path: &Path, registration: &AndroidRegistration) -> Result<()> {
    let mut file = private_options()
        .create(true)
        .truncate(true)
        .open(path.with_extension("stop"))?;
    file.write_all(registration.generation.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

/// Observes child exit without reaping it, preserving its process-group
/// identity.
///
/// # Parameters
///
/// * `child` — owned child process to observe without reaping.
///
/// # Errors
///
/// Returns an error if the operating system cannot query the child state.
///
/// # Returns
///
/// Whether the unreaped child has exited.
#[cfg(unix)]
fn child_exited(child: &Child) -> Result<bool> {
    let mut info: siginfo_t = unsafe { zeroed() };
    // SAFETY: WNOWAIT observes our unreaped child while preserving its PID and
    // group identity.
    ensure!(
        unsafe { waitid(P_PID, child.id(), &mut info, WNOHANG | WEXITED | WNOWAIT) } == 0,
        "observe owned Android process: {}",
        IoError::last_os_error()
    );
    Ok(unsafe { info.si_pid() } != 0)
}

/// Reports that Android owner process observation is unavailable on this host.
///
/// # Parameters
///
/// * `_child` — child handle retained for the platform-independent call site.
///
/// # Errors
///
/// Always returns an error because Android ownership requires a Unix host.
///
/// # Returns
///
/// This function does not return a value successfully on non-Unix hosts.
#[cfg(not(unix))]
fn child_exited(_child: &Child) -> Result<bool> {
    bail!("Android owner requires a Unix host")
}
/// Signals the child's process group while tolerating an already exited group.
///
/// # Parameters
///
/// * `child` — unreaped child identifying the process group.
/// * `signal` — Unix signal to send to the group.
///
/// # Errors
///
/// Returns an error if signaling fails for a reason other than an exited group.
#[cfg(unix)]
fn signal_child_group(child: &Child, signal: i32) -> Result<()> {
    // SAFETY: this child remains unreaped until every group operation and
    // confirmation completes.
    if unsafe { kill(-(child.id() as i32), signal) } != 0 {
        let error = IoError::last_os_error();
        ensure!(
            error.raw_os_error() == Some(ESRCH),
            "signal owned Android group: {error}"
        );
    }
    Ok(())
}
/// Requests graceful emulator shutdown, then confirms and reaps its process
/// group.
///
/// # Parameters
///
/// * `child` — owned emulator process handle.
/// * `runner` — runner context used to confirm device shutdown.
///
/// # Errors
///
/// Returns an error if shutdown cannot be confirmed or the process cannot be
/// reaped.
///
/// # Returns
///
/// Whether force was required to stop the emulator process group.
#[cfg(unix)]
fn finish_emulator(child: &mut Child, runner: &RunnerContext) -> Result<bool> {
    let mut forced = false;
    if !child_exited(child)? {
        if android_runner::adb(
            runner,
            &["shell".into(), "-T".into(), "sync".into()],
            Duration::from_secs(15),
        )
        .is_err()
        {
            forced = true;
        }
        let _ = android_runner::adb(runner, &["emu".into(), "kill".into()], Duration::from_secs(10));
        let deadline = Instant::now() + Duration::from_secs(15);
        while !child_exited(child)? && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        if !child_exited(child)? {
            forced = true;
            signal_child_group(child, SIGTERM)?;
            thread::sleep(Duration::from_millis(100));
        }
    }
    signal_child_group(child, SIGKILL)?;
    process::wait_unix_group_stopped(child.id() as i32, Duration::from_secs(10))?;
    child.wait()?;
    Ok(forced)
}

/// Runs the registered owner or its child stage. Each stage waits for a private
/// pipe gate, and the process identities are persisted before Emulator exec.
///
/// # Parameters
///
/// * `path` — private durable registration consumed by the owner process.
/// * `child_mode` — whether to launch the registered Emulator as the child
///   stage.
///
/// # Errors
///
/// Returns an error when registration, process identity, launch, or confirmed
/// shutdown cannot be completed.
///
/// # Returns
///
/// The owner process exit code after the requested lifecycle stage completes.
pub(crate) fn emulator_owner(path: &Path, child_mode: bool) -> Result<i32> {
    #[cfg(not(unix))]
    {
        let _ = (path, child_mode);
        bail!("Android owner requires a Unix host");
    }
    #[cfg(unix)]
    {
        let registration = read_registration(path)?;
        ensure!(registration.owned, "borrowed Android environments cannot run an owner");
        if child_mode {
            return exec_registered_emulator(path, &registration);
        }
        let lease = private_options()
            .create(true)
            .truncate(false)
            .open(path.with_extension("guard-lease"))?;
        lease.try_lock_exclusive().context("Android owner lease is active")?;
        let identity = Identity::current(id())?;
        update_registration(path, |value| {
            value.guard = Some(identity);
            value.owner_state = "owner_ready".into();
            value.owned_stop_pending = true;
        })?;
        let mut gate = [0_u8; 1];
        if stdin().read_exact(&mut gate).is_err() || gate != *b"G" {
            update_registration(path, |value| value.owned_stop_pending = false)?;
            return Ok(0);
        }
        let mut child = launch_registered_child(path, &registration)?;
        let (eof_tx, eof_rx) = channel();
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdin().read_to_end(&mut bytes);
            let _ = eof_tx.send(());
        });
        loop {
            if child_exited(&child)?
                || eof_rx.try_recv().is_ok()
                || fs::read_to_string(path.with_extension("stop")).is_ok_and(|value| value == registration.generation)
            {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let forced = finish_emulator(&mut child, &registration.runner)?;
        update_registration(path, |value| {
            value.owned_stop_pending = false;
            value.owner_state = "stopped".into();
        })?;
        ensure!(!forced, "owned Android shutdown required force or failed device sync");
        Ok(0)
    }
}

/// Waits for the owner gate and replaces this process with the Emulator.
/// A lifetime anchor retains the group's identity and stops it on pipe EOF.
///
/// # Parameters
///
/// * `path` — durable record in which the anchor identity is stored.
/// * `registration` — settings used to configure the Emulator command.
///
/// # Returns
///
/// Returns zero if the owner gate never grants permission. A successful
/// process replacement does not return.
///
/// # Errors
///
/// Returns an error if the lifetime anchor cannot be created or registered,
/// or if the Emulator command cannot be built or executed.
#[cfg(unix)]
fn exec_registered_emulator(path: &Path, registration: &AndroidRegistration) -> Result<i32> {
    let mut gate = [0_u8; 1];
    if stdin().read_exact(&mut gate).is_err() || gate != *b"G" {
        return Ok(0);
    }
    // The anchor inherits the lifetime pipe. After fork it uses only
    // async-signal-safe operations until it exits.
    let anchor = unsafe { fork() };
    ensure!(anchor >= 0, "fork Android lifetime anchor");
    if anchor == 0 {
        unsafe {
            close_fd(1);
            close_fd(2);
            let mut byte = 0_u8;
            while read_fd(0, (&mut byte as *mut u8).cast(), 1) > 0 {}
            kill(-getpgrp(), SIGKILL);
            exit_child(71);
        }
    }
    let anchor_identity = Identity::current(anchor as u32)?;
    update_registration(path, |value| value.anchor = Some(anchor_identity))?;
    let mut command = emulator_command(registration)?;
    command.stdin(Stdio::null());
    Err(command.exec()).context("exec registered Android Emulator")
}

/// Constructs the Emulator command from the persisted AVD settings.
///
/// # Parameters
///
/// * `registration` — persisted settings and runner state for the owned AVD.
///
/// # Errors
///
/// Returns an error if the AVD setting is absent or command construction fails.
///
/// # Returns
///
/// The command configured to launch the registered Android Emulator.
#[cfg(unix)]
fn emulator_command(registration: &AndroidRegistration) -> Result<Command> {
    let settings = &registration.settings;
    let avd = settings.avd.as_deref().context("registered AVD missing")?;
    let mut command = Command::new(settings.sdk_root.join("emulator/emulator"));
    command
        .args([
            "-avd",
            avd,
            "-port",
            &settings.emulator_port.to_string(),
            "-no-window",
            "-no-audio",
            "-no-snapshot",
            "-accel",
            "on",
            "-gpu",
            "software",
        ])
        .env(
            "ANDROID_AVD_HOME",
            settings
                .avd_home
                .clone()
                .or_else(|| var_os("ANDROID_AVD_HOME").map(PathBuf::from))
                .or_else(|| var_os("HOME").map(|home| PathBuf::from(home).join(".android/avd")))
                .context("registered AVD home missing")?,
        );
    Ok(command)
}

/// Requests owned shutdown and waits until all registered process identities
/// exit.
///
/// # Parameters
///
/// * `path` — durable registration to stop.
/// * `handle` — optional in-process owner process handle.
///
/// # Errors
///
/// Returns an error if shutdown cannot be confirmed or a recorded process
/// remains.
fn stop_registration(path: &Path, mut handle: Option<&mut Child>) -> Result<()> {
    let registration = read_registration(path)?;
    if !registration.owned {
        return Ok(());
    }
    stop_request(path, &registration)?;
    if let Some(child) = handle.as_deref_mut() {
        drop(child.stdin.take());
    }
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        let current = read_registration(path)?;
        let mut alive = false;
        for identity in [&current.guard, &current.emulator, &current.anchor]
            .into_iter()
            .flatten()
        {
            match identity.alive() {
                Some(value) => alive |= value,
                None => bail!("owned Android process identity cannot be established; stop remains pending"),
            }
        }
        if !alive {
            #[cfg(unix)]
            if let Some(identity) = &current.emulator {
                process::wait_unix_group_stopped(identity.pid as i32, Duration::ZERO)?;
            }
            update_registration(path, |value| {
                value.owned_stop_pending = false;
                value.owner_state = "stopped".into();
            })?;
            if let Some(child) = handle.as_deref_mut() {
                let status = child.wait()?;
                ensure!(status.success(), "Android owner reported shutdown failure: {status}");
            }
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "owned Android environment stop unconfirmed; owned_stop_pending retained"
        );
        thread::sleep(Duration::from_millis(20));
    }
}
