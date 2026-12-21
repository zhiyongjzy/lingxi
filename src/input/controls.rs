//! Shortcut state belongs to the compositor, independently of client grabs.
use super::Action;
use crate::{
    compositor::WindowId,
    layout::{LayoutTree, WindowGeometry},
};
use smithay::input::keyboard::Keycode;
use std::{collections::HashSet, time::Instant};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Normal,
    Resize(WindowId),
    Quit,
    Help(usize),
    Capture,
}
#[derive(Clone)]
pub struct Repeat {
    pub key: Keycode,
    pub action: Action,
    pub modifiers: crate::config::ParsedKeyBind,
    pub next: Instant,
}
pub struct Switcher {
    pub windows: Vec<WindowId>,
    pub index: usize,
}
pub enum GestureKind {
    Move,
    Resize,
}
pub struct Gesture {
    pub window: WindowId,
    pub button: u32,
    pub kind: GestureKind,
    pub start: (f64, f64),
    pub last: (f64, f64),
    pub original: WindowGeometry,
    pub edges: (f64, f64),
    pub layout: Option<LayoutTree<WindowId>>,
    pub client_initiated: bool,
}
#[derive(Default)]
pub struct Controls {
    pub mode: Mode,
    pub pressed: HashSet<Keycode>,
    pub pointer_pressed: HashSet<u32>,
    /// Consumed presses awaiting physical release, including across a seat pause.
    pub consumed: HashSet<Keycode>,
    pub consumed_buttons: HashSet<u32>,
    pub repeat: Option<Repeat>,
    pub mru: Vec<WindowId>,
    pub switcher: Option<Switcher>,
    pub gesture: Option<Gesture>,
    pub notice: Option<(String, Instant)>,
    pub resize_status: String,
    pub ime_suspended_for_super: bool,
}

impl Controls {
    pub(crate) fn observe_super_shortcut(
        &mut self,
        mods: &smithay::input::keyboard::ModifiersState,
    ) {
        self.ime_suspended_for_super =
            mods.logo || (self.ime_suspended_for_super && (mods.shift || mods.ctrl || mods.alt));
    }
}

