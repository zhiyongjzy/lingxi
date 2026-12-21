//! The real installation CLI uses private files and a private service-manager fixture.
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Child, Command, Output},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Fixture {
    root: PathBuf,
    source: PathBuf,
    prefix: PathBuf,
    config: PathBuf,
    backend: PathBuf,
    config_home: PathBuf,
    data_home: PathBuf,
    state_home: PathBuf,
    commands: PathBuf,
    calls: PathBuf,
}

fn write(path: &Path, contents: impl AsRef<[u8]>, mode: u32) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("lingxi-install-cli-{}-{nonce}", std::process::id()));
        let fixture = Self {
            source: root.join("source"),
            prefix: root.join("prefix"),
            config: root.join("personal.toml"),
            backend: root.join("portal/libexec/xdg-desktop-portal-wlr"),
            config_home: root.join("config"),
            data_home: root.join("data"),
            state_home: root.join("state"),
            commands: root.join("commands"),
            calls: root.join("service-calls"),
            root,
        };
        fs::create_dir_all(&fixture.source).unwrap();
        let binary = fixture.source.join("lingxi");
        // Every concurrently executing installation fixture owns its executable
        // inode; it must not share a mutable Cargo artifact with other fixtures.
        fs::copy(env!("CARGO_BIN_EXE_lingxi"), &binary).unwrap();
        write(
            &fixture.source.join("lingxi-screenshot"),
            b"#!/bin/sh\nexit 0\n",
            0o755,
        );
        write(&fixture.config, b"# personal configuration\n[animations]\nenabled=false\n[capture]\ntrusted_executables=[]\n", 0o640);
        write(&fixture.backend, b"#!/bin/sh\nexit 0\n", 0o755);
        write(&fixture.root.join("portal/share/xdg-desktop-portal/portals/wlr.portal"),
            b"[portal]\nDBusName=org.freedesktop.impl.portal.desktop.wlr\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\n", 0o644);
        write(
            &fixture.commands.join("systemctl"),
            br#"#!/bin/sh
printf '%s\n' "$*" >> "$LINGXI_INSTALL_FIXTURE_CALLS"
case "$*" in
  '--user show lingxi.service --property=ActiveState --value')
    printf '%s\n' "${LINGXI_INSTALL_FIXTURE_STATE:-inactive}" ;;
  '--user daemon-reload')
    if [ "${LINGXI_INSTALL_FIXTURE_FAIL_RELOAD:-0}" = 1 ]; then
      printf '%s\n' 'fixture reload failure' >&2
      exit 1
    fi ;;
  *) printf '%s\n' "Unexpected service operation: $*" >&2; exit 12 ;;
