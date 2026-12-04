//! Protocol-level regression cases; all clients and outputs are isolated.
use super::*;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;

fn float(h: &mut Harness, id: u32, x: f64, y: f64) {
    let window = h.window(id);
    h.state.set_window_floating(&window, true, true);
    h.state.set_floating_geo(
        &window,
        WindowGeometry {
            x,
            y,
            width: 200.0,
            height: 160.0,
        },
        false,
    );
}
fn focus(h: &mut Harness, id: u32) {
    let surface = h.window(id).toplevel().unwrap().wl_surface().clone();
    h.state.set_keyboard_focus_with_selection(
        Some(surface),
        smithay::utils::SERIAL_COUNTER.next_serial(),
    );
}
fn point(h: &mut Harness, id: u32) {
    let loc = h.state.window_surface_origin(&h.window(id)).unwrap();
    let delta = loc.to_f64() + Point::from((20.0, 20.0)) - h.state.pointer_location;
    motion(h, delta.x, delta.y);
    h.request(Request::Sync);
}

#[test]
fn floating_geometry_survives_tiling_unmap_and_output_replacement() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    float(&mut h, id, 350.0, 220.0);
    let original = h.state.floating_geo(&window).unwrap();
    h.state.toggle_floating();
    assert!(h.state.is_tiled_window(&window));
    h.state.toggle_floating();
    assert_eq!(h.state.floating_geo(&window), Some(original));
    h.request(Request::Unmap(id));
    h.request(Request::Map(id));
    assert!(h.state.is_floating(&window));
    assert_eq!(h.state.floating_geo(&window), Some(original));
    h.state.toggle_floating();
    let smaller = super::output_lifecycle::output("test", (-400, 100), (400, 300));
    h.state.reconcile_outputs(vec![("test".into(), smaller)]);
    focus(&mut h, id);
    h.state.toggle_floating();
    let geo = h.state.floating_geo(&window).unwrap();
    assert!(
        geo.x >= -400.0
            && geo.y >= 100.0
            && geo.x + geo.width <= 0.0
            && geo.y + geo.height <= 400.0
    );
    h.state.validate_model().unwrap();
}

#[test]
fn initial_dialog_uses_parent_output_workspace_and_does_not_take_a_tile() {
    let mut h = Harness::new();
    let parent = h.request(Request::Create(true));
    let before = h.state.tiled_geometry(&h.window(parent));
    let child = h.request(Request::Create(false));
    h.request(Request::Parent(child, Some(parent)));
    h.state.switch_workspace(1);
    h.request(Request::Map(child));
    assert_eq!(h.state.workspace_of(&h.window(child)), Some(0));
    assert!(h.state.is_floating(&h.window(child)));
    assert_eq!(h.focus_id(), None);
    h.state.switch_workspace(0);
    assert_eq!(h.state.tiled_geometry(&h.window(parent)), before);
    focus(&mut h, parent);
    h.state.raise_window(&h.window(parent));
    let visible = h.state.visible_windows();
    assert!(
        visible.iter().position(|w| w == &h.window(child)).unwrap()
            < visible.iter().position(|w| w == &h.window(parent)).unwrap()
    );
    h.state.validate_model().unwrap();
}

#[test]
fn fixed_size_window_floats_and_late_parent_preserves_explicit_tiling() {
    let mut h = Harness::new();
    let parent = h.request(Request::Create(true));
    let fixed = h.request(Request::Create(false));
    h.request(Request::Limits(fixed, 180, 120, 180, 120));
    h.request(Request::Map(fixed));
    let geo = h.state.floating_geo(&h.window(fixed)).unwrap();
    assert_eq!((geo.width, geo.height), (180.0, 120.0));
    let child = h.request(Request::Create(true));
    h.state.toggle_floating();
    h.state.toggle_floating();
    h.request(Request::Parent(child, Some(parent)));
    assert!(h.state.is_tiled_window(&h.window(child)));
    h.state.validate_model().unwrap();
}

