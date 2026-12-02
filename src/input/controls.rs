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
}
#[derive(Default)]
pub struct Controls {
    pub mode: Mode,
    pub pressed: HashSet<Keycode>,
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
        let changed = self.controls.mode != Mode::Normal || !self.controls.resize_status.is_empty();
        self.controls.mode = Mode::Normal;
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
            self.end_input_mode();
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
            let valid = !self.locked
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
        self.controls.consumed.clear();
        self.controls.consumed_buttons.clear();
        self.clear_pointer_focus();
    }
    fn spatial_items(&self, tiled_only: bool) -> Vec<(WindowId, WindowGeometry)> {
        let tiled = self.workspaces[self.active_workspace]
            .layout
            .arrange_keyed(self.usable_area());
        self.visible_windows()
            .into_iter()
            .filter(|w| !tiled_only || self.is_tiled_window(w))
            .filter_map(|w| {
                let id = self.window_id(&w)?;
                let geo = self
                    .floating_geo(&w)
                    .or_else(|| tiled.iter().find(|(k, _)| *k == id).map(|(_, g)| *g))?;
                Some((id, geo))
            })
            .collect()
    }
    pub(crate) fn focus_direction(&mut self, direction: Direction) {
        let Some(window) = self.focused_window() else {
            return;
        };
        let Some(id) = self.window_id(&window) else {
            return;
        };
        let Some(target) = directional_neighbor(&self.spatial_items(false), &id, direction)
            .and_then(|id| self.window_by_id(id))
        else {
            return;
        };
        self.focus_window(&target);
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
        }
    }
    fn swap_window_ids(&mut self, a: WindowId, b: WindowId) {
        let ws = &mut self.workspaces[self.active_workspace];
        let wa = self
            .by_surface
            .values()
            .find(|r| r.id == a)
            .map(|r| r.window.clone());
        let wb = self
            .by_surface
            .values()
            .find(|r| r.id == b)
            .map(|r| r.window.clone());
        if let (Some(wa), Some(wb)) = (wa, wb) {
            if let (Some(ia), Some(ib)) = (
                ws.windows.iter().position(|w| w == &wa),
                ws.windows.iter().position(|w| w == &wb),
            ) {
                if ws.layout.swap_keys(&a, &b) {
                    ws.windows.swap(ia, ib);
                    self.relayout();
                }
            }
        }
    }
    pub(crate) fn cycle_mru(&mut self, forward: bool) {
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
        let area = self.usable_area();
        let minima = self
            .by_surface
            .values()
            .map(|r| (r.id, self.window_size_limits(&r.window).0))
            .collect::<std::collections::HashMap<_, _>>();
        let ws = &mut self.workspaces[self.active_workspace];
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
        let Some(window) = self.window_for_surface(&surface) else {
            return;
        };
        if !self.is_visible(&window) || self.visible_fullscreen().is_some() {
            return;
        }
        self.set_keyboard_focus_with_selection(Some(surface), serial);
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
        let edges = (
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
        );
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
            Some(self.workspaces[self.active_workspace].layout.clone())
        } else {
            None
        };
        self.controls.gesture = Some(Gesture {
            window: id,
            button,
            kind,
            start: pos,
            last: pos,
            original,
            edges,
            layout,
        });
        self.clear_pointer_focus();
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
    pub(crate) fn finish_pointer_gesture(&mut self) {
        if let Some(g) = self.controls.gesture.take() {
            if matches!(g.kind, GestureKind::Move) && g.layout.is_some() {
                if let Some((surface, _)) = self.surface_under(self.pointer_location) {
                    if let Some(window) = self
                        .window_for_surface(&surface)
                        .filter(|w| self.is_tiled_window(w))
                    {
                        if let Some(other) = self.window_id(&window) {
                            self.swap_window_ids(g.window, other);
                        }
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
            if let Some(window) = self.window_by_id(g.window).filter(|w| self.is_visible(w)) {
                if let Some(layout) = g.layout {
                    let current = self.workspaces[self.active_workspace]
                        .layout
                        .keys()
                        .into_iter()
                        .collect::<HashSet<_>>();
                    if layout.keys().into_iter().collect::<HashSet<_>>() == current {
                        self.workspaces[self.active_workspace].layout = layout;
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
                        "workspace" => format!("Go to workspace {arg}"),
                        "movetoworkspace" => format!("Send window to workspace {arg}"),
                        "lock" if !self.config.input.experimental_internal_lock => {
                            "Lock (not enabled)".into()
                        }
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
