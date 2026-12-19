//! Media controls use the system audio policy, with compositor-owned feedback.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct MediaConfig {
    pub enabled: bool,
    pub volume_step: u16,
    pub volume_limit: u16,
    pub osd_enabled: bool,
    pub osd_timeout_ms: u64,
}
impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            volume_step: 5,
            volume_limit: 100,
            osd_enabled: true,
            osd_timeout_ms: 1500,
        }
    }
}
impl MediaConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=20).contains(&self.volume_step)
            || !(1..=150).contains(&self.volume_limit)
            || !(500..=10_000).contains(&self.osd_timeout_ms)
        {
            return Err("Invalid media configuration: volume_step 1..20, volume_limit 1..150 and osd_timeout_ms 500..10000".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_are_native_and_brightness_is_not_claimed_as_supported() {
        let config = crate::config::LingxiConfig::parse("").unwrap();
        for key in [
            "XF86AudioRaiseVolume",
            "XF86AudioLowerVolume",
            "XF86AudioMute",
            "XF86AudioMicMute",
        ] {
            let bind = config.binds.iter().find(|bind| bind.keys == key).unwrap();
            assert!(matches!(
                crate::input::Action::parse(&bind.action, bind.arg.as_deref()),
                Some(crate::input::Action::Media(_))
            ));
        }
        assert!(
            !config
                .binds
                .iter()
                .any(|bind| bind.keys.starts_with("XF86MonBrightness"))
        );
        for text in [
            "[media]\nvolume_step=0",
            "[media]\nvolume_limit=151",
            "[media]\nosd_timeout_ms=0",
            "[media]\nunknown=true",
        ] {
            assert!(crate::config::LingxiConfig::parse(text).is_err(), "{text}");
        }
        assert_eq!(config.media, MediaConfig::default());
    }
}
