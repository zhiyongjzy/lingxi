//! Global workspace selection with independent presentation on each output.
use super::{LingxiState, outputs::OutputId, workspace::OutputLayout};
use crate::layout::WindowGeometry;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::{
    desktop::{Window, layer_map_for_output},
    output::Output,
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
};

impl LingxiState {
    pub(crate) fn current_output_id(&self) -> Option<OutputId> {
        self.focused_output
            .filter(|id| self.outputs.output(*id).is_some())
            .or_else(|| self.outputs.primary_id())
    }
    pub(crate) fn current_output(&self) -> Option<&Output> {
        self.current_output_id()
            .and_then(|id| self.outputs.output(id))
    }
    pub(crate) fn window_output_id(&self, window: &Window) -> Option<OutputId> {
        window
            .toplevel()
            .and_then(|top| self.by_surface.get(top.wl_surface()))
            .and_then(|record| record.output)
    }
    pub(crate) fn output_for_window(&self, window: &Window) -> Option<&Output> {
        self.window_output_id(window)
            .and_then(|id| self.outputs.output(id))
    }
    pub(crate) fn output_for_surface(&self, surface: &WlSurface) -> Option<&Output> {
        if let Some((id, lock)) = self
            .session_lock
            .surfaces
            .iter()
            .find(|(_, lock)| lock.alive() && *lock.wl_surface() == self.surface_root(surface))
        {
            return self
                .outputs
                .output(*id)
                .filter(|output| *output == lock.output());
        }
        if let Some(window) = self.surface_window(surface) {
            return self.output_for_window(&window);
        }
        let root = self.surface_root(surface);
        self.space.outputs().find(|output| {
            layer_map_for_output(output)
                .layers()
                .any(|layer| layer.wl_surface() == &root)
        })
    }
    pub(crate) fn output_id_under(&self, point: Point<f64, Logical>) -> Option<OutputId> {
        self.space
            .output_under(point)
            .find_map(|output| self.outputs.output_id(output))
    }
    pub(crate) fn window_layout(&self, window: &Window) -> Option<&OutputLayout> {
        self.workspaces[self.workspace_of(window)?].layout(self.window_output_id(window))
    }
    pub(crate) fn output_full_area_for(&self, output: Option<OutputId>) -> WindowGeometry {
        let rect = output
            .and_then(|id| self.outputs.output(id))
            .and_then(|output| self.space.output_geometry(output))
            .unwrap_or_else(|| Rectangle::from_size((1, 1).into()));
        WindowGeometry {
            x: rect.loc.x as f64,
            y: rect.loc.y as f64,
            width: rect.size.w as f64,
            height: rect.size.h as f64,
        }
    }
    pub(crate) fn usable_area_for(&self, output: Option<OutputId>) -> WindowGeometry {
        let area = output
            .and_then(|id| self.outputs.output(id))
            .map(|output| {
                let mut area = layer_map_for_output(output).non_exclusive_zone();
                area.loc += output.current_location();
                area
            })
            .unwrap_or_else(|| Rectangle::from_size((1, 1).into()));
        let gap = self.config.general.gaps_outer as i32;
        let xgap = gap.min((area.size.w.saturating_sub(1) / 2).max(0));
        let ygap = gap.min((area.size.h.saturating_sub(1) / 2).max(0));
        WindowGeometry {
            x: (area.loc.x + xgap) as f64,
            y: (area.loc.y + ygap) as f64,
            width: (area.size.w - 2 * xgap).max(1) as f64,
            height: (area.size.h - 2 * ygap).max(1) as f64,
        }
    }
    pub(crate) fn floating_to_global(
        &self,
        output: Option<OutputId>,
        mut geo: WindowGeometry,
    ) -> WindowGeometry {
        let area = self.output_full_area_for(output);
        geo.x += area.x;
        geo.y += area.y;
        geo
    }
    pub(crate) fn floating_to_local(
        &self,
        output: Option<OutputId>,
        mut geo: WindowGeometry,
    ) -> WindowGeometry {
        let area = self.output_full_area_for(output);
        geo.x -= area.x;
        geo.y -= area.y;
        geo
    }
    pub(crate) fn tiled_geometry(&self, window: &Window) -> Option<WindowGeometry> {
        let id = self.window_id(window)?;
        let output = self.window_output_id(window);
        self.window_layout(window)?
            .layout
            .arrange_keyed(self.usable_area_for(output))
            .into_iter()
            .find(|(key, _)| *key == id)
            .map(|(_, geo)| geo)
    }
    pub(crate) fn is_window_fullscreen(&self, window: &Window) -> bool {
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
        self.is_visible(window)
            && self
                .window_layout(window)
                .is_some_and(|layout| layout.fullscreen.as_ref() == Some(window))
            && window
                .toplevel()
                .is_some_and(|top| top.current_state().states.contains(State::Fullscreen))
    }
    pub(crate) fn restore_output_focus(&mut self, output: OutputId) {
        if self.outputs.output(output).is_none() {
            return;
        }
        self.focused_output = Some(output);
        let target = self.workspaces[self.active_workspace]
            .layout(Some(output))
            .and_then(|layout| layout.last_focus.as_ref())
            .filter(|window| self.is_visible(window))
            .cloned()
            .or_else(|| {
                self.visible_windows()
                    .into_iter()
                    .find(|window| self.window_output_id(window) == Some(output))
            });
        self.set_keyboard_focus_with_selection(
            target.and_then(|window| window.toplevel().map(|top| top.wl_surface().clone())),
            SERIAL_COUNTER.next_serial(),
        );
        self.mark_dirty();
    }
    fn clear_fullscreen_state(window: &Window) {
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
        if let Some(top) = window.toplevel() {
            top.with_pending_state(|pending| pending.states.unset(State::Fullscreen));
            top.send_configure();
        }
    }

