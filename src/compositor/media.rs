//! Media results enter through Calloop; window and input-mode state are untouched.
use super::LingxiState;
use crate::{
    media::{Action, Event, Failure, Reading, Target},
    osd::{Content, Kind},
};
use std::time::{Duration, Instant};

impl LingxiState {
    pub(crate) fn media_active(&self) -> bool {
        self.media.active(&self.config.media) && !self.input_paused
    }
    pub(crate) fn request_media(&mut self, action: Action) -> Result<serde_json::Value, String> {
        if !self.media_active() {
            return Err("Media controls are disabled or unavailable in this backend".into());
        }
        let output = self.current_output_id();
        match self.media.enqueue(action, output, &self.config.media) {
            Ok(id) => {
                self.media.dispatch(Instant::now());
                Ok(serde_json::json!({"queued":true,"request_id":id}))
            }
            Err(error) => {
                self.media.last_error = Some(error.clone());
                self.show_media_osd(action.target(), Content::Unavailable, output);
                Err(error)
            }
        }
    }
    pub(crate) fn handle_media_event(&mut self, event: Event) {
        if let Some(event) = self.media.complete(event) {
            let content = match event.result {
                Ok(Reading::Volume(volume)) => Content::Level {
                    percent: volume.percent,
                    muted: volume.muted,
                },
                Ok(Reading::Brightness(brightness)) => Content::Level {
                    percent: brightness.percent,
                    muted: false,
                },
                Err(Failure::Unavailable(error)) => {
                    tracing::warn!(%error,"Media control failed");
                    Content::Unavailable
                }
                Err(Failure::Cancelled) => unreachable!(),
            };
            self.show_media_osd(event.job.target, content, event.job.output);
        }
        self.media.dispatch(Instant::now());
    }
    fn show_media_osd(
        &mut self,
        target: Target,
        content: Content,
        output: Option<super::outputs::OutputId>,
    ) {
        if !self.config.media.osd_enabled || !self.config.media.enabled || self.input_paused {
            return;
        }
        let active = self.outputs.active_ids();
        let output = output
            .filter(|id| active.contains(id))
            .or_else(|| self.current_output_id());
        let changed = self.osd.show(
            match target {
                Target::Output => Kind::Volume,
                Target::Microphone => Kind::Microphone,
                Target::Backlight => Kind::Brightness,
            },
            content,
            output,
            Duration::from_millis(self.config.media.osd_timeout_ms),
            Instant::now(),
        );
        if changed {
            self.mark_dirty();
        }
    }
    pub(crate) fn tick_media(&mut self) {
        let now = Instant::now();
        if self
            .osd
            .tick(&self.outputs.active_ids(), self.current_output_id(), now)
        {
            self.mark_dirty();
        }
        self.media.dispatch(now);
    }
    pub(crate) fn cancel_media(&mut self) {
        self.media.cancel();
        if self.osd.clear() {
            self.mark_dirty();
        }
    }
    pub(crate) fn media_snapshot(&self) -> serde_json::Value {
        let mut value = self.media.snapshot(&self.config.media);
        value["osd"] = self.osd.snapshot();
        value
    }
}
