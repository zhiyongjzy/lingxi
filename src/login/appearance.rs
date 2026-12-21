use lingxi_login_protocol::appearance::{Appearance, Kind, MAX_IMAGE, read_relative};
use std::{
    fs::File,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

pub const HELP: &str = "lingxi login background image /path/to/wallpaper.jpg
lingxi login background solid '#1c2736'
lingxi login avatar set /path/to/avatar.png
lingxi login avatar reset
Optional development storage: --directory PATH
Settings run as the desktop user after system login installation. Images stay outside Git.";
#[derive(Debug)]
pub enum Action {
    Image(PathBuf),
    Solid([f32; 3]),
    Avatar(PathBuf),
    ResetAvatar,
}
#[derive(Debug)]
pub struct Command {
    pub action: Action,
    pub directory: Option<PathBuf>,
}
pub fn color(text: &str) -> Result<[f32; 3], String> {
    let value = text.strip_prefix('#').ok_or("Use a #RRGGBB color")?;
    if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Use a #RRGGBB color".into());
    }
    let mut rgb = [0.; 3];
    for (at, v) in rgb.iter_mut().enumerate() {
        *v = u8::from_str_radix(&value[at * 2..at * 2 + 2], 16).map_err(|_| "Invalid RGB color")?
            as f32
            / 255.;
    }
    Ok(rgb)
}
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut args = args.into_iter();
    let (area, action) = (args.next(), args.next());
    let action = match (area.as_deref(), action.as_deref()) {
        (Some("background"), Some("image")) => Action::Image(args.next().ok_or(HELP)?.into()),
        (Some("background"), Some("solid")) => Action::Solid(color(&args.next().ok_or(HELP)?)?),
        (Some("avatar"), Some("set")) => Action::Avatar(args.next().ok_or(HELP)?.into()),
        (Some("avatar"), Some("reset")) => Action::ResetAvatar,
        _ => return Err(HELP.into()),
    };
    let mut directory = None;
    while let Some(arg) = args.next() {
        if arg != "--directory" || directory.is_some() {
            return Err(HELP.into());
        }
        directory = Some(args.next().ok_or(HELP)?.into());
    }
    Ok(Command { action, directory })
}
fn suffix() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}
fn write_at(directory: &File, name: &str, bytes: &[u8]) -> Result<(), String> {
    let name = std::ffi::CString::new(name).map_err(|e| e.to_string())?;
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o640,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(std::fs::Permissions::from_mode(0o640))
        .map_err(|e| e.to_string())?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())
}
/// Parse/decode only in an ordinary process. Limit both file and decoded image.
pub(crate) fn decode(bytes: Vec<u8>) -> Result<image::RgbaImage, String> {
    if bytes.len() > MAX_IMAGE {
        return Err("Image file exceeds 32 MiB".into());
    }
    let format = image::guess_format(&bytes).map_err(|_| "Unsupported image format")?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return Err("Use a PNG or JPEG image".into());
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|_| "Cannot decode image within limits")?
        .to_rgba8();
    if decoded.is_empty() || decoded.as_raw().len() > 128 * 1024 * 1024 {
        return Err("Decoded image exceeds 128 MiB".into());
    }
    Ok(decoded)
}
pub fn run(command: Command) -> Result<(), String> {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return Err("Change login appearance as your desktop user, without sudo".into());
    }
    let path = command
        .directory
        .unwrap_or_else(|| PathBuf::from("/var/lib/lingxi-login/appearance").join(uid.to_string()));
    let directory = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
        .map_err(|e| {
            format!(
                "{}: {e}; install the system login component first",
                path.display()
            )
        })?;
    if !directory
        .metadata()
        .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o002 == 0)
    {
        return Err("Appearance storage must belong to your UID and not be world writable".into());
    }
    if unsafe { libc::flock(directory.as_raw_fd(), libc::LOCK_EX) } < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let mut appearance = match Appearance::load(&path) {
        Ok(value) => value,
        Err(_) if !path.join("appearance.toml").exists() => Appearance::default(),
        Err(error) => return Err(error),
    };
    let is_avatar = matches!(&command.action, Action::Avatar(_));
    match command.action {
        Action::Solid(color) => {
            appearance.background.kind = Kind::Solid;
            appearance.background.color = color;
            appearance.background.path = None;
        }
        Action::ResetAvatar => appearance.avatar.path = None,
        Action::Image(source) | Action::Avatar(source) => {
            let avatar = is_avatar;
            let file = File::open(&source).map_err(|e| e.to_string())?;
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if !meta.is_file() || meta.len() > MAX_IMAGE as u64 {
                return Err("Invalid image type or file size".into());
            }
            let mut bytes = Vec::new();
            file.take(MAX_IMAGE as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            let mut decoded = decode(bytes)?;
            if avatar {
                decoded = image::imageops::thumbnail(&decoded, 512, 512);
            }
            let mut normalized = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(decoded)
                .write_to(&mut normalized, image::ImageFormat::Png)
                .map_err(|e| e.to_string())?;
            let bytes = normalized.into_inner();
            if bytes.len() > MAX_IMAGE {
                return Err("Normalized image exceeds 32 MiB; choose a smaller image".into());
            }
            let name = format!(
                "{}-{}.png",
                if avatar { "avatar" } else { "background" },
                suffix()
            );
            write_at(&directory, &name, &bytes)?;
            if avatar {
                appearance.avatar.path = Some(name);
            } else {
                appearance.background.kind = Kind::Image;
                appearance.background.path = Some(name);
            }
        }
    }
    appearance.validate()?;
    let text = toml::to_string_pretty(&appearance).map_err(|e| e.to_string())?;
    let temporary = format!("appearance-{}.tmp", suffix());
    write_at(&directory, &temporary, text.as_bytes())?;
    let old = std::ffi::CString::new(temporary).unwrap();
    let new = c"appearance.toml";
    if unsafe {
        libc::renameat(
            directory.as_raw_fd(),
            old.as_ptr(),
            directory.as_raw_fd(),
            new.as_ptr(),
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error().to_string());
    }
    directory.sync_all().map_err(|e| e.to_string())?;
    println!(
        "Login appearance updated: {}",
        path.join("appearance.toml").display()
    );
    Ok(())
}
pub(crate) fn load_asset(directory: &Path, name: &str) -> Result<image::RgbaImage, String> {
    decode(read_relative(directory, name, MAX_IMAGE).map_err(|e| e.to_string())?)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commands_choose_real_solid_mode_and_keep_cosmetics_separate() {
        assert_eq!(
            color("#1c2736").unwrap(),
            [28. / 255., 39. / 255., 54. / 255.]
        );
        for bad in ["red", "#fff", "#00ff0z", "#00ff00; command"] {
            assert!(color(bad).is_err());
        }
        let c = parse(["background", "solid", "#1c2736"].map(str::to_owned)).unwrap();
        assert!(matches!(c.action, Action::Solid(_)));
        assert!(parse(["avatar", "reset", "username", "root"].map(str::to_owned)).is_err());
    }
    #[test]
    fn image_decoder_rejects_unbounded_or_other_formats() {
        assert!(decode(vec![0; 64]).is_err());
        assert!(decode(b"GIF89a".to_vec()).is_err());
    }
    #[test]
    fn ordinary_user_import_creates_assets_and_solid_mode_without_system_files() {
        let directory =
            std::env::temp_dir().join(format!("lingxi-login-import-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let source = directory.join("source.png");
        image::RgbaImage::from_pixel(32, 64, image::Rgba([35, 100, 175, 255]))
            .save(&source)
            .unwrap();
        run(Command {
            action: Action::Image(source.clone()),
            directory: Some(directory.clone()),
        })
        .unwrap();
        let config = Appearance::load(&directory).unwrap();
        assert_eq!(config.background.kind, Kind::Image);
        let asset = config.background.path.unwrap();
        assert_ne!(asset, "source.png");
        assert_eq!(
            load_asset(&directory, &asset).unwrap().dimensions(),
            (32, 64)
        );
        assert_eq!(
            std::fs::metadata(directory.join(asset)).unwrap().mode() & 0o777,
            0o640
        );
        run(Command {
            action: Action::Avatar(source),
            directory: Some(directory.clone()),
        })
        .unwrap();
        assert!(Appearance::load(&directory).unwrap().avatar.path.is_some());
        run(Command {
            action: Action::Solid([0.1, 0.2, 0.3]),
            directory: Some(directory.clone()),
        })
        .unwrap();
        let solid = Appearance::load(&directory).unwrap();
        assert_eq!(solid.background.kind, Kind::Solid);
        assert!(solid.background.path.is_none());
        run(Command {
            action: Action::ResetAvatar,
            directory: Some(directory.clone()),
        })
        .unwrap();
        assert!(Appearance::load(&directory).unwrap().avatar.path.is_none());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
