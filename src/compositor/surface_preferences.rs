//! Scale ownership is shared by windows, child surfaces, menus, layers and IME.
use super::LingxiState;
use smithay::{
    input::pointer::CursorImageStatus,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    wayland::{
        compositor::{send_surface_state, with_states},
        fractional_scale::with_fractional_scale,
    },
};
use std::collections::HashSet;
#[derive(Default)]
pub(crate) struct SurfacePreferences {
    surfaces: HashSet<WlSurface>,
}
impl LingxiState {
    pub(crate) fn track_surface_preferences(&mut self, surface: WlSurface) {
        self.surface_preferences.surfaces.insert(surface);
    }
    pub(crate) fn forget_surface_preferences(&mut self, surface: &WlSurface) {
        self.surface_preferences.surfaces.remove(surface);
    }
    pub(crate) fn update_surface_preferences(&self, surface: &WlSurface) {
        if !surface.is_alive() {
            return;
        }
        let root = self.surface_root(surface);
        // A controller-owned lock surface gets preferences from its explicit
        // output association. Before assignment/after output retirement, keep
        // its previous state rather than borrow another screen's scale.
        if root.client().is_some_and(|client| {
            client
                .get_data::<super::ClientState>()
                .is_some_and(|data| data.trusted_lock)
        }) && self.output_for_surface(&root).is_none()
        {
            return;
        }
        let output=if matches!(self.cursor.requested(),CursorImageStatus::Surface(cursor) if *cursor==root) {
            self.output_id_under(self.pointer_location).and_then(|id|self.outputs.output(id))
        } else if let Some(popup)=self.ime_popup.as_ref().filter(|popup|*popup.wl_surface()==root) {
            popup.get_parent().and_then(|parent|self.output_for_surface(&parent.surface))
        } else { self.output_for_surface(&root) }.or_else(||self.current_output());
        let Some(output) = output else {
            return;
        };
        let scale = output.current_scale();
        let correction = self
            .outputs
            .output_id(output)
            .and_then(|id| self.outputs.key(id))
            .and_then(|key| self.control.capabilities.iter().find(|cap| cap.key == key))
            .map_or(smithay::utils::Transform::Normal, |cap| cap.base_transform);
        let transform = correction.invert() + output.current_transform();
        with_states(surface, |states| {
            send_surface_state(surface, states, scale.integer_scale(), transform);
            with_fractional_scale(states, |fractional| {
                fractional.set_preferred_scale(scale.fractional_scale())
            });
        });
    }
    pub(crate) fn refresh_surface_preferences(&self) {
        for surface in &self.surface_preferences.surfaces {
            self.update_surface_preferences(surface);
        }
    }
}
