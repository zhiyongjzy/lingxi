//! Portal-style parenting across two independent Wayland connections.
use super::*;

enum Command {
    Create(bool),
    Import(String),
    Map,
    DropImport,
    SelfParent,
    Sync,
    Stop,
}
struct Peer {
    commands: mpsc::Sender<Command>,
    replies: mpsc::Receiver<()>,
    worker: Option<std::thread::JoinHandle<()>>,
    events: Arc<std::sync::Mutex<ProtocolEvents>>,
    app_id: String,
}
impl Peer {
    fn new(h: &mut Harness) -> Self {
        let (server, client) = UnixStream::pair().unwrap();
        crate::backend::runtime::accept_client(&h.state, &h.display, server);
        let (commands, receiver) = mpsc::channel();
        let (reply, replies) = mpsc::channel();
        let events = Arc::new(std::sync::Mutex::new(ProtocolEvents::default()));
        let client_events = events.clone();
        static NEXT_PEER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let app_id = format!(
            "foreign-dialog-test-{}",
            NEXT_PEER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let client_app_id = app_id.clone();
        let worker = std::thread::spawn(move || {
            let connection = Connection::from_socket(client).unwrap();
            let (globals, mut queue) = registry_queue_init::<TestClient>(&connection).unwrap();
            let qh = queue.handle();
            let mut state = TestClient {
                events: client_events,
                ..TestClient::default()
            };
            let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=6, ()).unwrap();
            let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=6, ()).unwrap();
            let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).unwrap();
            let importer: zxdg_importer_v2::ZxdgImporterV2 = globals.bind(&qh, 1..=1, ()).unwrap();
            let mut window: Option<ClientWindow> = None;
            let mut imported: Option<zxdg_imported_v2::ZxdgImportedV2> = None;
            reply.send(()).unwrap();
            while let Ok(command) = receiver.recv() {
                match command {
                    Command::Create(map) => {
                        let surface = compositor.create_surface(&qh, ());
                        let xdg = wm.get_xdg_surface(&surface, &qh, ());
                        let top = xdg.get_toplevel(&qh, ());
                        top.set_app_id(client_app_id.clone());
                        surface.commit();
                        queue.roundtrip(&mut state).unwrap();
                        let buffer = shm_buffer(&shm, &qh, (64, 64));
                        if map {
                            surface.attach(Some(&buffer), 0, 0);
                            surface.damage(0, 0, 64, 64);
                            surface.commit();
                        }
                        window = Some(ClientWindow {
                            surface,
                            xdg,
                            top,
                            buffer,
                        });
                    }
                    Command::Import(handle) => {
                        let parent = importer.import_toplevel(handle, &qh, ());
                        queue.roundtrip(&mut state).unwrap();
                        parent.set_parent_of(&window.as_ref().unwrap().surface);
                        imported = Some(parent);
                    }
                    Command::Map => {
                        let w = window.as_ref().unwrap();
                        w.surface.attach(Some(&w.buffer), 0, 0);
                        w.surface.damage(0, 0, 64, 64);
                        w.surface.commit();
                    }
                    Command::DropImport => imported.take().unwrap().destroy(),
                    Command::Sync => {}
                    Command::SelfParent => {
                        let exporter: zxdg_exporter_v2::ZxdgExporterV2 =
                            globals.bind(&qh, 1..=1, ()).unwrap();
                        let _exported =
                            exporter.export_toplevel(&window.as_ref().unwrap().surface, &qh, ());
                        queue.roundtrip(&mut state).unwrap();
                        let handle = state
                            .events
                            .lock()
                            .unwrap()
                            .foreign_handles
                            .last()
                            .unwrap()
                            .clone();
                        let parent = importer.import_toplevel(handle, &qh, ());
                        parent.set_parent_of(&window.as_ref().unwrap().surface);
                        assert!(
                            queue.roundtrip(&mut state).is_err(),
                            "cycle must cause a protocol error"
                        );
                        assert_eq!(
                            connection.protocol_error().unwrap().code,
                            zxdg_imported_v2::Error::InvalidSurface as u32
                        );
                        reply.send(()).unwrap();
                        break;
                    }
                    Command::Stop => break,
                }
                queue.roundtrip(&mut state).unwrap();
                queue.roundtrip(&mut state).unwrap();
                reply.send(()).unwrap();
            }
        });
        let peer = Self {
            commands,
            replies,
            worker: Some(worker),
            events,
            app_id,
        };
        peer.wait(h);
        peer
    }
    fn wait(&self, h: &mut Harness) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            h.pump();
            match self.replies.try_recv() {
                Ok(()) => break,
                Err(mpsc::TryRecvError::Empty) => {
                    assert!(Instant::now() < deadline, "foreign client timeout");
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("foreign client failed: {error}"),
            }
        }
    }
    fn command(&self, h: &mut Harness, command: Command) {
        self.commands.send(command).unwrap();
        self.wait(h);
    }
    fn window(&self, h: &Harness) -> Window {
        h.state
            .by_surface
            .values()
            .find(|r| {
                smithay::wayland::compositor::with_states(
                    r.window.toplevel().unwrap().wl_surface(),
                    |s| {
                        s.data_map
                            .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                            .unwrap()
                            .lock()
                            .unwrap()
                            .app_id
                            .as_deref()
                            == Some(self.app_id.as_str())
                    },
                )
            })
            .unwrap()
            .window
            .clone()
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if !std::thread::panicking() {
            let _ = self.worker.take().unwrap().join();
        }
    }
}
fn export(h: &mut Harness, id: u32) -> String {
    h.request(Request::Export(id));
    h.events
        .lock()
        .unwrap()
        .foreign_handles
        .last()
        .unwrap()
        .clone()
}
fn assert_above(h: &Harness, child: &Window, parent: &Window) {
    let visible = h.state.visible_windows();
    assert!(
        visible.iter().position(|w| w == child).unwrap()
            < visible.iter().position(|w| w == parent).unwrap()
    );
    let geo = h.state.window_screen_geometry(child);
    assert_eq!(
        h.state
            .surface_window(
                &h.state
                    .surface_under((geo.loc.x as f64 + 20.0, geo.loc.y as f64 + 20.0).into())
                    .unwrap()
                    .0
            )
            .as_ref(),
        Some(child)
    );
}

