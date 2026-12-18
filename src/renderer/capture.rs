//! GPU capture shared by DRM, nested and offscreen backends.
use crate::{
    compositor::{
        LingxiState,
        capture::{CaptureGeometry, CaptureSource},
    },
    renderer::{elements::LingxiRenderElement, scene, shaders::LingxiShaders},
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen, TextureMapping,
            damage::OutputDamageTracker,
            element::{AsRenderElements, surface::WaylandSurfaceRenderElement},
            gles::{GlesRenderer, GlesTexture},
        },
    },
    utils::{Rectangle, Transform},
};

pub(crate) fn source_elements(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &LingxiState,
    source: &CaptureSource,
    geometry: &CaptureGeometry,
    cursor: bool,
) -> Result<Vec<LingxiRenderElement>, String> {
    source_elements_for(
        renderer,
        shaders,
        state,
        source,
        geometry,
        cursor,
        scene::Purpose::ScreenCast,
    )
}

fn source_elements_for(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &LingxiState,
    source: &CaptureSource,
    geometry: &CaptureGeometry,
    cursor: bool,
    purpose: scene::Purpose,
) -> Result<Vec<LingxiRenderElement>, String> {
    match source {
        CaptureSource::Output(_, output) => Ok(if purpose == scene::Purpose::ScreenCast {
            scene::build_scene_content(renderer, shaders, state, output, cursor)
        } else {
            scene::build_scene_content_for(renderer, shaders, state, output, cursor, purpose)
        }),
        CaptureSource::Window(id, _) => {
            let window = state
                .window_by_id(*id)
                .ok_or("capture window disappeared")?;
            let location = smithay::utils::Point::<i32, smithay::utils::Logical>::from((
                -geometry.bounds.loc.x,
                -geometry.bounds.loc.y,
            ));
            let mut elements = Vec::new();
            if cursor
                && state.controls.mode == crate::input::controls::Mode::Normal
                && state.is_visible(&window)
                && state
                    .surface_under(state.pointer_location)
                    .and_then(|(surface, _)| state.surface_window(&surface))
                    .as_ref()
                    == Some(&window)
            {
                if let Some(origin) = state.window_surface_origin(&window) {
                    if let Some(output) = state
                        .window_output_id(&window)
                        .and_then(|id| state.outputs.output(id))
                    {
                        crate::renderer::cursor::push_cursor_at(
                            renderer,
                            state,
                            output,
                            Some(origin + geometry.bounds.loc),
                            &mut elements,
                        );
                    }
                }
            }
            let root = window.toplevel().map(|t| {
                smithay::backend::renderer::element::Id::from_wayland_resource(t.wl_surface())
            });
            for element in window.render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(
                renderer,
                location.to_physical_precise_round(geometry.scale),
                geometry.scale,
                1.,
            ) {
                use smithay::backend::renderer::element::Element;
                if root.as_ref() == Some(element.id()) {
                    elements.push(state.scene_cache.decorations.borrow_mut().surface(
                        *id,
                        super::decoration::SurfaceView::WindowCapture,
                        element,
                        shaders.as_ref().map(|shaders| shaders.rounded.clone()),
                        state.config.decoration.rounding as f32 * geometry.scale.x as f32,
                    ));
                    continue;
                }
                elements.push(LingxiRenderElement::Surface(element));
            }
            Ok(elements)
        }
    }
}
pub(crate) fn screenshot(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &LingxiState,
    source: &CaptureSource,
    cursor: bool,
    background: [f32; 4],
) -> Result<(lingxi_image::Image, CaptureGeometry), String> {
    image_for(
        renderer,
        shaders,
        state,
        source,
        cursor,
        background,
        scene::Purpose::Screenshot,
    )
}

