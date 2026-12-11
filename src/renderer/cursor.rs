//! Shared software cursor renderer and theme cache, independent of backend/seat policy.
use crate::{compositor::LingxiState, renderer::elements::LingxiRenderElement};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                surface::render_elements_from_surface_tree,
            },
            gles::GlesRenderer,
        },
    },
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    output::Output,
    utils::{Buffer, Logical, Point, Rectangle, Scale, Transform},
    wayland::compositor::with_states,
};
use std::{collections::HashMap, time::Duration};

pub struct CursorFrame {
    buffer: MemoryRenderBuffer,
    hotspot: Point<i32, Logical>,
    delay_ms: u64,
}
struct CursorFrames {
    frames: Vec<CursorFrame>,
    duration_ms: u64,
}
impl CursorFrames {
    fn frame_index(&self, elapsed: Duration) -> usize {
        if self.frames.len() == 1 {
            return 0;
        }
        let mut position = (elapsed.as_millis() % u128::from(self.duration_ms)) as u64;
        for (index, frame) in self.frames.iter().enumerate() {
            if position < frame.delay_ms {
                return index;
            }
            position -= frame.delay_ms;
        }
        0
    }

    fn next_frame_delay(&self, elapsed: Duration) -> Option<Duration> {
        if self.frames.len() <= 1 {
            return None;
        }
        let position = (elapsed.as_millis() % u128::from(self.duration_ms)) as u64;
        let mut end = 0;
        for frame in &self.frames {
            end += frame.delay_ms;
            if position < end {
                // Account for sub-millisecond phase; never schedule the same
                // already-processed frame boundary repeatedly.
                let cycle = elapsed.as_millis() / u128::from(self.duration_ms);
                let boundary = Duration::from_millis(
                    (cycle * u128::from(self.duration_ms) + u128::from(end)) as u64,
                );
                return Some(boundary.saturating_sub(elapsed));
            }
        }
        None
    }
}
pub struct CursorThemeCache {
    theme: xcursor::CursorTheme,
    images: HashMap<(CursorIcon, u32), CursorFrames>,
    active: Option<((CursorIcon, u32), Duration, usize)>,
}
impl Default for CursorThemeCache {
    fn default() -> Self {
        let name = std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "Adwaita".into());
        Self {
            theme: xcursor::CursorTheme::load(&name),
            images: HashMap::new(),
            active: None,
        }
    }
}
impl CursorThemeCache {
    fn ensure(&mut self, icon: CursorIcon, size: u32) {
        if self.images.contains_key(&(icon, size)) {
            return;
        }
        let frames = self
            .load(icon, size)
            .or_else(|| self.load(CursorIcon::Default, size))
            .unwrap_or_else(|| CursorFrames {
                frames: vec![fallback_cursor()],
                duration_ms: 1,
            });
        self.images.insert((icon, size), frames);
    }
    fn load(&self, icon: CursorIcon, size: u32) -> Option<CursorFrames> {
        let path = std::iter::once(icon.name())
            .chain(icon.alt_names().iter().copied())
            .find_map(|name| self.theme.load_icon(name))?;
        let content = std::fs::read(path).ok()?;
        let images = xcursor::parser::parse_xcursor(&content)?;
        let chosen = images
            .iter()
            .min_by_key(|image| {
                let diff = i64::from(image.size) - i64::from(size);
                if diff >= 0 { diff } else { -diff + 1000 }
            })?
            .size;
        let mut frames = Vec::new();
        for image in images.iter().filter(|image| image.size == chosen) {
            let width = i32::try_from(image.width).ok()?;
            let height = i32::try_from(image.height).ok()?;
            if width <= 0 || height <= 0 {
                return None;
            }
            let mut buffer = MemoryRenderBuffer::new(
                Fourcc::Argb8888,
                (width, height),
                1,
                Transform::Normal,
                None,
            );
            buffer
                .render()
                .draw(|pixels| {
                    for (target, source) in pixels
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(image.pixels_rgba.as_chunks::<4>().0.iter())
                    {
                        target.copy_from_slice(&[source[2], source[1], source[0], source[3]]);
                    }
                    Ok::<_, ()>(vec![Rectangle::<i32, Buffer>::from_size(
                        (width, height).into(),
                    )])
                })
                .ok()?;
            frames.push(CursorFrame {
                buffer,
                hotspot: (image.xhot as i32, image.yhot as i32).into(),
                delay_ms: u64::from(image.delay.max(1)),
            });
        }
        let duration_ms = frames.iter().map(|frame| frame.delay_ms).sum();
        Some(CursorFrames {
            frames,
            duration_ms,
        })
    }
    /// Advance only when the selected animation frame changes; static cursors stay idle.
    pub fn tick(&mut self, status: &CursorImageStatus, size: u32, now: Duration) -> bool {
        let CursorImageStatus::Named(icon) = status else {
            self.active = None;
            return false;
        };
        self.ensure(*icon, size);
        let key = (*icon, size);
        let (start, old) = self
            .active
            .filter(|(active, _, _)| *active == key)
            .map(|(_, start, old)| (start, old))
            .unwrap_or((now, 0));
        let index = self.images[&key].frame_index(now.saturating_sub(start));
        self.active = Some((key, start, index));
        index != old
    }

