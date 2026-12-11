//! Native pointer/key and private clipboard protocol regression; no physical desktop.
use super::*;
use crate::compositor::capture::{CaptureEvent, SelectionPhase};

pub(super) fn freeze(h: &mut Harness, edit: bool) -> lingxi_image::Image {
    h.state
        .request_screenshot("region", None, edit, false)
        .unwrap();
    let request = h.state.capture.pending.pop().unwrap();
    let geometry = request.source.geometry(&h.state).unwrap();
    let mut rgba = vec![255; geometry.size.w as usize * geometry.size.h as usize * 4];
    for (i, pixel) in rgba.chunks_exact_mut(4).enumerate() {
        pixel[0] = (i % geometry.size.w as usize % 251) as u8;
        pixel[1] = (i / geometry.size.w as usize % 251) as u8;
    }
    let image =
        lingxi_image::Image::new(geometry.size.w as u32, geometry.size.h as u32, rgba).unwrap();
    h.state
        .install_frozen_screenshot(request, image.clone(), geometry);
    image
}
fn point(h: &mut Harness, x: f64, y: f64) {
    let delta = Point::from((x, y)) - h.state.pointer_location;
    motion(h, delta.x, delta.y);
}
pub(super) fn drag(h: &mut Harness, a: (f64, f64), b: (f64, f64)) {
    point(h, a.0, a.1);
    button(h, 0x110, true);
    point(h, b.0, b.1);
    button(h, 0x110, false);
}
fn seed(h: &mut Harness) -> Arc<Vec<u8>> {
    let png = Arc::new(
        lingxi_image::Image::new(2, 2, vec![0, 0, 200, 255].repeat(4))
            .unwrap()
            .png()
            .unwrap(),
    );
    h.state.set_capture_clipboard(png.clone());
    png
}
fn events(h: &mut Harness, receiver: &smithay::reexports::calloop::channel::Channel<CaptureEvent>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        h.pump();
        match receiver.try_recv() {
            Ok(event) => {
                h.state.handle_capture_event(event);
                return;
            }
            Err(mpsc::TryRecvError::Empty) => {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => panic!("capture channel failed: {e}"),
        }
    }
}

#[test]
fn released_region_waits_for_copy_then_restores_focus_and_pastes_png() {
    let mut h = Harness::new();
    let id = h.request(Request::Create(true));
    let old = seed(&mut h);
    let (sender, receiver) = smithay::reexports::calloop::channel::channel();
    h.state.capture.sender = Some(sender);
    let image = freeze(&mut h, true);
    drag(&mut h, (100., 100.), (180., 150.));
    assert_eq!(
        h.state.capture.selection.as_ref().unwrap().phase,
        SelectionPhase::Review
    );
    assert_eq!(h.focus_id(), None);
    assert!(h.state.capture.editor_pids.is_empty());
    assert!(Arc::ptr_eq(
        h.state.capture.clipboard_png.as_ref().unwrap(),
        &old
    ));
    assert_eq!(
        h.state.control_snapshot(crate::control::Query::State)["capture"]["phase"],
        "review"
    );
    key(&mut h, 29, true);
    tap(&mut h, 46);
    assert!(matches!(
        h.state.capture.selection.as_ref().unwrap().phase,
        SelectionPhase::Copying { .. }
    ));
    assert_eq!(h.focus_id(), None);
    assert!(Arc::ptr_eq(
        h.state.capture.clipboard_png.as_ref().unwrap(),
        &old
    ));
    events(&mut h, &receiver);
    assert!(h.state.capture.selection.is_none());
    assert_eq!(h.focus_id(), Some(id));
    assert_eq!(h.state.controls.mode, crate::input::controls::Mode::Normal);
    key(&mut h, 29, false);
    h.request(Request::ReadClipboard);
    let copied = h
        .events
        .lock()
        .unwrap()
        .clipboard_copies
        .last()
        .unwrap()
        .clone();
    let decoded = lingxi_image::Image::from_png(&copied).unwrap();
    assert_eq!((decoded.width, decoded.height), (80, 50));
    assert!(decoded.rgba == image.crop(100, 100, 80, 50).unwrap().rgba);
    assert!(!h.state.seat.get_keyboard().unwrap().modifier_state().ctrl);
    assert!(
        !h.events
            .lock()
            .unwrap()
            .keys
            .iter()
            .any(|(code, _)| *code == 46)
    );
}

