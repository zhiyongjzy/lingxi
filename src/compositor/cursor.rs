//! Logical cursor state. Rendering resources belong to renderer::cursor.
use super::LingxiState;
use crate::input::controls::{GestureKind, Mode};
use smithay::input::pointer::{CursorIcon, CursorImageStatus};
use smithay::reexports::wayland_server::Resource;

#[derive(Debug)]
pub struct CursorState {
    requested: CursorImageStatus,
}
impl Default for CursorState {
    fn default() -> Self {
        Self {
            requested: CursorImageStatus::default_named(),
        }
    }
}
impl CursorState {
    pub fn requested(&self) -> &CursorImageStatus {
        &self.requested
    }
    fn set(&mut self, requested: CursorImageStatus) -> bool {
        let changed = self.requested != requested;
        self.requested = requested;
        changed
    }
}
impl LingxiState {
    pub(crate) fn request_cursor(&mut self, requested: CursorImageStatus) {
        // A surface's hotspot can change even when its resource stays the same.
        let surface = matches!(requested, CursorImageStatus::Surface(_));
        if self.cursor.set(requested) || surface {
            if let CursorImageStatus::Surface(surface) = self.cursor.requested().clone() {
                self.update_surface_preferences(&surface);
            }
            self.mark_dirty();
        }
    }
    pub fn effective_cursor(&self) -> CursorImageStatus {
        if self.locked {
            return CursorImageStatus::Hidden;
        }
        if self.controls.mode == Mode::Capture {
            return CursorImageStatus::Named(self.capture_cursor_icon());
        }
        if self.showing_desktop() && self.pointer_projection.is_none() {
            return CursorImageStatus::default_named();
        }
        if let Some(gesture) = &self.controls.gesture {
            return CursorImageStatus::Named(match gesture.kind {
                GestureKind::Move => CursorIcon::Grabbing,
                GestureKind::Resize if gesture.edges.0 == gesture.edges.1 => CursorIcon::NwseResize,
                GestureKind::Resize => CursorIcon::NeswResize,
            });
        }
        if matches!(self.controls.mode, Mode::Help(_) | Mode::Quit) {
            return CursorImageStatus::default_named();
        }
        if self.notification_owns_pointer() {
            return if self.notification_hit().is_some_and(|hit| hit.id.is_some())
                || self
                    .notifications
                    .pressed
                    .values()
                    .any(|hit| hit.id.is_some())
            {
                CursorImageStatus::Named(CursorIcon::Pointer)
            } else {
                CursorImageStatus::default_named()
            };
        }
        match self.cursor.requested() {
            CursorImageStatus::Surface(surface) if !surface.is_alive() => {
                CursorImageStatus::default_named()
            }
            requested => requested.clone(),
        }
    }
    pub(crate) fn tick_cursor(&mut self) {
        if matches!(self.cursor.requested(), CursorImageStatus::Surface(surface) if !surface.is_alive())
        {
            self.request_cursor(CursorImageStatus::default_named());
        }
        let status = self.effective_cursor();
        let changed = self.scene_cache.cursor.borrow_mut().tick(
            &status,
            self.config.general.cursor_size,
            self.start_time.elapsed(),
        );
        if changed {
            self.mark_dirty();
        }
    }
}
