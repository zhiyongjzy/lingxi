//! 共享渲染场景构建 — DRM、winit 与离屏后端共用
//!
//! 统一负责: 光标、layer shell、窗口边框、圆角和投影。
//! 后端都调用 build_scene() 得到 Vec<LingxiRenderElement>，再交给
//! OutputDamageTracker::render_output。

use smithay::{
    backend::renderer::{
        element::{
            AsRenderElements, Id, Kind,
            memory::MemoryRenderBufferRenderElement,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
        },
        gles::{GlesRenderer, Uniform, element::PixelShaderElement},
    },
    desktop::layer_map_for_output,
    output::Output,
    utils::{Logical, Physical, Point as SmithayPoint, Rectangle, Scale, Size},
    wayland::shell::wlr_layer::Layer,
};

use crate::compositor::{LingxiState, WindowId, geometry::OutputGeometry, outputs::OutputId};
use crate::renderer::shaders::LingxiShaders;
use crate::renderer::{decoration::SurfaceView, elements::LingxiRenderElement};

/// Stable identities let the damage tracker recognize unchanged decorations.
pub struct SceneCache {
    pub(crate) cursor: std::cell::RefCell<super::cursor::CursorThemeCache>,
    pub(crate) wallpaper: super::wallpaper::WallpaperCache,
    hud: std::cell::RefCell<std::collections::HashMap<OutputId, crate::renderer::hud::HudCache>>,
    pub(crate) font: Option<crate::renderer::hud::Font>,
    pub(crate) lock_id: Id,
    pub(crate) native_lock: std::cell::RefCell<super::lock::Cache>,
    pub(crate) greeter: std::cell::RefCell<super::greeter::Cache>,
    pub(crate) notifications: std::cell::RefCell<super::notifications::Cache>,
    pub(crate) osd: std::cell::RefCell<super::osd::Cache>,
    pub(crate) decorations: std::cell::RefCell<super::decoration::Cache>,
    shadows: std::cell::RefCell<std::collections::HashMap<(WindowId, OutputId), ShadowCache>>,
}
impl Default for SceneCache {
    fn default() -> Self {
        Self::new()
    }
}
#[derive(PartialEq, Clone, Copy)]
struct ShadowStyle {
    size: (i32, i32),
    radius: f32,
    range: i32,
    color: [f32; 4],
    offset: (f32, f32),
}
struct ShadowCache {
    element: PixelShaderElement,
    style: ShadowStyle,
}
impl SceneCache {
    pub fn new() -> Self {
        Self {
            cursor: std::cell::RefCell::new(super::cursor::CursorThemeCache::default()),
            wallpaper: super::wallpaper::WallpaperCache::default(),
            hud: std::cell::RefCell::new(std::collections::HashMap::new()),
            font: crate::renderer::hud::Font::load(),
            lock_id: Id::new(),
            native_lock: Default::default(),
            greeter: Default::default(),
            notifications: Default::default(),
            osd: Default::default(),
            decorations: Default::default(),
            shadows: std::cell::RefCell::new(std::collections::HashMap::new()),
        }
    }
    pub fn remove_window(&self, window: WindowId) {
        self.decorations.borrow_mut().remove_window(window);
        self.shadows.borrow_mut().retain(|(id, _), _| *id != window);
    }
    pub(crate) fn render_hint(&self, lines: Vec<String>, size: (i32, i32)) -> super::hud::HudCache {
        super::hud::render(lines, size, self.font.as_ref())
    }
    pub(crate) fn retain_outputs(&self, active: &[OutputId]) {
        self.decorations.borrow_mut().retain_outputs(active);
        self.native_lock.borrow_mut().retain_outputs(active);
        self.greeter.borrow_mut().retain_outputs(active);
        self.notifications.borrow_mut().retain_outputs(active);
        self.osd.borrow_mut().retain_outputs(active);
        self.hud.borrow_mut().retain(|id, _| active.contains(id));
        self.shadows
            .borrow_mut()
            .retain(|(_, id), _| active.contains(id));
    }
}

/// 构建完整渲染场景 (绘制顺序: 越靠前越在上层)
///
/// 顺序: 锁屏 (最顶) → 光标 → 上层 layer → 窗口组(内容/弹窗、边框、投影) → 下层 layer
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Display,
    Screenshot,
    ScreenCast,
}

