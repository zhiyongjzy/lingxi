//! Regression tests with a real Wayland connection. The client runs on a worker
//! and the test thread dispatches the actual compositor; no desktop is replaced.
#[path = "capture_tests.rs"]
mod capture;
#[path = "capture_ux_tests.rs"]
mod capture_ux;
#[path = "clipboard_tests.rs"]
mod clipboard;
#[path = "cursor_popup_tests.rs"]
mod cursor_popup;
#[path = "decoration_scene_tests.rs"]
mod decoration_scene;
#[path = "desktop_view_tests.rs"]
mod desktop_view;
#[path = "firefox_tests.rs"]
mod firefox;
#[path = "foreign_dialog_tests.rs"]
mod foreign_dialog;
#[path = "greeter_scene_tests.rs"]
mod greeter_scene;
#[path = "media_tests.rs"]
mod media_controls;
#[path = "multi_output_tests.rs"]
mod multi_output;
#[path = "native_lock_tests.rs"]
mod native_lock;
#[path = "notifications_tests.rs"]
mod native_notifications;
#[path = "notifications_bus_tests.rs"]
mod notifications_bus;
#[path = "notifications_scene_tests.rs"]
mod notifications_scene;
#[path = "output_tests.rs"]
mod output_lifecycle;
#[path = "runtime_config_tests.rs"]
mod runtime_config;
#[path = "runtime_frame_tests.rs"]
mod runtime_frame;
#[path = "session_input_tests.rs"]
mod session_input;
#[path = "wallpaper_scene_tests.rs"]
mod wallpaper_scene;
#[path = "window_policy_tests.rs"]
mod window_policy;
use super::*;
use smithay::reexports::wayland_server::Resource;
use std::{
    collections::HashMap,
    os::unix::net::UnixStream,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use wayland_client::protocol::wl_callback;
use wayland_client::protocol::{wl_data_device, wl_data_device_manager, wl_data_offer};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
    },
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1,
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1, wp_fractional_scale_v1,
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
};

use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3, zwp_text_input_v3,
};
use wayland_protocols::xdg::activation::v1::client::{xdg_activation_token_v1, xdg_activation_v1};
use wayland_protocols::xdg::foreign::zv2::client::{
    zxdg_exported_v2, zxdg_exporter_v2, zxdg_imported_v2, zxdg_importer_v2,
};
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_manager_v2;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1,
};

use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

enum Request {
    FractionalScale(u32),
    Create(bool),
    CreateLayer(i32, bool),
    DestroyLayer(u32),
    Map(u32),
    Paint(u32, [u8; 4]),
    Fullscreen(u32, Option<u32>),
    Parent(u32, Option<u32>),
    Export(u32),
    RevokeExport(u32),
    Maximize(u32, bool),
    Subsurface(u32),
    NativeGesture(u32, Option<xdg_toplevel::ResizeEdge>, Option<u32>),
    ActivationToken(Option<u32>, Option<u32>),
    Activate(u32),
    ActivateExternal(u32, String),
    Unmap(u32),
    Destroy(u32),
    Limits(u32, i32, i32, i32, i32),
    Geometry(u32, i32, i32, i32, i32),
    Text(bool),
    WantText(bool),
    TextCursor(i32, i32, i32, i32),
    VirtualKeys(Vec<(u32, u32)>),
    NamedCursor(wp_cursor_shape_device_v1::Shape, Option<u32>),
    CursorSurface(i32, i32, i32),
    CursorHotspot(i32, i32),
    HideCursor,
    DestroyCursor,
    Popup(u32, i32, i32, Option<u32>),
    RepositionPopup(u32, i32, i32, u32),
    CommitPopup(u32),
    DestroyPopup(u32),
    FrameOnly(u32),
    BindOutput(u32),
    Sync,
    ReadClipboard,
    ReadClipboardAs(String),
    CopyClipboard(Arc<clipboard::Payload>),
    ClearClipboard,
    DropClipboardSources,
    BindDataControl(bool),
    ReadDataControl(bool, String),
    CopyDataControl(bool, Arc<clipboard::Payload>),
    ClearDataControl(bool),
    Stop,
}

fn key(h: &mut Harness, code: u32, pressed: bool) {
    use smithay::backend::input::{InputEvent, KeyState};
    h.state
        .handle_input::<super::test_input::TestBackend>(InputEvent::Keyboard {
            event: super::test_input::TestKey {
                code,
                state: if pressed {
                    KeyState::Pressed
                } else {
                    KeyState::Released
                },
            },
        });
}

#[test]
fn locked_key_releases_update_modifiers_and_pointer_cannot_focus() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.state.begin_internal_lock();
    key(&mut h, 42, true);
    key(&mut h, 42, false); // Left Shift
    key(&mut h, 30, true);
    key(&mut h, 30, false); // A
    assert_eq!(h.state.native_lock.password.text(), "a");
    assert!(!h.state.seat.get_keyboard().unwrap().modifier_state().shift);
    use smithay::backend::input::{ButtonState, InputEvent};
    h.state
        .handle_input::<super::test_input::TestBackend>(InputEvent::PointerButton {
            event: super::test_input::TestButton {
                button: 0x110,
                state: ButtonState::Pressed,
            },
        });
    assert_eq!(h.focus_id(), None);
    assert!(h.state.drag_window.is_none());
}

#[test]
fn quit_requires_fresh_unmodified_confirmation_and_can_be_cancelled() {
    use crate::input::controls::Mode;
    let mut h = Harness::new();
    key(&mut h, 28, true); // Enter held before the dialog cannot confirm it.
    key(&mut h, 125, true);
    key(&mut h, 42, true);
    key(&mut h, 18, true); // Super+Shift+E
    assert_eq!(h.state.controls.mode, Mode::Quit);
    assert!(!h.state.shutdown_requested);
    key(&mut h, 28, true);
    assert!(!h.state.shutdown_requested);
    for code in [18, 42, 125, 28] {
        key(&mut h, code, false);
    }
    key(&mut h, 1, true);
    key(&mut h, 1, false); // Escape
    assert_eq!(h.state.controls.mode, Mode::Normal);
    assert!(!h.state.shutdown_requested);
    key(&mut h, 125, true);
    key(&mut h, 42, true);
    key(&mut h, 18, true);
    for code in [18, 42, 125] {
        key(&mut h, code, false);
    }
    key(&mut h, 28, true);
    assert!(h.state.shutdown_requested);
}

#[test]
fn resize_mode_changes_current_window_locally_and_consumes_releases() {
    use crate::input::controls::Mode;
    let mut h = Harness::new();
    for _ in 0..3 {
        h.request(Request::Create(true));
    }
    let before = h.layout(0).arrange(h.state.usable_area());
    key(&mut h, 125, true);
    key(&mut h, 19, true);
    key(&mut h, 19, false);
    key(&mut h, 125, false); // Super+R
    assert!(matches!(h.state.controls.mode, Mode::Resize(_)));
    key(&mut h, 36, true);
    key(&mut h, 36, false); // J grows bottom child height
    let after = h.layout(0).arrange(h.state.usable_area());
    assert_eq!(after[0], before[0]);
    assert_eq!(after[2].width, before[2].width);
    assert_eq!(after[2].height, before[2].height + 10.0);
    assert!(h.state.controls.consumed.is_empty());
    key(&mut h, 28, true);
    key(&mut h, 28, false);
    assert_eq!(h.state.controls.mode, Mode::Normal);
    // Old Super+Ctrl+L has no default binding and cannot mutate the tree.
    key(&mut h, 125, true);
    key(&mut h, 29, true);
    key(&mut h, 38, true);
    assert_eq!(after, h.layout(0).arrange(h.state.usable_area()));
}

#[test]
fn ordinary_floating_click_does_not_drag_but_super_click_does() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let loc = h.state.space.element_location(&h.window(id)).unwrap();
    h.state.pointer_location = (loc.x as f64 + 10.0, loc.y as f64 + 10.0).into();
    use smithay::backend::input::{ButtonState, InputEvent};
    for state in [ButtonState::Pressed, ButtonState::Released] {
        h.state
            .handle_input::<super::test_input::TestBackend>(InputEvent::PointerButton {
                event: super::test_input::TestButton {
                    button: 0x110,
                    state,
                },
            });
    }
    assert!(h.state.drag_window.is_none());
    key(&mut h, 125, true);
    h.state
        .handle_input::<super::test_input::TestBackend>(InputEvent::PointerButton {
            event: super::test_input::TestButton {
                button: 0x110,
                state: ButtonState::Pressed,
            },
        });
    assert_eq!(h.state.drag_window, Some(h.window(id)));
}
struct ClientWindow {
    surface: wl_surface::WlSurface,
    xdg: xdg_surface::XdgSurface,
    top: xdg_toplevel::XdgToplevel,
    buffer: wl_buffer::WlBuffer,
}
struct ClientPopup {
    surface: wl_surface::WlSurface,
    xdg: xdg_surface::XdgSurface,
    popup: xdg_popup::XdgPopup,
    buffer: wl_buffer::WlBuffer,
}
struct ClientLayer {
    surface: wl_surface::WlSurface,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    buffer: wl_buffer::WlBuffer,
}
impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure { serial, .. } = event {
            layer.ack_configure(serial);
        } else if let zwlr_layer_surface_v1::Event::Closed = event {
            state
                .events
                .lock()
                .unwrap()
                .layer_closed
                .push(layer.id().protocol_id());
        }
    }
}
delegate_noop!(TestClient: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);

fn shm_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<TestClient>,
    size: (i32, i32),
) -> wl_buffer::WlBuffer {
    shm_buffer_color(shm, qh, size, [0x20, 0x40, 0xe0, 0xff])
}
fn shm_buffer_color(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<TestClient>,
    size: (i32, i32),
    color: [u8; 4],
) -> wl_buffer::WlBuffer {
    use std::io::Write;
    use std::os::fd::{AsFd, FromRawFd};
    let name = std::ffi::CString::new("lingxi-test").unwrap();
    // SAFETY: constant valid name, successful fd ownership passes to File exactly once.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0);
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let bytes = size.0 * size.1 * 4;
    file.set_len(bytes as u64).unwrap();
    file.write_all(&color.repeat((size.0 * size.1) as usize))
        .unwrap();
    let pool = shm.create_pool(file.as_fd(), bytes, qh, ());
    let buffer = pool.create_buffer(
        0,
        size.0,
        size.1,
        size.0 * 4,
        wl_shm::Format::Argb8888,
        qh,
        (),
    );
    pool.destroy();
    buffer
}