#[test]
fn parent_hide_remap_destroy_and_family_move_have_no_orphan_focus() {
    let mut h = Harness::new();
    let parent = h.request(Request::Create(true));
    let child = h.request(Request::Create(false));
    h.request(Request::Parent(child, Some(parent)));
    h.request(Request::Map(child));
    focus(&mut h, child);
    h.request(Request::Unmap(parent));
    assert!(!h.state.is_visible(&h.window(child)));
    assert_eq!(h.focus_id(), None);
    h.request(Request::Map(parent));
    assert!(h.state.is_visible(&h.window(child)));
    focus(&mut h, parent);
    h.state.move_to_workspace(1);
    assert_eq!(h.state.workspace_of(&h.window(child)), Some(1));
    h.state.switch_workspace(1);
    h.request(Request::Destroy(parent));
    assert!(h.state.is_visible(&h.window(child)));
    assert!(
        h.state
            .window_policy(&h.window(child))
            .unwrap()
            .parent
            .is_none()
    );
    h.state.validate_model().unwrap();
}

#[test]
fn capabilities_and_tiled_resizing_maximized_states_match_real_behavior() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.request(Request::Map(id));
    let caps = h
        .events
        .lock()
        .unwrap()
        .capabilities
        .last()
        .unwrap()
        .clone();
    assert_eq!(caps.len(), 2);
    assert!(caps.contains(&2) && caps.contains(&3));
    let top = h.window(id).toplevel().unwrap().clone();
    for state in [
        State::TiledLeft,
        State::TiledRight,
        State::TiledTop,
        State::TiledBottom,
    ] {
        assert!(top.current_state().states.contains(state));
    }
    float(&mut h, id, 300.0, 200.0);
    let original = h.state.floating_geo(&h.window(id));
    h.request(Request::CreateLayer(40, false));
    h.request(Request::Maximize(id, true));
    h.request(Request::Map(id));
    assert!(h.state.is_window_maximized(&h.window(id)));
    let max = h.state.animations.get_target(&h.window(id)).unwrap();
    assert_eq!(
        (max.x, max.y, max.width, max.height),
        (10.0, 50.0, 1260.0, 660.0)
    );
    h.state.set_fullscreen(&h.window(id), true);
    h.request(Request::Sync);
    h.request(Request::Map(id));
    let full = h.state.animations.get_target(&h.window(id)).unwrap();
    assert_eq!(
        (full.x, full.y, full.width, full.height),
        (0.0, 0.0, 1280.0, 720.0)
    );
    h.state.set_fullscreen(&h.window(id), false);
    h.request(Request::Sync);
    h.request(Request::Map(id));
    assert!(h.state.is_window_maximized(&h.window(id)));
    h.request(Request::Maximize(id, false));
    h.request(Request::Map(id));
    assert_eq!(h.state.floating_geo(&h.window(id)), original);
    h.state.validate_model().unwrap();
}

#[test]
fn native_move_delivers_release_and_rejects_wrong_serial_or_window() {
    let mut h = Harness::new();
    let a = h.request(Request::Create(true));
    float(&mut h, a, 200.0, 160.0);
    let b = h.request(Request::Create(true));
    point(&mut h, a);
    button(&mut h, 0x110, true);
    h.request(Request::Sync);
    h.request(Request::NativeGesture(a, None, Some(0)));
    assert!(h.state.controls.gesture.is_none());
    h.request(Request::NativeGesture(b, None, None));
    assert!(h.state.controls.gesture.is_none());
    h.request(Request::NativeGesture(a, None, None));
    assert!(h.state.controls.gesture.is_some());
    motion(&mut h, 60.0, 30.0);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    let geo = h.state.floating_geo(&h.window(a)).unwrap();
    assert_eq!((geo.x, geo.y), (260.0, 190.0));
    assert!(h.state.controls.gesture.is_none());
    assert!(!h.state.seat.get_pointer().unwrap().is_grabbed());
    assert!(h.events.lock().unwrap().buttons.contains(&(0x110, false)));
    h.request(Request::NativeGesture(a, None, None));
    assert!(h.state.controls.gesture.is_none());
    h.state.validate_model().unwrap();
}