pub fn build_scene(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &LingxiState,
    output: &Output,
    draw_cursor: bool,
) -> Vec<LingxiRenderElement> {
    build_scene_for(
        renderer,
        shaders,
        state,
        output,
        draw_cursor,
        Purpose::Display,
    )
}
pub(crate) fn build_scene_content(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &LingxiState,
    output: &Output,
    draw_cursor: bool,
) -> Vec<LingxiRenderElement> {
    build_scene_for(
        renderer,
        shaders,
        state,
        output,
        draw_cursor,
        Purpose::ScreenCast,
    )
}
pub(crate) fn build_scene_content_for(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &LingxiState,
    output: &Output,
    draw_cursor: bool,
    purpose: Purpose,
) -> Vec<LingxiRenderElement> {
    build_scene_for(renderer, shaders, state, output, draw_cursor, purpose)
}
fn build_scene_for(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &LingxiState,
    output: &Output,
    draw_cursor: bool,
    purpose: Purpose,
) -> Vec<LingxiRenderElement> {
    // Display-only system overlays share one path even when a lock or screenshot
    // selection replaces the desktop. Capture purposes never contain an OSD.
    let selection = if purpose == Purpose::Display && !state.locked {
        super::capture::selection_elements(renderer, state, output)
    } else {
        None
    };
    let elements = selection.unwrap_or_else(|| {
        build_scene_body(
            renderer,
            shaders,
            state,
            output,
            draw_cursor && purpose != Purpose::Display,
            purpose,
        )
    });
    if purpose == Purpose::Display {
        // Keep cursor > OSD > desktop/lock/selection in one display composition
        // path. Cursor capture remains an explicit choice for capture purposes.
        let mut overlays = Vec::new();
        if draw_cursor && !state.locked {
            super::cursor::push_cursor(renderer, state, output, &mut overlays);
        }
        super::osd::push(renderer, state, output, &mut overlays);
        overlays.extend(elements);
        return overlays;
    }
    elements
}
fn build_scene_body(
    renderer: &mut GlesRenderer,
    shaders: &Option<LingxiShaders>,
    state: &LingxiState,
    output: &Output,
    draw_cursor: bool,
    purpose: Purpose,
) -> Vec<LingxiRenderElement> {
    let mut elements: Vec<LingxiRenderElement> = Vec::new();
    let Some(coordinates) = OutputGeometry::new(&state.space, output) else {
        return elements;
    };
    let Some(output_id) = state.outputs.output_id(output) else {
        return elements;
    };
    if state.greeter.is_some() {
        super::greeter::push(
            renderer,
            state,
            output,
            output_id,
            &coordinates,
            &mut elements,
        );
        return elements;
    }

    if state.native_lock_active() {
        super::lock::push(
            renderer,
            state,
            output,
            output_id,
            &coordinates,
            &mut elements,
        );
        return elements;
    }

    if draw_cursor {
        super::cursor::push_cursor(renderer, state, output, &mut elements);
    }

    // Overlay is above applications/layers and below the cursor. Stable cached
    // memory buffers mean unchanged help/mode text does not damage every frame.
    if let Some(lines) = state.hud_lines().filter(|_| {
        purpose == Purpose::Display || state.controls.mode != crate::input::controls::Mode::Capture
    }) {
        let geo = state.space.output_geometry(output).unwrap_or_default();
        let w = (geo.size.w - 24).clamp(64, 1000);
        let h = ((lines.len() as i32 * 26) + 26).min(geo.size.h.max(1));
        let mut buffers = state.scene_cache.hud.borrow_mut();
        if buffers
            .get(&output_id)
            .is_none_or(|cache| cache.lines != lines || cache.size != (w, h))
        {
            buffers.insert(
                output_id,
                crate::renderer::hud::render(lines, (w, h), state.scene_cache.font.as_ref()),
            );
        }
        if let Some(cached) = buffers.get(&output_id) {
            let pos = coordinates.global_to_physical_float(
                (
                    (geo.loc.x + (geo.size.w - w) / 2) as f64,
                    (geo.loc.y + (geo.size.h - h) / 2) as f64,
                )
                    .into(),
            );
            if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                pos,
                &cached.buffer,
                None,
                None,
                None,
                Kind::Unspecified,
            ) {
                elements.push(LingxiRenderElement::Memory(element));
            }
        }
    }

    if purpose != Purpose::ScreenCast {
        super::notifications::push(renderer, state, output, &mut elements);
    }

    // Cursor rectangles are parent-local; placement uses current screen geometry.
    if let (Some(popup), Some(pos)) = (&state.ime_popup, state.input_popup_location()) {
        let popup_elements = render_elements_from_surface_tree(
            renderer,
            popup.wl_surface(),
            coordinates.global_to_physical(pos),
            coordinates.scale,
            1.0,
            Kind::Unspecified,
        );
        elements.extend(popup_elements.into_iter().map(LingxiRenderElement::Surface));
    }

    // --- 上层 layer (Overlay/Top) ---
    push_layer_surfaces(renderer, output, &mut elements, true);

    // --- 窗口 (圆角) + 投影 ---
    let rounding = state.config.decoration.rounding as f32;
    let shadow_enabled = state.config.decoration.shadow_enabled;
    let shadow_range = state.config.decoration.shadow_range as i32;
    let shadow_color = state.config.decoration.shadow_color;
    let shadow_off = (
        state.config.decoration.shadow_offset_x,
        state.config.decoration.shadow_offset_y,
    );

    let ordered = state.presented_windows();
    let focused = state.focused_window();

    for (draw_idx, window) in ordered.iter().enumerate() {
        let window_id = state.window_id(window).unwrap();
        let loc = state.space.element_location(window).unwrap_or_default();
        let geo = window.geometry();
        // loc 是可见内容位置; buffer 需画在 render_loc = loc - geo.loc
        // 才能让可见内容落在 loc, 与 Smithay 的命中检测 (element_under/bbox) 一致
        let render_loc = state.window_surface_origin(window).unwrap_or_default();
        let win_x = loc.x;
        let win_y = loc.y;
        // 全屏窗口: 优先用 compositor 自己的 target size (animations.target),
        // 避免渲染时还用 client 旧 geometry() 导致看起来没全屏
        let is_fs = state.is_window_fullscreen(window);
        let (win_w, win_h) = if is_fs {
            if let Some(target) = state.animations.get_target(window) {
                (target.width as i32, target.height as i32)
            } else {
                (geo.size.w, geo.size.h)
            }
        } else {
            (geo.size.w, geo.size.h)
        };
        tracing::trace!(
            "[scene] draw_idx={} pos=({},{}) size={}x{} fullscreen={}",
            draw_idx,
            win_x,
            win_y,
            win_w,
            win_h,
            is_fs
        );

        let window_elements = window.render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(
            renderer,
            coordinates.global_to_physical(render_loc),
            coordinates.scale,
            1.0,
        );

        // Surface-tree order is already front-to-back. Identify the root by its
        // Wayland resource rather than assuming it is the final element: clients
        // can have both above-parent and below-parent subsurfaces.
        use smithay::backend::renderer::element::Element;
        let root_id = window
            .toplevel()
            .map(|t| Id::from_wayland_resource(t.wl_surface()));
        for element in window_elements {
            if root_id.as_ref() == Some(element.id()) {
                elements.push(state.scene_cache.decorations.borrow_mut().surface(
                    window_id,
                    SurfaceView::Output(output_id),
                    element,
                    shaders.as_ref().map(|sh| sh.rounded.clone()),
                    rounding * coordinates.scale.x as f32,
                ));
                continue;
            }
            elements.push(LingxiRenderElement::Surface(element));
        }

        // Decorations belong to this window's stacking group. Its own popups
        // and foreground dialogs therefore stay above its border.
        if !is_fs {
            state.scene_cache.decorations.borrow_mut().push_border(
                (window_id, output_id),
                Rectangle::new(loc, (win_w, win_h).into()),
                &coordinates,
                &state.config.general,
                focused.as_ref() == Some(window),
                &mut elements,
            );
        }

        // 投影紧跟在该窗口之后 → 正好位于这个窗口下方
        if shadow_enabled && win_w > 0 && win_h > 0 {
            if let Some(sh) = shaders.as_ref() {
                let area = Rectangle::new(
                    SmithayPoint::<i32, Logical>::from((
                        win_x - shadow_range,
                        win_y - shadow_range,
                    )),
                    Size::from((win_w + 2 * shadow_range, win_h + 2 * shadow_range)),
                );
                let area = coordinates.global_rectangle_to_local(area);
                let pixel_scale = coordinates.scale.x as f32;
                let style = ShadowStyle {
                    size: (
                        (win_w as f32 * pixel_scale).round() as i32,
                        (win_h as f32 * pixel_scale).round() as i32,
                    ),
                    radius: rounding * pixel_scale,
                    range: (shadow_range as f32 * pixel_scale).round() as i32,
                    color: shadow_color,
                    offset: (shadow_off.0 * pixel_scale, shadow_off.1 * pixel_scale),
                };
                let uniforms = || {
                    vec![
                        Uniform::new("shadow_size", (style.size.0 as f32, style.size.1 as f32)),
                        Uniform::new(
                            "shadow_offset",
                            (
                                style.range as f32 + style.offset.0,
                                style.range as f32 + style.offset.1,
                            ),
                        ),
                        Uniform::new("radius", style.radius),
                        Uniform::new("blur", style.range as f32),
                        Uniform::new("shadow_color", shadow_color),
                    ]
                };
                let mut cache = state.scene_cache.shadows.borrow_mut();
                let cached = cache
                    .entry((window_id, output_id))
                    .or_insert_with(|| ShadowCache {
                        element: PixelShaderElement::new(
                            sh.shadow.clone(),
                            area,
                            None,
                            1.0,
                            uniforms(),
                            Kind::Unspecified,
                        ),
                        style,
                    });
                cached.element.resize(area, None);
                if cached.style != style {
                    cached.element.update_uniforms(uniforms());
                    cached.style = style;
                }
                elements.push(LingxiRenderElement::Shadow(cached.element.clone()));
            }
        }
    }

    // --- 下层 layer (Bottom/Background) ---
    push_layer_surfaces(renderer, output, &mut elements, false);
    super::wallpaper::push(state, output, output_id, &mut elements);

    elements
}

