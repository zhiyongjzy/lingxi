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

use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

enum Request {
    Create(bool),
    CreateLayer(i32, bool),
    DestroyLayer(u32),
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
struct ClientLayer {
    surface: wl_surface::WlSurface,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    buffer: wl_buffer::WlBuffer,
}
impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure { serial, .. } = event {
            layer.ack_configure(serial);
        }
    }
}
delegate_noop!(TestClient: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);

fn shm_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<TestClient>,
    size: (i32, i32),
) -> wl_buffer::WlBuffer {
    use std::io::Write;
    use std::os::fd::{AsFd, FromRawFd};
    let name = std::ffi::CString::new("lingxi-test").unwrap();
    // SAFETY: constant valid name, successful fd ownership passes to File exactly once.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0);
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let bytes = size.0 * size.1 * 4;
    file.set_len(bytes as u64).unwrap();
    file.write_all(&[0x20, 0x40, 0xe0, 0xff].repeat((size.0 * size.1) as usize))
        .unwrap();
    let pool = shm.create_pool(file.as_fd(), bytes, qh, ());
    let buffer = pool.create_buffer(
        0,
        size.0,
        size.1,
        size.0 * 4,
        wl_shm::Format::Argb8888,
        qh,
        (),
    );
    pool.destroy();
    buffer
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
            let layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 =
                globals.bind(&qh, 1..=4, ()).unwrap();
            let mut layers = HashMap::<u32, ClientLayer>::new();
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
                        let buffer = shm_buffer(&shm, &qh, (64, 64));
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
                    Request::CreateLayer(exclusive, keyboard) => {
                        let surface = compositor.create_surface(&qh, ());
                        let layer = layer_shell.get_layer_surface(
                            &surface,
                            None,
                            zwlr_layer_shell_v1::Layer::Top,
                            "lingxi-test".into(),
                            &qh,
                            (),
                        );
                        layer.set_size(0, 40);
                        layer.set_anchor(
                            zwlr_layer_surface_v1::Anchor::Top
                                | zwlr_layer_surface_v1::Anchor::Left
                                | zwlr_layer_surface_v1::Anchor::Right,
                        );
                        layer.set_exclusive_zone(exclusive);
                        layer.set_keyboard_interactivity(if keyboard {
                            zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive
                        } else {
                            zwlr_layer_surface_v1::KeyboardInteractivity::None
                        });
                        surface.commit();
                        queue.roundtrip(&mut client).unwrap();
                        let buffer = shm_buffer(&shm, &qh, (64, 40));
                        surface.attach(Some(&buffer), 0, 0);
                        surface.damage(0, 0, 64, 40);
                        surface.commit();
                        let id = surface.id().protocol_id();
                        layers.insert(
                            id,
                            ClientLayer {
                                surface,
                                layer,
                                buffer,
                            },
                        );
                        id
                    }
                    Request::DestroyLayer(id) => {
                        let layer = layers.remove(&id).unwrap();
                        layer.layer.destroy();
                        layer.surface.destroy();
                        layer.buffer.destroy();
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
        self.state.validate_model().unwrap();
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
            .window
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
fn native_activation_tracks_focus_and_lock_state() {
    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    let second = h.request(Request::Create(true));
    h.request(Request::Map(first));
    h.request(Request::Map(second));
    assert!(
        !h.window(first)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Activated)
    );
    assert!(
        h.window(second)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Activated)
    );
    h.state.begin_internal_lock();
    h.request(Request::Sync);
    h.request(Request::Map(second));
    assert!(
        !h.window(second)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Activated)
    );
    assert_eq!(h.focus_id(), None);
}

#[test]
fn mapping_out_of_creation_order_keeps_stable_layout_keys() {
    let mut h = Harness::new();
    let first = h.request(Request::Create(false));
    let second = h.request(Request::Create(true));
    h.request(Request::Map(first));
    let keys = h.state.workspaces[0].layout.keys();
    assert_eq!(
        keys,
        [
            h.state.window_id(&h.window(second)).unwrap(),
            h.state.window_id(&h.window(first)).unwrap()
        ]
    );
    h.request(Request::Destroy(first));
    assert_eq!(
        h.state.workspaces[0].layout.keys(),
        [h.state.window_id(&h.window(second)).unwrap()]
    );
    assert!(h.state.validate_model().is_ok());
}

#[test]
fn window_identity_survives_unmap_and_is_not_reused_after_destroy() {
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    let id = h.state.window_id(&h.window(first)).unwrap();
    h.request(Request::Unmap(first));
    h.request(Request::Map(first));
    assert_eq!(h.state.window_id(&h.window(first)), Some(id));
    h.request(Request::Destroy(first));
    let second = h.request(Request::Create(true));
    assert_ne!(h.state.window_id(&h.window(second)), Some(id));
}