#[test]
fn native_single_edge_resize_restores_on_cancel_and_clears_resizing() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    float(&mut h, id, 200.0, 160.0);
    let original = h.state.floating_geo(&h.window(id)).unwrap();
    point(&mut h, id);
    button(&mut h, 0x110, true);
    h.request(Request::Sync);
    h.request(Request::NativeGesture(
        id,
        Some(xdg_toplevel::ResizeEdge::Right),
        None,
    ));
    h.request(Request::Map(id));
    assert!(
        h.window(id)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Resizing)
    );
    motion(&mut h, 40.0, 70.0);
    let geo = h.state.floating_geo(&h.window(id)).unwrap();
    assert_eq!(
        (geo.width, geo.height),
        (original.width + 40.0, original.height)
    );
    h.state.cancel_pointer_gesture();
    h.request(Request::Sync);
    h.request(Request::Map(id));
    assert_eq!(h.state.floating_geo(&h.window(id)), Some(original));
    assert!(
        !h.window(id)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Resizing)
    );
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert_eq!(
        h.events
            .lock()
            .unwrap()
            .buttons
            .iter()
            .filter(|event| **event == (0x110, false))
            .count(),
        1
    );
    h.state.validate_model().unwrap();
}

#[test]
fn activation_of_hidden_existing_window_switches_workspace_and_token_is_one_shot() {
    let mut h = Harness::new();
    let target = h.request(Request::Create(true));
    h.state.switch_workspace(1);
    let source = h.request(Request::Create(true));
    point(&mut h, source);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    let serial = h.events.lock().unwrap().input_serial;
    h.request(Request::ActivationToken(Some(source), Some(serial)));
    h.request(Request::Activate(target));
    assert_eq!(h.state.active_workspace, 0);
    assert_eq!(h.focus_id(), Some(target));
    h.state.switch_workspace(1);
    h.request(Request::Activate(target));
    assert_eq!(h.state.active_workspace, 1);
    h.state.validate_model().unwrap();
}

#[test]
fn activation_rejects_missing_or_wrong_provenance_and_lock_replays() {
    let mut h = Harness::new();
    let target = h.request(Request::Create(true));
    h.state.switch_workspace(1);
    let source = h.request(Request::Create(true));
    for serial in [None, Some(0)] {
        h.request(Request::ActivationToken(Some(source), serial));
        h.request(Request::Activate(target));
        assert_eq!(h.state.active_workspace, 1);
        assert_eq!(h.focus_id(), Some(source));
    }
    point(&mut h, source);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    let serial = h.events.lock().unwrap().input_serial;
    h.request(Request::ActivationToken(Some(target), Some(serial)));
    h.request(Request::Activate(target));
    assert_eq!(h.state.active_workspace, 1);
    h.request(Request::ActivationToken(Some(source), Some(serial)));
    h.state.begin_internal_lock();
    h.request(Request::Activate(target));
    let (sender, receiver) = mpsc::channel();
    h.state.auth_pending = Some(receiver);
    sender.send(Ok(())).unwrap();
    h.state.poll_authentication();
    h.request(Request::Activate(target));
    assert_eq!(h.state.active_workspace, 1);
    h.state.validate_model().unwrap();
}

#[test]
fn activation_before_map_uses_placement_and_expired_external_token_is_ignored() {
    use smithay::wayland::xdg_activation::{XdgActivationHandler, XdgActivationTokenData};
    let mut h = Harness::new();
    let target = h.request(Request::Create(false));
    h.state.switch_workspace(1);
    let source = h.request(Request::Create(true));
    point(&mut h, source);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    let serial = h.events.lock().unwrap().input_serial;
    h.request(Request::ActivationToken(Some(source), Some(serial)));
    h.request(Request::Activate(target));
    assert_eq!(h.state.active_workspace, 1);
    h.request(Request::Map(target));
    assert_eq!(h.state.active_workspace, 0);
    assert_eq!(h.focus_id(), Some(target));
    h.state.switch_workspace(1);
    let data = XdgActivationTokenData {
        timestamp: Instant::now() - Duration::from_secs(6),
        ..Default::default()
    };
    let (token, data) = h.state.activation_state.create_external_token(data.clone());
    let token = token.clone();
    let data = data.clone();
    let surface = h.window(target).toplevel().unwrap().wl_surface().clone();
    h.state.request_activation(token.clone(), data, surface);
    assert_eq!(h.state.active_workspace, 1);
    assert!(h.state.activation_state.data_for_token(&token).is_none());
    h.state.validate_model().unwrap();
}

