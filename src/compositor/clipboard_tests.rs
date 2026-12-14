//! Real protocol sources, source destruction, background access and cache races.
use super::*;
use crate::compositor::clipboard::ClipboardEvent;
use std::{collections::BTreeMap, io::Write};
use wayland_client::protocol::wl_data_source;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_source_v1;
pub(super) use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1, ext_data_control_manager_v1, ext_data_control_offer_v1,
};
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_source_v1;
pub(super) use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1, zwlr_data_control_manager_v1, zwlr_data_control_offer_v1,
};

pub(super) struct Payload {
    pub formats: BTreeMap<String, Vec<u8>>,
    delay: Duration,
    sends: std::sync::atomic::AtomicUsize,
}
fn payload(formats: &[(&str, &[u8])], delay: Duration) -> Arc<Payload> {
    Arc::new(Payload {
        formats: formats
            .iter()
            .map(|(mime, bytes)| (mime.to_string(), bytes.to_vec()))
            .collect(),
        delay,
        sends: Default::default(),
    })
}
impl Dispatch<wl_data_source::WlDataSource, Arc<Payload>> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        data: &Arc<Payload>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_source::Event::Send { mime_type, fd } = event {
            data.sends
                .fetch_add(1, std::sync::atomic::Ordering::Release);
            let data = data.clone();
            std::thread::spawn(move || {
                std::thread::sleep(data.delay);
                if let Some(bytes) = data.formats.get(&mime_type) {
                    let _ = std::fs::File::from(fd).write_all(bytes);
                }
            });
        }
    }
}
macro_rules! source_dispatch {
    ($module:ident,$ty:ident) => {
        impl Dispatch<$module::$ty, Arc<Payload>> for TestClient {
            fn event(
                _: &mut Self,
                _: &$module::$ty,
                event: $module::Event,
                data: &Arc<Payload>,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let $module::Event::Send { mime_type, fd } = event {
                    let data = data.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(data.delay);
                        if let Some(bytes) = data.formats.get(&mime_type) {
                            let _ = std::fs::File::from(fd).write_all(bytes);
                        }
                    });
                }
            }
        }
    };
}
source_dispatch!(ext_data_control_source_v1, ExtDataControlSourceV1);
source_dispatch!(zwlr_data_control_source_v1, ZwlrDataControlSourceV1);
delegate_noop!(TestClient: ignore ext_data_control_manager_v1::ExtDataControlManagerV1);
delegate_noop!(TestClient: ignore ext_data_control_offer_v1::ExtDataControlOfferV1);
delegate_noop!(TestClient: ignore zwlr_data_control_manager_v1::ZwlrDataControlManagerV1);
delegate_noop!(TestClient: ignore zwlr_data_control_offer_v1::ZwlrDataControlOfferV1);
impl Dispatch<ext_data_control_device_v1::ExtDataControlDeviceV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &ext_data_control_device_v1::ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_device_v1::Event::Selection { id } = event {
            state.ext_clipboard_offer = id;
        }
    }
    wayland_client::event_created_child!(TestClient, ext_data_control_device_v1::ExtDataControlDeviceV1, [0 => (ext_data_control_offer_v1::ExtDataControlOfferV1, ())]);
}
impl Dispatch<zwlr_data_control_device_v1::ZwlrDataControlDeviceV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_device_v1::Event::Selection { id } = event {
            state.wlr_clipboard_offer = id;
        }
    }
    wayland_client::event_created_child!(TestClient, zwlr_data_control_device_v1::ZwlrDataControlDeviceV1, [0 => (zwlr_data_control_offer_v1::ZwlrDataControlOfferV1, ())]);
}
fn setup(
    trusted: bool,
) -> (
    Harness,
    smithay::reexports::calloop::channel::Channel<ClipboardEvent>,
) {
    let mut config = LingxiConfig::default();
    if trusted {
        config.clipboard.trusted_executables = vec![
            std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        ];
    }
    let mut h = Harness::with_config(config);
    let (sender, receiver) = smithay::reexports::calloop::channel::channel();
    h.state.clipboard.sender = Some(sender);
    (h, receiver)
}
fn drain(
    h: &mut Harness,
    receiver: &smithay::reexports::calloop::channel::Channel<ClipboardEvent>,
) {
    while let Ok(event) = receiver.try_recv() {
        h.state.handle_clipboard_event(event);
    }
    h.pump();
}
fn cached(
    h: &mut Harness,
    receiver: &smithay::reexports::calloop::channel::Channel<ClipboardEvent>,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while h.state.clipboard.item.is_none() {
        h.request(Request::Sync);
        drain(h, receiver);
        assert!(Instant::now() < deadline, "clipboard source was not cached");
    }
}

