//! Regression tests with a real Wayland connection. The client runs on a worker
//! and the test thread dispatches the actual compositor; no desktop is replaced.
use super::*;
use smithay::reexports::wayland_server::Resource;
use std::{
    collections::HashMap,
    os::unix::net::UnixStream,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

enum Request {
    Create(bool),
    Map(u32),
    Unmap(u32),
    Destroy(u32),
    Sync,
    Stop,
}

fn key(h: &mut Harness, code: u32, pressed: bool) {
    use smithay::backend::input::{InputEvent, KeyState};
    h.state
        .handle_input::<super::test_input::TestBackend>(InputEvent::Keyboard {
            event: super::test_input::TestKey {
                code,
                state: if pressed {
                    KeyState::Pressed
                } else {
                    KeyState::Released
                },
            },
        });
}

#[test]
fn locked_key_releases_update_modifiers_and_pointer_cannot_focus() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.state.begin_internal_lock();
    key(&mut h, 42, true);
    key(&mut h, 42, false); // Left Shift
    key(&mut h, 30, true);
    key(&mut h, 30, false); // A
    assert_eq!(h.state.password_input, "a");
    assert!(!h.state.seat.get_keyboard().unwrap().modifier_state().shift);
    use smithay::backend::input::{ButtonState, InputEvent};
    h.state
        .handle_input::<super::test_input::TestBackend>(InputEvent::PointerButton {
            event: super::test_input::TestButton {
                state: ButtonState::Pressed,
            },
        });
    assert_eq!(h.focus_id(), None);
    assert!(h.state.drag_window.is_none());
}

#[test]
fn quit_shortcut_sets_manual_backend_shutdown_flag() {
    let mut h = Harness::new();
    key(&mut h, 125, true);
    key(&mut h, 42, true);
    key(&mut h, 16, true);
    assert!(h.state.shutdown_requested);
}

#[test]
fn resize_shortcut_uses_the_current_workspaces_ratio() {
    let mut h = Harness::new();
    for workspace in [0, 1] {
        h.state.switch_workspace(workspace);
        key(&mut h, 125, true);
        key(&mut h, 29, true);
        key(&mut h, 38, true);
        key(&mut h, 38, false);
        key(&mut h, 29, false);
        key(&mut h, 125, false);
        assert!((h.state.workspaces[workspace].layout.split_ratio() - 0.55).abs() < 1e-9);
    }
}

