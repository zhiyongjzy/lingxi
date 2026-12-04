//! Bounded provenance for input events actually forwarded to Wayland clients.
use smithay::{reexports::wayland_server::protocol::wl_surface::WlSurface, utils::Serial};
use std::collections::VecDeque;

#[derive(Default)]
pub struct InputSerials {
    events: VecDeque<(Serial, WlSurface, std::time::Instant)>,
}
impl InputSerials {
    pub fn record(&mut self, serial: Serial, surface: Option<WlSurface>) {
        if let Some(surface) = surface {
            self.events
                .push_back((serial, surface, std::time::Instant::now()));
            while self.events.len() > 32 {
                self.events.pop_front();
            }
        }
    }
    pub fn surface(&self, serial: Serial) -> Option<&WlSurface> {
        self.events
            .iter()
            .rev()
            .find(|(value, _, _)| *value == serial)
            .map(|(_, surface, _)| surface)
    }
    pub fn recent_surface(&self, serial: Serial, age: std::time::Duration) -> Option<&WlSurface> {
        self.events
            .iter()
            .rev()
            .find(|(value, _, time)| *value == serial && time.elapsed() < age)
            .map(|(_, surface, _)| surface)
    }
    pub fn clear(&mut self) {
        self.events.clear();
    }
}
