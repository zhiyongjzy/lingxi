//! Nested backend. Winit and client readiness share the Calloop runtime.
use super::{
    frame::{FrameSchedule, wait_timeout},
    runtime::{self, CompositorData, RuntimeData, RuntimeState, accept_client},
};
use crate::{
    compositor::LingxiState,
    renderer::{scene, shaders::LingxiShaders},
};
use smithay::{
    backend::{
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent},
    },
    output::{Mode as OutputMode, Output, PhysicalProperties, Scale as OutputScale, Subpixel},
    reexports::{calloop::EventLoop, wayland_server::Display},
    utils::Transform,
    wayland::socket::ListeningSocketSource,
};
use std::time::Instant;
use tracing::{error, info, warn};

struct WinitData {
    core: CompositorData,
    resized: bool,
    closed: bool,
}
impl RuntimeData for WinitData {
    fn runtime_parts(
        &mut self,
    ) -> (
        &mut LingxiState,
        &mut Display<LingxiState>,
        &mut RuntimeState,
    ) {
        self.core.runtime_parts()
    }
}
pub fn run(config: crate::config::LingxiConfig) {
    run_with_role(config, None);
}
pub(crate) fn run_with_role(
    config: crate::config::LingxiConfig,
    greeter: Option<&crate::login::Options>,
) {
    let mut event_loop: EventLoop<WinitData> =
        EventLoop::try_new().expect("Failed to create event loop");
    let display = Display::<LingxiState>::new().expect("Failed to create display");
    let mut state = LingxiState::new(&display, event_loop.get_signal(), config);
    state.set_greeter(greeter).expect("Invalid greeter role");
    let (mut backend, winit_event_loop) =
        winit::init::<GlesRenderer>().expect("Failed to initialize winit backend");
    if greeter.is_some() {
        backend.window().set_title("灵犀登录预览");
    }
    let refresh = backend
        .window()
        .current_monitor()
        .and_then(|monitor| monitor.refresh_rate_millihertz())
        .unwrap_or(60_000) as i32;
    let mode = OutputMode {
        size: backend.window_size().into(),
        refresh,
    };
    let output = Output::new(
        "lingxi-winit".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "lingxi".into(),
            model: "winit".into(),
        },
    );
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        Some(OutputScale::Integer(1)),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    state.reconcile_outputs(vec![("winit".into(), output.clone())]);
    super::dmabuf::DmabufCapabilities::for_renderer(backend.renderer(), None)
        .register(&mut state, &display.handle())
        .expect("Failed to publish renderer DMA-BUF capabilities");
    let shaders = LingxiShaders::compile(backend.renderer());
    if shaders.is_none() {
        error!("自定义 shader 编译失败，特效已禁用 (圆角/阴影)");
    }
    let mut damage_tracker = OutputDamageTracker::from_output(&output);
    backend.window().set_cursor_visible(false);
    if state.greeter.is_none() {
        let socket = ListeningSocketSource::new_auto().expect("Failed to create listening socket");
        let socket_name = socket.socket_name().to_os_string();
        state.wayland_socket = Some(socket_name.clone());
        info!("Wayland socket: {:?}", socket_name);
        event_loop
            .handle()
            .insert_source(socket, |stream, _, data| {
                accept_client(&data.core.state, &data.core.display, stream);
            })
            .expect("Failed to register socket");
    }
    runtime::register_display(&event_loop.handle(), &display)
        .expect("Failed to register Wayland display");
    let event_output = output.clone();
    event_loop
        .handle()
        .insert_source(winit_event_loop, move |event, _, data| match event {
            WinitEvent::Resized { size, .. } => {
                event_output.change_current_state(
                    Some(OutputMode {
                        size: size.into(),
                        refresh,
                    }),
                    None,
                    None,
                    None,
                );
                data.core.state.output_geometry_changed();
                data.core.state.mark_dirty();
                data.resized = true;
            }
            WinitEvent::Input(event) => data.core.state.handle_input(event),
            WinitEvent::Focus(_) => {}
            WinitEvent::Redraw => data.core.state.mark_dirty(),
            WinitEvent::CloseRequested => data.closed = true,
        })
        .expect("Failed to register Winit event loop");
    let mut data = WinitData {
        core: CompositorData::new(state, display),
        resized: false,
        closed: false,
    };
    runtime::initialize_virtual_outputs(&mut data).expect("Invalid nested output configuration");
    runtime::register_control(&event_loop.handle(), &mut data)
        .expect("Failed to register control IPC");
    crate::backend::drm_backend::spawn_autostart(&mut data.core.state);
    let mut schedule = FrameSchedule::new(refresh, Instant::now());
    info!(
        "Winit runtime ready: {}x{} refresh_millihz={refresh}",
        mode.size.w, mode.size.h
    );
    while !data.closed && !data.core.state.shutdown_requested {
        if std::mem::take(&mut data.resized) {
            damage_tracker = OutputDamageTracker::from_output(&output);
            schedule.set_refresh(refresh, Instant::now());
        }
        data.core.state.validate_dmabuf_imports(backend.renderer());
        data.core.state.pre_render_tick();
        crate::renderer::wallpaper::prepare(backend.renderer(), &mut data.core.state);
        crate::renderer::capture::process(
            backend.renderer(),
            &shaders,
            &mut data.core.state,
            [0.1, 0.1, 0.1, 1.],
        );
        if data.core.state.should_render() {
            schedule.request();
            data.core.state.needs_render = false;
        }
        let draw_started = Instant::now();
        if schedule.ready(draw_started) {
            if data.core.state.lock_needs_present(&output) {
                damage_tracker = OutputDamageTracker::from_output(&output);
            }
            let frame = data.core.state.lock_frame(&output);
            schedule.begin();
            let rendered = match backend.bind() {
                Ok((renderer, mut framebuffer)) => {
                    let elements =
                        scene::build_scene(renderer, &shaders, &data.core.state, &output, true);
                    match damage_tracker.render_output(
                        renderer,
                        &mut framebuffer,
                        0,
                        &elements,
                        [0.1, 0.1, 0.1, 1.0],
                    ) {
                        Ok(_) => true,
                        Err(error) => {
                            warn!(%error, "Nested render failed");
                            false
                        }
                    }
                }
                Err(error) => {
                    warn!(%error, "Nested framebuffer bind failed");
                    false
                }
            };
            let submitted = rendered
                && match backend.submit(None) {
                    Ok(()) => true,
                    Err(error) => {
                        warn!(%error, "Nested swap failed");
                        false
                    }
                };
            if submitted {
                schedule.submitted_immediately(draw_started);
                if let Some(frame) = frame {
                    data.core.state.confirm_lock_frame(frame);
                }
                if scene::send_frames(&data.core.state, &output) > 0 {
                    schedule.stats.callback_batches += 1;
                }
            } else {
                schedule.failed(Instant::now());
                damage_tracker = OutputDamageTracker::from_output(&output);
            }
        }
        runtime::watch_children(&event_loop.handle(), &mut data);
        if let Err(error) = data.core.display.flush_clients() {
            error!(%error, "Wayland flush failed");
        }
        if data.closed || data.core.state.shutdown_requested {
            break;
        }
        let now = Instant::now();
        let visual = schedule.visual_deadline(data.core.state.next_cursor_deadline(now));
        let task = data
            .core
            .state
            .next_task_deadline()
            .into_iter()
            .chain(visual)
            .min();
        let maintenance = data
            .core
            .runtime
            .maintenance_deadline(&data.core.state, now);
        let timeout = wait_timeout(now, [schedule.deadline()].into_iter(), task, maintenance);
        if let Err(error) = event_loop.dispatch(timeout, &mut data) {
            error!(%error, "Nested event loop failed");
            break;
        }
        data.core.runtime.stats.dispatches += 1;
    }
    info!("灵犀 compositor 已退出 (winit)");
}
