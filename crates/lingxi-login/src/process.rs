//! Minimal child preparation; NSS/PAM/allocation take place before fork.
use crate::identity::Identity;
use std::{
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::process::CommandExt,
    },
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}
pub fn signals() {
    unsafe {
        libc::signal(libc::SIGTERM, signal as *const () as usize);
        libc::signal(libc::SIGINT, signal as *const () as usize);
        libc::signal(libc::SIGHUP, signal as *const () as usize);
    }
}
pub fn parent_death() -> io::Result<()> {
    let parent = unsafe { libc::getppid() };
    if parent == 1
        || unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) } < 0
        || unsafe { libc::getppid() } != parent
    {
        return Err(io::Error::other("Login parent disappeared"));
    }
    Ok(())
}
pub fn protect_credentials() {
    let limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &limit);
        libc::prctl(libc::PR_SET_DUMPABLE, 0);
    }
}
pub fn inherited(fd: RawFd) -> io::Result<std::os::unix::net::UnixStream> {
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { std::os::unix::net::UnixStream::from_raw_fd(fd) })
}
fn duplicate(fd: RawFd) -> io::Result<OwnedFd> {
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
    if copy < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(copy) })
    }
}
/// Inherited private FDs are the only communication capabilities passed to children.
pub fn spawn(
    mut command: Command,
    identity: Option<&Identity>,
    fds: &[(RawFd, RawFd)],
) -> io::Result<Child> {
    let copies: Vec<_> = fds
        .iter()
        .map(|(from, to)| duplicate(*from).map(|fd| (fd, *to)))
        .collect::<io::Result<_>>()?;
    let mapping: Vec<_> = copies
        .iter()
        .map(|(fd, to)| (fd.as_raw_fd(), *to))
        .collect();
    let credentials = identity.map(|id| (id.uid, id.gid, id.groups.clone()));
    let parent = unsafe { libc::getpid() };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    unsafe {
        command.pre_exec(move || {
            for (from, to) in &mapping {
                if libc::dup2(*from, *to) < 0 || libc::fcntl(*to, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if let Some((uid, gid, groups)) = &credentials {
                if libc::syscall(libc::SYS_setgroups, groups.len(), groups.as_ptr()) < 0
                    || libc::syscall(libc::SYS_setresgid, *gid, *gid, *gid) < 0
                    || libc::syscall(libc::SYS_setresuid, *uid, *uid, *uid) < 0
                {
                    return Err(io::Error::last_os_error());
                }
            }
            // setuid clears PDEATHSIG, so install it after permanent privilege drop.
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) < 0 || libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ECHILD));
            }
            Ok(())
        });
    }
    command.spawn()
}
pub fn terminate(child: &mut Child, grace: Duration) {
    if child.try_wait().ok().flatten().is_some() {
        return;
    }
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn start_ticks(pid: u32) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    text.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}
/// Recovery pins a process before checking its start time; a reused PID is never signalled.
pub fn terminate_recorded(pid: u32, expected_ticks: u64) -> io::Result<()> {
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
    if raw < 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(error)
        };
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    if start_ticks(pid) != Some(expected_ticks) {
        return Ok(());
    }
    for (signal, timeout) in [(libc::SIGTERM, 4000), (libc::SIGKILL, 1000)] {
        if unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        } < 0
        {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error);
            }
        }
        let deadline = Instant::now() + Duration::from_millis(timeout as u64);
        loop {
            let mut poll = libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(timeout as u128) as i32;
            let result = unsafe { libc::poll(&mut poll, 1, wait) };
            if result > 0 {
                return Ok(());
            }
            if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Err(io::Error::last_os_error());
            }
            if Instant::now() >= deadline {
                break;
            }
        }
    }
    Err(io::Error::other("Recorded login worker did not exit"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lingxi_login_protocol::channel::Channel;
    use std::os::unix::net::UnixStream;
    #[test]
    #[ignore = "private child fixture, invoked only by the process test"]
    fn private_child_entry() {
        if std::env::var("LINGXI_LOGIN_CHILD_FIXTURE").as_deref() != Ok("stuck") {
            return;
        }
        let stream = inherited(3).unwrap();
        let mut bus = Channel::<String, String>::new(stream).unwrap();
        unsafe {
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
        }
        bus.send("ready".into()).unwrap();
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }
    #[test]
    fn a_stuck_private_child_is_killed_reaped_and_loses_its_ipc_capability() {
        let (parent, endpoint) = UnixStream::pair().unwrap();
        let mut bus = Channel::<String, String>::new(parent).unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "process::tests::private_child_entry",
                "--ignored",
            ])
            .env("LINGXI_LOGIN_CHILD_FIXTURE", "stuck");
        let mut child = spawn(command, None, &[(endpoint.as_raw_fd(), 3)]).unwrap();
        drop(endpoint);
        let pid = child.id();
        assert_eq!(bus.wait(2000).unwrap(), vec!["ready".to_owned()]);
        let started = Instant::now();
        terminate(&mut child, Duration::from_millis(50));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        assert!(bus.receive().is_err());
    }
    #[test]
    fn recovery_ignores_reused_identity_and_pins_the_recorded_process() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        let ticks = start_ticks(pid).unwrap();
        terminate_recorded(pid, ticks + 1).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        terminate_recorded(pid, ticks).unwrap();
        child.wait().unwrap();
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }
}
