//! Real GPU pixels exercise fractional scale and the shared scene-purpose rule.
use super::native_notifications::notice;
use super::*;
use crate::notifications::Urgency;
use crate::renderer::{scene, wallpaper};
use smithay::backend::renderer::element::Element;

#[test]
#[ignore = "requires readable GPU render node; no physical output or input seat"]
fn native_notifications_gpu_scaling_cache_screenshot_and_sharing() {
    let mut h = Harness::new();
    let mut renderer = super::wallpaper_scene::renderer();
    let output = h.state.primary_output().unwrap().clone();
    let mode = smithay::output::Mode {
        size: (1920, 1080).into(),
        refresh: 60000,
    };
    output.change_current_state(
        Some(mode),
        None,
        Some(smithay::output::Scale::Fractional(1.5)),
        Some((-1600, 80).into()),
    );
    output.set_preferred(mode);
    h.state
        .reconcile_outputs(vec![("test".into(), output.clone())]);
    h.state.config.wallpaper.color = [0.08, 0.12, 0.20];
    h.state.refresh_wallpapers(false);
    wallpaper::prepare(&mut renderer, &mut h.state);
    h.state
        .scene_cache
        .notifications
        .borrow_mut()
        .set_text(Box::new(crate::notifications::text::TextEngine::load()));
    notice(&mut h, Urgency::Normal, true);
    notice(&mut h, Urgency::Low, false);
    let urgent = notice(&mut h, Urgency::Critical, false);
    let revision = h.state.notifications.store.items[&urgent].revision;
    h.state.notifications.store.attach_icon(
        urgent,
        revision,
        Arc::new(crate::notifications::Icon {
            width: 1,
            height: 1,
            rgba: vec![200, 80, 40, 255],
        }),
    );
    h.state.refresh_notifications();
    assert_eq!(h.state.notifications.cards.len(), 3);
    let source = super::super::capture::CaptureSource::Output(
        h.state.outputs.output_id(&output).unwrap(),
        output.clone(),
    );
    let (local, _) = crate::renderer::capture::screenshot(
        &mut renderer,
        &None,
        &h.state,
        &source,
        false,
        [0.; 4],
    )
    .unwrap();
    let rasterizations = h.state.scene_cache.notifications.borrow().rasterizations;
    assert_eq!(rasterizations, 3);
    let (unchanged, _) = crate::renderer::capture::screenshot(
        &mut renderer,
        &None,
        &h.state,
        &source,
        false,
        [0.; 4],
    )
    .unwrap();
    assert_eq!(local.rgba, unchanged.rgba);
    assert_eq!(
        h.state.scene_cache.notifications.borrow().rasterizations,
        rasterizations
    );
    let (shared, _) = crate::renderer::capture::image_for(
        &mut renderer,
        &None,
        &h.state,
        &source,
        false,
        [0.; 4],
        scene::Purpose::ScreenCast,
    )
    .unwrap();
    let rect = h
        .state
        .notifications
        .cards
        .iter()
        .find(|card| card.id == urgent)
        .unwrap()
        .rect;
    let geometry = super::super::geometry::OutputGeometry::new(&h.state.space, &output).unwrap();
    let physical = geometry.global_rectangle_to_physical(rect);
    let x = (physical.loc.x + physical.size.w / 2) as usize;
    let y = (physical.loc.y + physical.size.h / 2) as usize;
    let pixel = |image: &lingxi_image::Image| -> [u8; 4] {
        let at = (y * image.width as usize + x) * 4;
        image.rgba[at..at + 4].try_into().unwrap()
    };
    assert_ne!(pixel(&local), pixel(&shared));
    let icon_center = geometry.global_to_physical((rect.loc.x + 34, rect.loc.y + 34).into());
    let at = (icon_center.y as usize * local.width as usize + icon_center.x as usize) * 4;
    assert_eq!(&local.rgba[at..at + 4], &[200, 80, 40, 255]);
    assert!(
        shared
            .rgba
            .chunks_exact(4)
            .all(|pixel| pixel[0].abs_diff(20) <= 1
                && pixel[1].abs_diff(31) <= 1
                && pixel[2].abs_diff(51) <= 1
                && pixel[3] == 255)
    );
    let display = scene::build_scene(&mut renderer, &None, &h.state, &output, false);
    let sharing = scene::build_scene_content(&mut renderer, &None, &h.state, &output, false);
    let shared_ids = sharing
        .iter()
        .map(|element| element.id().clone())
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(
        display
            .iter()
            .filter(|element| !shared_ids.contains(element.id()))
            .count(),
        3
    );
    if let Some(path) = std::env::var_os("LINGXI_NOTIFICATION_PREVIEW") {
        image::save_buffer(
            path,
            &local.rgba,
            local.width,
            local.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
    h.state.begin_internal_lock();
    h.state.refresh_notifications();
    assert!(h.state.notifications.cards.is_empty());
    let locked = scene::build_scene(&mut renderer, &None, &h.state, &output, false);
    assert!(
        locked
            .iter()
            .all(|element| !display.iter().take(3).any(|old| old.id() == element.id()))
    );
}
