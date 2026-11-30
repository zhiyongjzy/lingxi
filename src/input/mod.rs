//! 灵犀输入处理 — 键盘/鼠标事件路由 + 快捷键系统

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, ButtonState, Event, InputBackend, InputEvent, KeyState,
        KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    desktop::{WindowSurfaceType, layer_map_for_output},
    input::{
        keyboard::{FilterResult, KeysymHandle, ModifiersState},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::shell::wlr_layer::Layer,
};

use crate::compositor::LingxiState;
use crate::config::ParsedKeyBind;

/// 合成器动作 (keybind 触发)
#[derive(Debug, Clone)]
enum Action {
    Exec(String),
    CloseWindow,
    Quit,
    FocusNext,
    FocusPrev,
    SwapNext,
    SwapPrev,
    ToggleFullscreen,
    ToggleFloating,
    /// i3 风格: 移动浮动窗口 (dx, dy 像素)
    MoveFloating(f64, f64),
    ResizeRatio(f64),
    Workspace(usize),
    MoveToWorkspace(usize),
    /// 锁屏: lingxi 自绘 UI (壁纸 + 密码框 + PAM 认证)
    Lock,
    /// 标记已处理 (用于音量/亮度键等 — 在 filter 阶段弹 OSD,不需要 execute)
    OsdHandled,
}

impl LingxiState {
    /// 焦点切换 helper — 同时更新 keyboard focus, data device focus, primary selection focus
    /// 否则剪贴板复制粘贴不工作 (smithay 默认不自动调 set_data_device_focus)
    pub fn set_keyboard_focus_with_selection(
        &mut self,
        surface: Option<WlSurface>,
        serial: smithay::utils::Serial,
    ) {
        let surface = if self.locked { None } else { surface };
        if let Some(window) = surface.as_ref().and_then(|s| self.window_for_surface(s)) {
            if !self.is_visible(&window) {
                return;
            }
            self.workspaces[self.active_workspace].last_focus = Some(window);
        }
        // 拆借为借用: 顺序执行 keyboard.set_focus, set_data_device_focus, set_primary_focus
        // 用 DisplayHandle clone (cheap) 避免 self 同时被多借
        let dh = self.display_handle.clone();
        // Keyboard focus and XDG activation are separate protocol state. Keep
        // them synchronized so native clients can draw their active appearance.
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State as XdgState;
        for window in self
            .by_surface
            .values()
            .filter(|r| r.mapped)
            .map(|r| r.window.clone())
            .collect::<Vec<_>>()
        {
            if let Some(toplevel) = window.toplevel() {
                let active = surface.as_ref() == Some(toplevel.wl_surface());
                let changed = toplevel.with_pending_state(|pending| {
                    let before = pending.states.contains(XdgState::Activated);
                    if active {
                        pending.states.set(XdgState::Activated);
                    } else {
                        pending.states.unset(XdgState::Activated);
                    }
                    before != active
                });
                if changed {
                    toplevel.send_configure();
                }
            }
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            // 1. 通知 client 它的键盘 focus 变了
            keyboard.set_focus(self, surface.clone(), serial);
        }
        // 2. 通知 data_device (CLIPBOARD) focus — 跨应用复制粘贴必需
        //    Resource::client() 从 WlSurface 反查它所属的 Client
        let client = surface.as_ref().and_then(|s| s.client());
        smithay::wayland::selection::data_device::set_data_device_focus::<Self>(
            &dh,
            &self.seat,
            client.clone(),
        );
        // 3. 通知 primary_selection (鼠标中键粘贴)
        smithay::wayland::selection::primary_selection::set_primary_focus::<Self>(
            &dh, &self.seat, client,
        );
    }

