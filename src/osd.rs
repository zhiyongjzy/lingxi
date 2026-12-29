//! One transient compositor-owned overlay, independent of notification history.
use crate::compositor::outputs::OutputId;
use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    Volume,
    Microphone,
    Brightness,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub(crate) enum Content {
    Level { percent: u16, muted: bool },
    Unavailable,
}
#[derive(Debug, Clone)]
pub(crate) struct View {
    pub kind: Kind,
    pub content: Content,
    pub output: Option<OutputId>,
    pub until: Instant,
}
#[derive(Default)]
pub(crate) struct Osd {
    pub view: Option<View>,
}
impl Osd {
    pub fn show(
        &mut self,
        kind: Kind,
        content: Content,
        output: Option<OutputId>,
        timeout: Duration,
        now: Instant,
    ) -> bool {
        let changed = self.view.as_ref().is_none_or(|view| {
            view.kind != kind || view.content != content || view.output != output
        });
        self.view = Some(View {
            kind,
            content,
            output,
            until: now + timeout,
        });
        changed
    }
    pub fn clear(&mut self) -> bool {
        self.view.take().is_some()
    }
    pub fn tick(&mut self, active: &[OutputId], fallback: Option<OutputId>, now: Instant) -> bool {
        if self.view.as_ref().is_some_and(|view| view.until <= now) {
            return self.clear();
        }
        if let Some(view) = &mut self.view {
            if view.output.is_none_or(|id| !active.contains(&id)) {
                let changed = view.output != fallback;
                view.output = fallback;
                return changed;
            }
        }
        false
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.view.as_ref().map(|view| view.until)
    }
    pub fn snapshot(&self) -> serde_json::Value {
        self.view.as_ref().map(|view| serde_json::json!({
            "kind":view.kind, "content":view.content, "output_id":view.output.map(|id| id.0),
            "remaining_ms":view.until.saturating_duration_since(Instant::now()).as_millis(),
        })).unwrap_or(serde_json::Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_feedback_extends_one_deadline_without_a_history_queue() {
        let now = Instant::now();
        let mut osd = Osd::default();
        let content = Content::Level {
            percent: 40,
            muted: false,
        };
        assert!(osd.show(
            Kind::Volume,
            content,
            Some(OutputId(1)),
            Duration::from_millis(1500),
            now
        ));
        assert!(!osd.show(
            Kind::Volume,
            content,
            Some(OutputId(1)),
            Duration::from_millis(1500),
            now + Duration::from_secs(1)
        ));
        assert_eq!(osd.deadline(), Some(now + Duration::from_millis(2500)));
        assert!(!osd.tick(
            &[OutputId(1)],
            Some(OutputId(1)),
            now + Duration::from_secs(2)
        ));
        assert!(osd.tick(
            &[OutputId(1)],
            Some(OutputId(1)),
            now + Duration::from_millis(2500)
        ));
        assert!(osd.view.is_none());
        assert_eq!(osd.deadline(), None);
    }
    #[test]
    fn feedback_stays_on_its_original_output_until_that_output_is_removed() {
        let now = Instant::now();
        let mut osd = Osd::default();
        osd.show(
            Kind::Microphone,
            Content::Unavailable,
            Some(OutputId(1)),
            Duration::from_secs(2),
            now,
        );
        assert!(!osd.tick(&[OutputId(1), OutputId(2)], Some(OutputId(2)), now));
        assert_eq!(osd.view.as_ref().unwrap().output, Some(OutputId(1)));
        assert!(osd.tick(&[OutputId(2)], Some(OutputId(2)), now));
        assert_eq!(osd.view.as_ref().unwrap().output, Some(OutputId(2)));
        assert!(osd.tick(&[], None, now));
        assert_eq!(osd.view.as_ref().unwrap().output, None);
    }
}
