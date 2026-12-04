use super::*;
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::utils::{Rectangle, Transform};

pub(super) fn output(name: &str, location: (i32, i32), size: (i32, i32)) -> Output {
    let output = Output::new(
        name.into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "test".into(),
            model: name.into(),
        },
    );
    let mode = Mode {
        size: size.into(),
        refresh: 60_000,
    };
    output.change_current_state(
        Some(mode),
        Some(Transform::Normal),
        Some(Scale::Integer(1)),
        Some(location.into()),
    );
    output.set_preferred(mode);
    output
}

#[test]
fn disconnected_output_preserves_windows_and_callbacks_and_allows_a_racing_bind() {
    let mut h = Harness::new();
    let window = h.request(Request::Create(true));
    let stable_window = h.state.window_id(&h.window(window));
    let stable_output = h.state.outputs.id("test");
    let old_global = h.global_names["wl_output"];
    h.state.reconcile_outputs(Vec::new());
    h.request(Request::Sync);
    assert!(
        h.events
            .lock()
            .unwrap()
            .registry_removed
            .contains(&old_global)
    );
    assert!(h.state.primary_output().is_none());
    assert_eq!(h.focus_id(), None);
    assert_eq!(h.state.window_id(&h.window(window)), stable_window);
    assert!(h.state.is_mapped(&h.window(window)));
    assert!(!h.state.shutdown_requested);
    // Disable keeps the global bindable during its grace period. A real bind
    // plus roundtrips would fail the test if the server killed this client.
    h.request(Request::BindOutput(old_global));
    h.request(Request::FrameOnly(window));
    assert!(h.events.lock().unwrap().cursor_frames.is_empty());
    let connected = output("test", (0, 0), (1024, 768));
    h.state
        .reconcile_outputs(vec![("test".into(), connected.clone())]);
    assert_eq!(h.state.outputs.id("test"), stable_output);
    assert_eq!(h.state.window_id(&h.window(window)), stable_window);
    assert_eq!(h.focus_id(), Some(window));
    assert_eq!(crate::renderer::scene::send_frames(&h.state, &connected), 1);
    h.request(Request::Sync);
    assert_eq!(h.events.lock().unwrap().cursor_frames, vec![window]);
    assert!(
        h.events
            .lock()
            .unwrap()
            .registry_added
            .iter()
            .any(|(name, interface)| *name != old_global && interface == "wl_output")
    );
    h.state.outputs.collect(
        &h.state.display_handle,
        Instant::now() + Duration::from_secs(6),
    );
    assert_eq!(h.state.outputs.deadline(), None);
    h.request(Request::Sync);
    h.state.validate_model().unwrap();
}

#[test]
fn retained_output_does_not_publish_another_global_and_primary_survives_reordering() {
    let mut h = Harness::new();
    let first = h.state.primary_output().unwrap().clone();
    let second = output("second", (1280, 0), (800, 600));
    h.state.reconcile_outputs(vec![
        ("test".into(), first.clone()),
        ("second".into(), second.clone()),
    ]);
    h.request(Request::Sync);
    let before = h.events.lock().unwrap().registry_added.len();
    h.state.reconcile_outputs(vec![
        ("second".into(), second.clone()),
        ("test".into(), first.clone()),
    ]);
    h.request(Request::Sync);
    assert_eq!(h.events.lock().unwrap().registry_added.len(), before);
    assert_eq!(h.state.primary_output(), Some(&first));
    h.state
        .reconcile_outputs(vec![("second".into(), second.clone())]);
    assert_eq!(h.state.primary_output(), Some(&second));
}

#[test]
fn nonzero_primary_origin_is_used_for_tiling_fullscreen_and_absolute_input() {
    let mut h = Harness::new();
    let connected = output("offset", (-800, 240), (800, 600));
    h.state
        .reconcile_outputs(vec![("offset".into(), connected)]);
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    let target = h.state.animations.get_target(&window).unwrap();
    assert!(target.x >= -800.0 && target.y >= 240.0);
    assert!(target.x + target.width <= 0.0);
    h.state.set_fullscreen(&window, true);
    h.request(Request::Sync);
    h.request(Request::Map(id));
    let full = h.state.animations.get_target(&window).unwrap();
    assert_eq!(
        (full.x, full.y, full.width, full.height),
        (-800.0, 240.0, 800.0, 600.0)
    );
    use smithay::backend::input::InputEvent;
    h.state
        .handle_input::<super::super::test_input::TestBackend>(InputEvent::PointerMotionAbsolute {
            event: super::super::test_input::TestAbsoluteMotion { x: 0.5, y: 0.5 },
        });
    assert_eq!(h.state.pointer_location, (-400.0, 540.0).into());
}

#[test]
fn pointer_projection_uses_output_union_and_supports_negative_origins() {
    use super::super::outputs::project_pointer;
    let areas = [
        Rectangle::new((-1000, 0).into(), (800, 600).into()),
        Rectangle::new((200, 100).into(), (800, 600).into()),
    ];
    assert_eq!(
        project_pointer((-500.0, 100.0).into(), areas),
        Some((-500.0, 100.0).into())
    );
    assert_eq!(
        project_pointer((0.0, 300.0).into(), areas),
        Some((200.0, 300.0).into())
    );
    assert_eq!(
        project_pointer((3000.0, -100.0).into(), areas),
        Some((999.0, 100.0).into())
    );
    assert_eq!(project_pointer((0.0, 0.0).into(), []), None);
}

#[test]
fn hidden_floating_windows_and_layout_identity_survive_disconnect_and_smaller_reconnect() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    h.state.toggle_floating();
    h.state.set_floating_geo(
        &window,
        crate::layout::WindowGeometry {
            x: 1100.0,
            y: 650.0,
            width: 900.0,
            height: 500.0,
        },
        false,
    );
    let identity = h.state.window_id(&window);
    h.state.switch_workspace(1);
    let hidden = h.request(Request::Create(true));
    let hidden_id = h.state.window_id(&h.window(hidden));
    h.state.reconcile_outputs(Vec::new());
    assert_eq!(h.state.active_workspace, 1);
    assert_eq!(h.state.window_id(&window), identity);
    let connected = output("test", (0, 0), (640, 480));
    h.state.reconcile_outputs(vec![("test".into(), connected)]);
    assert_eq!(h.state.window_id(&h.window(hidden)), hidden_id);
    h.state.switch_workspace(0);
    let geo = h.state.floating_geo(&window).unwrap();
    assert!(
        geo.x >= 0.0 && geo.y >= 0.0 && geo.x + geo.width <= 640.0 && geo.y + geo.height <= 480.0
    );
    assert_eq!(h.state.window_id(&window), identity);
    h.state.validate_model().unwrap();
}

#[test]
fn output_removal_closes_layers_and_releases_exclusive_keyboard_focus() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.request(Request::CreateLayer(40, true));
    assert!(!h.events.lock().unwrap().keyboard_focus.is_empty());
    let old = h.state.primary_output().unwrap().clone();
    h.state.reconcile_outputs(Vec::new());
    h.request(Request::Sync);
    assert_eq!(h.events.lock().unwrap().layer_closed.len(), 1);
    assert_eq!(
        smithay::desktop::layer_map_for_output(&old)
            .layers()
            .count(),
        0
    );
    assert_eq!(h.focus_id(), None);
    h.state.validate_model().unwrap();
}
