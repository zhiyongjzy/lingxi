//! Device transitions and compatible CRTC allocation, independent of KMS I/O.
use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
    time::{Duration, Instant},
};

pub(crate) struct DeviceLifecycle {
    pub seat_active: bool,
    pub present: bool,
    pub initialized: bool,
    pub force_reset: bool,
    requested: Option<Instant>,
    failures: u32,
}
impl DeviceLifecycle {
    pub fn new(now: Instant) -> Self {
        Self {
            seat_active: true,
            present: true,
            initialized: false,
            force_reset: false,
            requested: Some(now),
            failures: 0,
        }
    }
    pub fn request(&mut self, now: Instant) {
        if self.present {
            self.requested = Some(now);
        }
    }
    pub fn pause(&mut self) {
        self.seat_active = false;
        self.initialized = false;
        self.force_reset = true;
    }
    pub fn activate(&mut self, now: Instant) {
        if !self.seat_active || !self.initialized {
            self.seat_active = true;
            self.request(now);
        }
    }
    pub fn removed(&mut self) {
        self.present = false;
        self.initialized = false;
        self.requested = None;
    }
    pub fn ready(&self, now: Instant) -> bool {
        self.deadline().is_some_and(|deadline| now >= deadline)
    }
    pub fn deadline(&self) -> Option<Instant> {
        (self.seat_active && self.present)
            .then_some(self.requested)
            .flatten()
    }
    pub fn can_render(&self) -> bool {
        self.seat_active && self.present && self.initialized
    }
    pub fn invalidated(&mut self) {
        self.initialized = false;
        self.force_reset = true;
    }
    pub fn failed(&mut self, now: Instant) {
        self.failures = self.failures.saturating_add(1);
        self.requested = Some(
            now + Duration::from_millis(250)
                .saturating_mul(1 << self.failures.saturating_sub(1).min(3)),
        );
    }
    pub fn complete(&mut self, retry: bool, now: Instant) {
        self.initialized = true;
        self.force_reset = false;
        self.requested = None;
        if retry {
            self.failed(now);
        } else {
            self.failures = 0;
        }
    }
}

pub(crate) struct CrtcCandidate<T> {
    pub compatible: Vec<T>,
    pub preferred: Option<T>,
}
/// Disabled connectors cannot consume a CRTC before enabled rules are applied.
pub(crate) fn assign_enabled_crtcs<T: Copy + Eq + Hash>(
    candidates: &[CrtcCandidate<T>],
    enabled: &[bool],
) -> Vec<Option<T>> {
    assert_eq!(candidates.len(), enabled.len());
    let indices = enabled
        .iter()
        .enumerate()
        .filter_map(|(i, enabled)| enabled.then_some(i))
        .collect::<Vec<_>>();
    let selected = indices
        .iter()
        .map(|i| CrtcCandidate {
            compatible: candidates[*i].compatible.clone(),
            preferred: candidates[*i].preferred,
        })
        .collect::<Vec<_>>();
    let allocated = assign_crtcs(&selected);
    let mut result = vec![None; candidates.len()];
    for (i, allocation) in indices.into_iter().zip(allocated) {
        result[i] = allocation;
    }
    result
}

