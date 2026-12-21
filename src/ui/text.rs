//! Font discovery is performed once on the worker; rasterized glyphs are cached.
use cosmic_text::{
    Attrs, Buffer, Color, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics, Shaping,
    SwashCache, Weight, Wrap,
};
use tiny_skia::Pixmap;

pub(crate) struct TextEngine {
    fonts: FontSystem,
    glyphs: SwashCache,
}
impl TextEngine {
    pub fn load() -> Self {
        let mut engine = Self {
            fonts: FontSystem::new(),
            glyphs: SwashCache::new(),
        };
        if let Some(mut warm) = Pixmap::new(320, 48) {
            engine.draw(
                &mut warm,
                "中文 English 🎉",
                (0, 0, 320, 48),
                16.,
                20.,
                [255; 4],
                false,
            );
        }
        engine
    }

    pub fn draw(
        &mut self,
        target: &mut Pixmap,
        text: &str,
        rect: (i32, i32, i32, i32),
        size: f32,
        line_height: f32,
        color: [u8; 4],
        bold: bool,
    ) {
        self.draw_aligned(target, text, rect, size, line_height, color, bold, None);
    }

    pub fn draw_aligned(
        &mut self,
        target: &mut Pixmap,
        text: &str,
        rect: (i32, i32, i32, i32),
        size: f32,
        line_height: f32,
        color: [u8; 4],
        bold: bool,
        align: Option<cosmic_text::Align>,
    ) {
        let (x, y, w, h) = rect;
        if w <= 0 || h <= 0 || text.is_empty() {
            return;
        }
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, line_height));
        buffer.set_size(Some(w as f32), Some(h as f32));
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Height(h as f32)));
        let attrs = Attrs::new().family(Family::SansSerif).weight(if bold {
            Weight::BOLD
        } else {
            Weight::NORMAL
        });
        buffer.set_text(text, &attrs, Shaping::Advanced, align);
        let tw = target.width() as i32;
        let th = target.height() as i32;
        buffer.draw(
            &mut self.fonts,
            &mut self.glyphs,
            Color::rgba(color[0], color[1], color[2], color[3]),
            |gx, gy, gw, gh, color| {
                let left = (x + gx).max(x).max(0);
                let top = (y + gy).max(y).max(0);
                let right = (x + gx + gw as i32).min(x + w).min(tw);
                let bottom = (y + gy + gh as i32).min(y + h).min(th);
                if left >= right || top >= bottom {
                    return;
                }
                let [r, g, b, a] = color.as_rgba();
                let alpha = a as u16;
                let inverse = 255 - alpha;
                let src = [
                    r as u16 * alpha / 255,
                    g as u16 * alpha / 255,
                    b as u16 * alpha / 255,
                    alpha,
                ];
                let data = target.data_mut();
                for py in top..bottom {
                    for px in left..right {
                        let at = ((py * tw + px) * 4) as usize;
                        for ch in 0..4 {
                            data[at + ch] = (src[ch] + (data[at + ch] as u16 * inverse + 127) / 255)
                                .min(255) as u8;
                        }
                    }
                }
            },
        );
    }
}
