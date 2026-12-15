//! Native lock scope, real isolated authentication processes and presentation generations.
use super::*;
use crate::auth::process::{
    Attempt, Outcome, fixture_pam_directory, fixture_pam_process, fixture_process,
};

fn confirm(h: &mut Harness) {
    for id in h.state.outputs.active_ids() {
        let output = h.state.outputs.output(id).unwrap().clone();
        let frame = h.state.lock_frame(&output).unwrap();
        h.state.confirm_lock_frame(frame);
    }
    assert!(h.state.session_lock.confirmed);
}
fn attach(h: &mut Harness, behavior: &str, timeout: Duration) -> Attempt {
    let attempt = Attempt {
        epoch: h.state.session_lock.epoch,
        serial: 10,
    };
    h.state.native_lock.expected = Some(attempt);
    h.state.native_lock.auth = Some(fixture_process(attempt, behavior, timeout));
    attempt
}
fn completed(h: &mut Harness) {
    let stop = Instant::now() + Duration::from_secs(3);
    while h.state.native_lock.busy() || !h.state.native_lock.retiring.is_empty() {
        h.pump();
        assert!(Instant::now() < stop);
        std::thread::sleep(Duration::from_millis(2));
    }
}
#[test]
fn native_lock_shortcut_covers_outputs_and_does_not_start_authentication() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    key(&mut h, 125, true);
    key(&mut h, 56, true);
    tap(&mut h, 38);
    key(&mut h, 56, false);
    key(&mut h, 125, false);
    assert!(h.state.native_lock_active());
    assert!(!h.state.session_lock.confirmed);
    assert!(h.state.native_lock.auth.is_none());
    assert!(h.focus_id().is_none());
    assert_eq!(h.state.lock_snapshot()["backend"], "native");
    confirm(&mut h);
    tap(&mut h, 30);
    assert_eq!(h.state.native_lock.password.test_value(), "a");
    key(&mut h, 29, true);
    tap(&mut h, 22);
    key(&mut h, 29, false);
    assert!(h.state.native_lock.password.is_empty());
    h.state.test_native_authentication(Ok(()));
    assert_eq!(h.focus_id(), Some(id));
}
#[test]
fn native_auth_process_failure_timeout_and_crash_keep_session_locked() {
    for behavior in ["reject", "stall", "crash", "wrongepoch", "earlyreply"] {
        let mut h = Harness::new();
        h.request(Request::Create(true));
        h.state.begin_internal_lock();
        confirm(&mut h);
        attach(&mut h, behavior, Duration::from_millis(150));
        completed(&mut h);
        assert!(h.state.locked, "{behavior}");
        assert!(h.state.native_lock.error.is_some());
        assert!(h.state.native_lock.auth.is_none());
    }
}
#[test]
fn native_auth_private_pam_success_unlocks_and_account_denial_does_not() {
    for (account, unlocked) in [("pam_permit.so", true), ("pam_deny.so", false)] {
        let directory = fixture_pam_directory("pam_permit.so", account);
        let mut h = Harness::new();
        let id = h.request(Request::Create(true));
        h.state.begin_internal_lock();
        confirm(&mut h);
        let attempt = Attempt {
            epoch: h.state.session_lock.epoch,
            serial: 2,
        };
        h.state.native_lock.expected = Some(attempt);
        h.state.native_lock.auth = Some(fixture_pam_process(
            attempt,
            Duration::from_secs(2),
            &directory,
        ));
        completed(&mut h);
        assert_eq!(!h.state.locked, unlocked);
        if unlocked {
            assert_eq!(h.focus_id(), Some(id));
        } else {
            assert!(
                h.state
                    .native_lock
                    .error
                    .as_ref()
                    .unwrap()
                    .contains("Account")
            );
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
}
#[test]
fn native_cancel_and_new_epoch_discard_all_late_successes() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.state.begin_internal_lock();
    confirm(&mut h);
    let old = attach(&mut h, "stall", Duration::from_secs(2));
    h.state.cancel_native_authentication();
    h.state
        .finish_native_authentication(old, Ok(Outcome::Authenticated));
    assert!(h.state.locked);
    completed(&mut h);
    h.state.test_native_authentication(Ok(()));
    h.state.begin_internal_lock();
    confirm(&mut h);
    h.state.native_lock.expected = Some(old);
    h.state
        .finish_native_authentication(old, Ok(Outcome::Authenticated));
    assert!(h.state.locked);
    h.state.native_lock.expected = None;
}
#[test]
fn native_pause_cancels_auth_and_does_not_replay_unlock_or_password() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.state.begin_internal_lock();
    confirm(&mut h);
    tap(&mut h, 30);
    let attempt = attach(&mut h, "stall", Duration::from_secs(2));
    h.state.suspend_shortcuts();
    assert!(h.state.native_lock.password.is_empty());
    assert!(!h.state.native_lock.busy());
    h.state
        .finish_native_authentication(attempt, Ok(Outcome::Authenticated));
    assert!(h.state.locked);
    h.state.input_paused = false;
    completed(&mut h);
}
#[test]
fn native_held_submit_release_does_not_reach_restored_app() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.state.begin_internal_lock();
    key(&mut h, 28, true); // No completed presentation, so this cannot call real PAM.
    confirm(&mut h);
    h.state.test_native_authentication(Ok(()));
    key(&mut h, 28, false);
    h.request(Request::Sync);
    assert!(
        !h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .any(|(key, _)| *key == 28)
    );
}
#[test]
fn native_lock_rejects_capture_config_change_and_never_exposes_secret_in_ipc() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.state.begin_internal_lock();
    for ch in "test-only-secret".chars() {
        h.state.native_lock.password.push(ch);
    }
    let state = h
        .state
        .control_snapshot(crate::control::Query::State)
        .to_string();
    assert!(!state.contains("test-only-secret"));
    assert!(
        h.state
            .request_screenshot("screen", None, false, false)
            .is_err()
    );
    let mut next = h.state.config.clone();
    next.lock.auth_timeout_ms = 1000;
    assert!(h.state.prepare_config(next).is_err());
    assert!(h.state.next_task_deadline().unwrap() > Instant::now());
}
#[test]
fn native_lock_no_outputs_never_confirms_or_authenticates_and_reconnects() {
    let mut h = Harness::new();
    let output = h.state.primary_output().unwrap().clone();
    h.state.begin_internal_lock();
    h.state.reconcile_outputs(vec![]);
    h.state.submit_password();
    assert!(h.state.native_lock.auth.is_none());
    assert!(!h.state.session_lock.confirmed);
    h.state.reconcile_outputs(vec![("test".into(), output)]);
    confirm(&mut h);
    assert!(h.state.locked);
}

