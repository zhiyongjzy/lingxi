//! Exercise the allocation contract over an actual Wayland connection without
//! opening a GPU. Device identifiers here are protocol fixtures, not hardware.
use super::*;
use smithay::{
    backend::allocator::{Format, Fourcc, Modifier},
    reexports::{calloop::EventLoop, wayland_server::Display},
};
use std::{
    collections::BTreeSet,
    fs::File,
    os::unix::{fs::FileExt, net::UnixStream},
    sync::mpsc,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_compositor, wl_registry, wl_surface},
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_dmabuf_feedback_v1 as feedback, zwp_linux_dmabuf_v1 as dmabuf,
};

#[derive(Default, Debug, Clone)]
struct Feedback {
    device: Option<libc::dev_t>,
    table: Vec<(u32, u64)>,
    target: Option<libc::dev_t>,
    indices: Vec<u16>,
    flags: u32,
    tranche_done: bool,
    done: bool,
}

#[derive(Default, Debug)]
struct Client {
    advertised_version: Option<u32>,
    feedbacks: [Feedback; 2],
    modifiers: BTreeSet<(u32, u64)>,
}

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

impl Dispatch<dmabuf::ZwpLinuxDmabufV1, ()> for Client {
    fn event(
        state: &mut Self,
        _: &dmabuf::ZwpLinuxDmabufV1,
        event: dmabuf::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let dmabuf::Event::Modifier {
            format,
            modifier_hi,
            modifier_lo,
        } = event
        {
            state
                .modifiers
                .insert((format, ((modifier_hi as u64) << 32) | modifier_lo as u64));
        }
    }
}

impl Dispatch<feedback::ZwpLinuxDmabufFeedbackV1, usize> for Client {
    fn event(
        state: &mut Self,
        _: &feedback::ZwpLinuxDmabufFeedbackV1,
        event: feedback::Event,
        tag: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let snapshot = &mut state.feedbacks[*tag];
        match event {
            feedback::Event::MainDevice { device } => {
                snapshot.device = Some(libc::dev_t::from_ne_bytes(device.try_into().unwrap()));
            }
            feedback::Event::FormatTable { fd, size } => {
                let file = File::from(fd);
                assert_eq!(size % 16, 0);
                let mut bytes = vec![0; size as usize];
                file.read_exact_at(&mut bytes, 0).unwrap();
                snapshot.table = bytes
                    .chunks_exact(16)
                    .map(|entry| {
                        (
                            u32::from_ne_bytes(entry[..4].try_into().unwrap()),
                            u64::from_ne_bytes(entry[8..].try_into().unwrap()),
                        )
                    })
                    .collect();
            }
            feedback::Event::TrancheTargetDevice { device } => {
                snapshot.target = Some(libc::dev_t::from_ne_bytes(device.try_into().unwrap()));
            }
            feedback::Event::TrancheFormats { indices } => {
                snapshot.indices = indices
                    .chunks_exact(2)
                    .map(|entry| u16::from_ne_bytes(entry.try_into().unwrap()))
                    .collect();
            }
            feedback::Event::TrancheFlags { flags } => {
                snapshot.flags = flags.into_result().unwrap().bits()
            }
            feedback::Event::TrancheDone => snapshot.tranche_done = true,
            feedback::Event::Done => snapshot.done = true,
            _ => {}
        }
    }
}

delegate_noop!(Client: ignore wl_compositor::WlCompositor);
delegate_noop!(Client: ignore wl_surface::WlSurface);