    pub fn next_frame_delay(&self, now: Duration) -> Option<Duration> {
        let (key, start, _) = self.active?;
        self.images
            .get(&key)?
            .next_frame_delay(now.saturating_sub(start))
    }
    fn frame(&mut self, icon: CursorIcon, size: u32, now: Duration) -> &CursorFrame {
        self.tick(&CursorImageStatus::Named(icon), size, now);
        let index = self.active.map(|(_, _, index)| index).unwrap_or(0);
        &self.images[&(icon, size)].frames[index]
    }
}

pub fn push_cursor(
    renderer: &mut GlesRenderer,
    state: &LingxiState,
    output: &Output,
    elements: &mut Vec<LingxiRenderElement>,
) {
    push_cursor_at(renderer, state, output, None, elements);
}
pub(crate) fn push_cursor_at(
    renderer: &mut GlesRenderer,
    state: &LingxiState,
    output: &Output,
    origin: Option<Point<i32, Logical>>,
    elements: &mut Vec<LingxiRenderElement>,
) {
    let Some(geometry) = state.space.output_geometry(output) else {
        return;
    };
    if !geometry.to_f64().contains(state.pointer_location) {
        return;
    }
    let location = state.pointer_location - origin.unwrap_or(geometry.loc).to_f64();
    let scale = Scale::from(output.current_scale().fractional_scale());
    match state.effective_cursor() {
        CursorImageStatus::Hidden => {}
        CursorImageStatus::Named(icon) => {
            let mut cache = state.scene_cache.cursor.borrow_mut();
            let frame = cache.frame(
                icon,
                state.config.general.cursor_size,
                state.start_time.elapsed(),
            );
            let position = (location - frame.hotspot.to_f64()).to_physical(scale);
            match MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                position,
                &frame.buffer,
                None,
                None,
                None,
                Kind::Cursor,
            ) {
                Ok(element) => elements.push(LingxiRenderElement::Memory(element)),
                Err(error) => tracing::warn!("cursor import failed: {error}"),
            }
        }
        CursorImageStatus::Surface(surface) => {
            let hotspot = with_states(&surface, |states| {
                states
                    .data_map
                    .get::<CursorImageSurfaceData>()
                    .map(|data| data.lock().unwrap().hotspot)
                    .unwrap_or_default()
            });
            let position = (location - hotspot.to_f64()).to_physical_precise_round(scale);
            elements.extend(
                render_elements_from_surface_tree(
                    renderer,
                    &surface,
                    position,
                    scale,
                    1.0,
                    Kind::Cursor,
                )
                .into_iter()
                .map(LingxiRenderElement::Surface),
            );
        }
    }
}

fn fallback_cursor() -> CursorFrame {
    let mut buffer =
        MemoryRenderBuffer::new(Fourcc::Argb8888, (24, 24), 1, Transform::Normal, None);
    buffer
        .render()
        .draw(|pixels| {
            pixels.fill(0);
            for y in 0..18usize {
                for x in 0..=(y / 2).min(8) {
                    let index = (y * 24 + x) * 4;
                    let color = if x == 0 || x == (y / 2).min(8) {
                        0
                    } else {
                        255
                    };
                    pixels[index..index + 4].copy_from_slice(&[color, color, color, 255]);
                }
            }
            Ok::<_, ()>(vec![Rectangle::<i32, Buffer>::from_size((24, 24).into())])
        })
        .unwrap();
    CursorFrame {
        buffer,
        hotspot: (0, 0).into(),
        delay_ms: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn animation_uses_frame_delays_and_static_cursors_stay_idle() {
        let frames = CursorFrames {
            frames: vec![fallback_cursor(), fallback_cursor()],
            duration_ms: 40,
        };
        let mut frames = frames;
        frames.frames[0].delay_ms = 10;
        frames.frames[1].delay_ms = 30;
        for (time, expected) in [(0, 0), (9, 0), (10, 1), (39, 1), (40, 0)] {
            assert_eq!(frames.frame_index(Duration::from_millis(time)), expected);
        }
        assert_eq!(
            frames.next_frame_delay(Duration::ZERO),
            Some(Duration::from_millis(10))
        );
        assert_eq!(
            frames.next_frame_delay(Duration::from_micros(9_500)),
            Some(Duration::from_micros(500))
        );
        assert_eq!(
            frames.next_frame_delay(Duration::from_millis(10)),
            Some(Duration::from_millis(30))
        );
        assert_eq!(
            frames.next_frame_delay(Duration::from_millis(40)),
            Some(Duration::from_millis(10))
        );
        let mut cache = CursorThemeCache::default();
        assert!(!cache.tick(
            &CursorImageStatus::Named(CursorIcon::Text),
            24,
            Duration::ZERO
        ));
        assert!(!cache.tick(
            &CursorImageStatus::Named(CursorIcon::Text),
            24,
            Duration::from_secs(1)
        ));
        assert!(cache.images.contains_key(&(CursorIcon::Text, 24)));
        assert_eq!(cache.next_frame_delay(Duration::from_secs(1)), None);
    }
}
