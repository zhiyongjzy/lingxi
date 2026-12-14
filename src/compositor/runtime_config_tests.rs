//! Actual window/input/surface paths across accepted and rejected config changes.
use super::*;
use crate::{
    config::outputs::{OutputConfig, OutputTransform},
    control::Query,
};
struct Backend<'a> {
    h: &'a mut Harness,
    runtime: crate::backend::runtime::RuntimeState,
}
impl crate::backend::runtime::RuntimeData for Backend<'_> {
    fn runtime_parts(
        &mut self,
    ) -> (
        &mut LingxiState,
        &mut Display<LingxiState>,
        &mut crate::backend::runtime::RuntimeState,
    ) {
        (&mut self.h.state, &mut self.h.display, &mut self.runtime)
    }
}

fn apply(h: &mut Harness, config: LingxiConfig) {
    let prepared = h.state.prepare_config(config).unwrap();
    h.state.apply_config(prepared);
    h.request(Request::Sync);
    h.state.validate_model().unwrap();
}
#[test]
fn reload_updates_defaults_without_resetting_user_split_ratios_or_identity() {
    let mut h = Harness::new();
    let first = h.request(Request::Create(true));
    let second = h.request(Request::Create(true));
    let keys = h.layout(0).keys();
    h.state.resize_focused(90.0, 0.0);
    let before = h.layout(0).arrange_keyed(h.state.usable_area());
    let before_id = h.state.window_id(&h.window(first));
    let mut config = h.state.config.clone();
    config.layout.split_ratio = 0.8;
    apply(&mut h, config);
    assert_eq!(h.layout(0).keys(), keys);
    assert_eq!(h.layout(0).arrange_keyed(h.state.usable_area()), before);
    assert_eq!(h.layout(0).split_ratio(), 0.8);
    assert_eq!(h.state.window_id(&h.window(first)), before_id);
    assert_eq!(h.focus_id(), Some(second));
    let mut config = h.state.config.clone();
    config.general.gaps_inner = 19;
    apply(&mut h, config);
    let after = h.layout(0).arrange_keyed(h.state.usable_area());
    assert!(after[1].1.x > before[1].1.x);
    assert_eq!(h.state.control.revision, 2);
}
#[test]
fn startup_only_rejection_preserves_config_bindings_model_and_revision() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let original = h.state.config.clone();
    let bindings = h.state.keybinds.clone();
    let mut config = original.clone();
    config.general.gaps_outer = 77;
    config.input_method.trusted_executables = vec!["/usr/bin/true".into()];
    assert!(h.state.prepare_config(config).is_err());
    let mut config = original.clone();
    config.input.experimental_internal_lock = true;
    assert!(h.state.prepare_config(config).is_err());
    assert_eq!(h.state.config, original);
    assert!(Arc::ptr_eq(&h.state.keybinds, &bindings));
    assert_eq!(h.state.control.revision, 0);
    assert_eq!(h.focus_id(), Some(id));
}
#[test]
fn virtual_output_reload_is_complete_and_invalid_mode_keeps_previous_state() {
    use crate::backend::runtime::RuntimeData;
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let mut backend = Backend {
        h: &mut h,
        runtime: crate::backend::runtime::RuntimeState::default(),
    };
    let mut config = backend.h.state.config.clone();
    config.outputs = vec![OutputConfig {
        wallpaper: None,
        name: "test".into(),
        enabled: true,
        mode: None,
        scale: 1.25,
        transform: OutputTransform::Normal,
        position: Some([-500, 180]),
    }];
    backend.apply_reload(config).unwrap();
    backend.h.request(Request::Sync);
    let output = backend.h.state.space.outputs().next().unwrap().clone();
    assert_eq!(
        backend.h.state.space.output_geometry(&output).unwrap(),
        Rectangle::new((-500, 180).into(), (1024, 576).into())
    );
    let original = backend.h.state.config.clone();
    let before = backend.h.state.control_snapshot(Query::State);
    let mut invalid = original.clone();
    invalid.outputs[0].mode = Some("1920x1080@60".into());
    invalid.general.gaps_outer = 42;
    assert!(backend.apply_reload(invalid).is_err());
    assert_eq!(backend.h.state.config, original);
    assert_eq!(backend.h.state.control_snapshot(Query::State), before);
    assert_eq!(backend.h.state.control.revision, 1);
    assert_eq!(backend.h.focus_id(), Some(id));
    let mut off = original.clone();
    off.outputs[0].enabled = false;
    backend.apply_reload(off).unwrap();
    assert!(backend.h.state.space.outputs().next().is_none());
    backend.apply_reload(original).unwrap();
    backend.h.request(Request::Sync);
    assert!(backend.h.state.is_visible(&backend.h.window(id)));
    assert_eq!(backend.h.state.control.revision, 3);
}
#[test]
fn disabling_animation_finishes_an_unchanged_in_flight_target() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    h.state.animations.duration = Duration::from_secs(2);
    let target = super::super::window::AnimatedRect {
        x: 400.0,
        y: 200.0,
        width: 64.0,
        height: 64.0,
    };
    h.state.animations.retarget(&[(window.clone(), target)]);
    assert!(h.state.animations.has_active_animations());
    // Keep the layout's target identical to the running animation's target.
    h.state.set_window_floating(&window, true, true);
    h.state.set_floating_geo(
        &window,
        WindowGeometry {
            x: 400.0,
            y: 200.0,
            width: 64.0,
            height: 64.0,
        },
        false,
    );
    h.state.animations.duration = Duration::from_secs(2);
    h.state
        .animations
        .add_window(window.clone(), target, (0.0, 0.0));
    h.state.config.animations.enabled = true;
    let mut config = h.state.config.clone();
    config.animations.enabled = false;
    apply(&mut h, config);
    assert_eq!(
        h.state.animations.get_position(&window),
        Some((400, 200).into())
    );
    assert!(!h.state.animations.has_active_animations());
}
#[test]
fn held_shortcut_release_is_consumed_after_binding_removal() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.events.lock().unwrap().keys.clear();
    key(&mut h, 125, true);
    key(&mut h, 16, true);
    let mut config = h.state.config.clone();
    config.binds.retain(|bind| bind.keys != "Super+Q");
    apply(&mut h, config);
    key(&mut h, 16, false);
    key(&mut h, 125, false);
    h.request(Request::Sync);
    assert!(
        !h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .any(|(code, _)| *code == 16)
    );
    assert!(h.state.controls.consumed.is_empty());
}
#[test]
fn snapshots_do_not_invent_positions_for_unmapped_or_hidden_windows() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(false));
    assert!(h.state.control_snapshot(Query::Windows)[0]["geometry"].is_null());
    h.request(Request::Map(id));
    assert!(h.state.control_snapshot(Query::Windows)[0]["geometry"].is_object());
    h.state.switch_workspace(1);
    let snapshot = h.state.control_snapshot(Query::Windows);
    assert!(snapshot[0]["geometry"].is_null());
    assert_eq!(snapshot[0]["workspace"], 1);
    assert_eq!(
        h.state.control_snapshot(Query::State)["active_workspace"],
        2
    );
}
#[test]
fn mapped_surface_late_fractional_object_and_new_children_get_owner_scale() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let output = h.state.space.outputs().next().unwrap().clone();
    output.change_current_state(
        None,
        None,
        Some(smithay::output::Scale::Fractional(1.25)),
        None,
    );
    h.state.output_geometry_changed();
    h.request(Request::FractionalScale(id));
    assert!(
        h.events
            .lock()
            .unwrap()
            .fractional_scales
            .contains(&(id, 150))
    );
    assert!(h.events.lock().unwrap().buffer_scales.contains(&(id, 2)));
    let sub = h.request(Request::Subsurface(id));
    h.request(Request::FractionalScale(sub));
    let popup = h.request(Request::Popup(id, 10, 10, None));
    h.request(Request::FractionalScale(popup));
    for surface in [sub, popup] {
        assert!(
            h.events
                .lock()
                .unwrap()
                .fractional_scales
                .contains(&(surface, 150))
        );
    }
    let root = h.window(id).toplevel().unwrap().wl_surface().clone();
    let loc = h
        .state
        .window_surface_origin(&h.window(id))
        .unwrap()
        .to_f64();
    let delta = loc + Point::from((5.0, 5.0)) - h.state.pointer_location;
    motion(&mut h, delta.x, delta.y);
    h.request(Request::Sync);
    let cursor = h.request(Request::CursorSurface(0, 0, 1));
    h.request(Request::FractionalScale(cursor));
    assert!(
        h.events
            .lock()
            .unwrap()
            .fractional_scales
            .contains(&(cursor, 150))
    );
    output.change_current_state(None, None, Some(smithay::output::Scale::Integer(2)), None);
    h.state.output_geometry_changed();
    h.request(Request::Sync);
    for surface in [id, sub, popup, cursor] {
        assert!(
            h.events
                .lock()
                .unwrap()
                .fractional_scales
                .contains(&(surface, 240)),
            "surface {surface}"
        );
    }
    assert_eq!(h.state.surface_root(&root), root);
}
#[test]
fn mapped_surface_preferences_exclude_nested_framebuffer_flip_correction() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let output = h.state.space.outputs().next().unwrap().clone();
    let mode = output.current_mode().unwrap();
    h.state.control.capabilities = vec![crate::config::outputs::OutputCapabilities {
        key: "test".into(),
        name: "test".into(),
        modes: vec![mode],
        current: mode,
        preferred: mode,
        base_transform: smithay::utils::Transform::Flipped180,
    }];
    output.change_current_state(
        None,
        Some(smithay::utils::Transform::Flipped270),
        None,
        None,
    );
    h.state.output_geometry_changed();
    h.request(Request::Sync);
    assert!(
        h.events
            .lock()
            .unwrap()
            .buffer_transforms
            .contains(&(id, 1)),
        "surface should prefer the user's 90 degree transform"
    );
    assert!(
        !h.events
            .lock()
            .unwrap()
            .buffer_transforms
            .contains(&(id, 7)),
        "host framebuffer correction must remain internal"
    );
}

#[test]
#[ignore = "requires existing Feibai executable, isolated profile/socket"]
fn feibai_new_popup_inherits_fractional_preference_of_text_owner() {
    let (mut h, _trial) = start_independent_feibai();
    let output = h.state.space.outputs().next().unwrap().clone();
    output.change_current_state(
        None,
        None,
        Some(smithay::output::Scale::Fractional(1.25)),
        None,
    );
    h.state.output_geometry_changed();
    h.request(Request::Create(true));
    spin_until(&mut h, |h| !h.events.lock().unwrap().text_focus.is_empty());
    h.request(Request::Text(true));
    spin_until(&mut h, |h| {
        h.state.input_method_active()
            && h.state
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
    let popup = h.state.ime_popup.as_ref().unwrap().wl_surface();
    let preferred = smithay::wayland::compositor::with_states(popup, |states| {
        smithay::wayland::fractional_scale::with_fractional_scale(states, |fractional| {
            fractional.preferred_scale()
        })
    });
    assert_eq!(preferred, Some(1.25));
}
