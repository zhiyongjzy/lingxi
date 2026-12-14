//! Capture regression tests exercise real Wayland objects and the common GPU renderer.
use super::*;
use crate::compositor::capture::CaptureSource;
use smithay::backend::{
    allocator::gbm::GbmDevice,
    egl::{EGLContext, EGLDisplay},
    renderer::gles::GlesRenderer,
};
use smithay::wayland::seat::WaylandFocus;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::fd::{AsFd, FromRawFd},
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1 as source,
        ext_output_image_capture_source_manager_v1 as output_manager,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1 as frame, ext_image_copy_capture_manager_v1 as manager,
        ext_image_copy_capture_session_v1 as session,
    },
};

#[test]
fn capture_capability_is_separate_from_input_method_and_lock() {
    let h = Harness::new();
    for name in [
        "ext_image_copy_capture_manager_v1",
        "ext_output_image_capture_source_manager_v1",
        "ext_foreign_toplevel_image_capture_source_manager_v1",
        "ext_foreign_toplevel_list_v1",
    ] {
        assert!(!h.globals.iter().any(|global| global == name));
    }
    let mut config = LingxiConfig::default();
    config.capture.trusted_executables = vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    ];
    let h = Harness::with_config(config);
    assert!(
        h.globals
            .iter()
            .any(|g| g == "ext_image_copy_capture_manager_v1")
    );
    assert!(
        !h.globals
            .iter()
            .any(|g| g == "zwp_virtual_keyboard_manager_v1")
    );
}

#[test]
fn capture_target_cannot_follow_replacement_output_or_reused_window() {
    let mut h = Harness::new();
    let output = h.state.outputs.primary().unwrap().clone();
    let id = h.state.outputs.output_id(&output).unwrap();
    let source = CaptureSource::Output(id, output);
    assert!(source.geometry(&h.state).is_some());
    let wid = h.request(Request::Create(true));
    let window = h.window(wid);
    let source_window = CaptureSource::Window(
        h.state.window_id(&window).unwrap(),
        window.wl_surface().unwrap().into_owned(),
    );
    h.request(Request::Destroy(wid));
    h.request(Request::Create(true));
    assert!(source_window.geometry(&h.state).is_none());
    h.state.reconcile_outputs(vec![]);
    assert!(source.geometry(&h.state).is_none());
}

#[test]
fn print_bindings_are_modal_and_pair_delivered_pointer_releases() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let origin = h.state.window_surface_origin(&h.window(id)).unwrap();
    motion(&mut h, origin.x as f64 + 16., origin.y as f64 + 16.);
    button(&mut h, 0x110, true);
    h.request(Request::Sync);
    tap(&mut h, 99); // Print.
    assert_eq!(h.state.controls.mode, crate::input::controls::Mode::Capture);
    assert!(h.state.capture.pending[0].region);
    assert_eq!(h.focus_id(), None);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    let buttons = h.events.lock().unwrap().buttons.clone();
    assert_eq!(
        buttons
            .iter()
            .filter(|(code, _)| *code == 0x110)
            .copied()
            .collect::<Vec<_>>(),
        vec![(0x110, true), (0x110, false)]
    );
    tap(&mut h, 1); // Esc cancels even before the frozen GPU image is ready.
    assert!(h.state.capture.pending.is_empty());
    assert_eq!(h.focus_id(), Some(id));
    key(&mut h, 29, true);
    tap(&mut h, 99);
    key(&mut h, 29, false);
    assert!(!h.state.capture.pending[0].region);
    h.state.capture.pending.clear();
    key(&mut h, 56, true);
    tap(&mut h, 99);
    key(&mut h, 56, false);
    assert!(matches!(
        h.state.capture.pending[0].source,
        CaptureSource::Window(_, _)
    ));
}

