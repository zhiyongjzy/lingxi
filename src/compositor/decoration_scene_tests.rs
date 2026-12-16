//! Real client pixels and incremental GLES damage, without a physical display.
use super::*;
use crate::{
    compositor::capture::CaptureSource,
    renderer::{scene, shaders::LingxiShaders},
};
use smithay::{
    backend::{
        allocator::{Fourcc, gbm::GbmDevice},
        egl::{EGLContext, EGLDisplay},
        renderer::{
            Bind, ExportMem, Offscreen, TextureMapping,
            damage::OutputDamageTracker,
            element::{Element, Id},
            gles::{GlesRenderer, GlesTexture},
        },
    },
    output::Output,
    utils::{DeviceFd, Rectangle, SERIAL_COUNTER, Transform},
};

// Drop GPU objects before the renderer; assertions run after releasing frames.
struct Probe {
    texture: GlesTexture,
    tracker: OutputDamageTracker,
    shaders: Option<LingxiShaders>,
    h: Harness,
    source: CaptureSource,
    output: Output,
    ids: Vec<u32>,
    renderer: GlesRenderer,
}

impl Probe {
    fn new(window_capture: bool, count: usize) -> Self {
        let path = std::env::var_os("LINGXI_TEST_RENDER_NODE")
            .unwrap_or_else(|| "/dev/dri/renderD128".into());
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).unwrap();
        // SAFETY: EGL retains GBM; this test renders on one thread.
        let display = unsafe { EGLDisplay::new(gbm) }.unwrap();
        let context = EGLContext::new(&display).unwrap();
        let mut renderer = unsafe { GlesRenderer::new(context) }.unwrap();
        let shaders = LingxiShaders::compile(&mut renderer);
        assert!(shaders.is_some());
        let mut config = LingxiConfig::default();
        config.decoration.shadow_enabled = false;
        let mut h = Harness::with_config(config);
        let ids = (0..count)
            .map(|_| h.request(Request::Create(true)))
            .collect::<Vec<_>>();
        let output = h.state.primary_output().unwrap().clone();
        let source = if window_capture {
            let window = h.window(ids[0]);
            CaptureSource::Window(
                h.state.window_id(&window).unwrap(),
                window.toplevel().unwrap().wl_surface().clone(),
            )
        } else {
            CaptureSource::Output(h.state.outputs.output_id(&output).unwrap(), output.clone())
        };
        let geometry = source.geometry(&h.state).unwrap();
        let texture = renderer
            .create_buffer(Fourcc::Abgr8888, (geometry.size.w, geometry.size.h).into())
            .unwrap();
        let tracker = if window_capture {
            OutputDamageTracker::new(geometry.size, geometry.scale, Transform::Normal)
        } else {
            OutputDamageTracker::from_output(&output)
        };
        Self {
            texture,
            tracker,
            shaders,
            h,
            source,
            output,
            ids,
            renderer,
        }
    }

    fn frame(&mut self, age: usize) -> (bool, Vec<u8>) {
        crate::renderer::wallpaper::prepare(&mut self.renderer, &mut self.h.state);
        let geometry = self.source.geometry(&self.h.state).unwrap();
        let elements = match &self.source {
            CaptureSource::Output(..) => scene::build_scene(
                &mut self.renderer,
                &self.shaders,
                &self.h.state,
                &self.output,
                false,
            ),
            CaptureSource::Window(..) => crate::renderer::capture::source_elements(
                &mut self.renderer,
                &self.shaders,
                &self.h.state,
                &self.source,
                &geometry,
                false,
            )
            .unwrap(),
        };
        let mut framebuffer = self.renderer.bind(&mut self.texture).unwrap();
        let result = self
            .tracker
            .render_output(
                &mut self.renderer,
                &mut framebuffer,
                age,
                &elements,
                [0.1, 0.1, 0.1, 1.],
            )
            .unwrap();
        let damaged = result.damage.is_some();
        result.sync.wait().unwrap();
        drop(result);
        let mapping = self
            .renderer
            .copy_framebuffer(
                &framebuffer,
                Rectangle::from_size((geometry.size.w, geometry.size.h).into()),
                Fourcc::Abgr8888,
            )
            .unwrap();
        drop(framebuffer);
        let flipped = !mapping.flipped();
        let pixels = self.renderer.map_texture(&mapping).unwrap();
        let stride = geometry.size.w as usize * 4;
        let height = geometry.size.h as usize;
        let mut rgba = Vec::with_capacity(stride * height);
        for y in 0..height {
            let row = if flipped { height - 1 - y } else { y };
            rgba.extend_from_slice(&pixels[row * stride..(row + 1) * stride]);
        }
        (damaged, rgba)
    }

    fn reload(&mut self, update: impl FnOnce(&mut LingxiConfig)) {
        let mut next = self.h.state.config.clone();
        update(&mut next);
        let prepared = self.h.state.prepare_config(next).unwrap();
        self.h.state.apply_config(prepared);
    }
}