#[test]
fn native_lock_all_outputs_and_resource_generations_must_be_presented() {
    let mut h = Harness::new();
    let first = h.state.primary_output().unwrap().clone();
    let second = smithay::output::Output::new(
        "second".into(),
        smithay::output::PhysicalProperties {
            size: (0, 0).into(),
            subpixel: smithay::output::Subpixel::Unknown,
            make: "test".into(),
            model: "test".into(),
        },
    );
    second.change_current_state(
        Some(smithay::output::Mode {
            size: (640, 480).into(),
            refresh: 60000,
        }),
        None,
        Some(smithay::output::Scale::Integer(1)),
        Some((1280, 0).into()),
    );
    h.state.reconcile_outputs(vec![
        ("test".into(), first.clone()),
        ("second".into(), second.clone()),
    ]);
    h.state.begin_internal_lock();
    let frame = h.state.lock_frame(&first).unwrap();
    h.state.confirm_lock_frame(frame);
    assert!(!h.state.session_lock.confirmed);
    let old = h.state.lock_frame(&second).unwrap();
    second.change_current_state(
        None,
        None,
        Some(smithay::output::Scale::Fractional(1.25)),
        None,
    );
    h.state.sync_lock_outputs();
    h.state.confirm_lock_frame(old);
    assert!(!h.state.session_lock.confirmed);
    let current = h.state.lock_frame(&second).unwrap();
    h.state.confirm_lock_frame(current);
    assert!(h.state.session_lock.confirmed);
}
