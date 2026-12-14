//! 灵犀配置系统

use serde::Deserialize;
pub mod outputs;
pub mod wallpaper;

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LingxiConfig {
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub animations: AnimationConfig,
    #[serde(default)]
    pub layout: LayoutConfig,
    #[serde(default)]
    pub decoration: DecorationConfig,
    #[serde(default)]
    pub input: InputConfig,
    #[serde(default)]
    pub input_method: InputMethodConfig,
    #[serde(default)]
    pub lock: LockConfig,
    #[serde(default)]
    pub capture: CaptureConfig,
    #[serde(default)]
    pub clipboard: ClipboardConfig,
    #[serde(default)]
    pub wallpaper: wallpaper::WallpaperConfig,
    #[serde(default)]
    pub outputs: Vec<outputs::OutputConfig>,
    #[serde(default)]
    pub clear_default_binds: bool,
    #[serde(default)]
    pub binds: Vec<KeyBind>,
    #[serde(skip)]
    pub no_autostart: bool,
    #[serde(skip)]
    pub source_path: Option<std::path::PathBuf>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct KeyBind {
    pub keys: String,        // e.g. "Super+Shift+1"
    pub action: String, // "exec", "close", "quit", "workspace", "movetoworkspace", "focus", "swap"
    pub arg: Option<String>, // command to exec, workspace number, etc.
}

#[derive(Debug, Default, Deserialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct InputMethodConfig {
    /// Direct executable paths; no process names, shell commands or app_id.
    pub trusted_executables: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CaptureConfig {
    /// Independent capture privilege for configured Portal/capture executables.
    pub trusted_executables: Vec<String>,
    /// Empty selects lingxi-screenshot next to this compositor's executable.
    pub editor: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ClipboardConfig {
    /// Privileged data-control clients; standard focused copy/paste needs no grant.
    pub trusted_executables: Vec<String>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct LockConfig {
    pub command: Vec<String>,
    pub pam_service: String,
    pub restart_limit: u32,
    pub startup_timeout_ms: u64,
}
impl Default for LockConfig {
    fn default() -> Self {
        Self {
            command: [
                "hyprlock",
                "--config",
                "{default-config}",
                "--grace",
                "0",
                "--immediate-render",
                "--no-fade-in",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            pam_service: "hyprlock".into(),
            restart_limit: 2,
            startup_timeout_ms: 10_000,
        }
    }
}

/// Input settings are independent of application key repeat.
#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct InputConfig {
    pub resize_step: u32,
    pub move_step: u32,
    pub repeat_delay_ms: u64,
    pub repeat_rate: u32,
    /// Internal PAM lock has not passed physical recovery acceptance.
    pub experimental_internal_lock: bool,
}
impl Default for InputConfig {
    fn default() -> Self {
        Self {
            resize_step: 10,
            move_step: 50,
            repeat_delay_ms: 350,
            repeat_rate: 25,
            experimental_internal_lock: false,
        }
    }
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct GeneralConfig {
    pub border_size: u32,
    pub gaps_inner: u32,
    pub gaps_outer: u32,
    pub cursor_size: u32,
    pub active_border_color: [f32; 4],
    pub inactive_border_color: [f32; 4],
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            border_size: 2,
            gaps_inner: 5,
            gaps_outer: 10,
            cursor_size: 24,
            active_border_color: [0.0, 0.9, 0.8, 1.0], // 青色
            inactive_border_color: [0.3, 0.3, 0.3, 1.0], // 灰色
        }
    }
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AnimationConfig {
    pub enabled: bool,
    pub window_open_ms: u64,
    pub window_close_ms: u64,
    pub workspace_switch_ms: u64,
}

impl Default for AnimationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            window_open_ms: 200,
            window_close_ms: 150,
            workspace_switch_ms: 300,
        }
    }
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct LayoutConfig {
    pub split_ratio: f64,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self { split_ratio: 0.5 }
    }
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct DecorationConfig {
    pub rounding: u32,
    /// 模糊开关 (当前为预留, 未实际实现 — shaders 已编译但 scene 未调用, review #13)
    pub blur_enabled: bool,
    pub blur_size: u32,
    pub blur_passes: u32,
    pub shadow_enabled: bool,
    pub shadow_range: u32,
    pub shadow_color: [f32; 4],
    pub shadow_offset_x: f32,
    pub shadow_offset_y: f32,
}

impl Default for DecorationConfig {
    fn default() -> Self {
        Self {
            rounding: 10,
            blur_enabled: false,
            blur_size: 8,
            blur_passes: 2,
            shadow_enabled: true,
            shadow_range: 15,
            shadow_color: [0.0, 0.0, 0.0, 0.5],
            shadow_offset_x: 0.0,
            shadow_offset_y: 4.0,
        }
    }
}

impl Default for LingxiConfig {
    fn default() -> Self {
        Self {
            general: GeneralConfig::default(),
            animations: AnimationConfig::default(),
            layout: LayoutConfig::default(),
            decoration: DecorationConfig::default(),
            input: InputConfig::default(),
            input_method: InputMethodConfig::default(),
            lock: LockConfig::default(),
            capture: CaptureConfig::default(),
            clipboard: ClipboardConfig::default(),
            wallpaper: wallpaper::WallpaperConfig::default(),
            outputs: Vec::new(),
            clear_default_binds: false,
            binds: default_binds(),
            no_autostart: false,
            source_path: None,
        }
    }
}

/// Default keybinds when no config file exists
fn default_binds() -> Vec<KeyBind> {
    let mut binds = Vec::new();
    let mut add = |keys: &str, action: &str, arg: Option<&str>| {
        binds.push(KeyBind {
            keys: keys.into(),
            action: action.into(),
            arg: arg.map(str::to_owned),
        })
    };
    add("Super+Return", "exec", Some("alacritty"));
    add("Super+A", "exec", Some("fuzzel"));
    add("Super+D", "show-desktop", None);
    add("Print", "screenshot", Some("region"));
    add("Alt+Print", "screenshot", Some("window"));
    add("Alt+Sys_Req", "screenshot", Some("window"));
    add("Ctrl+Print", "screenshot", Some("screen"));
    add("Super+Q", "close", None);
    add("Alt+F4", "close", None);
    add("Super+Shift+E", "quit", None);
    for (key, dir) in [
        ("Left", "left"),
        ("Right", "right"),
        ("Up", "up"),
        ("Down", "down"),
        ("H", "left"),
        ("J", "down"),
        ("K", "up"),
        ("L", "right"),
    ] {
        add(&format!("Super+{key}"), "focus", Some(dir));
        add(&format!("Super+Shift+{key}"), "move", Some(dir));
    }
    add("Super+R", "resize-mode", None);
    add("Super+F", "fullscreen", None);
    add("Super+V", "floating", None);
    add("Super+Alt+L", "lock", None);
    add("Super+F1", "help", None);
    add("Alt+Tab", "mru", Some("next"));
    add("Alt+Shift+Tab", "mru", Some("prev"));
    for n in 1..=5 {
        add(&format!("Super+{n}"), "workspace", Some(&n.to_string()));
        add(
            &format!("Super+Shift+{n}"),
            "movetoworkspace",
            Some(&n.to_string()),
        );
    }
    add("Super+MouseLeft", "pointer-move", None);
    add("Super+MouseRight", "pointer-resize", None);
    for (key, arg) in [
        ("XF86AudioLowerVolume", "output-volume lower"),
        ("XF86AudioRaiseVolume", "output-volume raise"),
        ("XF86AudioMute", "output-volume mute-toggle"),
        ("XF86MonBrightnessDown", "brightness lower"),
        ("XF86MonBrightnessUp", "brightness raise"),
    ] {
        add(key, "exec", Some(&format!("swayosd-client {arg}")));
    }
    binds
}

/// Parse a keybind string like "Super+Shift+1" into (logo, shift, ctrl, alt, keysym)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedKeyBind {
    pub logo: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub keysym: u32,
}

