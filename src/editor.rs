//! The image editor: draw on a capture (box, circle, arrow, line, pen, highlighter, text,
//! numbered steps), hide parts (blur, pixelate), crop, undo/redo, then save, copy, upload or pin.
//! Shapes stay editable vectors until the picture is saved; then they're drawn into it at full
//! resolution with the same font as on screen.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind};
use image::RgbaImage;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Rect,
    Ellipse,
    Arrow,
    Line,
    Pen,
    Highlight,
    Text,
    Step,
    Blur,
    Pixelate,
    /// Paint the area solid black, as Acrobat's redaction does: the pixels underneath are gone
    /// from the saved picture, so no text reading (OCR or AI) can bring them back.
    Redact,
    Crop,
}

impl Tool {
    pub const ALL: [Tool; 12] = [
        Tool::Rect,
        Tool::Ellipse,
        Tool::Arrow,
        Tool::Line,
        Tool::Pen,
        Tool::Highlight,
        Tool::Text,
        Tool::Step,
        Tool::Blur,
        Tool::Pixelate,
        Tool::Redact,
        Tool::Crop,
    ];

    fn label(self) -> &'static str {
        match self {
            Tool::Rect => "▭ Box",
            Tool::Ellipse => "◯ Circle",
            Tool::Arrow => "➜ Arrow",
            Tool::Line => "╱ Line",
            Tool::Pen => "✎ Pen",
            Tool::Highlight => "▮ Highlight",
            Tool::Text => "T Text",
            Tool::Step => "① Step",
            Tool::Blur => "◌ Blur",
            Tool::Pixelate => "▦ Pixelate",
            Tool::Redact => "■ Redact",
            Tool::Crop => "⛶ Crop",
        }
    }

    fn key(self) -> Option<egui::Key> {
        use egui::Key::*;
        Some(match self {
            Tool::Rect => R,
            Tool::Ellipse => E,
            Tool::Arrow => A,
            Tool::Line => L,
            Tool::Pen => P,
            Tool::Highlight => H,
            Tool::Text => T,
            Tool::Step => I,
            Tool::Blur => B,
            Tool::Pixelate => X,
            Tool::Redact => D,
            Tool::Crop => C,
        })
    }
}

#[derive(Clone, Debug)]
pub enum Shape {
    Rect { a: Pos2, b: Pos2, color: Color32, width: f32, fill: bool },
    Ellipse { a: Pos2, b: Pos2, color: Color32, width: f32, fill: bool },
    Arrow { a: Pos2, b: Pos2, color: Color32, width: f32 },
    Line { a: Pos2, b: Pos2, color: Color32, width: f32 },
    Pen { points: Vec<Pos2>, color: Color32, width: f32 },
    Highlight { a: Pos2, b: Pos2, color: Color32 },
    Text { pos: Pos2, text: String, color: Color32, size: f32 },
    Step { pos: Pos2, n: u32, color: Color32, size: f32 },
}

/// A capture waiting for its after-capture steps (save, copy, upload…) until "Done".
#[derive(Clone)]
pub struct Pending {
    pub info: crate::naming::NameInfo,
    pub window: bool,
    pub source: String,
    /// The steps chosen for this capture (None: the settings').
    pub steps: Option<crate::tasks::Steps>,
}

pub enum Outcome {
    /// Finished: run the after-capture steps (new capture) or save over the file (opened file).
    Done(RgbaImage),
    SaveCopy(RgbaImage),
    Copy(RgbaImage),
    Upload(RgbaImage),
    Pin(RgbaImage),
    Close,
}

type Snapshot = (Arc<RgbaImage>, Vec<Shape>, u32);

pub struct Editor {
    pub source: Option<PathBuf>,
    pub pending: Option<Pending>,
    base: Arc<RgbaImage>,
    shapes: Vec<Shape>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    tex: Option<egui::TextureHandle>,
    tex_for: usize,
    tool: Tool,
    color: Color32,
    width: f32,
    fill: bool,
    text_size: f32,
    step: u32,
    drag_start: Option<Pos2>,
    live: Option<Shape>,
    typing: Option<(Pos2, String)>,
    pub changed: bool,
    /// The photo editor's adjustments, while open: the picture before them and the settings.
    adjusting: Option<(Arc<RgbaImage>, crate::imgtools::Adjust)>,
    adjust_open: bool,
    /// The background remover's model and whether the graphics card may run it (set by the app).
    pub bg_model: Option<(PathBuf, bool)>,
    pub note: Option<String>,
}

