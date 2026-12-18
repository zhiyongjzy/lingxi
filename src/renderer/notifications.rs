//! Cached native notification cards, rasterized at each output's physical scale.
use super::{
    elements::LingxiRenderElement,
    text::{Font, draw_text},
};
use crate::{
    compositor::{LingxiState, geometry::OutputGeometry, notifications::Card, outputs::OutputId},
    notifications::{Urgency, text::TextEngine},
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            },
            gles::GlesRenderer,
        },
    },
    output::Output,
    utils::{Buffer, Logical, Rectangle, Transform},
};
use std::collections::HashMap;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform as SkiaTransform};

#[derive(PartialEq)]
struct Key {
    revision: u64,
    size: (i32, i32),
    scale: u64,
    hover: bool,
    action: Option<String>,
    count: usize,
}
struct View {
    key: Key,
    buffer: MemoryRenderBuffer,
}
#[derive(Default)]
pub(crate) struct Cache {
    text: Option<Box<TextEngine>>,
    views: HashMap<(OutputId, u32), View>,
    pub rasterizations: u64,
}
impl Cache {
    pub fn set_text(&mut self, text: Box<TextEngine>) {
        self.text = Some(text);
        self.views.clear();
    }
    pub fn retain_outputs(&mut self, active: &[OutputId]) {
        self.views.retain(|(output, _), _| active.contains(output));
    }
}

