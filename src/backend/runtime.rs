//! Protocol/event-loop data shared by nested and offscreen backends.
use crate::compositor::{ClientState, LingxiState};
use smithay::reexports::{
    calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic},
    wayland_server::Display,
};
use std::{
    collections::HashSet,
    io,
    os::fd::{AsFd, FromRawFd, OwnedFd},
    time::{Duration, Instant},
};

#[derive(Default, serde::Serialize)]
pub(crate) struct RuntimeStats {
    pub dispatches: u64,
    pub wayland_wakeups: u64,
    pub child_wakeups: u64,
}

impl std::fmt::Display for RuntimeStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "dispatches={} wayland_wakeups={} child_wakeups={}",
            self.dispatches, self.wayland_wakeups, self.child_wakeups
        )
    }
}

#[derive(Default)]
pub(crate) struct RuntimeState {
    watched_children: HashSet<u32>,
    unwatchable_children: HashSet<u32>,
    pub stats: RuntimeStats,
    pub(crate) control_server: Option<crate::control::ipc::Server>,
    pub(crate) notification_server: Option<crate::notifications::bus::Server>,
    pub(crate) media_worker: Option<crate::media::worker::Worker>,
    pub(crate) virtual_outputs: Vec<VirtualOutput>,
    auth_watch: Option<crate::auth::process::Attempt>,
    auth_tokens: Vec<smithay::reexports::calloop::RegistrationToken>,
}
pub(crate) struct VirtualOutput {
    pub key: String,
    pub output: smithay::output::Output,
    pub base_transform: smithay::utils::Transform,
}

impl RuntimeState {
    pub fn maintenance_deadline(&self, state: &LingxiState, now: Instant) -> Option<Instant> {
        // pidfd is supported on current Linux kernels. Only genuinely unsupported
        // children need a slow compatibility poll, never an unconditional tick.
        state
            .children
            .iter()
            .chain(state.native_lock.retiring.iter())
            .any(|child| self.unwatchable_children.contains(&child.id()))
            .then_some(now + Duration::from_secs(1))
    }
}

pub struct CompositorData {
    pub state: LingxiState,
    pub display: Display<LingxiState>,
    pub(crate) runtime: RuntimeState,
}

impl CompositorData {
    pub fn new(state: LingxiState, display: Display<LingxiState>) -> Self {
        Self {
            state,
            display,
            runtime: RuntimeState::default(),
        }
    }
}

pub(crate) trait RuntimeData {
    fn runtime_parts(
        &mut self,
    ) -> (
        &mut LingxiState,
        &mut Display<LingxiState>,
        &mut RuntimeState,
    );
    fn apply_reload(
        &mut self,
        config: crate::config::LingxiConfig,
    ) -> Result<serde_json::Value, String> {
        let (state, _, runtime) = self.runtime_parts();
        let prepared = state.prepare_config(config)?;
        ensure_virtual_outputs(state, runtime);
        let caps = virtual_capabilities(&runtime.virtual_outputs);
        let plan = crate::config::outputs::resolve(&prepared.config.outputs, &caps)?;
        state.apply_config(prepared);
        apply_virtual_outputs(state, &runtime.virtual_outputs, &plan);
        state.control.capabilities = caps;
        Ok(state.control_snapshot(crate::control::Query::Config))
    }
}

