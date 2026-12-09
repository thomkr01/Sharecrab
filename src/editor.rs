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
    /// Pick what was drawn: click one, or drag a box around several; then move, resize, recolour,
    /// retype or delete them.
    Select,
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
    pub const ALL: [Tool; 13] = [
        Tool::Select,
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
            Tool::Select => "\u{E8B0} Select",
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
            Tool::Select => V,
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

#[derive(Clone, Debug, PartialEq)]
/// What can be drawn. Boxes, circles, highlights and text can be turned: `angle` (radians,
/// clockwise) turns them about their middle; lines, arrows, the pen and steps turn by their points.
pub enum Shape {
    Rect { a: Pos2, b: Pos2, color: Color32, width: f32, fill: bool, angle: f32 },
    Ellipse { a: Pos2, b: Pos2, color: Color32, width: f32, fill: bool, angle: f32 },
    Arrow { a: Pos2, b: Pos2, color: Color32, width: f32 },
    Line { a: Pos2, b: Pos2, color: Color32, width: f32 },
    Pen { points: Vec<Pos2>, color: Color32, width: f32 },
    Highlight { a: Pos2, b: Pos2, color: Color32, angle: f32 },
    Text { pos: Pos2, text: String, color: Color32, size: f32, angle: f32 },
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

/// Drawn things copied with Ctrl+C, for Ctrl+V here or in another picture.
static SHAPE_CLIP: std::sync::Mutex<Vec<Shape>> = std::sync::Mutex::new(Vec::new());

/// The copied drawings (still usable after a panic elsewhere held them).
fn clip() -> std::sync::MutexGuard<'static, Vec<Shape>> {
    SHAPE_CLIP.lock().unwrap_or_else(|e| e.into_inner())
}

type Snapshot =(Arc<RgbaImage>, Vec<Shape>, u32);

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
    /// What's picked with Select (indexes into `shapes`, in drawing order).
    selected: Vec<usize>,
    sel_drag: Option<SelDrag>,
    /// A colour or size change of this selection is already one undo step.
    sel_snapped: bool,
    /// The text being retyped (its index), while `typing`.
    editing: Option<usize>,
    /// Guidelines: what's placed or moved lines up with the other things and the picture's
    /// edges and middle (as in PowerPoint). Hold Alt to place freely.
    pub guides: bool,
    guide_lines: Vec<Guide>,
    /// Where the picture was drawn last frame and its scale (for tests).
    view: (Rect, f32),
    /// The picture as it was opened (for leaving without the edits).
    original: Arc<RgbaImage>,
    /// A question is open over the editor: its keys are the question's.
    pub keys_off: bool,
    /// The colour picker's recent and favourite colours (kept in the settings).
    pub recent_colors: Vec<Color32>,
    pub favorite_colors: Vec<Color32>,
    /// How many times the copied drawing was pasted (each lands a little further along).
    paste_count: u32,
    /// Where the pointer last was over the picture (picture pixels), for pasted text.
    last_hover: Option<Pos2>,
    /// Where the right-click menu was opened (picture pixels): Paste puts things there.
    menu_at: Option<Pos2>,
}

/// A guideline being shown: a vertical line at x or a horizontal one at y (picture pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Guide {
    V(f32),
    H(f32),
}

/// What a drag with Select is doing. `orig` is every shape as it was when the drag began.
enum SelDrag {
    Move { start: Pos2, orig: Vec<Shape> },
    /// A handle of the selection's box: which sides move (-1 left/top, 1 right/bottom, 0 neither).
    /// `from` is the box the grips sit on and `angle` its turn (a single turned shape resizes along
    /// its own sides).
    Resize { sx: i8, sy: i8, start: Pos2, from: Rect, angle: f32, orig: Vec<Shape> },
    /// The turning grip: about `center`, from the pointer's first direction `start`; `base` is
    /// the single shape's turn before (0 for several), `turned` the turn now (shown).
    Rotate { center: Pos2, start: f32, base: f32, turned: f32, orig: Vec<Shape> },
    /// One end of a single line or arrow (false: its start).
    End { end: bool, orig: Vec<Shape> },
    Marquee { a: Pos2, b: Pos2 },
}

/// A grip on the selection: a side or corner of its box, or an end of a line.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Handle {
    Side(i8, i8),
    End(bool),
    /// The round grip above the selection that turns it.
    Rotate,
}

