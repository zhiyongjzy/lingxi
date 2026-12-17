//! Physical keyboard requests cross into the native backend without owning devices.
use smithay::input::keyboard::{KeysymHandle, ModifiersState};
use xkbcommon::xkb::keysyms::{KEY_F1, KEY_XF86Switch_VT_1};

/// Only a backend holding a native libseat session enables this control path.
/// Winit/headless keep forwarding ordinary Ctrl+Alt+F-key chords to their clients.
#[derive(Default)]
pub(crate) struct SessionControl {
    enabled: bool,
    requested_vt: Option<u8>,
}

impl SessionControl {
    pub(crate) fn enable(&mut self) {
        self.enabled = true;
    }

    pub(crate) fn target(&self, mods: &ModifiersState, keysym: &KeysymHandle) -> Option<u8> {
        if !self.enabled {
            return None;
        }
        switch_vt_target(
            mods,
            keysym.modified_sym().raw(),
            keysym.raw_syms().iter().map(|sym| sym.raw()),
        )
    }

    pub(crate) fn request(&mut self, vt: u8) {
        if self.enabled && (1..=12).contains(&vt) {
            self.requested_vt = Some(vt);
        }
    }

    pub(crate) fn take_request(&mut self) -> Option<u8> {
        self.requested_vt.take()
    }

    pub(crate) fn cancel_request(&mut self) {
        self.requested_vt = None;
    }
}

fn switch_vt_target(
    mods: &ModifiersState,
    modified: u32,
    raw_syms: impl IntoIterator<Item = u32>,
) -> Option<u8> {
    if mods.logo || mods.shift {
        return None;
    }
    // XKB's standard Ctrl+Alt+F-key mapping produces XF86Switch_VT_n.
    if let Some(vt) = numbered_keysym(modified, KEY_XF86Switch_VT_1) {
        return Some(vt);
    }
    // Also support keymaps that retain F1-F12 under Ctrl+Alt.
    if mods.ctrl && mods.alt {
        raw_syms
            .into_iter()
            .find_map(|sym| numbered_keysym(sym, KEY_F1))
    } else {
        None
    }
}

fn numbered_keysym(sym: u32, first: u32) -> Option<u8> {
    sym.checked_sub(first)
        .filter(|offset| *offset < 12)
        .map(|offset| (offset + 1) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tty_keymaps_support_standard_symbols_and_plain_function_keys() {
        let mods = ModifiersState {
            ctrl: true,
            alt: true,
            ..Default::default()
        };
        for vt in 1..=12 {
            let offset = u32::from(vt - 1);
            assert_eq!(
                switch_vt_target(&mods, KEY_XF86Switch_VT_1 + offset, [KEY_F1 + offset]),
                Some(vt)
            );
            assert_eq!(
                switch_vt_target(&mods, KEY_F1 + offset, [KEY_F1 + offset]),
                Some(vt)
            );
        }
        assert_eq!(switch_vt_target(&mods, KEY_F1 + 12, [KEY_F1 + 12]), None);
        assert_eq!(switch_vt_target(&mods, KEY_XF86Switch_VT_1 + 12, []), None);
    }

    #[test]
    fn tty_matching_preserves_other_shortcuts_and_honors_explicit_xkb_symbols() {
        let mods = ModifiersState::default();
        assert_eq!(switch_vt_target(&mods, KEY_F1, [KEY_F1]), None);
        assert_eq!(
            switch_vt_target(&mods, KEY_XF86Switch_VT_1 + 2, []),
            Some(3)
        );
        for (ctrl, alt, shift, logo) in [
            (true, false, false, false),
            (false, true, false, false),
            (true, true, true, false),
            (true, true, false, true),
        ] {
            let mods = ModifiersState {
                ctrl,
                alt,
                shift,
                logo,
                ..Default::default()
            };
            assert_eq!(switch_vt_target(&mods, KEY_F1 + 2, [KEY_F1 + 2]), None);
        }
    }
}
