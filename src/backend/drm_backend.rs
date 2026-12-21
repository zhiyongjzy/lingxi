//! DRM/KMS 后端 — 直接在 TTY 运行 (生产模式)
//!
//! 架构: libseat (session) → udev (设备发现) → DRM (GPU) → libinput (输入)

use smithay::{
    backend::{
        allocator::gbm::{GbmAllocator, GbmDevice},
        drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, GbmBufferedSurface},
        egl::{EGLContext, EGLDisplay},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{Bind, damage::OutputDamageTracker, gles::GlesRenderer},
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{self, UdevBackend, UdevEvent},
    },
    output::Output,
    reexports::{calloop::EventLoop, input::Libinput, rustix::fs::OFlags, wayland_server::Display},
    utils::DeviceFd,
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
    pub(crate) lifecycle: super::output_lifecycle::DeviceLifecycle,
    pub(crate) input_enabled: bool,
    pub(crate) drm_source: Option<smithay::reexports::calloop::RegistrationToken>,
    pub(crate) drm_source_enabled: bool,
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
    fn apply_reload(
        &mut self,
        config: crate::config::LingxiConfig,
    ) -> Result<serde_json::Value, String> {
        let prepared = self.state.prepare_config(config)?;
        if prepared.config.outputs != self.state.config.outputs {
            if !self.lifecycle.can_render() {
                return Err("Display resources are recovering or the seat is paused; retry reload after recovery".into());
            }
            self.apply_output_rules(&prepared.config.outputs, true)
                .map_err(|error| error.to_string())?;
        }
        self.state.apply_config(prepared);
        Ok(self.state.control_snapshot(crate::control::Query::Config))
    }
}

/// 光标数据 (复用共享 scene 模块的定义)
use crate::renderer::scene;

/// 每个输出的渲染表面
pub struct OutputSurface {
    pub output: Output,
    pub surface: Option<GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>>,
    pub(crate) plan: super::drm_outputs::ScanoutPlan,
    pub damage_tracker: OutputDamageTracker,
    pub(crate) schedule: FrameSchedule,
}