const COLORS: [Color32; 9] = [
    Color32::from_rgb(0xE5, 0x39, 0x35),
    Color32::from_rgb(0xFB, 0x8C, 0x00),
    Color32::from_rgb(0xFD, 0xD8, 0x35),
    Color32::from_rgb(0x43, 0xA0, 0x47),
    Color32::from_rgb(0x1E, 0x88, 0xE5),
    Color32::from_rgb(0x8E, 0x24, 0xAA),
    Color32::from_rgb(0xEC, 0x40, 0x7A),
    Color32::WHITE,
    Color32::BLACK,
];

impl Editor {
    pub fn new(img: RgbaImage, source: Option<PathBuf>, pending: Option<Pending>) -> Editor {
        Editor {
            source,
            pending,
            base: Arc::new(img),
            shapes: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            tex: None,
            tex_for: 0,
            tool: Tool::Arrow,
            color: COLORS[0],
            width: 4.0,
            fill: false,
            text_size: 28.0,
            step: 1,
            drag_start: None,
            live: None,
            typing: None,
            changed: false,
            adjusting: None,
            adjust_open: false,
            bg_model: None,
            note: None,
        }
    }

    pub fn title(&self) -> String {
        match (&self.source, &self.pending) {
            (Some(p), _) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            (None, Some(_)) => "New capture".into(),
            _ => "Picture".into(),
        }
    }

    fn snapshot(&mut self) {
        self.undo.push((self.base.clone(), self.shapes.clone(), self.step));
        if self.undo.len() > 60 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.changed = true;
    }

