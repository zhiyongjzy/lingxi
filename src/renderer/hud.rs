//! Cached text overlay. System fonts are optional; a small bitmap alphabet
//! keeps resize and quit controls readable even on minimal installations.
use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::{Buffer, Rectangle, Transform},
};
use tiny_skia::{Paint, Pixmap, Transform as SkiaTransform};

pub struct HudCache {
    pub lines: Vec<String>,
    pub size: (i32, i32),
    pub buffer: MemoryRenderBuffer,
}
pub use super::text::Font;
use super::text::draw_text;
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
            18.0,
            [235, 240, 250, 255],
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
