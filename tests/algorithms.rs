#![allow(dead_code)]
#[path = "../src/animation/mod.rs"]
mod animation;
#[path = "../src/layout/mod.rs"]
mod layout;
use animation::{Animation, AnimationCurve};
use layout::{LayoutTree, WindowGeometry};
use std::time::{Duration, Instant};

fn area() -> WindowGeometry {
    WindowGeometry {
        x: 10.0,
        y: 10.0,
        width: 1900.0,
        height: 1060.0,
    }
}

#[test]
fn ordinary_layouts_stay_within_available_area() {
    let mut tree = LayoutTree::new(0.5, 5.0);
    for count in 1..=8 {
        tree.insert();
        let positions = tree.arrange(area());
        assert_eq!(positions.len(), count);
        for p in positions {
            assert!(p.width > 0.0 && p.height > 0.0);
            assert!(p.x >= 10.0 && p.y >= 10.0);
            assert!(p.x + p.width <= 1910.0 && p.y + p.height <= 1070.0);
        }
    }
}

#[test]
fn insert_and_remove_keep_leaf_count_consistent() {
    let mut tree = LayoutTree::new(0.5, 5.0);
    for _ in 0..8 {
        tree.insert();
    }
    for count in (1..=8).rev() {
        assert_eq!(tree.arrange(area()).len(), count);
        tree.remove(count / 2);
    }
    assert_eq!(tree.len(), 0);
    assert!(tree.arrange(area()).is_empty());
}

#[test]
fn zero_duration_animation_returns_endpoint() {
    let anim = Animation::new(3.0, 7.0, Duration::ZERO, AnimationCurve::Linear);
    assert_eq!(anim.value(), 7.0);
    assert!(anim.is_finished());
}

#[test]
fn linear_animation_matches_elapsed_fraction() {
    let anim = Animation {
        start: 0.0,
        end: 1.0,
        started_at: Instant::now() - Duration::from_secs(1),
        duration: Duration::from_secs(100),
        curve: AnimationCurve::Linear,
    };
    let expected = anim.started_at.elapsed().as_secs_f64() / 100.0;
    assert!((anim.value() - expected).abs() < 0.00001);
}

#[test]
fn adding_windows_never_produces_negative_geometry() {
    let mut tree = LayoutTree::new(0.5, 5.0);
    for count in 1..=40 {
        tree.insert();
        for (slot, p) in tree.arrange(area()).iter().enumerate() {
            assert!(
                p.width > 0.0 && p.height > 0.0,
                "count={count}, slot={slot}, geometry={p:?}"
            );
        }
    }
}

#[test]
fn diagonal_css_bezier_is_identity() {
    // x(u) == y(u), including the valid CSS control points (0,0,0,0).
    let anim = Animation {
        start: 0.0,
        end: 1.0,
        started_at: Instant::now() - Duration::from_secs(1),
        duration: Duration::from_secs(100),
        curve: AnimationCurve::CubicBezier {
            x1: 0.0,
            y1: 0.0,
            x2: 0.0,
            y2: 0.0,
        },
    };
    let expected = anim.started_at.elapsed().as_secs_f64() / 100.0;
    let actual = anim.value();
    assert!(
        (actual - expected).abs() < 0.00001,
        "expected={expected}, actual={actual}"
    );
}

#[test]
fn underdamped_spring_matches_zero_initial_velocity_step_response() {
    let anim = Animation {
        start: 0.0,
        end: 1.0,
        started_at: Instant::now() - Duration::from_millis(20),
        duration: Duration::from_secs(1),
        curve: AnimationCurve::Spring {
            stiffness: 400.0,
            damping: 30.0,
            mass: 1.0,
        },
    };
    let t = anim.started_at.elapsed().as_secs_f64();
    let omega: f64 = 20.0;
    let zeta: f64 = 0.75;
    let omega_d = omega * (1.0 - zeta * zeta).sqrt();
    let expected = 1.0
        - (-zeta * omega * t).exp()
            * ((omega_d * t).cos() + zeta * omega / omega_d * (omega_d * t).sin());
    let actual = anim.value();
    assert!(
        (actual - expected).abs() < 0.002,
        "expected={expected}, actual={actual}"
    );
}

#[test]
fn tiny_layouts_keep_positive_sizes_and_bounds() {
    for extent in [1.0, 2.0, 5.0, 20.0] {
        let area = WindowGeometry {
            x: 0.0,
            y: 0.0,
            width: extent,
            height: extent,
        };
        let mut tree = LayoutTree::new(f64::NAN, 100.0);
        for _ in 0..64 {
            tree.insert();
        }
        for geo in tree.arrange(area) {
            assert!(geo.width >= 1.0 && geo.height >= 1.0);
            assert!(geo.x + geo.width <= extent && geo.y + geo.height <= extent);
        }
    }
}

#[test]
fn resize_changes_persistent_tree() {
    let mut tree = LayoutTree::new(0.5, 5.0);
    tree.insert();
    tree.insert();
    let before = tree.arrange(area());
    tree.set_split_ratio(0.7);
    let after = tree.arrange(area());
    assert!(after[0].width > before[0].width);
    assert!(after[1].width < before[1].width);
}

#[test]
fn keyed_tree_removes_by_identity_and_preserves_survivor_geometry() {
    let mut tree = LayoutTree::<String>::new(0.5, 5.0);
    for key in ["late", "first", "third"] {
        assert!(tree.insert_key(key.into()));
    }
    assert!(!tree.insert_key("first".into()));
    let before = tree.arrange_keyed(area());
    assert!(tree.remove_key(&"third".into()));
    let after = tree.arrange_keyed(area());
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1].0, "first");
    assert!(after[1].1.width >= before[1].1.width);
    assert!(!tree.remove_key(&"missing".into()));
    assert_eq!(tree.len(), 2);
    assert!(tree.swap_keys(&"late".into(), &"first".into()));
    assert_eq!(tree.arrange_keyed(area())[0].0, "first");
}

