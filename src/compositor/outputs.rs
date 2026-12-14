//! Logical output identity and publication. KMS resources remain in the backend.
use super::LingxiState;
use smithay::{
    desktop::{Space, Window, layer_map_for_output},
    output::Output,
    reexports::wayland_server::{DisplayHandle, backend::GlobalId},
    utils::{Logical, Point, Rectangle},
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct OutputId(pub(crate) u64);

struct RegisteredOutput {
    id: OutputId,
    key: String,
    output: Output,
    global: GlobalId,
}

#[derive(Default)]
pub(crate) struct OutputRegistry {
    known: HashMap<String, OutputId>,
    next_id: u64,
    active: Vec<RegisteredOutput>,
    primary: Option<OutputId>,
    retired: Vec<(RegisteredOutput, Instant)>,
}

impl OutputRegistry {
    pub(crate) fn key(&self, id: OutputId) -> Option<&str> {
        self.active
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.key.as_str())
    }
    pub(crate) fn known_id(&self, key: &str) -> Option<OutputId> {
        self.known.get(key).copied()
    }
    pub fn primary(&self) -> Option<&Output> {
        self.active
            .iter()
            .find(|entry| Some(entry.id) == self.primary)
            .map(|entry| &entry.output)
    }

    pub fn get(&self, key: &str) -> Option<&Output> {
        self.active
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| &entry.output)
    }
    pub fn output(&self, id: OutputId) -> Option<&Output> {
        self.active
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| &entry.output)
    }
    pub fn output_id(&self, output: &Output) -> Option<OutputId> {
        self.active
            .iter()
            .find(|entry| &entry.output == output)
            .map(|entry| entry.id)
    }
    /// Bound wl_output objects can outlive logical retirement. This lookup is
    /// for protocol association only; rendering and input use active outputs.
    pub(crate) fn protocol_output_id(&self, output: &Output) -> Option<OutputId> {
        self.output_id(output).or_else(|| {
            self.retired
                .iter()
                .find(|(entry, _)| &entry.output == output)
                .map(|(entry, _)| entry.id)
        })
    }
    pub fn primary_id(&self) -> Option<OutputId> {
        self.primary
    }
    pub fn active_ids(&self) -> Vec<OutputId> {
        self.active.iter().map(|entry| entry.id).collect()
    }

    #[cfg(test)]
    pub fn id(&self, key: &str) -> Option<OutputId> {
        self.known.get(key).copied()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.retired.iter().map(|(_, deadline)| *deadline).min()
    }

    pub fn validate(&self, space: &Space<Window>) -> Result<(), String> {
        if self.active.is_empty() != self.primary.is_none()
            || self
                .primary
                .is_some_and(|id| !self.active.iter().any(|entry| entry.id == id))
        {
            return Err("primary output does not belong to active topology".into());
        }
        if space.outputs().count() != self.active.len()
            || self
                .active
                .iter()
                .any(|entry| !space.outputs().any(|output| output == &entry.output))
        {
            return Err("Space outputs differ from logical output registry".into());
        }
        for (index, entry) in self.active.iter().enumerate() {
            if self.known.get(&entry.key) != Some(&entry.id)
                || self.active[..index].iter().any(|other| {
                    other.id == entry.id || other.key == entry.key || other.output == entry.output
                })
            {
                return Err("output identity is inconsistent or duplicated".into());
            }
        }
        Ok(())
    }

    pub fn collect(&mut self, display: &DisplayHandle, now: Instant) {
        self.retired.retain(|(entry, deadline)| {
            if now < *deadline {
                true
            } else {
                display.remove_global::<LingxiState>(entry.global.clone());
                false
            }
        });
    }

    /// The caller prepares resources before publishing. Existing protocol
    /// objects are retained only when their actual Output object is retained.
    fn reconcile(
        &mut self,
        desired: Vec<(String, Output)>,
        display: &DisplayHandle,
        space: &mut Space<Window>,
        now: Instant,
    ) -> Vec<Output> {
        let mut removed = Vec::new();
        let mut previous = std::mem::take(&mut self.active);
        for (key, output) in desired {
            let existing = previous
                .iter()
                .position(|entry| entry.key == key && entry.output == output);
            let entry = if let Some(index) = existing {
                previous.remove(index)
            } else {
                let id = *self.known.entry(key.clone()).or_insert_with(|| {
                    self.next_id = self
                        .next_id
                        .checked_add(1)
                        .expect("output identity space exhausted");
                    OutputId(self.next_id)
                });
                let global = output.create_global::<LingxiState>(display);
                RegisteredOutput {
                    id,
                    key,
                    output,
                    global,
                }
            };
            space.map_output(&entry.output, entry.output.current_location());
            self.active.push(entry);
        }
        for entry in previous {
            space.unmap_output(&entry.output);
            removed.push(entry.output.clone());
            display.disable_global::<LingxiState>(entry.global.clone());
            self.retired.push((entry, now + Duration::from_secs(5)));
        }
        if !self
            .active
            .iter()
            .any(|entry| Some(entry.id) == self.primary)
        {
            self.primary = self.active.first().map(|entry| entry.id);
        }
        space.refresh();
        removed
    }
}

