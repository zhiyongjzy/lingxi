//! Offscreen GPU backend for reproducible client tests over SSH. It opens only a
//! render node: no DRM master, libseat, input devices, modeset or desktop session.
use super::{
    frame::{FrameSchedule, wait_timeout},
    runtime::{self, CompositorData, accept_client},
};
use crate::{
    cli::Options,
    compositor::LingxiState,
    config::LingxiConfig,
    renderer::{scene, shaders::LingxiShaders},
};
use smithay::{
    backend::{
        allocator::{Fourcc, gbm::GbmDevice},
        drm::DrmNode,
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
use std::{error::Error, io::Write, time::Instant};

pub fn run(config: LingxiConfig, options: &Options) -> Result<(), Box<dyn Error>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&options.render_node)?;
    let gpu_node = DrmNode::from_file(&file)?;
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
    state
        .set_greeter(options.greeter.as_ref())
        .map_err(std::io::Error::other)?;
    runtime::register_display(&event_loop.handle(), &display)?;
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
    state.reconcile_outputs(vec![("headless".into(), output.clone())]);
    super::dmabuf::DmabufCapabilities::for_renderer(&renderer, Some(gpu_node))
        .register(&mut state, &display.handle())?;
    if state.greeter.is_none() {
        let socket = ListeningSocketSource::new_auto()?;
        let name = socket.socket_name().to_os_string();
        state.wayland_socket = Some(name.clone());
        event_loop
            .handle()
            .insert_source(socket, |stream, _, data| {
                accept_client(&data.state, &data.display, stream);
            })?;
        println!("LINGXI_WAYLAND_DISPLAY={}", name.to_string_lossy());
        std::io::stdout().flush()?;
    }
    let mut data = CompositorData::new(state, display);
    runtime::initialize_virtual_outputs(&mut data).map_err(std::io::Error::other)?;
    runtime::register_control(&event_loop.handle(), &mut data)?;
    if let Some(socket) = &data.state.control.socket {
        println!("LINGXI_SOCKET={}", socket.display());
    }
    std::io::stdout().flush()?;
    let mut tracker = OutputDamageTracker::from_output(&output);
    let started = Instant::now();
    let exit_deadline = options.exit_after.map(|duration| started + duration);
    let mut schedule = FrameSchedule::new(mode.refresh, started);
    let mut rendered = 0u64;
    while !data.state.shutdown_requested {
        data.state.validate_dmabuf_imports(&mut renderer);
        data.state.pre_render_tick();
        crate::renderer::wallpaper::prepare(&mut renderer, &mut data.state);
        crate::renderer::capture::process(
            &mut renderer,
            &shaders,
            &mut data.state,
            [0.1, 0.1, 0.1, 1.],
        );
        if data.state.should_render() {
            schedule.request();
            data.state.needs_render = false;
        }
        let draw_started = Instant::now();
        if schedule.ready(draw_started) {
            if data.state.lock_needs_present(&output) {
                tracker = OutputDamageTracker::from_output(&output);
            }
            let frame = data.state.lock_frame(&output);
            schedule.begin();
            let elements = scene::build_scene(&mut renderer, &shaders, &data.state, &output, false);
            let result = (|| {
                let mut framebuffer = renderer
                    .bind(&mut target)
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                tracker
                    .render_output(
                        &mut renderer,
                        &mut framebuffer,
                        if rendered == 0 { 0 } else { 1 },
                        &elements,
                        [0.1, 0.1, 0.1, 1.0],
                    )
                    .map(|result| result.damage.is_some())
                    .map_err(|error| std::io::Error::other(error.to_string()))
            })();
            match result {
                Ok(damage) => {
                    if damage {
                        rendered += 1;
                        schedule.submitted_immediately(draw_started);
                        if let Some(frame) = frame {
                            data.state.confirm_lock_frame(frame);
                        }
                    } else {
                        schedule.no_damage(draw_started);
                    }
                    if scene::send_frames(&data.state, &output) > 0 {
                        schedule.stats.callback_batches += 1;
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "Offscreen render failed");
                    tracker = OutputDamageTracker::from_output(&output);
                    schedule.failed(Instant::now());
                }
            }
        }
        runtime::watch_children(&event_loop.handle(), &mut data);
        data.display.flush_clients()?;
        let now = Instant::now();
        if data.state.shutdown_requested || exit_deadline.is_some_and(|deadline| now >= deadline) {
            break;
        }
        // This backend intentionally omits the host pointer from its scene;
        // animated cursor themes must not wake an otherwise idle test session.
        let task = data
            .state
            .next_task_deadline()
            .into_iter()
            .chain(data.runtime.maintenance_deadline(&data.state, now))
            .min();
        let timeout = wait_timeout(now, [schedule.deadline()].into_iter(), task, exit_deadline);
        event_loop.dispatch(timeout, &mut data)?;
        data.runtime.stats.dispatches += 1;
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
        "LINGXI_RESULT loops={} rendered={rendered} registered={} mapped={} elapsed_ms={} client_wakeups={} no_damage={} callback_batches={}",
        data.runtime.stats.dispatches,
        data.state.by_surface.len(),
        data.state.by_surface.values().filter(|r| r.mapped).count(),
        started.elapsed().as_millis(),
        data.runtime.stats.wayland_wakeups,
        schedule.stats.no_damage,
        schedule.stats.callback_batches,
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
