// A real private bus and a small systemd protocol service. All files and jobs
// belong to the fixture; no call can reach the user's desktop manager.
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zbus::{
    Connection,
    zvariant::{OwnedObjectPath, OwnedValue},
};

const NAME: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER_INTERFACE: &str = "org.freedesktop.systemd1.Manager";
const UNIT_INTERFACE: &str = "org.freedesktop.systemd1.Unit";
const SERVICE_INTERFACE: &str = "org.freedesktop.systemd1.Service";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub fn unit_path(name: &str) -> String {
    let escaped = name
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() {
                (byte as char).to_string()
            } else {
                format!("_{byte:02x}")
            }
        })
        .collect::<String>();
    format!("/org/freedesktop/systemd1/unit/{escaped}")
}

pub struct PrivateBus {
    pub address: String,
    pub root: PathBuf,
    child: Child,
}
impl PrivateBus {
    pub fn new() -> Self {
        Self::build(None)
    }
    #[allow(dead_code)] // Used by the read-only activation regression target.
    pub fn with_activatable(name: &str) -> Self {
        Self::build(Some(name))
    }
    fn build(activatable: Option<&str>) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("lingxi-private-bus-{}-{nonce}", std::process::id()));
        fs::create_dir_all(root.join("data/dbus-1/services")).unwrap();
        if let Some(name) = activatable {
            let marker = root
                .join("activated")
                .to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"");
            fs::write(
                root.join("data/dbus-1/services")
                    .join(format!("{name}.service")),
                format!("[D-BUS Service]\nName={name}\nExec=/usr/bin/touch \"{marker}\"\n"),
            )
            .unwrap();
        }
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1", "--nopidfile"])
            .env("XDG_DATA_HOME", root.join("data"))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("private tests require dbus-daemon");
        let mut address = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        assert!(!address.trim().is_empty());
        Self {
            address: address.trim().into(),
            root,
            child,
        }
    }
}
impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[derive(Clone)]
pub struct Behaviour {
    pub ready_delay: Duration,
    pub exit_after: Option<Duration>,
    pub hang: bool,
    pub fail_start: bool,
    pub crash: bool,
    pub replace: bool,
    pub snapshot_error_after_start: bool,
}
impl Default for Behaviour {
    fn default() -> Self {
        Self {
            ready_delay: Duration::ZERO,
            exit_after: None,
            hang: false,
            fail_start: false,
            crash: false,
            replace: false,
            snapshot_error_after_start: false,
        }
    }
}
#[derive(Clone)]
struct State {
    active: String,
    invocation: Vec<u8>,
    result: String,
    environment: HashMap<String, String>,
    behaviour: Behaviour,
    next_job: u32,
    fail_reload: bool,
    fail_next_read: bool,
    unit_loaded: bool,
    installed: bool,
}
struct Shared {
    state: Mutex<State>,
    runtime: PathBuf,
    calls: PathBuf,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}
impl Shared {
    fn record(&self, operation: &str) {
        use std::io::Write;
        if let Some(parent) = self.calls.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut file) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.calls)
        {
            let _ = writeln!(file, "{operation}");
        }
    }
    fn owner(&self) -> Option<String> {
        let path = self
            .runtime
            .join("systemd/user/lingxi.service.d/90-lingxi-login-owner.conf");
        fs::read_to_string(path).ok().and_then(|value| {
            value
                .strip_prefix("[Service]\nEnvironment=LINGXI_LOGIN_OWNER=")
                .and_then(|value| value.strip_suffix('\n'))
                .map(str::to_owned)
        })
    }
}

