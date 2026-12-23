//! Read-only diagnostics for the public ScreenCast boundary, not a pixel test.
use super::{PORTAL_UNITS, read_profile, systemd::Manager};
mod login;
use crate::{
    control::ipc::{self, MessageOptions},
    security::ExecutablePolicy,
};
use serde::Serialize;
use std::{
    os::unix::fs::FileTypeExt,
    path::{Path, PathBuf},
};

#[derive(Default, Serialize)]
struct Report {
    installed_session: bool,
    config_path: PathBuf,
    config_valid: bool,
    backend_path: Option<PathBuf>,
    backend_authorized: bool,
    running_config_path: Option<PathBuf>,
    running_config_matches: bool,
    running_backend_authorized: bool,
    exported_desktop: Option<String>,
    exported_display: Option<String>,
    wayland_socket_ready: bool,
    pipewire_socket_ready: bool,
    session_manager_active: bool,
    available_source_types: u32,
    available_cursor_modes: u32,
    ready_for_screen_share: bool,
    native_notifications_enabled: bool,
    native_notifications_ready: bool,
    native_notifications_error: Option<String>,
    desktop_service_ready: bool,
    ready_for_desktop_session: bool,
    login: login::Report,
    units: Vec<Unit>,
    errors: Vec<String>,
}
#[derive(Serialize)]
struct Unit {
    name: String,
    state: String,
}
pub(super) fn run(config: Option<PathBuf>, json: bool) -> Result<(), String> {
    let profile = read_profile().ok();
    let path = match config.or_else(|| profile.as_ref().map(|p| p.config.clone())) {
        Some(path) => std::fs::canonicalize(&path).unwrap_or(path),
        None => super::directory("XDG_CONFIG_HOME", ".config")?.join("lingxi/lingxi.toml"),
    };
    let mut report = Report {
        installed_session: profile.is_some(),
        config_path: path.clone(),
        backend_path: profile.as_ref().map(|p| p.backend.clone()),
        ..Report::default()
    };
    let mut control_socket = std::env::var_os("LINGXI_SOCKET").map(PathBuf::from);
    let manager = Manager::user_sync();
    let mut manager_environment = std::collections::BTreeMap::new();
    match crate::config::LingxiConfig::load_path(&path) {
        Ok(config) => {
            report.config_valid = true;
            report.native_notifications_enabled = config.notifications.enabled;
            if report.backend_path.is_none() {
                report.backend_path = config
                    .capture
                    .trusted_executables
                    .iter()
                    .map(PathBuf::from)
                    .find(|p| p.file_name().is_some_and(|n| n == "xdg-desktop-portal-wlr"));
            }
            if let Some(backend) = &report.backend_path {
                match ExecutablePolicy::from_paths(
                    &config.capture.trusted_executables,
                    "capture.trusted_executables",
                ) {
                    Ok(policy) => report.backend_authorized = policy.includes_path(backend),
                    Err(error) => report.errors.push(error),
                }
            }
            if !report.backend_authorized {
                report.errors.push(
                    "The selected capture backend is not authorized by this configuration".into(),
                );
            }
        }
        Err(error) => report.errors.push(error),
    }
    match manager
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|manager| manager.environment_sync())
    {
        Ok(values) => {
            report.exported_desktop = values.get("XDG_CURRENT_DESKTOP").cloned();
            report.exported_display = values
                .get("WAYLAND_DISPLAY")
                .filter(|v| !v.is_empty())
                .cloned();
            control_socket = values
                .get("LINGXI_SOCKET")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or(control_socket);
            manager_environment = values;
        }
        _ => report
            .errors
            .push("The systemd user manager environment is unavailable".into()),
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::geteuid() })));
    report.wayland_socket_ready = report
        .exported_display
        .as_ref()
        .is_some_and(|display| socket_exists(&runtime.join(display)));
    report.pipewire_socket_ready = socket_exists(&runtime.join("pipewire-0"));
    if let Some(socket) = control_socket {
        match ipc::request(&MessageOptions {
            socket: socket.clone(),
            command: "config".into(),
            json: true,
            capture: None,
        }) {
            Ok(value) => {
                report.running_config_path = value["path"].as_str().map(PathBuf::from);
                report.running_config_matches = report.running_config_path.as_ref() == Some(&path);
                if let Some(paths) = value["capture"]["authorized_executables"].as_array() {
                    let paths = paths
                        .iter()
                        .filter_map(|p| p.as_str().map(str::to_owned))
                        .collect::<Vec<_>>();
                    if let (Some(backend), Ok(policy)) = (
                        &report.backend_path,
                        ExecutablePolicy::from_paths(&paths, "running capture authorization"),
                    ) {
                        report.running_backend_authorized = policy.includes_path(backend);
                    }
                }
                if !report.running_config_matches {
                    report
                        .errors
                        .push("The running compositor is using a different configuration".into());
                }
                if !report.running_backend_authorized {
                    report.errors.push("The running compositor has not authorized this backend; restart Lingxi after session installation".into());
                }
                if report.native_notifications_enabled {
                    match ipc::request(&MessageOptions {
                        socket,
                        command: "notifications".into(),
                        json: true,
                        capture: None,
                    }) {
                        Ok(value) => {
                            report.native_notifications_error =
                                value["last_error"].as_str().map(str::to_owned);
                            if value["service_ready"] == true {
                                match manager.as_ref().map_err(Clone::clone).and_then(|manager| manager.notification_owner_sync()) {
                                    Ok(pid) if Some(pid as u64)==value["compositor_pid"].as_u64()=>report.native_notifications_ready=true,
                                    Ok(_)=>report.native_notifications_error=Some("Notification D-Bus owner differs from the running Lingxi process".into()),
                                    Err(error)=>report.native_notifications_error=Some(error),
                                }
                            }
                        }
                        Err(error) => report.native_notifications_error = Some(error),
                    }
                }
            }
            Err(error) => report.errors.push(format!("Running compositor: {error}")),
        }
    } else {
        report
            .errors
            .push("No exported LINGXI_SOCKET; use the new native session entry".into());
    }
    let mut desktop = None;
    for name in ["lingxi.service"]
        .into_iter()
        .chain(PORTAL_UNITS.iter().copied())
        .chain([
            "pipewire.socket",
            "pipewire.service",
            "wireplumber.service",
            "pipewire-session-manager.service",
            "pipewire-media-session.service",
        ])
    {
        let snapshot = manager
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|manager| manager.unit_sync(name));
        let state = snapshot
            .as_ref()
            .ok()
            .and_then(|state| state.as_ref())
            .map(|state| state.active_state.clone())
            .unwrap_or_else(|| "unavailable".into());
        if name == "lingxi.service" {
            desktop = snapshot.ok().flatten();
        }
        report.units.push(Unit {
            name: name.into(),
            state,
        });
    }
    report.session_manager_active = report.units.iter().any(|unit| {
        [
            "wireplumber.service",
            "pipewire-session-manager.service",
            "pipewire-media-session.service",
        ]
        .contains(&unit.name.as_str())
            && unit.state == "active"
    });
    report.desktop_service_ready = desktop.as_ref().is_some_and(|state| {
        state.active_state == "active"
            && state.main_pid > 0
            && state
                .invocation
                .as_deref()
                .is_some_and(super::systemd::token)
    });
    report.login = login::collect(desktop.as_ref(), &manager_environment, &runtime);
    report.errors.extend(
        report
            .login
            .errors
            .iter()
            .map(|error| format!("Login: {error}")),
    );
    // Disable D-Bus auto-start: a status query must not launch a desktop service.
    report.available_source_types = manager
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|manager| manager.portal_property_sync("AvailableSourceTypes"))
        .unwrap_or_else(|e| {
            report.errors.push(e);
            0
        });
    if report.available_source_types > 0 {
        report.available_cursor_modes = manager
            .as_ref()
            .ok()
            .and_then(|manager| manager.portal_property_sync("AvailableCursorModes").ok())
            .unwrap_or(0);
    }
    report.ready_for_screen_share = report.is_ready();
    report.ready_for_desktop_session = report.installed_session
        && report.config_valid
        && report.running_config_matches
        && report.wayland_socket_ready
        && report.desktop_service_ready
        && report.login.ready
        && (!report.native_notifications_enabled || report.native_notifications_ready);
    if !report.wayland_socket_ready {
        report
            .errors
            .push("The exported Wayland socket is missing".into());
    }
    if !report.pipewire_socket_ready {
        report
            .errors
            .push("PipeWire has not published its core socket".into());
    }
    if !report.session_manager_active {
        report.errors.push("No active PipeWire session manager; install/start WirePlumber or your configured alternative".into());
    }
    if !report.ready_for_screen_share && report.exported_desktop.as_deref() != Some("Lingxi") {
        report
            .errors
            .push("The user-service environment does not belong to a Lingxi session".into());
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        println!("Session installed: {}", report.installed_session);
        if let Some(state) = &report.login.service {
            println!(
                "System login manager: {} / {}",
                state.active_state, state.unit_file_state
            );
        } else {
            println!("System login manager: unavailable");
        }
        println!("Desktop service ready: {}", report.desktop_service_ready);
        println!("Login mode: {}", report.login.mode);
        if let Some(session) = &report.login.session {
            println!(
                "Logind session: {} (uid={}, {}, seat={}, tty{})",
                session.id, session.uid, session.kind, session.seat, session.vt
            );
        }
        println!("Login/session ownership valid: {}", report.login.ready);
        println!(
            "Ready for desktop session: {}",
            report.ready_for_desktop_session
        );
        println!(
            "Configuration: {} ({})",
            path.display(),
            if report.config_valid {
                "valid"
            } else {
                "invalid"
            }
        );
        println!("Capture backend authorized: {}", report.backend_authorized);
        println!(
            "Running compositor authorized: {}",
            report.running_backend_authorized
        );
        println!(
            "Running configuration matches: {}",
            report.running_config_matches
        );
        println!(
            "Wayland / PipeWire sockets: {} / {}",
            report.wayland_socket_ready, report.pipewire_socket_ready
        );
        println!(
            "PipeWire session manager active: {}",
            report.session_manager_active
        );
        println!(
            "ScreenCast sources: {} (1=screen, 2=window)",
            report.available_source_types
        );
        println!(
            "Ready for browser screen sharing: {}",
            report.ready_for_screen_share
        );
        if report.native_notifications_enabled {
            println!(
                "Native notifications ready: {}",
                report.native_notifications_ready
            );
            if let Some(error) = &report.native_notifications_error {
                println!("Notification service: {error}");
            }
        } else {
            println!("Native notifications: disabled");
        }
        for error in &report.errors {
            println!("- {error}");
        }
        println!("Readiness does not replace an actual Firefox/video-stream test.");
    }
    if !report.ready_for_desktop_session {
        return Err("The desktop/login session is not ready; see the checks above".into());
    }
    if !report.ready_for_screen_share {
        return Err("Screen sharing is not ready; see the checks above".into());
    }
    Ok(())
}
fn socket_exists(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.file_type().is_socket())
}
impl Report {
    fn is_ready(&self) -> bool {
        self.config_valid
            && self.backend_authorized
            && self.running_config_matches
            && self.running_backend_authorized
            && self.wayland_socket_ready
            && self.pipewire_socket_ready
            && self.session_manager_active
            && self.exported_desktop.as_deref() == Some("Lingxi")
            && self.available_source_types & 3 != 0
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn readiness_requires_public_portal_sources_and_capture_authorization() {
        let mut report = Report {
            config_valid: true,
            backend_authorized: true,
            running_config_matches: true,
            running_backend_authorized: true,
            wayland_socket_ready: true,
            pipewire_socket_ready: true,
            session_manager_active: true,
            exported_desktop: Some("Lingxi".into()),
            available_source_types: 3,
            ..Report::default()
        };
        assert!(report.is_ready());
        report.running_backend_authorized = false;
        assert!(!report.is_ready());
        report.running_backend_authorized = true;
        report.session_manager_active = false;
        assert!(!report.is_ready());
        report.session_manager_active = true;
        report.available_source_types = 0;
        assert!(!report.is_ready());
    }
    #[test]
    fn static_backend_authorization_uses_executable_identity() {
        let executable = std::env::current_exe().unwrap();
        let policy =
            ExecutablePolicy::from_paths(&[executable.to_string_lossy().into_owned()], "test")
                .unwrap();
        assert!(policy.includes_path(&executable));
        assert!(!policy.includes_path(Path::new("/does/not/exist")));
    }
}