/// 收集 layer shell surface (top_layers=true → Overlay/Top；否则 Bottom/Background)
fn push_layer_surfaces(
    renderer: &mut GlesRenderer,
    output: &Output,
    elements: &mut Vec<LingxiRenderElement>,
    top_layers: bool,
) {
    let layer_map = layer_map_for_output(output);
    let scale = Scale::from(output.current_scale().fractional_scale());
    let layers_to_render: Vec<Layer> = if top_layers {
        vec![Layer::Overlay, Layer::Top]
    } else {
        vec![Layer::Bottom, Layer::Background]
    };

    for layer in layers_to_render {
        for layer_surface in layer_map.layers_on(layer) {
            let loc: SmithayPoint<i32, Physical> = match layer_map.layer_geometry(layer_surface) {
                Some(geo) => geo.loc.to_physical_precise_round(scale),
                None => (0, 0).into(),
            };
            let surface_elements = layer_surface
                .render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(
                    renderer, loc, scale, 1.0,
                );
            elements.extend(
                surface_elements
                    .into_iter()
                    .map(LingxiRenderElement::Surface),
            );
        }
    }
}

/// One primary callback output per window tree. Use its actual bounding box,
/// including popups, and preserve output iteration order on equal coverage.
fn callback_output(state: &LingxiState, geometry: Rectangle<i32, Logical>) -> Option<Output> {
    let mut best = None;
    let mut coverage = 0i64;
    for output in state.space.outputs() {
        let overlap = state
            .space
            .output_geometry(output)
            .and_then(|rect| rect.intersection(geometry));
        if let Some(rect) = overlap {
            let area = i64::from(rect.size.w) * i64::from(rect.size.h);
            if area > coverage {
                coverage = area;
                best = Some(output.clone());
            }
        }
    }
    best
}

