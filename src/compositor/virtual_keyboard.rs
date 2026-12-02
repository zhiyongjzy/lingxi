//! Adapter for Smithay 0.7's raw virtual-key delivery path. Preserve virtual
//! keymaps/modifiers, bypass IM grabs, and record the exact serial actually sent.
use super::LingxiState;
use smithay::reexports::rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use smithay::{
    reexports::{
        wayland_protocols_misc::zwp_virtual_keyboard_v1::server::{
            zwp_virtual_keyboard_v1 as vk, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, Resource,
            backend::ObjectId,
            protocol::{
                wl_keyboard::{KeyState, KeymapFormat, WlKeyboard},
                wl_surface::WlSurface,
            },
        },
    },
    utils::SERIAL_COUNTER,
    wayland::virtual_keyboard::{VirtualKeyboardManagerState, VirtualKeyboardUserData},
};
use std::{
    collections::HashMap,
    fs::File,
    io::{Seek, SeekFrom, Write},
    os::fd::AsFd,
    os::unix::fs::FileExt,
};
use xkbcommon::xkb;

#[derive(Default)]
struct KeyboardState {
    modifiers: [u32; 4],
}
#[derive(Default)]
pub struct VirtualKeyboards {
    keyboards: HashMap<ObjectId, KeyboardState>,
}
impl VirtualKeyboards {
    pub fn remove(&mut self, resource: &ZwpVirtualKeyboardV1) {
        self.keyboards.remove(&resource.id());
    }
}
fn keymap_snapshot(fd: std::os::fd::OwnedFd, size: u32) -> Option<File> {
    if size == 0 || size > 16 * 1024 * 1024 {
        return None;
    }
    let file = File::from(fd);
    let mut bytes = vec![0; size as usize];
    file.read_exact_at(&mut bytes, 0).ok()?;
    if bytes.last() != Some(&0) {
        return None;
    }
    let descriptor = memfd_create(
        c"lingxi-virtual-keymap",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )
    .ok()?;
    let mut snapshot = File::from(descriptor);
    snapshot.write_all(&bytes).ok()?;
    snapshot.seek(SeekFrom::Start(0)).ok()?;
    fcntl_add_seals(
        &snapshot,
        SealFlags::SEAL | SealFlags::GROW | SealFlags::SHRINK | SealFlags::WRITE,
    )
    .ok()?;
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let descriptor = snapshot.as_fd().try_clone_to_owned().ok()?;
    // SAFETY: the sealed, correctly sized snapshot cannot change during mmap/parsing.
    let parsed = unsafe {
        xkb::Keymap::new_from_fd(
            &context,
            descriptor,
            size as usize,
            xkb::KEYMAP_FORMAT_TEXT_V1,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
    }
    .ok()
    .flatten()?;
    drop(parsed);
    Some(snapshot)
}

impl LingxiState {
    pub(crate) fn virtual_keyboard_request(
        &mut self,
        client: &Client,
        resource: &ZwpVirtualKeyboardV1,
        request: vk::Request,
        data: &VirtualKeyboardUserData<Self>,
        display: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            vk::Request::Keymap { format, fd, size } => {
                if format != KeymapFormat::XkbV1 as u32 {
                    return;
                }
                let Some(snapshot) = keymap_snapshot(fd, size) else {
                    tracing::warn!("invalid virtual keyboard keymap");
                    return;
                };
                let Ok(fd) = snapshot.as_fd().try_clone_to_owned() else {
                    return;
                };
                <VirtualKeyboardManagerState as Dispatch<
                    ZwpVirtualKeyboardV1,
                    VirtualKeyboardUserData<Self>,
                    Self,
                >>::request(
                    self,
                    client,
                    resource,
                    vk::Request::Keymap { format, fd, size },
                    data,
                    display,
                    init,
                );
                self.virtual_keyboards
                    .keyboards
                    .entry(resource.id())
                    .or_default();
            }
            vk::Request::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
            } => {
                if let Some(keyboard) = self.virtual_keyboards.keyboards.get_mut(&resource.id()) {
                    keyboard.modifiers = [mods_depressed, mods_latched, mods_locked, group];
                }
                <VirtualKeyboardManagerState as Dispatch<
                    ZwpVirtualKeyboardV1,
                    VirtualKeyboardUserData<Self>,
                    Self,
                >>::request(
                    self,
                    client,
                    resource,
                    vk::Request::Modifiers {
                        mods_depressed,
                        mods_latched,
                        mods_locked,
                        group,
                    },
                    data,
                    display,
                    init,
                );
            }
            vk::Request::Key { time, key, state } => {
                let Some(keyboard) = self.virtual_keyboards.keyboards.get(&resource.id()) else {
                    resource.post_error(vk::Error::NoKeymap, "key sent before a valid keymap");
                    return;
                };
                let [mods_depressed, mods_latched, mods_locked, group] = keyboard.modifiers;
                // Re-activate the virtual keymap after any intervening physical-key input.
                <VirtualKeyboardManagerState as Dispatch<
                    ZwpVirtualKeyboardV1,
                    VirtualKeyboardUserData<Self>,
                    Self,
                >>::request(
                    self,
                    client,
                    resource,
                    vk::Request::Modifiers {
                        mods_depressed,
                        mods_latched,
                        mods_locked,
                        group,
                    },
                    data,
                    display,
                    init,
                );
                self.deliver_virtual_key(display, time, key, state);
            }
            request => <VirtualKeyboardManagerState as Dispatch<
                ZwpVirtualKeyboardV1,
                VirtualKeyboardUserData<Self>,
                Self,
            >>::request(self, client, resource, request, data, display, init),
        }
    }
    fn deliver_virtual_key(&mut self, display: &DisplayHandle, time: u32, key: u32, state: u32) {
        let Some(focus) = self
            .seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus())
        else {
            return;
        };
        let surface = WlSurface::from(focus);
        let Some(client) = surface.client() else {
            return;
        };
        let backend = display.backend_handle();
        let mut objects = Vec::new();
        // Collect only: calling backend methods in this callback would reacquire its lock.
        if backend
            .with_all_objects_for(client.id(), |id| objects.push(id))
            .is_err()
        {
            return;
        }
        // There is currently one advertised seat. All this client's wl_keyboard resources
        // belong to it; keep this resource lookup within the protocol adapter.
        let keyboards = objects
            .into_iter()
            .filter(|id| id.interface().name == "wl_keyboard")
            .filter_map(|id| WlKeyboard::from_id(display, id).ok())
            .collect::<Vec<_>>();
        if keyboards.is_empty() {
            return;
        }
        let serial = SERIAL_COUNTER.next_serial();
        let state = if state == 1 {
            KeyState::Pressed
        } else {
            KeyState::Released
        };
        for keyboard in keyboards {
            keyboard.key(serial.into(), time, key, state);
        }
        self.input_serials.record(serial, Some(surface));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keymap_snapshot_preserves_sender_offset_and_is_immutable() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(
            &context,
            "",
            "",
            "us",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap();
        let mut bytes = keymap
            .get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)
            .into_bytes();
        bytes.push(0);
        let descriptor = memfd_create(c"virtual-keyboard-source", MemfdFlags::CLOEXEC).unwrap();
        let mut source = File::from(descriptor);
        source.write_all(&bytes).unwrap();
        source.seek(SeekFrom::Start(17)).unwrap();
        let mut snapshot = keymap_snapshot(
            source.as_fd().try_clone_to_owned().unwrap(),
            bytes.len() as u32,
        )
        .unwrap();
        assert_eq!(source.stream_position().unwrap(), 17);
        assert!(snapshot.write_all(b"x").is_err());
        assert_eq!(snapshot.metadata().unwrap().len(), bytes.len() as u64);
    }
}
