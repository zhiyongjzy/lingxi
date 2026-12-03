//! 灵犀合成器核心状态 — Smithay 集成

pub mod cursor;
pub mod focus;
pub mod handlers;
pub mod input_method;
mod locking;
pub(crate) mod outputs;
mod popups;
#[cfg(test)]
mod test_input;
#[cfg(test)]
mod tests;
mod virtual_keyboard;
pub mod window;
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
        session_lock::SessionLockManagerState,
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
use crate::layout::{LayoutTree, WindowGeometry};
use window::{AnimatedRect, AnimationManager};

/// Number of workspaces
const NUM_WORKSPACES: usize = 5;

pub use workspace::{ManagedWindow, WindowId, Workspace};
/// 合成器全局状态
pub struct LingxiState {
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
    pub input_method_state: InputMethodManagerState,
    pub text_input_state: TextInputManagerState,
    pub virtual_keyboard_state: VirtualKeyboardManagerState,
    pub session_lock_state: SessionLockManagerState,
    /// Output 管理 (含 zxdg_output_manager_v1, waybar 等需要 xdg-output 协议)
    pub output_manager_state: OutputManagerState,

    // === IME popup (fcitx5 候选词窗口) ===
    pub ime_popup: Option<PopupSurface>,

    // === Popup 管理 (xdg-popup, 如 Firefox 下载弹窗、右键菜单、下拉选择) ===
    pub popup_manager: PopupManager,
    pub popups: popups::PopupPolicy,

    // === Internal lock; external session-lock is intentionally unpublished ===
    /// 当前是否锁屏
    pub locked: bool,
    /// 锁屏 surface (lingxi 自绘时不存,保留防扩展)
    pub lock_surfaces: Vec<smithay::wayland::session_lock::LockSurface>,
    /// 锁屏时用户输入的密码 (按回车调 PAM 验证)
    pub password_input: String,
    /// 锁屏时密码错误信息 (Some = 验证失败, 显示几秒后清空)
    pub password_error: Option<String>,

    // === 核心状态 ===
    pub space: Space<Window>,
    pub(crate) outputs: outputs::OutputRegistry,
    pub seat: Seat<Self>,
    pub clock: Clock<Monotonic>,
    pub display_handle: DisplayHandle,
    pub loop_signal: LoopSignal,

    // === 输入状态 ===
    pub controls: crate::input::controls::Controls,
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
    pub keybinds: std::sync::Arc<Vec<(crate::config::ParsedKeyBind, crate::input::Action)>>,
    pub start_time: std::time::Instant,

    /// 脏标记: 为 true 时下一轮需要重绘 (commit/输入/布局变化时置位)
    pub needs_render: bool,
    pub shutdown_requested: bool,
    pub wayland_socket: Option<std::ffi::OsString>,
    pub children: Vec<std::process::Child>,
    pub input_method_policy: input_method::InputMethodPolicy,
    pub auth_pending: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
}

/// 客户端私有数据
#[derive(Default)]
pub struct ClientState {
    pub(crate) trusted_input_method: bool,
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

impl LingxiState {
    pub fn new(display: &Display<Self>, loop_signal: LoopSignal, config: LingxiConfig) -> Self {
        let dh = display.handle();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);
        let layer_shell_state = WlrLayerShellState::new::<Self>(&dh);
        let viewporter_state = ViewporterState::new::<Self>(&dh);
        let fractional_scale_state = FractionalScaleManagerState::new::<Self>(&dh);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(&dh);
        let cursor_shape_state = CursorShapeManagerState::new::<Self>(&dh);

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

