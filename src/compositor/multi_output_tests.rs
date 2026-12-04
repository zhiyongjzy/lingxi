//! Exercise production protocol/input/render paths with isolated virtual outputs.
use super::output_lifecycle::output;
use super::*;
use crate::layout::{Direction, WindowGeometry};
use smithay::output::Output;
use smithay::utils::SERIAL_COUNTER;

#[test]
#[ignore = "requires unchanged existing Feibai executable; set FEIBAI_TEST_BINARY"]
fn feibai_candidates_follow_nonprimary_negative_output_and_cross_output_move() {
    let (mut h, mut trial) = start_independent_feibai();
    let primary = h.state.primary_output().unwrap().clone();
    let secondary = output("ime-secondary", (-900, 240), (900, 720));
    h.state.reconcile_outputs(vec![
        ("test".into(), primary.clone()),
        ("ime-secondary".into(), secondary.clone()),
    ]);
    select(&mut h, &secondary);
    let id = h.request(Request::Create(true));
    spin_until(&mut h, |h| !h.events.lock().unwrap().text_focus.is_empty());
    h.request(Request::Text(true));
    spin_until(&mut h, |h| h.state.input_method_active());
    type_nihao(&mut h);
    spin_until(&mut h, |h| h.state.input_popup_location().is_some());
    let point = h.state.input_popup_location().unwrap();
    assert!(point.x >= -900 && point.x < 0 && point.y >= 240 && point.y < 960);
    let window = h.window(id);
    h.state.toggle_floating();
    h.state.set_floating_geo(
        &window,
        WindowGeometry {
            x: -700.0,
            y: 400.0,
            width: 500.0,
            height: 400.0,
        },
        true,
    );
    h.request(Request::TextCursor(10, 600, 2, 18));
    let point = h.state.input_popup_location().unwrap();
    let popup = h.state.ime_popup.as_ref().unwrap();
    let bbox = smithay::desktop::utils::bbox_from_surface_tree(popup.wl_surface(), (0, 0));
    assert!(
        point.x >= -900
            && point.x + bbox.size.w <= 0
            && point.y >= 240
            && point.y + bbox.size.h <= 960
    );
    h.state
        .move_window_to_output(&window, h.state.outputs.output_id(&primary).unwrap(), false);
    h.request(Request::TextCursor(10, 20, 2, 18));
    spin_until(&mut h, |h| h.state.input_popup_location().is_some());
    let point = h.state.input_popup_location().unwrap();
    assert!(point.x >= 0 && point.x < 1280 && point.y >= 0 && point.y < 720);
    tap(&mut h, 57);
    spin_until(&mut h, |h| {
        h.events.lock().unwrap().commits.iter().any(|s| s == "你好")
    });
    assert!(trial.child.try_wait().unwrap().is_none());
    h.state.validate_model().unwrap();
}

fn dual(h: &mut Harness) -> (Output, Output) {
    let left = output("test", (-800, 120), (800, 600));
    let right = output("right", (0, 120), (800, 600));
    h.state.reconcile_outputs(vec![
        ("test".into(), left.clone()),
        ("right".into(), right.clone()),
    ]);
    (left, right)
}
fn select(h: &mut Harness, output: &Output) {
    h.state
        .restore_output_focus(h.state.outputs.output_id(output).unwrap());
}
fn focus(h: &mut Harness, id: u32) {
    h.state.set_keyboard_focus_with_selection(
        h.window(id).toplevel().map(|t| t.wl_surface().clone()),
        SERIAL_COUNTER.next_serial(),
    );
}

fn pointer_sample(h: &mut Harness, id: u32, screen: Point<f64, Logical>, expected: (f64, f64)) {
    let (surface, _) = h
        .state
        .surface_under(screen)
        .expect("point must hit client");
    assert_eq!(surface, *h.window(id).toplevel().unwrap().wl_surface());
    h.events.lock().unwrap().pointer_positions.clear();
    // Force a fresh relative motion through the actual production input route.
    let delta = screen - h.state.pointer_location;
    motion(h, delta.x, delta.y);
    h.request(Request::Sync);
    let actual = *h
        .events
        .lock()
        .unwrap()
        .pointer_positions
        .last()
        .expect("missing pointer coordinates");
    assert!(
        (actual.0 - expected.0).abs() <= 1.0 / 256.0
            && (actual.1 - expected.1).abs() <= 1.0 / 256.0,
        "expected {expected:?}, received {actual:?}"
    );
}