#[test]
fn foreign_dialog_before_map_inherits_parent_and_stays_above_floating_parent() {
    let mut h = Harness::new();
    let parent = h.request(Request::Create(true));
    let parent_window = h.window(parent);
    h.state.set_window_floating(&parent_window, true, true);
    let handle = export(&mut h, parent);
    h.state.switch_workspace(1);
    let peer = Peer::new(&mut h);
    peer.command(&mut h, Command::Create(false));
    peer.command(&mut h, Command::Import(handle));
    peer.command(&mut h, Command::Map);
    let child = peer.window(&h);
    assert_eq!(h.state.workspace_of(&child), Some(0));
    assert!(h.state.is_floating(&child));
    assert_eq!(h.focus_id(), None);
    h.state.switch_workspace(0);
    h.state.raise_window(&parent_window);
    assert_above(&h, &child, &parent_window);
    peer.command(&mut h, Command::DropImport);
    assert!(h.state.window_policy(&child).unwrap().parent.is_none());
    assert!(h.state.is_floating(&child));
}

#[test]
fn foreign_dialog_late_attachment_rehomes_output_and_hidden_workspace() {
    let mut h = Harness::new();
    let left = super::output_lifecycle::output("test", (-800, 120), (800, 600));
    let right = super::output_lifecycle::output("right", (0, 120), (800, 600));
    h.state
        .reconcile_outputs(vec![("test".into(), left), ("right".into(), right)]);
    let parent = h.request(Request::Create(true));
    let parent_window = h.window(parent);
    let handle = export(&mut h, parent);
    let parent_output = h.state.window_output_id(&parent_window);
    let other = h
        .state
        .outputs
        .active_ids()
        .into_iter()
        .find(|id| Some(*id) != parent_output)
        .unwrap();
    h.state.focused_output = Some(other);
    h.state.switch_workspace(1);
    let peer = Peer::new(&mut h);
    peer.command(&mut h, Command::Create(true));
    let child = peer.window(&h);
    assert_eq!(h.state.workspace_of(&child), Some(1));
    assert_eq!(h.state.window_output_id(&child), Some(other));
    peer.command(&mut h, Command::Import(handle));
    assert_eq!(h.state.workspace_of(&child), Some(0));
    assert_eq!(h.state.window_output_id(&child), parent_output);
    assert!(h.state.is_floating(&child));
    assert!(!h.state.is_visible(&child));
    assert_eq!(h.focus_id(), None);
    h.state.switch_workspace(0);
    assert_above(&h, &child, &parent_window);
    h.request(Request::RevokeExport(parent));
    assert!(h.state.window_policy(&child).unwrap().parent.is_none());
    assert!(h.state.is_visible(&child));
}