/// How far above the selection the turning grip sits (screen points).
const ROTATE_REACH: f32 = 26.0;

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
        let base = Arc::new(img);
        Editor {
            source,
            pending,
            original: base.clone(),
            base,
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
            selected: Vec::new(),
            sel_drag: None,
            sel_snapped: false,
            editing: None,
            guides: true,
            guide_lines: Vec::new(),
            view: (Rect::NOTHING, 1.0),
            keys_off: false,
            recent_colors: Vec::new(),
            favorite_colors: Vec::new(),
            paste_count: 0,
            last_hover: None,
            menu_at: None,
        }
    }

    /// Edits that aren't saved yet (a text still being typed counts).
    pub fn unsaved(&self) -> bool {
        self.changed || self.typing.as_ref().is_some_and(|t| !t.1.trim().is_empty())
    }

    /// Saved elsewhere (as a new picture): nothing left to ask about.
    pub fn mark_saved(&mut self) {
        self.changed = false;
    }

    /// The finished picture, with a text still being typed put in first.
    pub fn finish(&mut self) -> RgbaImage {
        self.commit_typing();
        self.flatten()
    }

    /// The picture as it was opened, without any edits.
    pub fn original_image(&self) -> RgbaImage {
        (*self.original).clone()
    }

    /// Forget the selection and any half-done drag or retyping (the shapes changed under them).
    fn drop_selection(&mut self) {
        self.selected.clear();
        self.sel_drag = None;
        self.sel_snapped = false;
        if self.editing.is_some() {
            self.editing = None;
            self.typing = None;
        }
    }

    fn set_tool(&mut self, t: Tool) {
        self.commit_typing();
        if t != Tool::Select {
            self.selected.clear();
            self.sel_drag = None;
        }
        self.tool = t;
    }

    /// Change every picked shape; the first change of a selection is one undo step.
    fn edit_selected(&mut self, f: impl Fn(&mut Shape)) {
        if self.selected.is_empty() {
            return;
        }
        if !self.sel_snapped {
            self.snapshot();
            self.sel_snapped = true;
        }
        for &i in &self.selected {
            if let Some(s) = self.shapes.get_mut(i) {
                f(s);
            }
        }
        self.changed = true;
    }

    fn delete_selected(&mut self) {
        if self.selected.is_empty() {
            return;
        }
        self.snapshot();
        let mut idx = std::mem::take(&mut self.selected);
        idx.sort_unstable();
        idx.dedup();
        for i in idx.into_iter().rev() {
            if i < self.shapes.len() {
                self.shapes.remove(i);
            }
        }
        self.sel_snapped = false;
    }

    /// The selected shapes, in drawing order.
    fn picked_shapes(&self) -> Vec<Shape> {
        let mut idx = self.selected.clone();
        idx.sort_unstable();
        idx.dedup();
        idx.iter().filter_map(|&i| self.shapes.get(i).cloned()).collect()
    }

    /// Copy what's selected, to paste in this picture or another; other programs get it as a
    /// picture. False when nothing is selected.
    fn copy_selected(&mut self) -> bool {
        let picked = self.picked_shapes();
        if picked.is_empty() {
            return false;
        }
        *clip() = picked.clone();
        self.paste_count = 0;
        #[cfg(not(test))]
        if let Some(img) = self.drawing_picture(&picked) {
            let _ = crate::tasks::copy_image(&img);
        }
        true
    }

    /// Just these shapes on a see-through background, cut to their size.
    #[cfg_attr(test, allow(dead_code))]
    fn drawing_picture(&self, shapes: &[Shape]) -> Option<RgbaImage> {
        let (w, h) = self.base.dimensions();
        let r = shapes.iter().map(outer_bounds).reduce(|a, b| a.union(b))?.intersect(Rect::from_min_size(Pos2::ZERO, egui::vec2(w as f32, h as f32)));
        if !r.is_finite() || r.width() < 1.0 || r.height() < 1.0 {
            return None;
        }
        let all = render(&RgbaImage::new(w, h), shapes);
        let (x0, y0) = (r.min.x.floor() as u32, r.min.y.floor() as u32);
        let (x1, y1) = ((r.max.x.ceil() as u32).min(w), (r.max.y.ceil() as u32).min(h));
        Some(image::imageops::crop_imm(&all, x0, y0, x1 - x0, y1 - y0).to_image())
    }

    /// Put copies of shapes in, moved by `d`, and select them.
    fn add_copies(&mut self, shapes: Vec<Shape>, d: egui::Vec2) {
        if shapes.is_empty() {
            return;
        }
        self.commit_typing();
        self.snapshot();
        let start = self.shapes.len();
        for mut s in shapes {
            shift(&mut s, d);
            self.shapes.push(s);
        }
        self.tool = Tool::Select;
        self.selected = (start..self.shapes.len()).collect();
        self.sel_snapped = false;
    }

    /// Paste what was copied: centred on `at` (a right-click's spot), else each time a little
    /// further along.
    fn paste(&mut self, at: Option<Pos2>) {
        let clip = clip().clone();
        if clip.is_empty() {
            return;
        }
        let d = match (at, clip.iter().map(bounds).reduce(|a, b| a.union(b)).filter(|r| r.is_finite())) {
            (Some(p), Some(r)) => p - r.center(),
            _ => {
                self.paste_count += 1;
                let k = 16.0 * self.paste_count as f32;
                egui::vec2(k, k)
            }
        };
        self.add_copies(clip, d);
    }

    /// Text copied in another program, as a text in the picture: centred on `at`, else where the
    /// pointer was over the picture, else its middle. Lines are joined into one.
    fn paste_text(&mut self, t: &str, at: Option<Pos2>) {
        let line: String = t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(500).collect();
        if line.is_empty() {
            return;
        }
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let c = at.or(self.last_hover).unwrap_or(Pos2::new(w / 2.0, h / 2.0));
        let r = text_rect(Pos2::ZERO, &line, self.text_size);
        let s = Shape::Text { pos: c - r.center().to_vec2(), text: line, color: self.color, size: self.text_size, angle: 0.0 };
        self.add_copies(vec![s], egui::Vec2::ZERO);
    }

    /// The right-click menu: for what's selected (copy, cut, paste, duplicate, delete, text,
    /// turning, order), or, on an empty spot, paste, select all and copying the picture. Each item
    /// shows its keys.
    fn context_menu(&mut self, ui: &mut egui::Ui) -> Option<Outcome> {
        use std::f32::consts::FRAC_PI_2;
        let at = self.menu_at;
        let has_clip = !clip().is_empty();
        let n = self.selected.len();
        let one_text = match (n, self.selected.first().and_then(|&i| self.shapes.get(i))) {
            (1, Some(Shape::Text { text, .. })) => Some(text.clone()),
            _ => None,
        };
        let item = |ui: &mut egui::Ui, on: bool, label: &str, keys: &str| ui.add_enabled(on, egui::Button::new(label).shortcut_text(keys)).clicked();
        let mut out = None;
        let mut done = true;
        if n > 0 && item(ui, true, "Copy", "Ctrl+C") {
            self.copy_selected();
        } else if n > 0 && item(ui, true, "Cut", "Ctrl+X") {
            if self.copy_selected() {
                self.delete_selected();
            }
        } else if item(ui, has_clip, "Paste here", "Ctrl+V") {
            self.paste(at);
        } else if n > 0 && item(ui, true, "Duplicate", "Ctrl+D") {
            self.duplicate_selected();
        } else if n > 0 && item(ui, true, "Delete", "Del") {
            self.delete_selected();
        } else {
            done = false;
        }
        if !done && n > 0 {
            ui.separator();
            done = true;
            if one_text.is_some() && item(ui, true, "Edit text", "Enter") {
                let i = self.selected[0];
                self.edit_text(i);
            } else if let Some(t) = one_text.as_ref().filter(|_| item(ui, true, "Copy the words", "")) {
                ui.ctx().copy_text(t.clone());
            } else if item(ui, true, "Turn right 90°", "Ctrl+R") {
                self.turn_selected(FRAC_PI_2);
            } else if item(ui, true, "Turn left 90°", "Ctrl+Shift+R") {
                self.turn_selected(-FRAC_PI_2);
            } else if item(ui, true, "Bring to front", "") {
                self.restack_selected(true);
            } else if item(ui, true, "Send to back", "") {
                self.restack_selected(false);
            } else {
                done = false;
            }
        }
        if !done {
            ui.separator();
            done = true;
            if item(ui, !self.shapes.is_empty(), "Select all", "Ctrl+A") {
                self.tool = Tool::Select;
                self.selected = (0..self.shapes.len()).collect();
                self.sel_snapped = false;
            } else if n == 0 && item(ui, true, "Copy the picture", "Ctrl+C") {
                out = Some(Outcome::Copy(self.finish()));
            } else {
                done = false;
            }
        }
        if done {
            ui.close();
        }
        out
    }

    /// Turn what's selected by `d` radians: a single shape about its middle, several about the
    /// middle of them all.
    fn turn_selected(&mut self, d: f32) {
        let Some((r, _)) = self.sel_frame() else { return };
        self.snapshot();
        let c = r.center();
        for &i in &self.selected.clone() {
            if let Some(s) = self.shapes.get_mut(i) {
                rotate_shape(s, c, d);
            }
        }
        self.sel_snapped = false;
    }

    fn duplicate_selected(&mut self) {
        let picked = self.picked_shapes();
        self.add_copies(picked, egui::vec2(16.0, 16.0));
    }

    /// Bring the picked shapes in front of the rest (or behind it), keeping their own order.
    fn restack_selected(&mut self, front: bool) {
        if self.selected.is_empty() {
            return;
        }
        self.snapshot();
        let mut idx = self.selected.clone();
        idx.sort_unstable();
        idx.dedup();
        let picked: Vec<Shape> = idx.iter().filter_map(|&i| self.shapes.get(i).cloned()).collect();
        let rest: Vec<Shape> = self.shapes.iter().enumerate().filter(|(i, _)| !idx.contains(i)).map(|(_, s)| s.clone()).collect();
        let n = picked.len();
        if front {
            let start = rest.len();
            self.shapes = rest.into_iter().chain(picked).collect();
            self.selected = (start..start + n).collect();
        } else {
            self.shapes = picked.into_iter().chain(rest).collect();
            self.selected = (0..n).collect();
        }
        self.sel_snapped = false;
    }

    /// Retype a text that's already placed.
    fn edit_text(&mut self, i: usize) {
        self.commit_typing();
        if let Some(Shape::Text { pos, text, color, size, .. }) = self.shapes.get(i).cloned() {
            self.color = color;
            self.text_size = size;
            self.typing = Some((pos, text));
            self.editing = Some(i);
            self.selected = vec![i];
        }
    }

    /// The topmost shape at a point (picture pixels); `tol` is how near counts. An outline's inside
    /// counts only when nothing else is there, so what's drawn inside a box stays easy to pick.
    /// The selected shape at a point (the topmost, if several), anywhere on it or within its box:
    /// where shapes overlap, dragging or clicking keeps to what's selected.
    fn selected_at(&self, p: Pos2, tol: f32) -> Option<usize> {
        let mut sel = self.selected.clone();
        sel.sort_unstable();
        sel.into_iter().rev().find(|&i| self.shapes.get(i).is_some_and(|s| hit(s, p, tol) > 0 || bounds(s).expand(tol).contains(p)))
    }

    fn hit_at(&self, p: Pos2, tol: f32) -> Option<usize> {
        let mut weak = None;
        for (i, s) in self.shapes.iter().enumerate().rev() {
            if self.editing == Some(i) {
                continue;
            }
            match hit(s, p, tol) {
                2 => return Some(i),
                1 if weak.is_none() => weak = Some(i),
                _ => {}
            }
        }
        weak
    }

    fn selection_bounds(&self) -> Option<Rect> {
        self.selected.iter().filter_map(|&i| self.shapes.get(i)).map(bounds).reduce(|a, b| a.union(b))
    }

    /// Where things line up: the other shapes' edges and middles, and the picture's. Each comes
    /// with its kind (0 the left or top, 1 the middle, 2 the right or bottom): an edge lines up
    /// with the same kind of edge, so bottoms meet bottoms on one line.
    fn snap_targets(&self, skip: &[usize]) -> (Vec<(f32, u8)>, Vec<(f32, u8)>) {
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let mut xs = vec![(0.0, 0), (w / 2.0, 1), (w, 2)];
        let mut ys = vec![(0.0, 0), (h / 2.0, 1), (h, 2)];
        for (i, s) in self.shapes.iter().enumerate() {
            if skip.contains(&i) || self.editing == Some(i) {
                continue;
            }
            let r = outer_bounds(s);
            if !r.is_finite() {
                continue;
            }
            xs.extend([(r.min.x, 0), (r.center().x, 1), (r.max.x, 2)]);
            ys.extend([(r.min.y, 0), (r.center().y, 1), (r.max.y, 2)]);
        }
        (xs, ys)
    }

    /// Line a box up (its edges or middle with the same of the others) within `tol`: how far to
    /// move it, and the lines to show.
    fn snap_rect(&mut self, r: Rect, skip: &[usize], tol: f32, alt: bool) -> egui::Vec2 {
        self.snap_values(
            &[(r.min.x, Some(0)), (r.center().x, Some(1)), (r.max.x, Some(2))],
            &[(r.min.y, Some(0)), (r.center().y, Some(1)), (r.max.y, Some(2))],
            skip,
            tol,
            alt,
        )
    }

    /// The same for one point (a corner being drawn or dragged): any edge or middle.
    fn snap_point(&mut self, p: Pos2, skip: &[usize], tol: f32, alt: bool) -> Pos2 {
        p + self.snap_values(&[(p.x, None)], &[(p.y, None)], skip, tol, alt)
    }

    /// The nearest guideline for any of these x and y values (none given: that way isn't lined
    /// up). A value with a kind only meets guidelines of that kind.
    fn snap_values(&mut self, mx: &[(f32, Option<u8>)], my: &[(f32, Option<u8>)], skip: &[usize], tol: f32, alt: bool) -> egui::Vec2 {
        if !self.guides || alt {
            return egui::Vec2::ZERO;
        }
        let (xs, ys) = self.snap_targets(skip);
        let mut d = egui::Vec2::ZERO;
        if let Some((dx, x)) = nearest(mx, &xs, tol) {
            d.x = dx;
            self.guide_lines.push(Guide::V(x));
        }
        if let Some((dy, y)) = nearest(my, &ys, tol) {
            d.y = dy;
            self.guide_lines.push(Guide::H(y));
        }
        d
    }

    /// The box the selection's grips sit on, and its turn: a single turnable shape's own (turned)
    /// box, else the box around everything selected.
    fn sel_frame(&self) -> Option<(Rect, f32)> {
        if self.selected.len() == 1 {
            if let Some(f) = self.shapes.get(self.selected[0]).and_then(frame_of) {
                return Some(f);
            }
        }
        self.selection_bounds().filter(|r| r.is_finite()).map(|r| (r, 0.0))
    }

    /// The grips of the selection, on screen: both ends of a single line or arrow, else the
    /// corners and sides of the selection's box (corners only for text and steps, which keep
    /// their shape), and the turning grip above it.
    fn handles(&self, to_screen: &dyn Fn(Pos2) -> Pos2) -> Vec<(Handle, Pos2)> {
        if self.tool != Tool::Select || self.selected.is_empty() || self.typing.is_some() {
            return Vec::new();
        }
        if self.selected.len() == 1 {
            if let Some(Shape::Line { a, b, .. } | Shape::Arrow { a, b, .. }) = self.shapes.get(self.selected[0]) {
                return vec![(Handle::End(false), to_screen(*a)), (Handle::End(true), to_screen(*b))];
            }
        }
        let Some((r, angle)) = self.sel_frame() else { return Vec::new() };
        let corners_only = self.selected.iter().all(|&i| matches!(self.shapes.get(i), Some(Shape::Text { .. } | Shape::Step { .. })));
        let sr = screen_rect(r, to_screen).expand(4.0);
        let c = sr.center();
        let mut v = Vec::new();
        for sy in -1i8..=1 {
            for sx in -1i8..=1 {
                if (sx == 0 && sy == 0) || (corners_only && (sx == 0 || sy == 0)) {
                    continue;
                }
                let x = [sr.left(), c.x, sr.right()][(sx + 1) as usize];
                let y = [sr.top(), c.y, sr.bottom()][(sy + 1) as usize];
                v.push((Handle::Side(sx, sy), rotate_about(Pos2::new(x, y), c, angle)));
            }
        }
        // A single step is round: nothing to turn.
        let lone_step = self.selected.len() == 1 && matches!(self.shapes.get(self.selected[0]), Some(Shape::Step { .. }));
        if !lone_step {
            v.push((Handle::Rotate, rotate_about(Pos2::new(c.x, sr.top() - ROTATE_REACH), c, angle)));
        }
        v
    }

    /// A Select drag moved to `p` (picture pixels).
    fn drag_select(&mut self, p: Pos2, tol: f32, alt: bool, keep_shape: bool) {
        let sel = self.selected.clone();
        match self.sel_drag.take() {
            Some(SelDrag::Move { start, orig }) => {
                let d0 = p - start;
                let ob = sel.iter().filter_map(|&i| orig.get(i)).map(outer_bounds).reduce(|a, b| a.union(b));
                let d = match ob {
                    Some(r) if r.is_finite() => d0 + self.snap_rect(r.translate(d0), &sel, tol, alt),
                    _ => d0,
                };
                for &i in &sel {
                    if let (Some(s), Some(o)) = (self.shapes.get_mut(i), orig.get(i)) {
                        *s = o.clone();
                        shift(s, d);
                    }
                }
                self.sel_drag = Some(SelDrag::Move { start, orig });
            }
            Some(SelDrag::Rotate { center, start, base, orig, .. }) => {
                // Turned as far as the pointer went round; near a quarter turn it settles on it
                // (Alt: freely).
                use std::f32::consts::FRAC_PI_2;
                let mut d = (p - center).angle() - start;
                let target = base + d;
                let q = (target / FRAC_PI_2).round() * FRAC_PI_2;
                if !alt && (target - q).abs() < 7f32.to_radians() {
                    d = q - base;
                }
                for &i in &sel {
                    if let (Some(s), Some(o)) = (self.shapes.get_mut(i), orig.get(i)) {
                        *s = o.clone();
                        rotate_shape(s, center, d);
                    }
                }
                self.sel_drag = Some(SelDrag::Rotate { center, start, base, turned: norm_angle(base + d), orig });
            }
            Some(SelDrag::Resize { sx, sy, start, from, angle, orig }) if angle != 0.0 => {
                // A turned shape: resized along its own sides (no guidelines, which are straight).
                let d = rot(p - start, -angle);
                let (mut min, mut max) = (from.min, from.max);
                match sx {
                    -1 => min.x += d.x,
                    1 => max.x += d.x,
                    _ => {}
                }
                match sy {
                    -1 => min.y += d.y,
                    1 => max.y += d.y,
                    _ => {}
                }
                let only_text = sel.iter().all(|&i| matches!(orig.get(i), Some(Shape::Text { .. })));
                if (only_text || keep_shape) && sx != 0 && sy != 0 && from.height() > 0.5 {
                    let k = ((max.y - min.y) / from.height()).abs().max(0.05);
                    let w = from.width() * k;
                    if sx < 0 { min.x = max.x - w } else { max.x = min.x + w }
                }
                let local = Rect::from_two_pos(min, max);
                let to = Rect::from_center_size(from.center() + rot(local.center() - from.center(), angle), local.size());
                for &i in &sel {
                    if let (Some(s), Some(o)) = (self.shapes.get_mut(i), orig.get(i)) {
                        *s = o.clone();
                        set_frame(s, o, from, to);
                    }
                }
                self.sel_drag = Some(SelDrag::Resize { sx, sy, start, from, angle, orig });
            }
            Some(SelDrag::Resize { sx, sy, start, from, angle, orig }) => {
                let d = p - start;
                let (mut min, mut max) = (from.min, from.max);
                match sx {
                    -1 => min.x += d.x,
                    1 => max.x += d.x,
                    _ => {}
                }
                match sy {
                    -1 => min.y += d.y,
                    1 => max.y += d.y,
                    _ => {}
                }
                // The moving edges line up with the guidelines.
                // (Their drawn edges: the outside of the line.)
                let pad = sel.iter().filter_map(|&i| orig.get(i)).map(outer_bounds).reduce(|a, b| a.union(b)).filter(|r| r.is_finite()).map(|o| (from.min - o.min, o.max - from.max)).unwrap_or_default();
                let mx: Vec<(f32, Option<u8>)> = match sx {
                    -1 => vec![(min.x - pad.0.x, Some(0))],
                    1 => vec![(max.x + pad.1.x, Some(2))],
                    _ => vec![],
                };
                let my: Vec<(f32, Option<u8>)> = match sy {
                    -1 => vec![(min.y - pad.0.y, Some(0))],
                    1 => vec![(max.y + pad.1.y, Some(2))],
                    _ => vec![],
                };
                let snap = self.snap_values(&mx, &my, &sel, tol, alt);
                if sx < 0 { min.x += snap.x } else if sx > 0 { max.x += snap.x }
                if sy < 0 { min.y += snap.y } else if sy > 0 { max.y += snap.y }
                // Text and steps (or Shift) keep their proportions at a corner.
                let only_text = sel.iter().all(|&i| matches!(orig.get(i), Some(Shape::Text { .. } | Shape::Step { .. })));
                if (only_text || keep_shape) && sx != 0 && sy != 0 && from.height() > 0.5 {
                    let k = ((max.y - min.y) / from.height()).abs().max(0.05);
                    let w = from.width() * k;
                    if sx < 0 { min.x = max.x - w } else { max.x = min.x + w }
                }
                let to = Rect::from_two_pos(min, max);
                for &i in &sel {
                    if let (Some(s), Some(o)) = (self.shapes.get_mut(i), orig.get(i)) {
                        *s = o.clone();
                        remap(s, from, to);
                    }
                }
                self.sel_drag = Some(SelDrag::Resize { sx, sy, start, from, angle, orig });
            }
            Some(SelDrag::End { end, orig }) => {
                let q = self.snap_point(p, &sel, tol, alt);
                if let (Some(&i), true) = (sel.first(), sel.len() == 1) {
                    if let Some(Shape::Line { a, b, .. } | Shape::Arrow { a, b, .. }) = self.shapes.get_mut(i) {
                        if end { *b = q } else { *a = q }
                    }
                }
                self.sel_drag = Some(SelDrag::End { end, orig });
            }
            Some(SelDrag::Marquee { a, .. }) => self.sel_drag = Some(SelDrag::Marquee { a, b: p }),
            None => {}
        }
    }

    /// A Select drag ended: a move or resize is one undo step; a box picks what's wholly inside it.
    fn end_select_drag(&mut self, min_size: f32) {
        match self.sel_drag.take() {
            Some(SelDrag::Move { orig, .. } | SelDrag::Resize { orig, .. } | SelDrag::End { orig, .. } | SelDrag::Rotate { orig, .. }) => {
                if orig != self.shapes {
                    self.undo.push((self.base.clone(), orig, self.step));
                    if self.undo.len() > 60 {
                        self.undo.remove(0);
                    }
                    self.redo.clear();
                    self.changed = true;
                    self.sel_snapped = false;
                }
            }
            Some(SelDrag::Marquee { a, b }) => {
                let r = Rect::from_two_pos(a, b);
                if r.width() > min_size || r.height() > min_size {
                    for (i, s) in self.shapes.iter().enumerate() {
                        let sb = bounds(s);
                        if sb.is_finite() && r.contains_rect(sb) && !self.selected.contains(&i) {
                            self.selected.push(i);
                        }
                    }
                    self.sel_snapped = false;
                }
            }
            None => {}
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
        self.drop_selection();
        if let Some(s) = self.undo.pop() {
            self.redo.push((self.base.clone(), self.shapes.clone(), self.step));
            (self.base, self.shapes, self.step) = s;
        }
    }

    fn redo(&mut self) {
        self.drop_selection();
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
                self.drop_selection();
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
                self.drop_selection();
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
        // Save, save as new and close work even while a text is typed (it's put in first).
        if !self.keys_off {
            let (save, save_new, close) = ui.ctx().input(|i| {
                let c = i.modifiers.command;
                (c && !i.modifiers.shift && i.key_pressed(egui::Key::S), c && i.modifiers.shift && i.key_pressed(egui::Key::S), c && i.key_pressed(egui::Key::W))
            });
            if save {
                out = Some(Outcome::Done(self.finish()));
            } else if save_new {
                out = Some(Outcome::SaveCopy(self.finish()));
            } else if close {
                out = Some(Outcome::Close);
            }
        }
        // Keyboard shortcuts (not while typing text).
        // Only typing (a text in the picture, or a text box such as the colour box) holds them back;
        // a clicked button keeping the focus doesn't.
        let typing_anywhere = ui.ctx().text_edit_focused() || self.typing.is_some();
        if !typing_anywhere && !self.keys_off {
            // Ctrl+C, X and V come as their own events (Windows' clipboard keys), or as keys.
            let (undo, redo, copy, cut, paste, dup, turn, pasted_text) = ui.ctx().input(|i| {
                let c = i.modifiers.command;
                let ev = |f: fn(&egui::Event) -> bool| i.events.iter().any(f);
                (
                    c && i.key_pressed(egui::Key::Z) && !i.modifiers.shift,
                    c && (i.key_pressed(egui::Key::Y) || (i.key_pressed(egui::Key::Z) && i.modifiers.shift)),
                    ev(|e| matches!(e, egui::Event::Copy)) || (c && i.key_pressed(egui::Key::C)),
                    ev(|e| matches!(e, egui::Event::Cut)) || (c && i.key_pressed(egui::Key::X)),
                    ev(|e| matches!(e, egui::Event::Paste(_) | egui::Event::PasteImage(_))) || (c && i.key_pressed(egui::Key::V)),
                    c && i.key_pressed(egui::Key::D),
                    // Ctrl+R a quarter turn right, Ctrl+Shift+R left.
                    if c && i.key_pressed(egui::Key::R) { if i.modifiers.shift { -1.0 } else { 1.0 } } else { 0.0 },
                    // Text copied in another program.
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Paste(t) => Some(t.clone()),
                        _ => None,
                    }),
                )
            });
            if undo {
                self.undo();
            }
            if redo {
                self.redo();
            }
            // With something selected, Copy copies it (to paste here again); else the whole picture.
            if copy && !self.copy_selected() {
                out = Some(Outcome::Copy(self.finish()));
            }
            if cut && self.copy_selected() {
                self.delete_selected();
            }
            // Text from another program becomes a text in the picture; else what was copied here.
            if let Some(t) = pasted_text.filter(|t| !t.trim().is_empty()) {
                self.paste_text(&t, None);
            } else if paste {
                self.paste(None);
            }
            if turn != 0.0 {
                self.turn_selected(turn * std::f32::consts::FRAC_PI_2);
            }
            if dup {
                self.duplicate_selected();
            }
            let pressed: Option<Tool> = ui.ctx().input(|i| {
                if i.modifiers.command || i.modifiers.alt {
                    return None;
                }
                Tool::ALL.iter().copied().find(|t| t.key().is_some_and(|k| i.key_pressed(k)))
            });
            if let Some(t) = pressed {
                self.set_tool(t);
            }
            // The selection: Delete, Escape, Ctrl+A, Enter (retype a text), arrow keys (nudge).
            let (del, esc, all, enter, nudge) = ui.ctx().input(|i| {
                use egui::Key::*;
                let step = if i.modifiers.shift { 10.0 } else { 1.0 };
                let mut d = egui::Vec2::ZERO;
                if !i.modifiers.command {
                    if i.key_pressed(ArrowLeft) {
                        d.x -= step;
                    }
                    if i.key_pressed(ArrowRight) {
                        d.x += step;
                    }
                    if i.key_pressed(ArrowUp) {
                        d.y -= step;
                    }
                    if i.key_pressed(ArrowDown) {
                        d.y += step;
                    }
                }
                (i.key_pressed(Delete) || i.key_pressed(Backspace), i.key_pressed(Escape), i.modifiers.command && i.key_pressed(A), i.key_pressed(Enter), d)
            });
            if all && !self.shapes.is_empty() {
                self.set_tool(Tool::Select);
                self.selected = (0..self.shapes.len()).collect();
                self.sel_snapped = false;
            }
            if !self.selected.is_empty() {
                if del {
                    self.delete_selected();
                } else if esc {
                    self.selected.clear();
                    self.sel_snapped = false;
                } else if enter && self.selected.len() == 1 && matches!(self.shapes.get(self.selected[0]), Some(Shape::Text { .. })) {
                    self.edit_text(self.selected[0]);
                } else if nudge != egui::Vec2::ZERO {
                    self.edit_selected(|s| shift(s, nudge));
                }
            }
        }

        // Tools.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for t in Tool::ALL {
                let r = crate::icons::selectable(ui, self.tool == t, t.label());
                if r.clicked() {
                    self.set_tool(t);
                }
                let key = t.key().map(|k| format!("{k:?}")).unwrap_or_default();
                let tip = if t == Tool::Select {
                    format!("Pick what you drew: click it, or drag a box around several. Then move it, pull its corners, change its colour or size, or click a text again to retype it. Shortcut: {key}")
                } else {
                    format!("Shortcut: {key}")
                };
                r.on_hover_text(tip);
            }
            ui.separator();
            if crate::icons::selectable(ui, self.guides, "\u{E80A} Guides")
                .on_hover_text("Guidelines: what you place or move lines up with the other things and with the picture's edges and middle. Hold Alt to place freely.")
                .clicked()
            {
                self.guides = !self.guides;
            }
        });
        // Colour, size and actions: for what's selected, else for what's drawn next.
        let picked: Vec<Shape> = self.selected.iter().filter_map(|&i| self.shapes.get(i).cloned()).collect();
        let has_sel = !picked.is_empty();
        ui.horizontal_wrapped(|ui| {
            for c in COLORS {
                // Round, the one in use ringed.
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), Sense::click());
                ui.painter().circle_filled(rect.center(), 8.0, c);
                if c == Color32::BLACK || c == Color32::WHITE {
                    ui.painter().circle_stroke(rect.center(), 8.0, Stroke::new(1.0, Color32::from_gray(110)));
                }
                if self.color == c {
                    ui.painter().circle_stroke(rect.center(), 10.5, Stroke::new(2.0, accent));
                } else if resp.hovered() {
                    ui.painter().circle_stroke(rect.center(), 10.0, Stroke::new(1.0, Color32::from_gray(160)));
                }
                if resp.clicked() {
                    self.color = c;
                    self.edit_selected(|s| *color_mut(s) = c);
                }
            }
            // The rainbow circle: every colour, opacity, typed colours, recent and favourites.
            if crate::colorpick::button(ui, &mut self.color, &mut self.recent_colors, &mut self.favorite_colors) {
                let c = self.color;
                self.edit_selected(|s| *color_mut(s) = c);
            }
            ui.separator();
            let sel_size = picked.iter().find_map(size_of);
            let sel_width = picked.iter().find_map(width_of);
            let sel_fill = picked.iter().find_map(fill_of);
            let tool_size = matches!(self.tool, Tool::Text | Tool::Step) || self.typing.is_some();
            let tool_width = matches!(self.tool, Tool::Rect | Tool::Ellipse | Tool::Arrow | Tool::Line | Tool::Pen);
            let tool_fill = matches!(self.tool, Tool::Rect | Tool::Ellipse);
            if sel_size.is_some() || (!has_sel && tool_size) {
                ui.label("Size");
                let mut v = sel_size.unwrap_or(self.text_size);
                if ui.add(egui::Slider::new(&mut v, 10.0..=120.0).show_value(false)).changed() {
                    self.text_size = v;
                    self.edit_selected(|s| set_size(s, v));
                }
            }
            if sel_width.is_some() || (!has_sel && tool_width) {
                ui.label("Line");
                let mut v = sel_width.unwrap_or(self.width);
                if ui.add(egui::Slider::new(&mut v, 1.0..=24.0).show_value(false)).changed() {
                    self.width = v;
                    self.edit_selected(|s| set_width(s, v));
                }
            }
            if sel_fill.is_some() || (!has_sel && tool_fill) {
                let mut v = sel_fill.unwrap_or(self.fill);
                if ui.checkbox(&mut v, "Filled").changed() {
                    self.fill = v;
                    self.edit_selected(|s| set_fill(s, v));
                }
            }
            if self.tool == Tool::Step && !has_sel {
                ui.label(egui::RichText::new(format!("next: {}", self.step)).color(weak));
                if ui.small_button("restart at 1").clicked() {
                    self.step = 1;
                }
            }
            if has_sel {
                ui.separator();
                ui.label(egui::RichText::new(format!("{} selected", picked.len())).color(weak));
                if picked.len() == 1 && matches!(picked[0], Shape::Text { .. }) && self.typing.is_none() && ui.button("Edit text").on_hover_text("Or click the text again, or press Enter").clicked() {
                    let i = self.selected[0];
                    self.edit_text(i);
                }
                if ui.button("Duplicate").on_hover_text("A copy beside it (Ctrl+D). Ctrl+C and Ctrl+V copy and paste too, also into another picture").clicked() {
                    self.duplicate_selected();
                }
                if ui.button("To front").on_hover_text("In front of everything else drawn").clicked() {
                    self.restack_selected(true);
                }
                if ui.button("To back").on_hover_text("Behind everything else drawn").clicked() {
                    self.restack_selected(false);
                }
                if ui.button("Delete").on_hover_text("Delete key").clicked() {
                    self.delete_selected();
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
                out = Some(Outcome::Done(self.finish()));
            }
            if self.source.is_some() && ui.button("Save as new picture").on_hover_text("Ctrl+Shift+S").clicked() {
                out = Some(Outcome::SaveCopy(self.finish()));
            }
            if ui.button("Copy").on_hover_text("Ctrl+C").clicked() {
                out = Some(Outcome::Copy(self.finish()));
            }
            if ui.button("Upload").clicked() {
                out = Some(Outcome::Upload(self.finish()));
            }
            if ui.button("Pin to screen").clicked() {
                out = Some(Outcome::Pin(self.finish()));
            }
            if ui.button("Close").on_hover_text("Ctrl+W").clicked() {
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
            self.tex = Some(ui.ctx().load_texture("editor-image", ci, crate::ui::PICTURE_TEXTURE));
            self.tex_for = ptr;
        }
        let avail = ui.available_rect_before_wrap();
        let (iw, ih) = (self.base.width() as f32, self.base.height() as f32);
        // At most one picture pixel per screen pixel (also on scaled-up screens), and on whole
        // screen pixels, so a picture shown at its size is exactly sharp.
        let ppp = ui.ctx().pixels_per_point();
        let scale = ((avail.width() - 8.0) / iw).min((avail.height() - 8.0) / ih).min(1.0 / ppp).max(0.02);
        let snap = |v: f32| (v * ppp).round() / ppp;
        let corner = avail.center() - egui::vec2(iw * scale, ih * scale) / 2.0;
        let img_rect = Rect::from_min_size(Pos2::new(snap(corner.x), snap(corner.y)), egui::vec2(iw * scale, ih * scale));
        let resp = ui.allocate_rect(avail, Sense::click_and_drag());
        let painter = ui.painter_at(avail);
        painter.rect_filled(avail, CornerRadius::same(4), Color32::from_gray(18));
        if let Some(t) = &self.tex {
            painter.image(t.id(), img_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        let to_screen = |p: Pos2| img_rect.min + p.to_vec2() * scale;
        let to_img = |p: Pos2| Pos2::new(((p.x - img_rect.min.x) / scale).clamp(0.0, iw), ((p.y - img_rect.min.y) / scale).clamp(0.0, ih));
        // How near counts (a pick, a guideline): a few screen pixels, in picture pixels.
        let tol = 7.0 / scale;
        let (alt, shift_held) = ui.input(|i| (i.modifiers.alt, i.modifiers.shift));
        self.guide_lines.clear();
        self.view = (img_rect, scale);

        for (i, s) in self.shapes.iter().enumerate() {
            if self.editing != Some(i) {
                paint_shape(&painter, s, &to_screen, scale);
            }
        }
        if let Some(s) = &self.live {
            paint_shape(&painter, s, &to_screen, scale);
        }

        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
        let handles = self.handles(&to_screen);
        let handle_at = |p: Pos2| handles.iter().find(|(_, hp)| hp.distance(p) <= 8.0).map(|h| h.0);
        // Shapes that line up as they're drawn (the pen draws freely).
        let snaps = matches!(self.tool, Tool::Rect | Tool::Ellipse | Tool::Arrow | Tool::Line | Tool::Highlight);
        if resp.hovered() {
            let icon = match self.tool {
                Tool::Text => egui::CursorIcon::Text,
                Tool::Select => match (&self.sel_drag, pointer) {
                    (Some(SelDrag::Move { .. }), _) => egui::CursorIcon::Grabbing,
                    (Some(SelDrag::Rotate { .. }), _) => egui::CursorIcon::None,
                    (Some(SelDrag::Marquee { .. }), _) | (_, None) => egui::CursorIcon::Default,
                    (_, Some(p)) => match handle_at(p) {
                        Some(Handle::Side(sx, sy)) => match (sx, sy) {
                            (0, _) => egui::CursorIcon::ResizeVertical,
                            (_, 0) => egui::CursorIcon::ResizeHorizontal,
                            (a, b) if a == b => egui::CursorIcon::ResizeNwSe,
                            _ => egui::CursorIcon::ResizeNeSw,
                        },
                        Some(Handle::End(_)) => egui::CursorIcon::Crosshair,
                        // The turning grip: a turning arrow follows the pointer instead (drawn below).
                        Some(Handle::Rotate) => egui::CursorIcon::None,
                        None if self.selected_at(to_img(p), tol).or_else(|| self.hit_at(to_img(p), tol)).is_some() => egui::CursorIcon::Move,
                        None => egui::CursorIcon::Default,
                    },
                },
                _ => egui::CursorIcon::Crosshair,
            };
            ui.ctx().set_cursor_icon(icon);
        }
        let turning_cursor = matches!(self.sel_drag, Some(SelDrag::Rotate { .. })) || (self.tool == Tool::Select && self.sel_drag.is_none() && resp.hover_pos().is_some_and(|p| handle_at(p) == Some(Handle::Rotate)));
        if turning_cursor {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        }
        self.last_hover = resp.hover_pos().map(to_img);
        // Drawing, and dragging with Select.
        if resp.drag_started() {
            // Where the press began (the drag is noticed a few pixels later).
            if let Some(p) = ui.input(|i| i.pointer.press_origin()).or(pointer) {
                self.commit_typing();
                let a = to_img(p);
                if self.tool == Tool::Select {
                    let orig = self.shapes.clone();
                    self.sel_drag = Some(match handle_at(p) {
                        Some(Handle::End(end)) => SelDrag::End { end, orig },
                        Some(Handle::Side(sx, sy)) => {
                            let (from, angle) = self.sel_frame().unwrap_or((Rect::NOTHING, 0.0));
                            SelDrag::Resize { sx, sy, start: a, from, angle, orig }
                        }
                        Some(Handle::Rotate) => {
                            let (r, angle) = self.sel_frame().unwrap_or((Rect::NOTHING, 0.0));
                            let base = if self.selected.len() == 1 { angle } else { 0.0 };
                            SelDrag::Rotate { center: r.center(), start: (a - r.center()).angle(), base, turned: base, orig }
                        }
                        None => match self.selected_at(a, tol).or_else(|| self.hit_at(a, tol)) {
                            Some(i) => {
                                if !self.selected.contains(&i) {
                                    if !shift_held {
                                        self.selected.clear();
                                    }
                                    self.selected.push(i);
                                    self.sel_snapped = false;
                                }
                                SelDrag::Move { start: a, orig }
                            }
                            None => {
                                if !shift_held {
                                    self.selected.clear();
                                }
                                self.sel_snapped = false;
                                SelDrag::Marquee { a, b: a }
                            }
                        },
                    });
                } else {
                    let a = if snaps { self.snap_point(a, &[], tol, alt) } else { a };
                    self.drag_start = Some(a);
                    self.live = self.make(a, a);
                }
            }
        }
        if resp.dragged() {
            if let Some(p) = pointer {
                let b = to_img(p);
                if self.tool == Tool::Select {
                    self.drag_select(b, tol, alt, shift_held);
                } else if let Some(a) = self.drag_start {
                    if let Some(Shape::Pen { points, .. }) = &mut self.live {
                        if points.last().is_none_or(|l| l.distance(b) > 1.0 / scale) {
                            points.push(b);
                        }
                    } else {
                        let b = if snaps { self.snap_point(b, &[], tol, alt) } else { b };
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
        }
        if resp.drag_stopped() {
            if self.tool == Tool::Select {
                self.end_select_drag(3.0 / scale);
            } else if let (Some(a), Some(p)) = (self.drag_start.take(), pointer) {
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
                self.commit_typing();
                // What's selected comes first where things overlap (a pasted copy over its original).
                let hit = if self.tool == Tool::Select { self.selected_at(at, tol).or_else(|| self.hit_at(at, tol)) } else { self.hit_at(at, tol) };
                match self.tool {
                    Tool::Select => match hit {
                        Some(i) if shift_held => {
                            if let Some(k) = self.selected.iter().position(|&x| x == i) {
                                self.selected.remove(k);
                            } else {
                                self.selected.push(i);
                            }
                            self.sel_snapped = false;
                        }
                        // A click on the one selected text: retype it.
                        Some(i) if self.selected == [i] && matches!(self.shapes.get(i), Some(Shape::Text { .. })) => self.edit_text(i),
                        Some(i) => {
                            self.selected = vec![i];
                            self.sel_snapped = false;
                        }
                        None => {
                            if !shift_held {
                                self.selected.clear();
                            }
                            self.sel_snapped = false;
                        }
                    },
                    Tool::Text => match hit {
                        // A click on a text that's there: retype it.
                        Some(i) if matches!(self.shapes.get(i), Some(Shape::Text { .. })) => self.edit_text(i),
                        _ => {
                            let at = self.snap_point(at, &[], tol, alt);
                            self.typing = Some((at, String::new()));
                        }
                    },
                    Tool::Step => {
                        let at = self.snap_point(at, &[], tol, alt);
                        let n = self.step;
                        self.commit(Shape::Step { pos: at, n, color: self.color, size: self.text_size });
                        self.step = n + 1;
                    }
                    // A click (not a drag) on something drawn picks it.
                    Tool::Rect | Tool::Ellipse | Tool::Arrow | Tool::Line | Tool::Pen | Tool::Highlight => {
                        if let Some(i) = hit {
                            self.set_tool(Tool::Select);
                            self.selected = vec![i];
                            self.sel_snapped = false;
                        }
                    }
                    _ => {}
                }
            }
        }

        // Right-click: what's under the pointer is selected, and a menu offers what can be done.
        if resp.secondary_clicked() {
            if let Some(p) = pointer {
                self.commit_typing();
                let at = to_img(p);
                self.menu_at = Some(at);
                match self.hit_at(at, tol) {
                    Some(i) => {
                        if !self.selected.contains(&i) {
                            self.selected = vec![i];
                            self.sel_snapped = false;
                        }
                        self.tool = Tool::Select;
                    }
                    None => self.selected.clear(),
                }
            }
        }
        let mut from_menu = None;
        resp.context_menu(|ui| from_menu = self.context_menu(ui));
        if from_menu.is_some() {
            out = from_menu;
        }

        // What's under the pointer, the selection with its grips, the box being dragged and the
        // guidelines. Outlines follow a turned shape.
        let poly_screen = |s: &Shape, pad: f32| outline_corners(s, pad / scale).map(|q| to_screen(q));
        if self.tool == Tool::Select && self.sel_drag.is_none() {
            if let Some(i) = resp.hover_pos().and_then(|p| self.hit_at(to_img(p), tol)) {
                if !self.selected.contains(&i) {
                    let pts = poly_screen(&self.shapes[i], outline_room(&self.shapes[i]));
                    painter.add(egui::Shape::closed_line(pts.to_vec(), Stroke::new(1.0, accent.gamma_multiply(0.7))));
                }
            }
        }
        for &i in &self.selected {
            if self.editing == Some(i) {
                continue;
            }
            if let Some(s) = self.shapes.get(i) {
                let pts = poly_screen(s, outline_room(s));
                dashed_poly(&painter, &pts, Stroke::new(1.5, accent));
            }
        }
        if !matches!(self.sel_drag, Some(SelDrag::Move { .. })) {
            let frame_angle = self.sel_frame().map(|f| f.1).unwrap_or(0.0);
            for (h, p) in self.handles(&to_screen) {
                match h {
                    Handle::End(_) => {
                        painter.circle_filled(p, 5.0, Color32::WHITE);
                        painter.circle_stroke(p, 5.0, Stroke::new(1.5, accent));
                    }
                    Handle::Side(..) => {
                        let corners = corners(Rect::from_center_size(p, egui::vec2(9.0, 9.0)), frame_angle);
                        painter.add(egui::Shape::convex_polygon(corners.to_vec(), Color32::WHITE, Stroke::new(1.5, accent)));
                    }
                    Handle::Rotate => {
                        // A stem from the top's middle up to a round grip, as in PowerPoint.
                        let base = p + rot(egui::vec2(0.0, ROTATE_REACH - 4.0), frame_angle);
                        painter.line_segment([base, p], Stroke::new(1.5, accent));
                        painter.circle_filled(p, 6.5, Color32::WHITE);
                        painter.circle_stroke(p, 6.5, Stroke::new(1.5, accent));
                        crate::icons::draw(&painter, p, "\u{E7AD}", FontId::proportional(9.0), accent);
                    }
                }
            }
        }
        // While turning: how far, beside the grip.
        if let (Some(SelDrag::Rotate { turned, .. }), Some(p)) = (&self.sel_drag, pointer) {
            let deg = turned.to_degrees().round() as i32;
            let label = format!("{}°", (deg + 360) % 360);
            let at = p + egui::vec2(16.0, -16.0);
            let r = painter.text(at, Align2::LEFT_BOTTOM, &label, FontId::proportional(13.0), Color32::WHITE);
            painter.rect_filled(r.expand(4.0), CornerRadius::same(4), Color32::from_black_alpha(190));
            painter.text(at, Align2::LEFT_BOTTOM, &label, FontId::proportional(13.0), Color32::WHITE);
        }
        // Over the turning grip and while turning: a turning arrow in place of the pointer.
        if turning_cursor {
            if let Some(p) = resp.hover_pos().or(pointer) {
                painter.circle_filled(p, 11.0, Color32::from_black_alpha(150));
                crate::icons::draw(&painter, p, "\u{E7AD}", FontId::proportional(16.0), Color32::WHITE);
            }
        }
        if let Some(SelDrag::Marquee { a, b }) = &self.sel_drag {
            let r = Rect::from_two_pos(to_screen(*a), to_screen(*b));
            painter.rect_filled(r, CornerRadius::ZERO, accent.gamma_multiply(0.15));
            painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, accent), StrokeKind::Inside);
        }
        let guide = Stroke::new(1.0, Color32::from_rgb(0xFF, 0x4D, 0x8D));
        let mut seen: Vec<Guide> = Vec::new();
        for g in self.guide_lines.clone() {
            if seen.contains(&g) {
                continue;
            }
            seen.push(g);
            let pts = match g {
                Guide::V(x) => [to_screen(Pos2::new(x, 0.0)), to_screen(Pos2::new(x, ih))],
                Guide::H(y) => [to_screen(Pos2::new(0.0, y)), to_screen(Pos2::new(iw, y))],
            };
            painter.extend(egui::Shape::dashed_line(&pts, guide, 6.0, 4.0));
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
                        // The letters exactly where they'll stay.
                        .margin(egui::Margin::ZERO)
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
            } else {
                // Escape: a retyped text stays as it was.
                self.editing = None;
            }
        }
        out
    }

    fn commit_typing(&mut self) {
        let editing = self.editing.take();
        if let Some((pos, text)) = self.typing.take() {
            // A retyped text keeps its turn.
            let angle = match editing.and_then(|i| self.shapes.get(i)) {
                Some(Shape::Text { angle, .. }) => *angle,
                _ => 0.0,
            };
            let new = Shape::Text { pos, text: text.clone(), color: self.color, size: self.text_size, angle };
            match editing {
                Some(i) if matches!(self.shapes.get(i), Some(Shape::Text { .. })) => {
                    if text.trim().is_empty() {
                        // Emptied: the text is gone.
                        self.snapshot();
                        self.shapes.remove(i);
                        self.selected.clear();
                    } else if self.shapes[i] != new {
                        self.snapshot();
                        self.shapes[i] = new;
                    }
                }
                _ => {
                    if !text.trim().is_empty() {
                        self.commit(new);
                    }
                }
            }
            self.sel_snapped = false;
        }
    }

    fn make(&self, a: Pos2, b: Pos2) -> Option<Shape> {
        let (color, width, fill) = (self.color, self.width, self.fill);
        Some(match self.tool {
            Tool::Rect => Shape::Rect { a, b, color, width, fill, angle: 0.0 },
            Tool::Ellipse => Shape::Ellipse { a, b, color, width, fill, angle: 0.0 },
            Tool::Arrow => Shape::Arrow { a, b, color, width },
            Tool::Line => Shape::Line { a, b, color, width },
            Tool::Pen => Shape::Pen { points: vec![a, b], color, width },
            Tool::Highlight => Shape::Highlight { a, b, color, angle: 0.0 },
            _ => return None,
        })
    }

    /// For previews (pictures of the app): a few drawn things, two of them selected.
    pub fn preview_drawing(&mut self) {
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let c = Pos2::new(w * 0.35, h * 0.45);
        self.shapes.push(Shape::Rect { a: c - egui::vec2(w * 0.12, h * 0.08), b: c + egui::vec2(w * 0.12, h * 0.08), color: COLORS[0], width: 6.0, fill: false, angle: 0.35 });
        self.shapes.push(Shape::Text { pos: c + egui::vec2(w * 0.2, -h * 0.03), text: "Turned and lined up".into(), color: COLORS[2], size: (h * 0.05).max(20.0), angle: 0.0 });
        self.shapes.push(Shape::Arrow { a: c + egui::vec2(-w * 0.25, h * 0.25), b: c + egui::vec2(-w * 0.13, h * 0.1), color: COLORS[4], width: 6.0 });
        self.tool = Tool::Select;
        self.selected = vec![0];
        self.recent_colors = vec![COLORS[4], COLORS[1], Color32::from_rgba_unmultiplied(120, 200, 80, 160)];
        self.favorite_colors = vec![COLORS[0], Color32::from_rgb(0x27, 0x27, 0x27)];
    }

    #[cfg(test)]
    pub fn add_for_test(&mut self, s: Shape) {
        self.commit(s);
    }
}

// ------------------------------------------------------------ picking and changing shapes

/// The editor's text font: the app's own (Arial; Segoe UI without it), so the saved picture shows
/// the same letters as the screen.
fn label_font() -> Option<ab_glyph::FontRef<'static>> {
    static FONT: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    let bytes = FONT
        .get_or_init(|| {
            let dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
            ["arial.ttf", "segoeui.ttf"].iter().find_map(|f| std::fs::read(dir.join(f)).ok())
        })
        .as_deref()?;
    ab_glyph::FontRef::try_from_slice(bytes).ok()
}

