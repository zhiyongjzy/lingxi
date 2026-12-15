//! Session protection is compositor policy; authentication belongs to the client.
use super::{ClientState, LingxiState, outputs::OutputId};
use smithay::{
    desktop::utils::under_from_surface_tree,
    output::Output,
    reexports::{
        wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1,
        wayland_server::{
            Client, Resource, backend::DisconnectReason, protocol::wl_surface::WlSurface,
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::session_lock::{LockSurface, SessionLocker},
};
use std::{
    collections::HashMap,
    os::fd::AsRawFd,
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        process::CommandExt,
    },
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LockFrame {
    pub output: OutputId,
    pub epoch: u64,
    pub generation: u64,
}
struct Coverage {
    geometry: OutputState,
    generation: u64,
    presented: bool,
}
#[derive(PartialEq)]
struct OutputState {
    output: Output,
    mode: Option<smithay::output::Mode>,
    scale: f64,
    transform: smithay::utils::Transform,
    position: Point<i32, Logical>,
}
/// Output association is compositor policy; the released LockSurface API does
/// not expose an output. Keep the wl_output callback's canonical Output here.
pub(crate) struct OutputLockSurface {
    pub surface: LockSurface,
    pub output: Output,
}
#[derive(Default)]
pub(crate) struct SessionLock {
    pub active: bool,
    pub epoch: u64,
    pub confirmed: bool,
    pub error: Option<String>,
    confirmation: Option<SessionLocker>,
    owner: Option<ExtSessionLockV1>,
    client: Option<Client>,
    pid: Option<u32>,
    pub surfaces: HashMap<OutputId, OutputLockSurface>,
    coverage: HashMap<OutputId, Coverage>,
    next_generation: u64,
    pub display_available: bool,
    startup_deadline: Option<Instant>,
    retry: Option<Instant>,
    attempts: u32,
    artifact: Option<LaunchArtifact>,
}
struct LaunchArtifact(std::path::PathBuf);
enum ChildStatus {
    Running,
    Exited,
    Reaped,
    Unknown,
}
fn child_status(pid: u32) -> ChildStatus {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    // Inspect only our child, without reaping: its PID/group identity remains
    // reserved until the controller revokes the connection and cleans the group.
    loop {
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result != 0 {
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(libc::ECHILD) => return ChildStatus::Reaped,
                _ => return ChildStatus::Unknown,
            }
        }
        return if unsafe { info.assume_init().si_pid() } == pid as i32 {
            ChildStatus::Exited
        } else {
            ChildStatus::Running
        };
    }
}
impl Drop for LaunchArtifact {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("hyprlock.conf"));
        let _ = std::fs::remove_dir(&self.0);
    }
}
impl SessionLock {
    pub(crate) fn begin_native(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.confirmed = false;
        self.coverage.clear();
        self.error = None;
    }
    pub(crate) fn finish_native(&mut self) {
        self.confirmed = false;
        self.coverage.clear();
    }
    pub(crate) fn new() -> Self {
        let mut state = Self::default();
        state.display_available = true;
        state
    }
    pub(crate) fn phase(&self) -> &'static str {
        if !self.active {
            "unlocked"
        } else if self.client.is_none() {
            "orphaned"
        } else if self.confirmed {
            "locked"
        } else {
            "securing"
        }
    }
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.retry.into_iter().chain(self.startup_deadline).min()
    }
    fn invalidate(&mut self) {
        for coverage in self.coverage.values_mut() {
            self.next_generation += 1;
            coverage.generation = self.next_generation;
            coverage.presented = false;
        }
    }
}

