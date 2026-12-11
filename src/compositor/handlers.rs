//! Smithay 协议 handler 实现

use smithay::{
    delegate_compositor, delegate_cursor_shape, delegate_data_device,
    delegate_input_method_manager, delegate_layer_shell, delegate_output,
    delegate_primary_selection, delegate_seat, delegate_session_lock, delegate_shm,
    delegate_text_input_manager, delegate_xdg_decoration, delegate_xdg_shell,
    desktop::{LayerSurface as DesktopLayerSurface, Window, layer_map_for_output},
    input::{Seat, SeatHandler, SeatState},
    reexports::wayland_server::{
        Client, Resource,
        protocol::{wl_buffer, wl_seat, wl_surface::WlSurface},
    },
    utils::{Logical, Rectangle, Serial},
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState},
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
            },
        },
        shell::wlr_layer::{Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState},
        shell::xdg::{
            PopupSurface as XdgPopupSurface, PositionerState, ToplevelSurface, XdgShellHandler,
            XdgShellState, decoration::XdgDecorationHandler,
        },
        shm::{ShmHandler, ShmState},
        tablet_manager::TabletSeatHandler,
    },
};

use super::{ClientState, LingxiState, ManagedWindow};

// ========== Buffer ==========

impl BufferHandler for LingxiState {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

// ========== Compositor ==========

impl CompositorHandler for LingxiState {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn destroyed(&mut self, surface: &WlSurface) {
        self.forget_surface_preferences(surface);
        self.forget_foreign_surface(surface);
    }
    fn new_surface(&mut self, surface: &WlSurface) {
        self.track_surface_preferences(surface.clone());
    }
    fn new_subsurface(&mut self, surface: &WlSurface, _parent: &WlSurface) {
        self.update_surface_preferences(surface);
    }

    fn commit(&mut self, surface: &WlSurface) {
        // Capture the assignment before the SDK consumes it; sample actual client
        // geometry before initial placement and configure, on the same commit.
        let committed_window = self.window_for_surface(surface);
        let assignment = committed_window
            .as_ref()
            .map(|_| {
                use smithay::wayland::compositor::{
                    BufferAssignment, SurfaceAttributes, with_states,
                };
                with_states(surface, |states| {
                    match states
                        .cached_state
                        .get::<SurfaceAttributes>()
                        .current()
                        .buffer
                        .as_ref()
                    {
                        Some(BufferAssignment::NewBuffer(_)) => 1,
                        Some(BufferAssignment::Removed) => -1,
                        None => 0,
                    }
                })
            })
            .unwrap_or(0);
        smithay::backend::renderer::utils::on_commit_buffer_handler::<Self>(surface);
        if let Some(window) = &committed_window {
            window.on_commit();
            if assignment == -1 && self.is_mapped(window) {
                self.unmap_window(window);
            } else if assignment == 1 && !self.is_mapped(window) {
                self.initialize_window_policy(window);
                self.by_surface.get_mut(surface).unwrap().mapped = true;
                self.map_new_window(window);
                self.complete_window_activation(window);
            }
        }
        // popup 第一次 commit 时从 unmapped 移到 mapped tree — 必须让 PopupManager 知道
        self.popup_manager.commit(surface);

        // Update window bounding box so element_under() works correctly
        if let Some(window) = &committed_window {
            if self.is_window_maximized(window) {
                let area = self.usable_area_for(self.window_output_id(window));
                if self.animations.get_target(window).is_none_or(|target| {
                    target.x != area.x
                        || target.y != area.y
                        || target.width != area.width
                        || target.height != area.height
                }) {
                    self.relayout();
                }
            }
            if self.is_window_fullscreen(window) {
                let full = self.output_full_area_for(self.window_output_id(window));
                if self
                    .animations
                    .get_target(window)
                    .is_some_and(|r| r.width != full.width || r.height != full.height)
                {
                    self.relayout();
                }
            }
        }

        // Layer surface 键盘焦点: 仅当 client 请求 Exclusive interactivity 时给焦点.
        // swaybg/waybar 默认 None 不再抢终端焦点; fuzzel 等启动器设 Exclusive 后获得焦点.
        // (new_layer_surface 时不判断, 因创建时 interactivity 恒为 None.)
        {
            use smithay::wayland::compositor::with_states;
            use smithay::wayland::shell::wlr_layer::{
                KeyboardInteractivity, LayerSurfaceCachedState,
            };
            // 读 client 提交的 cached state (LayerSurfaceCachedState.keyboard_interactivity),
            // 而非 LayerSurfaceAttributes.current (那是 server 端 state, 只有 size).
            let interactivity = with_states(surface, |states| {
                states
                    .cached_state
                    .get::<LayerSurfaceCachedState>()
                    .current()
                    .keyboard_interactivity
            });
            // 仅 Exclusive 自动给焦点 (启动器); OnDemand 是按需(点击), 不在此抢焦点.
            if interactivity == KeyboardInteractivity::Exclusive {
                let serial = smithay::utils::SERIAL_COUNTER.next_serial();
                self.set_keyboard_focus_with_selection(Some(surface.clone()), serial);
            }
        }

        self.update_surface_preferences(surface);
        // surface 有新内容提交 → 标记需要重绘
        self.mark_dirty();
    }
}

delegate_compositor!(LingxiState);

// ========== XDG Shell ==========

impl XdgShellHandler for LingxiState {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let window = Window::new_wayland_window(surface.clone());

