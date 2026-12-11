//! Image transport and annotation model shared without a compositor or GUI dependency.
use serde::{Deserialize, Serialize};
use std::io::{self, Cursor, Read, Write};

pub const MAX_IMAGE_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_ANNOTATIONS: usize = 512;
const MAGIC: &[u8; 8] = b"LXIIMG01";
const CLIPBOARD_ACK: &[u8; 8] = b"LXIACK01";

/// The compositor sends this only after publishing the image selection, or rejecting it.
pub fn clipboard_reply(result: Result<(), &str>) -> Vec<u8> {
    let error = match result {
        Ok(()) => "",
        Err("") => "Clipboard copy failed",
        Err(error) => error,
    }
    .as_bytes();
    let error = &error[..error.len().min(4096)];
    let mut bytes = Vec::with_capacity(12 + error.len());
    bytes.extend_from_slice(CLIPBOARD_ACK);
    bytes.extend_from_slice(&(error.len() as u32).to_le_bytes());
    bytes.extend_from_slice(error);
    bytes
}
pub fn read_clipboard_reply(mut reader: impl Read) -> io::Result<()> {
    let mut header = [0; 12];
    reader.read_exact(&mut header)?;
    let length = u32::from_le_bytes(header[8..].try_into().unwrap()) as usize;
    if &header[..8] != CLIPBOARD_ACK || length > 4096 {
        return Err(invalid("invalid clipboard acknowledgement"));
    }
    let mut error = vec![0; length];
    reader.read_exact(&mut error)?;
    if error.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&error).into_owned(),
        ))
    }
}

