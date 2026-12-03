//! DRM/KMS 后端 — 直接在 TTY 运行 (生产模式)
//!
//! 架构: libseat (session) → udev (设备发现) → DRM (GPU) → libinput (输入)

use smithay::{
    backend::{
        allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, GbmBufferedSurface},
        egl::{EGLContext, EGLDisplay},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{Bind, damage::OutputDamageTracker, gles::GlesRenderer},
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{self, UdevBackend, UdevEvent},
    },
    output::{Mode as OutputMode, Output, PhysicalProperties, Scale as OutputScale, Subpixel},
    reexports::{
        calloop::EventLoop,
        drm::control::{ModeTypeFlags, connector, crtc},
        input::Libinput,
        rustix::fs::OFlags,
        wayland_server::Display,
    },
    utils::{DeviceFd, Transform},
    wayland::socket::ListeningSocketSource,
};

use crate::renderer::shaders::LingxiShaders;

use tracing::{error, info};

use super::{
    frame::{FrameSchedule, wait_timeout},
    runtime::{self, RuntimeData, RuntimeState},
};
use crate::compositor::LingxiState;

/// DRM 后端事件循环数据
pub struct DrmData {
    pub state: LingxiState,
    pub display: Display<LingxiState>,
    pub session: LibSeatSession,
    pub gpu_node: DrmNode,
    pub drm_device: DrmDevice,
    pub gbm: GbmDevice<DrmDeviceFd>,
    pub renderer: GlesRenderer,
    pub shaders: Option<LingxiShaders>,
    pub surfaces: Vec<OutputSurface>,
    pub libinput: Libinput,
    pub session_active: bool,
    pub(crate) runtime: RuntimeState,
}

impl RuntimeData for DrmData {
    fn runtime_parts(
        &mut self,
    ) -> (
        &mut LingxiState,
        &mut Display<LingxiState>,
        &mut RuntimeState,
    ) {
        (&mut self.state, &mut self.display, &mut self.runtime)
    }
}

/// 光标数据 (复用共享 scene 模块的定义)
use crate::renderer::scene;

/// 每个输出的渲染表面
pub struct OutputSurface {
    pub output: Output,
    pub crtc: crtc::Handle,
    pub surface: Option<GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>>,
    pub mode: smithay::reexports::drm::control::Mode,
    pub connectors: Vec<connector::Handle>,
    pub damage_tracker: OutputDamageTracker,
    pub(crate) schedule: FrameSchedule,
}

/// Reset cancels the previous submission generation. Drain its queued events
/// before new surfaces can submit, rather than guessing ownership from a
/// timestamp (initial modeset timestamps can predate the ioctl's return).
fn drain_old_events(device: &DrmDevice) -> std::io::Result<()> {
    use smithay::reexports::drm::control::Device;
    use std::os::fd::{AsFd, AsRawFd};
    debug_assert!(device.is_active());
    loop {
        let mut descriptor = libc::pollfd {
            fd: device.as_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: a valid one-element pollfd buffer is borrowed for this
        // nonblocking call; the device retains ownership of its descriptor.
        let ready = unsafe { libc::poll(&mut descriptor, 1, 0) };
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if ready == 0 {
            return Ok(());
        }
        if descriptor.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(std::io::Error::other(
                "DRM descriptor unavailable during activation",
            ));
        }
        if descriptor.revents & libc::POLLIN == 0 {
            return Ok(());
        }
        match device.receive_events() {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) => return Err(error),
        }
    }
}

