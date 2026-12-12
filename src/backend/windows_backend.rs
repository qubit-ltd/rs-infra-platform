// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! QEMU/KVM Windows lifecycle and fixed-command SSH guest transport.

#[path = "windows/internal/mod.rs"]
mod internal;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::fs::File;
use std::io::Read;
use std::io::Write;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
#[cfg(target_os = "linux")]
use std::os::fd::FromRawFd;
#[cfg(target_os = "linux")]
use std::os::fd::OwnedFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use anyhow::ensure;
use cap_fs_ext::DirExt;
use cap_fs_ext::FollowSymlinks;
use cap_fs_ext::OpenOptionsFollowExt;
use cap_std::fs::OpenOptions;
#[cfg(target_os = "linux")]
use libc::POLLIN;
#[cfg(target_os = "linux")]
use libc::SIGKILL;
#[cfg(target_os = "linux")]
use libc::SYS_pidfd_open;
#[cfg(target_os = "linux")]
use libc::SYS_pidfd_send_signal;
#[cfg(target_os = "linux")]
use libc::ioctl;
#[cfg(target_os = "linux")]
use libc::poll;
#[cfg(target_os = "linux")]
use libc::pollfd;
#[cfg(target_os = "linux")]
use libc::siginfo_t;
#[cfg(target_os = "linux")]
use libc::syscall;
use serde_json::Value;
use serde_json::from_reader;
use serde_json::from_slice;
use serde_json::from_value;
use serde_json::json;
use serde_json::to_vec;
use sha2::Digest;
use sha2::Sha256;
use toml::Value as TomlValue;

use self::internal::OwnedVm;
use self::internal::Session;
use self::internal::Settings;
use self::internal::StopGuard;
use self::internal::qmp;
use crate::backend::Backend;
use crate::guest::CHUNK;
use crate::guest::MAX_FRAME;
use crate::guest::Request;
use crate::guest::Response;
use crate::guest::VERSION;
use crate::lease::Lease;
use crate::model::Capability;
use crate::model::CleanupPolicy;
use crate::model::CleanupReport;
use crate::model::EnvironmentInfo;
use crate::model::ExecutionResult;
use crate::model::SessionContext;
use crate::model::SuiteSpec;
use crate::process;
use crate::process::ProcessSpec;
use crate::run_store::secure_dir;
use crate::transfer;

/// Owns only QEMU children it created; a connected preexisting instance is
/// borrowed.
pub(crate) struct WindowsBackend {
    /// Parsed configuration, absent when the backend is intentionally
    /// unconfigured.
    settings: Option<Settings>,
    /// Live QEMU child created by this backend, if it owns the VM.
    child: Option<Child>,
    /// Exclusive lease protecting the configured QMP socket directory.
    lease: Option<Lease>,
    /// Guest authentication token reused for this run's requests.
    token: String,
    /// Monotonic suffix preventing request ID collisions within this backend.
    sequence: AtomicU64,
    /// Run context needed to persist lifecycle state during shutdown.
    context: Option<SessionContext>,
    /// Whether the guest may have registered artifacts requiring cleanup.
    prepared: bool,
    /// Identity of the QEMU process created by this backend, when known.
    owned: Option<OwnedVm>,
    /// Whether shutdown of the owned VM must be completed or recovered.
    owned_stop_pending: bool,
}

impl WindowsBackend {
    /// Parses the strict local `[windows]` schema; absent configuration remains
    /// unconfigured. Invalid aliases, resource limits, socket locations, or
    /// unknown keys return errors.
    ///
    /// # Parameters
    ///
    /// * `table` — Optional TOML value for the `[windows]` configuration.
    ///
    /// # Returns
    ///
    /// A backend with validated settings, or an unconfigured backend when
    /// `None` is supplied.
    ///
    /// # Errors
    ///
    /// Returns an error when deserialization or any configuration constraint
    /// fails.
    pub(crate) fn from_table(table: Option<&TomlValue>) -> Result<Self> {
        let settings: Option<Settings> = table
            .cloned()
            .map(TomlValue::try_into)
            .transpose()
            .context("invalid [windows] configuration")?;
        if let Some(settings) = &settings {
            settings.validate()?;
        }
        Ok(Self {
            settings,
            child: None,
            lease: None,
            token: String::new(),
            sequence: AtomicU64::new(0),
            context: None,
            prepared: false,
            owned: None,
            owned_stop_pending: false,
        })
    }

    /// Acquires the dedicated socket lease and records this run's recovery
    /// context.
    ///
    /// # Parameters
    ///
    /// * `context` — Run paths and identity to persist for recovery.
    ///
    /// # Returns
    ///
    /// The validated settings for the acquired VM.
    ///
    /// # Errors
    ///
    /// Returns an error if configuration, the socket lease, or durable state is
    /// invalid.
    fn acquire_vm(&mut self, context: &SessionContext) -> Result<Settings> {
        ensure!(self.context.is_none(), "Windows backend already started");
        let settings = self.settings.as_ref().context("Windows is unconfigured")?.clone();
        let parent = settings.qmp_socket.parent().context("QMP socket parent")?;
        let socket_dir = secure_dir(parent, true)?;
        const MARKER: &str = ".rs-infra-platform-qmp";
        match crate::run_store::read_nofollow(&socket_dir, MARKER) {
            Ok(bytes) => ensure!(bytes == b"windows-qmp-v1\n", "QMP directory marker mismatch"),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                ensure!(
                    socket_dir.entries()?.next().is_none(),
                    "refusing nonempty unmarked QMP directory"
                );
                let mut marker = socket_dir.open_with(
                    MARKER,
                    OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .follow(FollowSymlinks::No),
                )?;
                marker.write_all(b"windows-qmp-v1\n")?;
            }
            Err(error) => return Err(error),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
        self.lease = Some(Lease::acquire(parent, "windows:qmp")?);
        self.context = Some(context.clone());
        if self.token.is_empty() {
            self.token = random_token()?;
        }
        Ok(settings)
    }

    /// Connects to a borrowed VM or starts an owned VM, then probes the guest.
    ///
    /// Cleanup-only connections verify registration and return no environment.
    ///
    /// # Parameters
    ///
    /// * `context` — Run identity and report directory for transport and
    ///   persistence.
    /// * `cleanup_only` — Whether to verify registration without probing an
    ///   environment.
    ///
    /// # Returns
    ///
    /// The guest environment for execution, or `None` after cleanup-only
    /// verification.
    ///
    /// # Errors
    ///
    /// Returns an error if VM ownership, startup, transport, or guest
    /// validation fails.
    fn connect(&mut self, context: &SessionContext, cleanup_only: bool) -> Result<Option<EnvironmentInfo>> {
        let settings = self.acquire_vm(context)?;
        if self.owned_stop_pending {
            match self.owned_alive()? {
                Some(true) => {}
                Some(false) => {
                    self.owned_stop_pending = false;
                    self.persist_session(context)?;
                    self.remove_stale_owned_socket(&settings.qmp_socket)?;
                }
                None => bail!("owned Windows VM identity is unknown; shutdown remains pending"),
            }
        }
        if settings.qmp_socket.exists() {
            if !self.owned_stop_pending {
                qmp(&settings.qmp_socket, "query-status")?;
            }
        } else if !self.owned_stop_pending {
            self.start_owned_vm(&settings, context)?;
        }
        self.wait_for_guest(&settings, context, cleanup_only)
    }

    /// Starts QEMU and durably records ownership before and after spawn.
    ///
    /// # Parameters
    ///
    /// * `settings` — Validated QEMU command and VM resource configuration.
    /// * `context` — Report directory used for logs and durable recovery state.
    ///
    /// # Errors
    ///
    /// Returns an error if logs, ownership state, or the QEMU process cannot be
    /// created or persisted.
    fn start_owned_vm(&mut self, settings: &Settings, context: &SessionContext) -> Result<()> {
        let stdout = File::create(context.report_dir.join("windows-qemu.stdout"))?;
        let stderr = File::create(context.report_dir.join("windows-qemu.stderr"))?;
        let token = random_token()?;
        let uuid = format!(
            "{}-{}-{}-{}-{}",
            &token[..8],
            &token[8..12],
            &token[12..16],
            &token[16..20],
            &token[20..32]
        );
        self.owned = Some(OwnedVm {
            host_id: crate::process_identity::host_id(),
            boot_id: crate::process_identity::boot_id(),
            pid: None,
            process_start: None,
            uuid: uuid.clone(),
        });
        self.owned_stop_pending = true;
        // A crash between spawn and recording PID/start is explicitly unknown,
        // never borrowed.
        self.persist_session(context)?;
        let block = json!({"driver":"qcow2","node-name":"disk","discard":"unmap","file":{"driver":"file","filename":settings.image}}).to_string();
        let spawned = Command::new(&settings.qemu)
            .args([
                "-uuid",
                &uuid,
                "-machine",
                "q35",
                "-accel",
                "kvm",
                "-m",
                &settings.memory_mib.to_string(),
                "-smp",
                &settings.cpus.to_string(),
                "-display",
                "none",
                "-blockdev",
                &block,
                "-device",
                "ide-hd,drive=disk",
                "-netdev",
                &format!("user,id=net0,hostfwd=tcp:127.0.0.1:{}-:22", settings.ssh_port),
                "-device",
                "e1000,netdev=net0",
                "-qmp",
                &format!("unix:{},server=on,wait=off", settings.qmp_socket.display()),
            ])
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .spawn();
        let child = match spawned {
            Ok(child) => child,
            Err(error) => {
                self.owned_stop_pending = false;
                self.persist_session(context)?;
                return Err(error).context("start owned QEMU/KVM instance");
            }
        };
        let pid = child.id();
        self.child = Some(child);
        if let Some(owned) = &mut self.owned {
            owned.pid = Some(pid);
            owned.process_start = crate::process_identity::process_start(pid);
        }
        self.persist_session(context)
    }

