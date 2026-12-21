//! 灵犀合成器核心状态 — Smithay 集成

mod activation;
pub(crate) mod capture;
pub(crate) mod capture_io;
pub(crate) mod capture_protocol;
pub(crate) mod clipboard;
mod clipboard_io;
mod configuration;
pub mod cursor;
mod desktop_view;
pub mod focus;
mod foreign;
pub(crate) mod geometry;
pub mod handlers;
pub mod input_method;
pub(crate) mod lock_outputs;
mod locking;
mod media;
mod multi_output;
pub(crate) mod native_lock;
pub(crate) mod notifications;
pub(crate) mod outputs;
mod popups;
mod surface_preferences;
#[cfg(test)]
mod test_input;
#[cfg(test)]
mod tests;
mod virtual_keyboard;
pub(crate) mod wallpaper;
mod wallpaper_loader;
pub mod window;
mod window_policy;
mod workspace;

use smithay::{
    desktop::{PopupManager, Space, Window},
    input::{Seat, SeatState, keyboard::XkbConfig},
    reexports::{
        calloop::LoopSignal,
        wayland_server::{
            Display, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason},
        },
    },
    utils::{Clock, Logical, Monotonic, Point, Rectangle},
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        cursor_shape::CursorShapeManagerState,
        dmabuf::{DmabufGlobal, DmabufState},
        fractional_scale::FractionalScaleManagerState,
        input_method::{InputMethodManagerState, PopupSurface},
        output::OutputManagerState,
        selection::{data_device::DataDeviceState, primary_selection::PrimarySelectionState},
        shell::wlr_layer::WlrLayerShellState,
        shell::xdg::XdgShellState,
        shell::xdg::decoration::XdgDecorationState,
        shm::ShmState,
        text_input::TextInputManagerState,
        viewporter::ViewporterState,
        virtual_keyboard::VirtualKeyboardManagerState,
    },
};

use crate::config::LingxiConfig;
use crate::layout::WindowGeometry;
use window::{AnimatedRect, AnimationManager};

/// Number of workspaces
const NUM_WORKSPACES: usize = 5;

pub use workspace::{ManagedWindow, WindowId, Workspace};
/// 合成器全局状态
pub struct LingxiState {
    pub(crate) capture: capture::CaptureState,
    pub(crate) clipboard: clipboard::Clipboard,
    pub(crate) notifications: notifications::Notifications,
    pub(crate) media: crate::media::State,
    pub(crate) osd: crate::osd::Osd,
    pub(crate) ext_data_control_state:
        smithay::wayland::selection::ext_data_control::DataControlState,
    pub(crate) wlr_data_control_state:
        smithay::wayland::selection::wlr_data_control::DataControlState,
    // === Smithay 协议状态 ===
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub shm_state: ShmState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub dmabuf_state: DmabufState,
    pub dmabuf_global: Option<DmabufGlobal>,
    pub pending_dmabufs: Vec<(
        smithay::backend::allocator::dmabuf::Dmabuf,
        smithay::wayland::dmabuf::ImportNotifier,
    )>,
    pub layer_shell_state: WlrLayerShellState,
    pub viewporter_state: ViewporterState,
    pub fractional_scale_state: FractionalScaleManagerState,
    pub xdg_decoration_state: XdgDecorationState,
    pub cursor_shape_state: CursorShapeManagerState,
    pub(crate) activation_state: smithay::wayland::xdg_activation::XdgActivationState,
    pub(crate) foreign: foreign::ForeignState,
    pub input_method_state: InputMethodManagerState,
    pub text_input_state: TextInputManagerState,
    pub virtual_keyboard_state: VirtualKeyboardManagerState,
    /// Output 管理 (含 zxdg_output_manager_v1, waybar 等需要 xdg-output 协议)
    pub output_manager_state: OutputManagerState,

    // === IME popup (fcitx5 候选词窗口) ===
    pub ime_popup: Option<PopupSurface>,

    // === Popup 管理 (xdg-popup, 如 Firefox 下载弹窗、右键菜单、下拉选择) ===
    pub popup_manager: PopupManager,
    pub popups: popups::PopupPolicy,

    // === Native session protection, output coverage and isolated authentication ===
    /// 当前是否锁屏
    pub locked: bool,
    pub(crate) lock_outputs: lock_outputs::LockOutputs,
    pub(crate) native_lock: native_lock::NativeLock,
    pub(crate) greeter: Option<crate::login::Greeter>,

    // === 核心状态 ===
    pub space: Space<Window>,
    pub(crate) outputs: outputs::OutputRegistry,
    pub(crate) focused_output: Option<outputs::OutputId>,
    pub seat: Seat<Self>,
    pub clock: Clock<Monotonic>,
    pub display_handle: DisplayHandle,
    pub loop_signal: LoopSignal,

    // === 输入状态 ===
    pub controls: crate::input::controls::Controls,
    pub(crate) native_session: crate::input::session::SessionControl,
    pub cursor: cursor::CursorState,
    pub input_serials: crate::input::serials::InputSerials,
    pub(crate) virtual_keyboards: virtual_keyboard::VirtualKeyboards,
    pub pointer_location: Point<f64, Logical>,
    /// Last requested surface/origin projection, before Smithay grab filtering.
    pub(crate) pointer_projection: Option<(
        smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        Point<f64, Logical>,
    )>,
    pub(crate) input_paused: bool,