#[test]
fn click_empty_area_reselect_and_toolbar_cancel_preserve_clipboard() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let old = seed(&mut h);
    freeze(&mut h, true);
    drag(&mut h, (100., 100.), (100., 100.));
    assert_eq!(
        h.state.capture.selection.as_ref().unwrap().phase,
        SelectionPhase::Selecting
    );
    assert!(
        h.state
            .capture
            .selection
            .as_ref()
            .unwrap()
            .rectangle()
            .is_none()
    );
    key(&mut h, 29, true);
    tap(&mut h, 46);
    key(&mut h, 29, false);
    assert!(h.state.capture.selection.is_some());
    assert!(Arc::ptr_eq(
        h.state.capture.clipboard_png.as_ref().unwrap(),
        &old
    ));
    drag(&mut h, (100., 100.), (180., 150.));
    let first = h
        .state
        .capture
        .selection
        .as_ref()
        .unwrap()
        .rectangle()
        .unwrap();
    drag(&mut h, (900., 600.), (900., 600.));
    assert_eq!(
        h.state
            .capture
            .selection
            .as_ref()
            .unwrap()
            .rectangle()
            .unwrap(),
        first
    );
    drag(&mut h, (900., 600.), (1000., 650.));
    assert_ne!(
        h.state
            .capture
            .selection
            .as_ref()
            .unwrap()
            .rectangle()
            .unwrap(),
        first
    );
    let cancel = h
        .state
        .capture
        .selection
        .as_ref()
        .unwrap()
        .toolbar_bounds()
        .unwrap()[2];
    let center = Point::<f64, Logical>::from((
        cancel.loc.x as f64 + cancel.size.w as f64 / 2.,
        cancel.loc.y as f64 + cancel.size.h as f64 / 2.,
    ));
    point(&mut h, center.x, center.y);
    assert_eq!(
        h.state.capture_cursor_icon(),
        smithay::input::pointer::CursorIcon::Pointer
    );
    button(&mut h, 0x110, true);
    point(&mut h, 20., 20.);
    button(&mut h, 0x110, false);
    assert_eq!(
        h.state.capture.selection.as_ref().unwrap().phase,
        SelectionPhase::Review,
        "release outside a button must not activate it"
    );
    point(&mut h, center.x, center.y);
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    assert!(h.state.capture.selection.is_none());
    assert!(Arc::ptr_eq(
        h.state.capture.clipboard_png.as_ref().unwrap(),
        &old
    ));
}

#[test]
fn copy_failure_and_cancelled_result_do_not_replace_old_clipboard() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let old = seed(&mut h);
    freeze(&mut h, true);
    drag(&mut h, (100., 100.), (180., 150.));
    let generation = h.state.capture.clipboard_generation;
    h.state.capture.selection.as_mut().unwrap().phase = SelectionPhase::Copying { generation };
    h.state.handle_capture_event(CaptureEvent::EncodeFailed {
        generation,
        error: "test encoder failure".into(),
    });
    assert_eq!(
        h.state.capture.selection.as_ref().unwrap().phase,
        SelectionPhase::Review
    );
    assert!(
        h.state.capture.selection.as_ref().unwrap().hint.lines[0].contains("test encoder failure")
    );
    let (sender, receiver) = smithay::reexports::calloop::channel::channel();
    h.state.capture.sender = Some(sender);
    h.state.confirm_screenshot();
    tap(&mut h, 1);
    events(&mut h, &receiver);
    assert!(h.state.capture.selection.is_none());
    assert!(Arc::ptr_eq(
        h.state.capture.clipboard_png.as_ref().unwrap(),
        &old
    ));
    freeze(&mut h, true);
    drag(&mut h, (100., 100.), (180., 150.));
    h.state.confirm_screenshot();
    h.state.begin_internal_lock();
    events(&mut h, &receiver);
    assert!(h.state.locked);
    assert!(h.state.capture.selection.is_none());
    assert!(Arc::ptr_eq(
        h.state.capture.clipboard_png.as_ref().unwrap(),
        &old
    ));
}

