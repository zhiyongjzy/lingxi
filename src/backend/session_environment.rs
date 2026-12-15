//! Native session environment lease and systemd readiness notification.
use std::os::linux::net::SocketAddrExt;
use std::{
    ffi::{OsStr, OsString},
    os::unix::{
        ffi::OsStrExt,
        net::{SocketAddr, UnixDatagram},
    },
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) struct SessionEnvironment {
    id: String,
}
impl Drop for SessionEnvironment {
    fn drop(&mut self) {
        if let Err(error) = crate::session::cleanup_environment(&self.id) {
            tracing::warn!(%error, "Cannot clear the owning session environment");
        }
    }
}
pub(crate) fn export(socket: &OsStr, control: &OsStr) -> Result<SessionEnvironment, String> {
    let id = if std::env::var("LINGXI_SESSION_MANAGED").as_deref() == Ok("1") {
        std::env::var("INVOCATION_ID")
            .map_err(|_| "Managed session has no systemd invocation ID")?
    } else {
        format!(
            "manual-{}-{:x}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_nanos()
        )
    };
    let guard = SessionEnvironment { id };
    export_with(
        OsStr::new("dbus-update-activation-environment"),
        socket,
        control,
        &guard.id,
        Duration::from_secs(2),
    )?;
    Ok(guard)
}

fn export_with(
    program: &OsStr,
    socket: &OsStr,
    control: &OsStr,
    id: &str,
    timeout: Duration,
) -> Result<(), String> {
    let mut display = OsString::from("WAYLAND_DISPLAY=");
    display.push(socket);
    let mut ipc = OsString::from("LINGXI_SOCKET=");
    ipc.push(control);
    let child = Command::new(program)
        .arg("--systemd")
        .arg(display)
        .arg(ipc)
        .arg("DISPLAY=")
        .arg("XDG_CURRENT_DESKTOP=Lingxi")
        .arg("XDG_SESSION_TYPE=wayland")
        .arg(format!("{}={id}", crate::session::OWNER))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("Cannot start session environment exporter: {error}"))?;
    wait_for_export(child, timeout)
}

pub(crate) fn ready() -> Result<(), String> {
    if let Some(socket) = std::env::var_os("NOTIFY_SOCKET") {
        ready_at(&socket).map_err(|e| format!("Cannot notify systemd readiness: {e}"))?;
    }
    Ok(())
}
fn ready_at(socket: &OsStr) -> std::io::Result<()> {
    let bytes = socket.as_bytes();
    let address = if bytes.first() == Some(&b'@') {
        SocketAddr::from_abstract_name(&bytes[1..])?
    } else {
        SocketAddr::from_pathname(socket)?
    };
    UnixDatagram::unbound()?
        .send_to_addr(b"READY=1\nSTATUS=Lingxi Wayland and IPC ready", &address)?;
    Ok(())
}

fn wait_for_export(mut child: Child, timeout: Duration) -> Result<(), String> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!("Session environment exporter failed: {status}"))
                };
            }
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "Cannot wait for session environment exporter: {error}"
                ));
            }
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Session environment exporter timed out".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::PermissionsExt,
        sync::atomic::{AtomicUsize, Ordering},
    };
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    #[test]
    fn exports_owned_socket_and_only_the_session_values_as_literal_arguments() {
        let dir = std::env::temp_dir().join(format!(
            "lingxi-session-export-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        let program = dir.join("capture");
        let output = dir.join("arguments");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n",
                output.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        export_with(
            program.as_os_str(),
            OsStr::new("wayland name;$literal"),
            OsStr::new("/run/user/1000/lingxi path;$literal.sock"),
            "test-instance",
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&output).unwrap(),
            "--systemd\nWAYLAND_DISPLAY=wayland name;$literal\nLINGXI_SOCKET=/run/user/1000/lingxi path;$literal.sock\nDISPLAY=\nXDG_CURRENT_DESKTOP=Lingxi\nXDG_SESSION_TYPE=wayland\nLINGXI_SESSION_ID=test-instance\n"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn failed_helper_is_reported() {
        assert!(
            export_with(
                OsStr::new("/bin/false"),
                OsStr::new("wayland-1"),
                OsStr::new("/run/user/1000/lingxi-test.sock"),
                "test-instance",
                Duration::from_secs(1)
            )
            .unwrap_err()
            .contains("failed")
        );
    }
    #[test]
    fn timeout_terminates_and_reaps_the_owned_helper() {
        let child = Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let pid = child.id();
        let start = Instant::now();
        assert!(
            wait_for_export(child, Duration::from_millis(30))
                .unwrap_err()
                .contains("timed out")
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }
    #[test]
    fn readiness_is_sent_by_the_compositor_to_an_owned_notification_socket() {
        let path = std::env::temp_dir().join(format!(
            "lingxi-notify-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let socket = UnixDatagram::bind(&path).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        ready_at(path.as_os_str()).unwrap();
        let mut data = [0; 128];
        let count = socket.recv(&mut data).unwrap();
        assert_eq!(
            &data[..count],
            b"READY=1\nSTATUS=Lingxi Wayland and IPC ready"
        );
        std::fs::remove_file(path).unwrap();
    }
}
