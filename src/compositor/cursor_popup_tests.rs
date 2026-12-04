//! Actual Wayland requests exercise the shared cursor, focus and popup policy.
use super::*;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::{
    desktop::PopupManager,
    input::pointer::{CursorIcon, CursorImageStatus},
};

fn point_at_window(h: &mut Harness, id: u32) {
    h.state.pre_render_tick();
    let location = h.state.space.element_location(&h.window(id)).unwrap();
    let target: smithay::utils::Point<f64, smithay::utils::Logical> =
        (f64::from(location.x) + 20.0, f64::from(location.y) + 20.0).into();
    let delta = target - h.state.pointer_location;
    motion(h, delta.x, delta.y);
    h.request(Request::Sync);
}

#[test]
fn ungrabbed_popup_click_keeps_keyboard_on_owner_and_delivers_button_pair() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.set_window_floating(&h.window(id), true, true);
    let popup = h.request(Request::Popup(id, 10, 10, None));
    let root = h.window(id).toplevel().unwrap().wl_surface().clone();
    let origin = popup_origin(&h, &root, popup);
    let target = origin.to_f64() + Point::from((10.0, 10.0));
    let delta = target - h.state.pointer_location;
    motion(&mut h, delta.x, delta.y);
    h.request(Request::Sync);
    assert_eq!(
        h.state
            .seat
            .get_pointer()
            .unwrap()
            .current_focus()
            .unwrap()
            .id()
            .protocol_id(),
        popup
    );
    h.events.lock().unwrap().keyboard_focus.clear();
    h.events.lock().unwrap().buttons.clear();
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert_eq!(
        h.focus_id(),
        Some(id),
        "pointer leaf must not become keyboard focus without a popup grab"
    );
    assert!(h.events.lock().unwrap().keyboard_focus.is_empty());
    assert_eq!(
        h.events.lock().unwrap().buttons,
        vec![(0x110, true), (0x110, false)]
    );
}
fn menu_serial(h: &mut Harness) -> u32 {
    button(h, 0x111, true);
    h.request(Request::Sync);
    let serial = h.events.lock().unwrap().input_serial;
    button(h, 0x111, false);
    h.request(Request::Sync);
    serial
}
fn popup_surface(_h: &Harness, root: &WlSurface, id: u32) -> WlSurface {
    PopupManager::popups_for_surface(root)
        .find(|(popup, _)| popup.wl_surface().id().protocol_id() == id)
        .expect("real client popup must be tracked")
        .0
        .wl_surface()
        .clone()
}
fn popup_origin(
    h: &Harness,
    root: &WlSurface,
    id: u32,
) -> smithay::utils::Point<i32, smithay::utils::Logical> {
    let offset = PopupManager::popups_for_surface(root)
        .find(|(popup, _)| popup.wl_surface().id().protocol_id() == id)
        .unwrap()
        .1;
    let location = h
        .state
        .space
        .element_location(&h.state.window_for_surface(root).unwrap())
        .unwrap();
    location + offset
}
fn float_at(h: &mut Harness, id: u32, x: f64, y: f64) {
    let window = h.window(id);
    h.state.set_floating_geo(
        &window,
        crate::layout::WindowGeometry {
            x,
            y,
            width: 64.0,
            height: 64.0,
        },
        true,
    );
}

