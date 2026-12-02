//! Offscreen GPU backend for reproducible client tests over SSH. It opens only a
//! render node: no DRM master, libseat, input devices, modeset or desktop session.
use super::runtime::{CompositorData, accept_client};
use crate::{
    cli::Options,
    compositor::LingxiState,
    config::LingxiConfig,
    renderer::{scene, shaders::LingxiShaders},
};
use smithay::{
    backend::{
        allocator::{Fourcc, gbm::GbmDevice},
        egl::{EGLContext, EGLDisplay},
        renderer::{
            Bind, ExportMem, Offscreen, TextureMapping,
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
        },
    },
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{calloop::EventLoop, wayland_server::Display},
    utils::{DeviceFd, Rectangle, Transform},
    wayland::socket::ListeningSocketSource,
};
use std::{
    error::Error,
    io::Write,
    time::{Duration, Instant},
};

pub fn run(config: LingxiConfig, options: &Options) -> Result<(), Box<dyn Error>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&options.render_node)?;
    let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file)))?;
    // SAFETY: EGL retains the live GBM device; its renderer is used on this thread.
    let egl_display = unsafe { EGLDisplay::new(gbm) }?;
    let context = EGLContext::new(&egl_display)?;
    let mut renderer = unsafe { GlesRenderer::new(context) }?;
    let shaders = LingxiShaders::compile(&mut renderer);
    let mut target: GlesTexture = renderer.create_buffer(Fourcc::Argb8888, options.size.into())?;
    let mut event_loop: EventLoop<CompositorData> = EventLoop::try_new()?;
    let display = Display::<LingxiState>::new()?;
    let mut state = LingxiState::new(&display, event_loop.get_signal(), config);
    let output = Output::new(
        "lingxi-headless".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "lingxi".into(),
            model: "offscreen".into(),
        },
    );
    let mode = Mode {
        size: options.size.into(),
        refresh: 60000,
    };
    output.change_current_state(
        Some(mode),
        Some(Transform::Normal),
        Some(Scale::Integer(1)),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    output.create_global::<LingxiState>(&display.handle());
    state.space.map_output(&output, (0, 0));
    let formats = renderer.egl_context().dmabuf_render_formats().clone();
    state.dmabuf_global = Some(
        state
            .dmabuf_state
            .create_global::<LingxiState>(&display.handle(), formats),
    );
    let socket = ListeningSocketSource::new_auto()?;
    let name = socket.socket_name().to_os_string();
    state.wayland_socket = Some(name.clone());
    event_loop
        .handle()
        .insert_source(socket, |stream, _, data| {
            accept_client(&data.state, &data.display, stream);
        })?;
    // Machine-readable readiness goes to stdout; diagnostic logs use stderr.
    println!("LINGXI_WAYLAND_DISPLAY={}", name.to_string_lossy());
    std::io::stdout().flush()?;
    let mut data = CompositorData { state, display };
    let mut tracker = OutputDamageTracker::from_output(&output);
    let started = Instant::now();
    let mut rendered = 0u64;
    let mut frames = 0u64;
    while !data.state.shutdown_requested {
        event_loop.dispatch(Some(Duration::from_millis(16)), &mut data)?;
        data.display.dispatch_clients(&mut data.state)?;
        data.state.validate_dmabuf_imports(&mut renderer);
        data.state.pre_render_tick();
        if data.state.should_render() {
            let elements = scene::build_scene(&mut renderer, &shaders, &data.state, &output, false);
            let mut framebuffer = renderer.bind(&mut target)?;
            let result = tracker.render_output(
                &mut renderer,
                &mut framebuffer,
                if rendered == 0 { 0 } else { 1 },
                &elements,
                [0.1, 0.1, 0.1, 1.0],
            )?;
            if result.damage.is_some() {
                rendered += 1;
            }
            data.state.needs_render = false;
            scene::send_frames(&data.state, &output);
        }
        data.display.flush_clients()?;
        frames += 1;
        if options
            .exit_after
            .is_some_and(|limit| started.elapsed() >= limit)
        {
            break;
        }
    }
    data.state.validate_model().map_err(std::io::Error::other)?;
    if let Some(path) = &options.snapshot {
        let framebuffer = renderer.bind(&mut target)?;
        let mapping = renderer.copy_framebuffer(
            &framebuffer,
            Rectangle::from_size(options.size.into()),
            Fourcc::Argb8888,
        )?;
        drop(framebuffer);
        // Mapping's origin is lower-left; exported screen images use top-left.
        let flipped = !mapping.flipped();
        let pixels = renderer.map_texture(&mapping)?;
        write_ppm(path, options.size, pixels, flipped)?;
    }
    println!(
        "LINGXI_RESULT loops={frames} rendered={rendered} registered={} mapped={} elapsed_ms={}",
        data.state.by_surface.len(),
        data.state.by_surface.values().filter(|r| r.mapped).count(),
        started.elapsed().as_millis()
    );
    Ok(())
}

fn write_ppm(
    path: &std::path::Path,
    size: (i32, i32),
    bgra: &[u8],
    flipped: bool,
) -> std::io::Result<()> {
    let (w, h) = (size.0 as usize, size.1 as usize);
    if bgra.len() < w * h * 4 {
        return Err(std::io::Error::other("Incomplete GPU readback"));
    }
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    write!(file, "P6\n{w} {h}\n255\n")?;
    for y in 0..h {
        let y = if flipped { h - 1 - y } else { y };
        for x in 0..w {
            let i = (y * w + x) * 4;
            file.write_all(&[bgra[i + 2], bgra[i + 1], bgra[i]])?;
        }
    }
    file.flush()
}
