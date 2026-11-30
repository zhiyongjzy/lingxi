//! Protocol/event-loop data shared by nested and offscreen backends.
use crate::compositor::{ClientState, LingxiState};
use smithay::reexports::wayland_server::Display;

pub struct CompositorData {
    pub state: LingxiState,
    pub display: Display<LingxiState>,
}

pub fn accept_client(
    state: &LingxiState,
    display: &Display<LingxiState>,
    stream: std::os::unix::net::UnixStream,
) {
    let trusted_input_method = state.input_method_policy.authorizes(&stream);
    if trusted_input_method {
        tracing::info!("authorized configured input method connection");
    }
    if let Err(error) = display.handle().insert_client(
        stream,
        std::sync::Arc::new(ClientState {
            trusted_input_method,
            ..ClientState::default()
        }),
    ) {
        tracing::warn!("client connection rejected: {error}");
    }
}
