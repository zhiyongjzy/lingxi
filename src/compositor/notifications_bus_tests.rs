//! The actual standard D-Bus interface runs on a private, owned test bus.
use super::native_notifications::point_at_card;
use super::*;
use crate::notifications::bus;
use smithay::reexports::calloop::{EventLoop, channel};
use std::io::{BufRead, BufReader};
use std::process::{Command as Process, Stdio};
use zbus::{
    blocking::{Proxy, connection::Builder},
    zvariant::{OwnedValue, Value},
};

struct Daemon(std::process::Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn native_notifications_private_dbus_protocol_actions_and_shutdown() {
    let mut daemon = Daemon(
        Process::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("private dbus-daemon is required"),
    );
    let mut address = String::new();
    BufReader::new(daemon.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim().to_owned();
    assert!(!address.is_empty());
    let mut h = Harness::new();
    let mut event_loop: EventLoop<LingxiState> = EventLoop::try_new().unwrap();
    let (events, channel) = channel::channel::<bus::Event>();
    event_loop
        .handle()
        .insert_source(channel, |event, _, state| {
            if let channel::Event::Msg(event) = event {
                state.handle_notification_event(event);
            }
        })
        .unwrap();
    let (server, sender) = bus::Server::start_at(events.clone(), Some(address.clone())).unwrap();
    h.state.notifications.bus = Some(sender);
    let (phase_sender, phases) = mpsc::channel();
    #[derive(Debug)]
    enum Phase {
        Created(u32),
        Done(Vec<String>),
    }
    let client_address = address.clone();
    let client = std::thread::spawn(move || {
        let connection = Builder::address(client_address.as_str())
            .unwrap()
            .build()
            .unwrap();
        let other = Builder::address(client_address.as_str())
            .unwrap()
            .build()
            .unwrap();
        let first = Proxy::new(
            &connection,
            bus::NAME,
            "/org/freedesktop/Notifications",
            bus::NAME,
        )
        .unwrap();
        let second = Proxy::new(
            &other,
            bus::NAME,
            "/org/freedesktop/Notifications",
            bus::NAME,
        )
        .unwrap();
        let capabilities: Vec<String> = first.call("GetCapabilities", &()).unwrap();
        assert!(capabilities.iter().any(|cap| cap == "actions"));
        assert!(!capabilities.iter().any(|cap| cap == "body-markup"));
        let information: (String, String, String, String) =
            first.call("GetServerInformation", &()).unwrap();
        assert_eq!(information.0, "Lingxi");
        let mut signals = second.receive_all_signals().unwrap();
        let hints = || {
            let mut hints = HashMap::<String, OwnedValue>::new();
            let raw = (1i32, 1i32, 4i32, true, 8i32, 4i32, vec![200u8, 80, 40, 255]);
            hints.insert(
                "image-data".into(),
                OwnedValue::try_from(Value::new(raw)).unwrap(),
            );
            hints
        };
        let id: u32 = first
            .call(
                "Notify",
                &(
                    "Protocol test",
                    0u32,
                    "",
                    "First",
                    "中文",
                    vec!["default", "Open"],
                    hints(),
                    0i32,
                ),
            )
            .unwrap();
        let replacement: u32 = second
            .call(
                "Notify",
                &(
                    "Protocol test",
                    id,
                    "",
                    "Updated",
                    "<b>你好</b> &amp; English",
                    vec!["default", "Open"],
                    hints(),
                    0i32,
                ),
            )
            .unwrap();
        assert_eq!(id, replacement);
        phase_sender.send(Phase::Created(id)).unwrap();
        let mut members = Vec::new();
        for expected in ["ActivationToken", "ActionInvoked", "NotificationClosed"] {
            let signal = signals.next().expect("missing notification signal");
            let member = signal.header().member().unwrap().as_str().to_owned();
            assert_eq!(member, expected);
            if member == "ActivationToken" {
                let (actual, token): (u32, String) = signal.body().deserialize().unwrap();
                assert_eq!(actual, id);
                assert!(!token.is_empty());
            }
            if member == "ActionInvoked" {
                let (actual, key): (u32, String) = signal.body().deserialize().unwrap();
                assert_eq!(actual, id);
                assert_eq!(key, "default");
            }
            if member == "NotificationClosed" {
                let (actual, reason): (u32, u32) = signal.body().deserialize().unwrap();
                assert_eq!(actual, id);
                assert_eq!(reason, 2);
            }
            members.push(member);
        }
        let invalid: Result<u32, _> = first.call(
            "Notify",
            &(
                "Test",
                0u32,
                "",
                "Invalid",
                "",
                vec!["unpaired"],
                HashMap::<String, OwnedValue>::new(),
                0i32,
            ),
        );
        assert!(invalid.is_err());
        let next: u32 = second
            .call(
                "Notify",
                &(
                    "Test",
                    0u32,
                    "",
                    "Withdraw",
                    "",
                    Vec::<String>::new(),
                    HashMap::<String, OwnedValue>::new(),
                    0i32,
                ),
            )
            .unwrap();
        let _: () = first.call("CloseNotification", &(next,)).unwrap();
        let closed = signals.next().unwrap();
        let (actual, reason): (u32, u32) = closed.body().deserialize().unwrap();
        assert_eq!(actual, next);
        assert_eq!(reason, 3);
        let invalid: Result<(), _> = first.call("CloseNotification", &(next,));
        assert!(invalid.is_err());
        phase_sender.send(Phase::Done(members)).unwrap();
    });
    let until = Instant::now() + Duration::from_secs(15);
    let mut created = None;
    let done = loop {
        event_loop
            .dispatch(Some(Duration::from_millis(5)), &mut h.state)
            .unwrap();
        h.state.pre_render_tick();
        match phases.try_recv() {
            Ok(Phase::Created(id)) => {
                assert_eq!(
                    h.state.notifications.store.items[&id].data.body,
                    "你好 & English"
                );
                created = Some(id);
            }
            Ok(Phase::Done(members)) => break members,
            Err(mpsc::TryRecvError::Empty) => {}
            Err(error) => panic!("notification client failed: {error}"),
        }
        if let Some(id) =
            created.filter(|id| h.state.notifications.store.items[id].data.icon.is_some())
        {
            assert_eq!(
                h.state.notifications.store.items[&id]
                    .data
                    .icon
                    .as_ref()
                    .unwrap()
                    .rgba,
                vec![200, 80, 40, 255]
            );
            point_at_card(&mut h, id);
            button(&mut h, 0x110, true);
            button(&mut h, 0x110, false);
            created = None;
        }
        assert!(
            Instant::now() < until,
            "private notification protocol timeout"
        );
    };
    client.join().unwrap();
    assert_eq!(done.len(), 3);
    assert!(h.state.notifications.store.items.is_empty());
    assert_eq!(h.state.notifications.store.history.len(), 1);
    let observer = Builder::address(address.as_str()).unwrap().build().unwrap();
    let daemon_proxy = Proxy::new(
        &observer,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .unwrap();
    let owned: bool = daemon_proxy.call("NameHasOwner", &(bus::NAME,)).unwrap();
    assert!(owned);
    drop(server);
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let owned: bool = daemon_proxy.call("NameHasOwner", &(bus::NAME,)).unwrap();
        if !owned {
            break;
        }
        assert!(
            Instant::now() < until,
            "notification name remained owned after shutdown"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    observer.request_name(bus::NAME).unwrap();
    h.state.notifications.ready = false;
    let collision = bus::Server::start_at(events, Some(address));
    assert!(collision.is_err());
    let until = Instant::now() + Duration::from_secs(3);
    while h.state.notifications.last_error.is_none() {
        event_loop
            .dispatch(Some(Duration::from_millis(5)), &mut h.state)
            .unwrap();
        assert!(
            Instant::now() < until,
            "existing notification daemon was not detected"
        );
    }
    assert!(!h.state.notifications.ready);
    let owner: String = daemon_proxy.call("GetNameOwner", &(bus::NAME,)).unwrap();
    assert_eq!(owner, observer.unique_name().unwrap().as_str());
}
