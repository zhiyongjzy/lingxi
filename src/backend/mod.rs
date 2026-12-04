//! 灵犀后端抽象 — Winit (开发) / DRM+KMS (生产)

pub(crate) mod dmabuf;
pub mod drm_backend;
mod drm_outputs;
pub(crate) mod frame;
pub mod headless_backend;
mod output_lifecycle;
pub(crate) mod runtime;
mod session_environment;
pub mod winit_backend;