#[test]
fn initial_fullscreen_dialog_rehomes_intent_and_family_cross_output_move() {
    let mut h = Harness::new();
    let first = h.state.primary_output().unwrap().clone();
    let second = super::output_lifecycle::output("second", (1280, 0), (800, 600));
    h.state.reconcile_outputs(vec![
        ("test".into(), first.clone()),
        ("second".into(), second.clone()),
    ]);
    h.state
        .restore_output_focus(h.state.outputs.output_id(&second).unwrap());
    let parent = h.request(Request::Create(true));
    h.state.switch_workspace(1);
    h.state
        .restore_output_focus(h.state.outputs.output_id(&first).unwrap());
    let child = h.request(Request::Create(false));
    h.request(Request::Fullscreen(child, None));
    h.request(Request::Parent(child, Some(parent)));
    h.request(Request::Map(child));
    assert_eq!(h.state.workspace_of(&h.window(child)), Some(0));
    assert_eq!(h.state.output_for_window(&h.window(child)), Some(&second));
    h.state.switch_workspace(0);
    h.request(Request::Sync);
    h.request(Request::Map(child));
    assert!(h.state.is_window_fullscreen(&h.window(child)));
    h.state.move_window_to_output(
        &h.window(parent),
        h.state.outputs.output_id(&first).unwrap(),
        false,
    );
    assert_eq!(h.state.output_for_window(&h.window(child)), Some(&first));
    h.state.validate_model().unwrap();
}

#[test]
fn unmap_cancels_native_resize_and_remap_does_not_keep_resizing() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    float(&mut h, id, 200.0, 160.0);
    point(&mut h, id);
    button(&mut h, 0x110, true);
    h.request(Request::Sync);
    h.request(Request::NativeGesture(
        id,
        Some(xdg_toplevel::ResizeEdge::BottomRight),
        None,
    ));
    h.request(Request::Map(id));
    h.request(Request::Unmap(id));
    assert!(h.state.controls.gesture.is_none());
    assert!(!h.state.seat.get_pointer().unwrap().is_grabbed());
    button(&mut h, 0x110, false);
    h.request(Request::Map(id));
    h.request(Request::Map(id));
    assert!(
        !h.window(id)
            .toplevel()
            .unwrap()
            .current_state()
            .states
            .contains(State::Resizing)
    );
    h.state.validate_model().unwrap();
}

#[test]
fn activation_tokens_are_bounded_and_seat_resume_cannot_replay_old_credentials() {
    let mut h = Harness::new();
    let target = h.request(Request::Create(true));
    h.state.switch_workspace(1);
    let source = h.request(Request::Create(true));
    point(&mut h, source);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    let serial = h.events.lock().unwrap().input_serial;
    h.request(Request::ActivationToken(Some(source), Some(serial)));
    h.state.suspend_shortcuts();
    h.state.resume_input();
    h.request(Request::Activate(target));
    assert_eq!(h.state.active_workspace, 1);
    for _ in 0..80 {
        h.state.launch_activation_token();
    }
    assert_eq!(h.state.activation_state.tokens().count(), 64);
    h.state.begin_internal_lock();
    assert_eq!(h.state.activation_state.tokens().count(), 0);
    h.state.validate_model().unwrap();
}

#[test]
fn pending_child_follows_parent_and_explicit_child_moves_remain_recoverable() {
    let mut h = Harness::new();
    let parent = h.request(Request::Create(true));
    let child = h.request(Request::Create(false));
    h.request(Request::Parent(child, Some(parent)));
    focus(&mut h, parent);
    h.state.move_to_workspace(1);
    assert_eq!(h.state.workspace_of(&h.window(child)), Some(1));
    assert!(!h.state.is_tiled_window(&h.window(child)));
    h.state.switch_workspace(1);
    h.request(Request::Map(child));
    let first = h.state.primary_output().unwrap().clone();
    let second = super::output_lifecycle::output("second", (1280, 0), (800, 600));
    h.state.reconcile_outputs(vec![
        ("test".into(), first),
        ("second".into(), second.clone()),
    ]);
    h.state.move_window_to_output(
        &h.window(child),
        h.state.outputs.output_id(&second).unwrap(),
        false,
    );
    assert!(h.state.is_visible(&h.window(child)));
    h.state.move_window_to_workspace(&h.window(child), 2);
    h.state.switch_workspace(2);
    focus(&mut h, child);
    assert!(h.state.is_visible(&h.window(child)));
    h.request(Request::Unmap(parent));
    assert!(!h.state.is_visible(&h.window(child)));
    assert_eq!(h.focus_id(), None);
    h.request(Request::Map(parent));
    assert!(h.state.is_visible(&h.window(child)));
    let geo = h.state.floating_geo(&h.window(child)).unwrap();
    assert_eq!(
        h.state.space.element_location(&h.window(child)).unwrap(),
        (geo.x as i32, geo.y as i32).into()
    );
    h.state.validate_model().unwrap();
}