        // 注册到当前 workspace + surface 索引 (但不进平铺 — 等首次带 buffer commit)
        let active = self.active_workspace;
        let (ui_floating, ui_output) = surface
            .wl_surface()
            .client()
            .and_then(|client| {
                client
                    .get_data::<ClientState>()
                    .map(|data| (data.ui_floating, data.ui_output))
            })
            .unwrap_or_default();
        let output = ui_output
            .filter(|id| self.outputs.output(*id).is_some())
            .or_else(|| self.current_output_id());
        self.workspaces[active].windows.push(window.clone());
        let id = self.allocate_window_id();
        self.by_surface.insert(
            surface.wl_surface().clone(),
            ManagedWindow {
                window: window.clone(),
                id,
                workspace: active,
                output,
                mapped: false,
                policy: super::window_policy::WindowPolicy {
                    initial_floating: ui_floating.then_some(true),
                    ..Default::default()
                },
            },
        );

        // 发初始 configure (不指定 size, client 自选; 真正 tiled size 在 map_new_window 时发)
        if let Some(toplevel) = window.toplevel() {
            toplevel.send_configure();
        }

        // 焦点和渲染推迟到 map_new_window (首次带 buffer commit)。
        // Unbuffered toplevels do not receive ordinary focus.
        tracing::info!("新 toplevel 创建 (待首次 buffer commit 后进平铺)");
    }

    fn parent_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.refresh_window_parent(&window);
        }
    }
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.set_maximized(&window, true);
        }
    }
    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.set_maximized(&window, false);
        }
    }
    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        self.start_client_gesture(surface, seat, serial, None);
    }
    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge,
    ) {
        self.start_client_gesture(surface, seat, serial, Some(edges));
    }
    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        requested_output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            if let Some(output) = requested_output
                .as_ref()
                .and_then(smithay::output::Output::from_resource)
                .and_then(|output| self.outputs.output_id(&output))
            {
                self.move_window_to_output(&window, output, false);
            }
            self.set_fullscreen(&window, true);
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.set_fullscreen(&window, false);
        }
    }

    fn new_popup(&mut self, surface: XdgPopupSurface, positioner: PositionerState) {
        self.register_popup(surface, positioner);
    }
    fn reposition_request(
        &mut self,
        surface: XdgPopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        self.reposition_popup(surface, positioner, token);
    }
    fn grab(&mut self, surface: XdgPopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        self.grab_popup(surface, seat, serial);
    }
    fn popup_destroyed(&mut self, surface: XdgPopupSurface) {
        LingxiState::popup_destroyed(self, &surface);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.forget_foreign_surface(surface.wl_surface());
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            if self.is_mapped(&window) {
                self.unmap_window(&window);
            }
            if let Some(id) = self.window_id(&window) {
                self.forget_window_parent(id);
            }
            self.by_surface.remove(surface.wl_surface());
            self.relayout();
            for ws in &mut self.workspaces {
                ws.windows.retain(|w| w != &window);
            }
        }
        // 清理 popup manager 里的死资源
        self.popup_manager.cleanup();
    }
}

delegate_xdg_shell!(LingxiState);

// ========== Layer Shell ==========

impl WlrLayerShellHandler for LingxiState {
    fn new_popup(&mut self, _parent: LayerSurface, popup: XdgPopupSurface) {
        let positioner = popup.with_pending_state(|pending| pending.positioner);
        self.register_popup(popup, positioner);
    }
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: LayerSurface,
        requested_output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        tracing::info!("Layer surface created: namespace={}", namespace);

        // 关键修复: 之前只 send_configure() 不带 size,client (swaybg) 收到 0x0
        // → 在屏幕中央渲染一小块。现在先建议 size = 输出分辨率,让 client
        // 拿到正确的几何 (swaybg 才会用 anchor + size 算全屏绘制)
        // 注意: anchor/exclusive_zone/keyboard_interactivity 是 client 控制,
        // server 不能改 (会触发协议错误)。只能建议 size。
        let output = match requested_output {
            Some(resource) => smithay::output::Output::from_resource(&resource)
                .filter(|output| self.space.outputs().any(|active| active == output)),
            None => self.current_output().cloned(),
        };
        let Some(output) = output else {
            surface.send_close();
            return;
        };
        let geometry = self.space.output_geometry(&output).unwrap();
        let output_size = (geometry.size.w.max(1), geometry.size.h.max(1));

