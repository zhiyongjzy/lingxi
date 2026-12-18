//! Static notification images are decoded on the D-Bus worker, never a frame.
use super::Icon;
use std::{
    collections::HashMap,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
use zbus::zvariant::OwnedValue;

const MAX_FILE: usize = 4 * 1024 * 1024;

pub(super) struct Input {
    app_icon: String,
    desktop_entry: Option<String>,
    hints: HashMap<String, OwnedValue>,
}
impl Input {
    pub fn new(
        app_icon: &str,
        desktop_entry: Option<String>,
        hints: HashMap<String, OwnedValue>,
    ) -> Self {
        let hints=hints.into_iter().filter(|(name,value)|match name.as_str() {
            "image-path"|"image_path"=><&str>::try_from(value).is_ok_and(|s|s.len()<=4096),
            "image-data"|"image_data"|"icon_data"=>{
                let structure=<&zbus::zvariant::Structure<'_>>::try_from(value);
                structure.is_ok_and(|s|s.fields().len()==7 && matches!(&s.fields()[6],zbus::zvariant::Value::Array(a) if a.len()<=MAX_FILE))
            },
            _=>false,
        }).collect();
        Self {
            app_icon: super::bounded_text(app_icon, 4096),
            desktop_entry,
            hints,
        }
    }
    pub fn load(self) -> Option<Arc<Icon>> {
        load(&self.app_icon, self.desktop_entry.as_deref(), &self.hints)
    }
}

pub(super) fn load(
    app_icon: &str,
    desktop_entry: Option<&str>,
    hints: &HashMap<String, OwnedValue>,
) -> Option<Arc<Icon>> {
    for name in ["image-data", "image_data"] {
        if let Some(icon) = hints.get(name).and_then(raw_hint) {
            return Some(Arc::new(icon));
        }
    }
    for name in ["image-path", "image_path"] {
        if let Some(path) = hints
            .get(name)
            .and_then(|value| <&str>::try_from(value).ok())
        {
            if let Some(icon) = load_named(path) {
                return Some(Arc::new(icon));
            }
        }
    }
    if let Some(icon) = load_named(app_icon) {
        return Some(Arc::new(icon));
    }
    if let Some(icon) = hints.get("icon_data").and_then(raw_hint) {
        return Some(Arc::new(icon));
    }
    let name = desktop_entry.filter(|name| safe_name(name))?;
    for root in ["/usr/share/applications", "/usr/local/share/applications"] {
        let path = Path::new(root).join(format!("{}.desktop", name.trim_end_matches(".desktop")));
        let Some(bytes) = read_bounded(&path, 32 * 1024) else {
            continue;
        };
        let Ok(contents) = std::str::from_utf8(&bytes) else {
            continue;
        };
        for line in contents.lines() {
            if let Some(value) = line.strip_prefix("Icon=") {
                if let Some(icon) = load_named(value) {
                    return Some(Arc::new(icon));
                }
            }
        }
    }
    None
}

fn raw_hint(value: &OwnedValue) -> Option<Icon> {
    let structure: &zbus::zvariant::Structure<'_> = value.try_into().ok()?;
    let fields = structure.fields();
    if fields.len() != 7 {
        return None;
    }
    let zbus::zvariant::Value::Array(array) = &fields[6] else {
        return None;
    };
    if array.len() > MAX_FILE {
        return None;
    }
    let bytes: Vec<u8> = fields[6].try_clone().ok()?.try_into().ok()?;
    raw_image(
        i32::try_from(&fields[0]).ok()?,
        i32::try_from(&fields[1]).ok()?,
        i32::try_from(&fields[2]).ok()?,
        bool::try_from(&fields[3]).ok()?,
        i32::try_from(&fields[4]).ok()?,
        i32::try_from(&fields[5]).ok()?,
        &bytes,
    )
}

fn raw_image(
    width: i32,
    height: i32,
    stride: i32,
    alpha: bool,
    bits: i32,
    channels: i32,
    bytes: &[u8],
) -> Option<Icon> {
    if !(1..=512).contains(&width)
        || !(1..=512).contains(&height)
        || bits != 8
        || channels != if alpha { 4 } else { 3 }
        || bytes.len() > MAX_FILE
    {
        return None;
    }
    let (w, h, stride, channels) = (
        width as usize,
        height as usize,
        usize::try_from(stride).ok()?,
        channels as usize,
    );
    let row = w.checked_mul(channels)?;
    if stride < row || (h - 1).checked_mul(stride)?.checked_add(row)? > bytes.len() {
        return None;
    }
    let mut rgba = Vec::with_capacity(w.checked_mul(h)?.checked_mul(4)?);
    for y in 0..h {
        for pixel in bytes[y * stride..y * stride + row].chunks_exact(channels) {
            rgba.extend_from_slice(&[
                pixel[0],
                pixel[1],
                pixel[2],
                if alpha { pixel[3] } else { 255 },
            ]);
        }
    }
    shrink(w as u32, h as u32, rgba)
}

fn shrink(width: u32, height: u32, rgba: Vec<u8>) -> Option<Icon> {
    if width <= 128 && height <= 128 {
        return Some(Icon {
            width,
            height,
            rgba,
        });
    }
    let image = image::RgbaImage::from_raw(width, height, rgba)?;
    let resized = image::DynamicImage::ImageRgba8(image)
        .thumbnail(128, 128)
        .to_rgba8();
    Some(Icon {
        width: resized.width(),
        height: resized.height(),
        rgba: resized.into_raw(),
    })
}

fn read_bounded(path: &Path, limit: usize) -> Option<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

fn load_file(path: &Path) -> Option<Icon> {
    let bytes = read_bounded(path, MAX_FILE)?;
    let (width, height) = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if width == 0 || height == 0 || width > 2048 || height > 2048 {
        return None;
    }
    let decoded = image::load_from_memory(&bytes).ok()?.to_rgba8();
    shrink(width, height, decoded.into_raw())
}

fn safe_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value != "."
        && value != ".."
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn local_path(value: &str) -> Option<PathBuf> {
    if value.starts_with('/') {
        return Some(PathBuf::from(value));
    }
    let value = value.strip_prefix("file://")?;
    let value = if value.starts_with('/') {
        value
    } else {
        value
            .strip_prefix("localhost")?
            .strip_prefix('/')
            .map(|_| &value["localhost".len()..])?
    };
    let bytes = value.as_bytes();
    let mut decoded = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let a = (*bytes.get(at + 1)? as char).to_digit(16)?;
            let b = (*bytes.get(at + 2)? as char).to_digit(16)?;
            decoded.push((a * 16 + b) as u8);
            at += 3;
        } else {
            decoded.push(bytes[at]);
            at += 1;
        }
    }
    use std::os::unix::ffi::OsStringExt;
    if decoded.contains(&0) {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
}

