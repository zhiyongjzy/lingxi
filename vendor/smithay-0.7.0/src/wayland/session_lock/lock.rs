//! ext-session-lock lock.

use super::LockStatus;
use crate::output::Output;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use wayland_server::{backend::ClientId, Weak};

use crate::backend::renderer::buffer_dimensions;
use crate::utils::Size;
use crate::wayland::compositor::SurfaceAttributes;
use crate::wayland::compositor::{self, BufferAssignment};
use crate::wayland::viewporter::{ViewportCachedState, ViewporterSurfaceState};
use _session_lock::ext_session_lock_surface_v1::ExtSessionLockSurfaceV1;
use _session_lock::ext_session_lock_v1::{Error, ExtSessionLockV1, Request};
use wayland_protocols::ext::session_lock::v1::server::{self as _session_lock, ext_session_lock_surface_v1};
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, Resource};

use crate::wayland::session_lock::surface::{ExtLockSurfaceUserData, LockSurface, LockSurfaceAttributes};
use crate::wayland::session_lock::{SessionLockHandler, SessionLockManagerState};

/// Surface role for ext-session-lock surfaces.
const LOCK_SURFACE_ROLE: &str = "ext_session_lock_surface_v1";

/// [`ExtSessionLockV1`] state.
#[derive(Debug)]
pub struct SessionLockState {
    pub(crate) done: Arc<AtomicBool>,
    pub(crate) outputs: Arc<Mutex<HashMap<Output, Weak<ExtSessionLockSurfaceV1>>>>,
}

impl SessionLockState {
    pub(crate) fn new() -> Self {
        Self {
            done: Arc::new(AtomicBool::new(false)),
            outputs: Default::default(),
        }
    }
}

