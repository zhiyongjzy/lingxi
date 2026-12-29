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

pub mod controls;
pub mod serials;
pub(crate) mod session;
use crate::layout::Direction;
use controls::{Mode, Repeat};

#[derive(Debug, Clone)]
pub enum Action {
    Exec(String),
    Media(crate::media::Action),
    CloseWindow,
    Quit,
    Focus(Direction),
    Move(Direction),
    FocusNext,
    FocusPrev,
    SwapNext,
    SwapPrev,
    ToggleFullscreen,
    ToggleFloating,
    ToggleShowDesktop,
    ResizeMode,
    ResizeBy(f64, f64),
    Workspace(usize),
    MoveToWorkspace(usize),
    Lock,
    Help,
    PointerMove,
    PointerResize,
    EndMode,
    ConfirmQuit,
    HelpPage(i32),
    ReloadConfig,
    Noop,
    Screenshot(String),
    ConfirmScreenshot,
    AnnotateScreenshot,
}
impl Action {
    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        let no_arg = |a| if arg.is_none() { Some(a) } else { None };
        match name {
            "exec" => arg
                .filter(|s| !s.trim().is_empty())
                .map(|s| Self::Exec(s.into())),
            "close" => no_arg(Self::CloseWindow),
            "quit" => no_arg(Self::Quit),
            "lock" => no_arg(Self::Lock),
            "fullscreen" => no_arg(Self::ToggleFullscreen),
            "floating" => no_arg(Self::ToggleFloating),
            "show-desktop" => no_arg(Self::ToggleShowDesktop),
            "resize-mode" => no_arg(Self::ResizeMode),
            "help" => no_arg(Self::Help),
            "reload" => no_arg(Self::ReloadConfig),
            "volume" => match arg? {
                "up" => Some(Self::Media(crate::media::Action::VolumeUp)),
                "down" => Some(Self::Media(crate::media::Action::VolumeDown)),
                "mute-toggle" => Some(Self::Media(crate::media::Action::ToggleMute)),
                _ => None,
            },
            "microphone-mute" => no_arg(Self::Media(crate::media::Action::ToggleMicrophoneMute)),
            "brightness" => match arg? {
                "up" => Some(Self::Media(crate::media::Action::BrightnessUp)),
                "down" => Some(Self::Media(crate::media::Action::BrightnessDown)),
                _ => None,
            },
            "screenshot" => match arg.unwrap_or("region") {
                kind @ ("region" | "screen" | "window") => Some(Self::Screenshot(kind.into())),
                _ => None,
            },
            "pointer-move" => no_arg(Self::PointerMove),
            "pointer-resize" => no_arg(Self::PointerResize),
            "focus" => match arg? {
                "next" => Some(Self::FocusNext),
                "prev" => Some(Self::FocusPrev),
                dir => Direction::parse(dir).map(Self::Focus),
            },
            "mru" => match arg? {
                "next" => Some(Self::FocusNext),
                "prev" => Some(Self::FocusPrev),
                _ => None,
            },
            "move" | "swap" => match arg? {
                "next" => Some(Self::SwapNext),
                "prev" => Some(Self::SwapPrev),
                dir => Direction::parse(dir).map(Self::Move),
            },
            "workspace" | "movetoworkspace" => {
                let n = arg?.parse::<usize>().ok()?;
                if !(1..=5).contains(&n) {
                    return None;
                }
                Some(if name == "workspace" {
                    Self::Workspace(n - 1)
                } else {
                    Self::MoveToWorkspace(n - 1)
                })
            }
            _ => None,
        }
    }
    pub fn is_pointer(&self) -> bool {
        matches!(self, Self::PointerMove | Self::PointerResize)
    }
    pub fn repeats(&self) -> bool {
        if let Self::Media(action) = self {
            return action.repeats();
        }
        matches!(
            self,
            Self::Focus(_)
                | Self::FocusNext
                | Self::FocusPrev
                | Self::Move(_)
                | Self::SwapNext
                | Self::SwapPrev
                | Self::ResizeBy(..)
        )
    }
}