impl LingxiState {
    pub(crate) fn request_lock(&mut self) -> Result<(), String> {
        let result = if self.config.input.experimental_internal_lock
            || self.config.lock.backend == crate::config::LockBackend::Native
        {
            if self.session_lock.active {
                Err("External lock already active".into())
            } else {
                if !std::path::Path::new("/etc/pam.d")
                    .join(&self.config.lock.pam_service)
                    .is_file()
                {
                    Err(format!(
                        "PAM service /etc/pam.d/{} is missing",
                        self.config.lock.pam_service
                    ))
                } else {
                    self.begin_internal_lock();
                    Ok(())
                }
            }
        } else {
            self.request_session_lock()
        };
        if let Err(error) = &result {
            self.session_lock.error = Some(error.clone());
            tracing::warn!(%error,"Lock request failed");
        }
        result
    }
    pub(crate) fn lock_snapshot(&self) -> serde_json::Value {
        let ready = if self.native_lock_active() {
            let view = self.scene_cache.native_lock.borrow();
            self.outputs
                .active_ids()
                .into_iter()
                .filter(|id| view.ready(*id))
                .map(|id| id.0)
                .collect::<Vec<_>>()
        } else {
            self.session_lock
                .surfaces
                .iter()
                .filter_map(|(id, s)| {
                    (self.outputs.output(*id) == Some(&s.output)
                        && s.surface.alive()
                        && smithay::backend::renderer::utils::with_renderer_surface_state(
                            s.surface.wl_surface(),
                            |state| state.buffer().is_some(),
                        )
                        .unwrap_or(false))
                    .then_some(id.0)
                })
                .collect()
        };
        serde_json::json!({"backend":if !self.session_lock.active && (self.native_lock_active() || self.config.lock.backend==crate::config::LockBackend::Native || self.config.input.experimental_internal_lock) {"native"} else {"external"},"phase":if self.native_lock_active() {if self.native_lock.busy() {"authenticating"} else if self.session_lock.confirmed {"locked"} else {"locking"}} else {self.session_lock.phase()},"epoch":self.session_lock.epoch,
            "protected":self.locked,"confirmed":self.session_lock.confirmed,
            "client_pid":self.session_lock.pid,"auth_pid":self.native_lock.auth.as_ref().map(|a|a.pid()),"last_error":self.native_lock.error.as_ref().or(self.session_lock.error.as_ref()),
            "ready_outputs":ready,
            "covered_outputs":self.session_lock.coverage.iter().filter_map(|(id,c)|c.presented.then_some(id.0)).collect::<Vec<_>>()})
    }
    pub(crate) fn request_session_lock(&mut self) -> Result<(), String> {
        if self.locked && !self.session_lock.active {
            return Err("Internal lock already active".into());
        }
        if self.session_lock.client.is_some() {
            if self.session_lock.active {
                return Ok(());
            }
            self.abandon_lock_client("Previous locker is exiting");
        }
        self.session_lock.retry = None;
        self.session_lock.attempts = 0;
        self.launch_lock_client()
    }
    fn launch_lock_client(&mut self) -> Result<(), String> {
        use std::process::{Command, Stdio};
        let args = self.config.lock.command.clone();
        let (server, child_socket) =
            std::os::unix::net::UnixStream::pair().map_err(|e| e.to_string())?;
        let mut artifact = None;
        let mut args = args;
        if args.iter().any(|arg| arg == "{default-config}") {
            let pam = &self.config.lock.pam_service;
            // Hyprlock currently tests /etc/pam.d itself before using PAM. Do not
            // accidentally trigger its fallback to a different auth service.
            if !std::path::Path::new("/etc/pam.d").join(pam).is_file() {
                return Err(format!(
                    "PAM service /etc/pam.d/{pam} is missing; configure lock.pam_service explicitly"
                ));
            }
            let runtime =
                std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is required")?;
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_nanos();
            let dir = std::path::PathBuf::from(runtime)
                .join(format!("lingxi-lock-{}-{unique:x}", std::process::id()));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .map_err(|e| e.to_string())?;
            artifact = Some(LaunchArtifact(dir.clone()));
            let path = dir.join("hyprlock.conf");
            let template =
                include_str!("../../resources/hyprlock.conf").replace("@PAM_SERVICE@", pam);
            use std::io::Write;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .and_then(|mut file| file.write_all(template.as_bytes()))
                .map_err(|e| e.to_string())?;
            for arg in &mut args {
                if arg == "{default-config}" {
                    *arg = path.to_string_lossy().into_owned();
                }
            }
        }
        let fd = child_socket.as_raw_fd();
        let mut command = Command::new(&args[0]);
        command
            .args(&args[1..])
            .env("WAYLAND_SOCKET", fd.to_string())
            .env_remove("LINGXI_SOCKET")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        // Only the dedicated Wayland FD is inherited; UnixStream::pair marks
        // both endpoints CLOEXEC. Keep the child in an owned process group.
        unsafe {
            command.pre_exec(move || {
                if libc::setpgid(0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command
            .spawn()
            .map_err(|e| format!("Cannot start lock client {}: {e}", args[0]))?;
        let pid = child.id();
        drop(child_socket);
        let client = match self.display_handle.insert_client(
            server,
            std::sync::Arc::new(ClientState {
                trusted_lock: true,
                wake: Some(self.loop_signal.clone()),
                ..ClientState::default()
            }),
        ) {
            Ok(client) => client,
            Err(error) => {
                let mut child = child;
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.to_string());
            }
        };
        self.session_lock.epoch += 1;
        self.session_lock.active = true;
        self.session_lock.confirmed = false;
        self.session_lock.owner = None;
        self.session_lock.confirmation = None;
        self.session_lock.client = Some(client);
        self.session_lock.pid = Some(pid);
        self.session_lock.artifact = artifact;
        self.session_lock.error = None;
        self.session_lock.surfaces.clear();
        self.session_lock.startup_deadline =
            Some(Instant::now() + Duration::from_millis(self.config.lock.startup_timeout_ms));
        self.session_lock.invalidate();
        self.children.push(child);
        self.protect_session();
        self.sync_lock_outputs();
        Ok(())
    }
    pub(crate) fn accept_session_lock(&mut self, confirmation: SessionLocker) {
        let lock = confirmation.ext_session_lock();
        if !self.session_lock.active
            || self.session_lock.owner.is_some()
            || self.session_lock.client.is_none()
            || lock.client().map(|c| c.id()) != self.session_lock.client.as_ref().map(Client::id)
        {
            return; // Dropping the confirmation rejects only this lock object.
        }
        self.session_lock.owner = Some(lock.clone());
        self.session_lock.confirmation = Some(confirmation);
        self.maybe_confirm_lock();
    }
    pub(crate) fn unlock_session(&mut self) {
        if !self.session_lock.active || !self.session_lock.confirmed {
            return;
        }
        self.session_lock.active = false;
        self.session_lock.confirmed = false;
        self.session_lock.confirmation = None;
        self.session_lock.owner = None;
        self.session_lock.surfaces.clear();
        self.session_lock.retry = None;
        self.session_lock.startup_deadline = None;
        self.session_lock.coverage.clear();
        // Keep process supervision until the client exits. A valid unlock may
        // precede its final wl_display.sync and process exit.
        self.locked = false;
        self.relayout();
        self.restore_workspace_focus();
        self.refresh_pointer_focus();
        self.mark_dirty();
    }
    pub(crate) fn add_lock_surface(&mut self, surface: LockSurface, output: Output) {
        // Use the published API and the controller-owned connection. Smithay
        // 0.7 does not expose this surface's lock-resource identity.
        if !self.session_lock.active
            || self.session_lock.owner.is_none()
            || self.session_lock.client.is_none()
            || surface.wl_surface().client().map(|c| c.id())
                != self.session_lock.client.as_ref().map(Client::id)
        {
            return;
        }
        let Some(mode) = output.current_mode() else {
            return;
        };
        // Initial configure still needs a valid size if a bound output retired
        // between the client's request and dispatch. Do not route input there.
        let size: smithay::utils::Size<i32, Logical> = output
            .current_transform()
            .transform_size(mode.size)
            .to_f64()
            .to_logical(output.current_scale().fractional_scale())
            .to_i32_ceil();
        surface
            .with_pending_state(|state| state.size = Some((size.w as u32, size.h as u32).into()));
        surface.send_configure();
        let Some(id) = self.outputs.protocol_output_id(&output) else {
            return;
        };
        if self
            .outputs
            .output(id)
            .is_some_and(|active| active != &output)
        {
            return;
        }
        let root = surface.wl_surface().clone();
        self.session_lock
            .surfaces
            .insert(id, OutputLockSurface { surface, output });
        self.update_surface_preferences(&root);
        self.mark_dirty();
    }
    pub(crate) fn lock_surface(&self, output: &Output) -> Option<&LockSurface> {
        self.outputs
            .output_id(output)
            .and_then(|id| self.session_lock.surfaces.get(&id))
            .filter(|s| s.surface.alive() && &s.output == output)
            .map(|s| &s.surface)
    }
    pub(crate) fn lock_allows_surface(&self, surface: &WlSurface) -> bool {
        let root = self.surface_root(surface);
        self.session_lock.surfaces.iter().any(|(id, s)| {
            self.outputs.output(*id) == Some(&s.output)
                && s.surface.alive()
                && *s.surface.wl_surface() == root
        })
    }
    pub(crate) fn lock_surface_under(
        &self,
        point: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let output = self.space.output_under(point).next()?;
        let surface = self.lock_surface(output)?;
        let origin = output.current_location();
        under_from_surface_tree(
            surface.wl_surface(),
            point,
            origin,
            smithay::desktop::WindowSurfaceType::ALL,
        )
        .map(|(surface, origin)| (surface, origin.to_f64()))
    }
    pub(crate) fn sync_lock_outputs(&mut self) {
        if !self.locked && !self.session_lock.active {
            return;
        }
        let active = self.outputs.active_ids().to_vec();
        self.session_lock
            .coverage
            .retain(|id, _| active.contains(id));
        self.session_lock.surfaces.retain(|id, s| {
            s.surface.alive()
                && self
                    .outputs
                    .output(*id)
                    .is_none_or(|output| output == &s.output)
        });
        for id in active {
            let output = self.outputs.output(id).unwrap();
            let geometry = OutputState {
                output: output.clone(),
                mode: output.current_mode(),
                scale: output.current_scale().fractional_scale(),
                transform: output.current_transform(),
                position: output.current_location(),
            };
            if self
                .session_lock
                .coverage
                .get(&id)
                .is_none_or(|c| c.geometry != geometry)
            {
                self.session_lock.next_generation += 1;
                self.session_lock.coverage.insert(
                    id,
                    Coverage {
                        geometry,
                        generation: self.session_lock.next_generation,
                        presented: false,
                    },
                );
                if let (Some(surface), Some(rect)) = (
                    self.session_lock.surfaces.get(&id),
                    self.space.output_geometry(output),
                ) {
                    surface.surface.with_pending_state(|state| {
                        state.size = Some((rect.size.w as u32, rect.size.h as u32).into())
                    });
                    surface.surface.send_configure();
                }
                self.needs_render = true;
            }
        }
        self.maybe_confirm_lock();
    }
    pub(crate) fn invalidate_lock_outputs(&mut self) {
        self.session_lock.invalidate();
        self.mark_dirty();
    }
    pub(crate) fn lock_frame(&self, output: &Output) -> Option<LockFrame> {
        if !self.locked {
            return None;
        }
        let id = self.outputs.output_id(output)?;
        let coverage = self.session_lock.coverage.get(&id)?;
        Some(LockFrame {
            output: id,
            epoch: self.session_lock.epoch,
            generation: coverage.generation,
        })
    }
    pub(crate) fn lock_needs_present(&self, output: &Output) -> bool {
        self.locked
            && self
                .outputs
                .output_id(output)
                .and_then(|id| self.session_lock.coverage.get(&id))
                .is_some_and(|c| !c.presented)
    }
    pub(crate) fn confirm_lock_frame(&mut self, frame: LockFrame) {
        if !self.locked || frame.epoch != self.session_lock.epoch {
            return;
        }
        if let Some(coverage) = self.session_lock.coverage.get_mut(&frame.output) {
            if coverage.generation == frame.generation {
                coverage.presented = true;
            }
        }
        self.maybe_confirm_lock();
    }
    fn maybe_confirm_lock(&mut self) {
        // A missing logical output is not proof that the backend has stopped
        // displaying its last frame (especially in a nested window).
        if self.session_lock.display_available
            && !self.session_lock.coverage.is_empty()
            && self.session_lock.coverage.values().all(|c| c.presented)
        {
            if let Some(confirmation) = self.session_lock.confirmation.take() {
                confirmation.lock();
                self.session_lock.confirmed = true;
            } else if self.native_lock_active() && !self.session_lock.confirmed {
                self.session_lock.confirmed = true;
                self.mark_dirty();
            }
        }
    }
    pub(crate) fn tick_session_lock(&mut self) {
        self.sync_lock_outputs();
        let dead = self.session_lock.client.as_ref().is_some_and(|client| {
            client
                .get_data::<ClientState>()
                .is_some_and(|data| data.disconnected.load(std::sync::atomic::Ordering::Acquire))
        }) || self.session_lock.pid.is_some_and(|pid| {
            matches!(child_status(pid), ChildStatus::Exited | ChildStatus::Reaped)
        }) || self
            .session_lock
            .pid
            .is_some_and(|pid| !self.children.iter().any(|child| child.id() == pid));
        let ready = self.session_lock.confirmed
            && self.session_lock.surfaces.iter().any(|(id, surface)| {
                self.outputs.output(*id) == Some(&surface.output)
                    && surface.surface.alive()
                    && smithay::backend::renderer::utils::with_renderer_surface_state(
                        surface.surface.wl_surface(),
                        |state| state.buffer().is_some(),
                    )
                    .unwrap_or(false)
            });
        if ready {
            self.session_lock.startup_deadline = None;
        }
        if dead
            || self
                .session_lock
                .startup_deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.abandon_lock_client(if dead {
                "Lock client disconnected"
            } else {
                "Lock client startup timed out"
            });
        }
        if self.session_lock.active
            && self
                .session_lock
                .retry
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.session_lock.retry = None;
            if let Err(error) = self.launch_lock_client() {
                self.session_lock.error = Some(error);
            }
        }
        if self.session_lock.active && !self.input_paused {
            let current = self.seat.get_keyboard().and_then(|k| k.current_focus());
            if current
                .as_ref()
                .is_none_or(|s| !self.lock_allows_surface(s))
            {
                let focus = self
                    .current_output_id()
                    .and_then(|id| self.session_lock.surfaces.get(&id))
                    .map(|s| &s.surface)
                    .or_else(|| {
                        self.outputs.active_ids().into_iter().find_map(|id| {
                            self.outputs
                                .output(id)
                                .and_then(|output| self.lock_surface(output))
                        })
                    })
                    .filter(|s| s.alive())
                    .map(|s| s.wl_surface().clone());
                self.set_keyboard_focus_with_selection(focus, SERIAL_COUNTER.next_serial());
            }
        }
    }
    fn abandon_lock_client(&mut self, reason: &str) {
        if let Some(client) = self.session_lock.client.take() {
            self.display_handle
                .backend_handle()
                .kill_client(client.id(), DisconnectReason::ConnectionClosed);
        }
        if let Some(pid) = self.session_lock.pid.take() {
            // Group was created by this controller; never signal by process name.
            if matches!(
                child_status(pid),
                ChildStatus::Running | ChildStatus::Exited
            ) {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGTERM);
                }
            }
        }
        self.session_lock.confirmation = None;
        self.session_lock.owner = None;
        self.session_lock.surfaces.clear();
        self.session_lock.artifact = None;
        self.session_lock.startup_deadline = None;
        self.session_lock.error = self.session_lock.active.then(|| reason.to_owned());
        if self.session_lock.active {
            self.session_lock.attempts += 1;
            if self.session_lock.attempts <= self.config.lock.restart_limit {
                self.session_lock.retry = Some(
                    Instant::now()
                        + Duration::from_millis(250 * (1u64 << self.session_lock.attempts.min(4))),
                );
            }
            self.clear_pointer_focus();
            self.set_keyboard_focus_with_selection(None, SERIAL_COUNTER.next_serial());
            self.mark_dirty();
        }
    }
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            if matches!(
                child_status(pid),
                ChildStatus::Running | ChildStatus::Exited
            ) {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGTERM);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "session_lock_tests.rs"]
mod tests;
