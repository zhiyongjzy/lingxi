use super::super::wallpaper_loader::tests::Samples;
use super::*;
use std::time::{Duration, Instant};

fn settle(state: &mut Wallpapers, upload: Result<(), String>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        state.poll();
        state.uploaded(
            &state
                .images()
                .iter()
                .map(|i| (i.id, upload.clone()))
                .collect(),
        );
        if state.assets.values().all(|a| !a.loading) {
            return;
        }
        assert!(Instant::now() < deadline, "wallpaper worker did not finish");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn style(path: &std::path::Path) -> WallpaperConfig {
    WallpaperConfig {
        path: Some(path.to_owned()),
        ..Default::default()
    }
}
#[test]
fn shares_assets_retains_old_image_on_decode_or_upload_failure_and_reloads_same_path() {
    let files = Samples::new();
    let good = files.png("good.png", [200, 30, 40, 255]);
    let second = files.png("second.png", [20, 30, 200, 255]);
    let bad = files.path("bad.png");
    std::fs::write(&bad, b"bad").unwrap();
    let event_loop = smithay::reexports::calloop::EventLoop::<()>::try_new().unwrap();
    let wake = event_loop.get_signal();
    let mut state = Wallpapers::default();
    state.configure(
        vec![(OutputId(1), style(&good)), (OutputId(2), style(&good))],
        false,
        &wake,
    );
    settle(&mut state, Ok(()));
    let original = state.bindings[&OutputId(1)].active.clone().unwrap();
    assert!(Arc::ptr_eq(
        &original,
        state.bindings[&OutputId(2)].active.as_ref().unwrap()
    ));
    assert_eq!(state.images().len(), 1);
    state.configure(vec![(OutputId(1), style(&bad))], true, &wake);
    settle(&mut state, Ok(()));
    assert_eq!(state.bindings.len(), 1);
    assert_eq!(
        state.bindings[&OutputId(1)].active.as_ref().unwrap().id,
        original.id
    );
    assert!(state.snapshot(OutputId(1))["last_error"].is_string());
    state.configure(vec![(OutputId(1), style(&second))], true, &wake);
    settle(&mut state, Err("simulated GPU memory error".into()));
    assert_eq!(
        state.bindings[&OutputId(1)].active.as_ref().unwrap().id,
        original.id
    );
    state.configure(vec![(OutputId(1), style(&second))], true, &wake);
    settle(&mut state, Ok(()));
    let loaded = state.bindings[&OutputId(1)].active.as_ref().unwrap().id;
    assert_ne!(loaded, original.id);
    state.configure(vec![(OutputId(1), style(&second))], true, &wake);
    settle(&mut state, Ok(()));
    assert_eq!(
        state.bindings[&OutputId(1)].active.as_ref().unwrap().id,
        loaded
    );
    files.png("second.png", [200, 100, 20, 255]);
    state.configure(vec![(OutputId(1), style(&second))], true, &wake);
    settle(&mut state, Ok(()));
    assert_ne!(
        state.bindings[&OutputId(1)].active.as_ref().unwrap().id,
        loaded
    );
    state.configure(
        vec![(OutputId(1), WallpaperConfig::default())],
        false,
        &wake,
    );
    assert!(state.images().is_empty());
    assert!(state.bindings[&OutputId(1)].active.is_none());
}
#[test]
fn rapid_reconfiguration_accepts_only_latest_path_and_removal_releases_assets() {
    let files = Samples::new();
    let a = files.png("a.png", [200, 0, 0, 255]);
    let b = files.png("b.png", [0, 200, 0, 255]);
    let event_loop = smithay::reexports::calloop::EventLoop::<()>::try_new().unwrap();
    let mut state = Wallpapers::default();
    let wake = event_loop.get_signal();
    for _ in 0..20 {
        state.configure(vec![(OutputId(1), style(&a))], true, &wake);
        state.configure(vec![(OutputId(1), style(&b))], true, &wake);
    }
    settle(&mut state, Ok(()));
    assert_eq!(
        state.bindings[&OutputId(1)].active.as_ref().unwrap().path,
        b
    );
    state.configure(vec![], false, &wake);
    assert!(state.images().is_empty());
    assert!(state.bindings.is_empty());
}
#[test]
fn color_only_configuration_starts_no_worker() {
    let event_loop = smithay::reexports::calloop::EventLoop::<()>::try_new().unwrap();
    let mut state = Wallpapers::default();
    state.configure(
        vec![(OutputId(1), Default::default())],
        false,
        &event_loop.get_signal(),
    );
    assert!(state.worker.is_none());
}

#[test]
fn login_policy_discards_failed_images_and_keeps_a_real_solid_fallback() {
    let files = Samples::new();
    let good = files.png("login-good.png", [80, 140, 200, 255]);
    let event_loop = smithay::reexports::calloop::EventLoop::<()>::try_new().unwrap();
    let wake = event_loop.get_signal();
    let mut state = Wallpapers::default();
    state.use_solid_fallback();
    state.configure(vec![(OutputId(1), style(&good))], false, &wake);
    settle(&mut state, Ok(()));
    assert!(state.bindings[&OutputId(1)].active.is_some());
    std::fs::write(&good, b"broken image").unwrap();
    state.configure(vec![(OutputId(1), style(&good))], true, &wake);
    settle(&mut state, Ok(()));
    assert!(state.bindings[&OutputId(1)].active.is_none());
    let valid = files.png("login-valid.png", [200, 90, 40, 255]);
    state.configure(vec![(OutputId(1), style(&valid))], true, &wake);
    settle(&mut state, Err("upload failed".into()));
    assert!(state.bindings[&OutputId(1)].active.is_none());
    assert!(state.snapshot(OutputId(1))["last_error"].is_string());
}