#[test]
fn cursor_requests_validate_serials_and_follow_focus_and_lifetime() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    point_at_window(&mut h, id);
    h.request(Request::NamedCursor(
        wp_cursor_shape_device_v1::Shape::Text,
        None,
    ));
    let position = h.state.pointer_location;
    assert!(h.state.needs_render);
    assert_eq!(
        h.state.effective_cursor(),
        CursorImageStatus::Named(CursorIcon::Text)
    );
    h.request(Request::NamedCursor(
        wp_cursor_shape_device_v1::Shape::Pointer,
        Some(u32::MAX),
    ));
    assert_eq!(h.state.pointer_location, position);
    assert_eq!(
        h.state.effective_cursor(),
        CursorImageStatus::Named(CursorIcon::Text)
    );
    let cursor = h.request(Request::CursorSurface(5, 7, 2));
    assert!(
        matches!(h.state.effective_cursor(), CursorImageStatus::Surface(surface) if surface.id().protocol_id() == cursor)
    );
    h.request(Request::HideCursor);
    assert_eq!(h.state.effective_cursor(), CursorImageStatus::Hidden);
    h.request(Request::NamedCursor(
        wp_cursor_shape_device_v1::Shape::Pointer,
        None,
    ));
    assert_eq!(
        h.state.effective_cursor(),
        CursorImageStatus::Named(CursorIcon::Pointer)
    );
    h.request(Request::CursorSurface(2, 3, 1));
    h.request(Request::DestroyCursor);
    assert_eq!(
        h.state.effective_cursor(),
        CursorImageStatus::default_named()
    );
    h.request(Request::NamedCursor(
        wp_cursor_shape_device_v1::Shape::Text,
        None,
    ));
    let delta = smithay::utils::Point::<f64, smithay::utils::Logical>::from((900.0, 600.0))
        - h.state.pointer_location;
    motion(&mut h, delta.x, delta.y);
    h.request(Request::Sync);
    assert_eq!(
        h.state.effective_cursor(),
        CursorImageStatus::default_named()
    );
}

#[test]
fn cursor_gesture_override_ends_on_release_cancel_and_seat_pause() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.toggle_floating();
    point_at_window(&mut h, id);
    h.request(Request::NamedCursor(
        wp_cursor_shape_device_v1::Shape::Text,
        None,
    ));
    key(&mut h, 125, true);
    button(&mut h, 0x110, true);
    assert_eq!(
        h.state.effective_cursor(),
        CursorImageStatus::Named(CursorIcon::Grabbing)
    );
    button(&mut h, 0x110, false);
    key(&mut h, 125, false);
    h.request(Request::Sync);
    assert!(h.state.controls.gesture.is_none());
    assert!(!matches!(
        h.state.effective_cursor(),
        CursorImageStatus::Named(CursorIcon::Grabbing)
    ));
    key(&mut h, 125, true);
    button(&mut h, 0x111, true);
    assert!(matches!(
        h.state.effective_cursor(),
        CursorImageStatus::Named(CursorIcon::NwseResize | CursorIcon::NeswResize)
    ));
    tap(&mut h, 1);
    button(&mut h, 0x111, false);
    key(&mut h, 125, false);
    assert!(h.state.controls.gesture.is_none());
    key(&mut h, 125, true);
    button(&mut h, 0x110, true);
    h.state.suspend_shortcuts();
    assert!(h.state.controls.gesture.is_none());
    assert_eq!(
        h.state.effective_cursor(),
        CursorImageStatus::default_named()
    );
}

#[test]
fn popup_grabs_preserve_owner_activation_and_restore_delivered_focus() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let id = h.request(Request::Create(true));
    h.request(Request::Map(id)); // Commit the client's activation configure acknowledgement.
    let window = h.window(id);
    point_at_window(&mut h, id);
    let serial = menu_serial(&mut h);
    let popup = h.request(Request::Popup(id, 20, 20, Some(serial)));
    assert!(h.state.popups.is_grabbed());
    assert_eq!(h.focus_id(), Some(popup));
    assert_eq!(h.state.focused_window(), Some(window.clone()));
    assert_eq!(h.state.workspaces[0].last_focus, Some(window.clone()));
    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
    assert!(
        window
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Activated)
    );
    assert_eq!(h.state.workspaces[0].windows.len(), 2);
    tap(&mut h, 108); // Down is delivered to the menu client.
    h.request(Request::Sync);
    assert_eq!(h.events.lock().unwrap().keyboard_focus.last(), Some(&popup));
    assert!(h.events.lock().unwrap().keys.contains(&(108, true)));
    h.request(Request::DestroyPopup(popup));
    assert_eq!(h.focus_id(), Some(id));
    assert!(!h.state.popups.is_grabbed());
    assert!(!h.state.seat.get_keyboard().unwrap().is_grabbed());
    assert!(!h.state.seat.get_pointer().unwrap().is_grabbed());
}

