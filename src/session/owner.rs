//! A runtime drop-in pins the login marker to this unit, including before it has
//! a PID. It is removed only when its exact owner matches; user files are kept.
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
pub(super) const ENV: &str = "LINGXI_LOGIN_OWNER";
const NAME: &str = "90-lingxi-login-owner.conf";
pub(super) fn runtime() -> Result<PathBuf, String> {
    let value = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| format!("/run/user/{}", unsafe { libc::geteuid() }).into());
    if !value.is_absolute() {
        return Err("Login runtime path must be absolute".into());
    }
    Ok(value)
}
fn path(runtime: &Path) -> PathBuf {
    runtime.join("systemd/user/lingxi.service.d").join(NAME)
}
fn directory(runtime: &Path, create: bool) -> Result<(), String> {
    for sub in [
        "",
        "systemd",
        "systemd/user",
        "systemd/user/lingxi.service.d",
    ] {
        let dir = runtime.join(sub);
        if create && !dir.exists() {
            fs::create_dir(&dir).map_err(|e| e.to_string())?;
        }
        let m = fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o022 != 0 {
            return Err(
                "Login runtime directories must belong to this UID and not be writable by others"
                    .into(),
            );
        }
    }
    Ok(())
}
fn content(owner: &str) -> String {
    format!("[Service]\nEnvironment={ENV}={owner}\n")
}
pub(super) fn existing(runtime: &Path) -> Result<Option<String>, String> {
    if !path(runtime).exists() {
        return Ok(None);
    }
    directory(runtime, false)?;
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path(runtime))
        .map_err(|e| e.to_string())?;
    let m = file.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.len() > 512 {
        return Err("Invalid runtime login override".into());
    }
    let mut value = String::new();
    file.take(513)
        .read_to_string(&mut value)
        .map_err(|e| e.to_string())?;
    let owner = value
        .strip_prefix(&format!("[Service]\nEnvironment={ENV}="))
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or("Unrecognized runtime login override; it has been preserved")?;
    if owner.len() != 32 || !owner.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid runtime login owner".into());
    }
    Ok(Some(owner.into()))
}
pub(super) fn install(runtime: &Path, owner: &str) -> Result<(), String> {
    if let Some(current) = existing(runtime)? {
        return if current == owner {
            Ok(())
        } else {
            Err("A previous login instance is still being cleaned up".into())
        };
    }
    directory(runtime, true)?;
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path(runtime))
        .map_err(|e| e.to_string())?;
    file.write_all(content(owner).as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())
}
pub(super) fn remove(runtime: &Path, owner: &str) -> Result<bool, String> {
    if existing(runtime)?.as_deref() != Some(owner) {
        return Ok(false);
    }
    fs::remove_file(path(runtime)).map_err(|e| e.to_string())?;
    Ok(true)
}
/// Read the typed systemd property rather than parsing shell-quoted environments.
pub(super) fn unit_owner() -> Result<Option<String>, String> {
    let connection = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    let manager = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
    .map_err(|e| e.to_string())?;
    let path: zbus::zvariant::OwnedObjectPath = manager
        .call("GetUnit", &("lingxi.service",))
        .map_err(|e| e.to_string())?;
    let service = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.systemd1",
        path,
        "org.freedesktop.systemd1.Service",
    )
    .map_err(|e| e.to_string())?;
    let values: Vec<String> = service
        .get_property("Environment")
        .map_err(|e| e.to_string())?;
    Ok(values
        .iter()
        .find_map(|s| s.strip_prefix("LINGXI_LOGIN_OWNER=").map(str::to_owned)))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runtime_override_cannot_replace_or_remove_another_owner() {
        let dir = std::env::temp_dir().join(format!("lingxi-login-owner-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let a = "a".repeat(32);
        let b = "b".repeat(32);
        install(&dir, &a).unwrap();
        assert_eq!(existing(&dir).unwrap(), Some(a.clone()));
        assert!(install(&dir, &b).is_err());
        assert!(!remove(&dir, &b).unwrap());
        assert!(remove(&dir, &a).unwrap());
        assert!(existing(&dir).unwrap().is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