    fn undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            self.redo.push((self.base.clone(), self.shapes.clone(), self.step));
            (self.base, self.shapes, self.step) = s;
        }
    }

    fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            self.undo.push((self.base.clone(), self.shapes.clone(), self.step));
            (self.base, self.shapes, self.step) = s;
        }
    }

    /// The finished picture with every shape drawn in.
    pub fn flatten(&self) -> RgbaImage {
        render(&self.base, &self.shapes)
    }

    fn commit(&mut self, shape: Shape) {
        self.snapshot();
        self.shapes.push(shape);
    }

    /// The photo editor: sliders shown under the tools; the picture changes when a slider is let go.
    fn adjust_panel(&mut self, ui: &mut egui::Ui, weak: Color32) {
        use crate::imgtools::adjust;
        let mut a = self.adjusting.as_ref().map(|x| x.1).unwrap_or_default();
        let mut apply = false;
        ui.horizontal_wrapped(|ui| {
            for (v, name, lo) in [(&mut a.light, "Light", -100.0), (&mut a.contrast, "Contrast", -100.0), (&mut a.colour, "Colour", -100.0), (&mut a.warmth, "Warmth", -100.0), (&mut a.sharpness, "Sharpness", 0.0)] {
                ui.label(name);
                let r = ui.add(egui::Slider::new(v, lo..=100.0).show_value(false));
                if r.drag_stopped() || (r.changed() && !r.dragged()) || r.double_clicked() {
                    apply = true;
                }
                if r.double_clicked() {
                    *v = 0.0;
                }
            }
        });
        if apply && self.adjusting.as_ref().map(|x| x.1) != Some(a) {
            if self.adjusting.is_none() {
                self.snapshot();
                self.adjusting = Some((self.base.clone(), a));
            }
            if let Some((orig, set)) = self.adjusting.as_mut() {
                *set = a;
                self.base = Arc::new(if a.is_none() { (**orig).clone() } else { adjust(orig, &a) });
            }
        }
        ui.horizontal_wrapped(|ui| {
            let mut turn: Option<fn(&RgbaImage) -> RgbaImage> = None;
            if ui.button("Turn left").clicked() {
                turn = Some(image::imageops::rotate270);
            }
            if ui.button("Turn right").clicked() {
                turn = Some(image::imageops::rotate90);
            }
            if ui.button("Mirror").clicked() {
                turn = Some(image::imageops::flip_horizontal);
            }
            if ui.button("Upside down").clicked() {
                turn = Some(image::imageops::flip_vertical);
            }
            if let Some(f) = turn {
                // Drawings are turned with the picture: drawn in first.
                self.snapshot();
                self.base = Arc::new(f(&render(&self.base, &self.shapes)));
                self.shapes.clear();
                self.adjusting = None;
            }
            ui.separator();
            #[cfg(windows)]
            match self.bg_model.clone() {
                Some((model, gpu)) => {
                    if ui.button("Remove the background").clicked() {
                        match crate::bgremove::remove(&self.base, &model, gpu) {
                            Ok(img) => {
                                self.snapshot();
                                self.base = Arc::new(img);
                                self.adjusting = None;
                                self.note = None;
                            }
                            Err(e) => self.note = Some(e),
                        }
                    }
                }
                None => {
                    ui.label(egui::RichText::new("Background removal: choose a model in Tools › Remove the background.").small().color(weak));
                }
            }
            if ui.button("Done").clicked() {
                self.adjust_open = false;
                self.adjusting = None;
            }
        });
        if let Some(n) = &self.note {
            ui.colored_label(Color32::from_rgb(0xE5, 0x73, 0x73), n);
        }
    }

    /// Blur, pixelate and crop change the picture itself.
    fn raster_op(&mut self, tool: Tool, a: Pos2, b: Pos2) {
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let x0 = a.x.min(b.x).clamp(0.0, w) as u32;
        let y0 = a.y.min(b.y).clamp(0.0, h) as u32;
        let x1 = a.x.max(b.x).clamp(0.0, w) as u32;
        let y1 = a.y.max(b.y).clamp(0.0, h) as u32;
        if x1 <= x0 + 2 || y1 <= y0 + 2 {
            return;
        }
        let (rw, rh) = (x1 - x0, y1 - y0);
        self.snapshot();
        match tool {
            Tool::Crop => {
                // Draw the shapes in first so nothing drawn is lost, then cut.
                let flat = render(&self.base, &self.shapes);
                self.base = Arc::new(image::imageops::crop_imm(&flat, x0, y0, rw, rh).to_image());
                self.shapes.clear();
            }
            Tool::Redact => {
                // Solid black over the area: the pixels underneath are replaced, not hidden.
                let mut img = (*self.base).clone();
                for y in y0..y1 {
                    for x in x0..x1 {
                        img.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
                    }
                }
                self.base = Arc::new(img);
            }
            Tool::Blur | Tool::Pixelate => {
                let mut img = (*self.base).clone();
                let sub = image::imageops::crop_imm(&img, x0, y0, rw, rh).to_image();
                let done = if tool == Tool::Blur {
                    // The softer blur liked better (Redact for text that must be gone for certain).
                    let sigma = (rw.min(rh) as f32 / 12.0).clamp(4.0, 18.0);
                    image::imageops::blur(&sub, sigma)
                } else {
                    pixelate(&sub, (rw.min(rh) / 10).clamp(8, 24))
                };
                image::imageops::replace(&mut img, &done, x0 as i64, y0 as i64);
                self.base = Arc::new(img);
            }
            _ => {}
        }
    }

    /// Draw the editor into the page. Returns what the person chose to do.
    pub fn ui(&mut self, ui: &mut egui::Ui, accent: Color32, weak: Color32) -> Option<Outcome> {
        let mut out = None;
        // Keyboard shortcuts (not while typing text).
        let typing_anywhere = ui.ctx().egui_wants_keyboard_input() || self.typing.is_some();
        if !typing_anywhere {
            let (undo, redo, copy, save) = ui.ctx().input(|i| {
                let c = i.modifiers.command;
                (
                    c && i.key_pressed(egui::Key::Z) && !i.modifiers.shift,
                    c && (i.key_pressed(egui::Key::Y) || (i.key_pressed(egui::Key::Z) && i.modifiers.shift)),
                    c && i.key_pressed(egui::Key::C),
                    c && i.key_pressed(egui::Key::S),
                )
            });
            if undo {
                self.undo();
            }
            if redo {
                self.redo();
            }
            if copy {
                out = Some(Outcome::Copy(self.flatten()));
            }
            if save {
                out = Some(Outcome::Done(self.flatten()));
            }
            let pressed: Option<Tool> = ui.ctx().input(|i| {
                if i.modifiers.command || i.modifiers.alt {
                    return None;
                }
                Tool::ALL.iter().copied().find(|t| t.key().is_some_and(|k| i.key_pressed(k)))
            });
            if let Some(t) = pressed {
                self.tool = t;
            }
        }

        // Tools.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for t in Tool::ALL {
                let r = crate::icons::selectable(ui, self.tool == t, t.label());
                if r.clicked() {
                    self.tool = t;
                    self.typing = None;
                }
                let key = t.key().map(|k| format!("{k:?}")).unwrap_or_default();
                r.on_hover_text(format!("Shortcut: {key}"));
            }
        });
        // Colour, size and actions.
        ui.horizontal_wrapped(|ui| {
            for c in COLORS {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), Sense::click());
                ui.painter().rect_filled(rect.shrink(2.0), CornerRadius::same(4), c);
                if self.color == c {
                    ui.painter().rect_stroke(rect, CornerRadius::same(5), Stroke::new(2.0, accent), StrokeKind::Inside);
                }
                if resp.clicked() {
                    self.color = c;
                }
            }
            ui.color_edit_button_srgba(&mut self.color);
            ui.separator();
            match self.tool {
                Tool::Text | Tool::Step => {
                    ui.label("Size");
                    ui.add(egui::Slider::new(&mut self.text_size, 10.0..=120.0).show_value(false));
                }
                Tool::Rect | Tool::Ellipse => {
                    ui.label("Line");
                    ui.add(egui::Slider::new(&mut self.width, 1.0..=24.0).show_value(false));
                    ui.checkbox(&mut self.fill, "Filled");
                }
                Tool::Arrow | Tool::Line | Tool::Pen => {
                    ui.label("Line");
                    ui.add(egui::Slider::new(&mut self.width, 1.0..=24.0).show_value(false));
                }
                _ => {}
            }
            if self.tool == Tool::Step {
                ui.label(egui::RichText::new(format!("next: {}", self.step)).color(weak));
                if ui.small_button("restart at 1").clicked() {
                    self.step = 1;
                }
            }
            ui.separator();
            if crate::icons::selectable(ui, self.adjust_open, "🎚 Adjust").on_hover_text("Light, contrast, colour, warmth, sharpness, turning and the background").clicked() {
                self.adjust_open = !self.adjust_open;
                self.adjusting = None;
            }
            if crate::icons::enabled(ui, !self.undo.is_empty(), "↶ Undo").on_hover_text("Ctrl+Z").clicked() {
                self.undo();
            }
            if crate::icons::enabled(ui, !self.redo.is_empty(), "↷ Redo").on_hover_text("Ctrl+Y").clicked() {
                self.redo();
            }
        });
        if self.adjust_open {
            self.adjust_panel(ui, weak);
        }
        ui.horizontal(|ui| {
            let done_label = if self.pending.is_some() { "✔ Done" } else { "💾 Save" };
            let done_tip = if self.pending.is_some() {
                "Finish: save, copy and upload as your after-capture steps say (Ctrl+S)"
            } else {
                "Save over the picture (Ctrl+S)"
            };
            if crate::icons::strong_button(ui, done_label, accent.gamma_multiply(0.55)).on_hover_text(done_tip).clicked() {
                out = Some(Outcome::Done(self.flatten()));
            }
            if self.source.is_some() && ui.button("Save as new picture").clicked() {
                out = Some(Outcome::SaveCopy(self.flatten()));
            }
            if ui.button("Copy").on_hover_text("Ctrl+C").clicked() {
                out = Some(Outcome::Copy(self.flatten()));
            }
            if ui.button("Upload").clicked() {
                out = Some(Outcome::Upload(self.flatten()));
            }
            if ui.button("Pin to screen").clicked() {
                out = Some(Outcome::Pin(self.flatten()));
            }
            if ui.button("Close").clicked() {
                out = Some(Outcome::Close);
            }
            ui.label(egui::RichText::new(format!("{} × {}", self.base.width(), self.base.height())).color(weak));
        });
        ui.add_space(4.0);

        // Canvas.
        let ptr = Arc::as_ptr(&self.base) as usize;
        if self.tex.is_none() || self.tex_for != ptr {
            let img = &self.base;
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            self.tex = Some(ui.ctx().load_texture("editor-image", ci, egui::TextureOptions::LINEAR));
            self.tex_for = ptr;
        }
        let avail = ui.available_rect_before_wrap();
        let (iw, ih) = (self.base.width() as f32, self.base.height() as f32);
        let scale = ((avail.width() - 8.0) / iw).min((avail.height() - 8.0) / ih).min(1.0).max(0.02);
        let img_rect = Rect::from_center_size(avail.center(), egui::vec2(iw * scale, ih * scale));
        let resp = ui.allocate_rect(avail, Sense::click_and_drag());
        let painter = ui.painter_at(avail);
        painter.rect_filled(avail, CornerRadius::same(4), Color32::from_gray(18));
        if let Some(t) = &self.tex {
            painter.image(t.id(), img_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        let to_screen = |p: Pos2| img_rect.min + p.to_vec2() * scale;
        let to_img = |p: Pos2| Pos2::new(((p.x - img_rect.min.x) / scale).clamp(0.0, iw), ((p.y - img_rect.min.y) / scale).clamp(0.0, ih));

        for s in self.shapes.iter().chain(self.live.iter()) {
            paint_shape(&painter, s, &to_screen, scale);
        }

        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(if self.tool == Tool::Text { egui::CursorIcon::Text } else { egui::CursorIcon::Crosshair });
        }
        // Drawing.
        if resp.drag_started() {
            if let Some(p) = pointer {
                let a = to_img(p);
                self.drag_start = Some(a);
                self.typing = None;
                self.live = self.make(a, a);
            }
        }
        if resp.dragged() {
            if let (Some(a), Some(p)) = (self.drag_start, pointer) {
                let b = to_img(p);
                if let Some(Shape::Pen { points, .. }) = &mut self.live {
                    if points.last().is_none_or(|l| l.distance(b) > 1.0 / scale) {
                        points.push(b);
                    }
                } else {
                    self.live = self.make(a, b);
                }
                // Area tools show the area being chosen.
                if matches!(self.tool, Tool::Blur | Tool::Pixelate | Tool::Redact | Tool::Crop) {
                    let r = Rect::from_two_pos(to_screen(a), to_screen(b));
                    painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.5, Color32::WHITE), StrokeKind::Outside);
                    painter.rect_stroke(r.expand(1.5), CornerRadius::ZERO, Stroke::new(1.0, Color32::BLACK), StrokeKind::Outside);
                }
            }
        }
        if resp.drag_stopped() {
            if let (Some(a), Some(p)) = (self.drag_start.take(), pointer) {
                let b = to_img(p);
                match self.tool {
                    Tool::Blur | Tool::Pixelate | Tool::Redact | Tool::Crop => self.raster_op(self.tool, a, b),
                    _ => {
                        if let Some(shape) = self.live.take() {
                            let big_enough = a.distance(b) > 3.0 || matches!(shape, Shape::Pen { .. });
                            if big_enough {
                                self.commit(shape);
                            }
                        }
                    }
                }
            }
            self.live = None;
        }
        if resp.clicked() {
            if let Some(p) = pointer {
                let at = to_img(p);
                match self.tool {
                    Tool::Text => {
                        self.commit_typing();
                        self.typing = Some((at, String::new()));
                    }
                    Tool::Step => {
                        let n = self.step;
                        self.commit(Shape::Step { pos: at, n, color: self.color, size: self.text_size });
                        self.step = n + 1;
                    }
                    _ => {}
                }
            }
        }
        // Text being typed.
        if let Some((pos, mut text)) = self.typing.take() {
            let sp = to_screen(pos);
            let mut keep = true;
            let mut commit = false;
            egui::Area::new(egui::Id::unique("editor-text"))
                .fixed_pos(sp)
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    let chars = text.chars().count() as f32;
                    let edit = egui::TextEdit::singleline(&mut text)
                        .font(FontId::proportional((self.text_size * scale).max(12.0)))
                        .text_color(self.color)
                        .hint_text("Type, then Enter")
                        .desired_width(((chars + 4.0) * self.text_size * scale * 0.6).max(160.0));
                    let r = ui.add(edit);
                    r.request_focus();
                    if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        commit = true;
                    }
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        keep = false;
                    }
                });
            if commit {
                self.typing = Some((pos, text));
                self.commit_typing();
            } else if keep {
                self.typing = Some((pos, text));
            }
        }
        out
    }

    fn commit_typing(&mut self) {
        if let Some((pos, text)) = self.typing.take() {
            if !text.trim().is_empty() {
                self.commit(Shape::Text { pos, text, color: self.color, size: self.text_size });
            }
        }
    }

    fn make(&self, a: Pos2, b: Pos2) -> Option<Shape> {
        let (color, width, fill) = (self.color, self.width, self.fill);
        Some(match self.tool {
            Tool::Rect => Shape::Rect { a, b, color, width, fill },
            Tool::Ellipse => Shape::Ellipse { a, b, color, width, fill },
            Tool::Arrow => Shape::Arrow { a, b, color, width },
            Tool::Line => Shape::Line { a, b, color, width },
            Tool::Pen => Shape::Pen { points: vec![a, b], color, width },
            Tool::Highlight => Shape::Highlight { a, b, color },
            _ => return None,
        })
    }

    #[cfg(test)]
    pub fn add_for_test(&mut self, s: Shape) {
        self.commit(s);
    }
}