#[test]
fn nested_popups_route_input_and_outside_click_does_not_click_through() {
    let mut h = Harness::new();
    let other = h.request(Request::Create(true));
    let id = h.request(Request::Create(true));
    let root = h.window(id).toplevel().unwrap().wl_surface().clone();
    point_at_window(&mut h, id);
    let serial = menu_serial(&mut h);
    let parent = h.request(Request::Popup(id, 20, 20, Some(serial)));
    let child = h.request(Request::Popup(parent, 30, 10, Some(serial)));
    assert_eq!(h.focus_id(), Some(child));
    let origin = popup_origin(&h, &root, child);
    let target: smithay::utils::Point<f64, smithay::utils::Logical> =
        (f64::from(origin.x) + 10.0, f64::from(origin.y) + 8.0).into();
    let delta = target - h.state.pointer_location;
    motion(&mut h, delta.x, delta.y);
    h.request(Request::Sync);
    assert_eq!(
        h.events.lock().unwrap().pointer_positions.last(),
        Some(&(10.0, 8.0))
    );
    h.request(Request::DestroyPopup(child));
    assert_eq!(h.focus_id(), Some(parent));
    point_at_window(&mut h, other);
    h.events.lock().unwrap().buttons.clear();
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert!(!h.state.popups.is_grabbed());
    assert_eq!(h.focus_id(), Some(id));
    assert!(h.events.lock().unwrap().buttons.is_empty());
    assert!(!h.events.lock().unwrap().popup_done.is_empty());
    assert_eq!(PopupManager::popups_for_surface(&root).count(), 0);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert_eq!(h.focus_id(), Some(other));
}

#[test]
fn floating_menu_item_click_delivers_press_and_release_with_geometry_insets() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.state.toggle_floating();
    float_at(&mut h, id, 260.0, 180.0);
    h.request(Request::Geometry(id, 12, 8, 40, 40));
    let root = h.window(id).toplevel().unwrap().wl_surface().clone();
    point_at_window(&mut h, id);
    let serial = menu_serial(&mut h);
    let popup = h.request(Request::Popup(id, 20, 20, Some(serial)));
    h.request(Request::Geometry(popup, 8, 8, 32, 16));
    let surface = popup_surface(&h, &root, popup);
    let offset = PopupManager::popups_for_surface(&root)
        .find(|(p, _)| p.wl_surface() == &surface)
        .unwrap()
        .1;
    let target = (h.state.space.element_location(&h.window(id)).unwrap() + offset
        - Point::from((8, 8)))
    .to_f64()
        + Point::from((16.0, 16.0));
    let delta = target - h.state.pointer_location;
    motion(&mut h, delta.x, delta.y);
    h.request(Request::Sync);
    assert_eq!(h.state.surface_under(target).unwrap().0, surface);
    h.events.lock().unwrap().buttons.clear();
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert_eq!(
        h.events.lock().unwrap().buttons,
        vec![(0x110, true), (0x110, false)]
    );
    assert!(h.state.popups.is_grabbed());
    assert!(h.events.lock().unwrap().popup_done.is_empty());
}

#[test]
fn popup_constraints_reposition_tokens_and_reactive_moves_use_parent_geometry() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.request(Request::Geometry(id, 12, 8, 40, 40));
    h.state.toggle_floating();
    float_at(&mut h, id, 1220.0, 660.0);
    let root = h.window(id).toplevel().unwrap().wl_surface().clone();
    let popup = h.request(Request::Popup(id, 35, 35, None));
    let origin = popup_origin(&h, &root, popup);
    assert!(origin.x >= 0 && origin.y >= 0 && origin.x + 48 <= 1280 && origin.y + 32 <= 720);
    let before = h.events.lock().unwrap().popup_configures.len();
    h.request(Request::RepositionPopup(popup, 10, 10, 42));
    assert_eq!(h.events.lock().unwrap().repositioned.len(), 1);
    assert_eq!(h.events.lock().unwrap().repositioned[0].1, 42);
    assert_eq!(h.events.lock().unwrap().popup_configures.len(), before + 1);
    let before_move = h.events.lock().unwrap().popup_configures.len();
    float_at(&mut h, id, 1260.0, 700.0);
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().popup_configures.len() > before_move);
    h.request(Request::CommitPopup(popup));
    let reactive_origin = popup_origin(&h, &root, popup);
    assert!(reactive_origin.x + 48 <= 1280 && reactive_origin.y + 32 <= 720);
    h.request(Request::RepositionPopup(popup, 10, 10, 43));
    let origin = popup_origin(&h, &root, popup);
    assert!(origin.x + 48 <= 1280 && origin.y + 32 <= 720);
}