async fn changed(connection: &Connection) {
    for (interface, names) in [
        (
            UNIT_INTERFACE,
            vec!["ActiveState", "SubState", "InvocationID"],
        ),
        (SERVICE_INTERFACE, vec!["Result", "MainPID", "Environment"]),
    ] {
        let _ = connection
            .emit_signal(
                None::<&str>,
                unit_path("lingxi.service"),
                PROPERTIES,
                "PropertiesChanged",
                &(interface, HashMap::<String, OwnedValue>::new(), names),
            )
            .await;
    }
}
async fn job_removed(connection: &Connection, id: u32, name: &str, result: &str) {
    let _ = connection
        .emit_signal(
            None::<&str>,
            MANAGER_PATH,
            MANAGER_INTERFACE,
            "JobRemoved",
            &(
                id,
                OwnedObjectPath::try_from(format!("/org/freedesktop/systemd1/job/{id}")).unwrap(),
                name,
                result,
            ),
        )
        .await;
}
async fn ready(
    connection: &Connection,
    shared: &Shared,
    id: u32,
    name: &str,
    behaviour: &Behaviour,
) {
    {
        let mut state = shared.state.lock().unwrap();
        state.active = if behaviour.fail_start {
            "failed"
        } else {
            "active"
        }
        .into();
        state.result = if behaviour.fail_start {
            "exit-code"
        } else {
            "success"
        }
        .into();
    }
    changed(connection).await;
    // In the zero-delay case these signals precede the StartUnit method reply.
    job_removed(
        connection,
        id,
        name,
        if behaviour.fail_start {
            "failed"
        } else {
            "done"
        },
    )
    .await;
}
fn later(
    connection: Connection,
    shared: Arc<Shared>,
    id: u32,
    name: String,
    behaviour: Behaviour,
    send_ready: bool,
) {
    let task_shared = shared.clone();
    let handle = std::thread::spawn(move || {
        futures_lite::future::block_on(async {
            if send_ready {
                async_io::Timer::after(behaviour.ready_delay).await;
                ready(&connection, &task_shared, id, &name, &behaviour).await;
            }
            if !behaviour.fail_start {
                if let Some(delay) = behaviour.exit_after {
                    async_io::Timer::after(delay).await;
                    {
                        let mut state = task_shared.state.lock().unwrap();
                        if behaviour.replace {
                            state.invocation = vec![0xb; 16];
                            state.active = "active".into();
                        } else {
                            state.active = if behaviour.crash {
                                "failed"
                            } else {
                                "inactive"
                            }
                            .into();
                        }
                        state.result = if behaviour.crash { "signal" } else { "success" }.into();
                    }
                    changed(&connection).await;
                }
            }
        })
    });
    shared.tasks.lock().unwrap().push(handle);
}