/// Maximum bipartite matching with stable preferences. Prefer free compatible
/// controllers, then augment paths when a connector has fewer choices.
pub(crate) fn assign_crtcs<T: Copy + Eq + Hash>(candidates: &[CrtcCandidate<T>]) -> Vec<Option<T>> {
    fn assign<T: Copy + Eq + Hash>(
        index: usize,
        candidates: &[CrtcCandidate<T>],
        owners: &mut HashMap<T, usize>,
        visited: &mut HashSet<T>,
    ) -> bool {
        let candidate = &candidates[index];
        let choices = candidate
            .preferred
            .into_iter()
            .filter(|preferred| candidate.compatible.contains(preferred))
            .chain(candidate.compatible.iter().copied())
            .collect::<Vec<_>>();
        for controller in &choices {
            if !visited.contains(controller) && !owners.contains_key(controller) {
                visited.insert(*controller);
                owners.insert(*controller, index);
                return true;
            }
        }
        for controller in choices {
            if !visited.insert(controller) {
                continue;
            }
            let Some(owner) = owners.get(&controller).copied() else {
                continue;
            };
            if assign(owner, candidates, owners, visited) {
                owners.insert(controller, index);
                return true;
            }
        }
        false
    }
    let mut owners = HashMap::new();
    for index in 0..candidates.len() {
        assign(index, candidates, &mut owners, &mut HashSet::new());
    }
    let mut result = vec![None; candidates.len()];
    for (controller, index) in owners {
        result[index] = Some(controller);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabling_a_connector_releases_its_crtc_to_an_enabled_connector() {
        let candidates = vec![
            CrtcCandidate {
                compatible: vec![1],
                preferred: Some(1),
            },
            CrtcCandidate {
                compatible: vec![1],
                preferred: None,
            },
        ];
        assert_eq!(
            assign_enabled_crtcs(&candidates, &[false, true]),
            vec![None, Some(1)]
        );
        assert_eq!(
            assign_enabled_crtcs(&candidates, &[true, false]),
            vec![Some(1), None]
        );
        assert_eq!(
            assign_enabled_crtcs(&candidates, &[false, false]),
            vec![None, None]
        );
    }
    #[test]
    fn constrained_connector_can_reassign_an_earlier_flexible_one() {
        let c = [
            CrtcCandidate {
                compatible: vec![1, 2],
                preferred: Some(1),
            },
            CrtcCandidate {
                compatible: vec![1],
                preferred: None,
            },
        ];
        assert_eq!(assign_crtcs(&c), vec![Some(2), Some(1)]);
    }
    #[test]
    fn stable_compatible_preferences_and_insufficient_capacity_are_respected() {
        let c = [
            CrtcCandidate {
                compatible: vec![1, 2],
                preferred: Some(2),
            },
            CrtcCandidate {
                compatible: vec![1, 2],
                preferred: Some(1),
            },
            CrtcCandidate {
                compatible: vec![1],
                preferred: Some(3),
            },
        ];
        assert_eq!(assign_crtcs(&c), vec![Some(2), Some(1), None]);
        assert_eq!(
            assign_crtcs(&[CrtcCandidate {
                compatible: vec![2],
                preferred: Some(1)
            }]),
            vec![Some(2)]
        );
    }
    #[test]
    fn pause_coalesces_changes_and_resume_does_not_require_another_event_to_retry() {
        let now = Instant::now();
        let mut life = DeviceLifecycle::new(now);
        life.complete(false, now);
        assert_eq!(life.deadline(), None);
        life.pause();
        life.request(now);
        life.request(now);
        assert_eq!(life.deadline(), None);
        life.activate(now);
        assert!(life.ready(now));
        assert!(life.force_reset);
        life.failed(now);
        assert!(!life.ready(now));
        assert!(life.ready(now + Duration::from_millis(250)));
        life.complete(false, now);
        life.activate(now);
        assert_eq!(life.deadline(), None);
    }
    #[test]
    fn known_empty_topology_is_idle_but_device_removal_never_reuses_the_old_fd() {
        let now = Instant::now();
        let mut life = DeviceLifecycle::new(now);
        life.complete(false, now);
        assert!(life.can_render());
        assert_eq!(life.deadline(), None);
        life.request(now);
        assert!(life.ready(now));
        life.removed();
        life.request(now);
        life.activate(now);
        assert!(!life.can_render());
        assert_eq!(life.deadline(), None);
    }
    #[test]
    fn recovery_backoff_is_bounded_and_invalidation_blocks_frames() {
        let now = Instant::now();
        let mut life = DeviceLifecycle::new(now);
        life.complete(false, now);
        life.invalidated();
        assert!(!life.can_render());
        for _ in 0..50 {
            life.failed(now);
        }
        assert_eq!(life.deadline(), Some(now + Duration::from_secs(2)));
    }
    #[test]
    fn matching_has_maximum_cardinality_for_all_three_connector_topologies() {
        for a in 0..8 {
            for b in 0..8 {
                for c in 0..8 {
                    let masks = [a, b, c];
                    let candidates = masks
                        .iter()
                        .map(|mask| CrtcCandidate {
                            compatible: (0..3)
                                .filter(|index| mask & (1 << index) != 0)
                                .collect::<Vec<_>>(),
                            preferred: None,
                        })
                        .collect::<Vec<_>>();
                    let assigned = assign_crtcs(&candidates);
                    let mut maximum = 0;
                    for x in -1..3 {
                        for y in -1..3 {
                            for z in -1..3 {
                                let trial = [x, y, z];
                                if trial
                                    .iter()
                                    .enumerate()
                                    .any(|(i, value)| *value >= 0 && masks[i] & (1 << value) == 0)
                                {
                                    continue;
                                }
                                if trial
                                    .iter()
                                    .enumerate()
                                    .any(|(i, value)| *value >= 0 && trial[..i].contains(value))
                                {
                                    continue;
                                }
                                maximum =
                                    maximum.max(trial.iter().filter(|value| **value >= 0).count());
                            }
                        }
                    }
                    assert_eq!(
                        assigned.iter().flatten().count(),
                        maximum,
                        "masks={masks:?}"
                    );
                    for (index, value) in assigned.iter().enumerate() {
                        if let Some(value) = value {
                            assert!(candidates[index].compatible.contains(value));
                        }
                    }
                }
            }
        }
    }
}
