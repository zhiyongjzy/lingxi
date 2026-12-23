//! Shared file transaction for executable deployment and managed-session assets.
use super::{InstallOptions, Profile, directory, valid_path};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

struct File {
    path: PathBuf,
    contents: Vec<u8>,
    before: Option<Vec<u8>>,
    before_mode: u32,
    mode: u32,
}
pub(crate) struct Plan {
    files: Vec<File>,
    state_home: PathBuf,
}
pub(crate) struct Binaries {
    pub compositor: Vec<u8>,
    pub editor: Vec<u8>,
}
pub(super) fn run(options: InstallOptions) -> Result<(), String> {
    if unsafe { libc::geteuid() } == 0 {
        return Err("Install the session as your desktop user, without sudo".into());
    }
    let compositor = std::env::current_exe().map_err(|e| e.to_string())?;
    let editor = compositor
        .parent()
        .ok_or("No compositor binary directory")?
        .join("lingxi-screenshot");
    executable(&compositor)?;
    executable(&editor)?;
    let backend = resolve_backend(options.backend)?;
    let config = fs::canonicalize(options.config).map_err(|e| e.to_string())?;
    let profile = Profile {
        version: 1,
        config,
        compositor,
        editor,
        backend,
        library_dir: options
            .library_dir
            .map(fs::canonicalize)
            .transpose()
            .map_err(|e| e.to_string())?,
    };
    let plan = Plan::prepare(&profile, None)?;
    println!(
        "{} user-session installation",
        if options.apply {
            "Applying"
        } else {
            "Previewing"
        }
    );
    plan.describe(true);
    println!(
        "Capture authorization will include {}",
        profile.backend.display()
    );
    if !options.apply {
        println!("Preview only. Add --apply to write files with backups and reload user units.");
        return Ok(());
    }
    let backup = plan.apply_and_reload()?;
    println!("Installed. Backups: {}", backup.display());
    println!("Save work and end the old compositor. From a local TTY: lingxi session start");
    println!("In the new session: lingxi session check");
    Ok(())
}
pub(crate) fn resolve_backend(backend: Option<PathBuf>) -> Result<PathBuf, String> {
    let backend = backend.or_else(|| ["/usr/lib/xdg-desktop-portal-wlr", "/usr/libexec/xdg-desktop-portal-wlr", "/usr/bin/xdg-desktop-portal-wlr"]
        .into_iter().map(PathBuf::from).find(|p| p.is_file()))
        .ok_or("Install a compatible xdg-desktop-portal-wlr backend first, or provide --portal-backend PATH")?;
    let backend = fs::canonicalize(backend).map_err(|e| e.to_string())?;
    executable(&backend)?;
    Ok(backend)
}
fn executable(path: &Path) -> Result<(), String> {
    valid_path(path)?;
    let metadata = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
        return Err(format!("{} is not executable", path.display()));
    }
    Ok(())
}
fn text_path(path: &Path) -> Result<&str, String> {
    valid_path(path)?;
    path.to_str()
        .ok_or_else(|| "Session paths must be UTF-8".into())
}
/// systemd performs specifier and environment expansion even inside quoted ExecStart arguments.
fn unit_arg(path: &Path) -> Result<String, String> {
    Ok(format!(
        "\"{}\"",
        text_path(path)?
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
    ))
}
fn shell_arg(path: &Path) -> Result<String, String> {
    Ok(format!("'{}'", text_path(path)?.replace('\'', "'\\''")))
}
fn definition(backend: &Path) -> Result<Vec<u8>, String> {
    let prefix = backend
        .parent()
        .and_then(Path::parent)
        .ok_or("Invalid backend location")?;
    let path = prefix.join("share/xdg-desktop-portal/portals/wlr.portal");
    let data = fs::read(&path)
        .map_err(|e| format!("Backend portal definition {}: {e}", path.display()))?;
    let text = std::str::from_utf8(&data).map_err(|e| e.to_string())?;
    if data.len() > 16_384
        || !text.contains("DBusName=org.freedesktop.impl.portal.desktop.wlr")
        || !text.contains("org.freedesktop.impl.portal.ScreenCast")
    {
        return Err("Backend does not provide the expected ScreenCast portal definition".into());
    }
    Ok(data)
}
fn authorized_config(text: &str, backend: &Path) -> Result<String, String> {
    let mut original: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
    let root = original
        .as_table_mut()
        .ok_or("Configuration must be a TOML table")?;
    let capture = root
        .entry("capture")
        .or_insert_with(|| toml::Value::Table(Default::default()))
        .as_table_mut()
        .ok_or("capture must be a table")?;
    let paths = capture
        .entry("trusted_executables")
        .or_insert_with(|| toml::Value::Array(vec![]))
        .as_array_mut()
        .ok_or("capture.trusted_executables must be an array")?;
    let backend = text_path(backend)?.to_owned();
    if !paths.iter().any(|p| p.as_str() == Some(&backend)) {
        paths.push(toml::Value::String(backend));
    }
    let body = format!(
        "[capture]\n{}\n",
        toml::to_string(capture).map_err(|e| e.to_string())?
    );
    let mut start = None;
    let mut end = text.len();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let code = line.split('#').next().unwrap_or_default().trim();
        if start.is_none() && code == "[capture]" {
            start = Some(offset);
        } else if start.is_some() && code.starts_with('[') {
            end = offset;
            break;
        }
        offset += line.len();
    }
    let candidate = if let Some(start) = start {
        format!("{}{}{}", &text[..start], body, &text[end..])
    } else {
        format!("{text}\n{body}")
    };
    let parsed: toml::Value = toml::from_str(&candidate).map_err(|_| {
        "Use an explicit [capture] section before installing the session".to_owned()
    })?;
    if parsed != original {
        return Err("Capture installation would change unrelated configuration".into());
    }
    crate::config::LingxiConfig::parse(&candidate)?;
    Ok(candidate)
}
impl Plan {
    pub(crate) fn prepare(profile: &Profile, binaries: Option<Binaries>) -> Result<Self, String> {
        let config = directory("XDG_CONFIG_HOME", ".config")?;
        let data = directory("XDG_DATA_HOME", ".local/share")?;
        let state = directory("XDG_STATE_HOME", ".local/state")?;
        if binaries.is_some() {
            Self::build_with_binaries(profile, &config, &data, &state, binaries)
        } else {
            Self::build(profile, &config, &data, &state)
        }
    }
    fn build(
        profile: &Profile,
        config_home: &Path,
        data_home: &Path,
        state_home: &Path,
    ) -> Result<Self, String> {
        Self::build_with_binaries(profile, config_home, data_home, state_home, None)
    }
    fn build_with_binaries(
        profile: &Profile,
        config_home: &Path,
        data_home: &Path,
        state_home: &Path,
        binaries: Option<Binaries>,
    ) -> Result<Self, String> {
        for p in [config_home, data_home, state_home] {
            valid_path(p)?;
        }
        if binaries.is_some() {
            valid_path(&profile.compositor)?;
            valid_path(&profile.editor)?;
        } else {
            executable(&profile.compositor)?;
            executable(&profile.editor)?;
        }
        executable(&profile.backend)?;
        if fs::metadata(&profile.config)
            .map_err(|e| e.to_string())?
            .len()
            > 65_536
        {
            return Err("Session configuration exceeds 64 KiB".into());
        }
        let source = fs::read_to_string(&profile.config).map_err(|e| e.to_string())?;
        let config = authorized_config(&source, &profile.backend)?;
        let compositor = unit_arg(&profile.compositor)?;
        let config_arg = unit_arg(&profile.config)?;
        let unit = include_str!("../../resources/session/lingxi.service.in")
            .replace("@COMPOSITOR@", &compositor)
            .replace("@CONFIG@", &config_arg);
        let library = if let Some(directory) = &profile.library_dir {
            let value = text_path(directory)?;
            if !directory.is_dir() || value.contains(':') {
                return Err("Backend library directory must exist and contain no colon".into());
            }
            format!(
                "Environment=\"LD_LIBRARY_PATH={}\"",
                value
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('%', "%%")
            )
        } else {
            String::new()
        };
        let backend_unit =
            include_str!("../../resources/session/xdg-desktop-portal-wlr.service.in")
                .replace("@BACKEND@", &unit_arg(&profile.backend)?)
                .replace("@LIBRARY_ENV@", &library);
        let dbus = format!(
            "[D-BUS Service]\nName=org.freedesktop.impl.portal.desktop.wlr\nExec={}\nSystemdService=xdg-desktop-portal-wlr.service\n",
            shell_arg(&profile.backend)?
        );
        let chooser = format!(
            "[screencast]\nchooser_type=dmenu\nchooser_cmd={} --choose-source\nmax_fps=60\n",
            shell_arg(&profile.editor)?
        );
        let mut plan = Self {
            files: vec![],
            state_home: state_home.into(),
        };
        if let Some(binaries) = binaries {
            plan.add_program(profile.compositor.clone(), binaries.compositor)?;
            plan.add_program(profile.editor.clone(), binaries.editor)?;
        }
        plan.add(profile.config.clone(), config.into_bytes(), 0o600)?;
        plan.add(
            config_home.join("systemd/user/lingxi.service"),
            unit.into_bytes(),
            0o644,
        )?;
        plan.add(
            config_home.join("systemd/user/xdg-desktop-portal-wlr.service"),
            backend_unit.into_bytes(),
            0o644,
        )?;
        plan.add(
            config_home.join("xdg-desktop-portal/lingxi-portals.conf"),
            include_bytes!("../../resources/session/lingxi-portals.conf").to_vec(),
            0o644,
        )?;
        // xdpw uses the case-preserved XDG_CURRENT_DESKTOP for its own filename.
        plan.add(
            config_home.join("xdg-desktop-portal-wlr/Lingxi"),
            chooser.into_bytes(),
            0o644,
        )?;
        plan.add(
            data_home.join("dbus-1/services/org.freedesktop.impl.portal.desktop.wlr.service"),
            dbus.into_bytes(),
            0o644,
        )?;
        plan.add(
            data_home.join("xdg-desktop-portal/portals/wlr.portal"),
            definition(&profile.backend)?,
            0o644,
        )?;
        plan.add(
            config_home.join("lingxi/session.json"),
            serde_json::to_vec_pretty(profile).map_err(|e| e.to_string())?,
            0o600,
        )?;
        Ok(plan)
    }
    fn add(&mut self, path: PathBuf, contents: Vec<u8>, default_mode: u32) -> Result<(), String> {
        valid_path(&path)?;
        let (before, mode) = match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if !metadata.is_file() || metadata.uid() != unsafe { libc::geteuid() } {
                    return Err(format!(
                        "Refusing to overwrite non-owned/non-regular file {}",
                        path.display()
                    ));
                }
                (
                    Some(fs::read(&path).map_err(|e| e.to_string())?),
                    metadata.mode() & 0o777,
                )
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, default_mode),
            Err(e) => return Err(e.to_string()),
        };
        self.files.push(File {
            path,
            contents,
            before,
            before_mode: mode,
            mode,
        });
        Ok(())
    }
    fn add_program(&mut self, path: PathBuf, contents: Vec<u8>) -> Result<(), String> {
        self.add(path, contents, 0o755)?;
        self.files.last_mut().unwrap().mode = 0o755;
        Ok(())
    }
    pub(crate) fn describe(&self, service_contents: bool) {
        for file in &self.files {
            println!(
                "{} {}",
                if file.unchanged() {
                    "Unchanged"
                } else {
                    "Write"
                },
                file.path.display()
            );
            if service_contents && file.path.extension().is_some_and(|ext| ext == "service") {
                println!("{}", String::from_utf8_lossy(&file.contents));
            }
        }
    }
    pub(crate) fn apply_and_reload(&self) -> Result<PathBuf, String> {
        let backup = self.apply()?;
        if let Err(error) =
            super::systemd::Manager::user_sync().and_then(|manager| manager.reload_sync())
        {
            let restored = self.restore();
            let _ = super::systemd::Manager::user_sync().and_then(|manager| manager.reload_sync());
            return Err(format!(
                "User unit reload failed: {error}; rollback: {restored:?}; backups: {}",
                backup.display()
            ));
        }
        Ok(backup)
    }
    fn apply(&self) -> Result<PathBuf, String> {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let backup = self
            .state_home
            .join(format!("lingxi/session-install/{unique}"));
        fs::create_dir_all(&backup).map_err(|e| e.to_string())?;
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        for (index, file) in self.files.iter().enumerate() {
            if !file.matches(file.before.as_deref(), file.before_mode)? {
                return Err(format!("{} changed after preview", file.path.display()));
            }
            if let Some(before) = &file.before {
                atomic(&backup.join(index.to_string()), before, 0o600)?;
            }
        }
        let records=self.files.iter().enumerate().map(|(index,f)|serde_json::json!({"path":f.path,"backup":f.before.as_ref().map(|_|index.to_string()),"mode":f.before_mode,"installed_mode":f.mode})).collect::<Vec<_>>();
        atomic(
            &backup.join("manifest.json"),
            &serde_json::to_vec_pretty(&records).map_err(|e| e.to_string())?,
            0o600,
        )?;
        let mut written = Vec::new();
        for (index, file) in self.files.iter().enumerate() {
            if file.unchanged() {
                continue;
            }
            if !file
                .matches(file.before.as_deref(), file.before_mode)
                .unwrap_or(false)
            {
                let restored = self.restore_indices(&written);
                return Err(format!(
                    "{} changed during installation; rollback: {restored:?}; backups: {}",
                    file.path.display(),
                    backup.display()
                ));
            }
            if let Err(error) = atomic(&file.path, &file.contents, file.mode) {
                let restored = self.restore_indices(&written);
                return Err(format!(
                    "{error}; rollback: {restored:?}; backups: {}",
                    backup.display()
                ));
            }
            written.push(index);
        }
        Ok(backup)
    }
    fn restore(&self) -> Result<(), String> {
        self.restore_indices(&(0..self.files.len()).collect::<Vec<_>>())
    }
    fn restore_indices(&self, indices: &[usize]) -> Result<(), String> {
        for &index in indices.iter().rev() {
            let file = &self.files[index];
            if file.matches(file.before.as_deref(), file.before_mode)? {
                continue;
            }
            if !file.matches(Some(&file.contents), file.mode)? {
                return Err(format!(
                    "{} changed after installation; refusing to overwrite it during rollback",
                    file.path.display()
                ));
            }
            if let Some(before) = &file.before {
                atomic(&file.path, before, file.before_mode)?;
            } else if let Err(e) = fs::remove_file(&file.path) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(e.to_string());
                }
            }
        }
        Ok(())
    }
}
impl File {
    fn unchanged(&self) -> bool {
        self.before.as_ref() == Some(&self.contents) && self.before_mode == self.mode
    }

