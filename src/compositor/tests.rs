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
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    },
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
    Limits(u32, i32, i32, i32, i32),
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
                button: 0x110,
                state: ButtonState::Pressed,
            },
        });
    assert_eq!(h.focus_id(), None);
    assert!(h.state.drag_window.is_none());
}

#[test]
fn quit_requires_fresh_unmodified_confirmation_and_can_be_cancelled() {
    use crate::input::controls::Mode;
    let mut h = Harness::new();
    key(&mut h, 28, true); // Enter held before the dialog cannot confirm it.
    key(&mut h, 125, true);
    key(&mut h, 42, true);
    key(&mut h, 18, true); // Super+Shift+E
    assert_eq!(h.state.controls.mode, Mode::Quit);
    assert!(!h.state.shutdown_requested);
    key(&mut h, 28, true);
    assert!(!h.state.shutdown_requested);
    for code in [18, 42, 125, 28] {
        key(&mut h, code, false);
    }
    key(&mut h, 1, true);
    key(&mut h, 1, false); // Escape
    assert_eq!(h.state.controls.mode, Mode::Normal);
    assert!(!h.state.shutdown_requested);
    key(&mut h, 125, true);
    key(&mut h, 42, true);
    key(&mut h, 18, true);
    for code in [18, 42, 125] {
        key(&mut h, code, false);
    }
    key(&mut h, 28, true);
    assert!(h.state.shutdown_requested);
}

