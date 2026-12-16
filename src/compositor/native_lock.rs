//! Internal lock presentation and one isolated authentication attempt.
use super::LingxiState;
use crate::auth::process::{Attempt, Outcome, Password, Process};
use std::{
    process::Child,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
pub(crate) struct NativeLock {
    pub password: Password,
    pub error: Option<String>,
    pub auth: Option<Process>,
    pub expected: Option<Attempt>,
    pub retiring: Vec<Child>,
    serial: u64,
    pub clock: String,
    clock_deadline: Option<Instant>,
    pub layout: String,
    pub caps_lock: bool,
}
impl NativeLock {
    pub fn busy(&self) -> bool {
        self.expected.is_some()
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.auth
            .as_ref()
            .map(|auth| {
                if auth.fallback_poll {
                    auth.deadline
                        .min(Instant::now() + Duration::from_millis(100))
                } else {
                    auth.deadline
                }
            })
            .into_iter()
            .chain(self.clock_deadline)
            .min()
    }
    pub(super) fn cancel(&mut self) {
        self.expected = None;
        if let Some(auth) = self.auth.take()
            && let Some(child) = auth.stop()
        {
            self.retiring.push(child);
        }
        self.password.clear();
    }
    fn tick_clock(&mut self) -> bool {
        let now = Instant::now();
        if self.clock_deadline.is_some_and(|deadline| now < deadline) {
            return false;
        }
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let seconds = elapsed.as_secs() as libc::time_t;
        let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
        // SAFETY: a valid time value and one writable tm, localtime_r initializes it on success.
        let clock = if unsafe { libc::localtime_r(&seconds, local.as_mut_ptr()) }.is_null() {
            "Locked".into()
        } else {
            let local = unsafe { local.assume_init() };
            format!("{:02}:{:02}", local.tm_hour, local.tm_min)
        };
        let changed = self.clock != clock;
        self.clock = clock;
        self.clock_deadline =
            Some(now + Duration::from_millis(60_000 - (elapsed.as_millis() % 60_000) as u64));
        changed
    }
}
impl Drop for NativeLock {
    fn drop(&mut self) {
        self.cancel();
        for child in &mut self.retiring {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.try_wait();
            }
        }
    }
}
impl LingxiState {
    pub(crate) fn request_lock(&mut self) -> Result<(), String> {
        if !std::path::Path::new("/etc/pam.d")
            .join(&self.config.lock.pam_service)
            .is_file()
        {
            let error = format!(
                "PAM service /etc/pam.d/{} is missing",
                self.config.lock.pam_service
            );
            self.native_lock.error = Some(error.clone());
            tracing::warn!(%error, "Lock request failed");
            return Err(error);
        }
        self.begin_internal_lock();
        Ok(())
    }
    pub(crate) fn lock_snapshot(&self) -> serde_json::Value {
        let ready = if self.locked {
            let view = self.scene_cache.native_lock.borrow();
            self.outputs
                .active_ids()
                .into_iter()
                .filter(|id| view.ready(*id))
                .map(|id| id.0)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let phase = if !self.locked {
            "unlocked"
        } else if self.native_lock.busy() {
            "authenticating"
        } else if self.lock_outputs.confirmed() {
            "locked"
        } else {
            "locking"
        };
        serde_json::json!({
            "backend": "native", "phase": phase, "epoch": self.lock_outputs.epoch,
            "protected": self.locked, "confirmed": self.lock_outputs.confirmed(),
            "client_pid": null, "auth_pid": self.native_lock.auth.as_ref().map(|a| a.pid()),
            "last_error": self.native_lock.error,
            "ready_outputs": ready, "covered_outputs": self.lock_outputs.covered_outputs(),
        })
    }
    pub(crate) fn native_lock_active(&self) -> bool {
        self.locked
    }
    pub fn begin_internal_lock(&mut self) {
        if self.locked {
            return;
        }
        self.native_lock.cancel();
        self.native_lock.error = None;
        self.native_lock.clock_deadline = None;
        self.lock_outputs.begin();
        self.protect_session();
        self.sync_lock_outputs();
        self.refresh_native_lock_keyboard();
        self.native_lock.tick_clock();
        self.mark_dirty();
    }
    pub(crate) fn refresh_native_lock_keyboard(&mut self) {
        if !self.native_lock_active() {
            return;
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            self.native_lock.caps_lock = keyboard.modifier_state().caps_lock;
            self.native_lock.layout = keyboard.with_xkb_state(self, |context| {
                let xkb = context.xkb().lock().unwrap();
                xkb.layout_name(xkb.active_layout()).to_owned()
            });
        }
    }
    pub fn submit_password(&mut self) {
        self.sync_lock_outputs();
        if !self.native_lock_active()
            || !self.lock_outputs.confirmed()
            || self.input_paused
            || self.native_lock.busy()
        {
            return;
        }
        self.poll_authentication();
        if !self.native_lock.retiring.is_empty() {
            self.native_lock.error = Some("Finishing previous authentication; please retry".into());
            self.mark_dirty();
            return;
        }
        let password = std::mem::take(&mut self.native_lock.password);
        self.native_lock.serial = self.native_lock.serial.wrapping_add(1);
        let attempt = Attempt {
            epoch: self.lock_outputs.epoch,
            serial: self.native_lock.serial,
        };
        match Process::spawn(
            attempt,
            &self.config.lock.pam_service,
            password,
            Duration::from_millis(self.config.lock.auth_timeout_ms),
        ) {
            Ok(auth) => {
                self.native_lock.auth = Some(auth);
                self.native_lock.expected = Some(attempt);
                self.native_lock.error = None;
            }
            Err(_) => {
                self.native_lock.error = Some("Cannot start authentication; please retry".into())
            }
        }
        self.mark_dirty();
    }
    pub(crate) fn cancel_native_authentication(&mut self) {
        self.native_lock.cancel();
        self.native_lock.error = None;
        self.mark_dirty();
    }
    pub fn poll_authentication(&mut self) {
        self.native_lock
            .retiring
            .retain_mut(|child| match child.try_wait() {
                Ok(Some(_)) => false,
                Err(error) if error.raw_os_error() == Some(libc::ECHILD) => false,
                _ => true,
            });
        if let Some(auth) = &mut self.native_lock.auth
            && let Some(result) = auth.poll()
        {
            let attempt = auth.attempt;
            if let Some(auth) = self.native_lock.auth.take()
                && let Some(child) = auth.stop()
            {
                self.native_lock.retiring.push(child);
            }
            self.finish_native_authentication(attempt, result);
        }
        if self.native_lock_active() && !self.input_paused && !self.outputs.active_ids().is_empty()
        {
            if self.native_lock.tick_clock() {
                self.mark_dirty();
            }
        } else {
            self.native_lock.clock_deadline = None;
        }
    }
    pub(crate) fn finish_native_authentication(
        &mut self,
        attempt: Attempt,
        result: Result<Outcome, String>,
    ) {
        self.sync_lock_outputs();
        if self.native_lock.expected != Some(attempt) {
            return;
        }
        // A matched completion always ends its attempt, including when display
        // protection disappeared. A discarded result must not leave input busy.
        self.native_lock.expected = None;
        self.native_lock.password.clear();
        if !self.native_lock_active()
            || self.input_paused
            || attempt.epoch != self.lock_outputs.epoch
            || !self.lock_outputs.confirmed()
        {
            self.mark_dirty();
            return;
        }
        match result {
            Ok(Outcome::Authenticated) => {
                // A held native key must not be included in the restored client's enter event.
                if let Some(keyboard) = self.seat.get_keyboard() {
                    let keys = self.controls.pressed.iter().copied().collect::<Vec<_>>();
                    for key in keys {
                        keyboard.input_intercept(
                            self,
                            key,
                            smithay::backend::input::KeyState::Released,
                            |_, _, _| (),
                        );
                    }
                }
                self.locked = false;
                self.lock_outputs.finish();
                self.native_lock.error = None;
                self.native_lock.clock_deadline = None;
                self.relayout();
                self.restore_workspace_focus();
                self.refresh_pointer_focus();
            }
            Ok(Outcome::Rejected) => {
                self.native_lock.error =
                    Some("Incorrect password or authentication temporarily blocked".into())
            }
            Ok(Outcome::AccountDenied) => {
                self.native_lock.error = Some("Account policy prevents unlocking".into())
            }
            Ok(Outcome::Unavailable) => {
                self.native_lock.error = Some("Authentication unavailable; please retry".into())
            }
            Err(error) => self.native_lock.error = Some(error),
        }
        self.mark_dirty();
    }
    pub(crate) fn native_lock_lines(&self) -> Vec<String> {
        let state = if !self.lock_outputs.confirmed() {
            "Securing displays..."
        } else if self.native_lock.busy() {
            "Checking password..."
        } else {
            "Enter password and press Enter"
        };
        vec![
            self.native_lock.clock.clone(),
            "Session locked".into(),
            std::env::var("USER").unwrap_or_default(),
            if self.native_lock.password.is_empty() {
                state.into()
            } else {
                "*".repeat(self.native_lock.password.len().min(24))
            },
            format!(
                "Keyboard: {}{}",
                self.native_lock.layout,
                if self.native_lock.caps_lock {
                    " / CAPS LOCK ON"
                } else {
                    ""
                }
            ),
            self.native_lock
                .error
                .clone()
                .unwrap_or_else(|| "Esc / Ctrl+U: clear or cancel".into()),
        ]
    }
    #[cfg(test)]
    pub(crate) fn test_native_authentication(&mut self, result: Result<(), String>) {
        let attempt = Attempt {
            epoch: self.lock_outputs.epoch,
            serial: self.native_lock.serial + 1,
        };
        self.native_lock.serial = attempt.serial;
        self.native_lock.expected = Some(attempt);
        self.finish_native_authentication(attempt, result.map(|()| Outcome::Authenticated));
    }
}