#[test]
fn toolbar_positions_and_hits_share_scaled_negative_output_coordinates() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let output = h.state.outputs.primary().unwrap().clone();
    output.change_current_state(
        None,
        None,
        Some(smithay::output::Scale::Fractional(1.5)),
        Some((-700, 100).into()),
    );
    h.state
        .reconcile_outputs(vec![("test".into(), output.clone())]);
    freeze(&mut h, true);
    let geo = h.state.space.output_geometry(&output).unwrap();
    drag(
        &mut h,
        (
            geo.loc.x as f64 + geo.size.w as f64 - 100.,
            geo.loc.y as f64 + geo.size.h as f64 - 80.,
        ),
        (
            geo.loc.x as f64 + geo.size.w as f64 - 10.,
            geo.loc.y as f64 + geo.size.h as f64 - 10.,
        ),
    );
    let selection = h.state.capture.selection.as_ref().unwrap();
    let bounds = selection.toolbar_bounds().unwrap();
    let area = Rectangle::<i32, Logical>::from_size(selection.geometry.bounds.size);
    for rect in bounds {
        assert_eq!(rect.intersection(area), Some(rect));
    }
    let copy = bounds[0];
    let center = Point::<f64, Logical>::from((
        copy.loc.x as f64 + copy.size.w as f64 / 2.,
        copy.loc.y as f64 + copy.size.h as f64 / 2.,
    ));
    point(
        &mut h,
        center.x + geo.loc.x as f64,
        center.y + geo.loc.y as f64,
    );
    assert_eq!(
        h.state.capture_cursor_icon(),
        smithay::input::pointer::CursorIcon::Pointer
    );
    // No sender: clicking Copy must retain the selection and explain failure.
    button(&mut h, 0x110, true);
    button(&mut h, 0x110, false);
    assert_eq!(
        h.state.capture.selection.as_ref().unwrap().phase,
        SelectionPhase::Review
    );
    assert!(h.state.capture.selection.as_ref().unwrap().hint.lines[0].contains("unavailable"));
}

#[test]
fn explicit_copy_only_region_finishes_on_mouse_release() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let (sender, receiver) = smithay::reexports::calloop::channel::channel();
    h.state.capture.sender = Some(sender);
    freeze(&mut h, false);
    drag(&mut h, (100., 100.), (180., 150.));
    assert!(matches!(
        h.state.capture.selection.as_ref().unwrap().phase,
        SelectionPhase::Copying { .. }
    ));
    events(&mut h, &receiver);
    assert!(h.state.capture.selection.is_none());
    assert!(h.state.capture.clipboard_png.is_some());
    assert!(h.state.capture.editor_pids.is_empty());
}