#[test]
fn clipboard_native_formats_survive_source_destruction_and_clear() {
    let (mut h, receiver) = setup(false);
    h.request(Request::Create(true));
    let data = payload(
        &[
            ("text/plain;charset=utf-8", "你好，灵犀".as_bytes()),
            ("text/html", b"<b>hello</b>"),
        ],
        Duration::ZERO,
    );
    h.request(Request::CopyClipboard(data));
    cached(&mut h, &receiver);
    h.request(Request::DropClipboardSources);
    for (mime, expected) in [
        ("text/plain;charset=utf-8", "你好，灵犀".as_bytes()),
        ("text/html", b"<b>hello</b>".as_slice()),
    ] {
        h.request(Request::ReadClipboardAs(mime.into()));
        assert_eq!(
            h.events.lock().unwrap().clipboard_copies.last().unwrap(),
            expected
        );
    }
    h.request(Request::ClearClipboard);
    drain(&mut h, &receiver);
    assert!(h.state.clipboard.item.is_none());
}
#[test]
fn clipboard_ext_and_wlr_receive_without_keyboard_focus() {
    let (mut h, receiver) = setup(true);
    for ext in [true, false] {
        h.request(Request::BindDataControl(ext));
    }
    let png = Arc::new(
        lingxi_image::Image::new(2, 2, vec![0, 150, 255, 255].repeat(4))
            .unwrap()
            .png()
            .unwrap(),
    );
    h.state.set_capture_clipboard(png.clone()).unwrap();
    assert_eq!(h.focus_id(), None);
    for ext in [true, false] {
        h.request(Request::ReadDataControl(ext, "image/png".into()));
        assert_eq!(
            h.events.lock().unwrap().clipboard_copies.last().unwrap(),
            png.as_ref()
        );
    }
    drain(&mut h, &receiver);
}
#[test]
fn clipboard_untrusted_clients_do_not_see_data_control_globals() {
    let (h, _) = setup(false);
    for interface in [
        "ext_data_control_manager_v1",
        "zwlr_data_control_manager_v1",
    ] {
        assert!(!h.globals.iter().any(|g| g == interface));
    }
}
#[test]
fn clipboard_slow_old_source_never_replaces_new_copy() {
    let (mut h, receiver) = setup(false);
    h.request(Request::Create(true));
    let old = payload(&[("text/plain", b"old")], Duration::from_millis(250));
    h.request(Request::CopyClipboard(old.clone()));
    drain(&mut h, &receiver);
    h.request(Request::Sync);
    assert!(old.sends.load(std::sync::atomic::Ordering::Acquire) > 0);
    h.request(Request::CopyClipboard(payload(
        &[("text/plain", b"new")],
        Duration::ZERO,
    )));
    cached(&mut h, &receiver);
    std::thread::sleep(Duration::from_millis(300));
    drain(&mut h, &receiver);
    assert_eq!(
        h.state.clipboard.bytes("text/plain").unwrap().as_slice(),
        b"new"
    );
}
#[test]
fn clipboard_clear_cancels_an_inflight_source() {
    let (mut h, receiver) = setup(false);
    h.request(Request::Create(true));
    h.request(Request::CopyClipboard(payload(
        &[("text/plain", b"stale")],
        Duration::from_millis(150),
    )));
    drain(&mut h, &receiver);
    h.request(Request::ClearClipboard);
    std::thread::sleep(Duration::from_millis(200));
    drain(&mut h, &receiver);
    assert!(h.state.clipboard.item.is_none());
}
#[test]
fn clipboard_lock_cancels_reads_and_preserves_the_cached_item() {
    let (mut h, receiver) = setup(false);
    let png = Arc::new(
        lingxi_image::Image::new(1, 1, vec![255; 4])
            .unwrap()
            .png()
            .unwrap(),
    );
    h.state.set_capture_clipboard(png.clone()).unwrap();
    let generation = h.state.clipboard.generation;
    h.state.begin_internal_lock();
    assert!(h.state.clipboard.generation > generation);
    drain(&mut h, &receiver);
    assert_eq!(h.state.clipboard.bytes("image/png").unwrap(), &png);
}
#[test]
fn clipboard_many_mime_types_keep_original_source_and_no_partial_cache() {
    let (mut h, receiver) = setup(false);
    h.request(Request::Create(true));
    let data = Arc::new(Payload {
        formats: (0..17)
            .map(|i| (format!("application/test-{i}"), vec![1]))
            .collect(),
        delay: Duration::ZERO,
        sends: Default::default(),
    });
    h.request(Request::CopyClipboard(data.clone()));
    drain(&mut h, &receiver);
    assert!(h.state.clipboard.item.is_none());
    assert_eq!(data.sends.load(std::sync::atomic::Ordering::Acquire), 0);
    h.request(Request::ReadClipboardAs("application/test-0".into()));
    assert_eq!(
        h.events.lock().unwrap().clipboard_copies.last().unwrap(),
        &[1]
    );
}