struct Service {
    shared: Arc<Shared>,
}
#[zbus::interface(name = "org.freedesktop.systemd1.Service")]
impl Service {
    #[zbus(property, name = "MainPID")]
    fn main_pid(&self) -> u32 {
        if self.shared.state.lock().unwrap().active == "inactive" {
            0
        } else {
            std::process::id()
        }
    }
    #[zbus(property)]
    fn result(&self) -> String {
        self.shared.state.lock().unwrap().result.clone()
    }
    #[zbus(property)]
    fn environment(&self) -> Vec<String> {
        self.shared
            .owner()
            .map(|owner| vec![format!("LINGXI_LOGIN_OWNER={owner}")])
            .unwrap_or_default()
    }
}
struct Unit {
    shared: Arc<Shared>,
    target: bool,
}
#[zbus::interface(name = "org.freedesktop.systemd1.Unit")]
impl Unit {
    #[zbus(property)]
    fn id(&self) -> &str {
        if self.target {
            "graphical-session.target"
        } else {
            "lingxi.service"
        }
    }
    #[zbus(property)]
    fn load_state(&self) -> &str {
        if self.target || self.shared.state.lock().unwrap().installed {
            "loaded"
        } else {
            "not-found"
        }
    }
    #[zbus(property)]
    fn active_state(&self) -> String {
        if self.target {
            "inactive".into()
        } else {
            self.shared.state.lock().unwrap().active.clone()
        }
    }
    #[zbus(property)]
    fn sub_state(&self) -> String {
        if self.active_state() == "active" {
            "running"
        } else {
            "dead"
        }
        .into()
    }
    #[zbus(property)]
    fn unit_file_state(&self) -> &str {
        "enabled"
    }
    #[zbus(property, name = "InvocationID")]
    fn invocation_id(&self) -> Vec<u8> {
        self.shared.state.lock().unwrap().invocation.clone()
    }
}
struct Manager {
    shared: Arc<Shared>,
}
#[zbus::interface(name = "org.freedesktop.systemd1.Manager")]
impl Manager {
    fn get_unit(&self, name: &str) -> zbus::fdo::Result<OwnedObjectPath> {
        self.shared.record(&format!("GetUnit {name}"));
        if name == "lingxi.service" {
            let mut state = self.shared.state.lock().unwrap();
            if !state.unit_loaded {
                return Err(zbus::fdo::Error::UnknownObject("Unit is not loaded".into()));
            }
            if std::mem::take(&mut state.fail_next_read) {
                self.shared.record("SnapshotError");
                return Err(zbus::fdo::Error::Disconnected(
                    "fixture transient snapshot failure".into(),
                ));
            }
        }
        if matches!(name, "lingxi.service" | "graphical-session.target") {
            Ok(OwnedObjectPath::try_from(unit_path(name)).unwrap())
        } else {
            Err(zbus::fdo::Error::UnknownObject(name.into()))
        }
    }
    fn load_unit(&self, name: &str) -> zbus::fdo::Result<OwnedObjectPath> {
        self.shared.record(&format!("LoadUnit {name}"));
        if name == "lingxi.service" {
            self.shared.state.lock().unwrap().unit_loaded = true;
        }
        self.get_unit(name)
    }
    fn subscribe(&self) {
        self.shared.record("Subscribe");
    }
    fn ref_unit(&self, name: &str) {
        self.shared.record(&format!("RefUnit {name}"));
    }
    fn unref_unit(&self, name: &str) {
        self.shared.record(&format!("UnrefUnit {name}"));
    }
    fn reload(&self) -> zbus::fdo::Result<()> {
        self.shared.record("Reload");
        if self.shared.state.lock().unwrap().fail_reload {
            Err(zbus::fdo::Error::Failed("fixture reload failure".into()))
        } else {
            Ok(())
        }
    }
    fn reset_failed_unit(&self, _name: &str) {
        self.shared.state.lock().unwrap().active = "inactive".into();
    }
    #[zbus(property)]
    fn environment(&self) -> Vec<String> {
        self.shared
            .state
            .lock()
            .unwrap()
            .environment
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect()
    }
    fn set_environment(&self, values: Vec<String>) {
        self.shared.record("SetEnvironment");
        let mut state = self.shared.state.lock().unwrap();
        for value in values {
            if let Some((key, value)) = value.split_once('=') {
                state.environment.insert(key.into(), value.into());
            }
        }
    }
    fn unset_environment(&self, names: Vec<String>) {
        self.shared.record("UnsetEnvironment");
        let mut state = self.shared.state.lock().unwrap();
        for name in names {
            state.environment.remove(&name);
        }
    }
    async fn start_unit(
        &self,
        name: &str,
        _mode: &str,
        #[zbus(connection)] connection: &Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        self.shared.record(&format!("StartUnit {name}"));
        let (id, behaviour) = {
            let mut state = self.shared.state.lock().unwrap();
            state.next_job += 1;
            state.active = "activating".into();
            state.invocation = vec![((0xa + state.next_job - 1) as u8).max(1); 16];
            state.fail_next_read = state.behaviour.snapshot_error_after_start;
            (state.next_job, state.behaviour.clone())
        };
        if !behaviour.hang {
            if behaviour.ready_delay.is_zero() {
                ready(connection, &self.shared, id, name, &behaviour).await;
                if behaviour.exit_after.is_some() {
                    later(
                        connection.clone(),
                        self.shared.clone(),
                        id,
                        name.into(),
                        behaviour,
                        false,
                    );
                }
            } else {
                later(
                    connection.clone(),
                    self.shared.clone(),
                    id,
                    name.into(),
                    behaviour,
                    true,
                );
            }
        }
        Ok(OwnedObjectPath::try_from(format!("/org/freedesktop/systemd1/job/{id}")).unwrap())
    }
    async fn stop_unit(
        &self,
        name: &str,
        _mode: &str,
        #[zbus(connection)] connection: &Connection,
    ) -> OwnedObjectPath {
        self.shared.record(&format!("StopUnit {name}"));
        let id = {
            let mut state = self.shared.state.lock().unwrap();
            state.next_job += 1;
            if name == "lingxi.service" {
                state.active = "inactive".into();
            }
            state.next_job
        };
        changed(connection).await;
        job_removed(connection, id, name, "done").await;
        OwnedObjectPath::try_from(format!("/org/freedesktop/systemd1/job/{id}")).unwrap()
    }
}