fn ensure_virtual_outputs(state: &LingxiState, runtime: &mut RuntimeState) {
    if runtime.virtual_outputs.is_empty() {
        runtime.virtual_outputs = state
            .space
            .outputs()
            .filter_map(|output| {
                let id = state.outputs.output_id(output)?;
                Some(VirtualOutput {
                    key: state.outputs.key(id)?.into(),
                    output: output.clone(),
                    base_transform: output.current_transform(),
                })
            })
            .collect();
    }
}
fn virtual_capabilities(
    outputs: &[VirtualOutput],
) -> Vec<crate::config::outputs::OutputCapabilities> {
    outputs
        .iter()
        .filter_map(|entry| {
            Some(crate::config::outputs::OutputCapabilities {
                key: entry.key.clone(),
                name: entry.output.name(),
                modes: entry.output.modes(),
                current: entry.output.current_mode()?,
                preferred: entry.output.preferred_mode()?,
                base_transform: entry.base_transform,
            })
        })
        .collect()
}
fn apply_virtual_outputs(
    state: &mut LingxiState,
    outputs: &[VirtualOutput],
    plan: &[crate::config::outputs::ResolvedOutput],
) {
    if state.output_plan_matches(plan) {
        return;
    }
    let desired = plan
        .iter()
        .filter(|resolved| resolved.enabled)
        .map(|resolved| {
            let output = &outputs
                .iter()
                .find(|entry| entry.key == resolved.key)
                .unwrap()
                .output;
            output.change_current_state(
                Some(resolved.mode),
                Some(resolved.transform),
                Some(resolved.scale()),
                Some(resolved.position),
            );
            (resolved.key.clone(), output.clone())
        })
        .collect();
    state.reconcile_outputs(desired);
}
pub(crate) fn initialize_virtual_outputs<D: RuntimeData>(data: &mut D) -> Result<(), String> {
    let (state, _, runtime) = data.runtime_parts();
    ensure_virtual_outputs(state, runtime);
    let caps = virtual_capabilities(&runtime.virtual_outputs);
    let plan = crate::config::outputs::resolve(&state.config.outputs, &caps)?;
    apply_virtual_outputs(state, &runtime.virtual_outputs, &plan);
    state.control.capabilities = caps;
    Ok(())
}
pub(crate) fn register_control<D: RuntimeData + 'static>(
    handle: &LoopHandle<'static, D>,
    data: &mut D,
) -> io::Result<()> {
    if data.runtime_parts().0.greeter.is_some() {
        return register_greeter(handle, data);
    }
    use smithay::reexports::calloop::channel::{Event, channel};
    let (sender, channel) = channel::<crate::control::ipc::Pending>();
    handle.insert_source(channel,|event,_,data| {
        if let Event::Msg(pending)=event {
            let reloading=matches!(&pending.command,crate::control::ipc::PendingCommand::Reload(_));
            let result=match pending.command {
                crate::control::ipc::PendingCommand::ShowDesktop => {
                    let (state,_,_) = data.runtime_parts();
                    state.control_command(crate::control::Command::Action(crate::input::Action::ToggleShowDesktop));
                    Ok(serde_json::json!({"showing_desktop":state.showing_desktop()}))
                }
                crate::control::ipc::PendingCommand::DismissNotifications => {
                    Ok(data.runtime_parts().0.dismiss_notifications())
                }
                crate::control::ipc::PendingCommand::ToggleNotificationDnd => {
                    Ok(data.runtime_parts().0.toggle_notification_dnd())
                }
                crate::control::ipc::PendingCommand::Media(action) => {
                    data.runtime_parts().0.request_media(action)
                }
                crate::control::ipc::PendingCommand::Query(query) => {
                    let (state,_,_)=data.runtime_parts();
                    Ok(state.control_command(crate::control::Command::Query(query)))
                }
                crate::control::ipc::PendingCommand::Lock => {
                    let (state,_,_)=data.runtime_parts();
                    state.request_lock().map(|()|state.lock_snapshot())
                }
                crate::control::ipc::PendingCommand::Screenshot{kind,target,edit,cursor}=>{
                    let (state,_,_)=data.runtime_parts();state.request_screenshot(&kind,target,edit,cursor)
                }
                crate::control::ipc::PendingCommand::Reload(config) => config.and_then(|config|data.apply_reload(config)),
            };
            if let Err(error)=&result {
                if reloading {
                let (state,_,_)=data.runtime_parts();
                state.control.last_error=Some(error.clone());
                tracing::warn!(%error,"Runtime configuration rejected; active configuration retained");
                }
            }
            pending.reply.send(result);
        }
    }).map_err(|error|io::Error::other(format!("Cannot register control channel: {error}")))?;
    let (capture_sender, capture_channel) =
        smithay::reexports::calloop::channel::channel::<crate::compositor::capture::CaptureEvent>();
    handle
        .insert_source(capture_channel, |event, _, data| {
            if let Event::Msg(message) = event {
                let (state, _, _) = data.runtime_parts();
                state.handle_capture_event(message);
            }
        })
        .map_err(|e| io::Error::other(e.to_string()))?;
    let (state, _, _) = data.runtime_parts();
    state.capture.sender = Some(capture_sender);
    let (clipboard_sender, clipboard_channel) = smithay::reexports::calloop::channel::channel::<
        crate::compositor::clipboard::ClipboardEvent,
    >();
    handle
        .insert_source(clipboard_channel, |event, _, data| {
            if let Event::Msg(message) = event {
                let (state, _, _) = data.runtime_parts();
                state.handle_clipboard_event(message);
            }
        })
        .map_err(|e| io::Error::other(e.to_string()))?;
    let (state, _, runtime) = data.runtime_parts();
    state.clipboard.sender = Some(clipboard_sender);
    let directory = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is required for control IPC"))?;
    let (server, trigger) =
        crate::control::ipc::Server::start(&directory, state.config.source_path.clone(), sender)?;
    state.control.socket = Some(server.path().to_path_buf());
    state.control.trigger = Some(trigger);
    tracing::info!(socket=%server.path().display(),"Lingxi control IPC ready");
    runtime.control_server = Some(server);
    Ok(())
}