#[derive(Default)]
struct TestClient {
    globals: Vec<String>,
    events: Arc<std::sync::Mutex<ProtocolEvents>>,
    keymap: Option<(std::fs::File, u32)>,
    text_input: Option<zwp_text_input_v3::ZwpTextInputV3>,
    want_text: bool,
    activation_token: Option<String>,
    clipboard_offer: Option<wl_data_offer::WlDataOffer>,
    ext_clipboard_offer: Option<wayland_protocols::ext::data_control::v1::client::ext_data_control_offer_v1::ExtDataControlOfferV1>,
    wlr_clipboard_offer: Option<wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1>,
}
#[derive(Default)]
struct ProtocolEvents {
    fractional_scales: Vec<(u32, u32)>,
    buffer_scales: Vec<(u32, i32)>,
    buffer_transforms: Vec<(u32, u32)>,
    keys: Vec<(u32, bool)>,
    buttons: Vec<(u32, bool)>,
    pointer_positions: Vec<(f64, f64)>,
    pointer_enter_serial: u32,
    input_serial: u32,
    keyboard_focus: Vec<u32>,
    popup_done: Vec<u32>,
    popup_configures: Vec<(u32, i32, i32, i32, i32)>,
    repositioned: Vec<(u32, u32)>,
    cursor_frames: Vec<u32>,
    close: Vec<u32>,
    toplevel_states: Vec<(u32, i32, i32, Vec<u32>)>,
    capabilities: Vec<Vec<u32>>,
    commits: Vec<String>,
    preedit: Vec<String>,
    text_focus: Vec<(u32, bool)>,
    registry_added: Vec<(u32, String)>,
    registry_removed: Vec<u32>,
    foreign_handles: Vec<String>,
    foreign_destroyed: usize,
    layer_closed: Vec<u32>,
    clipboard_copies: Vec<Vec<u8>>,
}
delegate_noop!(TestClient: ignore wl_data_device_manager::WlDataDeviceManager);
delegate_noop!(TestClient: ignore wl_data_offer::WlDataOffer);
impl Dispatch<wl_data_device::WlDataDevice, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_device::Event::Selection { id } = event {
            state.clipboard_offer = id;
        }
    }
    wayland_client::event_created_child!(TestClient, wl_data_device::WlDataDevice, [
        0 => (wl_data_offer::WlDataOffer, ())
    ]);
}
delegate_noop!(TestClient: ignore zxdg_exporter_v2::ZxdgExporterV2);
delegate_noop!(TestClient: ignore zxdg_importer_v2::ZxdgImporterV2);
impl Dispatch<zxdg_exported_v2::ZxdgExportedV2, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zxdg_exported_v2::ZxdgExportedV2,
        event: zxdg_exported_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_exported_v2::Event::Handle { handle } = event {
            state.events.lock().unwrap().foreign_handles.push(handle);
        }
    }
}
impl Dispatch<zxdg_imported_v2::ZxdgImportedV2, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zxdg_imported_v2::ZxdgImportedV2,
        event: zxdg_imported_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, zxdg_imported_v2::Event::Destroyed) {
            state.events.lock().unwrap().foreign_destroyed += 1;
        }
    }
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Key {
                serial,
                key,
                state: key_state,
                ..
            } => {
                let mut events = state.events.lock().unwrap();
                events.input_serial = serial;
                events.keys.push((
                    key,
                    key_state == wayland_client::WEnum::Value(wl_keyboard::KeyState::Pressed),
                ));
            }
            wl_keyboard::Event::Enter { surface, .. } => {
                state
                    .events
                    .lock()
                    .unwrap()
                    .keyboard_focus
                    .push(surface.id().protocol_id());
            }
            wl_keyboard::Event::Keymap { fd, size, .. } => state.keymap = Some((fd.into(), size)),
            _ => {}
        }
    }
}
delegate_noop!(TestClient: ignore zwp_text_input_manager_v3::ZwpTextInputManagerV3);
delegate_noop!(TestClient: ignore zwp_input_method_manager_v2::ZwpInputMethodManagerV2);
delegate_noop!(TestClient: ignore zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1);
delegate_noop!(TestClient: ignore zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1);
impl Dispatch<zwp_text_input_v3::ZwpTextInputV3, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_text_input_v3::ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut log = state.events.lock().unwrap();
        match event {
            zwp_text_input_v3::Event::CommitString { text } => {
                log.commits.push(text.unwrap_or_default())
            }
            zwp_text_input_v3::Event::PreeditString { text, .. } => {
                log.preedit.push(text.unwrap_or_default())
            }
            zwp_text_input_v3::Event::Enter { surface } => {
                log.text_focus.push((surface.id().protocol_id(), true));
                if state.want_text
                    && let Some(text) = &state.text_input
                {
                    text.enable();
                    text.set_cursor_rectangle(10, 20, 2, 18);
                    text.commit();
                }
            }
            zwp_text_input_v3::Event::Leave { surface } => {
                log.text_focus.push((surface.id().protocol_id(), false))
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut events = state.events.lock().unwrap();
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface_x,
                surface_y,
                ..
            } => {
                events.pointer_enter_serial = serial;
                events.pointer_positions.push((surface_x, surface_y));
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => events.pointer_positions.push((surface_x, surface_y)),
            wl_pointer::Event::Button {
                serial,
                button,
                state: button_state,
                ..
            } => {
                events.input_serial = serial;
                events.buttons.push((
                    button,
                    button_state == wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed),
                ));
            }
            _ => {}
        }
    }
}
delegate_noop!(TestClient: ignore wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
delegate_noop!(TestClient: ignore wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);
delegate_noop!(TestClient: ignore xdg_positioner::XdgPositioner);
impl Dispatch<wl_callback::WlCallback, u32> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) {
            state.events.lock().unwrap().cursor_frames.push(*id);
        }
    }
}
impl Dispatch<xdg_popup::XdgPopup, ()> for TestClient {
    fn event(
        state: &mut Self,
        popup: &xdg_popup::XdgPopup,
        event: xdg_popup::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut events = state.events.lock().unwrap();
        match event {
            xdg_popup::Event::PopupDone => events.popup_done.push(popup.id().protocol_id()),
            xdg_popup::Event::Configure {
                x,
                y,
                width,
                height,
            } => events
                .popup_configures
                .push((popup.id().protocol_id(), x, y, width, height)),
            xdg_popup::Event::Repositioned { token } => {
                events.repositioned.push((popup.id().protocol_id(), token))
            }
            _ => {}
        }
    }
}
impl Dispatch<xdg_toplevel::XdgToplevel, ()> for TestClient {
    fn event(
        state: &mut Self,
        top: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Configure {
            width,
            height,
            states,
        } = &event
        {
            let values = states
                .chunks_exact(4)
                .map(|b| u32::from_ne_bytes(b.try_into().unwrap()))
                .collect();
            state.events.lock().unwrap().toplevel_states.push((
                top.id().protocol_id(),
                *width,
                *height,
                values,
            ));
        }
        if let xdg_toplevel::Event::WmCapabilities { capabilities } = &event {
            state.events.lock().unwrap().capabilities.push(
                capabilities
                    .chunks_exact(4)
                    .map(|b| u32::from_ne_bytes(b.try_into().unwrap()))
                    .collect(),
            );
        }
        if let xdg_toplevel::Event::Close = event {
            state
                .events
                .lock()
                .unwrap()
                .close
                .push(top.id().protocol_id());
        }
    }
}
delegate_noop!(TestClient: ignore xdg_activation_v1::XdgActivationV1);
impl Dispatch<xdg_activation_token_v1::XdgActivationTokenV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &xdg_activation_token_v1::XdgActivationTokenV1,
        event: xdg_activation_token_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_activation_token_v1::Event::Done { token } = event {
            state.activation_token = Some(token);
        }
    }
}
delegate_noop!(TestClient: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(TestClient: ignore wl_subsurface::WlSubsurface);
delegate_noop!(TestClient: ignore wl_seat::WlSeat);
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name, interface, ..
            } => state
                .events
                .lock()
                .unwrap()
                .registry_added
                .push((name, interface)),
            wl_registry::Event::GlobalRemove { name } => {
                state.events.lock().unwrap().registry_removed.push(name)
            }
            _ => {}
        }
    }
}
delegate_noop!(TestClient: ignore wl_output::WlOutput);
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for TestClient {
    fn event(
        _: &mut Self,
        wm: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for TestClient {
    fn event(
        _: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
        }
    }
}
delegate_noop!(TestClient: ignore wl_compositor::WlCompositor);
impl Dispatch<wl_surface::WlSurface, ()> for TestClient {
    fn event(
        state: &mut Self,
        surface: &wl_surface::WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut events = state.events.lock().unwrap();
        match event {
            wl_surface::Event::PreferredBufferScale { factor } => events
                .buffer_scales
                .push((surface.id().protocol_id(), factor)),
            wl_surface::Event::PreferredBufferTransform {
                transform: wayland_client::WEnum::Value(transform),
            } => events
                .buffer_transforms
                .push((surface.id().protocol_id(), transform as u32)),
            _ => {}
        }
    }
}
delegate_noop!(TestClient: ignore wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1);
impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, u32> for TestClient {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        surface: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state
                .events
                .lock()
                .unwrap()
                .fractional_scales
                .push((*surface, scale));
        }
    }
}
delegate_noop!(TestClient: ignore wl_shm::WlShm);
delegate_noop!(TestClient: ignore wl_shm_pool::WlShmPool);
delegate_noop!(TestClient: ignore wl_buffer::WlBuffer);

