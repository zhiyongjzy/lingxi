//! Explicit executable authorization, independent of who starts the input method.
use super::LingxiState;
use smithay::{
    desktop::utils::bbox_from_surface_tree,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
    wayland::{input_method::InputMethodKeyboardGrab, text_input::TextInputSeat},
};
use std::os::unix::net::UnixStream;
#[derive(Debug, Default)]
pub struct InputMethodPolicy(crate::security::ExecutablePolicy);
impl InputMethodPolicy {
    pub fn from_paths(paths: &[String]) -> Result<Self, String> {
        crate::security::ExecutablePolicy::from_paths(paths, "input_method.trusted_executables")
            .map(Self)
    }
    pub(crate) fn authorizes(&self, stream: &UnixStream) -> bool {
        self.0.authorizes(stream)
    }
}

impl LingxiState {
    pub(crate) fn input_method_active(&self) -> bool {
        if self.locked
            || self.input_paused
            || self.popups.is_grabbed()
            || self.controls.ime_suspended_for_super
            || self.controls.mode != crate::input::controls::Mode::Normal
        {
            return false;
        }
        let mut active = false;
        self.seat
            .text_input()
            .with_active_text_input(|_, _| active = true);
        active
    }
    pub(crate) fn set_text_input_focus(&mut self, focused: Option<WlSurface>) {
        let focused = if self.locked
            || self.input_paused
            || self.popups.is_grabbed()
            || self.controls.ime_suspended_for_super
            || self.controls.mode != crate::input::controls::Mode::Normal
        {
            None
        } else {
            focused
        };
        let text_input = self.seat.text_input();
        if text_input.focus() == focused {
            return;
        }
        // Leave clears the previous active instance before changing clients.
        text_input.leave();
        text_input.set_focus(focused.clone());
        if focused.is_some() {
            text_input.enter();
        }
        self.ime_popup = None;
        self.mark_dirty();
    }
    pub(crate) fn refresh_input_method(&mut self) {
        if let Some(keyboard) = self.seat.get_keyboard() {
            self.controls
                .observe_super_shortcut(&keyboard.modifier_state());
        }
        let focus = self
            .seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus());
        self.set_text_input_focus(focus.map(Into::into));
        if !self.input_method_active() {
            if let Some(keyboard) = self.seat.get_keyboard() {
                // Only remove this grab type; application popup grabs remain.
                if keyboard
                    .with_grab(|_, grab| grab.is::<InputMethodKeyboardGrab>())
                    .unwrap_or(false)
                {
                    keyboard.unset_grab(self);
                }
            }
        }
    }
    /// Cursor rectangles are surface-local. Resolve the parent's current origin
    /// every frame so floating moves and animations also move the candidates.
    pub(crate) fn input_popup_location(&self) -> Option<Point<i32, Logical>> {
        if !self.input_method_active() {
            return None;
        }
        let popup = self.ime_popup.as_ref().filter(|popup| popup.alive())?;
        let parent = popup.get_parent()?;
        let base = if let Some(window) = self
            .window_for_surface(&parent.surface)
            .filter(|w| self.is_presented(w))
        {
            self.window_surface_origin(&window)?
        } else {
            let mut origin = None;
            for output in self.space.outputs() {
                let map = smithay::desktop::layer_map_for_output(output);
                if let Some(layer) = map
                    .layers()
                    .find(|layer| layer.wl_surface() == &parent.surface)
                {
                    origin = map
                        .layer_geometry(layer)
                        .map(|geo| output.current_location() + geo.loc);
                    break;
                }
            }
            origin?
        };
        let cursor = popup.text_input_rectangle();
        let bbox = bbox_from_surface_tree(popup.wl_surface(), (0, 0));
        if bbox.size.w <= 0 || bbox.size.h <= 0 {
            return None;
        }
        let output = self.output_for_surface(&parent.surface)?;
        let screen = self.space.output_geometry(output)?;
        let x = (base.x + cursor.loc.x).clamp(
            screen.loc.x,
            screen.loc.x + (screen.size.w - bbox.size.w).max(0),
        );
        let below = base.y + cursor.loc.y + cursor.size.h + 4;
        let y = if below + bbox.size.h <= screen.loc.y + screen.size.h {
            below
        } else {
            base.y + cursor.loc.y - bbox.size.h - 4
        };
        let y = y.clamp(
            screen.loc.y,
            screen.loc.y + (screen.size.h - bbox.size.h).max(0),
        );
        Some(Point::from((x, y)) - bbox.loc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authorization_uses_actual_executable_and_does_not_accept_another_program() {
        let (server, _) = UnixStream::pair().unwrap();
        assert!(!InputMethodPolicy::default().authorizes(&server));
        let this = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            InputMethodPolicy::from_paths(&[this])
                .unwrap()
                .authorizes(&server)
        );
        assert!(
            !InputMethodPolicy::from_paths(&["/usr/bin/true".into()])
                .unwrap()
                .authorizes(&server)
        );
        assert!(InputMethodPolicy::from_paths(&["feibai".into()]).is_err());
        assert!(InputMethodPolicy::from_paths(&["/does/not/exist/feibai".into()]).is_err());
    }
}