/// A line of text laid out as the screen lays it (the size is the font's em, as egui sizes
/// fonts; the baseline at the ascent from the top).
struct TextLayout {
    glyphs: Vec<ab_glyph::Glyph>,
    width: f32,
    /// The row's height (ascent, descent and the line gap), as egui makes it.
    row: f32,
    /// What's drawn (the letters' own outlines), from the top-left of the row.
    ink: Rect,
}

fn layout_text(font: &ab_glyph::FontRef, text: &str, size: f32) -> TextLayout {
    use ab_glyph::{Font, ScaleFont};
    let scale = ab_glyph::PxScale::from(size * font.height_unscaled() / font.units_per_em().unwrap_or(1.0).max(1.0));
    let sf = font.as_scaled(scale);
    let (hs, vs) = (sf.h_scale_factor(), sf.v_scale_factor());
    let mut x = 0.0f32;
    let mut glyphs = Vec::new();
    let mut ink = Rect::NOTHING;
    let mut prev = None;
    for ch in text.chars() {
        let gid = font.glyph_id(ch);
        if let Some(p) = prev {
            x += sf.kern(p, gid);
        }
        if let Some(o) = font.outline(gid) {
            // Font units grow upwards; ab_glyph keeps the top in min.y and the bottom in max.y.
            let b = o.bounds;
            ink = ink.union(Rect::from_min_max(Pos2::new(x + b.min.x * hs, sf.ascent() - b.min.y * vs), Pos2::new(x + b.max.x * hs, sf.ascent() - b.max.y * vs)));
        }
        glyphs.push(gid.with_scale_and_position(scale, ab_glyph::point(x, sf.ascent())));
        x += sf.h_advance(gid);
        prev = Some(gid);
    }
    let row = sf.ascent() - sf.descent() + sf.line_gap();
    if !ink.is_finite() || ink.width() <= 0.0 {
        ink = Rect::from_min_size(Pos2::ZERO, egui::vec2(x.max(size * 0.3), row));
    }
    TextLayout { glyphs, width: x, row, ink }
}

