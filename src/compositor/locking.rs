//! Native lock protection boundary for input, windows, capture and selections.
use super::LingxiState;
impl LingxiState {
    pub(crate) fn protect_session(&mut self) {
        self.invalidate_activation();
        self.dismiss_all_popups();
        self.input_serials.clear();
        self.cancel_pointer_gesture();
        self.finish_switcher();
        self.end_input_mode();
        if self.locked {
            return;
        }
        self.locked = true;
        self.protect_clipboard();
        self.request_cursor(smithay::input::pointer::CursorImageStatus::default_named());
        self.end_drag();
        self.ime_popup = None;
        self.native_lock.cancel();
        self.native_lock.error = None;
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
        }
        self.set_keyboard_focus_with_selection(None, smithay::utils::SERIAL_COUNTER.next_serial());
        self.clear_pointer_focus();
        // Keep Space's window positions; the locked scene hides every ordinary
        // surface and input is intercepted before client delivery.
        self.mark_dirty();
    }
}