pub(crate) fn image_for(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &LingxiState,
    source: &CaptureSource,
    cursor: bool,
    background: [f32; 4],
    purpose: scene::Purpose,
) -> Result<(lingxi_image::Image, CaptureGeometry), String> {
    let geometry = source
        .geometry(state)
        .ok_or("capture source is unavailable")?;
    let mut target: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (geometry.size.w, geometry.size.h).into())
        .map_err(|e| e.to_string())?;
    let elements =
        source_elements_for(renderer, shaders, state, source, &geometry, cursor, purpose)?;
    let mut framebuffer = renderer.bind(&mut target).map_err(|e| e.to_string())?;
    let mut tracker = OutputDamageTracker::new(geometry.size, geometry.scale, Transform::Normal);
    let color = if matches!(source, CaptureSource::Window(..)) {
        [0., 0., 0., 0.]
    } else {
        background
    };
    tracker
        .render_output(renderer, &mut framebuffer, 0, &elements, color)
        .map_err(|e| e.to_string())?;
    let mapping = renderer
        .copy_framebuffer(
            &framebuffer,
            Rectangle::from_size((geometry.size.w, geometry.size.h).into()),
            Fourcc::Abgr8888,
        )
        .map_err(|e| e.to_string())?;
    drop(framebuffer);
    let flipped = !mapping.flipped();
    let pixels = renderer.map_texture(&mapping).map_err(|e| e.to_string())?;
    let stride = geometry.size.w as usize * 4;
    let height = geometry.size.h as usize;
    let mut rgba = Vec::with_capacity(stride * height);
    for y in 0..height {
        let row = if flipped { height - 1 - y } else { y };
        rgba.extend_from_slice(&pixels[row * stride..(row + 1) * stride]);
    }
    // GLES render targets are premultiplied; the editor/PNG contract is straight RGBA.
    for p in rgba.chunks_exact_mut(4) {
        if p[3] > 0 && p[3] < 255 {
            for c in 0..3 {
                p[c] = ((p[c] as u32 * 255 + p[3] as u32 / 2) / p[3] as u32).min(255) as u8;
            }
        }
    }
    let image = lingxi_image::Image::new(geometry.size.w as u32, geometry.size.h as u32, rgba)
        .map_err(|e| e.to_string())?;
    Ok((image, geometry))
}
pub(crate) fn process(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &mut LingxiState,
    background: [f32; 4],
) {
    process_protocol(renderer, shaders, state, background);
    if state.locked || state.input_paused {
        if state.controls.mode == crate::input::controls::Mode::Capture {
            state.end_input_mode();
        }
        state.capture.pending.clear();
        state.capture.selection = None;
        return;
    }
    if state
        .capture
        .selection
        .as_ref()
        .is_some_and(|s| s.source.geometry(state).as_ref() != Some(&s.geometry))
    {
        state.end_input_mode();
    }
    let pending = std::mem::take(&mut state.capture.pending);
    for request in pending {
        match screenshot(
            renderer,
            shaders,
            state,
            &request.source,
            request.cursor,
            background,
        ) {
            Ok((image, geometry)) => {
                if request.region {
                    state.install_frozen_screenshot(request, image, geometry);
                } else {
                    let output = request.source.output_hint(state);
                    state.deliver_screenshot(image, request.edit, output);
                }
            }
            Err(error) => {
                state.end_input_mode();
                state.show_notice(&format!("截图失败：{error}"));
            }
        }
    }
}
pub(crate) fn selection_elements(
    renderer: &mut GlesRenderer,
    state: &LingxiState,
    output: &smithay::output::Output,
) -> Option<Vec<LingxiRenderElement>> {
    use smithay::backend::renderer::element::{
        Kind, memory::MemoryRenderBufferRenderElement, solid::SolidColorRenderElement,
    };
    let selection = state.capture.selection.as_ref()?;
    let CaptureSource::Output(_, source) = &selection.source else {
        return None;
    };
    if source != output {
        return None;
    }
    let mut elements = Vec::new();
    crate::renderer::cursor::push_cursor(renderer, state, output, &mut elements);
    if let Some(bounds) = selection.toolbar_bounds() {
        for (index, bounds) in bounds.into_iter().enumerate() {
            let copying = matches!(
                selection.phase,
                crate::compositor::capture::SelectionPhase::Copying { .. }
            );
            let cached = if copying && index == 0 {
                &selection.copying
            } else {
                &selection.toolbar[index]
            };
            let source = Rectangle::<f64, smithay::utils::Logical>::from_size(
                (cached.size.0 as f64, cached.size.1 as f64).into(),
            );
            if let Ok(button) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                bounds.loc.to_f64().to_physical(selection.geometry.scale),
                &cached.buffer,
                Some(if copying && index == 1 { 0.5 } else { 1. }),
                Some(source),
                Some(bounds.size),
                Kind::Unspecified,
            ) {
                elements.push(LingxiRenderElement::Memory(button));
            }
        }
    }
    if let Ok(hint) = MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        (12., 12.),
        &selection.hint.buffer,
        None,
        None,
        None,
        Kind::Unspecified,
    ) {
        elements.push(LingxiRenderElement::Memory(hint));
    }
    let width = selection.geometry.size.w;
    let height = selection.geometry.size.h;
    let r = selection
        .rectangle()
        .unwrap_or_else(|| Rectangle::from_size((0, 0).into()));
    let rectangles = [
        Rectangle::new((0, 0).into(), (width, r.loc.y).into()),
        Rectangle::new((0, r.loc.y).into(), (r.loc.x, r.size.h).into()),
        Rectangle::new(
            (r.loc.x + r.size.w, r.loc.y).into(),
            (width - r.loc.x - r.size.w, r.size.h).into(),
        ),
        Rectangle::new(
            (0, r.loc.y + r.size.h).into(),
            (width, height - r.loc.y - r.size.h).into(),
        ),
    ];
    for (index, rectangle) in rectangles.into_iter().enumerate() {
        if rectangle.size.w > 0 && rectangle.size.h > 0 {
            elements.push(LingxiRenderElement::Solid(SolidColorRenderElement::new(
                selection.ids[index].clone(),
                rectangle,
                selection.revision,
                [0., 0., 0., 0.4],
                Kind::Unspecified,
            )));
        }
    }
    if r.size.w > 0 && r.size.h > 0 {
        for (index, rectangle) in [
            Rectangle::new(r.loc, (r.size.w, 2).into()),
            Rectangle::new(
                (r.loc.x, r.loc.y + r.size.h - 2).into(),
                (r.size.w, 2).into(),
            ),
            Rectangle::new(r.loc, (2, r.size.h).into()),
            Rectangle::new(
                (r.loc.x + r.size.w - 2, r.loc.y).into(),
                (2, r.size.h).into(),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            elements.push(LingxiRenderElement::Solid(SolidColorRenderElement::new(
                selection.ids[4 + index].clone(),
                rectangle,
                selection.revision,
                [0., 0.8, 1., 1.],
                Kind::Unspecified,
            )));
        }
    }
    let image = MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        (0., 0.),
        &selection.buffer,
        None,
        None,
        None,
        Kind::Unspecified,
    )
    .ok()?;
    elements.push(LingxiRenderElement::CaptureImage(
        super::elements::CaptureImageElement::new(image, selection.geometry.size),
    ));
    Some(elements)
}