#[test]
fn acknowledged_maximize_commits_and_unchanged_layout_do_not_reconfigure_clients() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    h.request(Request::Maximize(id, true));
    h.request(Request::Map(id));
    assert!(h.state.is_window_maximized(&h.window(id)));
    h.events.lock().unwrap().toplevel_states.clear();
    for _ in 0..6 {
        h.request(Request::Map(id));
        h.request(Request::FrameOnly(id));
        h.state.relayout();
        h.request(Request::Sync);
    }
    assert!(
        h.events.lock().unwrap().toplevel_states.is_empty(),
        "unchanged maximized content must not trigger configure/ack/commit feedback"
    );
    h.state.validate_model().unwrap();
}

#[test]
fn super_mouse_gestures_resolve_render_subsurface_to_owning_toplevel() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    float(&mut h, id, 200.0, 160.0);
    let child = h.request(Request::Subsurface(id));
    let point = |h: &mut Harness| {
        let origin = h
            .state
            .window_surface_origin(&h.window(id))
            .unwrap()
            .to_f64();
        let target = origin + Point::from((28.0, 28.0));
        let delta = target - h.state.pointer_location;
        motion(h, delta.x, delta.y);
        h.request(Request::Sync);
        assert_eq!(
            h.state.surface_under(target).unwrap().0.id().protocol_id(),
            child
        );
    };
    point(&mut h);
    h.events.lock().unwrap().buttons.clear();
    key(&mut h, 125, true);
    button(&mut h, 0x110, true);
    assert!(
        h.state.controls.gesture.is_some(),
        "Super click on GPU/render subsurface must select its owning window"
    );
    motion(&mut h, 60.0, 30.0);
    button(&mut h, 0x110, false);
    key(&mut h, 125, false);
    let geo = h.state.floating_geo(&h.window(id)).unwrap();
    assert_eq!((geo.x, geo.y), (260.0, 190.0));
    point(&mut h);
    key(&mut h, 125, true);
    button(&mut h, 0x111, true);
    assert!(h.state.controls.gesture.is_some());
    motion(&mut h, -40.0, -30.0);
    button(&mut h, 0x111, false);
    key(&mut h, 125, false);
    let resized = h.state.floating_geo(&h.window(id)).unwrap();
    assert_eq!(
        (resized.width, resized.height),
        (geo.width + 40.0, geo.height + 30.0)
    );
    h.request(Request::Sync);
    assert!(
        h.events.lock().unwrap().buttons.is_empty(),
        "consumed Super gesture buttons must not reach child surface"
    );
    h.state.validate_model().unwrap();
}

#[test]
fn native_drag_from_subsurface_keeps_its_delivered_button_pair() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    float(&mut h, id, 200.0, 160.0);
    h.request(Request::Subsurface(id));
    let target = h
        .state
        .window_surface_origin(&h.window(id))
        .unwrap()
        .to_f64()
        + Point::from((28.0, 28.0));
    let delta = target - h.state.pointer_location;
    motion(&mut h, delta.x, delta.y);
    button(&mut h, 0x110, true);
    h.request(Request::Sync);
    h.request(Request::NativeGesture(id, None, None));
    assert!(
        h.state
            .controls
            .gesture
            .as_ref()
            .is_some_and(|g| g.client_initiated)
    );
    motion(&mut h, 40.0, 20.0);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert_eq!(
        h.events.lock().unwrap().buttons,
        vec![(0x110, true), (0x110, false)]
    );
    let geo = h.state.floating_geo(&h.window(id)).unwrap();
    assert_eq!((geo.x, geo.y), (240.0, 180.0));
    h.state.validate_model().unwrap();
}
