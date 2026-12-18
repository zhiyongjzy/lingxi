//! Native cards use production Wayland input and activation, without a real seat.
use super::*;
use crate::notifications::{Action as NoticeAction, CloseReason, Request as Notice, Urgency};

pub(super) fn notice(h: &mut Harness, urgency: Urgency, actions: bool) -> u32 {
    let output = h.state.current_output_id();
    let id = h
        .state
        .notifications
        .store
        .insert(
            Notice {
                sender: ":1.123".into(),
                replaces_id: 0,
                app: "通知测试".into(),
                desktop_entry: None,
                summary: "你好，灵犀".into(),
                body: "这是一条中文与 English 通知。".into(),
                actions: if actions {
                    vec![
                        NoticeAction {
                            key: "default".into(),
                            label: "Open".into(),
                        },
                        NoticeAction {
                            key: "reply".into(),
                            label: "回复".into(),
                        },
                    ]
                } else {
                    Vec::new()
                },
                icon: None,
                urgency,
                expire_timeout: 0,
                resident: false,
                transient: false,
            },
            output,
            &h.state.config.notifications,
            Instant::now(),
        )
        .unwrap();
    h.state.refresh_notifications();
    id
}
pub(super) fn point_at_card(h: &mut Harness, id: u32) {
    let rect = h
        .state
        .notifications
        .cards
        .iter()
        .find(|card| card.id == id)
        .unwrap()
        .rect;
    let point = rect.loc.to_f64() + Point::from((20., 20.));
    let delta = point - h.state.pointer_location;
    motion(h, delta.x, delta.y);
}

#[test]
fn native_notification_click_does_not_tile_or_send_mouse_events_to_a_window() {
    let mut h = Harness::new();
    let window = h.request(Request::Create(true));
    let original = h.state.tiled_geometry(&h.window(window)).unwrap();
    let id = notice(&mut h, Urgency::Normal, false);
    assert_eq!(h.state.workspaces[0].windows.len(), 1);
    assert_eq!(h.state.tiled_geometry(&h.window(window)).unwrap(), original);
    let focus = h.focus_id();
    point_at_card(&mut h, id);
    assert!(
        h.state
            .seat
            .get_pointer()
            .unwrap()
            .current_focus()
            .is_none()
    );
    assert_eq!(h.focus_id(), focus);
    h.events.lock().unwrap().buttons.clear();
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert!(!h.state.notifications.store.items.contains_key(&id));
    assert!(h.events.lock().unwrap().buttons.is_empty());
    assert_eq!(h.focus_id(), focus);
    assert!(h.state.notifications.pressed.is_empty());
    h.state.validate_model().unwrap();
}

#[test]
fn native_notification_action_activates_a_hidden_workspace_with_a_one_shot_token() {
    let mut h = Harness::new();
    let target = h.request(Request::Create(true));
    h.state.switch_workspace(1);
    let source = h.request(Request::Create(true));
    let id = notice(&mut h, Urgency::Normal, true);
    point_at_card(&mut h, id);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    assert_eq!(h.focus_id(), Some(source));
    let token = h.state.activation_state.tokens().next().unwrap().0.clone();
    let token: String = token.into();
    h.request(Request::ActivateExternal(target, token.clone()));
    assert_eq!(h.state.active_workspace, 0);
    assert_eq!(h.focus_id(), Some(target));
    h.state.switch_workspace(1);
    h.request(Request::ActivateExternal(target, token));
    assert_eq!(h.state.active_workspace, 1);
    assert!(!h.state.notifications.store.items.contains_key(&id));
    h.state.validate_model().unwrap();
}

#[test]
fn native_notification_expiry_between_press_and_release_cannot_click_through() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let id = notice(&mut h, Urgency::Normal, true);
    point_at_card(&mut h, id);
    h.events.lock().unwrap().buttons.clear();
    button(&mut h, 0x110, true);
    h.state
        .notifications
        .store
        .close(id, CloseReason::Expired, 20)
        .unwrap();
    h.state.refresh_notifications();
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().buttons.is_empty());
    assert!(h.state.notifications.pressed.is_empty());
    assert_eq!(h.state.activation_state.tokens().count(), 0);
}

#[test]
fn native_notification_release_after_lock_cannot_invoke_or_leak_to_a_client() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let id = notice(&mut h, Urgency::Normal, true);
    point_at_card(&mut h, id);
    h.events.lock().unwrap().buttons.clear();
    button(&mut h, 0x110, true);
    h.state.begin_internal_lock();
    h.state.refresh_notifications();
    assert!(h.state.notifications.cards.is_empty());
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert!(h.state.locked);
    assert!(h.state.notifications.store.items.contains_key(&id));
    assert!(h.events.lock().unwrap().buttons.is_empty());
    assert!(h.state.notifications.pressed.is_empty());
    assert_eq!(h.state.activation_state.tokens().count(), 0);
}

