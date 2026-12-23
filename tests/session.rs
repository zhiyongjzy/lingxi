//! Exercise the real unprivileged session CLI on a private D-Bus manager.
#[path = "support/systemd.rs"]
mod systemd;
use lingxi_login_protocol::{SessionEvent, channel::Channel};
use std::{
    fs,
    io::Read,
    os::{
        fd::AsRawFd,
        unix::{fs::PermissionsExt, net::UnixStream, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use systemd::{Behaviour, FakeSystemd};

struct Fixture {
    root: PathBuf,
    runtime: PathBuf,
    calls: PathBuf,
    manager: FakeSystemd,
}
fn write(path: &Path, bytes: impl AsRef<[u8]>, mode: u32) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}
impl Fixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("lingxi-session-cli-{}-{nonce}", std::process::id()));
        let runtime = root.join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
        let calls = root.join("calls");
        let manager = FakeSystemd::new(&runtime, &calls);
        let backend = root.join("xdg-desktop-portal-wlr");
        write(&backend, b"#!/bin/sh\nexit 0\n", 0o755);
        let config = root.join("lingxi.toml");
        write(
            &config,
            format!(
                "[capture]\ntrusted_executables=[{}]\n",
                serde_json::to_string(&backend).unwrap()
            ),
            0o600,
        );
        let binary = std::env::var_os("LINGXI_SESSION_TEST_BINARY")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_lingxi")));
        write(&root.join("config/lingxi/session.json"),serde_json::to_vec(&serde_json::json!({"version":1,"config":config,"compositor":binary,"editor":root.join("editor"),"backend":backend,"library_dir":null})).unwrap(),0o600);
        for name in ["systemctl", "busctl", "dbus-update-activation-environment"] {
            write(
                &root.join("commands").join(name),
                b"#!/bin/sh\necho 'External service clients are forbidden' >&2\nexit 91\n",
                0o755,
            );
        }
        Self {
            root,
            runtime,
            calls,
            manager,
        }
    }
    fn command(&self) -> Command {
        let binary = std::env::var_os("LINGXI_SESSION_TEST_BINARY")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_lingxi")));
        let mut command = Command::new(binary);
        command
            .args(["session", "start"])
            .env("DBUS_SESSION_BUS_ADDRESS", self.manager.address())
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_SESSION_ID", "test-session")
            .env("XDG_SEAT", "seat0")
            .env("XDG_VTNR", "7")
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("commands").display()),
            )
            .env_remove("SSH_CONNECTION")
            .env_remove("SSH_TTY")
            .env_remove("LINGXI_LOGIN_OWNER")
            .env_remove("LINGXI_LOGIN_FD")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
    fn managed(&self, owner: &str) -> (Command, UnixStream, UnixStream) {
        let (parent, child) = UnixStream::pair().unwrap();
        let fd = child.as_raw_fd();
        let mut command = self.command();
        command
            .env("LINGXI_LOGIN_OWNER", owner)
            .env("LINGXI_LOGIN_FD", "3");
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(fd, 3) < 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        (command, parent, child)
    }
    fn trace(&self) -> String {
        fs::read_to_string(&self.calls).unwrap_or_default()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn finish(mut child: Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("session CLI did not finish within five seconds");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut stdout)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_end(&mut stderr)
        .unwrap();
    Output {
        status,
        stdout,
        stderr,
    }
}
fn success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
fn wait(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !predicate() {
        assert!(
            Instant::now() < deadline,
            "fixture condition was not reached"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn events(parent: UnixStream) -> Vec<SessionEvent> {
    let mut channel = Channel::<(), SessionEvent>::new(parent).unwrap();
    let mut events = Vec::new();
    wait(|| {
        events.extend(channel.receive().unwrap());
        events.len() >= 2
    });
    events
}

#[test]
fn a_fast_start_keeps_the_bridge_alive_until_the_desktop_exits() {
    let f = Fixture::new();
    f.manager.set_behaviour(Behaviour {
        exit_after: Some(Duration::from_millis(200)),
        ..Default::default()
    });
    let start = Instant::now();
    success(&finish(f.command().spawn().unwrap()));
    assert!(start.elapsed() >= Duration::from_millis(180));
    assert!(f.trace().contains("StartUnit lingxi.service"));
}
#[test]
fn delayed_ready_reports_the_private_session_before_the_owned_invocation() {
    let f = Fixture::new();
    f.manager.set_behaviour(Behaviour {
        ready_delay: Duration::from_millis(80),
        exit_after: Some(Duration::from_millis(250)),
        ..Default::default()
    });
    let (mut command, parent, child_socket) = f.managed(&"a".repeat(32));
    let child = command.spawn().unwrap();
    drop(child_socket);
    let messages = events(parent);
    assert!(matches!(
        messages.first(),
        Some(SessionEvent::Prepared { .. })
    ));
    assert!(
        messages
            .iter()
            .any(|event| matches!(event,SessionEvent::Started{invocation} if invocation.len()==32))
    );
    success(&finish(child));
    assert!(
        !f.runtime
            .join("systemd/user/lingxi.service.d/90-lingxi-login-owner.conf")
            .exists()
    );
}
#[test]
fn cancelled_start_reaps_its_service_and_runtime_owner() {
    let f = Fixture::new();
    f.manager.set_behaviour(Behaviour {
        hang: true,
        ..Default::default()
    });
    let (mut command, _parent, child_socket) = f.managed(&"a".repeat(32));
    let child = command.spawn().unwrap();
    drop(child_socket);
    wait(|| f.trace().contains("StartUnit lingxi.service"));
    unsafe {
        assert_eq!(libc::kill(child.id() as i32, libc::SIGTERM), 0);
    }
    let output = finish(child);
    assert!(!output.status.success());
    assert!(f.trace().contains("StopUnit lingxi.service"));
    assert!(
        !f.runtime
            .join("systemd/user/lingxi.service.d/90-lingxi-login-owner.conf")
            .exists()
    );
}
#[test]
fn startup_failure_is_not_reported_as_a_ready_desktop() {
    let f = Fixture::new();
    f.manager.set_behaviour(Behaviour {
        fail_start: true,
        ..Default::default()
    });
    let output = finish(f.command().spawn().unwrap());
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("start job failed"));
}
#[test]
fn a_desktop_crash_finishes_the_wait_with_failure() {
    let f = Fixture::new();
    f.manager.set_behaviour(Behaviour {
        exit_after: Some(Duration::from_millis(100)),
        crash: true,
        ..Default::default()
    });
    let output = finish(f.command().spawn().unwrap());
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("desktop failed"));
}
#[test]
fn a_replaced_invocation_is_left_running() {
    let f = Fixture::new();
    f.manager.set_behaviour(Behaviour {
        exit_after: Some(Duration::from_millis(100)),
        replace: true,
        ..Default::default()
    });
    let output = finish(f.command().spawn().unwrap());
    assert!(!output.status.success());
    assert!(!f.trace().contains("StopUnit lingxi.service"));
}
#[test]
fn a_second_login_can_start_after_the_first_bridge_exits() {
    let f = Fixture::new();
    f.manager.set_behaviour(Behaviour {
        exit_after: Some(Duration::from_millis(80)),
        ..Default::default()
    });
    success(&finish(f.command().spawn().unwrap()));
    // systemd can collect the now-inactive service while the greeter runs.
    f.manager.set_unit_loaded(false);
    success(&finish(f.command().spawn().unwrap()));
    assert_eq!(
        f.trace()
            .lines()
            .filter(|line| *line == "StartUnit lingxi.service")
            .count(),
        2
    );
}

#[test]
fn a_cold_login_loads_the_installed_service_before_checking_it() {
    let f = Fixture::new();
    f.manager.set_unit_loaded(false);
    f.manager.set_behaviour(Behaviour {
        exit_after: Some(Duration::from_millis(80)),
        ..Default::default()
    });
    success(&finish(f.command().spawn().unwrap()));
    let trace = f.trace();
    assert!(trace.contains("LoadUnit lingxi.service"));
    assert_eq!(
        trace
            .lines()
            .filter(|line| *line == "StartUnit lingxi.service")
            .count(),
        1
    );
}

#[test]
fn an_absent_service_definition_is_rejected_without_starting_it() {
    let f = Fixture::new();
    f.manager.set_unit_loaded(false);
    f.manager.set_installed(false);
    let output = finish(f.command().spawn().unwrap());
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("user service is not installed"));
    assert!(!f.trace().contains("StartUnit"));
    assert!(!f.trace().contains("StopUnit"));
}
#[test]
fn an_active_service_is_rejected_without_a_start_or_stop() {
    let f = Fixture::new();
    f.manager.set_active("active");
    let output = finish(f.command().spawn().unwrap());
    assert!(!output.status.success());
    assert!(!f.trace().contains("StartUnit"));
    assert!(!f.trace().contains("StopUnit"));
}
#[test]
fn a_manager_restart_reconnects_to_the_same_running_invocation() {
    let mut f = Fixture::new();
    let child = f.command().spawn().unwrap();
    wait(|| f.trace().contains("StartUnit lingxi.service"));
    std::thread::sleep(Duration::from_millis(30));
    f.manager.restart_manager();
    wait(|| {
        f.trace()
            .lines()
            .filter(|line| *line == "Subscribe")
            .count()
            >= 2
    });
    f.manager.finish_successfully();
    success(&finish(child));
}

#[test]
fn a_state_read_disconnect_recovers_without_a_second_start() {
    let f = Fixture::new();
    f.manager.set_behaviour(Behaviour {
        snapshot_error_after_start: true,
        exit_after: Some(Duration::from_millis(200)),
        ..Default::default()
    });
    let start = Instant::now();
    success(&finish(f.command().spawn().unwrap()));
    assert!(start.elapsed() >= Duration::from_millis(180));
    let trace = f.trace();
    assert!(trace.contains("SnapshotError"));
    assert_eq!(
        trace
            .lines()
            .filter(|line| *line == "StartUnit lingxi.service")
            .count(),
        1
    );
    assert!(trace.lines().filter(|line| *line == "Subscribe").count() >= 2);
    assert!(!trace.contains("StopUnit lingxi.service"));
}
