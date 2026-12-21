//! Cosmetic input has no authority over identities, PAM services or commands.
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::Path,
};

pub const MAX_CONFIG: usize = 16 * 1024;
pub const MAX_IMAGE: usize = 32 * 1024 * 1024;
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Solid,
    Image,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Fill,
    Fit,
    Center,
    Stretch,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Background {
    pub kind: Kind,
    pub color: [f32; 3],
    pub path: Option<String>,
    pub mode: Mode,
    pub dim: f32,
}
impl Default for Background {
    fn default() -> Self {
        Self {
            kind: Kind::Solid,
            color: [0.11, 0.15, 0.21],
            path: None,
            mode: Mode::Fill,
            dim: 0.25,
        }
    }
}
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Avatar {
    pub path: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    pub ui_scale: f32,
    pub background: Background,
    pub avatar: Avatar,
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            ui_scale: 1.,
            background: Background::default(),
            avatar: Avatar::default(),
        }
    }
}
impl Appearance {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MAX_CONFIG {
            return Err("Appearance configuration exceeds 16 KiB".into());
        }
        let value: Self = toml::from_str(text).map_err(|_| "Invalid appearance configuration")?;
        value.validate()?;
        Ok(value)
    }
    pub fn validate(&self) -> Result<(), String> {
        if !self.ui_scale.is_finite() || !(0.75..=2.0).contains(&self.ui_scale) {
            return Err("Appearance ui_scale must be 0.75..2.0".into());
        }
        if self
            .background
            .color
            .iter()
            .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
            || !self.background.dim.is_finite()
            || !(0.0..=0.8).contains(&self.background.dim)
        {
            return Err("Appearance RGB/dim values are out of range".into());
        }
        for path in [&self.background.path, &self.avatar.path]
            .into_iter()
            .flatten()
        {
            if !asset_name(path) {
                return Err("Appearance assets must be simple relative filenames".into());
            }
        }
        if self.background.kind == Kind::Image && self.background.path.is_none() {
            return Err("Image background requires a path".into());
        }
        Ok(())
    }
    pub fn load(directory: &Path) -> Result<Self, String> {
        let bytes =
            read_relative(directory, "appearance.toml", MAX_CONFIG).map_err(|e| e.to_string())?;
        Self::parse(std::str::from_utf8(&bytes).map_err(|_| "Appearance is not UTF-8")?)
    }
}
pub fn asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
/// O_NOFOLLOW/openat prevents cosmetics from following symlinks out of storage.
pub fn read_relative(directory: &Path, name: &str, maximum: usize) -> io::Result<Vec<u8>> {
    if !asset_name(name) {
        return Err(io::Error::other("Invalid asset name"));
    }
    let dir = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(directory)?;
    let name = std::ffi::CString::new(name).map_err(io::Error::other)?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > maximum as u64 {
        return Err(io::Error::other("Invalid asset type or size"));
    }
    let mut data = Vec::new();
    (&mut file)
        .take(maximum as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > maximum {
        return Err(io::Error::other("Asset grew beyond limit"));
    }
    Ok(data)
}
pub fn validate_directory(path: &Path) -> bool {
    path.is_absolute()
        && path
            .as_os_str()
            .as_bytes()
            .iter()
            .all(|b| *b >= 32 && *b != 127)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cosmetic_configuration_cannot_change_authentication_or_escape_storage() {
        for text in [
            "username='root'",
            "[background]\nkind='image'\npath='../x.png'",
            "[avatar]\npath='/home/private/avatar.png'",
            "[background]\ncolor=[nan,0.1,0.2]",
            "[background]\nkind='image'",
        ] {
            assert!(Appearance::parse(text).is_err(), "{text}");
        }
        let value =
            Appearance::parse("[background]\nkind='solid'\npath='unused.jpg'\ncolor=[0.1,0.2,0.3]")
                .unwrap();
        assert_eq!(value.background.kind, Kind::Solid);
    }
    #[test]
    fn asset_reader_rejects_symlinks_and_oversize_files() {
        let dir =
            std::env::temp_dir().join(format!("lingxi-appearance-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ok.png"), b"small").unwrap();
        std::os::unix::fs::symlink("ok.png", dir.join("link.png")).unwrap();
        assert!(read_relative(&dir, "link.png", 20).is_err());
        assert!(read_relative(&dir, "ok.png", 3).is_err());
        assert_eq!(read_relative(&dir, "ok.png", 5).unwrap(), b"small");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