    /// Waits for the guest to answer its authenticated readiness request.
    ///
    /// # Parameters
    ///
    /// * `settings` — Validated VM startup and timeout configuration.
    /// * `context` — Run identity and report directory for guest transport.
    /// * `cleanup_only` — Whether readiness is limited to registration status.
    ///
    /// # Returns
    ///
    /// The guest environment, or `None` after cleanup-only verification.
    ///
    /// # Errors
    ///
    /// Returns an error if startup is cancelled, QEMU exits, transport fails
    /// past the deadline, or the guest reports invalid environment data.
    fn wait_for_guest(
        &mut self,
        settings: &Settings,
        context: &SessionContext,
        cleanup_only: bool,
    ) -> Result<Option<EnvironmentInfo>> {
        let start = Instant::now();
        let environment: Option<EnvironmentInfo> = loop {
            ensure!(
                !crate::executor::cancelled().load(Ordering::Relaxed),
                "Windows startup cancelled"
            );
            if let Some(child) = &mut self.child {
                ensure!(
                    child.try_wait()?.is_none(),
                    "owned QEMU exited before guest became ready"
                );
            }
            if self.owned_stop_pending
                && let Err(error) = qmp(&settings.qmp_socket, "query-status")
            {
                ensure!(
                    start.elapsed() < Duration::from_secs(settings.startup_timeout_seconds),
                    "owned QEMU QMP startup deadline exceeded: {error:#}"
                );
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            let request = self.request(if cleanup_only { "status" } else { "probe" }, context);
            match self.rpc(&request, context, Duration::from_secs(35), crate::executor::cancelled()) {
                Ok(payload) => {
                    if cleanup_only {
                        ensure!(
                            payload["registered"] == true,
                            "guest did not confirm authenticated registration"
                        );
                        break None;
                    }
                    break Some(from_value(payload).context("invalid Windows environment")?);
                }
                Err(error) if start.elapsed() >= Duration::from_secs(settings.startup_timeout_seconds) => {
                    return Err(error).context("Windows guest startup deadline exceeded");
                }
                Err(_) => std::thread::sleep(Duration::from_millis(250)),
            }
        };
        #[cfg(unix)]
        let environment = environment.map(|mut environment| {
            if let Some(bytes) = allocated_bytes(&settings.image) {
                environment
                    .versions
                    .insert("host_image_allocated_bytes".into(), bytes.to_string());
            }
            environment
        });
        Ok(environment)
    }

    /// Checks whether the recorded owned process identity is alive.
    ///
    /// `None` means the available identity data cannot establish ownership.
    ///
    /// # Returns
    ///
    /// `Some(true)` if the original process is alive, `Some(false)` if it
    /// exited, or `None` if the recorded identity is insufficient.
    ///
    /// # Errors
    ///
    /// Returns an error if durable owned-VM registration is missing.
    fn owned_alive(&self) -> Result<Option<bool>> {
        let owned = self
            .owned
            .as_ref()
            .context("owned Windows VM registration is missing")?;
        let Some(pid) = owned.pid else {
            return Ok(None);
        };
        Ok(crate::process_identity::owner_alive(
            owned.host_id.as_deref(),
            owned.boot_id.as_deref(),
            pid,
            owned.process_start.as_deref(),
        ))
    }

    /// Removes a stale socket only after validating the lease and socket type.
    ///
    /// # Parameters
    ///
    /// * `path` — QMP socket path previously associated with the owned VM.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease is invalid or the path cannot safely be
    /// removed.
    fn remove_stale_owned_socket(&self, path: &Path) -> Result<()> {
        #[cfg(not(unix))]
        let _ = path;
        self.lease
            .as_ref()
            .context("owned QMP cleanup requires VM lease")?
            .validate()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            match fs::symlink_metadata(path) {
                Ok(metadata) => {
                    ensure!(
                        metadata.file_type().is_socket(),
                        "refusing to unlink non-socket QMP path"
                    );
                    match UnixStream::connect(path) {
                        Ok(_) => bail!(
                            "original owned VM exited but QMP socket is active; refusing to unlink another instance"
                        ),
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                            ) => {}
                        Err(error) => {
                            return Err(error).context("cannot establish stale QMP socket");
                        }
                    }
                    let parent = secure_dir(path.parent().context("QMP parent")?, false)?;
                    parent.remove_file(path.file_name().context("QMP filename")?)?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// Persists confirmed shutdown and releases the VM lease.
    ///
    /// # Errors
    ///
    /// Returns an error if the updated session state cannot be persisted.
    fn stopped(&mut self) -> Result<()> {
        self.owned_stop_pending = false;
        if let Some(context) = self.context.clone() {
            self.persist_session(&context)?;
        }
        self.lease.take();
        Ok(())
    }

    /// Stops the recorded process using a stable Linux process handle.
    ///
    /// # Errors
    ///
    /// Returns an error if ownership, the QMP identity, or process termination
    /// cannot be confirmed.
    #[cfg(target_os = "linux")]
    fn stop_recovered(&mut self) -> Result<()> {
        self.lease
            .as_ref()
            .context("recovered shutdown requires VM lease")?
            .validate()?;
        match self.owned_alive()? {
            Some(false) => return self.stopped(),
            None => bail!("owned Windows VM identity is unknown; shutdown remains pending"),
            Some(true) => {}
        }
        let owned = self.owned.as_ref().context("missing owned VM registration")?;
        let pid = owned.pid.context("missing owned VM PID")?;
        // SAFETY: pidfd_open returns a new owned descriptor for the observed
        // process.
        let raw = unsafe { syscall(SYS_pidfd_open, pid, 0) };
        ensure!(
            raw >= 0,
            "cannot obtain stable owned QEMU process handle: {}",
            std::io::Error::last_os_error()
        );
        // SAFETY: the successful syscall returned a new descriptor owned by
        // this function.
        let process = unsafe { OwnedFd::from_raw_fd(raw as i32) };
        // Recheck after opening: the handle never signals a later reused PID.
        match self.owned_alive()? {
            Some(false) => return self.stopped(),
            Some(true) => {}
            None => bail!("owned QEMU creation identity is unknown after opening process handle"),
        }
        let settings = self.settings.as_ref().context("Windows settings unavailable")?.clone();
        let uuid = qmp(&settings.qmp_socket, "query-uuid")?;
        ensure!(
            uuid["UUID"].as_str() == Some(owned.uuid.as_str()),
            "owned QMP instance UUID mismatch; shutdown remains pending"
        );
        if qmp(&settings.qmp_socket, "system_powerdown").is_ok()
            && wait_for_recovered_exit(&process, Duration::from_secs(settings.shutdown_timeout_seconds))?
        {
            return self.stopped();
        }
        let _ = qmp(&settings.qmp_socket, "quit");
        if wait_for_recovered_exit(&process, Duration::from_secs(3))? {
            self.stopped()?;
            bail!("recovered Windows normal shutdown unconfirmed; QEMU forcibly stopped");
        }
        // SAFETY: pidfd_send_signal targets only the process held by this
        // stable handle.
        let result = unsafe {
            syscall(
                SYS_pidfd_send_signal,
                process.as_raw_fd(),
                SIGKILL,
                std::ptr::null::<siginfo_t>(),
                0,
            )
        };
        ensure!(
            result == 0,
            "terminate recovered owned QEMU: {}",
            std::io::Error::last_os_error()
        );
        if wait_for_recovered_exit(&process, Duration::from_secs(3))? {
            self.stopped()?;
            bail!("recovered Windows normal shutdown failed; owned QEMU required termination");
        }
        bail!("owned QEMU termination not confirmed; shutdown remains pending")
    }

    /// Reports that safe owned-process recovery is unavailable on this host.
    ///
    /// # Errors
    ///
    /// Always returns an error because safe owned-process recovery requires
    /// Linux.
    #[cfg(not(target_os = "linux"))]
    fn stop_recovered(&mut self) -> Result<()> {
        bail!("owned Windows VM recovery requires Linux process identity support")
    }

    /// Atomically persists the durable context required by later recovery.
    ///
    /// # Parameters
    ///
    /// * `context` — Run state and report directory to persist.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization or durable file operations fail.
    fn persist_session(&self, context: &SessionContext) -> Result<()> {
        let settings = self.settings.as_ref().context("Windows is unconfigured")?;
        let session = Session {
            context: context.clone(),
            token: self.token.clone(),
            image: settings.image.clone(),
            qmp_socket: settings.qmp_socket.clone(),
            ssh_alias: settings.ssh_alias.clone(),
            guest_pending: self.prepared,
            owned_stop_pending: self.owned_stop_pending,
            owned: self.owned.clone(),
        };
        let directory = secure_dir(&context.report_dir, false)?;
        let temporary = format!("windows-session-{}.tmp", self.request("probe", context).request_id);
        let mut file = directory
            .open_with(
                &temporary,
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .follow(FollowSymlinks::No),
            )?
            .into_std();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&to_vec(&session)?)?;
        file.sync_all()?;
        drop(file);
        directory.rename(&temporary, &directory, "windows-session.json")?;
        Ok(())
    }

    /// Builds an authenticated guest request with a unique per-backend ID.
    ///
    /// # Parameters
    ///
    /// * `op` — Guest protocol operation name.
    /// * `context` — Run identity used to scope the request.
    ///
    /// # Returns
    ///
    /// An authenticated request with a fresh request identifier.
    #[must_use]
    fn request(&self, op: &str, context: &SessionContext) -> Request {
        Request {
            protocol_version: VERSION,
            request_id: format!(
                "r-{:x}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos(),
                self.sequence.fetch_add(1, Ordering::Relaxed)
            ),
            run_id: guest_run_id(context),
            lease_token: self.token.clone(),
            op: op.into(),
            action: None,
            manifest: None,
            path: None,
            offset: None,
            data: None,
            suite: None,
            project_relative: None,
            toolchain: None,
            cleanup: None,
        }
    }

    /// Serializes and sends one guest request through the fixed SSH command.
    ///
    /// # Parameters
    ///
    /// * `request` — Protocol request to encode and send.
    /// * `context` — Run paths used for transport logs.
    /// * `timeout` — Maximum transport duration.
    /// * `cancelled` — Shared cancellation flag observed by the process runner.
    ///
    /// # Returns
    ///
    /// The validated payload returned by the guest.
    ///
    /// # Errors
    ///
    /// Returns an error for serialization, transport, or protocol validation
    /// failures.
    fn rpc(
        &self,
        request: &Request,
        context: &SessionContext,
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> Result<Value> {
        let input = request_frame(request)?;
        self.rpc_frame(request, context, timeout, cancelled, &input)
    }

    /// Sends a prevalidated request frame and validates its protocol response.
    ///
    /// # Parameters
    ///
    /// * `request` — Request whose identity must match the response.
    /// * `context` — Run paths used for transport logs.
    /// * `timeout` — Maximum transport duration.
    /// * `cancelled` — Shared cancellation flag observed by the process runner.
    /// * `input` — Previously validated serialized request frame.
    ///
    /// # Returns
    ///
    /// The validated payload returned by the guest.
    ///
    /// # Errors
    ///
    /// Returns an error for transport failure or an invalid guest response.
    fn rpc_frame(
        &self,
        request: &Request,
        context: &SessionContext,
        timeout: Duration,
        cancelled: &AtomicBool,
        input: &[u8],
    ) -> Result<Value> {
        let settings = self.settings.as_ref().context("Windows is unconfigured")?;
        let spec = ProcessSpec {
            argv: vec![
                settings.ssh.to_string_lossy().into_owned(),
                "-T".into(),
                "-o".into(),
                "BatchMode=yes".into(),
                "-o".into(),
                "StrictHostKeyChecking=yes".into(),
                "-o".into(),
                "ConnectTimeout=5".into(),
                settings.ssh_alias.clone(),
                "rs-infra-platform guest".into(),
            ],
            cwd: context.report_dir.clone(),
            env: BTreeMap::new(),
            timeout,
            stdout: context.report_dir.join(format!("windows-{}.json", request.request_id)),
            stderr: context
                .report_dir
                .join(format!("windows-{}.ssh.log", request.request_id)),
        };
        let execution = process::run_with_input(&spec, cancelled, input).context("Windows SSH transport")?;
        ensure!(
            execution.exit_code == Some(0) && !execution.cancelled && !execution.timed_out,
            "Windows SSH transport failed (exit={:?}, timeout={}, cancelled={}); cleanup may be pending",
            execution.exit_code,
            execution.timed_out,
            execution.cancelled
        );
        ensure!(
            fs::metadata(&spec.stdout)?.len() <= MAX_FRAME,
            "guest response exceeds frame limit"
        );
        let response: Response = from_reader(File::open(&spec.stdout)?).context("invalid guest protocol response")?;
        ensure!(
            response.protocol_version == VERSION
                && response.request_id == request.request_id
                && response.run_id == request.run_id,
            "guest protocol identity or version mismatch"
        );
        ensure!(
            response.ok,
            "guest operation failed: {}",
            response.error.as_deref().unwrap_or("missing error")
        );
        Ok(response.payload)
    }

    /// Persists guest cleanup intent before transmitting the prepare request.
    ///
    /// # Parameters
    ///
    /// * `entries` — Validated snapshot manifest to register with the guest.
    /// * `context` — Run state used for durable intent and authentication.
    ///
    /// # Errors
    ///
    /// Returns an error if the frame is invalid, persistence fails, or
    /// transport fails.
    fn begin_upload(&mut self, entries: &[transfer::Entry], context: &SessionContext) -> Result<()> {
        ensure!(!self.prepared, "guest prepare transaction already exists");
        let mut request = self.request("prepare", context);
        request.action = Some("start".into());
        request.manifest = Some(entries.to_vec());
        request.cleanup = Some(context.cleanup);
        let input = request_frame(&request)?;
        ensure!(
            !crate::executor::cancelled().load(Ordering::Relaxed),
            "Windows prepare cancelled before transmission"
        );
        self.prepared = true; // After local validation, a lost reply may hide registered artifacts.
        if let Err(error) = self.persist_session(context) {
            self.prepared = false;
            self.persist_session(context)
                .with_context(|| format!("{error:#}; failed to revoke unsent guest prepare intent"))?;
            return Err(error);
        }
        if let Err(error) = self.rpc_frame(
            &request,
            context,
            Duration::from_secs(30),
            &AtomicBool::new(false),
            &input,
        ) {
            if process::process_not_started(&error) {
                self.prepared = false;
                self.persist_session(context)
                    .with_context(|| format!("{error:#}; failed to persist definitely unsent guest request"))?;
            }
            return Err(error);
        }
        Ok(())
    }

    /// Uploads the validated snapshot manifest and file chunks to the guest.
    ///
    /// # Parameters
    ///
    /// * `context` — Snapshot and run paths used for upload.
    ///
    /// # Errors
    ///
    /// Returns an error if manifest validation, local reading, or guest
    /// transfer fails.
    fn upload(&mut self, context: &SessionContext) -> Result<()> {
        let entries = transfer::manifest(&context.snapshot_root)?;
        self.begin_upload(&entries, context)?;
        for entry in &entries {
            if entry.directory {
                continue;
            }
            let mut file = File::open(context.snapshot_root.join(&entry.path))?;
            let mut offset = 0;
            loop {
                let mut bytes = vec![0; CHUNK];
                let length = file.read(&mut bytes)?;
                if length == 0 {
                    break;
                }
                bytes.truncate(length);
                let mut request = self.request("prepare", context);
                request.action = Some("chunk".into());
                request.path = Some(entry.path.clone());
                request.offset = Some(offset);
                request.data = Some(bytes);
                self.rpc(&request, context, Duration::from_secs(30), crate::executor::cancelled())?;
                offset += length as u64;
            }
        }
        let mut request = self.request("prepare", context);
        request.action = Some("seal".into());
        self.rpc(&request, context, Duration::from_secs(60), crate::executor::cancelled())?;
        Ok(())
    }

    /// Downloads one guest log into the current run's report directory.
    ///
    /// # Parameters
    ///
    /// * `remote` — Guest log path whose filename is transferred.
    /// * `context` — Report directory receiving the local archive.
    ///
    /// # Returns
    ///
    /// The path of the archived local log.
    ///
    /// # Errors
    ///
    /// Returns an error if the filename, guest chunks, or local file operations
    /// are invalid.
    fn fetch_log(&self, remote: &Path, context: &SessionContext) -> Result<PathBuf> {
        let name = remote
            .to_str()
            .and_then(|name| name.rsplit(['/', '\\']).next())
            .context("invalid guest log filename")?;
        ensure!(!name.contains(['/', '\\']), "invalid guest log filename");
        let local = context.report_dir.join(format!("windows-{name}"));
        let mut file = File::create(&local)?;
        let mut offset = 0;
        loop {
            let mut request = self.request("read", context);
            request.path = Some(name.into());
            request.offset = Some(offset);
            let payload = self.rpc(&request, context, Duration::from_secs(30), &AtomicBool::new(false))?;
            let data: Vec<u8> = from_value(payload["data"].clone()).context("invalid guest log chunk")?;
            ensure!(data.len() <= CHUNK, "guest log chunk exceeds limit");
            file.write_all(&data)?;
            offset += data.len() as u64;
            if payload["eof"] == true {
                break;
            }
            ensure!(!data.is_empty(), "guest log transfer made no progress");
        }
        file.sync_all()?;
        Ok(local)
    }

    /// Archives stdout and stderr for every completed guest command.
    ///
    /// # Parameters
    ///
    /// * `results` — Completed results whose remote log paths are replaced
    ///   locally.
    /// * `context` — Report directory receiving the archived files.
    ///
    /// # Errors
    ///
    /// Returns an error if any guest log cannot be fetched or stored.
    fn archive_execution_logs(&self, results: &mut [ExecutionResult], context: &SessionContext) -> Result<()> {
        for result in results {
            result.stdout = self.fetch_log(&result.stdout, context)?;
            result.stderr = self.fetch_log(&result.stderr, context)?;
        }
        Ok(())
    }
}

impl Backend for WindowsBackend {
    /// Reports whether the configured Windows guest can run on this host.
    ///
    /// # Returns
    ///
    /// The host capability, including an explanation when configuration or host
    /// support is unavailable.
    ///
    /// # Errors
    ///
    /// This implementation always returns `Ok`, including when the host probe
    /// fails.
    fn probe(&self) -> Result<Capability> {
        let Some(settings) = &self.settings else {
            return Ok(Capability::Unconfigured(
                "configure a Windows VM, SSH host alias and guest runner".into(),
            ));
        };
        if !cfg!(target_os = "linux") {
            return Ok(Capability::Unsupported(
                "Windows VM backend requires a Linux KVM host".into(),
            ));
        }
        if !settings.image.is_file() {
            return Ok(Capability::Broken(format!(
                "Windows VM image not found: {}",
                settings.image.display()
            )));
        }
        if !settings.qemu.is_file() {
            return Ok(Capability::Broken(format!(
                "QEMU program not found: {}",
                settings.qemu.display()
            )));
        }
        match kvm_probe() {
            Ok(()) => Ok(Capability::Ready),
            Err(error) => Ok(Capability::Broken(format!("KVM initialization failed: {error:#}"))),
        }
    }

    /// Starts or connects to the guest, validates its registration, and uploads
    /// the snapshot.
    ///
    /// # Parameters
    ///
    /// * `context` — Run paths, snapshot, and toolchain used by the guest.
    ///
    /// # Returns
    ///
    /// The validated environment reported by the guest.
    ///
    /// # Errors
    ///
    /// Returns an error if connection, registration, root validation, or upload
    /// fails.
    fn start(&mut self, context: &SessionContext) -> Result<EnvironmentInfo> {
        let environment = self.connect(context, false)?.context("missing execution environment")?;
        self.persist_session(context)?;
        let actual_root = environment
            .versions
            .get("guest_root")
            .context("guest did not report its configured root")?;
        ensure!(
            actual_root
                .replace('/', "\\")
                .trim_end_matches('\\')
                .eq_ignore_ascii_case(
                    self.settings
                        .as_ref()
                        .context("Windows is unconfigured")?
                        .guest_root
                        .replace('/', "\\")
                        .trim_end_matches('\\')
                ),
            "configured Windows guest_root differs from guest registration root"
        );
        self.upload(context)?;
        Ok(environment)
    }

    /// Executes a suite remotely and archives each completed command's logs.
    ///
    /// # Parameters
    ///
    /// * `suite` — Commands and execution constraints to run remotely.
    /// * `context` — Run identity, paths, and toolchain for this execution.
    ///
    /// # Returns
    ///
    /// Results for completed guest commands, with stdout and stderr archived
    /// locally.
    ///
    /// # Errors
    ///
    /// Returns an error for transport, log archival, or guest infrastructure
    /// failures.
    fn execute(&mut self, suite: &SuiteSpec, context: &SessionContext) -> Result<Vec<ExecutionResult>> {
        let mut request = self.request("execute", context);
        request.suite = Some(suite.clone());
        request.toolchain = Some(context.toolchain.clone());
        request.project_relative = Some(
            context
                .project_relative
                .to_str()
                .context("non-UTF-8 project layout")?
                .replace('\\', "/"),
        );
        let timeout = Duration::from_secs(
            suite
                .timeout_seconds
                .saturating_mul(suite.commands.len() as u64)
                .saturating_add(60),
        );
        let payload = match self.rpc(&request, context, timeout, crate::executor::cancelled()) {
            Ok(payload) => payload,
            Err(error) => {
                let cancel = self.request("cancel", context);
                let _ = self.rpc(&cancel, context, Duration::from_secs(15), &AtomicBool::new(false));
                return Err(error);
            }
        };
        let mut results: Vec<ExecutionResult> =
            from_value(payload["results"].clone()).context("missing structured guest execution results")?;
        let infrastructure_error = match payload.get("infrastructure_error") {
            Some(value) => Some(value.as_str().context("invalid guest infrastructure error")?.to_owned()),
            None => None,
        };
        ensure!(
            !results.is_empty() || infrastructure_error.is_some(),
            "guest returned no execution results"
        );
        self.archive_execution_logs(&mut results, context)
            .map_err(|error| crate::report::with_completed_results(error, &results))?;
        if let Some(error) = infrastructure_error {
            return Err(crate::report::with_completed_results(
                anyhow!("guest infrastructure failure: {error}"),
                &results,
            ));
        }
        Ok(results)
    }

    /// Removes registered guest artifacts when cleanup is enabled.
    ///
    /// # Parameters
    ///
    /// * `context` — Run identity and cleanup policy to apply.
    ///
    /// # Returns
    ///
    /// A report of reclaimed resources or cleanup items that remain.
    ///
    /// # Errors
    ///
    /// Returns an error if cleanup state cannot be persisted or decoded.
    fn cleanup(&mut self, context: &SessionContext) -> Result<CleanupReport> {
        if !self.prepared {
            return Ok(CleanupReport::default());
        }
        if context.cleanup == CleanupPolicy::Disabled {
            return Ok(CleanupReport {
                remaining: vec![PathBuf::from(format!("windows:{}", guest_run_id(context)))],
                ..CleanupReport::default()
            });
        }
        let request = self.request("cleanup", context);
        let before = self
            .settings
            .as_ref()
            .and_then(|settings| allocated_bytes(&settings.image));
        match self.rpc(&request, context, Duration::from_secs(60), &AtomicBool::new(false)) {
            Ok(value) => {
                let mut report: CleanupReport = from_value(value).context("invalid guest cleanup report")?;
                if report.errors.is_empty()
                    && let (Some(before), Some(after)) = (
                        before,
                        self.settings
                            .as_ref()
                            .and_then(|settings| allocated_bytes(&settings.image)),
                    )
                {
                    report.host_reclaimed_bytes = Some(before.saturating_sub(after));
                }
                if report.errors.is_empty() {
                    self.prepared = false;
                    self.persist_session(context)?;
                }
                Ok(report)
            }
            Err(error) => Ok(CleanupReport {
                remaining: vec![PathBuf::from(format!("windows:{}", guest_run_id(context)))],
                errors: vec![format!("Windows guest cleanup-pending: {error:#}")],
                ..CleanupReport::default()
            }),
        }
    }

    /// Shuts down an owned child or completes recovery for a persisted owner.
    ///
    /// # Errors
    ///
    /// Returns an error if normal shutdown fails or owned-process termination
    /// cannot be confirmed.
    fn stop(&mut self) -> Result<()> {
        let Some(child) = self.child.take() else {
            if self.owned_stop_pending {
                return self.stop_recovered();
            }
            self.lease.take();
            return Ok(());
        };
        let mut child = StopGuard { child };
        let settings = self.settings.as_ref().context("missing owned Windows settings")?;
        let powerdown = qmp(&settings.qmp_socket, "system_powerdown");
        let start = Instant::now();
        if powerdown.is_ok() {
            while start.elapsed() < Duration::from_secs(settings.shutdown_timeout_seconds) {
                if child.child.try_wait()?.is_some() {
                    self.stopped()?;
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let _ = qmp(&settings.qmp_socket, "quit");
        let forced = Instant::now();
        while forced.elapsed() < Duration::from_secs(3) {
            if child.child.try_wait()?.is_some() {
                self.stopped()?;
                bail!("Windows normal shutdown was not confirmed; QEMU forcibly stopped");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        child
            .child
            .kill()
            .context("terminate owned QEMU after failed shutdown")?;
        child.child.wait().context("reap owned QEMU")?;
        self.stopped()?;
        bail!("Windows normal shutdown failed; owned QEMU required termination")
    }
}

/// Waits up to the supplied interval for the retained QEMU process to exit.
///
/// Polling the pidfd ties every observation to the original process even if the
/// operating system later reuses its numeric PID.
///
/// # Parameters
///
/// * `process` — Stable descriptor for the QEMU process being recovered.
/// * `timeout` — Maximum interval to wait before reporting that it is still
///   alive.
///
/// # Returns
///
/// `true` if the process exited during the interval, otherwise `false`.
///
/// # Errors
///
/// Returns an error if polling the process descriptor fails.
#[cfg(target_os = "linux")]
fn wait_for_recovered_exit(process: &OwnedFd, timeout: Duration) -> Result<bool> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        let mut descriptor = pollfd {
            fd: process.as_raw_fd(),
            events: POLLIN,
            revents: 0,
        };
        // SAFETY: this pollfd points to the retained process descriptor.
        let result = unsafe { poll(&mut descriptor, 1, 0) };
        ensure!(
            result >= 0,
            "poll owned QEMU handle: {}",
            std::io::Error::last_os_error()
        );
        if result > 0 && descriptor.revents & POLLIN != 0 {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(false)
}

impl Drop for WindowsBackend {
    /// Performs best-effort cleanup when a live owned child remains.
    fn drop(&mut self) {
        if self.child.is_some() {
            let _ = self.stop();
        }
    }
}

/// Verifies that the host can create a KVM virtual machine descriptor.
///
/// # Errors
///
/// Returns an error if `/dev/kvm` cannot be opened or a VM descriptor cannot be
/// created.
#[cfg(target_os = "linux")]
fn kvm_probe() -> Result<()> {
    let kvm = fs::OpenOptions::new().read(true).write(true).open("/dev/kvm")?;
    // SAFETY: KVM_CREATE_VM takes an integer machine type and returns a fresh
    // owned fd.
    let descriptor = unsafe { ioctl(kvm.as_raw_fd(), 0xae01, 0) };
    ensure!(descriptor >= 0, "KVM_CREATE_VM: {}", std::io::Error::last_os_error());
    // SAFETY: this successful ioctl returned a new fd, owned by this probe
    // only.
    drop(unsafe { OwnedFd::from_raw_fd(descriptor) });
    Ok(())
}
/// Reports that KVM probing requires a Linux host.
///
/// # Errors
///
/// Always returns an error because KVM requires Linux.
#[cfg(not(target_os = "linux"))]
fn kvm_probe() -> Result<()> {
    bail!("KVM requires Linux")
}

/// Encodes a guest request and rejects frames larger than the protocol limit.
///
/// # Parameters
///
/// * `request` — Request to serialize within the guest frame limit.
///
/// # Returns
///
/// The serialized request bytes.
///
/// # Errors
///
/// Returns an error if serialization fails or the frame exceeds the limit.
fn request_frame(request: &Request) -> Result<Vec<u8>> {
    let input = to_vec(request).context("serialize guest request")?;
    ensure!(input.len() as u64 <= MAX_FRAME, "guest request exceeds frame limit");
    Ok(input)
}

/// Returns allocated disk bytes from Unix metadata when it can be read.
///
/// # Parameters
///
/// * `path` — Image file whose allocated blocks are measured.
///
/// # Returns
///
/// `Some` with allocated bytes when metadata is available, otherwise `None`.
#[cfg(unix)]
#[must_use]
fn allocated_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path)
        .ok()
        .map(|metadata| metadata.blocks().saturating_mul(512))
}

/// Reports that allocated-byte accounting is unavailable on this platform.
///
/// # Parameters
///
/// * `_path` — Image path, unused on platforms without Unix block metadata.
///
/// # Returns
///
/// Always returns `None` because this platform cannot provide the measurement.
#[cfg(not(unix))]
#[must_use]
#[inline]
fn allocated_bytes(_path: &Path) -> Option<u64> {
    None
}

/// Builds a guest run identifier scoped by the report directory name.
///
/// # Parameters
///
/// * `context` — Run identity and report directory used to derive the
///   identifier.
///
/// # Returns
///
/// A stable guest run identifier scoped to this report directory.
#[must_use]
fn guest_run_id(context: &SessionContext) -> String {
    let entry = context.report_dir.file_name().unwrap_or_default().to_string_lossy();
    let suffix = Sha256::digest(entry.as_bytes());
    format!(
        "{}-{}",
        context.run_id.0,
        suffix[..8].iter().map(|byte| format!("{byte:02x}")).collect::<String>()
    )
}

/// Generates a cryptographically random hexadecimal guest authentication token.
///
/// # Returns
///
/// A lowercase hexadecimal token encoding 32 random bytes.
///
/// # Errors
///
/// Returns an error if the operating system random source cannot be read or the
/// current platform cannot provide the required source.
fn random_token() -> Result<String> {
    #[cfg(unix)]
    {
        let mut bytes = [0; 32];
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }
    #[cfg(not(unix))]
    {
        bail!("Windows VM coordinator requires Linux")
    }
}

/// Stops only registered owned VMs; guest files and tokens remain retained.
/// Unknown identities and unconfirmed shutdown return errors without clearing
/// pending state.
///
/// # Parameters
///
/// * `report_dir` — Directory containing durable run reports.
/// * `table` — Optional Windows backend configuration used for identity checks.
///
/// # Errors
///
/// Returns an error if ownership cannot be confirmed or shutdown cannot be
/// verified.
#[inline]
pub(crate) fn recover_stop(report_dir: &Path, table: Option<&TomlValue>) -> Result<()> {
    recover_sessions(report_dir, table, false)
}

/// Recovers registered remote runs before local artifacts are reclaimed.
/// Reads durable entry reports, verifies the current VM identity, and shuts
/// down only QEMU instances created by this recovery. Connection or cleanup
/// failures return errors.
///
/// # Parameters
///
/// * `report_dir` — Directory containing durable run reports.
/// * `table` — Optional Windows backend configuration used for identity checks.
///
/// # Errors
///
/// Returns an error if guest cleanup, identity validation, or owned-VM shutdown
/// fails.
#[inline]
pub(crate) fn recover_cleanup(report_dir: &Path, table: Option<&TomlValue>) -> Result<()> {
    recover_sessions(report_dir, table, true)
}

/// Applies the requested recovery operations to every persisted entry session.
///
/// # Parameters
///
/// * `report_dir` — Parent directory containing durable entry sessions.
/// * `table` — Optional Windows configuration used to verify machine identity.
/// * `cleanup_guest` — Whether pending guest artifacts should be removed.
///
/// # Errors
///
/// Returns an error if persisted state is invalid or requested recovery fails.
fn recover_sessions(report_dir: &Path, table: Option<&TomlValue>, cleanup_guest: bool) -> Result<()> {
    let directory = secure_dir(report_dir, false)?;
    for entry in directory.entries()? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with("entry-") {
            continue;
        }
        let child = directory.open_dir_nofollow(entry.file_name())?;
        let bytes = match crate::run_store::read_nofollow(&child, "windows-session.json") {
            Ok(bytes) => bytes,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let session: Session = from_slice(&bytes).context("invalid durable Windows session")?;
        recover_session(session, report_dir, entry.file_name(), table, cleanup_guest)?;
    }
    Ok(())
}

/// Validates and recovers one persisted guest session.
///
/// # Parameters
///
/// * `session` — Durable guest and VM ownership state decoded from disk.
/// * `report_dir` — Parent directory containing persisted entry reports.
/// * `entry_name` — Name of the entry associated with this persisted session.
/// * `table` — Optional Windows configuration used to verify machine identity.
/// * `cleanup_guest` — Whether pending guest artifacts should be removed.
///
/// # Errors
///
/// Returns an error if machine identity, guest cleanup, or owned VM shutdown
/// cannot be validated or completed.
fn recover_session(
    session: Session,
    report_dir: &Path,
    entry_name: OsString,
    table: Option<&TomlValue>,
    cleanup_guest: bool,
) -> Result<()> {
    if !session.owned_stop_pending && (!cleanup_guest || !session.guest_pending) {
        return Ok(());
    }
    let mut backend = WindowsBackend::from_table(table)?;
    let settings = backend
        .settings
        .as_ref()
        .context("Windows cleanup-pending requires [windows] configuration")?;
    ensure!(
        settings.image == session.image
            && settings.qmp_socket == session.qmp_socket
            && settings.ssh_alias == session.ssh_alias,
        "Windows cleanup session machine identity differs from configuration"
    );
    let mut context = session.context;
    context.report_dir = report_dir.join(entry_name);
    if cleanup_guest {
        context.cleanup = CleanupPolicy::Enabled;
    }
    backend.token = session.token;
    backend.prepared = session.guest_pending;
    backend.owned_stop_pending = session.owned_stop_pending;
    backend.owned = session.owned;
    let recovery = (|| {
        if cleanup_guest && backend.prepared {
            backend.connect(&context, true)?;
            let cleanup = backend.cleanup(&context)?;
            ensure!(
                cleanup.errors.is_empty(),
                "Windows cleanup-pending: {}",
                cleanup.errors.join("; ")
            );
        } else {
            backend.acquire_vm(&context)?;
        }
        Ok(())
    })();
    let stop = backend.stop();
    recovery?;
    stop?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::io::BufRead;
    use std::io::BufReader;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::process::Command;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    #[cfg(target_os = "linux")]
    use libc::SIGKILL;
    #[cfg(target_os = "linux")]
    use libc::SIGTERM;
    #[cfg(target_os = "linux")]
    use libc::kill;
    #[cfg(target_os = "linux")]
    use libc::pid_t;
    use serde_json::Value;
    use serde_json::from_slice;
    use serde_json::from_str;
    use serde_json::json;
    use serde_json::to_vec;
    use toml::Value as TomlValue;

    use super::WindowsBackend;
    use super::qmp;
    use crate::backend::Backend;
    use crate::guest::CHUNK;
    use crate::model::CleanupPolicy;
    use crate::model::RunId;
    use crate::model::SessionContext;

    /// Creates a short test root so Unix-domain QMP sockets stay within the
    /// platform path limit even when the harness `TMPDIR` is deeply nested.
    fn tempdir() -> std::io::Result<tempfile::TempDir> {
        tempfile::tempdir_in(fs::canonicalize("/tmp")?)
    }

    /// Configures a fake SSH executable and a deterministic token for local
    /// protocol tests.
    fn fixture(root: &Path, script: &str) -> (WindowsBackend, SessionContext) {
        fs::write(root.join("base image.qcow2"), "disposable test image").expect("image fixture");
        let ssh = root.join("fake ssh");
        fs::write(&ssh, format!("#!/usr/bin/python3\n{script}")).expect("fake SSH");
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).expect("executable SSH");
        let value = TomlValue::try_from(json!({
            "qemu": "/usr/bin/qemu-system-x86_64",
            "image": root.join("base image.qcow2"),
            "qmp_socket": root.join("qmp/windows.qmp"),
            "ssh_alias": "windows-test",
            "guest_root": "C:\\infra",
            "ssh": ssh
        }))
        .expect("settings");
        let mut backend = WindowsBackend::from_table(Some(&value)).expect("backend");
        backend.token = "00".repeat(32);
        let context = SessionContext {
            run_id: RunId("aabb".into()),
            host_run_dir: root.into(),
            snapshot_root: root.join("snapshot"),
            project_relative: "project".into(),
            report_dir: root.into(),
            toolchain: "stable".into(),
            cleanup: CleanupPolicy::Enabled,
        };
        (backend, context)
    }

    #[test]
    fn test_upload_sends_manifest_chunks_and_seal_in_order() {
        let root = tempdir().expect("snapshot fixture");
        let script = r#"import json, sys
request = json.load(sys.stdin)
with open('upload.jsonl', 'a') as capture:
    print(json.dumps(request), file=capture)
print(json.dumps({'protocol_version': 1, 'request_id': request['request_id'],
                  'run_id': request['run_id'], 'ok': True, 'payload': {}}))
"#;
        let (mut backend, context) = fixture(root.path(), script);
        let directory = context.snapshot_root.join("project");
        fs::create_dir_all(&directory).expect("snapshot directory");
        let mut data = vec![7; CHUNK];
        data.extend_from_slice(&[17, 23]);
        fs::write(directory.join("payload.bin"), &data).expect("snapshot payload");
        fs::write(directory.join("empty"), []).expect("empty snapshot file");

        backend.upload(&context).expect("complete snapshot upload");

        let trace = fs::read_to_string(root.path().join("upload.jsonl")).expect("upload requests");
        let frames: Vec<Value> = trace
            .lines()
            .map(|line| from_str(line).expect("request JSON"))
            .collect();
        assert_eq!(frames.len(), 4);
        assert!(frames.iter().all(|frame| frame["op"] == "prepare"));
        assert_eq!(frames[0]["action"], "start");
        let mut entries: Vec<_> = frames[0]["manifest"]
            .as_array()
            .expect("snapshot manifest")
            .iter()
            .map(|entry| {
                (
                    entry["path"].as_str().expect("path"),
                    entry["directory"].as_bool().expect("kind"),
                )
            })
            .collect();
        entries.sort_unstable();
        assert_eq!(
            entries,
            [
                ("project", true),
                ("project/empty", false),
                ("project/payload.bin", false)
            ]
        );
        assert_eq!(frames[1]["action"], "chunk");
        assert_eq!(frames[1]["path"], "project/payload.bin");
        assert_eq!(frames[1]["offset"], 0);
        assert_eq!(frames[1]["data"], json!(&data[..CHUNK]));
        assert_eq!(frames[2]["action"], "chunk");
        assert_eq!(frames[2]["path"], "project/payload.bin");
        assert_eq!(frames[2]["offset"], CHUNK);
        assert_eq!(frames[2]["data"], json!([17, 23]));
        assert_eq!(frames[3]["action"], "seal");
    }

    #[test]
    fn test_upload_stops_before_seal_and_retains_intent_when_guest_rejects_chunk() {
        let root = tempdir().expect("snapshot fixture");
        let script = r#"import json, sys
request = json.load(sys.stdin)
with open('upload-actions', 'a') as capture:
    print(request['action'], file=capture)
accepted = request['action'] != 'chunk'
print(json.dumps({'protocol_version': 1, 'request_id': request['request_id'],
                  'run_id': request['run_id'], 'ok': accepted, 'payload': {},
                  'error': None if accepted else 'guest rejected snapshot data'}))
"#;
        let (mut backend, context) = fixture(root.path(), script);
        fs::create_dir(&context.snapshot_root).expect("snapshot directory");
        fs::write(context.snapshot_root.join("payload"), b"snapshot data").expect("snapshot payload");

        let error = backend.upload(&context).expect_err("guest must reject the chunk");

        assert!(error.to_string().contains("guest rejected snapshot data"));
        assert_eq!(
            fs::read_to_string(root.path().join("upload-actions")).expect("upload actions"),
            "start\nchunk\n"
        );
        let session: Value = from_slice(&fs::read(root.path().join("windows-session.json")).expect("durable session"))
            .expect("session JSON");
        assert_eq!(session["guest_pending"], true);
    }

    #[test]
    fn test_owned_vm_start_records_child_identity_and_uses_dedicated_resources() {
        let root = tempdir().expect("VM fixture");
        let (mut backend, context) = fixture(root.path(), "");
        let mut settings = backend.settings.clone().expect("settings");
        settings.qemu = root.path().join("fake qemu");
        fs::write(&settings.qemu, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").expect("fake QEMU");
        fs::set_permissions(&settings.qemu, fs::Permissions::from_mode(0o700)).expect("executable QEMU");

        backend.start_owned_vm(&settings, &context).expect("start fake QEMU");
        let mut child = backend.child.take().expect("owned child");
        let pid = child.id();
        assert!(child.wait().expect("QEMU exit").success());

        let session: Value = from_slice(&fs::read(root.path().join("windows-session.json")).expect("durable session"))
            .expect("session JSON");
        assert_eq!(session["owned_stop_pending"], true);
        assert_eq!(session["owned"]["pid"], pid);
        let uuid = session["owned"]["uuid"].as_str().expect("durable VM UUID");
        let log = fs::read_to_string(root.path().join("windows-qemu.stdout")).expect("QEMU arguments");
        let args: Vec<_> = log.lines().collect();
        assert!(args.windows(2).any(|pair| pair == ["-uuid", uuid]));
        let socket = format!("unix:{},server=on,wait=off", settings.qmp_socket.display());
        assert!(args.windows(2).any(|pair| pair == ["-qmp", &socket]));
        let blockdev = args
            .windows(2)
            .find(|pair| pair[0] == "-blockdev")
            .expect("disk arguments")[1];
        let disk: Value = from_str(blockdev).expect("disk JSON");
        assert_eq!(disk["file"]["filename"], json!(settings.image));
    }

    #[test]
    fn test_owned_vm_spawn_failure_clears_durable_shutdown_intent() {
        let root = tempdir().expect("VM fixture");
        let (mut backend, context) = fixture(root.path(), "");
        let mut settings = backend.settings.clone().expect("settings");
        settings.qemu = root.path().join("missing qemu");

        let error = backend
            .start_owned_vm(&settings, &context)
            .expect_err("QEMU spawn must fail");

        assert!(error.to_string().contains("start owned QEMU/KVM instance"));
        let session: Value = from_slice(&fs::read(root.path().join("windows-session.json")).expect("durable session"))
            .expect("session JSON");
        assert_eq!(session["owned_stop_pending"], false);
        assert!(session["owned"]["pid"].is_null());
    }

    #[test]
    fn test_stale_owned_qmp_cleanup_removes_only_disconnected_socket() {
        let root = tempdir().expect("QMP fixture");
        let (mut backend, context) = fixture(root.path(), "");
        let settings = backend.acquire_vm(&context).expect("QMP ownership lease");
        let socket = &settings.qmp_socket;
        let _listener = UnixListener::bind(socket).expect("active QMP socket");

        let error = backend
            .remove_stale_owned_socket(socket)
            .expect_err("active socket might belong to another VM");
        assert!(error.to_string().contains("QMP socket is active"));
        assert!(socket.exists());

        let stale_socket = socket.with_file_name("stale.qmp");
        let status = Command::new("/usr/bin/python3")
            .args([
                "-c",
                "import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])",
            ])
            .arg(&stale_socket)
            .status()
            .expect("create disconnected socket in a subprocess");
        assert!(status.success());
        assert!(stale_socket.exists());
        backend
            .remove_stale_owned_socket(&stale_socket)
            .expect("remove stale socket");
        assert!(!stale_socket.exists());
        backend
            .remove_stale_owned_socket(&stale_socket)
            .expect("missing socket is already clean");

        let non_socket = socket.with_file_name("regular.qmp");
        fs::write(&non_socket, "keep this file").expect("regular file at QMP path");
        let error = backend
            .remove_stale_owned_socket(&non_socket)
            .expect_err("cleanup must refuse a regular file");
        assert!(error.to_string().contains("refusing to unlink non-socket"));
        assert_eq!(
            fs::read_to_string(non_socket).expect("untouched file"),
            "keep this file"
        );
    }

    #[test]
    fn test_ssh_failure_and_protocol_mismatch_are_infrastructure_errors() {
        for script in ["import sys\nsys.exit(9)\n", "print('{}')\n"] {
            let root = tempdir().expect("fixture");
            let (backend, context) = fixture(root.path(), script);
            let error = backend
                .rpc(
                    &backend.request("probe", &context),
                    &context,
                    Duration::from_secs(1),
                    &AtomicBool::new(false),
                )
                .expect_err("transport or protocol must fail");
            assert!(format!("{error:#}").contains(if script.contains("exit") {
                "transport failed"
            } else {
                "invalid guest protocol response"
            }));
        }
    }

    #[test]
    fn test_qmp_handles_events_and_validates_response_identity() {
        for wrong_id in [false, true] {
            let root = tempdir().expect("QMP fixture");
            let socket = root.path().join("qmp");
            let listener = UnixListener::bind(&socket).expect("QMP socket");
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("QMP connection");
                writeln!(stream, "{}", json!({"QMP":{"version":{}}})).expect("greeting");
                let mut reader = BufReader::new(stream.try_clone().expect("reader"));
                let mut line = String::new();
                reader.read_line(&mut line).expect("capabilities");
                writeln!(stream, "{}", json!({"event":"READY"})).expect("event");
                writeln!(stream, "{}", json!({"return":{},"id":"capabilities"})).expect("capabilities response");
                line.clear();
                reader.read_line(&mut line).expect("command");
                writeln!(
                    stream,
                    "{}",
                    json!({"return":{},"id":if wrong_id {"other"} else {"command"}})
                )
                .expect("command response");
            });
            let result = qmp(&socket, "system_powerdown");
            if wrong_id {
                let error = result.expect_err("QMP must reject a mismatched command ID");
                assert_eq!(error.to_string(), "QMP response identity mismatch");
            } else {
                assert_eq!(result.expect("QMP command response after event"), json!({}));
            }
            server.join().expect("QMP server");
        }
    }

    #[test]
    fn test_powerdown_ack_without_exit_is_shutdown_failure() {
        let root = tempdir().expect("fixture");
        let (mut backend, _) = fixture(root.path(), "");
        let settings = backend.settings.as_mut().expect("settings");
        settings.shutdown_timeout_seconds = 1;
        fs::create_dir_all(settings.qmp_socket.parent().expect("QMP parent")).expect("QMP root");
        let listener = UnixListener::bind(&settings.qmp_socket).expect("QMP socket");
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().expect("QMP connection");
                writeln!(stream, "{}", json!({"QMP":{}})).expect("greeting");
                let mut reader = BufReader::new(stream.try_clone().expect("reader"));
                let mut line = String::new();
                reader.read_line(&mut line).expect("capabilities");
                writeln!(stream, "{}", json!({"return":{},"id":"capabilities"})).expect("capabilities response");
                line.clear();
                reader.read_line(&mut line).expect("operation");
                writeln!(stream, "{}", json!({"return":{},"id":"command"})).expect("operation response");
            }
        });
        backend.child = Some(
            std::process::Command::new("/usr/bin/python3")
                .args(["-c", "import time;time.sleep(30)"])
                .spawn()
                .expect("owned VM stand-in"),
        );
        let error = backend.stop().expect_err("an ACK does not establish guest shutdown");
        assert!(format!("{error:#}").contains("normal shutdown failed"));
        assert!(backend.child.is_none());
        server.join().expect("QMP server");
    }

    #[test]
    fn test_remote_recovery_uses_durable_token_and_preserves_borrowed_vm() {
        let root = tempdir().expect("recovery fixture");
        let reports = root.path().join("reports");
        let entry = reports.join("entry-0");
        fs::create_dir_all(&entry).expect("entry report directory");
        let script = r#"import sys,json
r=json.load(sys.stdin)
p={'registered':True} if r['op']=='status' else {'remaining':[],'errors':[],'host_reclaimed_bytes':None,'guest_available_delta':None}
with open('recovery-requests.jsonl','a') as f: f.write(json.dumps(r)+'\n')
print(json.dumps({'protocol_version':1,'request_id':r['request_id'],'run_id':r['run_id'],'ok':r['op']!='probe','payload':p,'error':'MSVC unavailable; disk full' if r['op']=='probe' else None}))
"#;
        let (mut backend, mut context) = fixture(root.path(), script);
        context.host_run_dir = root.path().join("already-cleaned-host-run");
        context.report_dir = entry.clone();
        backend.prepared = true;
        backend.persist_session(&context).expect("durable remote session");
        backend.settings.as_mut().expect("settings").startup_timeout_seconds = 1;
        let settings = backend.settings.as_ref().expect("settings");
        let table = TomlValue::try_from(settings).expect("recovery settings");
        let socket = settings.qmp_socket.clone();
        fs::create_dir_all(socket.parent().expect("QMP directory")).expect("QMP directory");
        fs::write(
            socket.parent().expect("parent").join(".rs-infra-platform-qmp"),
            "windows-qmp-v1\n",
        )
        .expect("QMP marker");
        let listener = UnixListener::bind(&socket).expect("borrowed QMP");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("QMP query");
            writeln!(stream, "{}", json!({"QMP":{}})).expect("greeting");
            let mut reader = BufReader::new(stream.try_clone().expect("reader"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("capabilities");
            writeln!(stream, "{}", json!({"return":{},"id":"capabilities"})).expect("capabilities response");
            line.clear();
            reader.read_line(&mut line).expect("query status");
            writeln!(stream, "{}", json!({"return":{"status":"running"},"id":"command"})).expect("status response");
            listener.set_nonblocking(true).expect("nonblocking listener");
            listener
        });
        super::recover_cleanup(&reports, Some(&table)).expect("remote cleanup recovery after host artifacts vanished");
        let listener = server.join().expect("QMP server");
        assert_eq!(
            listener.accept().expect_err("borrowed VM must remain running").kind(),
            std::io::ErrorKind::WouldBlock
        );
        let session: Value =
            from_slice(&fs::read(entry.join("windows-session.json")).expect("durable session")).expect("session JSON");
        assert_eq!(session["guest_pending"], false);
        let requests = fs::read_to_string(entry.join("recovery-requests.jsonl")).expect("requests");
        for line in requests.lines() {
            let request: Value = from_str(line).expect("request JSON");
            assert_eq!(request["lease_token"], "00".repeat(32));
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn test_recovery_stops_owned_vm_even_after_guest_cleanup_was_durable() {
        let root = tempdir().expect("ownership recovery fixture");
        let reports = root.path().join("reports");
        let entry = reports.join("entry-0");
        fs::create_dir_all(&entry).expect("entry reports");
        let (backend, mut context) = fixture(root.path(), "import sys;sys.exit(9)");
        context.report_dir = entry.clone();
        backend.persist_session(&context).expect("session");
        let mut child = std::process::Command::new("/usr/bin/python3")
            .args(["-c", "import time;time.sleep(30)"])
            .spawn()
            .expect("owned VM fixture");
        let pid = child.id();
        let mut session: Value =
            from_slice(&fs::read(entry.join("windows-session.json")).expect("session bytes")).expect("session JSON");
        session.as_object_mut().expect("session object").remove("pending");
        session["guest_pending"] = false.into();
        session["owned_stop_pending"] = true.into();
        session["owned"] = json!({"host_id":crate::process_identity::host_id(),"boot_id":crate::process_identity::boot_id(),"pid":pid,"process_start":crate::process_identity::process_start(pid),"uuid":"12345678-1234-1234-1234-123456789abc"});
        fs::write(
            entry.join("windows-session.json"),
            to_vec(&session).expect("serialize session"),
        )
        .expect("owned session");
        let settings = backend.settings.as_ref().expect("settings");
        let table = TomlValue::try_from(settings).expect("settings table");
        let parent = settings.qmp_socket.parent().expect("QMP parent");
        fs::create_dir_all(parent).expect("QMP directory");
        fs::write(parent.join(".rs-infra-platform-qmp"), "windows-qmp-v1\n").expect("QMP owner marker");
        let listener = UnixListener::bind(&settings.qmp_socket).expect("owned QMP");
        listener.set_nonblocking(true).expect("nonblocking listener");
        let server = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let mut operations = Vec::new();
            while start.elapsed() < Duration::from_secs(4) && operations.len() < 2 {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(error) => panic!("QMP accept: {error}"),
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .expect("QMP deadline");
                writeln!(stream, "{}", json!({"QMP":{}})).expect("greeting");
                let mut reader = BufReader::new(stream.try_clone().expect("reader"));
                let mut line = String::new();
                reader.read_line(&mut line).expect("capabilities");
                writeln!(stream, "{}", json!({"return":{},"id":"capabilities"})).expect("capabilities response");
                line.clear();
                reader.read_line(&mut line).expect("QMP operation");
                let operation: Value = from_str(&line).expect("QMP request");
                let execute = operation["execute"].as_str().expect("execute");
                operations.push(execute.to_owned());
                let payload = if execute == "query-uuid" {
                    json!({"UUID":"12345678-1234-1234-1234-123456789abc"})
                } else {
                    json!({})
                };
                writeln!(stream, "{}", json!({"return":payload,"id":"command"})).expect("QMP operation response");
                if execute == "system_powerdown" {
                    // SAFETY: pid names the child created by this test and
                    // still held above.
                    unsafe {
                        kill(pid as pid_t, SIGTERM);
                    }
                }
            }
            operations
        });
        let recovery = super::recover_cleanup(&reports, Some(&table));
        let _ = child.kill();
        let _ = child.wait();
        let operations = server.join().expect("QMP server");
        recovery.expect("owned VM must be recovered even when guest_pending is false");
        assert_eq!(operations, ["query-uuid", "system_powerdown"]);
        let session: Value =
            from_slice(&fs::read(entry.join("windows-session.json")).expect("updated session")).expect("session JSON");
        assert_eq!(session["owned_stop_pending"], false);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn test_unknown_owned_identity_keeps_shutdown_pending_without_connecting() {
        let root = tempdir().expect("unknown ownership fixture");
        let reports = root.path().join("reports");
        let entry = reports.join("entry-0");
        fs::create_dir_all(&entry).expect("entry");
        let (mut backend, mut context) = fixture(root.path(), "import sys;sys.exit(9)");
        context.report_dir = entry.clone();
        backend.owned_stop_pending = true;
        backend.owned = Some(super::OwnedVm {
            host_id: crate::process_identity::host_id(),
            boot_id: crate::process_identity::boot_id(),
            pid: None,
            process_start: None,
            uuid: "12345678-1234-1234-1234-123456789abc".into(),
        });
        backend.persist_session(&context).expect("unknown ownership intent");
        let table = TomlValue::try_from(backend.settings.as_ref().expect("settings")).expect("settings table");
        let error = super::recover_cleanup(&reports, Some(&table))
            .expect_err("unknown spawned process must not become borrowed or complete");
        assert!(format!("{error:#}").contains("identity is unknown"));
        let session: Value = from_slice(&fs::read(entry.join("windows-session.json")).expect("preserved session"))
            .expect("session JSON");
        assert_eq!(session["owned_stop_pending"], true);
    }

    #[test]
    #[ignore = "subprocess fixture is killed to model controller SIGKILL"]
    fn test_vm_owner_crash_fixture() {
        let Some(root) = std::env::var_os("RS_INFRA_WINDOWS_CRASH_FIXTURE") else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let (mut backend, mut context) = fixture(
            &root,
            r#"import json,sys
r=json.load(sys.stdin)
print(json.dumps({'protocol_version':1,'request_id':r['request_id'],'run_id':r['run_id'],'ok':True,'payload':{'registered':True},'error':None}))
"#,
        );
        context.report_dir = root.join("reports/entry-0");
        fs::create_dir_all(&context.report_dir).expect("entry reports");
        backend.settings.as_mut().expect("settings").qemu = root.join("fake-qemu");
        backend.connect(&context, true).expect("owned fake QEMU startup");
        fs::write(root.join("controller-ready"), b"ready").expect("controller ready");
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn test_controller_sigkill_preserves_owned_vm_shutdown_registration() {
        let root = tempdir().expect("controller crash fixture");
        let qemu = root.path().join("fake-qemu");
        fs::write(
            &qemu,
            r#"#!/usr/bin/python3
import sys,json,socket,pathlib
args=sys.argv[1:]
path=args[args.index('-qmp')+1][5:].split(',')[0]
uuid=args[args.index('-uuid')+1]
s=socket.socket(socket.AF_UNIX);s.bind(path);s.listen()
stopping=False
while not stopping:
 c,_=s.accept();f=c.makefile('rwb',buffering=0)
 f.write((json.dumps({'QMP':{}})+'\n').encode())
 json.loads(f.readline());f.write((json.dumps({'return':{},'id':'capabilities'})+'\n').encode())
 r=json.loads(f.readline());op=r['execute']
 payload={'UUID':uuid} if op=='query-uuid' else {'status':'running'}
 f.write((json.dumps({'return':payload,'id':'command'})+'\n').encode())
 c.close();stopping=op in ['system_powerdown','quit']
s.close();pathlib.Path(path).unlink()
"#,
        )
        .expect("fake QEMU");
        fs::set_permissions(&qemu, fs::Permissions::from_mode(0o700)).expect("executable QEMU");
        let mut controller = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "backend::windows::windows_backend::tests::test_vm_owner_crash_fixture",
                "--ignored",
            ])
            .env("RS_INFRA_WINDOWS_CRASH_FIXTURE", root.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("controller fixture");
        let started = std::time::Instant::now();
        while !root.path().join("controller-ready").exists() && started.elapsed() < Duration::from_secs(30) {
            if controller.try_wait().expect("poll controller").is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let ready = root.path().join("controller-ready").exists();
        controller.kill().expect("SIGKILL controller");
        controller.wait().expect("reap controller");
        assert!(ready, "controller must have persisted its real spawned child identity");
        let entry = root.path().join("reports/entry-0");
        let mut session: Value = from_slice(&fs::read(entry.join("windows-session.json")).expect("durable ownership"))
            .expect("session JSON");
        assert_eq!(session["owned_stop_pending"], true);
        assert!(
            session["owned"]["process_start"]
                .as_str()
                .is_some_and(|start| !start.is_empty())
        );
        session["guest_pending"] = true.into();
        session["context"]["cleanup"] = "disabled".into();
        fs::write(
            entry.join("windows-session.json"),
            to_vec(&session).expect("retained session"),
        )
        .expect("persist retained session");
        fs::write(root.path().join("retained-guest-input"), "retain source and target").expect("retained fixture");
        let original_token = session["token"].clone();
        let (mut backend, _) = fixture(root.path(), "import sys;sys.exit(9)");
        backend.settings.as_mut().expect("settings").qemu = qemu;
        let table = TomlValue::try_from(backend.settings.as_ref().expect("settings")).expect("settings table");
        let recovery = super::recover_stop(&root.path().join("reports"), Some(&table));
        if recovery.is_err()
            && let Some(pid) = session["owned"]["pid"].as_u64()
        {
            // SAFETY: this failure cleanup targets only the recorded fake-QEMU
            // test child.
            unsafe {
                kill(pid as pid_t, SIGKILL);
            }
        }
        recovery.expect("SIGKILL recovery must stop original owned QEMU without a live Child handle");
        let session: Value = from_slice(&fs::read(entry.join("windows-session.json")).expect("recovered session"))
            .expect("session JSON");
        if session["owned_stop_pending"] != false
            && let Some(pid) = session["owned"]["pid"].as_u64()
        {
            // SAFETY: dispose only this test's fake-QEMU process after a
            // failing assertion.
            unsafe {
                kill(pid as pid_t, SIGKILL);
            }
        }
        assert_eq!(session["owned_stop_pending"], false);
        assert_eq!(session["guest_pending"], true);
        assert_eq!(session["token"], original_token);
        assert_eq!(
            fs::read_to_string(root.path().join("retained-guest-input")).expect("retained input"),
            "retain source and target"
        );
    }

    #[test]
    fn test_oversized_prepare_is_not_sent_and_leaves_no_guest_pending() {
        let root = tempdir().expect("local frame rejection fixture");
        let (mut backend, context) = fixture(
            root.path(),
            "import pathlib;pathlib.Path('ssh-invoked').write_text('unexpected transport')",
        );
        backend.persist_session(&context).expect("initial session");
        let entries: Vec<_> = (0..20_000)
            .map(|index| crate::transfer::Entry {
                path: format!("{}-{index}", "a".repeat(200)),
                directory: true,
                size: 0,
                digest: String::new(),
            })
            .collect();
        crate::transfer::validate_manifest(&entries).expect("portable valid manifest");
        let error = backend
            .begin_upload(&entries, &context)
            .expect_err("request must exceed the 4 MiB frame limit");
        assert!(format!("{error:#}").contains("frame limit"));
        assert!(
            !root.path().join("ssh-invoked").exists(),
            "local validation must happen before SSH starts"
        );
        assert!(
            !backend.prepared,
            "a definitely unsent request must not mark guest artifacts pending"
        );
        let session: Value = from_slice(&fs::read(root.path().join("windows-session.json")).expect("durable session"))
            .expect("session JSON");
        assert_eq!(session["guest_pending"], false);
    }

    #[test]
    fn test_prepare_spawn_failure_revokes_durable_guest_pending() {
        let root = tempdir().expect("unsent spawn failure fixture");
        let (mut backend, context) = fixture(root.path(), "");
        backend.settings.as_mut().expect("settings").ssh = root.path().join("missing-ssh");
        backend.persist_session(&context).expect("initial session");
        let error = backend
            .begin_upload(&[], &context)
            .expect_err("missing SSH must fail before executing transport");
        assert!(crate::process::process_not_started(&error));
        assert!(!backend.prepared);
        let session: Value =
            from_slice(&fs::read(root.path().join("windows-session.json")).expect("durable unsent state"))
                .expect("session JSON");
        assert_eq!(session["guest_pending"], false);
    }
}
