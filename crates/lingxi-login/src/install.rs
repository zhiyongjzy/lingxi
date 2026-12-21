//! System installation is separate from enabling the boot login service.
use crate::{
    config::{Config, trusted},
    identity::Identity,
};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

const UNIT: &str = include_str!("../../../resources/login/lingxi-login.service");
const USER_PAM: &str = include_str!("../../../resources/login/lingxi-login.pam");
const GREETER_PAM: &str = include_str!("../../../resources/login/lingxi-greeter.pam");
const APPEARANCE: &str = include_str!("../../../resources/login/appearance.toml");
fn command(program: &str, args: &[&str]) -> Result<(), String> {
    if !Command::new(program)
        .args(args)
        .status()
        .map_err(|e| e.to_string())?
        .success()
    {
        return Err(format!("{program} failed"));
    }
    Ok(())
}
fn directory(path: &Path, mode: u32) -> Result<(), String> {
    if !path.exists() {
        fs::create_dir_all(path).map_err(|e| e.to_string())?;
    }
    let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !m.is_dir() || m.uid() != 0 || m.mode() & 0o022 != 0 {
        return Err(format!(
            "{} is not a protected root directory",
            path.display()
        ));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())
}
fn write(path: &Path, bytes: &[u8], mode: u32, replace: bool) -> Result<(), String> {
    if path.exists() {
        trusted(path, mode & 0o111 != 0)?;
        if !replace {
            return Ok(());
        }
    }
    let parent = path.parent().ok_or("Missing installation directory")?;
    let tmp = parent.join(format!(
        ".lingxi-install-{}-{}",
        std::process::id(),
        path.file_name()
            .ok_or("Missing filename")?
            .to_string_lossy()
    ));
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(mode)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    file.set_permissions(fs::Permissions::from_mode(mode))
        .map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
pub fn run(args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut args = args;
    let mut user = None;
    let mut apply = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--user" if user.is_none() => user = Some(args.next().ok_or("--user requires USER")?),
            "--apply" if !apply => apply = true,
            _ => return Err("lingxi-login install --user USER [--apply]".into()),
        }
    }
    let user = user.ok_or("install requires --user USER")?;
    let identity = Identity::lookup(&user)?;
    if identity.uid == 0 {
        return Err("Desktop user must not be root".into());
    }
    let config = Config {
        user,
        ..Default::default()
    };
    config.validate()?;
    let source = std::env::current_exe().map_err(|e| e.to_string())?;
    let compositor = source
        .parent()
        .ok_or("Missing build directory")?
        .join("lingxi");
    let manager_bytes = fs::read(&source).map_err(|e| e.to_string())?;
    let compositor_bytes =
        fs::read(&compositor).map_err(|e| format!("Build the whole workspace first: {e}"))?;
    let config_text = toml::to_string_pretty(&config).map_err(|e| e.to_string())?;
    let files: [(PathBuf, Vec<u8>, u32, bool); 6] = [
        (
            "/usr/local/sbin/lingxi-login".into(),
            manager_bytes,
            0o755,
            true,
        ),
        (config.executable.clone(), compositor_bytes, 0o755, true),
        (
            "/etc/lingxi/login.toml".into(),
            config_text.into_bytes(),
            0o644,
            false,
        ),
        (
            "/etc/pam.d/lingxi-login".into(),
            USER_PAM.as_bytes().to_vec(),
            0o644,
            false,
        ),
        (
            "/etc/pam.d/lingxi-greeter".into(),
            GREETER_PAM.as_bytes().to_vec(),
            0o644,
            false,
        ),
        (
            "/etc/systemd/system/lingxi-login.service".into(),
            UNIT.as_bytes().to_vec(),
            0o644,
            true,
        ),
    ];
    println!(
        "{} system login installation for {} (UID {})",
        if apply { "Applying" } else { "Previewing" },
        identity.name,
        identity.uid
    );
    println!("Dedicated locked account: {}", config.greeter_user);
    for (path, bytes, mode, replace) in &files {
        println!(
            "{} ({} bytes, mode {:o}{})",
            path.display(),
            bytes.len(),
            mode,
            if !replace && path.exists() {
                ", keep existing"
            } else {
                ""
            }
        );
    }
    let appearance = config.appearance_root.join(identity.uid.to_string());
    println!("{} (user writable, greeter readable)", appearance.display());
    println!("The regular user session must already be installed with `lingxi install`.");
    println!("Boot login will remain disabled; test from an independent TTY first.");
    if !apply {
        return Ok(());
    }
    if unsafe { libc::geteuid() } != 0 {
        return Err("System installation requires sudo; preview is available without it".into());
    }
    if Path::new("/run/lingxi-login/manager.lock").exists() {
        let lock = File::options()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open("/run/lingxi-login/manager.lock")
            .map_err(|e| e.to_string())?;
        if unsafe {
            libc::flock(
                std::os::fd::AsRawFd::as_raw_fd(&lock),
                libc::LOCK_EX | libc::LOCK_NB,
            )
        } < 0
        {
            return Err("Stop the login manager before replacing its executables".into());
        }
    }
    if Identity::lookup(&config.greeter_user).is_err() {
        command(
            "useradd",
            &[
                "--system",
                "--user-group",
                "--no-create-home",
                "--home-dir",
                "/var/lib/lingxi-login",
                "--shell",
                "/usr/bin/nologin",
                &config.greeter_user,
            ],
        )?;
    }
    let greeter = Identity::lookup(&config.greeter_user)?;
    if greeter.uid == 0 || greeter.uid == identity.uid {
        return Err("Invalid greeter identity".into());
    }
    if greeter.uid >= 1000 || greeter.home != PathBuf::from("/var/lib/lingxi-login") {
        return Err(
            "The existing greeter name belongs to another account; it has been preserved".into(),
        );
    }
    // This account is for a compositor process, never for password/SSH login.
    command(
        "usermod",
        &[
            "--lock",
            "--shell",
            "/usr/bin/nologin",
            &config.greeter_user,
        ],
    )?;
    for path in [
        "/usr/local/sbin",
        "/usr/local/libexec/lingxi",
        "/etc/lingxi",
        "/var/lib/lingxi-login",
        "/var/lib/lingxi-login/appearance",
    ] {
        directory(Path::new(path), 0o755)?;
    }
    for (path, bytes, mode, replace) in files {
        write(&path, &bytes, mode, replace)?;
    }
    if !appearance.exists() {
        fs::create_dir(&appearance).map_err(|e| e.to_string())?;
    }
    let m = fs::symlink_metadata(&appearance).map_err(|e| e.to_string())?;
    if !m.is_dir() {
        return Err("Appearance storage must be a real directory".into());
    }
    use std::os::unix::ffi::OsStrExt;
    let name =
        std::ffi::CString::new(appearance.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    if unsafe { libc::chown(name.as_ptr(), identity.uid, greeter.gid) } < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    fs::set_permissions(&appearance, fs::Permissions::from_mode(0o2750))
        .map_err(|e| e.to_string())?;
    let appearance_file = appearance.join("appearance.toml");
    if !appearance_file.exists() {
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o640)
            .open(&appearance_file)
            .map_err(|e| e.to_string())?;
        file.write_all(APPEARANCE.as_bytes())
            .map_err(|e| e.to_string())?;
        file.set_permissions(fs::Permissions::from_mode(0o640))
            .map_err(|e| e.to_string())?;
        let path = std::ffi::CString::new(appearance_file.as_os_str().as_bytes()).unwrap();
        if unsafe { libc::chown(path.as_ptr(), identity.uid, greeter.gid) } < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    command("systemctl", &["daemon-reload"])?;
    println!("Installed. Validate: sudo /usr/local/sbin/lingxi-login --check");
    println!("Manual independent TTY test: sudo /usr/local/sbin/lingxi-login");
    println!("After acceptance only: sudo systemctl enable lingxi-login.service");
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boot_login_is_opt_in_and_other_ttys_survive() {
        assert!(UNIT.contains("Conflicts=getty@tty7.service"));
        assert!(!UNIT.contains("getty.target"));
        assert!(UNIT.contains("RuntimeDirectoryPreserve=restart"));
        assert!(USER_PAM.contains("session  include login"));
        assert!(GREETER_PAM.contains("session  required pam_systemd.so"));
        assert!(!GREETER_PAM.contains("nullok"));
    }
}