struct Harness {
    display: Display<LingxiState>,
    state: LingxiState,
    requests: mpsc::Sender<Request>,
    replies: mpsc::Receiver<u32>,
    client: Option<std::thread::JoinHandle<()>>,
    globals: Vec<String>,
    events: Arc<std::sync::Mutex<ProtocolEvents>>,
    listener: Option<std::os::unix::net::UnixListener>,
    global_names: HashMap<String, u32>,
}
impl Harness {
    fn new() -> Self {
        Self::with_config(LingxiConfig::default())
    }
    /// Simulate the backend presenting every current lock protection generation.
    fn confirm_lock_outputs(&mut self) {
        for id in self.state.outputs.active_ids() {
            let output = self.state.outputs.output(id).unwrap().clone();
            self.state
                .confirm_lock_frame(self.state.lock_frame(&output).unwrap());
        }
        assert!(self.state.lock_outputs.confirmed());
    }
    fn with_config(mut config: LingxiConfig) -> Self {
        let display = Display::new().unwrap();
        let event_loop: smithay::reexports::calloop::EventLoop<()> =
            smithay::reexports::calloop::EventLoop::try_new().unwrap();
        config.animations.enabled = false;
        config.no_autostart = true;
        let mut state = LingxiState::new(&display, event_loop.get_signal(), config);
        let output = smithay::output::Output::new(
            "test".into(),
            smithay::output::PhysicalProperties {
                size: (0, 0).into(),
                subpixel: smithay::output::Subpixel::Unknown,
                make: "test".into(),
                model: "test".into(),
            },
        );
        let mode = smithay::output::Mode {
            size: (1280, 720).into(),
            refresh: 60000,
        };
        output.change_current_state(
            Some(mode),
            Some(smithay::utils::Transform::Normal),
            Some(smithay::output::Scale::Integer(1)),
            Some((0, 0).into()),
        );
        output.set_preferred(mode);
        state.reconcile_outputs(vec![("test".into(), output.clone())]);
        let (server, client) = UnixStream::pair().unwrap();
        crate::backend::runtime::accept_client(&state, &display, server);
        let (sender, receiver) = mpsc::channel();
        let (reply, replies) = mpsc::channel();
        let (global_sender, global_receiver) = mpsc::channel();
        let events = Arc::new(std::sync::Mutex::new(ProtocolEvents::default()));
        let client_events = events.clone();
        let worker = std::thread::spawn(move || {
            let connection = Connection::from_socket(client).unwrap();
            let (globals, mut queue) = registry_queue_init::<TestClient>(&connection).unwrap();
            let mut client = TestClient {
                events: client_events,
                ..TestClient::default()
            };
            client.globals = globals
                .contents()
                .with_list(|list| list.iter().map(|g| g.interface.clone()).collect());
            let global_names = globals.contents().with_list(|list| {
                list.iter()
                    .map(|g| (g.interface.clone(), g.name))
                    .collect::<HashMap<_, _>>()
            });
            global_sender
                .send((client.globals.clone(), global_names))
                .unwrap();
            let qh = queue.handle();
            let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=6, ()).unwrap();
            let subcompositor: wl_subcompositor::WlSubcompositor =
                globals.bind(&qh, 1..=1, ()).unwrap();
            let mut subsurfaces: Vec<(
                wl_surface::WlSurface,
                wl_subsurface::WlSubsurface,
                wl_buffer::WlBuffer,
            )> = Vec::new();
            let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=9, ()).unwrap();
            let data_manager: wl_data_device_manager::WlDataDeviceManager =
                globals.bind(&qh, 1..=3, ()).unwrap();
            let _data_device = data_manager.get_data_device(&seat, &qh, ());
            let mut clipboard_sources = Vec::new();
            let mut ext_data_control = None;
            let mut wlr_data_control = None;
            let mut ext_sources = Vec::new();
            let mut wlr_sources = Vec::new();
            let _keyboard = seat.get_keyboard(&qh, ());
            let pointer = seat.get_pointer(&qh, ());
            let cursor_manager: wp_cursor_shape_manager_v1::WpCursorShapeManagerV1 =
                globals.bind(&qh, 1..=1, ()).unwrap();
            let cursor_device = cursor_manager.get_pointer(&pointer, &qh, ());
            let mut cursor_surface: Option<(wl_surface::WlSurface, wl_buffer::WlBuffer)> = None;
            let text_manager: zwp_text_input_manager_v3::ZwpTextInputManagerV3 =
                globals.bind(&qh, 1..=1, ()).unwrap();
            let text_input = text_manager.get_text_input(&seat, &qh, ());
            client.text_input = Some(text_input.clone());
            let mut virtual_keyboard: Option<zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1> = None;
            let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).unwrap();
            let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=6, ()).unwrap();
            let activation: xdg_activation_v1::XdgActivationV1 =
                globals.bind(&qh, 1..=1, ()).unwrap();
            let layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 =
                globals.bind(&qh, 1..=4, ()).unwrap();
            let mut layers = HashMap::<u32, ClientLayer>::new();
            let mut windows = HashMap::<u32, ClientWindow>::new();
            let fractional_manager: wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1 =
                globals.bind(&qh, 1..=1, ()).unwrap();
            let mut fractional_objects = Vec::new();
            let exporter: zxdg_exporter_v2::ZxdgExporterV2 = globals.bind(&qh, 1..=1, ()).unwrap();
            let mut exports = HashMap::<u32, zxdg_exported_v2::ZxdgExportedV2>::new();
            let mut popups = HashMap::<u32, ClientPopup>::new();
            let make_positioner = |x: i32, y: i32| {
                let positioner = wm.create_positioner(&qh, ());
                positioner.set_size(48, 32);
                positioner.set_anchor_rect(x, y, 1, 1);
                positioner.set_anchor(xdg_positioner::Anchor::BottomRight);
                positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
                positioner.set_constraint_adjustment(xdg_positioner::ConstraintAdjustment::all());
                positioner.set_reactive();
                positioner
            };
            reply.send(0).unwrap();
            while let Ok(request) = receiver.recv() {
                let id = match request {
                    Request::CopyClipboard(payload) => {
                        let source = data_manager.create_data_source(&qh, payload.clone());
                        for mime in payload.formats.keys() {
                            source.offer(mime.clone());
                        }
                        _data_device.set_selection(
                            Some(&source),
                            client.events.lock().unwrap().input_serial,
                        );
                        clipboard_sources.push(source);
                        0
                    }
                    Request::ClearClipboard => {
                        _data_device.set_selection(None, 0);
                        0
                    }
                    Request::DropClipboardSources => {
                        for source in clipboard_sources.drain(..) {
                            source.destroy();
                        }
                        0
                    }
                    Request::BindDataControl(ext) => {
                        if ext {
                            let manager: clipboard::ext_data_control_manager_v1::ExtDataControlManagerV1 = globals.bind(&qh, 1..=1, ()).unwrap();
                            ext_data_control = Some(manager.get_data_device(&seat, &qh, ()));
                        } else {
                            let manager: clipboard::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 = globals.bind(&qh, 1..=2, ()).unwrap();
                            wlr_data_control = Some(manager.get_data_device(&seat, &qh, ()));
                        }
                        0
                    }
                    Request::ReadDataControl(ext, mime) => {
                        use std::{io::Read, os::fd::AsFd};
                        queue.roundtrip(&mut client).unwrap();
                        let (mut input, output) = UnixStream::pair().unwrap();
                        input
                            .set_read_timeout(Some(Duration::from_secs(5)))
                            .unwrap();
                        if ext {
                            client
                                .ext_clipboard_offer
                                .as_ref()
                                .unwrap()
                                .receive(mime, output.as_fd());
                        } else {
                            client
                                .wlr_clipboard_offer
                                .as_ref()
                                .unwrap()
                                .receive(mime, output.as_fd());
                        }
                        drop(output);
                        queue.roundtrip(&mut client).unwrap();
                        let mut bytes = Vec::new();
                        input.read_to_end(&mut bytes).unwrap();
                        client.events.lock().unwrap().clipboard_copies.push(bytes);
                        0
                    }
                    Request::CopyDataControl(ext, payload) => {
                        if ext {
                            let manager: clipboard::ext_data_control_manager_v1::ExtDataControlManagerV1 = globals.bind(&qh, 1..=1, ()).unwrap();
                            let source = manager.create_data_source(&qh, payload.clone());
                            for mime in payload.formats.keys() {
                                source.offer(mime.clone());
                            }
                            ext_data_control
                                .as_ref()
                                .unwrap()
                                .set_selection(Some(&source));
                            ext_sources.push(source);
                        } else {
                            let manager: clipboard::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 = globals.bind(&qh, 1..=2, ()).unwrap();
                            let source = manager.create_data_source(&qh, payload.clone());
                            for mime in payload.formats.keys() {
                                source.offer(mime.clone());
                            }
                            wlr_data_control
                                .as_ref()
                                .unwrap()
                                .set_selection(Some(&source));
                            wlr_sources.push(source);
                        }
                        0
                    }
                    Request::ClearDataControl(ext) => {
                        if ext {
                            ext_data_control.as_ref().unwrap().set_selection(None);
                        } else {
                            wlr_data_control.as_ref().unwrap().set_selection(None);
                        }
                        0
                    }
                    request @ (Request::ReadClipboard | Request::ReadClipboardAs(_)) => {
                        use std::io::Read;
                        use std::os::fd::AsFd;
                        let mime = match request {
                            Request::ReadClipboardAs(mime) => mime,
                            _ => "image/png".into(),
                        };
                        queue.roundtrip(&mut client).unwrap();
                        let offer = client
                            .clipboard_offer
                            .as_ref()
                            .expect("focused client must receive a clipboard offer");
                        let (mut input, output) = UnixStream::pair().unwrap();
                        input
                            .set_read_timeout(Some(Duration::from_secs(5)))
                            .unwrap();
                        offer.receive(mime, output.as_fd());
                        drop(output);
                        queue.roundtrip(&mut client).unwrap();
                        let mut png = Vec::new();
                        input.read_to_end(&mut png).unwrap();
                        client.events.lock().unwrap().clipboard_copies.push(png);
                        0
                    }
                    Request::FractionalScale(id) => {
                        let surface = windows
                            .get(&id)
                            .map(|w| &w.surface)
                            .or_else(|| popups.get(&id).map(|p| &p.surface))
                            .or_else(|| {
                                subsurfaces
                                    .iter()
                                    .find(|(surface, _, _)| surface.id().protocol_id() == id)
                                    .map(|(surface, _, _)| surface)
                            })
                            .or_else(|| {
                                cursor_surface
                                    .as_ref()
                                    .filter(|(surface, _)| surface.id().protocol_id() == id)
                                    .map(|(surface, _)| surface)
                            })
                            .unwrap();
                        fractional_objects
                            .push(fractional_manager.get_fractional_scale(surface, &qh, id));
                        id
                    }
                    Request::Create(mapped) => {
                        let surface = compositor.create_surface(&qh, ());
                        let xdg = wm.get_xdg_surface(&surface, &qh, ());
                        let top = xdg.get_toplevel(&qh, ());
                        surface.commit();
                        queue.roundtrip(&mut client).unwrap();
                        let buffer = shm_buffer(&shm, &qh, (64, 64));
                        if mapped {
                            surface.attach(Some(&buffer), 0, 0);
                            surface.damage(0, 0, 64, 64);
                            surface.commit();
                        }
                        let id = surface.id().protocol_id();
                        windows.insert(
                            id,
                            ClientWindow {
                                surface,
                                xdg,
                                top,
                                buffer,
                            },
                        );
                        id
                    }
                    Request::CreateLayer(exclusive, keyboard) => {
                        let surface = compositor.create_surface(&qh, ());
                        let layer = layer_shell.get_layer_surface(
                            &surface,
                            None,
                            zwlr_layer_shell_v1::Layer::Top,
                            "lingxi-test".into(),
                            &qh,
                            (),
                        );
                        layer.set_size(0, 40);
                        layer.set_anchor(
                            zwlr_layer_surface_v1::Anchor::Top
                                | zwlr_layer_surface_v1::Anchor::Left
                                | zwlr_layer_surface_v1::Anchor::Right,
                        );
                        layer.set_exclusive_zone(exclusive);
                        layer.set_keyboard_interactivity(if keyboard {
                            zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive
                        } else {
                            zwlr_layer_surface_v1::KeyboardInteractivity::None
                        });
                        surface.commit();
                        queue.roundtrip(&mut client).unwrap();
                        let buffer = shm_buffer(&shm, &qh, (64, 40));
                        surface.attach(Some(&buffer), 0, 0);
                        surface.damage(0, 0, 64, 40);
                        surface.commit();
                        let id = surface.id().protocol_id();
                        layers.insert(
                            id,
                            ClientLayer {
                                surface,
                                layer,
                                buffer,
                            },
                        );
                        id
                    }
                    Request::DestroyLayer(id) => {
                        let layer = layers.remove(&id).unwrap();
                        layer.layer.destroy();
                        layer.surface.destroy();
                        layer.buffer.destroy();
                        id
                    }
                    Request::Map(id) => {
                        let w = &windows[&id];
                        w.surface.attach(Some(&w.buffer), 0, 0);
                        w.surface.damage(0, 0, 64, 64);
                        w.surface.commit();
                        id
                    }
                    Request::Paint(id, color) => {
                        let w = windows.get_mut(&id).unwrap();
                        let buffer = shm_buffer_color(&shm, &qh, (64, 64), color);
                        w.surface.attach(Some(&buffer), 0, 0);
                        w.surface.damage(0, 0, 64, 64);
                        w.surface.commit();
                        w.buffer.destroy();
                        w.buffer = buffer;
                        id
                    }
                    Request::Fullscreen(id, output) => {
                        let output = output.map(|name| {
                            globals
                                .registry()
                                .bind::<wl_output::WlOutput, _, _>(name, 3, &qh, ())
                        });
                        windows[&id].top.set_fullscreen(output.as_ref());
                        id
                    }
                    Request::Subsurface(parent) => {
                        let surface = compositor.create_surface(&qh, ());
                        let subsurface = subcompositor.get_subsurface(
                            &surface,
                            &windows[&parent].surface,
                            &qh,
                            (),
                        );
                        subsurface.set_position(8, 8);
                        subsurface.set_desync();
                        let buffer = shm_buffer(&shm, &qh, (32, 32));
                        surface.attach(Some(&buffer), 0, 0);
                        surface.damage(0, 0, 32, 32);
                        surface.commit();
                        windows[&parent].surface.commit();
                        let id = surface.id().protocol_id();
                        subsurfaces.push((surface, subsurface, buffer));
                        id
                    }
                    Request::Parent(id, parent) => {
                        windows[&id]
                            .top
                            .set_parent(parent.map(|p| &windows[&p].top));
                        windows[&id].surface.commit();
                        id
                    }
                    Request::Export(id) => {
                        exports
                            .insert(id, exporter.export_toplevel(&windows[&id].surface, &qh, ()));
                        id
                    }
                    Request::RevokeExport(id) => {
                        exports.remove(&id).unwrap().destroy();
                        id
                    }
                    Request::Maximize(id, enabled) => {
                        if enabled {
                            windows[&id].top.set_maximized();
                        } else {
                            windows[&id].top.unset_maximized();
                        }
                        id
                    }
                    Request::NativeGesture(id, edges, serial) => {
                        let serial =
                            serial.unwrap_or_else(|| client.events.lock().unwrap().input_serial);
                        if let Some(edges) = edges {
                            windows[&id].top.resize(&seat, serial, edges);
                        } else {
                            windows[&id].top._move(&seat, serial);
                        }
                        id
                    }
                    Request::ActivationToken(source, serial) => {
                        let token = activation.get_activation_token(&qh, ());
                        if let Some(source) = source {
                            token.set_surface(&windows[&source].surface);
                        }
                        if let Some(serial) = serial {
                            token.set_serial(serial, &seat);
                        }
                        token.commit();
                        queue.roundtrip(&mut client).unwrap();
                        token.destroy();
                        0
                    }
                    Request::Activate(id) => {
                        activation.activate(
                            client.activation_token.clone().unwrap(),
                            &windows[&id].surface,
                        );
                        id
                    }
                    Request::ActivateExternal(id, token) => {
                        activation.activate(token, &windows[&id].surface);
                        id
                    }
                    Request::Unmap(id) => {
                        let w = &windows[&id];
                        w.surface.attach(None, 0, 0);
                        w.surface.commit();
                        id
                    }
                    Request::Destroy(id) => {
                        let w = windows.remove(&id).unwrap();
                        w.top.destroy();
                        w.xdg.destroy();
                        w.surface.destroy();
                        w.buffer.destroy();
                        id
                    }
                    Request::Limits(id, minw, minh, maxw, maxh) => {
                        let w = &windows[&id];
                        w.top.set_min_size(minw, minh);
                        w.top.set_max_size(maxw, maxh);
                        w.surface.commit();
                        id
                    }
                    Request::Geometry(id, x, y, width, height) => {
                        if let Some(w) = windows.get(&id) {
                            w.xdg.set_window_geometry(x, y, width, height);
                            w.surface.commit();
                        } else {
                            let popup = &popups[&id];
                            popup.xdg.set_window_geometry(x, y, width, height);
                            popup.surface.commit();
                        }
                        id
                    }
                    Request::WantText(enabled) => {
                        client.want_text = enabled;
                        0
                    }
                    Request::Text(enabled) => {
                        client.want_text = enabled;
                        if enabled {
                            text_input.enable();
                            text_input.set_cursor_rectangle(10, 20, 2, 18);
                        } else {
                            text_input.disable();
                        }
                        text_input.commit();
                        0
                    }
                    Request::TextCursor(x, y, w, h) => {
                        text_input.set_cursor_rectangle(x, y, w, h);
                        text_input.commit();
                        0
                    }
                    Request::VirtualKeys(keys) => {
                        use std::os::fd::AsFd;
                        if virtual_keyboard.is_none() {
                            let manager:zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1=globals.bind(&qh,1..=1,()).unwrap();
                            let vk = manager.create_virtual_keyboard(&seat, &qh, ());
                            let (file, size) =
                                client.keymap.as_ref().expect("keyboard must have a keymap");
                            vk.keymap(wl_keyboard::KeymapFormat::XkbV1 as u32, file.as_fd(), *size);
                            virtual_keyboard = Some(vk);
                        }
                        for (key, state) in keys {
                            virtual_keyboard.as_ref().unwrap().key(1000, key, state);
                        }
                        0
                    }
                    Request::FrameOnly(id) => {
                        windows[&id].surface.frame(&qh, id);
                        windows[&id].surface.commit();
                        id
                    }
                    Request::NamedCursor(shape, serial) => {
                        cursor_device.set_shape(
                            serial.unwrap_or(client.events.lock().unwrap().pointer_enter_serial),
                            shape,
                        );
                        0
                    }
                    Request::CursorSurface(hx, hy, scale) => {
                        let surface = compositor.create_surface(&qh, ());
                        let buffer = shm_buffer(&shm, &qh, (64, 64));
                        surface.set_buffer_scale(scale);
                        pointer.set_cursor(
                            client.events.lock().unwrap().pointer_enter_serial,
                            Some(&surface),
                            hx,
                            hy,
                        );
                        surface.attach(Some(&buffer), 0, 0);
                        surface.damage(0, 0, 64, 64);
                        let id = surface.id().protocol_id();
                        surface.frame(&qh, id);
                        surface.commit();
                        cursor_surface = Some((surface, buffer));
                        id
                    }
                    Request::CursorHotspot(hx, hy) => {
                        if let Some((surface, _)) = &cursor_surface {
                            pointer.set_cursor(
                                client.events.lock().unwrap().pointer_enter_serial,
                                Some(surface),
                                hx,
                                hy,
                            );
                        }
                        0
                    }
                    Request::HideCursor => {
                        pointer.set_cursor(
                            client.events.lock().unwrap().pointer_enter_serial,
                            None,
                            0,
                            0,
                        );
                        0
                    }
                    Request::DestroyCursor => {
                        if let Some((surface, buffer)) = cursor_surface.take() {
                            surface.destroy();
                            buffer.destroy();
                        }
                        0
                    }
                    Request::Popup(parent, x, y, serial) => {
                        let surface = compositor.create_surface(&qh, ());
                        let xdg = wm.get_xdg_surface(&surface, &qh, ());
                        let positioner = make_positioner(x, y);
                        let parent_xdg = windows
                            .get(&parent)
                            .map(|window| &window.xdg)
                            .or_else(|| popups.get(&parent).map(|popup| &popup.xdg));
                        let popup = xdg.get_popup(parent_xdg, &positioner, &qh, ());
                        if let Some(layer) = layers.get(&parent) {
                            layer.layer.get_popup(&popup);
                        }
                        positioner.destroy();
                        if let Some(serial) = serial {
                            popup.grab(&seat, serial);
                        }
                        surface.commit();
                        queue.roundtrip(&mut client).unwrap();
                        let buffer = shm_buffer(&shm, &qh, (48, 32));
                        surface.attach(Some(&buffer), 0, 0);
                        surface.damage(0, 0, 48, 32);
                        surface.commit();
                        let id = surface.id().protocol_id();
                        popups.insert(
                            id,
                            ClientPopup {
                                surface,
                                xdg,
                                popup,
                                buffer,
                            },
                        );
                        id
                    }
                    Request::RepositionPopup(id, x, y, token) => {
                        let positioner = make_positioner(x, y);
                        popups[&id].popup.reposition(&positioner, token);
                        positioner.destroy();
                        queue.roundtrip(&mut client).unwrap();
                        popups[&id].surface.commit();
                        id
                    }
                    Request::CommitPopup(id) => {
                        popups[&id].surface.commit();
                        id
                    }
                    Request::DestroyPopup(id) => {
                        let popup = popups.remove(&id).unwrap();
                        popup.popup.destroy();
                        popup.xdg.destroy();
                        popup.surface.destroy();
                        popup.buffer.destroy();
                        id
                    }
                    Request::BindOutput(name) => {
                        let _: wl_output::WlOutput = globals.registry().bind(name, 4, &qh, ());
                        name
                    }
                    Request::Sync => 0,
                    Request::Stop => {
                        drop(ext_data_control);
                        drop(wlr_data_control);
                        break;
                    }
                };
                // Include configure acknowledgements in the synchronization point.
                queue.roundtrip(&mut client).unwrap();
                queue.roundtrip(&mut client).unwrap();
                reply.send(id).unwrap();
            }
        });
        let mut harness = Self {
            display,
            state,
            requests: sender,
            replies,
            client: Some(worker),
            globals: Vec::new(),
            events,
            listener: None,
            global_names: HashMap::new(),
        };
        harness.wait();
        let (globals, names) = global_receiver.recv().unwrap();
        harness.globals = globals;
        harness.global_names = names;
        harness
    }
    fn layout(&self, workspace: usize) -> &crate::layout::LayoutTree<WindowId> {
        &self.state.workspaces[workspace]
            .layout(self.state.current_output_id())
            .unwrap()
            .layout
    }
    fn floating(&self, workspace: usize) -> &super::workspace::FloatingManager {
        &self.state.workspaces[workspace]
            .layout(self.state.current_output_id())
            .unwrap()
            .floating
    }
    fn pump(&mut self) {
        if let Some(listener) = &self.listener {
            while let Ok((stream, _)) = listener.accept() {
                crate::backend::runtime::accept_client(&self.state, &self.display, stream);
            }
        }
        self.display.dispatch_clients(&mut self.state).unwrap();
        self.state.pre_render_tick();
        self.display.flush_clients().unwrap();
        self.state.validate_model().unwrap();
    }
    fn wait(&mut self) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.pump();
            match self.replies.try_recv() {
                Ok(id) => return id,
                Err(mpsc::TryRecvError::Empty) => {
                    assert!(Instant::now() < deadline, "Wayland client timeout");
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("Wayland client failed: {e}"),
            }
        }
    }
    fn request(&mut self, request: Request) -> u32 {
        self.requests.send(request).unwrap();
        self.wait()
    }
    fn window(&self, id: u32) -> Window {
        self.state
            .by_surface
            .iter()
            .find(|(s, _)| s.id().protocol_id() == id)
            .unwrap()
            .1
            .window
            .clone()
    }
    fn focus_id(&self) -> Option<u32> {
        self.state
            .seat
            .get_keyboard()
            .unwrap()
            .current_focus()
            .map(|s| s.id().protocol_id())
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Stop);
        // Dropping the display also unblocks a client if a failed assertion left
        // it waiting for a roundtrip. Successful tests finish at reply boundaries.
        if let Some(worker) = self.client.take() {
            if !std::thread::panicking() {
                let _ = worker.join();
            }
        }
    }
}