#[test]
fn ordinary_floating_click_does_not_drag_but_super_click_does() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let loc = h.state.space.element_location(&h.window(id)).unwrap();
    h.state.pointer_location = (loc.x as f64 + 10.0, loc.y as f64 + 10.0).into();
    use smithay::backend::input::{ButtonState, InputEvent};
    for state in [ButtonState::Pressed, ButtonState::Released] {
        h.state
            .handle_input::<super::test_input::TestBackend>(InputEvent::PointerButton {
                event: super::test_input::TestButton { state },
            });
    }
    assert!(h.state.drag_window.is_none());
    key(&mut h, 125, true);
    h.state
        .handle_input::<super::test_input::TestBackend>(InputEvent::PointerButton {
            event: super::test_input::TestButton {
                state: ButtonState::Pressed,
            },
        });
    assert_eq!(h.state.drag_window, Some(h.window(id)));
}
struct ClientWindow {
    surface: wl_surface::WlSurface,
    xdg: xdg_surface::XdgSurface,
    top: xdg_toplevel::XdgToplevel,
    buffer: wl_buffer::WlBuffer,
}
#[derive(Default)]
struct TestClient {
    globals: Vec<String>,
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for TestClient {
    fn event(
        _: &mut Self,
        wm: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for TestClient {
    fn event(
        _: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
        }
    }
}
delegate_noop!(TestClient: ignore wl_compositor::WlCompositor);
delegate_noop!(TestClient: ignore wl_surface::WlSurface);
delegate_noop!(TestClient: ignore wl_shm::WlShm);
delegate_noop!(TestClient: ignore wl_shm_pool::WlShmPool);
delegate_noop!(TestClient: ignore wl_buffer::WlBuffer);
delegate_noop!(TestClient: ignore xdg_toplevel::XdgToplevel);

struct Harness {
    display: Display<LingxiState>,
    state: LingxiState,
    requests: mpsc::Sender<Request>,
    replies: mpsc::Receiver<u32>,
    client: Option<std::thread::JoinHandle<()>>,
    globals: Vec<String>,
}
impl Harness {
    fn new() -> Self {
        let display = Display::new().unwrap();
        let event_loop: smithay::reexports::calloop::EventLoop<()> =
            smithay::reexports::calloop::EventLoop::try_new().unwrap();
        let mut config = LingxiConfig::default();
        config.animations.enabled = false;
        config.no_autostart = true;
        let mut state = LingxiState::new(&display, event_loop.get_signal(), config);
        let output = smithay::output::Output::new(
            "test".into(),
            smithay::output::PhysicalProperties {
                size: (0, 0).into(),
                subpixel: smithay::output::Subpixel::Unknown,
                make: "test".into(),
                model: "test".into(),
            },
        );
        let mode = smithay::output::Mode {
            size: (1280, 720).into(),
            refresh: 60000,
        };
        output.change_current_state(
            Some(mode),
            Some(smithay::utils::Transform::Normal),
            Some(smithay::output::Scale::Integer(1)),
            Some((0, 0).into()),
        );
        output.set_preferred(mode);
        output.create_global::<LingxiState>(&display.handle());
        state.space.map_output(&output, (0, 0));
        let (server, client) = UnixStream::pair().unwrap();
        display
            .handle()
            .insert_client(
                server,
                Arc::new(ClientState {
                    compositor_state: CompositorClientState::default(),
                }),
            )
            .unwrap();
        let (sender, receiver) = mpsc::channel();
        let (reply, replies) = mpsc::channel();
        let (global_sender, global_receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let connection = Connection::from_socket(client).unwrap();
            let (globals, mut queue) = registry_queue_init::<TestClient>(&connection).unwrap();
            let mut client = TestClient::default();
            client.globals = globals
                .contents()
                .with_list(|list| list.iter().map(|g| g.interface.clone()).collect());
            global_sender.send(client.globals.clone()).unwrap();
            let qh = queue.handle();
            let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=6, ()).unwrap();
            let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).unwrap();
            let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=6, ()).unwrap();
            let mut windows = HashMap::<u32, ClientWindow>::new();
            reply.send(0).unwrap();
            while let Ok(request) = receiver.recv() {
                let id = match request {
                    Request::Create(mapped) => {
                        let surface = compositor.create_surface(&qh, ());
                        let xdg = wm.get_xdg_surface(&surface, &qh, ());
                        let top = xdg.get_toplevel(&qh, ());
                        surface.commit();
                        queue.roundtrip(&mut client).unwrap();
                        // Anonymous storage for real wl_shm pixels, independent of
                        // the user's files and display/session environment.
                        let name = std::ffi::CString::new("lingxi-test").unwrap();
                        // SAFETY: valid constant name; ownership passes to File.
                        let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
                        assert!(fd >= 0);
                        use std::os::fd::{AsFd, FromRawFd};
                        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
                        file.set_len(64 * 64 * 4).unwrap();
                        use std::io::Write;
                        file.write_all(&[0x20, 0x40, 0xe0, 0xff].repeat(64 * 64))
                            .unwrap();
                        let pool = shm.create_pool(file.as_fd(), 64 * 64 * 4, &qh, ());
                        let buffer = pool.create_buffer(
                            0,
                            64,
                            64,
                            64 * 4,
                            wl_shm::Format::Argb8888,
                            &qh,
                            (),
                        );
                        pool.destroy();
                        if mapped {
                            surface.attach(Some(&buffer), 0, 0);
                            surface.damage(0, 0, 64, 64);
                            surface.commit();
                        }
                        let id = surface.id().protocol_id();
                        windows.insert(
                            id,
                            ClientWindow {
                                surface,
                                xdg,
                                top,
                                buffer,
                            },
                        );
                        id
                    }
                    Request::Map(id) => {
                        let w = &windows[&id];
                        w.surface.attach(Some(&w.buffer), 0, 0);
                        w.surface.damage(0, 0, 64, 64);
                        w.surface.commit();
                        id
                    }
                    Request::Unmap(id) => {
                        let w = &windows[&id];
                        w.surface.attach(None, 0, 0);
                        w.surface.commit();
                        id
                    }
                    Request::Destroy(id) => {
                        let w = windows.remove(&id).unwrap();
                        w.top.destroy();
                        w.xdg.destroy();
                        w.surface.destroy();
                        w.buffer.destroy();
                        id
                    }
                    Request::Sync => 0,
                    Request::Stop => break,
                };
                // Include configure acknowledgements in the synchronization point.
                queue.roundtrip(&mut client).unwrap();
                queue.roundtrip(&mut client).unwrap();
                reply.send(id).unwrap();
            }
        });
        let mut harness = Self {
            display,
            state,
            requests: sender,
            replies,
            client: Some(worker),
            globals: Vec::new(),
        };
        harness.wait();
        harness.globals = global_receiver.recv().unwrap();
        harness
    }
    fn pump(&mut self) {
        self.display.dispatch_clients(&mut self.state).unwrap();
        self.state.pre_render_tick();
        self.display.flush_clients().unwrap();
    }
    fn wait(&mut self) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.pump();
            match self.replies.try_recv() {
                Ok(id) => return id,
                Err(mpsc::TryRecvError::Empty) => {
                    assert!(Instant::now() < deadline, "Wayland client timeout");
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("Wayland client failed: {e}"),
            }
        }
    }
    fn request(&mut self, request: Request) -> u32 {
        self.requests.send(request).unwrap();
        self.wait()
    }
    fn window(&self, id: u32) -> Window {
        self.state
            .by_surface
            .iter()
            .find(|(s, _)| s.id().protocol_id() == id)
            .unwrap()
            .1
            .clone()
    }
    fn focus_id(&self) -> Option<u32> {
        self.state
            .seat
            .get_keyboard()
            .unwrap()
            .current_focus()
            .map(|s| s.id().protocol_id())
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Stop);
        // Dropping the display also unblocks a client if a failed assertion left
        // it waiting for a roundtrip. Successful tests finish at reply boundaries.
        if let Some(worker) = self.client.take() {
            if !std::thread::panicking() {
                let _ = worker.join();
            }
        }
    }
}

