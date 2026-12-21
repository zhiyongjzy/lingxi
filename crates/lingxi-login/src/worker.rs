use crate::{
    identity::Identity,
    pam::{Bus, Pam},
    process,
};
use lingxi_login_protocol::{
    Failure, SessionEvent, WorkerCommand, WorkerEvent, WorkerSpec, channel::Channel,
};
use std::{
    fs::File,
    io,
    os::{fd::AsRawFd, unix::net::UnixStream},
    process::Command,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

fn tty(vt: u32) -> Result<File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    if unsafe { libc::setsid() } < 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_CLOEXEC)
        .open(format!("/dev/tty{vt}"))
        .map_err(|e| e.to_string())?;
    if unsafe { libc::ioctl(file.as_raw_fd(), libc::TIOCSCTTY, 0) } < 0
        || unsafe { libc::ioctl(file.as_raw_fd(), 0x5606, vt) } < 0
        || unsafe { libc::ioctl(file.as_raw_fd(), 0x5607, vt) } < 0
    {
        return Err("Cannot acquire/activate the configured VT".into());
    }
    Ok(file)
}
fn user_command(
    executable: &std::path::Path,
    id: &Identity,
    pam: &mut Pam,
    seat: &str,
    vt: u32,
) -> Result<Command, String> {
    let session = pam
        .environment("XDG_SESSION_ID")
        .ok_or("pam_systemd did not register a session")?;
    let runtime = pam
        .environment("XDG_RUNTIME_DIR")
        .ok_or("pam_systemd did not supply a runtime directory")?;
    if runtime != format!("/run/user/{}", id.uid) {
        return Err("Unexpected PAM runtime directory".into());
    }
    let mut command = Command::new(executable);
    command
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", &id.home)
        .env("USER", &id.name)
        .env("LOGNAME", &id.name)
        .env("SHELL", &id.shell)
        .env("XDG_SESSION_ID", &session)
        .env("XDG_SESSION_TYPE", "wayland")
        .env("XDG_SEAT", seat)
        .env("XDG_VTNR", vt.to_string())
        .env("XDG_RUNTIME_DIR", &runtime)
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={runtime}/bus"),
        )
        .env("LANG", "C.UTF-8")
        .current_dir(&id.home);
    for key in ["LANG", "LC_CTYPE", "LC_MESSAGES", "KRB5CCNAME"] {
        if let Some(value) = pam.environment(key) {
            command.env(key, value);
        }
    }
    Ok(command)
}
pub fn run() -> Result<(), String> {
    if unsafe { libc::geteuid() } != 0 {
        return Err("PAM session workers require the root supervisor".into());
    }
    process::signals();
    process::protect_credentials();
    process::parent_death().map_err(|e| e.to_string())?;
    let mut bus =
        Bus::new(process::inherited(3).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let spec = 'spec: loop {
        for message in bus.wait(1000).map_err(|e| e.to_string())? {
            if let WorkerCommand::Initialize { spec } = message {
                break 'spec spec;
            } else {
                return Err("Expected worker initialization".into());
            }
        }
        if process::STOP.load(Ordering::SeqCst) {
            return Ok(());
        }
    };
    run_spec(spec, bus)
}
fn run_spec(spec: WorkerSpec, bus: Bus) -> Result<(), String> {
    let identity = Identity::lookup(&spec.username)?;
    if identity.uid == 0 || !(2..=63).contains(&spec.vt) || spec.seat != "seat0" {
        return Err("Invalid worker identity/seat".into());
    }
    let mut pam = Pam::new(&spec.pam_service, &spec.username, bus)?;
    if !spec.greeter {
        if let Err(reason) = pam.authenticate(&spec.username) {
            let _ = pam.bus().send(WorkerEvent::Failed { reason });
            return Ok(());
        }
        pam.bus()
            .send(WorkerEvent::Authenticated {})
            .map_err(|e| e.to_string())?;
        'start: loop {
            if process::STOP.load(Ordering::SeqCst) {
                return Ok(());
            }
            for message in pam.bus().wait(1000).map_err(|e| e.to_string())? {
                match message {
                    WorkerCommand::Start {} => break 'start,
                    WorkerCommand::Stop {} => return Ok(()),
                    _ => return Err("Invalid handoff command".into()),
                }
            }
        }
    }
    // Only after authentication AND the old greeter's full exit do we acquire the VT.
    let _tty = tty(spec.vt)?;
    if let Err(error) = pam.open(&spec.seat, spec.vt, spec.greeter) {
        let _ = pam.bus().send(WorkerEvent::Failed {
            reason: Failure::SessionFailed,
        });
        return Err(error);
    }
    let session = pam
        .environment("XDG_SESSION_ID")
        .ok_or("Missing logind session identity")?;
    crate::manager::verify_session(
        &session,
        identity.uid,
        &spec.seat,
        spec.vt,
        spec.greeter,
        std::process::id(),
    )?;
    pam.bus()
        .send(WorkerEvent::Session {
            uid: identity.uid,
            id: session.clone(),
            owner: spec.owner.clone(),
        })
        .map_err(|e| e.to_string())?;
    // Recovery identity reaches durable root-owned storage before any child runs.
    'registered: loop {
        if process::STOP.load(Ordering::SeqCst) {
            return Ok(());
        }
        for message in pam.bus().wait(1000).map_err(|e| e.to_string())? {
            match message {
                WorkerCommand::Registered {} => break 'registered,
                WorkerCommand::Stop {} => return Ok(()),
                _ => return Err("Missing supervisor session registration".into()),
            }
        }
    }
    let mut command = user_command(&spec.executable, &identity, &mut pam, &spec.seat, spec.vt)?;
    let (mut session_bus, child) = if spec.greeter {
        let ui = process::inherited(4).map_err(|e| e.to_string())?;
        command
            .args(["--greeter", "--drm"])
            .env("LINGXI_GREETER_FD", "3")
            .env("LINGXI_GREETER_LAYOUT", &spec.layout);
        (
            None,
            process::spawn(command, Some(&identity), &[(ui.as_raw_fd(), 3)])
                .map_err(|e| e.to_string())?,
        )
    } else {
        let (parent, child) = UnixStream::pair().map_err(|e| e.to_string())?;
        command
            .args(["session", "start"])
            .env("LINGXI_LOGIN_FD", "3")
            .env("LINGXI_LOGIN_OWNER", &spec.owner);
        let launched = process::spawn(command, Some(&identity), &[(child.as_raw_fd(), 3)])
            .map_err(|e| e.to_string())?;
        (
            Some(Channel::<(), SessionEvent>::new(parent).map_err(|e| e.to_string())?),
            launched,
        )
    };
    let mut child = child;
    let mut prepared = spec.greeter;
    let result = (|| {
        loop {
            if process::STOP.load(Ordering::SeqCst) {
                return Err("Session worker stopped".into());
            }
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return Ok(status.success());
            }
            if let Some(channel) = &mut session_bus {
                match channel.receive() {
                    Ok(events) => {
                        for event in events {
                            match event {
                                SessionEvent::Prepared {
                                    owner,
                                    session: id,
                                    uid,
                                } if !prepared
                                    && owner == spec.owner
                                    && id == session
                                    && uid == identity.uid =>
                                {
                                    prepared = true;
                                }
                                SessionEvent::Started { invocation }
                                    if prepared && crate::manager::token(&invocation) =>
                                {
                                    pam.bus()
                                        .send(WorkerEvent::Service { invocation })
                                        .map_err(|e| e.to_string())?
                                }
                                _ => {
                                    return Err(
                                        "Invalid user service ownership acknowledgement".into()
                                    );
                                }
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => session_bus = None,
                    Err(_) => return Err("User service ownership channel failed".into()),
                }
            }
            for message in pam.bus().wait(100).map_err(|e| e.to_string())? {
                match message {
                    WorkerCommand::Stop {} => return Err("Session ended by supervisor".into()),
                    WorkerCommand::Power { action } if spec.greeter => {
                        let mut command = user_command(
                            &std::env::current_exe().map_err(|e| e.to_string())?,
                            &identity,
                            &mut pam,
                            &spec.seat,
                            spec.vt,
                        )?;
                        command.args([
                            "--power-helper",
                            match action {
                                lingxi_login_protocol::Power::Shutdown => "shutdown",
                                lingxi_login_protocol::Power::Reboot => "reboot",
                            },
                        ]);
                        let success = match process::spawn(command, Some(&identity), &[]) {
                            Ok(mut power) => {
                                let deadline = Instant::now() + Duration::from_secs(8);
                                let success = loop {
                                    if let Ok(Some(status)) = power.try_wait() {
                                        break status.success();
                                    }
                                    if Instant::now() >= deadline
                                        || process::STOP.load(Ordering::SeqCst)
                                    {
                                        break false;
                                    }
                                    std::thread::sleep(Duration::from_millis(20));
                                };
                                process::terminate(&mut power, Duration::ZERO);
                                success
                            }
                            Err(_) => false,
                        };
                        pam.bus()
                            .send(WorkerEvent::PowerResult { success })
                            .map_err(|e| e.to_string())?;
                    }
                    _ => return Err("Unexpected session worker command".into()),
                }
            }
        }
    })();
    process::terminate(&mut child, Duration::from_secs(3));
    if !spec.greeter {
        let _ = crate::manager::stop_owned(&spec.executable, &identity, &spec.owner, None);
    }
    let _ = pam.bus().send(WorkerEvent::Exited {
        success: result.as_ref().copied().unwrap_or(false),
    });
    // Pam::drop now closes this exact session and removes its credentials.
    result.map(|_| ())
}