#[test]
fn synchronized_workspaces_keep_separate_layouts_and_creation_output() {
    let mut h = Harness::new();
    let (left, right) = dual(&mut h);
    select(&mut h, &left);
    let a = h.request(Request::Create(true));
    let delayed = h.request(Request::Create(false));
    select(&mut h, &right);
    let b = h.request(Request::Create(true));
    h.request(Request::Map(delayed));
    assert_eq!(h.focus_id(), Some(b));
    assert_eq!(h.state.output_for_window(&h.window(delayed)), Some(&left));
    for (id, out) in [(a, &left), (delayed, &left), (b, &right)] {
        let g = h.state.tiled_geometry(&h.window(id)).unwrap();
        let r = h.state.space.output_geometry(out).unwrap().to_f64();
        assert!(
            g.x >= r.loc.x
                && g.y >= r.loc.y
                && g.x + g.width <= r.loc.x + r.size.w
                && g.y + g.height <= r.loc.y + r.size.h
        );
    }
    h.state.switch_workspace(1);
    assert!(h.state.visible_windows().is_empty());
    let c = h.request(Request::Create(true));
    select(&mut h, &left);
    let d = h.request(Request::Create(true));
    h.state.switch_workspace(0);
    let visible = h.state.visible_windows();
    for id in [a, b, delayed] {
        assert!(visible.contains(&h.window(id)));
    }
    for id in [c, d] {
        assert!(!visible.contains(&h.window(id)));
    }
    h.state.switch_workspace(1);
    assert_eq!(h.state.visible_windows().len(), 2);
    assert_eq!(h.focus_id(), Some(d));
    h.state.validate_model().unwrap();
}

#[test]
fn fullscreen_is_per_output_and_does_not_block_another_outputs_gestures() {
    let mut h = Harness::new();
    let (left, right) = dual(&mut h);
    select(&mut h, &left);
    let a = h.request(Request::Create(true));
    select(&mut h, &right);
    let b = h.request(Request::Create(true));
    h.state.set_fullscreen(&h.window(a), true);
    h.request(Request::Sync);
    h.request(Request::Map(a));
    focus(&mut h, a);
    assert!(h.state.is_window_fullscreen(&h.window(a)));
    let g = h.state.animations.get_target(&h.window(a)).unwrap();
    assert_eq!((g.x, g.y, g.width, g.height), (-800.0, 120.0, 800.0, 600.0));
    let loc = h.state.window_surface_origin(&h.window(b)).unwrap();
    h.state.pointer_location = (loc.x as f64 + 20.0, loc.y as f64 + 20.0).into();
    // Current keyboard focus is still the OTHER output's fullscreen window.
    h.state.start_pointer_gesture(
        crate::input::Action::PointerMove,
        0x110,
        SERIAL_COUNTER.next_serial(),
    );
    assert!(h.state.controls.gesture.is_some());
    assert_eq!(h.focus_id(), Some(b));
    h.state.cancel_pointer_gesture();
    h.state.set_fullscreen(&h.window(b), true);
    h.request(Request::Sync);
    h.request(Request::Map(b));
    assert!(
        h.state.is_window_fullscreen(&h.window(a)) && h.state.is_window_fullscreen(&h.window(b))
    );
    h.state.focus_direction(Direction::Left);
    assert_eq!(h.focus_id(), Some(a));
    h.state.validate_model().unwrap();
}

#[test]
fn client_fullscreen_request_honors_explicit_output() {
    let mut h = Harness::new();
    let (_, right) = dual(&mut h);
    h.request(Request::Sync);
    let id = h.request(Request::Create(true));
    let name = h
        .events
        .lock()
        .unwrap()
        .registry_added
        .iter()
        .rev()
        .find(|(_, s)| s == "wl_output")
        .unwrap()
        .0;
    h.request(Request::Fullscreen(id, Some(name)));
    h.request(Request::Map(id));
    assert_eq!(h.state.output_for_window(&h.window(id)), Some(&right));
    assert!(h.state.is_window_fullscreen(&h.window(id)));
    h.state.validate_model().unwrap();
}