/// 运行 DRM 后端
pub fn run(config: crate::config::LingxiConfig) {
    eprintln!("[DRM] >>> run() 进入");
    info!("启动 DRM/KMS 后端 (直接 TTY 模式)");

    // 1. 创建事件循环
    let mut event_loop: EventLoop<DrmData> =
        EventLoop::try_new().expect("Failed to create event loop");
    let loop_handle = event_loop.handle();
    let loop_signal = event_loop.get_signal();
    eprintln!("[DRM] 事件循环已创建");

    // 2. 初始化 session (libseat)
    eprintln!("[DRM] 正在创建 libseat session...");
    let (mut session, session_notifier) = match LibSeatSession::new() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[DRM] libseat 失败: {}", e);
            error!("无法创建 libseat session: {}", e);
            error!("DRM 模式需要从 TTY 直接运行 (Ctrl+Alt+F3 切换到 TTY)");
            error!("如果在桌面环境中，请使用: lingxi --winit");
            std::process::exit(1);
        }
    };
    eprintln!("[DRM] libseat OK (seat: {})", session.seat());
    info!("libseat session 已创建 (seat: {})", session.seat());

    loop_handle
        .insert_source(session_notifier, |event, _, data| match event {
            SessionEvent::PauseSession => {
                info!("会话暂停 (VT 切换)");
                data.session_active = false;
                data.state.suspend_shortcuts();
                data.state.end_drag();
                data.state.clear_pointer_focus();
                data.libinput.suspend();
                data.drm_device.pause();
                for surface in &mut data.surfaces {
                    surface.schedule.suspend();
                    surface.surface.take();
                }
            }
            SessionEvent::ActivateSession => {
                if data.session_active {
                    return;
                }
                info!("会话恢复");
                let already_active = data.drm_device.is_active();
                match data.drm_device.activate(true) {
                    Ok(()) => {
                        if already_active {
                            if let Err(error) = data.drm_device.reset_state() {
                                error!("DRM retry reset failed: {error}");
                                return;
                            }
                        }
                        if let Err(error) = drain_old_events(&data.drm_device) {
                            error!("DRM old-event cleanup failed: {error}");
                            return;
                        }
                        let mut restored = true;
                        for surface in &mut data.surfaces {
                            surface.surface.take();
                            let drm_surface = match data.drm_device.create_surface(
                                surface.crtc,
                                surface.mode,
                                &surface.connectors,
                            ) {
                                Ok(surface) => surface,
                                Err(error) => {
                                    error!("DRM surface restore failed: {error}");
                                    restored = false;
                                    continue;
                                }
                            };
                            // A cancelled flip from before seat pause must not
                            // remain pending in the old GBM queue. New buffers
                            // establish a fresh submission lifecycle; no fake
                            // frame_submitted acknowledgement is needed.
                            let allocator = GbmAllocator::new(
                                data.gbm.clone(),
                                GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
                            );
                            let formats =
                                data.renderer.egl_context().dmabuf_render_formats().clone();
                            let colors = &[
                                smithay::reexports::drm::buffer::DrmFourcc::Argb8888,
                                smithay::reexports::drm::buffer::DrmFourcc::Xrgb8888,
                            ];
                            match GbmBufferedSurface::new(drm_surface, allocator, colors, formats) {
                                Ok(replacement) => surface.surface = Some(replacement),
                                Err(error) => {
                                    error!("GBM queue restore failed: {error}");
                                    restored = false;
                                }
                            }
                            surface.damage_tracker =
                                OutputDamageTracker::from_output(&surface.output);
                        }
                        if let Err(error) = data.libinput.resume() {
                            error!("libinput resume failed: {error:?}");
                            restored = false;
                        }
                        data.session_active = restored;
                        if restored {
                            for surface in &mut data.surfaces {
                                surface.schedule.resume(std::time::Instant::now());
                            }
                            data.state.resume_input();
                        }
                        data.state.mark_dirty();
                    }
                    Err(error) => error!("DRM activation failed: {error}"),
                }
            }
        })
        .expect("Failed to register session notifier");

    // 3. 创建 Wayland Display
    let display = Display::<LingxiState>::new().expect("Failed to create display");
    let mut state = LingxiState::new(&display, loop_signal.clone(), config);
    runtime::register_display(&loop_handle, &display).expect("Failed to register Wayland display");
    eprintln!("[DRM] Wayland Display + State 已创建");

    // (dmabuf global 在 renderer 创建后注册 — 见下方)

    // 4. 找到主 GPU
    let primary_gpu_path = match udev::primary_gpu(session.seat()) {
        Ok(Some(p)) => p,
        Ok(None) => {
            tracing::error!("[DRM] 未找到主 GPU, 退出");
            std::process::exit(1);
        }
        Err(e) => {
            tracing::error!("[DRM] 查找主 GPU 失败: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("[DRM] 主 GPU: {:?}", primary_gpu_path);
    info!("主 GPU: {:?}", primary_gpu_path);

    let gpu_node = DrmNode::from_path(&primary_gpu_path).expect("Failed to create DRM node");

    // 5. 打开 GPU
    let gpu_fd = session
        .open(
            &primary_gpu_path,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY,
        )
        .expect("Failed to open GPU device");
    let device_fd = DrmDeviceFd::new(DeviceFd::from(gpu_fd));
    eprintln!("[DRM] GPU fd 已打开");

    let (mut drm_device, drm_notifier) =
        DrmDevice::new(device_fd.clone(), true).expect("Failed to create DRM device");

    // GBM
    let gbm = GbmDevice::new(device_fd.clone()).expect("Failed to create GBM device");

    // EGL + GLES
    eprintln!("[DRM] 正在初始化 EGL...");
    let egl_display =
        unsafe { EGLDisplay::new(gbm.clone()) }.expect("Failed to create EGL display");
    let egl_context = EGLContext::new(&egl_display).expect("Failed to create EGL context");
    let mut renderer =
        unsafe { GlesRenderer::new(egl_context) }.expect("Failed to create renderer");
    eprintln!("[DRM] EGL + GLES 初始化完成");

    // 编译灵犀自定义 shader (圆角/阴影/模糊)；失败则降级为无特效
    let shaders = LingxiShaders::compile(&mut renderer);
    if shaders.is_none() {
        error!("自定义 shader 编译失败，特效已禁用 (圆角/阴影)");
    }

    info!("GPU 初始化完成: DRM + GBM + EGL + GLES");

    super::dmabuf::DmabufCapabilities::for_renderer(&renderer, Some(gpu_node))
        .register(&mut state, &display.handle())
        .expect("Failed to publish renderer DMA-BUF capabilities");

    // 6. 扫描连接器，创建输出表面
    let mut surfaces = Vec::new();
    {
        use smithay::reexports::drm::control::Device;

        let res = drm_device
            .resource_handles()
            .expect("Failed to get DRM resources");

        for &conn in res.connectors() {
            let connector_info = match drm_device.get_connector(conn, true) {
                Ok(info) => info,
                Err(_) => continue,
            };

            if connector_info.state() != connector::State::Connected {
                continue;
            }

            let mode = connector_info
                .modes()
                .iter()
                .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
                .or_else(|| connector_info.modes().first())
                .copied();

            let mode = match mode {
                Some(m) => m,
                None => continue,
            };

            // 找到 CRTC
            let crtc = connector_info
                .current_encoder()
                .and_then(|e| drm_device.get_encoder(e).ok())
                .and_then(|enc| enc.crtc())
                .or_else(|| res.crtcs().first().copied());

            let crtc = match crtc {
                Some(c) => c,
                None => continue,
            };

            info!(
                "发现输出: {}x{}@{}Hz (crtc: {:?})",
                mode.size().0,
                mode.size().1,
                mode.vrefresh(),
                crtc
            );

            // 创建 Smithay Output
            let output = Output::new(
                format!("lingxi-drm-{}", surfaces.len()),
                PhysicalProperties {
                    size: (
                        connector_info.size().unwrap_or((0, 0)).0 as i32,
                        connector_info.size().unwrap_or((0, 0)).1 as i32,
                    )
                        .into(),
                    subpixel: Subpixel::Unknown,
                    make: "lingxi".to_string(),
                    model: "DRM".to_string(),
                },
            );

            let output_mode = OutputMode {
                size: (mode.size().0 as i32, mode.size().1 as i32).into(),
                refresh: (mode.vrefresh() * 1000) as i32,
            };

            output.change_current_state(
                Some(output_mode),
                Some(Transform::Normal),
                Some(OutputScale::Integer(1)),
                Some((0, 0).into()),
            );
            output.set_preferred(output_mode);

            // 创建 DRM surface + GBM allocator
            let drm_surface = match drm_device.create_surface(crtc, mode, &[conn]) {
                Ok(s) => s,
                Err(e) => {
                    error!("创建 DRM surface 失败: {}", e);
                    continue;
                }
            };

            let allocator = GbmAllocator::new(
                gbm.clone(),
                GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
            );

            // 获取渲染器支持的格式
            let renderer_formats = renderer.egl_context().dmabuf_render_formats().clone();
            let color_formats = &[
                smithay::reexports::drm::buffer::DrmFourcc::Argb8888,
                smithay::reexports::drm::buffer::DrmFourcc::Xrgb8888,
            ];

            let gbm_surface = match GbmBufferedSurface::new(
                drm_surface,
                allocator,
                color_formats,
                renderer_formats,
            ) {
                Ok(s) => s,
                Err(e) => {
                    error!("创建 GBM surface 失败: {}", e);
                    continue;
                }
            };

            // A callback owner must have a working backend schedule. Failed
            // connector/buffer creation must not leave a published ghost output.
            output.create_global::<LingxiState>(&display.handle());
            state.space.map_output(&output, (0, 0));
            let damage_tracker = OutputDamageTracker::from_output(&output);

            surfaces.push(OutputSurface {
                output,
                crtc,
                surface: Some(gbm_surface),
                mode,
                connectors: vec![conn],
                damage_tracker,
                schedule: FrameSchedule::new(output_mode.refresh, std::time::Instant::now()),
            });
        }
    }

    info!("共 {} 个输出已就绪", surfaces.len());
    if surfaces.is_empty() {
        error!("没有找到可用输出！");
        std::process::exit(1);
    }

    // 注册 DRM 事件 (VBlank)
    loop_handle
        .insert_source(drm_notifier, |event, _, data| {
            match event {
                DrmEvent::VBlank(crtc) => {
                    // Page flip 完成 — 告知 GBM surface 可以开始下一帧
                    for surface in &mut data.surfaces {
                        if surface.crtc == crtc {
                            if !surface.schedule.pending() {
                                continue;
                            }
                            let Some(buffered) = surface.surface.as_mut() else {
                                continue;
                            };
                            match buffered.frame_submitted() {
                                Ok(Some(())) => {
                                    if surface.schedule.acknowledged(std::time::Instant::now()) {
                                        if scene::send_frames(&data.state, &surface.output) > 0 {
                                            surface.schedule.stats.callback_batches += 1;
                                        }
                                    }
                                }
                                Ok(None) => {}
                                Err(e) => tracing::warn!("frame_submitted 失败: {}", e),
                            }
                        }
                    }
                }
                DrmEvent::Error(e) => {
                    error!("DRM 错误: {}", e);
                }
            }
        })
        .expect("Failed to register DRM events");

    // 7. 初始化 libinput
    let mut libinput_context =
        Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
    libinput_context
        .udev_assign_seat(&session.seat())
        .expect("Failed to assign seat to libinput");

    let libinput_backend = LibinputInputBackend::new(libinput_context.clone());
    loop_handle
        .insert_source(libinput_backend, |event, _, data| {
            if data.session_active {
                data.state.handle_input(event);
            }
        })
        .expect("Failed to register libinput");

    info!("libinput 已初始化");

    // 8. udev 热插拔
    let udev_backend = UdevBackend::new(session.seat()).expect("Failed to create udev backend");
    loop_handle
        .insert_source(udev_backend, |event, _, _data| match event {
            UdevEvent::Added { device_id: _, path } => {
                info!("设备连接: {:?}", path);
            }
            UdevEvent::Changed { device_id: _ } => {}
            UdevEvent::Removed { device_id } => {
                info!("设备移除: {}", device_id);
            }
        })
        .expect("Failed to register udev");

    // 9. Wayland socket
    let listening_socket =
        ListeningSocketSource::new_auto().expect("Failed to create listening socket");
    let socket_name = listening_socket.socket_name().to_os_string();
    info!("Wayland socket: {:?}", socket_name);
    state.wayland_socket = Some(socket_name.clone());

    loop_handle
        .insert_source(listening_socket, |client_stream, _, data| {
            super::runtime::accept_client(&data.state, &data.display, client_stream);
        })
        .expect("Failed to register socket");

    // 10. 启动 autostart 服务 (壁纸 swaybg / 状态栏 waybar / 通知 mako)
    spawn_autostart(&mut state);

    // 不用 Timer，直接在主循环里渲染
    eprintln!("[DRM] 进入主循环");
    info!("DRM 模式运行中!");
    info!("Super+Enter=终端, Super+Q=关窗, Super+Shift+E=退出确认");

    let mut data = DrmData {
        state,
        display,
        session,
        gpu_node,
        drm_device,
        gbm,
        renderer,
        shaders,
        surfaces,
        libinput: libinput_context,
        session_active: true,
        runtime: RuntimeState::default(),
    };

    // Initial modeset requests a real flip event too. Never fake acknowledgement
    // or render into another queued buffer before that event has arrived.
    while !data.state.shutdown_requested {
        data.state.pre_render_tick();
        if data.state.should_render() {
            for surface in &mut data.surfaces {
                surface.schedule.request();
            }
            data.state.needs_render = false;
        }
        if data.session_active {
            data.state.validate_dmabuf_imports(&mut data.renderer);
            render_ready(
                &mut data.renderer,
                &data.shaders,
                &mut data.surfaces,
                &data.state,
            );
        }
        runtime::watch_children(&loop_handle, &mut data);
        if let Err(error) = data.display.flush_clients() {
            tracing::error!(%error, "Wayland flush failed");
        }
        if data.state.shutdown_requested {
            break;
        }
        let now = std::time::Instant::now();
        let cursor = data.state.next_cursor_deadline(now);
        let visual = data
            .surfaces
            .iter()
            .filter_map(|surface| surface.schedule.visual_deadline(cursor))
            .min();
        let task = data
            .state
            .next_task_deadline()
            .into_iter()
            .chain(visual)
            .min();
        let maintenance = data.runtime.maintenance_deadline(&data.state, now);
        let timeout = wait_timeout(
            now,
            data.surfaces
                .iter()
                .map(|surface| surface.schedule.deadline()),
            task,
            maintenance,
        );
        if let Err(error) = event_loop.dispatch(timeout, &mut data) {
            tracing::error!(%error, "DRM event loop failed");
            break;
        }
        data.runtime.stats.dispatches += 1;
    }

    info!(runtime = %data.runtime.stats, "DRM runtime stopped");
    info!("灵犀 compositor 已退出 (DRM)");
}

enum RenderResult {
    Queued,
    NoDamage,
    Failed,
}

/// Each output independently keeps dirty work while a physical flip is pending.
fn render_ready(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    surfaces: &mut [OutputSurface],
    state: &LingxiState,
) {
    for surface in surfaces.iter_mut() {
        let start = std::time::Instant::now();
        if !surface.schedule.ready(start) {
            continue;
        }
        surface.schedule.begin();
        match render_surface(renderer, shaders, surface, state) {
            RenderResult::Queued => surface.schedule.queued(),
            RenderResult::NoDamage => {
                surface.schedule.no_damage(start);
                if scene::send_frames(state, &surface.output) > 0 {
                    surface.schedule.stats.callback_batches += 1;
                }
            }
            RenderResult::Failed => surface.schedule.failed(std::time::Instant::now()),
        }
        let ms = start.elapsed().as_millis() as u64;
        if ms > 5 {
            tracing::warn!(
                "[perf] render_surface {}ms (windows={})",
                ms,
                state.space.elements().count()
            );
        }
        tracing::debug!("[render] surface done in {}ms", ms);
    }
}

/// 渲染单个输出到 GBM surface 并提交 page flip
fn render_surface(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    surface: &mut OutputSurface,
    state: &LingxiState,
) -> RenderResult {
    let Some(buffered) = surface.surface.as_mut() else {
        return RenderResult::Failed;
    };
    // 1. 获取下一个缓冲区 (含真实 age 用于 damage 跟踪)
    let (mut dmabuf, age) = match buffered.next_buffer() {
        Ok(b) => b,
        Err(_e) => {
            return RenderResult::Failed;
        }
    };

    // 2. 将渲染器绑定到 dmabuf
    let mut framebuffer = match renderer.bind(&mut dmabuf) {
        Ok(fb) => fb,
        Err(e) => {
            tracing::warn!("renderer bind 失败: {}", e);
            return RenderResult::Failed;
        }
    };

    // 3. 构建渲染场景 (共享逻辑: 光标 + layer + 边框 + 圆角窗口 + 投影)
    let elements = scene::build_scene(renderer, shaders, state, &surface.output, true);

    // 4. 用真实 age 渲染 — damage tracker 只重绘变化区域
    let render_result = surface.damage_tracker.render_output(
        renderer,
        &mut framebuffer,
        age as usize,
        &elements,
        [0.15, 0.15, 0.15, 1.0],
    );

    // 释放 framebuffer
    drop(framebuffer);

    match render_result {
        Ok(result) => {
            // 无 damage → 画面未变化, 跳过 page flip
            match result.damage {
                Some(damage) => {
                    if state.locked {
                        tracing::info!("🔒 queue_buffer: damage_rects={}", damage.len());
                    }
                    let damage = damage.to_vec();
                    let sync = result.sync.clone();
                    match buffered.queue_buffer(Some(sync), Some(damage), ()) {
                        Ok(_) => {
                            if state.locked {
                                tracing::info!("🔒 queue_buffer OK (page flip 提交)");
                            }
                            return RenderResult::Queued;
                        }
                        Err(e) => {
                            tracing::warn!("queue_buffer failed: {e}");
                            surface.damage_tracker =
                                OutputDamageTracker::from_output(&surface.output);
                            return RenderResult::Failed;
                        }
                    }
                }
                None => {
                    tracing::trace!("无 damage, 跳过渲染提交");
                }
            }
        }
        Err(e) => {
            tracing::warn!("render_output failed: {e}");
            surface.damage_tracker = OutputDamageTracker::from_output(&surface.output);
            return RenderResult::Failed;
        }
    }

    RenderResult::NoDamage
}

/// 启动 autostart 脚本 (壁纸 / 状态栏 / 通知等后台服务)
/// 异步执行, 不阻塞主循环。脚本位于 ~/.config/lingxi/autostart.sh
pub fn spawn_autostart(state: &mut LingxiState) {
    if state.config.no_autostart {
        return;
    }
    let Some(home_dir) = std::env::var_os("HOME") else {
        return;
    };
    let script = std::path::PathBuf::from(home_dir).join(".config/lingxi/autostart.sh");
    if !script.is_file() {
        return;
    }
    let Some(socket) = &state.wayland_socket else {
        return;
    };
    match std::process::Command::new(&script)
        .env("LINGXI_AUTOSTART", "1")
        .env("WAYLAND_DISPLAY", socket)
        .env_remove("DISPLAY")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => state.children.push(child),
        Err(error) => tracing::warn!("autostart failed: {error}"),
    }
}