#[test]
fn delayed_map_keeps_original_workspace_and_background_destroy_removes_leaf() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(false));
    assert_eq!(h.layout(0).len(), 0);
    h.state.switch_workspace(1);
    h.request(Request::Map(id));
    assert_eq!(h.layout(0).len(), 1);
    assert_eq!(h.layout(1).len(), 0);
    assert!(h.state.visible_windows().is_empty());
    assert_eq!(h.focus_id(), None);
    h.request(Request::Destroy(id));
    assert_eq!(h.layout(0).len(), 0);
    h.state.switch_workspace(0);
    assert!(h.state.visible_windows().is_empty());
}

#[test]
fn null_buffer_unmaps_and_remap_has_one_layout_leaf() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    assert_eq!(h.layout(0).len(), 1);
    h.request(Request::Unmap(id));
    assert_eq!(h.layout(0).len(), 0);
    assert_eq!(h.focus_id(), None);
    assert!(h.state.space.elements().next().is_none());
    // XDG remapping starts with a new unbuffered configure handshake.
    h.request(Request::Sync);
    h.request(Request::Map(id));
    assert_eq!(h.layout(0).len(), 1);
    assert_eq!(h.state.visible_windows().len(), 1);
}

#[test]
fn empty_workspace_and_move_clear_hidden_keyboard_focus() {
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    h.state.switch_workspace(1);
    assert_eq!(h.focus_id(), None);
    h.state.switch_workspace(0);
    assert_eq!(h.focus_id(), Some(first));
    h.state.move_to_workspace(2);
    assert_eq!(h.focus_id(), None);
    assert!(h.state.visible_windows().is_empty());
    h.state.switch_workspace(2);
    assert_eq!(h.focus_id(), Some(first));
}

#[test]
fn native_activation_tracks_focus_and_lock_state() {
    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    let second = h.request(Request::Create(true));
    h.request(Request::Map(first));
    h.request(Request::Map(second));
    assert!(
        !h.window(first)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Activated)
    );
    assert!(
        h.window(second)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Activated)
    );
    h.state.begin_internal_lock();
    h.request(Request::Sync);
    h.request(Request::Map(second));
    assert!(
        !h.window(second)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Activated)
    );
    assert_eq!(h.focus_id(), None);
}

#[test]
fn mapping_out_of_creation_order_keeps_stable_layout_keys() {
    let mut h = Harness::new();
    let first = h.request(Request::Create(false));
    let second = h.request(Request::Create(true));
    h.request(Request::Map(first));
    let keys = h.layout(0).keys();
    assert_eq!(
        keys,
        [
            h.state.window_id(&h.window(second)).unwrap(),
            h.state.window_id(&h.window(first)).unwrap()
        ]
    );
    h.request(Request::Destroy(first));
    assert_eq!(
        h.layout(0).keys(),
        [h.state.window_id(&h.window(second)).unwrap()]
    );
    assert!(h.state.validate_model().is_ok());
}

