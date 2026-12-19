//! Runtime config applies values to the existing model rather than replacing it.
use super::LingxiState;
use crate::{
    config::LingxiConfig,
    control::{Command, PreparedConfig},
};
use std::{sync::Arc, time::Duration};

impl LingxiState {
    pub(crate) fn prepare_config(
        &self,
        mut config: LingxiConfig,
    ) -> Result<PreparedConfig, String> {
        config.validate()?;
        if config.notifications.enabled != self.config.notifications.enabled {
            return Err("Changing notifications.enabled requires restarting Lingxi".into());
        }
        if config.clipboard != self.config.clipboard {
            return Err("clipboard authorization changes require restarting Lingxi".into());
        }
        if config.capture.trusted_executables != self.config.capture.trusted_executables {
            return Err("capture authorization changes require restarting Lingxi".into());
        }
        if config.input_method != self.config.input_method {
            return Err("input_method authorization changes require restarting Lingxi".into());
        }
        if self.locked && config.lock != self.config.lock {
            return Err("Lock configuration cannot change while locked".into());
        }
        config.no_autostart = self.config.no_autostart;
        config.source_path = self.config.source_path.clone();
        let binds = Arc::new(config.parsed_binds());
        Ok(PreparedConfig { config, binds })
    }
    pub(crate) fn apply_config(&mut self, prepared: PreparedConfig) {
        let old = &self.config;
        let media_changed = old.media != prepared.config.media;
        let input_changed =
            old.input != prepared.config.input || old.binds != prepared.config.binds;
        let cursor_changed = old.general.cursor_size != prepared.config.general.cursor_size;
        let layout_changed = old.general.gaps_inner != prepared.config.general.gaps_inner
            || old.general.gaps_outer != prepared.config.general.gaps_outer
            || old.layout != prepared.config.layout
            || old.animations != prepared.config.animations;
        if input_changed {
            self.cancel_pointer_gesture();
            self.end_drag();
            self.finish_switcher();
            self.end_input_mode();
            self.controls.repeat = None;
            // Keep pressed/consumed sets: a key held across reload must release
            // according to the original press, never leak a shortcut release.
        }
        if media_changed || input_changed {
            self.cancel_media();
            if self
                .controls
                .repeat
                .as_ref()
                .is_some_and(|repeat| matches!(repeat.action, crate::input::Action::Media(_)))
            {
                self.controls.repeat = None;
            }
        }
        self.keybinds = prepared.binds;
        self.config = prepared.config;
        self.refresh_wallpapers(true);
        self.animations.duration = if self.config.animations.enabled {
            Duration::from_millis(self.config.animations.window_open_ms)
        } else {
            Duration::ZERO
        };
        if !self.config.animations.enabled {
            self.animations.finish_targets();
        }
        for workspace in &mut self.workspaces {
            workspace.configure_layout_defaults(
                self.config.layout.split_ratio,
                self.config.general.gaps_inner as f64,
            );
        }
        if cursor_changed {
            *self.scene_cache.cursor.borrow_mut() =
                crate::renderer::cursor::CursorThemeCache::default();
        }
        if layout_changed {
            self.relayout();
            self.tick_animations();
        }
        self.control.revision += 1;
        self.control.last_error = None;
        self.mark_dirty();
    }
    pub(crate) fn control_command(&mut self, command: Command) -> serde_json::Value {
        match command {
            Command::Action(action) => {
                self.apply_action(action);
                serde_json::Value::Null
            }
            Command::Query(query) => self.control_snapshot(query),
        }
    }
}
