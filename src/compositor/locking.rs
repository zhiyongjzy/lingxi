//! Shared protection boundary and the explicitly selected legacy PAM experiment.
//! External ownership and presentation are managed by session_lock.

use super::LingxiState;

struct WakeOnExit(smithay::reexports::calloop::LoopSignal);
impl Drop for WakeOnExit {
    fn drop(&mut self) {
        self.0.wakeup();
    }
}

impl LingxiState {
    pub fn begin_internal_lock(&mut self) {
        if self.locked {
            return;
        }
        self.protect_session();
    }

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
        crate::auth::erase_password(&mut self.password_input);
        self.password_error = None;
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
        }
        self.set_keyboard_focus_with_selection(None, smithay::utils::SERIAL_COUNTER.next_serial());
        self.clear_pointer_focus();
        // Keep Space's window positions; the locked scene hides every ordinary
        // surface and input is intercepted before client delivery.
        self.mark_dirty();
    }

    pub fn submit_password(&mut self) {
        if !self.locked || self.session_lock.active || self.auth_pending.is_some() {
            return;
        }
        let mut password = std::mem::take(&mut self.password_input);
        let (sender, receiver) = std::sync::mpsc::channel();
        let wake = WakeOnExit(self.loop_signal.clone());
        match std::thread::Builder::new()
            .name("lingxi-pam".into())
            .spawn(move || {
                let _wake = wake;
                // Drop the channel sender before the wake guard, including on
                // unwind, so the receiver observes a result or disconnection.
                let result_sender = sender;
                let result = crate::auth::verify_password(&password);
                crate::auth::erase_password(&mut password);
                let _ = result_sender.send(result);
            }) {
            Ok(_) => self.auth_pending = Some(receiver),
            Err(error) => {
                self.password_error = Some(format!("Authentication unavailable: {error}"))
            }
        }
        self.mark_dirty();
    }

    pub fn poll_authentication(&mut self) {
        let result = self
            .auth_pending
            .as_ref()
            .map(|receiver| receiver.try_recv());
        let result = match result {
            Some(Ok(result)) => result,
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                Err("Authentication unavailable".into())
            }
            _ => return,
        };
        self.auth_pending = None;
        if !self.locked || self.session_lock.active {
            return;
        }
        crate::auth::erase_password(&mut self.password_input);
        match result {
            Ok(()) => {
                self.locked = false;
                self.password_error = None;
                self.relayout();
                self.restore_workspace_focus();
            }
            Err(_) => self.password_error = Some("Authentication failed".into()),
        }
        self.mark_dirty();
    }
}