#[test]
fn window_identity_survives_unmap_and_is_not_reused_after_destroy() {
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    let id = h.state.window_id(&h.window(first)).unwrap();
    h.request(Request::Unmap(first));
    h.request(Request::Map(first));
    assert_eq!(h.state.window_id(&h.window(first)), Some(id));
    h.request(Request::Destroy(first));
    let second = h.request(Request::Create(true));
    assert_ne!(h.state.window_id(&h.window(second)), Some(id));
}

#[test]
fn moving_floating_window_transfers_metadata_and_background_close_cleans_owner() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    h.state.toggle_floating();
    let geo = h.state.floating_geo(&window).unwrap();
    h.state.move_to_workspace(2);
    assert!(!h.floating(0).contains(&window));
    assert!(h.floating(2).contains(&window));
    assert_eq!(h.state.floating_geo(&window), Some(geo));
    assert_eq!(h.state.workspace_of(&window), Some(2));
    h.request(Request::Destroy(id));
    assert!(h.floating(2).windows().next().is_none());
    assert!(h.state.validate_model().is_ok());
}

#[test]
fn repeated_workspace_lifecycles_preserve_model_invariants() {
    let mut h = Harness::new();
    for round in 0..30 {
        h.state.switch_workspace(round % 5);
        let id = h.request(Request::Create(true));
        h.state.toggle_floating();
        h.state.move_to_workspace((round + 1) % 5);
        h.state.switch_workspace((round + 1) % 5);
        h.state.toggle_floating();
        h.request(Request::Unmap(id));
        h.request(Request::Map(id));
        h.state.switch_workspace((round + 2) % 5);
        h.request(Request::Destroy(id));
        assert!(h.state.validate_model().is_ok());
    }
    assert!(h.state.by_surface.is_empty());
    assert!(h.state.workspaces.iter().all(|ws| {
        ws.layouts.values().all(|layout| layout.layout.is_empty()) && ws.windows.is_empty()
    }));
}

#[test]
fn direct_floating_move_cancels_reflow_and_one_pixel_retarget_is_applied() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    let original = h.state.animations.get_target(&window).unwrap();
    h.state.animations.retarget(&[(
        window.clone(),
        super::window::AnimatedRect {
            x: original.x + 1.0,
            ..original
        },
    )]);
    h.state.pre_render_tick();
    assert_eq!(
        h.state.space.element_location(&window).unwrap().x,
        original.x as i32 + 1
    );
    h.state.animations.duration = Duration::from_secs(1);
    h.state.toggle_floating();
    h.state.move_floating_focused(50.0, 0.0);
    let geo = h.state.floating_geo(&window).unwrap();
    h.state.pre_render_tick();
    assert_eq!(
        h.state.space.element_location(&window).unwrap().x,
        geo.x as i32
    );
    assert!(!h.state.animations.has_active_animations());
}

#[test]
fn floating_visibility_raise_and_retile_use_consistent_geometry() {
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    h.state.toggle_floating();
    let second = h.request(Request::Create(true));
    h.state.toggle_floating();
    let first_window = h.window(first);
    h.state.raise_window(&first_window);
    assert_eq!(h.state.visible_windows()[0], first_window);
    h.state.switch_workspace(1);
    assert!(h.state.visible_windows().is_empty());
    h.state.switch_workspace(0);
    h.state.set_keyboard_focus_with_selection(
        first_window.toplevel().map(|t| t.wl_surface().clone()),
        smithay::utils::SERIAL_COUNTER.next_serial(),
    );
    h.state.start_drag(&first_window);
    h.state.pointer_location = (500.0, 400.0).into();
    h.state.update_drag();
    h.state.end_drag();
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let target = h.state.animations.get_target(&first_window).unwrap();
    assert_eq!(
        h.state.space.element_location(&first_window).unwrap(),
        target.to_point()
    );
    assert!(h.state.is_floating(&h.window(second)));
}

#[test]
fn native_lock_refuses_new_client_focus_and_untrusted_globals() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.state.begin_internal_lock();
    assert_eq!(h.focus_id(), None);
    assert!(h.state.visible_windows().is_empty());
    h.request(Request::Create(true));
    assert_eq!(h.focus_id(), None);
    assert!(h.state.locked);
    h.state.switch_workspace(1);
    assert_eq!(h.state.active_workspace, 0);
    for interface in [
        "ext_session_lock_manager_v1",
        "zwp_virtual_keyboard_manager_v1",
        "zwp_input_method_manager_v2",
        "zwp_linux_dmabuf_v1",
    ] {
        assert!(
            !h.globals.iter().any(|g| g == interface),
            "incomplete privileged interface: {interface}"
        );
    }
}

#[test]
fn failed_authentication_keeps_lock_and_success_restores_focus() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.begin_internal_lock();
    h.confirm_lock_outputs();
    h.state.poll_authentication();
    assert!(h.state.locked);
    h.state
        .test_native_authentication(Err("test failure".into()));
    assert!(h.state.locked);
    assert!(h.state.native_lock.error.is_some());
    h.state.test_native_authentication(Ok(()));
    assert!(!h.state.locked);
    assert_eq!(h.focus_id(), Some(id));
}

#[test]
fn fullscreen_ack_does_not_shift_other_tiled_slots() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let second = h.request(Request::Create(true));
    let window = h.window(second);
    let original = h.state.animations.get_target(&window).unwrap();
    h.state.toggle_fullscreen();
    assert!(h.state.visible_fullscreen().is_none());
    let pending = h.state.animations.get_target(&window).unwrap();
    assert_eq!(original.width, pending.width);
    assert_eq!(original.height, pending.height);
    h.request(Request::Sync);
    // A configure acknowledgement is only applied to current_state on commit.
    h.request(Request::Map(second));
    assert_eq!(h.state.visible_fullscreen(), Some(&window));
    let third = h.request(Request::Create(true));
    let area = h.state.usable_area();
    let expected = h.layout(0).arrange(area);
    let target = h.state.animations.get_target(&h.window(third)).unwrap();
    assert_eq!(target.x, expected[2].x);
    assert_eq!(target.y, expected[2].y);
    h.state.switch_workspace(1);
    assert!(h.state.visible_fullscreen().is_none());
}

#[test]
fn moving_fullscreen_clears_the_targets_previous_fullscreen_state() {
    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    h.state.toggle_fullscreen();
    h.request(Request::Sync);
    h.request(Request::Map(first));
    h.state.switch_workspace(1);
    let second = h.request(Request::Create(true));
    h.state.toggle_fullscreen();
    h.request(Request::Sync);
    h.request(Request::Map(second));
    h.state.switch_workspace(0);
    h.state.move_to_workspace(1);
    h.request(Request::Sync);
    h.request(Request::Map(second));
    assert!(
        !h.window(second)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Fullscreen)
    );
    assert_eq!(
        h.state.workspaces[1]
            .layout(h.state.current_output_id())
            .unwrap()
            .fullscreen,
        Some(h.window(first))
    );
    assert!(h.state.validate_model().is_ok());
}

#[test]
#[ignore = "requires a readable N100 render node; run explicitly without a desktop session"]
fn n100_offscreen_gpu_renders_clients_and_hides_them_when_locked() {
    use smithay::backend::{
        allocator::Fourcc,
        allocator::gbm::GbmDevice,
        egl::{EGLContext, EGLDisplay},
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
        },
    };
    use smithay::utils::{DeviceFd, Rectangle};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .unwrap();
    let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).unwrap();
    // SAFETY: EGL owns references to the live GBM device; all rendering stays on this thread.
    let display = unsafe { EGLDisplay::new(gbm) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    let mut renderer = unsafe { GlesRenderer::new(context) }.unwrap();
    let shaders = crate::renderer::shaders::LingxiShaders::compile(&mut renderer);
    assert!(shaders.is_some(), "N100 must compile Lingxi's shaders");
    let mut texture: GlesTexture = renderer
        .create_buffer(Fourcc::Argb8888, (1280, 720).into())
        .unwrap();
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let output = h.state.space.outputs().next().unwrap().clone();
    let mut tracker = OutputDamageTracker::from_output(&output);
    let mut pixels = Vec::new();
    let focused = h
        .state
        .focused_window()
        .and_then(|w| h.state.window_id(&w))
        .unwrap();
    use crate::input::controls::Mode;
    for phase in 0..6 {
        h.state.controls.mode = match phase {
            1 => Mode::Resize(focused),
            2 => Mode::Quit,
            3 => Mode::Help(0),
            _ => Mode::Normal,
        };
        if phase == 5 {
            h.state.begin_internal_lock();
        }
        let elements =
            crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &output, false);
        let mut framebuffer = renderer.bind(&mut texture).unwrap();
        let result = tracker
            .render_output(
                &mut renderer,
                &mut framebuffer,
                0,
                &elements,
                [0.1, 0.1, 0.1, 1.0],
            )
            .unwrap();
        result.sync.wait().unwrap();
        let mapping = renderer
            .copy_framebuffer(
                &framebuffer,
                Rectangle::from_size((1280, 720).into()),
                Fourcc::Argb8888,
            )
            .unwrap();
        drop(framebuffer);
        pixels.push(renderer.map_texture(&mapping).unwrap().to_vec());
        let unchanged =
            crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &output, false);
        let mut framebuffer = renderer.bind(&mut texture).unwrap();
        let result = tracker
            .render_output(
                &mut renderer,
                &mut framebuffer,
                1,
                &unchanged,
                [0.1, 0.1, 0.1, 1.0],
            )
            .unwrap();
        assert!(
            result.damage.is_none(),
            "unchanged scene must reuse decoration identities"
        );
    }
    let contains_client = |data: &[u8]| {
        data.chunks_exact(4)
            .any(|p| p == [0x20, 0x40, 0xe0, 0xff] || p == [0xe0, 0x40, 0x20, 0xff])
    };
    assert!(
        contains_client(&pixels[0]),
        "real client pixels absent from unlocked scene"
    );
    assert!(
        !contains_client(&pixels[5]),
        "client pixels leaked through lock scene"
    );
    for phase in [1, 2, 3] {
        assert!(
            pixels[phase]
                .chunks_exact(4)
                .filter(|p| p[0] > 215 && p[1] > 215 && p[2] > 215)
                .count()
                > 100,
            "mode {phase} must have readable HUD text"
        );
    }
    assert_eq!(
        pixels[0], pixels[4],
        "closing HUD must fully restore the scene"
    );
    if let Ok(directory) = std::env::var("LINGXI_TEST_ARTIFACT_DIR") {
        std::fs::create_dir_all(&directory).unwrap();
        for (phase, name) in [(1, "resize"), (2, "quit"), (3, "help")] {
            let mut ppm = b"P6\n1280 720\n255\n".to_vec();
            for pixel in pixels[phase].chunks_exact(4) {
                ppm.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
            std::fs::write(
                std::path::Path::new(&directory).join(format!("{name}.ppm")),
                ppm,
            )
            .unwrap();
        }
    }
}

#[test]
fn layer_reservations_resize_tiles_and_release_on_destroy() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    let initial = h.state.animations.get_target(&window).unwrap();
    let layer = h.request(Request::CreateLayer(40, false));
    assert_eq!(h.focus_id(), Some(id));
    let reserved = h.state.animations.get_target(&window).unwrap();
    assert_eq!(reserved.y, initial.y + 40.0);
    assert_eq!(reserved.height, initial.height - 40.0);
    h.request(Request::DestroyLayer(layer));
    assert_eq!(h.state.animations.get_target(&window).unwrap().y, initial.y);
    let overlay = h.request(Request::CreateLayer(-1, false));
    assert_eq!(h.state.animations.get_target(&window).unwrap().y, initial.y);
    h.request(Request::DestroyLayer(overlay));
}