#[test]
fn local_resize_chooses_deepest_matching_split_and_grows_right_bottom() {
    let mut tree = LayoutTree::new(0.5, 5.0);
    for _ in 0..4 {
        tree.insert();
    }
    let before = tree.arrange(area());
    assert!(tree.resize_key(&3, true, 10.0, area(), |_| (1.0, 1.0)));
    let after = tree.arrange(area());
    assert_eq!(before[0], after[0]);
    assert_eq!(before[1], after[1]);
    assert_eq!(after[3].width, before[3].width + 10.0);
    assert_eq!(after[2].width, before[2].width - 10.0);
    assert!(tree.resize_key(&3, false, 10.0, area(), |_| (1.0, 1.0)));
    let height = tree.arrange(area());
    assert_eq!(height[0], before[0]);
    assert_eq!(height[3].height, after[3].height + 10.0);
    assert_eq!(height[2].height, after[2].height + 10.0);
    assert_eq!(height[1].height, after[1].height - 10.0);
}
#[test]
fn resizing_does_not_change_other_axis_and_obeys_recursive_minima() {
    let mut tree = LayoutTree::new(0.5, 5.0);
    tree.insert();
    tree.insert();
    let before = tree.arrange(area());
    assert!(!tree.resize_key(&1, false, 10.0, area(), |_| (1.0, 1.0)));
    assert_eq!(tree.arrange(area()), before);
    for _ in 0..100 {
        tree.resize_key(&1, true, 100.0, area(), |_| (400.0, 200.0));
    }
    let after = tree.arrange(area());
    assert!(after[0].width >= 400.0);
    assert!(after[1].width > before[1].width);
}
#[test]
fn directions_use_overlapping_spans_and_do_not_wrap() {
    use layout::{Direction, directional_neighbor};
    let geo = |x, y, w, h| WindowGeometry {
        x,
        y,
        width: w,
        height: h,
    };
    let items = vec![
        (0, geo(0.0, 0.0, 400.0, 600.0)),
        (1, geo(405.0, 0.0, 400.0, 300.0)),
        (2, geo(405.0, 305.0, 400.0, 295.0)),
    ];
    assert_eq!(directional_neighbor(&items, &1, Direction::Down), Some(2));
    assert_eq!(directional_neighbor(&items, &2, Direction::Up), Some(1));
    assert_eq!(directional_neighbor(&items, &2, Direction::Left), Some(0));
    assert_eq!(directional_neighbor(&items, &0, Direction::Left), None);
}

#[test]
fn merging_output_layouts_preserves_each_subtrees_splits_and_rejects_duplicate_keys() {
    let mut a = LayoutTree::new(0.5, 5.0);
    let mut b = LayoutTree::new(0.5, 5.0);
    for key in [1u64, 2, 3] {
        a.insert_key(key);
    }
    for key in [4u64, 5, 6] {
        b.insert_key(key);
    }
    a.resize_key(&3, false, 30.0, area(), |_| (1.0, 1.0));
    b.resize_key(&5, true, 80.0, area(), |_| (1.0, 1.0));
    let original_a = a.clone();
    let original_b = b.clone();
    assert!(a.merge_from(b));
    assert_eq!(a.keys(), vec![1, 2, 3, 4, 5, 6]);
    let merged = a.arrange_keyed(area());
    // Bounding rectangles of the two retained roots provide their new canvases.
    for (keys, original) in [([1, 2, 3], original_a), ([4, 5, 6], original_b)] {
        let cells = merged
            .iter()
            .filter(|(key, _)| keys.contains(key))
            .map(|(_, g)| *g)
            .collect::<Vec<_>>();
        let x = cells.iter().map(|g| g.x).fold(f64::INFINITY, f64::min);
        let y = cells.iter().map(|g| g.y).fold(f64::INFINITY, f64::min);
        let width = cells
            .iter()
            .map(|g| g.x + g.width)
            .fold(f64::NEG_INFINITY, f64::max)
            - x;
        let height = cells
            .iter()
            .map(|g| g.y + g.height)
            .fold(f64::NEG_INFINITY, f64::max)
            - y;
        for cell in original.arrange_keyed(WindowGeometry {
            x,
            y,
            width,
            height,
        }) {
            assert!(merged.contains(&cell));
        }
    }
    let before = a.arrange_keyed(area());
    let mut duplicate = LayoutTree::new(0.5, 5.0);
    duplicate.insert_key(3);
    assert!(!a.merge_from(duplicate));
    assert_eq!(a.arrange_keyed(area()), before);
}
#[test]
fn replacing_cross_output_slot_preserves_geometry_and_rejects_invalid_identity() {
    let mut tree = LayoutTree::new(0.5, 5.0);
    for key in [1u64, 2, 3] {
        tree.insert_key(key);
    }
    tree.resize_key(&3, false, 30.0, area(), |_| (1.0, 1.0));
    let before = tree.arrange_keyed(area());
    assert!(tree.replace_key(&2, 9));
    let expected = before
        .into_iter()
        .map(|(key, g)| (if key == 2 { 9 } else { key }, g))
        .collect::<Vec<_>>();
    assert_eq!(tree.arrange_keyed(area()), expected);
    assert!(!tree.replace_key(&9, 3));
    assert!(!tree.replace_key(&8, 10));
    assert_eq!(tree.arrange_keyed(area()), expected);
}