impl ParsedKeyBind {
    pub fn parse(keys: &str) -> Option<Self> {
        let parts: Vec<&str> = keys.split('+').collect();
        let mut logo = false;
        let mut shift = false;
        let mut ctrl = false;
        let mut alt = false;
        let mut key_part = None;

        for part in &parts {
            match part.to_lowercase().as_str() {
                "super" | "mod4" | "logo" => logo = true,
                "shift" => shift = true,
                "ctrl" | "control" => ctrl = true,
                "alt" | "mod1" => alt = true,
                _ => {
                    if key_part.replace(*part).is_some() {
                        return None;
                    }
                }
            }
        }

        let keysym = key_name_to_keysym(key_part?)?;
        Some(Self {
            logo,
            shift,
            ctrl,
            alt,
            keysym,
        })
    }
}

/// Convert a key name to xkb keysym
fn key_name_to_keysym(name: &str) -> Option<u32> {
    match name.to_lowercase().as_str() {
        "mouseleft" => Some(0x20000110),
        "mouseright" => Some(0x20000111),
        "xf86audiolowervolume" => Some(0x1008ff11),
        "xf86audioraisevolume" => Some(0x1008ff13),
        "xf86audiomute" => Some(0x1008ff12),
        "xf86monbrightnessdown" => Some(0x1008ff03),
        "xf86monbrightnessup" => Some(0x1008ff02),
        "return" | "enter" => Some(0xff0d),
        "escape" | "esc" => Some(0xff1b),
        "tab" => Some(0xff09),
        "backspace" => Some(0xff08),
        "space" => Some(0x0020),
        "left" => Some(0xff51),
        "up" => Some(0xff52),
        "right" => Some(0xff53),
        "down" => Some(0xff54),
        "pageup" => Some(0xff55),
        "pagedown" => Some(0xff56),
        "delete" => Some(0xffff),
        "home" => Some(0xff50),
        "end" => Some(0xff57),
        "f1" => Some(0xffbe),
        "f2" => Some(0xffbf),
        "f3" => Some(0xffc0),
        "f4" => Some(0xffc1),
        "f5" => Some(0xffc2),
        "f6" => Some(0xffc3),
        "f7" => Some(0xffc4),
        "f8" => Some(0xffc5),
        "f9" => Some(0xffc6),
        "f10" => Some(0xffc7),
        "f11" => Some(0xffc8),
        "f12" => Some(0xffc9),
        "print" => Some(0xff61),
        "sys_req" => Some(0xff15),
        // Numbers
        "1" => Some(0x0031),
        "2" => Some(0x0032),
        "3" => Some(0x0033),
        "4" => Some(0x0034),
        "5" => Some(0x0035),
        "6" => Some(0x0036),
        "7" => Some(0x0037),
        "8" => Some(0x0038),
        "9" => Some(0x0039),
        "0" => Some(0x0030),
        // Letters (lowercase keysyms)
        s if s.len() == 1 && s.chars().next().unwrap().is_ascii_alphabetic() => {
            Some(s.chars().next().unwrap().to_ascii_lowercase() as u32)
        }
        _ => None,
    }
}