    /// 处理来自后端的输入事件
    pub fn handle_input<B: InputBackend>(&mut self, event: InputEvent<B>) {
        // 任何输入都可能改变画面 (光标移动/焦点/动作) → 标记重绘
        self.needs_render = true;
        if self.locked {
            match event {
                InputEvent::Keyboard { event } => self.handle_keyboard::<B>(event),
                InputEvent::PointerButton { event } => {
                    // The pointer has no client focus while locked, but releases
                    // must still clear its internal pressed-button state.
                    if let Some(pointer) = self.seat.get_pointer() {
                        pointer.button(
                            self,
                            &ButtonEvent {
                                serial: SERIAL_COUNTER.next_serial(),
                                time: Event::time_msec(&event),
                                button: event.button_code(),
                                state: event.state(),
                            },
                        );
                        pointer.frame(self);
                    }
                }
                _ => {}
            }
            return;
        }
        match event {
            InputEvent::Keyboard { event } => self.handle_keyboard::<B>(event),
            InputEvent::PointerMotion { event } => self.handle_pointer_motion_relative::<B>(event),
            InputEvent::PointerMotionAbsolute { event } => {
                self.handle_pointer_motion_absolute::<B>(event)
            }
            InputEvent::PointerButton { event } => self.handle_pointer_button::<B>(event),
            InputEvent::PointerAxis { event } => self.handle_pointer_axis::<B>(event),
            _ => {}
        }
    }

    /// 处理键盘事件 — 优先拦截合成器快捷键
    fn handle_keyboard<B: InputBackend>(&mut self, event: B::KeyboardKeyEvent) {
        let serial = SERIAL_COUNTER.next_serial();
        let time = Event::time_msec(&event);
        let keycode = event.key_code();
        let press_state = event.state();

        if self.locked {
            if let Some(keyboard) = self.seat.get_keyboard() {
                // Both press and release update XKB; neither reaches an app.
                let (sym, _) = keyboard.input_intercept::<_, _>(
                    self,
                    keycode,
                    press_state,
                    |_state, _mods, keysym| keysym.modified_sym(),
                );
                if press_state == KeyState::Pressed && self.auth_pending.is_none() {
                    match sym.raw() {
                        0xff0d => self.submit_password(),
                        0xff08 => {
                            self.password_input.pop();
                        }
                        0xff1b => {
                            crate::auth::erase_password(&mut self.password_input);
                            self.password_error = None;
                        }
                        _ => {
                            if let Some(ch) = sym.key_char().filter(|ch| !ch.is_control()) {
                                if self.password_input.len() < 4096 {
                                    self.password_input.push(ch);
                                }
                                self.password_error = None;
                            }
                        }
                    }
                }
            }
            self.mark_dirty();
            return;
        }

        let keyboard = match self.seat.get_keyboard() {
            Some(kb) => kb,
            None => return,
        };

        // Pre-parse keybinds from config
        let parsed_binds = self.keybinds.clone();

        // 用 filter 闭包检测快捷键
        let action = keyboard.input(
            self,
            keycode,
            press_state,
            serial,
            time,
            |state, modifiers, keysym| {
                if press_state != KeyState::Pressed {
                    return FilterResult::Forward;
                }

                let sym = keysym.modified_sym();
                tracing::debug!(
                    "按键: keycode={:?}, sym=0x{:x}, logo={}, shift={}, ctrl={}, alt={}",
                    keycode,
                    sym.raw(),
                    modifiers.logo,
                    modifiers.shift,
                    modifiers.ctrl,
                    modifiers.alt
                );

                // 音量/亮度键: 拦截并调 swayosd-client 弹 OSD
                // XF86AudioLowerVolume = 0x1008ff11, AudioMute = 0x1008ff12, AudioRaise = 0x1008ff13
                // XF86MonBrightnessDown = 0x1008ff03, MonBrightnessUp = 0x1008ff02
                let raw = sym.raw();
                let osd_arg = match raw {
                    0x1008ff11 => Some("output-volume lower"),
                    0x1008ff13 => Some("output-volume raise"),
                    0x1008ff12 => Some("output-volume mute-toggle"),
                    0x1008ff03 => Some("brightness lower"),
                    0x1008ff02 => Some("brightness raise"),
                    _ => None,
                };
                if let Some(arg) = osd_arg {
                    // 调 swayosd-client 弹 OSD (不 forward 给 client,避免 Firefox 也响应)
                    state.spawn_command(&format!("swayosd-client {arg}"));
                    tracing::info!("OSD 触发: {}", arg);
                    return FilterResult::Intercept(Action::OsdHandled);
                }

                // i3 风格内置快捷键 (不依赖 keybind 配置)
                if modifiers.logo && modifiers.shift && !modifiers.ctrl && !modifiers.alt {
                    // Super+Shift+方向键: 移动浮动窗口 50px
                    let raw = sym.raw();
                    let (dx, dy) = match raw {
                        0xff51 => (-50.0, 0.0), // Left
                        0xff53 => (50.0, 0.0),  // Right
                        0xff52 => (0.0, -50.0), // Up
                        0xff54 => (0.0, 50.0),  // Down
                        _ => (0.0, 0.0),
                    };
                    if dx != 0.0 || dy != 0.0 {
                        return FilterResult::Intercept(Action::MoveFloating(dx, dy));
                    }
                }

                if let Some(action) = check_configurable_keybind(modifiers, &keysym, &parsed_binds)
                {
                    tracing::info!("匹配快捷键: {:?}", action);
                    FilterResult::Intercept(action)
                } else {
                    FilterResult::Forward
                }
            },
        );

        // 执行被拦截的动作 (此时 filter 闭包已结束，可以 mut borrow self)
        if let Some(action) = action {
            self.execute_action(action);
        }
    }

