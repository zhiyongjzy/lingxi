//! Shared capture policy, source identity and native screenshot lifecycle.
use super::{LingxiState, WindowId, outputs::OutputId};
use crate::{input::controls::Mode, security::ExecutablePolicy};
use lingxi_image::Image;
use smithay::wayland::seat::WaylandFocus;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::element::{Id, memory::MemoryRenderBuffer},
    },
    output::Output,
    reexports::{calloop::channel::Sender, wayland_server::protocol::wl_surface::WlSurface},
    utils::{Buffer, Logical, Point, Rectangle, Scale, Size, Transform},
};
use std::{io::Read, sync::Arc};

#[derive(Clone, Debug)]
pub(crate) enum CaptureSource {
    Output(OutputId, Output),
    Window(WindowId, WlSurface),
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CaptureGeometry {
    pub size: Size<i32, smithay::utils::Physical>,
    pub scale: Scale<f64>,
    pub bounds: Rectangle<i32, Logical>,
}
impl CaptureSource {
    pub fn output_hint(&self, state: &LingxiState) -> Option<OutputId> {
        match self {
            Self::Output(id, _) => Some(*id),
            Self::Window(id, _) => state
                .window_by_id(*id)
                .and_then(|w| state.window_output_id(&w)),
        }
    }
    pub fn geometry(&self, state: &LingxiState) -> Option<CaptureGeometry> {
        if state.locked || state.input_paused {
            return None;
        }
        let (bounds, scale, size) = match self {
            Self::Output(id, object) => {
                let output = state.outputs.output(*id).filter(|o| *o == object)?;
                let mode = output.current_mode()?;
                let size = output.current_transform().transform_size(mode.size);
                let scale = Scale::from(output.current_scale().fractional_scale());
                let logical = state.space.output_geometry(output)?;
                (Rectangle::from_size(logical.size), scale, size)
            }
            Self::Window(id, surface) => {
                let window = state.window_by_id(*id)?;
                if window.wl_surface().as_deref() != Some(surface) {
                    return None;
                }
                let output = state
                    .window_output_id(&window)
                    .and_then(|id| state.outputs.output(id))
                    .or_else(|| state.outputs.primary())?;
                let scale = Scale::from(output.current_scale().fractional_scale());
                let bounds = window.bbox_with_popups();
                (bounds, scale, bounds.size.to_physical_precise_round(scale))
            }
        };
        lingxi_image::image_bytes(u32::try_from(size.w).ok()?, u32::try_from(size.h).ok()?).ok()?;
        Some(CaptureGeometry {
            size,
            scale,
            bounds,
        })
    }
}
pub(crate) struct ScreenshotRequest {
    pub source: CaptureSource,
    pub region: bool,
    pub edit: bool,
    pub cursor: bool,
}
pub(crate) enum CaptureEvent {
    Clipboard {
        generation: u64,
        bytes: Arc<Vec<u8>>,
    },
    EditedClipboard(Arc<Vec<u8>>),
    Notice(String),
}
pub(crate) struct FrozenSelection {
    pub source: CaptureSource,
    pub geometry: CaptureGeometry,
    pub image: Arc<Image>,
    pub buffer: MemoryRenderBuffer,
    pub start: Option<Point<f64, Logical>>,
    pub end: Option<Point<f64, Logical>>,
    pub edit: bool,
    pub ids: [Id; 8],
    pub revision: usize,
    pub hint: crate::renderer::hud::HudCache,
}
impl FrozenSelection {
    pub fn rectangle(&self) -> Option<Rectangle<i32, smithay::utils::Physical>> {
        let a = self.start?;
        let b = self.end?;
        let x = (a.x.min(b.x) * self.geometry.scale.x)
            .floor()
            .clamp(0., self.image.width as f64) as i32;
        let y = (a.y.min(b.y) * self.geometry.scale.y)
            .floor()
            .clamp(0., self.image.height as f64) as i32;
        let right = (a.x.max(b.x) * self.geometry.scale.x)
            .ceil()
            .clamp(0., self.image.width as f64) as i32;
        let bottom = (a.y.max(b.y) * self.geometry.scale.y)
            .ceil()
            .clamp(0., self.image.height as f64) as i32;
        if right <= x || bottom <= y {
            return None;
        }
        Some(Rectangle::new(
            (x, y).into(),
            (right - x, bottom - y).into(),
        ))
    }
}
pub(crate) struct CaptureState {
    pub io: super::capture_io::Pool,
    pub clipboard_generation: u64,
    pub editor_pids: std::collections::HashMap<u32, Option<OutputId>>,
    pub clipboard_png: Option<Arc<Vec<u8>>>,
    pub protocol: super::capture_protocol::ProtocolState,
    pub policy: ExecutablePolicy,
    pub pending: Vec<ScreenshotRequest>,
    pub selection: Option<FrozenSelection>,
    pub sender: Option<Sender<CaptureEvent>>,
    pub serial: u64,
    pub return_focus: Option<WindowId>,
}
impl CaptureState {
    pub fn new(
        config: &crate::config::CaptureConfig,
        display: &smithay::reexports::wayland_server::DisplayHandle,
    ) -> Self {
        let policy = ExecutablePolicy::from_paths(
            &config.trusted_executables,
            "capture.trusted_executables",
        )
        .unwrap_or_else(|e| {
            tracing::error!("{e}");
            ExecutablePolicy::default()
        });
        Self {
            io: super::capture_io::Pool::new(),
            clipboard_generation: 0,
            clipboard_png: None,
            editor_pids: Default::default(),
            protocol: super::capture_protocol::ProtocolState::new(display),
            policy,
            pending: Vec::new(),
            selection: None,
            sender: None,
            serial: 1,
            return_focus: None,
        }
    }
    pub fn cancel_selection(&mut self) {
        self.selection = None;
        self.pending.retain(|request| !request.region);
    }
}
impl LingxiState {
    pub(crate) fn capture_cursor_deadline(&self) -> Option<std::time::Instant> {
        use smithay::reexports::wayland_server::Resource;
        self.capture
            .protocol
            .pending
            .iter()
            .any(|frame| {
                frame
                    .data::<super::capture_protocol::FrameData>()
                    .is_some_and(|data| {
                        let session = data.session.0.lock().unwrap();
                        session.cursor && !session.stopped
                    })
            })
            .then(|| self.next_cursor_deadline(std::time::Instant::now()))
            .flatten()
    }
    pub(crate) fn request_screenshot(
        &mut self,
        kind: &str,
        target: Option<u64>,
        edit: bool,
        cursor: bool,
    ) -> Result<serde_json::Value, String> {
        if self.locked || self.input_paused {
            return Err("Capture is unavailable while locked or paused".into());
        }
        if self.capture.pending.len() >= 4 {
            return Err("Too many pending screenshots".into());
        }
        let source = if kind == "window" {
            let window = target
                .and_then(|id| self.window_by_id(WindowId(id)))
                .or_else(|| {
                    if target.is_none() {
                        self.focused_window()
                    } else {
                        None
                    }
                })
                .ok_or("No window to capture")?;
            CaptureSource::Window(
                self.window_id(&window).ok_or("Unknown window")?,
                window.wl_surface().ok_or("No window surface")?.into_owned(),
            )
        } else if kind == "screen" || kind == "region" {
            let output = if let Some(id) = target {
                self.outputs.output(OutputId(id)).cloned()
            } else {
                self.space
                    .output_under(self.pointer_location)
                    .next()
                    .cloned()
                    .or_else(|| {
                        self.focused_output
                            .and_then(|id| self.outputs.output(id).cloned())
                    })
                    .or_else(|| self.outputs.primary().cloned())
            }
            .ok_or("No output to capture")?;
            CaptureSource::Output(
                self.outputs.output_id(&output).ok_or("Unknown output")?,
                output,
            )
        } else {
            return Err("Screenshot kind must be region, screen or window".into());
        };
        if source.geometry(self).is_none() {
            return Err("Capture source has no valid image".into());
        }
        self.end_input_mode();
        if kind == "region" {
            self.capture.return_focus = self.focused_window().and_then(|w| self.window_id(&w));
            self.cancel_pointer_gesture();
            self.finish_switcher();
            self.controls.mode = Mode::Capture;
            self.clear_pointer_focus();
            self.set_keyboard_focus_with_selection(
                None,
                smithay::utils::SERIAL_COUNTER.next_serial(),
            );
        }
        self.capture.pending.push(ScreenshotRequest {
            source,
            region: kind == "region",
            edit,
            cursor,
        });
        self.mark_dirty();
        Ok(serde_json::json!({"accepted":true,"kind":kind}))
    }
    pub(crate) fn capture_pointer(&mut self, pressed: Option<bool>) {
        let Some(selection) = self.capture.selection.as_mut() else {
            return;
        };
        let CaptureSource::Output(_, output) = &selection.source else {
            return;
        };
        let Some(geo) = self.space.output_geometry(output) else {
            return;
        };
        let p = self.pointer_location - geo.loc.to_f64();
        let p: Point<f64, Logical> = (
            p.x.clamp(0., geo.size.w as f64),
            p.y.clamp(0., geo.size.h as f64),
        )
            .into();
        match pressed {
            Some(true) => {
                selection.start = Some(p);
                selection.end = Some(p);
            }
            Some(false) => {
                selection.end = Some(p);
            }
            None => {
                if selection.start.is_some() {
                    selection.end = Some(p);
                }
            }
        }
        selection.revision += 1;
        self.needs_render = true;
    }
    pub(crate) fn confirm_screenshot(&mut self) {
        let Some(selection) = self.capture.selection.take() else {
            return;
        };
        let rectangle = selection.rectangle();
        let Some(rectangle) = rectangle else {
            self.capture.selection = Some(selection);
            self.show_notice("请选择截图区域");
            return;
        };
        let image = selection.image.crop(
            rectangle.loc.x as u32,
            rectangle.loc.y as u32,
            rectangle.size.w as u32,
            rectangle.size.h as u32,
        );
        self.controls.mode = Mode::Normal;
        self.restore_capture_focus();
        self.mark_dirty();
        self.refresh_input_method();
        match image {
            Ok(image) => {
                self.deliver_screenshot(image, selection.edit, selection.source.output_hint(self))
            }
            Err(e) => self.show_notice(&e.to_string()),
        }
    }
    pub(crate) fn install_frozen_screenshot(
        &mut self,
        request: ScreenshotRequest,
        image: Image,
        geometry: CaptureGeometry,
    ) {
        if request.source.geometry(self).as_ref() != Some(&geometry)
            || self.controls.mode != Mode::Capture
        {
            return;
        }
        let mut buffer = MemoryRenderBuffer::new(
            Fourcc::Abgr8888,
            (image.width as i32, image.height as i32),
            1,
            Transform::Normal,
            None,
        );
        let result = buffer.render().draw(|bytes| {
            bytes.copy_from_slice(&image.rgba);
            Ok::<_, ()>(vec![Rectangle::<i32, Buffer>::from_size(
                (image.width as i32, image.height as i32).into(),
            )])
        });
        if result.is_err() {
            self.end_input_mode();
            self.show_notice("无法准备截图画面");
            return;
        }
        let hint = self.scene_cache.render_hint(
            vec!["Drag to select; Enter to edit / copy; Esc to cancel".into()],
            (620, 56),
        );
        self.capture.selection = Some(FrozenSelection {
            source: request.source,
            geometry,
            image: Arc::new(image),
            buffer,
            start: None,
            end: None,
            edit: request.edit,
            ids: std::array::from_fn(|_| Id::new()),
            revision: 0,
            hint,
        });
        self.mark_dirty();
    }
    pub(crate) fn deliver_screenshot(
        &mut self,
        image: Image,
        edit: bool,
        output_hint: Option<OutputId>,
    ) {
        let Some(sender) = self.capture.sender.clone() else {
            self.show_notice("截图服务未准备好");
            return;
        };
        let image = Arc::new(image);
        self.capture.clipboard_generation = self.capture.clipboard_generation.wrapping_add(1);
        if let Err(error) = self.capture.io.submit(super::capture_io::Job::Encode {
            image: image.clone(),
            generation: self.capture.clipboard_generation,
            sender: sender.clone(),
        }) {
            self.show_notice(&error);
            return;
        }
        if !edit {
            return;
        }
        self.capture
            .editor_pids
            .retain(|pid, _| self.children.iter().any(|child| child.id() == *pid));
        if self.capture.editor_pids.len() >= 4 {
            self.show_notice("图片将复制到剪贴板；请先关闭一个编辑窗口");
            return;
        }
        let mut command = if let Some(program) = self.config.capture.editor.first() {
            let mut command = std::process::Command::new(program);
            command.args(&self.config.capture.editor[1..]);
            command
        } else {
            let path = std::env::current_exe()
                .unwrap_or_default()
                .with_file_name("lingxi-screenshot");
            std::process::Command::new(path)
        };
        command
            .arg("--clipboard-pipe")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        if let Some(socket) = &self.wayland_socket {
            command.env("WAYLAND_DISPLAY", socket);
        }
        command
            .env_remove("DISPLAY")
            .env("WINIT_UNIX_BACKEND", "wayland")
            .env("XDG_SESSION_TYPE", "wayland");
        match command.spawn() {
            Ok(mut child) => {
                let input = child.stdin.take();
                let output = child.stdout.take();
                self.capture.editor_pids.insert(child.id(), output_hint);
                self.children.push(child);
                if let Some(input) = input {
                    if let Err(error) = self.capture.io.submit(super::capture_io::Job::Image {
                        fd: input.into(),
                        image,
                        sender: sender.clone(),
                    }) {
                        self.show_notice(&error);
                    }
                }
                std::thread::spawn(move || {
                    if let Some(mut output) = output {
                        loop {
                            let mut header = [0; 12];
                            if let Err(error) = output.read_exact(&mut header) {
                                if error.kind() != std::io::ErrorKind::UnexpectedEof {
                                    let _ = sender.send(CaptureEvent::Notice(error.to_string()));
                                }
                                break;
                            }
                            let length =
                                u32::from_le_bytes(header[8..].try_into().unwrap()) as usize;
                            if &header[..8] != b"LXICOPY1"
                                || length == 0
                                || length > lingxi_image::MAX_IMAGE_BYTES
                            {
                                let _ = sender
                                    .send(CaptureEvent::Notice("编辑器返回了无效图片".into()));
                                break;
                            }
                            let mut png = vec![0; length];
                            if output.read_exact(&mut png).is_err() {
                                break;
                            }
                            if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
                                break;
                            }
                            if sender
                                .send(CaptureEvent::EditedClipboard(Arc::new(png)))
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                });
            }
            Err(error) => self.show_notice(&format!("图片将复制到剪贴板；编辑器启动失败：{error}")),
        }
    }
    pub(crate) fn set_capture_clipboard(&mut self, png: Arc<Vec<u8>>) {
        self.capture.clipboard_png = Some(png.clone());
        smithay::wayland::selection::data_device::set_data_device_selection(
            &self.display_handle,
            &self.seat,
            vec!["image/png".into()],
            Some(Arc::downgrade(&png)),
        );
        self.show_notice("已复制截图");
    }
    pub(crate) fn restore_capture_focus(&mut self) {
        if self.locked || self.input_paused {
            self.capture.return_focus = None;
            return;
        }
        if let Some(window) = self
            .capture
            .return_focus
            .take()
            .and_then(|id| self.window_by_id(id))
            .filter(|w| self.is_visible(w))
        {
            if let Some(top) = window.toplevel() {
                self.set_keyboard_focus_with_selection(
                    Some(top.wl_surface().clone().into()),
                    smithay::utils::SERIAL_COUNTER.next_serial(),
                );
            }
        }
    }
}