impl<D> Dispatch<ExtSessionLockV1, SessionLockState, D> for SessionLockManagerState
where
    D: Dispatch<ExtSessionLockV1, SessionLockState>,
    D: Dispatch<ExtSessionLockSurfaceV1, ExtLockSurfaceUserData>,
    D: SessionLockHandler,
    D: 'static,
{
    fn request(
        state: &mut D,
        _client: &Client,
        lock: &ExtSessionLockV1,
        request: Request,
        data: &SessionLockState,
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            Request::GetLockSurface { id, surface, output } => {
                // Assign surface a role and ensure it never had one before.
                if compositor::give_role(&surface, LOCK_SURFACE_ROLE).is_err() {
                    lock.post_error(Error::Role, "Surface already has a role.");
                    return;
                }

                // Canonical output identity, not a client's wl_output binding.
                let Some(canonical_output) = Output::from_resource(&output) else {
                    lock.post_error(Error::DuplicateOutput, "Unknown output.");
                    return;
                };
                if data
                    .outputs
                    .lock()
                    .unwrap()
                    .get(&canonical_output)
                    .is_some_and(|surface| surface.upgrade().is_ok_and(|s| s.is_alive()))
                {
                    lock.post_error(Error::DuplicateOutput, "Output is already locked.");
                    return;
                }

                // Ensure surface has no existing buffers attached.
                let has_buffer = compositor::with_states(&surface, |states| {
                    let cached = &states.cached_state;
                    let mut guard = cached.get::<SurfaceAttributes>();
                    let pending = matches!(guard.pending().buffer, Some(BufferAssignment::NewBuffer(_)));
                    let current = matches!(guard.current().buffer, Some(BufferAssignment::NewBuffer(_)));
                    pending || current
                });
                if has_buffer {
                    lock.post_error(Error::AlreadyConstructed, "Surface has a buffer attached.");
                    return;
                }

                let data = ExtLockSurfaceUserData {
                    surface: surface.downgrade(),
                    done: data.done.clone(),
                    output: canonical_output.clone(),
                    outputs: data.outputs.clone(),
                };
                let lock_surface = data_init.init(id, data);
                lock_surface
                    .data::<ExtLockSurfaceUserData>()
                    .unwrap()
                    .outputs
                    .lock()
                    .unwrap()
                    .insert(canonical_output, lock_surface.downgrade());

                // Initialize surface data.
                compositor::with_states(&surface, |states| {
                    let inserted = states.data_map.insert_if_missing_threadsafe(|| {
                        Mutex::new(LockSurfaceAttributes::new(lock_surface.clone()))
                    });

                    if !inserted {
                        let mut attributes = states
                            .data_map
                            .get::<Mutex<LockSurfaceAttributes>>()
                            .unwrap()
                            .lock()
                            .unwrap();
                        *attributes = LockSurfaceAttributes::new(lock_surface.clone());
                    }
                });

                // Add pre-commit hook for updating surface state.
                let hook_surface = lock_surface.downgrade();
                compositor::add_pre_commit_hook::<D, _>(&surface, move |_state, _dh, surface| {
                    let Ok(role) = hook_surface.upgrade() else {
                        return;
                    };
                    if !role.is_alive()
                        || role
                            .data::<ExtLockSurfaceUserData>()
                            .unwrap()
                            .done
                            .load(Ordering::Acquire)
                    {
                        return;
                    }
                    compositor::with_states(surface, |states| {
                        let attributes = states.data_map.get::<Mutex<LockSurfaceAttributes>>();
                        let attributes = attributes.unwrap().lock().unwrap();

                        let Some(state) = attributes.last_acked else {
                            attributes.surface.post_error(
                                ext_session_lock_surface_v1::Error::CommitBeforeFirstAck,
                                "Committed before the first ack_configure.",
                            );
                            return;
                        };

                        // Verify the attached buffer: ext-session-lock requires no NULL buffers
                        // and an exact dimentions match.
                        let mut guard = states.cached_state.get::<SurfaceAttributes>();
                        let surface_attrs = guard.pending();
                        if let Some(assignment) = surface_attrs.buffer.as_ref() {
                            match assignment {
                                BufferAssignment::Removed => {
                                    attributes.surface.post_error(
                                        ext_session_lock_surface_v1::Error::NullBuffer,
                                        "Surface attached a NULL buffer.",
                                    );
                                }
                                BufferAssignment::NewBuffer(buffer) => {
                                    if let Some(buf_size) = buffer_dimensions(buffer) {
                                        let viewport = states
                                            .data_map
                                            .get::<ViewporterSurfaceState>()
                                            .map(|v| v.lock().unwrap());
                                        let surface_size = if let Some(dest) =
                                            viewport.as_ref().and_then(|_| {
                                                let mut guard =
                                                    states.cached_state.get::<ViewportCachedState>();
                                                let viewport_state = guard.pending();
                                                viewport_state.dst
                                            }) {
                                            Size::from((dest.w as u32, dest.h as u32))
                                        } else {
                                            let scale = surface_attrs.buffer_scale;
                                            let transform = surface_attrs.buffer_transform.into();
                                            let surface_size = buf_size.to_logical(scale, transform);

                                            Size::from((surface_size.w as u32, surface_size.h as u32))
                                        };

                                        if Some(surface_size) != state.size {
                                            attributes.surface.post_error(
                                                ext_session_lock_surface_v1::Error::DimensionsMismatch,
                                                "Surface dimensions do not match acked configure.",
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    });
                });
                let hook_surface = lock_surface.downgrade();
                compositor::add_post_commit_hook::<D, _>(&surface, move |_state, _dh, surface| {
                    let Ok(role) = hook_surface.upgrade() else {
                        return;
                    };
                    if !role.is_alive()
                        || role
                            .data::<ExtLockSurfaceUserData>()
                            .unwrap()
                            .done
                            .load(Ordering::Acquire)
                    {
                        return;
                    }
                    compositor::with_states(surface, |states| {
                        let attributes = states.data_map.get::<Mutex<LockSurfaceAttributes>>();
                        let mut attributes = attributes.unwrap().lock().unwrap();

                        if let Some(state) = attributes.last_acked {
                            attributes.current = state;
                        }
                    });
                });

                // Call compositor handler.
                if !lock_surface
                    .data::<ExtLockSurfaceUserData>()
                    .unwrap()
                    .done
                    .load(Ordering::Acquire)
                {
                    let lock_surface = LockSurface::new(lock.clone(), surface, lock_surface);
                    state.new_surface(lock_surface.clone(), output);
                    lock_surface.send_configure();
                }
            }
            Request::UnlockAndDestroy => {
                if !state.lock_state().lock_status.lock().unwrap().is_locked_by(lock) {
                    lock.post_error(Error::InvalidUnlock, "Session is not owned by this lock.");
                    return;
                }
                *state.lock_state().lock_status.lock().unwrap() = LockStatus::Unlocked;
                data.done.store(true, Ordering::Release);
                state.unlock();
            }
            Request::Destroy => {
                if state.lock_state().lock_status.lock().unwrap().is_locked_by(lock) {
                    lock.post_error(Error::InvalidDestroy, "Cannot destroy session lock while locked.");
                }
                data.done.store(true, Ordering::Release);
            }
            _ => unreachable!(),
        }
    }

    fn destroyed(state: &mut D, _client: ClientId, lock: &ExtSessionLockV1, data: &SessionLockState) {
        data.done.store(true, Ordering::Release);
        let mut status = state.lock_state().lock_status.lock().unwrap();
        if status.is_locked_by(lock) {
            *status = LockStatus::Defunct;
        }
    }
}