#[test]
fn directional_focus_swap_and_empty_output_move_preserve_identity() {
    let mut h = Harness::new();
    let (left, right) = dual(&mut h);
    select(&mut h, &left);
    let a = h.request(Request::Create(true));
    let stable = h.state.window_id(&h.window(a));
    h.state.focus_direction(Direction::Right);
    assert_eq!(h.focus_id(), None);
    assert_eq!(h.state.current_output(), Some(&right));
    let b = h.request(Request::Create(true));
    h.state.focus_direction(Direction::Left);
    assert_eq!(h.focus_id(), Some(a));
    let ga = h.state.tiled_geometry(&h.window(a));
    let gb = h.state.tiled_geometry(&h.window(b));
    h.state.move_direction(Direction::Right);
    assert_eq!(h.state.output_for_window(&h.window(a)), Some(&right));
    assert_eq!(h.state.output_for_window(&h.window(b)), Some(&left));
    assert_eq!(h.state.tiled_geometry(&h.window(a)), gb);
    assert_eq!(h.state.tiled_geometry(&h.window(b)), ga);
    h.request(Request::Destroy(b));
    h.state.move_direction(Direction::Left);
    assert_eq!(h.state.output_for_window(&h.window(a)), Some(&left));
    assert_eq!(h.state.window_id(&h.window(a)), stable);
    h.state.validate_model().unwrap();
}

#[test]
fn floating_drag_transfers_output_and_workspace_move_keeps_local_placement() {
    let mut h = Harness::new();
    let (left, right) = dual(&mut h);
    select(&mut h, &left);
    let id = h.request(Request::Create(true));
    let window = h.window(id);
    h.state.toggle_floating();
    h.state.set_floating_geo(
        &window,
        WindowGeometry {
            x: -700.0,
            y: 220.0,
            width: 200.0,
            height: 200.0,
        },
        false,
    );
    h.state.pointer_location = (-680.0, 240.0).into();
    h.state.start_pointer_gesture(
        crate::input::Action::PointerMove,
        0x110,
        SERIAL_COUNTER.next_serial(),
    );
    assert!(h.state.controls.gesture.is_some());
    h.state.pointer_location = (120.0, 240.0).into();
    h.state.update_pointer_gesture();
    h.state.finish_pointer_gesture();
    assert_eq!(h.state.output_for_window(&window), Some(&right));
    let geo = h.state.floating_geo(&window).unwrap();
    assert_eq!((geo.x, geo.y), (100.0, 220.0));
    h.state.move_to_workspace(2);
    assert!(!h.state.is_visible(&window));
    h.state.switch_workspace(2);
    assert_eq!(h.state.output_for_window(&window), Some(&right));
    assert_eq!(h.state.floating_geo(&window), Some(geo));
    h.state
        .move_window_to_output(&window, h.state.outputs.output_id(&left).unwrap(), false);
    assert_eq!(h.state.floating_geo(&window).unwrap().x, -700.0);
    h.state.validate_model().unwrap();
}

#[test]
fn unplug_migrates_hidden_layouts_resolves_fullscreen_and_reconnect_does_not_steal() {
    let mut h = Harness::new();
    let (left, right) = dual(&mut h);
    let mut all = Vec::new();
    for workspace in [0, 1] {
        h.state.switch_workspace(workspace);
        select(&mut h, &left);
        let a = h.request(Request::Create(true));
        h.state.set_fullscreen(&h.window(a), true);
        h.request(Request::Sync);
        h.request(Request::Map(a));
        select(&mut h, &right);
        let b = h.request(Request::Create(true));
        h.state.set_fullscreen(&h.window(b), true);
        h.request(Request::Sync);
        h.request(Request::Map(b));
        let f = h.request(Request::Create(true));
        h.state.toggle_floating();
        h.state.set_floating_geo(
            &h.window(f),
            WindowGeometry {
                x: 700.0,
                y: 620.0,
                width: 500.0,
                height: 300.0,
            },
            false,
        );
        focus(&mut h, b);
        all.push((a, b, f));
    }
    h.state
        .reconcile_outputs(vec![("test".into(), left.clone())]);
    for (workspace, (a, b, f)) in all.iter().copied().enumerate() {
        let group = h.state.workspaces[workspace]
            .layout(h.state.outputs.output_id(&left))
            .unwrap();
        assert_eq!(group.layout.len(), 2);
        assert_eq!(group.fullscreen, Some(h.window(b)));
        for id in [a, b, f] {
            assert_eq!(h.state.output_for_window(&h.window(id)), Some(&left));
        }
        let g = h.state.floating_geo(&h.window(f)).unwrap();
        assert!(g.x >= -800.0 && g.y >= 120.0 && g.x + g.width <= 0.0 && g.y + g.height <= 720.0);
    }
    h.state.reconcile_outputs(vec![
        ("test".into(), left.clone()),
        ("right".into(), right.clone()),
    ]);
    for (a, b, f) in all {
        for id in [a, b, f] {
            assert_eq!(h.state.output_for_window(&h.window(id)), Some(&left));
        }
    }
    h.state.validate_model().unwrap();
}