/// Where a text's letters are, from where it's placed (picture pixels).
fn text_ink(pos: Pos2, text: &str, size: f32) -> Rect {
    match label_font() {
        Some(font) => layout_text(&font, text, size).ink.translate(pos.to_vec2()),
        None => Rect::from_min_size(pos, egui::vec2((text.chars().count() as f32 * size * 0.55).max(size * 0.3), size * 1.15)),
    }
}

/// A text's box: its letters with a little room around them, the same on every side (grows with
/// the text). It's what's outlined when the text is selected and what lines up with guidelines.
fn text_rect(pos: Pos2, text: &str, size: f32) -> Rect {
    text_ink(pos, text, size).expand(TEXT_MARGIN * size)
}

/// The room around a text's letters in its box, as a share of its size.
const TEXT_MARGIN: f32 = 0.15;

/// Draw editor text into the picture exactly as the screen shows it: placed by its top-left (and
/// turned about the middle of its letters), or (a step's number) centred on `pos`. The letters
/// are filled as smooth outlines, so turned text is as sharp as straight text.
fn draw_label(pm: &mut tiny_skia::Pixmap, pos: Pos2, text: &str, color: Color32, size: f32, centered: bool, angle: f32) {
    use ab_glyph::{Font, OutlineCurve, ScaleFont};
    let Some(font) = label_font() else { return };
    let l = layout_text(&font, text, size);
    let origin = if centered { Pos2::new(pos.x - l.width / 2.0, pos.y - l.row / 2.0) } else { pos };
    let mut pb = tiny_skia::PathBuilder::new();
    for g in &l.glyphs {
        let Some(outline) = font.outline(g.id) else { continue };
        let sf = font.as_scaled(g.scale);
        let (hs, vs) = (sf.h_scale_factor(), sf.v_scale_factor());
        // Font units grow upwards from the baseline.
        let at = |p: ab_glyph::Point| (origin.x + g.position.x + p.x * hs, origin.y + g.position.y - p.y * vs);
        let mut last: Option<ab_glyph::Point> = None;
        for c in &outline.curves {
            let start = match c {
                OutlineCurve::Line(p0, _) | OutlineCurve::Quad(p0, _, _) | OutlineCurve::Cubic(p0, _, _, _) => *p0,
            };
            if last != Some(start) {
                if last.is_some() {
                    pb.close();
                }
                let (x, y) = at(start);
                pb.move_to(x, y);
            }
            match c {
                OutlineCurve::Line(_, p1) => {
                    let (x, y) = at(*p1);
                    pb.line_to(x, y);
                    last = Some(*p1);
                }
                OutlineCurve::Quad(_, p1, p2) => {
                    let ((x1, y1), (x2, y2)) = (at(*p1), at(*p2));
                    pb.quad_to(x1, y1, x2, y2);
                    last = Some(*p2);
                }
                OutlineCurve::Cubic(_, p1, p2, p3) => {
                    let ((x1, y1), (x2, y2), (x3, y3)) = (at(*p1), at(*p2), at(*p3));
                    pb.cubic_to(x1, y1, x2, y2, x3, y3);
                    last = Some(*p3);
                }
            }
        }
        if last.is_some() {
            pb.close();
        }
    }
    let Some(path) = pb.finish() else { return };
    let mut paint = tiny_skia::Paint::default();
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    paint.set_color_rgba8(r, g, b, a);
    paint.anti_alias = true;
    let tf = if angle == 0.0 {
        tiny_skia::Transform::identity()
    } else {
        let c = l.ink.translate(origin.to_vec2()).center();
        tiny_skia::Transform::from_rotate_at(angle.to_degrees(), c.x, c.y)
    };
    pm.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tf, None);
}



