//! Native lock presentation and its isolated authentication policy.
use serde::Deserialize;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LockBackground {
    #[default]
    Wallpaper,
    Solid,
}
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LockConfig {
    pub pam_service: String,
    pub auth_timeout_ms: u64,
    pub background: LockBackground,
    pub background_dim: f32,
}
impl Default for LockConfig {
    fn default() -> Self {
        Self {
            pam_service: "login".into(),
            auth_timeout_ms: 30_000,
            background: LockBackground::Wallpaper,
            background_dim: 0.55,
        }
    }
}
impl LockConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.pam_service.is_empty()
            || self.pam_service.len() > 64
            || !self
                .pam_service
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || !(100..=120_000).contains(&self.auth_timeout_ms)
            || !self.background_dim.is_finite()
            || !(0.0..=1.0).contains(&self.background_dim)
        {
            return Err("Invalid lock PAM service, timeout or background".into());
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LingxiConfig;
    #[test]
    fn native_defaults_and_removed_client_settings_are_unambiguous() {
        let defaults = LingxiConfig::default().lock;
        assert_eq!(defaults.pam_service, "login");
        assert_eq!(defaults.background, LockBackground::Wallpaper);
        let configured =
            LingxiConfig::parse("[lock]\npam_service='login'\nauth_timeout_ms=1000").unwrap();
        assert_eq!(configured.lock.auth_timeout_ms, 1000);
        for obsolete in [
            "backend='external'",
            "command=['/bin/false']",
            "restart_limit=2",
            "startup_timeout_ms=1000",
        ] {
            assert!(LingxiConfig::parse(&format!("[lock]\n{obsolete}")).is_err());
        }
        assert!(LingxiConfig::parse("[input]\nexperimental_internal_lock=true").is_err());
    }
    #[test]
    fn native_timeout_service_and_background_values_are_validated() {
        for input in [
            "auth_timeout_ms=0",
            "auth_timeout_ms=120001",
            "background_dim=nan",
            "background_dim=1.1",
            "pam_service='../login'",
        ] {
            assert!(LingxiConfig::parse(&format!("[lock]\n{input}")).is_err());
        }
    }
}
