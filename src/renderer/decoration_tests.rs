use super::*;
use smithay::{backend::renderer::Color32F, utils::Scale};

#[test]
fn surface_revisions_keep_client_damage_and_track_rounding_through_zero() {
    let mut history = SurfaceHistory::default();
    let first = history.record(10.into(), 12.);
    let updated = history.record(11.into(), 12.);
    assert_eq!(
        updated.client_commit_since(Some(first.current_commit())),
        Some(10.into())
    );
    let unchanged = history.record(11.into(), 12.);
    assert_eq!(unchanged.current_commit(), updated.current_commit());
    assert_eq!(
        unchanged.client_commit_since(Some(updated.current_commit())),
        Some(11.into())
    );

    let square = history.record(11.into(), 0.);
    assert_ne!(square.current_commit(), unchanged.current_commit());
    assert_eq!(
        square.client_commit_since(Some(unchanged.current_commit())),
        None
    );
    let rounded = history.record(11.into(), 12.);
    assert_eq!(
        rounded.client_commit_since(Some(square.current_commit())),
        None
    );
    // Existing scene snapshots must still describe their original style/client.
    assert_eq!(
        first.client_commit_since(Some(first.current_commit())),
        Some(10.into())
    );
}

#[test]
fn expired_surface_history_falls_back_to_full_damage_and_stays_bounded() {
    let mut history = SurfaceHistory::default();
    let first = history.record(0.into(), 12.);
    let mut previous = first.current_commit();
    for client in 1..=HISTORY_LIMIT * 4 {
        let revision = history.record(client.into(), 12.);
        assert_eq!(
            revision.client_commit_since(Some(previous)),
            Some((client - 1).into())
        );
        previous = revision.current_commit();
        assert!(history.samples.len() <= HISTORY_LIMIT);
    }
    let last = history.record((HISTORY_LIMIT * 4).into(), 12.);
    assert_eq!(last.client_commit_since(Some(first.current_commit())), None);
    assert_eq!(last.client_commit_since(None), None);
}

fn border(cache: &mut Cache, general: &GeneralConfig, active: bool) -> Vec<LingxiRenderElement> {
    let coordinates = OutputGeometry {
        rect: Rectangle::new((-800, 100).into(), (800, 600).into()),
        scale: Scale::from(1.5),
    };
    let mut elements = Vec::new();
    cache.push_border(
        (WindowId(1), OutputId(1)),
        Rectangle::new((-700, 150).into(), (100, 80).into()),
        &coordinates,
        general,
        active,
        &mut elements,
    );
    elements
}

#[test]
fn border_width_colors_focus_and_zero_use_stable_per_window_revisions() {
    let mut cache = Cache::default();
    let mut general = GeneralConfig {
        border_size: 4,
        active_border_color: [0.1, 0.8, 0.2, 1.],
        inactive_border_color: [0.2, 0.3, 0.4, 1.],
        ..Default::default()
    };
    let first = border(&mut cache, &general, true);
    assert_eq!(first.len(), 12);
    assert_eq!(
        first[0].geometry(Scale::from(1.)),
        Rectangle::new((144, 69).into(), (162, 6).into())
    );
    assert_eq!(
        first[2].geometry(Scale::from(1.)),
        Rectangle::new((144, 75).into(), (6, 120).into())
    );
    if let LingxiRenderElement::Solid(element) = &first[0] {
        assert_eq!(element.color(), Color32F::from(general.active_border_color));
    } else {
        panic!("border must be a solid color element");
    }
    let unchanged = border(&mut cache, &general, true);
    assert_eq!(first[0].id(), unchanged[0].id());
    assert_eq!(first[0].current_commit(), unchanged[0].current_commit());
    let inactive = border(&mut cache, &general, false);
    assert_eq!(inactive.len(), 4);
    assert_eq!(first[0].id(), inactive[0].id());
    assert_ne!(first[0].current_commit(), inactive[0].current_commit());
    if let LingxiRenderElement::Solid(element) = &inactive[0] {
        assert_eq!(
            element.color(),
            Color32F::from(general.inactive_border_color)
        );
    } else {
        panic!("border must be a solid color element");
    }
    general.inactive_border_color = [0.8, 0.2, 0.1, 1.];
    let recolored = border(&mut cache, &general, false);
    assert_ne!(inactive[0].current_commit(), recolored[0].current_commit());
    general.border_size = 0;
    assert!(border(&mut cache, &general, true).is_empty());
    assert!(border(&mut cache, &general, false).is_empty());
}

#[test]
fn retiring_outputs_and_windows_releases_only_their_decoration_history() {
    let mut cache = Cache::default();
    for window in [WindowId(1), WindowId(2)] {
        for view in [
            SurfaceView::Output(OutputId(1)),
            SurfaceView::Output(OutputId(2)),
            SurfaceView::WindowCapture,
        ] {
            cache
                .surfaces
                .entry((window, view))
                .or_default()
                .record(1.into(), 12.);
        }
    }
    border(&mut cache, &GeneralConfig::default(), true);
    cache.retain_outputs(&[OutputId(2)]);
    assert_eq!(cache.surfaces.len(), 4);
    assert!(cache.borders.is_empty());
    cache.remove_window(WindowId(1));
    assert_eq!(cache.surfaces.len(), 2);
    assert!(
        cache
            .surfaces
            .keys()
            .all(|(window, _)| *window == WindowId(2))
    );
}