esac
"#,
            0o755,
        );
        fixture
    }

    fn command(&self, explicit: bool) -> Command {
        let mut command = Command::new(self.source.join("lingxi"));
        command.arg("install").arg("--prefix").arg(&self.prefix);
        if explicit {
            command
                .arg("--config")
                .arg(&self.config)
                .arg("--portal-backend")
                .arg(&self.backend);
        }
        command
            .env("XDG_CONFIG_HOME", &self.config_home)
            .env("XDG_DATA_HOME", &self.data_home)
            .env("XDG_STATE_HOME", &self.state_home)
            .env("PATH", format!("{}:/usr/bin:/bin", self.commands.display()))
            .env("LINGXI_INSTALL_FIXTURE_CALLS", &self.calls);
        command
    }

    fn old_programs(&self) {
        write(&self.prefix.join("bin/lingxi"), b"old compositor\n", 0o750);
        // Same content, different permissions exercises a mode-only upgrade/rollback.
        write(
            &self.prefix.join("bin/lingxi-screenshot"),
            b"#!/bin/sh\nexit 0\n",
            0o710,
        );
    }

    fn assert_old_programs(&self) {
        assert_eq!(
            fs::read(self.prefix.join("bin/lingxi")).unwrap(),
            b"old compositor\n"
        );
        assert_eq!(
            fs::metadata(self.prefix.join("bin/lingxi")).unwrap().mode() & 0o777,
            0o750
        );
        assert_eq!(
            fs::read(self.prefix.join("bin/lingxi-screenshot")).unwrap(),
            b"#!/bin/sh\nexit 0\n"
        );
        assert_eq!(
            fs::metadata(self.prefix.join("bin/lingxi-screenshot"))
                .unwrap()
                .mode()
                & 0o777,
            0o710
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let blocked = self.config_home.join("systemd/user");
        if blocked.is_dir() {
            let _ = fs::set_permissions(blocked, fs::Permissions::from_mode(0o755));
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn installation_preview_creates_no_files_or_service_jobs() {
    let f = Fixture::new();
    let before = fs::read(&f.config).unwrap();
    let output = f.command(true).arg("--dry-run").output().unwrap();
    success(&output);
    assert!(String::from_utf8_lossy(&output.stdout).contains("Preview only"));
    assert!(!f.prefix.exists());
    assert!(!f.config_home.exists());
    assert!(!f.data_home.exists());
    assert!(!f.state_home.exists());
    assert!(!f.calls.exists());
    assert_eq!(fs::read(&f.config).unwrap(), before);
}

#[test]
fn installation_bundles_programs_and_reuses_configuration_and_backend() {
    let f = Fixture::new();
    f.old_programs();
    let library = f.root.join("portal/lib");
    fs::create_dir_all(&library).unwrap();
    success(
        &f.command(true)
            .arg("--backend-library-dir")
            .arg(&library)
            .output()
            .unwrap(),
    );
    let installed = f.prefix.join("bin/lingxi");
    let editor = f.prefix.join("bin/lingxi-screenshot");
    assert_eq!(
        fs::read(&installed).unwrap(),
        fs::read(f.source.join("lingxi")).unwrap()
    );
    assert_eq!(
        fs::read(&editor).unwrap(),
        fs::read(f.source.join("lingxi-screenshot")).unwrap()
    );
    assert_eq!(fs::metadata(&editor).unwrap().mode() & 0o777, 0o755);
    let profile: serde_json::Value =
        serde_json::from_slice(&fs::read(f.config_home.join("lingxi/session.json")).unwrap())
            .unwrap();
    assert_eq!(profile["compositor"], installed.to_str().unwrap());
    assert_eq!(profile["editor"], editor.to_str().unwrap());
    assert_eq!(profile["config"], f.config.to_str().unwrap());
    assert_eq!(profile["backend"], f.backend.to_str().unwrap());
    assert_eq!(profile["library_dir"], library.to_str().unwrap());
    let unit = fs::read_to_string(f.config_home.join("systemd/user/lingxi.service")).unwrap();
    assert!(unit.contains(installed.to_str().unwrap()));
    assert!(!unit.contains(f.source.to_str().unwrap()));
    assert!(
        fs::read_to_string(f.config_home.join("xdg-desktop-portal-wlr/Lingxi"))
            .unwrap()
            .contains(editor.to_str().unwrap())
    );
    let before = fs::read(&f.config).unwrap();
    let inode = fs::metadata(&installed).unwrap().ino();
    success(&f.command(false).output().unwrap());
    assert_eq!(
        fs::metadata(installed).unwrap().ino(),
        inode,
        "repeat install should not replace unchanged binaries"
    );
    assert_eq!(fs::read(&f.config).unwrap(), before);
    assert_eq!(fs::metadata(&f.config).unwrap().mode() & 0o777, 0o640);
    let again: serde_json::Value =
        serde_json::from_slice(&fs::read(f.config_home.join("lingxi/session.json")).unwrap())
            .unwrap();
    assert_eq!(again, profile);
    assert!(
        fs::read_to_string(&f.calls)
            .unwrap()
            .lines()
            .all(|line| line.ends_with("--value") || line == "--user daemon-reload")
    );
}

#[test]
fn active_session_is_rejected_before_installing_anything() {
    let f = Fixture::new();
    f.old_programs();
    let before = fs::read(&f.config).unwrap();
    let output = f
        .command(true)
        .env("LINGXI_INSTALL_FIXTURE_STATE", "active")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("still active"));
    f.assert_old_programs();
    assert_eq!(fs::read(&f.config).unwrap(), before);
    assert!(!f.config_home.exists());
    assert!(!f.state_home.exists());
}

#[test]
fn reload_failure_restores_binaries_permissions_and_all_session_files() {
    let f = Fixture::new();
    f.old_programs();
    let before = fs::read(&f.config).unwrap();
    let unit = f.config_home.join("systemd/user/lingxi.service");
    write(&unit, b"old unit\n", 0o600);
    let output = f
        .command(true)
        .env("LINGXI_INSTALL_FIXTURE_FAIL_RELOAD", "1")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("rollback: Ok"));
    f.assert_old_programs();
    assert_eq!(fs::read(&f.config).unwrap(), before);
    assert_eq!(fs::metadata(&f.config).unwrap().mode() & 0o777, 0o640);
    assert_eq!(fs::read(&unit).unwrap(), b"old unit\n");
    assert_eq!(fs::metadata(unit).unwrap().mode() & 0o777, 0o600);
    assert!(!f.config_home.join("lingxi/session.json").exists());
    assert!(
        !f.config_home
            .join("systemd/user/xdg-desktop-portal-wlr.service")
            .exists()
    );
    assert!(
        !f.data_home
            .join("dbus-1/services/org.freedesktop.impl.portal.desktop.wlr.service")
            .exists()
    );
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_directly_running_installed_program_is_not_overwritten() {
    let f = Fixture::new();
    let installed = f.prefix.join("bin/lingxi");
    fs::create_dir_all(installed.parent().unwrap()).unwrap();
    fs::copy("/usr/bin/sleep", &installed).unwrap();
    let before = fs::read(&installed).unwrap();
    let process = Running(Command::new(&installed).arg("60").spawn().unwrap());
    let exe = PathBuf::from(format!("/proc/{}/exe", process.0.id()));
    let start = Instant::now();
    while fs::read_link(&exe).ok().as_ref() != Some(&installed)
        && start.elapsed() < Duration::from_secs(1)
    {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(fs::read_link(exe).unwrap(), installed);
    let output = f.command(true).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("still using"));
    assert_eq!(fs::read(installed).unwrap(), before);
    assert!(!f.state_home.exists());
}

#[test]
fn missing_companion_is_reported_without_partial_installation() {
    let f = Fixture::new();
    fs::remove_file(f.source.join("lingxi-screenshot")).unwrap();
    let output = f.command(true).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("build both programs"));
    assert!(!f.prefix.exists());
    assert!(!f.state_home.exists());
}

#[test]
fn symlink_destinations_are_rejected_without_changing_their_targets() {
    let f = Fixture::new();
    let target = f.root.join("personal-file");
    write(&target, b"personal bytes", 0o600);
    fs::create_dir_all(f.prefix.join("bin")).unwrap();
    symlink(&target, f.prefix.join("bin/lingxi")).unwrap();
    let output = f.command(true).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Refusing to overwrite"));
    assert_eq!(fs::read(target).unwrap(), b"personal bytes");
    assert!(
        fs::symlink_metadata(f.prefix.join("bin/lingxi"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(!f.prefix.join("bin/lingxi-screenshot").exists());
}

#[test]
fn file_write_failure_rolls_back_programs_written_before_the_failure() {
    let f = Fixture::new();
    f.old_programs();
    let before = fs::read(&f.config).unwrap();
    let blocked = f.config_home.join("systemd/user");
    fs::create_dir_all(&blocked).unwrap();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o500)).unwrap();
    let output = f.command(true).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("rollback: Ok"));
    f.assert_old_programs();
    assert_eq!(fs::read(&f.config).unwrap(), before);
    assert!(
        !f.calls.exists()
            || !fs::read_to_string(&f.calls)
                .unwrap()
                .contains("daemon-reload")
    );
}