fn register_greeter<D: RuntimeData + 'static>(
    handle: &LoopHandle<'static, D>,
    data: &mut D,
) -> io::Result<()> {
    let Some(fd) = data
        .runtime_parts()
        .0
        .greeter
        .as_ref()
        .and_then(|g| g.event_fd())
    else {
        return Ok(());
    };
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
    if copy < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(copy) };
    handle
        .insert_source(
            Generic::new(fd, Interest::READ, Mode::Level),
            |_, _, data| {
                let state = data.runtime_parts().0;
                state.tick_greeter();
                Ok(if state.shutdown_requested {
                    PostAction::Remove
                } else {
                    PostAction::Continue
                })
            },
        )
        .map_err(|e| io::Error::other(e.to_string()))?;
    Ok(())
}

/// Native backends alone may control the user's system audio. Nested/headless
/// development compositors keep their clients' media keys and host audio intact.
pub(crate) fn register_media<D: RuntimeData + 'static>(
    handle: &LoopHandle<'static, D>,
    data: &mut D,
) -> Result<(), String> {
    if data.runtime_parts().0.greeter.is_some() {
        return Ok(());
    }
    let (sender, channel) =
        smithay::reexports::calloop::channel::sync_channel::<crate::media::Event>(1);
    handle
        .insert_source(channel, |event, _, data| {
            let state = data.runtime_parts().0;
            match event {
                smithay::reexports::calloop::channel::Event::Msg(event) => {
                    state.handle_media_event(event)
                }
                smithay::reexports::calloop::channel::Event::Closed => {
                    state.media.unavailable("Media worker stopped".into())
                }
            }
        })
        .map_err(|error| error.to_string())?;
    let (worker, control) = crate::media::worker::Worker::start(sender)?;
    let (state, _, runtime) = data.runtime_parts();
    state.media.control = Some(control);
    runtime.media_worker = Some(worker);
    Ok(())
}

/// Called only by the native backend after exporting its desktop environment.
/// Nested development compositors never take another desktop's notification name.
pub(crate) fn register_notifications<D: RuntimeData + 'static>(
    handle: &LoopHandle<'static, D>,
    data: &mut D,
) -> Result<(), String> {
    if data.runtime_parts().0.greeter.is_some() {
        return Ok(());
    }
    if !data.runtime_parts().0.config.notifications.enabled {
        return Ok(());
    }
    let (sender, channel) =
        smithay::reexports::calloop::channel::channel::<crate::notifications::bus::Event>();
    handle
        .insert_source(channel, |event, _, data| {
            if let smithay::reexports::calloop::channel::Event::Msg(event) = event {
                data.runtime_parts().0.handle_notification_event(event);
            }
        })
        .map_err(|error| error.to_string())?;
    let (server, sender) = crate::notifications::bus::Server::start(sender)?;
    let (state, _, runtime) = data.runtime_parts();
    state.notifications.bus = Some(sender);
    runtime.notification_server = Some(server);
    Ok(())
}

impl RuntimeData for CompositorData {
    fn runtime_parts(
        &mut self,
    ) -> (
        &mut LingxiState,
        &mut Display<LingxiState>,
        &mut RuntimeState,
    ) {
        (&mut self.state, &mut self.display, &mut self.runtime)
    }
}

