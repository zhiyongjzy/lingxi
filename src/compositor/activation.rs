//! Activation credentials are input provenance, not client-controlled focus.
use super::LingxiState;
use smithay::{
    delegate_xdg_activation,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::SERIAL_COUNTER,
    wayland::xdg_activation::{
        XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
    },
};
use std::time::{Duration, Instant};
const TOKEN_LIFETIME: Duration = Duration::from_secs(5);
const MAX_TOKENS: usize = 64;

impl LingxiState {
    fn activation_allowed(&self) -> bool {
        !self.locked
            && !self.input_paused
            && self.controls.mode == crate::input::controls::Mode::Normal
            && self.controls.gesture.is_none()
            && self.outputs.primary_id().is_some()
    }
    pub(crate) fn invalidate_activation(&mut self) {
        self.activation_state.retain_tokens(|_, _| false);
        for record in self.by_surface.values_mut() {
            record.policy.pending_activation = None;
        }
    }
    fn prune_activation_tokens(&mut self) {
        let now = Instant::now();
        self.activation_state.retain_tokens(|_, data| {
            now.saturating_duration_since(data.timestamp) < TOKEN_LIFETIME
        });
    }
    pub(crate) fn launch_activation_token(&mut self) -> Option<String> {
        if !self.activation_allowed() {
            return None;
        }
        self.prune_activation_tokens();
        if self.activation_state.tokens().count() >= MAX_TOKENS {
            return None;
        }
        let (token, _) = self.activation_state.create_external_token(None);
        Some(token.clone().into())
    }
    pub(crate) fn complete_window_activation(&mut self, window: &smithay::desktop::Window) {
        let pending = self
            .window_policy_mut(window)
            .and_then(|p| p.pending_activation.take());
        let Some(time) = pending else {
            return;
        };
        if !self.activation_allowed() || time.elapsed() >= TOKEN_LIFETIME || !self.is_mapped(window)
        {
            return;
        }
        let Some(workspace) = self.workspace_of(window) else {
            return;
        };
        if self.output_for_window(window).is_none() {
            return;
        }
        self.switch_workspace(workspace);
        self.set_keyboard_focus_with_selection(
            window.toplevel().map(|top| top.wl_surface().clone()),
            SERIAL_COUNTER.next_serial(),
        );
        self.raise_window(window);
        self.mark_dirty();
    }
}
impl XdgActivationHandler for LingxiState {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation_state
    }
    fn token_created(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        self.prune_activation_tokens();
        if !self.activation_allowed() || self.activation_state.tokens().count() >= MAX_TOKENS {
            return false;
        }
        let Some((serial, seat)) = &data.serial else {
            return false;
        };
        if smithay::input::Seat::<Self>::from_resource(seat).as_ref() != Some(&self.seat) {
            return false;
        }
        let Some(source) = self.input_serials.recent_surface(*serial, TOKEN_LIFETIME) else {
            return false;
        };
        if !source.is_alive() || source.client().map(|client| client.id()) != data.client_id {
            return false;
        }
        if data.surface.as_ref().is_some_and(|surface| {
            !surface.is_alive() || self.surface_root(surface) != self.surface_root(source)
        }) {
            return false;
        }
        // A token is minted while its source owns keyboard focus. It may then
        // outlive a launcher popup, but cannot originate from a background peer.
        self.seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus())
            .is_some_and(|focus| focus.client().map(|client| client.id()) == data.client_id)
    }
    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        // A failed request consumes the token too; it cannot be replayed after
        // a lock, modal overlay, or expiry ends.
        self.activation_state.remove_token(&token);
        if !self.activation_allowed() || data.timestamp.elapsed() >= TOKEN_LIFETIME {
            return;
        }
        let Some(window) = self.window_for_surface(&surface) else {
            return;
        };
        self.window_policy_mut(&window).unwrap().pending_activation = Some(data.timestamp);
        if self.is_mapped(&window) {
            self.complete_window_activation(&window);
        }
    }
}
delegate_xdg_activation!(LingxiState);
