//! Window intent and parent relationships, independent of input adapters.
use super::{LingxiState, WindowId};
use crate::layout::WindowGeometry;
use smithay::{
    desktop::Window, reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State,
};

#[derive(Clone, Default)]
pub(crate) struct WindowPolicy {
    pub initialized: bool,
    pub initial_floating: Option<bool>,
    pub explicit_placement: bool,
    pub parent: Option<WindowId>,
    pub floating: bool,
    pub last_floating: Option<WindowGeometry>,
    pub maximized: bool,
    pub pending_activation: Option<std::time::Instant>,
}

impl LingxiState {
    pub(crate) fn window_policy(&self, window: &Window) -> Option<&WindowPolicy> {
        Some(&self.by_surface.get(window.toplevel()?.wl_surface())?.policy)
    }
    pub(crate) fn window_policy_mut(&mut self, window: &Window) -> Option<&mut WindowPolicy> {
        Some(
            &mut self
                .by_surface
                .get_mut(window.toplevel()?.wl_surface())?
                .policy,
        )
    }
    fn known_window(&self, id: WindowId) -> Option<Window> {
        self.by_surface
            .values()
            .find(|r| r.id == id)
            .map(|r| r.window.clone())
    }
    pub(crate) fn refresh_window_parent(&mut self, window: &Window) {
        let parent = window
            .toplevel()
            .and_then(|top| top.parent())
            .and_then(|surface| self.window_for_surface(&surface));
        let id = self.window_id(window);
        let mut ancestor = parent.clone();
        let mut valid = true;
        for _ in 0..=self.by_surface.len() {
            let Some(candidate) = ancestor else {
                break;
            };
            if self.window_id(&candidate) == id {
                valid = false;
                break;
            }
            ancestor = self
                .window_policy(&candidate)
                .and_then(|p| p.parent)
                .and_then(|id| self.known_window(id));
        }
        let parent = parent
            .filter(|_| valid)
            .and_then(|window| self.window_id(&window));
        let automatically_place = parent.is_some()
            && self.is_mapped(window)
            && self
                .window_policy(window)
                .is_some_and(|p| p.parent != parent && p.initialized && !p.explicit_placement);
        if let Some(policy) = self.window_policy_mut(window) {
            policy.parent = parent;
        }
        if automatically_place {
            let parent = self.known_window(parent.unwrap()).unwrap();
            self.place_attached_dialog(window, &parent);
        }
        if self.is_mapped(window) {
            self.relayout();
            let hidden_focus = self
                .seat
                .get_keyboard()
                .and_then(|keyboard| keyboard.current_focus())
                .and_then(|surface| self.surface_window(&surface))
                .is_some_and(|window| !self.is_visible(&window));
            if hidden_focus {
                self.restore_workspace_focus();
                self.clear_pointer_focus();
            }
        }
        self.mark_dirty();
    }
    /// A portal may attach its parent after its first buffered commit. Reuse
    /// ordinary transfers so ownership, focus and layout entries remain coherent.
    fn place_attached_dialog(&mut self, window: &Window, parent: &Window) {
        let size = window.geometry().size;
        let maximized = self.window_policy(window).is_some_and(|p| p.maximized);
        self.move_window_to_workspace(window, self.workspace_of(parent).unwrap());
        if let Some(output) = self.window_output_id(parent) {
            self.move_window_to_output(window, output, false);
        }
        self.set_window_floating(window, true, false);
        let area = self.usable_area_for(self.window_output_id(window));
        let parent_geo = self.window_screen_geometry(parent);
        let width = (size.w as f64).max(1.0).min(area.width);
        let height = (size.h as f64).max(1.0).min(area.height);
        self.set_floating_geo(
            window,
            WindowGeometry {
                x: parent_geo.loc.x as f64 + (parent_geo.size.w as f64 - width) / 2.0,
                y: parent_geo.loc.y as f64 + (parent_geo.size.h as f64 - height) / 2.0,
                width,
                height,
            },
            true,
        );
        if maximized {
            self.set_maximized(window, true);
        }
    }
    pub(crate) fn initialize_window_policy(&mut self, window: &Window) {
        self.refresh_window_parent(window);
        if self.window_policy(window).is_none_or(|p| p.initialized) {
            return;
        }
        let parent = self
            .window_policy(window)
            .and_then(|p| p.parent)
            .and_then(|id| self.known_window(id));
        let old_owner = self.workspace_of(window).unwrap();
        let old_output = self.window_output_id(window);
        let fullscreen = self.workspaces[old_owner]
            .layout(old_output)
            .is_some_and(|l| l.fullscreen.as_ref() == Some(window));
        if fullscreen {
            self.workspaces[old_owner].layout_mut(old_output).fullscreen = None;
        }
        if let Some(parent) = &parent {
            let owner = self.workspace_of(&parent).unwrap();
            let output = self.window_output_id(&parent);
            let old_owner = self.workspace_of(window).unwrap();
            if owner != old_owner {
                self.workspaces[old_owner].windows.retain(|w| w != window);
                self.workspaces[owner].windows.push(window.clone());
            }
            let record = self
                .by_surface
                .get_mut(window.toplevel().unwrap().wl_surface())
                .unwrap();
            record.workspace = owner;
            record.output = output;
        }
        let (min, max) = self.window_size_limits(window);
        let fixed = min.0 == max.0 && min.1 == max.1;
        let output = self.window_output_id(window);
        let area = self.usable_area_for(output);
        let client = window.geometry();
        let width = if fixed {
            min.0
        } else {
            (client.size.w as f64).max(1.0).min(area.width)
        };
        let height = if fixed {
            min.1
        } else {
            (client.size.h as f64).max(1.0).min(area.height)
        };
        let center = parent
            .as_ref()
            .filter(|p| self.is_mapped(p))
            .map(|p| {
                let geo = self.window_screen_geometry(p);
                (
                    geo.loc.x as f64 + geo.size.w as f64 / 2.0,
                    geo.loc.y as f64 + geo.size.h as f64 / 2.0,
                )
            })
            .unwrap_or((area.x + area.width / 2.0, area.y + area.height / 2.0));
        let floating = self
            .window_policy(window)
            .and_then(|p| p.initial_floating)
            .unwrap_or(parent.is_some() || fixed);
        let global = self.constrain_floating(
            window,
            WindowGeometry {
                x: center.0 - width / 2.0,
                y: center.1 - height / 2.0,
                width,
                height,
            },
        );
        let local = self.floating_to_local(output, global);
        let policy = self.window_policy_mut(window).unwrap();
        policy.initialized = true;
        if !policy.explicit_placement {
            policy.floating = floating;
        }
        if policy.floating && policy.last_floating.is_none() {
            policy.last_floating = Some(local);
        }
        let maximized = policy.maximized;
        if fullscreen {
            self.set_fullscreen(window, true);
        }
        if maximized {
            self.set_maximized(window, true);
        }
    }
    pub(crate) fn set_window_floating(&mut self, window: &Window, floating: bool, explicit: bool) {
        let Some(owner) = self.workspace_of(window) else {
            return;
        };
        let Some(id) = self.window_id(window) else {
            return;
        };
        if self.window_policy(window).is_some_and(|p| p.maximized) {
            self.set_maximized(window, false);
        }
        let output = self.window_output_id(window);
        if floating == self.is_floating(window) {
            if let Some(p) = self.window_policy_mut(window) {
                p.floating = floating;
                p.explicit_placement |= explicit;
            }
            return;
        }
        let saved = self.window_policy(window).and_then(|p| p.last_floating);
        if floating {
            let area = self.usable_area_for(output);
            let global =
                saved
                    .map(|g| self.floating_to_global(output, g))
                    .unwrap_or(WindowGeometry {
                        x: area.x + area.width * 0.2,
                        y: area.y + area.height * 0.2,
                        width: area.width * 0.6,
                        height: area.height * 0.6,
                    });
            let global = self.recover_floating_geometry(window, global);
            let local = self.floating_to_local(output, global);
            let group = self.workspaces[owner].layout_mut(output);
            group.layout.remove_key(&id);
            group.floating.add(window.clone(), local);
            self.window_policy_mut(window).unwrap().last_floating = Some(local);
        } else {
            let group = self.workspaces[owner].layout_mut(output);
            let saved = group.floating.take(window).map(|f| f.geo);
            if self.is_mapped(window) {
                self.workspaces[owner]
                    .layout_mut(output)
                    .layout
                    .insert_key(id);
            }
            if let Some(geo) = saved {
                self.window_policy_mut(window).unwrap().last_floating = Some(geo);
            }
        }
        let p = self.window_policy_mut(window).unwrap();
        p.floating = floating;
        p.explicit_placement |= explicit;
        self.relayout();
        self.mark_dirty();
    }
    pub(crate) fn recover_floating_geometry(
        &self,
        window: &Window,
        mut geo: WindowGeometry,
    ) -> WindowGeometry {
        let area = self.output_full_area_for(self.window_output_id(window));
        geo.width = geo.width.min(area.width);
        geo.height = geo.height.min(area.height);
        geo = self.constrain_floating(window, geo);
        geo.x = geo
            .x
            .clamp(area.x, (area.x + area.width - geo.width).max(area.x));
        geo.y = geo
            .y
            .clamp(area.y, (area.y + area.height - geo.height).max(area.y));
        geo
    }
    pub(crate) fn geometry_overridden(&self, window: &Window) -> bool {
        self.window_policy(window).is_some_and(|p| p.maximized)
            || self
                .window_layout(window)
                .is_some_and(|l| l.fullscreen.as_ref() == Some(window))
    }
    pub(crate) fn set_maximized(&mut self, window: &Window, enabled: bool) {
        let Some(top) = window.toplevel() else {
            return;
        };
        if self
            .controls
            .gesture
            .as_ref()
            .is_some_and(|g| Some(g.window) == self.window_id(window))
        {
            self.cancel_pointer_gesture();
        }
        let Some(policy) = self.window_policy_mut(window) else {
            return;
        };
        policy.maximized = enabled;
        let area = self.usable_area_for(self.window_output_id(window));
        top.with_pending_state(|pending| {
            if enabled {
                pending.states.set(State::Maximized);
                pending.size = Some((area.width as i32, area.height as i32).into());
            } else {
                pending.states.unset(State::Maximized);
            }
        });
        top.send_configure();
        self.relayout();
        self.mark_dirty();
    }
    pub(crate) fn is_window_maximized(&self, window: &Window) -> bool {
        self.window_policy(window).is_some_and(|p| p.maximized)
            && window
                .toplevel()
                .is_some_and(|t| t.current_state().states.contains(State::Maximized))
    }
    pub(crate) fn set_resizing_state(&mut self, window: &Window, enabled: bool) {
        if let Some(top) = window.toplevel() {
            top.with_pending_state(|pending| {
                if enabled {
                    pending.states.set(State::Resizing);
                } else {
                    pending.states.unset(State::Resizing);
                }
            });
            if top.has_pending_changes() {
                top.send_configure();
            }
        }
    }
    pub(crate) fn parent_chain_visible(&self, window: &Window) -> bool {
        let mut parent = self.window_policy(window).and_then(|p| p.parent);
        for _ in 0..=self.by_surface.len() {
            let Some(id) = parent else {
                return true;
            };
            let Some(window) = self.known_window(id) else {
                return true;
            };
            if !self.is_mapped(&window) {
                return false;
            }
            parent = self.window_policy(&window).and_then(|p| p.parent);
        }
        false
    }
    pub(crate) fn order_parent_children(&self, windows: &mut Vec<Window>) {
        // A bounded stable topological pass: descendants are above their parents.
        for _ in 0..windows.len() {
            let mut changed = false;
            for child in 0..windows.len() {
                if let Some(parent) = self
                    .window_policy(&windows[child])
                    .and_then(|p| p.parent)
                    .and_then(|id| self.known_window(id))
                {
                    if let Some(index) = windows
                        .iter()
                        .position(|w| w == &parent)
                        .filter(|index| *index < child)
                    {
                        let w = windows.remove(child);
                        windows.insert(index, w);
                        changed = true;
                        break;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }
    pub(crate) fn children_of(&self, window: &Window) -> Vec<Window> {
        let id = self.window_id(window);
        self.by_surface
            .values()
            .filter(|r| r.policy.parent.is_some() && r.policy.parent == id)
            .map(|r| r.window.clone())
            .collect()
    }
    pub(crate) fn forget_window_parent(&mut self, id: WindowId) {
        for record in self.by_surface.values_mut() {
            if record.policy.parent == Some(id) {
                record.policy.parent = None;
            }
        }
    }
}
