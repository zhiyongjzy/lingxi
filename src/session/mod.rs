//! Desktop session integration. Window and capture state remain in the compositor.
pub(crate) mod install;
mod login;
mod owner;
mod process;
mod report;
pub(crate) use process::{output, require};

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub(crate) const OWNER: &str = "LINGXI_SESSION_ID";
const PORTAL_UNITS: &[&str] = &[
    "xdg-desktop-portal.service",
    "xdg-desktop-portal-gtk.service",
    "xdg-desktop-portal-wlr.service",
];
const LOGIN_ENVIRONMENT: &[&str] = &["XDG_SESSION_ID", "XDG_SEAT", "XDG_VTNR"];
pub(crate) const HELP: &str = "lingxi session install --config PATH [--portal-backend PATH] [--backend-library-dir PATH] [--apply]
       lingxi session start
       lingxi session check [--config PATH] [--json]
Install previews user service/configuration files; --apply writes them with backups.
Start from a local TTY after ending any existing graphical session.
Cleanup is an internal ExecStopPost entry for the owning systemd invocation.";

#[derive(Debug, PartialEq)]
pub enum Command {
    Help,
    Install(InstallOptions),
    Start,
    Check {
        config: Option<PathBuf>,
        json: bool,
    },
    Cleanup,
    StopOwned {
        owner: String,
        invocation: Option<String>,
    },
}
#[derive(Debug, Default, PartialEq)]
pub struct InstallOptions {
    pub config: PathBuf,
    pub backend: Option<PathBuf>,
    pub library_dir: Option<PathBuf>,
    pub apply: bool,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    pub version: u32,
    pub config: PathBuf,
    pub compositor: PathBuf,
    pub editor: PathBuf,
    pub backend: PathBuf,
    pub library_dir: Option<PathBuf>,
}
pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut args = args.into_iter();
    let action = args.next().ok_or(HELP)?;
    if action == "--help" || action == "-h" {
        return if args.next().is_none() {
            Ok(Command::Help)
        } else {
            Err(HELP.into())
        };
    }
    let mut config = None;
    let mut backend = None;
    let mut library_dir = None;
    let mut apply = false;
    let mut json = false;
    let mut owner = None;
    let mut invocation = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--owner" | "--invocation" if action == "stop-owned" => {
                let value = args.next().ok_or("Ownership option requires a value")?;
                let slot = if arg == "--owner" {
                    &mut owner
                } else {
                    &mut invocation
                };
                if slot.replace(value).is_some() {
                    return Err("Duplicate ownership option".into());
                }
            }
            "--config" | "--portal-backend" | "--backend-library-dir" => {
                let value = args
                    .next()
                    .ok_or_else(|| format!("{arg} requires a path"))?;
                let slot = match arg.as_str() {
                    "--config" => &mut config,
                    "--portal-backend" => &mut backend,
                    _ => &mut library_dir,
                };
                if slot.replace(PathBuf::from(value)).is_some() {
                    return Err(format!("Duplicate option: {arg}"));
                }
            }
            "--apply" if !apply => apply = true,
            "--json" if !json => json = true,
            _ => return Err(format!("Unknown session option: {arg}")),
        }
    }
    match action.as_str() {
        "stop-owned"
            if config.is_none()
                && backend.is_none()
                && library_dir.is_none()
                && !apply
                && !json =>
        {
            Ok(Command::StopOwned {
                owner: owner.ok_or("stop-owned requires --owner")?,
                invocation,
            })
        }
        "install" if !json => Ok(Command::Install(InstallOptions {
            config: config.ok_or("session install requires --config PATH")?,
            backend,
            library_dir,
            apply,
        })),
        "check" if backend.is_none() && library_dir.is_none() && !apply => {
            Ok(Command::Check { config, json })
        }
        "start" | "cleanup"
            if config.is_none()
                && backend.is_none()
                && library_dir.is_none()
                && !apply
                && !json =>
        {
            Ok(if action == "start" {
                Command::Start
            } else {
                Command::Cleanup
            })
        }
        _ => Err(HELP.into()),
    }
}
pub(crate) fn run(command: Command) -> Result<(), String> {
    match command {
        Command::Help => {
            println!("{HELP}");
            Ok(())
        }
        Command::Install(options) => install::run(options),
        Command::Start => start(),
        Command::StopOwned { owner, invocation } => {
            login::stop_owned(&owner, invocation.as_deref())
        }
        Command::Check { config, json } => report::run(config, json),
        Command::Cleanup => {
            if let Ok(id) = std::env::var("INVOCATION_ID") {
                finish_managed_session(&id)?;
            }
            Ok(())
        }
    }
}
pub(crate) fn directory(variable: &str, fallback: &str) -> Result<PathBuf, String> {
    let path = std::env::var_os(variable)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(fallback)))
        .ok_or_else(|| format!("{variable} or HOME is required"))?;
    if !path.is_absolute() {
        return Err(format!("{variable} must be absolute"));
    }
    Ok(path)
}
pub(crate) fn profile_path() -> Result<PathBuf, String> {
    Ok(directory("XDG_CONFIG_HOME", ".config")?.join("lingxi/session.json"))
}
pub(crate) fn read_profile() -> Result<Profile, String> {
    let path = profile_path()?;
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|e| format!("No installed Lingxi session: {e}"))?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.len() > 16_384
    {
        return Err("Invalid session profile ownership, type or size".into());
    }
    let value: Profile = serde_json::from_slice(&std::fs::read(&path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if value.version != 1 {
        return Err("Unsupported session profile version".into());
    }
    for p in [
        &value.config,
        &value.compositor,
        &value.editor,
        &value.backend,
    ] {
        valid_path(p)?;
    }
    if let Some(path) = &value.library_dir {
        valid_path(path)?;
    }
    Ok(value)
}
pub(crate) fn valid_path(path: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    if !path.is_absolute()
        || path
            .as_os_str()
            .as_bytes()
            .iter()
            .any(|b| *b < 32 || *b == 127)
    {
        return Err("Session paths must be absolute and contain no control characters".into());
    }
    Ok(())
}
pub(crate) fn environment(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}
pub(crate) fn owns_environment(values: &BTreeMap<String, String>, id: &str) -> bool {
    !id.is_empty()
        && values.get(OWNER).is_some_and(|v| v == id)
        && values
            .get("XDG_CURRENT_DESKTOP")
            .is_some_and(|v| v == "Lingxi")
}
pub(crate) fn cleanup_environment(id: &str) -> Result<(), String> {
    let values = environment(&require("systemctl", &["--user", "show-environment"])?);
    if !owns_environment(&values, id) {
        return Ok(());
    }
    // D-Bus has no removal API: empty values prevent activation against an old display.
    require(
        "dbus-update-activation-environment",
        &[
            "--systemd",
            "WAYLAND_DISPLAY=",
            "LINGXI_SOCKET=",
            "DISPLAY=",
            "XDG_CURRENT_DESKTOP=",
            "XDG_SESSION_TYPE=",
            "LINGXI_SESSION_ID=",
        ],
    )?;
    require(
        "systemctl",
        &[
            "--user",
            "unset-environment",
            "WAYLAND_DISPLAY",
            "LINGXI_SOCKET",
            "DISPLAY",
            "XDG_CURRENT_DESKTOP",
            "XDG_SESSION_TYPE",
            OWNER,
        ],
    )?;
    Ok(())
}

fn owns_shutdown(
    values: &BTreeMap<String, String>,
    service: &BTreeMap<String, String>,
    id: &str,
) -> bool {
    let cleared = [OWNER, "XDG_CURRENT_DESKTOP"]
        .iter()
        .all(|name| values.get(*name).is_none_or(String::is_empty));
    !id.is_empty()
        && service
            .get("InvocationID")
            .is_some_and(|current| current == id)
        && service
            .get("ActiveState")
            .is_some_and(|state| state == "deactivating")
        && (owns_environment(values, id) || cleared)
}

/// ExecStopPost owns the service lifetime. The compositor's environment lease
/// may already be cleared, but that does not prove its graphical target stopped.
fn finish_managed_session(id: &str) -> Result<(), String> {
    let service = environment(&require(
        "systemctl",
        &[
            "--user",
            "show",
            "lingxi.service",
            "--property=InvocationID,ActiveState",
        ],
    )?);
    let values = environment(&require("systemctl", &["--user", "show-environment"])?);
    if !owns_shutdown(&values, &service, id) {
        return Ok(());
    }
    let cleanup = cleanup_environment(id);
    let values = environment(&require("systemctl", &["--user", "show-environment"])?);
    if owns_shutdown(&values, &service, id) {
        // A queued Portal start can defeat StopWhenUnneeded. Replace that job
        // explicitly, and never wait on a target bound to this stopping service.
        require(
            "systemctl",
            &[
                "--user",
                "--no-block",
                "--job-mode=replace",
                "stop",
                "graphical-session.target",
            ],
        )?;
    }
    cleanup
}
fn start() -> Result<(), String> {
    if ["SSH_CONNECTION", "SSH_TTY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        return Err(
            "Start the native desktop from its local TTY or login manager, not from SSH".into(),
        );
    }
    let profile = read_profile()?;
    let config = crate::config::LingxiConfig::load_path(&profile.config)?;
    if !crate::security::ExecutablePolicy::from_paths(
        &config.capture.trusted_executables,
        "capture.trusted_executables",
    )?
    .includes_path(&profile.backend)
    {
        return Err("The installed Portal backend is not authorized by this configuration; run session install again".into());
    }
    if require(
        "systemctl",
        &[
            "--user",
            "show",
            "lingxi.service",
            "--property=LoadState",
            "--value",
        ],
    )?
    .trim()
        != "loaded"
    {
        return Err(
            "The Lingxi user service is not installed; run session install --apply again".into(),
        );
    }
    if output(
        "systemctl",
        &["--user", "is-active", "--quiet", "graphical-session.target"],
    )?
    .status
    .success()
    {
        return Err("A graphical session is already active; end it before starting Lingxi".into());
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::geteuid() })));
    if active_compositor(&runtime)? {
        return Err("Lingxi is already running; save work and end that session first".into());
    }
    // Only stale portal units outside a graphical session are stopped. No process-name signals.
    for unit in PORTAL_UNITS {
        let active = output("systemctl", &["--user", "is-active", "--quiet", unit])?;
        if active.status.success() {
            require("systemctl", &["--user", "stop", unit])?;
        }
    }
    // Inactive units can be garbage-collected between commands. Only failed units
    // need reset-failed; asking for it on a new unit can report "not loaded".
    if require(
        "systemctl",
        &[
            "--user",
            "show",
            "lingxi.service",
            "--property=ActiveState",
            "--value",
        ],
    )?
    .trim()
        == "failed"
    {
        require("systemctl", &["--user", "reset-failed", "lingxi.service"])?;
    }
    // User services are outside the caller's logind session cgroup. libseat needs
    // its login-session identity to select the same seat/VT. These values belong
    // to the enclosing login, so native display cleanup does not remove them.
    let mut login_environment = vec!["--user", "import-environment"];
    login_environment.extend(
        LOGIN_ENVIRONMENT
            .iter()
            .copied()
            .filter(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty())),
    );
    if login_environment.len() > 2 {
        require("systemctl", &login_environment)?;
    }
    login::start_service()
}
fn active_compositor(runtime: &Path) -> Result<bool, String> {
    if !runtime.exists() {
        return Ok(false);
    }
    for entry in std::fs::read_dir(runtime).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("lingxi-") || !name.ends_with(".sock") {
            continue;
        }
        if let Some(pid) = name
            .strip_prefix("lingxi-")
            .and_then(|s| s.split('-').next())
            .and_then(|s| s.parse::<u32>().ok())
        {
            if std::fs::read_to_string(format!("/proc/{pid}/comm"))
                .is_ok_and(|name| name.trim() == "lingxi")
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_cli_rejects_ambiguous_or_dangerous_combinations() {
        for input in [
            "",
            "start --apply",
            "cleanup --config /tmp/x",
            "install",
            "check --portal-backend /tmp/x",
            "install --config /tmp/x --json",
            "check --config /tmp/x --config /tmp/y",
        ] {
            assert!(
                parse(input.split_whitespace().map(str::to_owned)).is_err(),
                "{input}"
            );
        }
        assert_eq!(
            parse(["check".into(), "--json".into()]).unwrap(),
            Command::Check {
                config: None,
                json: true
            }
        );
    }
    #[test]
    fn cleanup_requires_matching_invocation_and_desktop() {
        let mut values = environment(
            "LINGXI_SESSION_ID=current\nXDG_CURRENT_DESKTOP=Lingxi\nWAYLAND_DISPLAY=wayland-8\n",
        );
        assert!(owns_environment(&values, "current"));
        assert!(!owns_environment(&values, "old"));
        values.insert("XDG_CURRENT_DESKTOP".into(), "GNOME".into());
        assert!(!owns_environment(&values, "current"));
    }
    #[test]
    fn target_shutdown_requires_the_ending_invocation_and_no_other_desktop() {
        let ending = environment("InvocationID=current\nActiveState=deactivating\n");
        let owned = environment("LINGXI_SESSION_ID=current\nXDG_CURRENT_DESKTOP=Lingxi\n");
        assert!(owns_shutdown(&owned, &ending, "current"));
        assert!(owns_shutdown(&BTreeMap::new(), &ending, "current"));
        assert!(owns_shutdown(
            &environment("LINGXI_SESSION_ID=\nXDG_CURRENT_DESKTOP=\n"),
            &ending,
            "current"
        ));
        for other in [
            "LINGXI_SESSION_ID=new\nXDG_CURRENT_DESKTOP=Lingxi\n",
            "XDG_CURRENT_DESKTOP=GNOME\n",
            "LINGXI_SESSION_ID=current\n",
            "XDG_CURRENT_DESKTOP=Lingxi\n",
        ] {
            assert!(!owns_shutdown(&environment(other), &ending, "current"));
        }
        for service in [
            "InvocationID=new\nActiveState=deactivating\n",
            "InvocationID=current\nActiveState=active\n",
            "InvocationID=current\nActiveState=inactive\n",
        ] {
            assert!(!owns_shutdown(&owned, &environment(service), "current"));
        }
        assert!(!owns_shutdown(&owned, &ending, ""));
    }
}