fn protocol(capabilities: DmabufCapabilities, version: u32) -> Client {
    let mut display = Display::<LingxiState>::new().unwrap();
    let event_loop = EventLoop::<()>::try_new().unwrap();
    let config = crate::config::LingxiConfig {
        no_autostart: true,
        ..Default::default()
    };
    let mut state = LingxiState::new(&display, event_loop.get_signal(), config);
    capabilities
        .register(&mut state, &display.handle())
        .unwrap();
    let (server, client) = UnixStream::pair().unwrap();
    crate::backend::runtime::accept_client(&state, &display, server);
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let connection = Connection::from_socket(client).unwrap();
        let (globals, mut queue) = registry_queue_init::<Client>(&connection).unwrap();
        let qh = queue.handle();
        let mut client = Client::default();
        client.advertised_version = globals.contents().with_list(|list| {
            list.iter()
                .find(|g| g.interface == "zwp_linux_dmabuf_v1")
                .map(|g| g.version)
        });
        if client.advertised_version.is_some() {
            let manager: dmabuf::ZwpLinuxDmabufV1 =
                globals.bind(&qh, version..=version, ()).unwrap();
            if version >= 4 {
                let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=5, ()).unwrap();
                let surface = compositor.create_surface(&qh, ());
                let default = manager.get_default_feedback(&qh, 0);
                let per_surface = manager.get_surface_feedback(&surface, &qh, 1);
                queue.roundtrip(&mut client).unwrap();
                default.destroy();
                per_surface.destroy();
                surface.destroy();
            } else {
                queue.roundtrip(&mut client).unwrap();
            }
            manager.destroy();
            queue.roundtrip(&mut client).unwrap();
        }
        tx.send(client).unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        display.dispatch_clients(&mut state).unwrap();
        display.flush_clients().unwrap();
        if let Ok(result) = rx.try_recv() {
            worker.join().unwrap();
            return result;
        }
        assert!(Instant::now() < deadline, "DMA-BUF client did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn formats() -> FormatSet {
    [
        Format {
            code: Fourcc::Argb8888,
            modifier: Modifier::Linear,
        },
        Format {
            code: Fourcc::Xrgb8888,
            modifier: Modifier::Invalid,
        },
        Format {
            code: Fourcc::Nv12,
            modifier: Modifier::Linear,
        },
    ]
    .into_iter()
    .collect()
}

fn expected_formats() -> BTreeSet<(u32, u64)> {
    formats()
        .into_iter()
        .map(|f| (f.code as u32, f.modifier.into()))
        .collect()
}

#[test]
fn egl_device_takes_precedence_over_a_different_bound_gpu() {
    assert_eq!(
        main_device(DeviceQuery::Hardware(123), Some(456)),
        Some(123)
    );
}

#[test]
fn software_renderer_never_advertises_the_bound_hardware() {
    assert_eq!(main_device(DeviceQuery::Software, Some(456)), None);
}

#[test]
fn missing_egl_query_uses_only_an_explicitly_bound_gbm_device() {
    assert_eq!(main_device(DeviceQuery::Unavailable, Some(456)), Some(456));
    assert_eq!(main_device(DeviceQuery::Unavailable, None), None);
}

#[test]
fn default_and_surface_feedback_describe_the_same_import_contract() {
    let client = protocol(
        DmabufCapabilities {
            formats: formats(),
            main_device: Some(123456),
        },
        4,
    );
    assert!(client.advertised_version.unwrap() >= 4);
    for snapshot in client.feedbacks {
        assert_eq!(snapshot.device, Some(123456));
        assert_eq!(snapshot.target, Some(123456));
        assert_eq!(snapshot.flags, 0, "no direct scanout is implemented");
        assert!(snapshot.tranche_done && snapshot.done);
        let indexed: BTreeSet<_> = snapshot
            .indices
            .iter()
            .map(|i| snapshot.table[*i as usize])
            .collect();
        assert_eq!(indexed, expected_formats());
        assert_eq!(
            snapshot.table.into_iter().collect::<BTreeSet<_>>(),
            expected_formats()
        );
    }
}

#[test]
fn old_clients_receive_the_feedback_formats_as_legacy_modifiers() {
    let client = protocol(
        DmabufCapabilities {
            formats: formats(),
            main_device: Some(789),
        },
        3,
    );
    assert!(client.advertised_version.unwrap() >= 4);
    assert_eq!(client.modifiers, expected_formats());
}

#[test]
fn no_known_device_retains_v3_without_fabricated_feedback() {
    let client = protocol(
        DmabufCapabilities {
            formats: formats(),
            main_device: None,
        },
        3,
    );
    assert_eq!(client.advertised_version, Some(3));
    assert_eq!(client.modifiers, expected_formats());
}

#[test]
fn renderer_without_import_formats_publishes_no_dmabuf_global() {
    let client = protocol(
        DmabufCapabilities {
            formats: FormatSet::default(),
            main_device: Some(789),
        },
        4,
    );
    assert_eq!(client.advertised_version, None);
}
