//! Output-local native login cards. Background uses the compositor GPU cache;
//! typing rasterizes only the small login card, never an entire 4K wallpaper.
use super::elements::LingxiRenderElement;
use crate::ui::painter::rounded;
use crate::{
    compositor::{LingxiState, geometry::OutputGeometry, outputs::OutputId},
    login::greeter::{Focus, Greeter, Layout, Rect},
    ui::text::TextEngine,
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
use tiny_skia::Pixmap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Panel,
    Clock,
    Shutdown,
    Reboot,
}
#[derive(Debug, PartialEq)]
struct Key {
    value: String,
    size: (i32, i32),
    scale: i32,
}
struct View {
    key: Key,
    buffer: MemoryRenderBuffer,
}
#[derive(Default)]
pub(crate) struct Cache {
    views: HashMap<(OutputId, Part), View>,
    dim: HashMap<OutputId, Id>,
    text: Option<TextEngine>,
}
impl Cache {
    pub fn retain_outputs(&mut self, ids: &[OutputId]) {
        self.views.retain(|(id, _), _| ids.contains(id));
        self.dim.retain(|id, _| ids.contains(id));
    }
}
fn text(
    engine: &mut TextEngine,
    p: &mut Pixmap,
    value: &str,
    rect: (f32, f32, f32, f32),
    size: f32,
    color: [u8; 4],
    bold: bool,
    center: bool,
    f: f32,
) {
    let (x, y, w, h) = rect;
    engine.draw_aligned(
        p,
        value,
        (
            (x * f).round() as i32,
            (y * f).round() as i32,
            (w * f).round() as i32,
            (h * f).round() as i32,
        ),
        size * f,
        (size + 5.) * f,
        color,
        bold,
        if center {
            Some(cosmic_text::Align::Center)
        } else {
            None
        },
    );
}
fn avatar(p: &mut Pixmap, g: &Greeter, f: f32) {
    let radius = 36. * f;
    let cx = 192. * f;
    let cy = 96. * f;
    crate::ui::painter::circle(p, cx, cy, radius, [37, 72, 89, 255]);
    let Some(image) = &g.avatar else {
        return;
    };
    let side = (radius * 2.).round().max(1.) as u32;
    let square = image.width().min(image.height());
    let image = image::imageops::crop_imm(
        image.as_ref(),
        (image.width() - square) / 2,
        (image.height() - square) / 2,
        square,
        square,
    )
    .to_image();
    let image = image::imageops::resize(&image, side, side, image::imageops::FilterType::Triangle);
    let (x, y) = ((cx - radius).round() as i32, (cy - radius).round() as i32);
    let width = p.width() as i32;
    let height = p.height() as i32;
    for py in 0..side as i32 {
        for px in 0..side as i32 {
            let (tx, ty) = (x + px, y + py);
            if tx < 0 || ty < 0 || tx >= width || ty >= height {
                continue;
            }
            let coverage = (radius + 0.5
                - ((px as f32 + 0.5 - radius).powi(2) + (py as f32 + 0.5 - radius).powi(2)).sqrt())
            .clamp(0., 1.);
            let src = image.get_pixel(px as u32, py as u32).0;
            let alpha = (src[3] as f32 * coverage).round() as u16;
            let at = ((ty * width + tx) * 4) as usize;
            let target = &mut p.data_mut()[at..at + 4];
            for ch in 0..3 {
                target[ch] = ((src[ch] as u16 * alpha + target[ch] as u16 * (255 - alpha) + 127)
                    / 255) as u8;
            }
            target[3] = (alpha + target[3] as u16 * (255 - alpha) / 255) as u8;
        }
    }
}
fn panel(engine: &mut TextEngine, p: &mut Pixmap, g: &Greeter, f: f32) {
    rounded(p, 0., 0., 384. * f, 400. * f, 18. * f, [65, 79, 94, 210]);
    rounded(p, f, f, 382. * f, 398. * f, 17. * f, [21, 29, 41, 246]);
    let fg = [237, 243, 247, 255];
    let subdued = [174, 187, 201, 255];
    let accent = [68, 212, 190, 255];
    text(
        engine,
        p,
        "灵犀",
        (24., 16., 336., 42.),
        26.,
        fg,
        true,
        true,
        f,
    );
    if let Some(power) = g.confirmation {
        text(
            engine,
            p,
            if power == lingxi_login_protocol::Power::Shutdown {
                "关闭计算机？"
            } else {
                "重新启动？"
            },
            (24., 98., 336., 40.),
            24.,
            fg,
            true,
            true,
            f,
        );
        text(
            engine,
            p,
            "未保存的工作可能丢失。系统会检查其他会话和电源策略。",
            (32., 158., 320., 66.),
            16.,
            subdued,
            false,
            false,
            f,
        );
        for (x, label, focus) in [(24., "取消", Focus::Cancel), (202., "确认", Focus::Confirm)]
        {
            let color = if g.focus == focus {
                accent
            } else {
                [63, 80, 95, 255]
            };
            rounded(p, x * f, 244. * f, 158. * f, 44. * f, 8. * f, color);
            text(
                engine,
                p,
                label,
                (x, 252., 158., 30.),
                16.,
                [10, 30, 37, 255],
                true,
                true,
                f,
            );
        }
        return;
    }
    avatar(p, g, f);
    if g.avatar.is_none() {
        let initial = g
            .username
            .chars()
            .next()
            .unwrap_or('用')
            .to_uppercase()
            .collect::<String>();
        text(
            engine,
            p,
            &initial,
            (150., 75., 84., 46.),
            32.,
            fg,
            true,
            true,
            f,
        );
    }
    text(
        engine,
        p,
        &g.username,
        (24., 136., 336., 30.),
        18.,
        fg,
        true,
        true,
        f,
    );
    let input_focus = g.focus == Focus::Password && g.editable();
    rounded(
        p,
        24. * f,
        182. * f,
        336. * f,
        46. * f,
        9. * f,
        if input_focus {
            accent
        } else {
            [80, 95, 111, 255]
        },
    );
    rounded(
        p,
        26. * f,
        184. * f,
        332. * f,
        42. * f,
        7. * f,
        [39, 50, 65, 255],
    );
    let input = g.displayed_input();
    text(
        engine,
        p,
        if input.is_empty() { g.hint() } else { &input },
        (36., 192., 312., 30.),
        16.,
        if input.is_empty() { subdued } else { fg },
        false,
        false,
        f,
    );
    let busy = !g.editable();
    let button = if busy { [38, 93, 99, 255] } else { accent };
    rounded(
        p,
        24. * f,
        244. * f,
        336. * f,
        44. * f,
        8. * f,
        if g.focus == Focus::Submit {
            [137, 235, 218, 255]
        } else {
            button
        },
    );
    text(
        engine,
        p,
        if busy { g.hint() } else { "登录" },
        (32., 252., 320., 30.),
        16.,
        if busy { fg } else { [9, 32, 38, 255] },
        true,
        true,
        f,
    );
    text(
        engine,
        p,
        if g.feedback.is_empty() {
            "Enter 登录 · Esc 清空或取消"
        } else {
            &g.feedback
        },
        (24., 304., 336., 48.),
        14.,
        if g.feedback.is_empty() {
            subdued
        } else {
            [244, 190, 116, 255]
        },
        false,
        false,
        f,
    );
    text(
        engine,
        p,
        &format!("键盘：{}", g.layout),
        (24., 354., 336., 24.),
        13.,
        subdued,
        false,
        true,
        f,
    );
    if g.caps_lock {
        text(
            engine,
            p,
            "Caps Lock 已开启",
            (24., 376., 336., 22.),
            13.,
            [246, 196, 110, 255],
            true,
            true,
            f,
        );
    }
}
fn make_buffer(p: Pixmap, scale: i32) -> Option<MemoryRenderBuffer> {
    let size = (p.width() as i32, p.height() as i32);
    let mut buffer =
        MemoryRenderBuffer::new(Fourcc::Argb8888, size, scale, Transform::Normal, None);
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
fn part(
    cache: &mut Cache,
    renderer: &mut GlesRenderer,
    g: &Greeter,
    id: OutputId,
    coordinates: &OutputGeometry,
    part: Part,
    rect: Rect,
    factor: f32,
    elements: &mut Vec<LingxiRenderElement>,
) {
    let scale = (coordinates.scale.x.max(coordinates.scale.y).ceil() as i32).clamp(1, 4);
    let size = (rect.w.round().max(1.) as i32, rect.h.round().max(1.) as i32);
    let value = match part {
        Part::Panel => g.revision.to_string(),
        Part::Clock => format!("{} {}", g.clock, g.date),
        Part::Shutdown | Part::Reboot => {
            format!("{:?} {:?} {:?}", g.focus, g.phase, g.confirmation)
        }
    };
    let key = Key { value, size, scale };
    if cache.views.get(&(id, part)).is_none_or(|v| v.key != key) {
        if cache.text.is_none() {
            cache.text = Some(TextEngine::load());
        }
        let Some(mut pixmap) = Pixmap::new((size.0 * scale) as u32, (size.1 * scale) as u32) else {
            return;
        };
        let engine = cache.text.as_mut().unwrap();
        let f = factor * scale as f32;
        match part {
            Part::Panel => panel(engine, &mut pixmap, g, f),
            Part::Clock => {
                rounded(
                    &mut pixmap,
                    0.,
                    0.,
                    220. * f,
                    86. * f,
                    14. * f,
                    [20, 28, 39, 175],
                );
                text(
                    engine,
                    &mut pixmap,
                    &g.clock,
                    (0., 0., 220., 62.),
                    48.,
                    [246, 249, 252, 255],
                    false,
                    true,
                    f,
                );
                text(
                    engine,
                    &mut pixmap,
                    &g.date,
                    (0., 62., 220., 24.),
                    16.,
                    [224, 232, 240, 255],
                    false,
                    true,
                    f,
                );
            }
            Part::Shutdown | Part::Reboot => {
                let focus = if part == Part::Shutdown {
                    Focus::Shutdown
                } else {
                    Focus::Reboot
                };
                let width = size.0 as f32 / factor;
                let height = size.1 as f32 / factor;
                rounded(
                    &mut pixmap,
                    0.,
                    0.,
                    width * f,
                    height * f,
                    8. * f,
                    if g.focus == focus {
                        [60, 105, 112, 245]
                    } else {
                        [23, 32, 45, 230]
                    },
                );
                text(
                    engine,
                    &mut pixmap,
                    if part == Part::Shutdown {
                        "关机"
                    } else {
                        "重启"
                    },
                    (0., 11., width, height - 11.),
                    15.,
                    [230, 239, 245, 255],
                    false,
                    true,
                    f,
                );
            }
        }
        if let Some(buffer) = make_buffer(pixmap, scale) {
            cache.views.insert((id, part), View { key, buffer });
        } else {
            cache.views.remove(&(id, part));
        }
    }
    if let Some(view) = cache.views.get(&(id, part)) {
        let location = coordinates
            .local_rectangle_to_physical(Rectangle::new(
                (rect.x.round() as i32, rect.y.round() as i32).into(),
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
}
pub(crate) fn push(
    renderer: &mut GlesRenderer,
    state: &LingxiState,
    output: &Output,
    id: OutputId,
    coordinates: &OutputGeometry,
    elements: &mut Vec<LingxiRenderElement>,
) {
    let Some(g) = &state.greeter else {
        return;
    };
    let mut cache = state.scene_cache.greeter.borrow_mut();
    if Some(id) == state.outputs.primary_id() {
        let layout = Layout::scaled(
            coordinates.rect.size.w,
            coordinates.rect.size.h,
            g.appearance.ui_scale,
        );
        part(
            &mut cache,
            renderer,
            g,
            id,
            coordinates,
            Part::Panel,
            layout.card,
            layout.factor,
            elements,
        );
        let clock = Rect {
            x: (coordinates.rect.size.w as f32 - 220. * layout.factor) / 2.,
            y: if coordinates.rect.size.h < 600 {
                12.
            } else {
                40.
            },
            w: 220. * layout.factor,
            h: 86. * layout.factor,
        };
        part(
            &mut cache,
            renderer,
            g,
            id,
            coordinates,
            Part::Clock,
            clock,
            layout.factor,
            elements,
        );
        if g.confirmation.is_none() {
            part(
                &mut cache,
                renderer,
                g,
                id,
                coordinates,
                Part::Shutdown,
                layout.shutdown,
                layout.factor,
                elements,
            );
            part(
                &mut cache,
                renderer,
                g,
                id,
                coordinates,
                Part::Reboot,
                layout.reboot,
                layout.factor,
                elements,
            );
        }
    } else {
        cache.views.retain(|(output, _), _| *output != id);
    }
    let has_image = state
        .wallpapers
        .bindings
        .get(&id)
        .is_some_and(|b| b.active.is_some());
    if has_image {
        let alpha = g.appearance.background.dim;
        elements.push(LingxiRenderElement::Solid(SolidColorRenderElement::new(
            cache.dim.entry(id).or_insert_with(Id::new).clone(),
            coordinates.local_rectangle_to_physical(Rectangle::from_size(coordinates.rect.size)),
            alpha.to_bits() as usize,
            [0., 0., 0., alpha],
            Kind::Unspecified,
        )));
    }
    super::wallpaper::push(state, output, id, elements);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_login_card_rasterizes_without_any_password_pixels() {
        let mut g = Greeter::new(&crate::login::Options {
            preview: true,
            ..Default::default()
        })
        .unwrap();
        g.username = "jzy".into();
        g.password = lingxi_login_protocol::Secret::from_text("secret-only-fixture").unwrap();
        assert_eq!(g.displayed_input(), "●".repeat(19));
        let mut text = TextEngine::load();
        for scale in [1, 2] {
            let mut p = Pixmap::new(384 * scale, 400 * scale).unwrap();
            panel(&mut text, &mut p, &g, scale as f32);
            assert!(p.data().iter().any(|v| *v != 0));
            assert!(make_buffer(p, scale as i32).is_some());
        }
    }
}