impl LingxiState {
    /// 焦点切换 helper — 同时更新 keyboard focus, data device focus, primary selection focus
    /// 否则剪贴板复制粘贴不工作 (smithay 默认不自动调 set_data_device_focus)
    pub fn set_keyboard_focus_with_selection(
        &mut self,
        surface: Option<WlSurface>,
        serial: smithay::utils::Serial,
    ) {
        let surface = if self.locked || self.primary_output().is_none() {
            None
        } else {
            surface
        };
        if let Some(window) = surface.as_ref().and_then(|s| self.surface_window(s)) {
            if !self.is_presented(&window) {
                return;
            }
            self.workspaces[self.active_workspace].last_focus = Some(window);
        }
        let id = surface
            .as_ref()
            .and_then(|s| self.surface_window(s))
            .and_then(|window| self.window_id(&window));
        if self
            .controls
            .gesture
            .as_ref()
            .is_some_and(|g| Some(g.window) != id)
        {
            self.cancel_pointer_gesture();
        }
        if matches!(self.controls.mode,Mode::Resize(target) if Some(target) != id) {
            self.end_input_mode();
        }
        if self
            .controls
            .switcher
            .as_ref()
            .is_some_and(|s| s.windows.get(s.index).copied() != id)
        {
            self.finish_switcher();
        }
        if self.controls.switcher.is_none() {
            if let Some(id) = id {
                self.touch_mru(id);
            }
        }
        if let Some(root) = self.popups.grab_root() {
            // The previous focused leaf may already have been destroyed. The
            // popup session retains its owner independently of that leaf.
            if surface
                .as_ref()
                .map(|surface| self.surface_root(surface))
                .as_ref()
                != Some(root)
            {
                self.dismiss_all_popups();
            }
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, surface.map(Into::into), serial);
            // Smithay 0.7 notifies focus_changed for Some, but not for None.
            let actual = keyboard.current_focus();
            self.sync_keyboard_focus(actual.map(Into::into));
        }
        self.refresh_input_method();
    }

    /// Called with delivered focus, including changes made inside Smithay grabs.
    /// This callback must never acquire keyboard/pointer locks.
    pub(crate) fn sync_keyboard_focus(&mut self, surface: Option<WlSurface>) {
        let owner = surface
            .as_ref()
            .and_then(|surface| self.surface_window(surface))
            .filter(|window| self.is_presented(window));
        if let Some(window) = &owner {
            let output = self.window_output_id(window);
            self.focused_output = output;
            let workspace = self.workspace_of(window).unwrap();
            self.workspaces[workspace].last_focus = Some(window.clone());
            self.workspaces[workspace].layout_mut(output).last_focus = Some(window.clone());
        } else if let Some(output) = surface
            .as_ref()
            .and_then(|surface| self.output_for_surface(surface))
            .and_then(|output| self.outputs.output_id(output))
        {
            self.focused_output = Some(output);
        }
        // Only synchronize dependent state here. Smithay invokes this callback
        // with the keyboard lock held, so input handles must not be reacquired.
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
                let active = owner.as_ref() == Some(&window);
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
        // 2. 通知 data_device (CLIPBOARD) focus — 跨应用复制粘贴必需
        //    Resource::client() 从 WlSurface 反查它所属的 Client
        let client = (!self.locked)
            .then(|| surface.as_ref().and_then(|s| s.client()))
            .flatten();
        smithay::wayland::selection::data_device::set_data_device_focus::<Self>(
            &dh,
            &self.seat,
            client.clone(),
        );
        // 3. 通知 primary_selection (鼠标中键粘贴)
        smithay::wayland::selection::primary_selection::set_primary_focus::<Self>(
            &dh, &self.seat, client,
        );
        self.set_text_input_focus(surface);
    }

    /// 处理来自后端的输入事件
    pub fn handle_input<B: InputBackend>(&mut self, event: InputEvent<B>) {
        if let InputEvent::PointerButton { event: ref button } = event {
            if button.state() == ButtonState::Pressed {
                self.controls.pointer_pressed.insert(button.button_code());
            } else {
                self.controls.pointer_pressed.remove(&button.button_code());
            }
        }
        if self.greeter.is_some() {
            self.needs_render = true;
            match event {
                InputEvent::Keyboard { event } => self.handle_keyboard::<B>(event),
                InputEvent::PointerMotion { event } => {
                    self.handle_pointer_motion_relative::<B>(event)
                }
                InputEvent::PointerMotionAbsolute { event } => {
                    self.handle_pointer_motion_absolute::<B>(event)
                }
                InputEvent::PointerButton { event } if event.button_code() == 0x110 => {
                    self.greeter_button(event.state() == ButtonState::Pressed)
                }
                _ => (),
            }
            return;
        }
        self.capture.serial = self.capture.serial.wrapping_add(1);
        if !self.locked {
            self.refresh_input_method();
        }
        // 任何输入都可能改变画面 (光标移动/焦点/动作) → 标记重绘
        self.needs_render = true;
        if let InputEvent::PointerButton { event: ref button } = event {
            if button.state() == ButtonState::Released
                && self.notification_button(button.button_code(), ButtonState::Released)
            {
                return;
            }
        }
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
        let fresh = if press_state == KeyState::Pressed {
            let fresh = self.controls.pressed.insert(keycode);
            if fresh {
                // A physical release may have been lost while the seat was paused.
                self.controls.consumed.remove(&keycode);
            }
            fresh
        } else {
            self.controls.pressed.remove(&keycode);
            false
        };

        if self.greeter.is_some() {
            if let Some(keyboard) = self.seat.get_keyboard() {
                let ((sym, mods, vt), _) = keyboard.input_intercept::<_, _>(
                    self,
                    keycode,
                    press_state,
                    |state, mods, keysym| {
                        (
                            keysym.modified_sym(),
                            *mods,
                            state.native_session.target(mods, &keysym),
                        )
                    },
                );
                if let Some(vt) = vt {
                    if fresh {
                        self.native_session.request(vt);
                    }
                } else if press_state == KeyState::Pressed && !mods.logo && !mods.alt {
                    self.greeter.as_mut().unwrap().key(
                        sym.raw(),
                        sym.key_char(),
                        mods.ctrl,
                        mods.shift,
                    );
                }
            }
            self.mark_dirty();
            return;
        }
        if self.locked {
            if press_state == KeyState::Released
                && self
                    .controls
                    .repeat
                    .as_ref()
                    .is_some_and(|repeat| repeat.key == keycode)
            {
                self.controls.repeat = None;
            }
            if press_state == KeyState::Pressed {
                self.controls.consumed.insert(keycode);
            } else {
                self.controls.consumed.remove(&keycode);
            }
            if let Some(keyboard) = self.seat.get_keyboard() {
                // Both press and release update XKB; neither reaches an app.
                let ((sym, mods, vt, media), _) = keyboard.input_intercept::<_, _>(
                    self,
                    keycode,
                    press_state,
                    |state, mods, keysym| {
                        (
                            keysym.modified_sym(),
                            *mods,
                            state.native_session.target(mods, &keysym),
                            check_configurable_keybind(mods, &keysym, &state.keybinds).filter(
                                |action| matches!(action, Action::Media(_)) && state.media_active(),
                            ),
                        )
                    },
                );
                self.refresh_native_lock_keyboard();
                if let Some(vt) = vt {
                    if fresh {
                        self.native_session.request(vt);
                    }
                } else if let Some(action) = media {
                    if fresh {
                        self.start_shortcut_repeat(keycode, &action, &mods);
                        self.execute_action(action);
                    }
                } else if press_state == KeyState::Pressed && !mods.logo && !mods.alt {
                    match sym.raw() {
                        0xff1b => self.cancel_native_authentication(),
                        0x75 if mods.ctrl => self.cancel_native_authentication(),
                        _ if self.native_lock.busy() => (),
                        0xff0d => self.submit_password(),
                        0xff08 => {
                            if mods.ctrl {
                                self.native_lock.password.clear();
                            } else {
                                self.native_lock.password.pop();
                            }
                            self.native_lock.error = None;
                        }
                        _ if !mods.ctrl => {
                            if let Some(ch) = sym.key_char().filter(|ch| !ch.is_control()) {
                                self.native_lock.password.push(ch);
                                self.native_lock.error = None;
                            }
                        }
                        _ => (),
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

        let parsed_binds = self.keybinds.clone();
        // Update XKB first, then suspend IM before forwarding the Super chord.
        // The input method must not interpret its Shift as a language toggle.
        let (result, mods_changed) =
            keyboard.input_intercept(self, keycode, press_state, |state, mods, keysym| {
                state.controls.observe_super_shortcut(mods);
                if press_state == KeyState::Released {
                    if state
                        .controls
                        .repeat
                        .as_ref()
                        .is_some_and(|r| r.key == keycode)
                    {
                        state.controls.repeat = None;
                    }
                    return if state.controls.consumed.remove(&keycode) {
                        FilterResult::Intercept(Action::Noop)
                    } else {
                        FilterResult::Forward
                    };
                }
                // Do not forward repeats of a consumed press or repeat destructive actions.
                if !fresh && state.controls.consumed.contains(&keycode) {
                    return FilterResult::Intercept(Action::Noop);
                }
                // Native session controls take precedence over modes and client grabs.
                // Only queue here: libseat is called after the keyboard lock is released.
                if fresh && let Some(vt) = state.native_session.target(mods, &keysym) {
                    state.controls.consumed.insert(keycode);
                    state.controls.repeat = None;
                    state.native_session.request(vt);
                    return FilterResult::Intercept(Action::Noop);
                }
                let configured = check_configurable_keybind(mods, &keysym, &parsed_binds)
                    .filter(|action| !matches!(action, Action::Media(_)) || state.media_active());
                // Built-in media controls survive a menu, help/resize mode and
                // screenshot selection without changing their ownership.
                let action = if matches!(configured, Some(Action::Media(_))) {
                    configured
                } else {
                    state.modal_key(mods, &keysym).or(configured)
                };
                if let Some(action) = action {
                    state.controls.consumed.insert(keycode);
                    if fresh {
                        state.start_shortcut_repeat(keycode, &action, mods);
                    }
                    FilterResult::Intercept(if fresh { action } else { Action::Noop })
                } else {
                    FilterResult::Forward
                }
            });
        self.refresh_input_method();
        match result {
            FilterResult::Intercept(action) => self.execute_action(action),
            FilterResult::Forward => {
                keyboard.input_forward(self, keycode, press_state, serial, time, mods_changed)
            }
        }
        if self.controls.switcher.is_some() && !keyboard.modifier_state().alt {
            self.finish_switcher();
        }
        if self
            .controls
            .repeat
            .as_ref()
            .is_some_and(|r| !modifiers_match(&r.modifiers, &keyboard.modifier_state()))
        {
            self.controls.repeat = None;
        }
    }

    fn start_shortcut_repeat(
        &mut self,
        key: smithay::input::keyboard::Keycode,
        action: &Action,
        mods: &ModifiersState,
    ) {
        if action.repeats() {
            self.controls.repeat = Some(Repeat {
                key,
                action: action.clone(),
                modifiers: ParsedKeyBind {
                    logo: mods.logo,
                    shift: mods.shift,
                    ctrl: mods.ctrl,
                    alt: mods.alt,
                    keysym: 0,
                },
                next: std::time::Instant::now()
                    + std::time::Duration::from_millis(self.config.input.repeat_delay_ms),
            });
        }
    }

    fn modal_key(&self, mods: &ModifiersState, keysym: &KeysymHandle) -> Option<Action> {
        let sym = keysym.raw_syms().first()?.raw();
        if self.controls.mode == Mode::Capture
            && matches!(
                check_configurable_keybind(mods, keysym, &self.keybinds),
                Some(Action::Lock)
            )
        {
            return Some(Action::Lock);
        }
        // Modified shortcuts remain available in resize mode; Help/Quit own input.
        match self.controls.mode {
            Mode::Normal => {
                if self.controls.gesture.is_some() && sym == 0xff1b {
                    Some(Action::EndMode)
                } else {
                    None
                }
            }
            Mode::Resize(_) => {
                if mods.logo || mods.ctrl || mods.alt {
                    return None;
                }
                if matches!(sym, 0xff0d | 0xff1b) {
                    return Some(Action::EndMode);
                }
                let step =
                    self.config.input.resize_step as f64 * if mods.shift { 5.0 } else { 1.0 };
                let delta = match sym {
                    0x68 | 0xff51 => (-step, 0.0),
                    0x6c | 0xff53 => (step, 0.0),
                    0x6b | 0xff52 => (0.0, -step),
                    0x6a | 0xff54 => (0.0, step),
                    _ => (0.0, 0.0),
                };
                Some(if delta == (0.0, 0.0) {
                    Action::Noop
                } else {
                    Action::ResizeBy(delta.0, delta.1)
                })
            }
            Mode::Quit => Some(
                if !mods.logo && !mods.alt && !mods.ctrl && !mods.shift && sym == 0xff0d {
                    Action::ConfirmQuit
                } else if sym == 0xff1b {
                    Action::EndMode
                } else {
                    Action::Noop
                },
            ),
            Mode::Help(_) => Some(match sym {
                0xff1b | 0xff0d | 0xffbe => Action::EndMode,
                0xff53 | 0xff54 | 0xff56 => Action::HelpPage(1),
                0xff51 | 0xff52 | 0xff55 => Action::HelpPage(-1),
                _ => Action::Noop,
            }),
            Mode::Capture => Some(match sym {
                0xff1b => Action::EndMode,
                0xff0d => Action::ConfirmScreenshot,
                0x63 if mods.ctrl && !mods.logo && !mods.alt && !mods.shift => {
                    Action::ConfirmScreenshot
                }
                0x65 if !mods.ctrl && !mods.logo && !mods.alt && !mods.shift => {
                    Action::AnnotateScreenshot
                }
                _ => Action::Noop,
            }),
        }
    }

    pub(crate) fn execute_action(&mut self, action: Action) {
        self.control_command(crate::control::Command::Action(action));
    }
    pub(crate) fn apply_action(&mut self, action: Action) {
        if let Action::Media(action) = action {
            let _ = self.request_media(action);
            return;
        }
        if self.locked {
            return;
        }
        if !matches!(action, Action::Noop) {
            self.dismiss_all_popups();
        }
        if !matches!(action, Action::FocusNext | Action::FocusPrev | Action::Noop) {
            self.finish_switcher();
        }
        match action {
            Action::Exec(cmd) => self.spawn_command(&cmd),
            Action::Screenshot(kind) => {
                if let Err(error) = self.request_screenshot(&kind, None, true, false) {
                    self.show_notice(&error);
                }
            }
            Action::ConfirmScreenshot => self.confirm_screenshot(),
            Action::AnnotateScreenshot => self.annotate_screenshot(),
            Action::CloseWindow => self.close_focused_window(),
            Action::Quit => {
                self.cancel_pointer_gesture();
                self.finish_switcher();
                self.end_input_mode();
                self.invalidate_activation();
                self.controls.mode = Mode::Quit;
                self.clear_pointer_focus();
            }
            Action::ConfirmQuit => {
                if self.controls.mode == Mode::Quit {
                    self.shutdown_requested = true;
                    self.loop_signal.stop();
                }
            }
            Action::EndMode => {
                self.cancel_pointer_gesture();
                self.end_input_mode();
            }
            Action::Focus(dir) => self.focus_direction(dir),
            Action::Move(dir) => self.move_direction(dir),
            Action::FocusNext => self.cycle_mru(true),
            Action::FocusPrev => self.cycle_mru(false),
            Action::ToggleShowDesktop => self.toggle_show_desktop(),
            Action::SwapNext => self.swap_focused(true),
            Action::SwapPrev => self.swap_focused(false),
            Action::ToggleFullscreen => {
                self.cancel_pointer_gesture();
                self.finish_switcher();
                self.end_input_mode();
                self.toggle_fullscreen();
            }
            Action::ToggleFloating => {
                self.cancel_pointer_gesture();
                self.finish_switcher();
                self.end_input_mode();
                self.toggle_floating();
            }
            Action::ResizeMode => {
                if let Some(id) = self.focused_window().and_then(|w| self.window_id(&w)) {
                    if self.visible_fullscreen().is_none() {
                        self.cancel_pointer_gesture();
                        self.finish_switcher();
                        self.end_input_mode();
                        self.controls.mode = Mode::Resize(id);
                        self.controls.resize_status.clear();
                    }
                }
            }
            Action::ResizeBy(dw, dh) => self.resize_focused(dw, dh),
            Action::Workspace(n) => {
                self.end_input_mode();
                self.switch_workspace(n);
            }
            Action::MoveToWorkspace(n) => {
                self.end_input_mode();
                self.move_to_workspace(n);
            }
            Action::Lock => {
                self.cancel_pointer_gesture();
                self.finish_switcher();
                self.end_input_mode();
                if let Err(error) = self.request_lock() {
                    self.show_notice(&error);
                }
            }
            Action::Help => {
                self.cancel_pointer_gesture();
                self.finish_switcher();
                self.end_input_mode();
                self.invalidate_activation();
                self.controls.mode = Mode::Help(0);
                self.clear_pointer_focus();
            }
            Action::HelpPage(delta) => {
                if let Mode::Help(page) = self.controls.mode {
                    let last = self.config.binds.len().saturating_sub(1) / 12;
                    self.controls.mode =
                        Mode::Help((page as i32 + delta).clamp(0, last as i32) as usize);
                }
            }
            Action::ReloadConfig => {
                if let Some(trigger) = &self.control.trigger {
                    trigger.notify();
                } else {
                    self.show_notice("Runtime configuration is not registered");
                }
            }
            Action::PointerMove | Action::PointerResize | Action::Noop => {}
            Action::Media(_) => unreachable!("media actions are handled before window policy"),
        }
        self.refresh_input_method();
        self.mark_dirty();
    }

    /// Spawn into this compositor's socket without mutating the parent environment.
    pub fn spawn_command(&mut self, cmd: &str) {
        if self.greeter.is_some() {
            return;
        }
        if cmd.trim().is_empty() {
            return;
        }
        self.leave_show_desktop();
        let Some(socket) = &self.wayland_socket else {
            tracing::warn!("child launch attempted before socket setup");
            return;
        };
        let mut command = std::process::Command::new("sh");
        command
            .args(["-c", cmd])
            .env("WAYLAND_DISPLAY", socket)
            .env("XDG_CURRENT_DESKTOP", "Lingxi")
            .env("XDG_SESSION_TYPE", "wayland")
            .env_remove("WAYLAND_SOCKET")
            .env("GDK_BACKEND", "wayland")
            .env("QT_QPA_PLATFORM", "wayland")
            .env_remove("DISPLAY")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(socket) = &self.control.socket {
            command.env("LINGXI_SOCKET", socket);
        } else {
            command.env_remove("LINGXI_SOCKET");
        }
        if let Some(token) = self.launch_activation_token() {
            command.env("XDG_ACTIVATION_TOKEN", token);
        } else {
            command.env_remove("XDG_ACTIVATION_TOKEN");
        }
        if !self.config.input_method.trusted_executables.is_empty() {
            command
                .env("GTK_IM_MODULE", "wayland")
                .env_remove("QT_IM_MODULE")
                .env_remove("XMODIFIERS");
        }
        match command.spawn() {
            Ok(child) => self.children.push(child),
            Err(error) => tracing::warn!("child launch failed: {error}"),
        }
    }

    pub fn clear_pointer_focus(&mut self) {
        self.pointer_projection = None;
        if let Some(pointer) = self.seat.get_pointer() {
            let serial = SERIAL_COUNTER.next_serial();
            let time = self.start_time.elapsed().as_millis() as u32;
            let held: Vec<_> = self
                .controls
                .pointer_pressed
                .iter()
                .filter(|button| !self.controls.consumed_buttons.contains(button))
                .copied()
                .collect();
            for button in held {
                pointer.button(
                    self,
                    &ButtonEvent {
                        serial,
                        time,
                        button,
                        state: ButtonState::Released,
                    },
                );
                self.controls.consumed_buttons.insert(button);
            }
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

    pub(crate) fn refresh_pointer_focus(&mut self) {
        self.update_pointer_focus(true);
    }
    pub(crate) fn update_pointer_focus(&mut self, force: bool) {
        if self.locked
            || self.input_paused
            || self.primary_output().is_none()
            || self.controls.gesture.is_some()
            || matches!(self.controls.mode, Mode::Help(_) | Mode::Quit)
        {
            return;
        }
        let target = if self.notification_owns_pointer() {
            None
        } else {
            self.surface_under(self.pointer_location)
        };
        if !force && target == self.pointer_projection {
            return;
        }
        self.route_pointer_motion(
            self.pointer_location,
            SERIAL_COUNTER.next_serial(),
            self.start_time.elapsed().as_millis() as u32,
        );
    }
    fn route_pointer_motion(
        &mut self,
        pos: Point<f64, Logical>,
        serial: smithay::utils::Serial,
        time: u32,
    ) {
        self.pointer_location = pos;
        if self.greeter.is_some() {
            return;
        }
        self.refresh_notifications();
        if self.controls.mode == Mode::Capture {
            self.capture_pointer(None);
            return;
        }
        if let smithay::input::pointer::CursorImageStatus::Surface(surface) =
            self.cursor.requested().clone()
        {
            self.update_surface_preferences(&surface);
        }
        if self.input_paused || self.primary_output().is_none() {
            return;
        }
        if self.controls.gesture.is_some() {
            self.update_pointer_gesture();
            return;
        }
        if matches!(self.controls.mode, Mode::Quit | Mode::Help(_)) {
            return;
        }
        if self.drag_window.is_some() {
            self.update_drag();
            return;
        }
        let target = if self.notification_owns_pointer() {
            None
        } else {
            self.surface_under(pos)
        };
        self.pointer_projection = target.clone();
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.motion(
                self,
                target,
                &MotionEvent {
                    location: pos,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
        }
    }
    pub(crate) fn resume_input(&mut self) {
        self.input_paused = false;
        self.input_serials.clear();
        self.refresh_input_method();
        self.refresh_pointer_focus();
        self.mark_dirty();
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

    /// 交换焦点窗口与相邻窗口
    ///
    /// Swap persistent layout slots on the selected output, preserving each split.
    fn swap_focused(&mut self, forward: bool) {
        let active = self.active_workspace;
        let focused = match self.focused_window() {
            Some(w) => w,
            None => return,
        };

        // Workspace order chooses the legacy next/previous target on this output.
        let output = self.window_output_id(&focused);
        let tiled: Vec<_> = self.workspaces[active]
            .windows
            .iter()
            .filter(|w| self.is_tiled_window(w) && self.window_output_id(w) == output)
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

        // Swap tree identities first; list order is only focus/legacy traversal order.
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
            self.workspaces[active]
                .layout_mut(output)
                .layout
                .swap_keys(&a, &b);
        }
        self.workspaces[active].windows.swap(ia, ib);

        self.relayout();
        tracing::info!("交换窗口: {} <-> {}", t, s);
    }

    /// 处理鼠标相对移动 (DRM/libinput 后端)
    fn handle_pointer_motion_relative<B: InputBackend>(&mut self, event: B::PointerMotionEvent) {
        let delta = event.delta();
        let Some(pos) = self.project_pointer(self.pointer_location + delta) else {
            return;
        };

        self.route_pointer_motion(pos, SERIAL_COUNTER.next_serial(), Event::time_msec(&event));
    }

    /// 处理鼠标绝对移动 (winit 后端用绝对坐标)
    fn handle_pointer_motion_absolute<B: InputBackend>(
        &mut self,
        event: B::PointerMotionAbsoluteEvent,
    ) {
        let Some(output_geo) = self
            .primary_output()
            .and_then(|o| self.space.output_geometry(o))
        else {
            return;
        };

        let pos: Point<f64, Logical> = (
            event.x_transformed(output_geo.size.w) + f64::from(output_geo.loc.x),
            event.y_transformed(output_geo.size.h) + f64::from(output_geo.loc.y),
        )
            .into();
        let Some(pos) = self.project_pointer(pos) else {
            return;
        };
        self.route_pointer_motion(pos, SERIAL_COUNTER.next_serial(), Event::time_msec(&event));
    }

    /// 处理鼠标按键
    fn handle_pointer_button<B: InputBackend>(&mut self, event: B::PointerButtonEvent) {
        const BTN_LEFT: u32 = 0x110;

        let serial = SERIAL_COUNTER.next_serial();
        let button = event.button_code();
        let button_state = event.state();
        if self.controls.mode == Mode::Capture {
            if button == BTN_LEFT {
                self.capture_pointer(Some(button_state == ButtonState::Pressed));
            }
            if button == 0x111 && button_state == ButtonState::Pressed {
                self.end_input_mode();
                self.mark_dirty();
            }
            if button_state == ButtonState::Pressed {
                self.controls.consumed_buttons.insert(button);
            } else {
                self.controls.consumed_buttons.remove(&button);
            }
            return;
        }
        self.update_pointer_focus(false);

        if self.notification_button(button, button_state) {
            return;
        }

        if button_state == ButtonState::Released
            && self
                .controls
                .gesture
                .as_ref()
                .is_some_and(|g| g.client_initiated && g.button == button)
        {
            self.release_client_gesture_button(button);
            self.finish_pointer_gesture();
            return;
        }
        if self.controls.consumed_buttons.contains(&button) {
            if button_state == ButtonState::Released {
                self.controls.consumed_buttons.remove(&button);
                if self
                    .controls
                    .gesture
                    .as_ref()
                    .is_some_and(|g| g.button == button)
                {
                    self.finish_pointer_gesture();
                }
            }
            return;
        }
        if button_state == ButtonState::Pressed {
            if self.popup_outside_click() {
                self.controls.consumed_buttons.insert(button);
                return;
            }
            self.finish_switcher();
            if matches!(self.controls.mode, Mode::Quit | Mode::Help(_)) {
                self.controls.consumed_buttons.insert(button);
                self.end_input_mode(); // A click safely dismisses overlays; Enter confirms quit.
                return;
            }
            if self.controls.gesture.is_some() {
                self.controls.consumed_buttons.insert(button);
                return;
            }
            self.end_input_mode();
            if let Some(keyboard) = self.seat.get_keyboard() {
                let mods = keyboard.modifier_state();
                let action = self
                    .keybinds
                    .iter()
                    .find(|(bind, _)| {
                        bind.keysym == (0x20000000 | button) && modifiers_match(bind, &mods)
                    })
                    .map(|(_, a)| a.clone());
                if let Some(action) = action {
                    self.controls.consumed_buttons.insert(button);
                    self.start_pointer_gesture(action, button, serial);
                    return;
                }
            }
        }
        if button == BTN_LEFT {
            if button_state == ButtonState::Pressed {
                if let Some(output) = self.output_id_under(self.pointer_location) {
                    self.focused_output = Some(output);
                }
                let under = self.surface_under(self.pointer_location);
                // Pointer focus is the hit leaf, but an ordinary click selects
                // its owning window. Entering an ungrabbed menu with the keyboard
                // can make a toolkit dismiss it before processing the button.
                // Explicit PopupKeyboardGrab continues to choose its own focus.
                let focus = under.as_ref().map(|(s, _)| self.surface_root(s));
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
                        .find(|w| self.surface_window(&surface).as_ref() == Some(w));
                    if let Some(window) = window.filter(|w| self.is_floating(w)) {
                        self.raise_window(&window);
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

        self.input_serials.record(serial, pointer.current_focus());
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
        if self.notification_owns_pointer() {
            return;
        }
        if self.controls.gesture.is_some()
            || matches!(self.controls.mode, Mode::Quit | Mode::Help(_))
        {
            return;
        }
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
    pub(crate) fn surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.locked {
            return None;
        }
        for top in [true, false] {
            if !top {
                for window in self.presented_windows() {
                    let Some(origin) = self.window_surface_origin(&window) else {
                        continue;
                    };
                    if let Some((surface, location)) =
                        window.surface_under(pos - origin.to_f64(), WindowSurfaceType::ALL)
                    {
                        return Some((surface, (origin + location).to_f64()));
                    }
                }
            }
            for output in self.space.output_under(pos) {
                let map = layer_map_for_output(output);
                let layers = if top {
                    [Layer::Overlay, Layer::Top]
                } else {
                    [Layer::Bottom, Layer::Background]
                };
                for layer in layers {
                    for surface in map.layers_on(layer) {
                        if let Some(geometry) = map.layer_geometry(surface) {
                            let origin = output.current_location() + geometry.loc;
                            if let Some((target, location)) =
                                surface.surface_under(pos - origin.to_f64(), WindowSurfaceType::ALL)
                            {
                                return Some((target, (origin + location).to_f64()));
                            }
                        }
                    }
                }
            }
        }
        None
    }
}

// ========== Configurable keybind matching ==========

fn modifiers_match(bind: &ParsedKeyBind, mods: &ModifiersState) -> bool {
    bind.logo == mods.logo
        && bind.shift == mods.shift
        && bind.ctrl == mods.ctrl
        && bind.alt == mods.alt
}
fn check_configurable_keybind(
    modifiers: &ModifiersState,
    keysym: &KeysymHandle,
    parsed_binds: &[(ParsedKeyBind, Action)],
) -> Option<Action> {
    parsed_binds
        .iter()
        .find(|(bind, _)| {
            modifiers_match(bind, modifiers)
                && keysym.raw_syms().iter().any(|s| s.raw() == bind.keysym)
        })
        .map(|(_, action)| action.clone())
}