#[test]
fn popup_keyboard_provenance_and_invalid_serials_are_handled() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    tap(&mut h, 68); // Unmodified F10 reaches the application.
    h.request(Request::Sync);
    let serial = h.events.lock().unwrap().input_serial;
    let popup = h.request(Request::Popup(id, 10, 10, Some(serial)));
    assert_eq!(h.focus_id(), Some(popup));
    h.request(Request::DestroyPopup(popup));
    h.request(Request::Popup(id, 10, 10, Some(u32::MAX)));
    assert!(!h.state.popups.is_grabbed());
    assert_eq!(h.focus_id(), Some(id));
    assert!(!h.events.lock().unwrap().popup_done.is_empty());
    let other = h.request(Request::Create(true));
    h.request(Request::Popup(other, 10, 10, Some(serial)));
    assert!(!h.state.popups.is_grabbed());
    assert_eq!(h.focus_id(), Some(other));
}

#[test]
fn popup_lifetimes_end_with_owner_or_workspace_and_seat_changes() {
    for phase in 0..7 {
        let mut h = Harness::new();
        let id = h.request(Request::Create(true));
        point_at_window(&mut h, id);
        let serial = menu_serial(&mut h);
        h.request(Request::Popup(id, 10, 10, Some(serial)));
        match phase {
            0 => h.state.switch_workspace(1),
            1 => {
                h.request(Request::Unmap(id));
            }
            2 => {
                h.request(Request::Destroy(id));
            }
            3 => h.state.suspend_shortcuts(),
            4 => h.state.move_to_workspace(1),
            5 => h.state.begin_internal_lock(),
            _ => h.state.execute_action(crate::input::Action::Help),
        }
        h.request(Request::Sync);
        assert!(!h.state.popups.is_grabbed(), "phase={phase}");
        assert!(!h.state.seat.get_keyboard().unwrap().is_grabbed());
        assert!(!h.state.seat.get_pointer().unwrap().is_grabbed());
        assert!(
            !h.events.lock().unwrap().popup_done.is_empty(),
            "phase={phase}"
        );
    }
}

#[test]
fn popup_projection_updates_stationary_pointer_and_stays_idle_when_unchanged() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    point_at_window(&mut h, id);
    let position = h.state.pointer_location;
    let serial = menu_serial(&mut h);
    let popup = h.request(Request::Popup(id, 19, 19, Some(serial)));
    assert_eq!(
        h.state
            .seat
            .get_pointer()
            .unwrap()
            .current_focus()
            .unwrap()
            .id()
            .protocol_id(),
        popup
    );
    assert_eq!(
        h.events.lock().unwrap().pointer_positions.last(),
        Some(&(0.0, 0.0))
    );
    h.request(Request::RepositionPopup(popup, 40, 20, 7));
    assert_eq!(h.state.pointer_location, position);
    assert_eq!(
        h.state
            .seat
            .get_pointer()
            .unwrap()
            .current_focus()
            .unwrap()
            .id()
            .protocol_id(),
        id
    );
    h.request(Request::DestroyPopup(popup));
    let events = h.events.lock().unwrap().pointer_positions.len();
    for _ in 0..5 {
        h.request(Request::Sync);
    }
    assert_eq!(h.events.lock().unwrap().pointer_positions.len(), events);
    h.state.execute_action(crate::input::Action::Help);
    h.state.execute_action(crate::input::Action::EndMode);
    h.request(Request::Sync); // Receive the fresh pointer-enter serial before setting its cursor.
    h.request(Request::NamedCursor(
        wp_cursor_shape_device_v1::Shape::Text,
        None,
    ));
    assert_eq!(
        h.state.effective_cursor(),
        CursorImageStatus::Named(CursorIcon::Text)
    );
}