/// Reset cancels the previous submission generation. Drain its queued events
/// before new surfaces can submit, rather than guessing ownership from a
/// timestamp (initial modeset timestamps can predate the ioctl's return).
pub(crate) fn drain_old_events(device: &DrmDevice) -> std::io::Result<()> {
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
pub fn run(config: crate::config::LingxiConfig, export_session: bool) {
    run_with_role(config, export_session, None);
}
pub(crate) fn run_with_role(
    config: crate::config::LingxiConfig,
    export_session: bool,
    greeter: Option<&crate::login::Options>,
) {
    let export_session = export_session && greeter.is_none();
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

    let session_handle = loop_handle.clone();
    loop_handle
        .insert_source(session_notifier, move |event, _, data| match event {
            SessionEvent::PauseSession => {
                info!("会话暂停 (VT 切换)");
                data.pause_outputs();
                if let Some(token) = data.drm_source.as_ref() {
                    if let Err(error) = session_handle.disable(token) {
                        error!(%error, "disable DRM notifier failed");
                    }
                }
                data.drm_source_enabled = false;
            }
            SessionEvent::ActivateSession => {
                info!("会话恢复请求");
                data.lifecycle.activate(std::time::Instant::now());
            }
        })
        .expect("Failed to register session notifier");

    // 3. 创建 Wayland Display
    let display = Display::<LingxiState>::new().expect("Failed to create display");
    let mut state = LingxiState::new(&display, loop_signal.clone(), config);
    state.set_greeter(greeter).expect("Invalid greeter role");
    state.native_session.enable();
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

    let (drm_device, drm_notifier) =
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

    let surfaces = Vec::new();

    // 注册 DRM 事件 (VBlank)
    let drm_handle = loop_handle.clone();
    let drm_source = loop_handle
        .insert_source(drm_notifier, move |event, _, data| {
            match event {
                DrmEvent::VBlank(crtc) => {
                    if !data.lifecycle.can_render() { return; }
                    // Page flip 完成 — 告知 GBM surface 可以开始下一帧
                    for surface in &mut data.surfaces {
                        if surface.plan.crtc == crtc {
                            if !surface.schedule.pending() {
                                continue;
                            }
                            let Some(buffered) = surface.surface.as_mut() else {
                                continue;
                            };
                            match buffered.frame_submitted() {
                                Ok(Some(())) => {
                                    if surface.schedule.acknowledged(std::time::Instant::now()) {
                                        if let Some(frame)=surface.schedule.lock_frame.take() {data.state.confirm_lock_frame(frame);}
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
                    if matches!(&e, smithay::backend::drm::DrmError::Access(access) if matches!(access.source.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted)) { return; }
                    error!("DRM event source failed: {}", e);
                    data.remove_render_device();
                    if let Some(token) = data.drm_source.take() { drm_handle.remove(token); }
                    data.drm_source_enabled = false;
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
            if data.lifecycle.seat_active
                && data.lifecycle.present
                && data.input_enabled
                && data.session.is_active()
            {
                data.state.handle_input(event);
                if let Some(vt) = data.state.native_session.take_request() {
                    match data.session.change_vt(i32::from(vt)) {
                        Ok(()) => info!(vt, "TTY switch requested"),
                        Err(error) => {
                            tracing::warn!(vt, ?error, "TTY switch failed");
                            if !data.state.locked {
                                data.state.show_notice(&format!(
                                    "Cannot switch to TTY {vt}; see the compositor log"
                                ));
                            }
                        }
                    }
                    // Pause/activate notifications own device transitions, even
                    // when the switch fails or the target is already active.
                }
            }
        })
        .expect("Failed to register libinput");

    info!("libinput 已初始化");

    // The udev callback queues one probe; KMS changes happen at the loop boundary.
    let udev_backend = UdevBackend::new(session.seat()).expect("Failed to create udev backend");
    let udev_handle = loop_handle.clone();
    loop_handle
        .insert_source(udev_backend, move |event, _, data| match event {
            UdevEvent::Added { device_id, .. } | UdevEvent::Changed { device_id }
                if device_id == data.drm_device.device_id() =>
            {
                data.lifecycle.request(std::time::Instant::now());
            }
            UdevEvent::Removed { device_id } if device_id == data.drm_device.device_id() => {
                data.remove_render_device();
                if let Some(token) = data.drm_source.take() {
                    udev_handle.remove(token);
                }
                data.drm_source_enabled = false;
            }
            _ => {}
        })
        .expect("Failed to register udev");

    // 9. Wayland socket
    let socket_name = if state.greeter.is_none() {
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
        socket_name
    } else {
        std::ffi::OsString::new()
    };
    // 10. 完成 IPC 和会话环境，再启动本会话的自启动程序。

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
        lifecycle: super::output_lifecycle::DeviceLifecycle::new(std::time::Instant::now()),
        input_enabled: true,
        drm_source: Some(drm_source),
        drm_source_enabled: true,
        runtime: RuntimeState::default(),
    };
    runtime::register_control(&loop_handle, &mut data).expect("Failed to register control IPC");
    let _session_environment = if export_session {
        let control = data
            .state
            .control
            .socket
            .as_deref()
            .expect("Registered IPC socket");
        match super::session_environment::export(&socket_name, control.as_os_str()) {
            Ok(guard) => {
                info!("Native session environment exported for user services");
                Some(guard)
            }
            Err(error) => {
                tracing::warn!(%error, "User service environment export failed");
                if std::env::var("LINGXI_SESSION_MANAGED").as_deref() == Ok("1") {
                    return;
                }
                None
            }
        }
    } else {
        None
    };
    if export_session {
        if let Err(error) = runtime::register_notifications(&loop_handle, &mut data) {
            data.state.notifications.last_error = Some(error.clone());
            tracing::warn!(%error,"Native notifications could not start");
        }
    }
    if let Err(error) = runtime::register_media(&loop_handle, &mut data) {
        data.state.media.last_error = Some(error.clone());
        tracing::warn!(%error, "Native media controls could not start");
    }
    spawn_autostart(&mut data.state);
    if export_session {
        if let Err(error) = super::session_environment::ready() {
            tracing::error!(%error, "Native session readiness failed");
            return;
        }
    }

    // Initial modeset requests a real flip event too. Never fake acknowledgement
    // or render into another queued buffer before that event has arrived.
    while !data.state.shutdown_requested {
        data.update_outputs_if_due();
        if data.lifecycle.can_render() && !data.drm_source_enabled {
            if let Some(token) = data.drm_source.as_ref() {
                if let Err(error) = loop_handle.enable(token) {
                    error!(%error, "enable DRM notifier failed");
                    break;
                }
                data.drm_source_enabled = true;
            }
        }
        data.state.pre_render_tick();
        if data.lifecycle.can_render() {
            crate::renderer::wallpaper::prepare(&mut data.renderer, &mut data.state);
        }
        crate::renderer::capture::process(
            &mut data.renderer,
            &data.shaders,
            &mut data.state,
            [0.15, 0.15, 0.15, 1.],
        );
        if data.state.should_render() {
            for surface in &mut data.surfaces {
                surface.schedule.request();
            }
            data.state.needs_render = false;
        }
        if data.lifecycle.can_render() {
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
        let maintenance = data
            .runtime
            .maintenance_deadline(&data.state, now)
            .into_iter()
            .chain(data.lifecycle.deadline())
            .min();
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
        if state.lock_needs_present(&surface.output) {
            surface.damage_tracker = OutputDamageTracker::from_output(&surface.output);
        }
        let frame = state.lock_frame(&surface.output);
        surface.schedule.begin();
        match render_surface(renderer, shaders, surface, state) {
            RenderResult::Queued => {
                surface.schedule.queued();
                surface.schedule.lock_frame = frame;
            }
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
    if state.greeter.is_some() || state.config.no_autostart {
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
