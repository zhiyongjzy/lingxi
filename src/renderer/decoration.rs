//! Window decoration identities and revisions, independent of client commits.
//!
//! Each output and independent window capture has its own surface history. The
//! bounded journal translates our commits back to the client's damage history;
//! a changed clip style or an expired entry conservatively damages that surface.
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use smithay::{
    backend::renderer::{
        element::{
            Element, Id, Kind, solid::SolidColorRenderElement, surface::WaylandSurfaceRenderElement,
        },
        gles::{GlesRenderer, GlesTexProgram},
        utils::CommitCounter,
    },
    utils::{Logical, Physical, Rectangle},
};

use super::elements::{LingxiRenderElement, RoundedWindowElement};
use crate::{
    compositor::{WindowId, geometry::OutputGeometry, outputs::OutputId},
    config::GeneralConfig,
};

const HISTORY_LIMIT: usize = 16;

#[derive(Clone, Copy, PartialEq)]
struct SurfaceSample {
    commit: CommitCounter,
    client: CommitCounter,
    radius: f32,
}

#[derive(Default)]
struct SurfaceHistory {
    commit: CommitCounter,
    samples: Arc<VecDeque<SurfaceSample>>,
}

impl SurfaceHistory {
    fn record(&mut self, client: CommitCounter, radius: f32) -> SurfaceRevision {
        if self
            .samples
            .front()
            .is_none_or(|sample| sample.client != client || sample.radius != radius)
        {
            self.commit.increment();
            let samples = Arc::make_mut(&mut self.samples);
            samples.push_front(SurfaceSample {
                commit: self.commit,
                client,
                radius,
            });
            samples.truncate(HISTORY_LIMIT);
        }
        SurfaceRevision {
            current: *self.samples.front().unwrap(),
            samples: self.samples.clone(),
        }
    }
}

pub(super) struct SurfaceRevision {
    current: SurfaceSample,
    samples: Arc<VecDeque<SurfaceSample>>,
}

impl SurfaceRevision {
    pub(super) fn current_commit(&self) -> CommitCounter {
        self.current.commit
    }
    /// None means full damage; otherwise preserve the client's partial damage.
    pub(super) fn client_commit_since(
        &self,
        previous: Option<CommitCounter>,
    ) -> Option<CommitCounter> {
        let previous = previous?;
        self.samples
            .iter()
            .find(|sample| sample.commit == previous && sample.radius == self.current.radius)
            .map(|sample| sample.client)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SurfaceView {
    Output(OutputId),
    WindowCapture,
}

#[derive(Clone, Copy, PartialEq)]
struct BorderStyle {
    width: i32,
    color: [f32; 4],
    active: bool,
}

struct BorderCache {
    ids: [Id; 12],
    commit: CommitCounter,
    style: BorderStyle,
}

#[derive(Default)]
pub(crate) struct Cache {
    surfaces: HashMap<(WindowId, SurfaceView), SurfaceHistory>,
    borders: HashMap<(WindowId, OutputId), BorderCache>,
}

impl Cache {
    pub(crate) fn remove_window(&mut self, window: WindowId) {
        self.surfaces.retain(|(id, _), _| *id != window);
        self.borders.retain(|(id, _), _| *id != window);
    }
    pub(crate) fn retain_outputs(&mut self, active: &[OutputId]) {
        self.surfaces.retain(|(_, view), _| match view {
            SurfaceView::Output(id) => active.contains(id),
            SurfaceView::WindowCapture => true,
        });
        self.borders.retain(|(_, id), _| active.contains(id));
    }
    pub(crate) fn surface(
        &mut self,
        window: WindowId,
        view: SurfaceView,
        inner: WaylandSurfaceRenderElement<GlesRenderer>,
        program: Option<GlesTexProgram>,
        radius: f32,
    ) -> LingxiRenderElement {
        let radius = if program.is_some() { radius } else { 0. };
        let revision = self
            .surfaces
            .entry((window, view))
            .or_default()
            .record(inner.current_commit(), radius);
        // Keep the wrapper and its commit namespace at radius zero as well.
        // Switching to the raw client counter could otherwise reuse a commit.
        LingxiRenderElement::Rounded(RoundedWindowElement::new(inner, program, radius, revision))
    }
    pub(crate) fn push_border(
        &mut self,
        key: (WindowId, OutputId),
        area: Rectangle<i32, Logical>,
        coordinates: &OutputGeometry,
        general: &GeneralConfig,
        active: bool,
        elements: &mut Vec<LingxiRenderElement>,
    ) {
        let style = BorderStyle {
            width: general.border_size as i32,
            color: if active {
                general.active_border_color
            } else {
                general.inactive_border_color
            },
            active,
        };
        if style.width == 0 || area.size.w <= 0 || area.size.h <= 0 {
            return;
        }
        let cached = self.borders.entry(key).or_insert_with(|| BorderCache {
            ids: std::array::from_fn(|_| Id::new()),
            commit: CommitCounter::default(),
            style,
        });
        if cached.style != style {
            cached.style = style;
            cached.commit.increment();
        }
        // The configured width is the solid border, in logical pixels. Preserve
        // the two faint outer focus rings; zero width disables all three rings.
        let rings = [
            (0, style.width, 1.),
            (style.width, 1, 0.5),
            (style.width + 1, 1, 0.2),
        ];
        for (layer, (margin, width, alpha)) in rings.into_iter().enumerate() {
            if layer > 0 && !active {
                break;
            }
            let mut color = style.color;
            color[3] *= alpha;
            for (side, geometry) in physical_ring(area, margin, width, coordinates)
                .into_iter()
                .enumerate()
            {
                if geometry.size.w > 0 && geometry.size.h > 0 {
                    elements.push(LingxiRenderElement::Solid(SolidColorRenderElement::new(
                        cached.ids[layer * 4 + side].clone(),
                        geometry,
                        cached.commit,
                        color,
                        Kind::Unspecified,
                    )));
                }
            }
        }
    }
}

fn physical_ring(
    area: Rectangle<i32, Logical>,
    margin: i32,
    width: i32,
    coordinates: &OutputGeometry,
) -> [Rectangle<i32, Physical>; 4] {
    let expand = |amount| {
        coordinates.global_rectangle_to_physical(Rectangle::new(
            (area.loc.x - amount, area.loc.y - amount).into(),
            (area.size.w + 2 * amount, area.size.h + 2 * amount).into(),
        ))
    };
    let outer = expand(margin + width);
    let inner = expand(margin);
    // Construct all four sides from the same rounded inner/outer boundaries so
    // fractional scaling cannot leave gaps between adjacent sides.
    [
        Rectangle::new(outer.loc, (outer.size.w, inner.loc.y - outer.loc.y).into()),
        Rectangle::new(
            (outer.loc.x, inner.loc.y + inner.size.h).into(),
            (
                outer.size.w,
                outer.loc.y + outer.size.h - inner.loc.y - inner.size.h,
            )
                .into(),
        ),
        Rectangle::new(
            (outer.loc.x, inner.loc.y).into(),
            (inner.loc.x - outer.loc.x, inner.size.h).into(),
        ),
        Rectangle::new(
            (inner.loc.x + inner.size.w, inner.loc.y).into(),
            (
                outer.loc.x + outer.size.w - inner.loc.x - inner.size.w,
                inner.size.h,
            )
                .into(),
        ),
    ]
}

#[cfg(test)]
#[path = "decoration_tests.rs"]
mod tests;