fn pixelate(img: &RgbaImage, block: u32) -> RgbaImage {
    let mut out = img.clone();
    let (w, h) = img.dimensions();
    for by in (0..h).step_by(block as usize) {
        for bx in (0..w).step_by(block as usize) {
            let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
            for y in by..(by + block).min(h) {
                for x in bx..(bx + block).min(w) {
                    let p = img.get_pixel(x, y);
                    r += p[0] as u64;
                    g += p[1] as u64;
                    b += p[2] as u64;
                    n += 1;
                }
            }
            let c = image::Rgba([(r / n) as u8, (g / n) as u8, (b / n) as u8, 255]);
            for y in by..(by + block).min(h) {
                for x in bx..(bx + block).min(w) {
                    out.put_pixel(x, y, c);
                }
            }
        }
    }
    out
}

fn highlight_color(c: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 90)
}

fn arrow_head(a: Pos2, b: Pos2, width: f32) -> (Pos2, [Pos2; 3]) {
    let dir = (b - a).normalized();
    let len = (width * 3.5).max(12.0).min((b - a).length() * 0.6);
    let base = b - dir * len;
    let n = egui::vec2(-dir.y, dir.x) * len * 0.55;
    (base + dir * 1.0, [b, base + n, base - n])
}

/// On screen (scaled), with egui.
fn paint_shape(p: &egui::Painter, s: &Shape, to_screen: &dyn Fn(Pos2) -> Pos2, scale: f32) {
    match s {
        Shape::Rect { a, b, color, width, fill } => {
            let r = Rect::from_two_pos(to_screen(*a), to_screen(*b));
            if *fill {
                p.rect_filled(r, CornerRadius::ZERO, *color);
            } else {
                p.rect_stroke(r, CornerRadius::ZERO, Stroke::new(width * scale, *color), StrokeKind::Middle);
            }
        }
        Shape::Ellipse { a, b, color, width, fill } => {
            let r = Rect::from_two_pos(to_screen(*a), to_screen(*b));
            let pts: Vec<Pos2> = (0..72)
                .map(|i| {
                    let t = i as f32 / 72.0 * std::f32::consts::TAU;
                    r.center() + egui::vec2(t.cos() * r.width() / 2.0, t.sin() * r.height() / 2.0)
                })
                .collect();
            if *fill {
                p.add(egui::Shape::convex_polygon(pts, *color, Stroke::NONE));
            } else {
                p.add(egui::Shape::closed_line(pts, Stroke::new(width * scale, *color)));
            }
        }
        Shape::Arrow { a, b, color, width } => {
            let (base, head) = arrow_head(*a, *b, *width);
            p.line_segment([to_screen(*a), to_screen(base)], Stroke::new(width * scale, *color));
            p.add(egui::Shape::convex_polygon(head.iter().map(|q| to_screen(*q)).collect(), *color, Stroke::NONE));
        }
        Shape::Line { a, b, color, width } => {
            p.line_segment([to_screen(*a), to_screen(*b)], Stroke::new(width * scale, *color));
        }
        Shape::Pen { points, color, width } => {
            p.add(egui::Shape::line(points.iter().map(|q| to_screen(*q)).collect(), Stroke::new(width * scale, *color)));
        }
        Shape::Highlight { a, b, color } => {
            p.rect_filled(Rect::from_two_pos(to_screen(*a), to_screen(*b)), CornerRadius::ZERO, highlight_color(*color));
        }
        Shape::Text { pos, text, color, size } => {
            p.text(to_screen(*pos), Align2::LEFT_TOP, text, FontId::proportional(size * scale), *color);
        }
        Shape::Step { pos, n, color, size } => {
            let c = to_screen(*pos);
            let r = size * 0.75 * scale;
            p.circle_filled(c, r, *color);
            p.text(c, Align2::CENTER_CENTER, n.to_string(), FontId::proportional(size * 0.9 * scale), step_text_color(*color));
        }
    }
}

