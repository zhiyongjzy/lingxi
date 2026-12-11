//! Independent Wayland annotation client. Image transport is private to its parent.
use eframe::egui;
use lingxi_image::{Annotation, Document, Image, Point, Style};
use std::{
    io::{self, Write},
    sync::{Arc, mpsc},
};

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Select,
    Arrow,
    Rectangle,
    Text,
}
fn editing_text(ctx: &egui::Context) -> bool {
    ctx.memory(|memory| memory.focused())
        .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some())
}
struct Editor {
    image: Arc<Image>,
    document: Document,
    font: Option<Arc<fontdue::Font>>,
    texture: egui::TextureHandle,
    tool: Tool,
    style: Style,
    selected: Option<usize>,
    drag: Option<(Point, Vec<Annotation>)>,
    draft: Option<Annotation>,
    text_at: Option<Point>,
    text: String,
    text_focus: bool,
    text_edit: Option<usize>,
    zoom: Option<f32>,
    last_fit: f32,
    save_path: String,
    status: String,
    clipboard_pipe: bool,
    clipboard_ack: bool,
    result: Option<mpsc::Receiver<Result<String, String>>>,
    preview: Option<mpsc::Receiver<(u64, Result<Image, String>)>>,
    revision: u64,
    preview_pending: bool,
    close_when_ready: bool,
}
impl Editor {
    fn new(
        cc: &eframe::CreationContext<'_>,
        image: Image,
        clipboard_pipe: bool,
        clipboard_ack: bool,
    ) -> Self {
        let font_bytes = lingxi_image::system_font_bytes().ok();
        if let Some(bytes) = &font_bytes {
            let mut fonts = egui::FontDefinitions::default();
            let mut data = egui::FontData::from_owned(bytes.clone());
            data.index = lingxi_image::font_collection_index(bytes);
            fonts
                .font_data
                .insert("lingxi-system".into(), Arc::new(data));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "lingxi-system".into());
            cc.egui_ctx.set_fonts(fonts);
        }
        let font = font_bytes
            .and_then(|b| {
                let index = lingxi_image::font_collection_index(&b);
                fontdue::Font::from_bytes(
                    b,
                    fontdue::FontSettings {
                        collection_index: index,
                        ..Default::default()
                    },
                )
                .ok()
            })
            .map(Arc::new);
        if let Some(gl) = &cc.gl {
            use eframe::glow::HasContext; // The framework makes this context current during creation.
            eprintln!("LINGXI_EDITOR_GL_RENDERER={}", unsafe {
                gl.get_parameter_string(eframe::glow::RENDERER)
            });
        }
        let texture = cc.egui_ctx.load_texture(
            "screenshot",
            egui::ColorImage::from_rgba_unmultiplied(
                [image.width as usize, image.height as usize],
                &image.rgba,
            ),
            egui::TextureOptions::LINEAR,
        );
        let pictures = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default()
            .join("Pictures/Screenshots");
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        Self {
            image: Arc::new(image),
            document: Document::default(),
            font,
            texture,
            tool: Tool::Arrow,
            style: Style::default(),
            selected: None,
            drag: None,
            draft: None,
            text_at: None,
            text: String::new(),
            text_focus: false,
            save_path: pictures
                .join(format!("lingxi-{stamp}.png"))
                .display()
                .to_string(),
            status: String::new(),
            clipboard_pipe,
            clipboard_ack,
            result: None,
            text_edit: None,
            zoom: None,
            last_fit: 1.,
            preview: None,
            revision: 0,
            preview_pending: false,
            close_when_ready: false,
        }
    }
    fn refresh(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.preview_pending = true;
    }
    fn export(&mut self, ctx: &egui::Context, copy: bool) -> bool {
        if self.result.is_some() {
            return false;
        }
        if copy && !self.clipboard_pipe {
            self.status = "当前没有可用的剪贴板连接".into();
            return false;
        }
        let image = self.image.clone();
        let clipboard_ack = self.clipboard_ack;
        let font = self.font.clone();
        let annotations = self.document.annotations.clone();
        let path = self.save_path.clone();
        let ctx = ctx.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        self.result = Some(receiver);
        self.status = "正在处理图片…".into();
        std::thread::spawn(move || {
            let result = (|| -> io::Result<String> {
                let mut doc = Document::default();
                doc.annotations = annotations;
                let png = doc.render(&image, font.as_deref())?.png()?;
                if copy {
                    {
                        let mut out = io::stdout().lock();
                        out.write_all(b"LXICOPY1")?;
                        out.write_all(&(png.len() as u32).to_le_bytes())?;
                        out.write_all(&png)?;
                        out.flush()?;
                    }
                    if clipboard_ack {
                        use std::os::fd::AsFd;
                        let socket = std::os::unix::net::UnixStream::from(
                            io::stdout().as_fd().try_clone_to_owned()?,
                        );
                        socket.set_read_timeout(Some(std::time::Duration::from_secs(10)))?;
                        lingxi_image::read_clipboard_reply(socket)?;
                    }
                    Ok("已复制图片".into())
                } else {
                    let path = std::path::Path::new(&path);
                    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                        std::fs::create_dir_all(parent)?;
                    }
                    let parent = path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or_else(|| std::path::Path::new("."));
                    let mut file = tempfile::NamedTempFile::new_in(parent)?;
                    file.write_all(&png)?;
                    file.persist_noclobber(path).map_err(io::Error::other)?;
                    Ok(format!("已保存：{}", path.display()))
                }
            })()
            .map_err(|e| e.to_string());
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        true
    }
}
impl eframe::App for Editor {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let text_was_focused = editing_text(ctx);
        if ctx.input(|input| input.viewport().close_requested()) && self.result.is_some() {
            self.close_when_ready = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if let Some(receiver) = &self.result {
            match receiver.try_recv() {
                Ok(result) => {
                    if result.is_err() {
                        self.close_when_ready = false;
                    }
                    self.status = result.unwrap_or_else(|e| format!("操作失败：{e}"));
                    self.result = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status = "处理任务已退出".into();
                    self.result = None;
                }
                _ => {}
            }
        }
        if self.result.is_none() && self.close_when_ready {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if let Some(receiver) = &self.preview {
            if let Ok((revision, result)) = receiver.try_recv() {
                self.preview = None;
                if revision == self.revision {
                    match result {
                        Ok(image) => self.texture.set(
                            egui::ColorImage::from_rgba_unmultiplied(
                                [image.width as usize, image.height as usize],
                                &image.rgba,
                            ),
                            egui::TextureOptions::LINEAR,
                        ),
                        Err(error) => self.status = error,
                    }
                }
            }
        }
        if self.preview_pending && self.preview.is_none() {
            self.preview_pending = false;
            let image = self.image.clone();
            let font = self.font.clone();
            let annotations = self.document.annotations.clone();
            let revision = self.revision;
            let ctx = ctx.clone();
            let (sender, receiver) = mpsc::sync_channel(1);
            self.preview = Some(receiver);
            std::thread::spawn(move || {
                let mut doc = Document::default();
                doc.annotations = annotations;
                let result = doc
                    .render(&image, font.as_deref())
                    .map_err(|e| e.to_string());
                let _ = sender.send((revision, result));
                ctx.request_repaint();
            });
        }
        egui::TopBottomPanel::top("tools").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (tool, label) in [
                    (Tool::Select, "选择"),
                    (Tool::Arrow, "箭头"),
                    (Tool::Rectangle, "矩形"),
                    (Tool::Text, "文字"),
                ] {
                    ui.selectable_value(&mut self.tool, tool, label);
                }
                ui.separator();
                ui.color_edit_button_srgba_unmultiplied(&mut self.style.color);
                ui.add(egui::Slider::new(&mut self.style.width, 1.0..=24.).text("线宽"));
                ui.add(egui::Slider::new(&mut self.style.text_size, 12.0..=128.).text("字号"));
                if let Some(index) = self.selected {
                    if ui.button("应用样式").clicked() {
                        let mut next = self.document.annotations.clone();
                        if let Some(item) = next.get_mut(index) {
                            item.set_style(self.style);
                            self.document.commit(next);
                            self.refresh();
                        }
                    }
                }
                if ui.button("适应窗口").clicked() {
                    self.zoom = None;
                }
                if ui.button("100%").clicked() {
                    self.zoom = Some(1.);
                }
                if ui.button("−").clicked() {
                    self.zoom = Some((self.zoom.unwrap_or(self.last_fit) / 1.25).max(0.05));
                }
                if ui.button("+").clicked() {
                    self.zoom = Some((self.zoom.unwrap_or(self.last_fit) * 1.25).min(8.));
                }
                if ui.button("撤销").clicked() {
                    self.document.undo();
                    self.selected = None;
                    self.refresh();
                }
                if ui.button("重做").clicked() {
                    self.document.redo();
                    self.selected = None;
                    self.refresh();
                }
                if ui.button("删除").clicked() {
                    if let Some(index) = self.selected.take() {
                        let mut next = self.document.annotations.clone();
                        if index < next.len() {
                            next.remove(index);
                            self.document.commit(next);
                            self.refresh();
                        }
                    }
                }
                if ui
                    .add_enabled(self.result.is_none(), egui::Button::new("复制图片"))
                    .clicked()
                {
                    self.export(ctx, true);
                }
                if ui
                    .add_enabled(self.result.is_none(), egui::Button::new("完成并复制"))
                    .clicked()
                {
                    if self.export(ctx, true) {
                        self.close_when_ready = true;
                    }
                }
            });
            if let Some(at) = self.text_at {
                ui.horizontal(|ui| {
                    ui.label("文字：");
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.text)
                            .id(egui::Id::new("annotation-text"))
                            .char_limit(1024)
                            .desired_width(360.),
                    );
                    if std::mem::take(&mut self.text_focus) {
                        response.request_focus();
                    }
                    if ui
                        .button(if self.text_edit.is_some() {
                            "更新文字"
                        } else {
                            "添加文字"
                        })
                        .clicked()
                        && !self.text.is_empty()
                    {
                        let mut next = self.document.annotations.clone();
                        let annotation = Annotation::Text {
                            at,
                            text: std::mem::take(&mut self.text),
                            style: self.style,
                        };
                        if let Some(index) = self.text_edit.take() {
                            if let Some(old) = next.get_mut(index) {
                                *old = annotation;
                            }
                        } else {
                            next.push(annotation);
                        }
                        self.document.commit(next);
                        self.text_at = None;
                        self.refresh();
                    }
                    if ui.button("取消文字").clicked() {
                        self.text_at = None;
                        self.text.clear();
                        self.text_edit = None;
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label("保存到：");
                ui.add(
                    egui::TextEdit::singleline(&mut self.save_path)
                        .id(egui::Id::new("screenshot-save-path"))
                        .desired_width(500.),
                );
                if ui
                    .add_enabled(self.result.is_none(), egui::Button::new("保存 PNG"))
                    .clicked()
                {
                    self.export(ctx, false);
                }
            });
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.label(format!(
                "{} × {}   {}",
                self.image.width, self.image.height, self.status
            ));
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            let available = ui.available_size();
            self.last_fit = (available.x / self.image.width as f32)
                .min(available.y / self.image.height as f32)
                .max(0.001);
            let scale = self.zoom.unwrap_or(self.last_fit);
            egui::ScrollArea::both()
                .scroll_source(egui::scroll_area::ScrollSource {
                    drag: false,
                    ..Default::default()
                })
                .show(ui, |ui| {
                    let size = egui::vec2(
                        self.image.width as f32 * scale,
                        self.image.height as f32 * scale,
                    );
                    let (rect, response) =
                        ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    ui.painter().image(
                        self.texture.id(),
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
                        egui::Color32::WHITE,
                    );
                    let point = response.interact_pointer_pos().map(|p| {
                        Point {
                            x: (p.x - rect.min.x) / scale,
                            y: (p.y - rect.min.y) / scale,
                        }
                        .clamp(self.image.width, self.image.height)
                    });
                    if response.clicked() {
                        if let Some(p) = point {
                            match self.tool {
                                Tool::Text => {
                                    self.text_at = Some(p);
                                    self.text.clear();
                                    self.text_focus = true;
                                    self.text_edit = None;
                                }
                                Tool::Select => {
                                    self.selected =
                                        self.document.annotations.iter().rposition(|a| {
                                            let b = a.bounds();
                                            p.x >= b[0] && p.y >= b[1] && p.x <= b[2] && p.y <= b[3]
                                        });
                                    if let Some(item) =
                                        self.selected.and_then(|i| self.document.annotations.get(i))
                                    {
                                        self.style = item.style();
                                        if let Annotation::Text { at, text, .. } = item {
                                            self.text_at = Some(*at);
                                            self.text = text.clone();
                                            self.text_edit = self.selected;
                                            self.text_focus = true;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    if response.drag_started() {
                        if let Some(p) = point {
                            self.drag = Some((p, self.document.annotations.clone()));
                            if self.tool == Tool::Select {
                                self.selected = self.document.annotations.iter().rposition(|a| {
                                    let b = a.bounds();
                                    p.x >= b[0] && p.y >= b[1] && p.x <= b[2] && p.y <= b[3]
                                });
                            }
                        }
                    }
                    if response.dragged() {
                        if let (Some(p), Some((start, original))) = (point, self.drag.as_ref()) {
                            self.draft = match self.tool {
                                Tool::Arrow => Some(Annotation::Arrow {
                                    start: *start,
                                    end: p,
                                    style: self.style,
                                }),
                                Tool::Rectangle => Some(Annotation::Rectangle {
                                    start: *start,
                                    end: p,
                                    style: self.style,
                                }),
                                Tool::Select => self
                                    .selected
                                    .and_then(|index| original.get(index))
                                    .cloned()
                                    .map(|mut a| {
                                        a.translate(p.x - start.x, p.y - start.y);
                                        a
                                    }),
                                _ => None,
                            };
                        }
                    }
                    if let Some(draft) = &self.draft {
                        let pos = |p: Point| rect.min + egui::vec2(p.x * scale, p.y * scale);
                        let color = egui::Color32::from_rgba_unmultiplied(
                            draft.style().color[0],
                            draft.style().color[1],
                            draft.style().color[2],
                            draft.style().color[3],
                        );
                        let stroke = egui::Stroke::new(draft.style().width * scale, color);
                        match draft {
                            Annotation::Arrow { start, end, .. } => {
                                ui.painter()
                                    .arrow(pos(*start), pos(*end) - pos(*start), stroke);
                            }
                            Annotation::Rectangle { start, end, .. } => {
                                ui.painter().rect_stroke(
                                    egui::Rect::from_two_pos(pos(*start), pos(*end)),
                                    0.,
                                    stroke,
                                    egui::StrokeKind::Middle,
                                );
                            }
                            Annotation::Text { at, text, style } => {
                                ui.painter().text(
                                    pos(*at),
                                    egui::Align2::LEFT_TOP,
                                    text,
                                    egui::FontId::proportional(style.text_size * scale),
                                    color,
                                );
                            }
                        }
                    }
                    if response.drag_stopped() {
                        if let Some(draft) = self.draft.take() {
                            let mut next = self
                                .drag
                                .take()
                                .map(|(_, v)| v)
                                .unwrap_or_else(|| self.document.annotations.clone());
                            if self.tool == Tool::Select {
                                if let Some(index) = self.selected {
                                    if let Some(item) = next.get_mut(index) {
                                        *item = draft;
                                    }
                                }
                            } else {
                                next.push(draft);
                            }
                            self.document.commit(next);
                            self.refresh();
                        }
                        self.drag = None;
                    }
                    if let Some(item) = self.selected.and_then(|i| self.document.annotations.get(i))
                    {
                        let b = item.bounds();
                        let selection = egui::Rect::from_min_max(
                            rect.min + egui::vec2(b[0] * scale, b[1] * scale),
                            rect.min + egui::vec2(b[2] * scale, b[3] * scale),
                        );
                        ui.painter().rect_stroke(
                            selection,
                            0.,
                            egui::Stroke::new(1_f32, egui::Color32::LIGHT_BLUE),
                            egui::StrokeKind::Outside,
                        );
                    }
                });
        });
        if !text_was_focused && !editing_text(ctx) {
            ctx.input_mut(|input| {
                if input.modifiers.is_none() {
                    for (key, tool) in [
                        (egui::Key::V, Tool::Select),
                        (egui::Key::A, Tool::Arrow),
                        (egui::Key::R, Tool::Rectangle),
                        (egui::Key::T, Tool::Text),
                    ] {
                        if input.key_pressed(key) {
                            self.tool = tool;
                        }
                    }
                }
                if input.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::Z,
                )) {
                    self.document.redo();
                    self.refresh();
                } else if input.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::Z,
                )) {
                    self.document.undo();
                    self.refresh();
                }
                // Winit turns Ctrl+C into Event::Copy instead of a C key press.
                let copy = input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::Copy))
                    || input.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::C,
                    ));
                if copy {
                    input
                        .events
                        .retain(|event| !matches!(event, egui::Event::Copy));
                    if self.export(ctx, true) {
                        self.close_when_ready = true;
                    }
                }
            });
        }
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--choose-source") {
        return choose_source();
    }
    let image = if let Some(index) = args.iter().position(|a| a == "--image") {
        Image::from_png(&std::fs::read(
            args.get(index + 1).ok_or("missing image path")?,
        )?)?
    } else if args.iter().any(|a| a == "--fixture") {
        let mut rgba = vec![255; 640 * 480 * 4];
        for y in 0..480 {
            for x in 0..640 {
                let p = (y * 640 + x) * 4;
                rgba[p] = (x * 255 / 640) as u8;
                rgba[p + 1] = (y * 255 / 480) as u8;
            }
        }
        Image::new(640, 480, rgba)?
    } else {
        Image::read(io::stdin().lock())?
    };
    if let Some(index) = args.iter().position(|a| a == "--render-json") {
        let annotations: Vec<Annotation> = serde_json::from_slice(&std::fs::read(
            args.get(index + 1).ok_or("missing annotations file")?,
        )?)?;
        let font = lingxi_image::system_font_bytes().ok().and_then(|b| {
            let index = lingxi_image::font_collection_index(&b);
            fontdue::Font::from_bytes(
                b,
                fontdue::FontSettings {
                    collection_index: index,
                    ..Default::default()
                },
            )
            .ok()
        });
        let mut doc = Document::default();
        doc.annotations = annotations;
        let path = args.get(index + 2).ok_or("missing output path")?;
        std::fs::write(path, doc.render(&image, font.as_ref())?.png()?)?;
        return Ok(());
    }
    let clipboard_pipe = args.iter().any(|a| a == "--clipboard-pipe");
    let clipboard_ack = args.iter().any(|a| a == "--clipboard-ack");
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100., 850.])
            .with_app_id("lingxi-screenshot"),
        ..Default::default()
    };
    eframe::run_native(
        "灵犀截图",
        options,
        Box::new(move |cc| {
            Ok(Box::new(Editor::new(
                cc,
                image,
                clipboard_pipe,
                clipboard_ack,
            )))
        }),
    )?;
    Ok(())
}

