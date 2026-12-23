//! Inspect the system login boundary without starting services or reading PAM secrets.
use crate::session::{
    owner,
    systemd::{self, LoginSession, Manager, UnitState},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const CONFIG: &str = "/etc/lingxi/login.toml";
#[derive(Default, Serialize)]
pub(super) struct Report {
    pub mode: String,
    pub config_path: PathBuf,
    pub config_valid: bool,
    pub configured_user: Option<String>,
    pub configured_seat: Option<String>,
    pub configured_vt: Option<u32>,
    pub service: Option<UnitState>,
    pub session: Option<LoginSession>,
    pub runtime_owner_matches: bool,
    pub invocation_matches: bool,
    pub leader_matches: bool,
    pub ready: bool,
    pub errors: Vec<String>,
}
#[derive(Deserialize)]
struct Config {
    user: String,
    greeter_user: String,
    seat: String,
    vt: u32,
    executable: PathBuf,
}
fn config(path: &Path) -> Result<Config, String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file()
        || metadata.uid() != 0
        || metadata.mode() & 0o022 != 0
        || metadata.len() > 16_384
    {
        return Err("System login configuration must be a protected root-owned file".into());
    }
    let config: Config =
        toml::from_str(&fs::read_to_string(path).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    if config.user.is_empty()
        || config.greeter_user.is_empty()
        || config.user == config.greeter_user
        || config.seat != "seat0"
        || !(2..=63).contains(&config.vt)
        || !config.executable.is_absolute()
    {
        return Err("Invalid system login identity, seat or executable".into());
    }
    let executable = fs::symlink_metadata(&config.executable).map_err(|error| error.to_string())?;
    if !executable.is_file()
        || executable.uid() != 0
        || executable.mode() & 0o022 != 0
        || executable.mode() & 0o111 == 0
    {
        return Err("System login frontend is not a protected root-owned executable".into());
    }
    Ok(config)
}
fn leader_matches(leader: u32, manager: u32) -> bool {
    if leader == 0 || manager == 0 {
        return false;
    }
    let process = PathBuf::from(format!("/proc/{leader}"));
    if !fs::metadata(&process).is_ok_and(|metadata| metadata.uid() == 0)
        || !fs::read_to_string(process.join("comm"))
            .is_ok_and(|value| value.trim() == "lingxi-login")
    {
        return false;
    }
    fs::read_to_string(process.join("stat"))
        .ok()
        .and_then(|value| {
            let fields = value
                .get(value.rfind(')')? + 2..)?
                .split_whitespace()
                .collect::<Vec<_>>();
            fields.get(1)?.parse::<u32>().ok()
        })
        == Some(manager)
}
fn identity_matches(session: &LoginSession, configured: Option<&Config>, uid: u32) -> bool {
    session.uid == uid
        && session.class == "user"
        && session.active
        && session.vt > 0
        && !session.seat.is_empty()
        && configured.is_none_or(|config| {
            session.kind == "wayland"
                && session.name == config.user
                && session.seat == config.seat
                && session.vt == config.vt
        })
}

pub(super) fn collect(
    desktop: Option<&UnitState>,
    environment: &BTreeMap<String, String>,
    runtime: &Path,
) -> Report {
    let managed = desktop.and_then(|state| state.owner.as_deref()).is_some();
    let mut report = Report {
        mode: if managed { "login-manager" } else { "manual" }.into(),
        config_path: CONFIG.into(),
        ..Default::default()
    };
    let config = config(Path::new(CONFIG));
    if let Ok(config) = &config {
        report.config_valid = true;
        report.configured_user = Some(config.user.clone());
        report.configured_seat = Some(config.seat.clone());
        report.configured_vt = Some(config.vt);
    } else if managed {
        report.errors.push(config.as_ref().err().unwrap().clone());
    }
    let system = Manager::system_sync();
    if let Ok(system) = &system {
        match system.unit_sync("lingxi-login.service") {
            Ok(state) => report.service = state,
            Err(error) if managed => report.errors.push(error),
            _ => {}
        }
        if let Some(id) = environment
            .get("XDG_SESSION_ID")
            .filter(|value| !value.is_empty())
        {
            match system.login_session_sync(id) {
                Ok(session) => report.session = Some(session),
                Err(error) => report.errors.push(error),
            }
        }
    } else if managed {
        report.errors.push(system.as_ref().err().unwrap().clone());
    }
    report.invocation_matches = desktop.is_some_and(|state| {
        state.invocation.as_deref().is_some_and(systemd::token)
            && environment.get(crate::session::OWNER).map(String::as_str)
                == state.invocation.as_deref()
    });
    let uid = unsafe { libc::geteuid() };
    let identity = report.session.as_ref().is_some_and(|session| {
        identity_matches(
            session,
            if managed { config.as_ref().ok() } else { None },
            uid,
        )
    });
    if managed {
        report.runtime_owner_matches = match owner::existing(runtime) {
            Ok(owner) => owner.as_deref() == desktop.and_then(|state| state.owner.as_deref()),
            Err(error) => {
                report.errors.push(error);
                false
            }
        };
        let service_active = report
            .service
            .as_ref()
            .is_some_and(|state| state.active_state == "active" && state.main_pid > 0);
        report.leader_matches = report
            .session
            .as_ref()
            .zip(report.service.as_ref())
            .is_some_and(|(session, service)| leader_matches(session.leader, service.main_pid));
        report.ready = report.config_valid
            && service_active
            && identity
            && report.runtime_owner_matches
            && report.invocation_matches
            && report.leader_matches;
        if !service_active {
            report
                .errors
                .push("System login manager is not running".into());
        }
        if !identity {
            report.errors.push(
                "Logind user/seat/VT does not match the installed login configuration".into(),
            );
        }
        if !report.runtime_owner_matches {
            report
                .errors
                .push("User-service owner differs from the runtime login marker".into());
        }
        if !report.leader_matches {
            report
                .errors
                .push("Logind session leader is not the running manager's PAM worker".into());
        }
    } else {
        report.ready = identity && report.invocation_matches;
    }
    if !report.invocation_matches {
        report
            .errors
            .push("Exported desktop invocation differs from the user service".into());
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn managed_identity_requires_the_real_user_wayland_seat_and_vt() {
        let config = Config {
            user: "person".into(),
            greeter_user: "greeter".into(),
            seat: "seat0".into(),
            vt: 7,
            executable: "/usr/bin/lingxi".into(),
        };
        let mut session = LoginSession {
            id: "3".into(),
            uid: 1000,
            name: "person".into(),
            seat: "seat0".into(),
            vt: 7,
            kind: "wayland".into(),
            class: "user".into(),
            active: true,
            leader: 42,
        };
        assert!(identity_matches(&session, Some(&config), 1000));
        assert!(!identity_matches(&session, Some(&config), 1001));
        session.kind = "tty".into();
        assert!(!identity_matches(&session, Some(&config), 1000));
        assert!(identity_matches(&session, None, 1000));
        session.active = false;
        assert!(!identity_matches(&session, None, 1000));
    }
    #[test]
    fn protected_config_check_rejects_user_owned_and_symlink_files() {
        let directory =
            std::env::temp_dir().join(format!("lingxi-login-report-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("login.toml");
        fs::write(&path, "user='person'").unwrap();
        assert!(config(&path).is_err());
        let link = directory.join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(config(&link).is_err());
        fs::remove_dir_all(directory).unwrap();
    }
}
