//! Production input routing with a bounded fake backend, never the host's audio.
use super::*;
use crate::{
    input::controls::Mode,
    media::{
        self,
        worker::{Control, Message},
    },
    osd::{Content, Kind},
};

fn attach(h: &mut Harness) -> mpsc::Receiver<Message> {
    let (control, receiver) = Control::fixture();
    h.state.media.control = Some(control);
    receiver
}
fn take(h: &mut Harness, receiver: &mpsc::Receiver<Message>) -> media::Job {
    let now = h.state.media.deadline().unwrap_or_else(Instant::now);
    h.state.media.dispatch(now + Duration::from_secs(1));
    match receiver.try_recv().unwrap() {
        Message::Run(job) => job,
        Message::Stop => panic!("unexpected stop"),
    }
}
fn complete(h: &mut Harness, job: media::Job, percent: u16, muted: bool) {
    h.state.handle_media_event(media::Event {
        job,
        result: Ok(media::Reading::Volume(media::Volume { percent, muted })),
    });
}
#[test]
fn volume_keys_repeat_and_release_without_reaching_the_client_or_moving_windows() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    h.request(Request::Create(true));
    let receiver = attach(&mut h);
    let before = h.state.control_snapshot(crate::control::Query::Windows);
    let focused = h.focus_id();
    key(&mut h, 115, true);
    let first = take(&mut h, &receiver);
    assert_eq!(first.operation, media::Operation::Adjust(5));
    key(&mut h, 115, true);
    assert_eq!(h.state.media_snapshot()["pending"], 0);
    h.state.controls.repeat.as_mut().unwrap().next = Instant::now();
    h.state.input_tick();
    assert_eq!(h.state.media_snapshot()["pending"], 1);
    key(&mut h, 115, false);
    assert!(h.state.controls.repeat.is_none());
    complete(&mut h, first, 45, false);
    let repeated = take(&mut h, &receiver);
    complete(&mut h, repeated, 50, false);
    assert_eq!(
        h.state.osd.view.as_ref().unwrap().content,
        Content::Level {
            percent: 50,
            muted: false
        }
    );
    assert_eq!(h.focus_id(), focused);
    assert_eq!(
        h.state.control_snapshot(crate::control::Query::Windows),
        before
    );
    h.request(Request::Sync);
    assert!(
        h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .all(|(code, _)| *code != 115)
    );
    assert!(h.state.controls.consumed.is_empty());
    h.state.validate_model().unwrap();
}
#[test]
fn mute_and_microphone_mute_are_one_shot_and_use_separate_targets() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let receiver = attach(&mut h);
    key(&mut h, 113, true);
    let first = take(&mut h, &receiver);
    key(&mut h, 113, true);
    h.state.input_tick();
    assert!(h.state.controls.repeat.is_none());
    assert_eq!(h.state.media_snapshot()["pending"], 0);
    key(&mut h, 113, false);
    complete(&mut h, first, 45, true);
    tap(&mut h, 248);
    let mic = take(&mut h, &receiver);
    assert_eq!(mic.target, media::Target::Microphone);
    assert_eq!(mic.operation, media::Operation::ToggleMute);
    complete(&mut h, mic, 80, true);
    assert_eq!(h.state.osd.view.as_ref().unwrap().kind, Kind::Microphone);
    assert_eq!(
        h.state.osd.view.as_ref().unwrap().content,
        Content::Level {
            percent: 80,
            muted: true
        }
    );
    h.request(Request::Sync);
    assert!(
        h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .all(|(code, _)| ![113, 248].contains(code))
    );
}
#[test]
fn volume_adjustment_preserves_a_real_popup_keyboard_grab() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let receiver = attach(&mut h);
    h.state.pre_render_tick();
    let location = h.state.space.element_location(&h.window(id)).unwrap();
    let dx = f64::from(location.x) + 20. - h.state.pointer_location.x;
    let dy = f64::from(location.y) + 20. - h.state.pointer_location.y;
    motion(&mut h, dx, dy);
    button(&mut h, 0x111, true);
    h.request(Request::Sync);
    let serial = h.events.lock().unwrap().input_serial;
    button(&mut h, 0x111, false);
    h.request(Request::Sync);
    h.request(Request::Popup(id, 10, 10, Some(serial)));
    let root = h.state.popups.grab_root().cloned().unwrap();
    let focus = h.state.seat.get_keyboard().unwrap().current_focus();
    tap(&mut h, 114);
    let job = take(&mut h, &receiver);
    complete(&mut h, job, 35, false);
    assert_eq!(h.state.popups.grab_root(), Some(&root));
    assert_eq!(h.state.seat.get_keyboard().unwrap().current_focus(), focus);
    h.request(Request::Sync);
    assert!(
        h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .all(|(code, _)| *code != 114)
    );
}
#[test]
fn media_controls_preserve_help_resize_capture_and_desktop_modes() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let receiver = attach(&mut h);
    let window_id = h.state.window_id(&h.window(id)).unwrap();
    for mode in [Mode::Help(0), Mode::Quit, Mode::Resize(window_id)] {
        h.state.controls.mode = mode.clone();
        tap(&mut h, 115);
        let job = take(&mut h, &receiver);
        complete(&mut h, job, 50, false);
        assert_eq!(h.state.controls.mode, mode);
    }
    h.state.end_input_mode();
    let image = super::capture_ux::freeze(&mut h, true);
    tap(&mut h, 115);
    let job = take(&mut h, &receiver);
    complete(&mut h, job, 55, false);
    assert_eq!(h.state.controls.mode, Mode::Capture);
    assert_eq!(
        h.state.capture.selection.as_ref().unwrap().image.rgba,
        image.rgba
    );
    h.state.end_input_mode();
    h.state
        .apply_action(crate::input::Action::ToggleShowDesktop);
    assert!(h.state.showing_desktop());
    tap(&mut h, 115);
    let job = take(&mut h, &receiver);
    complete(&mut h, job, 60, false);
    assert!(h.state.showing_desktop());
    assert!(h.state.focused_window().is_none());
}
#[test]
fn locked_media_keys_keep_password_isolation_and_volume_repeat() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let receiver = attach(&mut h);
    h.state.begin_internal_lock();
    h.confirm_lock_outputs();
    tap(&mut h, 30);
    let password = h.state.native_lock.password.text().to_owned();
    key(&mut h, 115, true);
    let job = take(&mut h, &receiver);
    h.state.controls.repeat.as_mut().unwrap().next = Instant::now();
    h.state.input_tick();
    assert_eq!(h.state.media_snapshot()["pending"], 1);
    key(&mut h, 115, false);
    complete(&mut h, job, 45, false);
    let job = take(&mut h, &receiver);
    complete(&mut h, job, 50, false);
    tap(&mut h, 113);
    let job = take(&mut h, &receiver);
    complete(&mut h, job, 50, true);
    assert!(h.state.locked);
    assert!(h.state.lock_outputs.confirmed());
    assert_eq!(h.state.native_lock.password.text(), password);
    assert!(!h.state.native_lock.busy());
    assert!(h.state.focused_window().is_none());
    h.request(Request::Sync);
    assert!(h.events.lock().unwrap().keys.is_empty());
    assert!(h.state.controls.pressed.is_empty());
    assert!(h.state.controls.consumed.is_empty());
}
#[test]
fn locked_custom_exec_does_not_gain_the_builtin_media_exception() {
    let config = LingxiConfig::parse(
        "[[binds]]\nkeys='XF86AudioRaiseVolume'\naction='exec'\narg='printf forbidden'\n",
    )
    .unwrap();
    let mut h = Harness::with_config(config);
    h.request(Request::Create(true));
    let receiver = attach(&mut h);
    h.state.begin_internal_lock();
    h.confirm_lock_outputs();
    tap(&mut h, 115);
    assert!(receiver.try_recv().is_err());
    assert!(h.state.children.is_empty());
    assert!(h.state.native_lock.password.text().is_empty());
}
#[test]
fn nested_and_disabled_media_keys_belong_to_the_client() {
    for disabled in [false, true] {
        for code in [115, 225] {
            let mut h = Harness::new();
            h.request(Request::Create(true));
            let _receiver = disabled.then(|| attach(&mut h));
            h.state.config.media.enabled = !disabled;
            tap(&mut h, code);
            h.request(Request::Sync);
            assert_eq!(
                h.events
                    .lock()
                    .unwrap()
                    .keys
                    .iter()
                    .copied()
                    .filter(|(key, _)| *key == code)
                    .collect::<Vec<_>>(),
                [(code, true), (code, false)]
            );
            assert!(h.state.osd.view.is_none());
            assert_eq!(h.state.media_snapshot()["pending"], 0);
        }
    }
}

