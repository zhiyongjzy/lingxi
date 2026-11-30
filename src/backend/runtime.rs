//! Protocol/event-loop data shared by nested and offscreen backends.
use crate::compositor::{ClientState, LingxiState};
use smithay::{reexports::wayland_server::Display, wayland::compositor::CompositorClientState};

pub struct CompositorData {
    pub state: LingxiState,
    pub display: Display<LingxiState>,
}

pub fn accept_client(display: &Display<LingxiState>, stream: std::os::unix::net::UnixStream) {
    if let Err(error) = display.handle().insert_client(
        stream,
        std::sync::Arc::new(ClientState {
            compositor_state: CompositorClientState::default(),
        }),
    ) {
        tracing::warn!("client connection rejected: {error}");
    }
}