#[test]
fn delayed_map_keeps_original_workspace_and_background_destroy_removes_leaf() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(false));
    assert_eq!(h.state.workspaces[0].layout.len(), 0);
    h.state.switch_workspace(1);
    h.request(Request::Map(id));
    assert_eq!(h.state.workspaces[0].layout.len(), 1);
    assert_eq!(h.state.workspaces[1].layout.len(), 0);
    assert!(h.state.visible_windows().is_empty());
    assert_eq!(h.focus_id(), None);
    h.request(Request::Destroy(id));
    assert_eq!(h.state.workspaces[0].layout.len(), 0);
    h.state.switch_workspace(0);
    assert!(h.state.visible_windows().is_empty());
}

#[test]
fn null_buffer_unmaps_and_remap_has_one_layout_leaf() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    assert_eq!(h.state.workspaces[0].layout.len(), 1);
    h.request(Request::Unmap(id));
    assert_eq!(h.state.workspaces[0].layout.len(), 0);
    assert_eq!(h.focus_id(), None);
    assert!(h.state.space.elements().next().is_none());
    // XDG remapping starts with a new unbuffered configure handshake.
    h.request(Request::Sync);
    h.request(Request::Map(id));
    assert_eq!(h.state.workspaces[0].layout.len(), 1);
    assert_eq!(h.state.visible_windows().len(), 1);
}

#[test]
fn empty_workspace_and_move_clear_hidden_keyboard_focus() {
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    h.state.switch_workspace(1);
    assert_eq!(h.focus_id(), None);
    h.state.switch_workspace(0);
    assert_eq!(h.focus_id(), Some(first));
    h.state.move_to_workspace(2);
    assert_eq!(h.focus_id(), None);
    assert!(h.state.visible_windows().is_empty());
    h.state.switch_workspace(2);
    assert_eq!(h.focus_id(), Some(first));
}

#[test]
fn floating_visibility_raise_and_retile_use_consistent_geometry() {
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    h.state.toggle_floating();
    let second = h.request(Request::Create(true));
    h.state.toggle_floating();
    let first_window = h.window(first);
    h.state.raise_window(&first_window);
    assert_eq!(h.state.visible_windows()[0], first_window);
    h.state.switch_workspace(1);
    assert!(h.state.visible_windows().is_empty());
    h.state.switch_workspace(0);
    h.state.set_keyboard_focus_with_selection(
        first_window.toplevel().map(|t| t.wl_surface().clone()),
        smithay::utils::SERIAL_COUNTER.next_serial(),
    );
    h.state.start_drag(&first_window);
    h.state.pointer_location = (500.0, 400.0).into();
    h.state.update_drag();
    h.state.end_drag();
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let target = h.state.animations.get_target(&first_window).unwrap();
    assert_eq!(
        h.state.space.element_location(&first_window).unwrap(),
        target.to_point()
    );
    assert!(h.state.is_floating(&h.window(second)));
}