#[test]
fn pointer_projection_is_suspended_until_input_resumes() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    point_at_window(&mut h, id);
    h.state.suspend_shortcuts();
    h.request(Request::Sync);
    assert!(
        h.state
            .seat
            .get_pointer()
            .unwrap()
            .current_focus()
            .is_none()
    );
    h.state.resume_input();
    h.request(Request::Sync);
    assert_eq!(
        h.state
            .seat
            .get_pointer()
            .unwrap()
            .current_focus()
            .unwrap()
            .id()
            .protocol_id(),
        id
    );
}

#[test]
fn virtual_keyboard_delivered_serial_can_open_a_keyboard_menu() {
    let mut config = LingxiConfig::default();
    config.input_method.trusted_executables = vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    ];
    let mut h = Harness::with_config(config);
    let id = h.request(Request::Create(true));
    h.request(Request::VirtualKeys(vec![(68, 1), (68, 0)]));
    let serial = h.events.lock().unwrap().input_serial;
    assert!(h.events.lock().unwrap().keys.contains(&(68, true)));
    let popup = h.request(Request::Popup(id, 20, 20, Some(serial)));
    assert!(h.state.popups.is_grabbed());
    assert_eq!(h.focus_id(), Some(popup));
    h.request(Request::DestroyPopup(popup));
    assert_eq!(h.focus_id(), Some(id));
}

#[test]
fn layer_shell_popup_parent_is_attached_before_configuration_and_grabbing() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let layer = h.request(Request::CreateLayer(-1, true));
    h.state.pointer_location = (20.0, 20.0).into();
    motion(&mut h, 0.0, 0.0);
    h.request(Request::Sync);
    let serial = menu_serial(&mut h);
    let popup = h.request(Request::Popup(layer, 10, 10, Some(serial)));
    assert_eq!(h.focus_id(), Some(popup));
    assert!(h.state.popups.is_grabbed());
    h.request(Request::DestroyLayer(layer));
    assert!(!h.state.popups.is_grabbed());
    assert_eq!(h.focus_id(), Some(id));
}

#[test]
#[ignore = "requires existing Feibai executable; uses isolated profile and socket"]
fn feibai_cursor_popup_suspends_composition_and_restores_chinese_input() {
    let (mut h, _trial) = start_independent_feibai();
    let id = h.request(Request::Create(true));
    spin_until(&mut h, |h| !h.events.lock().unwrap().text_focus.is_empty());
    h.request(Request::Text(true));
    spin_until(&mut h, |h| h.state.input_method_active());
    type_nihao(&mut h);
    spin_until(&mut h, |h| h.state.input_popup_location().is_some());
    point_at_window(&mut h, id);
    let serial = menu_serial(&mut h);
    let popup = h.request(Request::Popup(id, 20, 20, Some(serial)));
    assert!(h.state.popups.is_grabbed());
    assert!(!h.state.input_method_active());
    assert!(h.state.input_popup_location().is_none());
    h.request(Request::DestroyPopup(popup));
    spin_until(&mut h, |h| {
        h.state
            .seat
            .get_keyboard()
            .unwrap()
            .with_grab(|_, grab| {
                grab.is::<smithay::wayland::input_method::InputMethodKeyboardGrab>()
            })
            .unwrap_or(false)
    });
    type_nihao(&mut h);
    spin_until(&mut h, |h| h.state.input_popup_location().is_some());
    tap(&mut h, 57);
    spin_until(&mut h, |h| {
        h.events
            .lock()
            .unwrap()
            .commits
            .iter()
            .any(|text| text == "你好")
    });
    h.events.lock().unwrap().keys.clear();
    tap(&mut h, 68);
    spin_until(&mut h, |h| {
        h.events.lock().unwrap().keys.contains(&(68, false))
    });
    let virtual_serial = h.events.lock().unwrap().input_serial;
    let popup = h.request(Request::Popup(id, 20, 20, Some(virtual_serial)));
    assert_eq!(h.focus_id(), Some(popup));
    h.request(Request::DestroyPopup(popup));
}