pub struct FakeSystemd {
    pub bus: PrivateBus,
    shared: Arc<Shared>,
    connection: zbus::blocking::Connection,
}
// Each independent test target uses a different subset of this shared fixture.
#[allow(dead_code)]
impl FakeSystemd {
    pub fn isolated() -> Self {
        let bus = PrivateBus::new();
        let runtime = bus.root.join("runtime");
        let calls = bus.root.join("calls");
        Self::build(bus, &runtime, &calls)
    }
    pub fn new(runtime: &Path, calls: &Path) -> Self {
        let bus = PrivateBus::new();
        Self::build(bus, runtime, calls)
    }
    fn build(bus: PrivateBus, runtime: &Path, calls: &Path) -> Self {
        let shared = Arc::new(Shared {
            runtime: runtime.into(),
            calls: calls.into(),
            state: Mutex::new(State {
                active: "inactive".into(),
                invocation: vec![0; 16],
                result: "success".into(),
                environment: HashMap::new(),
                behaviour: Behaviour::default(),
                next_job: 0,
                fail_reload: false,
                fail_next_read: false,
                unit_loaded: true,
                installed: true,
            }),
            tasks: Mutex::new(Vec::new()),
        });
        let connection = Self::connect(&bus, &shared);
        Self {
            bus,
            shared,
            connection,
        }
    }
    fn connect(bus: &PrivateBus, shared: &Arc<Shared>) -> zbus::blocking::Connection {
        zbus::blocking::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .name(NAME)
            .unwrap()
            .serve_at(
                MANAGER_PATH,
                Manager {
                    shared: shared.clone(),
                },
            )
            .unwrap()
            .serve_at(
                unit_path("lingxi.service"),
                Unit {
                    shared: shared.clone(),
                    target: false,
                },
            )
            .unwrap()
            .serve_at(
                unit_path("lingxi.service"),
                Service {
                    shared: shared.clone(),
                },
            )
            .unwrap()
            .serve_at(
                unit_path("graphical-session.target"),
                Unit {
                    shared: shared.clone(),
                    target: true,
                },
            )
            .unwrap()
            .build()
            .unwrap()
    }
    pub fn address(&self) -> &str {
        &self.bus.address
    }
    pub fn set_behaviour(&self, behaviour: Behaviour) {
        self.shared.state.lock().unwrap().behaviour = behaviour;
    }
    pub fn set_active(&self, active: &str) {
        let mut state = self.shared.state.lock().unwrap();
        state.active = active.into();
        if active != "inactive" {
            state.invocation = vec![0xa; 16];
        }
    }
    pub fn set_unit_loaded(&self, loaded: bool) {
        self.shared.state.lock().unwrap().unit_loaded = loaded;
    }
    pub fn set_installed(&self, installed: bool) {
        self.shared.state.lock().unwrap().installed = installed;
    }
    pub fn fail_reload(&self, fail: bool) {
        self.shared.state.lock().unwrap().fail_reload = fail;
    }
    pub fn set_environment(&self, values: HashMap<String, String>) {
        self.shared.state.lock().unwrap().environment = values;
    }
    pub fn restart_manager(&mut self) {
        self.connection.clone().close().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        self.connection = Self::connect(&self.bus, &self.shared);
    }
    pub fn finish_successfully(&self) {
        {
            let mut state = self.shared.state.lock().unwrap();
            state.active = "inactive".into();
            state.result = "success".into();
        }
        futures_lite::future::block_on(changed(self.connection.inner()));
    }
}
impl Drop for FakeSystemd {
    fn drop(&mut self) {
        let _ = self.connection.clone().close();
        let handles = std::mem::take(&mut *self.shared.tasks.lock().unwrap());
        for handle in handles {
            let _ = handle.join();
        }
    }
}