/// Turn a vector by `a` radians (clockwise on screen, where y grows downwards).
fn rot(v: egui::Vec2, a: f32) -> egui::Vec2 {
    let (s, c) = a.sin_cos();
    egui::vec2(v.x * c - v.y * s, v.x * s + v.y * c)
}

fn rotate_about(p: Pos2, c: Pos2, a: f32) -> Pos2 {
    c + rot(p - c, a)
}

/// A shape that turns as a whole: its box before turning (picture pixels) and its turn.
fn frame_of(s: &Shape) -> Option<(Rect, f32)> {
    match s {
        Shape::Rect { a, b, angle, .. } | Shape::Ellipse { a, b, angle, .. } | Shape::Highlight { a, b, angle, .. } => Some((Rect::from_two_pos(*a, *b), *angle)),
        Shape::Text { pos, text, size, angle, .. } => Some((text_rect(*pos, text, *size), *angle)),
        _ => None,
    }
}

fn angle_mut(s: &mut Shape) -> Option<&mut f32> {
    match s {
        Shape::Rect { angle, .. } | Shape::Ellipse { angle, .. } | Shape::Highlight { angle, .. } | Shape::Text { angle, .. } => Some(angle),
        _ => None,
    }
}

/// The four corners of a box turned about its middle (top-left, top-right, bottom-right, bottom-left).
fn corners(r: Rect, a: f32) -> [Pos2; 4] {
    let c = r.center();
    [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].map(|p| rotate_about(p, c, a))
}

fn hull(pts: &[Pos2]) -> Rect {
    pts.iter().fold(Rect::NOTHING, |r, p| r.union(Rect::from_min_max(*p, *p)))
}

/// The box a shape takes (picture pixels; lines without their thickness; turned shapes by the
/// box around them).
fn bounds(s: &Shape) -> Rect {
    if let Some((r, a)) = frame_of(s).filter(|f| f.1 != 0.0) {
        return match s {
            Shape::Ellipse { .. } => ellipse_hull(r, a),
            _ => hull(&corners(r, a)),
        };
    }
    match s {
        Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } | Shape::Arrow { a, b, .. } | Shape::Line { a, b, .. } | Shape::Highlight { a, b, .. } => Rect::from_two_pos(*a, *b),
        Shape::Pen { points, .. } => hull(points),
        Shape::Text { pos, text, size, .. } => text_rect(*pos, text, *size),
        Shape::Step { pos, size, .. } => Rect::from_center_size(*pos, egui::Vec2::splat(size * 1.5)),
    }
}

/// The exact box around a turned ellipse.
fn ellipse_hull(r: Rect, a: f32) -> Rect {
    let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
    let (s, c) = a.sin_cos();
    let ex = ((rx * c).powi(2) + (ry * s).powi(2)).sqrt();
    let ey = ((rx * s).powi(2) + (ry * c).powi(2)).sqrt();
    Rect::from_center_size(r.center(), egui::vec2(ex * 2.0, ey * 2.0))
}

/// How much a shape's line reaches beyond its box (half its thickness), for outlines.
fn line_pad(s: &Shape) -> f32 {
    match s {
        Shape::Rect { width, fill: false, .. } | Shape::Ellipse { width, fill: false, .. } | Shape::Line { width, .. } | Shape::Pen { width, .. } => width / 2.0,
        _ => 0.0,
    }
}

/// The box a shape covers as drawn: lines with their thickness and an arrow with its head. Things
/// line up with these edges (the outside of a line), and with their middles.
fn outer_bounds(s: &Shape) -> Rect {
    if let Some((r, a)) = frame_of(s).filter(|f| f.1 != 0.0) {
        let r = r.expand(line_pad(s));
        return match s {
            Shape::Ellipse { .. } => ellipse_hull(r, a),
            _ => hull(&corners(r, a)),
        };
    }
    match s {
        Shape::Arrow { a, b, width, .. } => {
            let (_, head) = arrow_head(*a, *b, *width);
            head.iter().fold(Rect::from_min_max(*a, *a).expand(width / 2.0), |r, p| r.union(Rect::from_min_max(*p, *p)))
        }
        _ => bounds(s).expand(line_pad(s)),
    }
}

/// The outline drawn around a picked shape: its turned box (with its line), or its box.
/// How far outside a shape its selection outline is drawn (screen points): a text's own box is
/// the outline (so it lines up exactly with what it meets), other shapes get a little room.
fn outline_room(s: &Shape) -> f32 {
    if matches!(s, Shape::Text { .. }) {
        0.0
    } else {
        3.0
    }
}

fn outline_corners(s: &Shape, pad: f32) -> [Pos2; 4] {
    match frame_of(s) {
        Some((r, a)) => corners(r.expand(line_pad(s) + pad), a),
        None => corners(outer_bounds(s).expand(pad), 0.0),
    }
}

/// Turn a shape by `d` radians about `about`.
fn rotate_shape(s: &mut Shape, about: Pos2, d: f32) {
    if let Some((r, _)) = frame_of(s) {
        let c = r.center();
        shift(s, rotate_about(c, about, d) - c);
        if let Some(a) = angle_mut(s) {
            *a = norm_angle(*a + d);
        }
        return;
    }
    match s {
        Shape::Arrow { a, b, .. } | Shape::Line { a, b, .. } => {
            *a = rotate_about(*a, about, d);
            *b = rotate_about(*b, about, d);
        }
        Shape::Pen { points, .. } => points.iter_mut().for_each(|p| *p = rotate_about(*p, about, d)),
        Shape::Step { pos, .. } => *pos = rotate_about(*pos, about, d),
        _ => {}
    }
}

/// An angle between -half a turn and half a turn; a hair from a quarter turn counts as one.
fn norm_angle(a: f32) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    let mut a = (a + PI).rem_euclid(TAU) - PI;
    let q = (a / FRAC_PI_2).round() * FRAC_PI_2;
    if (a - q).abs() < 1e-4 {
        a = q;
    }
    if (a + PI).abs() < 1e-4 {
        a = PI;
    }
    if a.abs() < 1e-6 {
        0.0
    } else {
        a
    }
}

/// Give a turnable shape a new box (before turning), from `from` (its box in `orig`). Text grows
/// with the box's height and keeps its place in it.
fn set_frame(s: &mut Shape, orig: &Shape, from: Rect, to: Rect) {
    match (s, orig) {
        (Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } | Shape::Highlight { a, b, .. }, _) => {
            *a = to.min;
            *b = to.max;
        }
        (Shape::Text { pos, size, .. }, Shape::Text { pos: p0, size: s0, .. }) => {
            let k = if from.height() > 0.01 { to.height() / from.height() } else { 1.0 };
            *size = (*s0 * k).clamp(4.0, 400.0);
            *pos = to.center() - (from.center() - *p0) * k;
        }
        _ => {}
    }
}

fn screen_rect(r: Rect, to_screen: &dyn Fn(Pos2) -> Pos2) -> Rect {
    Rect::from_two_pos(to_screen(r.min), to_screen(r.max))
}

/// A dashed outline through four corners.
fn dashed_poly(p: &egui::Painter, pts: &[Pos2; 4], stroke: Stroke) {
    let ring = [pts[0], pts[1], pts[2], pts[3], pts[0]];
    p.extend(egui::Shape::dashed_line(&ring, stroke, 5.0, 3.0));
}

fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    (a + ab * t).distance(p)
}