#[test]
fn exclusive_layer_focus_respects_lock_and_restores_window_focus() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let layer = h.request(Request::CreateLayer(-1, true));
    assert_eq!(h.focus_id(), Some(layer));
    h.request(Request::DestroyLayer(layer));
    assert_eq!(h.focus_id(), Some(id));
    h.state.begin_internal_lock();
    let layer = h.request(Request::CreateLayer(-1, true));
    assert_eq!(h.focus_id(), None);
    h.request(Request::DestroyLayer(layer));
    assert!(h.state.locked);
}

fn tap(h: &mut Harness, code: u32) {
    key(h, code, true);
    key(h, code, false);
}
fn button(h: &mut Harness, code: u32, pressed: bool) {
    use smithay::backend::input::{ButtonState, InputEvent};
    h.state
        .handle_input::<super::test_input::TestBackend>(InputEvent::PointerButton {
            event: super::test_input::TestButton {
                button: code,
                state: if pressed {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                },
            },
        });
}
#[test]
fn spatial_focus_move_and_mru_match_display_geometry_and_focus_history() {
    let mut h = Harness::new();
    let left = h.request(Request::Create(true));
    let top = h.request(Request::Create(true));
    let bottom = h.request(Request::Create(true));
    key(&mut h, 125, true);
    tap(&mut h, 103); // Super+Up
    assert_eq!(h.focus_id(), Some(top));
    tap(&mut h, 105);
    assert_eq!(h.focus_id(), Some(left));
    tap(&mut h, 106);
    assert_eq!(h.focus_id(), Some(top));
    key(&mut h, 42, true);
    tap(&mut h, 108);
    key(&mut h, 42, false); // swap top downward
    assert_eq!(h.focus_id(), Some(top));
    let arrangement = h.layout(0).arrange_keyed(h.state.usable_area());
    assert_eq!(arrangement[2].0, h.state.window_id(&h.window(top)).unwrap());
    tap(&mut h, 103);
    assert_eq!(h.focus_id(), Some(bottom));
    key(&mut h, 125, false);
    // Freeze MRU while cycling so multiple Tab presses do not toggle just two.
    key(&mut h, 56, true);
    tap(&mut h, 15);
    assert_eq!(h.focus_id(), Some(top));
    tap(&mut h, 15);
    assert_eq!(h.focus_id(), Some(left));
    key(&mut h, 56, false);
    assert!(h.state.controls.switcher.is_none());
    key(&mut h, 56, true);
    tap(&mut h, 15);
    key(&mut h, 56, false);
    assert_eq!(h.focus_id(), Some(bottom));
}
#[test]
fn close_is_one_shot_and_shortcut_releases_do_not_leak_to_client() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.events.lock().unwrap().keys.clear();
    key(&mut h, 125, true);
    key(&mut h, 16, true);
    key(&mut h, 16, true); // duplicate close press
    h.state.pre_render_tick();
    key(&mut h, 16, false);
    key(&mut h, 125, false);
    h.request(Request::Sync);
    let e = h.events.lock().unwrap();
    assert_eq!(e.close.len(), 1);
    assert!(!e.keys.iter().any(|(k, _)| *k == 16));
    drop(e);
    // Ctrl+C and its release remain available to the application.
    key(&mut h, 29, true);
    tap(&mut h, 46);
    key(&mut h, 29, false);
    h.request(Request::Sync);
    let e = h.events.lock().unwrap();
    assert!(e.keys.contains(&(46, true)) && e.keys.contains(&(46, false)));
}
#[test]
fn repeat_resizes_until_release_and_modes_end_on_workspace_or_destroy() {
    use crate::input::controls::Mode;
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let id = h.request(Request::Create(true));
    key(&mut h, 125, true);
    tap(&mut h, 19);
    key(&mut h, 125, false); // resize
    let before = h.layout(0).arrange(h.state.usable_area());
    key(&mut h, 38, true);
    h.state.controls.repeat.as_mut().unwrap().next = Instant::now() - Duration::from_millis(1);
    h.state.pre_render_tick();
    key(&mut h, 38, false);
    let after = h.layout(0).arrange(h.state.usable_area());
    assert_eq!(after[1].width, before[1].width + 20.0);
    assert!(h.state.controls.repeat.is_none());
    h.state.switch_workspace(1);
    assert_eq!(h.state.controls.mode, Mode::Normal);
    h.state.switch_workspace(0);
    key(&mut h, 125, true);
    tap(&mut h, 19);
    key(&mut h, 125, false);
    h.request(Request::Destroy(id));
    assert_eq!(h.state.controls.mode, Mode::Normal);
}
#[test]
fn floating_mouse_resize_obeys_limits_cancels_and_preserves_plain_right_click() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.request(Request::Limits(id, 240, 180, 600, 400));
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let w = h.window(id);
    let original = h.state.floating_geo(&w).unwrap();
    // Buffer is 64px in this protocol probe; start inside its top-left corner.
    h.state.pointer_location = (original.x + 10.0, original.y + 10.0).into();
    key(&mut h, 125, true);
    button(&mut h, 0x111, true);
    assert!(h.state.controls.gesture.is_some());
    h.state.pointer_location = (original.x + 1000.0, original.y + 1000.0).into();
    h.state.update_pointer_gesture();
    let small = h.state.floating_geo(&w).unwrap();
    assert_eq!((small.width, small.height), (240.0, 180.0));
    tap(&mut h, 1); // Escape rolls back
    assert_eq!(h.state.floating_geo(&w).unwrap(), original);
    button(&mut h, 0x111, false);
    key(&mut h, 125, false);
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().buttons.is_empty());
    // Ordinary right click still reaches native client, including release.
    h.state.pointer_location = (original.x + 10.0, original.y + 10.0).into();
    let pointer = h.state.seat.get_pointer().unwrap();
    pointer.motion(
        &mut h.state,
        Some((
            w.toplevel().unwrap().wl_surface().clone(),
            (original.x, original.y).into(),
        )),
        &smithay::input::pointer::MotionEvent {
            location: (original.x + 10.0, original.y + 10.0).into(),
            serial: smithay::utils::SERIAL_COUNTER.next_serial(),
            time: 1000,
        },
    );
    pointer.frame(&mut h.state);
    button(&mut h, 0x111, true);
    button(&mut h, 0x111, false);
    h.request(Request::Sync);
    assert_eq!(
        h.events.lock().unwrap().buttons,
        vec![(0x111, true), (0x111, false)]
    );
}
#[test]
fn unbound_pointer_and_move_keys_do_not_have_hardcoded_fallbacks() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let c = LingxiConfig::parse("[[binds]]\nkeys='Super+Shift+Right'\naction='unbind'\n[[binds]]\nkeys='Super+MouseLeft'\naction='unbind'").unwrap();
    h.state.keybinds = Arc::new(c.parsed_binds());
    let w = h.window(id);
    let before = h.state.floating_geo(&w).unwrap();
    key(&mut h, 125, true);
    key(&mut h, 42, true);
    tap(&mut h, 106);
    key(&mut h, 42, false);
    assert_eq!(h.state.floating_geo(&w).unwrap(), before);
    h.state.pointer_location = (before.x + 10.0, before.y + 10.0).into();
    button(&mut h, 0x110, true);
    assert!(h.state.controls.gesture.is_none() && h.state.drag_window.is_none());
}

#[test]
fn help_and_quit_cancel_active_drag_and_default_native_lock_protects() {
    use crate::input::{Action, controls::Mode};
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let w = h.window(id);
    let geo = h.state.floating_geo(&w).unwrap();
    h.state.pointer_location = (geo.x + 10.0, geo.y + 10.0).into();
    key(&mut h, 125, true);
    button(&mut h, 0x110, true);
    assert!(h.state.controls.gesture.is_some());
    tap(&mut h, 59); // Super+F1
    assert!(matches!(h.state.controls.mode, Mode::Help(_)));
    assert!(h.state.controls.gesture.is_none() && h.state.drag_window.is_none());
    button(&mut h, 0x110, false);
    tap(&mut h, 1);
    key(&mut h, 56, true);
    tap(&mut h, 38); // Super+Alt+L starts the native protection scope.
    key(&mut h, 56, false);
    key(&mut h, 125, false);
    assert!(h.state.native_lock_active());
    assert!(!h.state.lock_outputs.confirmed());
    assert!(h.state.native_lock.auth.is_none());
    h.state.execute_action(Action::Quit);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    assert_eq!(h.state.controls.mode, Mode::Normal);
    assert!(!h.state.shutdown_requested);
}
#[test]
fn seat_pause_cancels_repeat_and_clears_stale_modifiers() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.request(Request::Create(true));
    key(&mut h, 125, true);
    key(&mut h, 106, true);
    assert!(h.state.controls.repeat.is_some());
    h.state.suspend_shortcuts();
    assert!(h.state.controls.repeat.is_none() && h.state.controls.pressed.is_empty());
    assert!(!h.state.seat.get_keyboard().unwrap().modifier_state().logo);
}

fn motion(h: &mut Harness, dx: f64, dy: f64) {
    h.state.handle_input::<super::test_input::TestBackend>(
        smithay::backend::input::InputEvent::PointerMotion {
            event: super::test_input::TestMotion { dx, dy },
        },
    );
}

fn assert_client_pointer_position(
    h: &mut Harness,
    id: u32,
    screen: smithay::utils::Point<f64, smithay::utils::Logical>,
    expected: (f64, f64),
) {
    let window = h.window(id);
    let (surface, _) = h
        .state
        .surface_under(screen)
        .expect("point must hit the client");
    assert_eq!(surface, *window.toplevel().unwrap().wl_surface());
    for absolute in [false, true] {
        h.events.lock().unwrap().pointer_positions.clear();
        if absolute {
            let output = h.state.space.outputs().next().unwrap();
            let size = h.state.space.output_geometry(output).unwrap().size;
            h.state.handle_input::<super::test_input::TestBackend>(
                smithay::backend::input::InputEvent::PointerMotionAbsolute {
                    event: super::test_input::TestAbsoluteMotion {
                        x: screen.x / f64::from(size.w),
                        y: screen.y / f64::from(size.h),
                    },
                },
            );
        } else {
            let delta = screen - h.state.pointer_location;
            motion(h, delta.x, delta.y);
        }
        h.request(Request::Sync);
        let actual = *h
            .events
            .lock()
            .unwrap()
            .pointer_positions
            .last()
            .expect("client must receive pointer coordinates");
        // wl_pointer uses 24.8 fixed point; allow one wire unit for rounding
        // after the absolute route normalizes and transforms its coordinates.
        assert!(
            (actual.0 - expected.0).abs() <= 1.0 / 256.0
                && (actual.1 - expected.1).abs() <= 1.0 / 256.0,
            "absolute={absolute}: expected {expected:?}, received {actual:?}"
        );
    }
}

#[test]
fn pointer_geometry_offsets_preserve_client_coordinates_and_surface_edges() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    // Exercise normal geometry changes, fullscreen, and restoration to tiling.
    for (inset, fullscreen) in [
        ((12, 8), false),
        ((0, 0), false),
        ((0, 0), true),
        ((12, 8), false),
    ] {
        h.request(Request::Geometry(id, inset.0, inset.1, 40, 40));
        h.state.set_fullscreen(&window, fullscreen);
        h.request(Request::Sync);
        h.request(Request::Map(id)); // Commit the configure acknowledgement.
        assert_eq!(h.state.visible_fullscreen() == Some(&window), fullscreen);
        assert_eq!(window.geometry().loc, inset.into());
        let content = h.state.space.element_location(&window).unwrap();
        let screen = (
            f64::from(content.x - inset.0) + 32.25,
            f64::from(content.y - inset.1) + 24.5,
        )
            .into();
        assert_client_pointer_position(&mut h, id, screen, (32.25, 24.5));
    }

    // Move the root away from output edges so all four input edges are visible.
    h.state.toggle_floating();
    h.state.set_floating_geo(
        &window,
        crate::layout::WindowGeometry {
            x: 300.0,
            y: 200.0,
            width: 500.0,
            height: 400.0,
        },
        true,
    );
    for local in [(1.0, 32.0), (32.0, 1.0), (63.0, 32.0), (32.0, 63.0)] {
        let screen = (288.0 + local.0, 192.0 + local.1).into();
        assert_client_pointer_position(&mut h, id, screen, local);
    }
    // The buffer is 64x64 with its default full-buffer input region.
    for local in [(-1.0, 32.0), (32.0, -1.0), (64.0, 32.0), (32.0, 64.0)] {
        assert!(
            h.state
                .surface_under((288.0 + local.0, 192.0 + local.1).into())
                .is_none()
        );
    }
    h.events.lock().unwrap().buttons.clear();
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert_eq!(h.focus_id(), Some(id));
    assert_eq!(
        h.events.lock().unwrap().buttons,
        [(0x110, true), (0x110, false)]
    );
}

