use super::*;
use crate::{media::Target, session::test_support::PrivateBus};
use std::sync::{Arc, Mutex, atomic::AtomicU32};

#[derive(Clone)]
struct Session {
    root: PathBuf,
    calls: Arc<Mutex<Vec<(String, String, u32)>>>,
    active: Arc<AtomicBool>,
    remote: Arc<AtomicBool>,
    uid: Arc<AtomicU32>,
    denied: Arc<AtomicBool>,
    delayed: Arc<AtomicBool>,
}
#[zbus::interface(name = "org.freedesktop.login1.Session")]
impl Session {
    async fn set_brightness(
        &self,
        subsystem: &str,
        name: &str,
        brightness: u32,
    ) -> zbus::fdo::Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push((subsystem.into(), name.into(), brightness));
        if self.denied.load(Ordering::Acquire) {
            return Err(zbus::fdo::Error::AccessDenied("fixture denial".into()));
        }
        if self.delayed.load(Ordering::Acquire) {
            Timer::after(Duration::from_secs(2)).await;
        }
        if subsystem != "backlight" || name.contains('/') {
            return Err(zbus::fdo::Error::InvalidArgs("invalid backlight".into()));
        }
        std::fs::write(
            self.root.join(name).join("brightness"),
            brightness.to_string(),
        )
        .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }
    #[zbus(property)]
    fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
    #[zbus(property)]
    fn remote(&self) -> bool {
        self.remote.load(Ordering::Acquire)
    }
    #[zbus(property)]
    fn user(&self) -> (u32, OwnedObjectPath) {
        (
            self.uid.load(Ordering::Acquire),
            OwnedObjectPath::try_from("/org/freedesktop/login1/user/test").unwrap(),
        )
    }
    #[zbus(property)]
    fn seat(&self) -> (String, OwnedObjectPath) {
        (
            "seat0".into(),
            OwnedObjectPath::try_from("/org/freedesktop/login1/seat/seat0").unwrap(),
        )
    }
}

struct Trial {
    bus: PrivateBus,
    _server: Connection,
    controller: Controller,
    session: Session,
    stop: AtomicBool,
    generation: AtomicU64,
}
impl Trial {
    fn new() -> Self {
        let bus = PrivateBus::new();
        let root = bus.root.join("backlight");
        std::fs::create_dir(&root).unwrap();
        let session = Session {
            root: root.clone(),
            calls: Arc::new(Mutex::new(Vec::new())),
            active: Arc::new(AtomicBool::new(true)),
            remote: Arc::new(AtomicBool::new(false)),
            // SAFETY: only reads the test process identity.
            uid: Arc::new(AtomicU32::new(unsafe { libc::geteuid() })),
            denied: Arc::new(AtomicBool::new(false)),
            delayed: Arc::new(AtomicBool::new(false)),
        };
        let server = async_io::block_on(
            zbus::connection::Builder::address(bus.address.as_str())
                .unwrap()
                .name(LOGIN)
                .unwrap()
                .serve_at(AUTO_SESSION, session.clone())
                .unwrap()
                .build(),
        )
        .unwrap();
        let client = async_io::block_on(
            zbus::connection::Builder::address(bus.address.as_str())
                .unwrap()
                .method_timeout(Duration::from_secs(1))
                .build(),
        )
        .unwrap();
        Self {
            bus,
            _server: server,
            controller: Controller {
                root,
                connection: Some(client),
            },
            session,
            stop: AtomicBool::new(false),
            generation: AtomicU64::new(0),
        }
    }
    fn device(&self, name: &str, kind: &str, maximum: u32, current: u32) -> PathBuf {
        let path = self.controller.root.join(name);
        std::fs::create_dir(&path).unwrap();
        for (file, value) in [
            ("type", kind.to_owned()),
            ("max_brightness", maximum.to_string()),
            ("brightness", current.to_string()),
        ] {
            std::fs::write(path.join(file), value).unwrap();
        }
        path
    }
    fn job(&self, steps: i32) -> Job {
        Job {
            id: 1,
            generation: 0,
            target: Target::Backlight,
            operation: Operation::Brightness { steps, percent: 5 },
            output: None,
            limit: 100,
        }
    }
    fn adjust(&mut self, steps: i32, timeout: Duration) -> Result<Brightness, Failure> {
        self.controller
            .adjust(self.job(steps), &self.stop, &self.generation, timeout)
    }
}

#[test]
fn empty_backlight_directory_never_connects_to_logind_or_writes_hardware() {
    let bus = PrivateBus::new();
    let root = bus.root.join("empty-backlight");
    std::fs::create_dir(&root).unwrap();
    let mut controller = Controller {
        root: root.clone(),
        connection: None,
    };
    let job = Job {
        id: 1,
        generation: 0,
        target: Target::Backlight,
        operation: Operation::Brightness {
            steps: 1,
            percent: 5,
        },
        output: None,
        limit: 100,
    };
    let result = controller.adjust(
        job,
        &AtomicBool::new(false),
        &AtomicU64::new(0),
        Duration::from_secs(1),
    );
    assert!(matches!(result, Err(Failure::Unavailable(ref text)) if text.contains("No usable")));
    assert!(controller.connection.is_none());
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
}

