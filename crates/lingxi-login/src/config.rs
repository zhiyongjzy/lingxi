use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub user: String,
    pub greeter_user: String,
    pub pam_service: String,
    pub greeter_pam_service: String,
    pub seat: String,
    pub vt: u32,
    pub executable: PathBuf,
    pub appearance_root: PathBuf,
    pub keyboard_layout: String,
    pub auth_timeout_seconds: u64,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            user: String::new(),
            greeter_user: "lingxi-greeter".into(),
            pam_service: "lingxi-login".into(),
            greeter_pam_service: "lingxi-greeter".into(),
            seat: "seat0".into(),
            vt: 7,
            executable: "/usr/local/libexec/lingxi/lingxi".into(),
            appearance_root: "/var/lib/lingxi-login/appearance".into(),
            keyboard_layout: "us".into(),
            auth_timeout_seconds: 120,
        }
    }
}
pub fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if !identifier(&self.user)
            || !identifier(&self.greeter_user)
            || self.user == self.greeter_user
            || !identifier(&self.pam_service)
            || !identifier(&self.greeter_pam_service)
        {
            return Err("Invalid login account/PAM service names".into());
        }
        if self.seat != "seat0" || !(2..=63).contains(&self.vt) {
            return Err("This version supports seat0 and a reserved VT 2..63".into());
        }
        if !(10..=600).contains(&self.auth_timeout_seconds) {
            return Err("Authentication timeout must be 10..600 seconds".into());
        }
        if self.keyboard_layout.is_empty()
            || self.keyboard_layout.len() > 128
            || !self
                .keyboard_layout
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b','))
        {
            return Err("Invalid keyboard layout".into());
        }
        if !lingxi_login_protocol::appearance::validate_directory(&self.appearance_root)
            || !lingxi_login_protocol::appearance::validate_directory(&self.executable)
        {
            return Err("Login paths must be absolute".into());
        }
        Ok(())
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        trusted(path, false)?;
        let file = fs::File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|e| e.to_string())?;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err("Login configuration must be a root-owned regular file".into());
        }
        let mut text = String::new();
        file.take(16385)
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
        if text.len() > 16384 {
            return Err("Login configuration exceeds 16 KiB".into());
        }
        let mut config: Self =
            toml::from_str(&text).map_err(|e| format!("Invalid login configuration: {e}"))?;
        config.validate()?;
        trusted(&config.executable, true)?;
        config.executable = fs::canonicalize(&config.executable).map_err(|e| e.to_string())?;
        trusted(&std::env::current_exe().map_err(|e| e.to_string())?, true)?;
        let user = crate::identity::Identity::lookup(&config.user)?;
        let greeter = crate::identity::Identity::lookup(&config.greeter_user)?;
        if user.uid == 0 || greeter.uid == 0 || user.uid == greeter.uid {
            return Err("User and greeter must be distinct non-root identities".into());
        }
        for service in [&config.pam_service, &config.greeter_pam_service] {
            trusted(&PathBuf::from("/etc/pam.d").join(service), false)?;
        }
        Ok(config)
    }
}
/// Every ancestor is protected; a safe file in a writable directory is insufficient.
pub fn trusted(path: &Path, executable: bool) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Trusted paths must be absolute".into());
    }
    for ancestor in path.ancestors() {
        let m = fs::symlink_metadata(ancestor).map_err(|e| e.to_string())?;
        if m.uid() != 0 || (!m.file_type().is_symlink() && m.mode() & 0o022 != 0) {
            return Err("Trusted path has an unprotected ancestor".into());
        }
    }
    let canonical = fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    for ancestor in canonical.ancestors() {
        let m = fs::symlink_metadata(ancestor).map_err(|e| e.to_string())?;
        if m.uid() != 0 || m.mode() & 0o022 != 0 {
            return Err(format!(
                "{} must be root owned and not group/world writable",
                ancestor.display()
            ));
        }
    }
    let m = fs::metadata(&canonical).map_err(|e| e.to_string())?;
    if !m.is_file() || (executable && m.mode() & 0o111 == 0) {
        return Err("Trusted file has wrong type or permissions".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn login_policy_rejects_cosmetic_fields_and_shell_inputs() {
        let mut c = Config {
            user: "jzy".into(),
            ..Default::default()
        };
        assert!(c.validate().is_ok());
        c.user = "root; command".into();
        assert!(c.validate().is_err());
        c.user = "jzy".into();
        c.vt = 1;
        assert!(c.validate().is_err());
        assert!(toml::from_str::<Config>("user='jzy'\navatar='photo.png'").is_err());
    }
}