    /// Input/output policy may move windows without changing their workspace.
    /// Drag completion keeps screen position; a keyboard move keeps local position.
    pub(crate) fn move_window_to_output(
        &mut self,
        window: &Window,
        target: OutputId,
        preserve_global: bool,
    ) -> bool {
        if self.outputs.output(target).is_none() {
            return false;
        }
        let Some(workspace) = self.workspace_of(window) else {
            return false;
        };
        let source = self.window_output_id(window);
        if source == Some(target) {
            return false;
        }
        let Some(id) = self.window_id(window) else {
            return false;
        };
        if self
            .controls
            .gesture
            .as_ref()
            .is_some_and(|gesture| gesture.window == id)
        {
            self.cancel_pointer_gesture();
        }
        let global = self.floating_geo(window);
        let source_layout = self.workspaces[workspace].layout_mut(source);
        let floating = source_layout.floating.take(window);
        source_layout.layout.remove_key(&id);
        let fullscreen = source_layout.fullscreen.as_ref() == Some(window);
        if fullscreen {
            source_layout.fullscreen = None;
        }
        if source_layout.last_focus.as_ref() == Some(window) {
            source_layout.last_focus = None;
        }
        if let Some(top) = window.toplevel() {
            self.by_surface.get_mut(top.wl_surface()).unwrap().output = Some(target);
        }
        let local = floating.as_ref().map(|entry| {
            if preserve_global {
                self.floating_to_local(Some(target), global.unwrap())
            } else {
                entry.geo
            }
        });
        let mapped = self.is_mapped(window);
        let target_layout = self.workspaces[workspace].layout_mut(Some(target));
        if let Some(local) = local {
            target_layout.floating.add(window.clone(), local);
        } else if mapped {
            target_layout.layout.insert_key(id);
        }
        if fullscreen {
            if let Some(old) = target_layout.fullscreen.replace(window.clone()) {
                if old != *window {
                    Self::clear_fullscreen_state(&old);
                }
            }
        }
        self.animations.remove_window(window);
        if let Some(global) = self.floating_geo(window) {
            self.space
                .map_element(window.clone(), (global.x as i32, global.y as i32), false);
        }
        if self.focused_window().as_ref() == Some(window) {
            self.focused_output = Some(target);
        }
        self.relayout();
        if self.focused_window().as_ref() == Some(window) {
            self.sync_keyboard_focus(window.toplevel().map(|top| top.wl_surface().clone()));
        }
        for child in self.children_of(window) {
            self.move_window_to_output(&child, target, preserve_global);
        }
        self.mark_dirty();
        true
    }

