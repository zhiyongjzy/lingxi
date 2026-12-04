//! Explicit desktop-logical / output-local / physical conversions.
use smithay::{
    desktop::{Space, Window},
    output::Output,
    utils::{Logical, Physical, Point, Rectangle, Scale},
};

pub(crate) struct OutputGeometry {
    pub rect: Rectangle<i32, Logical>,
    pub scale: Scale<f64>,
}
impl OutputGeometry {
    pub fn new(space: &Space<Window>, output: &Output) -> Option<Self> {
        Some(Self {
            rect: space.output_geometry(output)?,
            scale: Scale::from(output.current_scale().fractional_scale()),
        })
    }
    pub fn global_to_local(&self, point: Point<i32, Logical>) -> Point<i32, Logical> {
        point - self.rect.loc
    }
    pub fn global_to_physical(&self, point: Point<i32, Logical>) -> Point<i32, Physical> {
        self.global_to_local(point)
            .to_physical_precise_round(self.scale)
    }
    pub fn global_to_physical_float(&self, point: Point<f64, Logical>) -> Point<f64, Physical> {
        (point - self.rect.loc.to_f64()).to_physical(self.scale)
    }
    pub fn local_rectangle_to_physical(
        &self,
        rectangle: Rectangle<i32, Logical>,
    ) -> Rectangle<i32, Physical> {
        rectangle.to_physical_precise_round(self.scale)
    }
    pub fn global_rectangle_to_local(
        &self,
        mut rectangle: Rectangle<i32, Logical>,
    ) -> Rectangle<i32, Logical> {
        rectangle.loc -= self.rect.loc;
        rectangle
    }
    pub fn global_rectangle_to_physical(
        &self,
        rectangle: Rectangle<i32, Logical>,
    ) -> Rectangle<i32, Physical> {
        self.global_rectangle_to_local(rectangle)
            .to_physical_precise_round(self.scale)
    }
}