fn rounded(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: [u8; 4]) {
    let mut path = PathBuilder::new();
    path.move_to(x + r, y);
    path.line_to(x + w - r, y);
    path.quad_to(x + w, y, x + w, y + r);
    path.line_to(x + w, y + h - r);
    path.quad_to(x + w, y + h, x + w - r, y + h);
    path.line_to(x + r, y + h);
    path.quad_to(x, y + h, x, y + h - r);
    path.line_to(x, y + r);
    path.quad_to(x, y, x + r, y);
    path.close();
    if let Some(path) = path.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
        paint.anti_alias = true;
        p.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            SkiaTransform::identity(),
            None,
        );
    }
}
fn text(
    p: &mut Pixmap,
    engine: &mut Option<Box<TextEngine>>,
    font: Option<&Font>,
    value: &str,
    rect: (f32, f32, f32, f32),
    size: f32,
    color: [u8; 4],
    bold: bool,
    scale: f32,
) {
    let (x, y, w, h) = rect;
    if let Some(engine) = engine {
        engine.draw(
            p,
            value,
            (
                (x * scale).round() as i32,
                (y * scale).round() as i32,
                (w * scale).round() as i32,
                (h * scale).round() as i32,
            ),
            size * scale,
            (size + 4.) * scale,
            color,
            bold,
        );
    } else {
        draw_text(
            p,
            font,
            value,
            x * scale,
            (y + size) * scale,
            (x + w) * scale,
            size * scale,
            color,
        );
    }
}
fn buffer(p: Pixmap) -> Option<MemoryRenderBuffer> {
    let size = (p.width() as i32, p.height() as i32);
    let mut buffer = MemoryRenderBuffer::new(Fourcc::Argb8888, size, 1, Transform::Normal, None);
    buffer
        .render()
        .draw(|data| {
            for (dst, src) in data.chunks_exact_mut(4).zip(p.data().chunks_exact(4)) {
                dst.copy_from_slice(&[src[2], src[1], src[0], src[3]]);
            }
            Ok::<Vec<Rectangle<i32, Buffer>>, ()>(vec![Rectangle::from_size(size.into())])
        })
        .ok()?;
    Some(buffer)
}
fn paint_card(
    card: &Card,
    key: &Key,
    engine: &mut Option<Box<TextEngine>>,
    font: Option<&Font>,
) -> Option<MemoryRenderBuffer> {
    let scale = f64::from_bits(key.scale) as f32;
    let width = card.rect.size.w as f32;
    let height = card.rect.size.h as f32;
    let mut p = Pixmap::new(
        (width * scale).round() as u32,
        (height * scale).round() as u32,
    )?;
    let edge = if card.data.urgency == Urgency::Critical {
        [225, 167, 72, 255]
    } else if key.hover {
        [78, 151, 171, 255]
    } else {
        [61, 75, 92, 255]
    };
    rounded(
        &mut p,
        0.,
        0.,
        pwidth(width, scale),
        pwidth(height, scale),
        10. * scale,
        edge,
    );
    rounded(
        &mut p,
        scale,
        scale,
        (width - 2.) * scale,
        (height - 2.) * scale,
        9. * scale,
        [26, 33, 45, 255],
    );
    let header = card.header_height as f32;
    let icon_size = if card.data.summary.is_empty() {
        24.
    } else {
        40.
    };
    if let Some(icon) = &card.data.icon {
        let mut rgba = icon.rgba.clone();
        for pixel in rgba.chunks_exact_mut(4) {
            let a = pixel[3] as u16;
            for v in &mut pixel[..3] {
                *v = (*v as u16 * a / 255) as u8;
            }
        }
        if let Some(size) = tiny_skia::IntSize::from_wh(icon.width, icon.height) {
            if let Some(image) = Pixmap::from_vec(rgba, size) {
                let factor = (icon_size * scale / icon.width as f32)
                    .min(icon_size * scale / icon.height as f32);
                let x = 14. * scale + (icon_size * scale - icon.width as f32 * factor) / 2.;
                let y = 14. * scale + (icon_size * scale - icon.height as f32 * factor) / 2.;
                p.draw_pixmap(
                    0,
                    0,
                    image.as_ref(),
                    &tiny_skia::PixmapPaint::default(),
                    SkiaTransform::from_scale(factor, factor).post_translate(x, y),
                    None,
                );
            }
        }
    } else {
        rounded(
            &mut p,
            14. * scale,
            14. * scale,
            icon_size * scale,
            icon_size * scale,
            7. * scale,
            [47, 67, 85, 255],
        );
        let letter = card.data.app.chars().next().unwrap_or('L').to_string();
        text(
            &mut p,
            engine,
            font,
            &letter,
            (22., 18., icon_size - 8., icon_size),
            18.,
            [218, 235, 242, 255],
            true,
            scale,
        );
    }
    let left = if card.data.summary.is_empty() {
        48.
    } else {
        64.
    };
    let app = if card.data.app.is_empty() {
        "Application"
    } else {
        &card.data.app
    };
    text(
        &mut p,
        engine,
        font,
        app,
        (left, 12., width - left - 14., 18.),
        12.,
        [158, 181, 196, 255],
        false,
        scale,
    );
    text(
        &mut p,
        engine,
        font,
        &card.data.summary,
        (left, 32., width - left - 14., 44.),
        17.,
        [237, 242, 248, 255],
        true,
        scale,
    );
    text(
        &mut p,
        engine,
        font,
        &card.data.body,
        (14., 12. + header, width - 28., card.body_height as f32),
        15.,
        [215, 224, 234, 255],
        false,
        scale,
    );
    for button in &card.buttons {
        let x = (button.rect.loc.x - card.rect.loc.x) as f32;
        let y = (button.rect.loc.y - card.rect.loc.y) as f32;
        let w = button.rect.size.w as f32;
        let h = button.rect.size.h as f32;
        let color = if key.action.as_deref() == Some(&button.action) {
            [53, 91, 111, 255]
        } else {
            [40, 55, 71, 255]
        };
        rounded(
            &mut p,
            x * scale,
            y * scale,
            w * scale,
            h * scale,
            5. * scale,
            color,
        );
        text(
            &mut p,
            engine,
            font,
            &button.label,
            (x + 8., y + 4., w - 16., h - 6.),
            12.,
            [228, 239, 244, 255],
            false,
            scale,
        );
    }
    buffer(p)
}
fn pwidth(value: f32, scale: f32) -> f32 {
    (value * scale).round()
}
fn image_source(key: &Key) -> Rectangle<f64, Logical> {
    let scale = f64::from_bits(key.scale);
    Rectangle::from_size(
        (
            (key.size.0 as f64 * scale).round(),
            (key.size.1 as f64 * scale).round(),
        )
            .into(),
    )
}

