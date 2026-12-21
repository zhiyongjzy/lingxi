//! Shared data only. Authentication and rendering live in separate executables.
pub mod appearance;
pub mod channel;
mod secret;
pub use secret::Secret;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const VERSION: u32 = 1;
pub const MAX_SECRET: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PromptKind {
    Hidden,
    Visible,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Failure {
    Rejected,
    AccountDenied,
    Unavailable,
    Timeout,
    SessionFailed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Power {
    Shutdown,
    Reboot,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum UiRequest {
    Hello {},
    Begin {
        generation: u64,
        answer: Secret,
    },
    Answer {
        generation: u64,
        prompt: u64,
        answer: Secret,
    },
    Cancel {
        generation: u64,
    },
    Power {
        action: Power,
    },
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum UiEvent {
    Status {
        text: String,
    },
    Welcome {
        username: String,
        uid: u32,
        appearance: PathBuf,
    },
    Prompt {
        generation: u64,
        prompt: u64,
        kind: PromptKind,
        text: String,
    },
    Notice {
        generation: u64,
        text: String,
        error: bool,
    },
    Failed {
        generation: u64,
        reason: Failure,
    },
    Accepted {
        generation: u64,
    },
    PowerFailed {},
    Exit {},
}

/// Sent only by the root supervisor to a fresh root worker over an inherited FD.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerSpec {
    pub username: String,
    pub pam_service: String,
    pub greeter: bool,
    pub seat: String,
    pub vt: u32,
    pub executable: PathBuf,
    pub appearance: PathBuf,
    pub layout: String,
    pub owner: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum WorkerCommand {
    Initialize { spec: WorkerSpec },
    Answer { prompt: u64, answer: Secret },
    Start {},
    Registered {},
    Stop {},
    Power { action: Power },
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum WorkerEvent {
    Prompt {
        prompt: u64,
        kind: PromptKind,
        text: String,
    },
    Notice {
        text: String,
        error: bool,
    },
    Authenticated {},
    Failed {
        reason: Failure,
    },
    Session {
        uid: u32,
        id: String,
        owner: String,
    },
    Service {
        invocation: String,
    },
    Exited {
        success: bool,
    },
    PowerResult {
        success: bool,
    },
}
/// The user-side session launcher registers ownership before starting its unit.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum SessionEvent {
    Prepared {
        owner: String,
        session: String,
        uid: u32,
    },
    Started {
        invocation: String,
    },
}
