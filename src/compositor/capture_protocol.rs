//! Standard capture protocol adapter. All pixel work uses the shared capture renderer.
use super::{
    ClientState, LingxiState, WindowId,
    capture::{CaptureGeometry, CaptureSource},
};
use smithay::{
    backend::allocator::Format,
    output::Output,
    reexports::{
        wayland_protocols::ext::{
            image_capture_source::v1::server::{
                ext_foreign_toplevel_image_capture_source_manager_v1 as window_manager,
                ext_image_capture_source_v1 as source,
                ext_output_image_capture_source_manager_v1 as output_manager,
            },
            image_copy_capture::v1::server::{
                ext_image_copy_capture_cursor_session_v1 as cursor,
                ext_image_copy_capture_frame_v1 as frame,
                ext_image_copy_capture_manager_v1 as manager,
                ext_image_copy_capture_session_v1 as session,
            },
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, Weak,
            protocol::{wl_buffer::WlBuffer, wl_shm},
        },
    },
    wayland::{
        foreign_toplevel_list::{
            ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState,
        },
        seat::WaylandFocus,
    },
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub(crate) struct SourceData(pub Option<CaptureSource>);
#[derive(Clone)]
pub(crate) struct SessionData(pub Arc<Mutex<SessionInner>>);
pub(crate) struct SessionInner {
    pub source: Option<CaptureSource>,
    pub geometry: Option<CaptureGeometry>,
    pub cursor: bool,
    pub last_serial: Option<u64>,
    pub stopped: bool,
    pub frame: Option<Weak<frame::ExtImageCopyCaptureFrameV1>>,
    pub resource: Option<Weak<session::ExtImageCopyCaptureSessionV1>>,
}
pub(crate) struct FrameData {
    pub session: SessionData,
    pub inner: Mutex<FrameInner>,
}
pub(crate) struct FrameInner {
    pub buffer: Option<WlBuffer>,
    pub captured: bool,
    pub completed: bool,
}
pub(crate) struct CursorData {
    created: Mutex<bool>,
}
pub(crate) struct ProtocolState {
    pub foreign: ForeignToplevelListState,
    pub windows: HashMap<WindowId, ForeignToplevelHandle>,
    pub sessions: Vec<session::ExtImageCopyCaptureSessionV1>,
    pub pending: Vec<frame::ExtImageCopyCaptureFrameV1>,
    pub device: Option<libc::dev_t>,
    pub formats: Vec<Format>,
}
fn allowed(client: &Client) -> bool {
    client
        .get_data::<ClientState>()
        .is_some_and(|d| d.trusted_capture)
}
impl ProtocolState {
    pub fn new(display: &DisplayHandle) -> Self {
        display
            .create_global::<LingxiState, output_manager::ExtOutputImageCaptureSourceManagerV1, _>(
                1,
                (),
            );
        display.create_global::<LingxiState,window_manager::ExtForeignToplevelImageCaptureSourceManagerV1,_>(1,());
        display.create_global::<LingxiState, manager::ExtImageCopyCaptureManagerV1, _>(1, ());
        Self {
            foreign: ForeignToplevelListState::new_with_filter::<LingxiState>(display, allowed),
            windows: HashMap::new(),
            sessions: Vec::new(),
            pending: Vec::new(),
            device: None,
            formats: Vec::new(),
        }
    }
}
impl ForeignToplevelListHandler for LingxiState {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.capture.protocol.foreign
    }
}
smithay::delegate_foreign_toplevel_list!(LingxiState);

