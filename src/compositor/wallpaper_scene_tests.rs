//! Real GPU pixels and Wayland windows, without taking over a physical output.
use super::*;
use crate::{
    config::wallpaper::{WallpaperConfig, WallpaperMode},
    renderer::{scene, wallpaper},
};
use smithay::{
    backend::{
        allocator::{Fourcc, gbm::GbmDevice},
        egl::{EGLContext, EGLDisplay},
        renderer::{
            Bind, ExportMem, Offscreen, TextureMapping,
            damage::OutputDamageTracker,
            element::Element,
            gles::{GlesRenderer, GlesTexture},
        },
    },
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    utils::{DeviceFd, Physical, Rectangle, Size, Transform},
};

fn renderer() -> GlesRenderer {
    let path =
        std::env::var_os("LINGXI_TEST_RENDER_NODE").unwrap_or_else(|| "/dev/dri/renderD128".into());
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).unwrap();
    // SAFETY: EGL retains the GBM device and rendering remains on this thread.
    let display = unsafe { EGLDisplay::new(gbm) }.unwrap();
    let context = EGLContext::new(&display).unwrap();
    unsafe { GlesRenderer::new(context) }.unwrap()
}
fn wait(h: &mut Harness, r: &mut GlesRenderer) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        h.state.pre_render_tick();
        wallpaper::prepare(r, &mut h.state);
        let id = h.state.outputs.active_ids()[0];
        let status = h.state.wallpapers.snapshot(id);
        if status["loading"] == false {
            assert!(status["last_error"].is_null(), "{status}");
            return;
        }
        assert!(Instant::now() < deadline, "wallpaper load timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn output(name: &str, transform: Transform, scale: f64) -> Output {
    let output = Output::new(
        name.into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "test".into(),
            model: "test".into(),
        },
    );
    let mode = Mode {
        size: (200, 200).into(),
        refresh: 60000,
    };
    output.change_current_state(
        Some(mode),
        Some(transform),
        Some(Scale::Fractional(scale)),
        Some((-300, 100).into()),
    );
    output.set_preferred(mode);
    output
}
fn pixels(r: &mut GlesRenderer, state: &LingxiState, out: &Output) -> lingxi_image::Image {
    let size: Size<i32, Physical> = out.current_mode().unwrap().size;
    let mut texture: GlesTexture = r
        .create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())
        .unwrap();
    let elements = scene::build_scene(r, &None, state, out, false);
    let mut tracker = OutputDamageTracker::from_output(out);
    let mut fb = r.bind(&mut texture).unwrap();
    tracker
        .render_output(r, &mut fb, 0, &elements, [1., 0., 1., 1.])
        .unwrap()
        .sync
        .wait()
        .unwrap();
    let mapping = r
        .copy_framebuffer(
            &fb,
            Rectangle::from_size((size.w, size.h).into()),
            Fourcc::Abgr8888,
        )
        .unwrap();
    drop(fb);
    let flipped = !mapping.flipped();
    let bytes = r.map_texture(&mapping).unwrap();
    let mut rgba = Vec::new();
    for y in 0..size.h as usize {
        let row = if flipped { size.h as usize - 1 - y } else { y };
        rgba.extend_from_slice(&bytes[row * size.w as usize * 4..(row + 1) * size.w as usize * 4]);
    }
    // A second identical scene must produce no damage.
    let unchanged = scene::build_scene(r, &None, state, out, false);
    let mut fb = r.bind(&mut texture).unwrap();
    assert!(
        tracker
            .render_output(r, &mut fb, 1, &unchanged, [1., 0., 1., 1.])
            .unwrap()
            .damage
            .is_none()
    );
    lingxi_image::Image::new(size.w as u32, size.h as u32, rgba).unwrap()
}
fn pixel(image: &lingxi_image::Image, x: usize, y: usize) -> [u8; 4] {
    image.rgba[(y * image.width as usize + x) * 4..(y * image.width as usize + x) * 4 + 4]
        .try_into()
        .unwrap()
}