#[test]
fn brightness_keys_repeat_and_keep_window_focus_and_locked_password_isolated() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let receiver = attach(&mut h);
    let before = h.state.control_snapshot(crate::control::Query::Windows);
    // evdev KEY_BRIGHTNESSUP/DOWN, using the production XKB/input path.
    key(&mut h, 225, true);
    let job = take(&mut h, &receiver);
    assert_eq!(job.target, media::Target::Backlight);
    assert_eq!(
        job.operation,
        media::Operation::Brightness {
            steps: 1,
            percent: 5
        }
    );
    h.state.controls.repeat.as_mut().unwrap().next = Instant::now();
    h.state.input_tick();
    key(&mut h, 225, false);
    assert!(h.state.controls.repeat.is_none());
    h.state.handle_media_event(media::Event {
        job,
        result: Ok(media::Reading::Brightness(media::Brightness {
            percent: 55,
            device: "panel".into(),
        })),
    });
    let job = take(&mut h, &receiver);
    h.state.handle_media_event(media::Event {
        job,
        result: Ok(media::Reading::Brightness(media::Brightness {
            percent: 60,
            device: "panel".into(),
        })),
    });
    assert_eq!(h.state.osd.view.as_ref().unwrap().kind, Kind::Brightness);
    assert_eq!(
        h.state.control_snapshot(crate::control::Query::Windows),
        before
    );
    h.state.begin_internal_lock();
    h.confirm_lock_outputs();
    tap(&mut h, 30);
    let password = h.state.native_lock.password.text().to_owned();
    tap(&mut h, 224);
    let job = take(&mut h, &receiver);
    assert_eq!(
        job.operation,
        media::Operation::Brightness {
            steps: -1,
            percent: 5
        }
    );
    h.state.handle_media_event(media::Event {
        job,
        result: Ok(media::Reading::Brightness(media::Brightness {
            percent: 55,
            device: "panel".into(),
        })),
    });
    assert_eq!(h.state.native_lock.password.text(), password);
    assert!(h.state.locked);
    h.request(Request::Sync);
    assert!(
        h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .all(|(code, _)| ![224, 225].contains(code))
    );
    assert!(h.state.controls.consumed.is_empty());
}
#[test]
fn pause_and_reload_cancel_pending_changes_and_reject_late_feedback() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let receiver = attach(&mut h);
    key(&mut h, 115, true);
    let job = take(&mut h, &receiver);
    h.state.controls.repeat.as_mut().unwrap().next = Instant::now();
    h.state.input_tick();
    h.state.suspend_shortcuts();
    assert_eq!(h.state.media_snapshot()["pending"], 0);
    complete(&mut h, job, 50, false);
    assert!(h.state.osd.view.is_none());
    key(&mut h, 115, false);
    h.state.resume_input();
    tap(&mut h, 115);
    let job = take(&mut h, &receiver);
    let mut config = h.state.config.clone();
    config.media.volume_step = 10;
    let prepared = h.state.prepare_config(config).unwrap();
    h.state.apply_config(prepared);
    complete(&mut h, job, 55, false);
    assert!(h.state.osd.view.is_none());
    tap(&mut h, 115);
    let job = take(&mut h, &receiver);
    assert_eq!(job.operation, media::Operation::Adjust(10));
    h.state.handle_media_event(media::Event {
        job,
        result: Err(media::Failure::Unavailable("no default output".into())),
    });
    assert_eq!(
        h.state.osd.view.as_ref().unwrap().content,
        Content::Unavailable
    );
    assert_eq!(
        h.state.media_snapshot()["last_confirmed_output"],
        serde_json::Value::Null
    );
}