#[derive(Clone, Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Top-left origin, straight (unpremultiplied) RGBA8.
    pub rgba: Vec<u8>,
}
impl Image {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> io::Result<Self> {
        if rgba.len() != image_bytes(width, height)? {
            return Err(invalid("incorrect image length"));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }
    pub fn read(mut reader: impl Read) -> io::Result<Self> {
        let mut header = [0u8; 16];
        reader.read_exact(&mut header)?;
        if &header[..8] != MAGIC {
            return Err(invalid("invalid image header"));
        }
        let width = u32::from_le_bytes(header[8..12].try_into().unwrap());
        let height = u32::from_le_bytes(header[12..16].try_into().unwrap());
        let mut rgba = vec![0; image_bytes(width, height)?];
        reader.read_exact(&mut rgba)?;
        Self::new(width, height, rgba)
    }
    pub fn write(&self, mut writer: impl Write) -> io::Result<()> {
        image_bytes(self.width, self.height)?;
        writer.write_all(MAGIC)?;
        writer.write_all(&self.width.to_le_bytes())?;
        writer.write_all(&self.height.to_le_bytes())?;
        writer.write_all(&self.rgba)
    }
    pub fn png(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .map_err(io::Error::other)?
            .write_image_data(&self.rgba)
            .map_err(io::Error::other)?;
        Ok(bytes)
    }
    pub fn from_png(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(invalid("PNG exceeds image limit"));
        }
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(io::Error::other)?;
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| invalid("image size overflow"))?;
        if size > MAX_IMAGE_BYTES {
            return Err(invalid("PNG exceeds decoded image limit"));
        }
        let mut pixels = vec![0; size];
        let info = reader.next_frame(&mut pixels).map_err(io::Error::other)?;
        image_bytes(info.width, info.height)?;
        let pixels = &pixels[..info.buffer_size()];
        let rgba = match info.color_type {
            png::ColorType::Rgba => pixels.to_vec(),
            png::ColorType::Rgb => pixels
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            png::ColorType::Grayscale => pixels.iter().flat_map(|v| [*v, *v, *v, 255]).collect(),
            png::ColorType::GrayscaleAlpha => pixels
                .chunks_exact(2)
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            _ => return Err(invalid("unsupported decoded PNG format")),
        };
        Self::new(info.width, info.height, rgba)
    }
    pub fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> io::Result<Self> {
        image_bytes(width, height)?;
        if x.checked_add(width).is_none_or(|v| v > self.width)
            || y.checked_add(height).is_none_or(|v| v > self.height)
        {
            return Err(invalid("crop outside image"));
        }
        let mut rgba = Vec::with_capacity(image_bytes(width, height)?);
        for row in y..y + height {
            let start = ((row as usize * self.width as usize) + x as usize) * 4;
            rgba.extend_from_slice(&self.rgba[start..start + width as usize * 4]);
        }
        Self::new(width, height, rgba)
    }
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
pub fn image_bytes(width: u32, height: u32) -> io::Result<usize> {
    if width == 0 || height == 0 {
        return Err(invalid("empty image"));
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|v| v.checked_mul(4))
        .filter(|v| *v <= MAX_IMAGE_BYTES)
        .ok_or_else(|| invalid("image exceeds size limit"))
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}
impl Point {
    pub fn clamp(self, width: u32, height: u32) -> Self {
        Self {
            x: self.x.clamp(0., width as f32),
            y: self.y.clamp(0., height as f32),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Style {
    pub color: [u8; 4],
    pub width: f32,
    pub text_size: f32,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            color: [240, 70, 65, 255],
            width: 4.,
            text_size: 32.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Annotation {
    Arrow {
        start: Point,
        end: Point,
        style: Style,
    },
    Rectangle {
        start: Point,
        end: Point,
        style: Style,
    },
    Text {
        at: Point,
        text: String,
        style: Style,
    },
}
impl Annotation {
    pub fn style(&self) -> Style {
        match self {
            Self::Arrow { style, .. }
            | Self::Rectangle { style, .. }
            | Self::Text { style, .. } => *style,
        }
    }
    pub fn translate(&mut self, dx: f32, dy: f32) {
        let shift = |p: &mut Point| {
            p.x += dx;
            p.y += dy;
        };
        match self {
            Self::Arrow { start, end, .. } | Self::Rectangle { start, end, .. } => {
                shift(start);
                shift(end);
            }
            Self::Text { at, .. } => shift(at),
        }
    }
    pub fn set_style(&mut self, value: Style) {
        match self {
            Self::Arrow { style, .. }
            | Self::Rectangle { style, .. }
            | Self::Text { style, .. } => *style = value,
        }
    }
    pub fn bounds(&self) -> [f32; 4] {
        match self {
            Self::Arrow { start, end, style } | Self::Rectangle { start, end, style } => [
                start.x.min(end.x) - style.width * 3.,
                start.y.min(end.y) - style.width * 3.,
                start.x.max(end.x) + style.width * 3.,
                start.y.max(end.y) + style.width * 3.,
            ],
            Self::Text { at, text, style } => [
                at.x,
                at.y,
                at.x + text.chars().count() as f32 * style.text_size,
                at.y + style.text_size * 1.3,
            ],
        }
    }
    fn validate(&self) -> io::Result<()> {
        let style = self.style();
        let points: &[Point] = match self {
            Self::Arrow { start, end, .. } | Self::Rectangle { start, end, .. } => &[*start, *end],
            Self::Text { at, .. } => &[*at],
        };
        if points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
            return Err(invalid("invalid annotation coordinates"));
        }
        if !style.width.is_finite()
            || !(0.5..=128.).contains(&style.width)
            || !style.text_size.is_finite()
            || !(8.0..=256.).contains(&style.text_size)
            || self
                .bounds()
                .iter()
                .any(|v| !v.is_finite() || v.abs() > 100_000.)
        {
            return Err(invalid("invalid annotation geometry"));
        }
        if let Self::Text { text, .. } = self {
            if text.len() > 4096 {
                return Err(invalid("annotation text exceeds limit"));
            }
        }
        Ok(())
    }
}

/// Undo stores committed user operations; pointer motion does not create history entries.
#[derive(Default)]
pub struct Document {
    pub annotations: Vec<Annotation>,
    undo: Vec<Vec<Annotation>>,
    redo: Vec<Vec<Annotation>>,
}
impl Document {
    pub fn commit(&mut self, next: Vec<Annotation>) {
        if next == self.annotations || next.len() > MAX_ANNOTATIONS {
            return;
        }
        self.undo
            .push(std::mem::replace(&mut self.annotations, next));
        if self.undo.len() > 128 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
    pub fn undo(&mut self) {
        if let Some(old) = self.undo.pop() {
            self.redo
                .push(std::mem::replace(&mut self.annotations, old));
        }
    }
    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo
                .push(std::mem::replace(&mut self.annotations, next));
        }
    }
    pub fn render(&self, image: &Image, font: Option<&fontdue::Font>) -> io::Result<Image> {
        if self.annotations.len() > MAX_ANNOTATIONS {
            return Err(invalid("too many annotations"));
        }
        let mut pixmap = tiny_skia::Pixmap::new(image.width, image.height)
            .ok_or_else(|| invalid("invalid raster dimensions"))?;
        for (src, dst) in image
            .rgba
            .chunks_exact(4)
            .zip(pixmap.data_mut().chunks_exact_mut(4))
        {
            let a = src[3] as u16;
            for c in 0..3 {
                dst[c] = ((src[c] as u16 * a + 127) / 255) as u8;
            }
            dst[3] = src[3];
        }
        for item in &self.annotations {
            item.validate()?;
            draw_annotation(&mut pixmap, item, font)?;
        }
        let mut rgba = pixmap.data().to_vec();
        for p in rgba.chunks_exact_mut(4) {
            if p[3] > 0 {
                for c in 0..3 {
                    p[c] = ((p[c] as u16 * 255 + p[3] as u16 / 2) / p[3] as u16).min(255) as u8;
                }
            }
        }
        Image::new(image.width, image.height, rgba)
    }
}

fn draw_annotation(
    pixmap: &mut tiny_skia::Pixmap,
    item: &Annotation,
    font: Option<&fontdue::Font>,
) -> io::Result<()> {
    use tiny_skia::{Paint, PathBuilder, Stroke, Transform};
    let style = item.style();
    let mut paint = Paint::default();
    paint.set_color_rgba8(
        style.color[0],
        style.color[1],
        style.color[2],
        style.color[3],
    );
    paint.anti_alias = true;
    let mut path = PathBuilder::new();
    match item {
        Annotation::Arrow { start, end, .. } => {
            let dx = end.x - start.x;
            let dy = end.y - start.y;
            let length = dx.hypot(dy);
            if length < 0.5 {
                return Ok(());
            }
            path.move_to(start.x, start.y);
            path.line_to(end.x, end.y);
            if let Some(line) = path.finish() {
                pixmap.stroke_path(
                    &line,
                    &paint,
                    &Stroke {
                        width: style.width,
                        line_cap: tiny_skia::LineCap::Round,
                        ..Default::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
            let head = (style.width * 4.).max(12.).min(length * 0.5);
            let ux = dx / length;
            let uy = dy / length;
            let mut tip = PathBuilder::new();
            tip.move_to(end.x, end.y);
            tip.line_to(
                end.x - ux * head + uy * head * 0.45,
                end.y - uy * head - ux * head * 0.45,
            );
            tip.line_to(
                end.x - ux * head - uy * head * 0.45,
                end.y - uy * head + ux * head * 0.45,
            );
            tip.close();
            if let Some(tip) = tip.finish() {
                pixmap.fill_path(
                    &tip,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        Annotation::Rectangle { start, end, .. } => {
            if let Some(rect) = tiny_skia::Rect::from_ltrb(
                start.x.min(end.x),
                start.y.min(end.y),
                start.x.max(end.x),
                start.y.max(end.y),
            ) {
                path.push_rect(rect);
                if let Some(path) = path.finish() {
                    pixmap.stroke_path(
                        &path,
                        &paint,
                        &Stroke {
                            width: style.width,
                            ..Default::default()
                        },
                        Transform::identity(),
                        None,
                    );
                }
            }
        }
        Annotation::Text { at, text, .. } => {
            let font = font.ok_or_else(|| invalid("no font available for text"))?;
            let mut x = at.x;
            let mut baseline = at.y + style.text_size;
            for ch in text.chars() {
                if ch == '\n' {
                    x = at.x;
                    baseline += style.text_size * 1.3;
                    continue;
                }
                let (metrics, coverage) = font.rasterize(ch, style.text_size);
                let gx = x.round() as i32 + metrics.xmin;
                let gy = baseline.round() as i32 - metrics.ymin - metrics.height as i32;
                let pw = pixmap.width();
                let ph = pixmap.height();
                for row in 0..metrics.height {
                    let py = gy + row as i32;
                    if py < 0 || py >= ph as i32 {
                        continue;
                    }
                    for col in 0..metrics.width {
                        let px = gx + col as i32;
                        if px < 0 || px >= pw as i32 {
                            continue;
                        }
                        let alpha = coverage[row * metrics.width + col] as u32
                            * style.color[3] as u32
                            / 255;
                        let offset = (py as usize * pw as usize + px as usize) * 4;
                        let dst = &mut pixmap.data_mut()[offset..offset + 4];
                        for c in 0..3 {
                            dst[c] = ((style.color[c] as u32 * alpha
                                + dst[c] as u32 * (255 - alpha)
                                + 127)
                                / 255) as u8;
                        }
                        dst[3] = (alpha + dst[3] as u32 * (255 - alpha) / 255) as u8;
                    }
                }
                x += metrics.advance_width;
            }
        }
    }
    Ok(())
}

pub fn system_font_bytes() -> io::Result<Vec<u8>> {
    for path in [
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            return Ok(bytes);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "no usable system font",
    ))
}
pub fn font_collection_index(bytes: &[u8]) -> u32 {
    if bytes.len() >= 12
        && &bytes[..4] == b"ttcf"
        && u32::from_be_bytes(bytes[8..12].try_into().unwrap()) >= 3
    {
        2
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clipboard_reply_is_bounded_and_distinguishes_publication_from_failure() {
        assert!(
            super::read_clipboard_reply(std::io::Cursor::new(super::clipboard_reply(Ok(()))))
                .is_ok()
        );
        assert!(
            super::read_clipboard_reply(std::io::Cursor::new(super::clipboard_reply(Err(""))))
                .is_err()
        );
        let error = super::read_clipboard_reply(std::io::Cursor::new(super::clipboard_reply(Err(
            "clipboard unavailable",
        ))))
        .unwrap_err();
        assert!(error.to_string().contains("clipboard unavailable"));
        let mut invalid = super::clipboard_reply(Ok(()));
        invalid[0] = 0;
        assert!(super::read_clipboard_reply(std::io::Cursor::new(invalid)).is_err());
        let mut oversized = super::clipboard_reply(Ok(()));
        oversized[8..].copy_from_slice(&4097u32.to_le_bytes());
        assert!(super::read_clipboard_reply(std::io::Cursor::new(oversized)).is_err());
        assert_eq!(super::clipboard_reply(Err(&"x".repeat(9000))).len(), 4108);
    }
    use super::*;
    #[test]
    fn bounded_transport_and_crop_preserve_row_order() {
        let image = Image::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        )
        .unwrap();
        let mut wire = Vec::new();
        image.write(&mut wire).unwrap();
        let decoded = Image::read(wire.as_slice()).unwrap();
        assert_eq!(
            decoded.crop(1, 0, 1, 2).unwrap().rgba,
            vec![0, 255, 0, 255, 255, 255, 255, 255]
        );
        assert!(decoded.crop(1, 1, 2, 2).is_err());
        assert!(image_bytes(u32::MAX, u32::MAX).is_err());
        assert!(Image::read(&wire[..20]).is_err());
        assert_eq!(
            Image::from_png(&image.png().unwrap()).unwrap().rgba,
            image.rgba
        );
    }
    #[test]
    fn drawing_and_operation_history_keep_original_pixels() {
        let image = Image::new(64, 64, vec![255; 64 * 64 * 4]).unwrap();
        let mut doc = Document::default();
        doc.commit(vec![Annotation::Rectangle {
            start: Point { x: 10., y: 10. },
            end: Point { x: 50., y: 50. },
            style: Style::default(),
        }]);
        let marked = doc.render(&image, None).unwrap();
        assert_ne!(marked.rgba, image.rgba);
        assert_eq!(
            &marked.rgba[(30 * 64 + 30) * 4..(30 * 64 + 30) * 4 + 4],
            &[255; 4]
        );
        doc.undo();
        assert_eq!(doc.render(&image, None).unwrap().rgba, image.rgba);
        doc.redo();
        assert_eq!(doc.render(&image, None).unwrap().rgba, marked.rgba);
        assert_eq!(image.rgba, vec![255; 64 * 64 * 4]);
    }
    #[test]
    fn invalid_annotation_never_reaches_the_rasterizer() {
        let mut doc = Document::default();
        doc.annotations.push(Annotation::Arrow {
            start: Point { x: f32::NAN, y: 0. },
            end: Point { x: 20., y: 20. },
            style: Style::default(),
        });
        assert!(
            doc.render(&Image::new(32, 32, vec![255; 32 * 32 * 4]).unwrap(), None)
                .is_err()
        );
    }
}
