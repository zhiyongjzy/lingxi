//! One seat, one greeter, and one authentication worker. No graphics in root.
use crate::{config::Config, identity::Identity, process};
use lingxi_login_protocol::{
    Failure, Power, PromptKind, Secret, UiEvent, UiRequest, WorkerCommand, WorkerEvent, WorkerSpec,
    channel::Channel,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            net::UnixStream,
        },
    },
    path::Path,
    process::{Child, Command},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

const RUN: &str = "/run/lingxi-login";
type WorkerBus = Channel<WorkerCommand, WorkerEvent>;
type UiBus = Channel<UiEvent, UiRequest>;
pub fn token(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn new_token() -> Result<String, String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Greeter,
    Authenticating(u64),
    Handoff(u64),
    Desktop,
    Power,
}
struct Attempt {
    generation: u64,
    first: Option<Secret>,
    prompt: Option<u64>,
    deadline: Instant,
}
struct Worker {
    child: Child,
    bus: WorkerBus,
    pidfd: Option<OwnedFd>,
    session: Option<Lease>,
    deadline: Option<Instant>,
}
impl Worker {
    fn spawn(spec: WorkerSpec, ui: Option<&UnixStream>) -> Result<Self, String> {
        let (parent, child) = UnixStream::pair().map_err(|e| e.to_string())?;
        let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        command
            .arg("--session-worker")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8");
        let mut fds = vec![(child.as_raw_fd(), 3)];
        if let Some(ui) = ui {
            fds.push((ui.as_raw_fd(), 4));
        }
        let mut child = process::spawn(command, None, &fds).map_err(|e| e.to_string())?;
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id(), 0) } as i32;
        let pidfd = (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) });
        let mut bus = WorkerBus::new(parent).map_err(|e| e.to_string())?;
        if bus.send(WorkerCommand::Initialize { spec }).is_err() {
            process::terminate(&mut child, Duration::ZERO);
            return Err("Cannot initialize login worker".into());
        }
        Ok(Self {
            child,
            bus,
            pidfd,
            session: None,
            deadline: Some(Instant::now() + Duration::from_secs(20)),
        })
    }
    fn stop(&mut self) {
        let _ = self.bus.send(WorkerCommand::Stop {});
        process::terminate(&mut self.child, Duration::from_secs(4));
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lease {
    uid: u32,
    user: String,
    id: String,
    owner: String,
    invocation: Option<String>,
    greeter: bool,
    worker: u32,
    start_ticks: u64,
    vt: u32,
}
fn ticks(pid: u32) -> Option<u64> {
    process::start_ticks(pid)
}
fn save(leases: &[Lease]) -> Result<(), String> {
    let path = Path::new(RUN).join("owned.json");
    let temporary = Path::new(RUN).join(format!("owned-{}.tmp", new_token()?));
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        serde_json::to_writer(&mut file, leases).map_err(|e| e.to_string())?;
        file.write_all(b"\n").map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&temporary, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
fn runtime() -> Result<File, String> {
    use std::os::unix::fs::PermissionsExt;
    match fs::create_dir(RUN) {
        Ok(()) => fs::set_permissions(RUN, fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.to_string()),
    }
    let metadata = fs::symlink_metadata(RUN).map_err(|e| e.to_string())?;
    if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o077 != 0 {
        return Err("Login runtime directory must be root-only".into());
    }
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(Path::new(RUN).join("manager.lock"))
        .map_err(|e| e.to_string())?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
        return Err("Another login supervisor is already running".into());
    }
    Ok(file)
}
pub fn stop_owned(
    executable: &Path,
    id: &Identity,
    owner: &str,
    invocation: Option<&str>,
) -> Result<(), String> {
    if !token(owner) || invocation.is_some_and(|s| !token(s)) {
        return Err("Invalid ownership token".into());
    }
    if !Path::new(&format!("/run/user/{}/bus", id.uid)).exists() {
        return Ok(());
    }
    let mut command = Command::new(executable);
    command.args(["session", "stop-owned", "--owner", owner]);
    if let Some(invocation) = invocation {
        command.args(["--invocation", invocation]);
    }
    command
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", &id.home)
        .env("USER", &id.name)
        .env("XDG_RUNTIME_DIR", format!("/run/user/{}", id.uid))
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path=/run/user/{}/bus", id.uid),
        );
    let mut child = process::spawn(command, Some(id), &[]).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return if status.success() {
                Ok(())
            } else {
                Err("Owned user service cleanup failed".into())
            };
        }
        if Instant::now() >= deadline {
            process::terminate(&mut child, Duration::ZERO);
            return Err("Owned service cleanup timed out".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn session_proxy<'a>(
    connection: &'a zbus::blocking::Connection,
    id: &str,
) -> Result<zbus::blocking::Proxy<'a>, String> {
    if !crate::config::identifier(id) {
        return Err("Invalid logind session ID".into());
    }
    let manager = zbus::blocking::Proxy::new(
        connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .map_err(|e| e.to_string())?;
    let path: zbus::zvariant::OwnedObjectPath = manager
        .call("GetSession", &(id,))
        .map_err(|e| e.to_string())?;
    zbus::blocking::Proxy::new(
        connection,
        "org.freedesktop.login1",
        path,
        "org.freedesktop.login1.Session",
    )
    .map_err(|e| e.to_string())
}
pub fn verify_session(
    id: &str,
    uid: u32,
    seat: &str,
    vt: u32,
    greeter: bool,
    leader: u32,
) -> Result<(), String> {
    let connection = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
    let session = session_proxy(&connection, id)?;
    let user: (u32, zbus::zvariant::OwnedObjectPath) =
        session.get_property("User").map_err(|e| e.to_string())?;
    let actual_seat: (String, zbus::zvariant::OwnedObjectPath) =
        session.get_property("Seat").map_err(|e| e.to_string())?;
    let actual_vt: u32 = session.get_property("VTNr").map_err(|e| e.to_string())?;
    let class: String = session.get_property("Class").map_err(|e| e.to_string())?;
    let kind: String = session.get_property("Type").map_err(|e| e.to_string())?;
    let actual_leader: u32 = session.get_property("Leader").map_err(|e| e.to_string())?;
    if user.0 != uid
        || actual_seat.0 != seat
        || actual_vt != vt
        || class != if greeter { "greeter" } else { "user" }
        || kind != "wayland"
        || actual_leader != leader
    {
        return Err("logind session identity does not match this login".into());
    }
    Ok(())
}
fn cleanup(config: &Config, lease: &Lease) -> Result<(), String> {
    if !crate::config::identifier(&lease.user)
        || !crate::config::identifier(&lease.id)
        || !token(&lease.owner)
    {
        return Err("Invalid recovery record".into());
    }
    let identity = Identity::lookup(&lease.user)?;
    if identity.uid != lease.uid || identity.uid == 0 {
        return Err("Recovery identity changed".into());
    }
    if !lease.greeter {
        stop_owned(
            &config.executable,
            &identity,
            &lease.owner,
            lease.invocation.as_deref(),
        )?;
    }
    if verify_session(
        &lease.id,
        lease.uid,
        &config.seat,
        lease.vt,
        lease.greeter,
        lease.worker,
    )
    .is_ok()
    {
        let connection = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
        session_proxy(&connection, &lease.id)?
            .call::<_, _, ()>("Terminate", &())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
fn recover(config: &Config) -> Result<(), String> {
    let path = Path::new(RUN).join("owned.json");
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    let m = file.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() || m.uid() != 0 || m.mode() & 0o077 != 0 || m.len() > 16384 {
        return Err("Invalid root recovery file".into());
    }
    let leases: Vec<Lease> =
        serde_json::from_reader(file.take(16385)).map_err(|_| "Invalid root recovery data")?;
    if leases.len() > 2 {
        return Err("Too many recovery records".into());
    }
    for lease in leases {
        process::terminate_recorded(lease.worker, lease.start_ticks).map_err(|e| e.to_string())?;
        cleanup(config, &lease)?;
    }
    save(&[])
}
fn seat_ready() -> Result<bool, String> {
    let connection = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
    let seat = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1/seat/seat0",
        "org.freedesktop.login1.Seat",
    )
    .map_err(|e| e.to_string())?;
    seat.get_property("CanGraphical").map_err(|e| e.to_string())
}
fn spec(config: &Config, greeter: bool, owner: String) -> Result<WorkerSpec, String> {
    let uid = Identity::lookup(&config.user)?.uid;
    Ok(WorkerSpec {
        username: if greeter {
            config.greeter_user.clone()
        } else {
            config.user.clone()
        },
        pam_service: if greeter {
            config.greeter_pam_service.clone()
        } else {
            config.pam_service.clone()
        },
        greeter,
        seat: config.seat.clone(),
        vt: config.vt,
        executable: config.executable.clone(),
        appearance: config.appearance_root.join(uid.to_string()),
        layout: config.keyboard_layout.clone(),
        owner,
    })
}
fn snapshot(greeter: &Option<Worker>, user: &Option<Worker>) -> Vec<Lease> {
    greeter
        .iter()
        .chain(user)
        .filter_map(|w| w.session.clone())
        .collect()
}

pub fn run(config: Config) -> Result<(), String> {
    if unsafe { libc::geteuid() } != 0 {
        return Err("The system login supervisor requires root".into());
    }
    process::signals();
    process::protect_credentials();
    let _lock = runtime()?;
    recover(&config)?;
    let mut feedback = None;
    while !process::STOP.load(Ordering::SeqCst) {
        recover(&config)?;
        if !seat_ready().unwrap_or(false) {
            let mut fd = libc::pollfd {
                fd: -1,
                events: 0,
                revents: 0,
            };
            unsafe { libc::poll(&mut fd, 0, 1000) };
            continue;
        }
        let result = cycle(&config, feedback.as_deref());
        if process::STOP.load(Ordering::SeqCst) {
            break;
        }
        feedback = result.err().map(|error| {
            eprintln!("Login cycle ended: {error}");
            "无法建立或继续桌面会话，请从 TTY 查看登录日志".to_owned()
        });
        let mut fd = libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        };
        unsafe { libc::poll(&mut fd, 0, 1000) };
    }
    recover(&config)
}
fn cycle(config: &Config, feedback: Option<&str>) -> Result<(), String> {
    let (parent, child) = UnixStream::pair().map_err(|e| e.to_string())?;
    let mut ui = UiBus::new(parent).map_err(|e| e.to_string())?;
    let mut greeter = Some(Worker::spawn(
        spec(config, true, new_token()?)?,
        Some(&child),
    )?);
    drop(child);
    let mut user: Option<Worker> = None;
    let mut attempt: Option<Attempt> = None;
    let mut phase = Phase::Greeter;
    let mut hello = false;
    let mut ui_closed = false;
    let mut last = 0;
    let mut desktop_failed = false;
    let result = (|| {
        loop {
            if process::STOP.load(Ordering::SeqCst) {
                return Ok(());
            }
            let now = Instant::now();
            if let Some(a) = &attempt {
                if now >= a.deadline {
                    let generation = a.generation;
                    if let Some(mut worker) = user.take() {
                        worker.stop();
                        if let Some(lease) = &worker.session {
                            cleanup(config, lease)?;
                        }
                    }
                    attempt = None;
                    phase = Phase::Greeter;
                    ui.send(UiEvent::Failed {
                        generation,
                        reason: Failure::Timeout,
                    })
                    .map_err(|e| e.to_string())?;
                    save(&snapshot(&greeter, &user))?;
                }
            }
            for worker in greeter.iter_mut().chain(user.iter_mut()) {
                if worker.deadline.is_some_and(|d| now >= d) {
                    return Err("Session startup/handoff timed out".into());
                }
            }
            let mut polls = Vec::new();
            if greeter.is_some() && !ui_closed {
                polls.push(libc::pollfd {
                    fd: ui.fd(),
                    events: libc::POLLIN | if ui.pending() { libc::POLLOUT } else { 0 },
                    revents: 0,
                });
            }
            for worker in greeter.iter().chain(user.iter()) {
                polls.push(libc::pollfd {
                    fd: worker.bus.fd(),
                    events: libc::POLLIN
                        | if worker.bus.pending() {
                            libc::POLLOUT
                        } else {
                            0
                        },
                    revents: 0,
                });
                if let Some(fd) = &worker.pidfd {
                    polls.push(libc::pollfd {
                        fd: fd.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    });
                }
            }
            let deadline = attempt
                .iter()
                .map(|a| a.deadline)
                .chain(greeter.iter().chain(user.iter()).filter_map(|w| w.deadline))
                .min();
            let mut timeout = deadline
                .map(|d| d.saturating_duration_since(now).as_millis().min(1000) as i32)
                .unwrap_or(-1);
            if greeter.iter().chain(user.iter()).any(|w| w.pidfd.is_none()) {
                timeout = if timeout < 0 { 100 } else { timeout.min(100) };
            }
            let polled = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as _, timeout) };
            if polled < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(io::Error::last_os_error().to_string());
            }
            if greeter.is_some() && !ui_closed {
                let requests = match ui.receive() {
                    Ok(requests) => requests,
                    Err(error)
                        if matches!(phase, Phase::Handoff(_))
                            && matches!(
                                error.kind(),
                                io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
                            ) =>
                    {
                        ui_closed = true;
                        Vec::new()
                    }
                    Err(_) => return Err("Greeter disconnected".into()),
                };
                for request in requests {
                    match request {
                        UiRequest::Hello {} if !hello => {
                            hello = true;
                            greeter.as_mut().ok_or("Missing greeter worker")?.deadline = None;
                            let id = Identity::lookup(&config.user)?;
                            ui.send(UiEvent::Welcome {
                                username: config.user.clone(),
                                uid: id.uid,
                                appearance: config.appearance_root.join(id.uid.to_string()),
                            })
                            .map_err(|e| e.to_string())?;
                            if let Some(text) = feedback {
                                ui.send(UiEvent::Status {
                                    text: text.to_owned(),
                                })
                                .map_err(|e| e.to_string())?;
                            }
                        }
                        UiRequest::Begin { generation, answer }
                            if hello && phase == Phase::Greeter && generation > last =>
                        {
                            last = generation;
                            user = Some(Worker::spawn(spec(config, false, new_token()?)?, None)?);
                            user.as_mut().unwrap().deadline = None;
                            attempt = Some(Attempt {
                                generation,
                                first: Some(answer),
                                prompt: None,
                                deadline: Instant::now()
                                    + Duration::from_secs(config.auth_timeout_seconds),
                            });
                            phase = Phase::Authenticating(generation);
                        }
                        UiRequest::Answer {
                            generation,
                            prompt,
                            answer,
                        } if attempt.as_ref().is_some_and(|a| {
                            a.generation == generation && a.prompt == Some(prompt)
                        }) =>
                        {
                            attempt.as_mut().unwrap().prompt = None;
                            user.as_mut()
                                .unwrap()
                                .bus
                                .send(WorkerCommand::Answer { prompt, answer })
                                .map_err(|e| e.to_string())?;
                        }
                        UiRequest::Cancel { generation }
                            if attempt.as_ref().is_some_and(|a| a.generation == generation)
                                && matches!(
                                    phase,
                                    Phase::Authenticating(_) | Phase::Handoff(_)
                                ) =>
                        {
                            if matches!(phase, Phase::Handoff(_)) {
                                return Err("Authentication cancelled during handoff".into());
                            }
                            if let Some(mut worker) = user.take() {
                                worker.stop();
                            }
                            attempt = None;
                            phase = Phase::Greeter;
                        }
                        UiRequest::Cancel { .. } => (),
                        UiRequest::Power { action }
                            if hello
                                && matches!(phase, Phase::Greeter | Phase::Authenticating(_)) =>
                        {
                            if let Some(mut worker) = user.take() {
                                worker.stop();
                            }
                            attempt = None;
                            phase = Phase::Power;
                            greeter
                                .as_mut()
                                .unwrap()
                                .bus
                                .send(WorkerCommand::Power { action })
                                .map_err(|e| e.to_string())?;
                        }
                        _ => return Err("Invalid greeter state transition".into()),
                    }
                }
            }
            let mut registrations = Vec::new();
            for is_greeter in [true, false] {
                let worker = if is_greeter {
                    greeter.as_mut()
                } else {
                    user.as_mut()
                };
                let Some(worker) = worker else {
                    continue;
                };
                let events = match worker.bus.receive() {
                    Ok(events) => events,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
                        ) =>
                    {
                        Vec::new()
                    }
                    Err(_) => return Err("Worker protocol failed".into()),
                };
                for event in events {
                    match event {
                        WorkerEvent::Session { uid, id, owner } => {
                            if worker.session.is_some() {
                                return Err("Duplicate session registration".into());
                            }
                            let expected = Identity::lookup(if is_greeter {
                                &config.greeter_user
                            } else {
                                &config.user
                            })?;
                            if uid != expected.uid
                                || !crate::config::identifier(&id)
                                || !token(&owner)
                            {
                                return Err("Invalid session acknowledgement".into());
                            }
                            worker.session = Some(Lease {
                                uid,
                                user: expected.name,
                                id,
                                owner,
                                invocation: None,
                                greeter: is_greeter,
                                worker: worker.child.id(),
                                start_ticks: ticks(worker.child.id())
                                    .ok_or("Worker identity disappeared")?,
                                vt: config.vt,
                            });
                            worker.deadline = Some(
                                Instant::now()
                                    + Duration::from_secs(if is_greeter { 30 } else { 70 }),
                            );
                            registrations.push(is_greeter);
                        }
                        WorkerEvent::Prompt { prompt, kind, text } if !is_greeter => {
                            let a = attempt.as_mut().ok_or("Unexpected PAM prompt")?;
                            if !matches!(phase, Phase::Authenticating(_)) || a.prompt.is_some() {
                                return Err("Unexpected PAM prompt state".into());
                            }
                            if kind == PromptKind::Hidden && a.first.is_some() {
                                worker
                                    .bus
                                    .send(WorkerCommand::Answer {
                                        prompt,
                                        answer: a.first.take().unwrap(),
                                    })
                                    .map_err(|e| e.to_string())?;
                            } else {
                                a.first = None;
                                a.prompt = Some(prompt);
                                ui.send(UiEvent::Prompt {
                                    generation: a.generation,
                                    prompt,
                                    kind,
                                    text,
                                })
                                .map_err(|e| e.to_string())?;
                            }
                        }
                        WorkerEvent::Notice { text, error } if !is_greeter => {
                            if let Some(a) = &attempt {
                                ui.send(UiEvent::Notice {
                                    generation: a.generation,
                                    text,
                                    error,
                                })
                                .map_err(|e| e.to_string())?;
                            }
                        }
                        WorkerEvent::Notice { .. } if is_greeter => (),
                        WorkerEvent::Authenticated {} if !is_greeter => {
                            let a = attempt
                                .as_mut()
                                .ok_or("Authentication has no active request")?;
                            if phase != Phase::Authenticating(a.generation) {
                                return Err("Late authentication result".into());
                            }
                            a.first = None;
                            a.deadline = Instant::now() + Duration::from_secs(30);
                            phase = Phase::Handoff(a.generation);
                            ui.send(UiEvent::Accepted {
                                generation: a.generation,
                            })
                            .map_err(|e| e.to_string())?;
                            ui.send(UiEvent::Exit {}).map_err(|e| e.to_string())?;
                        }
                        WorkerEvent::Failed { reason } if !is_greeter => {
                            let generation = attempt.as_ref().map(|a| a.generation).unwrap_or(last);
                            ui.send(UiEvent::Failed { generation, reason })
                                .map_err(|e| e.to_string())?;
                            attempt = None;
                            phase = Phase::Greeter;
                        }
                        WorkerEvent::Failed { .. } => {
                            return Err("Greeter PAM session failed".into());
                        }
                        WorkerEvent::Service { invocation }
                            if !is_greeter && token(&invocation) =>
                        {
                            worker
                                .session
                                .as_mut()
                                .ok_or("Service without session")?
                                .invocation = Some(invocation);
                            worker.deadline = None;
                        }
                        WorkerEvent::PowerResult { success }
                            if is_greeter && phase == Phase::Power =>
                        {
                            if success {
                                process::STOP.store(true, Ordering::SeqCst);
                                return Ok(());
                            }
                            phase = Phase::Greeter;
                            ui.send(UiEvent::PowerFailed {})
                                .map_err(|e| e.to_string())?;
                        }
                        WorkerEvent::Exited { success } => {
                            if !is_greeter {
                                desktop_failed = !success;
                            }
                        }
                        _ => return Err("Unexpected worker event".into()),
                    }
                }
            }
            save(&snapshot(&greeter, &user))?;
            // Make recovery ownership durable before letting a worker exec a UI
            // or user launcher outside the supervisor's systemd cgroup.
            for is_greeter in registrations {
                let worker = if is_greeter {
                    greeter.as_mut()
                } else {
                    user.as_mut()
                }
                .ok_or("Registered worker disappeared")?;
                worker
                    .bus
                    .send(WorkerCommand::Registered {})
                    .map_err(|e| e.to_string())?;
            }
            if greeter
                .as_mut()
                .is_some_and(|w| w.child.try_wait().ok().flatten().is_some())
            {
                if !matches!(phase, Phase::Handoff(_)) {
                    return Err("Greeter exited".into());
                }
                greeter.take();
                let worker = user.as_mut().ok_or("No authenticated worker at handoff")?;
                worker
                    .bus
                    .send(WorkerCommand::Start {})
                    .map_err(|e| e.to_string())?;
                worker.deadline = Some(Instant::now() + Duration::from_secs(70));
                attempt = None;
                phase = Phase::Desktop;
                save(&snapshot(&greeter, &user))?;
            }
            if user
                .as_mut()
                .is_some_and(|w| w.child.try_wait().ok().flatten().is_some())
            {
                if let Some(worker) = user.take() {
                    if let Some(lease) = &worker.session {
                        cleanup(config, lease)?;
                    }
                }
                if matches!(phase, Phase::Desktop | Phase::Handoff(_)) {
                    return if desktop_failed {
                        Err("User desktop session failed".into())
                    } else {
                        Ok(())
                    };
                }
                if let Some(a) = attempt.take() {
                    ui.send(UiEvent::Failed {
                        generation: a.generation,
                        reason: Failure::Unavailable,
                    })
                    .map_err(|e| e.to_string())?;
                }
                phase = Phase::Greeter;
                save(&snapshot(&greeter, &user))?;
            }
        }
    })();
    let mut remaining = Vec::new();
    for worker in greeter.iter_mut().chain(user.iter_mut()) {
        worker.stop();
        if let Some(lease) = &worker.session {
            if let Err(error) = cleanup(config, lease) {
                eprintln!("Owned login cleanup: {error}");
                remaining.push(lease.clone());
            }
        }
    }
    save(&remaining)?;
    result
}
/// Called after permanent drop inside the live greeter session. logind/Polkit
/// sees the unprivileged caller; root never bypasses power policy or inhibitors.
pub fn power(action: Power) -> Result<(), String> {
    let connection = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
    let proxy = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .map_err(|e| e.to_string())?;
    let (can, method) = match action {
        Power::Shutdown => ("CanPowerOff", "PowerOff"),
        Power::Reboot => ("CanReboot", "Reboot"),
    };
    let allowed: String = proxy.call(can, &()).map_err(|e| e.to_string())?;
    if allowed != "yes" {
        return Err("System policy does not permit this power action".into());
    }
    proxy
        .call::<_, _, ()>(method, &(false,))
        .map_err(|e| e.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ownership_tokens_are_not_commands_or_reused_process_ids() {
        for bad in ["", "1", "../../etc", "1234567890123456789012345678901;X"] {
            assert!(!token(bad));
        }
        assert!(token("1234567890abcdef1234567890abcdef"));
        assert!(ticks(std::process::id()).is_some());
    }
}
