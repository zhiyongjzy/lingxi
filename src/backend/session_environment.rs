//! Opt-in native session export. No compositor state or rendering policy here.
use std::{
    ffi::{OsStr, OsString},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) fn export(socket: &OsStr) -> Result<(), String> {
    export_with(
        OsStr::new("dbus-update-activation-environment"),
        socket,
        Duration::from_secs(2),
    )
}

fn export_with(program: &OsStr, socket: &OsStr, timeout: Duration) -> Result<(), String> {
    let mut display = OsString::from("WAYLAND_DISPLAY=");
    display.push(socket);
    let child = Command::new(program)
        .arg("--systemd")
        .arg(display)
        .arg("XDG_CURRENT_DESKTOP=Lingxi")
        .arg("XDG_SESSION_TYPE=wayland")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("Cannot start session environment exporter: {error}"))?;
    wait_for_export(child, timeout)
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
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&output).unwrap(),
            "--systemd\nWAYLAND_DISPLAY=wayland name;$literal\nXDG_CURRENT_DESKTOP=Lingxi\nXDG_SESSION_TYPE=wayland\n"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn failed_helper_is_reported() {
        assert!(
            export_with(
                OsStr::new("/bin/false"),
                OsStr::new("wayland-1"),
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
}