#[test]
#[ignore = "requires a readable render node; uses no desktop output or seat"]
fn n100_offscreen_gpu_pointer_geometry_matches_rendered_client() {
    use smithay::backend::{
        allocator::gbm::GbmDevice,
        egl::{EGLContext, EGLDisplay},
        renderer::{
            element::{Element, Id},
            gles::GlesRenderer,
        },
    };
    use smithay::utils::DeviceFd;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .unwrap();
    let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).unwrap();
    // SAFETY: rendering remains on this thread with the live GBM render device.
    let display = unsafe { EGLDisplay::new(gbm) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    let mut renderer = unsafe { GlesRenderer::new(context) }.unwrap();
    let shaders = crate::renderer::shaders::LingxiShaders::compile(&mut renderer);
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    let output = h.state.space.outputs().next().unwrap().clone();
    let root_id = Id::from_wayland_resource(window.toplevel().unwrap().wl_surface());

    for (inset, fullscreen) in [((12, 8), false), ((0, 0), false), ((0, 0), true)] {
        h.request(Request::Geometry(id, inset.0, inset.1, 40, 40));
        h.state.set_fullscreen(&window, fullscreen);
        h.request(Request::Sync);
        h.request(Request::Map(id));
        assert_eq!(h.state.visible_fullscreen() == Some(&window), fullscreen);
        assert_eq!(window.geometry().loc, inset.into());
        let elements =
            crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &output, false);
        let root = elements
            .iter()
            .find(|e| e.id() == &root_id)
            .expect("scene must contain the real client root");
        let drawn = root.geometry(1.0.into());
        // Obtain the screen position from production rendering, independently
        // of the hit-testing implementation and the layout's stored location.
        let screen = (
            f64::from(drawn.loc.x) + 32.25,
            f64::from(drawn.loc.y) + 24.5,
        )
            .into();
        assert_client_pointer_position(&mut h, id, screen, (32.25, 24.5));
    }
}

#[test]
fn tiled_mouse_resize_and_move_use_production_pointer_route() {
    let mut h = Harness::new();
    let left = h.request(Request::Create(true));
    let top = h.request(Request::Create(true));
    let bottom = h.request(Request::Create(true));
    let before = h.layout(0).arrange(h.state.usable_area());
    h.state.pointer_location = (before[2].x + 10.0, before[2].y + 10.0).into();
    key(&mut h, 125, true);
    button(&mut h, 0x111, true);
    motion(&mut h, 0.0, -10.0);
    button(&mut h, 0x111, false);
    let after = h.layout(0).arrange(h.state.usable_area());
    assert_eq!(before[0], after[0]);
    assert_eq!(before[2].width, after[2].width);
    assert_eq!(before[2].height + 10.0, after[2].height);
    assert_eq!(h.focus_id(), Some(bottom));
    h.state.pointer_location = (after[2].x + 10.0, after[2].y + 10.0).into();
    button(&mut h, 0x110, true);
    motion(&mut h, 0.0, after[1].y - after[2].y);
    button(&mut h, 0x110, false);
    key(&mut h, 125, false);
    let arranged = h.layout(0).arrange_keyed(h.state.usable_area());
    assert_eq!(arranged[0].0, h.state.window_id(&h.window(left)).unwrap());
    assert_eq!(arranged[1].0, h.state.window_id(&h.window(bottom)).unwrap());
    assert_eq!(arranged[2].0, h.state.window_id(&h.window(top)).unwrap());
    assert_eq!(h.focus_id(), Some(bottom));
    assert!(h.state.controls.gesture.is_none());
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().buttons.is_empty());
}

#[test]
fn held_mru_repeats_without_reordering_candidates_and_stops_when_alt_releases() {
    let mut h = Harness::new();
    let a = h.request(Request::Create(true));
    let b = h.request(Request::Create(true));
    h.request(Request::Create(true));
    key(&mut h, 56, true);
    key(&mut h, 15, true);
    assert_eq!(h.focus_id(), Some(b));
    h.state.controls.repeat.as_mut().unwrap().next = Instant::now() - Duration::from_millis(1);
    h.state.pre_render_tick();
    assert_eq!(h.focus_id(), Some(a));
    key(&mut h, 56, false);
    assert!(h.state.controls.repeat.is_none() && h.state.controls.switcher.is_none());
    key(&mut h, 15, false);
}

#[test]
fn configured_program_sees_ime_managers_and_other_executables_do_not() {
    let trusted = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut config = LingxiConfig::default();
    config.input_method.trusted_executables = vec![trusted];
    let h = Harness::with_config(config);
    for name in [
        "zwp_input_method_manager_v2",
        "zwp_virtual_keyboard_manager_v1",
    ] {
        assert!(h.globals.iter().any(|g| g == name));
    }
    drop(h);
    let mut config = LingxiConfig::default();
    config.input_method.trusted_executables = vec!["/usr/bin/true".into()];
    let h = Harness::with_config(config);
    for name in [
        "zwp_input_method_manager_v2",
        "zwp_virtual_keyboard_manager_v1",
    ] {
        assert!(!h.globals.iter().any(|g| g == name));
    }
}
#[test]
fn trusted_virtual_keys_work_normally_but_are_blocked_by_modal_ui_and_lock() {
    let mut config = LingxiConfig::default();
    config.input_method.trusted_executables = vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    ];
    let mut h = Harness::with_config(config);
    h.request(Request::Create(true));
    h.request(Request::VirtualKeys(vec![(30, 1), (30, 0)]));
    assert!(h.events.lock().unwrap().keys.contains(&(30, true)));
    key(&mut h, 125, true);
    h.request(Request::VirtualKeys(vec![(36, 1), (36, 0)]));
    assert!(
        !h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .any(|(code, _)| *code == 36)
    );
    key(&mut h, 125, false);
    h.request(Request::VirtualKeys(vec![(36, 1), (36, 0)]));
    assert!(h.events.lock().unwrap().keys.contains(&(36, true)));
    h.state.execute_action(crate::input::Action::Quit);
    h.request(Request::VirtualKeys(vec![(48, 1), (48, 0)]));
    assert!(
        !h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .any(|(key, _)| *key == 48)
    );
    h.state.begin_internal_lock();
    h.request(Request::VirtualKeys(vec![(46, 1), (46, 0)]));
    assert!(
        !h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .any(|(key, _)| *key == 46)
    );
    assert!(h.state.native_lock.password.is_empty());
}