fn step_text_color(c: Color32) -> Color32 {
    let lum = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
    if lum > 160.0 { Color32::BLACK } else { Color32::WHITE }
}

// ------------------------------------------------------------ full-size drawing

fn font_bytes() -> Option<&'static [u8]> {
    static FONT: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        let dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
        ["segoeui.ttf", "arial.ttf"].iter().find_map(|f| std::fs::read(dir.join(f)).ok())
    })
    .as_deref()
}

/// Draw the shapes into a copy of the picture at full resolution.
pub fn render(base: &RgbaImage, shapes: &[Shape]) -> RgbaImage {
    use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke as TStroke, Transform};
    let (w, h) = base.dimensions();
    if shapes.is_empty() || w == 0 || h == 0 {
        return base.clone();
    }
    // tiny-skia works in premultiplied colour.
    let mut data = base.as_raw().clone();
    for px in data.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a < 255 {
            for c in &mut px[..3] {
                *c = (*c as u32 * a / 255) as u8;
            }
        }
    }
    let Some(mut pm) = Pixmap::from_vec(data, tiny_skia::IntSize::from_wh(w, h).unwrap()) else {
        return base.clone();
    };
    let paint_of = |c: Color32| {
        let mut p = Paint::default();
        p.set_color_rgba8(c.r(), c.g(), c.b(), c.a());
        p.anti_alias = true;
        p
    };
    let stroke_of = |width: f32| TStroke { width: width.max(0.5), line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
    let rect_of = |a: Pos2, b: Pos2| tiny_skia::Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x).max(a.x.min(b.x) + 0.5), a.y.max(b.y).max(a.y.min(b.y) + 0.5));
    let id = Transform::identity();
    let mut texts: Vec<(Pos2, String, Color32, f32, bool)> = Vec::new();
    for s in shapes {
        match s {
            Shape::Rect { a, b, color, width, fill } => {
                if let Some(r) = rect_of(*a, *b) {
                    let path = PathBuilder::from_rect(r);
                    if *fill {
                        pm.fill_path(&path, &paint_of(*color), FillRule::Winding, id, None);
                    } else {
                        let mut st = stroke_of(*width);
                        st.line_join = LineJoin::Miter;
                        pm.stroke_path(&path, &paint_of(*color), &st, id, None);
                    }
                }
            }
            Shape::Ellipse { a, b, color, width, fill } => {
                if let Some(r) = rect_of(*a, *b) {
                    let mut pb = PathBuilder::new();
                    pb.push_oval(r);
                    if let Some(path) = pb.finish() {
                        if *fill {
                            pm.fill_path(&path, &paint_of(*color), FillRule::Winding, id, None);
                        } else {
                            pm.stroke_path(&path, &paint_of(*color), &stroke_of(*width), id, None);
                        }
                    }
                }
            }
            Shape::Arrow { a, b, color, width } => {
                let (base_pt, head) = arrow_head(*a, *b, *width);
                let mut pb = PathBuilder::new();
                pb.move_to(a.x, a.y);
                pb.line_to(base_pt.x, base_pt.y);
                if let Some(path) = pb.finish() {
                    pm.stroke_path(&path, &paint_of(*color), &stroke_of(*width), id, None);
                }
                let mut pb = PathBuilder::new();
                pb.move_to(head[0].x, head[0].y);
                pb.line_to(head[1].x, head[1].y);
                pb.line_to(head[2].x, head[2].y);
                pb.close();
                if let Some(path) = pb.finish() {
                    pm.fill_path(&path, &paint_of(*color), FillRule::Winding, id, None);
                }
            }
            Shape::Line { a, b, color, width } => {
                let mut pb = PathBuilder::new();
                pb.move_to(a.x, a.y);
                pb.line_to(b.x, b.y);
                if let Some(path) = pb.finish() {
                    pm.stroke_path(&path, &paint_of(*color), &stroke_of(*width), id, None);
                }
            }
            Shape::Pen { points, color, width } => {
                let mut pb = PathBuilder::new();
                if let Some(f) = points.first() {
                    pb.move_to(f.x, f.y);
                    for q in points.iter().skip(1) {
                        pb.line_to(q.x, q.y);
                    }
                    if points.len() == 1 {
                        pb.line_to(f.x + 0.1, f.y);
                    }
                }
                if let Some(path) = pb.finish() {
                    pm.stroke_path(&path, &paint_of(*color), &stroke_of(*width), id, None);
                }
            }
            Shape::Highlight { a, b, color } => {
                if let Some(r) = rect_of(*a, *b) {
                    pm.fill_rect(r, &paint_of(highlight_color(*color)), id, None);
                }
            }
            Shape::Step { pos, n, color, size } => {
                let r = size * 0.75;
                if let Some(circle) = PathBuilder::from_circle(pos.x, pos.y, r) {
                    pm.fill_path(&circle, &paint_of(*color), FillRule::Winding, id, None);
                }
                texts.push((*pos, n.to_string(), step_text_color(*color), size * 0.9, true));
            }
            Shape::Text { pos, text, color, size } => texts.push((*pos, text.clone(), *color, *size, false)),
        }
        // Text is drawn in order with the rest, so later shapes cover earlier text.
        if !texts.is_empty() {
            for (pos, text, color, size, centered) in texts.drain(..) {
                draw_text(&mut pm, pos, &text, color, size, centered);
            }
        }
    }
    // Back to straight colour.
    let mut out = pm.take();
    for px in out.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(w, h, out).unwrap_or_else(|| base.clone())
}