    /// 执行合成器动作
    fn execute_action(&mut self, action: Action) {
        match action {
            Action::Exec(cmd) => {
                tracing::info!("执行命令: {}", cmd);
                self.spawn_command(&cmd);
            }
            Action::CloseWindow => {
                tracing::info!("Super+Q: 关闭窗口");
                self.close_focused_window();
            }
            Action::Quit => {
                tracing::info!("Super+Shift+Q: 退出合成器");
                self.shutdown_requested = true;
                self.loop_signal.stop();
            }
            Action::FocusNext => self.cycle_focus(true),
            Action::FocusPrev => self.cycle_focus(false),
            Action::SwapNext => self.swap_focused(true),
            Action::SwapPrev => self.swap_focused(false),
            Action::ToggleFullscreen => {
                tracing::info!("Super+F: 全屏切换");
                self.toggle_fullscreen();
            }
            Action::ToggleFloating => {
                tracing::info!("Super+V: 浮动切换");
                self.toggle_floating();
            }
            Action::MoveFloating(dx, dy) => {
                self.move_floating_focused(dx, dy);
            }
            Action::ResizeRatio(delta) => {
                let layout = &mut self.workspaces[self.active_workspace].layout;
                layout.set_split_ratio(layout.split_ratio() + delta);
                self.relayout();
            }
            Action::Workspace(n) => {
                self.switch_workspace(n);
            }
            Action::MoveToWorkspace(n) => {
                self.move_to_workspace(n);
            }
            Action::Lock => {
                tracing::info!("🔒 Super+Esc: 进入锁屏");
                self.begin_internal_lock();
            }
            // OsdHandled: 音量/亮度键已在 filter 中处理 (调了 swayosd-client)
            // 这里不需要做任何事
            Action::OsdHandled => {}
        }
    }

