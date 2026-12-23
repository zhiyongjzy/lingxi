//! Native session environment lease and systemd readiness notification.
use std::os::linux::net::SocketAddrExt;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    os::unix::{
        ffi::OsStrExt,
        net::{SocketAddr, UnixDatagram},
    },
    time::{SystemTime, UNIX_EPOCH},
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
        &crate::session::systemd::Manager::user_sync()?,
        socket,
        control,
        &guard.id,
    )?;
    Ok(guard)
}

fn export_with(
    manager: &crate::session::systemd::Manager,
    socket: &OsStr,
    control: &OsStr,
    id: &str,
) -> Result<(), String> {
    let values = BTreeMap::from([
        (
            "WAYLAND_DISPLAY".into(),
            socket
                .to_str()
                .ok_or("Wayland socket name must be UTF-8")?
                .into(),
        ),
        (
            "LINGXI_SOCKET".into(),
            control
                .to_str()
                .ok_or("Control socket path must be UTF-8")?
                .into(),
        ),
        ("DISPLAY".into(), String::new()),
        ("XDG_CURRENT_DESKTOP".into(), "Lingxi".into()),
        ("XDG_SESSION_TYPE".into(), "wayland".into()),
        (crate::session::OWNER.into(), id.into()),
    ]);
    manager.set_environment_sync(&values)?;
    manager.update_activation_environment_sync(&values)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    #[test]
    fn exports_literal_values_through_the_private_bus() {
        let server = crate::session::test_support::FakeSystemd::isolated();
        let manager =
            futures_lite::future::block_on(crate::session::systemd::Manager::at(server.address()))
                .unwrap();
        export_with(
            &manager,
            OsStr::new("wayland name;$literal"),
            OsStr::new("/run/user/1000/lingxi path;$literal.sock"),
            "test-instance",
        )
        .unwrap();
        let values = manager.environment_sync().unwrap();
        assert_eq!(
            values.get("WAYLAND_DISPLAY").map(String::as_str),
            Some("wayland name;$literal")
        );
        assert_eq!(
            values.get("LINGXI_SOCKET").map(String::as_str),
            Some("/run/user/1000/lingxi path;$literal.sock")
        );
        assert_eq!(
            values.get(crate::session::OWNER).map(String::as_str),
            Some("test-instance")
        );
        assert_eq!(values.len(), 6);
    }
    #[test]
    fn loss_of_the_manager_is_reported_during_export() {
        let server = crate::session::test_support::FakeSystemd::isolated();
        let manager =
            futures_lite::future::block_on(crate::session::systemd::Manager::at(server.address()))
                .unwrap();
        drop(server);
        assert!(
            export_with(
                &manager,
                OsStr::new("wayland-1"),
                OsStr::new("/tmp/control.sock"),
                "test-instance"
            )
            .is_err()
        );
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
