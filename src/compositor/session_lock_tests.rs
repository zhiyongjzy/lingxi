//! Real protocol clients exercise ownership, presentation and recovery boundaries.
use super::*;
use smithay::{
    reexports::{calloop::EventLoop, wayland_server::Display},
    utils::Transform,
};
use std::{
    sync::{Arc, mpsc},
    thread,
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_output, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    },
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1 as manager, ext_session_lock_surface_v1 as surface,
    ext_session_lock_v1 as lock,
};

#[derive(Default)]
struct Probe {
    locked: bool,
    size: Option<(u32, u32)>,
    keys: Vec<(u32, bool)>,
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Probe {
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
macro_rules! noop {
    ($($ty:ty),*)=>{$(impl Dispatch<$ty,()> for Probe {
        fn event(_: &mut Self,_:&$ty,_:<$ty as Proxy>::Event,_:&(),_:&Connection,_:&QueueHandle<Self>) {}
    })*};
}
noop!(
    wl_compositor::WlCompositor,
    wl_output::WlOutput,
    wl_surface::WlSurface,
    wl_seat::WlSeat,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    manager::ExtSessionLockManagerV1
);
impl Dispatch<wl_keyboard::WlKeyboard, ()> for Probe {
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
            state.keys.push((
                key,
                key_state == wayland_client::WEnum::Value(wl_keyboard::KeyState::Pressed),
            ));
        }
    }
}
impl Dispatch<lock::ExtSessionLockV1, ()> for Probe {
    fn event(
        state: &mut Self,
        _: &lock::ExtSessionLockV1,
        event: lock::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, lock::Event::Locked) {
            state.locked = true;
        }
    }
}
impl Dispatch<surface::ExtSessionLockSurfaceV1, ()> for Probe {
    fn event(
        state: &mut Self,
        object: &surface::ExtSessionLockSurfaceV1,
        event: surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let surface::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            state.size = Some((width, height));
            object.ack_configure(serial);
        }
    }
}
enum Op {
    Lock,
    Surface(usize),
    Buffer(u32),
    DestroySurface,
    DuplicateOutput,
    Unlock,
    RejectedUnlock,
    Ping,
    Stop,
}
#[derive(Debug)]
struct Snapshot {
    locked: bool,
    size: Option<(u32, u32)>,
    failed: bool,
    keys: Vec<(u32, bool)>,
}
struct Fixture {
    state: LingxiState,
    display: Display<LingxiState>,
    _event_loop: EventLoop<'static, ()>,
    commands: mpsc::Sender<Op>,
    events: mpsc::Receiver<Snapshot>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Fixture {
    fn new() -> Self {
        let display = Display::new().unwrap();
        let event_loop = EventLoop::try_new().unwrap();
        let mut state = LingxiState::new(
            &display,
            event_loop.get_signal(),
            crate::config::LingxiConfig::default(),
        );
        let mut desired = Vec::new();
        for (i, x) in [0, 100].into_iter().enumerate() {
            let output = Output::new(
                format!("LOCK-{i}"),
                smithay::output::PhysicalProperties {
                    size: (1, 1).into(),
                    subpixel: smithay::output::Subpixel::Unknown,
                    make: "test".into(),
                    model: "test".into(),
                },
            );
            let mode = smithay::output::Mode {
                size: (100, 80).into(),
                refresh: 60_000,
            };
            output.change_current_state(
                Some(mode),
                Some(Transform::Normal),
                Some(smithay::output::Scale::Integer(1)),
                Some((x, 0).into()),
            );
            output.set_preferred(mode);
            output.create_global::<LingxiState>(&display.handle());
            desired.push((format!("lock-{i}"), output));
        }
        state.reconcile_outputs(desired);
        let (server, socket) = std::os::unix::net::UnixStream::pair().unwrap();
        let client = display
            .handle()
            .insert_client(
                server,
                Arc::new(ClientState {
                    trusted_lock: true,
                    ..ClientState::default()
                }),
            )
            .unwrap();
        state.session_lock.active = true;
        state.session_lock.epoch = 1;
        state.session_lock.client = Some(client);
        state.protect_session();
        state.sync_lock_outputs();
        let (commands, receiver) = mpsc::channel();
        let (sender, events) = mpsc::channel();
        let worker = thread::spawn(move || {
            let connection = Connection::from_socket(socket).unwrap();
            let (globals, mut queue) = registry_queue_init::<Probe>(&connection).unwrap();
            let qh = queue.handle();
            let mut probe = Probe::default();
            let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=6, ()).unwrap();
            let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).unwrap();
            let manager: manager::ExtSessionLockManagerV1 = globals.bind(&qh, 1..=1, ()).unwrap();
            let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=9, ()).unwrap();
            let _keyboard = seat.get_keyboard(&qh, ());
            let mut names = globals.contents().with_list(|list| {
                list.iter()
                    .filter(|g| g.interface == "wl_output")
                    .map(|g| g.name)
                    .collect::<Vec<_>>()
            });
            names.sort_unstable();
            let outputs = names
                .iter()
                .map(|name| {
                    globals
                        .registry()
                        .bind::<wl_output::WlOutput, _, _>(*name, 4, &qh, ())
                })
                .collect::<Vec<_>>();
            let mut current_lock = None;
            let mut current_surface: Option<surface::ExtSessionLockSurfaceV1> = None;
            let mut wl_surface: Option<wl_surface::WlSurface> = None;
            let _ = sender.send(Snapshot {
                locked: false,
                size: None,
                failed: false,
                keys: Vec::new(),
            });
            while let Ok(op) = receiver.recv() {
                match op {
                    Op::Lock => current_lock = Some(manager.lock(&qh, ())),
                    Op::Surface(index) => {
                        let s = compositor.create_surface(&qh, ());
                        current_surface = Some(current_lock.as_ref().unwrap().get_lock_surface(
                            &s,
                            &outputs[index],
                            &qh,
                            (),
                        ));
                        wl_surface = Some(s);
                    }
                    Op::Buffer(color) => {
                        use std::{
                            io::Write,
                            os::fd::{AsFd, FromRawFd},
                        };
                        let (w, h) = probe.size.unwrap();
                        let fd = unsafe {
                            libc::memfd_create(c"lock-pixels".as_ptr(), libc::MFD_CLOEXEC)
                        };
                        assert!(fd >= 0);
                        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
                        let pixels = color.to_ne_bytes().repeat((w * h) as usize);
                        file.write_all(&pixels).unwrap();
                        let pool = shm.create_pool(file.as_fd(), pixels.len() as i32, &qh, ());
                        let buffer = pool.create_buffer(
                            0,
                            w as i32,
                            h as i32,
                            (w * 4) as i32,
                            wl_shm::Format::Argb8888,
                            &qh,
                            (),
                        );
                        let s = wl_surface.as_ref().unwrap();
                        s.attach(Some(&buffer), 0, 0);
                        s.damage_buffer(0, 0, w as i32, h as i32);
                        s.commit();
                        pool.destroy();
                    }
                    Op::DestroySurface => {
                        current_surface.take().unwrap().destroy();
                        wl_surface.take().unwrap().destroy();
                    }
                    Op::DuplicateOutput => {
                        let alias = globals.registry().bind::<wl_output::WlOutput, _, _>(
                            names[0],
                            4,
                            &qh,
                            (),
                        );
                        let s = compositor.create_surface(&qh, ());
                        let _ =
                            current_lock
                                .as_ref()
                                .unwrap()
                                .get_lock_surface(&s, &alias, &qh, ());
                    }
                    Op::Unlock => current_lock.as_ref().unwrap().unlock_and_destroy(),
                    Op::RejectedUnlock => {
                        let rejected = manager.lock(&qh, ());
                        rejected.unlock_and_destroy();
                    }
                    Op::Ping => {}
                    Op::Stop => break,
                }
                let failed = queue.roundtrip(&mut probe).is_err();
                let _ = sender.send(Snapshot {
                    locked: probe.locked,
                    size: probe.size,
                    failed,
                    keys: probe.keys.clone(),
                });
                if failed {
                    break;
                }
            }
        });
        let mut fixture = Self {
            state,
            display,
            _event_loop: event_loop,
            commands,
            events,
            worker: Some(worker),
        };
        fixture.receive();
        fixture
    }
    fn receive(&mut self) -> Snapshot {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match self.events.try_recv() {
                Ok(event) => return event,
                Err(mpsc::TryRecvError::Disconnected) => panic!("lock client ended without status"),
                Err(_) => {}
            }
            self.display.dispatch_clients(&mut self.state).unwrap();
            self.display.flush_clients().unwrap();
            self.state.tick_session_lock();
            assert!(Instant::now() < deadline, "lock protocol test timeout");
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn request(&mut self, op: Op) -> Snapshot {
        self.commands.send(op).unwrap();
        self.receive()
    }
    fn frames(&self) -> Vec<LockFrame> {
        self.state
            .space
            .outputs()
            .filter_map(|o| self.state.lock_frame(o))
            .collect()
    }
    fn confirm_all(&mut self) {
        for frame in self.frames() {
            self.state.confirm_lock_frame(frame);
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.commands.send(Op::Stop);
        if let Some(client) = &self.state.session_lock.client {
            self.display
                .handle()
                .backend_handle()
                .kill_client(client.id(), DisconnectReason::ConnectionClosed);
        }
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
}

#[test]
fn lock_confirmation_waits_for_every_output_and_ignores_stale_frames() {
    let mut h = Fixture::new();
    assert!(!h.request(Op::Lock).locked);
    let frames = h.frames();
    h.state.confirm_lock_frame(frames[0]);
    assert!(!h.request(Op::Ping).locked);
    h.state.invalidate_lock_outputs();
    h.state.confirm_lock_frame(frames[1]);
    assert!(!h.request(Op::Ping).locked);
    h.confirm_all();
    assert!(h.request(Op::Ping).locked);
    assert!(h.state.locked);
    assert!(h.state.session_lock.confirmed);
}
#[test]
#[ignore = "Known Smithay 0.7 limitation: rejected lock objects still invoke unlock; upstream #2127"]
fn rejected_lock_object_cannot_unlock_a_locked_session() {
    let mut h = Fixture::new();
    h.request(Op::Lock);
    h.confirm_all();
    h.request(Op::Ping);
    assert!(h.request(Op::RejectedUnlock).failed);
    assert!(h.state.locked);
}
#[test]
fn unlock_before_confirmation_is_a_protocol_error_and_keeps_protection() {
    let mut h = Fixture::new();
    h.request(Op::Lock);
    assert!(h.request(Op::Unlock).failed);
    assert!(h.state.locked);
}
#[test]
fn successful_owner_unlock_restores_the_session() {
    let mut h = Fixture::new();
    h.request(Op::Lock);
    h.confirm_all();
    h.request(Op::Ping);
    assert!(!h.request(Op::Unlock).failed);
    assert!(!h.state.locked);
}
#[test]
#[ignore = "Known Smithay 0.7 limitation: destroyed lock surfaces retain output occupancy; upstream #2315"]
fn destroyed_surface_releases_the_canonical_output_for_replacement() {
    let mut h = Fixture::new();
    h.request(Op::Lock);
    assert_eq!(h.request(Op::Surface(0)).size, Some((100, 80)));
    h.request(Op::DestroySurface);
    assert!(!h.request(Op::Surface(0)).failed);
    assert_eq!(h.state.session_lock.surfaces.len(), 1);
}
#[test]
#[ignore = "Known Smithay 0.7 limitation: wl_output aliases bypass duplicate-output checks"]
fn duplicate_output_alias_is_rejected_without_exposing_the_session() {
    let mut h = Fixture::new();
    h.request(Op::Lock);
    h.request(Op::Surface(0));
    assert!(h.request(Op::DuplicateOutput).failed);
    assert!(h.state.locked);
}
#[test]
fn changed_scale_invalidates_output_coverage_and_reconfigures_surface() {
    let mut h = Fixture::new();
    h.request(Op::Lock);
    h.request(Op::Surface(0));
    let output = h
        .state
        .space
        .outputs()
        .find(|o| o.name() == "LOCK-0")
        .unwrap()
        .clone();
    let old = h.state.lock_frame(&output).unwrap();
    output.change_current_state(
        None,
        None,
        Some(smithay::output::Scale::Fractional(1.25)),
        None,
    );
    h.state.output_geometry_changed();
    h.state.confirm_lock_frame(old);
    assert!(h.state.lock_needs_present(&output));
    assert_eq!(h.request(Op::Ping).size, Some((80, 64)));
}

#[test]
fn temporarily_retired_lock_surface_is_reused_without_inactive_input_or_stale_coverage() {
    let mut h = Fixture::new();
    h.request(Op::Lock);
    h.request(Op::Surface(0));
    h.request(Op::Buffer(0xff223344));
    let output = h.state.outputs.get("lock-0").unwrap().clone();
    let other = h.state.outputs.get("lock-1").unwrap().clone();
    let root = h.state.lock_surface(&output).unwrap().wl_surface().clone();
    let old = h.state.lock_frame(&output).unwrap();
    h.confirm_all();
    h.request(Op::Ping);
    h.state
        .reconcile_outputs(vec![("lock-1".into(), other.clone())]);
    h.request(Op::Ping);
    assert_eq!(h.state.session_lock.surfaces.len(), 1);
    assert!(!h.state.lock_allows_surface(&root));
    assert!(h.state.lock_surface(&output).is_none());
    assert!(
        h.state
            .seat
            .get_keyboard()
            .unwrap()
            .current_focus()
            .is_none()
    );
    assert!(
        h.state.lock_snapshot()["ready_outputs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(h.state.output_for_surface(&root).is_none());
    output.change_current_state(
        Some(smithay::output::Mode {
            size: (120, 90).into(),
            refresh: 60_000,
        }),
        None,
        None,
        None,
    );
    h.state.reconcile_outputs(vec![
        ("lock-0".into(), output.clone()),
        ("lock-1".into(), other),
    ]);
    h.state.confirm_lock_frame(old);
    assert!(h.state.lock_needs_present(&output));
    assert_eq!(h.request(Op::Ping).size, Some((120, 90)));
    assert_eq!(h.state.lock_surface(&output).unwrap().wl_surface(), &root);
    assert!(h.state.lock_allows_surface(&root));
    assert_eq!(
        h.state.lock_snapshot()["ready_outputs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        h.state.seat.get_keyboard().unwrap().current_focus(),
        Some(root.into())
    );
}

#[test]
fn lock_surface_request_in_flight_after_output_retirement_gets_initial_configure() {
    let mut h = Fixture::new();
    h.request(Op::Lock);
    let output = h.state.outputs.get("lock-0").unwrap().clone();
    let other = h.state.outputs.get("lock-1").unwrap().clone();
    h.state
        .reconcile_outputs(vec![("lock-1".into(), other.clone())]);
    assert_eq!(h.request(Op::Surface(0)).size, Some((100, 80)));
    assert!(h.state.lock_surface(&output).is_none());
    assert_eq!(h.state.session_lock.surfaces.len(), 1);
    h.state.reconcile_outputs(vec![
        ("lock-0".into(), output.clone()),
        ("lock-1".into(), other),
    ]);
    h.request(Op::Ping);
    assert!(h.state.lock_surface(&output).is_some());
}

#[test]
fn replacement_protocol_output_cannot_inherit_old_lock_surface_by_connector_key() {
    let mut h = Fixture::new();
    h.request(Op::Lock);
    h.request(Op::Surface(0));
    let previous = h.state.outputs.get("lock-0").unwrap().clone();
    let previous_frame = h.state.lock_frame(&previous).unwrap();
    h.confirm_all();
    h.request(Op::Ping);
    let other = h.state.outputs.get("lock-1").unwrap().clone();
    let replacement = Output::new(
        "LOCK-0".into(),
        smithay::output::PhysicalProperties {
            size: (1, 1).into(),
            subpixel: smithay::output::Subpixel::Unknown,
            make: "test".into(),
            model: "replacement".into(),
        },
    );
    replacement.change_current_state(
        previous.current_mode(),
        Some(Transform::Normal),
        Some(smithay::output::Scale::Integer(1)),
        Some((0, 0).into()),
    );
    h.state.reconcile_outputs(vec![
        ("lock-0".into(), replacement.clone()),
        ("lock-1".into(), other),
    ]);
    h.request(Op::Ping);
    assert!(h.state.lock_needs_present(&replacement));
    h.state.confirm_lock_frame(previous_frame);
    assert!(h.state.lock_needs_present(&replacement));
    assert!(h.state.lock_surface(&replacement).is_none());
    assert!(h.state.session_lock.surfaces.is_empty());
    // Even a late role request on the still-bound old output cannot replace
    // the association of the current output that has the same logical ID.
    h.request(Op::DestroySurface);
    assert_eq!(h.request(Op::Surface(0)).size, Some((100, 80)));
    assert!(h.state.session_lock.surfaces.is_empty());
    assert!(h.state.locked);
}
#[test]
fn unavailable_display_never_reports_lock_success() {
    let mut h = Fixture::new();
    h.state.session_lock.display_available = false;
    h.request(Op::Lock);
    h.confirm_all();
    assert!(!h.request(Op::Ping).locked);
    h.state.session_lock.display_available = true;
    h.state.sync_lock_outputs();
    assert!(h.request(Op::Ping).locked);
}

#[test]
fn password_keys_reach_only_the_lock_surface_and_normal_shortcuts_cannot_spawn() {
    use crate::compositor::test_input::{TestBackend, TestKey};
    use smithay::backend::input::{InputEvent, KeyState};
    let mut h = Fixture::new();
    h.request(Op::Lock);
    h.request(Op::Surface(0));
    for (code, state) in [
        (30, KeyState::Pressed),
        (30, KeyState::Released),
        (125, KeyState::Pressed),
        (32, KeyState::Pressed),
        (32, KeyState::Released),
        (125, KeyState::Released),
    ] {
        h.state.handle_input::<TestBackend>(InputEvent::Keyboard {
            event: TestKey { code, state },
        });
    }
    let result = h.request(Op::Ping);
    assert!(result.keys.contains(&(30, true)) && result.keys.contains(&(30, false)));
    assert!(h.state.children.is_empty());
    assert!(h.state.password_input.is_empty());
    assert!(h.state.locked);
    h.state.execute_action(crate::input::Action::Quit);
    h.state
        .execute_action(crate::input::Action::Exec("must never execute".into()));
    assert!(!h.state.shutdown_requested && h.state.children.is_empty());
}

#[test]
fn seat_pause_releases_lock_client_keys_without_replaying_shortcuts() {
    use crate::compositor::test_input::{TestBackend, TestKey};
    use smithay::backend::input::{InputEvent, KeyState};
    let mut h = Fixture::new();
    h.request(Op::Lock);
    h.request(Op::Surface(0));
    h.state.handle_input::<TestBackend>(InputEvent::Keyboard {
        event: TestKey {
            code: 30,
            state: KeyState::Pressed,
        },
    });
    h.state.suspend_shortcuts();
    let result = h.request(Op::Ping);
    assert!(result.keys.contains(&(30, true)) && result.keys.contains(&(30, false)));
    assert!(h.state.controls.pressed.is_empty());
    assert!(h.state.locked);
}

#[test]
fn stale_internal_authentication_success_cannot_unlock_external_session() {
    let mut h = Fixture::new();
    let (sender, receiver) = mpsc::channel();
    h.state.auth_pending = Some(receiver);
    sender.send(Ok(())).unwrap();
    h.state.poll_authentication();
    assert!(h.state.locked);
}

#[test]
fn supervised_process_death_keeps_protection_and_can_be_recovered() {
    let display = Display::new().unwrap();
    let event_loop: EventLoop<'static, ()> = EventLoop::try_new().unwrap();
    let mut config = crate::config::LingxiConfig::default();
    config.lock.command = vec!["/bin/sleep".into(), "30".into()];
    config.lock.restart_limit = 0;
    let mut state = LingxiState::new(&display, event_loop.get_signal(), config);
    state.request_session_lock().unwrap();
    assert!(state.locked);
    let first = state.session_lock.pid.unwrap();
    state.children[0].kill().unwrap();
    state.children[0].wait().unwrap();
    state.pre_render_tick();
    assert!(state.locked);
    assert_eq!(state.session_lock.phase(), "orphaned");
    state.request_session_lock().unwrap();
    assert_ne!(state.session_lock.pid.unwrap(), first);
    assert!(state.locked);
    let mut next = state.config.clone();
    next.lock.pam_service = "different".into();
    assert!(state.prepare_config(next).is_err());
}

#[test]
fn missing_logical_outputs_are_not_assumed_to_be_a_safe_physical_shutdown() {
    let mut h = Fixture::new();
    h.request(Op::Lock);
    h.state.reconcile_outputs(Vec::new());
    h.state.sync_lock_outputs();
    assert!(!h.request(Op::Ping).locked);
    assert!(h.state.locked);
}

#[test]
fn inherited_socket_in_a_helper_does_not_keep_a_dead_locker_active() {
    let display = Display::new().unwrap();
    let event_loop: EventLoop<'static, ()> = EventLoop::try_new().unwrap();
    let mut config = crate::config::LingxiConfig::default();
    config.lock.command = vec!["/bin/sh".into(), "-c".into(), "sleep 30 & exit 0".into()];
    config.lock.restart_limit = 0;
    let mut state = LingxiState::new(&display, event_loop.get_signal(), config);
    state.request_session_lock().unwrap();
    let end = Instant::now() + Duration::from_secs(2);
    while state.session_lock.pid.is_some() {
        state.pre_render_tick();
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(1));
    }
    assert!(state.locked);
    assert_eq!(state.session_lock.phase(), "orphaned");
    assert!(state.children.is_empty());
}

#[test]
#[ignore = "requires a GPU render node; never takes DRM master or a physical output"]
fn gpu_lock_surfaces_are_output_local_and_transparent_pixels_have_an_opaque_fallback() {
    use smithay::backend::{
        allocator::{Fourcc, gbm::GbmDevice},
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
    let display = unsafe { EGLDisplay::new(gbm) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    let mut renderer = unsafe { GlesRenderer::new(context) }.unwrap();
    let mut h = Fixture::new();
    h.request(Op::Lock);
    h.request(Op::Surface(0));
    h.request(Op::Buffer(0xffff0000));
    h.request(Op::Surface(1));
    h.request(Op::Buffer(0xff00ff00));
    let outputs = h.state.space.outputs().cloned().collect::<Vec<_>>();
    let render = |renderer: &mut GlesRenderer, state: &LingxiState, output: &Output| {
        let elements = crate::renderer::scene::build_scene(renderer, &None, state, output, false);
        let mut target: GlesTexture = renderer
            .create_buffer(Fourcc::Argb8888, (100, 80).into())
            .unwrap();
        let mut framebuffer = renderer.bind(&mut target).unwrap();
        let mut tracker = OutputDamageTracker::from_output(output);
        // A bright red clear exposes any hole in the compositor-owned cover.
        let result = tracker
            .render_output(
                renderer,
                &mut framebuffer,
                0,
                &elements,
                [1.0, 0.0, 0.0, 1.0],
            )
            .unwrap();
        result.sync.wait().unwrap();
        let mapping = renderer
            .copy_framebuffer(
                &framebuffer,
                Rectangle::from_size((100, 80).into()),
                Fourcc::Argb8888,
            )
            .unwrap();
        drop(framebuffer);
        renderer.map_texture(&mapping).unwrap().to_vec()
    };
    for output in &outputs {
        let pixels = render(&mut renderer, &h.state, output);
        let channel = if output.name() == "LOCK-0" { 2 } else { 1 };
        assert!(
            pixels
                .chunks_exact(4)
                .all(|pixel| pixel[channel] > 200 && pixel[3] == 255)
        );
        h.state
            .confirm_lock_frame(h.state.lock_frame(output).unwrap());
    }
    assert!(h.request(Op::Ping).locked);
    h.request(Op::Buffer(0));
    let pixels = render(
        &mut renderer,
        &h.state,
        outputs.iter().find(|o| o.name() == "LOCK-1").unwrap(),
    );
    assert!(
        pixels
            .chunks_exact(4)
            .all(|pixel| pixel[0] < 60 && pixel[1] < 60 && pixel[2] < 60 && pixel[3] == 255)
    );
}