fn renderer() -> GlesRenderer {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .unwrap();
    let gbm = GbmDevice::new(smithay::utils::DeviceFd::from(std::os::fd::OwnedFd::from(
        file,
    )))
    .unwrap();
    // SAFETY: the renderer retains its EGL/GBM resources; it stays on this thread.
    let display = unsafe { EGLDisplay::new(gbm) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    unsafe { GlesRenderer::new(context) }.unwrap()
}
fn pixel(image: &lingxi_image::Image, x: usize, y: usize) -> &[u8] {
    let offset = (y * image.width as usize + x) * 4;
    &image.rgba[offset..offset + 4]
}

#[derive(Default)]
struct CaptureEvents {
    size: (u32, u32),
    ready: usize,
    failed: Vec<u32>,
    stopped: bool,
}
struct CaptureClient {
    events: Arc<std::sync::Mutex<CaptureEvents>>,
}
delegate_noop!(CaptureClient: ignore wl_registry::WlRegistry);
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for CaptureClient {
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
delegate_noop!(CaptureClient: ignore wl_output::WlOutput);
delegate_noop!(CaptureClient: ignore wl_shm::WlShm);
delegate_noop!(CaptureClient: ignore wl_shm_pool::WlShmPool);
delegate_noop!(CaptureClient: ignore wl_buffer::WlBuffer);
delegate_noop!(CaptureClient: ignore source::ExtImageCaptureSourceV1);
delegate_noop!(CaptureClient: ignore output_manager::ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(CaptureClient: ignore manager::ExtImageCopyCaptureManagerV1);
impl Dispatch<session::ExtImageCopyCaptureSessionV1, ()> for CaptureClient {
    fn event(
        state: &mut Self,
        _: &session::ExtImageCopyCaptureSessionV1,
        event: session::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut events = state.events.lock().unwrap();
        match event {
            session::Event::BufferSize { width, height } => events.size = (width, height),
            session::Event::Stopped => events.stopped = true,
            _ => {}
        }
    }
}
impl Dispatch<frame::ExtImageCopyCaptureFrameV1, ()> for CaptureClient {
    fn event(
        state: &mut Self,
        _: &frame::ExtImageCopyCaptureFrameV1,
        event: frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut events = state.events.lock().unwrap();
        match event {
            frame::Event::Ready => events.ready += 1,
            frame::Event::Failed { reason } => events.failed.push(reason.into()),
            _ => {}
        }
    }
}
enum CaptureRequest {
    Frame(i32, i32),
    Sync,
    Stop,
}
struct Actor {
    requests: mpsc::Sender<CaptureRequest>,
    replies: mpsc::Receiver<Option<Vec<u8>>>,
    events: Arc<std::sync::Mutex<CaptureEvents>>,
    thread: std::thread::JoinHandle<()>,
}
impl Actor {
    fn start(h: &mut Harness) -> Self {
        let (server, client) = UnixStream::pair().unwrap();
        h.display
            .handle()
            .insert_client(
                server,
                Arc::new(ClientState {
                    trusted_capture: true,
                    ..ClientState::default()
                }),
            )
            .unwrap();
        let (requests, rx) = mpsc::channel();
        let (tx, replies) = mpsc::channel();
        let events = Arc::new(std::sync::Mutex::new(CaptureEvents::default()));
        let actor_events = events.clone();
        let thread = std::thread::spawn(move || {
            let connection = Connection::from_socket(client).unwrap();
            let (globals, mut queue) = registry_queue_init::<CaptureClient>(&connection).unwrap();
            let qh = queue.handle();
            let mut state = CaptureClient {
                events: actor_events,
            };
            let output: wl_output::WlOutput = globals.bind(&qh, 1..=4, ()).unwrap();
            let output_manager: output_manager::ExtOutputImageCaptureSourceManagerV1 =
                globals.bind(&qh, 1..=1, ()).unwrap();
            let manager: manager::ExtImageCopyCaptureManagerV1 =
                globals.bind(&qh, 1..=1, ()).unwrap();
            let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).unwrap();
            let source = output_manager.create_source(&output, &qh, ());
            let session = manager.create_session(&source, manager::Options::empty(), &qh, ());
            // Session remains usable after its source resource is destroyed.
            source.destroy();
            queue.roundtrip(&mut state).unwrap();
            tx.send(None).unwrap();
            let mut current: Option<(
                frame::ExtImageCopyCaptureFrameV1,
                wl_buffer::WlBuffer,
                File,
            )> = None;
            while let Ok(request) = rx.recv() {
                let result = match request {
                    CaptureRequest::Frame(width, height) => {
                        if let Some((frame, buffer, _)) = current.take() {
                            frame.destroy();
                            buffer.destroy();
                        }
                        // SAFETY: constant C string; the new fd is transferred to File once.
                        let fd = unsafe {
                            libc::memfd_create(c"lingxi-capture-test".as_ptr(), libc::MFD_CLOEXEC)
                        };
                        assert!(fd >= 0);
                        let file = unsafe { File::from_raw_fd(fd) };
                        file.set_len((width * height * 4) as u64).unwrap();
                        let pool = shm.create_pool(file.as_fd(), width * height * 4, &qh, ());
                        let buffer = pool.create_buffer(
                            0,
                            width,
                            height,
                            width * 4,
                            wl_shm::Format::Argb8888,
                            &qh,
                            (),
                        );
                        pool.destroy();
                        let frame = session.create_frame(&qh, ());
                        frame.attach_buffer(&buffer);
                        frame.damage_buffer(0, 0, width, height);
                        frame.capture();
                        current = Some((frame, buffer, file));
                        None
                    }
                    CaptureRequest::Sync => current.as_mut().map(|(_, _, file)| {
                        let mut bytes = Vec::new();
                        file.seek(SeekFrom::Start(0)).unwrap();
                        file.read_to_end(&mut bytes).unwrap();
                        bytes
                    }),
                    CaptureRequest::Stop => {
                        session.destroy();
                        break;
                    }
                };
                queue.roundtrip(&mut state).unwrap();
                tx.send(result).unwrap();
            }
        });
        Self {
            requests,
            replies,
            events,
            thread,
        }
    }
    fn wait(&self, h: &mut Harness, renderer: &mut GlesRenderer) -> Option<Vec<u8>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            h.pump();
            crate::renderer::capture::process(renderer, &None, &mut h.state, [0.1, 0.1, 0.1, 1.]);
            h.display.flush_clients().unwrap();
            match self.replies.try_recv() {
                Ok(r) => return r,
                Err(mpsc::TryRecvError::Empty) => {
                    assert!(Instant::now() < deadline, "capture client timeout");
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("capture actor failed: {e}"),
            }
        }
    }
    fn request(
        &self,
        h: &mut Harness,
        r: &mut GlesRenderer,
        request: CaptureRequest,
    ) -> Option<Vec<u8>> {
        self.requests.send(request).unwrap();
        self.wait(h, r)
    }
}

#[test]
#[ignore = "requires a readable render node; runs isolated without changing the physical session"]
fn capture_gpu_pixels_frozen_selection_and_protocol_lifecycle() {
    let mut r = renderer();
    let mut h = Harness::new();
    let wid = h.request(Request::Create(true));
    h.request(Request::Paint(wid, [0, 180, 20, 255]));
    let window = h.window(wid);
    let output = h.state.outputs.primary().unwrap().clone();
    let source = CaptureSource::Output(h.state.outputs.output_id(&output).unwrap(), output.clone());
    let (image, _) = crate::renderer::capture::screenshot(
        &mut r,
        &None,
        &h.state,
        &source,
        false,
        [0.1, 0.1, 0.1, 1.],
    )
    .unwrap();
    let loc = h.state.window_surface_origin(&window).unwrap();
    assert_eq!(
        pixel(&image, loc.x as usize + 16, loc.y as usize + 16),
        [20, 180, 0, 255],
        "top-left output pixel orientation"
    );
    assert_ne!(
        pixel(&image, loc.x as usize + 16, 720 - loc.y as usize - 16),
        [20, 180, 0, 255]
    );
    let window_source = CaptureSource::Window(
        h.state.window_id(&window).unwrap(),
        window.wl_surface().unwrap().into_owned(),
    );
    let (window_image, _) = crate::renderer::capture::screenshot(
        &mut r,
        &None,
        &h.state,
        &window_source,
        false,
        [0.; 4],
    )
    .unwrap();
    assert_eq!((window_image.width, window_image.height), (64, 64));
    assert_eq!(pixel(&window_image, 16, 16), [20, 180, 0, 255]);
    let popup = h.request(Request::Popup(wid, 70, 5, None));
    let (with_popup, _) = crate::renderer::capture::screenshot(
        &mut r,
        &None,
        &h.state,
        &window_source,
        false,
        [0.; 4],
    )
    .unwrap();
    assert!(
        with_popup.width > window_image.width,
        "window capture includes popup bounds"
    );
    assert!(
        with_popup
            .rgba
            .chunks_exact(4)
            .any(|p| p == [224, 64, 32, 255]),
        "popup contents are captured outside the root buffer"
    );
    h.request(Request::DestroyPopup(popup));
    let cover = h.request(Request::Create(true));
    h.state.toggle_floating();
    h.state.set_floating_geo(
        &h.window(cover),
        crate::layout::WindowGeometry {
            x: loc.x as f64,
            y: loc.y as f64,
            width: 200.,
            height: 200.,
        },
        true,
    );
    h.pump();
    h.state.pointer_location = (loc.x as f64 + 16., loc.y as f64 + 16.).into();
    assert_eq!(
        h.state
            .surface_under(h.state.pointer_location)
            .and_then(|(s, _)| h.state.surface_window(&s)),
        Some(h.window(cover))
    );
    let (occluded, _) = crate::renderer::capture::screenshot(
        &mut r,
        &None,
        &h.state,
        &window_source,
        true,
        [0.; 4],
    )
    .unwrap();
    assert!(
        occluded.rgba == window_image.rgba,
        "independent window capture ignores occlusion and another window's cursor"
    );
    h.request(Request::Destroy(cover));
    // Frozen capture uses physical pixels while the selection uses logical coordinates.
    output.change_current_state(
        None,
        Some(smithay::utils::Transform::_90),
        Some(smithay::output::Scale::Fractional(1.5)),
        None,
    );
    h.state
        .reconcile_outputs(vec![("test".into(), output.clone())]);
    h.pump();
    let (rotated, geometry) = crate::renderer::capture::screenshot(
        &mut r,
        &None,
        &h.state,
        &source,
        false,
        [0.1, 0.1, 0.1, 1.],
    )
    .unwrap();
    assert_eq!((rotated.width, rotated.height), (720, 1280));
    h.state
        .request_screenshot("region", None, false, false)
        .unwrap();
    crate::renderer::capture::process(&mut r, &None, &mut h.state, [0.1, 0.1, 0.1, 1.]);
    assert_eq!(
        h.state.capture.selection.as_ref().unwrap().geometry,
        geometry
    );
    h.state.capture.selection.as_mut().unwrap().start = Some((10., 20.).into());
    h.state.capture.selection.as_mut().unwrap().end = Some((30., 40.).into());
    let rect = h
        .state
        .capture
        .selection
        .as_ref()
        .unwrap()
        .rectangle()
        .unwrap();
    assert_eq!(
        (rect.loc.x, rect.loc.y, rect.size.w, rect.size.h),
        (15, 30, 30, 30)
    );
    key(&mut h, 1, true);
    key(&mut h, 1, false);
    assert!(h.state.capture.selection.is_none());
    assert_eq!(h.focus_id(), Some(wid));
    output.change_current_state(
        None,
        Some(smithay::utils::Transform::Normal),
        Some(smithay::output::Scale::Integer(1)),
        None,
    );
    h.state.reconcile_outputs(vec![("test".into(), output)]);
    h.pump();
    let actor = Actor::start(&mut h);
    actor.wait(&mut h, &mut r);
    assert_eq!(actor.events.lock().unwrap().size, (1280, 720));
    actor.request(&mut h, &mut r, CaptureRequest::Frame(1280, 720));
    let bytes = actor.request(&mut h, &mut r, CaptureRequest::Sync).unwrap();
    assert_eq!(actor.events.lock().unwrap().ready, 1);
    let offset = (loc.y as usize * 1280 + loc.x as usize + 16 + 16 * 1280) * 4;
    assert_eq!(&bytes[offset..offset + 4], &[0, 180, 20, 255]);
    actor.request(&mut h, &mut r, CaptureRequest::Frame(1280, 720));
    actor.request(&mut h, &mut r, CaptureRequest::Sync);
    assert_eq!(
        actor.events.lock().unwrap().ready,
        1,
        "unchanged sources wait for damage"
    );
    h.request(Request::Paint(wid, [40, 60, 80, 255]));
    actor.request(&mut h, &mut r, CaptureRequest::Sync);
    assert_eq!(actor.events.lock().unwrap().ready, 2);
    h.state.mark_dirty();
    actor.request(&mut h, &mut r, CaptureRequest::Frame(8, 8));
    actor.request(&mut h, &mut r, CaptureRequest::Sync);
    assert_eq!(actor.events.lock().unwrap().failed.len(), 1);
    actor.request(&mut h, &mut r, CaptureRequest::Frame(1280, 720));
    h.state.begin_internal_lock();
    actor.request(&mut h, &mut r, CaptureRequest::Sync);
    assert!(actor.events.lock().unwrap().stopped);
    assert!(h.state.capture.protocol.pending.is_empty());
    actor.requests.send(CaptureRequest::Stop).unwrap();
    actor.thread.join().unwrap();
}

#[test]
#[ignore = "requires existing Feibai, built editor and render node; set FEIBAI_TEST_BINARY and LINGXI_EDITOR_TEST_BINARY"]
fn capture_editor_native_ime_gpu_and_clipboard_outlive_editor() {
    let binary = std::env::var("LINGXI_EDITOR_TEST_BINARY").expect("set LINGXI_EDITOR_TEST_BINARY");
    let (mut h, trial) = start_independent_feibai();
    let mut r = renderer();
    let node = smithay::backend::drm::DrmNode::from_path("/dev/dri/renderD128").unwrap();
    crate::backend::dmabuf::DmabufCapabilities::for_renderer(&r, Some(node))
        .register(&mut h.state, &h.display.handle())
        .unwrap();
    h.state.config.capture.editor = vec![
        "/usr/bin/env".into(),
        format!("XDG_RUNTIME_DIR={}", trial.directory.display()),
        format!(
            "XDG_CONFIG_HOME={}/editor-config",
            trial.directory.display()
        ),
        "DBUS_SESSION_BUS_ADDRESS=unix:path=/does/not/exist".into(),
        binary,
    ];
    let (sender, receiver) = smithay::reexports::calloop::channel::channel();
    h.state.capture.sender = Some(sender);
    let original = h.request(Request::Create(true));
    let old = Arc::new(
        lingxi_image::Image::new(2, 2, vec![0, 0, 200, 255].repeat(4))
            .unwrap()
            .png()
            .unwrap(),
    );
    h.state.set_capture_clipboard(old.clone()).unwrap();
    let frozen = super::capture_ux::freeze(&mut h, true);
    let image = frozen.crop(20, 20, 640, 480).unwrap();
    super::capture_ux::drag(&mut h, (20., 20.), (660., 500.));
    assert!(h.state.capture.editor_pids.is_empty());
    tap(&mut h, 18); // E enters annotation explicitly.
    let settle = |h: &mut Harness, r: &mut GlesRenderer, millis: u64| {
        let end = Instant::now() + Duration::from_millis(millis);
        while Instant::now() < end {
            h.pump();
            while let Ok(event) = receiver.try_recv() {
                h.state.handle_capture_event(event);
            }
            crate::renderer::capture::process(r, &None, &mut h.state, [0.1, 0.1, 0.1, 1.]);
            for output in h.state.space.outputs() {
                crate::renderer::scene::send_frames(&h.state, output);
            }
            h.display.flush_clients().unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    for _ in 0..30 {
        settle(&mut h, &mut r, 300);
        if h.state
            .focused_window()
            .is_some_and(|w| h.state.floating_geo(&w).is_some())
        {
            break;
        }
    }
    let editor = h.state.focused_window().expect("editor must map and focus");
    assert!(
        h.state.floating_geo(&editor).is_some(),
        "owned editor uses ordinary floating placement policy"
    );
    assert!(
        Arc::ptr_eq(h.state.clipboard.bytes("image/png").unwrap(), &old),
        "choosing annotation must not copy the image yet"
    );
    let origin = h.state.window_surface_origin(&editor).unwrap();
    tap(&mut h, 20); // T chooses text without a text field focused.
    settle(&mut h, &mut r, 100);
    let click = |h: &mut Harness, r: &mut GlesRenderer, x: f64, y: f64| {
        let p = Point::from((x + origin.x as f64, y + origin.y as f64));
        let delta = p - h.state.pointer_location;
        motion(h, delta.x, delta.y);
        settle(h, r, 100);
        button(h, 0x110, true);
        settle(h, r, 100);
        button(h, 0x110, false);
        settle(h, r, 250);
    };
    click(&mut h, &mut r, 120., 160.);
    settle(&mut h, &mut r, 300);
    assert!(
        h.state.input_method_active(),
        "editor must enable native Wayland text input"
    );
    type_nihao(&mut h);
    settle(&mut h, &mut r, 500);
    assert!(
        h.state.input_popup_location().is_some(),
        "Feibai preedit candidates must be visible"
    );
    tap(&mut h, 57);
    settle(&mut h, &mut r, 300); // Space commits 你好.
    key(&mut h, 29, true);
    tap(&mut h, 30);
    tap(&mut h, 46);
    key(&mut h, 29, false); // Ctrl+A, Ctrl+C in the text field.
    settle(&mut h, &mut r, 400);
    assert!(
        h.state.by_surface.values().any(|w| w.window == editor),
        "text copying must not close the editor"
    );
    let reader = h.request(Request::Create(true));
    h.request(Request::ReadClipboardAs("text/plain;charset=utf-8".into()));
    assert_eq!(
        String::from_utf8(
            h.events
                .lock()
                .unwrap()
                .clipboard_copies
                .last()
                .unwrap()
                .clone()
        )
        .unwrap(),
        "你好"
    );
    h.request(Request::Destroy(reader));
    let source = CaptureSource::Window(
        h.state.window_id(&editor).unwrap(),
        editor.wl_surface().unwrap().into_owned(),
    );
    let (snapshot, _) =
        crate::renderer::capture::screenshot(&mut r, &None, &h.state, &source, false, [0.; 4])
            .unwrap();
    std::fs::write(
        trial.directory.join("editor-text.png"),
        snapshot.png().unwrap(),
    )
    .unwrap();
    eprintln!("Editor/IME artifacts: {}", trial.directory.display());
    // Add text button follows the 360px text field, on the second toolbar row.
    click(&mut h, &mut r, 460., 39.);
    let source = CaptureSource::Window(
        h.state.window_id(&editor).unwrap(),
        editor.wl_surface().unwrap().into_owned(),
    );
    let (snapshot, _) =
        crate::renderer::capture::screenshot(&mut r, &None, &h.state, &source, false, [0.; 4])
            .unwrap();
    std::fs::write(trial.directory.join("editor.png"), snapshot.png().unwrap()).unwrap();
    tap(&mut h, 47); // V selects objects; canvas click removes remaining text focus.
    click(&mut h, &mut r, 500., 400.);
    key(&mut h, 29, true);
    tap(&mut h, 46);
    key(&mut h, 29, false);
    settle(&mut h, &mut r, 800);
    let marked = h.state.clipboard.bytes("image/png").cloned().unwrap();
    assert!(
        lingxi_image::Image::from_png(&marked).unwrap().rgba != image.rgba,
        "committed CJK annotation must change exported pixels"
    );
    assert!(!h.state.by_surface.values().any(|w| w.window == editor));
    assert_eq!(
        h.focus_id(),
        Some(original),
        "Ctrl+C publication and editor close restore the original application"
    );
    assert_eq!(
        h.state.clipboard.bytes("image/png").unwrap().as_ref(),
        marked.as_ref()
    );
    h.request(Request::Create(true));
    h.request(Request::ReadClipboard);
    assert!(
        h.events.lock().unwrap().clipboard_copies.last().unwrap() == marked.as_ref(),
        "a new independent application must receive PNG after the editor closes"
    );
    eprintln!("Editor/IME artifacts: {}", trial.directory.display());
}
