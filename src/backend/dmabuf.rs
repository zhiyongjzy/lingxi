//! Client buffer capabilities belong to the active renderer, not to an output
//! connector or a GPU chosen by scanning the machine. All backends publish them
//! here so nested and render-node sessions follow the same allocation contract.
use smithay::{
    backend::{
        allocator::format::FormatSet,
        drm::{DrmNode, NodeType},
        egl::EGLDevice,
        renderer::{ImportDma, gles::GlesRenderer},
    },
    reexports::wayland_server::DisplayHandle,
    wayland::dmabuf::DmabufFeedbackBuilder,
};
use tracing::{info, warn};

use crate::compositor::LingxiState;

enum DeviceQuery {
    Hardware(libc::dev_t),
    Software,
    Unavailable,
}

fn main_device(query: DeviceQuery, bound_gbm_device: Option<libc::dev_t>) -> Option<libc::dev_t> {
    match query {
        DeviceQuery::Hardware(device) => Some(device),
        // An explicitly identified software renderer must never advertise the
        // hardware node that happened to be used to construct its EGL display.
        DeviceQuery::Software => None,
        DeviceQuery::Unavailable => bound_gbm_device,
    }
}

fn render_device(node: DrmNode) -> libc::dev_t {
    node.node_with_type(NodeType::Render)
        .and_then(Result::ok)
        .unwrap_or(node)
        .dev_id()
}

pub(crate) struct DmabufCapabilities {
    formats: FormatSet,
    main_device: Option<libc::dev_t>,
}

impl DmabufCapabilities {
    /// `bound_gbm_node` is allowed only when this renderer's EGL display was
    /// constructed from that exact GBM device. Nested Winit supplies `None`.
    pub(crate) fn for_renderer(renderer: &GlesRenderer, bound_gbm_node: Option<DrmNode>) -> Self {
        let query = match EGLDevice::device_for_display(renderer.egl_context().display()) {
            Ok(device) if device.is_software() => {
                warn!("EGL renderer is software; no hardware DMA-BUF feedback will be advertised");
                DeviceQuery::Software
            }
            Ok(device) => match device.try_get_render_node() {
                Ok(Some(node)) => DeviceQuery::Hardware(render_device(node)),
                result => {
                    warn!(?result, "EGL device has no usable DRM node");
                    DeviceQuery::Unavailable
                }
            },
            Err(error) => {
                warn!(%error, "EGL device query unavailable");
                DeviceQuery::Unavailable
            }
        };
        Self {
            // Clients submit buffers for sampling, not for use as our output
            // render targets. Keep external-only formats and their modifiers.
            formats: renderer.dmabuf_formats(),
            main_device: main_device(query, bound_gbm_node.map(render_device)),
        }
    }

    pub(crate) fn register(
        self,
        state: &mut LingxiState,
        display: &DisplayHandle,
    ) -> std::io::Result<()> {
        let format_count = self.formats.iter().count();
        state.capture.protocol.device = self.main_device;
        if format_count == 0 {
            info!("Renderer cannot import DMA-BUF; clients may use wl_shm");
            return Ok(());
        }
        let global = if let Some(device) = self.main_device {
            // No scanout tranche: the current backends always composite client
            // buffers. Smithay also supplies this default for surface feedback
            // and sends its main tranche to clients binding protocol v3.
            let feedback = DmabufFeedbackBuilder::new(device, self.formats).build()?;
            let global = state
                .dmabuf_state
                .create_global_with_default_feedback::<LingxiState>(display, &feedback);
            info!(
                main_device = device,
                format_count, "DMA-BUF device feedback enabled"
            );
            global
        } else {
            // Some software or older nested EGL implementations can import
            // DMA-BUF without exposing a DRM device. Preserve that capability
            // with v3, but never fabricate a main_device or select another GPU.
            warn!(
                format_count,
                "No renderer DRM device; DMA-BUF v3 compatibility mode (no device feedback)"
            );
            state
                .dmabuf_state
                .create_global::<LingxiState>(display, self.formats)
        };
        state.dmabuf_global = Some(global);
        Ok(())
    }
}

#[cfg(test)]
#[path = "dmabuf_tests.rs"]
mod tests;