        surface.with_pending_state(|state| {
            state.size = Some((output_size.0, output_size.1).into());
        });

        // Send initial configure — let arrange() determine the size based on anchors
        surface.send_configure();

        // Wrap in desktop LayerSurface
        let desktop_surface = DesktopLayerSurface::new(surface, namespace);

        let mut map = layer_map_for_output(&output);
        let _ = map.map_layer(&desktop_surface);
        drop(map);

        // 注意: 不在此处给键盘焦点. 创建时 keyboard_interactivity 恒为 None (协议默认),
        // 无条件 focus 会让 swaybg/waybar 抢走终端焦点. 焦点改在 commit() 里按 client
        // 实际请求的 interactivity 决定 (见 commit handler).

        self.needs_render = true;
    }

    fn layer_destroyed(&mut self, surface: LayerSurface) {
        self.dismiss_popup_root(surface.wl_surface());
        tracing::info!("Layer surface destroyed");

        // We need to find and remove the desktop layer surface that wraps this wlr surface
        // Iterate all outputs and check their layer maps
        for output in self.space.outputs().cloned().collect::<Vec<_>>() {
            let mut map = layer_map_for_output(&output);
            // Find the layer that matches this surface by comparing wl_surface
            let to_remove: Option<DesktopLayerSurface> = map
                .layers()
                .find(|ls| ls.wl_surface() == surface.wl_surface())
                .cloned();
            if let Some(desktop_ls) = to_remove {
                map.unmap_layer(&desktop_ls);
            }
        }

        // 若被销毁的 layer surface 持有键盘焦点 (如 fuzzel 关闭), 恢复到当前工作区首个 toplevel
        let was_focused = self
            .seat
            .get_keyboard()
            .and_then(|kb| kb.current_focus())
            .map(|f| &*f == surface.wl_surface())
            .unwrap_or(false);
        if was_focused {
            self.restore_workspace_focus();
        }

        self.relayout();
        self.needs_render = true;
    }
}

delegate_layer_shell!(LingxiState);

// ========== SHM ==========

impl ShmHandler for LingxiState {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

delegate_shm!(LingxiState);

// ========== Seat ==========

impl SeatHandler for LingxiState {
    type KeyboardFocus = super::focus::KeyboardFocus;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        self.request_cursor(image);
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&super::focus::KeyboardFocus>) {
        let _ = seat;
        self.sync_keyboard_focus(focused.cloned().map(Into::into));
    }
}

delegate_seat!(LingxiState);

// ========== Data Device (Clipboard/DnD) ==========

impl SelectionHandler for LingxiState {
    type SelectionUserData = Option<std::sync::Weak<Vec<u8>>>;
    fn send_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
        _seat: smithay::input::Seat<Self>,
        user_data: &Self::SelectionUserData,
    ) {
        if ty != smithay::wayland::selection::SelectionTarget::Clipboard || mime_type != "image/png"
        {
            return;
        }
        let Some(bytes) = user_data.as_ref().and_then(std::sync::Weak::upgrade) else {
            return;
        };
        let _ = self
            .capture
            .io
            .submit(super::capture_io::Job::Bytes { fd, bytes });
    }
    fn new_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        _source: Option<smithay::wayland::selection::SelectionSource>,
        _seat: smithay::input::Seat<Self>,
    ) {
        if ty == smithay::wayland::selection::SelectionTarget::Clipboard {
            self.capture.clipboard_generation = self.capture.clipboard_generation.wrapping_add(1);
            self.capture.clipboard_png = None;
        }
    }
}

impl ClientDndGrabHandler for LingxiState {}
impl ServerDndGrabHandler for LingxiState {}

impl DataDeviceHandler for LingxiState {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

delegate_data_device!(LingxiState);

use smithay::wayland::selection::primary_selection::PrimarySelectionHandler;
impl PrimarySelectionHandler for LingxiState {
    fn primary_selection_state(
        &self,
    ) -> &smithay::wayland::selection::primary_selection::PrimarySelectionState {
        &self.primary_selection_state
    }
}
delegate_primary_selection!(LingxiState);

// ========== Output ==========

impl OutputHandler for LingxiState {}

delegate_output!(LingxiState);

// ========== DMA-BUF ==========

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::delegate_dmabuf;
use smithay::wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};

impl DmabufHandler for LingxiState {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        // The backend owns the renderer; defer acknowledgement until it validates
        // this exact buffer instead of promising success from format metadata.
        self.pending_dmabufs.push((dmabuf, notifier));
    }
}

