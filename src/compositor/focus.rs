//! Delivered keyboard focus is distinct from its owning managed window.
//! Provenance is recorded here, after any IM grab or virtual-keyboard forwarding.
use super::LingxiState;
use smithay::{
    backend::input::KeyState,
    desktop::PopupKind,
    input::{
        Seat,
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
    },
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{IsAlive, Serial},
    wayland::seat::WaylandFocus,
};
use std::{borrow::Cow, ops::Deref};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardFocus(WlSurface);
impl Deref for KeyboardFocus {
    type Target = WlSurface;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl From<WlSurface> for KeyboardFocus {
    fn from(surface: WlSurface) -> Self {
        Self(surface)
    }
}
impl From<PopupKind> for KeyboardFocus {
    fn from(popup: PopupKind) -> Self {
        Self(popup.wl_surface().clone())
    }
}
impl From<KeyboardFocus> for WlSurface {
    fn from(focus: KeyboardFocus) -> Self {
        focus.0
    }
}
impl IsAlive for KeyboardFocus {
    fn alive(&self) -> bool {
        self.0.is_alive()
    }
}
impl WaylandFocus for KeyboardFocus {
    fn wl_surface(&self) -> Option<Cow<'_, WlSurface>> {
        Some(Cow::Borrowed(&self.0))
    }
}
impl KeyboardTarget<LingxiState> for KeyboardFocus {
    fn enter(
        &self,
        seat: &Seat<LingxiState>,
        state: &mut LingxiState,
        keys: Vec<KeysymHandle<'_>>,
        serial: Serial,
    ) {
        KeyboardTarget::enter(&self.0, seat, state, keys, serial);
    }
    fn leave(&self, seat: &Seat<LingxiState>, state: &mut LingxiState, serial: Serial) {
        KeyboardTarget::leave(&self.0, seat, state, serial);
    }
    fn key(
        &self,
        seat: &Seat<LingxiState>,
        state: &mut LingxiState,
        key: KeysymHandle<'_>,
        pressed: KeyState,
        serial: Serial,
        time: u32,
    ) {
        state.input_serials.record(serial, Some(self.0.clone()));
        KeyboardTarget::key(&self.0, seat, state, key, pressed, serial, time);
    }
    fn modifiers(
        &self,
        seat: &Seat<LingxiState>,
        state: &mut LingxiState,
        modifiers: ModifiersState,
        serial: Serial,
    ) {
        KeyboardTarget::modifiers(&self.0, seat, state, modifiers, serial);
    }
}
