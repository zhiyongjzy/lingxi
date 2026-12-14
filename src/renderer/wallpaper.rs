//! Renderer-owned texture cache and output-local wallpaper geometry.
use crate::{
    compositor::{LingxiState, outputs::OutputId},
    config::wallpaper::WallpaperMode,
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            ContextId, Frame, ImportMem, Renderer,
            element::{Element, Id, Kind, RenderElement, solid::SolidColorRenderElement},
            gles::{GlesRenderer, GlesTexture},
            utils::{CommitCounter, DamageSet, OpaqueRegions},
        },
    },
    output::Output,
    utils::{Buffer, Physical, Rectangle, Scale, Size, Transform},
};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct WallpaperCache {
    context: Option<ContextId<GlesTexture>>,
    textures: HashMap<u64, GlesTexture>,
    failures: HashMap<u64, String>,
    retry_epoch: u64,
}
#[cfg(test)]
impl WallpaperCache {
    pub(crate) fn texture_count(&self) -> usize {
        self.textures.len()
    }
}
/// All backends call this before capture/scene construction. Only this stage
/// imports images and publishes candidates, never the immutable scene builder.
pub(crate) fn prepare(renderer: &mut GlesRenderer, state: &mut LingxiState) {
    let cache = &mut state.scene_cache.wallpaper;
    let context = renderer.context_id();
    let context_changed = cache.context.as_ref() != Some(&context);
    if context_changed {
        cache.context = Some(context);
        cache.textures.clear();
        cache.failures.clear();
        for binding in state.wallpapers.bindings.values_mut() {
            binding.commit += 1;
        }
    }
    if cache.retry_epoch != state.wallpapers.retry_epoch {
        cache.retry_epoch = state.wallpapers.retry_epoch;
        cache.failures.clear();
    }
    let images = state.wallpapers.images();
    cache
        .textures
        .retain(|id, _| images.iter().any(|i| i.id == *id));
    cache
        .failures
        .retain(|id, _| images.iter().any(|i| i.id == *id));
    let mut results = HashMap::new();
    for image in images {
        if !cache.textures.contains_key(&image.id) && !cache.failures.contains_key(&image.id) {
            match renderer.import_memory(
                &image.rgba,
                Fourcc::Abgr8888,
                (image.width as i32, image.height as i32).into(),
                false,
            ) {
                Ok(texture) => {
                    cache.textures.insert(image.id, texture);
                }
                Err(error) => {
                    tracing::warn!(path = %image.path.display(), %error, "Wallpaper upload failed");
                    cache.failures.insert(image.id, error.to_string());
                }
            }
        }
        results.insert(
            image.id,
            cache.failures.get(&image.id).cloned().map_or(Ok(()), Err),
        );
    }
    let changed = state.wallpapers.uploaded(&results);
    // Drop displaced textures immediately rather than keeping them until the
    // next event; an idle desktop may not have a subsequent event for a while.
    let retained = state.wallpapers.images();
    cache
        .textures
        .retain(|id, _| retained.iter().any(|i| i.id == *id));
    if changed || (context_changed && !retained.is_empty()) {
        state.mark_dirty();
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Placement {
    pub src: Rectangle<f64, Buffer>,
    pub dst: Rectangle<i32, Physical>,
}
/// Work in output pixels, after output rotation. Origin/scale never leak from
/// the global desktop into the image source crop or physical destination.
pub(crate) fn placement(
    image: (u32, u32),
    size: Size<i32, Physical>,
    mode: WallpaperMode,
) -> Placement {
    let (iw, ih) = (f64::from(image.0), f64::from(image.1));
    let (w, h) = (f64::from(size.w), f64::from(size.h));
    let full = Rectangle::from_size((iw, ih).into());
    match mode {
        WallpaperMode::Stretch => Placement {
            src: full,
            dst: Rectangle::from_size(size),
        },
        WallpaperMode::Fill => {
            let scale = (w / iw).max(h / ih);
            let (sw, sh) = (w / scale, h / scale);
            Placement {
                src: Rectangle::new(((iw - sw) / 2., (ih - sh) / 2.).into(), (sw, sh).into()),
                dst: Rectangle::from_size(size),
            }
        }
        WallpaperMode::Fit => {
            let scale = (w / iw).min(h / ih);
            let dw = ((iw * scale).round() as i32).clamp(1, size.w);
            let dh = ((ih * scale).round() as i32).clamp(1, size.h);
            Placement {
                src: full,
                dst: Rectangle::new(
                    ((size.w - dw) / 2, (size.h - dh) / 2).into(),
                    (dw, dh).into(),
                ),
            }
        }
        WallpaperMode::Center => {
            let dw = (image.0 as i32).min(size.w);
            let dh = (image.1 as i32).min(size.h);
            Placement {
                src: Rectangle::new(
                    ((iw - f64::from(dw)) / 2., (ih - f64::from(dh)) / 2.).into(),
                    (f64::from(dw), f64::from(dh)).into(),
                ),
                dst: Rectangle::new(
                    ((size.w - dw) / 2, (size.h - dh) / 2).into(),
                    (dw, dh).into(),
                ),
            }
        }
    }
}

pub(crate) fn push(
    state: &LingxiState,
    output: &Output,
    id: OutputId,
    elements: &mut Vec<super::elements::LingxiRenderElement>,
) {
    let Some(binding) = state.wallpapers.bindings.get(&id) else {
        return;
    };
    let Some(mode) = output.current_mode() else {
        return;
    };
    let size = output.current_transform().transform_size(mode.size);
    if size.w <= 0 || size.h <= 0 {
        return;
    }
    if let Some(image) = &binding.active {
        let cache = &state.scene_cache.wallpaper;
        if let (Some(texture), Some(context)) =
            (cache.textures.get(&image.id), cache.context.as_ref())
        {
            let area = placement((image.width, image.height), size, binding.style.mode);
            elements.push(super::elements::LingxiRenderElement::Wallpaper(
                WallpaperElement {
                    texture: texture.clone(),
                    context: context.clone(),
                    id: binding.image_id.clone(),
                    commit: binding.commit.into(),
                    area,
                    opaque: image.opaque,
                },
            ));
        }
    }
    let [r, g, b] = binding.style.color;
    elements.push(super::elements::LingxiRenderElement::Solid(
        SolidColorRenderElement::new(
            binding.color_id.clone(),
            Rectangle::from_size(size),
            binding.commit,
            [r, g, b, 1.],
            Kind::Unspecified,
        ),
    ));
}

/// An immutable scene snapshot with exact output-pixel geometry. Image and
/// style revisions share stable per-output IDs with normal damage tracking.
pub struct WallpaperElement {
    texture: GlesTexture,
    context: ContextId<GlesTexture>,
    id: Id,
    commit: CommitCounter,
    area: Placement,
    opaque: bool,
}
impl Element for WallpaperElement {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.commit
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        self.area.src
    }
    fn geometry(&self, _: Scale<f64>) -> Rectangle<i32, Physical> {
        self.area.dst
    }
    fn damage_since(
        &self,
        _: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        if commit == Some(self.commit) {
            DamageSet::default()
        } else {
            DamageSet::from_slice(&[Rectangle::from_size(self.area.dst.size)])
        }
    }
    fn opaque_regions(&self, _: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        if self.opaque {
            OpaqueRegions::from_slice(&[Rectangle::from_size(self.area.dst.size)])
        } else {
            OpaqueRegions::default()
        }
    }
}
impl RenderElement<GlesRenderer> for WallpaperElement {
    fn draw(
        &self,
        frame: &mut <GlesRenderer as smithay::backend::renderer::RendererSuper>::Frame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque: &[Rectangle<i32, Physical>],
    ) -> Result<(), smithay::backend::renderer::gles::GlesError> {
        assert_eq!(
            frame.context_id(),
            self.context,
            "Wallpaper texture belongs to a different context"
        );
        Frame::render_texture_from_to(
            frame,
            &self.texture,
            src,
            dst,
            damage,
            opaque,
            Transform::Normal,
            1.,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modes_crop_and_center_in_output_pixels() {
        let size = (200, 200).into();
        let fill = placement((400, 200), size, WallpaperMode::Fill);
        assert_eq!(
            fill.src,
            Rectangle::new((100., 0.).into(), (200., 200.).into())
        );
        assert_eq!(fill.dst, Rectangle::from_size(size));
        let fit = placement((400, 200), size, WallpaperMode::Fit);
        assert_eq!(fit.dst, Rectangle::new((0, 50).into(), (200, 100).into()));
        let center = placement((100, 300), size, WallpaperMode::Center);
        assert_eq!(
            center.src,
            Rectangle::new((0., 50.).into(), (100., 200.).into())
        );
        assert_eq!(
            center.dst,
            Rectangle::new((50, 0).into(), (100, 200).into())
        );
        let stretch = placement((400, 200), size, WallpaperMode::Stretch);
        assert_eq!(stretch.src, Rectangle::from_size((400., 200.).into()));
        assert_eq!(stretch.dst, Rectangle::from_size(size));
    }
}
