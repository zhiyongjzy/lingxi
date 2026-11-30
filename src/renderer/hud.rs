//! Cached text overlay. System fonts are optional; a small bitmap alphabet
//! keeps resize and quit controls readable even on minimal installations.
use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::{Buffer, Rectangle, Transform},
};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform as SkiaTransform};

pub struct HudCache {
    pub lines: Vec<String>,
    pub size: (i32, i32),
    pub buffer: MemoryRenderBuffer,
}
pub struct Font {
    data: Vec<u8>,
    index: u32,
}
impl Font {
    pub fn load() -> Option<Self> {
        let output = std::process::Command::new("fc-match")
            .args(["-f", "%{file}\n%{index}\n", "sans"])
            .output()
            .ok()?;
        let value = String::from_utf8(output.stdout).ok()?;
        let mut lines = value.lines();
        let data = std::fs::read(lines.next()?).ok()?;
        let index = lines.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        ttf_parser::Face::parse(&data, index).ok()?;
        Some(Self { data, index })
    }
}
struct Outline {
    path: PathBuilder,
    x: f32,
    y: f32,
    scale: f32,
}
impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path
            .move_to(self.x + x * self.scale, self.y - y * self.scale);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path
            .line_to(self.x + x * self.scale, self.y - y * self.scale);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.path.quad_to(
            self.x + x1 * self.scale,
            self.y - y1 * self.scale,
            self.x + x * self.scale,
            self.y - y * self.scale,
        );
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.path.cubic_to(
            self.x + x1 * self.scale,
            self.y - y1 * self.scale,
            self.x + x2 * self.scale,
            self.y - y2 * self.scale,
            self.x + x * self.scale,
            self.y - y * self.scale,
        );
    }
    fn close(&mut self) {
        self.path.close();
    }
}
fn draw_text(
    pixmap: &mut Pixmap,
    font: Option<&Font>,
    text: &str,
    x: f32,
    baseline: f32,
    width: f32,
) {
    let face = font.and_then(|f| ttf_parser::Face::parse(&f.data, f.index).ok());
    let mut paint = Paint::default();
    paint.set_color_rgba8(235, 240, 250, 255);
    paint.anti_alias = true;
    let mut pen = x;
    if let Some(face) = face {
        let scale = 18.0 / face.units_per_em() as f32;
        for ch in text.chars().filter(|c| !c.is_control()).take(256) {
            let Some(glyph) = face.glyph_index(ch).or_else(|| face.glyph_index('?')) else {
                continue;
            };
            let advance = face
                .glyph_hor_advance(glyph)
                .unwrap_or(face.units_per_em() / 2) as f32
                * scale;
            if pen + advance > width {
                break;
            }
            let mut outline = Outline {
                path: PathBuilder::new(),
                x: pen,
                y: baseline,
                scale,
            };
            face.outline_glyph(glyph, &mut outline);
            if let Some(path) = outline.path.finish() {
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    SkiaTransform::identity(),
                    None,
                );
            }
            pen += advance;
        }
    } else {
        for ch in text.chars().filter(|c| !c.is_control()).take(256) {
            if pen + 12.0 > width {
                break;
            }
            let pattern = bitmap(ch.to_ascii_uppercase());
            for (y, row) in pattern.split('/').enumerate() {
                for (x, bit) in row.bytes().enumerate() {
                    if bit == b'1' {
                        if let Some(r) = tiny_skia::Rect::from_xywh(
                            pen + x as f32 * 2.0,
                            baseline - 14.0 + y as f32 * 2.0,
                            2.0,
                            2.0,
                        ) {
                            pixmap.fill_rect(r, &paint, SkiaTransform::identity(), None);
                        }
                    }
                }
            }
            pen += 12.0;
        }
    }
}
fn bitmap(ch: char) -> &'static str {
    match ch {
        'A' => "01110/10001/10001/11111/10001/10001/10001",
        'B' => "11110/10001/10001/11110/10001/10001/11110",
        'C' => "01111/10000/10000/10000/10000/10000/01111",
        'D' => "11110/10001/10001/10001/10001/10001/11110",
        'E' => "11111/10000/10000/11110/10000/10000/11111",
        'F' => "11111/10000/10000/11110/10000/10000/10000",
        'G' => "01111/10000/10000/10111/10001/10001/01111",
        'H' => "10001/10001/10001/11111/10001/10001/10001",
        'I' => "11111/00100/00100/00100/00100/00100/11111",
        'J' => "00111/00010/00010/00010/00010/10010/01100",
        'K' => "10001/10010/10100/11000/10100/10010/10001",
        'L' => "10000/10000/10000/10000/10000/10000/11111",
        'M' => "10001/11011/10101/10101/10001/10001/10001",
        'N' => "10001/11001/10101/10011/10001/10001/10001",
        'O' => "01110/10001/10001/10001/10001/10001/01110",
        'P' => "11110/10001/10001/11110/10000/10000/10000",
        'Q' => "01110/10001/10001/10001/10101/10010/01101",
        'R' => "11110/10001/10001/11110/10100/10010/10001",
        'S' => "01111/10000/10000/01110/00001/00001/11110",
        'T' => "11111/00100/00100/00100/00100/00100/00100",
        'U' => "10001/10001/10001/10001/10001/10001/01110",
        'V' => "10001/10001/10001/10001/10001/01010/00100",
        'W' => "10001/10001/10001/10101/10101/10101/01010",
        'X' => "10001/10001/01010/00100/01010/10001/10001",
        'Y' => "10001/10001/01010/00100/00100/00100/00100",
        'Z' => "11111/00001/00010/00100/01000/10000/11111",
        '0' => "01110/10001/10011/10101/11001/10001/01110",
        '1' => "00100/01100/00100/00100/00100/00100/01110",
        '2' => "01110/10001/00001/00010/00100/01000/11111",
        '3' => "11110/00001/00001/01110/00001/00001/11110",
        '4' => "00010/00110/01010/10010/11111/00010/00010",
        '5' => "11111/10000/10000/11110/00001/00001/11110",
        '6' => "01110/10000/10000/11110/10001/10001/01110",
        '7' => "11111/00001/00010/00100/01000/01000/01000",
        '8' => "01110/10001/10001/01110/10001/10001/01110",
        '9' => "01110/10001/10001/01111/00001/00001/01110",
        '+' => "00000/00100/00100/11111/00100/00100/00000",
        '-' => "00000/00000/00000/11111/00000/00000/00000",
        ':' => "00000/00100/00100/00000/00100/00100/00000",
        '/' => "00001/00001/00010/00100/01000/10000/10000",
        '(' => "00010/00100/01000/01000/01000/00100/00010",
        ')' => "01000/00100/00010/00010/00010/00100/01000",
        '.' => "00000/00000/00000/00000/00000/00100/00100",
        '>' => "10000/01000/00100/00010/00100/01000/10000",
        ' ' => "",
        _ => "01110/10001/00001/00010/00100/00000/00100",
    }
}
pub fn render(lines: Vec<String>, size: (i32, i32), font: Option<&Font>) -> HudCache {
    let (w, h) = size;
    let mut pixmap = Pixmap::new(w as u32, h as u32).expect("bounded HUD dimensions");
    pixmap.fill(tiny_skia::Color::from_rgba8(26, 31, 42, 255));
    let mut paint = Paint::default();
    paint.set_color_rgba8(0, 215, 190, 255);
    if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, w as f32, 4.0) {
        pixmap.fill_rect(rect, &paint, SkiaTransform::identity(), None);
    }
    for (i, line) in lines.iter().enumerate() {
        draw_text(
            &mut pixmap,
            font,
            line,
            20.0,
            32.0 + i as f32 * 26.0,
            w as f32 - 20.0,
        );
    }
    let mut buffer = MemoryRenderBuffer::new(Fourcc::Argb8888, (w, h), 1, Transform::Normal, None);
    buffer
        .render()
        .draw(|data| {
            for (dst, src) in data.chunks_exact_mut(4).zip(pixmap.data().chunks_exact(4)) {
                dst.copy_from_slice(&[src[2], src[1], src[0], src[3]]);
            }
            Ok::<Vec<Rectangle<i32, Buffer>>, ()>(vec![Rectangle::from_size((w, h).into())])
        })
        .expect("HUD memory draw");
    HudCache {
        lines,
        size,
        buffer,
    }
}
