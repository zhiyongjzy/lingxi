//! A single bounded audio worker; only the compositor owns the request queue.
#[cfg(test)]
mod tests;
pub(crate) mod worker;

use crate::{compositor::outputs::OutputId, config::media::MediaConfig};
use serde::Serialize;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MAX_PENDING: usize = 16;
const DISPATCH_INTERVAL: Duration = Duration::from_millis(80);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    VolumeUp,
    VolumeDown,
    ToggleMute,
    ToggleMicrophoneMute,
}
impl Action {
    pub fn repeats(self) -> bool {
        matches!(self, Self::VolumeUp | Self::VolumeDown)
    }
    pub(crate) fn ipc(command: &str) -> Option<Self> {
        match command {
            "volume-up" => Some(Self::VolumeUp),
            "volume-down" => Some(Self::VolumeDown),
            "volume-mute" => Some(Self::ToggleMute),
            "microphone-mute" => Some(Self::ToggleMicrophoneMute),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Target {
    Output,
    Microphone,
}
impl Target {
    fn index(self) -> usize {
        match self {
            Self::Output => 0,
            Self::Microphone => 1,
        }
    }
    pub(crate) fn alias(self) -> &'static str {
        match self {
            Self::Output => "@DEFAULT_AUDIO_SINK@",
            Self::Microphone => "@DEFAULT_AUDIO_SOURCE@",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct Volume {
    pub percent: u16,
    pub muted: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    Adjust(i32),
    ToggleMute,
}
#[derive(Debug, Clone, Copy)]
pub(crate) struct Job {
    pub id: u64,
    pub generation: u64,
    pub target: Target,
    pub operation: Operation,
    pub output: Option<OutputId>,
    pub limit: u16,
}
impl Job {
    fn merge(&mut self, next: &Self) -> bool {
        if self.generation != next.generation
            || self.target != next.target
            || self.output != next.output
            || self.limit != next.limit
        {
            return false;
        }
        match (&mut self.operation, next.operation) {
            (Operation::Adjust(delta), Operation::Adjust(step))
                if delta.signum() == step.signum() =>
            {
                // Same-direction changes saturate equivalently. Never combine
                // opposite directions across a limit, or move a mute operation.
                *delta = (*delta + step).clamp(-1000, 1000);
                self.id = next.id;
                true
            }
            _ => false,
        }
    }
}

#[derive(Debug)]
pub(crate) enum Failure {
    Cancelled,
    Unavailable(String),
}
#[derive(Debug)]
pub(crate) struct Event {
    pub job: Job,
    pub result: Result<Volume, Failure>,
}

#[derive(Default)]
pub(crate) struct State {
    pub control: Option<worker::Control>,
    pending: VecDeque<Job>,
    in_flight: Option<Job>,
    generation: u64,
    serial: u64,
    next_dispatch: Option<Instant>,
    latest: Option<(Target, Option<OutputId>)>,
    pub last_error: Option<String>,
    volumes: [Option<Volume>; 2],
}
impl State {
    pub fn active(&self, config: &MediaConfig) -> bool {
        config.enabled && self.control.is_some()
    }
    pub fn enqueue(
        &mut self,
        action: Action,
        output: Option<OutputId>,
        config: &MediaConfig,
    ) -> Result<u64, String> {
        if !self.active(config) {
            return Err("Media controls are disabled or unavailable in this backend".into());
        }
        self.serial = self.serial.wrapping_add(1);
        let job = Job {
            id: self.serial,
            generation: self.generation,
            output,
            limit: config.volume_limit,
            target: if action == Action::ToggleMicrophoneMute {
                Target::Microphone
            } else {
                Target::Output
            },
            operation: match action {
                Action::VolumeUp => Operation::Adjust(i32::from(config.volume_step)),
                Action::VolumeDown => Operation::Adjust(-i32::from(config.volume_step)),
                _ => Operation::ToggleMute,
            },
        };
        if !self.pending.back_mut().is_some_and(|last| last.merge(&job)) {
            if self.pending.len() == MAX_PENDING {
                return Err("Media control queue is full".into());
            }
            self.pending.push_back(job);
        }
        self.latest = Some((job.target, job.output));
        Ok(job.id)
    }
    pub fn dispatch(&mut self, now: Instant) {
        if self.in_flight.is_some() || self.next_dispatch.is_some_and(|at| at > now) {
            return;
        }
        let (Some(control), Some(job)) = (&self.control, self.pending.front().copied()) else {
            return;
        };
        match control.submit(job) {
            Ok(()) => {
                self.pending.pop_front();
                self.in_flight = Some(job);
                self.next_dispatch = Some(now + DISPATCH_INTERVAL);
            }
            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                self.next_dispatch = Some(now + DISPATCH_INTERVAL);
            }
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                self.unavailable("Media worker disconnected".into())
            }
        }
    }
    pub fn complete(&mut self, event: Event) -> Option<Event> {
        if !self
            .in_flight
            .is_some_and(|job| job.id == event.job.id && job.generation == event.job.generation)
        {
            return None;
        }
        self.in_flight = None;
        if event.job.generation != self.generation
            || matches!(event.result, Err(Failure::Cancelled))
        {
            return None;
        }
        match &event.result {
            Ok(volume) => {
                self.volumes[event.job.target.index()] = Some(*volume);
                self.last_error = None;
            }
            Err(Failure::Unavailable(error)) => {
                self.volumes[event.job.target.index()] = None;
                self.last_error = Some(error.clone());
            }
            Err(Failure::Cancelled) => unreachable!(),
        }
        // An old speaker result must not replace a newer microphone OSD.
        (self.latest == Some((event.job.target, event.job.output))).then_some(event)
    }
    pub fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(control) = &self.control {
            control.cancel(self.generation);
        }
        self.pending.clear();
        self.latest = None;
        self.next_dispatch = None;
        // Keep the in-flight slot until its cancellation/result arrives.
    }
    pub fn unavailable(&mut self, error: String) {
        self.cancel();
        self.control = None;
        self.in_flight = None;
        self.volumes = [None; 2];
        self.last_error = Some(error);
    }
    pub fn deadline(&self) -> Option<Instant> {
        (self.in_flight.is_none() && !self.pending.is_empty())
            .then(|| self.next_dispatch)
            .flatten()
    }
    pub fn snapshot(&self, config: &MediaConfig) -> serde_json::Value {
        serde_json::json!({
            "enabled": config.enabled, "backend": "wpctl", "backend_active": self.control.is_some(),
            "pending": self.pending.len(), "in_flight": self.in_flight.is_some(),
            "last_error": self.last_error, "last_confirmed_output": self.volumes[0],
            "last_confirmed_microphone": self.volumes[1], "configuration": config,
        })
    }
}