#[test]
fn native_notification_seat_pause_retires_release_and_allows_the_next_fresh_click() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let id = notice(&mut h, Urgency::Normal, true);
    point_at_card(&mut h, id);
    h.events.lock().unwrap().buttons.clear();
    button(&mut h, 0x110, true);
    h.state.suspend_shortcuts();
    h.state.resume_input();
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert!(h.state.notifications.store.items.contains_key(&id));
    assert!(h.events.lock().unwrap().buttons.is_empty());
    point_at_card(&mut h, id);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    assert!(!h.state.notifications.store.items.contains_key(&id));
    assert!(h.state.notifications.retired_buttons.is_empty());
}

#[test]
fn native_notifications_do_not_interrupt_a_clients_implicit_pointer_grab() {
    let mut h = Harness::new();
    let window = h.request(Request::Create(true));
    let id = notice(&mut h, Urgency::Normal, true);
    let point = h
        .state
        .space
        .element_location(&h.window(window))
        .unwrap()
        .to_f64()
        + Point::from((8., 8.));
    assert!(h.state.surface_under(point).is_some());
    let delta = point - h.state.pointer_location;
    motion(&mut h, delta.x, delta.y);
    h.events.lock().unwrap().buttons.clear();
    button(&mut h, 0x110, true);
    assert!(h.state.seat.get_pointer().unwrap().is_grabbed());
    point_at_card(&mut h, id);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert_eq!(
        h.events.lock().unwrap().buttons,
        vec![(0x110, true), (0x110, false)]
    );
    assert!(h.state.notifications.store.items.contains_key(&id));
    assert_eq!(h.state.activation_state.tokens().count(), 0);
}

#[test]
fn native_notifications_follow_output_identity_and_negative_fractional_geometry() {
    let mut h = Harness::new();
    let primary = h.state.primary_output().unwrap().clone();
    let secondary = super::output_lifecycle::output("notice-secondary", (-1600, 120), (1200, 800));
    secondary.change_current_state(
        None,
        None,
        Some(smithay::output::Scale::Fractional(1.5)),
        None,
    );
    h.state.reconcile_outputs(vec![
        ("test".into(), primary.clone()),
        ("secondary".into(), secondary.clone()),
    ]);
    let secondary_id = h.state.outputs.output_id(&secondary).unwrap();
    h.state.restore_output_focus(secondary_id);
    let id = notice(&mut h, Urgency::Normal, false);
    let rect = h.state.notifications.cards[0].rect;
    let output_rect = h.state.space.output_geometry(&secondary).unwrap();
    assert!(output_rect.contains_rect(rect));
    assert!(rect.loc.x < 0);
    point_at_card(&mut h, id);
    assert_eq!(h.state.notification_hit().unwrap().id, Some(id));
    h.state
        .restore_output_focus(h.state.outputs.output_id(&primary).unwrap());
    h.state.refresh_notifications();
    assert_eq!(
        h.state.notifications.store.items[&id].output,
        Some(secondary_id)
    );
    h.state
        .reconcile_outputs(vec![("test".into(), primary.clone())]);
    h.state.refresh_notifications();
    assert_eq!(
        h.state.notifications.store.items[&id].output,
        h.state.outputs.output_id(&primary)
    );
    assert!(h.state.notifications.cards[0].rect.loc.x >= 0);
    h.state.validate_model().unwrap();
}

#[test]
fn native_notification_fullscreen_and_manual_dnd_are_independent() {
    let mut h = Harness::new();
    let window = h.request(Request::Create(true));
    let ordinary = notice(&mut h, Urgency::Normal, false);
    let urgent = notice(&mut h, Urgency::Critical, false);
    h.request(Request::Fullscreen(window, None));
    h.state.refresh_notifications();
    assert!(
        h.state
            .notifications
            .cards
            .iter()
            .all(|card| card.id == urgent)
    );
    h.state.toggle_notification_dnd();
    assert!(h.state.notifications.cards.is_empty());
    let output = h.state.window_output_id(&h.window(window));
    h.state.workspaces[0].layout_mut(output).fullscreen = None;
    h.state.relayout();
    h.state.refresh_notifications();
    assert!(h.state.notifications.cards.is_empty());
    assert!(h.state.notifications.store.do_not_disturb);
    h.state.toggle_notification_dnd();
    assert!(
        h.state
            .notifications
            .cards
            .iter()
            .any(|card| card.id == ordinary)
    );
    assert!(
        h.state
            .notifications
            .cards
            .iter()
            .any(|card| card.id == urgent)
    );
}

#[test]
fn native_notification_overflow_indicator_is_an_input_region_without_an_action() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.state.config.notifications.max_visible = 1;
    notice(&mut h, Urgency::Normal, false);
    notice(&mut h, Urgency::Normal, false);
    let rect = h.state.notifications.overflow[0].1;
    let point = rect.loc.to_f64() + Point::from((20., 10.));
    let delta = point - h.state.pointer_location;
    motion(&mut h, delta.x, delta.y);
    assert_eq!(h.state.notification_hit().unwrap().id, None);
    assert!(h.state.notification_owns_pointer());
    h.events.lock().unwrap().buttons.clear();
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().buttons.is_empty());
    assert_eq!(h.state.notifications.store.items.len(), 2);
    assert!(h.state.notifications.pressed.is_empty());
}
