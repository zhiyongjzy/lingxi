//! Native greeter pixels and input on a render node, never a physical TTY.
use super::*;
use crate::{
    login::{
        Options,
        greeter::{Layout, Phase},
    },
    renderer::{scene, wallpaper},
};
use smithay::backend::{
    allocator::Fourcc,
    renderer::{Bind, Offscreen, damage::OutputDamageTracker, element::Element, gles::GlesTexture},
};

#[test]
#[ignore = "requires a readable GPU render node; run explicitly"]
fn native_greeter_gpu_scale_damage_background_and_primary_migration() {
    let mut h = Harness::new();
    h.state
        .set_greeter(Some(&Options {
            preview: true,
            ..Default::default()
        }))
        .unwrap();
    let mut renderer = super::wallpaper_scene::renderer();
    let output = h.state.primary_output().unwrap().clone();
    for scale in [1., 1.5, 2.] {
        let mode = smithay::output::Mode {
            size: (1920, 1080).into(),
            refresh: 60000,
        };
        output.change_current_state(
            Some(mode),
            None,
            Some(smithay::output::Scale::Fractional(scale)),
            Some((-1700, 80).into()),
        );
        output.set_preferred(mode);
        h.state
            .reconcile_outputs(vec![("test".into(), output.clone())]);
        h.state.pre_render_tick();
        wallpaper::prepare(&mut renderer, &mut h.state);
        let id = h.state.outputs.output_id(&output).unwrap();
        let source = super::super::capture::CaptureSource::Output(id, output.clone());
        let image = |renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
                     state: &LingxiState| {
            crate::renderer::capture::image_for(
                renderer,
                &None,
                state,
                &source,
                false,
                [0.; 4],
                scene::Purpose::Display,
            )
            .unwrap()
            .0
        };
        let first = image(&mut renderer, &h.state);
        let same = image(&mut renderer, &h.state);
        assert_eq!(first.rgba, same.rgba);
        assert!(
            first.rgba[0].abs_diff(28) <= 2
                && first.rgba[1].abs_diff(38) <= 2
                && first.rgba[2].abs_diff(54) <= 2,
            "solid background must remain a real flat RGB color"
        );
        let elements = scene::build_scene(&mut renderer, &None, &h.state, &output, false);
        let mut target: GlesTexture = renderer
            .create_buffer(Fourcc::Abgr8888, (mode.size.w, mode.size.h).into())
            .unwrap();
        let mut tracker = OutputDamageTracker::from_output(&output);
        {
            let mut frame = renderer.bind(&mut target).unwrap();
            tracker
                .render_output(&mut renderer, &mut frame, 0, &elements, [0.; 4])
                .unwrap()
                .sync
                .wait()
                .unwrap();
        }
        {
            let mut frame = renderer.bind(&mut target).unwrap();
            assert!(
                tracker
                    .render_output(&mut renderer, &mut frame, 1, &elements, [0.; 4])
                    .unwrap()
                    .damage
                    .is_none()
            );
        }
        let geometry =
            super::super::geometry::OutputGeometry::new(&h.state.space, &output).unwrap();
        let layout = Layout::scaled(geometry.rect.size.w, geometry.rect.size.h, 1.);
        let at = geometry
            .local_rectangle_to_physical(smithay::utils::Rectangle::new(
                (
                    (layout.password.x + 0.5).round() as i32,
                    (layout.password.y + layout.password.h / 2.).round() as i32,
                )
                    .into(),
                (1, 1).into(),
            ))
            .loc;
        let offset = ((at.y as usize * first.width as usize) + at.x as usize) * 4;
        assert!(
            first.rgba[offset + 1] > 150 && first.rgba[offset] < 125,
            "scaled password focus border must have real GPU pixels"
        );
        let before = elements.iter().map(|e| e.id().clone()).collect::<Vec<_>>();
        let g = h.state.greeter.as_mut().unwrap();
        g.password.push('x');
        g.revision += 1;
        let changed = image(&mut renderer, &h.state);
        assert_ne!(first.rgba, changed.rgba);
        let next = scene::build_scene(&mut renderer, &None, &h.state, &output, false);
        assert_eq!(
            before[1..],
            next.iter()
                .skip(1)
                .map(|e| e.id().clone())
                .collect::<Vec<_>>(),
            "typing must keep clock, power buttons and background identities"
        );
        {
            let mut frame = renderer.bind(&mut target).unwrap();
            let damage = tracker
                .render_output(&mut renderer, &mut frame, 1, &next, [0.; 4])
                .unwrap()
                .damage
                .unwrap();
            assert!(
                damage
                    .iter()
                    .all(|r| r.size.w < mode.size.w && r.size.h < mode.size.h),
                "typing must not damage the full output"
            );
        }
        if let Some(directory) = std::env::var_os("LINGXI_GREETER_GPU_ARTIFACTS") {
            let directory = std::path::PathBuf::from(directory);
            std::fs::create_dir_all(&directory).unwrap();
            image::save_buffer(
                directory.join(format!("greeter-scale-{scale}.png")),
                &first.rgba,
                first.width,
                first.height,
                image::ColorType::Rgba8,
            )
            .unwrap();
        }
    }
    let other = super::output_lifecycle::output("greeter-other", (0, 0), (800, 600));
    h.state.reconcile_outputs(vec![
        ("test".into(), output),
        ("greeter-other".into(), other.clone()),
    ]);
    h.state.pre_render_tick();
    wallpaper::prepare(&mut renderer, &mut h.state);
    let id = h.state.outputs.output_id(&other).unwrap();
    let source = super::super::capture::CaptureSource::Output(id, other.clone());
    let secondary = crate::renderer::capture::image_for(
        &mut renderer,
        &None,
        &h.state,
        &source,
        false,
        [0.; 4],
        scene::Purpose::Display,
    )
    .unwrap()
    .0;
    assert!(
        secondary
            .rgba
            .chunks_exact(4)
            .all(|p| p == &secondary.rgba[..4]),
        "secondary output must show only the flat background"
    );
    let g = h.state.greeter.as_mut().unwrap();
    g.phase = Phase::Busy {
        generation: 7,
        prompt: None,
    };
    g.password.push('p');
    h.state
        .reconcile_outputs(vec![("greeter-other".into(), other)]);
    h.state.pre_render_tick();
    assert!(h.state.greeter.as_ref().unwrap().password.is_empty());
    assert_eq!(h.state.greeter.as_ref().unwrap().phase, Phase::Idle);
    assert_eq!(
        h.state.greeter.as_ref().unwrap().primary,
        h.state.outputs.primary_id()
    );
}
