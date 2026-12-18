//! Small native notification policy; appearance deliberately has one style.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationsConfig {
    pub enabled: bool,
    pub width: u32,
    pub margin: u32,
    pub max_visible: usize,
    pub normal_timeout_ms: u64,
    pub low_timeout_ms: u64,
    pub history_limit: usize,
}
impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            width: 360,
            margin: 16,
            max_visible: 3,
            normal_timeout_ms: 6000,
            low_timeout_ms: 3000,
            history_limit: 20,
        }
    }
}
impl NotificationsConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(180..=640).contains(&self.width)
            || self.margin > 128
            || !(1..=5).contains(&self.max_visible)
            || self.history_limit > 100
            || self.normal_timeout_ms > 3_600_000
            || self.low_timeout_ms > 3_600_000
        {
            return Err("Invalid notifications configuration: width 180..640, margin <=128, max_visible 1..5, history_limit <=100 and timeouts <=3600000ms".into());
        }
        Ok(())
    }
}