fn load_named(name: &str) -> Option<Icon> {
    if let Some(path) = local_path(name) {
        return load_file(&path);
    }
    if !safe_name(name) {
        return None;
    }
    let mut roots = vec![
        PathBuf::from("/usr/share/icons/hicolor"),
        PathBuf::from("/usr/share/icons/Adwaita"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".local/share/icons/hicolor"));
    }
    for root in roots {
        for size in ["128x128", "64x64", "48x48", "32x32", "24x24"] {
            for category in ["apps", "status", "devices"] {
                for extension in ["png", "jpg"] {
                    if let Some(icon) = load_file(
                        &root
                            .join(size)
                            .join(category)
                            .join(format!("{name}.{extension}")),
                    ) {
                        return Some(icon);
                    }
                }
            }
        }
    }
    for extension in ["png", "jpg"] {
        if let Some(icon) =
            load_file(&Path::new("/usr/share/pixmaps").join(format!("{name}.{extension}")))
        {
            return Some(icon);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_images_validate_stride_and_do_not_require_last_row_padding() {
        let image = raw_image(1, 2, 4, false, 8, 3, &[10, 20, 30, 0, 40, 50, 60]).unwrap();
        assert_eq!(image.rgba, vec![10, 20, 30, 255, 40, 50, 60, 255]);
        assert!(raw_image(2, 2, 4, false, 8, 3, &[0; 16]).is_none());
        assert!(raw_image(1, 1, -1, true, 8, 4, &[0; 4]).is_none());
        assert!(raw_image(i32::MAX, 1, 4, true, 8, 4, &[0; 4]).is_none());
        assert!(raw_image(1, 1, 4, true, 8, 3, &[0; 4]).is_none());
    }
    #[test]
    fn local_uri_decoding_never_accepts_network_locations_or_nul() {
        assert_eq!(
            local_path("file:///tmp/my%20image.png"),
            Some(PathBuf::from("/tmp/my image.png"))
        );
        assert_eq!(
            local_path("file://localhost/tmp/a.png"),
            Some(PathBuf::from("/tmp/a.png"))
        );
        assert!(local_path("file://example.org/tmp/a.png").is_none());
        assert!(local_path("https://example.org/a.png").is_none());
        assert!(local_path("file:///tmp/a%00b").is_none());
        assert!(!safe_name("../../private"));
    }
    #[test]
    fn image_file_reader_rejects_directories_and_device_files() {
        assert!(read_bounded(Path::new("/tmp"), MAX_FILE).is_none());
        assert!(read_bounded(Path::new("/dev/null"), MAX_FILE).is_none());
    }
}