#[test]
fn logind_sets_the_selected_native_backlight_and_returns_its_actual_level() {
    let mut trial = Trial::new();
    let firmware = trial.device("a-firmware", "firmware", 100, 40);
    let native = trial.device("z-panel", "raw", 1000, 420);
    assert_eq!(
        trial.adjust(1, Duration::from_secs(1)).unwrap(),
        Brightness {
            device: "z-panel".into(),
            percent: 47
        }
    );
    assert_eq!(
        *trial.session.calls.lock().unwrap(),
        [("backlight".into(), "z-panel".into(), 470)]
    );
    assert_eq!(read_number(&native.join("brightness")).unwrap(), 470);
    assert_eq!(read_number(&firmware.join("brightness")).unwrap(), 40);
    // Each action rereads the current state, including another program's changes.
    std::fs::write(native.join("brightness"), "700").unwrap();
    assert_eq!(
        trial.adjust(-2, Duration::from_secs(1)).unwrap().percent,
        60
    );
    assert!(trial.bus.root.is_dir());
}

#[test]
fn connected_panel_wins_over_a_disconnected_or_unknown_device() {
    let trial = Trial::new();
    let offline = trial.device("a-offline", "raw", 100, 50);
    let panel = trial.device("z-panel", "platform", 100, 50);
    trial.device("b-unknown", "raw", 100, 50);
    for (path, status) in [(offline, "disconnected"), (panel, "connected")] {
        std::fs::create_dir(path.join("device")).unwrap();
        std::fs::write(path.join("device/status"), status).unwrap();
    }
    trial.device("broken", "raw", 0, 0);
    assert_eq!(discover(&trial.controller.root).unwrap().name, "z-panel");
}

#[test]
fn quantized_steps_merge_equivalently_and_never_turn_the_backlight_off() {
    for maximum in [1, 3, 15, 255, 1000, u32::MAX] {
        for percent in [1, 5, 20] {
            for steps in [-19_i32, -2, 1, 11] {
                for current in [0, maximum / 2, maximum] {
                    let mut individual = current;
                    for _ in 0..steps.unsigned_abs() {
                        individual =
                            adjusted(individual, maximum, steps.signum(), percent).unwrap();
                    }
                    assert_eq!(
                        adjusted(current, maximum, steps, percent).unwrap(),
                        individual
                    );
                }
                assert!(adjusted(0, maximum, -1000, percent).unwrap() > 0);
                assert_eq!(adjusted(maximum, maximum, 1000, percent).unwrap(), maximum);
            }
        }
    }
    assert!(adjusted(0, 0, 1, 5).is_err());
    assert!(adjusted(101, 100, 1, 5).is_err());
    assert!(adjusted(50, 100, 1, 0).is_err());
}

#[test]
fn inactive_remote_and_foreign_sessions_are_rejected_before_a_write() {
    for case in 0..3 {
        let mut trial = Trial::new();
        let path = trial.device("panel", "raw", 100, 50);
        match case {
            0 => trial.session.active.store(false, Ordering::Release),
            1 => trial.session.remote.store(true, Ordering::Release),
            _ => {
                trial.session.uid.fetch_add(1, Ordering::Release);
            }
        }
        assert!(
            matches!(trial.adjust(1, Duration::from_secs(1)), Err(Failure::Unavailable(ref text)) if text.contains("active local session"))
        );
        assert!(trial.session.calls.lock().unwrap().is_empty());
        assert_eq!(read_number(&path.join("brightness")).unwrap(), 50);
    }
}

#[test]
fn a_logind_denial_does_not_fall_back_to_direct_sysfs_writes() {
    let mut trial = Trial::new();
    let path = trial.device("panel", "raw", 100, 50);
    trial.session.denied.store(true, Ordering::Release);
    assert!(matches!(
        trial.adjust(1, Duration::from_secs(1)),
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(read_number(&path.join("brightness")).unwrap(), 50);
    assert_eq!(trial.session.calls.lock().unwrap().len(), 1);
}

#[test]
fn cancellation_prevents_dispatch_and_a_delayed_server_has_a_deadline() {
    let mut trial = Trial::new();
    let path = trial.device("panel", "raw", 100, 50);
    trial.generation.store(1, Ordering::Release);
    assert!(matches!(
        trial.adjust(1, Duration::from_secs(1)),
        Err(Failure::Cancelled)
    ));
    assert!(trial.session.calls.lock().unwrap().is_empty());
    trial.generation.store(0, Ordering::Release);
    trial.session.delayed.store(true, Ordering::Release);
    let start = Instant::now();
    assert!(matches!(
        trial.adjust(1, Duration::from_millis(80)),
        Err(Failure::Unavailable(_))
    ));
    assert!(start.elapsed() < Duration::from_millis(500));
    assert_eq!(read_number(&path.join("brightness")).unwrap(), 50);
}
