//! Lock presentation is independent of the authentication implementation.
use serde::{Deserialize, Deserializer};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LockBackend {
    #[default]
    Native,
    External,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LockBackground {
    #[default]
    Wallpaper,
    Solid,
}
#[derive(Debug, Clone, PartialEq)]
pub struct LockConfig {
    pub backend: LockBackend,
    pub command: Vec<String>,
    pub pam_service: String,
    pub restart_limit: u32,
    pub startup_timeout_ms: u64,
    pub auth_timeout_ms: u64,
    pub background: LockBackground,
    pub background_dim: f32,
}
impl Default for LockConfig {
    fn default() -> Self {
        Self {
            backend: LockBackend::Native,
            command: vec![],
            pam_service: "login".into(),
            restart_limit: 2,
            startup_timeout_ms: 10_000,
            auth_timeout_ms: 30_000,
            background: LockBackground::Wallpaper,
            background_dim: 0.55,
        }
    }
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Raw {
    backend: Option<LockBackend>,
    command: Option<Vec<String>>,
    pam_service: Option<String>,
    restart_limit: Option<u32>,
    startup_timeout_ms: Option<u64>,
    auth_timeout_ms: Option<u64>,
    background: Option<LockBackground>,
    background_dim: Option<f32>,
}
impl<'de> Deserialize<'de> for LockConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Raw::deserialize(deserializer)?;
        // Existing explicit client commands retain their external semantics.
        let backend = raw.backend.unwrap_or(if raw.command.is_some() {
            LockBackend::External
        } else {
            LockBackend::Native
        });
        let defaults = Self::default();
        Ok(Self {
            backend,
            command: raw.command.unwrap_or_default(),
            pam_service: raw.pam_service.unwrap_or_else(|| {
                if backend == LockBackend::External {
                    "hyprlock".into()
                } else {
                    "login".into()
                }
            }),
            restart_limit: raw.restart_limit.unwrap_or(defaults.restart_limit),
            startup_timeout_ms: raw
                .startup_timeout_ms
                .unwrap_or(defaults.startup_timeout_ms),
            auth_timeout_ms: raw.auth_timeout_ms.unwrap_or(defaults.auth_timeout_ms),
            background: raw.background.unwrap_or_default(),
            background_dim: raw.background_dim.unwrap_or(defaults.background_dim),
        })
    }
}
impl LockConfig {
    pub fn validate(&self) -> Result<(), String> {
        if (self.backend == LockBackend::External
            && (self.command.is_empty() || self.command[0].trim().is_empty()))
            || self.command.len() > 64
            || self
                .command
                .iter()
                .any(|arg| arg.contains('\0') || arg.len() > 4096)
            || self.pam_service.is_empty()
            || self.pam_service.len() > 64
            || !self
                .pam_service
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || self.restart_limit > 5
            || !(100..=60_000).contains(&self.startup_timeout_ms)
            || !(100..=120_000).contains(&self.auth_timeout_ms)
            || !self.background_dim.is_finite()
            || !(0.0..=1.0).contains(&self.background_dim)
        {
            return Err("Invalid lock backend, command, PAM service, timeout or background".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LingxiConfig;
    #[test]
    fn native_defaults_and_explicit_legacy_commands_have_distinct_backends() {
        assert_eq!(LingxiConfig::default().lock.backend, LockBackend::Native);
        let native = LingxiConfig::parse(
            "[lock]\nbackend='native'\npam_service='login'\nauth_timeout_ms=1000",
        )
        .unwrap();
        assert_eq!(native.lock.backend, LockBackend::Native);
        let legacy = LingxiConfig::parse("[lock]\ncommand=['swaylock']").unwrap();
        assert_eq!(legacy.lock.backend, LockBackend::External);
        assert!(LingxiConfig::parse("[lock]\nbackend='external'").is_err());
    }
    #[test]
    fn native_timeout_service_and_background_values_are_validated() {
        for input in [
            "auth_timeout_ms=0",
            "auth_timeout_ms=120001",
            "background_dim=nan",
            "background_dim=1.1",
            "pam_service='../login'",
            "backend='typo'",
        ] {
            assert!(LingxiConfig::parse(&format!("[lock]\n{input}")).is_err());
        }
    }
}
