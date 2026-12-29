//! Cached transient feedback, rasterized at each output's physical scale.
use super::{
    elements::LingxiRenderElement,
    text::{Font, draw_text},
};
use crate::{
    compositor::{LingxiState, geometry::OutputGeometry, outputs::OutputId},
    osd::{Content, Kind, View},
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Kind as ElementKind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            },
            gles::GlesRenderer,
        },
    },
    output::Output,
    utils::{Buffer, Logical, Rectangle, Transform},
};
use std::collections::HashMap;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform as SkiaTransform};

#[derive(PartialEq)]
struct Key {
    kind: Kind,
    content: Content,
    size: (i32, i32),
    scale: u64,
}
struct Cached {
    key: Key,
    buffer: MemoryRenderBuffer,
}
#[derive(Default)]
pub(crate) struct Cache {
    views: HashMap<OutputId, Cached>,
    pub rasterizations: u64,
}
impl Cache {
    pub fn retain_outputs(&mut self, active: &[OutputId]) {
        self.views.retain(|id, _| active.contains(id));
    }
}
pub(crate) fn rectangle(state: &LingxiState, output: &Output) -> Option<Rectangle<i32, Logical>> {
    let geometry = state.space.output_geometry(output)?;
    if geometry.size.w < 140 || geometry.size.h < 100 {
        return None;
    }
    let width = 320.min(geometry.size.w - 24);
    let height = 80;
    let bottom = 80.min((geometry.size.h - height) / 2);
    Some(Rectangle::new(
        (
            geometry.loc.x + (geometry.size.w - width) / 2,
            geometry.loc.y + geometry.size.h - height - bottom,
        )
            .into(),
        (width, height).into(),
    ))
}
fn rounded(
    pixmap: &mut Pixmap,
    rect: (f32, f32, f32, f32),
    radius: f32,
    color: [u8; 4],
    transform: SkiaTransform,
) {
    let (x, y, w, h) = rect;
    let mut path = PathBuilder::new();
    path.move_to(x + radius, y);
    path.line_to(x + w - radius, y);
    path.quad_to(x + w, y, x + w, y + radius);
    path.line_to(x + w, y + h - radius);
    path.quad_to(x + w, y + h, x + w - radius, y + h);
    path.line_to(x + radius, y + h);
    path.quad_to(x, y + h, x, y + h - radius);
    path.line_to(x, y + radius);
    path.quad_to(x, y, x + radius, y);
    path.close();
    if let Some(path) = path.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
        paint.anti_alias = true;
        pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
    }
}
fn icon(pixmap: &mut Pixmap, view: &View, transform: SkiaTransform, color: [u8; 4]) {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint.anti_alias = true;
    let mut path = PathBuilder::new();
    match view.kind {
        Kind::Volume => {
            path.move_to(23., 30.);
            path.line_to(29., 30.);
            path.line_to(38., 23.);
            path.line_to(38., 45.);
            path.line_to(29., 38.);
            path.line_to(23., 38.);
            path.close();
            if let Some(path) = path.finish() {
                pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
            }
            path = PathBuilder::new();
            path.move_to(43., 27.);
            path.quad_to(51., 34., 43., 41.);
            path.move_to(48., 22.);
            path.quad_to(61., 34., 48., 46.);
        }
        Kind::Microphone => {
            rounded(pixmap, (32., 21., 10., 22.), 5., color, transform);
            path.move_to(26., 34.);
            path.quad_to(26., 49., 37., 49.);
            path.quad_to(48., 49., 48., 34.);
            path.move_to(37., 49.);
            path.line_to(37., 56.);
            path.move_to(30., 56.);
            path.line_to(44., 56.);
        }
        Kind::Brightness => {
            if let Some(circle) = PathBuilder::from_circle(37., 35., 8.) {
                pixmap.stroke_path(
                    &circle,
                    &paint,
                    &Stroke {
                        width: 2.,
                        ..Default::default()
                    },
                    transform,
                    None,
                );
            }
            for ray in 0..8 {
                let angle = ray as f32 * std::f32::consts::FRAC_PI_4;
                let (y, x) = angle.sin_cos();
                path.move_to(37. + x * 12., 35. + y * 12.);
                path.line_to(37. + x * 17., 35. + y * 17.);
            }
        }
    }
    if let Some(path) = path.finish() {
        pixmap.stroke_path(
            &path,
            &paint,
            &Stroke {
                width: 2.,
                ..Default::default()
            },
            transform,
            None,
        );
    }
    if matches!(
        view.content,
        Content::Level { muted: true, .. } | Content::Unavailable
    ) {
        let mut path = PathBuilder::new();
        path.move_to(22., 20.);
        path.line_to(54., 53.);
        paint.set_color_rgba8(241, 139, 126, 255);
        if let Some(path) = path.finish() {
            pixmap.stroke_path(
                &path,
                &paint,
                &Stroke {
                    width: 3.,
                    ..Default::default()
                },
                transform,
                None,
            );
        }
    }
}
fn paint(view: &View, key: &Key, font: Option<&Font>) -> Option<MemoryRenderBuffer> {
    let scale = f64::from_bits(key.scale) as f32;
    let width = key.size.0 as f32;
    let size = (
        (width * scale).round() as u32,
        (key.size.1 as f32 * scale).round() as u32,
    );
    let mut pixmap = Pixmap::new(size.0, size.1)?;
    let transform = SkiaTransform::from_scale(scale, scale);
    rounded(
        &mut pixmap,
        (0., 0., width, 80.),
        12.,
        [26, 31, 42, 247],
        transform,
    );
    let accent = if matches!(view.content, Content::Level { muted: false, .. }) {
        [0, 215, 190, 255]
    } else {
        [145, 157, 172, 255]
    };
    icon(&mut pixmap, view, transform, accent);
    let label = match view.kind {
        Kind::Volume => "Volume",
        Kind::Microphone => "Microphone",
        Kind::Brightness => "Brightness",
    };
    let value = match view.content {
        Content::Level {
            percent,
            muted: false,
        } => format!("{percent}%"),
        Content::Level { muted: true, .. } => "Muted".into(),
        Content::Unavailable => "Unavailable".into(),
    };
    let right = (width - 112.).max(120.);
    draw_text(
        &mut pixmap,
        font,
        label,
        72. * scale,
        34. * scale,
        (right - 8.) * scale,
        16. * scale,
        [235, 240, 250, 255],
    );
    let value_size = if view.content == Content::Unavailable {
        13.
    } else {
        15.
    };
    draw_text(
        &mut pixmap,
        font,
        &value,
        right * scale,
        34. * scale,
        (width - 16.) * scale,
        value_size * scale,
        accent,
    );
    let bar_width = width - 90.;
    rounded(
        &mut pixmap,
        (72., 52., bar_width, 6.),
        3.,
        [62, 72, 86, 255],
        transform,
    );
    if let Content::Level { percent, .. } = view.content {
        let filled = bar_width * f32::from(percent.min(100)) / 100.;
        if filled > 0. {
            rounded(
                &mut pixmap,
                (72., 52., filled, 6.),
                3_f32.min(filled / 2.),
                accent,
                transform,
            );
        }
    }
    let mut buffer = MemoryRenderBuffer::new(
        Fourcc::Argb8888,
        (size.0 as i32, size.1 as i32),
        1,
        Transform::Normal,
        None,
    );
    buffer
        .render()
        .draw(|data| {
            for (dst, src) in data.chunks_exact_mut(4).zip(pixmap.data().chunks_exact(4)) {
                dst.copy_from_slice(&[src[2], src[1], src[0], src[3]]);
            }
            Ok::<Vec<Rectangle<i32, Buffer>>, ()>(vec![Rectangle::from_size(
                (size.0 as i32, size.1 as i32).into(),
            )])
        })
        .ok()?;
    Some(buffer)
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
    let Some(view) = state
        .osd
        .view
        .as_ref()
        .filter(|view| view.output == Some(id))
    else {
        return;
    };
    let (Some(geometry), Some(rect)) = (
        OutputGeometry::new(&state.space, output),
        rectangle(state, output),
    ) else {
        return;
    };
    let key = Key {
        kind: view.kind,
        content: view.content,
        size: (rect.size.w, rect.size.h),
        scale: geometry.scale.x.to_bits(),
    };
    let mut cache = state.scene_cache.osd.borrow_mut();
    if cache.views.get(&id).is_none_or(|cached| cached.key != key) {
        if let Some(buffer) = paint(view, &key, state.scene_cache.font.as_ref()) {
            cache.views.insert(id, Cached { key, buffer });
            cache.rasterizations += 1;
        }
    }
    if let Some(cached) = cache.views.get(&id) {
        let scale = geometry.scale.x;
        let source = Rectangle::<f64, Logical>::from_size(
            (
                (f64::from(rect.size.w) * scale).round(),
                (f64::from(rect.size.h) * scale).round(),
            )
                .into(),
        );
        if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            geometry.global_to_physical_float(rect.loc.to_f64()),
            &cached.buffer,
            None,
            Some(source),
            Some(rect.size),
            ElementKind::Unspecified,
        ) {
            elements.push(LingxiRenderElement::Memory(element));
        }
    }
}
