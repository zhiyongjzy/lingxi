//! Popup placement and session policy. Smithay owns popup trees and grab mechanics.
use super::LingxiState;
use smithay::{
    desktop::{
        PopupGrab, PopupKeyboardGrab, PopupKind, PopupManager, PopupPointerGrab,
        PopupUngrabStrategy, Window, find_popup_root_surface, layer_map_for_output,
    },
    input::pointer::Focus,
    reexports::wayland_server::{
        Resource,
        protocol::{wl_seat::WlSeat, wl_surface::WlSurface},
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Serial},
    wayland::{
        compositor::{get_parent, with_states},
        seat::WaylandFocus,
        shell::xdg::{PopupSurface, PositionerState, XdgPopupSurfaceData},
    },
};
use std::collections::HashMap;

struct PopupRecord {
    surface: PopupSurface,
    root: WlSurface,
    positioner: PositionerState,
    geometry: Rectangle<i32, Logical>,
}
#[derive(Default)]
pub struct PopupPolicy {
    records: HashMap<WlSurface, PopupRecord>,
    grab: Option<(WlSurface, PopupGrab<LingxiState>)>,
}
impl PopupPolicy {
    pub fn is_grabbed(&self) -> bool {
        self.grab.is_some()
    }
    pub fn grab_root(&self) -> Option<&WlSurface> {
        self.grab.as_ref().map(|(root, _)| root)
    }
    fn roots(&self) -> Vec<WlSurface> {
        // Popup families are small. Resource equality deduplicates their owners
        // without placing liveness-bearing resources into temporary hash sets.
        let mut roots = Vec::new();
        for record in self.records.values() {
            if !roots.contains(&record.root) {
                roots.push(record.root.clone());
            }
        }
        roots
    }
}
impl LingxiState {
    /// Resolve input ownership without treating popup/subsurface commits as root-window maps.
    pub(crate) fn surface_root(&self, surface: &WlSurface) -> WlSurface {
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        self.popups
            .records
            .get(&root)
            .map(|record| record.root.clone())
            .unwrap_or(root)
    }
    pub(crate) fn surface_window(&self, surface: &WlSurface) -> Option<Window> {
        self.window_for_surface(&self.surface_root(surface))
    }
    fn root_visible(&self, root: &WlSurface) -> bool {
        if !root.is_alive() || self.locked {
            return false;
        }
        if let Some(window) = self.window_for_surface(root) {
            return self.is_presented(&window);
        }
        self.space.outputs().any(|output| {
            layer_map_for_output(output)
                .layers()
                .any(|layer| layer.wl_surface() == root)
        })
    }
    /// Positioners use parent window-geometry coordinates, not buffer coordinates.
    fn popup_parent_origin(&self, parent: &WlSurface) -> Option<Point<i32, Logical>> {
        let mut surface = parent.clone();
        let mut offset = Point::<i32, Logical>::from((0, 0));
        for _ in 0..=self.popups.records.len() {
            if let Some(record) = self.popups.records.get(&surface) {
                offset += with_states(record.surface.wl_surface(), |states| {
                    states
                        .data_map
                        .get::<XdgPopupSurfaceData>()
                        .unwrap()
                        .lock()
                        .unwrap()
                        .current
                        .geometry
                        .loc
                });
                surface = record.surface.get_parent_surface()?;
                continue;
            }
            if let Some(window) = self.window_for_surface(&surface) {
                return self
                    .space
                    .element_location(&window)
                    .map(|location| location + offset);
            }
            for output in self.space.outputs() {
                let map = layer_map_for_output(output);
                if let Some(layer) = map.layers().find(|layer| layer.wl_surface() == &surface) {
                    return map
                        .layer_geometry(layer)
                        .map(|geometry| output.current_location() + geometry.loc + offset);
                }
            }
            return None;
        }
        None
    }
    fn popup_geometry(
        &self,
        popup: &PopupSurface,
        positioner: PositionerState,
    ) -> Rectangle<i32, Logical> {
        let Some(parent) = popup.get_parent_surface() else {
            return positioner.get_geometry();
        };
        let Some(origin) = self.popup_parent_origin(&parent) else {
            return positioner.get_geometry();
        };
        let root = self.surface_root(&parent);
        let anchor = self.popup_parent_origin(&root).unwrap_or(origin);
        let output = self.output_for_surface(&root).or_else(|| {
            self.space
                .outputs()
                .find(|output| {
                    self.space
                        .output_geometry(output)
                        .is_some_and(|geometry| geometry.contains(anchor))
                })
                .or_else(|| self.current_output())
        });
        let Some(output) = output else {
            return positioner.get_geometry();
        };
        let mut bounds = layer_map_for_output(output).non_exclusive_zone();
        bounds.loc += self.space.output_geometry(output).unwrap_or_default().loc - origin;
        positioner.get_unconstrained_geometry(bounds)
    }
    pub(crate) fn register_popup(&mut self, popup: PopupSurface, positioner: PositionerState) {
        let kind = PopupKind::Xdg(popup.clone());
        // Layer-shell attaches its parent in a subsequent get_popup request.
        if popup.get_parent_surface().is_none() {
            return;
        }
        let Ok(root) = find_popup_root_surface(&kind) else {
            popup.send_popup_done();
            return;
        };
        if !self.root_visible(&root) {
            popup.send_popup_done();
            return;
        }
        let geometry = self.popup_geometry(&popup, positioner);
        if let Err(error) = self.popup_manager.track_popup(kind) {
            tracing::warn!("popup registration failed: {error}");
            popup.send_popup_done();
            return;
        }
        popup.with_pending_state(|pending| {
            pending.positioner = positioner;
            pending.geometry = geometry;
        });
        self.popups.records.insert(
            popup.wl_surface().clone(),
            PopupRecord {
                surface: popup.clone(),
                root,
                positioner,
                geometry,
            },
        );
        let _ = popup.send_configure();
        self.mark_dirty();
    }
    pub(crate) fn reposition_popup(
        &mut self,
        popup: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        let geometry = self.popup_geometry(&popup, positioner);
        if let Some(record) = self.popups.records.get_mut(popup.wl_surface()) {
            record.positioner = positioner;
            record.geometry = geometry;
        }
        popup.with_pending_state(|pending| {
            pending.positioner = positioner;
            pending.geometry = geometry;
        });
        // send_repositioned already sends the popup + xdg_surface configure pair.
        popup.send_repositioned(token);
        self.mark_dirty();
    }
    pub(crate) fn grab_popup(&mut self, popup: PopupSurface, seat: WlSeat, serial: Serial) {
        if self.locked
            || self.input_paused
            || self.controls.mode != crate::input::controls::Mode::Normal
            || self.controls.gesture.is_some()
        {
            popup.send_popup_done();
            return;
        }
        if smithay::input::Seat::<Self>::from_resource(&seat).as_ref() != Some(&self.seat) {
            popup.send_popup_done();
            return;
        }
        let Some(root) = self
            .popups
            .records
            .get(popup.wl_surface())
            .map(|record| record.root.clone())
        else {
            return;
        };
        let valid_event = self.input_serials.surface(serial).is_some_and(|surface| {
            surface.is_alive()
                && surface.same_client_as(&popup.wl_surface().id())
                && self.surface_root(surface) == root
        });
        let nested = self.popups.grab.as_ref().is_some_and(|(owner, grab)| {
            *owner == root && (grab.serial() == serial || grab.previous_serial() == Some(serial))
        });
        let focused_owner = self
            .seat
            .get_pointer()
            .and_then(|pointer| pointer.current_focus())
            .is_some_and(|surface| self.surface_root(&surface) == root);
        let keyboard_owner = self
            .seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus())
            .is_some_and(|surface| self.surface_root(&surface) == root);
        if !self.root_visible(&root)
            || (!valid_event && !nested)
            || (!focused_owner && !keyboard_owner)
        {
            self.dismiss_popup_root(&root);
            return;
        }
        let grab = match self.popup_manager.grab_popup::<Self>(
            root.clone().into(),
            PopupKind::Xdg(popup),
            &self.seat,
            serial,
        ) {
            Ok(grab) => grab,
            Err(error) => {
                tracing::warn!("popup grab denied: {error}");
                return;
            }
        };
        self.popups.grab = Some((root, grab.clone()));
        self.refresh_input_method(); // Suspend only the input-method grab before installing popup grabs.
        self.set_keyboard_focus_with_selection(grab.current_grab().map(Into::into), serial);
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
        self.mark_dirty();
    }
    fn release_popup_grabs(&mut self) {
        if let Some(keyboard) = self.seat.get_keyboard() {
            if keyboard
                .with_grab(|_, grab| grab.is::<PopupKeyboardGrab<Self>>())
                .unwrap_or(false)
            {
                keyboard.unset_grab(self);
            }
        }
        if let Some(pointer) = self.seat.get_pointer() {
            if pointer
                .with_grab(|_, grab| grab.is::<PopupPointerGrab<Self>>())
                .unwrap_or(false)
            {
                pointer.unset_grab(
                    self,
                    SERIAL_COUNTER.next_serial(),
                    self.start_time.elapsed().as_millis() as u32,
                );
            }
        }
    }
    pub(crate) fn dismiss_popup_root(&mut self, root: &WlSurface) {
        let active = self
            .popups
            .grab
            .as_ref()
            .is_some_and(|(owner, _)| owner == root);
        if active {
            if let Some((_, mut grab)) = self.popups.grab.take() {
                grab.ungrab(PopupUngrabStrategy::All);
            }
        }
        let remaining = PopupManager::popups_for_surface(root)
            .map(|(popup, _)| popup)
            .collect::<Vec<_>>();
        for popup in remaining {
            if popup.wl_surface().is_alive() {
                let _ = PopupManager::dismiss_popup(root, &popup);
            }
        }
        self.popups.records.retain(|_, record| &record.root != root);
        if active {
            self.release_popup_grabs();
            if self.root_visible(root) {
                self.set_keyboard_focus_with_selection(
                    Some(root.clone()),
                    SERIAL_COUNTER.next_serial(),
                );
            } else {
                self.restore_workspace_focus();
            }
        }
        self.mark_dirty();
    }
    pub(crate) fn dismiss_all_popups(&mut self) {
        let roots = self.popups.roots();
        for root in roots {
            self.dismiss_popup_root(&root);
        }
    }
    pub(crate) fn popup_outside_click(&mut self) -> bool {
        let Some((root, _)) = &self.popups.grab else {
            return false;
        };
        let root = root.clone();
        let inside = self
            .surface_under(self.pointer_location)
            .is_some_and(|(mut surface, _)| {
                while let Some(parent) = get_parent(&surface) {
                    surface = parent;
                }
                self.popups
                    .records
                    .get(&surface)
                    .is_some_and(|record| record.root == root)
            });
        if inside {
            return false;
        }
        self.dismiss_popup_root(&root);
        true
    }
    pub(crate) fn popup_destroyed(&mut self, popup: &PopupSurface) {
        self.popups.records.remove(popup.wl_surface());
        self.popup_manager.cleanup();
        self.cleanup_popups();
    }
    pub(crate) fn cleanup_popups(&mut self) {
        self.popups
            .records
            .retain(|_, record| record.surface.alive());
        let hidden = self
            .popups
            .roots()
            .into_iter()
            .filter(|root| !self.root_visible(root))
            .collect::<Vec<_>>();
        for root in hidden {
            self.dismiss_popup_root(&root);
        }
        if let Some((root, grab)) = self.popups.grab.as_ref() {
            let root = root.clone();
            let focus = grab.current_grab();
            let surface_focus: Option<WlSurface> = focus.clone().map(Into::into);
            if !self.root_visible(&root)
                || surface_focus.as_ref() == Some(&root)
                || grab.has_ended()
            {
                self.popups.grab = None;
                self.release_popup_grabs();
                if self.root_visible(&root) {
                    self.set_keyboard_focus_with_selection(
                        Some(root),
                        SERIAL_COUNTER.next_serial(),
                    );
                } else {
                    self.restore_workspace_focus();
                }
                self.mark_dirty();
            } else if let Some(keyboard) = self.seat.get_keyboard() {
                if keyboard.current_focus() != focus {
                    self.set_keyboard_focus_with_selection(
                        surface_focus,
                        SERIAL_COUNTER.next_serial(),
                    );
                }
            }
        }
        let reactive = self
            .popups
            .records
            .values()
            .filter(|record| record.positioner.reactive)
            .map(|record| (record.surface.clone(), record.positioner, record.geometry))
            .collect::<Vec<_>>();
        for (popup, positioner, old) in reactive {
            let geometry = self.popup_geometry(&popup, positioner);
            if geometry != old {
                popup.with_pending_state(|pending| pending.geometry = geometry);
                let _ = popup.send_pending_configure();
                if let Some(record) = self.popups.records.get_mut(popup.wl_surface()) {
                    record.geometry = geometry;
                }
                self.mark_dirty();
            }
        }
    }
}
