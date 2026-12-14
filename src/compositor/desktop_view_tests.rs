use super::*;
use crate::{control::Query, input::Action, renderer::scene};
use smithay::utils::SERIAL_COUNTER;

fn toggle(h: &mut Harness) {
    h.state.apply_action(Action::ToggleShowDesktop);
}
fn chord(h: &mut Harness) {
    key(h, 125, true);
    key(h, 32, true);
    key(h, 32, false);
    key(h, 125, false);
}
#[test]
fn show_desktop_shortcut_is_one_shot_preserves_layout_and_escape_does_not_restore() {
    let mut h = Harness::new();
    let a = h.request(Request::Create(true));
    let b = h.request(Request::Create(true));
    let original = h.focus_id();
    let locations: Vec<_> = [a, b]
        .iter()
        .map(|id| h.state.space.element_location(&h.window(*id)))
        .collect();
    let layout = h.state.workspaces[0]
        .layout(h.state.current_output_id())
        .unwrap()
        .layout
        .keys();
    key(&mut h, 125, true);
    key(&mut h, 32, true);
    assert!(h.state.showing_desktop());
    key(&mut h, 32, true); // repeat must not toggle back
    assert!(h.state.showing_desktop());
    key(&mut h, 32, false);
    key(&mut h, 125, false);
    assert!(h.state.focused_window().is_none());
    assert!(h.state.presented_windows().is_empty());
    assert_eq!(h.state.visible_windows().len(), 2);
    let state = h.state.control_snapshot(Query::State);
    assert_eq!(state["showing_desktop"], true);
    assert!(
        state["windows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|w| w["mapped"] == true && w["visible"] == false)
    );
    assert_eq!(
        locations,
        [a, b]
            .iter()
            .map(|id| h.state.space.element_location(&h.window(*id)))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        layout,
        h.state.workspaces[0]
            .layout(h.state.current_output_id())
            .unwrap()
            .layout
            .keys()
    );
    tap(&mut h, 1); // Escape
    assert!(h.state.showing_desktop());
    chord(&mut h);
    assert!(!h.state.showing_desktop());
    assert_eq!(h.focus_id(), original);
    chord(&mut h);
    chord(&mut h);
    assert_eq!(h.focus_id(), original);
    h.state.validate_model().unwrap();
}

#[test]
fn show_desktop_launcher_uses_super_a_and_returns_to_windows() {
    let mut h = Harness::new();
    let window = h.request(Request::Create(true));
    chord(&mut h);
    assert!(h.state.showing_desktop());
    // The harness deliberately has no listening socket, so no external program
    // is spawned. The production keyboard and launch policy still run.
    key(&mut h, 125, true);
    key(&mut h, 30, true);
    key(&mut h, 30, false);
    key(&mut h, 125, false);
    assert!(!h.state.showing_desktop());
    assert_eq!(h.focus_id(), Some(window));
    assert!(
        h.state.config.binds.iter().any(|b| b.keys == "Super+A"
            && b.action == "exec"
            && b.arg.as_deref() == Some("fuzzel"))
    );
    h.state.validate_model().unwrap();
}
#[test]
fn show_desktop_blocks_hidden_input_capture_popups_and_callbacks() {
    let mut h = Harness::new();
    let a = h.request(Request::Create(true));
    let window = h.window(a);
    let output = h.state.primary_output().unwrap().clone();
    let point = h.state.window_surface_origin(&window).unwrap().to_f64()
        + smithay::utils::Point::<f64, Logical>::from((10., 10.));
    assert!(h.state.surface_under(point).is_some());
    let source = super::super::capture::CaptureSource::Window(
        h.state.window_id(&window).unwrap(),
        window.toplevel().unwrap().wl_surface().clone(),
    );
    toggle(&mut h);
    assert!(h.state.surface_under(point).is_none());
    assert!(source.geometry(&h.state).is_none());
    let delta = point - h.state.pointer_location;
    motion(&mut h, delta.x, delta.y);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    assert!(h.state.focused_window().is_none());
    h.state.set_keyboard_focus_with_selection(
        window.toplevel().map(|t| t.wl_surface().clone()),
        SERIAL_COUNTER.next_serial(),
    );
    assert!(h.state.focused_window().is_none());
    h.request(Request::Popup(a, 10, 10, None));
    assert!(h.state.presented_windows().is_empty());
    assert!(!h.state.popups.is_grabbed());
    h.request(Request::FrameOnly(a));
    assert_eq!(scene::send_frames(&h.state, &output), 0);
    toggle(&mut h);
    assert!(source.geometry(&h.state).is_some());
    assert_eq!(scene::send_frames(&h.state, &output), 1);
    h.state.validate_model().unwrap();
}
#[test]
fn show_desktop_exits_on_map_workspace_switch_and_mru_but_not_reload_or_hotplug() {
    let mut h = Harness::new();
    let a = h.request(Request::Create(true));
    toggle(&mut h);
    let prepared = h.state.prepare_config(h.state.config.clone()).unwrap();
    h.state.apply_config(prepared);
    assert!(h.state.showing_desktop());
    h.state.output_geometry_changed();
    assert!(h.state.showing_desktop());
    assert!(h.state.focused_window().is_none());
    let b = h.request(Request::Create(true));
    assert!(!h.state.showing_desktop());
    assert_eq!(h.focus_id(), Some(b));
    toggle(&mut h);
    h.state.apply_action(Action::FocusNext);
    assert!(!h.state.showing_desktop());
    assert_eq!(h.focus_id(), Some(a));
    toggle(&mut h);
    h.state.switch_workspace(1);
    assert!(!h.state.showing_desktop());
    assert_eq!(h.state.active_workspace, 1);
    h.state.validate_model().unwrap();
}
#[test]
fn show_desktop_restores_surviving_focus_after_destroy_and_preserves_lock_boundary() {
    let mut h = Harness::new();
    let a = h.request(Request::Create(true));
    let b = h.request(Request::Create(true));
    toggle(&mut h);
    h.request(Request::Destroy(b));
    assert!(h.state.showing_desktop());
    toggle(&mut h);
    assert_eq!(h.focus_id(), Some(a));
    toggle(&mut h);
    h.state.begin_internal_lock();
    toggle(&mut h);
    assert!(h.state.locked);
    assert!(h.state.showing_desktop());
    assert!(h.state.focused_window().is_none());
    h.state.locked = false;
    toggle(&mut h);
    assert_eq!(h.focus_id(), Some(a));
    h.state.validate_model().unwrap();
}
#[test]
fn show_desktop_is_global_across_outputs_and_keeps_floating_and_fullscreen_state() {
    let mut h = Harness::new();
    let left = h.state.primary_output().unwrap().clone();
    let right = super::output_lifecycle::output("right", (1280, 0), (800, 600));
    h.state.reconcile_outputs(vec![
        ("test".into(), left.clone()),
        ("right".into(), right.clone()),
    ]);
    let a = h.request(Request::Create(true));
    h.state
        .restore_output_focus(h.state.outputs.output_id(&right).unwrap());
    let b = h.request(Request::Create(true));
    h.state.toggle_floating();
    let floating = h.state.floating_geo(&h.window(b));
    h.state.set_fullscreen(&h.window(a), true);
    h.request(Request::Sync);
    h.request(Request::Paint(a, [200, 100, 20, 255]));
    assert!(h.state.is_window_fullscreen(&h.window(a)));
    toggle(&mut h);
    assert!(h.state.presented_windows().is_empty());
    assert!(h.state.space.element_location(&h.window(a)).is_some());
    assert!(h.state.space.element_location(&h.window(b)).is_some());
    toggle(&mut h);
    assert_eq!(h.state.floating_geo(&h.window(b)), floating);
    assert!(h.state.is_window_fullscreen(&h.window(a)));
    assert_eq!(h.focus_id(), Some(b));
    h.state.validate_model().unwrap();
}