    /// Spawn into this compositor's socket without mutating the parent environment.
    pub fn spawn_command(&mut self, cmd: &str) {
        if cmd.trim().is_empty() {
            return;
        }
        let Some(socket) = &self.wayland_socket else {
            tracing::warn!("child launch attempted before socket setup");
            return;
        };
        match std::process::Command::new("sh")
            .args(["-c", cmd])
            .env("WAYLAND_DISPLAY", socket)
            .env("GDK_BACKEND", "wayland")
            .env("QT_QPA_PLATFORM", "wayland")
            .env_remove("DISPLAY")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(child) => self.children.push(child),
            Err(error) => tracing::warn!("child launch failed: {error}"),
        }
    }

    pub fn clear_pointer_focus(&mut self) {
        if let Some(pointer) = self.seat.get_pointer() {
            let serial = SERIAL_COUNTER.next_serial();
            let time = self.start_time.elapsed().as_millis() as u32;
            pointer.unset_grab(self, serial, time);
            pointer.motion(
                self,
                None,
                &MotionEvent {
                    location: self.pointer_location,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
        }
    }

    /// 关闭当前焦点窗口
    fn close_focused_window(&self) {
        let keyboard = match self.seat.get_keyboard() {
            Some(kb) => kb,
            None => return,
        };

        if let Some(focus_surface) = keyboard.current_focus() {
            // 找到对应的 Window (O(1) 索引查找)
            let window = self.window_for_surface(&focus_surface);

            if let Some(window) = window {
                if let Some(toplevel) = window.toplevel() {
                    toplevel.send_close();
                }
            }
        }
    }

    /// 循环切换焦点
    fn cycle_focus(&mut self, forward: bool) {
        let windows: Vec<_> = self.workspaces[self.active_workspace]
            .windows
            .iter()
            .filter(|w| self.is_visible(w))
            .cloned()
            .collect();
        if windows.is_empty() {
            return;
        }

        let keyboard = match self.seat.get_keyboard() {
            Some(kb) => kb,
            None => return,
        };
        let focused = keyboard.current_focus();

        let current_idx = focused
            .as_ref()
            .and_then(|surface| {
                windows.iter().position(|w| {
                    w.toplevel()
                        .map(|t| *t.wl_surface() == *surface)
                        .unwrap_or(false)
                })
            })
            .unwrap_or(0);

        let next_idx = if forward {
            (current_idx + 1) % windows.len()
        } else {
            if current_idx == 0 {
                windows.len() - 1
            } else {
                current_idx - 1
            }
        };

        let target = &windows[next_idx];
        let serial = SERIAL_COUNTER.next_serial();
        if let Some(toplevel) = target.toplevel() {
            self.set_keyboard_focus_with_selection(Some(toplevel.wl_surface().clone()), serial);
            // 注意: 平铺模式不 raise，否则会打乱 space.elements() 顺序导致循环索引错乱
            self.needs_render = true;
            tracing::debug!("焦点: {} -> {}", current_idx, next_idx);
        }
    }

    /// 交换焦点窗口与相邻窗口
    ///
    /// 关键: 交换的是 workspaces[active] 底层列表顺序, 再重 map + relayout.
    /// 旧实现只 swap space 位置后 relayout, 而 relayout 按 space.elements() 插入序
    /// 重新分配几何, 立刻覆盖交换 → 视觉无效果.
    /// 交换焦点窗口与相邻 tiled 窗口.
    /// 架构 A: relayout 读 workspaces 顺序分配树几何, 故直接交换 workspaces 里两个窗口
    /// 的位置即可, 无需 batch2 的 unmap/remap 全部窗口.
    fn swap_focused(&mut self, forward: bool) {
        let active = self.active_workspace;
        let focused = match self.focused_window() {
            Some(w) => w,
            None => return,
        };

        // tiled 列表 (workspaces 顺序, 排除浮动) — 与布局树槽位对齐
        let tiled: Vec<_> = self.workspaces[active]
            .windows
            .iter()
            .filter(|w| self.is_tiled_window(w))
            .cloned()
            .collect();
        if tiled.len() < 2 {
            return;
        }

        let t = match tiled.iter().position(|w| w == &focused) {
            Some(i) => i,
            None => return,
        };
        let s = if forward {
            (t + 1) % tiled.len()
        } else if t == 0 {
            tiled.len() - 1
        } else {
            t - 1
        };

        // 在 workspaces 里交换这两个窗口的位置 (relayout 按此顺序分配树几何, 交换生效)
        let win_a = tiled[t].clone();
        let win_b = tiled[s].clone();
        let ia = self.workspaces[active]
            .windows
            .iter()
            .position(|w| w == &win_a)
            .unwrap();
        let ib = self.workspaces[active]
            .windows
            .iter()
            .position(|w| w == &win_b)
            .unwrap();
        if let (Some(a), Some(b)) = (self.window_id(&win_a), self.window_id(&win_b)) {
            self.workspaces[active].layout.swap_keys(&a, &b);
        }
        self.workspaces[active].windows.swap(ia, ib);

        self.relayout();
        tracing::info!("交换窗口: {} <-> {}", t, s);
    }

    /// 处理鼠标相对移动 (DRM/libinput 后端)
    fn handle_pointer_motion_relative<B: InputBackend>(&mut self, event: B::PointerMotionEvent) {
        let output_size = self
            .space
            .outputs()
            .next()
            .and_then(|o| self.space.output_geometry(o))
            .map(|geo| (geo.size.w as f64, geo.size.h as f64))
            .unwrap_or((3840.0, 2160.0));

        let delta = event.delta();
        let new_x = (self.pointer_location.x + delta.x).clamp(0.0, output_size.0 - 1.0);
        let new_y = (self.pointer_location.y + delta.y).clamp(0.0, output_size.1 - 1.0);
        let pos: Point<f64, Logical> = (new_x, new_y).into();

        let serial = SERIAL_COUNTER.next_serial();
        let time = Event::time_msec(&event);
        let surface_under = self.surface_under(pos);

        let pointer = match self.seat.get_pointer() {
            Some(ptr) => ptr,
            None => return,
        };

        self.pointer_location = pos;
        if self.drag_window.is_some() {
            self.update_drag();
            return;
        }
        pointer.motion(
            self,
            surface_under,
            &MotionEvent {
                location: pos,
                serial,
                time,
            },
        );
        pointer.frame(self);
        self.pointer_location = pos;
        if self.drag_window.is_some() {
            self.update_drag();
        }
    }

    /// 处理鼠标绝对移动 (winit 后端用绝对坐标)
    fn handle_pointer_motion_absolute<B: InputBackend>(
        &mut self,
        event: B::PointerMotionAbsoluteEvent,
    ) {
        let output = self.space.outputs().next().cloned();
        let output_geo = output
            .as_ref()
            .map(|o| self.space.output_geometry(o).unwrap_or_default())
            .unwrap_or_default();

        let pos: Point<f64, Logical> = (
            event.x_transformed(output_geo.size.w),
            event.y_transformed(output_geo.size.h),
        )
            .into();

        let serial = SERIAL_COUNTER.next_serial();
        let time = Event::time_msec(&event);
        let surface_under = self.surface_under(pos);

        let pointer = match self.seat.get_pointer() {
            Some(ptr) => ptr,
            None => return,
        };

        self.pointer_location = pos;
        if self.drag_window.is_some() {
            self.update_drag();
            return;
        }
        pointer.motion(
            self,
            surface_under,
            &MotionEvent {
                location: pos,
                serial,
                time,
            },
        );
        pointer.frame(self);
        self.pointer_location = pos;
        if self.drag_window.is_some() {
            self.update_drag();
        }
    }

    /// 处理鼠标按键
    fn handle_pointer_button<B: InputBackend>(&mut self, event: B::PointerButtonEvent) {
        const BTN_LEFT: u32 = 0x110;

        let serial = SERIAL_COUNTER.next_serial();
        let button = event.button_code();
        let button_state = event.state();

        if button == BTN_LEFT {
            if button_state == ButtonState::Pressed {
                let under = self.surface_under(self.pointer_location);
                let focus = under.as_ref().map(|(s, _)| s.clone());
                let accepts_keyboard = focus.as_ref().is_none_or(|surface| {
                    for output in self.space.outputs() {
                        let map = layer_map_for_output(output);
                        if map.layers().any(|layer| layer.wl_surface() == surface) {
                            use smithay::wayland::{
                                compositor::with_states,
                                shell::wlr_layer::{
                                    KeyboardInteractivity, LayerSurfaceCachedState,
                                },
                            };
                            return with_states(surface, |states| {
                                states
                                    .cached_state
                                    .get::<LayerSurfaceCachedState>()
                                    .current()
                                    .keyboard_interactivity
                                    != KeyboardInteractivity::None
                            });
                        }
                    }
                    true
                });
                if accepts_keyboard {
                    self.set_keyboard_focus_with_selection(focus, serial);
                }
                if let Some((surface, _)) = under {
                    let window = self
                        .visible_windows()
                        .into_iter()
                        .find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == &surface));
                    if let Some(window) = window.filter(|w| self.is_floating(w)) {
                        self.raise_window(&window);
                        if self
                            .seat
                            .get_keyboard()
                            .is_some_and(|k| k.modifier_state().logo)
                        {
                            self.start_drag(&window);
                            if self.drag_window.is_some() {
                                return;
                            }
                        }
                    }
                }
            } else {
                if self.drag_window.is_some() {
                    self.end_drag();
                    return;
                }
            }
        }

        let pointer = match self.seat.get_pointer() {
            Some(ptr) => ptr,
            None => return,
        };

        pointer.button(
            self,
            &ButtonEvent {
                serial,
                time: Event::time_msec(&event),
                button,
                state: button_state,
            },
        );
        pointer.frame(self);
    }

    /// 处理滚轮 / 触控板滚动
    ///
    /// 两类源要分别处理:
    /// - Finger/Continuous (触控板): 走连续 amount() → wl_pointer.axis
    /// - Wheel (鼠标滚轮): amount() 多半为 0, 必须走 amount_v120() → wl_pointer.axis_value120
    ///   否则 Firefox 等客户端收不到离散滚动信号, 滚轮无反应 (拖滚动条仍可用, 走按键事件).
    fn handle_pointer_axis<B: InputBackend>(&mut self, event: B::PointerAxisEvent) {
        let pointer = match self.seat.get_pointer() {
            Some(ptr) => ptr,
            None => return,
        };

        let source = event.source();
        let mut frame = AxisFrame::new(Event::time_msec(&event)).source(source);

        // 连续值 (触控板)
        if let Some(amount) = event.amount(Axis::Horizontal) {
            if amount.abs() > f64::EPSILON {
                frame = frame.value(Axis::Horizontal, amount);
            }
        }
        if let Some(amount) = event.amount(Axis::Vertical) {
            if amount.abs() > f64::EPSILON {
                frame = frame.value(Axis::Vertical, amount);
            }
        }

        // 离散 v120 (鼠标滚轮) — Firefox 依赖此事件滚动
        if let Some(v120) = event.amount_v120(Axis::Horizontal) {
            if v120 != 0.0 {
                frame = frame.v120(Axis::Horizontal, v120 as i32);
            }
        }
        if let Some(v120) = event.amount_v120(Axis::Vertical) {
            if v120 != 0.0 {
                frame = frame.v120(Axis::Vertical, v120 as i32);
            }
        }

        pointer.axis(self, frame);
        pointer.frame(self);
    }

    /// 找到坐标下的 WlSurface (checks layer surfaces first, then windows)
    fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.locked {
            return None;
        }
        // Check top/overlay layer surfaces first (they render above windows)
        if let Some(output) = self.space.outputs().next().cloned() {
            let layer_map = layer_map_for_output(&output);
            for layer in [Layer::Overlay, Layer::Top] {
                for layer_surface in layer_map.layers_on(layer) {
                    if let Some(geo) = layer_map.layer_geometry(layer_surface) {
                        let local = pos - geo.loc.to_f64();
                        if let Some((surface, surface_loc)) =
                            layer_surface.surface_under(local, WindowSurfaceType::ALL)
                        {
                            return Some((surface, (geo.loc + surface_loc).to_f64()));
                        }
                    }
                }
            }
        }

        // Windows follow the same top-to-bottom order as scene construction.
        for window in self.visible_windows() {
            let Some(window_loc) = self.space.element_location(&window) else {
                continue;
            };
            if let Some((surface, loc)) =
                window.surface_under(pos - window_loc.to_f64(), WindowSurfaceType::ALL)
            {
                return Some((surface, (window_loc + loc).to_f64()));
            }
        }

        // Finally check bottom/background layer surfaces
        if let Some(output) = self.space.outputs().next().cloned() {
            let layer_map = layer_map_for_output(&output);
            for layer in [Layer::Bottom, Layer::Background] {
                for layer_surface in layer_map.layers_on(layer) {
                    if let Some(geo) = layer_map.layer_geometry(layer_surface) {
                        let local = pos - geo.loc.to_f64();
                        if let Some((surface, surface_loc)) =
                            layer_surface.surface_under(local, WindowSurfaceType::ALL)
                        {
                            return Some((surface, (geo.loc + surface_loc).to_f64()));
                        }
                    }
                }
            }
        }

        None
    }
}