/// Whether a point is on a shape: 2 on it, 1 inside an outline (a weaker pick), 0 not.
fn hit(s: &Shape, p: Pos2, tol: f32) -> u8 {
    // A turned shape: the point turned back with it, then tested as if it weren't turned.
    if let Some((r, a)) = frame_of(s).filter(|f| f.1 != 0.0) {
        let mut flat = s.clone();
        if let Some(x) = angle_mut(&mut flat) {
            *x = 0.0;
        }
        return hit(&flat, rotate_about(p, r.center(), -a), tol);
    }
    let on = |b: bool| if b { 2 } else { 0 };
    match s {
        Shape::Rect { a, b, width, fill, .. } => {
            let r = Rect::from_two_pos(*a, *b);
            let m = width / 2.0 + tol;
            if *fill {
                on(r.expand(tol).contains(p))
            } else if r.expand(m).contains(p) && !r.shrink(m).contains(p) {
                2
            } else if r.contains(p) {
                1
            } else {
                0
            }
        }
        Shape::Ellipse { a, b, width, fill, .. } => {
            let r = Rect::from_two_pos(*a, *b);
            let (rx, ry) = ((r.width() / 2.0).max(0.5), (r.height() / 2.0).max(0.5));
            let q = p - r.center();
            let d = ((q.x / rx).powi(2) + (q.y / ry).powi(2)).sqrt();
            let edge = (d - 1.0).abs() * rx.min(ry) <= width / 2.0 + tol;
            if *fill {
                on(d <= 1.0 || edge)
            } else if edge {
                2
            } else if d < 1.0 {
                1
            } else {
                0
            }
        }
        Shape::Line { a, b, width, .. } => on(seg_dist(p, *a, *b) <= width / 2.0 + tol),
        Shape::Arrow { a, b, width, .. } => on(seg_dist(p, *a, *b) <= width * 1.75 + tol),
        Shape::Pen { points, width, .. } => {
            let m = width / 2.0 + tol;
            on(match points.len() {
                0 => false,
                1 => points[0].distance(p) <= m,
                _ => points.windows(2).any(|w| seg_dist(p, w[0], w[1]) <= m),
            })
        }
        Shape::Highlight { a, b, .. } => on(Rect::from_two_pos(*a, *b).expand(tol).contains(p)),
        Shape::Text { .. } => on(bounds(s).expand(tol).contains(p)),
        Shape::Step { pos, size, .. } => on(pos.distance(p) <= size * 0.75 + tol),
    }
}

fn shift(s: &mut Shape, d: egui::Vec2) {
    match s {
        Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } | Shape::Arrow { a, b, .. } | Shape::Line { a, b, .. } | Shape::Highlight { a, b, .. } => {
            *a += d;
            *b += d;
        }
        Shape::Pen { points, .. } => points.iter_mut().for_each(|p| *p += d),
        Shape::Text { pos, .. } | Shape::Step { pos, .. } => *pos += d,
    }
}

/// Stretch a shape from one box to another (a selection being resized). Text and steps grow
/// with the box's height; line thickness stays.
fn remap(s: &mut Shape, from: Rect, to: Rect) {
    let kx = if from.width() > 0.01 { to.width() / from.width() } else { 1.0 };
    let ky = if from.height() > 0.01 { to.height() / from.height() } else { 1.0 };
    let m = |p: Pos2| Pos2::new(to.min.x + (p.x - from.min.x) * kx, to.min.y + (p.y - from.min.y) * ky);
    if let Some((r, a)) = frame_of(s).filter(|f| f.1 != 0.0) {
        // Turned: its middle follows the selection, its size grows along its own sides (across
        // for a quarter turn, evenly otherwise).
        let quarter = (a / std::f32::consts::FRAC_PI_2).round();
        let (lx, ly) = if (a - quarter * std::f32::consts::FRAC_PI_2).abs() < 1e-3 {
            if quarter as i32 % 2 == 0 { (kx, ky) } else { (ky, kx) }
        } else {
            let k = (kx * ky).abs().sqrt();
            (k, k)
        };
        let orig = s.clone();
        let to_r = Rect::from_center_size(m(r.center()), egui::vec2(r.width() * lx, r.height() * ly));
        set_frame(s, &orig, r, to_r);
        return;
    }
    match s {
        Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } | Shape::Arrow { a, b, .. } | Shape::Line { a, b, .. } | Shape::Highlight { a, b, .. } => {
            *a = m(*a);
            *b = m(*b);
        }
        Shape::Pen { points, .. } => points.iter_mut().for_each(|p| *p = m(*p)),
        Shape::Text { pos, size, .. } => {
            *pos = m(*pos);
            *size = (*size * ky).clamp(4.0, 400.0);
        }
        Shape::Step { pos, size, .. } => {
            // Its middle follows the box.
            let c = m(*pos);
            *size = (*size * ky).clamp(6.0, 300.0);
            *pos = c;
        }
    }
}

fn color_mut(s: &mut Shape) -> &mut Color32 {
    match s {
        Shape::Rect { color, .. }
        | Shape::Ellipse { color, .. }
        | Shape::Arrow { color, .. }
        | Shape::Line { color, .. }
        | Shape::Pen { color, .. }
        | Shape::Highlight { color, .. }
        | Shape::Text { color, .. }
        | Shape::Step { color, .. } => color,
    }
}

fn size_of(s: &Shape) -> Option<f32> {
    match s {
        Shape::Text { size, .. } | Shape::Step { size, .. } => Some(*size),
        _ => None,
    }
}

fn width_of(s: &Shape) -> Option<f32> {
    match s {
        Shape::Rect { width, .. } | Shape::Ellipse { width, .. } | Shape::Arrow { width, .. } | Shape::Line { width, .. } | Shape::Pen { width, .. } => Some(*width),
        _ => None,
    }
}

fn fill_of(s: &Shape) -> Option<bool> {
    match s {
        Shape::Rect { fill, .. } | Shape::Ellipse { fill, .. } => Some(*fill),
        _ => None,
    }
}

fn set_size(s: &mut Shape, v: f32) {
    if let Shape::Text { size, .. } | Shape::Step { size, .. } = s {
        *size = v;
    }
}

fn set_width(s: &mut Shape, v: f32) {
    if let Shape::Rect { width, .. } | Shape::Ellipse { width, .. } | Shape::Arrow { width, .. } | Shape::Line { width, .. } | Shape::Pen { width, .. } = s {
        *width = v;
    }
}

fn set_fill(s: &mut Shape, v: bool) {
    if let Shape::Rect { fill, .. } | Shape::Ellipse { fill, .. } = s {
        *fill = v;
    }
}