#[test]
#[ignore = "requires readable render node; never acquires a display or seat"]
fn n100_cursor_popup_gpu_matches_scaled_hotspots_and_popup_pointer_coordinates() {
    use smithay::{
        backend::{
            allocator::{Fourcc, gbm::GbmDevice},
            egl::{EGLContext, EGLDisplay},
            renderer::{
                Bind, Offscreen,
                damage::OutputDamageTracker,
                element::{Element, Id},
                gles::{GlesRenderer, GlesTexture},
            },
        },
        utils::DeviceFd,
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .unwrap();
    let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).unwrap();
    let display = unsafe { EGLDisplay::new(gbm) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    let mut renderer = unsafe { GlesRenderer::new(context) }.unwrap();
    let shaders = crate::renderer::shaders::LingxiShaders::compile(&mut renderer);
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.request(Request::Geometry(id, 12, 8, 40, 40));
    point_at_window(&mut h, id);
    h.request(Request::CursorSurface(5, 7, 2));
    let cursor = match h.state.effective_cursor() {
        CursorImageStatus::Surface(surface) => surface,
        _ => panic!("cursor surface missing"),
    };
    let output = h.state.space.outputs().next().unwrap().clone();
    let elements =
        crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &output, true);
    let cursor_id = Id::from_wayland_resource(&cursor);
    let drawn = elements
        .iter()
        .find(|element| element.id() == &cursor_id)
        .unwrap()
        .geometry(1.0.into());
    assert_eq!(drawn.loc.x, h.state.pointer_location.x as i32 - 5);
    assert_eq!(drawn.loc.y, h.state.pointer_location.y as i32 - 7);
    assert_eq!(drawn.size, (32, 32).into());
    let mut target: GlesTexture = renderer
        .create_buffer(Fourcc::Argb8888, (1280, 720).into())
        .unwrap();
    let mut tracker = OutputDamageTracker::from_output(&output);
    {
        let mut framebuffer = renderer.bind(&mut target).unwrap();
        tracker
            .render_output(
                &mut renderer,
                &mut framebuffer,
                0,
                &elements,
                [0.0, 0.0, 0.0, 1.0],
            )
            .unwrap()
            .sync
            .wait()
            .unwrap();
    }
    let unchanged =
        crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &output, true);
    {
        let mut framebuffer = renderer.bind(&mut target).unwrap();
        assert!(
            tracker
                .render_output(
                    &mut renderer,
                    &mut framebuffer,
                    1,
                    &unchanged,
                    [0.0, 0.0, 0.0, 1.0]
                )
                .unwrap()
                .damage
                .is_none()
        );
    }
    let position = h.state.pointer_location;
    h.state.needs_render = false;
    h.request(Request::CursorHotspot(9, 3));
    assert!(h.state.needs_render);
    assert_eq!(h.state.pointer_location, position);
    let moved =
        crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &output, true);
    let moved_cursor = moved
        .iter()
        .find(|element| element.id() == &cursor_id)
        .unwrap()
        .geometry(1.0.into());
    assert_eq!(moved_cursor.loc.x, position.x as i32 - 9);
    assert_eq!(moved_cursor.loc.y, position.y as i32 - 3);
    crate::renderer::scene::send_frames(&h.state, &output);
    h.request(Request::Sync);
    assert!(
        h.events
            .lock()
            .unwrap()
            .cursor_frames
            .contains(&cursor.id().protocol_id())
    );
    h.request(Request::HideCursor);
    let elements =
        crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &output, true);
    assert!(!elements.iter().any(|element| element.id() == &cursor_id));
    let root = h.window(id).toplevel().unwrap().wl_surface().clone();
    let serial = menu_serial(&mut h);
    let popup = h.request(Request::Popup(id, 20, 20, Some(serial)));
    let surface = popup_surface(&h, &root, popup);
    let popup_id = Id::from_wayland_resource(&surface);
    let elements =
        crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &output, true);
    let drawn = elements
        .iter()
        .find(|element| element.id() == &popup_id)
        .unwrap()
        .geometry(1.0.into());
    let target: smithay::utils::Point<f64, smithay::utils::Logical> =
        (f64::from(drawn.loc.x) + 10.0, f64::from(drawn.loc.y) + 8.0).into();
    let delta = target - h.state.pointer_location;
    motion(&mut h, delta.x, delta.y);
    h.request(Request::Sync);
    assert_eq!(
        h.events.lock().unwrap().pointer_positions.last(),
        Some(&(10.0, 8.0))
    );
}