impl LingxiConfig {
    pub fn load() -> Result<Self, String> {
        let path = dirs_config_path();
        if !path.exists() {
            return Ok(Self {
                source_path: Some(path),
                ..Self::default()
            });
        }
        Self::load_path(&path)
    }

    pub fn load_path(path: &std::path::Path) -> Result<Self, String> {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if !file.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err("Configuration must be a regular file".into());
        }
        let mut content = String::new();
        file.take(65_537)
            .read_to_string(&mut content)
            .map_err(|e| e.to_string())?;
        if content.len() > 65_536 {
            return Err("Configuration exceeds 64 KiB".into());
        }
        let mut config = Self::parse(&content)?;
        config.source_path = Some(if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(path)
        });
        Ok(config)
    }

    pub fn parse(content: &str) -> Result<Self, String> {
        let mut config: Self =
            toml::from_str(content).map_err(|e| format!("Invalid config: {e}"))?;
        if !config.layout.split_ratio.is_finite()
            || !(0.1..=0.9).contains(&config.layout.split_ratio)
        {
            return Err("layout.split_ratio must be between 0.1 and 0.9".into());
        }
        let custom = std::mem::take(&mut config.binds);
        let mut effective = if config.clear_default_binds {
            Vec::new()
        } else {
            default_binds()
        };
        let mut seen = Vec::new();
        for bind in custom {
            let parsed = ParsedKeyBind::parse(&bind.keys)
                .ok_or_else(|| format!("Invalid key binding: {}", bind.keys))?;
            if seen.contains(&parsed) {
                return Err(format!("Duplicate custom binding: {}", bind.keys));
            }
            seen.push(parsed.clone());
            effective.retain(|b| ParsedKeyBind::parse(&b.keys).as_ref() != Some(&parsed));
            if bind.action == "unbind" {
                if bind.arg.is_some() {
                    return Err("unbind takes no argument".into());
                }
            } else {
                effective.push(bind);
            }
        }
        config.binds = effective;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), String> {
        crate::security::ExecutablePolicy::from_paths(
            &self.clipboard.trusted_executables,
            "clipboard.trusted_executables",
        )?;
        crate::security::ExecutablePolicy::from_paths(
            &self.capture.trusted_executables,
            "capture.trusted_executables",
        )?;
        if self.capture.editor.len() > 64
            || self
                .capture
                .editor
                .iter()
                .any(|arg| arg.contains('\0') || arg.len() > 4096)
            || self
                .capture
                .editor
                .first()
                .is_some_and(|arg| arg.trim().is_empty())
        {
            return Err("Invalid capture editor command".into());
        }
        if !self.layout.split_ratio.is_finite() || !(0.1..=0.9).contains(&self.layout.split_ratio) {
            return Err("layout.split_ratio must be between 0.1 and 0.9".into());
        }
        outputs::validate_rules(&self.outputs)?;
        self.wallpaper.validate()?;
        let mut paths = std::collections::HashSet::new();
        if let Some(path) = self.wallpaper.image_path() {
            paths.insert(path.clone());
        }
        for output in &self.outputs {
            let wallpaper = self.wallpaper.with_override(output.wallpaper.as_ref());
            wallpaper.validate()?;
            if let Some(path) = wallpaper.image_path() {
                paths.insert(path.clone());
            }
        }
        if paths.len() > 8 {
            return Err("At most 8 distinct wallpaper paths are supported".into());
        }
        if self.lock.command.is_empty()
            || self.lock.command.len() > 64
            || self
                .lock
                .command
                .iter()
                .any(|arg| arg.contains('\0') || arg.len() > 4096)
            || self.lock.command[0].trim().is_empty()
            || self.lock.pam_service.is_empty()
            || self.lock.pam_service.len() > 64
            || !self
                .lock
                .pam_service
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || self.lock.restart_limit > 5
            || !(100..=60_000).contains(&self.lock.startup_timeout_ms)
        {
            return Err("Invalid lock command, PAM service or restart settings".into());
        }
        if [
            self.animations.window_open_ms,
            self.animations.window_close_ms,
            self.animations.workspace_switch_ms,
        ]
        .iter()
        .any(|v| *v > 60_000)
        {
            return Err("Animation duration must not exceed 60 seconds".into());
        }
        if !(1..=500).contains(&self.input.resize_step)
            || !(1..=1000).contains(&self.input.move_step)
            || !(100..=2000).contains(&self.input.repeat_delay_ms)
            || !(1..=60).contains(&self.input.repeat_rate)
        {
            return Err("Invalid input step or repeat settings".into());
        }
        if self
            .input_method
            .trusted_executables
            .iter()
            .any(|path| !std::path::Path::new(path).is_absolute())
        {
            return Err("input_method.trusted_executables requires absolute paths".into());
        }
        let general = &self.general;
        if general.gaps_inner > 4096
            || general.gaps_outer > 4096
            || general.border_size > 64
            || !(1..=256).contains(&general.cursor_size)
        {
            return Err("Invalid gap, border or cursor size".into());
        }
        if self.decoration.rounding > 1024
            || self.decoration.shadow_range > 1024
            || !self.decoration.shadow_offset_x.is_finite()
            || !self.decoration.shadow_offset_y.is_finite()
        {
            return Err("Invalid decoration geometry".into());
        }
        for color in [
            &general.active_border_color,
            &general.inactive_border_color,
            &self.decoration.shadow_color,
        ] {
            if color
                .iter()
                .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
            {
                return Err("RGBA values must be finite and between 0 and 1".into());
            }
        }
        let mut seen = Vec::new();
        for bind in &self.binds {
            let parsed = ParsedKeyBind::parse(&bind.keys)
                .ok_or_else(|| format!("Invalid key binding: {}", bind.keys))?;
            if seen.contains(&parsed) {
                return Err(format!("Duplicate key binding: {}", bind.keys));
            }
            seen.push(parsed.clone());
            let valid = crate::input::Action::parse(&bind.action, bind.arg.as_deref())
                .is_some_and(|action| action.is_pointer() == (parsed.keysym >= 0x20000000));
            if !valid {
                return Err(format!(
                    "Invalid action or argument for {}: {}",
                    bind.keys, bind.action
                ));
            }
        }
        Ok(())
    }

    /// Get parsed keybinds
    pub fn parsed_binds(&self) -> Vec<(ParsedKeyBind, crate::input::Action)> {
        self.binds
            .iter()
            .filter_map(|bind| {
                ParsedKeyBind::parse(&bind.keys).map(|parsed| {
                    (
                        parsed,
                        crate::input::Action::parse(&bind.action, bind.arg.as_deref())
                            .expect("validated binding"),
                    )
                })
            })
            .collect()
    }
}