    /// Stable output IDs survive protocol re-creation. Only unavailable outputs
    /// migrate; surviving output positions are handled by local coordinate state.
    pub(crate) fn reconcile_window_outputs(&mut self) {
        let active = self.outputs.active_ids();
        if active.is_empty() {
            return;
        }
        let fallback = self
            .current_output_id()
            .or_else(|| self.outputs.primary_id())
            .unwrap();
        let focused_output = self.focused_output;
        for workspace in 0..self.workspaces.len() {
            for &output in &active {
                self.workspaces[workspace].layout_mut(Some(output));
            }
            let mut removed = self.workspaces[workspace]
                .layouts
                .keys()
                .copied()
                .filter(|key| key.is_none_or(|id| !active.contains(&id)))
                .collect::<Vec<_>>();
            removed.sort();
            for source in removed {
                let Some(mut old) = self.workspaces[workspace].layouts.remove(&source) else {
                    continue;
                };
                let windows = self.workspaces[workspace]
                    .windows
                    .iter()
                    .filter(|window| self.window_output_id(window) == source)
                    .cloned()
                    .collect::<Vec<_>>();
                for window in &windows {
                    if let Some(top) = window.toplevel() {
                        self.by_surface.get_mut(top.wl_surface()).unwrap().output = Some(fallback);
                    }
                }
                let floated = old.floating.windows().cloned().collect::<Vec<_>>();
                let source_focused = self.workspaces[workspace]
                    .last_focus
                    .as_ref()
                    .is_some_and(|window| windows.contains(window))
                    || (workspace == self.active_workspace && source == focused_output);
                let target = self.workspaces[workspace].layout_mut(Some(fallback));
                assert!(
                    target.layout.merge_from(old.layout),
                    "output migration duplicated layout key"
                );
                for window in floated {
                    if let Some(entry) = old.floating.take(&window) {
                        target.floating.add(window, entry.geo);
                    }
                }
                if let Some(fullscreen) = old.fullscreen {
                    if target.fullscreen.is_none() || source_focused {
                        if let Some(previous) = target.fullscreen.replace(fullscreen) {
                            Self::clear_fullscreen_state(&previous);
                        }
                    } else {
                        Self::clear_fullscreen_state(&fullscreen);
                    }
                }
                if source_focused || target.last_focus.is_none() {
                    target.last_focus = old.last_focus;
                }
                for window in windows {
                    self.animations.remove_window(&window);
                }
            }
            for &output in &active {
                let area = self.output_full_area_for(Some(output));
                let floated = self.workspaces[workspace]
                    .layout(Some(output))
                    .unwrap()
                    .floating
                    .windows()
                    .cloned()
                    .collect::<Vec<_>>();
                for window in floated {
                    let mut geo = self.workspaces[workspace]
                        .layout(Some(output))
                        .unwrap()
                        .floating
                        .geo(&window)
                        .unwrap();
                    geo.width = geo.width.min(area.width).max(1.0);
                    geo.height = geo.height.min(area.height).max(1.0);
                    geo = self.constrain_floating(&window, geo);
                    geo.x = geo.x.clamp(0.0, (area.width - geo.width).max(0.0));
                    geo.y = geo.y.clamp(0.0, (area.height - geo.height).max(0.0));
                    self.workspaces[workspace]
                        .layout_mut(Some(output))
                        .floating
                        .set_geo(&window, geo);
                }
            }
        }
    }
}