// ========== Configurable keybind matching ==========

fn check_configurable_keybind(
    modifiers: &ModifiersState,
    keysym: &KeysymHandle,
    parsed_binds: &[(ParsedKeyBind, String, Option<String>)],
) -> Option<Action> {
    // 用未修饰的 raw_syms 匹配: Shift+1 的 raw sym 仍是 '1' (0x31),
    // 能正确命中数字绑定. 旧实现用 modified_sym() 导致 Shift+1 变成 '!' (0x21),
    // Super+Shift+数字 (movetoworkspace) 全部失效.
    let syms = keysym.raw_syms();

    for (bind, action, arg) in parsed_binds {
        // Check modifiers match
        if bind.logo != modifiers.logo {
            continue;
        }
        if bind.shift != modifiers.shift {
            continue;
        }
        if bind.ctrl != modifiers.ctrl {
            continue;
        }
        if bind.alt != modifiers.alt {
            continue;
        }

        // Check keysym match (raw, 未修饰 — 字母无需大小写回退, 数字也能匹配)
        let bind_sym = bind.keysym;
        if !syms.iter().any(|s| s.raw() == bind_sym) {
            continue;
        }

        // Match! Convert action string to Action enum
        return match action.as_str() {
            "exec" => {
                let cmd = arg.as_deref().unwrap_or("").to_string();
                Some(Action::Exec(cmd))
            }
            "close" => Some(Action::CloseWindow),
            "quit" => Some(Action::Quit),
            "lock" => Some(Action::Lock),
            "fullscreen" => Some(Action::ToggleFullscreen),
            "floating" => Some(Action::ToggleFloating),
            "resize" => {
                let delta: f64 = arg.as_deref().unwrap_or("0.05").parse().unwrap_or(0.05);
                Some(Action::ResizeRatio(delta))
            }
            "focus" => {
                let dir = arg.as_deref().unwrap_or("next");
                match dir {
                    "next" => Some(Action::FocusNext),
                    "prev" => Some(Action::FocusPrev),
                    _ => Some(Action::FocusNext),
                }
            }
            "swap" => {
                let dir = arg.as_deref().unwrap_or("next");
                match dir {
                    "next" => Some(Action::SwapNext),
                    "prev" => Some(Action::SwapPrev),
                    _ => Some(Action::SwapNext),
                }
            }
            "workspace" => {
                let n: usize = arg.as_deref().unwrap_or("1").parse().unwrap_or(1);
                Some(Action::Workspace(n.saturating_sub(1))) // Convert 1-based to 0-based
            }
            "movetoworkspace" => {
                let n: usize = arg.as_deref().unwrap_or("1").parse().unwrap_or(1);
                Some(Action::MoveToWorkspace(n.saturating_sub(1))) // Convert 1-based to 0-based
            }
            _ => None,
        };
    }

    None
}
