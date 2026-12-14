//! Proposed semantic cases for config::outputs; use beside that module.
use super::*;

fn mode(width: i32, height: i32, refresh: i32) -> Mode {
    Mode {
        size: (width, height).into(),
        refresh,
    }
}
fn cap(key: &str, name: &str, modes: Vec<Mode>) -> OutputCapabilities {
    OutputCapabilities {
        key: key.into(),
        name: name.into(),
        current: modes[0],
        preferred: modes[0],
        modes,
        base_transform: Transform::Normal,
    }
}
fn rule(name: &str, scale: f64, position: Option<[i32; 2]>) -> OutputConfig {
    OutputConfig {
        name: name.into(),
        enabled: true,
        mode: None,
        scale,
        transform: OutputTransform::Normal,
        position,
        wallpaper: None,
    }
}

#[test]
fn mixed_dpi_outputs_join_in_logical_coordinates() {
    let caps = vec![
        cap("left", "DP-1", vec![mode(3840, 2160, 60000)]),
        cap("right", "DP-2", vec![mode(2560, 1440, 144000)]),
    ];
    let plan = resolve(
        &[
            rule("DP-1", 2.0, Some([0, 0])),
            rule("DP-2", 1.25, Some([1920, 0])),
        ],
        &caps,
    )
    .unwrap();
    assert_eq!(
        plan[0].rect(),
        Rectangle::new((0, 0).into(), (1920, 1080).into())
    );
    assert_eq!(
        plan[1].rect(),
        Rectangle::new((1920, 0).into(), (2048, 1152).into())
    );
    assert!(!plan[0].rect().overlaps(plan[1].rect()));
}

#[test]
fn rotation_changes_logical_width_used_for_automatic_placement() {
    let caps = vec![
        cap("left", "DP-1", vec![mode(3840, 2160, 60000)]),
        cap("right", "DP-2", vec![mode(1920, 1080, 60000)]),
    ];
    let mut rotated = rule("DP-1", 2.0, Some([0, 0]));
    rotated.transform = OutputTransform::Rotate90;
    let plan = resolve(&[rotated], &caps).unwrap();
    assert_eq!(plan[0].rect().size, (1080, 1920).into());
    assert_eq!(plan[1].position, (1080, 0).into());
}

#[test]
fn discovery_order_does_not_change_automatic_arrangement() {
    let first = cap("gpu:DP-1", "DP-1", vec![mode(1920, 1080, 60000)]);
    let second = cap("gpu:DP-2", "DP-2", vec![mode(2560, 1440, 60000)]);
    let a = resolve(&[], &[first.clone(), second.clone()]).unwrap();
    let b = resolve(&[], &[second, first]).unwrap();
    assert_eq!(a, b);
    assert_eq!(a[1].position, (1920, 0).into());
}

#[test]
fn not_connected_output_rule_does_not_break_current_display() {
    let caps = vec![cap("gpu:DP-1", "DP-1", vec![mode(1920, 1080, 60000)])];
    let mut future = rule("HDMI-A-1", 2.0, Some([-1920, 0]));
    future.mode = Some("3840x2160@59.94".into());
    let plan = resolve(&[future], &caps).unwrap();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].key, "gpu:DP-1");
    assert_eq!(plan[0].mode, caps[0].current);
}

#[test]
fn decimal_refresh_matches_millihertz_without_rounding_to_hertz() {
    let caps = vec![cap(
        "gpu:DP-1",
        "DP-1",
        vec![mode(3840, 2160, 59940), mode(3840, 2160, 60000)],
    )];
    let mut requested = rule("DP-1", 1.0, None);
    requested.mode = Some("3840x2160@59.94".into());
    let plan = resolve(&[requested], &caps).unwrap();
    assert_eq!(plan[0].mode.refresh, 59940);
}

#[test]
fn resolution_without_refresh_selects_highest_offered_refresh() {
    let caps = vec![cap(
        "gpu:DP-1",
        "DP-1",
        vec![
            mode(2560, 1440, 60000),
            mode(2560, 1440, 143912),
            mode(3840, 2160, 60000),
        ],
    )];
    let mut requested = rule("DP-1", 1.0, None);
    requested.mode = Some("2560x1440".into());
    assert_eq!(
        resolve(&[requested], &caps).unwrap()[0].mode,
        mode(2560, 1440, 143912)
    );
}

#[test]
fn overlapping_explicit_outputs_and_ambiguous_rules_are_rejected() {
    let caps = vec![
        cap("gpu:DP-1", "DP-1", vec![mode(1920, 1080, 60000)]),
        cap("gpu:DP-2", "DP-2", vec![mode(1920, 1080, 60000)]),
    ];
    assert!(
        resolve(
            &[
                rule("DP-1", 1.0, Some([0, 0])),
                rule("DP-2", 1.0, Some([500, 0]))
            ],
            &caps
        )
        .is_err()
    );
    assert!(
        resolve(
            &[rule("DP-1", 1.0, None), rule("gpu:DP-1", 1.0, None)],
            &caps
        )
        .is_err()
    );
}

#[test]
fn explicitly_disabled_output_does_not_claim_space() {
    let caps = vec![
        cap("left", "DP-1", vec![mode(3840, 2160, 60000)]),
        cap("right", "DP-2", vec![mode(1920, 1080, 60000)]),
    ];
    let mut disabled = rule("DP-1", 1.0, Some([0, 0]));
    disabled.enabled = false;
    let plan = resolve(&[disabled], &caps).unwrap();
    assert!(!plan[0].enabled);
    assert_eq!(plan[1].position, (0, 0).into());
}

#[test]
fn nested_framebuffer_correction_is_removed_from_surface_preferences() {
    let transforms = [
        OutputTransform::Normal,
        OutputTransform::Rotate90,
        OutputTransform::Rotate180,
        OutputTransform::Rotate270,
        OutputTransform::Flipped,
        OutputTransform::Flipped90,
        OutputTransform::Flipped180,
        OutputTransform::Flipped270,
    ];
    for transform in transforms {
        let mut capability = cap("winit", "nested", vec![mode(1280, 720, 60000)]);
        capability.base_transform = Transform::Flipped180;
        let mut requested = rule("nested", 1.0, None);
        requested.transform = transform;
        let plan = resolve(&[requested], &[capability]).unwrap();
        let preference = Transform::Flipped180.invert() + plan[0].transform;
        assert_eq!(preference, Transform::from(transform));
    }
}