pub(crate) fn push(
    renderer: &mut GlesRenderer,
    state: &LingxiState,
    output: &Output,
    elements: &mut Vec<LingxiRenderElement>,
) {
    let Some(id) = state.outputs.output_id(output) else {
        return;
    };
    let Some(geometry) = OutputGeometry::new(&state.space, output) else {
        return;
    };
    let scale = geometry.scale.x;
    let mut cache = state.scene_cache.notifications.borrow_mut();
    let cards = state
        .notifications
        .cards
        .iter()
        .filter(|card| card.output == id)
        .collect::<Vec<_>>();
    let ids = cards
        .iter()
        .map(|card| card.id)
        .chain(
            state
                .notifications
                .overflow
                .iter()
                .filter(|(output, _, _)| *output == id)
                .map(|_| 0),
        )
        .collect::<Vec<_>>();
    cache
        .views
        .retain(|(output, card_id), _| *output != id || ids.contains(card_id));
    for card in cards {
        let hover = state
            .notifications
            .hover
            .as_ref()
            .filter(|hit| hit.id == Some(card.id));
        let key = Key {
            revision: card.revision,
            size: (card.rect.size.w, card.rect.size.h),
            scale: scale.to_bits(),
            hover: hover.is_some(),
            action: hover.and_then(|hit| hit.action.clone()),
            count: 0,
        };
        if cache
            .views
            .get(&(id, card.id))
            .is_none_or(|view| view.key != key)
        {
            if let Some(buffer) =
                paint_card(card, &key, &mut cache.text, state.scene_cache.font.as_ref())
            {
                cache.views.insert((id, card.id), View { key, buffer });
                cache.rasterizations += 1;
            }
        }
        if let Some(view) = cache.views.get(&(id, card.id)) {
            if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                geometry.global_to_physical_float(card.rect.loc.to_f64()),
                &view.buffer,
                None,
                Some(image_source(&view.key)),
                Some(card.rect.size),
                Kind::Unspecified,
            ) {
                elements.push(LingxiRenderElement::Memory(element));
            }
        }
    }
    for (_, rect, count) in state
        .notifications
        .overflow
        .iter()
        .filter(|(output, _, _)| *output == id)
    {
        let key = Key {
            revision: 0,
            size: (rect.size.w, rect.size.h),
            scale: scale.to_bits(),
            hover: false,
            action: None,
            count: *count,
        };
        if cache.views.get(&(id, 0)).is_none_or(|view| view.key != key) {
            if let Some(mut p) = Pixmap::new(
                (rect.size.w as f64 * scale).round() as u32,
                (rect.size.h as f64 * scale).round() as u32,
            ) {
                rounded(
                    &mut p,
                    0.,
                    0.,
                    rect.size.w as f32 * scale as f32,
                    rect.size.h as f32 * scale as f32,
                    6. * scale as f32,
                    [26, 33, 45, 255],
                );
                text(
                    &mut p,
                    &mut cache.text,
                    state.scene_cache.font.as_ref(),
                    &format!("还有 {count} 条通知"),
                    (10., 3., rect.size.w as f32 - 20., 20.),
                    12.,
                    [190, 207, 220, 255],
                    false,
                    scale as f32,
                );
                if let Some(buffer) = buffer(p) {
                    cache.views.insert((id, 0), View { key, buffer });
                    cache.rasterizations += 1;
                }
            }
        }
        if let Some(view) = cache.views.get(&(id, 0)) {
            if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                geometry.global_to_physical_float(rect.loc.to_f64()),
                &view.buffer,
                None,
                Some(image_source(&view.key)),
                Some(rect.size),
                Kind::Unspecified,
            ) {
                elements.push(LingxiRenderElement::Memory(element));
            }
        }
    }
}