#[test]
fn lock_refuses_protocol_unlock_and_new_client_focus() {
    use smithay::wayland::session_lock::SessionLockHandler;
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.state.begin_internal_lock();
    assert_eq!(h.focus_id(), None);
    assert!(h.state.visible_windows().is_empty());
    h.request(Request::Create(true));
    assert_eq!(h.focus_id(), None);
    h.state.unlock();
    assert!(h.state.locked);
    h.state.switch_workspace(1);
    assert_eq!(h.state.active_workspace, 0);
    for interface in [
        "ext_session_lock_manager_v1",
        "zwp_virtual_keyboard_manager_v1",
        "zwp_input_method_manager_v2",
        "zwp_linux_dmabuf_v1",
    ] {
        assert!(
            !h.globals.iter().any(|g| g == interface),
            "incomplete privileged interface: {interface}"
        );
    }
}

#[test]
fn failed_authentication_keeps_lock_and_success_restores_focus() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.begin_internal_lock();
    let (sender, receiver) = mpsc::channel();
    h.state.auth_pending = Some(receiver);
    h.state.poll_authentication();
    assert!(h.state.locked);
    sender.send(Err("test failure".into())).unwrap();
    h.state.poll_authentication();
    assert!(h.state.locked);
    assert!(h.state.password_error.is_some());
    let (sender, receiver) = mpsc::channel();
    h.state.auth_pending = Some(receiver);
    sender.send(Ok(())).unwrap();
    h.state.poll_authentication();
    assert!(!h.state.locked);
    assert_eq!(h.focus_id(), Some(id));
}

#[test]
fn fullscreen_ack_does_not_shift_other_tiled_slots() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let second = h.request(Request::Create(true));
    let window = h.window(second);
    let original = h.state.animations.get_target(&window).unwrap();
    h.state.toggle_fullscreen();
    assert!(h.state.visible_fullscreen().is_none());
    let pending = h.state.animations.get_target(&window).unwrap();
    assert_eq!(original.width, pending.width);
    assert_eq!(original.height, pending.height);
    h.request(Request::Sync);
    // A configure acknowledgement is only applied to current_state on commit.
    h.request(Request::Map(second));
    assert_eq!(h.state.visible_fullscreen(), Some(&window));
    let third = h.request(Request::Create(true));
    let area = h.state.usable_area();
    let expected = h.state.workspaces[0].layout.arrange(area);
    let target = h.state.animations.get_target(&h.window(third)).unwrap();
    assert_eq!(target.x, expected[2].x);
    assert_eq!(target.y, expected[2].y);
    h.state.switch_workspace(1);
    assert!(h.state.visible_fullscreen().is_none());
}

#[test]
#[ignore = "requires a readable N100 render node; run explicitly without a desktop session"]
fn n100_offscreen_gpu_renders_clients_and_hides_them_when_locked() {
    use smithay::backend::{
        allocator::Fourcc,
        allocator::gbm::GbmDevice,
        egl::{EGLContext, EGLDisplay},
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
        },
    };
    use smithay::utils::{DeviceFd, Rectangle};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .unwrap();
    let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).unwrap();
    // SAFETY: EGL owns references to the live GBM device; all rendering stays on this thread.
    let display = unsafe { EGLDisplay::new(gbm) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    let mut renderer = unsafe { GlesRenderer::new(context) }.unwrap();
    let shaders = crate::renderer::shaders::LingxiShaders::compile(&mut renderer);
    assert!(shaders.is_some(), "N100 must compile Lingxi's shaders");
    let mut texture: GlesTexture = renderer
        .create_buffer(Fourcc::Argb8888, (1280, 720).into())
        .unwrap();
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let output = h.state.space.outputs().next().unwrap().clone();
    let mut tracker = OutputDamageTracker::from_output(&output);
    let mut pixels = Vec::new();
    for locked in [false, true] {
        if locked {
            h.state.begin_internal_lock();
        }
        let elements =
            crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &output, None);
        let mut framebuffer = renderer.bind(&mut texture).unwrap();
        let result = tracker
            .render_output(
                &mut renderer,
                &mut framebuffer,
                0,
                &elements,
                [0.1, 0.1, 0.1, 1.0],
            )
            .unwrap();
        result.sync.wait().unwrap();
        let mapping = renderer
            .copy_framebuffer(
                &framebuffer,
                Rectangle::from_size((1280, 720).into()),
                Fourcc::Argb8888,
            )
            .unwrap();
        drop(framebuffer);
        pixels.push(renderer.map_texture(&mapping).unwrap().to_vec());
    }
    let contains_client = |data: &[u8]| {
        data.chunks_exact(4)
            .any(|p| p == [0x20, 0x40, 0xe0, 0xff] || p == [0xe0, 0x40, 0x20, 0xff])
    };
    assert!(
        contains_client(&pixels[0]),
        "real client pixels absent from unlocked scene"
    );
    assert!(
        !contains_client(&pixels[1]),
        "client pixels leaked through lock scene"
    );
}