struct InputMethodTrial {
    child: std::process::Child,
    directory: std::path::PathBuf,
}
impl Drop for InputMethodTrial {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn spin_until(h: &mut Harness, predicate: impl Fn(&Harness) -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !predicate(h) {
        h.request(Request::Sync);
        assert!(Instant::now() < end, "input method protocol timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn start_independent_feibai() -> (Harness, InputMethodTrial) {
    use std::os::unix::fs::DirBuilderExt;
    let binary = std::env::var("FEIBAI_TEST_BINARY")
        .expect("set FEIBAI_TEST_BINARY to the existing executable");
    let mut config = LingxiConfig::default();
    config.input_method.trusted_executables = vec![binary.clone()];
    let mut h = Harness::with_config(config);
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("lingxi-feibai-{}-{unique}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let socket = directory.join("wayland-test");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    h.listener = Some(listener);
    h.state.wayland_socket = Some(socket.clone().into_os_string());
    let dict = directory.join("config/feibai");
    std::fs::create_dir_all(&dict).unwrap();
    std::fs::write(dict.join("feibai.base.dict.yaml"),"---\nname: feibai_test\nversion: '1'\nsort: by_weight\n...\n你好\tni hao\t100000\n中国\tzhong guo\t100000\n").unwrap();
    let log = std::fs::File::create(directory.join("stderr.log")).unwrap();
    let child = std::process::Command::new(binary)
        .env("WAYLAND_DISPLAY", &socket)
        .env("XDG_CURRENT_DESKTOP", "Lingxi")
        .env("XDG_RUNTIME_DIR", &directory)
        .env("XDG_CONFIG_HOME", directory.join("config"))
        .env("XDG_CACHE_HOME", directory.join("cache"))
        .env("XDG_STATE_HOME", directory.join("state"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/does/not/exist")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .env_remove("FEIBAI_DEBUG")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    (h, InputMethodTrial { child, directory })
}
fn type_nihao(h: &mut Harness) {
    for code in [49, 23, 35, 30, 24] {
        tap(h, code);
    }
}

#[test]
#[ignore = "requires existing feibai executable; set FEIBAI_TEST_BINARY"]
fn feibai_native_composition_focus_forwarding_and_candidate_placement() {
    let (mut h, mut trial) = start_independent_feibai();
    let first = h.request(Request::Create(true));
    // Repeated enable is avoided: wait for the late input method's enter event.
    spin_until(&mut h, |h| !h.events.lock().unwrap().text_focus.is_empty());
    h.request(Request::Text(true));
    spin_until(&mut h, |h| {
        h.state
            .seat
            .get_keyboard()
            .unwrap()
            .with_grab(|_, g| g.is::<smithay::wayland::input_method::InputMethodKeyboardGrab>())
            .unwrap_or(false)
    });
    type_nihao(&mut h);
    spin_until(&mut h, |h| {
        h.state.input_popup_location().is_some()
            && h.events
                .lock()
                .unwrap()
                .preedit
                .iter()
                .any(|text| !text.is_empty())
    });
    let initial = h.state.input_popup_location().unwrap();
    assert!(
        h.events
            .lock()
            .unwrap()
            .preedit
            .iter()
            .any(|s| !s.is_empty())
    );
    // Place a floating window well away from the origin and move it with candidates open.
    let window = h.window(first);
    h.state.toggle_floating();
    h.state.set_floating_geo(
        &window,
        crate::layout::WindowGeometry {
            x: 300.0,
            y: 180.0,
            width: 500.0,
            height: 400.0,
        },
        true,
    );
    let moved = h.state.input_popup_location().unwrap();
    assert_eq!(moved.x - initial.x, 290);
    assert_eq!(moved.y - initial.y, 170);
    // Default HJKL chords are consumed before Feibai's keyboard grab. Shift
    // movement must not switch its language mode or turn the chord into text.
    h.events.lock().unwrap().keys.clear();
    let original_geo = h.state.floating_geo(&window).unwrap();
    key(&mut h, 125, true);
    for code in [35, 36, 37, 38] {
        tap(&mut h, code);
    }
    key(&mut h, 42, true);
    for code in [35, 36, 37, 38] {
        tap(&mut h, code);
    }
    key(&mut h, 42, false);
    key(&mut h, 125, false);
    h.request(Request::Sync);
    assert_eq!(h.state.floating_geo(&window).unwrap(), original_geo);
    assert!(
        !h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .any(|(code, _)| [35, 36, 37, 38].contains(code))
    );
    // Desktop commands finish the old preedit. On release the text input is
    // re-entered; new composition must still use Chinese, not toggled English.
    spin_until(&mut h, |h| {
        h.state
            .seat
            .get_keyboard()
            .unwrap()
            .with_grab(|_, g| g.is::<smithay::wayland::input_method::InputMethodKeyboardGrab>())
            .unwrap_or(false)
    });
    type_nihao(&mut h);
    spin_until(&mut h, |h| h.state.input_popup_location().is_some());
    // Modifier order must not matter: don't reactivate between releasing Super
    // and releasing Shift, or an IM could mistake that Shift release for a toggle.
    for (press, release) in [
        ([42, 125], [125, 42]),
        ([42, 125], [42, 125]),
        ([125, 42], [125, 42]),
    ] {
        for code in press {
            key(&mut h, code, true);
        }
        for code in [35, 36, 37, 38] {
            tap(&mut h, code);
        }
        key(&mut h, release[0], false);
        assert!(!h.state.input_method_active());
        key(&mut h, release[1], false);
        spin_until(&mut h, |h| {
            h.state
                .seat
                .get_keyboard()
                .unwrap()
                .with_grab(|_, g| g.is::<smithay::wayland::input_method::InputMethodKeyboardGrab>())
                .unwrap_or(false)
        });
        type_nihao(&mut h);
        spin_until(&mut h, |h| h.state.input_popup_location().is_some());
        assert_eq!(h.state.floating_geo(&window).unwrap(), original_geo);
    }
    if let Ok(directory) = std::env::var("LINGXI_IME_SNAPSHOT_DIR") {
        capture_input_method_scene(&h, std::path::Path::new(&directory));
    }
    // Candidates flip above the cursor at the bottom edge and remain in bounds.
    h.request(Request::TextCursor(10, 480, 2, 18));
    let location = h.state.input_popup_location().unwrap();
    let popup = h.state.ime_popup.as_ref().unwrap();
    let bbox = smithay::desktop::utils::bbox_from_surface_tree(popup.wl_surface(), (0, 0));
    assert!(location.y + bbox.size.h <= 720 && location.y >= 0);
    h.request(Request::TextCursor(10, 20, 2, 18));
    tap(&mut h, 57); // Space selects the first candidate.
    spin_until(&mut h, |h| {
        h.events.lock().unwrap().commits.iter().any(|s| s == "你好")
    });
    // Ordinary Ctrl+C is forwarded by Feibai via the authorized virtual keyboard.
    key(&mut h, 29, true);
    tap(&mut h, 46);
    key(&mut h, 29, false);
    spin_until(&mut h, |h| {
        h.events.lock().unwrap().keys.contains(&(46, false))
    });
    assert!(h.events.lock().unwrap().keys.contains(&(46, true)));
    type_nihao(&mut h);
    spin_until(&mut h, |h| h.state.input_popup_location().is_some());
    h.request(Request::WantText(false));
    let second = h.request(Request::Create(true));
    assert_eq!(h.focus_id(), Some(second));
    assert!(!h.state.input_method_active());
    assert!(h.state.input_popup_location().is_none());
    // A client without text input must receive ordinary keys, rather than lose them to an old IM grab.
    tap(&mut h, 48);
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().keys.contains(&(48, true)));
    h.request(Request::Text(true));
    spin_until(&mut h, |h| h.state.input_method_active());
    type_nihao(&mut h);
    spin_until(&mut h, |h| h.state.input_popup_location().is_some());
    let before = h
        .events
        .lock()
        .unwrap()
        .commits
        .iter()
        .filter(|s| *s == "你好")
        .count();
    tap(&mut h, 57);
    spin_until(&mut h, |h| {
        h.events
            .lock()
            .unwrap()
            .commits
            .iter()
            .filter(|s| *s == "你好")
            .count()
            > before
    });
    type_nihao(&mut h);
    spin_until(&mut h, |h| h.state.input_popup_location().is_some());
    h.state.execute_action(crate::input::Action::Help);
    assert!(!h.state.input_method_active() && h.state.input_popup_location().is_none());
    h.state.execute_action(crate::input::Action::EndMode);
    h.request(Request::Text(true));
    // A disconnected input method must release its grab; physical input still works.
    trial.child.kill().unwrap();
    trial.child.wait().unwrap();
    for _ in 0..20 {
        h.pump();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!h.state.seat.get_keyboard().unwrap().is_grabbed());
    tap(&mut h, 45);
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().keys.contains(&(45, true)));
    println!("FEIBAI_TRIAL_DIR={}", trial.directory.display());
}

fn capture_input_method_scene(h: &Harness, directory: &std::path::Path) {
    capture_scene(h, &directory.join("feibai-candidates.ppm"));
}

fn capture_scene(h: &Harness, path: &std::path::Path) {
    use smithay::backend::{
        allocator::{Fourcc, gbm::GbmDevice},
        egl::{EGLContext, EGLDisplay},
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
        },
    };
    use smithay::utils::{DeviceFd, Rectangle};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .unwrap();
    let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).unwrap();
    // SAFETY: the context owns the live GBM/EGL resources on this test thread.
    let display = unsafe { EGLDisplay::new(gbm) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    let mut renderer = unsafe { GlesRenderer::new(context) }.unwrap();
    let shaders = crate::renderer::shaders::LingxiShaders::compile(&mut renderer);
    let mut texture: GlesTexture = renderer
        .create_buffer(Fourcc::Argb8888, (1280, 720).into())
        .unwrap();
    let output = h.state.space.outputs().next().unwrap();
    let elements =
        crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, output, false);
    let mut tracker = OutputDamageTracker::from_output(output);
    let mut framebuffer = renderer.bind(&mut texture).unwrap();
    tracker
        .render_output(
            &mut renderer,
            &mut framebuffer,
            0,
            &elements,
            [0.1, 0.1, 0.1, 1.0],
        )
        .unwrap()
        .sync
        .wait()
        .unwrap();
    let mapping = renderer
        .copy_framebuffer(
            &framebuffer,
            Rectangle::from_size((1280, 720).into()),
            Fourcc::Argb8888,
        )
        .unwrap();
    drop(framebuffer);
    let pixels = renderer.map_texture(&mapping).unwrap();
    let mut ppm = b"P6\n1280 720\n255\n".to_vec();
    for pixel in pixels.chunks_exact(4) {
        ppm.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
    }
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, ppm).unwrap();
}

#[test]
fn unauthorized_clients_cannot_bind_privileged_globals_even_with_known_names() {
    let mut config = LingxiConfig::default();
    config.input_method.trusted_executables = vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    ];
    config.clipboard.trusted_executables = config.input_method.trusted_executables.clone();
    let mut h = Harness::with_config(config);
    for interface in [
        "zwp_input_method_manager_v2",
        "zwp_virtual_keyboard_manager_v1",
        "ext_data_control_manager_v1",
        "zwlr_data_control_manager_v1",
    ] {
        let name = h.global_names[interface];
        let (server, client) = UnixStream::pair().unwrap();
        h.display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (sender, receiver) = mpsc::channel();
        let actor = std::thread::spawn(move || {
            let connection = Connection::from_socket(client).unwrap();
            let (globals, mut queue) = registry_queue_init::<TestClient>(&connection).unwrap();
            assert!(
                !globals
                    .contents()
                    .with_list(|list| list.iter().any(|g| g.interface == interface))
            );
            let qh = queue.handle();
            if interface == "zwp_input_method_manager_v2" {
                globals
                    .registry()
                    .bind::<zwp_input_method_manager_v2::ZwpInputMethodManagerV2, _, _>(
                        name,
                        1,
                        &qh,
                        (),
                    );
            } else if interface == "zwp_virtual_keyboard_manager_v1" {
                globals
                    .registry()
                    .bind::<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, _, _>(
                        name,
                        1,
                        &qh,
                        (),
                    );
            } else if interface == "ext_data_control_manager_v1" {
                globals
                    .registry()
                    .bind::<clipboard::ext_data_control_manager_v1::ExtDataControlManagerV1, _, _>(
                        name,
                        1,
                        &qh,
                        (),
                    );
            } else {
                globals.registry().bind::<clipboard::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1, _, _>(name, 2, &qh, ());
            }
            sender
                .send(queue.roundtrip(&mut TestClient::default()).is_err())
                .unwrap();
        });
        let end = Instant::now() + Duration::from_secs(5);
        let rejected = loop {
            h.pump();
            if let Ok(value) = receiver.try_recv() {
                break value;
            }
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(1));
        };
        actor.join().unwrap();
        assert!(
            rejected,
            "privileged bind must be rejected, not merely hidden"
        );
    }
}

#[test]
fn hjkl_focus_and_all_four_moves_match_spatial_geometry_and_consume_releases() {
    let mut h = Harness::new();
    let left = h.request(Request::Create(true));
    let top = h.request(Request::Create(true));
    let bottom = h.request(Request::Create(true));
    let initial = h.layout(0).arrange_keyed(h.state.usable_area());
    h.events.lock().unwrap().keys.clear();
    key(&mut h, 125, true);
    tap(&mut h, 37);
    assert_eq!(h.focus_id(), Some(top)); // K up
    tap(&mut h, 35);
    assert_eq!(h.focus_id(), Some(left)); // H left
    tap(&mut h, 38);
    assert_eq!(h.focus_id(), Some(top)); // L right, no locking
    tap(&mut h, 36);
    assert_eq!(h.focus_id(), Some(bottom)); // J down
    assert!(!h.state.locked && h.state.controls.notice.is_none());
    key(&mut h, 42, true);
    for code in [37, 35, 38, 36] {
        tap(&mut h, code);
        assert_eq!(h.focus_id(), Some(bottom));
    }
    key(&mut h, 42, false);
    assert_eq!(h.layout(0).arrange_keyed(h.state.usable_area()), initial);
    // Navigation is repeatable and stops when the key is released.
    key(&mut h, 37, true);
    h.state.controls.repeat.as_mut().unwrap().next = Instant::now() - Duration::from_millis(1);
    h.state.pre_render_tick();
    key(&mut h, 37, false);
    key(&mut h, 125, false);
    assert!(h.state.controls.repeat.is_none() && h.state.controls.consumed.is_empty());
    h.request(Request::Sync);
    assert!(
        !h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .any(|(code, _)| [35, 36, 37, 38].contains(code))
    );
    // App/Zellij-style Ctrl+L and Alt+H remain available to the client.
    let focus = h.focus_id();
    key(&mut h, 29, true);
    tap(&mut h, 38);
    key(&mut h, 29, false);
    key(&mut h, 56, true);
    tap(&mut h, 35);
    key(&mut h, 56, false);
    h.request(Request::Sync);
    assert_eq!(h.focus_id(), focus);
    let log = h.events.lock().unwrap();
    assert!(log.keys.contains(&(38, true)) && log.keys.contains(&(38, false)));
    assert!(log.keys.contains(&(35, true)) && log.keys.contains(&(35, false)));
}

#[test]
fn shifted_hjkl_floating_moves_repeat_and_custom_unbind_is_effective() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.toggle_floating();
    h.state.pre_render_tick();
    let window = h.window(id);
    let before = h.state.floating_geo(&window).unwrap();
    key(&mut h, 125, true);
    key(&mut h, 42, true);
    key(&mut h, 38, true);
    h.state.controls.repeat.as_mut().unwrap().next = Instant::now() - Duration::from_millis(1);
    h.state.pre_render_tick();
    key(&mut h, 38, false);
    key(&mut h, 42, false);
    key(&mut h, 125, false);
    let moved = h.state.floating_geo(&window).unwrap();
    assert_eq!(moved.x, before.x + 100.0);
    assert_eq!(moved.y, before.y);
    assert!(h.state.controls.repeat.is_none());
    let config = LingxiConfig::parse("[[binds]]\nkeys='Super+Shift+H'\naction='unbind'").unwrap();
    h.state.keybinds = Arc::new(config.parsed_binds());
    key(&mut h, 125, true);
    key(&mut h, 42, true);
    tap(&mut h, 35);
    key(&mut h, 42, false);
    key(&mut h, 125, false);
    assert_eq!(h.state.floating_geo(&window).unwrap(), moved);
}