#[test]
#[ignore = "requires readable GPU render node; no physical display or input seat"]
fn show_desktop_gpu_screen_capture_hides_windows_and_restores_without_damage() {
    let mut r = renderer();
    let mut h = Harness::new();
    h.state.config.wallpaper.color = [0.1, 0.2, 0.3];
    h.state.refresh_wallpapers(false);
    let id = h.request(Request::Create(true));
    h.request(Request::Paint(id, [200, 80, 20, 255]));
    let window = h.window(id);
    let out = h.state.primary_output().unwrap().clone();
    wallpaper::prepare(&mut r, &mut h.state);
    let source = super::super::capture::CaptureSource::Output(
        h.state.outputs.output_id(&out).unwrap(),
        out.clone(),
    );
    let (before, _) =
        crate::renderer::capture::screenshot(&mut r, &None, &h.state, &source, false, [0.; 4])
            .unwrap();
    assert!(before.rgba.chunks_exact(4).any(|p| p == [20, 80, 200, 255]));
    h.state
        .apply_action(crate::input::Action::ToggleShowDesktop);
    let elements = scene::build_scene(&mut r, &None, &h.state, &out, false);
    let root = smithay::backend::renderer::element::Id::from_wayland_resource(
        window.toplevel().unwrap().wl_surface(),
    );
    assert!(elements.iter().all(|e| e.id() != &root));
    let (desktop, _) =
        crate::renderer::capture::screenshot(&mut r, &None, &h.state, &source, false, [0.; 4])
            .unwrap();
    assert!(
        desktop.rgba.chunks_exact(4).all(|p| p[0].abs_diff(26) <= 1
            && p[1].abs_diff(51) <= 1
            && p[2].abs_diff(77) <= 1
            && p[3] == 255),
        "unexpected desktop pixel: {:?}",
        &desktop.rgba[..4]
    );
    let content = scene::build_scene_content(&mut r, &None, &h.state, &out, false);
    assert!(content.iter().all(|e| e.id() != &root));
    let size = out.current_mode().unwrap().size;
    let mut target: GlesTexture = r
        .create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())
        .unwrap();
    let mut tracker = OutputDamageTracker::from_output(&out);
    for age in [0, 1] {
        let elements = scene::build_scene(&mut r, &None, &h.state, &out, false);
        let mut frame = r.bind(&mut target).unwrap();
        let result = tracker
            .render_output(&mut r, &mut frame, age, &elements, [0.; 4])
            .unwrap();
        assert_eq!(result.damage.is_some(), age == 0);
    }
    h.state
        .apply_action(crate::input::Action::ToggleShowDesktop);
    let (restored, _) =
        crate::renderer::capture::screenshot(&mut r, &None, &h.state, &source, false, [0.; 4])
            .unwrap();
    assert_eq!(before.rgba, restored.rgba);
    h.state.validate_model().unwrap();
}

