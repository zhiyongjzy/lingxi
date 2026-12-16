//! Actual fd readiness, worker wakeup and process-exit regressions. These never
//! start a desktop session or open physical input/output devices.
use super::*;
use smithay::reexports::calloop::EventLoop;
use std::{os::unix::net::UnixStream, process::Command, sync::mpsc, thread};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};

struct Client;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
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

fn data(loop_: &EventLoop<'static, CompositorData>) -> CompositorData {
    let display = Display::new().unwrap();
    let config = crate::config::LingxiConfig {
        no_autostart: true,
        ..Default::default()
    };
    CompositorData::new(
        LingxiState::new(&display, loop_.get_signal(), config),
        display,
    )
}

#[test]
fn real_wayland_request_wakes_an_indefinitely_idle_runtime() {
    use std::io::Write;
    let mut event_loop = EventLoop::<CompositorData>::try_new().unwrap();
    let mut data = data(&event_loop);
    register_display(&event_loop.handle(), &data.display).unwrap();
    let (bad_server, mut bad_client) = UnixStream::pair().unwrap();
    accept_client(&data.state, &data.display, bad_server);
    // A protocol error belongs to this peer. It must not become a fatal error
    // for the server's readiness source or prevent another client progressing.
    let invalid = [1u32, (8 << 16) | 65535]
        .into_iter()
        .flat_map(u32::to_ne_bytes)
        .collect::<Vec<_>>();
    bad_client.write_all(&invalid).unwrap();
    let (server, client) = UnixStream::pair().unwrap();
    accept_client(&data.state, &data.display, server);
    let (tx, rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        thread::sleep(Duration::from_millis(30));
        let connection = Connection::from_socket(client).unwrap();
        let (globals, _) = registry_queue_init::<Client>(&connection).unwrap();
        tx.send(globals.contents().with_list(|list| list.len()))
            .unwrap();
    });
    let started = Instant::now();
    loop {
        event_loop
            .dispatch(Some(Duration::from_secs(2)), &mut data)
            .unwrap();
        data.display.flush_clients().unwrap();
        if let Ok(count) = rx.try_recv() {
            assert!(count > 0);
            break;
        }
        // Client disconnect readiness also wakes us after its roundtrip.
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "client requests were not event-driven"
        );
    }
    worker.join().unwrap();
    assert!(data.runtime.stats.wayland_wakeups > 0);
}

#[test]
fn child_exit_wakes_and_reaps_without_a_housekeeping_tick() {
    let mut event_loop = EventLoop::<CompositorData>::try_new().unwrap();
    let mut data = data(&event_loop);
    data.state.children.push(
        Command::new("sh")
            .args(["-c", "sleep 0.05"])
            .spawn()
            .unwrap(),
    );
    watch_children(&event_loop.handle(), &mut data);
    assert_eq!(
        data.runtime
            .maintenance_deadline(&data.state, Instant::now()),
        None
    );
    let started = Instant::now();
    event_loop
        .dispatch(Some(Duration::from_secs(2)), &mut data)
        .unwrap();
    data.state.pre_render_tick();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(data.runtime.stats.child_wakeups, 1);
    assert!(data.state.children.is_empty());
}

#[test]
fn completed_worker_wakes_authentication_without_a_poll_timer() {
    let mut event_loop = EventLoop::<CompositorData>::try_new().unwrap();
    let mut data = data(&event_loop);
    let output = smithay::output::Output::new(
        "test".into(),
        smithay::output::PhysicalProperties {
            size: (0, 0).into(),
            subpixel: smithay::output::Subpixel::Unknown,
            make: "test".into(),
            model: "test".into(),
        },
    );
    output.change_current_state(
        Some(smithay::output::Mode {
            size: (640, 480).into(),
            refresh: 60000,
        }),
        None,
        None,
        Some((0, 0).into()),
    );
    data.state
        .reconcile_outputs(vec![("test".into(), output.clone())]);
    data.state.begin_internal_lock();
    data.state
        .confirm_lock_frame(data.state.lock_frame(&output).unwrap());
    let attempt = crate::auth::process::Attempt {
        epoch: data.state.lock_outputs.epoch,
        serial: 1,
    };
    data.state.native_lock.expected = Some(attempt);
    data.state.native_lock.auth = Some(crate::auth::process::fixture_process(
        attempt,
        "success",
        Duration::from_secs(2),
    ));
    watch_children(&event_loop.handle(), &mut data);
    let started = Instant::now();
    while data.state.locked {
        event_loop
            .dispatch(Some(Duration::from_secs(2)), &mut data)
            .unwrap();
        data.state.pre_render_tick();
        assert!(started.elapsed() < Duration::from_secs(2));
    }
    assert!(data.state.native_lock.auth.is_none());
}

#[test]
fn idle_state_has_no_deadline_and_notice_expires_on_its_own_deadline() {
    let event_loop = EventLoop::<CompositorData>::try_new().unwrap();
    let mut data = data(&event_loop);
    let now = Instant::now();
    assert_eq!(data.state.next_task_deadline(), None);
    let until = now + Duration::from_secs(5);
    data.state.controls.notice = Some(("notice".into(), until));
    assert_eq!(data.state.next_task_deadline(), Some(until));
}