#[test]
fn resize_mode_changes_current_window_locally_and_consumes_releases() {
    use crate::input::controls::Mode;
    let mut h = Harness::new();
    for _ in 0..3 {
        h.request(Request::Create(true));
    }
    let before = h.state.workspaces[0].layout.arrange(h.state.usable_area());
    key(&mut h, 125, true);
    key(&mut h, 19, true);
    key(&mut h, 19, false);
    key(&mut h, 125, false); // Super+R
    assert!(matches!(h.state.controls.mode, Mode::Resize(_)));
    key(&mut h, 36, true);
    key(&mut h, 36, false); // J grows bottom child height
    let after = h.state.workspaces[0].layout.arrange(h.state.usable_area());
    assert_eq!(after[0], before[0]);
    assert_eq!(after[2].width, before[2].width);
    assert_eq!(after[2].height, before[2].height + 10.0);
    assert!(h.state.controls.consumed.is_empty());
    key(&mut h, 28, true);
    key(&mut h, 28, false);
    assert_eq!(h.state.controls.mode, Mode::Normal);
    // Old Super+Ctrl+L has no default binding and cannot mutate the tree.
    key(&mut h, 125, true);
    key(&mut h, 29, true);
    key(&mut h, 38, true);
    assert_eq!(
        after,
        h.state.workspaces[0].layout.arrange(h.state.usable_area())
    );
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
                event: super::test_input::TestButton {
                    button: 0x110,
                    state,
                },
            });
    }
    assert!(h.state.drag_window.is_none());
    key(&mut h, 125, true);
    h.state
        .handle_input::<super::test_input::TestBackend>(InputEvent::PointerButton {
            event: super::test_input::TestButton {
                button: 0x110,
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
    events: Arc<std::sync::Mutex<ProtocolEvents>>,
}
#[derive(Default)]
struct ProtocolEvents {
    keys: Vec<(u32, bool)>,
    buttons: Vec<(u32, bool)>,
    close: Vec<u32>,
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key {
            key,
            state: key_state,
            ..
        } = event
        {
            state.events.lock().unwrap().keys.push((
                key,
                key_state == wayland_client::WEnum::Value(wl_keyboard::KeyState::Pressed),
            ));
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button {
            button,
            state: button_state,
            ..
        } = event
        {
            state.events.lock().unwrap().buttons.push((
                button,
                button_state == wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed),
            ));
        }
    }
}
impl Dispatch<xdg_toplevel::XdgToplevel, ()> for TestClient {
    fn event(
        state: &mut Self,
        top: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Close = event {
            state
                .events
                .lock()
                .unwrap()
                .close
                .push(top.id().protocol_id());
        }
    }
}
delegate_noop!(TestClient: ignore wl_seat::WlSeat);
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

struct Harness {
    display: Display<LingxiState>,
    state: LingxiState,
    requests: mpsc::Sender<Request>,
    replies: mpsc::Receiver<u32>,
    client: Option<std::thread::JoinHandle<()>>,
    globals: Vec<String>,
    events: Arc<std::sync::Mutex<ProtocolEvents>>,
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
        let events = Arc::new(std::sync::Mutex::new(ProtocolEvents::default()));
        let client_events = events.clone();
        let worker = std::thread::spawn(move || {
            let connection = Connection::from_socket(client).unwrap();
            let (globals, mut queue) = registry_queue_init::<TestClient>(&connection).unwrap();
            let mut client = TestClient {
                events: client_events,
                ..TestClient::default()
            };
            client.globals = globals
                .contents()
                .with_list(|list| list.iter().map(|g| g.interface.clone()).collect());
            global_sender.send(client.globals.clone()).unwrap();
            let qh = queue.handle();
            let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=6, ()).unwrap();
            let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=9, ()).unwrap();
            let _keyboard = seat.get_keyboard(&qh, ());
            let _pointer = seat.get_pointer(&qh, ());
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
                    Request::Limits(id, minw, minh, maxw, maxh) => {
                        let w = &windows[&id];
                        w.top.set_min_size(minw, minh);
                        w.top.set_max_size(maxw, maxh);
                        w.surface.commit();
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
            events,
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
    let focused = h
        .state
        .focused_window()
        .and_then(|w| h.state.window_id(&w))
        .unwrap();
    use crate::input::controls::Mode;
    for phase in 0..6 {
        h.state.controls.mode = match phase {
            1 => Mode::Resize(focused),
            2 => Mode::Quit,
            3 => Mode::Help(0),
            _ => Mode::Normal,
        };
        if phase == 5 {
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
        !contains_client(&pixels[5]),
        "client pixels leaked through lock scene"
    );
    for phase in [1, 2, 3] {
        assert!(
            pixels[phase]
                .chunks_exact(4)
                .filter(|p| p[0] > 215 && p[1] > 215 && p[2] > 215)
                .count()
                > 100,
            "mode {phase} must have readable HUD text"
        );
    }
    assert_eq!(
        pixels[0], pixels[4],
        "closing HUD must fully restore the scene"
    );
    if let Ok(directory) = std::env::var("LINGXI_TEST_ARTIFACT_DIR") {
        std::fs::create_dir_all(&directory).unwrap();
        for (phase, name) in [(1, "resize"), (2, "quit"), (3, "help")] {
            let mut ppm = b"P6\n1280 720\n255\n".to_vec();
            for pixel in pixels[phase].chunks_exact(4) {
                ppm.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
            std::fs::write(
                std::path::Path::new(&directory).join(format!("{name}.ppm")),
                ppm,
            )
            .unwrap();
        }
    }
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

fn tap(h: &mut Harness, code: u32) {
    key(h, code, true);
    key(h, code, false);
}
fn button(h: &mut Harness, code: u32, pressed: bool) {
    use smithay::backend::input::{ButtonState, InputEvent};
    h.state
        .handle_input::<super::test_input::TestBackend>(InputEvent::PointerButton {
            event: super::test_input::TestButton {
                button: code,
                state: if pressed {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                },
            },
        });
}
#[test]
fn spatial_focus_move_and_mru_match_display_geometry_and_focus_history() {
    let mut h = Harness::new();
    let left = h.request(Request::Create(true));
    let top = h.request(Request::Create(true));
    let bottom = h.request(Request::Create(true));
    key(&mut h, 125, true);
    tap(&mut h, 103); // Super+Up
    assert_eq!(h.focus_id(), Some(top));
    tap(&mut h, 105);
    assert_eq!(h.focus_id(), Some(left));
    tap(&mut h, 106);
    assert_eq!(h.focus_id(), Some(top));
    key(&mut h, 42, true);
    tap(&mut h, 108);
    key(&mut h, 42, false); // swap top downward
    assert_eq!(h.focus_id(), Some(top));
    let arrangement = h.state.workspaces[0]
        .layout
        .arrange_keyed(h.state.usable_area());
    assert_eq!(arrangement[2].0, h.state.window_id(&h.window(top)).unwrap());
    tap(&mut h, 103);
    assert_eq!(h.focus_id(), Some(bottom));
    key(&mut h, 125, false);
    // Freeze MRU while cycling so multiple Tab presses do not toggle just two.
    key(&mut h, 56, true);
    tap(&mut h, 15);
    assert_eq!(h.focus_id(), Some(top));
    tap(&mut h, 15);
    assert_eq!(h.focus_id(), Some(left));
    key(&mut h, 56, false);
    assert!(h.state.controls.switcher.is_none());
    key(&mut h, 56, true);
    tap(&mut h, 15);
    key(&mut h, 56, false);
    assert_eq!(h.focus_id(), Some(bottom));
}
#[test]
fn close_is_one_shot_and_shortcut_releases_do_not_leak_to_client() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.events.lock().unwrap().keys.clear();
    key(&mut h, 125, true);
    key(&mut h, 16, true);
    key(&mut h, 16, true); // duplicate close press
    h.state.pre_render_tick();
    key(&mut h, 16, false);
    key(&mut h, 125, false);
    h.request(Request::Sync);
    let e = h.events.lock().unwrap();
    assert_eq!(e.close.len(), 1);
    assert!(!e.keys.iter().any(|(k, _)| *k == 16));
    drop(e);
    // Ctrl+C and its release remain available to the application.
    key(&mut h, 29, true);
    tap(&mut h, 46);
    key(&mut h, 29, false);
    h.request(Request::Sync);
    let e = h.events.lock().unwrap();
    assert!(e.keys.contains(&(46, true)) && e.keys.contains(&(46, false)));
}
#[test]
fn repeat_resizes_until_release_and_modes_end_on_workspace_or_destroy() {
    use crate::input::controls::Mode;
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let id = h.request(Request::Create(true));
    key(&mut h, 125, true);
    tap(&mut h, 19);
    key(&mut h, 125, false); // resize
    let before = h.state.workspaces[0].layout.arrange(h.state.usable_area());
    key(&mut h, 38, true);
    h.state.controls.repeat.as_mut().unwrap().next = Instant::now() - Duration::from_millis(1);
    h.state.pre_render_tick();
    key(&mut h, 38, false);
    let after = h.state.workspaces[0].layout.arrange(h.state.usable_area());
    assert_eq!(after[1].width, before[1].width + 20.0);
    assert!(h.state.controls.repeat.is_none());
    h.state.switch_workspace(1);
    assert_eq!(h.state.controls.mode, Mode::Normal);
    h.state.switch_workspace(0);
    key(&mut h, 125, true);
    tap(&mut h, 19);
    key(&mut h, 125, false);
    h.request(Request::Destroy(id));
    assert_eq!(h.state.controls.mode, Mode::Normal);
}
#[test]
fn floating_mouse_resize_obeys_limits_cancels_and_preserves_plain_right_click() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.request(Request::Limits(id, 240, 180, 600, 400));
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let w = h.window(id);
    let original = h.state.floating_geo(&w).unwrap();
    // Buffer is 64px in this protocol probe; start inside its top-left corner.
    h.state.pointer_location = (original.x + 10.0, original.y + 10.0).into();
    key(&mut h, 125, true);
    button(&mut h, 0x111, true);
    assert!(h.state.controls.gesture.is_some());
    h.state.pointer_location = (original.x + 1000.0, original.y + 1000.0).into();
    h.state.update_pointer_gesture();
    let small = h.state.floating_geo(&w).unwrap();
    assert_eq!((small.width, small.height), (240.0, 180.0));
    tap(&mut h, 1); // Escape rolls back
    assert_eq!(h.state.floating_geo(&w).unwrap(), original);
    button(&mut h, 0x111, false);
    key(&mut h, 125, false);
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().buttons.is_empty());
    // Ordinary right click still reaches native client, including release.
    h.state.pointer_location = (original.x + 10.0, original.y + 10.0).into();
    let pointer = h.state.seat.get_pointer().unwrap();
    pointer.motion(
        &mut h.state,
        Some((
            w.toplevel().unwrap().wl_surface().clone(),
            (original.x, original.y).into(),
        )),
        &smithay::input::pointer::MotionEvent {
            location: (original.x + 10.0, original.y + 10.0).into(),
            serial: smithay::utils::SERIAL_COUNTER.next_serial(),
            time: 1000,
        },
    );
    pointer.frame(&mut h.state);
    button(&mut h, 0x111, true);
    button(&mut h, 0x111, false);
    h.request(Request::Sync);
    assert_eq!(
        h.events.lock().unwrap().buttons,
        vec![(0x111, true), (0x111, false)]
    );
}
#[test]
fn unbound_pointer_and_move_keys_do_not_have_hardcoded_fallbacks() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let c = LingxiConfig::parse("[[binds]]\nkeys='Super+Shift+Right'\naction='unbind'\n[[binds]]\nkeys='Super+MouseLeft'\naction='unbind'").unwrap();
    h.state.keybinds = Arc::new(c.parsed_binds());
    let w = h.window(id);
    let before = h.state.floating_geo(&w).unwrap();
    key(&mut h, 125, true);
    key(&mut h, 42, true);
    tap(&mut h, 106);
    key(&mut h, 42, false);
    assert_eq!(h.state.floating_geo(&w).unwrap(), before);
    h.state.pointer_location = (before.x + 10.0, before.y + 10.0).into();
    button(&mut h, 0x110, true);
    assert!(h.state.controls.gesture.is_none() && h.state.drag_window.is_none());
}

#[test]
fn help_and_quit_cancel_active_drag_and_default_lock_does_not_claim_protection() {
    use crate::input::{Action, controls::Mode};
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let w = h.window(id);
    let geo = h.state.floating_geo(&w).unwrap();
    h.state.pointer_location = (geo.x + 10.0, geo.y + 10.0).into();
    key(&mut h, 125, true);
    button(&mut h, 0x110, true);
    assert!(h.state.controls.gesture.is_some());
    tap(&mut h, 59); // Super+F1
    assert!(matches!(h.state.controls.mode, Mode::Help(_)));
    assert!(h.state.controls.gesture.is_none() && h.state.drag_window.is_none());
    button(&mut h, 0x110, false);
    tap(&mut h, 1);
    tap(&mut h, 38);
    key(&mut h, 125, false);
    assert!(!h.state.locked);
    assert!(h.state.controls.notice.is_some());
    h.state.execute_action(Action::Quit);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    assert_eq!(h.state.controls.mode, Mode::Normal);
    assert!(!h.state.shutdown_requested);
}
#[test]
fn seat_pause_cancels_repeat_and_clears_stale_modifiers() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.request(Request::Create(true));
    key(&mut h, 125, true);
    key(&mut h, 106, true);
    assert!(h.state.controls.repeat.is_some());
    h.state.suspend_shortcuts();
    assert!(h.state.controls.repeat.is_none() && h.state.controls.pressed.is_empty());
    assert!(!h.state.seat.get_keyboard().unwrap().modifier_state().logo);
}