fn callback_roots(
    state: &LingxiState,
    output: &Output,
) -> Vec<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface> {
    use smithay::desktop::PopupManager;
    let mut roots = Vec::new();
    if state.locked {
        return roots;
    }
    for window in state.presented_windows() {
        let primary = state
            .space
            .element_bbox(&window)
            .and_then(|rect| callback_output(state, rect));
        if primary.as_ref() != Some(output) {
            continue;
        }
        if let Some(toplevel) = window.toplevel() {
            roots.push(toplevel.wl_surface().clone());
            for (popup, _) in PopupManager::popups_for_surface(toplevel.wl_surface()) {
                roots.push(popup.wl_surface().clone());
            }
        }
    }
    if let (Some(popup), Some(position)) = (&state.ime_popup, state.input_popup_location()) {
        if state.space.output_under(position.to_f64()).next() == Some(output) {
            roots.push(popup.wl_surface().clone());
        }
    }
    if let smithay::input::pointer::CursorImageStatus::Surface(surface) = state.effective_cursor() {
        if state.space.output_under(state.pointer_location).next() == Some(output) {
            roots.push(surface);
        }
    }
    let map = layer_map_for_output(output);
    for layer in map.layers() {
        roots.push(layer.wl_surface().clone());
        for (popup, _) in PopupManager::popups_for_surface(layer.wl_surface()) {
            roots.push(popup.wl_surface().clone());
        }
    }
    // Keep full resource equality (including client identity), without making
    // interior-mutable Wayland handles keys in a transient hash collection.
    let mut unique = Vec::new();
    roots.retain(|surface| {
        if unique.contains(surface) {
            false
        } else {
            unique.push(surface.clone());
            true
        }
    });
    roots
}

/// Callback pacing is owned by the output scheduler, not a fixed SDK throttle.
/// Each selected tree receives callbacks only from its primary output.
pub fn send_frames(state: &LingxiState, output: &Output) -> usize {
    use smithay::wayland::compositor::{
        SurfaceAttributes, TraversalAction, with_surface_tree_downward,
    };
    let mut count = 0;
    for root in callback_roots(state, output) {
        with_surface_tree_downward(
            &root,
            (),
            |_, _, _| TraversalAction::DoChildren(()),
            |_, states, _| {
                count += states
                    .cached_state
                    .get::<SurfaceAttributes>()
                    .current()
                    .frame_callbacks
                    .len();
            },
            |_, _, _| true,
        );
        smithay::desktop::utils::send_frames_surface_tree(
            &root,
            output,
            state.start_time.elapsed(),
            None,
            |_, _| Some(output.clone()),
        );
    }
    count
}
