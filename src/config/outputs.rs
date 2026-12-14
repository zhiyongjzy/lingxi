//! Resolve display rules before mutating protocol objects or graphics resources.
use serde::{Deserialize, Serialize};
use smithay::{
    output::{Mode, Scale},
    utils::{Logical, Point, Rectangle, Transform},
};
#[cfg(test)]
#[path = "output_rule_tests.rs"]
mod tests;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputConfig {
    pub name: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default)]
    pub transform: OutputTransform,
    #[serde(default)]
    pub position: Option<[i32; 2]>,
    #[serde(default)]
    pub wallpaper: Option<super::wallpaper::WallpaperOverride>,
}
fn enabled() -> bool {
    true
}
fn one() -> f64 {
    1.0
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum OutputTransform {
    #[default]
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "90")]
    Rotate90,
    #[serde(rename = "180")]
    Rotate180,
    #[serde(rename = "270")]
    Rotate270,
    #[serde(rename = "flipped")]
    Flipped,
    #[serde(rename = "flipped-90")]
    Flipped90,
    #[serde(rename = "flipped-180")]
    Flipped180,
    #[serde(rename = "flipped-270")]
    Flipped270,
}
impl From<OutputTransform> for Transform {
    fn from(value: OutputTransform) -> Self {
        match value {
            OutputTransform::Normal => Self::Normal,
            OutputTransform::Rotate90 => Self::_90,
            OutputTransform::Rotate180 => Self::_180,
            OutputTransform::Rotate270 => Self::_270,
            OutputTransform::Flipped => Self::Flipped,
            OutputTransform::Flipped90 => Self::Flipped90,
            OutputTransform::Flipped180 => Self::Flipped180,
            OutputTransform::Flipped270 => Self::Flipped270,
        }
    }
}
impl From<Transform> for OutputTransform {
    fn from(value: Transform) -> Self {
        match value {
            Transform::Normal => Self::Normal,
            Transform::_90 => Self::Rotate90,
            Transform::_180 => Self::Rotate180,
            Transform::_270 => Self::Rotate270,
            Transform::Flipped => Self::Flipped,
            Transform::Flipped90 => Self::Flipped90,
            Transform::Flipped180 => Self::Flipped180,
            Transform::Flipped270 => Self::Flipped270,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedMode {
    pub width: i32,
    pub height: i32,
    pub refresh: Option<i32>,
}
impl RequestedMode {
    pub fn parse(text: &str) -> Result<Self, String> {
        let (size, refresh) = text
            .split_once('@')
            .map_or((text, None), |(s, r)| (s, Some(r)));
        let (width, height) = size.split_once('x').ok_or("Expected WIDTHxHEIGHT[@HZ]")?;
        let width = width.parse::<i32>().map_err(|_| "Invalid mode width")?;
        let height = height.parse::<i32>().map_err(|_| "Invalid mode height")?;
        if !(64..=16_384).contains(&width) || !(64..=16_384).contains(&height) {
            return Err("Mode dimensions must be between 64 and 16384".into());
        }
        let refresh = refresh
            .map(|r| {
                let hz = r.parse::<f64>().map_err(|_| "Invalid mode refresh")?;
                if !hz.is_finite() || !(1.0..=1000.0).contains(&hz) {
                    return Err("Invalid mode refresh");
                }
                Ok((hz * 1000.0).round() as i32)
            })
            .transpose()
            .map_err(str::to_owned)?;
        Ok(Self {
            width,
            height,
            refresh,
        })
    }
}
pub fn validate_rules(rules: &[OutputConfig]) -> Result<(), String> {
    for (i, rule) in rules.iter().enumerate() {
        if rule.name.trim().is_empty() || rule.name.len() > 256 || rule.name.contains('\0') {
            return Err("Output name must be nonempty and at most 256 bytes".into());
        }
        if rules[..i].iter().any(|r| r.name == rule.name) {
            return Err(format!("Duplicate output rule: {}", rule.name));
        }
        if !rule.scale.is_finite() || !(0.25..=8.0).contains(&rule.scale) {
            return Err("Output scale must be finite and between 0.25 and 8".into());
        }
        if rule
            .position
            .is_some_and(|p| p.iter().any(|v| v.abs_diff(0) > 1_000_000))
        {
            return Err("Output position exceeds desktop coordinate bounds".into());
        }
        if let Some(mode) = &rule.mode {
            RequestedMode::parse(mode)?;
        }
    }
    Ok(())
}
#[derive(Clone)]
pub(crate) struct OutputCapabilities {
    pub key: String,
    pub name: String,
    pub modes: Vec<Mode>,
    pub current: Mode,
    pub preferred: Mode,
    /// Nested backends may require an orientation correction for their framebuffer.
    pub base_transform: Transform,
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResolvedOutput {
    pub key: String,
    pub enabled: bool,
    pub mode: Mode,
    pub scale: f64,
    pub transform: Transform,
    pub position: Point<i32, Logical>,
}
impl ResolvedOutput {
    pub fn rect(&self) -> Rectangle<i32, Logical> {
        let size = self
            .transform
            .transform_size(self.mode.size)
            .to_f64()
            .to_logical(self.scale)
            .to_i32_ceil();
        Rectangle::new(self.position, size)
    }
    pub fn scale(&self) -> Scale {
        Scale::Fractional(self.scale)
    }
}
pub(crate) fn resolve(
    rules: &[OutputConfig],
    caps: &[OutputCapabilities],
) -> Result<Vec<ResolvedOutput>, String> {
    validate_rules(rules)?;
    let mut result = Vec::new();
    let mut automatic = Vec::new();
    let mut sorted: Vec<_> = caps.iter().collect();
    sorted.sort_by(|a, b| a.key.cmp(&b.key));
    for cap in sorted {
        let matches: Vec<_> = rules
            .iter()
            .filter(|r| r.name == cap.key || r.name == cap.name)
            .collect();
        if matches.len() > 1 {
            return Err(format!("Ambiguous output rules for {}", cap.name));
        }
        let rule = matches.first().copied();
        let request = rule
            .filter(|r| r.enabled)
            .and_then(|r| r.mode.as_ref())
            .map(|m| RequestedMode::parse(m))
            .transpose()?;
        let mode = if let Some(request) = request {
            cap.modes
                .iter()
                .copied()
                .filter(|m| {
                    m.size.w == request.width
                        && m.size.h == request.height
                        && request.refresh.is_none_or(|hz| hz == m.refresh)
                })
                .max_by_key(|m| m.refresh)
                .ok_or_else(|| {
                    format!(
                        "{} does not offer requested mode {}",
                        cap.name,
                        rule.unwrap().mode.as_ref().unwrap()
                    )
                })?
        } else {
            cap.current
        };
        let entry = ResolvedOutput {
            key: cap.key.clone(),
            enabled: rule.is_none_or(|r| r.enabled),
            mode,
            scale: rule.map_or(1.0, |r| r.scale),
            transform: cap.base_transform
                + Transform::from(rule.map_or(OutputTransform::Normal, |r| r.transform)),
            position: rule
                .and_then(|r| r.position)
                .map_or((0, 0).into(), |p| (p[0], p[1]).into()),
        };
        if entry.enabled && rule.and_then(|r| r.position).is_none() {
            automatic.push(result.len());
        }
        result.push(entry);
    }
    for i in 0..result.len() {
        if !result[i].enabled || automatic.contains(&i) {
            continue;
        }
        if result[..i].iter().enumerate().any(|(j, r)| {
            !automatic.contains(&j) && r.enabled && r.rect().overlaps(result[i].rect())
        }) {
            return Err("Explicit output rectangles overlap".into());
        }
    }
    let mut x = result
        .iter()
        .enumerate()
        .filter(|(i, r)| r.enabled && !automatic.contains(i))
        .map(|(_, r)| r.rect().loc.x.saturating_add(r.rect().size.w))
        .max()
        .unwrap_or(0);
    for i in automatic {
        result[i].position = (x, 0).into();
        x = x
            .checked_add(result[i].rect().size.w)
            .ok_or("Output layout coordinate overflow")?;
    }
    Ok(result)
}