#[test]
#[ignore = "requires a readable GPU render node; does not acquire DRM master or a seat"]
fn decoration_gpu_hot_reload_redraws_radius_colors_width_and_zero_transitions() {
    let mut probe = Probe::new(false, 2);
    let (damaged, mut previous) = probe.frame(0);
    assert!(damaged);
    assert!(!probe.frame(1).0);
    for phase in 0..8 {
        probe.reload(|config| match phase {
            0 => config.decoration.rounding = 24,
            1 => config.decoration.rounding = 0,
            2 => config.decoration.rounding = 12,
            3 => config.general.active_border_color = [1., 0., 0., 1.],
            4 => config.general.inactive_border_color = [0., 0., 1., 1.],
            5 => config.general.border_size = 6,
            6 => config.general.border_size = 0,
            _ => config.general.border_size = 2,
        });
        let (damaged, pixels) = probe.frame(1);
        assert!(
            damaged,
            "decoration reload phase {phase} must damage static windows"
        );
        assert_ne!(pixels, previous, "phase {phase} must change actual pixels");
        let (damaged, repeated) = probe.frame(1);
        assert!(!damaged, "unchanged phase {phase} must have zero damage");
        assert_eq!(pixels, repeated);
        previous = pixels;
    }
    probe.reload(|_| {});
    assert!(!probe.frame(1).0, "identical config must not cause damage");
    probe.h.request(Request::FrameOnly(probe.ids[0]));
    assert!(
        !probe.frame(1).0,
        "a callback-only client commit must retain zero damage"
    );
}

#[test]
#[ignore = "requires a readable GPU render node; does not acquire DRM master or a seat"]
fn decoration_gpu_window_capture_uses_its_own_rounding_revision_history() {
    let mut probe = Probe::new(true, 1);
    let (_, mut previous) = probe.frame(0);
    assert!(!probe.frame(1).0);
    for radius in [24, 0, 12] {
        // An output scene built between capture frames must not consume the
        // capture's style revision or mix its client commit namespace.
        probe.reload(|config| config.decoration.rounding = radius);
        drop(scene::build_scene(
            &mut probe.renderer,
            &probe.shaders,
            &probe.h.state,
            &probe.output,
            false,
        ));
        let (damaged, pixels) = probe.frame(1);
        assert!(damaged);
        assert_ne!(pixels, previous);
        assert!(!probe.frame(1).0);
        previous = pixels;
    }
}

#[test]
#[ignore = "requires a readable GPU render node; does not acquire DRM master or a seat"]
fn decoration_gpu_parent_focus_border_stays_below_its_foreground_dialog() {
    let mut probe = Probe::new(false, 2);
    let parent_id = probe.ids[0];
    let child_id = probe.ids[1];
    let parent = probe.h.window(parent_id);
    let child = probe.h.window(child_id);
    for window in [&parent, &child] {
        probe.h.state.set_keyboard_focus_with_selection(
            Some(window.toplevel().unwrap().wl_surface().clone()),
            SERIAL_COUNTER.next_serial(),
        );
        probe.h.state.toggle_floating();
    }
    probe.h.request(Request::Parent(child_id, Some(parent_id)));
    probe
        .h
        .request(Request::Paint(parent_id, [20, 20, 200, 255]));
    probe
        .h
        .request(Request::Paint(child_id, [220, 80, 20, 255]));
    for (window, x, y) in [(&parent, 100., 100.), (&child, 90., 95.)] {
        probe.h.state.set_floating_geo(
            window,
            crate::layout::WindowGeometry {
                x,
                y,
                width: 64.,
                height: 64.,
            },
            false,
        );
    }
    probe.h.state.set_keyboard_focus_with_selection(
        Some(parent.toplevel().unwrap().wl_surface().clone()),
        SERIAL_COUNTER.next_serial(),
    );
    probe.reload(|config| config.general.active_border_color = [1., 0., 0., 1.]);
    probe.h.state.space.refresh();
    let parent_root = Id::from_wayland_resource(parent.toplevel().unwrap().wl_surface());
    let child_root = Id::from_wayland_resource(child.toplevel().unwrap().wl_surface());
    let elements = scene::build_scene(
        &mut probe.renderer,
        &probe.shaders,
        &probe.h.state,
        &probe.output,
        false,
    );
    let parent_index = elements
        .iter()
        .position(|element| element.id() == &parent_root)
        .unwrap();
    let child_index = elements
        .iter()
        .position(|element| element.id() == &child_root)
        .unwrap();
    let border_index = elements
        .iter()
        .position(|element| {
            matches!(element,
        crate::renderer::elements::LingxiRenderElement::Solid(solid)
            if solid.color() == [1., 0., 0., 1.].into())
        })
        .unwrap();
    assert!(child_index < parent_index && parent_index < border_index);
    drop(elements);
    let (_, pixels) = probe.frame(0);
    let point = (120 * 1280 + 99) * 4;
    assert_eq!(
        &pixels[point..point + 4],
        &[20, 80, 220, 255],
        "the child must cover the focused parent's border"
    );
    assert!(!probe.frame(1).0);
}
