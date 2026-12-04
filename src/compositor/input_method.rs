//! Explicit executable authorization, independent of who starts the input method.
use super::LingxiState;
use smithay::{
    desktop::utils::bbox_from_surface_tree,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
    wayland::{input_method::InputMethodKeyboardGrab, text_input::TextInputSeat},
};
use std::{
    collections::HashSet,
    io,
    os::{
        fd::AsRawFd,
        unix::{fs::MetadataExt, net::UnixStream},
    },
    path::Path,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Executable {
    device: u64,
    inode: u64,
}
impl Executable {
    fn at(path: &Path) -> io::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected an executable file",
            ));
        }
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
}
#[derive(Debug, Default)]
pub struct InputMethodPolicy {
    executables: HashSet<Executable>,
}
impl InputMethodPolicy {
    pub fn from_paths(paths: &[String]) -> Result<Self, String> {
        let mut executables = HashSet::new();
        for path in paths {
            if !Path::new(path).is_absolute() {
                return Err("input_method.trusted_executables requires absolute paths".into());
            }
            let identity = Executable::at(Path::new(path))
                .map_err(|e| format!("trusted input method {path}: {e}"))?;
            executables.insert(identity);
        }
        Ok(Self { executables })
    }
    /// SO_PEERCRED is kernel supplied. Names, app_id, environment and client
    /// requests do not grant privilege. Missing credentials/proc data deny it.
    pub(crate) fn authorizes(&self, stream: &UnixStream) -> bool {
        if self.executables.is_empty() {
            return false;
        }
        let mut peer = std::mem::MaybeUninit::<libc::ucred>::uninit();
        let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: live socket fd and writable, correctly sized ucred/length.
        let status = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                peer.as_mut_ptr().cast(),
                &mut length,
            )
        };
        if status != 0 || length as usize != std::mem::size_of::<libc::ucred>() {
            return false;
        }
        // SAFETY: getsockopt filled exactly one ucred.
        let peer = unsafe { peer.assume_init() };
        // SAFETY: geteuid has no pointer arguments or memory side effects.
        if peer.pid <= 0 || peer.uid != unsafe { libc::geteuid() } {
            return false;
        }
        Executable::at(Path::new(&format!("/proc/{}/exe", peer.pid)))
            .is_ok_and(|identity| self.executables.contains(&identity))
    }
}

impl LingxiState {
    pub(crate) fn input_method_active(&self) -> bool {
        if self.locked
            || self.input_paused
            || self.popups.is_grabbed()
            || self.controls.ime_suspended_for_super
            || self.controls.mode != crate::input::controls::Mode::Normal
        {
            return false;
        }
        let mut active = false;
        self.seat
            .text_input()
            .with_active_text_input(|_, _| active = true);
        active
    }
    pub(crate) fn set_text_input_focus(&mut self, focused: Option<WlSurface>) {
        let focused = if self.locked
            || self.input_paused
            || self.popups.is_grabbed()
            || self.controls.ime_suspended_for_super
            || self.controls.mode != crate::input::controls::Mode::Normal
        {
            None
        } else {
            focused
        };
        let text_input = self.seat.text_input();
        if text_input.focus() == focused {
            return;
        }
        // Leave clears the previous active instance before changing clients.
        text_input.leave();
        text_input.set_focus(focused.clone());
        if focused.is_some() {
            text_input.enter();
        }
        self.ime_popup = None;
        self.mark_dirty();
    }
    pub(crate) fn refresh_input_method(&mut self) {
        if let Some(keyboard) = self.seat.get_keyboard() {
            self.controls
                .observe_super_shortcut(&keyboard.modifier_state());
        }
        let focus = self
            .seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus());
        self.set_text_input_focus(focus.map(Into::into));
        if !self.input_method_active() {
            if let Some(keyboard) = self.seat.get_keyboard() {
                // Only remove this grab type; application popup grabs remain.
                if keyboard
                    .with_grab(|_, grab| grab.is::<InputMethodKeyboardGrab>())
                    .unwrap_or(false)
                {
                    keyboard.unset_grab(self);
                }
            }
        }
    }
    /// Cursor rectangles are surface-local. Resolve the parent's current origin
    /// every frame so floating moves and animations also move the candidates.
    pub(crate) fn input_popup_location(&self) -> Option<Point<i32, Logical>> {
        if !self.input_method_active() {
            return None;
        }
        let popup = self.ime_popup.as_ref().filter(|popup| popup.alive())?;
        let parent = popup.get_parent()?;
        let base = if let Some(window) = self
            .window_for_surface(&parent.surface)
            .filter(|w| self.is_visible(w))
        {
            self.window_surface_origin(&window)?
        } else {
            let mut origin = None;
            for output in self.space.outputs() {
                let map = smithay::desktop::layer_map_for_output(output);
                if let Some(layer) = map
                    .layers()
                    .find(|layer| layer.wl_surface() == &parent.surface)
                {
                    origin = map
                        .layer_geometry(layer)
                        .map(|geo| output.current_location() + geo.loc);
                    break;
                }
            }
            origin?
        };
        let cursor = popup.text_input_rectangle();
        let bbox = bbox_from_surface_tree(popup.wl_surface(), (0, 0));
        if bbox.size.w <= 0 || bbox.size.h <= 0 {
            return None;
        }
        let output = self.output_for_surface(&parent.surface)?;
        let screen = self.space.output_geometry(output)?;
        let x = (base.x + cursor.loc.x).clamp(
            screen.loc.x,
            screen.loc.x + (screen.size.w - bbox.size.w).max(0),
        );
        let below = base.y + cursor.loc.y + cursor.size.h + 4;
        let y = if below + bbox.size.h <= screen.loc.y + screen.size.h {
            below
        } else {
            base.y + cursor.loc.y - bbox.size.h - 4
        };
        let y = y.clamp(
            screen.loc.y,
            screen.loc.y + (screen.size.h - bbox.size.h).max(0),
        );
        Some(Point::from((x, y)) - bbox.loc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authorization_uses_actual_executable_and_does_not_accept_another_program() {
        let (server, _) = UnixStream::pair().unwrap();
        assert!(!InputMethodPolicy::default().authorizes(&server));
        let this = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            InputMethodPolicy::from_paths(&[this])
                .unwrap()
                .authorizes(&server)
        );
        assert!(
            !InputMethodPolicy::from_paths(&["/usr/bin/true".into()])
                .unwrap()
                .authorizes(&server)
        );
        assert!(InputMethodPolicy::from_paths(&["feibai".into()]).is_err());
        assert!(InputMethodPolicy::from_paths(&["/does/not/exist/feibai".into()]).is_err());
    }
}