#[test]
fn complete_disconnect_preserves_both_groups_and_late_clients_recover() {
    let mut h = Harness::new();
    let (left, right) = dual(&mut h);
    select(&mut h, &left);
    let a = h.request(Request::Create(true));
    select(&mut h, &right);
    let b = h.request(Request::Create(true));
    h.state.reconcile_outputs(vec![]);
    let late = h.request(Request::Create(true));
    assert!(h.state.visible_windows().is_empty());
    h.state.reconcile_outputs(vec![
        ("test".into(), left.clone()),
        ("right".into(), right.clone()),
    ]);
    assert_eq!(h.state.output_for_window(&h.window(a)), Some(&left));
    assert_eq!(h.state.output_for_window(&h.window(b)), Some(&right));
    assert!(h.state.is_visible(&h.window(late)));
    h.state.validate_model().unwrap();
}

#[test]
fn nonprimary_layer_reservations_and_popup_use_global_parent_origin() {
    let mut h = Harness::new();
    let (left, right) = dual(&mut h);
    select(&mut h, &left);
    let id = h.request(Request::Create(true));
    let before = h.state.tiled_geometry(&h.window(id));
    select(&mut h, &right);
    let layer = h.request(Request::CreateLayer(40, false));
    assert_eq!(h.state.tiled_geometry(&h.window(id)), before);
    assert_eq!(
        h.state.usable_area_for(h.state.outputs.output_id(&right)).y,
        170.0
    );
    let popup = h.request(Request::Popup(layer, 20, 10, None));
    let map = smithay::desktop::layer_map_for_output(&right);
    let layer_surface = map
        .layers()
        .find(|l| l.wl_surface().id().protocol_id() == layer)
        .unwrap()
        .wl_surface()
        .clone();
    drop(map);
    let (_surface, offset) = smithay::desktop::PopupManager::popups_for_surface(&layer_surface)
        .find(|(p, _)| p.wl_surface().id().protocol_id() == popup)
        .unwrap();
    let origin = right.current_location() + offset;
    let target = origin.to_f64() + smithay::utils::Point::from((10.0, 8.0));
    assert!(target.x >= 0.0 && target.y >= 120.0);
    h.state.pointer_location = target;
    h.state.refresh_pointer_focus();
    h.request(Request::Sync);
    assert_eq!(
        h.events.lock().unwrap().pointer_positions.last(),
        Some(&(10.0, 8.0))
    );
    h.state.validate_model().unwrap();
}

#[test]
fn each_output_completes_only_its_windows_frames_across_workspace_switch() {
    let mut h = Harness::new();
    let (left, right) = dual(&mut h);
    select(&mut h, &left);
    let a = h.request(Request::Create(true));
    select(&mut h, &right);
    let b = h.request(Request::Create(true));
    h.request(Request::FrameOnly(a));
    h.request(Request::FrameOnly(b));
    h.state.switch_workspace(1);
    assert_eq!(crate::renderer::scene::send_frames(&h.state, &left), 0);
    assert_eq!(crate::renderer::scene::send_frames(&h.state, &right), 0);
    h.state.switch_workspace(0);
    assert_eq!(crate::renderer::scene::send_frames(&h.state, &left), 1);
    h.request(Request::Sync);
    assert_eq!(h.events.lock().unwrap().cursor_frames, vec![a]);
    assert_eq!(crate::renderer::scene::send_frames(&h.state, &right), 1);
    h.request(Request::Sync);
    assert_eq!(h.events.lock().unwrap().cursor_frames, vec![a, b]);
}