fn motion(h: &mut Harness, dx: f64, dy: f64) {
    h.state.handle_input::<super::test_input::TestBackend>(
        smithay::backend::input::InputEvent::PointerMotion {
            event: super::test_input::TestMotion { dx, dy },
        },
    );
}
#[test]
fn tiled_mouse_resize_and_move_use_production_pointer_route() {
    let mut h = Harness::new();
    let left = h.request(Request::Create(true));
    let top = h.request(Request::Create(true));
    let bottom = h.request(Request::Create(true));
    let before = h.state.workspaces[0].layout.arrange(h.state.usable_area());
    h.state.pointer_location = (before[2].x + 10.0, before[2].y + 10.0).into();
    key(&mut h, 125, true);
    button(&mut h, 0x111, true);
    motion(&mut h, 0.0, -10.0);
    button(&mut h, 0x111, false);
    let after = h.state.workspaces[0].layout.arrange(h.state.usable_area());
    assert_eq!(before[0], after[0]);
    assert_eq!(before[2].width, after[2].width);
    assert_eq!(before[2].height + 10.0, after[2].height);
    assert_eq!(h.focus_id(), Some(bottom));
    h.state.pointer_location = (after[2].x + 10.0, after[2].y + 10.0).into();
    button(&mut h, 0x110, true);
    motion(&mut h, 0.0, after[1].y - after[2].y);
    button(&mut h, 0x110, false);
    key(&mut h, 125, false);
    let arranged = h.state.workspaces[0]
        .layout
        .arrange_keyed(h.state.usable_area());
    assert_eq!(arranged[0].0, h.state.window_id(&h.window(left)).unwrap());
    assert_eq!(arranged[1].0, h.state.window_id(&h.window(bottom)).unwrap());
    assert_eq!(arranged[2].0, h.state.window_id(&h.window(top)).unwrap());
    assert_eq!(h.focus_id(), Some(bottom));
    assert!(h.state.controls.gesture.is_none());
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().buttons.is_empty());
}

#[test]
fn held_mru_repeats_without_reordering_candidates_and_stops_when_alt_releases() {
    let mut h = Harness::new();
    let a = h.request(Request::Create(true));
    let b = h.request(Request::Create(true));
    h.request(Request::Create(true));
    key(&mut h, 56, true);
    key(&mut h, 15, true);
    assert_eq!(h.focus_id(), Some(b));
    h.state.controls.repeat.as_mut().unwrap().next = Instant::now() - Duration::from_millis(1);
    h.state.pre_render_tick();
    assert_eq!(h.focus_id(), Some(a));
    key(&mut h, 56, false);
    assert!(h.state.controls.repeat.is_none() && h.state.controls.switcher.is_none());
    key(&mut h, 15, false);
}