#[test]
fn clipboard_completed_read_can_publish_after_source_dies() {
    let (mut h, receiver) = setup(false);
    h.request(Request::Create(true));
    h.request(Request::CopyClipboard(payload(
        &[("text/plain", b"retained")],
        Duration::ZERO,
    )));
    drain(&mut h, &receiver);
    let deadline = Instant::now() + Duration::from_secs(5);
    let completed = loop {
        h.request(Request::Sync);
        match receiver.try_recv() {
            Ok(event @ ClipboardEvent::Ready { .. }) => break event,
            Ok(event) => h.state.handle_clipboard_event(event),
            Err(_) => assert!(Instant::now() < deadline),
        }
    };
    h.request(Request::DropClipboardSources);
    h.state.handle_clipboard_event(completed);
    h.request(Request::ReadClipboardAs("text/plain".into()));
    assert_eq!(
        h.events.lock().unwrap().clipboard_copies.last().unwrap(),
        b"retained"
    );
}

#[test]
fn clipboard_authorization_changes_require_restart() {
    let (h, _) = setup(false);
    let mut config = h.state.config.clone();
    config.clipboard.trusted_executables = vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    ];
    assert!(matches!(h.state.prepare_config(config),Err(error) if error.contains("restarting")));
    assert!(LingxiConfig::parse("[clipboard]\ntrusted_executables = ['relative-path']").is_err());
}

#[test]
fn clipboard_ext_and_wlr_can_copy_and_clear_in_background() {
    for ext in [true, false] {
        let (mut h, receiver) = setup(true);
        h.request(Request::BindDataControl(ext));
        assert_eq!(h.focus_id(), None);
        h.request(Request::CopyDataControl(
            ext,
            payload(&[("text/plain", b"background")], Duration::ZERO),
        ));
        cached(&mut h, &receiver);
        h.request(Request::ReadDataControl(ext, "text/plain".into()));
        assert_eq!(
            h.events.lock().unwrap().clipboard_copies.last().unwrap(),
            b"background"
        );
        h.request(Request::ClearDataControl(ext));
        drain(&mut h, &receiver);
        assert!(h.state.clipboard.item.is_none());
    }
}

#[test]
fn clipboard_lock_revokes_existing_clients_and_denies_new_connections() {
    let (mut h, _) = setup(true);
    h.request(Request::BindDataControl(true));
    let privileged = h.state.clipboard.clients.borrow()[0].clone();
    h.state.begin_internal_lock();
    h.pump();
    assert!(h.state.clipboard.clients.borrow().is_empty());
    assert!(
        privileged
            .get_data::<ClientState>()
            .unwrap()
            .disconnected
            .load(std::sync::atomic::Ordering::Acquire)
    );
    let (server, client) = UnixStream::pair().unwrap();
    crate::backend::runtime::accept_client(&h.state, &h.display, server);
    let (sender, receiver) = mpsc::channel();
    let actor = std::thread::spawn(move || {
        let connection = Connection::from_socket(client).unwrap();
        let (globals, _) = registry_queue_init::<TestClient>(&connection).unwrap();
        sender
            .send(
                globals
                    .contents()
                    .with_list(|list| list.iter().map(|g| g.interface.clone()).collect::<Vec<_>>()),
            )
            .unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let names = loop {
        h.pump();
        if let Ok(names) = receiver.try_recv() {
            break names;
        }
        assert!(Instant::now() < deadline);
    };
    actor.join().unwrap();
    for interface in [
        "ext_data_control_manager_v1",
        "zwlr_data_control_manager_v1",
    ] {
        assert!(!names.iter().any(|name| name == interface));
    }
}

#[test]
fn clipboard_budget_failure_is_reported_to_editor_and_preserves_previous_image() {
    let (mut h, _) = setup(false);
    let png = Arc::new(
        lingxi_image::Image::new(1, 1, vec![255; 4])
            .unwrap()
            .png()
            .unwrap(),
    );
    h.state.set_capture_clipboard(png.clone()).unwrap();
    let mut pressure = h.state.clipboard.io.budget.lease();
    pressure.grow(128 * 1024 * 1024 - png.len()).unwrap();
    let (server, mut client) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    h.state
        .handle_capture_event(crate::compositor::capture::CaptureEvent::EditedClipboard {
            bytes: png.clone(),
            reply: Some(Arc::new(server)),
        });
    let error = lingxi_image::read_clipboard_reply(&mut client).unwrap_err();
    assert!(error.to_string().contains("budget"));
    assert!(Arc::ptr_eq(
        h.state.clipboard.bytes("image/png").unwrap(),
        &png
    ));
}