fn failed(
    resource:&smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
    reason:smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_frame_v1::FailureReason,
) {
    use smithay::reexports::wayland_server::Resource;
    if let Some(data) = resource.data::<crate::compositor::capture_protocol::FrameData>() {
        let mut frame = data.inner.lock().unwrap();
        if frame.completed {
            return;
        }
        frame.completed = true;
        frame.buffer = None;
        resource.failed(reason);
    }
}
fn process_protocol(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &mut LingxiState,
    background: [f32; 4],
) {
    use crate::compositor::capture_protocol::{SessionData,FrameData,send_constraints};
    use smithay::{backend::allocator::{Buffer as _,dmabuf::Dmabuf},reexports::{wayland_server::{Resource,protocol::wl_output},wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_frame_v1::FailureReason}};
    state.sync_capture_windows();
    state.capture.protocol.formats = <GlesRenderer as Bind<Dmabuf>>::supported_formats(renderer)
        .unwrap_or_default()
        .iter()
        .filter(|f| {
            matches!(
                f.code,
                Fourcc::Argb8888 | Fourcc::Xrgb8888 | Fourcc::Abgr8888 | Fourcc::Xbgr8888
            )
        })
        .copied()
        .collect();
    let sessions = state.capture.protocol.sessions.clone();
    for resource in sessions {
        let Some(data) = resource.data::<SessionData>() else {
            continue;
        };
        let source = data.0.lock().unwrap().source.clone();
        let geometry = source.and_then(|s| s.geometry(state));
        let mut inner = data.0.lock().unwrap();
        if inner.stopped {
            continue;
        }
        if geometry.is_none() {
            inner.stopped = true;
            drop(inner);
            resource.stopped();
            continue;
        }
        if geometry != inner.geometry {
            inner.geometry = geometry;
            inner.last_serial = None;
            drop(inner);
            send_constraints(&resource, data, state);
        }
    }
    let pending = std::mem::take(&mut state.capture.protocol.pending);
    for resource in pending {
        if !resource.is_alive() {
            continue;
        }
        let Some(data) = resource.data::<FrameData>() else {
            continue;
        };
        let (source, geometry, paint_cursor, last_serial, stopped) = {
            let inner = data.session.0.lock().unwrap();
            (
                inner.source.clone(),
                inner.geometry.clone(),
                inner.cursor,
                inner.last_serial,
                inner.stopped,
            )
        };
        if stopped || state.locked || state.input_paused {
            failed(&resource, FailureReason::Stopped);
            continue;
        }
        let Some(source) = source else {
            failed(&resource, FailureReason::Stopped);
            continue;
        };
        let Some(current) = source.geometry(state) else {
            failed(&resource, FailureReason::Stopped);
            continue;
        };
        if geometry.as_ref() != Some(&current) {
            let mut session = data.session.0.lock().unwrap();
            session.geometry = Some(current.clone());
            session.last_serial = None;
            let parent = session.resource.as_ref().and_then(|r| r.upgrade().ok());
            drop(session);
            if let Some(parent) = parent {
                send_constraints(&parent, &data.session, state);
            }
            failed(&resource, FailureReason::BufferConstraints);
            continue;
        }
        if last_serial == Some(state.capture.serial) {
            state.capture.protocol.pending.push(resource);
            continue;
        }
        let buffer = data.inner.lock().unwrap().buffer.clone();
        let Some(buffer) = buffer.filter(Resource::is_alive) else {
            failed(&resource, FailureReason::BufferConstraints);
            continue;
        };
        let result = if let Ok(dmabuf) = smithay::wayland::dmabuf::get_dmabuf(&buffer) {
            if dmabuf.size().w != current.size.w
                || dmabuf.size().h != current.size.h
                || !state.capture.protocol.formats.contains(&dmabuf.format())
            {
                Err(FailureReason::BufferConstraints)
            } else {
                let mut dmabuf = dmabuf.clone();
                let elements =
                    source_elements(renderer, shaders, state, &source, &current, paint_cursor);
                match elements {
                    Err(_) => Err(FailureReason::Unknown),
                    Ok(elements) => {
                        let mut tracker = OutputDamageTracker::new(
                            current.size,
                            current.scale,
                            Transform::Normal,
                        );
                        match renderer.bind(&mut dmabuf) {
                            Err(_) => Err(FailureReason::BufferConstraints),
                            Ok(mut framebuffer) => tracker
                                .render_output(
                                    renderer,
                                    &mut framebuffer,
                                    0,
                                    &elements,
                                    if matches!(source, CaptureSource::Window(..)) {
                                        [0., 0., 0., 0.]
                                    } else {
                                        background
                                    },
                                )
                                .map_err(|_| FailureReason::Unknown)
                                .and_then(|result| {
                                    result.sync.wait().map_err(|_| FailureReason::Unknown)
                                }),
                        }
                    }
                }
            }
        } else {
            let valid = smithay::wayland::shm::with_buffer_contents(&buffer, |_, length, info| {
                valid_shm(length, info, current.size.w, current.size.h)
            })
            .unwrap_or(false);
            if !valid {
                Err(FailureReason::BufferConstraints)
            } else {
                match screenshot(renderer,shaders,state,&source,paint_cursor,background){
                    Err(_)=>Err(FailureReason::Unknown),
                    Ok((image,_))=>smithay::wayland::shm::with_buffer_contents_mut(&buffer,|pointer,length,info|{
                        if !valid_shm(length,info,current.size.w,current.size.h){return Err(FailureReason::BufferConstraints);}
                        let row_bytes=image.width as usize*4;let mut row=vec![0u8;row_bytes];
                        for y in 0..image.height as usize{
                            for (out,pixel)in row.chunks_exact_mut(4).zip(image.rgba[y*row_bytes..(y+1)*row_bytes].chunks_exact(4)){
                                let alpha=if info.format==smithay::reexports::wayland_server::protocol::wl_shm::Format::Xrgb8888{255}else{pixel[3]};
                                for (channel,src)in [(0,2),(1,1),(2,0)]{out[channel]=((pixel[src]as u16*pixel[3] as u16+127)/255)as u8;}out[3]=alpha;
                            }
                            // SAFETY: validated offset, stride and row range. No Rust references
                            // are made to shared memory which the client can concurrently mutate.
                            unsafe{std::ptr::copy_nonoverlapping(row.as_ptr(),pointer.add(info.offset as usize+y*info.stride as usize),row_bytes);}
                        }
                        Ok(())
                    }).unwrap_or(Err(FailureReason::BufferConstraints)),
                }
            }
        };
        match result {
            Err(reason) => failed(&resource, reason),
            Ok(()) => {
                let mut frame = data.inner.lock().unwrap();
                frame.completed = true;
                frame.buffer = None;
                drop(frame);
                data.session.0.lock().unwrap().last_serial = Some(state.capture.serial);
                resource.transform(wl_output::Transform::Normal);
                resource.damage(0, 0, current.size.w, current.size.h);
                let time: std::time::Duration = state.clock.now().into();
                let seconds = time.as_secs();
                resource.presentation_time(
                    (seconds >> 32) as u32,
                    seconds as u32,
                    time.subsec_nanos(),
                );
                resource.ready();
                if let CaptureSource::Window(id, _) = &source {
                    if let Some(window) = state.window_by_id(*id) {
                        if let Some(output) = state
                            .window_output_id(&window)
                            .and_then(|id| state.outputs.output(id))
                            .or_else(|| state.outputs.primary())
                        {
                            window.send_frame(
                                output,
                                time,
                                Some(std::time::Duration::from_millis(16)),
                                |_, _| Some(output.clone()),
                            );
                        }
                    }
                }
            }
        }
    }
}
fn valid_shm(
    length: usize,
    info: smithay::wayland::shm::BufferData,
    width: i32,
    height: i32,
) -> bool {
    use smithay::reexports::wayland_server::protocol::wl_shm::Format;
    if info.width != width
        || info.height != height
        || info.offset < 0
        || info.stride < 0
        || !matches!(info.format, Format::Argb8888 | Format::Xrgb8888)
    {
        return false;
    }
    let row = width as usize * 4;
    if (info.stride as usize) < row {
        return false;
    }
    (info.stride as usize)
        .checked_mul((height - 1) as usize)
        .and_then(|v| v.checked_add(info.offset as usize))
        .and_then(|v| v.checked_add(row))
        .is_some_and(|end| end <= length)
}