    /// 鼠标拖拽中的浮动窗口 (None = 未拖拽). review #15.
    pub drag_window: Option<Window>,
    /// 拖拽偏移: 指针位置 - 窗口左上 (拖拽期间保持, 窗口跟手)
    pub drag_offset: (f64, f64),

    // === 动画 & 布局 ===
    pub animations: AnimationManager,
    pub scene_cache: crate::renderer::scene::SceneCache,
    pub(crate) wallpapers: wallpaper::Wallpapers,
    pub(crate) desktop_view: Option<desktop_view::DesktopView>,
    // === 工作区 ===
    pub workspaces: Vec<Workspace>,
    pub active_workspace: usize,
    next_window_id: u64,

    /// 窗口索引: toplevel wl_surface → Window (O(1) 查找, 替代 space.elements().find 线性扫描).
    /// 在 new_toplevel 插入, toplevel_destroyed 移除; switch/move 不新建不销毁窗口, 不触碰.
    pub by_surface: std::collections::HashMap<
        smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        ManagedWindow,
    >,
    // === 灵犀特有 ===
    pub config: LingxiConfig,
    pub(crate) control: crate::control::ControlState,
    pub(crate) surface_preferences: surface_preferences::SurfacePreferences,
    pub keybinds: std::sync::Arc<Vec<(crate::config::ParsedKeyBind, crate::input::Action)>>,
    pub start_time: std::time::Instant,

    /// 脏标记: 为 true 时下一轮需要重绘 (commit/输入/布局变化时置位)
    pub needs_render: bool,
    pub shutdown_requested: bool,
    pub wayland_socket: Option<std::ffi::OsString>,
    pub children: Vec<std::process::Child>,
    pub input_method_policy: input_method::InputMethodPolicy,
}

/// 客户端私有数据
#[derive(Default)]
pub struct ClientState {
    pub(crate) ui_floating: bool,
    pub(crate) ui_output: Option<outputs::OutputId>,
    pub(crate) trusted_capture: bool,
    pub(crate) trusted_clipboard: bool,
    pub(crate) trusted_input_method: bool,
    pub(crate) wake: Option<LoopSignal>,
    pub(crate) disconnected: std::sync::atomic::AtomicBool,
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {
        self.disconnected
            .store(true, std::sync::atomic::Ordering::Release);
        if let Some(wake) = &self.wake {
            wake.wakeup();
        }
    }
}

impl LingxiState {
    pub fn new(display: &Display<Self>, loop_signal: LoopSignal, config: LingxiConfig) -> Self {
        let dh = display.handle();

        let compositor_state = CompositorState::new_v6::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new_with_capabilities::<Self>(&dh, [
            smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::WmCapabilities::Fullscreen,
            smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::WmCapabilities::Maximize,
        ]);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);
        let clipboard = clipboard::Clipboard::new(&config.clipboard);
        let ext_data_control_state =
            smithay::wayland::selection::ext_data_control::DataControlState::new::<Self, _>(
                &dh,
                Some(&primary_selection_state),
                clipboard::trusted,
            );
        let wlr_data_control_state =
            smithay::wayland::selection::wlr_data_control::DataControlState::new::<Self, _>(
                &dh,
                Some(&primary_selection_state),
                clipboard::trusted,
            );
        let layer_shell_state = WlrLayerShellState::new::<Self>(&dh);
        let viewporter_state = ViewporterState::new::<Self>(&dh);
        let fractional_scale_state = FractionalScaleManagerState::new::<Self>(&dh);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(&dh);
        let cursor_shape_state = CursorShapeManagerState::new::<Self>(&dh);
        let activation_state =
            smithay::wayland::xdg_activation::XdgActivationState::new::<Self>(&dh);
        let foreign = foreign::ForeignState::new(&dh);
        let capture = capture::CaptureState::new(&config.capture, &dh);

        let input_method_policy =
            input_method::InputMethodPolicy::from_paths(&config.input_method.trusted_executables)
                .unwrap_or_else(|error| {
                    tracing::error!("{error}");
                    input_method::InputMethodPolicy::default()
                });
        let input_method_state = InputMethodManagerState::new::<Self, _>(&dh, |client| {
            client
                .get_data::<ClientState>()
                .is_some_and(|data| data.trusted_input_method)
        });
        let text_input_state = TextInputManagerState::new::<Self>(&dh);
        let virtual_keyboard_state = VirtualKeyboardManagerState::new::<Self, _>(&dh, |client| {
            client
                .get_data::<ClientState>()
                .is_some_and(|data| data.trusted_input_method)
        });