fn choose_source() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Read;
    let mut input = String::new();
    io::stdin().take(1_048_577).read_to_string(&mut input)?;
    if input.len() > 1_048_576 {
        return Err("source list exceeds limit".into());
    }
    let sources: Vec<_> = input
        .lines()
        .filter(|s| !s.is_empty() && s.len() <= 4096)
        .take(256)
        .map(str::to_owned)
        .collect();
    struct Picker {
        sources: Vec<String>,
    }
    impl eframe::App for Picker {
        fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.heading("选择共享的屏幕或窗口");
                ui.label("选择后开始共享；取消将结束这次请求。");
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for source in &self.sources {
                        let label = if let Some(value) = source.strip_prefix("Window: ") {
                            format!(
                                "窗口：{}",
                                value.rsplit_once(" (").map_or(value, |(title, _)| title)
                            )
                        } else if let Some(value) = source.strip_prefix("Monitor: ") {
                            format!("屏幕：{value}")
                        } else {
                            source.clone()
                        };
                        if ui.button(label).clicked() {
                            let mut output = io::stdout().lock();
                            let _ = writeln!(output, "{source}");
                            let _ = output.flush();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                });
                if ui.button("取消").clicked() || ctx.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        }
    }
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([600., 450.])
            .with_resizable(false)
            .with_app_id("lingxi-source-picker"),
        ..Default::default()
    };
    eframe::run_native(
        "选择共享内容",
        options,
        Box::new(move |cc| {
            if let Ok(bytes) = lingxi_image::system_font_bytes() {
                let index = lingxi_image::font_collection_index(&bytes);
                let mut data = egui::FontData::from_owned(bytes);
                data.index = index;
                let mut fonts = egui::FontDefinitions::default();
                fonts
                    .font_data
                    .insert("lingxi-system".into(), Arc::new(data));
                fonts
                    .families
                    .entry(egui::FontFamily::Proportional)
                    .or_default()
                    .insert(0, "lingxi-system".into());
                cc.egui_ctx.set_fonts(fonts);
            }
            Ok(Box::new(Picker { sources }))
        }),
    )?;
    Ok(())
}