#[test]
#[ignore = "requires readable render node; exercises real GPU without changing a desktop"]
fn n100_multi_output_gpu_pixels_pointer_popups_cursor_and_idle_damage_match() {
    use smithay::backend::{
        allocator::{Fourcc, gbm::GbmDevice},
        egl::{EGLContext, EGLDisplay},
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            element::{Element, Id},
            gles::{GlesRenderer, GlesTexture},
        },
    };
    use smithay::utils::{DeviceFd, Rectangle};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .unwrap();
    let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).unwrap();
    // SAFETY: render-node ownership and EGL references stay alive on this thread.
    let display = unsafe { EGLDisplay::new(gbm) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    let mut renderer = unsafe { GlesRenderer::new(context) }.unwrap();
    let shaders = crate::renderer::shaders::LingxiShaders::compile(&mut renderer);
    assert!(shaders.is_some());
    for scale in [1.0, 2.0, 1.5] {
        let mut h = Harness::new();
        let left = output("test", (-800, -100), (800, 600));
        let right = output(
            "right",
            (0, -100),
            ((800.0 * scale) as i32, (600.0 * scale) as i32),
        );
        right.change_current_state(
            None,
            None,
            Some(smithay::output::Scale::Fractional(scale)),
            None,
        );
        h.state.reconcile_outputs(vec![
            ("test".into(), left.clone()),
            ("right".into(), right.clone()),
        ]);
        select(&mut h, &left);
        let a = h.request(Request::Create(true));
        h.request(Request::Paint(a, [0x30, 0xd0, 0x40, 0xff]));
        select(&mut h, &right);
        let b = h.request(Request::Create(true));
        h.request(Request::Paint(b, [0xd0, 0xc0, 0x20, 0xff]));
        h.request(Request::Geometry(b, 12, 8, 40, 40));
        h.state.toggle_floating();
        h.state.set_floating_geo(
            &h.window(b),
            WindowGeometry {
                x: 100.0,
                y: 0.0,
                width: 40.0,
                height: 40.0,
            },
            false,
        );
        h.state.pre_render_tick();
        for (out, id, color, foreign) in [
            (&left, a, [0x30, 0xd0, 0x40, 0xff], [0xd0, 0xc0, 0x20, 0xff]),
            (
                &right,
                b,
                [0xd0, 0xc0, 0x20, 0xff],
                [0x30, 0xd0, 0x40, 0xff],
            ),
        ] {
            let pixel_scale = out.current_scale().fractional_scale();
            let size = out.current_mode().unwrap().size;
            let mut texture: GlesTexture = renderer
                .create_buffer(Fourcc::Argb8888, (size.w, size.h).into())
                .unwrap();
            let mut tracker = OutputDamageTracker::from_output(out);
            let elements =
                crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, out, false);
            let root_id = Id::from_wayland_resource(h.window(id).toplevel().unwrap().wl_surface());
            let root = elements
                .iter()
                .find(|e| e.id() == &root_id)
                .unwrap()
                .geometry(pixel_scale.into());
            let physical = (
                root.loc.x as f64 + 32.0 * pixel_scale,
                root.loc.y as f64 + 24.0 * pixel_scale,
            );
            let origin = out.current_location();
            let desktop = (
                origin.x as f64 + physical.0 / pixel_scale,
                origin.y as f64 + physical.1 / pixel_scale,
            )
                .into();
            pointer_sample(&mut h, id, desktop, (32.0, 24.0));
            let mut fb = renderer.bind(&mut texture).unwrap();
            tracker
                .render_output(&mut renderer, &mut fb, 0, &elements, [0.0, 0.0, 0.0, 1.0])
                .unwrap()
                .sync
                .wait()
                .unwrap();
            let mapping = renderer
                .copy_framebuffer(
                    &fb,
                    Rectangle::from_size((size.w, size.h).into()),
                    Fourcc::Argb8888,
                )
                .unwrap();
            drop(fb);
            let pixels = renderer.map_texture(&mapping).unwrap();
            let matches = |p: &[u8], c: [u8; 4]| p == c || p == [c[2], c[1], c[0], c[3]];
            assert!(
                !pixels.chunks_exact(4).any(|p| matches(p, foreign)),
                "another output's client leaked at scale {scale}"
            );
            // Find actual colored pixels, allowing either GL readback row direction.
            let coords = pixels
                .chunks_exact(4)
                .enumerate()
                .filter(|(_, p)| matches(p, color))
                .map(|(i, _)| ((i as i32) % size.w, (i as i32) / size.w))
                .collect::<Vec<_>>();
            assert!(!coords.is_empty(), "no real client pixels at scale {scale}");
            let minx = coords.iter().map(|p| p.0).min().unwrap();
            let maxx = coords.iter().map(|p| p.0).max().unwrap();
            assert!(
                minx >= root.loc.x && maxx < root.loc.x + root.size.w,
                "pixels disagree with rendered position"
            );
            assert!(
                (maxx - minx + 1 - root.size.w).abs() <= 2,
                "surface width does not match output scale"
            );
            let px = physical.0 as i32;
            let py = physical.1 as i32;
            assert!(
                [py, size.h - 1 - py].into_iter().any(|y| matches(
                    &pixels[((y * size.w + px) * 4) as usize..((y * size.w + px) * 4 + 4) as usize],
                    color
                )),
                "GPU pixels do not match the pointer sample"
            );
            for phase in [
                crate::input::controls::Mode::Normal,
                crate::input::controls::Mode::Help(0),
            ] {
                h.state.controls.mode = phase;
                let elements = crate::renderer::scene::build_scene(
                    &mut renderer,
                    &shaders,
                    &h.state,
                    out,
                    false,
                );
                let mut fb = renderer.bind(&mut texture).unwrap();
                tracker
                    .render_output(&mut renderer, &mut fb, 1, &elements, [0.0, 0.0, 0.0, 1.0])
                    .unwrap()
                    .sync
                    .wait()
                    .unwrap();
                drop(fb);
                let unchanged = crate::renderer::scene::build_scene(
                    &mut renderer,
                    &shaders,
                    &h.state,
                    out,
                    false,
                );
                let mut fb = renderer.bind(&mut texture).unwrap();
                assert!(
                    tracker
                        .render_output(&mut renderer, &mut fb, 1, &unchanged, [0.0, 0.0, 0.0, 1.0])
                        .unwrap()
                        .damage
                        .is_none(),
                    "unchanged output damaged at scale {scale}"
                );
            }
            h.state.controls.mode = crate::input::controls::Mode::Normal;
        }
        // Cursor and popup on the scaled screen with a negative Y origin.
        let origin = h.state.window_surface_origin(&h.window(b)).unwrap();
        let point = origin.to_f64() + smithay::utils::Point::from((32.0, 24.0));
        pointer_sample(&mut h, b, point, (32.0, 24.0));
        h.request(Request::CursorSurface(5, 7, 2));
        let cursor = match h.state.effective_cursor() {
            smithay::input::pointer::CursorImageStatus::Surface(s) => s,
            _ => panic!("missing cursor"),
        };
        let elements =
            crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &right, true);
        let cursor_id = Id::from_wayland_resource(&cursor);
        let drawn = elements
            .iter()
            .find(|e| e.id() == &cursor_id)
            .unwrap()
            .geometry(scale.into());
        assert_eq!(
            drawn.loc.x,
            ((point.x - right.current_location().x as f64 - 5.0) * scale).round() as i32
        );
        assert_eq!(
            drawn.loc.y,
            ((point.y - right.current_location().y as f64 - 7.0) * scale).round() as i32
        );
        h.request(Request::HideCursor);
        let popup = h.request(Request::Popup(b, 25, 15, None));
        let root = h.window(b).toplevel().unwrap().wl_surface().clone();
        let surface = smithay::desktop::PopupManager::popups_for_surface(&root)
            .find(|(p, _)| p.wl_surface().id().protocol_id() == popup)
            .unwrap()
            .0
            .wl_surface()
            .clone();
        let popup_id = Id::from_wayland_resource(&surface);
        let elements =
            crate::renderer::scene::build_scene(&mut renderer, &shaders, &h.state, &right, false);
        let drawn = elements
            .iter()
            .find(|e| e.id() == &popup_id)
            .unwrap()
            .geometry(scale.into());
        let point = (
            right.current_location().x as f64 + drawn.loc.x as f64 / scale + 10.0,
            right.current_location().y as f64 + drawn.loc.y as f64 / scale + 8.0,
        )
            .into();
        h.state.pointer_location = point;
        h.state.refresh_pointer_focus();
        h.request(Request::Sync);
        assert_eq!(
            h.events.lock().unwrap().pointer_positions.last(),
            Some(&(10.0, 8.0))
        );
        h.state.validate_model().unwrap();
    }
}