#[test]
#[ignore = "requires readable GPU render node; no physical display or audio devices"]
fn native_osd_gpu_cache_scale_fullscreen_lock_and_capture_filtering() {
    use crate::renderer::{scene, wallpaper};
    use smithay::backend::renderer::element::Element;
    let mut h = Harness::new();
    let mut renderer = super::wallpaper_scene::renderer();
    let output = h.state.primary_output().unwrap().clone();
    for kind in [Kind::Volume, Kind::Brightness] {
        for scale in [1., 1.5, 2.] {
            let mode = smithay::output::Mode {
                size: (1920, 1080).into(),
                refresh: 60000,
            };
            output.change_current_state(
                Some(mode),
                None,
                Some(smithay::output::Scale::Fractional(scale)),
                Some((-1280, 80).into()),
            );
            output.set_preferred(mode);
            h.state
                .reconcile_outputs(vec![("test".into(), output.clone())]);
            let id = h.state.outputs.output_id(&output).unwrap();
            h.state.refresh_wallpapers(false);
            wallpaper::prepare(&mut renderer, &mut h.state);
            h.state.osd.show(
                kind,
                Content::Level {
                    percent: 45,
                    muted: false,
                },
                Some(id),
                Duration::from_secs(60),
                Instant::now(),
            );
            let source = super::super::capture::CaptureSource::Output(id, output.clone());
            let image = |renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
                         state: &LingxiState,
                         purpose| {
                crate::renderer::capture::image_for(
                    renderer, &None, state, &source, false, [0.; 4], purpose,
                )
                .unwrap()
                .0
            };
            let local = image(&mut renderer, &h.state, scene::Purpose::Display);
            let count = h.state.scene_cache.osd.borrow().rasterizations;
            let same = image(&mut renderer, &h.state, scene::Purpose::Display);
            assert_eq!(local.rgba, same.rgba);
            assert_eq!(h.state.scene_cache.osd.borrow().rasterizations, count);
            let screenshot = image(&mut renderer, &h.state, scene::Purpose::Screenshot);
            let sharing = image(&mut renderer, &h.state, scene::Purpose::ScreenCast);
            assert_eq!(screenshot.rgba, sharing.rgba);
            assert_ne!(local.rgba, screenshot.rgba);
            assert_eq!(h.state.scene_cache.osd.borrow().rasterizations, count);
            let geometry =
                super::super::geometry::OutputGeometry::new(&h.state.space, &output).unwrap();
            let rect = crate::renderer::osd::rectangle(&h.state, &output).unwrap();
            let center = geometry.global_to_physical((rect.loc.x + 100, rect.loc.y + 55).into());
            let at = (center.y as usize * local.width as usize + center.x as usize) * 4;
            assert!(
                local.rgba[at + 1] > 180 && local.rgba[at] < 40,
                "level bar must have real scaled pixels"
            );
            if scale == 1.5 {
                if let Some(path) = std::env::var_os("LINGXI_OSD_PREVIEW") {
                    image::save_buffer(
                        path,
                        &local.rgba,
                        local.width,
                        local.height,
                        image::ColorType::Rgba8,
                    )
                    .unwrap();
                }
            }
            h.state.osd.view.as_mut().unwrap().content = Content::Level {
                percent: 65,
                muted: false,
            };
            image(&mut renderer, &h.state, scene::Purpose::Display);
            assert_eq!(h.state.scene_cache.osd.borrow().rasterizations, count + 1);
            h.state.pointer_location =
                (f64::from(rect.loc.x + 100), f64::from(rect.loc.y + 55)).into();
            let mut cursor = Vec::new();
            crate::renderer::cursor::push_cursor(&mut renderer, &h.state, &output, &mut cursor);
            assert!(!cursor.is_empty());
            let with_cursor = scene::build_scene(&mut renderer, &None, &h.state, &output, true);
            assert_eq!(
                with_cursor[0].id(),
                cursor[0].id(),
                "the cursor stays above the OSD"
            );
        }
    }
    let window = h.request(Request::Create(true));
    h.state.set_fullscreen(&h.window(window), true);
    h.request(Request::Map(window));
    let display = scene::build_scene(&mut renderer, &None, &h.state, &output, false);
    let sharing = scene::build_scene_content(&mut renderer, &None, &h.state, &output, false);
    let osd_id = display[0].id().clone();
    assert!(sharing.iter().all(|element| element.id() != &osd_id));
    super::capture_ux::freeze(&mut h, false);
    let selecting = scene::build_scene(&mut renderer, &None, &h.state, &output, true);
    assert_eq!(
        selecting
            .iter()
            .filter(|element| element.kind() == smithay::backend::renderer::element::Kind::Cursor)
            .count(),
        1
    );
    let without_cursor = scene::build_scene(&mut renderer, &None, &h.state, &output, false);
    assert!(
        without_cursor
            .iter()
            .all(|element| element.kind() != smithay::backend::renderer::element::Kind::Cursor)
    );
    h.state.begin_internal_lock();
    h.state.osd.show(
        Kind::Microphone,
        Content::Level {
            percent: 80,
            muted: true,
        },
        h.state.current_output_id(),
        Duration::from_secs(60),
        Instant::now(),
    );
    let locked = scene::build_scene(&mut renderer, &None, &h.state, &output, false);
    let locked_capture = scene::build_scene_content(&mut renderer, &None, &h.state, &output, false);
    assert!(h.state.locked);
    assert!(locked.len() >= 2);
    assert!(
        locked_capture
            .iter()
            .all(|element| element.id() != locked[0].id())
    );
    assert!(locked.iter().all(|element| !matches!(
        element,
        crate::renderer::elements::LingxiRenderElement::Surface(_)
    )));
}