pub(crate) fn draw_text(pm: &mut tiny_skia::Pixmap, pos: Pos2, text: &str, color: Color32, size: f32, centered: bool) {
    use ab_glyph::{Font, FontRef, ScaleFont};
    let Some(bytes) = font_bytes() else { return };
    let Ok(font) = FontRef::try_from_slice(bytes) else { return };
    let sf = font.as_scaled(size);
    // Lay the glyphs out on one line (as on screen).
    let mut x = 0.0f32;
    let mut glyphs = Vec::new();
    let mut prev = None;
    for ch in text.chars() {
        let gid = font.glyph_id(ch);
        if let Some(p) = prev {
            x += sf.kern(p, gid);
        }
        glyphs.push(gid.with_scale_and_position(size, ab_glyph::point(x, sf.ascent())));
        x += sf.h_advance(gid);
        prev = Some(gid);
    }
    let height = sf.ascent() - sf.descent();
    let origin = if centered { Pos2::new(pos.x - x / 2.0, pos.y - height / 2.0) } else { pos };
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    let data = pm.data_mut();
    for g in glyphs {
        if let Some(outline) = font.outline_glyph(g) {
            let bb = outline.px_bounds();
            outline.draw(|gx, gy, cov| {
                let px = (origin.x + bb.min.x) as i32 + gx as i32;
                let py = (origin.y + bb.min.y) as i32 + gy as i32;
                if px < 0 || py < 0 || px >= w || py >= h {
                    return;
                }
                let a = (cov.clamp(0.0, 1.0) * color.a() as f32 / 255.0) as f32;
                let i = ((py * w + px) * 4) as usize;
                // Source-over in premultiplied colour.
                let src = [color.r() as f32 * a, color.g() as f32 * a, color.b() as f32 * a, 255.0 * a];
                for k in 0..4 {
                    data[i + k] = (src[k] + data[i + k] as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_shapes_into_the_picture() {
        let base = RgbaImage::from_pixel(200, 120, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        let red = COLORS[0];
        e.add_for_test(Shape::Rect { a: Pos2::new(10.0, 10.0), b: Pos2::new(60.0, 50.0), color: red, width: 4.0, fill: false });
        e.add_for_test(Shape::Arrow { a: Pos2::new(80.0, 100.0), b: Pos2::new(180.0, 20.0), color: red, width: 4.0 });
        e.add_for_test(Shape::Text { pos: Pos2::new(10.0, 70.0), text: "Hi".into(), color: Color32::BLACK, size: 30.0 });
        e.add_for_test(Shape::Step { pos: Pos2::new(150.0, 90.0), n: 3, color: red, size: 24.0 });
        let out = e.flatten();
        assert_eq!(out.dimensions(), (200, 120));
        // The box's edge is red, the inside still white.
        let edge = out.get_pixel(10, 30);
        assert!(edge[0] > 200 && edge[1] < 90, "edge {edge:?}");
        assert_eq!(out.get_pixel(35, 30)[1], 255);
        // The step circle is filled.
        assert!(out.get_pixel(150 - 12, 90)[1] < 90);
        // Text drew dark pixels (if a font is present).
        if font_bytes().is_some() {
            let dark = (10..60).flat_map(|x| (70..105).map(move |y| (x, y))).filter(|(x, y)| out.get_pixel(*x, *y)[0] < 80).count();
            assert!(dark > 20, "text pixels: {dark}");
        }
        // Undo removes the last shape.
        e.undo();
        assert_eq!(e.shapes.len(), 3);
    }

    #[test]
    fn crop_and_pixelate() {
        let base = RgbaImage::from_fn(100, 80, |x, y| image::Rgba([(x * 2) as u8, (y * 3) as u8, 0, 255]));
        let mut e = Editor::new(base, None, None);
        e.raster_op(Tool::Pixelate, Pos2::new(0.0, 0.0), Pos2::new(40.0, 40.0));
        // Redact: every pixel of the area is black, nothing of the picture under it is left.
        e.raster_op(Tool::Redact, Pos2::new(10.0, 10.0), Pos2::new(30.0, 30.0));
        assert!((10..30).all(|y| (10..30).all(|x| e.base.get_pixel(x, y).0 == [0, 0, 0, 255])));
        let p = e.base.clone();
        assert_eq!(p.get_pixel(0, 0), p.get_pixel(5, 5), "same block");
        e.raster_op(Tool::Crop, Pos2::new(10.0, 10.0), Pos2::new(60.0, 50.0));
        assert_eq!(e.base.dimensions(), (50, 40));
        e.undo();
        assert_eq!(e.base.dimensions(), (100, 80));
    }
}