#[test]
#[ignore = "requires a readable GPU render node; run explicitly over SSH"]
fn native_wallpaper_gpu_modes_capture_lock_and_context_recovery() {
    let files = super::super::wallpaper_loader::tests::Samples::new();
    let path = files.path("wide.png");
    let mut rgba = Vec::new();
    for _ in 0..200 {
        for x in 0..400 {
            rgba.extend_from_slice(if x < 100 {
                &[220, 20, 20, 255]
            } else if x < 300 {
                &[20, 220, 20, 255]
            } else {
                &[20, 20, 220, 255]
            });
        }
    }
    std::fs::write(
        &path,
        lingxi_image::Image::new(400, 200, rgba)
            .unwrap()
            .png()
            .unwrap(),
    )
    .unwrap();
    let mut r = renderer();
    let mut h = Harness::new();
    let out = output("test", Transform::Normal, 1.25);
    h.state
        .reconcile_outputs(vec![("test".into(), out.clone())]);
    for mode in [
        WallpaperMode::Fill,
        WallpaperMode::Fit,
        WallpaperMode::Center,
        WallpaperMode::Stretch,
    ] {
        let mut config = h.state.config.clone();
        config.wallpaper = WallpaperConfig {
            path: Some(path.clone()),
            mode,
            color: [0., 0., 0.],
            enabled: true,
        };
        let prepared = h.state.prepare_config(config).unwrap();
        h.state.apply_config(prepared);
        wait(&mut h, &mut r);
        let image = pixels(&mut r, &h.state, &out);
        assert_eq!(pixel(&image, 100, 100), [20, 220, 20, 255]);
        match mode {
            WallpaperMode::Fill | WallpaperMode::Center => {
                assert_eq!(pixel(&image, 20, 100), [20, 220, 20, 255]);
                assert_eq!(pixel(&image, 180, 100), [20, 220, 20, 255]);
            }
            WallpaperMode::Fit => {
                assert_eq!(pixel(&image, 20, 100), [220, 20, 20, 255]);
                assert_eq!(pixel(&image, 100, 20), [0, 0, 0, 255]);
            }
            WallpaperMode::Stretch => {
                assert_eq!(pixel(&image, 20, 100), [220, 20, 20, 255]);
                assert_eq!(pixel(&image, 180, 100), [20, 20, 220, 255]);
            }
        }
        let id = h.state.outputs.output_id(&out).unwrap();
        let source = super::super::capture::CaptureSource::Output(id, out.clone());
        let (capture, _) = crate::renderer::capture::screenshot(
            &mut r,
            &None,
            &h.state,
            &source,
            false,
            [1., 0., 1., 1.],
        )
        .unwrap();
        assert_eq!(
            capture.rgba, image.rgba,
            "output capture uses the same native background"
        );
    }
    let id = h.state.outputs.output_id(&out).unwrap();
    let asset = h.state.wallpapers.bindings[&id].active.clone().unwrap();
    // One asset and one GPU texture across two outputs, including name/key aliases.
    let second = output("second", Transform::Normal, 1.);
    second.change_current_state(None, None, None, Some((0, 100).into()));
    h.state.reconcile_outputs(vec![
        ("test".into(), out.clone()),
        ("backend:second".into(), second.clone()),
    ]);
    wallpaper::prepare(&mut r, &mut h.state);
    assert_eq!(h.state.wallpapers.images().len(), 1);
    assert_eq!(h.state.scene_cache.wallpaper.texture_count(), 1);
    let image = pixels(&mut r, &h.state, &second);
    assert_eq!(pixel(&image, 20, 100), [220, 20, 20, 255]);
    let mut config = h.state.config.clone();
    config.outputs = vec![crate::config::outputs::OutputConfig {
        name: "backend:second".into(),
        enabled: true,
        mode: None,
        scale: 1.,
        transform: crate::config::outputs::OutputTransform::Normal,
        position: None,
        wallpaper: Some(crate::config::wallpaper::WallpaperOverride {
            enabled: Some(false),
            color: Some([0., 0., 1.]),
            ..Default::default()
        }),
    }];
    let prepared = h.state.prepare_config(config).unwrap();
    h.state.apply_config(prepared);
    wallpaper::prepare(&mut r, &mut h.state);
    let image = pixels(&mut r, &h.state, &second);
    assert_eq!(pixel(&image, 100, 100), [0, 0, 255, 255]);
    h.state
        .reconcile_outputs(vec![("test".into(), out.clone())]);
    // Different renderer context, same decoded asset. This must actually re-upload.
    let mut replacement = renderer();
    wallpaper::prepare(&mut replacement, &mut h.state);
    assert_eq!(
        h.state.wallpapers.bindings[&id].active.as_ref().unwrap().id,
        asset.id
    );
    let image = pixels(&mut replacement, &h.state, &out);
    assert_eq!(pixel(&image, 20, 100), [220, 20, 20, 255]);

    // A transparent image blends over the opaque fallback rather than producing halos.
    let alpha = files.png("alpha.png", [200, 100, 50, 128]);
    let mut config = h.state.config.clone();
    config.wallpaper = WallpaperConfig {
        path: Some(alpha),
        mode: WallpaperMode::Stretch,
        color: [0., 0., 0.],
        enabled: true,
    };
    let prepared = h.state.prepare_config(config).unwrap();
    h.state.apply_config(prepared);
    wait(&mut h, &mut replacement);
    let image = pixels(&mut replacement, &h.state, &out);
    assert_eq!(pixel(&image, 100, 100), [100, 50, 25, 255]);
    // Output rotations and a negative desktop origin keep the entire screen covered.
    for transform in [
        Transform::_90,
        Transform::_180,
        Transform::_270,
        Transform::Flipped,
    ] {
        out.change_current_state(None, Some(transform), None, None);
        h.state.output_geometry_changed();
        let image = pixels(&mut replacement, &h.state, &out);
        assert_eq!(pixel(&image, 0, 0), [100, 50, 25, 255]);
        assert_eq!(pixel(&image, 199, 199), [100, 50, 25, 255]);
    }
    out.change_current_state(None, Some(Transform::Normal), None, None);
    h.state.output_geometry_changed();
    // Native wallpapers never become managed windows or receive pointer focus.
    assert!(h.state.visible_windows().is_empty());
    assert!(h.state.surface_under((-220., 180.).into()).is_none());
    let window = h.request(Request::Create(true));
    h.request(Request::Paint(window, [240, 240, 240, 255]));
    let managed = h.window(window);
    let window_id = h.state.window_id(&managed).unwrap();
    let source = super::super::capture::CaptureSource::Window(
        window_id,
        managed.toplevel().unwrap().wl_surface().clone(),
    );
    let geometry = source.geometry(&h.state).unwrap();
    let elements = crate::renderer::capture::source_elements(
        &mut replacement,
        &None,
        &h.state,
        &source,
        &geometry,
        false,
    )
    .unwrap();
    assert!(
        elements
            .iter()
            .all(|e| e.id() != &h.state.wallpapers.bindings[&id].image_id)
    );
    h.state.switch_workspace(1);
    let image = pixels(&mut replacement, &h.state, &out);
    assert_eq!(pixel(&image, 100, 100), [100, 50, 25, 255]);
    h.state.begin_internal_lock();
    let locked = scene::build_scene(&mut replacement, &None, &h.state, &out, false);
    assert!(
        locked
            .iter()
            .any(|e| e.id() == &h.state.wallpapers.bindings[&id].image_id)
    );
    let image = pixels(&mut replacement, &h.state, &out);
    let background = pixel(&image, 0, 0);
    assert!((background[0] as i32 - 45).abs() <= 2);
    assert!((background[1] as i32 - 22).abs() <= 2);
    assert!((background[2] as i32 - 11).abs() <= 2);
    assert_eq!(background[3], 255);
    h.state.locked = false;
    h.state.session_lock.active = true;
    let locked = scene::build_scene_content(&mut replacement, &None, &h.state, &out, false);
    assert!(
        locked
            .iter()
            .all(|e| e.id() != &h.state.wallpapers.bindings[&id].image_id)
    );
}
