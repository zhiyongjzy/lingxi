use super::*;
use crate::renderer::scene;
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::utils::Transform;

fn second_output(h: &mut Harness) -> Output {
    let output = Output::new(
        "second".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "test".into(),
            model: "test".into(),
        },
    );
    let mode = Mode {
        size: (1280, 720).into(),
        refresh: 144_000,
    };
    output.change_current_state(
        Some(mode),
        Some(Transform::Normal),
        Some(Scale::Integer(1)),
        Some((1280, 0).into()),
    );
    output.set_preferred(mode);
    let first = h.state.primary_output().unwrap().clone();
    h.state.reconcile_outputs(vec![
        ("test".into(), first),
        ("second".into(), output.clone()),
    ]);
    output
}

#[test]
fn frame_only_commit_is_completed_on_its_output_without_sdk_fixed_throttle() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let first = h.state.space.outputs().next().unwrap().clone();
    let second = second_output(&mut h);
    let window = h.window(id);
    h.state.space.map_element(window, (1300, 20), false);
    h.state.space.refresh();
    h.request(Request::FrameOnly(id));
    assert_eq!(scene::send_frames(&h.state, &first), 0);
    assert_eq!(scene::send_frames(&h.state, &second), 1);
    h.request(Request::Sync);
    assert_eq!(h.events.lock().unwrap().cursor_frames, vec![id]);
    // A second legal callback may follow immediately. Pacing belongs to the
    // backend's FrameSchedule; the SDK must not impose another 16 ms delay.
    h.request(Request::FrameOnly(id));
    assert_eq!(scene::send_frames(&h.state, &second), 1);
    h.request(Request::Sync);
    assert_eq!(h.events.lock().unwrap().cursor_frames, vec![id, id]);
}

#[test]
fn hidden_workspace_frame_waits_until_window_is_visible_again() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let output = h.state.space.outputs().next().unwrap().clone();
    h.state.switch_workspace(1);
    h.request(Request::FrameOnly(id));
    assert_eq!(scene::send_frames(&h.state, &output), 0);
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().cursor_frames.is_empty());
    h.state.switch_workspace(0);
    assert_eq!(scene::send_frames(&h.state, &output), 1);
    h.request(Request::Sync);
    assert_eq!(h.events.lock().unwrap().cursor_frames, vec![id]);
}
