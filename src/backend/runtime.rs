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
}

impl RuntimeState {
    pub fn maintenance_deadline(&self, state: &LingxiState, now: Instant) -> Option<Instant> {
        // pidfd is supported on current Linux kernels. Only genuinely unsupported
        // children need a slow compatibility poll, never an unconditional tick.
        state
            .children
            .iter()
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
    let (state, _, runtime) = data.runtime_parts();
    let alive: HashSet<_> = state.children.iter().map(|child| child.id()).collect();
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

pub fn accept_client(
    state: &LingxiState,
    display: &Display<LingxiState>,
    stream: std::os::unix::net::UnixStream,
) {
    let trusted_input_method = state.input_method_policy.authorizes(&stream);
    if trusted_input_method {
        tracing::info!("authorized configured input method connection");
    }
    if let Err(error) = display.handle().insert_client(
        stream,
        std::sync::Arc::new(ClientState {
            trusted_input_method,
            ..ClientState::default()
        }),
    ) {
        tracing::warn!("client connection rejected: {error}");
    }
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
