//! Desired background style; no filesystem or renderer access during validation.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperMode {
    #[default]
    Fill,
    Fit,
    Center,
    Stretch,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct WallpaperConfig {
    pub enabled: bool,
    pub path: Option<PathBuf>,
    pub mode: WallpaperMode,
    /// Opaque RGB fallback, also visible under transparent images and fit margins.
    pub color: [f32; 3],
}
impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            path: None,
            mode: WallpaperMode::Fill,
            color: [0.15; 3],
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WallpaperOverride {
    pub enabled: Option<bool>,
    pub path: Option<PathBuf>,
    pub mode: Option<WallpaperMode>,
    pub color: Option<[f32; 3]>,
}
impl WallpaperConfig {
    pub fn with_override(&self, rule: Option<&WallpaperOverride>) -> Self {
        let mut result = self.clone();
        if let Some(rule) = rule {
            result.enabled = rule.enabled.unwrap_or(result.enabled);
            result.path = rule.path.clone().or(result.path);
            result.mode = rule.mode.unwrap_or(result.mode);
            result.color = rule.color.unwrap_or(result.color);
        }
        result
    }
    pub fn image_path(&self) -> Option<&PathBuf> {
        self.enabled.then_some(self.path.as_ref()).flatten()
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.path.as_ref().is_some_and(|path| {
            let text = path.to_string_lossy();
            !path.is_absolute() || text.len() > 4096 || text.contains('\0')
        }) {
            return Err("wallpaper.path must be an absolute path of at most 4096 bytes".into());
        }
        if self
            .color
            .iter()
            .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
        {
            return Err("wallpaper.color must contain RGB values between 0 and 1".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::config::LingxiConfig;
    #[test]
    fn output_inherits_and_can_disable_global_image() {
        let config = LingxiConfig::parse(
            r#"
            [wallpaper]
            path = "/pictures/a.jpg"
            mode = "fit"
            color = [0.1, 0.2, 0.3]
            [[outputs]]
            name = "HDMI-A-1"
            [outputs.wallpaper]
            enabled = false
            [[outputs]]
            name = "DP-1"
            [outputs.wallpaper]
            path = "/pictures/b.png"
        "#,
        )
        .unwrap();
        let first = config
            .wallpaper
            .with_override(config.outputs[0].wallpaper.as_ref());
        assert!(first.image_path().is_none());
        assert_eq!(first.color, [0.1, 0.2, 0.3]);
        let second = config
            .wallpaper
            .with_override(config.outputs[1].wallpaper.as_ref());
        assert_eq!(second.path.unwrap().to_str().unwrap(), "/pictures/b.png");
        assert_eq!(second.mode, super::WallpaperMode::Fit);
    }
    #[test]
    fn rejects_invalid_wallpaper_config() {
        for text in [
            "[wallpaper]\npath = 'relative.jpg'",
            "[wallpaper]\nmode = 'tile'",
            "[wallpaper]\ncolor = [1.1, 0.0, 0.0]",
            "[wallpaper]\ncolor = [nan, 0.0, 0.0]",
            "[[outputs]]\nname = 'DP-1'\n[outputs.wallpaper]\npath = ''",
        ] {
            assert!(LingxiConfig::parse(text).is_err(), "{text}");
        }
        let mut text = "[wallpaper]\npath = '/pictures/0.jpg'\n".to_string();
        for index in 1..=8 {
            text.push_str(&format!("[[outputs]]\nname = 'DP-{index}'\n[outputs.wallpaper]\npath = '/pictures/{index}.jpg'\n"));
        }
        assert!(LingxiConfig::parse(&text).is_err());
    }
}
