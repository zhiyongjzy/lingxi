//! Native lock scene: cached view, dimmed wallpaper and an always-opaque fallback.
use super::{
    elements::LingxiRenderElement,
    text::{Font, draw_text},
};
use crate::{
    compositor::{LingxiState, geometry::OutputGeometry, outputs::OutputId},
    config::lock::LockBackground,
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Id, Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::SolidColorRenderElement,
            },
            gles::GlesRenderer,
        },
    },
    output::Output,
    utils::{Buffer, Rectangle, Transform},
};
use std::collections::HashMap;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform as SkiaTransform};

pub(crate) struct View {
    lines: Vec<String>,
    size: (i32, i32),
    scale: i32,
    buffer: MemoryRenderBuffer,
}
#[derive(Default)]
pub(crate) struct Cache {
    views: HashMap<OutputId, View>,
    pub dim: HashMap<OutputId, Id>,
}
impl Cache {
    pub fn ready(&self, id: OutputId) -> bool {
        self.views.contains_key(&id)
    }
    pub fn retain_outputs(&mut self, active: &[OutputId]) {
        self.views.retain(|id, _| active.contains(id));
        self.dim.retain(|id, _| active.contains(id));
    }
}
fn rounded(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: [u8; 4]) {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint.anti_alias = true;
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
        p.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            SkiaTransform::identity(),
            None,
        );
    }
}
fn panel(lines: Vec<String>, size: (i32, i32), scale: i32, font: Option<&Font>) -> Option<View> {
    let (w, h) = (size.0.checked_mul(scale)?, size.1.checked_mul(scale)?);
    let mut pixmap = Pixmap::new(w as u32, h as u32)?;
    let factor = (w as f32 / 520.).min(h as f32 / 300.);
    let x = (w as f32 - 520. * factor) / 2.;
    let y = (h as f32 - 300. * factor) / 2.;
    rounded(
        &mut pixmap,
        x,
        y,
        520. * factor,
        300. * factor,
        18. * factor,
        [19, 26, 38, 245],
    );
    rounded(
        &mut pixmap,
        x + 20. * factor,
        y + 128. * factor,
        480. * factor,
        58. * factor,
        10. * factor,
        [0, 210, 185, 255],
    );
    rounded(
        &mut pixmap,
        x + 22. * factor,
        y + 130. * factor,
        476. * factor,
        54. * factor,
        8. * factor,
        [42, 51, 65, 255],
    );
    for (index, (baseline, font_size)) in [
        (56., 42.),
        (86., 18.),
        (109., 15.),
        (165., 18.),
        (212., 14.),
        (250., 15.),
    ]
    .into_iter()
    .enumerate()
    {
        let text = lines.get(index).map(String::as_str).unwrap_or_default();
        let color = if index == 5 {
            [240, 190, 95, 255]
        } else {
            [235, 240, 250, 255]
        };
        if index == 5 && text.chars().count() > 54 {
            let chars = text.chars().collect::<Vec<_>>();
            for (line, chunk) in chars.chunks(54).take(2).enumerate() {
                draw_text(
                    &mut pixmap,
                    font,
                    &chunk.iter().collect::<String>(),
                    x + 26. * factor,
                    y + (baseline + line as f32 * 22.) * factor,
                    x + 495. * factor,
                    font_size * factor,
                    color,
                );
            }
        } else {
            draw_text(
                &mut pixmap,
                font,
                text,
                x + 26. * factor,
                y + baseline * factor,
                x + 495. * factor,
                font_size * factor,
                color,
            );
        }
    }
    let mut buffer =
        MemoryRenderBuffer::new(Fourcc::Argb8888, (w, h), scale, Transform::Normal, None);
    buffer
        .render()
        .draw(|data| {
            for (dst, src) in data.chunks_exact_mut(4).zip(pixmap.data().chunks_exact(4)) {
                dst.copy_from_slice(&[src[2], src[1], src[0], src[3]]);
            }
            Ok::<Vec<Rectangle<i32, Buffer>>, ()>(vec![Rectangle::from_size((w, h).into())])
        })
        .ok()?;
    Some(View {
        lines,
        size,
        scale,
        buffer,
    })
}
pub(crate) fn push(
    renderer: &mut GlesRenderer,
    state: &LingxiState,
    output: &Output,
    id: OutputId,
    coordinates: &OutputGeometry,
    elements: &mut Vec<LingxiRenderElement>,
) {
    let size = (
        (coordinates.rect.size.w - 32).clamp(32, 520),
        (coordinates.rect.size.h - 32).clamp(32, 300),
    );
    let scale = (coordinates.scale.x.max(coordinates.scale.y).ceil() as i32).clamp(1, 4);
    let lines = state.native_lock_lines();
    let mut cache = state.scene_cache.native_lock.borrow_mut();
    if cache
        .views
        .get(&id)
        .is_none_or(|view| view.lines != lines || view.size != size || view.scale != scale)
    {
        if let Some(view) = panel(lines, size, scale, state.scene_cache.font.as_ref()) {
            cache.views.insert(id, view);
        } else {
            cache.views.remove(&id);
        }
    }
    if let Some(view) = cache.views.get(&id) {
        let location = coordinates
            .local_rectangle_to_physical(Rectangle::new(
                (
                    (coordinates.rect.size.w - size.0) / 2,
                    (coordinates.rect.size.h - size.1) / 2,
                )
                    .into(),
                size.into(),
            ))
            .loc
            .to_f64();
        if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            location,
            &view.buffer,
            None,
            None,
            None,
            Kind::Unspecified,
        ) {
            elements.push(LingxiRenderElement::Memory(element));
        }
    }
    if state.config.lock.background == LockBackground::Wallpaper {
        let dim = cache.dim.entry(id).or_insert_with(Id::new).clone();
        let alpha = state.config.lock.background_dim;
        elements.push(LingxiRenderElement::Solid(SolidColorRenderElement::new(
            dim,
            coordinates.local_rectangle_to_physical(Rectangle::from_size(coordinates.rect.size)),
            state.session_lock.epoch as usize,
            [0., 0., 0., alpha],
            Kind::Unspecified,
        )));
        super::wallpaper::push(state, output, id, elements);
    }
    // This base is present even if fonts, image decoding or the UI buffer fail.
    elements.push(LingxiRenderElement::Solid(SolidColorRenderElement::new(
        state.scene_cache.lock_ids.last().unwrap().clone(),
        coordinates.local_rectangle_to_physical(Rectangle::from_size(coordinates.rect.size)),
        state.session_lock.epoch as usize,
        [0.094, 0.11, 0.14, 1.],
        Kind::Unspecified,
    )));
}