    fn matches(&self, contents: Option<&[u8]>, mode: u32) -> Result<bool, String> {
        match fs::symlink_metadata(&self.path) {
            Ok(metadata) => {
                if !metadata.is_file() || metadata.uid() != unsafe { libc::geteuid() } {
                    return Err(format!(
                        "{} is no longer an owned regular file",
                        self.path.display()
                    ));
                }
                Ok(contents.is_some_and(|expected| {
                    metadata.mode() & 0o777 == mode
                        && fs::read(&self.path).is_ok_and(|actual| actual.as_slice() == expected)
                }))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(contents.is_none()),
            Err(error) => Err(error.to_string()),
        }
    }
}
fn atomic(path: &Path, data: &[u8], mode: u32) -> Result<(), String> {
    let parent = path.parent().ok_or("No parent directory")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let temp = parent.join(format!(".lingxi-install-{}-{unique}", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        file.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|e| e.to_string())?;
        file.write_all(data).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&temp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authorization_preserves_other_configuration_and_is_idempotent() {
        let backend = std::env::current_exe().unwrap();
        let original = "# Keep user comments\n[general]\ngaps_inner=9\n[capture]\neditor=['custom-editor','--flag']\ntrusted_executables=[]\n[lock]\nauth_timeout_ms=1000\n";
        let first = authorized_config(original, &backend).unwrap();
        assert!(first.starts_with("# Keep user comments\n[general]\ngaps_inner=9\n"));
        assert!(first.ends_with("[lock]\nauth_timeout_ms=1000\n"));
        assert_eq!(authorized_config(&first, &backend).unwrap(), first);
        let parsed = crate::config::LingxiConfig::parse(&first).unwrap();
        assert_eq!(parsed.capture.editor, vec!["custom-editor", "--flag"]);
        assert_eq!(parsed.capture.trusted_executables.len(), 1);
    }
    #[test]
    fn launch_paths_escape_systemd_expansion_and_shell_metacharacters() {
        let path = Path::new("/tmp/space '$%file");
        assert_eq!(unit_arg(path).unwrap(), "\"/tmp/space '$$%%file\"");
        assert_eq!(shell_arg(path).unwrap(), "'/tmp/space '\\''$%file'");
        assert!(unit_arg(Path::new("/tmp/new\nline")).is_err());
    }
    #[test]
    fn user_assets_are_desktop_specific_and_rollback_preserves_previous_files() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lingxi-session-assets-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("prefix/libexec")).unwrap();
        let backend = root.join("prefix/libexec/xdg-desktop-portal-wlr");
        fs::write(&backend, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&backend, fs::Permissions::from_mode(0o700)).unwrap();
        let definition_path = root.join("prefix/share/xdg-desktop-portal/portals/wlr.portal");
        fs::create_dir_all(definition_path.parent().unwrap()).unwrap();
        fs::write(definition_path,"[portal]\nDBusName=org.freedesktop.impl.portal.desktop.wlr\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\n").unwrap();
        let config = root.join("lingxi.toml");
        fs::write(&config, "[animations]\nenabled=false\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let profile = Profile {
            version: 1,
            config: config.clone(),
            compositor: exe.clone(),
            editor: exe,
            backend,
            library_dir: None,
        };
        let config_home = root.join("config");
        let data_home = root.join("data");
        let plan = Plan::build(&profile, &config_home, &data_home, &root.join("state")).unwrap();
        assert!(
            !plan
                .files
                .iter()
                .any(|f| f.path == config_home.join("xdg-desktop-portal/portals.conf"))
        );
        let unit = String::from_utf8(
            plan.files
                .iter()
                .find(|f| f.path.ends_with("lingxi.service"))
                .unwrap()
                .contents
                .clone(),
        )
        .unwrap();
        assert!(
            unit.contains("Type=notify")
                && unit.contains("BindsTo=graphical-session.target")
                && !unit.contains("Restart=")
        );
        let backup = plan.apply().unwrap();
        assert!(backup.join("manifest.json").is_file());
        assert!(config_home.join("xdg-desktop-portal-wlr/Lingxi").is_file());
        plan.restore().unwrap();
        assert_eq!(
            fs::read_to_string(config).unwrap(),
            "[animations]\nenabled=false\n"
        );
        assert!(!config_home.join("systemd/user/lingxi.service").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