fn dirs_config_path() -> std::path::PathBuf {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| "/tmp".into())
                .join(".config")
        });
    config_dir.join("lingxi/lingxi.toml")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_bindings_merge_override_unbind_and_can_clear_defaults() {
        let c = LingxiConfig::parse("[[binds]]\nkeys='Super+Return'\naction='exec'\narg='foot'\n[[binds]]\nkeys='Super+Q'\naction='unbind'").unwrap();
        assert!(
            c.binds
                .iter()
                .any(|b| b.keys == "Super+Return" && b.arg.as_deref() == Some("foot"))
        );
        assert!(!c.binds.iter().any(|b| b.keys == "Super+Q"));
        assert!(c.binds.iter().any(|b| b.keys == "Super+Left"));
        assert!(
            LingxiConfig::parse("clear_default_binds=true")
                .unwrap()
                .binds
                .is_empty()
        );
        assert!(
            LingxiConfig::parse("[[binds]]\nkeys='Super+Left'\naction='pointer-move'").is_err()
        );
        assert!(
            LingxiConfig::parse("[[binds]]\nkeys='Super+MouseLeft'\naction='exec'\narg='foot'")
                .is_err()
        );
        assert!(LingxiConfig::parse("[[binds]]\nkeys='Super+Q'\naction='close'\n[[binds]]\nkeys='Logo+q'\naction='close'").is_err());
    }
    #[test]
    fn invalid_layout_ratio_is_rejected() {
        for value in ["nan", "inf", "0.0", "1.0"] {
            assert!(LingxiConfig::parse(&format!("[layout]\nsplit_ratio = {value}")).is_err());
        }
        assert!(LingxiConfig::parse("[layout]\nsplit_ratio = 0.5").is_ok());
    }

    #[test]
    fn example_config_is_valid_and_ambiguous_binds_are_rejected() {
        assert!(LingxiConfig::parse(include_str!("../../lingxi.example.toml")).is_ok());
        for keys in ["Super+A+B", "Super+Typo", "Super"] {
            assert!(ParsedKeyBind::parse(keys).is_none());
        }
        for content in [
            "[layout]\nsplit_ratop = 0.5",
            "[[binds]]\nkeys = 'Super+1'\naction = 'workspace'\narg = '0'",
            "[[binds]]\nkeys = 'Super+A'\naction = 'typo'",
            "[general]\ncursor_size = 0",
            "[decoration]\nshadow_offset_x = nan",
        ] {
            assert!(LingxiConfig::parse(content).is_err(), "{content}");
        }
    }
}
