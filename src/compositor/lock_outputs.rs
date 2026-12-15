//! Native lock protection is confirmed against each output's presented generation.
use super::{LingxiState, outputs::OutputId};
use smithay::{
    output::Output,
    utils::{Logical, Point},
};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LockFrame {
    pub output: OutputId,
    pub epoch: u64,
    pub generation: u64,
}
struct Coverage {
    geometry: OutputState,
    generation: u64,
    presented: bool,
}
#[derive(PartialEq)]
struct OutputState {
    output: Output,
    mode: Option<smithay::output::Mode>,
    scale: f64,
    transform: smithay::utils::Transform,
    position: Point<i32, Logical>,
}
#[derive(Default)]
pub(crate) struct LockOutputs {
    pub epoch: u64,
    pub confirmed: bool,
    coverage: HashMap<OutputId, Coverage>,
    next_generation: u64,
    pub display_available: bool,
}
impl LockOutputs {
    pub(crate) fn new() -> Self {
        Self {
            display_available: true,
            ..Self::default()
        }
    }
    pub(crate) fn begin(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.finish();
    }
    pub(crate) fn finish(&mut self) {
        self.confirmed = false;
        self.coverage.clear();
    }
    pub(crate) fn covered_outputs(&self) -> Vec<u64> {
        self.coverage
            .iter()
            .filter_map(|(id, c)| c.presented.then_some(id.0))
            .collect()
    }
    fn invalidate(&mut self) {
        for coverage in self.coverage.values_mut() {
            self.next_generation += 1;
            coverage.generation = self.next_generation;
            coverage.presented = false;
        }
    }
}
impl LingxiState {
    pub(crate) fn sync_lock_outputs(&mut self) {
        if !self.locked {
            return;
        }
        let active = self.outputs.active_ids();
        self.lock_outputs
            .coverage
            .retain(|id, _| active.contains(id));
        for id in active {
            let output = self.outputs.output(id).unwrap();
            let geometry = OutputState {
                output: output.clone(),
                mode: output.current_mode(),
                scale: output.current_scale().fractional_scale(),
                transform: output.current_transform(),
                position: output.current_location(),
            };
            if self
                .lock_outputs
                .coverage
                .get(&id)
                .is_none_or(|c| c.geometry != geometry)
            {
                self.lock_outputs.next_generation += 1;
                self.lock_outputs.coverage.insert(
                    id,
                    Coverage {
                        geometry,
                        generation: self.lock_outputs.next_generation,
                        presented: false,
                    },
                );
                self.needs_render = true;
            }
        }
        self.maybe_confirm_lock();
    }
    pub(crate) fn invalidate_lock_outputs(&mut self) {
        self.lock_outputs.invalidate();
        self.mark_dirty();
    }
    pub(crate) fn lock_frame(&self, output: &Output) -> Option<LockFrame> {
        if !self.locked {
            return None;
        }
        let id = self.outputs.output_id(output)?;
        let coverage = self.lock_outputs.coverage.get(&id)?;
        Some(LockFrame {
            output: id,
            epoch: self.lock_outputs.epoch,
            generation: coverage.generation,
        })
    }
    pub(crate) fn lock_needs_present(&self, output: &Output) -> bool {
        self.locked
            && self
                .outputs
                .output_id(output)
                .and_then(|id| self.lock_outputs.coverage.get(&id))
                .is_some_and(|c| !c.presented)
    }
    pub(crate) fn confirm_lock_frame(&mut self, frame: LockFrame) {
        if !self.locked || frame.epoch != self.lock_outputs.epoch {
            return;
        }
        if let Some(coverage) = self.lock_outputs.coverage.get_mut(&frame.output) {
            if coverage.generation == frame.generation {
                coverage.presented = true;
            }
        }
        self.maybe_confirm_lock();
    }
    fn maybe_confirm_lock(&mut self) {
        // An absent logical output does not prove that its last frame stopped
        // displaying. Confirm only generations actually presented by the backend.
        if self.lock_outputs.display_available
            && !self.lock_outputs.coverage.is_empty()
            && self.lock_outputs.coverage.values().all(|c| c.presented)
            && !self.lock_outputs.confirmed
        {
            self.lock_outputs.confirmed = true;
            self.mark_dirty();
        }
    }
}
