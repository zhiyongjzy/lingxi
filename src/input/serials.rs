//! Bounded provenance for input events actually forwarded to Wayland clients.
use smithay::{reexports::wayland_server::protocol::wl_surface::WlSurface, utils::Serial};
use std::collections::VecDeque;

#[derive(Default)]
pub struct InputSerials {
    events: VecDeque<(Serial, WlSurface)>,
}
impl InputSerials {
    pub fn record(&mut self, serial: Serial, surface: Option<WlSurface>) {
        if let Some(surface) = surface {
            self.events.push_back((serial, surface));
            while self.events.len() > 32 {
                self.events.pop_front();
            }
        }
    }
    pub fn surface(&self, serial: Serial) -> Option<&WlSurface> {
        self.events
            .iter()
            .rev()
            .find(|(value, _)| *value == serial)
            .map(|(_, surface)| surface)
    }
    pub fn clear(&mut self) {
        self.events.clear();
    }
}