/// Project to the union of physical logical rectangles, rather than their
/// bounding rectangle. Ties preserve output order and cannot land in a gap.
pub(crate) fn project_pointer(
    point: Point<f64, Logical>,
    rectangles: impl IntoIterator<Item = Rectangle<i32, Logical>>,
) -> Option<Point<f64, Logical>> {
    let mut best = None;
    let mut distance = f64::INFINITY;
    for rect in rectangles {
        if rect.size.w <= 0 || rect.size.h <= 0 {
            continue;
        }
        let x = point.x.clamp(
            f64::from(rect.loc.x),
            f64::from(rect.loc.x) + f64::from(rect.size.w) - 1.0,
        );
        let y = point.y.clamp(
            f64::from(rect.loc.y),
            f64::from(rect.loc.y) + f64::from(rect.size.h) - 1.0,
        );
        let d = (point.x - x).powi(2) + (point.y - y).powi(2);
        if d < distance {
            distance = d;
            best = Some((x, y).into());
        }
    }
    best
}

impl LingxiState {
    pub(crate) fn primary_output(&self) -> Option<&Output> {
        self.outputs.primary()
    }

    pub(crate) fn project_pointer(
        &self,
        point: Point<f64, Logical>,
    ) -> Option<Point<f64, Logical>> {
        project_pointer(
            point,
            self.space
                .outputs()
                .filter_map(|o| self.space.output_geometry(o)),
        )
    }

    pub(crate) fn reconcile_outputs(&mut self, desired: Vec<(String, Output)>) {
        // Internal backends supply distinct keys and distinct protocol outputs.
        // Reject a malformed batch before touching globals or window state.
        for (index, (key, output)) in desired.iter().enumerate() {
            assert!(
                desired[..index]
                    .iter()
                    .all(|(k, o)| k != key && o != output),
                "duplicate logical output"
            );
            assert!(
                output.current_mode().is_some(),
                "published output requires a mode"
            );
        }
        let removed = self.outputs.reconcile(
            desired,
            &self.display_handle,
            &mut self.space,
            Instant::now(),
        );
        for output in removed {
            let layers = layer_map_for_output(&output)
                .layers()
                .cloned()
                .collect::<Vec<_>>();
            for layer in layers {
                self.dismiss_popup_root(layer.wl_surface());
                layer.layer_surface().send_close();
                layer_map_for_output(&output).unmap_layer(&layer);
            }
        }
        self.output_geometry_changed();
    }

    /// Shared policy for actual output changes, including host-window resizing.
    pub(crate) fn output_geometry_changed(&mut self) {
        self.cancel_pointer_gesture();
        self.end_drag();
        self.finish_switcher();
        self.end_input_mode();
        self.dismiss_all_popups();
        self.clear_pointer_focus();
        self.reconcile_window_outputs();
        self.scene_cache.retain_outputs(&self.outputs.active_ids());
        self.refresh_wallpapers(false);
        self.focused_output = self.current_output_id();
        if let Some(point) = self.project_pointer(self.pointer_location) {
            self.pointer_location = point;
        }
        for window in self.workspaces[self.active_workspace].windows.clone() {
            self.animations.remove_window(&window);
            if self.is_visible(&window) {
                if let Some(geo) = self.floating_geo(&window) {
                    self.space
                        .map_element(window, (geo.x as i32, geo.y as i32), false);
                }
            } else {
                self.space.unmap_elem(&window);
            }
        }
        self.relayout();
        self.tick_animations();
        self.restore_workspace_focus();
        self.space.refresh();
        self.sync_lock_outputs();
        self.refresh_surface_preferences();
        self.mark_dirty();
    }
    pub(crate) fn output_plan_matches(
        &self,
        plan: &[crate::config::outputs::ResolvedOutput],
    ) -> bool {
        if self.outputs.active_ids().len() != plan.iter().filter(|entry| entry.enabled).count() {
            return false;
        }
        plan.iter().all(|entry| {
            if !entry.enabled {
                return self.outputs.get(&entry.key).is_none();
            }
            self.outputs.get(&entry.key).is_some_and(|output| {
                output.current_mode() == Some(entry.mode)
                    && output.current_scale().fractional_scale() == entry.scale
                    && output.current_transform() == entry.transform
                    && output.current_location() == entry.position
            })
        })
    }
}