#[test]
fn moving_floating_window_transfers_metadata_and_background_close_cleans_owner() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    h.state.toggle_floating();
    let geo = h.state.floating_geo(&window).unwrap();
    h.state.move_to_workspace(2);
    assert!(!h.state.workspaces[0].floating.contains(&window));
    assert!(h.state.workspaces[2].floating.contains(&window));
    assert_eq!(h.state.floating_geo(&window), Some(geo));
    assert_eq!(h.state.workspace_of(&window), Some(2));
    h.request(Request::Destroy(id));
    assert!(h.state.workspaces[2].floating.windows().next().is_none());
    assert!(h.state.validate_model().is_ok());
}

#[test]
fn repeated_workspace_lifecycles_preserve_model_invariants() {
    let mut h = Harness::new();
    for round in 0..30 {
        h.state.switch_workspace(round % 5);
        let id = h.request(Request::Create(true));
        h.state.toggle_floating();
        h.state.move_to_workspace((round + 1) % 5);
        h.state.switch_workspace((round + 1) % 5);
        h.state.toggle_floating();
        h.request(Request::Unmap(id));
        h.request(Request::Map(id));
        h.state.switch_workspace((round + 2) % 5);
        h.request(Request::Destroy(id));
        assert!(h.state.validate_model().is_ok());
    }
    assert!(h.state.by_surface.is_empty());
    assert!(
        h.state
            .workspaces
            .iter()
            .all(|ws| ws.layout.is_empty() && ws.windows.is_empty())
    );
}

#[test]
fn direct_floating_move_cancels_reflow_and_one_pixel_retarget_is_applied() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    let original = h.state.animations.get_target(&window).unwrap();
    h.state.animations.retarget(&[(
        window.clone(),
        super::window::AnimatedRect {
            x: original.x + 1.0,
            ..original
        },
    )]);
    h.state.pre_render_tick();
    assert_eq!(
        h.state.space.element_location(&window).unwrap().x,
        original.x as i32 + 1
    );
    h.state.animations.duration = Duration::from_secs(1);
    h.state.toggle_floating();
    h.state.move_floating_focused(50.0, 0.0);
    let geo = h.state.floating_geo(&window).unwrap();
    h.state.pre_render_tick();
    assert_eq!(
        h.state.space.element_location(&window).unwrap().x,
        geo.x as i32
    );
    assert!(!h.state.animations.has_active_animations());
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
fn moving_fullscreen_clears_the_targets_previous_fullscreen_state() {
    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    h.state.toggle_fullscreen();
    h.request(Request::Sync);
    h.request(Request::Map(first));
    h.state.switch_workspace(1);
    let second = h.request(Request::Create(true));
    h.state.toggle_fullscreen();
    h.request(Request::Sync);
    h.request(Request::Map(second));
    h.state.switch_workspace(0);
    h.state.move_to_workspace(1);
    h.request(Request::Sync);
    h.request(Request::Map(second));
    assert!(
        !h.window(second)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Fullscreen)
    );
    assert_eq!(h.state.workspaces[1].fullscreen, Some(h.window(first)));
    assert!(h.state.validate_model().is_ok());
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
        let unchanged =
            crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &output, None);
        let mut framebuffer = renderer.bind(&mut texture).unwrap();
        let result = tracker
            .render_output(
                &mut renderer,
                &mut framebuffer,
                1,
                &unchanged,
                [0.1, 0.1, 0.1, 1.0],
            )
            .unwrap();
        assert!(
            result.damage.is_none(),
            "unchanged scene must reuse decoration identities"
        );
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

#[test]
fn layer_reservations_resize_tiles_and_release_on_destroy() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    let initial = h.state.animations.get_target(&window).unwrap();
    let layer = h.request(Request::CreateLayer(40, false));
    assert_eq!(h.focus_id(), Some(id));
    let reserved = h.state.animations.get_target(&window).unwrap();
    assert_eq!(reserved.y, initial.y + 40.0);
    assert_eq!(reserved.height, initial.height - 40.0);
    h.request(Request::DestroyLayer(layer));
    assert_eq!(h.state.animations.get_target(&window).unwrap().y, initial.y);
    let overlay = h.request(Request::CreateLayer(-1, false));
    assert_eq!(h.state.animations.get_target(&window).unwrap().y, initial.y);
    h.request(Request::DestroyLayer(overlay));
}

#[test]
fn exclusive_layer_focus_respects_lock_and_restores_window_focus() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let layer = h.request(Request::CreateLayer(-1, true));
    assert_eq!(h.focus_id(), Some(layer));
    h.request(Request::DestroyLayer(layer));
    assert_eq!(h.focus_id(), Some(id));
    h.state.begin_internal_lock();
    let layer = h.request(Request::CreateLayer(-1, true));
    assert_eq!(h.focus_id(), None);
    h.request(Request::DestroyLayer(layer));
    assert!(h.state.locked);
}