#[test]
fn editor_waits_for_compositor_clipboard_acknowledgement() {
    for reject in [false, true] {
        let mut h = Harness::new();
        h.request(Request::Create(true));
        let old = seed(&mut h);
        let (sender, receiver) = smithay::reexports::calloop::channel::channel();
        h.state.capture.sender = Some(sender);
        let dir = std::env::temp_dir().join(format!(
            "lingxi-clipboard-ack-{}-{}",
            std::process::id(),
            reject
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("reply");
        let _ = std::fs::remove_file(&marker);
        let png = lingxi_image::Image::new(4, 4, vec![180, 0, 0, 255].repeat(16))
            .unwrap()
            .png()
            .unwrap();
        let hex = png.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let script = dir.join("client.py");
        std::fs::write(&script,format!("import sys,os,struct,pathlib\ndef read(n,fd=0):\n data=b''\n while len(data)<n:\n  chunk=os.read(fd,n-len(data))\n  if not chunk: raise EOFError()\n  data+=chunk\n return data\nheader=read(16)\nw,h=struct.unpack('<II',header[8:])\nread(w*h*4)\npng=bytes.fromhex('{hex}')\nos.write(1,b'LXICOPY1'+struct.pack('<I',len(png))+png)\nheader=read(12,1)\nassert header[:8]==b'LXIACK01'\nlength=struct.unpack('<I',header[8:])[0]\nerror=read(length,1) if length else b''\npathlib.Path({:?}).write_bytes(error or b'published')\n",marker.to_string_lossy())).unwrap();
        h.state.config.capture.editor = vec![
            "/usr/bin/python3".into(),
            script.to_string_lossy().into_owned(),
        ];
        freeze(&mut h, true);
        drag(&mut h, (100., 100.), (180., 150.));
        h.state.annotate_screenshot();
        assert!(Arc::ptr_eq(
            h.state.capture.clipboard_png.as_ref().unwrap(),
            &old
        ));
        let event = receiver.recv().unwrap();
        assert!(matches!(event, CaptureEvent::EditedClipboard { .. }));
        assert!(!marker.exists());
        if reject {
            h.state.begin_internal_lock();
        }
        h.state.handle_capture_event(event);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !marker.exists() {
            h.pump();
            assert!(Instant::now() < deadline, "editor acknowledgement timeout");
            std::thread::sleep(Duration::from_millis(1));
        }
        if reject {
            assert!(Arc::ptr_eq(
                h.state.capture.clipboard_png.as_ref().unwrap(),
                &old
            ));
            assert!(std::fs::read_to_string(&marker).unwrap().contains("locked"));
        } else {
            assert_eq!(std::fs::read_to_string(&marker).unwrap(), "published");
            assert_eq!(
                h.state.capture.clipboard_png.as_ref().unwrap().as_ref(),
                &png
            );
        }
        for child in &mut h.state.children {
            child.wait().unwrap();
        }
    }
}

#[test]
#[ignore = "requires a readable render node; isolated GPU screenshot, no physical seat"]
fn capture_review_toolbar_pixels_match_scaled_hit_targets() {
    let mut h = Harness::new();
    h.request(Request::Create(true));
    let output = h.state.outputs.primary().unwrap().clone();
    output.change_current_state(
        None,
        None,
        Some(smithay::output::Scale::Fractional(1.5)),
        None,
    );
    h.state.reconcile_outputs(vec![("test".into(), output)]);
    freeze(&mut h, true);
    drag(&mut h, (600., 370.), (810., 460.));
    let dir = std::env::var_os("LINGXI_CAPTURE_UX_ARTIFACT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("lingxi-capture-ux-{}", std::process::id()))
        });
    let path = dir.join("review.ppm");
    super::capture_scene(&h, &path);
    let bytes = std::fs::read(path).unwrap();
    let header = b"P6\n1280 720\n255\n";
    assert!(bytes.starts_with(header));
    let rgb = &bytes[header.len()..];
    let selection = h.state.capture.selection.as_ref().unwrap();
    for rect in selection.toolbar_bounds().unwrap() {
        let p: Point<i32, smithay::utils::Physical> =
            Point::<f64, Logical>::from((rect.loc.x as f64 + 5., rect.loc.y as f64 + 10.))
                .to_physical(selection.geometry.scale)
                .to_i32_round();
        let offset = (p.y as usize * 1280 + p.x as usize) * 3;
        assert_eq!(
            &rgb[offset..offset + 3],
            &[26, 31, 42],
            "toolbar pixels and pointer target must use the same scaled coordinates"
        );
    }
    let rgba = rgb
        .chunks_exact(3)
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    std::fs::write(
        dir.join("review.png"),
        lingxi_image::Image::new(1280, 720, rgba)
            .unwrap()
            .png()
            .unwrap(),
    )
    .unwrap();
    eprintln!("Capture review artifacts: {}", dir.display());
}