use crate::{
    compositor::LingxiState,
    layout::{Direction, directional_neighbor},
};
use smithay::{desktop::Window, utils::SERIAL_COUNTER};
impl LingxiState {
    pub(crate) fn window_by_id(&self, id: WindowId) -> Option<Window> {
        self.by_surface
            .values()
            .find(|r| r.id == id && r.mapped)
            .map(|r| r.window.clone())
    }
    pub(crate) fn touch_mru(&mut self, id: WindowId) {
        self.controls.mru.retain(|k| *k != id);
        self.controls.mru.insert(0, id);
    }
    pub(crate) fn end_input_mode(&mut self) {
        self.capture.cancel_selection(&mut self.clipboard);
        let changed = self.controls.mode != Mode::Normal || !self.controls.resize_status.is_empty();
        self.controls.mode = Mode::Normal;
        self.restore_capture_focus();
        self.controls.repeat = None;
        self.controls.resize_status.clear();
        if changed {
            self.refresh_pointer_focus();
            self.mark_dirty();
        }
    }
    pub(crate) fn show_notice(&mut self, text: &str) {
        self.controls.notice = Some((
            text.into(),
            Instant::now() + std::time::Duration::from_secs(5),
        ));
        self.mark_dirty();
    }
    pub(crate) fn input_tick(&mut self) {
        let mapped = self
            .by_surface
            .values()
            .filter(|r| r.mapped)
            .map(|r| r.id)
            .collect::<HashSet<_>>();
        self.controls.mru.retain(|id| mapped.contains(id));
        if let Mode::Resize(id) = self.controls.mode {
            if self.locked
                || self.focused_window().and_then(|w| self.window_id(&w)) != Some(id)
                || self.visible_fullscreen().is_some()
            {
                self.end_input_mode();
            }
        }
        if self.locked {
            if self.controls.mode != Mode::Normal
                || !self.controls.resize_status.is_empty()
                || self.capture.selection.is_some()
            {
                self.end_input_mode();
            }
            if self
                .controls
                .repeat
                .as_ref()
                .is_some_and(|repeat| !matches!(repeat.action, Action::Media(_)))
            {
                self.controls.repeat = None;
            }
            self.controls.switcher = None;
            self.controls.gesture = None;
        }
        if self.controls.gesture.as_ref().is_some_and(|g| {
            self.window_by_id(g.window)
                .is_none_or(|w| !self.is_visible(&w))
        }) {
            self.controls.gesture = None;
            self.end_drag();
        }
        if self.controls.switcher.as_ref().is_some_and(|s| {
            s.windows
                .iter()
                .any(|id| self.window_by_id(*id).is_none_or(|w| !self.is_visible(&w)))
        }) {
            self.finish_switcher();
        }
        let now = Instant::now();
        if self
            .controls
            .notice
            .as_ref()
            .is_some_and(|(_, until)| now >= *until)
        {
            self.controls.notice = None;
            self.mark_dirty();
        }
        if let Some(repeat) = self.controls.repeat.clone() {
            let valid = !self.input_paused
                && (!self.locked || matches!(repeat.action, Action::Media(_)))
                && (!matches!(repeat.action, Action::Media(_)) || self.media_active())
                && self.controls.pressed.contains(&repeat.key)
                && self.seat.get_keyboard().is_some_and(|k| {
                    super::modifiers_match(&repeat.modifiers, &k.modifier_state())
                });
            if !valid {
                self.controls.repeat = None;
            } else if now >= repeat.next {
                // One step per frame: do not catch up with a burst after a stalled frame.
                if let Some(r) = &mut self.controls.repeat {
                    r.next = now
                        + std::time::Duration::from_secs_f64(
                            1.0 / self.config.input.repeat_rate as f64,
                        );
                }
                self.execute_action(repeat.action);
            }
        }
    }
    /// Called on seat pause. Releases still update XKB without reaching a client.
    pub(crate) fn suspend_shortcuts(&mut self) {
        self.input_paused = true;
        if let Some(greeter) = &mut self.greeter {
            greeter.cancel();
        }
        self.cancel_media();
        self.notifications
            .retired_buttons
            .extend(self.notifications.pressed.keys().copied());
        self.notifications.pressed.clear();
        self.notifications.store.set_hovered(None, Instant::now());
        self.notifications.hover = None;
        self.native_session.cancel_request();
        self.cancel_native_authentication();
        self.invalidate_activation();
        self.dismiss_all_popups();
        self.input_serials.clear();
        self.cancel_pointer_gesture();
        self.finish_switcher();
        self.end_input_mode();
        let pressed = self.controls.pressed.drain().collect::<Vec<_>>();
        if let Some(kb) = self.seat.get_keyboard() {
            for key in pressed {
                let intercepted = self.locked || self.controls.consumed.contains(&key);
                kb.input(
                    self,
                    key,
                    smithay::backend::input::KeyState::Released,
                    SERIAL_COUNTER.next_serial(),
                    self.start_time.elapsed().as_millis() as u32,
                    |_, _, _| {
                        if intercepted {
                            smithay::input::keyboard::FilterResult::Intercept(())
                        } else {
                            smithay::input::keyboard::FilterResult::Forward
                        }
                    },
                );
            }
        }
        // Synthetic releases reset XKB and client keys; keep consumed presses so
        // a late physical release cannot reach a client that never saw its press.
        // handle_keyboard clears stale entries when a fresh press arrives instead.
        self.controls.consumed_buttons.clear();
        self.clear_pointer_focus();
    }
    fn spatial_items(&self, tiled_only: bool) -> Vec<(WindowId, WindowGeometry)> {
        self.visible_windows()
            .into_iter()
            .filter(|window| !tiled_only || self.is_tiled_window(window))
            .filter_map(|window| {
                let id = self.window_id(&window)?;
                let fullscreen = self
                    .window_layout(&window)?
                    .fullscreen
                    .as_ref()
                    .filter(|full| self.is_window_fullscreen(full));
                if fullscreen.is_some_and(|full| full != &window) {
                    return None;
                }
                let geometry = if self.is_window_fullscreen(&window) {
                    self.output_full_area_for(self.window_output_id(&window))
                } else if self.is_window_maximized(&window) {
                    self.usable_area_for(self.window_output_id(&window))
                } else {
                    self.floating_geo(&window)
                        .or_else(|| self.tiled_geometry(&window))?
                };
                Some((id, geometry))
            })
            .collect()
    }
    fn directional_output(
        &self,
        direction: Direction,
    ) -> Option<crate::compositor::outputs::OutputId> {
        let source = self.current_output_id()?;
        let outputs = self
            .outputs
            .active_ids()
            .into_iter()
            .map(|id| (id, self.output_full_area_for(Some(id))))
            .collect::<Vec<_>>();
        directional_neighbor(&outputs, &source, direction)
    }
    pub(crate) fn focus_direction(&mut self, direction: Direction) {
        if let Some(window) = self.focused_window() {
            if let Some(id) = self.window_id(&window) {
                if let Some(target) =
                    directional_neighbor(&self.spatial_items(false), &id, direction)
                        .and_then(|id| self.window_by_id(id))
                {
                    self.focus_window(&target);
                    return;
                }
            }
        }
        if let Some(output) = self.directional_output(direction) {
            self.restore_output_focus(output);
        }
    }
    fn focus_window(&mut self, window: &Window) {
        if let Some(top) = window.toplevel() {
            self.set_keyboard_focus_with_selection(
                Some(top.wl_surface().clone()),
                SERIAL_COUNTER.next_serial(),
            );
            if self.is_floating(window) {
                self.raise_window(window);
            }
            self.mark_dirty();
        }
    }
    pub(crate) fn move_direction(&mut self, direction: Direction) {
        let Some(window) = self.focused_window() else {
            return;
        };
        if self.is_floating(&window) {
            let (dx, dy) = direction.delta(self.config.input.move_step as f64);
            self.move_floating_focused(dx, dy);
            return;
        }
        let Some(id) = self.window_id(&window) else {
            return;
        };
        if let Some(other) = directional_neighbor(&self.spatial_items(true), &id, direction) {
            self.swap_window_ids(id, other);
        } else if let Some(output) = self.directional_output(direction) {
            self.move_window_to_output(&window, output, false);
        }
    }
    fn swap_window_ids(&mut self, a: WindowId, b: WindowId) {
        let Some(wa) = self.window_by_id(a) else {
            return;
        };
        let Some(wb) = self.window_by_id(b) else {
            return;
        };
        let Some(workspace) = self.workspace_of(&wa) else {
            return;
        };
        if self.workspace_of(&wb) != Some(workspace) {
            return;
        }
        let oa = self.window_output_id(&wa);
        let ob = self.window_output_id(&wb);
        if oa == ob {
            if !self.workspaces[workspace]
                .layout_mut(oa)
                .layout
                .swap_keys(&a, &b)
            {
                return;
            }
        } else {
            if !self.is_tiled_window(&wa) || !self.is_tiled_window(&wb) {
                return;
            }
            let fa = self.workspaces[workspace]
                .layout(oa)
                .is_some_and(|layout| layout.fullscreen.as_ref() == Some(&wa));
            let fb = self.workspaces[workspace]
                .layout(ob)
                .is_some_and(|layout| layout.fullscreen.as_ref() == Some(&wb));
            assert!(
                self.workspaces[workspace]
                    .layout_mut(oa)
                    .layout
                    .replace_key(&a, b)
            );
            assert!(
                self.workspaces[workspace]
                    .layout_mut(ob)
                    .layout
                    .replace_key(&b, a)
            );
            self.workspaces[workspace].layout_mut(oa).fullscreen = fb.then_some(wb.clone());
            self.workspaces[workspace].layout_mut(ob).fullscreen = fa.then_some(wa.clone());
            self.workspaces[workspace].layout_mut(oa).last_focus = None;
            self.workspaces[workspace].layout_mut(ob).last_focus = None;
            if let Some(top) = wa.toplevel() {
                self.by_surface.get_mut(top.wl_surface()).unwrap().output = ob;
            }
            if let Some(top) = wb.toplevel() {
                self.by_surface.get_mut(top.wl_surface()).unwrap().output = oa;
            }
            if self.focused_window().as_ref() == Some(&wa) {
                self.focused_output = ob;
            } else if self.focused_window().as_ref() == Some(&wb) {
                self.focused_output = oa;
            }
        }
        let windows = &mut self.workspaces[workspace].windows;
        if let (Some(ia), Some(ib)) = (
            windows.iter().position(|w| w == &wa),
            windows.iter().position(|w| w == &wb),
        ) {
            windows.swap(ia, ib);
        }
        for parent in [&wa, &wb] {
            if let Some(output) = self.window_output_id(parent) {
                for child in self.children_of(parent) {
                    self.move_window_to_output(&child, output, false);
                }
            }
        }
        self.relayout();
        if let Some(window) = self.focused_window() {
            self.sync_keyboard_focus(window.toplevel().map(|top| top.wl_surface().clone()));
        }
        self.mark_dirty();
    }
    pub(crate) fn cycle_mru(&mut self, forward: bool) {
        self.leave_show_desktop();
        self.controls.mode = Mode::Normal;
        self.controls.resize_status.clear();
        if self.controls.switcher.is_none() {
            let mut windows = self
                .controls
                .mru
                .iter()
                .copied()
                .filter(|id| self.window_by_id(*id).is_some_and(|w| self.is_visible(&w)))
                .collect::<Vec<_>>();
            for w in self.visible_windows() {
                if let Some(id) = self.window_id(&w) {
                    if !windows.contains(&id) {
                        windows.push(id);
                    }
                }
            }
            if windows.is_empty() {
                return;
            }
            let focused = self.focused_window().and_then(|w| self.window_id(&w));
            let index = windows
                .iter()
                .position(|id| Some(*id) == focused)
                .unwrap_or(0);
            self.controls.switcher = Some(Switcher { windows, index });
        }
        let s = self.controls.switcher.as_mut().unwrap();
        s.index = if forward {
            (s.index + 1) % s.windows.len()
        } else {
            (s.index + s.windows.len() - 1) % s.windows.len()
        };
        let id = s.windows[s.index];
        if let Some(window) = self.window_by_id(id) {
            self.focus_window(&window);
        }
    }
    pub(crate) fn finish_switcher(&mut self) {
        if self.controls.switcher.take().is_some() {
            if self
                .controls
                .repeat
                .as_ref()
                .is_some_and(|r| matches!(r.action, Action::FocusNext | Action::FocusPrev))
            {
                self.controls.repeat = None;
            }
            if let Some(id) = self.focused_window().and_then(|w| self.window_id(&w)) {
                self.touch_mru(id);
            }
            self.mark_dirty();
        }
    }
    pub(crate) fn resize_focused(&mut self, dw: f64, dh: f64) {
        let Some(window) = self.focused_window() else {
            return;
        };
        if self.visible_fullscreen().is_some() {
            return;
        }
        if self.is_floating(&window) {
            self.resize_floating_focused(dw, dh);
            return;
        }
        if let Some(id) = self.window_id(&window) {
            self.resize_tiled(id, dw, dh);
        }
    }
    fn resize_tiled(&mut self, id: WindowId, dw: f64, dh: f64) {
        let Some(window) = self.window_by_id(id) else {
            return;
        };
        let output = self.window_output_id(&window);
        let area = self.usable_area_for(output);
        let minima = self
            .by_surface
            .values()
            .map(|r| (r.id, self.window_size_limits(&r.window).0))
            .collect::<std::collections::HashMap<_, _>>();
        let ws = self.workspaces[self.active_workspace].layout_mut(output);
        let mut changed = false;
        for (horizontal, delta) in [(true, dw), (false, dh)] {
            if delta != 0.0 {
                changed |= ws.layout.resize_key(&id, horizontal, delta, area, |id| {
                    minima.get(id).copied().unwrap_or((1.0, 1.0))
                });
            }
        }
        self.controls.resize_status = if changed {
            String::new()
        } else {
            "No matching split, or size limit reached".into()
        };
        if changed {
            self.relayout();
        }
    }
    /// XDG constraints are committed surface state, not window creation order.
    pub(crate) fn window_size_limits(&self, window: &Window) -> ((f64, f64), (f64, f64)) {
        use smithay::wayland::{compositor::with_states, shell::xdg::SurfaceCachedState};
        let Some(top) = window.toplevel() else {
            return ((1.0, 1.0), (f64::INFINITY, f64::INFINITY));
        };
        with_states(top.wl_surface(), |states| {
            let size = *states.cached_state.get::<SurfaceCachedState>().current();
            let min = (size.min_size.w.max(1) as f64, size.min_size.h.max(1) as f64);
            let max = (
                if size.max_size.w > 0 {
                    (size.max_size.w as f64).max(min.0)
                } else {
                    f64::INFINITY
                },
                if size.max_size.h > 0 {
                    (size.max_size.h as f64).max(min.1)
                } else {
                    f64::INFINITY
                },
            );
            (min, max)
        })
    }
    pub(crate) fn constrain_floating(
        &self,
        window: &Window,
        mut geo: WindowGeometry,
    ) -> WindowGeometry {
        let (min, max) = self.window_size_limits(window);
        geo.width = geo.width.round().clamp(min.0, max.0);
        geo.height = geo.height.round().clamp(min.1, max.1);
        geo.x = geo.x.round();
        geo.y = geo.y.round();
        geo
    }
    pub(crate) fn start_pointer_gesture(
        &mut self,
        action: Action,
        button: u32,
        serial: smithay::utils::Serial,
    ) {
        let Some((surface, _)) = self.surface_under(self.pointer_location) else {
            return;
        };
        let Some(window) = self.surface_window(&surface) else {
            return;
        };
        self.begin_window_gesture(&window, action, button, serial, None, false);
    }
    pub(crate) fn start_client_gesture(
        &mut self,
        surface: smithay::wayland::shell::xdg::ToplevelSurface,
        seat: smithay::reexports::wayland_server::protocol::wl_seat::WlSeat,
        serial: smithay::utils::Serial,
        resize: Option<
            smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge,
        >,
    ) {
        if smithay::input::Seat::<Self>::from_resource(&seat).as_ref() != Some(&self.seat) {
            return;
        }
        let Some(window) = self.window_for_surface(surface.wl_surface()) else {
            return;
        };
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if !pointer.has_grab(serial)
            || !pointer
                .with_grab(|_, g| g.is::<smithay::input::pointer::ClickGrab<Self>>())
                .unwrap_or(false)
        {
            return;
        }
        let Some(start) = pointer.grab_start_data() else {
            return;
        };
        if start
            .focus
            .as_ref()
            .and_then(|(s, _)| self.surface_window(s))
            .as_ref()
            != Some(&window)
            || self
                .input_serials
                .surface(serial)
                .and_then(|s| self.surface_window(s))
                .as_ref()
                != Some(&window)
        {
            return;
        }
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge as E;
        let edges = match resize {
            None => None,
            Some(E::Top) => Some((0.0, -1.0)),
            Some(E::Bottom) => Some((0.0, 1.0)),
            Some(E::Left) => Some((-1.0, 0.0)),
            Some(E::Right) => Some((1.0, 0.0)),
            Some(E::TopLeft) => Some((-1.0, -1.0)),
            Some(E::TopRight) => Some((1.0, -1.0)),
            Some(E::BottomLeft) => Some((-1.0, 1.0)),
            Some(E::BottomRight) => Some((1.0, 1.0)),
            _ => return,
        };
        self.begin_window_gesture(
            &window,
            if resize.is_some() {
                Action::PointerResize
            } else {
                Action::PointerMove
            },
            start.button,
            serial,
            edges,
            true,
        );
    }
    fn begin_window_gesture(
        &mut self,
        window: &Window,
        action: Action,
        button: u32,
        serial: smithay::utils::Serial,
        requested_edges: Option<(f64, f64)>,
        client_initiated: bool,
    ) {
        if self.locked
            || self.input_paused
            || self.controls.mode != Mode::Normal
            || self.controls.gesture.is_some()
            || self.popups.grab_root().is_some()
            || self.geometry_overridden(window)
        {
            return;
        }
        if !self.is_visible(&window)
            || self.window_layout(&window).is_some_and(|layout| {
                layout
                    .fullscreen
                    .as_ref()
                    .is_some_and(|full| self.is_window_fullscreen(full))
            })
        {
            return;
        }
        self.set_keyboard_focus_with_selection(
            window.toplevel().map(|t| t.wl_surface().clone()),
            serial,
        );
        let Some(id) = self.window_id(&window) else {
            return;
        };
        let Some(original) = self
            .spatial_items(false)
            .into_iter()
            .find(|(k, _)| *k == id)
            .map(|(_, g)| g)
        else {
            return;
        };
        let pos = (self.pointer_location.x, self.pointer_location.y);
        let edges = requested_edges.unwrap_or((
            if pos.0 < original.x + original.width / 2.0 {
                -1.0
            } else {
                1.0
            },
            if pos.1 < original.y + original.height / 2.0 {
                -1.0
            } else {
                1.0
            },
        ));
        let kind = if matches!(action, Action::PointerMove) {
            GestureKind::Move
        } else {
            GestureKind::Resize
        };
        if self.is_floating(&window) {
            self.raise_window(&window);
            if matches!(kind, GestureKind::Move) {
                self.start_drag(&window);
            }
        }
        let layout = if self.is_tiled_window(&window) {
            Some(self.window_layout(&window).unwrap().layout.clone())
        } else {
            None
        };
        if matches!(kind, GestureKind::Resize) {
            self.set_resizing_state(window, true);
        }
        self.controls.gesture = Some(Gesture {
            window: id,
            button,
            kind,
            start: pos,
            last: pos,
            original,
            edges,
            layout,
            client_initiated,
        });
        if !client_initiated {
            self.clear_pointer_focus();
        }
        self.mark_dirty();
    }
    pub(crate) fn update_pointer_gesture(&mut self) {
        let Some(mut g) = self.controls.gesture.take() else {
            return;
        };
        let Some(window) = self.window_by_id(g.window).filter(|w| self.is_visible(w)) else {
            self.end_drag();
            return;
        };
        let pos = (self.pointer_location.x, self.pointer_location.y);
        let dx = pos.0 - g.start.0;
        let dy = pos.1 - g.start.1;
        match g.kind {
            GestureKind::Move => {
                if self.is_floating(&window) {
                    self.update_drag();
                }
            }
            GestureKind::Resize => {
                if self.is_floating(&window) {
                    let mut geo = g.original;
                    geo.width += dx * g.edges.0;
                    geo.height += dy * g.edges.1;
                    geo = self.constrain_floating(&window, geo);
                    if g.edges.0 < 0.0 {
                        geo.x = g.original.x + g.original.width - geo.width;
                    }
                    if g.edges.1 < 0.0 {
                        geo.y = g.original.y + g.original.height - geo.height;
                    }
                    self.set_floating_geo(&window, geo, true);
                } else {
                    self.resize_tiled(
                        g.window,
                        (pos.0 - g.last.0) * g.edges.0,
                        (pos.1 - g.last.1) * g.edges.1,
                    );
                }
            }
        }
        g.last = pos;
        self.controls.gesture = Some(g);
        self.mark_dirty();
    }
    pub(crate) fn release_client_gesture_button(&mut self, button: u32) {
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.button(
                self,
                &smithay::input::pointer::ButtonEvent {
                    serial: SERIAL_COUNTER.next_serial(),
                    time: self.start_time.elapsed().as_millis() as u32,
                    button,
                    state: smithay::backend::input::ButtonState::Released,
                },
            );
            pointer.frame(self);
        }
    }
    pub(crate) fn finish_pointer_gesture(&mut self) {
        if let Some(gesture) = self.controls.gesture.take() {
            if let Some(window) = self.window_by_id(gesture.window) {
                self.set_resizing_state(&window, false);
            }
            if matches!(gesture.kind, GestureKind::Move) {
                if let Some(window) = self.window_by_id(gesture.window) {
                    let output = self.output_id_under(self.pointer_location);
                    if gesture.layout.is_some() {
                        let other = self
                            .surface_under(self.pointer_location)
                            .and_then(|(surface, _)| self.window_for_surface(&surface))
                            .filter(|other| self.is_tiled_window(other))
                            .and_then(|other| self.window_id(&other));
                        if let Some(other) = other.filter(|other| *other != gesture.window) {
                            self.swap_window_ids(gesture.window, other);
                        } else if let Some(output) = output {
                            self.move_window_to_output(&window, output, false);
                        }
                    } else if let Some(output) = output {
                        self.move_window_to_output(&window, output, true);
                    }
                }
            }
        }
        self.end_drag();
        self.clear_pointer_focus();
        self.refresh_pointer_focus();
        self.mark_dirty();
    }
    pub(crate) fn cancel_pointer_gesture(&mut self) {
        if let Some(g) = self.controls.gesture.take() {
            if g.client_initiated {
                self.release_client_gesture_button(g.button);
                self.controls.consumed_buttons.insert(g.button);
            }
            if let Some(window) = self.window_by_id(g.window) {
                self.set_resizing_state(&window, false);
            }
            if let Some(window) = self.window_by_id(g.window).filter(|w| self.is_visible(w)) {
                if let Some(layout) = g.layout {
                    let current = self
                        .window_layout(&window)
                        .unwrap()
                        .layout
                        .keys()
                        .into_iter()
                        .collect::<HashSet<_>>();
                    if layout.keys().into_iter().collect::<HashSet<_>>() == current {
                        let output = self.window_output_id(&window);
                        self.workspaces[self.active_workspace]
                            .layout_mut(output)
                            .layout = layout;
                        self.relayout();
                    }
                } else if self.is_floating(&window) {
                    self.set_floating_geo(&window, g.original, true);
                }
            }
        }
        self.end_drag();
        self.refresh_pointer_focus();
        self.mark_dirty();
    }
    pub(crate) fn hud_lines(&self) -> Option<Vec<String>> {
        if self.locked {
            return None;
        }
        let mut lines = match self.controls.mode {
            Mode::Resize(_) => vec![
                "Resize window".into(),
                "H / Left: width -     L / Right: width +".into(),
                "K / Up: height -     J / Down: height +".into(),
                format!("{} px per step; Shift: 5x", self.config.input.resize_step),
                "Enter / Esc: finish     Click: finish".into(),
                self.controls.resize_status.clone(),
            ],
            Mode::Capture => vec!["Drag to select; Enter to confirm; Esc to cancel".into()],
            Mode::Quit => vec![
                "Quit Lingxi?".into(),
                "This will end the desktop session.".into(),
                "Release modifiers, then press Enter to confirm.".into(),
                "Esc or click: cancel".into(),
            ],
            Mode::Help(page) => {
                let mut lines = vec![format!(
                    "Lingxi shortcuts  ({}/{})",
                    page + 1,
                    self.config.binds.len().div_ceil(12).max(1)
                )];
                lines.extend(self.config.binds.iter().skip(page * 12).take(12).map(|b| {
                    let arg = b.arg.as_deref().unwrap_or("");
                    let label = match b.action.as_str() {
                        "exec" => format!("Launch {arg}"),
                        "close" => "Close window".into(),
                        "quit" => "Quit session (confirmation)".into(),
                        "focus" if ["next", "prev"].contains(&arg) => {
                            format!("Recent window: {arg}")
                        }
                        "focus" => format!("Focus {arg}"),
                        "move" | "swap" => format!("Move / swap window {arg}"),
                        "mru" => format!("Recent window: {arg}"),
                        "resize-mode" => "Adjust window width / height".into(),
                        "fullscreen" => "Toggle fullscreen".into(),
                        "floating" => "Toggle floating".into(),
                        "show-desktop" => "Show desktop / restore windows".into(),
                        "workspace" => format!("Go to workspace {arg}"),
                        "movetoworkspace" => format!("Send window to workspace {arg}"),
                        "lock" => "Lock screen".into(),
                        "help" => "Show shortcuts".into(),
                        "pointer-move" => "Drag / move window".into(),
                        "pointer-resize" => "Resize window".into(),
                        _ => b.action.clone(),
                    };
                    format!("{} : {}", b.keys, label)
                }));
                lines.push("Arrows: page     Enter / Esc / click: close".into());
                lines
            }
            Mode::Normal => Vec::new(),
        };
        if lines.is_empty() {
            if let Some(s) = &self.controls.switcher {
                lines.push("Switch windows  -  release Alt to select".into());
                let start = s.index.saturating_sub(4);
                for (index, id) in s.windows.iter().enumerate().skip(start).take(9) {
                    let title = self
                        .window_by_id(*id)
                        .and_then(|window| {
                            let top = window.toplevel()?;
                            smithay::wayland::compositor::with_states(top.wl_surface(), |states| {
                                let data = states
                                    .data_map
                                    .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()?
                                    .lock()
                                    .ok()?;
                                data.title.clone().or_else(|| data.app_id.clone())
                            })
                        })
                        .unwrap_or_else(|| "Window".into());
                    lines.push(format!(
                        "{} {}",
                        if index == s.index { ">" } else { " " },
                        title
                    ));
                }
            } else if let Some(g) = &self.controls.gesture {
                lines.push(match g.kind {
                    GestureKind::Move => {
                        "Move window - release button to place; Esc: cancel".into()
                    }
                    GestureKind::Resize => {
                        "Resize window - release button to finish; Esc: cancel".into()
                    }
                });
            } else if let Some((notice, _)) = &self.controls.notice {
                lines.push(notice.clone());
            }
        }
        if lines.is_empty() { None } else { Some(lines) }
    }
}