pub(crate) fn register_display<D: RuntimeData + 'static>(
    handle: &LoopHandle<'static, D>,
    display: &Display<LingxiState>,
) -> io::Result<()> {
    // Keep ownership of Display in the backend data; a duplicated polling fd
    // observes the same readiness without unsafe mutation of Generic metadata.
    let fd = display.as_fd().try_clone_to_owned()?;
    handle
        .insert_source(
            Generic::new(fd, Interest::READ, Mode::Level),
            |_, _, data| {
                let (state, display, runtime) = data.runtime_parts();
                runtime.stats.wayland_wakeups += 1;
                match display.dispatch_clients(state) {
                    // The system-libwayland backend does not report a protocol request
                    // count here. Count actual wakeups, not this backend-specific value.
                    Ok(_) => {}
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(error) => {
                        tracing::error!(%error, "Wayland display dispatch failed");
                        return Err(error);
                    }
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|error| io::Error::other(format!("Cannot register Wayland display: {error}")))?;
    Ok(())
}

fn child_pidfd(pid: u32) -> io::Result<OwnedFd> {
    // SAFETY: pidfd_open has two integer arguments and creates a new CLOEXEC fd.
    // It does not signal the child or take ownership of its process handle.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: this successful syscall returned a new, uniquely owned fd.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }
}

pub(crate) fn watch_children<D: RuntimeData + 'static>(
    handle: &LoopHandle<'static, D>,
    data: &mut D,
) {
    watch_authentication(handle, data);
    let (state, _, runtime) = data.runtime_parts();
    let alive: HashSet<_> = state
        .children
        .iter()
        .chain(state.native_lock.retiring.iter())
        .map(|child| child.id())
        .collect();
    runtime
        .unwatchable_children
        .retain(|pid| alive.contains(pid));
    for pid in alive {
        if runtime.watched_children.contains(&pid) || runtime.unwatchable_children.contains(&pid) {
            continue;
        }
        match child_pidfd(pid) {
            Ok(fd) => {
                let result = handle.insert_source(
                    Generic::new(fd, Interest::READ, Mode::Level),
                    move |_, _, data| {
                        let (_, _, runtime) = data.runtime_parts();
                        runtime.watched_children.remove(&pid);
                        runtime.stats.child_wakeups += 1;
                        Ok(PostAction::Remove)
                    },
                );
                if result.is_ok() {
                    runtime.watched_children.insert(pid);
                } else {
                    runtime.unwatchable_children.insert(pid);
                }
            }
            Err(error) => {
                tracing::debug!(pid, %error, "pidfd unavailable; child reaping uses compatibility timer");
                runtime.unwatchable_children.insert(pid);
            }
        }
    }
}

fn watch_authentication<D: RuntimeData + 'static>(handle: &LoopHandle<'static, D>, data: &mut D) {
    let (state, _, runtime) = data.runtime_parts();
    let attempt = state.native_lock.auth.as_ref().map(|auth| auth.attempt);
    if runtime.auth_watch == attempt {
        return;
    }
    for token in runtime.auth_tokens.drain(..) {
        handle.remove(token);
    }
    runtime.auth_watch = attempt;
    let Some(auth) = &mut state.native_lock.auth else {
        return;
    };
    let attempt = auth.attempt;
    if let Ok(socket) = auth.socket().try_clone() {
        match handle.insert_source(
            Generic::new(socket, Interest::READ, Mode::Level),
            move |_, _, data| {
                let (state, _, _) = data.runtime_parts();
                state.poll_authentication();
                let remove = state
                    .native_lock
                    .auth
                    .as_ref()
                    .is_none_or(|auth| auth.attempt != attempt || auth.eof());
                Ok(if remove {
                    PostAction::Remove
                } else {
                    PostAction::Continue
                })
            },
        ) {
            Ok(token) => runtime.auth_tokens.push(token),
            Err(_) => auth.fallback_poll = true,
        }
    } else {
        auth.fallback_poll = true;
    }
    match child_pidfd(auth.pid()).and_then(|fd| {
        handle
            .insert_source(
                Generic::new(fd, Interest::READ, Mode::Level),
                move |_, _, data| {
                    let (state, _, _) = data.runtime_parts();
                    state.poll_authentication();
                    Ok(PostAction::Remove)
                },
            )
            .map_err(|e| io::Error::other(e.to_string()))
    }) {
        Ok(token) => runtime.auth_tokens.push(token),
        Err(_) => auth.fallback_poll = true,
    }
}

pub fn accept_client(
    state: &LingxiState,
    display: &Display<LingxiState>,
    stream: std::os::unix::net::UnixStream,
) {
    if state.greeter.is_some() {
        return;
    }
    let trusted_input_method = state.input_method_policy.authorizes(&stream);
    let trusted_capture = state.capture.policy.authorizes(&stream);
    let trusted_clipboard = !state.locked && state.clipboard.policy.authorizes(&stream);
    let ui = crate::security::peer_pid(&stream)
        .filter(|pid| state.children.iter().any(|child| child.id() == *pid))
        .and_then(|pid| state.capture.editor_pids.get(&pid).copied());
    if trusted_input_method {
        tracing::info!("authorized configured input method connection");
    }
    match display.handle().insert_client(
        stream,
        std::sync::Arc::new(ClientState {
            trusted_input_method,
            trusted_capture,
            trusted_clipboard,
            ui_floating: ui.is_some(),
            ui_output: ui.flatten(),
            ..ClientState::default()
        }),
    ) {
        Ok(client) if trusted_clipboard => {
            let mut clients = state.clipboard.clients.borrow_mut();
            clients.retain(|c| {
                c.get_data::<ClientState>().is_some_and(|data| {
                    !data.disconnected.load(std::sync::atomic::Ordering::Acquire)
                })
            });
            clients.push(client);
        }
        Err(error) => tracing::warn!("client connection rejected: {error}"),
        _ => (),
    }
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