impl LingxiState {
    pub(crate) fn sync_capture_windows(&mut self) {
        let mut windows = Vec::new();
        for managed in self.by_surface.values().filter(|record| record.mapped) {
            let window = &managed.window;
            let id = managed.id;
            let Some(top) = window.toplevel() else {
                continue;
            };
            let (title, app_id) =
                smithay::wayland::compositor::with_states(top.wl_surface(), |states| {
                    let data = states
                        .data_map
                        .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                        .unwrap()
                        .lock()
                        .unwrap();
                    (
                        data.title.clone().unwrap_or_default(),
                        data.app_id.clone().unwrap_or_default(),
                    )
                });
            windows.push((id, title, app_id));
        }
        let protocol = &mut self.capture.protocol;
        let gone: Vec<_> = protocol
            .windows
            .keys()
            .filter(|id| !windows.iter().any(|(w, _, _)| w == *id))
            .copied()
            .collect();
        for id in gone {
            if let Some(handle) = protocol.windows.remove(&id) {
                protocol.foreign.remove_toplevel(&handle);
            }
        }
        for (id, title, app_id) in windows {
            if let Some(handle) = protocol.windows.get(&id) {
                if handle.title() != title || handle.app_id() != app_id {
                    handle.send_title(&title);
                    handle.send_app_id(&app_id);
                    handle.send_done();
                }
            } else {
                let handle = protocol.foreign.new_toplevel::<Self>(title, app_id);
                protocol.windows.insert(id, handle);
            }
        }
        protocol.foreign.cleanup_closed_handles();
        protocol.sessions.retain(Resource::is_alive);
    }
    fn create_capture_session(
        &mut self,
        new: New<session::ExtImageCopyCaptureSessionV1>,
        source: Option<CaptureSource>,
        paint_cursor: bool,
        init: &mut DataInit<'_, Self>,
    ) {
        let geometry = source.as_ref().and_then(|s| s.geometry(self));
        let stopped = geometry.is_none() || self.capture.protocol.sessions.len() >= 32;
        let data = SessionData(Arc::new(Mutex::new(SessionInner {
            source,
            geometry,
            cursor: paint_cursor,
            last_serial: None,
            stopped,
            frame: None,
            resource: None,
        })));
        let resource = init.init(new, data.clone());
        data.0.lock().unwrap().resource = Some(resource.downgrade());
        if stopped {
            resource.stopped();
        } else {
            send_constraints(&resource, &data, self);
            self.capture.protocol.sessions.push(resource);
        }
    }
}
pub(crate) fn send_constraints(
    resource: &session::ExtImageCopyCaptureSessionV1,
    data: &SessionData,
    state: &LingxiState,
) {
    let Some(geometry) = data.0.lock().unwrap().geometry.clone() else {
        return;
    };
    resource.buffer_size(geometry.size.w as u32, geometry.size.h as u32);
    resource.shm_format(wl_shm::Format::Argb8888);
    resource.shm_format(wl_shm::Format::Xrgb8888);
    if let Some(device) = state.capture.protocol.device {
        resource.dmabuf_device(device.to_ne_bytes().to_vec());
        let mut formats: std::collections::BTreeMap<u32, Vec<u64>> =
            std::collections::BTreeMap::new();
        for f in &state.capture.protocol.formats {
            formats
                .entry(f.code as u32)
                .or_default()
                .push(f.modifier.into());
        }
        for (format, modifiers) in formats {
            resource.dmabuf_format(
                format,
                modifiers.into_iter().flat_map(u64::to_ne_bytes).collect(),
            );
        }
    }
    resource.done();
}
macro_rules! capture_global {
    ($interface:ty) => {
        impl GlobalDispatch<$interface, ()> for LingxiState {
            fn bind(
                _state: &mut Self,
                _handle: &DisplayHandle,
                _client: &Client,
                resource: New<$interface>,
                _data: &(),
                init: &mut DataInit<'_, Self>,
            ) {
                init.init(resource, ());
            }
            fn can_view(client: Client, _data: &()) -> bool {
                allowed(&client)
            }
        }
    };
}
capture_global!(output_manager::ExtOutputImageCaptureSourceManagerV1);
capture_global!(window_manager::ExtForeignToplevelImageCaptureSourceManagerV1);
capture_global!(manager::ExtImageCopyCaptureManagerV1);
impl Dispatch<output_manager::ExtOutputImageCaptureSourceManagerV1, ()> for LingxiState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &output_manager::ExtOutputImageCaptureSourceManagerV1,
        request: output_manager::Request,
        _data: &(),
        _display: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let output_manager::Request::CreateSource { source, output } = request {
            let target = Output::from_resource(&output).and_then(|o| {
                state
                    .outputs
                    .output_id(&o)
                    .map(|id| CaptureSource::Output(id, o))
            });
            init.init(source, SourceData(target));
        }
    }
}
impl Dispatch<window_manager::ExtForeignToplevelImageCaptureSourceManagerV1, ()> for LingxiState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &window_manager::ExtForeignToplevelImageCaptureSourceManagerV1,
        request: window_manager::Request,
        _data: &(),
        _display: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let window_manager::Request::CreateSource {
            source,
            toplevel_handle,
        } = request
        {
            let id = state
                .capture
                .protocol
                .windows
                .iter()
                .find(|(_, handle)| handle.resources().iter().any(|r| r == &toplevel_handle))
                .map(|(id, _)| *id);
            let target = id.and_then(|id| {
                state.window_by_id(id).and_then(|w| {
                    w.wl_surface()
                        .map(|s| CaptureSource::Window(id, s.into_owned()))
                })
            });
            init.init(source, SourceData(target));
        }
    }
}
impl Dispatch<source::ExtImageCaptureSourceV1, SourceData> for LingxiState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &source::ExtImageCaptureSourceV1,
        _request: source::Request,
        _data: &SourceData,
        _display: &DisplayHandle,
        _init: &mut DataInit<'_, Self>,
    ) {
    }
}
impl Dispatch<manager::ExtImageCopyCaptureManagerV1, ()> for LingxiState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &manager::ExtImageCopyCaptureManagerV1,
        request: manager::Request,
        _data: &(),
        _display: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            manager::Request::CreateSession {
                session,
                source,
                options,
            } => {
                let bits: u32 = options.into();
                let target = source.data::<SourceData>().and_then(|s| s.0.clone());
                state.create_capture_session(session, target, bits & 1 != 0, init);
                if bits & !1 != 0 {
                    resource.post_error(manager::Error::InvalidOption, "unknown capture option");
                }
            }
            manager::Request::CreatePointerCursorSession { session, .. } => {
                init.init(
                    session,
                    CursorData {
                        created: Mutex::new(false),
                    },
                );
            }
            _ => {}
        }
    }
}
impl Dispatch<session::ExtImageCopyCaptureSessionV1, SessionData> for LingxiState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &session::ExtImageCopyCaptureSessionV1,
        request: session::Request,
        data: &SessionData,
        _display: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let session::Request::CreateFrame { frame } = request {
            let mut session = data.0.lock().unwrap();
            let duplicate = session
                .frame
                .as_ref()
                .and_then(|f| f.upgrade().ok())
                .is_some();
            let frame = init.init(
                frame,
                FrameData {
                    session: data.clone(),
                    inner: Mutex::new(FrameInner {
                        buffer: None,
                        captured: false,
                        completed: false,
                    }),
                },
            );
            if duplicate {
                resource.post_error(
                    session::Error::DuplicateFrame,
                    "previous frame was not destroyed",
                );
            } else {
                session.frame = Some(frame.downgrade());
            }
        }
    }
}
impl Dispatch<frame::ExtImageCopyCaptureFrameV1, FrameData> for LingxiState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &frame::ExtImageCopyCaptureFrameV1,
        request: frame::Request,
        data: &FrameData,
        _display: &DisplayHandle,
        _init: &mut DataInit<'_, Self>,
    ) {
        let mut frame = data.inner.lock().unwrap();
        match request {
            frame::Request::AttachBuffer { buffer } => {
                if frame.captured {
                    resource.post_error(frame::Error::AlreadyCaptured, "frame already captured");
                } else {
                    frame.buffer = Some(buffer);
                }
            }
            frame::Request::DamageBuffer {
                x,
                y,
                width,
                height,
            } => {
                if frame.captured {
                    resource.post_error(frame::Error::AlreadyCaptured, "frame already captured");
                } else if x < 0 || y < 0 || width <= 0 || height <= 0 {
                    resource.post_error(
                        frame::Error::InvalidBufferDamage,
                        "invalid damage rectangle",
                    );
                }
            }
            frame::Request::Capture => {
                if frame.captured {
                    resource.post_error(frame::Error::AlreadyCaptured, "frame already captured");
                } else if frame.buffer.is_none() {
                    resource.post_error(frame::Error::NoBuffer, "capture requires a buffer");
                } else {
                    frame.captured = true;
                    if state.capture.protocol.pending.len() >= 64 {
                        frame.completed = true;
                        frame.buffer = None;
                        resource.failed(frame::FailureReason::Unknown);
                    } else {
                        state.capture.protocol.pending.push(resource.clone());
                        state.needs_render = true;
                    }
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<cursor::ExtImageCopyCaptureCursorSessionV1, CursorData> for LingxiState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &cursor::ExtImageCopyCaptureCursorSessionV1,
        request: cursor::Request,
        data: &CursorData,
        _display: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let cursor::Request::GetCaptureSession { session } = request {
            let mut created = data.created.lock().unwrap();
            state.create_capture_session(session, None, false, init);
            if *created {
                resource.post_error(
                    cursor::Error::DuplicateSession,
                    "cursor capture session already created",
                );
            }
            *created = true;
        }
    }
}