        // Output 管理 (zxdg_output_manager_v1, 让 waybar 等客户端能拿准确的 monitor 信息)
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);

        let mut seat = seat_state.new_wl_seat(&dh, "lingxi");

        // 初始化键盘 (默认 xkb 配置)
        seat.add_keyboard(XkbConfig::default(), 200, 25)
            .expect("Failed to add keyboard");

        // 初始化鼠标
        seat.add_pointer();

        // Initialize workspaces
        let workspaces = (0..NUM_WORKSPACES)
            .map(|_| Workspace::new(config.layout.split_ratio, config.general.gaps_inner as f64))
            .collect();
        let mut animations = AnimationManager::new();
        animations.duration = if config.animations.enabled {
            std::time::Duration::from_millis(config.animations.window_open_ms)
        } else {
            std::time::Duration::ZERO
        };

        let keybinds = std::sync::Arc::new(config.parsed_binds());
        Self {
            compositor_state,
            capture,
            clipboard,
            notifications: notifications::Notifications::default(),
            media: crate::media::State::default(),
            osd: crate::osd::Osd::default(),
            ext_data_control_state,
            wlr_data_control_state,
            xdg_shell_state,
            shm_state,
            seat_state,
            data_device_state,
            primary_selection_state,
            dmabuf_state: DmabufState::new(),
            dmabuf_global: None,
            pending_dmabufs: Vec::new(),
            layer_shell_state,
            viewporter_state,
            fractional_scale_state,
            xdg_decoration_state,
            cursor_shape_state,
            activation_state,
            foreign,
            input_method_state,
            text_input_state,
            virtual_keyboard_state,
            output_manager_state,
            ime_popup: None,
            popup_manager: PopupManager::default(),
            popups: popups::PopupPolicy::default(),
            locked: false,
            lock_outputs: lock_outputs::LockOutputs::new(),
            native_lock: native_lock::NativeLock::default(),
            greeter: None,
            space: Space::default(),
            outputs: outputs::OutputRegistry::default(),
            focused_output: None,
            seat,
            clock: Clock::new(),
            display_handle: dh,
            loop_signal,
            controls: crate::input::controls::Controls::default(),
            native_session: crate::input::session::SessionControl::default(),
            cursor: cursor::CursorState::default(),
            input_serials: crate::input::serials::InputSerials::default(),
            virtual_keyboards: virtual_keyboard::VirtualKeyboards::default(),
            pointer_location: Point::from((0.0, 0.0)),
            pointer_projection: None,
            input_paused: false,
            drag_window: None,
            drag_offset: (0.0, 0.0),
            animations,
            scene_cache: crate::renderer::scene::SceneCache::new(),
            wallpapers: wallpaper::Wallpapers::default(),
            desktop_view: None,
            workspaces,
            active_workspace: 0,
            next_window_id: 0,
            by_surface: std::collections::HashMap::new(),
            config,
            control: crate::control::ControlState::default(),
            surface_preferences: surface_preferences::SurfacePreferences::default(),
            keybinds,
            start_time: std::time::Instant::now(),
            needs_render: true,
            shutdown_requested: false,
            wayland_socket: None,
            children: Vec::new(),
            input_method_policy,
        }
    }

    /// Respect the layer-shell exclusive-zone protocol, including left/right
    /// reservations. Ordinary anchored overlays do not shrink tiled windows.
    #[cfg(test)]
    pub(crate) fn usable_area(&self) -> WindowGeometry {
        self.usable_area_for(self.current_output_id())
    }

    pub fn allocate_window_id(&mut self) -> WindowId {
        let id = WindowId(self.next_window_id);
        self.next_window_id = self
            .next_window_id
            .checked_add(1)
            .expect("window identity space exhausted");
        id
    }

    pub fn window_id(&self, window: &Window) -> Option<WindowId> {
        self.by_surface
            .get(window.toplevel()?.wl_surface())
            .map(|record| record.id)
    }

    pub fn window_for_surface(
        &self,
        surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    ) -> Option<Window> {
        self.by_surface
            .get(surface)
            .map(|record| record.window.clone())
    }

    /// Root-buffer origin shared by rendering, hit testing and text-input placement.
    /// Space stores the visible window-geometry origin instead.
    pub(crate) fn window_surface_origin(&self, window: &Window) -> Option<Point<i32, Logical>> {
        self.space
            .element_location(window)
            .map(|location| location - window.geometry().loc)
    }

    /// 是否为"已 map 的平铺窗口" (非浮动 + 已首次 commit buffer).
    /// Unbuffered toplevels do not occupy layout slots.
    /// 树叶子数必须 == tiled 窗口数, 故所有 tiled 过滤都用此判断.
    pub fn is_tiled_window(&self, window: &Window) -> bool {
        self.is_mapped(window)
            && self.window_id(window).is_some_and(|id| {
                self.window_layout(window)
                    .is_some_and(|layout| layout.layout.contains(&id))
            })
    }

    pub fn workspace_of(&self, window: &Window) -> Option<usize> {
        self.by_surface
            .get(window.toplevel()?.wl_surface())
            .map(|record| record.workspace)
    }
    pub fn is_mapped(&self, window: &Window) -> bool {
        window
            .toplevel()
            .and_then(|t| self.by_surface.get(t.wl_surface()))
            .is_some_and(|r| r.mapped)
    }
    pub fn floating_geo(&self, window: &Window) -> Option<WindowGeometry> {
        self.window_layout(window)?
            .floating
            .geo(window)
            .map(|geo| self.floating_to_global(self.window_output_id(window), geo))
    }

    pub fn is_visible(&self, window: &Window) -> bool {
        !self.locked
            && self.is_mapped(window)
            && self.workspace_of(window) == Some(self.active_workspace)
            && self.output_for_window(window).is_some()
            && self.parent_chain_visible(window)
    }

    /// Top-to-bottom workspace order. `presented_windows` additionally applies
    /// transient desktop visibility for rendering, hit testing and callbacks.
    pub fn visible_windows(&self) -> Vec<Window> {
        if self.locked || self.outputs.active_ids().is_empty() {
            return Vec::new();
        }
        let workspace = &self.workspaces[self.active_workspace];
        let mut windows = Vec::new();
        for output in self.outputs.active_ids() {
            if let Some(layout) = workspace.layout(Some(output)) {
                if let Some(window) = layout
                    .fullscreen
                    .as_ref()
                    .filter(|window| self.is_window_fullscreen(window))
                {
                    windows.push(window.clone());
                }
            }
        }
        for output in self.outputs.active_ids() {
            if let Some(layout) = workspace.layout(Some(output)) {
                for floating in layout.floating.z_ordered().into_iter().rev() {
                    if self.is_visible(floating) && !windows.contains(floating) {
                        windows.push(floating.clone());
                    }
                }
            }
        }
        for window in workspace.windows.iter().rev() {
            if self.is_visible(window) && !self.is_floating(window) && !windows.contains(window) {
                windows.push(window.clone());
            }
        }
        self.order_parent_children(&mut windows);
        windows
    }

    pub fn visible_fullscreen(&self) -> Option<&Window> {
        self.workspaces[self.active_workspace]
            .layout(self.current_output_id())?
            .fullscreen
            .as_ref()
            .filter(|window| self.is_window_fullscreen(window))
    }

    fn map_new_window(&mut self, window: &Window) {
        let Some(owner) = self.workspace_of(window) else {
            return;
        };
        let Some(id) = self.window_id(window) else {
            return;
        };
        let output = self.window_output_id(window);
        if self.window_policy(window).is_some_and(|p| p.floating) {
            let local = self.window_policy(window).unwrap().last_floating.unwrap();
            let geo =
                self.recover_floating_geometry(window, self.floating_to_global(output, local));
            let local = self.floating_to_local(output, geo);
            self.workspaces[owner]
                .layout_mut(output)
                .floating
                .add(window.clone(), local);
        } else {
            self.workspaces[owner]
                .layout_mut(output)
                .layout
                .insert_key(id);
        }
        if owner != self.active_workspace || !self.is_visible(window) {
            self.relayout();
            return;
        }
        self.leave_show_desktop();
        let area = self.usable_area_for(output);
        self.space
            .map_element(window.clone(), (area.x as i32, area.y as i32), false);
        if let Some(geo) = self
            .floating_geo(window)
            .or_else(|| self.tiled_geometry(window))
        {
            self.animations.add_window(
                window.clone(),
                AnimatedRect {
                    x: geo.x,
                    y: geo.y,
                    width: geo.width,
                    height: geo.height,
                },
                (area.x + area.width / 2.0, area.y + area.height / 2.0),
            );
        }
        self.relayout();
        if output == self.current_output_id() {
            self.set_keyboard_focus_with_selection(
                window.toplevel().map(|top| top.wl_surface().clone()),
                smithay::utils::SERIAL_COUNTER.next_serial(),
            );
        }
    }

    /// A null-buffer commit unmaps a toplevel without destroying its identity.
    fn unmap_window(&mut self, window: &Window) {
        if self
            .controls
            .gesture
            .as_ref()
            .is_some_and(|g| Some(g.window) == self.window_id(window))
        {
            self.cancel_pointer_gesture();
        }
        if let Some(top) = window.toplevel() {
            self.dismiss_popup_root(top.wl_surface());
        }
        let Some(owner) = self.workspace_of(window) else {
            return;
        };
        let output = self.window_output_id(window);
        let focused = self.focused_window().as_ref() == Some(window);
        let id = self.window_id(window);
        let layout = self.workspaces[owner].layout_mut(output);
        if let Some(id) = id {
            layout.layout.remove_key(&id);
        }
        let last_floating = layout.floating.take(window).map(|entry| entry.geo);
        if let Some(geo) = last_floating {
            self.window_policy_mut(window).unwrap().last_floating = Some(geo);
        }
        let layout = self.workspaces[owner].layout_mut(output);
        if layout.fullscreen.as_ref() == Some(window) {
            layout.fullscreen = None;
        }
        if layout.last_focus.as_ref() == Some(window) {
            layout.last_focus = None;
        }
        if let Some(top) = window.toplevel() {
            if let Some(record) = self.by_surface.get_mut(top.wl_surface()) {
                record.mapped = false;
            }
        }
        if self.workspaces[owner].last_focus.as_ref() == Some(window) {
            self.workspaces[owner].last_focus = None;
        }
        if self.drag_window.as_ref() == Some(window) {
            self.end_drag();
        }
        self.animations.remove_window(window);
        if let Some(id) = id {
            self.scene_cache.remove_window(id);
        }
        self.space.unmap_elem(window);
        let affects_active = owner == self.active_workspace
            || self.workspaces[self.active_workspace]
                .windows
                .iter()
                .any(|w| self.space.element_location(w).is_some() && !self.is_visible(w));
        if affects_active {
            self.relayout();
            for child in self.workspaces[self.active_workspace].windows.clone() {
                if !self.is_visible(&child) {
                    self.space.unmap_elem(&child);
                    self.animations.remove_window(&child);
                }
            }
            let hidden_focus = self
                .seat
                .get_keyboard()
                .and_then(|k| k.current_focus())
                .and_then(|s| self.surface_window(&s))
                .is_some_and(|w| !self.is_visible(&w));
            if focused || hidden_focus {
                self.restore_workspace_focus();
            }
        }
        self.mark_dirty();
    }

    pub fn restore_workspace_focus(&mut self) {
        if self.showing_desktop() {
            self.set_keyboard_focus_with_selection(
                None,
                smithay::utils::SERIAL_COUNTER.next_serial(),
            );
            return;
        }
        let output = self.current_output_id();
        let target = self.workspaces[self.active_workspace]
            .last_focus
            .as_ref()
            .filter(|window| self.is_visible(window))
            .cloned()
            .or_else(|| {
                self.workspaces[self.active_workspace]
                    .layout(output)
                    .and_then(|layout| layout.last_focus.as_ref())
                    .filter(|window| self.is_visible(window))
                    .cloned()
            })
            .or_else(|| {
                self.visible_windows()
                    .into_iter()
                    .find(|window| self.window_output_id(window) == output)
            });
        self.set_keyboard_focus_with_selection(
            target.and_then(|window| window.toplevel().map(|top| top.wl_surface().clone())),
            smithay::utils::SERIAL_COUNTER.next_serial(),
        );
    }

    pub fn relayout(&mut self) {
        self.needs_render = true;
        let workspace = self.active_workspace;
        let windows = self.workspaces[workspace].windows.clone();
        let mut targets = Vec::new();
        let mut configurations = Vec::new();
        for output in self.outputs.active_ids() {
            let area = self.usable_area_for(Some(output));
            let full = self.output_full_area_for(Some(output));
            let Some(layout) = self.workspaces[workspace].layout(Some(output)) else {
                continue;
            };
            let requested = layout.fullscreen.clone();
            let geometries = layout
                .layout
                .arrange_keyed(area)
                .into_iter()
                .collect::<std::collections::HashMap<_, _>>();
            for window in windows.iter().filter(|window| {
                self.is_mapped(window) && self.window_output_id(window) == Some(output)
            }) {
                let rect = if self.is_window_fullscreen(window) {
                    full
                } else if self.is_window_maximized(window) {
                    area
                } else if let Some(geo) = self.floating_geo(window) {
                    geo
                } else if let Some(geo) = self
                    .window_id(window)
                    .and_then(|id| geometries.get(&id).copied())
                {
                    geo
                } else {
                    continue;
                };
                targets.push((
                    window.clone(),
                    AnimatedRect {
                        x: rect.x,
                        y: rect.y,
                        width: rect.width,
                        height: rect.height,
                    },
                ));
                let size = if requested.as_ref() == Some(window) {
                    (full.width as i32, full.height as i32)
                } else if self.window_policy(window).is_some_and(|p| p.maximized) {
                    (area.width as i32, area.height as i32)
                } else {
                    (rect.width as i32, rect.height as i32)
                };
                configurations.push((window.clone(), size));
            }
        }
        let targets = targets
            .into_iter()
            .filter(|(window, _)| self.is_visible(window))
            .collect::<Vec<_>>();
        self.animations.retarget(&targets);
        for (window, size) in configurations {
            if let Some(top) = window.toplevel() {
                let tiled = self.is_tiled_window(&window)
                    && !self.window_policy(&window).is_some_and(|p| p.maximized)
                    && self
                        .window_layout(&window)
                        .is_none_or(|l| l.fullscreen.as_ref() != Some(&window));
                top.with_pending_state(|pending| {
                    pending.size=Some(size.into());
                    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
                    for state in [State::TiledLeft,State::TiledRight,State::TiledTop,State::TiledBottom] {
                        if tiled {pending.states.set(state);} else {pending.states.unset(state);}
                    }
                });
                top.send_pending_configure();
            }
        }
        self.refresh_surface_preferences();
    }

    /// Toggle fullscreen for the focused window on its own output.
    pub fn toggle_fullscreen(&mut self) {
        let Some(window) = self.focused_window() else {
            return;
        };
        let enabled = self
            .window_layout(&window)
            .is_none_or(|layout| layout.fullscreen.as_ref() != Some(&window));
        self.set_fullscreen(&window, enabled);
    }

    pub fn set_fullscreen(&mut self, window: &Window, enabled: bool) {
        if self
            .controls
            .gesture
            .as_ref()
            .is_some_and(|g| Some(g.window) == self.window_id(window))
        {
            self.cancel_pointer_gesture();
        }
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
        let Some(owner) = self.workspace_of(window) else {
            return;
        };
        let output = self.window_output_id(window);
        let layout = self.workspaces[owner].layout_mut(output);
        if enabled {
            if let Some(previous) = layout
                .fullscreen
                .replace(window.clone())
                .filter(|previous| previous != window)
            {
                if let Some(top) = previous.toplevel() {
                    top.with_pending_state(|pending| pending.states.unset(State::Fullscreen));
                    top.send_configure();
                }
            }
        } else if layout.fullscreen.as_ref() == Some(window) {
            layout.fullscreen = None;
        }
        if let Some(top) = window.toplevel() {
            let full = self.output_full_area_for(output);
            top.with_pending_state(|pending| {
                if enabled {
                    pending.states.set(State::Fullscreen);
                    pending.size = Some((full.width as i32, full.height as i32).into());
                } else {
                    pending.states.unset(State::Fullscreen);
                }
            });
            top.send_configure();
        }
        if owner == self.active_workspace {
            self.relayout();
        }
    }

    pub fn validate_dmabuf_imports(
        &mut self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    ) {
        use smithay::backend::renderer::ImportDma;
        for (buffer, notifier) in self.pending_dmabufs.drain(..) {
            match renderer.import_dmabuf(&buffer, None) {
                Ok(_) => {
                    let _ = notifier.successful::<Self>();
                }
                Err(error) => {
                    tracing::warn!("DMA-BUF import rejected: {error}");
                    notifier.failed();
                }
            }
        }
    }

    /// 切换焦点窗口的浮动/平铺状态
    pub fn toggle_floating(&mut self) {
        if let Some(window) = self.focused_window() {
            self.set_window_floating(&window, !self.is_floating(&window), true);
        }
    }

    /// 提升窗口到 z_order 最上 (focus / click 时调用)
    pub fn raise_window(&mut self, window: &Window) {
        let Some(owner) = self.workspace_of(window) else {
            return;
        };
        let output = self.window_output_id(window);
        self.workspaces[owner]
            .layout_mut(output)
            .floating
            .raise(window);
        self.space.raise_element(window, true);
        self.mark_dirty();
    }

    pub fn is_floating(&self, window: &Window) -> bool {
        self.window_layout(window)
            .is_some_and(|layout| layout.floating.contains(window))
    }

    /// 获取某窗口的屏幕几何 (用于定位 IME popup)
    pub fn window_screen_geometry(&self, window: &Window) -> Rectangle<i32, Logical> {
        let loc = self.space.element_location(window).unwrap_or_default();
        let geo = window.geometry();
        Rectangle::new(loc, geo.size)
    }

    /// 拖动过程中更新 grab
    ///
    /// Hyprland 参考: 拖动中只做位置更新，不触发布局重算。
    /// Pointer dragging is initiated explicitly with Super + left button.
    /// 立即更新浮动窗口几何, 不走动画。reconfigure=true 时重发尺寸 configure。
    pub(crate) fn set_floating_geo(
        &mut self,
        window: &Window,
        geo: WindowGeometry,
        reconfigure: bool,
    ) {
        let Some(owner) = self.workspace_of(window) else {
            return;
        };
        let output = self.window_output_id(window);
        let geo = self.constrain_floating(window, geo);
        let local = self.floating_to_local(output, geo);
        self.window_policy_mut(window).unwrap().last_floating = Some(local);
        self.workspaces[owner]
            .layout_mut(output)
            .floating
            .set_geo(window, local);
        self.animations.remove_window(window);
        if self.is_visible(window) {
            self.space
                .map_element(window.clone(), (geo.x as i32, geo.y as i32), false);
        }
        if reconfigure {
            if let Some(top) = window.toplevel() {
                top.with_pending_state(|pending| {
                    pending.size = Some((geo.width as i32, geo.height as i32).into())
                });
                top.send_configure();
            }
        }
    }

    /// 开始拖拽浮动窗口: 记录指针相对窗口左上的偏移 (review #15)
    pub fn start_drag(&mut self, window: &Window) {
        if self.locked
            || !self.is_visible(window)
            || !self.is_floating(window)
            || self
                .window_layout(window)
                .is_some_and(|layout| layout.fullscreen.as_ref() == Some(window))
        {
            return;
        }
        let win_loc = self.space.element_location(window).unwrap_or_default();
        self.drag_offset = (
            self.pointer_location.x - win_loc.x as f64,
            self.pointer_location.y - win_loc.y as f64,
        );
        self.drag_window = Some(window.clone());
    }

    /// 拖拽中: 按指针位置 - 偏移 移动浮动窗口 (即时跟手, 不走动画/不发 configure)
    pub fn update_drag(&mut self) {
        let window = match self.drag_window.clone() {
            Some(w) => w,
            None => return,
        };
        let geo = match self.floating_geo(&window) {
            Some(g) => g,
            None => return,
        };
        let new_geo = WindowGeometry {
            x: self.pointer_location.x - self.drag_offset.0,
            y: self.pointer_location.y - self.drag_offset.1,
            width: geo.width,
            height: geo.height,
        };
        self.set_floating_geo(&window, new_geo, false);
        self.needs_render = true;
    }

    /// 结束拖拽
    pub fn end_drag(&mut self) {
        self.drag_window = None;
    }

    /// 标记需要重绘 (commit/输入/布局/焦点变化时调用)
    pub fn mark_dirty(&mut self) {
        self.needs_render = true;
        self.capture.serial = self.capture.serial.wrapping_add(1);
    }

    /// 每帧推进动画，更新窗口位置
    pub fn tick_animations(&mut self) {
        if !self.animations.has_active_animations() {
            return;
        }
        self.capture.serial = self.capture.serial.wrapping_add(1);

        let tick = self.animations.tick();
        for (window, pos) in tick.positions {
            // location 即可见内容目标位置; 渲染器会自行减去 geometry().loc 得到 buffer 原点
            self.space.map_element(window, pos, false);
        }
        // 动画刚结束的那帧置 needs_render, 保证最后一帧(落位)被绘制
        if tick.completed {
            self.needs_render = true;
        }
    }

    /// 主循环共享子序列: 刷新 space / 清 popup / arrange layer / 推进动画.
    /// winit 与 drm 两个后端主循环共用, 避免重复 (架构 F).
    /// 注: dispatch_clients/flush 与 event_loop.dispatch 的顺序两后端刻意不同, 不在此统一.
    pub fn pre_render_tick(&mut self) {
        if self.wallpapers.poll() {
            self.mark_dirty();
        }
        self.outputs
            .collect(&self.display_handle, std::time::Instant::now());
        if self.greeter.is_some() {
            self.tick_greeter();
            self.tick_cursor();
            return;
        }
        self.input_tick();
        self.tick_media();
        self.sync_lock_outputs();
        self.poll_authentication();
        self.children.retain_mut(|child| match child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) => false,
            Err(error) => {
                tracing::warn!("child wait failed: {error}");
                false
            }
        });
        self.capture
            .editor_pids
            .retain(|pid, _| self.children.iter().any(|child| child.id() == *pid));
        self.space.refresh();
        self.popup_manager.cleanup();
        self.cleanup_popups();
        let mut area_changed = false;
        for output in self.space.outputs().cloned().collect::<Vec<_>>() {
            let mut map = smithay::desktop::layer_map_for_output(&output);
            let before = map.non_exclusive_zone();
            map.arrange();
            area_changed |= before != map.non_exclusive_zone();
        }
        if area_changed {
            self.relayout();
        }
        self.tick_animations();
        self.refresh_notifications();
        self.update_pointer_focus(false);
        self.tick_cursor();
        self.refresh_input_method();
    }

    /// Useful for lifecycle regression tests and diagnosing a damaged model.
    /// Every registered window has one owner; each tiled leaf stores that window.
    pub fn validate_model(&self) -> Result<(), String> {
        self.outputs.validate(&self.space)?;
        for (surface, record) in &self.by_surface {
            if record.workspace >= self.workspaces.len()
                || record
                    .window
                    .toplevel()
                    .is_none_or(|t| t.wl_surface() != surface)
            {
                return Err("Invalid window registry entry".into());
            }
            let owners = self
                .workspaces
                .iter()
                .enumerate()
                .filter(|(_, ws)| ws.windows.contains(&record.window))
                .map(|(i, _)| i)
                .collect::<Vec<_>>();
            if owners != [record.workspace] {
                return Err("Window must belong to exactly one workspace".into());
            }
        }
        for (owner, ws) in self.workspaces.iter().enumerate() {
            let ids = ws
                .windows
                .iter()
                .filter_map(|window| self.window_id(window))
                .collect::<std::collections::HashSet<_>>();
            if ids.len() != ws.windows.len() {
                return Err("duplicate workspace window".into());
            }
            for window in &ws.windows {
                if self.workspace_of(window) != Some(owner) {
                    return Err("wrong workspace owner".into());
                }
            }
            for (output, layout) in &ws.layouts {
                let tiled = ws
                    .windows
                    .iter()
                    .filter(|window| {
                        self.window_output_id(window) == *output
                            && self.is_mapped(window)
                            && !layout.floating.contains(window)
                    })
                    .filter_map(|window| self.window_id(window))
                    .collect::<std::collections::HashSet<_>>();
                if layout.layout.len() != tiled.len()
                    || layout
                        .layout
                        .keys()
                        .into_iter()
                        .collect::<std::collections::HashSet<_>>()
                        != tiled
                {
                    return Err("output tiling leaves differ from mapped windows".into());
                }
                for window in layout.floating.windows() {
                    if !ws.windows.contains(window)
                        || !self.is_mapped(window)
                        || self.window_output_id(window) != *output
                    {
                        return Err("invalid floating output owner".into());
                    }
                }
                // Fullscreen is an intent and may precede the first buffer;
                // remembered delivered focus must still refer to a mapped client.
                for (window, needs_mapping) in [
                    (layout.fullscreen.as_ref(), false),
                    (layout.last_focus.as_ref(), true),
                ] {
                    if let Some(window) = window {
                        if !ws.windows.contains(window)
                            || (needs_mapping && !self.is_mapped(window))
                            || self.window_output_id(window) != *output
                        {
                            return Err("invalid output fullscreen/focus owner".into());
                        }
                    }
                }
            }
            for window in &ws.windows {
                if self.is_mapped(window) && ws.layout(self.window_output_id(window)).is_none() {
                    return Err("mapped window has no output layout".into());
                }
            }
            if let Some(window) = &ws.last_focus {
                if !ws.windows.contains(window) || !self.is_mapped(window) {
                    return Err("invalid workspace focus".into());
                }
            }
        }
        Ok(())
    }

    /// 本帧是否需要渲染 (脏标记或动画进行中)
    pub fn should_render(&self) -> bool {
        self.needs_render || self.animations.has_active_animations()
    }

    /// Deadlines for non-frame work. Animation cadence belongs to the output
    /// scheduler; ordinary client commits arrive through the Wayland event fd.
    pub(crate) fn next_cursor_deadline(
        &self,
        now: std::time::Instant,
    ) -> Option<std::time::Instant> {
        let elapsed = now.saturating_duration_since(self.start_time);
        (!self.input_paused && self.primary_output().is_some())
            .then(|| self.scene_cache.cursor.borrow().next_frame_delay(elapsed))
            .flatten()
            .and_then(|delay| self.start_time.checked_add(elapsed + delay))
    }

    pub(crate) fn next_task_deadline(&self) -> Option<std::time::Instant> {
        self.controls
            .repeat
            .as_ref()
            .map(|repeat| repeat.next)
            .into_iter()
            .chain(self.controls.notice.as_ref().map(|(_, deadline)| *deadline))
            .chain(self.outputs.deadline())
            .chain(self.native_lock.deadline())
            .chain(self.greeter.as_ref().map(|g| g.deadline()))
            .chain(self.capture_cursor_deadline())
            .chain(self.notifications.store.deadline())
            .chain(self.media.deadline())
            .chain(self.osd.deadline())
            .min()
    }

    /// Get the currently focused window (matching keyboard focus surface)
    pub fn focused_window(&self) -> Option<Window> {
        let keyboard = self.seat.get_keyboard()?;
        let focus_surface = keyboard.current_focus()?;
        self.surface_window(&focus_surface)
            .filter(|w| self.is_presented(w))
    }

    /// Switch to workspace N (0-based index)
    pub fn switch_workspace(&mut self, target: usize) {
        if self.locked || target >= self.workspaces.len() {
            return;
        }
        self.leave_show_desktop();
        if target == self.active_workspace {
            return;
        }
        self.needs_render = true;

        tracing::info!(
            "Switching workspace {} -> {}",
            self.active_workspace + 1,
            target + 1
        );

        self.cancel_pointer_gesture();
        self.dismiss_all_popups();
        self.input_serials.clear();
        self.finish_switcher();
        self.end_input_mode();
        self.end_drag();
        for window in self.space.elements().cloned().collect::<Vec<_>>() {
            self.animations.remove_window(&window);
            self.space.unmap_elem(&window);
        }
        self.active_workspace = target;
        let ws_windows = self.workspaces[target].windows.clone();
        for window in ws_windows
            .iter()
            .filter(|w| self.is_mapped(w))
            .cloned()
            .collect::<Vec<_>>()
        {
            let loc = self
                .floating_geo(&window)
                .map(|g| (g.x as i32, g.y as i32))
                .unwrap_or((0, 0));
            self.space.map_element(window, loc, false);
        }
        let duration = self.animations.duration;
        self.animations.duration = if self.config.animations.enabled {
            std::time::Duration::from_millis(self.config.animations.workspace_switch_ms)
        } else {
            std::time::Duration::ZERO
        };
        self.relayout();
        for window in ws_windows
            .iter()
            .filter(|w| self.is_tiled_window(w))
            .cloned()
            .collect::<Vec<_>>()
        {
            if let Some(target) = self.animations.get_target(&window) {
                let area = self.usable_area_for(self.window_output_id(&window));
                self.animations.add_window(
                    window,
                    target,
                    (area.x + area.width / 2.0, area.y + area.height / 2.0),
                );
            }
        }
        self.animations.duration = duration;
        self.tick_animations();
        self.restore_workspace_focus();
        self.clear_pointer_focus();
    }

    /// Move focused window to workspace N (0-based index)
    /// i3 风格: 移动浮动窗口 (Mod+Shift+方向键)
    pub fn move_floating_focused(&mut self, dx: f64, dy: f64) {
        let Some(window) = self.focused_window() else {
            return;
        };
        if self
            .window_layout(&window)
            .is_some_and(|layout| layout.fullscreen.as_ref() == Some(&window))
        {
            return;
        }
        let Some(mut geo) = self.floating_geo(&window) else {
            return;
        };
        geo.x += dx;
        geo.y += dy;
        self.set_floating_geo(&window, geo, false);
        self.mark_dirty();
    }

    pub fn resize_floating_focused(&mut self, dw: f64, dh: f64) {
        let Some(window) = self.focused_window() else {
            return;
        };
        if self
            .window_layout(&window)
            .is_some_and(|layout| layout.fullscreen.as_ref() == Some(&window))
        {
            return;
        }
        let Some(mut geo) = self.floating_geo(&window) else {
            return;
        };
        geo.width += dw;
        geo.height += dh;
        self.set_floating_geo(&window, geo, true);
        self.mark_dirty();
    }

    pub fn move_to_workspace(&mut self, target: usize) {
        if self.locked || target >= self.workspaces.len() || target == self.active_workspace {
            return;
        }
        let Some(window) = self.focused_window() else {
            return;
        };
        self.move_window_to_workspace(&window, target);
    }
    pub(crate) fn move_window_to_workspace(&mut self, window: &Window, target: usize) {
        if self.locked
            || target >= self.workspaces.len()
            || self.workspace_of(window) == Some(target)
        {
            return;
        }
        let Some(id) = self.window_id(&window) else {
            return;
        };
        self.cancel_pointer_gesture();
        self.finish_switcher();
        self.end_input_mode();
        let current = self.workspace_of(&window).unwrap();
        let output = self.window_output_id(&window);
        let source = self.workspaces[current].layout_mut(output);
        let floating = source.floating.take(&window);
        source.layout.remove_key(&id);
        let fullscreen = source.fullscreen.as_ref() == Some(&window);
        if fullscreen {
            source.fullscreen = None;
        }
        if source.last_focus.as_ref() == Some(&window) {
            source.last_focus = None;
        }
        if self.workspaces[current].last_focus.as_ref() == Some(&window) {
            self.workspaces[current].last_focus = None;
        }
        self.workspaces[current]
            .windows
            .retain(|entry| entry != window);
        self.workspaces[target].windows.push(window.clone());
        let mapped = self.is_mapped(window);
        let destination = self.workspaces[target].layout_mut(output);
        if let Some(floating) = floating {
            destination.floating.add(window.clone(), floating.geo);
        } else if mapped {
            destination.layout.insert_key(id);
        }
        if fullscreen {
            if let Some(previous) = destination.fullscreen.replace(window.clone()) {
                use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
                if let Some(top) = previous.toplevel() {
                    top.with_pending_state(|pending| pending.states.unset(State::Fullscreen));
                    top.send_configure();
                }
            }
        }
        if let Some(top) = window.toplevel() {
            self.by_surface.get_mut(top.wl_surface()).unwrap().workspace = target;
        }
        self.animations.remove_window(&window);
        self.space.unmap_elem(&window);
        self.end_drag();
        self.relayout();
        self.restore_workspace_focus();
        self.clear_pointer_focus();
        for child in self.children_of(window) {
            self.move_window_to_workspace(&child, target);
        }
        self.mark_dirty();
    }
}
