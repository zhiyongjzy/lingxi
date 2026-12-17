//! Native session requests exercise the production input router without changing a real VT.
use super::*;
use crate::input::controls::Mode;

fn ctrl_alt(h: &mut Harness, pressed: bool) {
    key(h, 29, pressed);
    key(h, 56, pressed);
}

fn function_key(vt: u32) -> u32 {
    match vt {
        1..=10 => 58 + vt,
        11 => 87,
        12 => 88,
        _ => unreachable!(),
    }
}

#[test]
fn native_tty_chords_queue_once_and_never_reach_the_client() {
    let mut h = Harness::new();
    h.state.native_session.enable();
    h.request(Request::Create(true));
    let before = h.state.control_snapshot(crate::control::Query::Workspaces);
    ctrl_alt(&mut h, true);
    for vt in 1..=12 {
        let code = function_key(vt);
        key(&mut h, code, true);
        assert_eq!(h.state.native_session.take_request(), Some(vt as u8));
        key(&mut h, code, true);
        assert_eq!(h.state.native_session.take_request(), None);
        key(&mut h, code, false);
        assert_eq!(h.state.native_session.take_request(), None);
    }
    ctrl_alt(&mut h, false);
    h.request(Request::Sync);
    assert!(
        h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .all(|(code, _)| !(1..=12).any(|vt| function_key(vt) == *code))
    );
    assert!(h.state.controls.pressed.is_empty());
    assert!(h.state.controls.consumed.is_empty());
    assert!(h.state.controls.repeat.is_none());
    assert!(
        !h.state.input_paused,
        "only a libseat notification pauses devices"
    );
    assert_eq!(
        h.state.control_snapshot(crate::control::Query::Workspaces),
        before
    );
    let mods = h.state.seat.get_keyboard().unwrap().modifier_state();
    assert!(!mods.ctrl && !mods.alt);
}

#[test]
fn nested_backend_preserves_ctrl_alt_function_keys_for_the_client() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    ctrl_alt(&mut h, true);
    key(&mut h, 61, true);
    key(&mut h, 61, false);
    ctrl_alt(&mut h, false);
    h.request(Request::Sync);
    assert_eq!(h.state.native_session.take_request(), None);
    assert_eq!(
        h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .copied()
            .filter(|(code, _)| *code == 61)
            .collect::<Vec<_>>(),
        [(61, true), (61, false)]
    );
}

#[test]
fn native_tty_controls_precede_custom_bindings_and_modal_input() {
    let config = LingxiConfig::parse(
        "clear_default_binds=true\n[[binds]]\nkeys='Ctrl+Alt+F3'\naction='quit'\n",
    )
    .unwrap();
    let mut h = Harness::with_config(config);
    h.state.native_session.enable();
    h.request(Request::Create(true));
    ctrl_alt(&mut h, true);
    key(&mut h, 61, true);
    assert_eq!(h.state.native_session.take_request(), Some(3));
    assert_eq!(h.state.controls.mode, Mode::Normal);
    key(&mut h, 61, false);
    h.state.controls.mode = Mode::Help(0);
    key(&mut h, 61, true);
    assert_eq!(h.state.native_session.take_request(), Some(3));
    assert_eq!(h.state.controls.mode, Mode::Help(0));
    key(&mut h, 61, false);
    ctrl_alt(&mut h, false);
    h.state.suspend_shortcuts();
    assert_eq!(h.state.controls.mode, Mode::Normal);
}

#[test]
fn native_tty_controls_work_through_a_real_popup_keyboard_grab() {
    let mut h = Harness::new();
    h.state.native_session.enable();
    let id = h.request(Request::Create(true));
    h.state.pre_render_tick();
    let location = h.state.space.element_location(&h.window(id)).unwrap();
    let dx = f64::from(location.x) + 20.0 - h.state.pointer_location.x;
    let dy = f64::from(location.y) + 20.0 - h.state.pointer_location.y;
    motion(&mut h, dx, dy);
    button(&mut h, 0x111, true);
    h.request(Request::Sync);
    let serial = h.events.lock().unwrap().input_serial;
    button(&mut h, 0x111, false);
    h.request(Request::Sync);
    h.request(Request::Popup(id, 10, 10, Some(serial)));
    assert!(h.state.popups.grab_root().is_some());
    ctrl_alt(&mut h, true);
    key(&mut h, 61, true);
    assert_eq!(h.state.native_session.take_request(), Some(3));
    key(&mut h, 61, false);
    ctrl_alt(&mut h, false);
    h.request(Request::Sync);
    assert!(
        h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .all(|(code, _)| *code != 61)
    );
    h.state.suspend_shortcuts();
    assert!(h.state.popups.grab_root().is_none());
}

#[test]
fn locked_native_tty_controls_keep_the_lock_and_password_isolation() {
    let mut h = Harness::new();
    h.state.native_session.enable();
    h.request(Request::Create(true));
    h.state.begin_internal_lock();
    h.confirm_lock_outputs();
    key(&mut h, 30, true);
    key(&mut h, 30, false);
    let password = h.state.native_lock.password.test_value().to_owned();
    ctrl_alt(&mut h, true);
    key(&mut h, 61, true);
    assert_eq!(h.state.native_session.take_request(), Some(3));
    key(&mut h, 61, true);
    assert_eq!(h.state.native_session.take_request(), None);
    key(&mut h, 61, false);
    ctrl_alt(&mut h, false);
    assert!(h.state.locked);
    assert_eq!(h.state.native_lock.password.test_value(), password);
    assert!(!h.state.native_lock.busy());
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().keys.is_empty());
    h.state.invalidate_lock_outputs(false);
    h.state.suspend_shortcuts();
    assert!(h.state.locked);
    assert!(!h.state.lock_outputs.confirmed());
    h.state.invalidate_lock_outputs(true);
    h.state.resume_input();
    h.confirm_lock_outputs();
    assert!(h.state.locked);
}

#[test]
fn native_tty_pause_preserves_consumed_releases_and_cancels_queued_requests() {
    let mut h = Harness::new();
    h.state.native_session.enable();
    h.request(Request::Create(true));
    ctrl_alt(&mut h, true);
    key(&mut h, 61, true);
    h.state.suspend_shortcuts();
    assert_eq!(h.state.native_session.take_request(), None);
    let mods = h.state.seat.get_keyboard().unwrap().modifier_state();
    assert!(!mods.ctrl && !mods.alt);
    h.state.resume_input();
    ctrl_alt(&mut h, false);
    key(&mut h, 61, false);
    h.request(Request::Sync);
    assert!(
        h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .all(|(code, _)| *code != 61)
    );
    assert!(h.state.controls.consumed.is_empty());
}

#[test]
fn a_lost_tty_key_release_does_not_consume_the_next_ordinary_function_key() {
    let mut h = Harness::new();
    h.state.native_session.enable();
    h.request(Request::Create(true));
    ctrl_alt(&mut h, true);
    key(&mut h, 61, true);
    assert_eq!(h.state.native_session.take_request(), Some(3));
    h.state.suspend_shortcuts();
    h.state.resume_input();
    h.request(Request::Sync);
    h.events.lock().unwrap().keys.clear();
    // The old chord was released on another TTY, so libinput never delivered it.
    key(&mut h, 61, true);
    key(&mut h, 61, false);
    h.request(Request::Sync);
    assert_eq!(h.events.lock().unwrap().keys, [(61, true), (61, false)]);
    assert!(h.state.controls.consumed.is_empty());
    assert_eq!(h.state.native_session.take_request(), None);
}
