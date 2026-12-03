//! 灵犀后端抽象 — Winit (开发) / DRM+KMS (生产)

pub(crate) mod dmabuf;
pub mod drm_backend;
pub(crate) mod frame;
pub mod headless_backend;
pub(crate) mod runtime;
pub mod winit_backend;
