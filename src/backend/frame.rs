//! Per-output submission state. Physical page-flip acknowledgement stays with
//! the DRM backend; nested/offscreen backends acknowledge their own submission.
use std::time::{Duration, Instant};

#[derive(Debug, Default, serde::Serialize)]
pub(crate) struct FrameStats {
    pub attempts: u64,
    pub submitted: u64,
    pub acknowledged: u64,
    pub no_damage: u64,
    pub failures: u64,
    pub callback_batches: u64,
}

pub(crate) struct FrameSchedule {
    interval: Duration,
    next_frame: Instant,
    dirty: bool,
    pending: bool,
    suspended: bool,
    pub(crate) lock_frame: Option<crate::compositor::session_lock::LockFrame>,
    consecutive_failures: u32,
    pub stats: FrameStats,
}

impl FrameSchedule {
    pub fn new(refresh_millihz: i32, now: Instant) -> Self {
        Self {
            interval: Self::interval(refresh_millihz),
            next_frame: now,
            dirty: true,
            pending: false,
            suspended: false,
            lock_frame: None,
            consecutive_failures: 0,
            stats: FrameStats::default(),
        }
    }

    fn interval(refresh: i32) -> Duration {
        let refresh = if refresh > 0 { refresh as u64 } else { 60_000 };
        Duration::from_nanos((1_000_000_000_000 / refresh).max(1))
    }

    pub fn set_refresh(&mut self, refresh: i32, now: Instant) {
        self.interval = Self::interval(refresh);
        self.next_frame = now;
        self.request();
    }

    pub fn request(&mut self) {
        self.dirty = true;
    }

    pub fn deadline(&self) -> Option<Instant> {
        (self.dirty && !self.pending && !self.suspended).then_some(self.next_frame)
    }

    pub fn ready(&self, now: Instant) -> bool {
        self.deadline().is_some_and(|deadline| now >= deadline)
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn visual_deadline(&self, deadline: Option<Instant>) -> Option<Instant> {
        if self.pending || self.suspended {
            None
        } else {
            deadline.map(|deadline| deadline.max(self.next_frame))
        }
    }

    pub fn begin(&mut self) {
        debug_assert!(!self.pending && !self.suspended);
        self.stats.attempts += 1;
    }

    pub fn queued(&mut self) {
        self.dirty = false;
        self.pending = true;
        self.consecutive_failures = 0;
        self.stats.submitted += 1;
    }

    /// Called only after the backend actually acknowledges its queued frame.
    /// Work requested while it was pending remains dirty for the next frame.
    pub fn acknowledged(&mut self, now: Instant) -> bool {
        if !self.pending {
            return false;
        }
        self.pending = false;
        self.next_frame = now;
        self.stats.acknowledged += 1;
        true
    }

    /// A host swap may already wait for its frame interval. Anchor the next
    /// frame to the draw start so we do not add a second refresh-period delay.
    pub fn submitted_immediately(&mut self, draw_started: Instant) {
        self.dirty = false;
        self.next_frame = draw_started + self.interval;
        self.consecutive_failures = 0;
        self.stats.submitted += 1;
        self.stats.acknowledged += 1;
    }

    pub fn no_damage(&mut self, draw_started: Instant) {
        self.dirty = false;
        self.next_frame = draw_started + self.interval;
        self.consecutive_failures = 0;
        self.stats.no_damage += 1;
    }

    pub fn failed(&mut self, now: Instant) {
        self.dirty = true;
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let delay = self
            .interval
            .saturating_mul(1 << self.consecutive_failures.min(5));
        self.next_frame = now + delay.min(Duration::from_millis(500));
        self.stats.failures += 1;
    }

    pub fn suspend(&mut self) {
        self.suspended = true;
        self.lock_frame = None;
        // The old frame belongs to the invalidated backend state. A successful
        // device restoration must reset its buffers before calling resume().
        self.pending = false;
        self.dirty = true;
    }

    pub fn resume(&mut self, now: Instant) {
        self.suspended = false;
        self.pending = false;
        self.next_frame = now;
        self.dirty = true;
        self.consecutive_failures = 0;
    }
}

pub(crate) fn wait_timeout(
    now: Instant,
    frames: impl Iterator<Item = Option<Instant>>,
    state_deadline: Option<Instant>,
    backend_deadline: Option<Instant>,
) -> Option<Duration> {
    frames
        .flatten()
        .chain(state_deadline)
        .chain(backend_deadline)
        .min()
        .map(|deadline| deadline.saturating_duration_since(now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_output_retains_work_and_does_not_spin_or_block_another_output() {
        let now = Instant::now();
        let mut slow = FrameSchedule::new(60_000, now);
        let fast = FrameSchedule::new(144_000, now);
        slow.queued();
        slow.request();
        assert_eq!(slow.deadline(), None);
        assert!(fast.ready(now));
        assert!(slow.acknowledged(now + Duration::from_millis(16)));
        assert!(slow.ready(now + Duration::from_millis(16)));
        assert!(
            !slow.acknowledged(now),
            "duplicate completion is not a new frame"
        );
    }

    #[test]
    fn different_refresh_rates_have_independent_deadlines_and_idle_has_none() {
        let now = Instant::now();
        let mut slow = FrameSchedule::new(60_000, now);
        let mut fast = FrameSchedule::new(144_000, now);
        slow.submitted_immediately(now);
        fast.submitted_immediately(now);
        assert_eq!(slow.deadline(), None);
        assert_eq!(fast.deadline(), None);
        slow.request();
        fast.request();
        assert!(!slow.ready(now + Duration::from_millis(8)));
        assert!(fast.ready(now + Duration::from_millis(8)));
        assert_eq!(wait_timeout(now, [None].into_iter(), None, None), None);
        assert_eq!(
            wait_timeout(
                now,
                [slow.deadline(), fast.deadline()].into_iter(),
                None,
                None
            ),
            Some(Duration::from_nanos(1_000_000_000_000 / 144_000))
        );
    }

    #[test]
    fn failed_submission_backs_off_and_resume_resets_pending_state() {
        let now = Instant::now();
        let mut frame = FrameSchedule::new(60_000, now);
        frame.failed(now);
        assert!(!frame.ready(now));
        for _ in 0..20 {
            frame.failed(now);
        }
        assert_eq!(frame.deadline(), Some(now + Duration::from_millis(500)));
        frame.suspend();
        assert_eq!(frame.deadline(), None);
        frame.resume(now);
        assert!(frame.ready(now));
        frame.queued();
        frame.request();
        frame.suspend();
        frame.resume(now);
        assert!(frame.ready(now));
    }

    #[test]
    fn no_damage_callbacks_can_progress_at_refresh_rate_without_a_page_flip() {
        let now = Instant::now();
        let mut frame = FrameSchedule::new(60_000, now);
        frame.no_damage(now);
        frame.request();
        assert!(!frame.ready(now));
        assert!(frame.ready(now + Duration::from_millis(17)));
        frame.no_damage(now + Duration::from_millis(17));
        assert_eq!(frame.stats.submitted, 0);
        assert_eq!(frame.deadline(), None);
    }

    #[test]
    fn visual_timers_are_coalesced_to_output_cadence_and_pending_flip() {
        let now = Instant::now();
        let mut frame = FrameSchedule::new(60_000, now);
        frame.submitted_immediately(now);
        let cursor = Some(now + Duration::from_millis(1));
        assert_eq!(frame.visual_deadline(cursor), Some(now + frame.interval));
        frame.queued();
        assert_eq!(frame.visual_deadline(cursor), None);
        frame.suspend();
        assert_eq!(frame.visual_deadline(cursor), None);
    }
}
