//! The PAM worker and the user manager own different cgroups. This bridge
//! records the invocation and stops only the service created by this launcher.
use super::{environment, owner, require};
use lingxi_login_protocol::{SessionEvent, channel::Channel};
use std::{
    fs, io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
const OWNER: &str = "LINGXI_LOGIN_OWNER";
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}
fn token(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn service() -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut values = environment(&require(
        "systemctl",
        &[
            "--user",
            "show",
            "lingxi.service",
            "--property=MainPID,InvocationID,ActiveState",
        ],
    )?);
    if !values
        .get("ActiveState")
        .is_some_and(|s| matches!(s.as_str(), "inactive" | "failed"))
    {
        if let Some(owner) = owner::unit_owner()? {
            values.insert(OWNER.into(), owner);
        }
    }
    Ok(values)
}
fn owns(
    values: &std::collections::BTreeMap<String, String>,
    owner: &str,
    expected: Option<&str>,
) -> bool {
    let invocation = values
        .get("InvocationID")
        .map(String::as_str)
        .unwrap_or_default();
    if !token(invocation) || expected.is_some_and(|expected| expected != invocation) {
        return false;
    }
    if values.get(OWNER).is_some_and(|v| v == owner) {
        return true;
    }
    let Some(pid) = values
        .get("MainPID")
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|pid| *pid > 0)
    else {
        return false;
    };
    let Ok(bytes) = fs::read(format!("/proc/{pid}/environ")) else {
        return false;
    };
    bytes
        .split(|b| *b == 0)
        .any(|v| v.strip_prefix(b"LINGXI_LOGIN_OWNER=") == Some(owner.as_bytes()))
}
pub fn stop_owned(owner: &str, invocation: Option<&str>) -> Result<(), String> {
    if !token(owner) || invocation.is_some_and(|v| !token(v)) {
        return Err("Invalid login ownership token".into());
    }
    let values = service()?;
    let inactive = values
        .get("ActiveState")
        .is_some_and(|v| matches!(v.as_str(), "inactive" | "failed"));
    if owns(&values, owner, invocation) {
        let mut command = Command::new("systemctl");
        command.args(["--user", "stop", "lingxi.service"]);
        let output = super::process::capture(command, Duration::from_secs(25))?;
        if !output.status.success() {
            return Err("Cannot stop the owned Lingxi invocation".into());
        }
    } else if !inactive {
        return Ok(());
    }
    if owner::remove(&owner::runtime()?, owner)? {
        require("systemctl", &["--user", "daemon-reload"])?;
    }
    let manager = environment(&require("systemctl", &["--user", "show-environment"])?);
    if manager.get(OWNER).is_some_and(|v| v == owner) {
        require("systemctl", &["--user", "unset-environment", OWNER])?;
    }
    Ok(())
}
struct Lease {
    owner: Option<String>,
    invocation: Option<String>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(owner) = &self.owner {
            if let Err(error) = stop_owned(owner, self.invocation.as_deref()) {
                tracing::warn!(%error,"Owned login cleanup could not finish");
            }
        }
    }
}
pub fn start_service() -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| format!("/run/user/{}", unsafe { libc::geteuid() }).into());
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(runtime.join("lingxi-session-start.lock"))
        .map_err(|e| e.to_string())?;
    if !lock.metadata().is_ok_and(|m| {
        m.is_file() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0
    }) || unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0
    {
        return Err("Another Lingxi session launcher is active".into());
    }
    let current = service()?;
    if current
        .get("ActiveState")
        .is_some_and(|s| !matches!(s.as_str(), "inactive" | "failed"))
    {
        return Err("The Lingxi service is already active".into());
    }
    let owner = std::env::var(OWNER).ok();
    if owner.is_none() && owner::existing(&runtime)?.is_some() {
        return Err("The login manager is still cleaning its previous instance".into());
    }
    let mut channel = match &owner {
        Some(owner) => {
            if !token(owner) || std::env::var("LINGXI_LOGIN_FD").as_deref() != Ok("3") {
                return Err("Invalid private login session context".into());
            }
            if unsafe { libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                return Err("Missing private login session channel".into());
            }
            let stream = unsafe { UnixStream::from_raw_fd(3) };
            let mut bus = Channel::<SessionEvent, ()>::new(stream).map_err(|e| e.to_string())?;
            bus.send(SessionEvent::Prepared {
                owner: owner.clone(),
                session: std::env::var("XDG_SESSION_ID")
                    .map_err(|_| "Missing PAM login identity")?,
                uid: unsafe { libc::geteuid() },
            })
            .map_err(|e| e.to_string())?;
            Some(bus)
        }
        None => None,
    };
    let mut lease = Lease {
        owner,
        invocation: None,
    };
    if let Some(owner) = &lease.owner {
        owner::install(&runtime, owner)?;
        require("systemctl", &["--user", "daemon-reload"])?;
    }
    STOP.store(false, Ordering::SeqCst);
    unsafe {
        libc::signal(libc::SIGTERM, stop as *const () as usize);
        libc::signal(libc::SIGHUP, stop as *const () as usize);
        libc::signal(libc::SIGINT, stop as *const () as usize);
    }
    let mut child = Command::new("systemctl")
        .args(["--user", "--wait", "start", "lingxi.service"])
        .spawn()
        .map_err(|e| e.to_string())?;
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id(), 0) } as i32;
    let pidfd = (raw >= 0).then(|| unsafe { OwnedFd::from_raw_fd(raw) });
    let deadline = Instant::now() + Duration::from_secs(70);
    let result = (|| {
        loop {
            if STOP.load(Ordering::SeqCst) {
                return Err("Login session launcher stopped".into());
            }
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return if status.success() {
                    Ok(())
                } else {
                    Err("Lingxi session failed; inspect journalctl --user -u lingxi.service".into())
                };
            }
            if let (Some(owner), Some(channel)) = (&lease.owner, &mut channel) {
                if lease.invocation.is_none() {
                    let values = service()?;
                    if owns(&values, owner, None)
                        && values.get("ActiveState").is_some_and(|s| s == "active")
                    {
                        let invocation = values["InvocationID"].clone();
                        channel
                            .send(SessionEvent::Started {
                                invocation: invocation.clone(),
                            })
                            .map_err(|_| "Login worker disconnected")?;
                        lease.invocation = Some(invocation);
                    } else if Instant::now() >= deadline {
                        return Err("Managed login service did not start".into());
                    }
                }
                channel.flush().map_err(|_| "Login worker disconnected")?;
            }
            let starting = lease.owner.is_some() && lease.invocation.is_none();
            if let Some(fd) = &pidfd {
                let mut poll = libc::pollfd {
                    fd: fd.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let result = unsafe { libc::poll(&mut poll, 1, if starting { 100 } else { -1 }) };
                if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                    return Err(io::Error::last_os_error().to_string());
                }
            } else {
                std::thread::sleep(Duration::from_millis(if starting { 100 } else { 200 }));
            }
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    drop(lease);
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_rejects_a_different_invocation_and_never_accepts_global_process_names() {
        let mut values = std::collections::BTreeMap::new();
        values.insert("InvocationID".into(), "a".repeat(32));
        values.insert("MainPID".into(), std::process::id().to_string());
        assert!(!owns(&values, &"b".repeat(32), Some(&"c".repeat(32))));
        assert!(!owns(&values, &"b".repeat(32), None));
        assert!(stop_owned("all", None).is_err());
    }
    #[test]
    fn starting_service_without_a_pid_has_an_explicit_scoped_owner() {
        let mut values = std::collections::BTreeMap::new();
        values.insert("InvocationID".into(), "a".repeat(32));
        values.insert("MainPID".into(), "0".into());
        values.insert(OWNER.into(), "b".repeat(32));
        values.insert("ActiveState".into(), "activating".into());
        assert!(owns(&values, &"b".repeat(32), None));
        assert!(!owns(&values, &"c".repeat(32), None));
        assert!(!owns(&values, &"b".repeat(32), Some(&"d".repeat(32))));
    }
}