        // Do not publish incomplete session-lock support.
        let session_lock_state = SessionLockManagerState::new::<Self, _>(&dh, |_| false);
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
            .map(|_| Workspace {
                windows: Vec::new(),
                layout: LayoutTree::new(
                    config.layout.split_ratio,
                    config.general.gaps_inner as f64,
                ),
                fullscreen: None,
                last_focus: None,
                floating: workspace::FloatingManager::new(),
            })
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
            input_method_state,
            text_input_state,
            virtual_keyboard_state,
            session_lock_state,
            output_manager_state,
            ime_popup: None,
            popup_manager: PopupManager::default(),
            popups: popups::PopupPolicy::default(),
            locked: false,
            lock_surfaces: Vec::new(),
            password_input: String::new(),
            password_error: None,
            space: Space::default(),
            outputs: outputs::OutputRegistry::default(),
            seat,
            clock: Clock::new(),
            display_handle: dh,
            loop_signal,
            controls: crate::input::controls::Controls::default(),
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
            workspaces,
            active_workspace: 0,
            next_window_id: 0,
            by_surface: std::collections::HashMap::new(),
            config,
            keybinds,
            start_time: std::time::Instant::now(),
            needs_render: true,
            shutdown_requested: false,
            wayland_socket: None,
            children: Vec::new(),
            input_method_policy,
            auth_pending: None,
        }
    }

    /// Respect the layer-shell exclusive-zone protocol, including left/right
    /// reservations. Ordinary anchored overlays do not shrink tiled windows.
    pub(crate) fn usable_area(&self) -> WindowGeometry {
        let gap = self.config.general.gaps_outer as i32;
        let area = self
            .primary_output()
            .map(|output| {
                let map = smithay::desktop::layer_map_for_output(output);
                let mut area = map.non_exclusive_zone();
                area.loc += output.current_location();
                area
            })
            .unwrap_or_else(|| Rectangle::from_size((1280, 720).into()));
        let xgap = gap.min((area.size.w.saturating_sub(1) / 2).max(0));
        let ygap = gap.min((area.size.h.saturating_sub(1) / 2).max(0));
        WindowGeometry {
            x: (area.loc.x + xgap) as f64,
            y: (area.loc.y + ygap) as f64,
            width: (area.size.w - 2 * xgap).max(1) as f64,
            height: (area.size.h - 2 * ygap).max(1) as f64,
        }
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
        self.is_mapped(window) && !self.is_floating(window)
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
        self.workspaces[self.workspace_of(window)?]
            .floating
            .geo(window)
    }

    pub fn is_visible(&self, window: &Window) -> bool {
        !self.locked
            && self.primary_output().is_some()
            && self.is_mapped(window)
            && self.workspace_of(window) == Some(self.active_workspace)
    }

    /// Top-to-bottom window order, shared by rendering and pointer hit testing.
    pub fn visible_windows(&self) -> Vec<Window> {
        if self.locked || self.primary_output().is_none() {
            return Vec::new();
        }
        let fs = self.visible_fullscreen();
        let mut windows = Vec::new();
        if let Some(w) = fs {
            windows.push(w.clone());
        }
        for w in self.workspaces[self.active_workspace]
            .floating
            .z_ordered()
            .into_iter()
            .rev()
        {
            if self.is_visible(w) && Some(w) != fs {
                windows.push(w.clone());
            }
        }
        for w in self.workspaces[self.active_workspace].windows.iter().rev() {
            if self.is_visible(w) && !self.is_floating(w) && Some(w) != fs {
                windows.push(w.clone());
            }
        }
        windows
    }

    pub fn visible_fullscreen(&self) -> Option<&Window> {
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
        self.workspaces[self.active_workspace]
            .fullscreen
            .as_ref()
            .filter(|w| {
                self.is_visible(w)
                    && w.toplevel()
                        .is_some_and(|t| t.current_state().states.contains(State::Fullscreen))
            })
    }

    fn map_new_window(&mut self, window: &Window) {
        let Some(owner) = self.workspace_of(window) else {
            return;
        };
        let Some(id) = self.window_id(window) else {
            return;
        };
        self.workspaces[owner].layout.insert_key(id);
        if owner != self.active_workspace {
            return;
        }
        let area = self.usable_area();
        self.space
            .map_element(window.clone(), (area.x as i32, area.y as i32), true);
        let target = self.workspaces[owner]
            .layout
            .arrange_keyed(area)
            .into_iter()
            .find(|(key, _)| *key == id)
            .map(|(_, geo)| geo);
        if let Some(geo) = target {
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
        self.set_keyboard_focus_with_selection(
            window.toplevel().map(|t| t.wl_surface().clone()),
            smithay::utils::SERIAL_COUNTER.next_serial(),
        );
    }

    /// A null-buffer commit unmaps a toplevel without destroying its identity.
    fn unmap_window(&mut self, window: &Window) {
        if let Some(top) = window.toplevel() {
            self.dismiss_popup_root(top.wl_surface());
        }
        let Some(owner) = self.workspace_of(window) else {
            return;
        };
        let focused = self.focused_window().as_ref() == Some(window);
        if let Some(id) = self.window_id(window) {
            self.workspaces[owner].layout.remove_key(&id);
        }
        if let Some(t) = window.toplevel() {
            if let Some(record) = self.by_surface.get_mut(t.wl_surface()) {
                record.mapped = false;
            }
        }
        self.workspaces[owner].floating.remove(window);
        if self.workspaces[owner].fullscreen.as_ref() == Some(window) {
            self.workspaces[owner].fullscreen = None;
        }
        if self.workspaces[owner].last_focus.as_ref() == Some(window) {
            self.workspaces[owner].last_focus = None;
        }
        if self.drag_window.as_ref() == Some(window) {
            self.end_drag();
        }
        self.animations.remove_window(window);
        self.scene_cache.remove_window(window);
        self.space.unmap_elem(window);
        if owner == self.active_workspace {
            self.relayout();
            if focused {
                self.restore_workspace_focus();
            }
        }
        self.mark_dirty();
    }

    pub fn restore_workspace_focus(&mut self) {
        let target = self.workspaces[self.active_workspace]
            .last_focus
            .as_ref()
            .filter(|w| self.is_visible(w))
            .cloned()
            .or_else(|| self.visible_windows().into_iter().next());
        self.set_keyboard_focus_with_selection(
            target.and_then(|w| w.toplevel().map(|t| t.wl_surface().clone())),
            smithay::utils::SERIAL_COUNTER.next_serial(),
        );
    }

    pub fn relayout(&mut self) {
        let active = self.active_workspace;
        let ws: Vec<Window> = self.workspaces[active].windows.clone();
        self.needs_render = true;
        if ws.is_empty() || self.primary_output().is_none() {
            return;
        }

        let area = self.usable_area();
        let full = self.output_full_area();
        let requested_fs = self.workspaces[self.active_workspace].fullscreen.clone();
        let fs = self.visible_fullscreen().cloned();

        // 几何由持久化布局树算 (树自带 tiled 叶子数, 架构 A). 全屏窗口仍占树槽位但渲染时覆盖.
        let geometries: std::collections::HashMap<_, _> = self.workspaces[active]
            .layout
            .arrange_keyed(area)
            .into_iter()
            .collect();

        // 计算每个窗口的目标矩形 (按 workspaces 顺序, 与树槽位对齐)
        let mut targets: Vec<(Window, AnimatedRect)> = Vec::with_capacity(ws.len());
        for w in &ws {
            if !self.is_mapped(w) {
                continue;
            }
            let tiled_geo = self
                .window_id(w)
                .and_then(|id| geometries.get(&id).copied());
            let rect = if Some(w) == fs.as_ref() {
                WindowGeometry {
                    x: full.x,
                    y: full.y,
                    width: full.width,
                    height: full.height,
                }
            } else if self.is_floating(w) {
                self.floating_geo(w).unwrap_or(WindowGeometry {
                    x: area.x + 100.0,
                    y: area.y + 100.0,
                    width: 800.0,
                    height: 600.0,
                })
            } else if self.is_tiled_window(w) {
                tiled_geo.unwrap_or(area)
            } else {
                // 未 map 的瞬态 toplevel (如 wl-clipboard): 不分配 target, 不 configure
                continue;
            };
            targets.push((
                w.clone(),
                AnimatedRect {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                },
            ));
        }

        self.animations.retarget(&targets);

        // 发送 configure (尺寸)
        for (w, rect) in &targets {
            if let Some(toplevel) = w.toplevel() {
                toplevel.with_pending_state(|pending| {
                    let size = if Some(w) == requested_fs.as_ref() {
                        (full.width as i32, full.height as i32)
                    } else {
                        (rect.width as i32, rect.height as i32)
                    };
                    pending.size = Some(size.into());
                });
                toplevel.send_configure();
            }
        }
    }

    /// 输出完整区域 (不留 gap, 用于全屏)
    fn output_full_area(&self) -> WindowGeometry {
        let geometry = self
            .primary_output()
            .and_then(|o| self.space.output_geometry(o))
            .unwrap_or_else(|| Rectangle::from_size((1, 1).into()));
        WindowGeometry {
            x: geometry.loc.x as f64,
            y: geometry.loc.y as f64,
            width: geometry.size.w as f64,
            height: geometry.size.h as f64,
        }
    }

    pub fn toggle_fullscreen(&mut self) {
        let Some(window) = self.focused_window() else {
            return;
        };
        let enabled = self.workspaces[self.active_workspace].fullscreen.as_ref() != Some(&window);
        self.set_fullscreen(&window, enabled);
    }

    pub fn set_fullscreen(&mut self, window: &Window, enabled: bool) {
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
        let Some(owner) = self.workspace_of(window) else {
            return;
        };
        if enabled {
            if let Some(previous) = self.workspaces[owner]
                .fullscreen
                .take()
                .filter(|w| w != window)
            {
                if let Some(t) = previous.toplevel() {
                    t.with_pending_state(|s| s.states.unset(State::Fullscreen));
                    t.send_configure();
                }
            }
            self.workspaces[owner].fullscreen = Some(window.clone());
        } else if self.workspaces[owner].fullscreen.as_ref() == Some(window) {
            self.workspaces[owner].fullscreen = None;
        }
        if let Some(t) = window.toplevel() {
            let full = self.output_full_area();
            t.with_pending_state(|s| {
                if enabled {
                    s.states.set(State::Fullscreen);
                    s.size = Some((full.width as i32, full.height as i32).into());
                } else {
                    s.states.unset(State::Fullscreen);
                }
            });
            t.send_configure();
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
        let focused = match self.focused_window() {
            Some(w) => w,
            None => return,
        };

        let Some(id) = self.window_id(&focused) else {
            return;
        };
        if self.is_floating(&focused) {
            // 浮动 → 平铺: 先把窗口移到 workspaces 末尾, 再树加最右叶子,
            // 保持 workspaces tiled 顺序 == 树 in-order 顺序 (架构 A 顺序不变量, 复审 5.4)
            self.workspaces[self.active_workspace]
                .floating
                .remove(&focused);
            {
                let ws = &mut self.workspaces[self.active_workspace].windows;
                ws.retain(|w| w != &focused);
                ws.push(focused.clone());
            }
            self.workspaces[self.active_workspace].layout.insert_key(id);
            tracing::info!("窗口切回平铺");
        } else {
            // 平铺 → 浮动: 先算 tiled 槽位, 再加浮动, 再删树叶
            let area = self.usable_area();
            let width = area.width * 0.6;
            let height = area.height * 0.6;
            let cur = WindowGeometry {
                x: area.x + (area.width - width) / 2.0,
                y: area.y + (area.height - height) / 2.0,
                width,
                height,
            };
            let cur = self.constrain_floating(&focused, cur);
            self.workspaces[self.active_workspace]
                .floating
                .add(focused.clone(), cur);
            self.workspaces[self.active_workspace]
                .layout
                .remove_key(&id);
            tracing::info!("窗口切为浮动 (居中 {}x{})", width as i32, height as i32);
        }
        self.relayout();
    }

    /// 提升窗口到 z_order 最上 (focus / click 时调用)
    pub fn raise_window(&mut self, w: &Window) {
        let Some(owner) = self.workspace_of(w) else {
            return;
        };
        self.workspaces[owner].floating.raise(w);
        self.space.raise_element(w, true);
        self.needs_render = true;
    }

    pub fn is_floating(&self, window: &Window) -> bool {
        self.workspace_of(window)
            .is_some_and(|owner| self.workspaces[owner].floating.contains(window))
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
        let geo = self.constrain_floating(window, geo);
        self.workspaces[owner].floating.set_geo(window, geo);
        // 直接落位 (移动/缩放需即时跟手)
        self.animations.remove_window(window);
        self.space
            .map_element(window.clone(), (geo.x as i32, geo.y as i32), false);
        if reconfigure {
            if let Some(toplevel) = window.toplevel() {
                toplevel.with_pending_state(|pending| {
                    pending.size = Some((geo.width as i32, geo.height as i32).into());
                });
                toplevel.send_configure();
            }
        }
    }

    /// 开始拖拽浮动窗口: 记录指针相对窗口左上的偏移 (review #15)
    pub fn start_drag(&mut self, window: &Window) {
        if self.locked
            || !self.is_visible(window)
            || !self.is_floating(window)
            || self.workspaces[self.active_workspace].fullscreen.as_ref() == Some(window)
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
    }

    /// 每帧推进动画，更新窗口位置
    pub fn tick_animations(&mut self) {
        if !self.animations.has_active_animations() {
            return;
        }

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
        self.outputs
            .collect(&self.display_handle, std::time::Instant::now());
        self.input_tick();
        self.poll_authentication();
        self.children.retain_mut(|child| match child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) => false,
            Err(error) => {
                tracing::warn!("child wait failed: {error}");
                false
            }
        });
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
            let tiled = ws
                .windows
                .iter()
                .filter(|w| self.is_tiled_window(w))
                .filter_map(|w| self.window_id(w))
                .collect::<std::collections::HashSet<_>>();
            let keys = ws.layout.keys();
            if ws.layout.len() != tiled.len()
                || keys.into_iter().collect::<std::collections::HashSet<_>>() != tiled
            {
                return Err("Tiling leaves differ from mapped tiled windows".into());
            }
            let ids = ws
                .windows
                .iter()
                .filter_map(|w| self.window_id(w))
                .collect::<std::collections::HashSet<_>>();
            if ids.len() != ws.windows.len() {
                return Err("Duplicate or unregistered workspace window".into());
            }
            for window in &ws.windows {
                if self.workspace_of(window) != Some(owner) {
                    return Err("Unregistered workspace window".into());
                }
            }
            for window in ws.floating.windows() {
                if !ws.windows.contains(window) || !self.is_mapped(window) {
                    return Err("Invalid floating window owner/lifecycle".into());
                }
            }
            for window in [&ws.fullscreen, &ws.last_focus].into_iter().flatten() {
                if !ws.windows.contains(window) || !self.is_mapped(window) {
                    return Err("Hidden or destroyed fullscreen/focus entry".into());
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
            .min()
    }

    /// Get the currently focused window (matching keyboard focus surface)
    pub fn focused_window(&self) -> Option<Window> {
        let keyboard = self.seat.get_keyboard()?;
        let focus_surface = keyboard.current_focus()?;
        self.surface_window(&focus_surface)
            .filter(|w| self.is_visible(w))
    }

    /// Switch to workspace N (0-based index)
    pub fn switch_workspace(&mut self, target: usize) {
        if self.locked || target >= self.workspaces.len() || target == self.active_workspace {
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
        let area = self.usable_area();
        for window in ws_windows
            .iter()
            .filter(|w| self.is_tiled_window(w))
            .cloned()
            .collect::<Vec<_>>()
        {
            if let Some(target) = self.animations.get_target(&window) {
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
        if self.workspaces[self.active_workspace].fullscreen.as_ref() == Some(&window) {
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
        if self.workspaces[self.active_workspace].fullscreen.as_ref() == Some(&window) {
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

        let focused = match self.focused_window() {
            Some(w) => w,
            None => return,
        };

        self.cancel_pointer_gesture();
        self.finish_switcher();
        self.end_input_mode();
        // Remove from current workspace
        let current = self.active_workspace;
        let Some(id) = self.window_id(&focused) else {
            return;
        };
        let floating = self.workspaces[current].floating.take(&focused);
        self.workspaces[current].layout.remove_key(&id);
        self.workspaces[current].windows.retain(|w| w != &focused);
        if self.workspaces[current].fullscreen.as_ref() == Some(&focused) {
            self.workspaces[current].fullscreen = None;
            if let Some(previous) = self.workspaces[target].fullscreen.replace(focused.clone()) {
                use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
                if let Some(toplevel) = previous.toplevel() {
                    toplevel.with_pending_state(|pending| pending.states.unset(State::Fullscreen));
                    toplevel.send_configure();
                }
            }
        }
        self.workspaces[current].last_focus = None;

        // Add to target workspace
        self.workspaces[target].windows.push(focused.clone());
        if let Some(floating) = floating {
            self.workspaces[target]
                .floating
                .add(focused.clone(), floating.geo);
        } else {
            self.workspaces[target].layout.insert_key(id);
        }
        if let Some(t) = focused.toplevel() {
            if let Some(record) = self.by_surface.get_mut(t.wl_surface()) {
                record.workspace = target;
            }
        }

        if target != current {
            // Unmap from space (since it's now in a different workspace)
            self.animations.remove_window(&focused);
            self.space.unmap_elem(&focused);
            self.end_drag();
            self.relayout();
            self.restore_workspace_focus();
            self.clear_pointer_focus();
            tracing::info!("Moved window to workspace {}", target + 1);
        }
    }
}
