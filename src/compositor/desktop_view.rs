//! Temporary presentation state. Window ownership, layouts and Space mappings
//! are retained; rendering, input and capture share the same visibility policy.
use super::{LingxiState, WindowId, outputs::OutputId};
use smithay::{desktop::Window, utils::SERIAL_COUNTER};

pub(crate) struct DesktopView {
    focus: Option<WindowId>,
    output: Option<OutputId>,
}
impl LingxiState {
    pub(crate) fn showing_desktop(&self) -> bool {
        self.desktop_view.is_some()
    }

    /// Structural visibility is used for layout/lifecycle; presentation adds
    /// this temporary filter without removing windows from their workspaces.
    pub(crate) fn is_presented(&self, window: &Window) -> bool {
        !self.showing_desktop() && self.is_visible(window)
    }
    pub(crate) fn presented_windows(&self) -> Vec<Window> {
        if self.showing_desktop() {
            Vec::new()
        } else {
            self.visible_windows()
        }
    }
    pub(crate) fn toggle_show_desktop(&mut self) {
        if self.locked || self.input_paused {
            return;
        }
        if self.showing_desktop() {
            self.leave_show_desktop();
            return;
        }
        let focus = self.focused_window().and_then(|w| self.window_id(&w));
        let output = self.current_output_id();
        self.cancel_pointer_gesture();
        self.finish_switcher();
        self.end_input_mode();
        self.desktop_view = Some(DesktopView { focus, output });
        self.dismiss_all_popups();
        self.invalidate_activation();
        self.controls.repeat = None;
        self.set_keyboard_focus_with_selection(None, SERIAL_COUNTER.next_serial());
        self.clear_pointer_focus();
        self.mark_dirty();
    }
    pub(crate) fn leave_show_desktop(&mut self) {
        let Some(saved) = self.desktop_view.take() else {
            return;
        };
        if let Some(output) = saved.output.filter(|id| self.outputs.output(*id).is_some()) {
            self.focused_output = Some(output);
        }
        if !self.locked && !self.input_paused {
            let target = saved
                .focus
                .and_then(|id| self.window_by_id(id))
                .filter(|window| self.is_presented(window));
            if let Some(window) = target {
                self.set_keyboard_focus_with_selection(
                    window.toplevel().map(|t| t.wl_surface().clone()),
                    SERIAL_COUNTER.next_serial(),
                );
            } else {
                self.restore_workspace_focus();
            }
            self.clear_pointer_focus();
            self.refresh_pointer_focus();
        }
        self.mark_dirty();
    }
}