#[test]
fn foreign_invalid_handle_and_user_explicit_tiling_are_preserved() {
    let mut h = Harness::new();
    let parent = h.request(Request::Create(true));
    let peer = Peer::new(&mut h);
    peer.command(&mut h, Command::Create(true));
    let child = peer.window(&h);
    peer.command(&mut h, Command::Import("not-an-exported-handle".into()));
    assert_eq!(peer.events.lock().unwrap().foreign_destroyed, 1);
    assert!(h.state.window_policy(&child).unwrap().parent.is_none());
    h.state.set_window_floating(&child, false, true);
    let handle = export(&mut h, parent);
    peer.command(&mut h, Command::Import(handle));
    assert!(h.state.window_policy(&child).unwrap().parent.is_some());
    assert!(h.state.is_tiled_window(&child));
    h.request(Request::Destroy(parent));
    assert!(h.state.window_policy(&child).unwrap().parent.is_none());
    h.state.validate_model().unwrap();
}

#[test]
fn foreign_attach_to_unmapped_parent_clears_focus_and_revocation_remaps_child() {
    let mut h = Harness::new();
    let parent = h.request(Request::Create(true));
    let handle = export(&mut h, parent);
    h.request(Request::Unmap(parent));
    let peer = Peer::new(&mut h);
    peer.command(&mut h, Command::Create(true));
    let child = peer.window(&h);
    assert_eq!(h.state.focused_window().as_ref(), Some(&child));
    peer.command(&mut h, Command::Import(handle));
    assert!(!h.state.is_visible(&child));
    assert_eq!(h.focus_id(), None);
    h.request(Request::RevokeExport(parent));
    assert!(h.state.is_visible(&child));
    assert!(h.state.space.element_location(&child).is_some());
    assert!(h.state.window_policy(&child).unwrap().parent.is_none());
}

#[test]
fn foreign_self_parent_is_rejected_without_creating_a_cycle() {
    let mut h = Harness::new();
    let peer = Peer::new(&mut h);
    peer.command(&mut h, Command::Create(true));
    peer.command(&mut h, Command::SelfParent);
    h.request(Request::Sync);
    h.state.validate_model().unwrap();
    assert_eq!(h.focus_id(), None);
}

#[test]
fn foreign_export_revocation_clears_every_imported_dialog_relationship() {
    let mut h = Harness::new();
    let parent = h.request(Request::Create(true));
    let handle = export(&mut h, parent);
    let first = Peer::new(&mut h);
    first.command(&mut h, Command::Create(false));
    first.command(&mut h, Command::Import(handle.clone()));
    first.command(&mut h, Command::Map);
    let second = Peer::new(&mut h);
    second.command(&mut h, Command::Create(false));
    second.command(&mut h, Command::Import(handle));
    second.command(&mut h, Command::Map);
    let children = [first.window(&h), second.window(&h)];
    for child in &children {
        assert!(h.state.window_policy(child).unwrap().parent.is_some());
    }
    h.request(Request::RevokeExport(parent));
    first.command(&mut h, Command::Sync);
    second.command(&mut h, Command::Sync);
    for child in &children {
        assert!(h.state.window_policy(child).unwrap().parent.is_none());
    }
    assert_eq!(first.events.lock().unwrap().foreign_destroyed, 1);
    assert_eq!(second.events.lock().unwrap().foreign_destroyed, 1);
}