delegate_dmabuf!(LingxiState);

// ========== Viewporter ==========

smithay::delegate_viewporter!(LingxiState);

// ========== Fractional Scale ==========

// ========== Fractional Scale ==========

impl smithay::wayland::fractional_scale::FractionalScaleHandler for LingxiState {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        self.update_surface_preferences(&surface);
    }
}

smithay::delegate_fractional_scale!(LingxiState);

// ========== XDG Decoration ==========

use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;

impl XdgDecorationHandler for LingxiState {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        toplevel.send_configure();
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        // Always force server-side decorations
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        toplevel.send_configure();
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        toplevel.send_configure();
    }
}

delegate_xdg_decoration!(LingxiState);

// ========== Cursor Shape ==========

impl TabletSeatHandler for LingxiState {}

delegate_cursor_shape!(LingxiState);

// ========== Input Method (IME / fcitx5) ==========

use smithay::wayland::input_method::{InputMethodHandler, PopupSurface as ImePopupSurface};

impl InputMethodHandler for LingxiState {
    fn new_popup(&mut self, surface: ImePopupSurface) {
        tracing::debug!("IME popup 显示");
        self.update_surface_preferences(surface.wl_surface());
        self.ime_popup = Some(surface);
        self.refresh_surface_preferences();
        self.needs_render = true;
    }

    fn dismiss_popup(&mut self, _surface: ImePopupSurface) {
        tracing::debug!("IME popup 关闭");
        self.ime_popup = None;
        self.needs_render = true;
    }

    fn popup_repositioned(&mut self, _surface: ImePopupSurface) {
        tracing::debug!("IME popup 位置更新");
        self.needs_render = true;
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        // 找到 parent surface 对应的窗口，返回其屏幕位置
        self.by_surface
            .get(parent)
            .map(|record| self.window_screen_geometry(&record.window))
            .unwrap_or_default()
    }
}

delegate_input_method_manager!(LingxiState);
delegate_text_input_manager!(LingxiState);

// ========== Virtual Keyboard ==========

use smithay::{
    reexports::{
        wayland_protocols_misc::zwp_virtual_keyboard_v1::server::{
            zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
            zwp_virtual_keyboard_v1::{self, ZwpVirtualKeyboardV1},
        },
        wayland_server::{DataInit, Dispatch, DisplayHandle},
    },
    wayland::virtual_keyboard::{
        VirtualKeyboardManagerGlobalData, VirtualKeyboardManagerState, VirtualKeyboardUserData,
    },
};
smithay::reexports::wayland_server::delegate_global_dispatch!(LingxiState: [ZwpVirtualKeyboardManagerV1: VirtualKeyboardManagerGlobalData] => VirtualKeyboardManagerState);
smithay::reexports::wayland_server::delegate_dispatch!(LingxiState: [ZwpVirtualKeyboardManagerV1: ()] => VirtualKeyboardManagerState);
impl Dispatch<ZwpVirtualKeyboardV1, VirtualKeyboardUserData<Self>> for LingxiState {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &ZwpVirtualKeyboardV1,
        request: zwp_virtual_keyboard_v1::Request,
        data: &VirtualKeyboardUserData<Self>,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        // A bound manager stays bound during lock and modal UI. Do not let late
        // virtual key/modifier requests reach the application behind those UIs.
        if (state.locked
            || state.input_paused
            || state.controls.ime_suspended_for_super
            || state.controls.mode != crate::input::controls::Mode::Normal)
            && matches!(
                request,
                zwp_virtual_keyboard_v1::Request::Key { .. }
                    | zwp_virtual_keyboard_v1::Request::Modifiers { .. }
            )
        {
            return;
        }
        state.virtual_keyboard_request(client, resource, request, data, dh, data_init);
    }
    fn destroyed(
        state: &mut Self,
        _client: smithay::reexports::wayland_server::backend::ClientId,
        resource: &ZwpVirtualKeyboardV1,
        _data: &VirtualKeyboardUserData<Self>,
    ) {
        state.virtual_keyboards.remove(resource);
    }
}

// The standard Smithay 0.7 dispatcher owns protocol handling. The controller's
// input/scene protection and trusted-connection policy remain compositor policy.

use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::wayland::session_lock::{LockSurface, SessionLockHandler, SessionLocker};

impl SessionLockHandler for LingxiState {
    fn lock_state(&mut self) -> &mut smithay::wayland::session_lock::SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        self.accept_session_lock(confirmation);
    }

    fn unlock(&mut self) {
        self.unlock_session();
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        if let Some(output) = smithay::output::Output::from_resource(&output) {
            self.add_lock_surface(surface, output);
        }
    }
}

delegate_session_lock!(LingxiState);