/// The smallest move that puts one of `moving` on one of `targets` that fits it, within `tol`:
/// (move, line). An edge meets an edge, either the same side (bottoms on one line) or the other
/// side (sitting right against the outside of a line); a middle meets only a middle. A value
/// without a kind (a point) meets anything.
fn nearest(moving: &[(f32, Option<u8>)], targets: &[(f32, u8)], tol: f32) -> Option<(f32, f32)> {
    let fits = |mk: u8, tk: u8| if mk == 1 || tk == 1 { mk == tk } else { true };
    let mut best: Option<(f32, f32)> = None;
    for &(m, mk) in moving {
        for &(t, tk) in targets {
            if mk.is_some_and(|k| !fits(k, tk)) {
                continue;
            }
            let d = t - m;
            if d.abs() <= tol && best.is_none_or(|(bd, _)| d.abs() < bd.abs()) {
                best = Some((d, t));
            }
        }
    }
    best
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
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (90 * a as u32 / 255) as u8)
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
    let poly = |r: Rect, a: f32| corners(r, a).iter().map(|q| to_screen(*q)).collect::<Vec<Pos2>>();
    match s {
        Shape::Rect { a, b, color, width, fill, angle } => {
            let r = Rect::from_two_pos(*a, *b);
            if *angle == 0.0 {
                let r = screen_rect(r, to_screen);
                if *fill {
                    p.rect_filled(r, CornerRadius::ZERO, *color);
                } else {
                    p.rect_stroke(r, CornerRadius::ZERO, Stroke::new(width * scale, *color), StrokeKind::Middle);
                }
            } else if *fill {
                p.add(egui::Shape::convex_polygon(poly(r, *angle), *color, Stroke::NONE));
            } else {
                p.add(egui::Shape::closed_line(poly(r, *angle), Stroke::new(width * scale, *color)));
            }
        }
        Shape::Ellipse { a, b, color, width, fill, angle } => {
            let r = Rect::from_two_pos(*a, *b);
            let pts: Vec<Pos2> = (0..72)
                .map(|i| {
                    let t = i as f32 / 72.0 * std::f32::consts::TAU;
                    to_screen(r.center() + rot(egui::vec2(t.cos() * r.width() / 2.0, t.sin() * r.height() / 2.0), *angle))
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
        Shape::Highlight { a, b, color, angle } => {
            p.add(egui::Shape::convex_polygon(poly(Rect::from_two_pos(*a, *b), *angle), highlight_color(*color), Stroke::NONE));
        }
        Shape::Text { pos, text, color, size, angle } => {
            if *angle == 0.0 {
                p.text(to_screen(*pos), Align2::LEFT_TOP, text, FontId::proportional(size * scale), *color);
            } else {
                // Turned about the middle of its letters, as it's saved.
                let c = text_rect(*pos, text, *size).center();
                let galley = p.layout_no_wrap(text.clone(), FontId::proportional(size * scale), *color);
                p.add(egui::epaint::TextShape::new(to_screen(rotate_about(*pos, c, *angle)), galley, *color).with_angle(*angle));
            }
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
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        p.set_color_rgba8(r, g, b, a);
        p.anti_alias = true;
        p
    };
    let stroke_of = |width: f32| TStroke { width: width.max(0.5), line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
    let rect_of = |a: Pos2, b: Pos2| tiny_skia::Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x).max(a.x.min(b.x) + 0.5), a.y.max(b.y).max(a.y.min(b.y) + 0.5));
    let id = Transform::identity();
    let mut texts: Vec<(Pos2, String, Color32, f32, bool, f32)> = Vec::new();
    // A turn about the middle of a box (degrees for tiny-skia).
    let turn = |a: Pos2, b: Pos2, angle: f32| if angle == 0.0 { id } else { let c = Rect::from_two_pos(a, b).center(); Transform::from_rotate_at(angle.to_degrees(), c.x, c.y) };
    for s in shapes {
        match s {
            Shape::Rect { a, b, color, width, fill, angle } => {
                if let Some(r) = rect_of(*a, *b) {
                    let path = PathBuilder::from_rect(r);
                    let tf = turn(*a, *b, *angle);
                    if *fill {
                        pm.fill_path(&path, &paint_of(*color), FillRule::Winding, tf, None);
                    } else {
                        let mut st = stroke_of(*width);
                        st.line_join = LineJoin::Miter;
                        pm.stroke_path(&path, &paint_of(*color), &st, tf, None);
                    }
                }
            }
            Shape::Ellipse { a, b, color, width, fill, angle } => {
                if let Some(r) = rect_of(*a, *b) {
                    let mut pb = PathBuilder::new();
                    pb.push_oval(r);
                    let tf = turn(*a, *b, *angle);
                    if let Some(path) = pb.finish() {
                        if *fill {
                            pm.fill_path(&path, &paint_of(*color), FillRule::Winding, tf, None);
                        } else {
                            pm.stroke_path(&path, &paint_of(*color), &stroke_of(*width), tf, None);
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
            Shape::Highlight { a, b, color, angle } => {
                if let Some(r) = rect_of(*a, *b) {
                    pm.fill_rect(r, &paint_of(highlight_color(*color)), turn(*a, *b, *angle), None);
                }
            }
            Shape::Step { pos, n, color, size } => {
                let r = size * 0.75;
                if let Some(circle) = PathBuilder::from_circle(pos.x, pos.y, r) {
                    pm.fill_path(&circle, &paint_of(*color), FillRule::Winding, id, None);
                }
                texts.push((*pos, n.to_string(), step_text_color(*color), size * 0.9, true, 0.0));
            }
            Shape::Text { pos, text, color, size, angle } => texts.push((*pos, text.clone(), *color, *size, false, *angle)),
        }
        // Text is drawn in order with the rest, so later shapes cover earlier text.
        if !texts.is_empty() {
            for (pos, text, color, size, centered, angle) in texts.drain(..) {
                draw_label(&mut pm, pos, &text, color, size, centered, angle);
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
                let [cr, cg, cb, _] = color.to_srgba_unmultiplied();
                let src = [cr as f32 * a, cg as f32 * a, cb as f32 * a, 255.0 * a];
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

    /// Tests that copy drawings take turns (the copied drawings are one for the whole program).
    static CLIP_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn draws_shapes_into_the_picture() {
        let base = RgbaImage::from_pixel(200, 120, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        let red = COLORS[0];
        e.add_for_test(Shape::Rect { a: Pos2::new(10.0, 10.0), b: Pos2::new(60.0, 50.0), color: red, width: 4.0, fill: false, angle: 0.0 });
        e.add_for_test(Shape::Arrow { a: Pos2::new(80.0, 100.0), b: Pos2::new(180.0, 20.0), color: red, width: 4.0 });
        e.add_for_test(Shape::Text { pos: Pos2::new(10.0, 70.0), text: "Hi".into(), color: Color32::BLACK, size: 30.0, angle: 0.0 });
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

    /// Select: picking, moving along the guidelines, a box around several, retyping, resizing,
    /// restacking, deleting, and undo of each.
    #[test]
    fn select_move_snap_and_edit() {
        let base = RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        let red = COLORS[0];
        e.add_for_test(Shape::Rect { a: Pos2::new(100.0, 100.0), b: Pos2::new(200.0, 160.0), color: red, width: 4.0, fill: false, angle: 0.0 });
        e.add_for_test(Shape::Text { pos: Pos2::new(250.0, 40.0), text: "Note".into(), color: red, size: 20.0, angle: 0.0 });
        e.add_for_test(Shape::Line { a: Pos2::new(20.0, 250.0), b: Pos2::new(80.0, 250.0), color: red, width: 3.0 });

        // A click on the box's edge picks it; inside it too when nothing else is there.
        assert_eq!(e.hit_at(Pos2::new(101.0, 130.0), 5.0), Some(0));
        assert_eq!(e.hit_at(Pos2::new(150.0, 130.0), 5.0), Some(0));
        assert_eq!(e.hit_at(Pos2::new(260.0, 48.0), 5.0), Some(1));
        assert_eq!(e.hit_at(Pos2::new(50.0, 252.0), 5.0), Some(2));
        assert_eq!(e.hit_at(Pos2::new(350.0, 200.0), 5.0), None);

        // Move the text so its middle is 3 px off the box's middle: it lines up.
        e.tool = Tool::Select;
        e.selected = vec![1];
        let tb = bounds(&e.shapes[1]);
        let start = tb.center();
        e.sel_drag = Some(SelDrag::Move { start, orig: e.shapes.clone() });
        let goal = Pos2::new(300.0, 130.0 + 3.0);
        e.drag_select(goal, 6.0, false, false);
        let moved = bounds(&e.shapes[1]);
        assert!((moved.center().y - 130.0).abs() < 0.01, "middle {:?}", moved.center());
        assert!(e.guide_lines.contains(&Guide::H(130.0)));
        e.end_select_drag(1.0);
        assert_eq!(e.undo.len(), 4, "the move is one undo step");
        // Alt: placed freely.
        e.guide_lines.clear();
        e.sel_drag = Some(SelDrag::Move { start: moved.center(), orig: e.shapes.clone() });
        e.drag_select(moved.center() + egui::vec2(0.0, 3.0), 6.0, true, false);
        assert!((bounds(&e.shapes[1]).center().y - 133.0).abs() < 0.01);
        assert!(e.guide_lines.is_empty());
        e.end_select_drag(1.0);

        // A box around the box and the line picks both, not the text.
        e.selected.clear();
        e.sel_drag = Some(SelDrag::Marquee { a: Pos2::new(10.0, 90.0), b: Pos2::new(210.0, 260.0) });
        e.end_select_drag(1.0);
        e.selected.sort();
        assert_eq!(e.selected, vec![0, 2]);

        // Colour for both at once, one undo step.
        let blue = COLORS[4];
        e.edit_selected(|s| *color_mut(s) = blue);
        e.edit_selected(|s| set_width(s, 9.0));
        assert!(matches!(e.shapes[0], Shape::Rect { color, width, .. } if color == blue && width == 9.0));
        assert!(matches!(e.shapes[2], Shape::Line { color, .. } if color == blue));
        assert!(matches!(e.shapes[1], Shape::Text { color, .. } if color == red));
        e.undo();
        assert!(matches!(e.shapes[0], Shape::Rect { color, width, .. } if color == red && width == 4.0));
        assert!(e.selected.is_empty(), "undo forgets the selection");

        // Retype the text.
        e.edit_text(1);
        assert_eq!(e.editing, Some(1));
        if let Some((_, t)) = e.typing.as_mut() {
            *t = "Changed".into();
        }
        e.commit_typing();
        assert!(matches!(&e.shapes[1], Shape::Text { text, .. } if text == "Changed"));
        assert_eq!(e.shapes.len(), 3, "retyped in place, not added");

        // Resize the box from its bottom-right corner to twice its size.
        e.selected = vec![0];
        let from = e.selection_bounds().unwrap();
        e.sel_drag = Some(SelDrag::Resize { sx: 1, sy: 1, start: from.max, from, angle: 0.0, orig: e.shapes.clone() });
        e.guides = false;
        e.drag_select(from.max + from.size(), 6.0, false, false);
        e.end_select_drag(1.0);
        assert_eq!(bounds(&e.shapes[0]), Rect::from_min_size(from.min, from.size() * 2.0));

        // To the back, then delete.
        e.restack_selected(false);
        assert!(matches!(e.shapes[0], Shape::Rect { .. }));
        e.selected = vec![2];
        e.restack_selected(true);
        assert_eq!(e.selected, vec![2]);
        e.selected = vec![0, 1];
        e.delete_selected();
        assert_eq!(e.shapes.len(), 1);
        e.undo();
        assert_eq!(e.shapes.len(), 3);
    }

    /// With real pointer events, off screen: a click with the Box tool on a drawn box picks it,
    /// a drag moves it (one undo step), and a drag on empty space boxes things in.
    #[test]
    fn select_with_the_pointer() {
        let ctx = egui::Context::default();
        let base = RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        e.tool = Tool::Rect;
        e.add_for_test(Shape::Rect { a: Pos2::new(50.0, 50.0), b: Pos2::new(150.0, 120.0), color: COLORS[0], width: 4.0, fill: true, angle: 0.0 });
        e.add_for_test(Shape::Step { pos: Pos2::new(300.0, 200.0), n: 1, color: COLORS[0], size: 28.0 });
        let frame = |e: &mut Editor, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 800.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                e.ui(ui, Color32::LIGHT_BLUE, Color32::GRAY);
            });
            out.textures_delta.clear();
        };
        frame(&mut e, vec![]);
        let (rect, scale) = e.view;
        let at = |p: Pos2| rect.min + p.to_vec2() * scale;
        let press = |p: Pos2, pressed: bool| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // Click on the box.
        let p = at(Pos2::new(100.0, 85.0));
        frame(&mut e, vec![egui::Event::PointerMoved(p)]);
        frame(&mut e, vec![press(p, true)]);
        frame(&mut e, vec![press(p, false)]);
        assert_eq!(e.tool, Tool::Select);
        assert_eq!(e.selected, vec![0]);
        // Drag it 40 picture pixels right.
        let undo_before = e.undo.len();
        frame(&mut e, vec![press(p, true)]);
        for k in 1..=8 {
            frame(&mut e, vec![egui::Event::PointerMoved(p + egui::vec2(5.0 * k as f32 * scale, 0.0))]);
        }
        let q = p + egui::vec2(40.0 * scale, 0.0);
        frame(&mut e, vec![press(q, false)]);
        frame(&mut e, vec![]);
        let b = bounds(&e.shapes[0]);
        assert!((b.min.x - 90.0).abs() < 1.5 && (b.min.y - 50.0).abs() < 1.5, "moved to {b:?}");
        assert_eq!(e.undo.len(), undo_before + 1);
        // A drag on empty space around the step picks it alone.
        let s = at(Pos2::new(250.0, 160.0));
        frame(&mut e, vec![egui::Event::PointerMoved(s)]);
        frame(&mut e, vec![press(s, true)]);
        for k in 1..=10 {
            frame(&mut e, vec![egui::Event::PointerMoved(s + egui::vec2(10.0, 9.0) * k as f32 * scale)]);
        }
        let end = s + egui::vec2(100.0, 90.0) * scale;
        frame(&mut e, vec![press(end, false)]);
        assert_eq!(e.selected, vec![1]);
    }

    /// Ctrl+S saves, a text still being typed included; with a question open the keys are its own.
    #[test]
    fn ctrl_s_saves_while_typing() {
        let ctx = egui::Context::default();
        let base = RgbaImage::from_pixel(200, 100, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        assert!(!e.unsaved());
        e.tool = Tool::Text;
        e.typing = Some((Pos2::new(10.0, 10.0), "Hello".into()));
        assert!(e.unsaved(), "typed text counts as unsaved");
        let key = |k: egui::Key, m: egui::Modifiers| egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: m };
        let run = |e: &mut Editor, events: Vec<egui::Event>| {
            let mut got = None;
            let events: Vec<egui::Event> = std::iter::once(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND)).chain(events).collect();
            let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 700.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| got = e.ui(ui, Color32::LIGHT_BLUE, Color32::GRAY));
            out.textures_delta.clear();
            got
        };
        e.keys_off = true;
        assert!(run(&mut e, vec![key(egui::Key::S, egui::Modifiers::COMMAND)]).is_none());
        e.keys_off = false;
        match run(&mut e, vec![key(egui::Key::S, egui::Modifiers::COMMAND)]) {
            Some(Outcome::Done(img)) => assert_eq!(img.dimensions(), (200, 100)),
            _ => panic!("Ctrl+S didn't save"),
        }
        assert!(matches!(&e.shapes[..], [Shape::Text { text, .. }] if text == "Hello"));
        assert!(matches!(run(&mut e, vec![key(egui::Key::W, egui::Modifiers::COMMAND)]), Some(Outcome::Close)));
        // The picture as opened stays at hand (leaving without the edits).
        assert_eq!(e.original_image().get_pixel(10, 10).0, [255, 255, 255, 255]);
    }

    /// Things line up with the outside of a line, not its middle; a box's middle still counts.
    #[test]
    fn guides_use_the_outside_of_lines() {
        let base = RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        e.add_for_test(Shape::Rect { a: Pos2::new(100.0, 100.0), b: Pos2::new(200.0, 160.0), color: COLORS[0], width: 10.0, fill: false, angle: 0.0 });
        e.add_for_test(Shape::Text { pos: Pos2::new(300.0, 250.0), text: "Hi".into(), color: COLORS[0], size: 20.0, angle: 0.0 });
        e.tool = Tool::Select;
        e.selected = vec![1];
        let tb = bounds(&e.shapes[1]);
        e.sel_drag = Some(SelDrag::Move { start: tb.min, orig: e.shapes.clone() });
        // The text's top 3 px under the box's drawn bottom (160 + 5): it sits right against the
        // outside of the line.
        e.drag_select(Pos2::new(300.0, 168.0), 6.0, false, false);
        assert!((bounds(&e.shapes[1]).min.y - 165.0).abs() < 0.01, "top {:?}", bounds(&e.shapes[1]));
        assert!(e.guide_lines.contains(&Guide::H(165.0)));
        // Its left 3 px right of the box's drawn right side (200 + 5): against it too.
        e.guide_lines.clear();
        e.drag_select(Pos2::new(208.0, 230.0), 6.0, false, false);
        assert!((bounds(&e.shapes[1]).min.x - 205.0).abs() < 0.01, "left {:?}", bounds(&e.shapes[1]));
        assert!(e.guide_lines.contains(&Guide::V(205.0)));
        e.guide_lines.clear();
        // Its bottom 2 px above the box's drawn bottom: bottoms meet on one line.
        e.drag_select(Pos2::new(300.0, 163.0 - tb.height()), 6.0, false, false);
        assert!((bounds(&e.shapes[1]).max.y - 165.0).abs() < 0.01, "bottom {:?}", bounds(&e.shapes[1]));
        assert!(e.guide_lines.contains(&Guide::H(165.0)));
        // Its left edge to the box's drawn left (100 - 5).
        e.guide_lines.clear();
        e.drag_select(Pos2::new(97.0, 230.0), 6.0, false, false);
        assert!((bounds(&e.shapes[1]).min.x - 95.0).abs() < 0.01);
        e.end_select_drag(1.0);
        // Resizing a box: its drawn bottom meets the other's drawn bottom.
        e.add_for_test(Shape::Rect { a: Pos2::new(250.0, 20.0), b: Pos2::new(300.0, 60.0), color: COLORS[0], width: 10.0, fill: false, angle: 0.0 });
        e.selected = vec![2];
        let from = e.selection_bounds().unwrap();
        e.sel_drag = Some(SelDrag::Resize { sx: 0, sy: 1, start: from.max, from, angle: 0.0, orig: e.shapes.clone() });
        // Bottom pulled to 158: drawn bottom 163, 2 px from the other box's drawn bottom (165).
        e.drag_select(Pos2::new(from.max.x, 158.0), 6.0, false, false);
        assert!(matches!(e.shapes[2], Shape::Rect { b, .. } if (b.y - 160.0).abs() < 0.01), "{:?}", e.shapes[2]);
    }

    /// Copy and paste, cut and duplicate of drawn things; pasting again lands further along.
    #[test]
    fn copy_paste_and_duplicate() {
        // The copied drawings are shared: tests that copy take turns.
        let _turn = CLIP_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let base = RgbaImage::from_pixel(300, 200, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base.clone(), None, None);
        e.add_for_test(Shape::Rect { a: Pos2::new(10.0, 10.0), b: Pos2::new(60.0, 40.0), color: COLORS[0], width: 4.0, fill: false, angle: 0.0 });
        e.add_for_test(Shape::Text { pos: Pos2::new(100.0, 100.0), text: "Note".into(), color: COLORS[1], size: 24.0, angle: 0.0 });
        assert!(!e.copy_selected(), "nothing selected: the picture is copied instead");
        e.selected = vec![0];
        assert!(e.copy_selected());
        e.paste(None);
        e.paste(None);
        assert_eq!(e.shapes.len(), 4);
        assert!(matches!(e.shapes[2], Shape::Rect { a, .. } if a == Pos2::new(26.0, 26.0)));
        assert!(matches!(e.shapes[3], Shape::Rect { a, .. } if a == Pos2::new(42.0, 42.0)));
        assert_eq!(e.selected, vec![3]);
        // Into another picture too.
        let mut other = Editor::new(base, None, None);
        other.paste(None);
        assert_eq!(other.shapes.len(), 1);
        // Duplicate the text; cut it.
        e.selected = vec![1];
        e.duplicate_selected();
        assert!(matches!(&e.shapes[4], Shape::Text { pos, text, .. } if *pos == Pos2::new(116.0, 116.0) && text == "Note"));
        e.selected = vec![4];
        assert!(e.copy_selected());
        e.delete_selected();
        assert_eq!(e.shapes.len(), 4);
        let pic = e.drawing_picture(&[e.shapes[0].clone()]).unwrap();
        assert_eq!(pic.dimensions(), (54, 34), "the box with its line, cut to size");
        assert_eq!(pic.get_pixel(27, 17)[3], 0, "see-through inside");
    }

    /// Text is saved with the font and size the screen shows, and its box is where its letters are.
    #[test]
    fn saved_text_matches_its_box() {
        if label_font().is_none() {
            return;
        }
        let base = RgbaImage::from_pixel(300, 120, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        let t = Shape::Text { pos: Pos2::new(20.0, 20.0), text: "Hello".into(), color: Color32::BLACK, size: 40.0, angle: 0.0 };
        // Its box is its letters with the same room on every side.
        assert_eq!(bounds(&t), text_ink(Pos2::new(20.0, 20.0), "Hello", 40.0).expand(TEXT_MARGIN * 40.0));
        let b = text_ink(Pos2::new(20.0, 20.0), "Hello", 40.0);
        e.add_for_test(t);
        let out = e.flatten();
        let mut ink = Rect::NOTHING;
        for (x, y, p) in out.enumerate_pixels() {
            if p[0] < 128 {
                ink = ink.union(Rect::from_min_max(Pos2::new(x as f32, y as f32), Pos2::new(x as f32 + 1.0, y as f32 + 1.0)));
            }
        }
        for (got, want) in [(ink.min.x, b.min.x), (ink.min.y, b.min.y), (ink.max.x, b.max.x), (ink.max.y, b.max.y)] {
            assert!((got - want).abs() <= 1.0, "drawn {ink:?}, box {b:?}");
        }
        // Arial at 40: capitals about 29 px tall, as egui draws them.
        assert!((b.height() - 29.0).abs() < 1.5, "{b:?}");
    }

    /// Turning with the grip: near a quarter turn it settles on it (Alt: freely); a turned box is
    /// picked, drawn and saved turned, and resizes along its own sides.
    #[test]
    fn turn_shapes() {
        use std::f32::consts::FRAC_PI_2;
        let base = RgbaImage::from_pixel(300, 300, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        e.add_for_test(Shape::Rect { a: Pos2::new(100.0, 130.0), b: Pos2::new(200.0, 170.0), color: Color32::BLACK, width: 4.0, fill: true, angle: 0.0 });
        e.tool = Tool::Select;
        e.selected = vec![0];
        assert!(e.handles(&|p: Pos2| p).iter().any(|h| h.0 == Handle::Rotate), "a turning grip");
        let c = Pos2::new(150.0, 150.0);
        // From straight above the middle to 3 degrees short of straight right: a quarter turn.
        let start = c + egui::vec2(0.0, -50.0);
        e.sel_drag = Some(SelDrag::Rotate { center: c, start: (start - c).angle(), base: 0.0, turned: 0.0, orig: e.shapes.clone() });
        let a = (87f32 - 90.0).to_radians();
        e.drag_select(c + egui::vec2(a.cos(), a.sin()) * 50.0, 5.0, false, false);
        assert!(matches!(e.shapes[0], Shape::Rect { angle, .. } if (angle - FRAC_PI_2).abs() < 1e-4), "{:?}", e.shapes[0]);
        let b = bounds(&e.shapes[0]);
        assert!((b.width() - 40.0).abs() < 0.01 && (b.height() - 100.0).abs() < 0.01, "a quarter turn swaps its sides: {b:?}");
        // Alt: not settled.
        e.drag_select(c + egui::vec2(a.cos(), a.sin()) * 50.0, 5.0, true, false);
        assert!(matches!(e.shapes[0], Shape::Rect { angle, .. } if (angle - 87f32.to_radians()).abs() < 1e-3));
        e.end_select_drag(1.0);
        assert_eq!(e.undo.len(), 2, "the turn is one undo step");
        // Turned 87 degrees: picked where it is now, not where it was.
        assert_eq!(e.hit_at(Pos2::new(150.0, 105.0), 1.0), Some(0));
        assert_eq!(e.hit_at(Pos2::new(110.0, 150.0), 1.0), None);
        // Saved turned (a quarter turn: dark at the top middle, light at the left middle).
        e.shapes[0] = Shape::Rect { a: Pos2::new(100.0, 130.0), b: Pos2::new(200.0, 170.0), color: Color32::BLACK, width: 4.0, fill: true, angle: FRAC_PI_2 };
        let out = e.flatten();
        assert!(out.get_pixel(150, 108)[0] < 50 && out.get_pixel(108, 150)[0] > 200);
        // Resized from its own bottom side (on screen the right, a quarter turn on).
        e.selected = vec![0];
        let (from, angle) = e.sel_frame().unwrap();
        e.sel_drag = Some(SelDrag::Resize { sx: 0, sy: 1, start: c, from, angle, orig: e.shapes.clone() });
        // Its own "down" now points left on screen: 10 px further left adds 10 to its height.
        e.drag_select(c + egui::vec2(-10.0, 0.0), 5.0, false, false);
        let b = bounds(&e.shapes[0]);
        assert!((b.width() - 50.0).abs() < 0.01 && (b.height() - 100.0).abs() < 0.01 && (b.max.x - 170.0).abs() < 0.01, "{b:?}");
    }

    /// Turned text is saved turned about the middle of its letters.
    #[test]
    fn turned_text_is_saved_turned() {
        if label_font().is_none() {
            return;
        }
        let base = RgbaImage::from_pixel(200, 200, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        let mut t = Shape::Text { pos: Pos2::new(40.0, 80.0), text: "WIDE TEXT".into(), color: Color32::BLACK, size: 24.0, angle: 0.0 };
        let c = bounds(&t).center();
        rotate_shape(&mut t, c, std::f32::consts::FRAC_PI_2);
        // The letters, turned: the box around them.
        let b = match &t {
            Shape::Text { pos, text, size, angle, .. } => hull(&corners(text_ink(*pos, text, *size), *angle)),
            _ => unreachable!(),
        };
        assert!(b.height() > b.width() * 3.0, "standing up: {b:?}");
        e.add_for_test(t);
        let out = e.flatten();
        let mut ink = Rect::NOTHING;
        for (x, y, p) in out.enumerate_pixels() {
            if p[0] < 128 {
                ink = ink.union(Rect::from_min_max(Pos2::new(x as f32, y as f32), Pos2::new(x as f32 + 1.0, y as f32 + 1.0)));
            }
        }
        for (got, want) in [(ink.min.x, b.min.x), (ink.min.y, b.min.y), (ink.max.x, b.max.x), (ink.max.y, b.max.y)] {
            assert!((got - want).abs() <= 1.5, "drawn {ink:?}, box {b:?}");
        }
    }

    /// With real input, off screen: right-clicking a drawing selects it and opens the menu; the
    /// clipboard keys (as Windows sends them) copy and paste it, also after a button took the
    /// focus; text copied elsewhere becomes a text in the picture; the rainbow circle opens its panel.
    #[test]
    fn menu_clipboard_keys_and_colour_panel() {
        // The copied drawings are shared: tests that copy take turns.
        let _turn = CLIP_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = egui::Context::default();
        let base = RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        e.add_for_test(Shape::Rect { a: Pos2::new(50.0, 50.0), b: Pos2::new(150.0, 120.0), color: COLORS[0], width: 4.0, fill: true, angle: 0.0 });
        let mut colour_button = Rect::NOTHING;
        let frame = |e: &mut Editor, events: Vec<egui::Event>, colour_button: &mut Rect| {
            let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 800.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                e.ui(ui, Color32::LIGHT_BLUE, Color32::GRAY);
            });
            out.textures_delta.clear();
            let _ = colour_button;
        };
        frame(&mut e, vec![], &mut colour_button);
        let (rect, scale) = e.view;
        let at = |p: Pos2| rect.min + p.to_vec2() * scale;
        let p = at(Pos2::new(100.0, 85.0));
        let press = |p: Pos2, pressed: bool, button| egui::Event::PointerButton { pos: p, button, pressed, modifiers: Default::default() };
        // Right-click on the box: selected, menu open.
        frame(&mut e, vec![egui::Event::PointerMoved(p)], &mut colour_button);
        frame(&mut e, vec![press(p, true, egui::PointerButton::Secondary)], &mut colour_button);
        frame(&mut e, vec![press(p, false, egui::PointerButton::Secondary)], &mut colour_button);
        frame(&mut e, vec![], &mut colour_button);
        assert_eq!(e.selected, vec![0]);
        assert_eq!(e.tool, Tool::Select);
        assert!(egui::Popup::is_any_open(&ctx), "the right-click menu");
        frame(&mut e, vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }], &mut colour_button);
        egui::Popup::close_all(&ctx);
        // (Esc may also have cleared the selection, as it does with no menu open.)
        e.selected = vec![0];
        // A button keeps the keyboard focus (as after clicking Duplicate): the keys still work.
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("some button")));
        frame(&mut e, vec![egui::Event::Copy], &mut colour_button);
        let copied = clip().len();
        assert_eq!(copied, 1, "Ctrl+C copied the box");
        frame(&mut e, vec![egui::Event::PasteImage(std::sync::Arc::new(egui::ColorImage::new([1, 1], vec![Color32::WHITE])))], &mut colour_button);
        assert_eq!(e.shapes.len(), 2, "Ctrl+V pasted it");
        // Text from another program.
        // (The toolbar grew with the selection: the picture moved down a little.)
        frame(&mut e, vec![], &mut colour_button);
        let (rect, scale) = e.view;
        frame(&mut e, vec![egui::Event::PointerMoved(rect.min + egui::vec2(300.0, 200.0) * scale)], &mut colour_button);
        frame(&mut e, vec![egui::Event::Paste("Hello\nthere".into())], &mut colour_button);
        assert!(matches!(&e.shapes[2], Shape::Text { text, .. } if text == "Hello there"), "{:?}", e.shapes.get(2));
        let tb = bounds(&e.shapes[2]);
        assert!(tb.center().distance(Pos2::new(300.0, 200.0)) < 2.0, "placed at the pointer: {tb:?}");
    }

    /// A pasted copy over its original: dragging where the original's line runs through the
    /// selected copy moves the copy.
    #[test]
    fn dragging_keeps_to_the_selected_copy() {
        // The copied drawings are shared: tests that copy take turns.
        let _turn = CLIP_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = egui::Context::default();
        let base = RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        e.add_for_test(Shape::Rect { a: Pos2::new(100.0, 100.0), b: Pos2::new(200.0, 180.0), color: COLORS[0], width: 4.0, fill: false, angle: 0.0 });
        e.selected = vec![0];
        assert!(e.copy_selected());
        e.paste(None);
        assert_eq!(e.selected, vec![1], "the copy is selected");
        // The original's right line at x 200 runs through the copy (116 to 216): the copy is picked.
        let spot = Pos2::new(200.0, 150.0);
        assert_eq!(e.hit_at(spot, 2.0), Some(0));
        assert_eq!(e.selected_at(spot, 2.0), Some(1));
        let frame = |e: &mut Editor, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 800.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                e.ui(ui, Color32::LIGHT_BLUE, Color32::GRAY);
            });
            out.textures_delta.clear();
        };
        e.guides = false;
        frame(&mut e, vec![]);
        frame(&mut e, vec![]);
        let (rect, scale) = e.view;
        let p = rect.min + spot.to_vec2() * scale;
        let press = |p: Pos2, pressed: bool| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut e, vec![egui::Event::PointerMoved(p)]);
        frame(&mut e, vec![press(p, true)]);
        for k in 1..=6 {
            frame(&mut e, vec![egui::Event::PointerMoved(p + egui::vec2(0.0, 5.0 * k as f32 * scale))]);
        }
        frame(&mut e, vec![press(p + egui::vec2(0.0, 30.0 * scale), false)]);
        assert!(matches!(e.shapes[0], Shape::Rect { a, .. } if a == Pos2::new(100.0, 100.0)), "the original stays");
        assert!(matches!(e.shapes[1], Shape::Rect { a, .. } if (a.y - 146.0).abs() < 1.5), "the copy moved: {:?}", e.shapes[1]);
    }

    /// The rainbow circle opens the colour panel with a plain click.
    #[test]
    fn rainbow_circle_opens_the_panel() {
        let ctx = egui::Context::default();
        let mut color = COLORS[0];
        let (mut recent, mut favs) = (Vec::new(), Vec::new());
        let mut place = Rect::NOTHING;
        let mut frame = |events: Vec<egui::Event>, place: &mut Rect| {
            let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 600.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let before = ui.cursor().min;
                crate::colorpick::button(ui, &mut color, &mut recent, &mut favs);
                *place = Rect::from_min_size(before, egui::vec2(22.0, 22.0));
            });
            out.textures_delta.clear();
        };
        frame(vec![], &mut place);
        let p = place.center();
        let press = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(p)], &mut place);
        frame(vec![press(true)], &mut place);
        frame(vec![press(false)], &mut place);
        frame(vec![], &mut place);
        assert!(egui::Popup::is_any_open(&ctx), "the colour panel opened");
    }

    /// Text grows with its box when resized; a line's ends move on their own.
    #[test]
    fn resize_text_and_line_ends() {
        let mut t = Shape::Text { pos: Pos2::new(10.0, 10.0), text: "Hi".into(), color: Color32::BLACK, size: 20.0, angle: 0.0 };
        let from = bounds(&t);
        let to = Rect::from_min_size(from.min, from.size() * 2.0);
        remap(&mut t, from, to);
        assert!(matches!(t, Shape::Text { size, .. } if (size - 40.0).abs() < 0.01));

        let base = RgbaImage::from_pixel(200, 200, image::Rgba([0, 0, 0, 255]));
        let mut e = Editor::new(base, None, None);
        e.add_for_test(Shape::Arrow { a: Pos2::new(10.0, 10.0), b: Pos2::new(50.0, 10.0), color: Color32::WHITE, width: 4.0 });
        e.tool = Tool::Select;
        e.selected = vec![0];
        assert_eq!(e.handles(&|p: Pos2| p).len(), 2);
        e.sel_drag = Some(SelDrag::End { end: true, orig: e.shapes.clone() });
        e.drag_select(Pos2::new(98.0, 60.0), 4.0, false, false);
        e.end_select_drag(1.0);
        // The end lands on the picture's middle (100), a guideline.
        assert!(matches!(e.shapes[0], Shape::Arrow { a, b, .. } if a == Pos2::new(10.0, 10.0) && b == Pos2::new(100.0, 60.0)));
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
