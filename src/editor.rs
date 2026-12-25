//! The image editor: draw on a capture (box, circle, arrow, line, pen, highlighter, text,
//! numbered steps), hide parts (blur, pixelate), crop, undo/redo, then save, copy, upload or pin.
//! Shapes stay editable vectors until the picture is saved; then they're drawn into it at full
//! resolution with the same font as on screen.

use crate::stepnumbers::Numbering;
use crate::style::*;
use crate::icons::{geo::*, *};
use crate::signs::{Piece, Sign};
use gpui::{div, prelude::*, px, AnyElement, App, Context, CursorStyle, FocusHandle, KeyDownEvent, Keystroke, Modifiers, MouseButton, PathBuilder, Window};
use crate::imgtools::{adjust, Adjust};
use image::RgbaImage;
use std::path::PathBuf;
use std::rc::Rc;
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
    /// Paint the area solid black: the pixels underneath are gone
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
            Tool::Pen => "\u{F8F0} Pen",
            Tool::Highlight => "▮ Highlight",
            Tool::Text => "T Text",
            Tool::Step => "① Step",
            Tool::Blur => "◌ Blur",
            Tool::Pixelate => "▦ Pixelate",
            Tool::Redact => "■ Redact",
            Tool::Crop => "⛶ Crop",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Tool::Select => "V",
            Tool::Rect => "R",
            Tool::Ellipse => "E",
            Tool::Arrow => "A",
            Tool::Line => "L",
            Tool::Pen => "P",
            Tool::Highlight => "H",
            Tool::Text => "T",
            Tool::Step => "I",
            Tool::Blur => "B",
            Tool::Pixelate => "X",
            Tool::Redact => "D",
            Tool::Crop => "C",
        }
    }

    /// Changes an area of the picture itself.
    fn area(self) -> bool {
        matches!(self, Tool::Blur | Tool::Pixelate | Tool::Redact | Tool::Crop)
    }

    /// Lines up as it's drawn (the pen draws freely).
    fn snaps(self) -> bool {
        matches!(self, Tool::Rect | Tool::Ellipse | Tool::Arrow | Tool::Line | Tool::Highlight)
    }
}

#[derive(Clone, Debug, PartialEq)]
/// What can be drawn. Boxes, circles, highlights and text can be turned: `angle` (radians,
/// clockwise) turns them about their middle; lines, arrows, the pen and steps turn by their points.
pub enum Shape {
    Rect { a: Pos2, b: Pos2, color: Color32, width: f32, fill: bool, angle: f32 },
    Ellipse { a: Pos2, b: Pos2, color: Color32, width: f32, fill: bool, angle: f32 },
    /// `bends`: the points it goes through on its way, in a smooth curve.
    Arrow { a: Pos2, b: Pos2, bends: Vec<Pos2>, color: Color32, width: f32 },
    Line { a: Pos2, b: Pos2, bends: Vec<Pos2>, color: Color32, width: f32 },
    Pen { points: Vec<Pos2>, color: Color32, width: f32 },
    Highlight { a: Pos2, b: Pos2, color: Color32, angle: f32 },
    Text { pos: Pos2, text: String, color: Color32, size: f32, angle: f32 },
    Step { pos: Pos2, n: u32, series: u32, color: Color32, size: f32 },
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
    /// The guides switch or the kept colours changed: they go into the settings.
    Remember,
    Close,
}

impl gpui::EventEmitter<Outcome> for Editor {}

/// Drawn things copied with Ctrl+C, for Ctrl+V here or in another picture.
static SHAPE_CLIP: std::sync::Mutex<Vec<Shape>> = std::sync::Mutex::new(Vec::new());

/// The copied drawings (still usable after a panic elsewhere held them).
fn clip() -> std::sync::MutexGuard<'static, Vec<Shape>> {
    SHAPE_CLIP.lock().unwrap_or_else(|e| e.into_inner())
}

type Snapshot =(Arc<RgbaImage>, Vec<Shape>, Numbering);

pub struct Editor {
    pub source: Option<PathBuf>,
    _used: Option<crate::tasks::InUse>,
    pub pending: Option<Pending>,
    base: Arc<RgbaImage>,
    shapes: Vec<Shape>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The picture on the graphics card, and which one that is.
    tex: Option<(Arc<RgbaImage>, Pic)>,
    tool: Tool,
    color: Color32,
    width: f32,
    fill: bool,
    text_size: f32,
    step: Numbering,
    drag_start: Option<Pos2>,
    live: Option<Shape>,
    typing: Option<(Pos2, String)>,
    /// How many texts were typed: each has its own text box, with its own caret.
    typed: usize,
    pub changed: bool,
    /// The photo editor's adjustments, while open: the picture before them and the settings.
    adjusting: Option<(Arc<RgbaImage>, Adjust)>,
    /// The sliders while one is dragged.
    sliding: Option<Adjust>,
    adjust_open: bool,
    /// The background is being removed.
    removing: bool,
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
    /// edges and middle. Hold Alt to place freely.
    pub guides: bool,
    guide_lines: Vec<Guide>,
    /// The line each way (across, down) that holds what's dragged, and which of its values is on it.
    held: [Option<(usize, f32)>; 2],
    /// Whether the start of what's drawn is on a line, each way.
    start_on: [bool; 2],
    /// Where the picture is in the window, and its scale.
    view: (Rect, f32),
    /// The area it's shown in.
    canvas: Rect,
    /// The picture as it was opened (for leaving without the edits).
    original: Arc<RgbaImage>,
    /// The colour picker's recent and favourite colours (kept in the settings).
    pub recent_colors: Vec<Color32>,
    pub favorite_colors: Vec<Color32>,
    /// How many times the copied drawing was pasted (each lands a little further along).
    paste_count: u32,
    /// Where the pointer is while it's over the canvas (in the window).
    pointer: Option<Pos2>,
    /// Where the left button went down, and whether it has moved enough since to be a drag.
    press: Option<(Pos2, bool)>,
    /// The editor's own focus, and that of the text typed on the picture.
    focus: Option<(FocusHandle, FocusHandle)>,
    /// Where the right-click menu was opened (picture pixels): Paste puts things there.
    menu_at: Option<Pos2>,
}

/// From where, which way and how far.
type Ray = (Pos2, Vec2, f32);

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
    /// A point of a single line or arrow: its start, its bends in order, its end.
    Point { i: usize, orig: Vec<Shape> },
    Marquee { a: Pos2, b: Pos2 },
}

/// A grip on the selection: a side or corner of its box, or an end or a bend of a line.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Handle {
    Side(i8, i8),
    Point(usize),
    /// The round grip above the selection that turns it.
    Rotate,
}

/// How far above the selection the turning grip sits (screen points).
const ROTATE_REACH: f32 = 26.0;

/// How near a guideline catches (screen points), and, as a share of that, how far something on it
/// has to be pulled to come off, and how much nearer another line has to be to take over.
const CATCH: f32 = 10.0;
const LET_GO: f32 = 1.6;
const TAKE_OVER: f32 = 0.3;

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
            _used: source.as_deref().map(crate::tasks::InUse::start),
            source,
            pending,
            original: base.clone(),
            base,
            shapes: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            tex: None,
            tool: Tool::Arrow,
            color: COLORS[0],
            width: 4.0,
            fill: false,
            text_size: 28.0,
            step: Numbering::new(),
            drag_start: None,
            live: None,
            typing: None,
            typed: 0,
            changed: false,
            adjusting: None,
            sliding: None,
            adjust_open: false,
            removing: false,
            bg_model: None,
            note: None,
            selected: Vec::new(),
            sel_drag: None,
            sel_snapped: false,
            editing: None,
            guides: true,
            guide_lines: Vec::new(),
            held: [None; 2],
            start_on: [false; 2],
            view: (Rect::NOTHING, 1.0),
            canvas: Rect::NOTHING,
            recent_colors: Vec::new(),
            favorite_colors: Vec::new(),
            paste_count: 0,
            pointer: None,
            press: None,
            focus: None,
            menu_at: None,
        }
    }

    /// Edits that aren't saved yet (a text still being typed counts).
    pub fn unsaved(&self) -> bool {
        self.changed || self.typing.as_ref().is_some_and(|t| !t.1.trim().is_empty())
    }

    /// Closing it now would lose something: edits, or a new capture that isn't finished.
    pub fn at_stake(&self) -> bool {
        self.unsaved() || self.pending.is_some()
    }

    /// Saved elsewhere (as a new picture): nothing left to ask about.
    pub fn mark_saved(&mut self) {
        self.changed = false;
    }

    /// Makes the picture to draw. It takes a while, so not on the window's own thread.
    pub fn drawn(&self) -> impl FnOnce() -> (Arc<RgbaImage>, Pic) + Send + 'static {
        let base = self.base.clone();
        move || {
            let pic = Pic::new(&base);
            (base, pic)
        }
    }

    pub fn set_drawn(&mut self, drawn: (Arc<RgbaImage>, Pic)) {
        self.tex = Some(drawn);
    }

    /// Its pictures go off the graphics card (it's being closed).
    pub fn free(&mut self, cx: &mut gpui::App) {
        if let Some((_, pic)) = self.tex.take() {
            pic.free(cx);
        }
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

    /// Is this the picture as it was opened, or was something in it covered, cut off or drawn on?
    pub fn is_original(&self, img: &RgbaImage) -> bool {
        *self.original == *img
    }

    /// Forget the selection and any half-done drag or retyping (the shapes changed under them).
    fn drop_selection(&mut self) {
        self.selected.clear();
        self.sel_drag = None;
        self.sel_snapped = false;
        if self.editing.is_some() {
            self.stop_typing();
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
        let mut removed = Vec::new();
        for i in idx.into_iter().rev() {
            if i < self.shapes.len() {
                if let Shape::Step { series, n, .. } = self.shapes.remove(i) {
                    removed.push((series, n));
                }
            }
        }
        let kept = self.shapes.iter_mut().filter_map(|s| match s {
            Shape::Step { series, n, .. } => Some((*series, n)),
            _ => None,
        });
        self.step.close_gaps(&removed, kept);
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
        let r = shapes.iter().map(outer_bounds).reduce(|a, b| a.union(b))?.intersect(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32)));
        if !r.is_finite() || r.width() < 1.0 || r.height() < 1.0 {
            return None;
        }
        let all = render(&RgbaImage::new(w, h), shapes);
        let (x0, y0) = (r.min.x.floor() as u32, r.min.y.floor() as u32);
        let (x1, y1) = ((r.max.x.ceil() as u32).min(w), (r.max.y.ceil() as u32).min(h));
        Some(image::imageops::crop_imm(&all, x0, y0, x1 - x0, y1 - y0).to_image())
    }

    /// Put copies of shapes in, moved by `d`, and select them.
    fn add_copies(&mut self, mut shapes: Vec<Shape>, d: Vec2) {
        if shapes.is_empty() {
            return;
        }
        self.commit_typing();
        self.sel_drag = None;
        self.snapshot();
        let here: Vec<_> = self.shapes.iter().filter_map(|s| match s {
            Shape::Step { series, n, .. } => Some((*series, *n)),
            _ => None,
        }).collect();
        let steps = shapes.iter_mut().filter_map(|s| match s {
            Shape::Step { series, n, .. } => Some((series, n)),
            _ => None,
        });
        self.step.number_copies(&here, steps);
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
                vec2(k, k)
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
        let c = at.or(self.pointer.map(|p| self.to_img(p))).unwrap_or(Pos2::new(w / 2.0, h / 2.0));
        let r = text_rect(Pos2::ZERO, &line, self.text_size);
        let s = Shape::Text { pos: c - r.center().to_vec2(), text: line, color: self.color, size: self.text_size, angle: 0.0 };
        self.add_copies(vec![s], Vec2::ZERO);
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
        self.add_copies(picked, vec2(16.0, 16.0));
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
        // A box being drawn isn't pulled flat onto the lines it starts on.
        if let (Some(a), Tool::Rect | Tool::Ellipse | Tool::Highlight) = (self.drag_start, self.tool) {
            xs.retain(|t| (t.0 - a.x).abs() > 0.5);
            ys.retain(|t| (t.0 - a.y).abs() > 0.5);
        }
        (xs, ys)
    }

    /// Line a box up (its edges or middle with the same of the others) within `tol`: how far to
    /// move it, and the lines to show.
    fn snap_rect(&mut self, r: Rect, skip: &[usize], tol: f32, alt: bool) -> Vec2 {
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
    fn snap_values(&mut self, mx: &[(f32, Option<u8>)], my: &[(f32, Option<u8>)], skip: &[usize], tol: f32, alt: bool) -> Vec2 {
        if !self.guides || alt {
            self.held = [None; 2];
            return Vec2::ZERO;
        }
        let (xs, ys) = self.snap_targets(skip);
        self.held = [nearest(mx, &xs, tol, self.held[0]), nearest(my, &ys, tol, self.held[1])];
        let mut d = Vec2::ZERO;
        if let Some((i, x)) = self.held[0] {
            d.x = x - mx[i].0;
            self.guide_lines.push(Guide::V(x));
        }
        if let Some((i, y)) = self.held[1] {
            d.y = y - my[i].0;
            self.guide_lines.push(Guide::H(y));
        }
        d
    }

    /// The same along one way only (`from + way * t`, the drawn edge `out` further on, `t` at
    /// least `least`): how far to go for the nearest line across it. `kinds` as for a value,
    /// across and down.
    fn snap_along(&mut self, (from, way, t): Ray, least: f32, out: Vec2, kinds: [Option<u8>; 2], skip: &[usize], tol: f32, alt: bool) -> f32 {
        let p = from + way * t + out;
        let (mx, my) = ([(p.x, kinds[0])], [(p.y, kinds[1])]);
        let (before, shown) = (self.held, self.guide_lines.len());
        let d = self.snap_values(if way.x != 0.0 { &mx } else { &[] }, if way.y != 0.0 { &my } else { &[] }, skip, tol, alt);
        self.guide_lines.truncate(shown);
        // Only one of the two can be met exactly: the nearer, or the one it was on. A line that's
        // almost along the way is met too far off.
        let mut best: Option<(f32, usize, f32)> = None;
        for (i, d, way_i) in [(0, d.x, way.x), (1, d.y, way.y)] {
            let far = d.abs() / way_i.abs() * way.length();
            let far_here = far - if before[i].is_some() { tol * TAKE_OVER } else { 0.0 };
            if self.held[i].is_some() && far <= tol * LET_GO * 1.5 && t + d / way_i >= least && best.is_none_or(|b| far_here < b.0) {
                best = Some((far_here, i, d / way_i));
            }
        }
        let on = best.map(|b| b.1);
        for i in 0..2 {
            match self.held[i] {
                Some((_, at)) if on == Some(i) => self.guide_lines.push(if i == 0 { Guide::V(at) } else { Guide::H(at) }),
                _ => self.held[i] = None,
            }
        }
        t + best.map_or(0.0, |b| b.2)
    }

    /// Where a point goes with Shift: straight from `from` in steps of 45 degrees, or (a box) as
    /// far across as down; at most to the picture's edge.
    fn straight(&mut self, from: Pos2, to: Pos2, square: bool, out: f32, skip: &[usize], tol: f32, alt: bool) -> Pos2 {
        let d = to - from;
        // (On the edge itself: to the side where there's room.)
        let sign = |v: f32, from: f32, size: u32| if v < 0.0 || (v <= out + 0.01 && from + out + 0.01 >= size as f32) { -1.0 } else { 1.0 };
        let (way, t) = if square {
            (vec2(sign(d.x, from.x, self.base.width()), sign(d.y, from.y, self.base.height())), d.x.abs().max(d.y.abs()))
        } else {
            use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_4};
            const H: f32 = FRAC_1_SQRT_2;
            let ways = [vec2(1.0, 0.0), vec2(H, H), vec2(0.0, 1.0), vec2(-H, H), vec2(-1.0, 0.0), vec2(-H, -H), vec2(0.0, -1.0), vec2(H, -H)];
            let way = ways[((d.angle() / FRAC_PI_4).round() as i32).rem_euclid(8) as usize];
            (way, d.dot(way))
        };
        let room = |from: f32, way: f32, size: u32| if way == 0.0 { f32::INFINITY } else { ((if way > 0.0 { size as f32 } else { 0.0 }) - from) / way };
        let t = t.min(room(from.x, way.x, self.base.width())).min(room(from.y, way.y, self.base.height())).max(0.0);
        let t = self.snap_along((from, way, t), 0.0, way * out, [None; 2], skip, tol, alt);
        from + way * t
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

    /// The one selected line or arrow: its place in the drawing order and its points.
    fn one_line(&self) -> Option<(usize, Vec<Pos2>)> {
        match self.selected[..] {
            [i] => Some((i, self.shapes.get(i).and_then(line_points)?)),
            _ => None,
        }
    }

    /// The bend of the one selected line or arrow at a place in the picture.
    fn bend_at(&self, p: Pos2) -> Option<usize> {
        match self.handle_at(self.to_screen(p)) {
            Some(Handle::Point(i)) if i > 0 && self.one_line().is_some_and(|(_, pts)| i + 1 < pts.len()) => Some(i - 1),
            _ => None,
        }
    }

    /// A new bend in the selected line or arrow, on it where it was right-clicked.
    fn add_bend(&mut self) {
        let (Some((i, pts)), Some(p)) = (self.one_line(), self.menu_at) else { return };
        let near = (0..pts.len() - 1).flat_map(|n| piece(&pts, n).windows(2).map(|w| (n, seg_near(p, w[0], w[1]))).collect::<Vec<_>>());
        let Some((n, at)) = near.min_by(|x, y| x.1.distance(p).total_cmp(&y.1.distance(p))) else { return };
        self.snapshot();
        if let Shape::Arrow { bends, .. } | Shape::Line { bends, .. } = &mut self.shapes[i] {
            bends.insert(n, at);
        }
        self.sel_snapped = false;
    }

    fn remove_bend(&mut self) {
        let (Some((i, _)), Some(k)) = (self.one_line(), self.menu_at.and_then(|p| self.bend_at(p))) else { return };
        self.snapshot();
        if let Shape::Arrow { bends, .. } | Shape::Line { bends, .. } = &mut self.shapes[i] {
            bends.remove(k);
        }
        self.sel_snapped = false;
    }

    /// The grips of the selection, on screen: the ends and bends of a single line or arrow, else the
    /// corners and sides of the selection's box (corners only for text and steps, which keep
    /// their shape), and the turning grip above it.
    fn handles(&self, to_screen: &dyn Fn(Pos2) -> Pos2) -> Vec<(Handle, Pos2)> {
        if self.tool != Tool::Select || self.selected.is_empty() || self.typing.is_some() {
            return Vec::new();
        }
        if let Some((_, pts)) = self.one_line() {
            return pts.into_iter().enumerate().map(|(i, p)| (Handle::Point(i), to_screen(p))).collect();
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
                // Text and steps (or Shift) keep their proportions at a corner.
                let only_text = sel.iter().all(|&i| matches!(orig.get(i), Some(Shape::Text { .. } | Shape::Step { .. })));
                let to = if (only_text || keep_shape) && sx != 0 && sy != 0 && from.height() > 0.5 {
                    // From the corner that stays, by its height.
                    let stays = pos2(if sx < 0 { max.x } else { min.x }, if sy < 0 { max.y } else { min.y });
                    let way = vec2(sx as f32 * from.width() / from.height(), sy as f32);
                    let least = 0.05 * from.height();
                    let t = (max.y - min.y).abs().max(least);
                    let out = vec2(if sx < 0 { -pad.0.x } else { pad.1.x }, if sy < 0 { -pad.0.y } else { pad.1.y });
                    let t = self.snap_along((stays, way, t), least, out, [mx[0].1, my[0].1], &sel, tol, alt);
                    Rect::from_two_pos(stays, stays + way * t)
                } else {
                    let snap = self.snap_values(&mx, &my, &sel, tol, alt);
                    if sx < 0 { min.x += snap.x } else if sx > 0 { max.x += snap.x }
                    if sy < 0 { min.y += snap.y } else if sy > 0 { max.y += snap.y }
                    Rect::from_two_pos(min, max)
                };
                for &i in &sel {
                    if let (Some(s), Some(o)) = (self.shapes.get_mut(i), orig.get(i)) {
                        *s = o.clone();
                        remap(s, from, to);
                    }
                }
                self.sel_drag = Some(SelDrag::Resize { sx, sy, start, from, angle, orig });
            }
            Some(SelDrag::Point { i, orig }) => {
                if let Some((s, pts)) = self.one_line() {
                    // Shift: straight from the point next to it.
                    let q = if keep_shape {
                        self.straight(pts.get(if i == 0 { 1 } else { i - 1 }).copied().unwrap_or(p), p, false, 0.0, &sel, tol, alt)
                    } else {
                        self.snap_point(p, &sel, tol, alt)
                    };
                    let mut n = 0;
                    each_point(&mut self.shapes[s], |x| {
                        if n == i {
                            *x = q;
                        }
                        n += 1;
                    });
                }
                self.sel_drag = Some(SelDrag::Point { i, orig });
            }
            Some(SelDrag::Marquee { a, .. }) => self.sel_drag = Some(SelDrag::Marquee { a, b: p }),
            None => {}
        }
    }

    /// A Select drag ended: a move or resize is one undo step; a box picks what's wholly inside it.
    fn end_select_drag(&mut self, min_size: f32) {
        match self.sel_drag.take() {
            Some(SelDrag::Move { orig, .. } | SelDrag::Resize { orig, .. } | SelDrag::Point { orig, .. } | SelDrag::Rotate { orig, .. }) => {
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
            self.go_to(s);
        }
    }

    fn redo(&mut self) {
        self.drop_selection();
        if let Some(s) = self.redo.pop() {
            self.undo.push((self.base.clone(), self.shapes.clone(), self.step));
            self.go_to(s);
        }
    }

    fn go_to(&mut self, (base, shapes, step): Snapshot) {
        self.new_base(base);
        (self.shapes, self.step) = (shapes, step);
    }

    /// Another picture under the shapes. The adjustments start again from this one: they would
    /// bring the old one back, with what was redacted in it.
    fn new_base(&mut self, base: Arc<RgbaImage>) {
        self.base = base;
        (self.adjusting, self.sliding) = (None, None);
    }

    /// The finished picture with every shape drawn in.
    pub fn flatten(&self) -> RgbaImage {
        render(&self.base, &self.shapes)
    }

    fn commit(&mut self, shape: Shape) {
        self.snapshot();
        self.shapes.push(shape);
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
                self.new_base(Arc::new(image::imageops::crop_imm(&flat, x0, y0, rw, rh).to_image()));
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
                self.new_base(Arc::new(img));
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
                self.new_base(Arc::new(img));
            }
            _ => {}
        }
    }

    /// Where a text was typed, what, and which one it was before.
    fn stop_typing(&mut self) -> (Option<(Pos2, String)>, Option<usize>) {
        self.typed += 1;
        (self.typing.take(), self.editing.take())
    }

    fn commit_typing(&mut self) {
        if self.typing.is_none() {
            return;
        }
        if let (Some((pos, text)), editing) = self.stop_typing() {
            // A retyped text keeps its turn. It turns about its middle, which is elsewhere when it gets
            // longer: its beginning stays where it was.
            let (pos, angle) = match editing.and_then(|i| self.shapes.get(i)) {
                Some(Shape::Text { pos: old, text: was, size, angle, .. }) if *angle != 0.0 => {
                    let by = text_rect(pos, &text, self.text_size).center() - text_rect(*old, was, *size).center();
                    (pos + rot(by, *angle) - by, *angle)
                }
                _ => (pos, 0.0),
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
            Tool::Arrow => Shape::Arrow { a, b, bends: Vec::new(), color, width },
            Tool::Line => Shape::Line { a, b, bends: Vec::new(), color, width },
            Tool::Pen => Shape::Pen { points: vec![a, b], color, width },
            Tool::Highlight => Shape::Highlight { a, b, color, angle: 0.0 },
            _ => return None,
        })
    }

    /// For previews (pictures of the app): a few drawn things, two of them selected.
    pub fn preview_drawing(&mut self) {
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let c = Pos2::new(w * 0.35, h * 0.45);
        self.shapes.push(Shape::Rect { a: c - vec2(w * 0.12, h * 0.08), b: c + vec2(w * 0.12, h * 0.08), color: COLORS[0], width: 6.0, fill: false, angle: 0.35 });
        self.shapes.push(Shape::Text { pos: c + vec2(w * 0.2, -h * 0.03), text: "Turned and lined up".into(), color: COLORS[2], size: (h * 0.05).max(20.0), angle: 0.0 });
        self.shapes.push(Shape::Arrow { a: c + vec2(-w * 0.25, h * 0.25), b: c + vec2(-w * 0.13, h * 0.1), bends: vec![], color: COLORS[4], width: 6.0 });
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

/// The editor's text font: the app's own, so the saved picture shows
/// the same letters as the screen.
fn label_font() -> Option<ab_glyph::FontRef<'static>> {
    static FONT: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    let bytes = FONT
        .get_or_init(crate::sys::fonts::text_file)
        .as_deref()?;
    ab_glyph::FontRef::try_from_slice(bytes).ok()
}

/// A line of text laid out as the screen lays it (the size is the font's em, as the original sized
/// fonts; the baseline at the ascent from the top).
struct TextLayout {
    glyphs: Vec<ab_glyph::Glyph>,
    /// What the font doesn't have, and where on the letters' foot it starts.
    signs: Vec<(Pos2, std::sync::Arc<Sign>)>,
    size: f32,
    width: f32,
    /// The row's height (ascent, descent and the line gap).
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
    let mut signs = Vec::new();
    for piece in crate::signs::split(font, text) {
        let text = match piece {
            Piece::Letters(text) => text,
            Piece::Sign(s) => {
                let at = pos2(x, sf.ascent());
                if s.ink.is_finite() {
                    ink = ink.union(s.ink_at(at, size));
                }
                x += s.width * size;
                signs.push((at, s));
                continue;
            }
        };
        let mut prev = None;
        for ch in text.chars().filter(|c| !crate::signs::unseen(*c)) {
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
    }
    let row = sf.ascent() - sf.descent() + sf.line_gap();
    if !ink.is_finite() || ink.width() <= 0.0 {
        ink = Rect::from_min_size(Pos2::ZERO, vec2(x.max(size * 0.3), row));
    }
    TextLayout { glyphs, signs, size, width: x, row, ink }
}

/// Where a text's letters are, from where it's placed (picture pixels).
fn text_ink(pos: Pos2, text: &str, size: f32) -> Rect {
    match label_font() {
        Some(font) => layout_text(&font, text, size).ink.translate(pos.to_vec2()),
        None => Rect::from_min_size(pos, vec2((text.chars().count() as f32 * size * 0.55).max(size * 0.3), size * 1.15)),
    }
}

/// A text's box: its letters with a little room around them, the same on every side (grows with
/// the text). It's what's outlined when the text is selected and what lines up with guidelines.
fn text_rect(pos: Pos2, text: &str, size: f32) -> Rect {
    text_ink(pos, text, size).expand(TEXT_MARGIN * size)
}

/// The room around a text's letters in its box, as a share of its size.
const TEXT_MARGIN: f32 = 0.15;

/// A piece of the letters' outlines; curves with their control points first.
enum Part {
    Move(Pos2),
    Line(Pos2),
    Quad(Pos2, Pos2),
    Cubic(Pos2, Pos2, Pos2),
    Close,
}

/// The outlines of laid-out text whose row starts at `origin`.
fn letters(font: &ab_glyph::FontRef, l: &TextLayout, origin: Pos2, mut put: impl FnMut(Part)) {
    use ab_glyph::{Font, OutlineCurve, ScaleFont};
    for g in &l.glyphs {
        let Some(outline) = font.outline(g.id) else { continue };
        let sf = font.as_scaled(g.scale);
        let (hs, vs) = (sf.h_scale_factor(), sf.v_scale_factor());
        // Font units grow upwards from the baseline.
        let at = |p: ab_glyph::Point| pos2(origin.x + g.position.x + p.x * hs, origin.y + g.position.y - p.y * vs);
        let mut last: Option<ab_glyph::Point> = None;
        for c in &outline.curves {
            let (start, end, part) = match *c {
                OutlineCurve::Line(p0, p1) => (p0, p1, Part::Line(at(p1))),
                OutlineCurve::Quad(p0, p1, p2) => (p0, p2, Part::Quad(at(p1), at(p2))),
                OutlineCurve::Cubic(p0, p1, p2, p3) => (p0, p3, Part::Cubic(at(p1), at(p2), at(p3))),
            };
            if last != Some(start) {
                if last.is_some() {
                    put(Part::Close);
                }
                put(Part::Move(at(start)));
            }
            put(part);
            last = Some(end);
        }
        if last.is_some() {
            put(Part::Close);
        }
    }
    use resvg::usvg::tiny_skia_path::{PathSegment::*, Point};
    for (start, sign) in &l.signs {
        let k = l.size / crate::signs::EM;
        let at = |p: Point| pos2(origin.x + start.x + p.x * k, origin.y + start.y + p.y * k);
        for s in sign.outline.iter().flatten() {
            put(match *s {
                MoveTo(p) => Part::Move(at(p)),
                LineTo(p) => Part::Line(at(p)),
                QuadTo(a, p) => Part::Quad(at(a), at(p)),
                CubicTo(a, b, p) => Part::Cubic(at(a), at(b), at(p)),
                Close => Part::Close,
            });
        }
    }
}

/// Signs with colours of their own stay upright in turned text, as the window can't turn them. How far this
/// one is moved, in text that is turned about `c`.
fn aside(ink: Rect, c: Pos2, angle: f32) -> Vec2 {
    rotate_about(ink.center(), c, angle) - ink.center()
}

/// Draw editor text into the picture exactly as the screen shows it: placed by its top-left (and
/// turned about the middle of its letters), or (a step's number) centred on `pos`. The letters
/// are filled as smooth outlines, so turned text is as sharp as straight text.
fn draw_label(pm: &mut tiny_skia::Pixmap, font: &ab_glyph::FontRef, pos: Pos2, text: &str, color: Color32, size: f32, centered: bool, angle: f32) {
    let l = layout_text(font, text, size);
    let origin = if centered { Pos2::new(pos.x - l.width / 2.0, pos.y - l.row / 2.0) } else { pos };
    let mut pb = tiny_skia::PathBuilder::new();
    letters(font, &l, origin, |part| match part {
        Part::Move(p) => pb.move_to(p.x, p.y),
        Part::Line(p) => pb.line_to(p.x, p.y),
        Part::Quad(a, p) => pb.quad_to(a.x, a.y, p.x, p.y),
        Part::Cubic(a, b, p) => pb.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y),
        Part::Close => pb.close(),
    });
    let c = l.ink.translate(origin.to_vec2()).center();
    for (at, sign) in l.signs.iter().filter(|(_, s)| s.outline.is_none()) {
        let ink = sign.ink_at(origin + at.to_vec2(), size);
        let at = ink.min + aside(ink, c, angle);
        let Some(picture) = sign.picture(size) else { continue };
        if let Some(p) = tiny_skia::PixmapRef::from_bytes(&picture, picture.width(), picture.height()) {
            pm.draw_pixmap(at.x.round() as i32, at.y.round() as i32, p, &Default::default(), tiny_skia::Transform::identity(), None);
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
        tiny_skia::Transform::from_rotate_at(angle.to_degrees(), c.x, c.y)
    };
    pm.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tf, None);
}



/// Turn a vector by `a` radians (clockwise on screen, where y grows downwards).
fn rot(v: Vec2, a: f32) -> Vec2 {
    let (s, c) = a.sin_cos();
    vec2(v.x * c - v.y * s, v.x * s + v.y * c)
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
        Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } | Shape::Highlight { a, b, .. } => Rect::from_two_pos(*a, *b),
        Shape::Arrow { a, b, bends, .. } | Shape::Line { a, b, bends, .. } => hull(&curve(*a, bends, *b)),
        Shape::Pen { points, .. } => hull(points),
        Shape::Text { pos, text, size, .. } => text_rect(*pos, text, *size),
        Shape::Step { pos, size, .. } => Rect::from_center_size(*pos, Vec2::splat(size * 1.5)),
    }
}

/// The exact box around a turned ellipse.
fn ellipse_hull(r: Rect, a: f32) -> Rect {
    let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
    let (s, c) = a.sin_cos();
    let ex = ((rx * c).powi(2) + (ry * s).powi(2)).sqrt();
    let ey = ((rx * s).powi(2) + (ry * c).powi(2)).sqrt();
    Rect::from_center_size(r.center(), vec2(ex * 2.0, ey * 2.0))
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
        Shape::Arrow { a, b, bends, width, .. } => {
            let (shaft, head) = arrow_parts(*a, bends, *b, *width);
            let shaft = if bends.is_empty() { &shaft[..1] } else { &shaft };
            hull(shaft).expand(width / 2.0).union(hull(&head))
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
        Shape::Step { pos, .. } => *pos = rotate_about(*pos, about, d),
        _ => each_point(s, |p| *p = rotate_about(*p, about, d)),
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

// ------------------------------------------------------------ keys and the pointer

impl Editor {
    fn to_screen(&self, p: Pos2) -> Pos2 {
        self.view.0.min + p.to_vec2() * self.view.1
    }

    fn to_img(&self, p: Pos2) -> Pos2 {
        let q = (p - self.view.0.min) / self.view.1;
        pos2(q.x.clamp(0.0, self.base.width() as f32), q.y.clamp(0.0, self.base.height() as f32))
    }

    /// How near counts for a pick: a few screen points, in picture pixels.
    fn tol(&self) -> f32 {
        7.0 / self.view.1
    }

    /// How near a guideline catches, in picture pixels.
    fn catch(&self) -> f32 {
        CATCH / self.view.1
    }

    /// Fit the picture into the canvas: at most one picture pixel per screen pixel (also on
    /// scaled-up screens), and on whole screen pixels, so a picture shown at its size is exactly sharp.
    fn place(&mut self, canvas: Rect, ppp: f32) {
        let (iw, ih) = (self.base.width() as f32, self.base.height() as f32);
        let scale = ((canvas.width() - 8.0) / iw).min((canvas.height() - 8.0) / ih).min(1.0 / ppp).max(0.02);
        let snap = |v: f32| (v * ppp).round() / ppp;
        let size = vec2(iw, ih) * scale;
        let corner = canvas.center() - size / 2.0;
        self.canvas = canvas;
        self.view = (Rect::from_min_size(pos2(snap(corner.x), snap(corner.y)), size), scale);
    }

    /// A key pressed; `typing`: a text box has the keys, and only saving and closing work.
    /// `pasted` is text copied in another program. Returns whether the key was the editor's, and
    /// what was chosen with it.
    fn key(&mut self, k: &Keystroke, typing: bool, pasted: Option<String>) -> (bool, Option<Outcome>) {
        let held = k.modifiers.shift;
        // Ctrl+Alt is AltGr: it types characters.
        let ctrl = k.modifiers.control && !k.modifiers.alt;
        let key = k.key.as_str();
        // Save, save as new and close work even while a text is typed (it's put in first).
        match key {
            "s" if ctrl && held => return (true, Some(Outcome::SaveCopy(self.finish()))),
            "s" if ctrl => return (true, Some(Outcome::Done(self.finish()))),
            "w" if ctrl => return (true, Some(Outcome::Close)),
            _ if typing => return (false, None),
            _ => {}
        }
        let step = if held { 10.0 } else { 1.0 };
        let nudge = match key {
            "left" => vec2(-step, 0.0),
            "right" => vec2(step, 0.0),
            "up" => vec2(0.0, -step),
            "down" => vec2(0.0, step),
            _ => Vec2::ZERO,
        };
        match key {
            "z" if ctrl && held => self.redo(),
            "z" if ctrl => self.undo(),
            "y" if ctrl => self.redo(),
            // With something selected, Copy copies it (to paste here again); else the whole picture.
            "c" if ctrl => {
                if !self.copy_selected() {
                    return (true, Some(Outcome::Copy(self.finish())));
                }
            }
            "x" if ctrl => {
                if self.copy_selected() {
                    self.delete_selected();
                }
            }
            // Text from another program becomes a text in the picture; else what was copied here.
            "v" if ctrl => match pasted.filter(|t| !t.trim().is_empty()) {
                Some(t) => self.paste_text(&t, None),
                None => self.paste(None),
            },
            "r" if ctrl => self.turn_selected(if held { -1.0 } else { 1.0 } * std::f32::consts::FRAC_PI_2),
            "d" if ctrl => self.duplicate_selected(),
            "a" if ctrl => self.select_all(),
            // The selection: Delete, Escape, Enter (retype a text), arrow keys (nudge).
            "delete" | "backspace" if !self.selected.is_empty() => self.delete_selected(),
            "escape" if !self.selected.is_empty() => {
                self.selected.clear();
                self.sel_snapped = false;
            }
            "enter" if self.one_text().is_some() => self.edit_text(self.selected[0]),
            // The caret stays at the end of a selected text; any other key types on it.
            "home" | "end" if self.ready_text().is_some() => {}
            "left" | "right" if ctrl && self.ready_text().is_some() => {}
            _ if ctrl => return (false, None),
            _ if nudge != Vec2::ZERO && !self.selected.is_empty() => self.edit_selected(|s| shift(s, nudge)),
            _ if self.ready_text().is_some() => return (false, None),
            _ => match Tool::ALL.into_iter().find(|t| !k.modifiers.alt && t.key().eq_ignore_ascii_case(key)) {
                Some(t) => self.set_tool(t),
                None => return (false, None),
            },
        }
        (true, None)
    }

    fn select_all(&mut self) {
        if !self.shapes.is_empty() {
            self.set_tool(Tool::Select);
            self.selected = (0..self.shapes.len()).collect();
            self.sel_snapped = false;
        }
    }

    /// The words of the one selected thing, when it's a text.
    fn one_text(&self) -> Option<&str> {
        match self.selected[..] {
            [i] => match self.shapes.get(i) {
                Some(Shape::Text { text, .. }) => Some(text),
                _ => None,
            },
            _ => None,
        }
    }

    /// The one selected text, when letters typed now go on at its end.
    fn ready_text(&self) -> Option<usize> {
        (self.tool == Tool::Select && self.typing.is_none() && self.one_text().is_some()).then(|| self.selected[0])
    }

    /// A key that isn't typed text goes to the editor. Returns whether it was for it.
    fn take_key(&mut self, k: &Keystroke, typing: bool, cx: &mut Context<Self>) -> bool {
        let closed = k.key == "escape" && close_popup(cx);
        let pasted = if !typing && k.key == "v" && k.modifiers.control { cx.read_from_clipboard().and_then(|c| c.text()) } else { None };
        let (used, out) = self.key(k, typing, pasted);
        if let Some(out) = out {
            cx.emit(out);
        }
        if used || closed {
            cx.stop_propagation();
            cx.notify();
        }
        used || closed
    }

    /// The pointer on the canvas: a press that moves is a drag, one that doesn't a click.
    fn touch(&mut self, t: Touch) {
        self.guide_lines.clear();
        self.pointer = Some(t.at);
        match (t.press, t.button) {
            (Press::Down, MouseButton::Left) => {
                self.held = [None; 2];
                self.press = Some((t.at, false));
                // A double-click on a text retypes it, whatever else is there or selected, and
                // also when the pointer slips before the button comes up.
                if t.clicks == 2 && self.tool == Tool::Select {
                    self.commit_typing();
                    // (In a narrow window the picture may have moved since the first press.)
                    if let Some(i) = self.text_at(self.to_img(t.at)).or(self.ready_text()) {
                        self.press = None;
                        self.edit_text(i);
                    }
                }
            }
            (Press::Drag, MouseButton::Left) => match self.press {
                Some((_, true)) => self.drag(t.at, t.mods),
                Some((from, false)) if from.distance(t.at) > 6.0 => {
                    self.press = Some((from, true));
                    self.begin_drag(from, t.mods);
                    self.drag(t.at, t.mods);
                }
                _ => {}
            },
            (Press::Up, MouseButton::Left) => {
                match self.press.take() {
                    Some((_, true)) => self.end_drag(t.at),
                    Some((_, false)) => self.click(t.at, t.mods),
                    None => {}
                }
                self.guide_lines.clear();
            }
            (Press::Down, MouseButton::Right) => self.right_click(t.at),
            _ => {}
        }
    }

    /// The selection's grip at a place in the window.
    fn handle_at(&self, p: Pos2) -> Option<Handle> {
        self.handles(&|q| self.to_screen(q)).into_iter().find(|(_, hp)| hp.distance(p) <= 8.0).map(|h| h.0)
    }

    /// What's picked at a place in the picture: what's selected comes first where things overlap
    /// (a pasted copy over its original).
    fn pick_at(&self, p: Pos2) -> Option<usize> {
        self.selected_at(p, self.tol()).or_else(|| self.hit_at(p, self.tol()))
    }

    /// The text at a place in the picture: the selected one, else the topmost.
    fn text_at(&self, p: Pos2) -> Option<usize> {
        let on = |i: &usize| self.shapes.get(*i).is_some_and(|s| matches!(s, Shape::Text { .. }) && hit(s, p, self.tol()) > 0);
        self.selected.iter().copied().find(on).or_else(|| (0..self.shapes.len()).rev().find(on))
    }

    /// A drag began at `p`: drawing, or dragging with Select.
    fn begin_drag(&mut self, p: Pos2, mods: Modifiers) {
        self.commit_typing();
        let a = self.to_img(p);
        if self.tool != Tool::Select {
            let a = if self.tool.snaps() { self.snap_point(a, &[], self.catch(), mods.alt) } else { a };
            // (The other end isn't held by what the start is on.)
            self.start_on = std::mem::take(&mut self.held).map(|h| h.is_some());
            self.guide_lines.clear();
            self.drag_start = Some(a);
            self.live = self.make(a, a);
            return;
        }
        let orig = self.shapes.clone();
        let (from, angle) = self.sel_frame().unwrap_or((Rect::NOTHING, 0.0));
        self.sel_drag = Some(match self.handle_at(p) {
            Some(Handle::Point(i)) => SelDrag::Point { i, orig },
            Some(Handle::Side(sx, sy)) => SelDrag::Resize { sx, sy, start: a, from, angle, orig },
            Some(Handle::Rotate) => {
                let center = from.center();
                let base = if self.selected.len() == 1 { angle } else { 0.0 };
                SelDrag::Rotate { center, start: (a - center).angle(), base, turned: base, orig }
            }
            None => {
                let on = self.pick_at(a);
                if !on.is_some_and(|i| self.selected.contains(&i)) {
                    if !mods.shift {
                        self.selected.clear();
                    }
                    self.selected.extend(on);
                    self.sel_snapped = false;
                }
                if on.is_some() { SelDrag::Move { start: a, orig } } else { SelDrag::Marquee { a, b: a } }
            }
        });
    }

    fn drag(&mut self, p: Pos2, mods: Modifiers) {
        let b = self.to_img(p);
        if self.tool == Tool::Select {
            return self.drag_select(b, self.catch(), mods.alt, mods.shift);
        }
        let Some(a) = self.drag_start else { return };
        if let Some(Shape::Pen { points, .. }) = &mut self.live {
            if points.last().is_none_or(|l| l.distance(b) > 1.0 / self.view.1) {
                points.push(b);
            }
        } else {
            let (a, b) = if self.tool.snaps() { self.line_up(a, b, mods) } else { (a, b) };
            self.live = self.make(a, b);
        }
    }

    /// Both ends of what's drawn from `a` to `b`, on the guidelines near them: a box with its
    /// outside, as it's drawn. Shift: a straight line, a square or a circle.
    fn line_up(&mut self, a: Pos2, b: Pos2, mods: Modifiers) -> (Pos2, Pos2) {
        let half = match self.tool {
            Tool::Rect | Tool::Ellipse if !self.fill => self.width / 2.0,
            _ => 0.0,
        };
        let back = |a: f32, b: f32, size: u32| if b < a || (b == a && a >= size as f32) { -half } else { half };
        let out = vec2(back(a.x, b.x, self.base.width()), back(a.y, b.y, self.base.height()));
        let a = a + vec2(if self.start_on[0] { out.x } else { 0.0 }, if self.start_on[1] { out.y } else { 0.0 });
        if mods.shift {
            let line = matches!(self.tool, Tool::Arrow | Tool::Line);
            return (a, self.straight(a, b, !line, half, &[], self.catch(), mods.alt));
        }
        (a, self.snap_point(b + out, &[], self.catch(), mods.alt) - out)
    }

    fn end_drag(&mut self, p: Pos2) {
        let live = self.live.take();
        if self.tool == Tool::Select {
            self.end_select_drag(3.0 / self.view.1);
        } else if let Some(a) = self.drag_start.take() {
            let b = self.to_img(p);
            if self.tool.area() {
                self.raster_op(self.tool, a, b);
            } else if let Some(shape) = live {
                if a.distance(b) > 3.0 || matches!(shape, Shape::Pen { .. }) {
                    self.commit(shape);
                }
            }
        }
    }

    fn click(&mut self, p: Pos2, mods: Modifiers) {
        let at = self.to_img(p);
        self.commit_typing();
        let hit = match self.tool {
            // A text inside the box of what's selected, but not on it: the text.
            Tool::Select => match self.pick_at(at) {
                Some(i) if hit(&self.shapes[i], at, self.tol()) < 2 => self.text_at(at).or(Some(i)),
                on => on,
            },
            _ => self.hit_at(at, self.tol()),
        };
        let is_text = |e: &Editor, i: usize| matches!(e.shapes.get(i), Some(Shape::Text { .. }));
        match self.tool {
            Tool::Select => match hit {
                Some(i) if mods.shift => {
                    if let Some(k) = self.selected.iter().position(|&x| x == i) {
                        self.selected.remove(k);
                    } else {
                        self.selected.push(i);
                    }
                    self.sel_snapped = false;
                }
                // A click on the one selected text: retype it.
                Some(i) if self.selected == [i] && is_text(self, i) => self.edit_text(i),
                Some(i) => {
                    self.selected = vec![i];
                    self.sel_snapped = false;
                }
                None => {
                    if !mods.shift {
                        self.selected.clear();
                    }
                    self.sel_snapped = false;
                }
            },
            Tool::Text => match hit {
                // A click on a text that's there: retype it.
                Some(i) if is_text(self, i) => self.edit_text(i),
                _ => {
                    let at = self.snap_point(at, &[], self.catch(), mods.alt);
                    self.typing = Some((at, String::new()));
                }
            },
            Tool::Step => {
                let at = self.snap_point(at, &[], self.catch(), mods.alt);
                let Numbering { series, next } = self.step;
                self.commit(Shape::Step { pos: at, n: next, series, color: self.color, size: self.text_size });
                self.step.next += 1;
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

    /// Right-click: what's under the pointer is selected, for the menu that opens.
    fn right_click(&mut self, p: Pos2) {
        self.commit_typing();
        let at = self.to_img(p);
        self.menu_at = Some(at);
        // A point of the selected line keeps it selected, whatever is drawn over it.
        if matches!(self.handle_at(p), Some(Handle::Point(_))) {
            return;
        }
        match self.hit_at(at, self.tol()) {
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

    /// Over the turning grip and while turning, a turning arrow stands in for the pointer.
    fn turning(&self) -> bool {
        match self.sel_drag {
            Some(SelDrag::Rotate { .. }) => true,
            None => self.pointer.is_some_and(|p| self.handle_at(p) == Some(Handle::Rotate)),
            _ => false,
        }
    }

    fn cursor(&self) -> Option<CursorStyle> {
        if self.turning() {
            return None;
        }
        Some(match self.tool {
            Tool::Text => CursorStyle::IBeam,
            Tool::Select => match (&self.sel_drag, self.pointer) {
                (Some(SelDrag::Move { .. }), _) => CursorStyle::ClosedHand,
                (Some(SelDrag::Marquee { .. }), _) | (_, None) => CursorStyle::Arrow,
                (_, Some(p)) => match self.handle_at(p) {
                    Some(Handle::Side(0, _)) => CursorStyle::ResizeUpDown,
                    Some(Handle::Side(_, 0)) => CursorStyle::ResizeLeftRight,
                    Some(Handle::Side(a, b)) if a == b => CursorStyle::ResizeUpLeftDownRight,
                    Some(Handle::Side(..)) => CursorStyle::ResizeUpRightDownLeft,
                    Some(Handle::Point(_)) => CursorStyle::Crosshair,
                    _ if self.pick_at(self.to_img(p)).is_some() => CursorStyle::OpenHand,
                    _ => CursorStyle::Arrow,
                },
            },
            _ => CursorStyle::Crosshair,
        })
    }
}

// ------------------------------------------------------------ the editor on screen

/// A thin line between groups of buttons.
fn split_line() -> gpui::Div {
    div().flex_none().w(px(1.0)).h(px(20.0)).bg(pal().sep)
}

impl Editor {
    /// For sliders and ticks: do this with the value.
    fn set<T: 'static>(cx: &Context<Self>, f: impl Fn(&mut Self, T) + 'static) -> impl Fn(T, &mut Window, &mut App) + 'static {
        let ed = cx.entity();
        move |v, _, cx| {
            ed.update(cx, |e, cx| {
                f(e, v);
                cx.notify();
            })
        }
    }

    /// For buttons: do this.
    fn act(cx: &Context<Self>, f: impl Fn(&mut Self) + 'static) -> impl Fn(&mut Window, &mut App) + 'static {
        let set = Self::set(cx, move |e, ()| f(e));
        move |w, cx| set((), w, cx)
    }

    /// For buttons: tell the app what was chosen.
    fn say(cx: &Context<Self>, f: impl Fn(&mut Self) -> Outcome + 'static) -> impl Fn(&mut Window, &mut App) + 'static {
        let ed = cx.entity();
        move |_, cx| {
            ed.update(cx, |e, cx| {
                let out = f(e);
                cx.emit(out);
                cx.notify();
            })
        }
    }

    /// The tools, and the guides switch.
    fn tools(&self, cx: &Context<Self>) -> gpui::Div {
        let tools = Tool::ALL.map(|t| {
            let key = t.key();
            let tip = if t == Tool::Select {
                format!("Pick what you drew: click it, or drag a box around several. Then move it, pull its corners, change its colour or size, or type on a text you picked. Shortcut: {key}")
            } else if t == Tool::Pen {
                format!("Draw freehand. Shortcut: {key}")
            } else {
                format!("Shortcut: {key}")
            };
            btn(t.label()).choice(self.tool == t).tip(tip).click(Self::act(cx, move |e| e.set_tool(t)))
        });
        let guides = btn("\u{E80A} Guides")
            .choice(self.guides)
            .tip("Guidelines: what you place or move lines up with the other things and with the picture's edges and middle. Hold Alt to place freely.")
            .click(Self::say(cx, |e| {
                e.guides = !e.guides;
                Outcome::Remember
            }));
        wrap().flex_none().gap_x(px(SPACE_XS)).children(tools).child(split_line()).child(guides)
    }

    fn set_color(&mut self, c: Color32) {
        self.color = c;
        self.edit_selected(|s| *color_mut(s) = c);
    }

    /// Colour and size: for what's selected, else for what's drawn next.
    fn options(&self, cx: &Context<Self>) -> gpui::Div {
        let picked: Vec<&Shape> = self.selected.iter().filter_map(|&i| self.shapes.get(i)).collect();
        let has_sel = !picked.is_empty();
        let colors = COLORS.iter().enumerate().map(|(i, &c)| {
            // Round, the one in use ringed.
            let (on, set) = (self.color == c, Self::act(cx, move |e| e.set_color(c)));
            div().flex_none().size(px(22.0)).child(pad(
                ("colour", i),
                move |b, r, over| {
                    b.dot(r.center(), 8.0, c);
                    if c == Color32::BLACK || c == Color32::WHITE {
                        b.ring(r.center(), 8.0, 1.0, Color32::from_gray(110));
                    }
                    if on {
                        b.ring(r.center(), 10.5, 2.0, pal().accent);
                    } else if over {
                        b.ring(r.center(), 10.0, 1.0, Color32::from_gray(160));
                    }
                },
                move |t, w, cx| {
                    if t.press == Press::Up && t.button == MouseButton::Left && t.rect.contains(t.at) {
                        set(w, cx);
                    }
                },
            ))
        });
        // The rainbow circle: every colour, opacity, typed colours, recent and favourites.
        let kept = crate::colorpick::Kept { recent: self.recent_colors.clone(), favorites: self.favorite_colors.clone() };
        let keep = cx.processor(|e, (recent, favorites), _, cx| {
            (e.recent_colors, e.favorite_colors) = (recent, favorites);
            cx.emit(Outcome::Remember);
            cx.notify();
        });
        let more = crate::colorpick::button("editor-colour", self.color, kept, Self::set(cx, Self::set_color), move |r, f, w, cx| keep((r, f), w, cx));
        let mut line = wrap().flex_none().children(colors).child(more).child(split_line());

        let slider = |name: &'static str, v: f32, lo: f64, hi: f64, set: fn(&mut Editor, f32)| {
            row().flex_none().child(name).child(num(name, v as f64, lo..=hi, Self::set(cx, move |e, v: f64| set(e, v as f32))).step(0.1).bare(100.0))
        };
        let tool_size = matches!(self.tool, Tool::Text | Tool::Step) || self.typing.is_some();
        let tool_width = matches!(self.tool, Tool::Rect | Tool::Ellipse | Tool::Arrow | Tool::Line | Tool::Pen);
        let tool_fill = matches!(self.tool, Tool::Rect | Tool::Ellipse);
        if let Some(v) = picked.iter().find_map(|s| size_of(s)).or((!has_sel && tool_size).then_some(self.text_size)) {
            line = line.child(slider("Size", v, 10.0, 120.0, |e, v| {
                e.text_size = v;
                e.edit_selected(|s| set_size(s, v));
            }));
        }
        if let Some(v) = picked.iter().find_map(|s| width_of(s)).or((!has_sel && tool_width).then_some(self.width)) {
            line = line.child(slider("Line", v, 1.0, 24.0, |e, v| {
                e.width = v;
                e.edit_selected(|s| set_width(s, v));
            }));
        }
        if let Some(v) = picked.iter().find_map(|s| fill_of(s)).or((!has_sel && tool_fill).then_some(self.fill)) {
            let set = Self::set(cx, |e, v| {
                e.fill = v;
                e.edit_selected(|s| set_fill(s, v));
            });
            line = line.child(check("filled", v, "Filled", set));
        }
        if self.tool == Tool::Step && !has_sel {
            line = line.child(weak(format!("next: {}", self.step.next))).child(btn("restart at 1").small().click(Self::act(cx, |e| e.step.restart())));
        }
        let adjust = Self::act(cx, |e| {
            e.adjust_open = !e.adjust_open;
            e.adjusting = None;
        });
        line.child(split_line())
            .child(btn("🎚 Adjust").choice(self.adjust_open).tip("Light, contrast, colour, warmth, sharpness, turning and the background").click(adjust))
            .child(btn("↶ Undo").enabled(!self.undo.is_empty()).tip("Ctrl+Z").click(Self::act(cx, Self::undo)))
            .child(btn("↷ Redo").enabled(!self.redo.is_empty()).tip("Ctrl+Y").click(Self::act(cx, Self::redo)))
    }

    /// The adjustments as the sliders show them.
    fn levels(&self) -> Adjust {
        self.sliding.or(self.adjusting.as_ref().map(|x| x.1)).unwrap_or_default()
    }

    /// A slider was let go: the picture changes.
    fn apply_levels(&mut self) {
        let Some(a) = self.sliding.take() else { return };
        if self.adjusting.as_ref().map(|x| x.1) == Some(a) {
            return;
        }
        if self.adjusting.is_none() {
            self.snapshot();
        }
        let (orig, set) = self.adjusting.get_or_insert_with(|| (self.base.clone(), a));
        *set = a;
        self.base = if a.is_none() { orig.clone() } else { Arc::new(adjust(orig, &a)) };
    }

    /// Turn or mirror the picture. Drawings are turned with it: drawn in first.
    fn turn_picture(&mut self, t: crate::photo_edit::Turn) {
        self.snapshot();
        let mut recipe = crate::photo_edit::Recipe::default();
        recipe.turn(t);
        self.new_base(Arc::new(recipe.apply(render(&self.base, &self.shapes))));
        self.shapes.clear();
        self.drop_selection();
    }

    fn remove_background(&mut self, model: PathBuf, gpu: bool, cx: &mut Context<Self>) {
        self.removing = true;
        let base = self.base.clone();
        let work = cx.background_executor().spawn({
            let base = base.clone();
            async move { crate::bgremove::remove(&base, &model, gpu) }
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |e, cx| {
                e.removing = false;
                match done {
                    // The picture itself was changed meanwhile: that change stays.
                    Ok(_) if !Arc::ptr_eq(&e.base, &base) => e.note = Some("The picture changed meanwhile: remove the background again.".into()),
                    Ok(img) => {
                        e.snapshot();
                        e.new_base(Arc::new(img));
                        e.note = None;
                    }
                    Err(m) => e.note = Some(m),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The photo editor: sliders shown under the tools; the picture changes when a slider is let go.
    fn adjust_panel(&self, cx: &Context<Self>) -> gpui::Div {
        use crate::photo_edit::Turn;
        type Level = fn(&mut Adjust) -> &mut f32;
        let levels: [(&'static str, f64, Level); 5] = [
            ("Light", -100.0, |a| &mut a.light),
            ("Contrast", -100.0, |a| &mut a.contrast),
            ("Colour", -100.0, |a| &mut a.colour),
            ("Warmth", -100.0, |a| &mut a.warmth),
            ("Sharpness", 0.0, |a| &mut a.sharpness),
        ];
        let sliders = levels.map(|(name, lo, level)| {
            let set = move |e: &mut Self, v: f64| {
                let mut a = e.levels();
                *level(&mut a) = v as f32;
                e.sliding = Some(a);
            };
            // Let go: applied; a double-click puts it back to nothing.
            let up = cx.listener(move |e, up: &gpui::MouseUpEvent, _, cx| {
                if up.click_count == 2 {
                    set(e, 0.0);
                }
                e.apply_levels();
                cx.notify();
            });
            let up_out = cx.listener(|e, _: &gpui::MouseUpEvent, _, cx| {
                e.apply_levels();
                cx.notify();
            });
            let keys = cx.listener(|e, _: &gpui::KeyUpEvent, _, cx| {
                e.apply_levels();
                cx.notify();
            });
            let slider = num(name, *level(&mut self.levels()) as f64, lo..=100.0, Self::set(cx, set)).bare(100.0);
            row().flex_none().child(name).child(slider.on_key_up(keys).on_mouse_up(MouseButton::Left, up).on_mouse_up_out(MouseButton::Left, up_out))
        });
        let turns = [("Turn left", Turn::Left), ("Turn right", Turn::Right), ("Mirror", Turn::Mirror), ("Upside down", Turn::Flip)].map(|(s, t)| btn(s).click(Self::act(cx, move |e| e.turn_picture(t))));
        let background = match self.bg_model.clone() {
            Some((model, gpu)) => {
                let go = cx.processor(move |e, (), _, cx| {
                    e.remove_background(model.clone(), gpu, cx);
                    cx.notify();
                });
                btn("Remove the background").enabled(!self.removing).click(move |w, cx| go((), w, cx)).into_any_element()
            }
            None => small("Background removal: choose a model in Tools › Remove the background.").into_any_element(),
        };
        let done = Self::act(cx, |e| {
            e.adjust_open = false;
            e.adjusting = None;
        });
        col()
            .flex_none()
            .child(wrap().children(sliders))
            .child(wrap().children(turns).child(split_line()).child(background).child(btn("Done").id("adjust-done").click(done)))
            .children(self.note.clone().map(|n| text(n).text_color(pal().red)))
    }

    /// What to do with the picture, and with what's selected. (Beside the colours those buttons
    /// took a second line, and the picture moved away from under the pointer.)
    fn actions(&self, cx: &Context<Self>) -> gpui::Div {
        let (done, tip) = if self.pending.is_some() {
            ("✔ Done", "Finish: save, copy and upload as your after-capture steps say (Ctrl+S)")
        } else {
            ("💾 Save", "Save over the picture (Ctrl+S)")
        };
        let sel = (!self.selected.is_empty()).then(|| {
            row()
                .flex_none()
                .child(split_line())
                .child(weak(format!("{} selected", self.selected.len())))
                .children((self.one_text().is_some() && self.typing.is_none()).then(|| {
                    btn("Edit text").tip("Or just start typing, double-click the text, or press Enter").click(Self::act(cx, |e| e.edit_text(e.selected[0])))
                }))
                .child(btn("Duplicate").tip("A copy beside it (Ctrl+D). Ctrl+C and Ctrl+V copy and paste too, also into another picture").click(Self::act(cx, Self::duplicate_selected)))
                .child(btn("To front").tip("In front of everything else drawn").click(Self::act(cx, |e| e.restack_selected(true))))
                .child(btn("To back").tip("Behind everything else drawn").click(Self::act(cx, |e| e.restack_selected(false))))
                .child(btn("Delete").tip("Delete key").click(Self::act(cx, Self::delete_selected)))
        });
        wrap()
            .flex_none()
            .child(btn(done).main().tip(tip).click(Self::say(cx, |e| Outcome::Done(e.finish()))))
            .children(self.source.is_some().then(|| btn("Save as new picture").tip("Ctrl+Shift+S").click(Self::say(cx, |e| Outcome::SaveCopy(e.finish())))))
            .child(btn("Copy").tip("Ctrl+C").click(Self::say(cx, |e| Outcome::Copy(e.finish()))))
            .child(btn("Upload").click(Self::say(cx, |e| Outcome::Upload(e.finish()))))
            .children(crate::sys::shows("Pin to screen").then(|| btn("Pin to screen").click(Self::say(cx, |e| Outcome::Pin(e.finish())))))
            .child(btn("Close").tip("Ctrl+W").click(Self::say(cx, |_| Outcome::Close)))
            .child(weak(format!("{} × {}", self.base.width(), self.base.height())))
            .children(sel)
    }

    /// The right-click menu: for what's selected (copy, cut, paste, duplicate, delete, text,
    /// turning, order), or, on an empty spot, paste, select all and copying the picture. Each item
    /// shows its keys.
    fn context_menu(&self, cx: &Context<Self>) -> AnyElement {
        use std::f32::consts::FRAC_PI_2;
        let p = pal();
        let line = |on: bool, label: &'static str, keys: &'static str, act: Act| {
            let r = row().id(label).relative().h(px(26.0)).px(px(SPACE_M)).gap(px(SPACE_WIDE)).rounded(px(ROUND_SMALL)).justify_between().whitespace_nowrap().child(label).child(small(keys));
            if !on {
                return r.text_color(p.text.gamma_multiply(0.4));
            }
            reach(r).cursor_pointer().hover(move |s| s.bg(p.button)).on_click(move |_, w, cx| {
                close_popup(cx);
                act(w, cx);
            })
        };
        let item = |on: bool, label: &'static str, keys: &'static str, f: fn(&mut Self)| line(on, label, keys, Rc::new(Self::act(cx, f)));
        let between = || div().flex_none().h(px(1.0)).my(px(SPACE_XS)).bg(p.button_hover);
        let paste = item(!clip().is_empty(), "Paste here", "Ctrl+V", |e| e.paste(e.menu_at));
        let all = item(!self.shapes.is_empty(), "Select all", "Ctrl+A", Self::select_all);
        let menu = col().gap(px(0.0)).min_w(px(190.0));
        if self.selected.is_empty() {
            let copy = line(true, "Copy the picture", "Ctrl+C", Rc::new(Self::say(cx, |e| Outcome::Copy(e.finish()))));
            return menu.child(paste).child(between()).child(all).child(copy).into_any_element();
        }
        let words = self.one_text().map(|t| {
            let t = t.to_string();
            let copy: Act = Rc::new(move |_, cx| { crate::icons::copy_words(&t, cx); });
            [item(true, "Edit text", "Enter", |e| e.edit_text(e.selected[0])), line(true, "Copy the words", "", copy)]
        });
        let on = self.menu_at.and_then(|p| self.handle_at(self.to_screen(p)));
        let bend = self.one_line().map(|_| match self.menu_at.and_then(|p| self.bend_at(p)) {
            Some(_) => item(true, "Remove bend", "", Self::remove_bend),
            // (On an end a bend would lie under it.)
            None if matches!(on, Some(Handle::Point(_))) => item(false, "Add bend", "", |_| ()),
            None => item(true, "Add bend", "", Self::add_bend),
        });
        let copy = item(true, "Copy", "Ctrl+C", |e| {
            e.copy_selected();
        });
        let cut = item(true, "Cut", "Ctrl+X", |e| {
            if e.copy_selected() {
                e.delete_selected();
            }
        });
        menu.child(copy)
            .child(cut)
            .child(paste)
            .child(item(true, "Duplicate", "Ctrl+D", Self::duplicate_selected))
            .child(item(true, "Delete", "Del", Self::delete_selected))
            .child(between())
            .children(words.into_iter().flatten())
            .children(bend)
            .child(item(true, "Turn right 90°", "Ctrl+R", |e| e.turn_selected(FRAC_PI_2)))
            .child(item(true, "Turn left 90°", "Ctrl+Shift+R", |e| e.turn_selected(-FRAC_PI_2)))
            .child(item(true, "Bring to front", "", |e| e.restack_selected(true)))
            .child(item(true, "Send to back", "", |e| e.restack_selected(false)))
            .child(between())
            .child(all)
            .into_any_element()
    }

    /// The text being typed, its letters exactly where they'll stay. It's there, but not shown,
    /// for a selected text too: the first letter typed then goes straight into it, also one made
    /// with an accent key or an input method.
    fn typing_box(&self, focus: &FocusHandle, window: &Window, cx: &Context<Self>) -> Option<impl IntoElement> {
        let ready = self.ready_text().and_then(|i| self.shapes.get(i));
        let (pos, t) = match (&self.typing, ready) {
            (Some((pos, t)), _) => (pos, t),
            (None, Some(Shape::Text { pos, text, .. })) => (pos, text),
            _ => return None,
        };
        let hidden = self.typing.is_none().then(|| gpui::ContentMask { bounds: gpui::Bounds::default() });
        let size = (self.text_size * self.view.1).max(12.0);
        let at = self.to_screen(*pos) + vec2(0.0, lift(window, t, size, (size * 1.3).round()));
        let wide = ((t.chars().count() as f32 + 4.0) * size * 0.6).max(160.0).min((self.canvas.right() - at.x).max(40.0));
        let change = Self::set(cx, |e, t| {
            if let Some(i) = e.ready_text() {
                e.edit_text(i);
            }
            if let Some(typing) = &mut e.typing {
                typing.1 = t;
            }
        });
        let text = field(format!("editor-text-{}", self.typed), t.clone(), change).bare().focus(focus).width(wide).font_size(size).color(self.color).hint("Type, then Enter");
        let text = div().w(px(wide)).occlude().bg(pal().field).child(text);
        // Put there by hand: laid out with the rest, it would go to the nearest whole point.
        let put = move |_, window: &mut Window, cx: &mut App| {
            let mut text = text.into_any_element();
            window.with_content_mask(hidden, |window| text.prepaint_as_root(at.into(), gpui::AvailableSpace::min_size(), window, cx));
            text
        };
        Some(gpui::canvas(put, move |_, mut text, window, cx| window.with_content_mask(hidden, |window| text.paint(window, cx))).absolute().inset_0())
    }

    fn paint(&mut self, b: &mut Brush, canvas: Rect, over: bool) {
        let before = self.view;
        // While the button is down the picture stays where it is, whatever happens around it.
        if self.press.is_none() {
            self.place(canvas, b.window.scale_factor());
        }
        if self.view != before {
            // The picture moved: the typed text and the cursor follow.
            b.window.request_animation_frame();
        }
        if !over {
            self.pointer = None;
        }
        b.fill(canvas, ROUND_SMALL, Color32::from_gray(18));
        b.clip(canvas, |b| self.paint_inside(b));
    }

    fn paint_inside(&self, b: &mut Brush) {
        let accent = pal().accent;
        let (img_rect, scale) = self.view;
        let to_screen = |p: Pos2| self.to_screen(p);
        if let Some((_, pic)) = &self.tex {
            b.pic(img_rect, pic, 0.0);
        }
        // Behind what's drawn, so the edges that meet on a line stay in sight.
        self.paint_guides(b);
        for (i, s) in self.shapes.iter().enumerate() {
            if self.editing != Some(i) {
                paint_shape(b, s, &to_screen, scale);
            }
        }
        if let Some(s) = &self.live {
            paint_shape(b, s, &to_screen, scale);
        }
        // Area tools show the area being chosen.
        if let (true, Some(a), Some(p)) = (self.tool.area(), self.drag_start, self.pointer) {
            let r = Rect::from_two_pos(to_screen(a), to_screen(self.to_img(p)));
            b.edge(r.expand(1.5), 0.0, 1.5, Color32::WHITE);
            b.edge(r.expand(2.5), 0.0, 1.0, Color32::BLACK);
        }

        // What's under the pointer, the selection with its grips, the box being dragged and the
        // guidelines. Outlines follow a turned shape.
        let outline = |s: &Shape| outline_corners(s, outline_room(s) / scale).map(to_screen);
        if self.tool == Tool::Select && self.sel_drag.is_none() {
            if let Some(i) = self.pointer.and_then(|p| self.hit_at(self.to_img(p), self.tol())).filter(|i| !self.selected.contains(i)) {
                b.path(&outline(&self.shapes[i]), true, 1.0, accent.gamma_multiply(0.7));
            }
        }
        for s in self.selected.iter().filter(|i| self.editing != Some(**i)).filter_map(|&i| self.shapes.get(i)) {
            b.dashed(&outline(s), true, 1.5, 5.0, 3.0, accent);
        }
        if !matches!(self.sel_drag, Some(SelDrag::Move { .. })) {
            let frame_angle = self.sel_frame().map(|f| f.1).unwrap_or(0.0);
            let grips = self.handles(&to_screen);
            for &(h, p) in &grips {
                match h {
                    Handle::Point(i) => {
                        // Bends are filled, the ends are open.
                        let bend = i > 0 && i + 1 < grips.len();
                        b.dot(p, 5.0, if bend { accent } else { Color32::WHITE });
                        b.ring(p, 5.0, 1.5, if bend { Color32::WHITE } else { accent });
                    }
                    Handle::Side(..) => {
                        let corners = corners(Rect::from_center_size(p, vec2(9.0, 9.0)), frame_angle);
                        b.poly(&corners, Color32::WHITE);
                        b.path(&corners, true, 1.5, accent);
                    }
                    Handle::Rotate => {
                        // A stem from the top's middle up to a round grip.
                        b.line(p + rot(vec2(0.0, ROTATE_REACH - 4.0), frame_angle), p, 1.5, accent);
                        b.dot(p, 6.5, Color32::WHITE);
                        b.ring(p, 6.5, 1.5, accent);
                        b.icon(p, "\u{E7AD}", 9.0, accent);
                    }
                }
            }
        }
        if let Some(p) = self.pointer {
            // While turning: how far, beside the grip.
            if let Some(SelDrag::Rotate { turned, .. }) = &self.sel_drag {
                let label = format!("{}°", (turned.to_degrees().round() as i32 + 360) % 360);
                let size = b.measure(&label, 13.0);
                let at = p + vec2(16.0, -16.0 - size.y);
                b.fill(Rect::from_min_size(at, size).expand(4.0), ROUND_SMALL, Color32::from_black_alpha(190));
                b.text(at, At::LeftTop, &label, 13.0, Color32::WHITE);
            }
            if self.turning() {
                b.dot(p, 11.0, Color32::from_black_alpha(150));
                b.icon(p, "\u{E7AD}", 16.0, Color32::WHITE);
            }
        }
        if let Some(SelDrag::Marquee { a, b: to }) = &self.sel_drag {
            b.rect(Rect::from_two_pos(to_screen(*a), to_screen(*to)), 0.0, accent.gamma_multiply(0.15), 1.0, accent);
        }
    }

    /// The guidelines, on whole screen pixels and with a light and a dark edge: clear on any picture.
    fn paint_guides(&self, b: &mut Brush) {
        let k = b.window.scale_factor();
        let (core, edge) = ((1.5 * k).round().max(1.0), (0.7 * k).round().max(1.0));
        let on_pixel = |v: f32| ((v * k).round() + if core % 2.0 == 1.0 { 0.5 } else { 0.0 }) / k;
        let end = self.view.0.max;
        for g in &self.guide_lines {
            let (from, to) = match *g {
                Guide::V(x) => {
                    let x = on_pixel(self.to_screen(pos2(x, 0.0)).x);
                    (pos2(x, self.view.0.min.y), pos2(x, end.y))
                }
                Guide::H(y) => {
                    let y = on_pixel(self.to_screen(pos2(0.0, y)).y);
                    (pos2(self.view.0.min.x, y), pos2(end.x, y))
                }
            };
            for (w, c) in [(core + 4.0 * edge, Color32::from_black_alpha(120)), (core + 2.0 * edge, Color32::WHITE), (core, Color32::from_rgb(0xF5, 0x00, 0x6A))] {
                b.line(from, to, w / k, c);
            }
        }
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The picture goes to the graphics card again only when it changed.
        if !self.tex.as_ref().is_some_and(|t| Arc::ptr_eq(&t.0, &self.base)) {
            self.free(cx);
            self.tex = Some((self.base.clone(), Pic::new(&self.base)));
        }
        // The keys are the editor's from the start, the typed text's while there is one, and
        // another text box's (the colour's) while that one is typed in.
        let first = self.focus.is_none();
        let (focus, text_focus) = self.focus.get_or_insert_with(|| (cx.focus_handle(), cx.focus_handle())).clone();
        if first || window.focused(cx).is_none_or(|f| f == text_focus || f.contains(&focus, window)) {
            window.focus(if self.typing.is_some() || self.ready_text().is_some() { &text_focus } else { &focus }, cx);
        }

        let ed = cx.entity();
        let paint = {
            let ed = ed.clone();
            move |b: &mut Brush, r: Rect, over: bool| {
                let Brush { window, cx } = b;
                ed.update(&mut **cx, |e, cx| e.paint(&mut Brush { window, cx }, r, over));
            }
        };
        let touch = cx.processor(|e, t: Touch, _, cx| {
            e.touch(t);
            crate::sys::window::own_cursor(e.cursor());
            // Only Select shows what the pointer is over.
            if t.press != Press::Over || e.tool == Tool::Select {
                cx.notify();
            }
        });
        let canvas = popup("editor-menu", pad("editor-canvas", paint, touch).cursor(self.cursor().unwrap_or_default()), move |_, cx| ed.update(cx, |e, cx| e.context_menu(cx))).right_click().full();

        let (text, text_keys) = (text_focus.clone(), text_focus.clone());
        div()
            .id("editor")
            .track_focus(&focus)
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(SPACE_S))
            .capture_key_down(cx.listener(move |e, k: &KeyDownEvent, window, cx| {
                if !text_keys.is_focused(window) {
                    return;
                }
                if e.typing.is_none() {
                    e.take_key(&k.keystroke, false, cx);
                    return;
                }
                match k.keystroke.key.as_str() {
                    "enter" => e.commit_typing(),
                    // A retyped text stays as it was.
                    "escape" => _ = e.stop_typing(),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_key_down(cx.listener(move |e, k: &KeyDownEvent, window, cx| {
                let typing = text.is_focused(window) || crate::icons::in_text(window);
                e.take_key(&k.keystroke, typing, cx);
            }))
            // Alt and Shift count at once, also while the pointer rests.
            .on_modifiers_changed(cx.listener(|e, m: &gpui::ModifiersChangedEvent, _, cx| {
                if let (Some((_, true)), Some(p)) = (e.press, e.pointer) {
                    e.guide_lines.clear();
                    e.drag(p, m.modifiers);
                    cx.notify();
                }
            }))
            .child(self.tools(cx))
            .child(self.options(cx))
            .children(self.adjust_open.then(|| self.adjust_panel(cx)))
            .child(self.actions(cx))
            .child(div().relative().flex().flex_1().min_h_0().w_full().overflow_hidden().child(canvas).children(self.typing_box(&text_focus, window, cx)))
    }
}

/// The nearest place to `p` on the way from `a` to `b`.
fn seg_near(p: Pos2, a: Pos2, b: Pos2) -> Pos2 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    a + ab * t
}

fn path_dist(p: Pos2, path: &[Pos2]) -> f32 {
    path.windows(2).map(|w| seg_near(p, w[0], w[1]).distance(p)).fold(f32::INFINITY, f32::min)
}

/// The points of a line or arrow: its start, its bends, its end.
fn line_points(s: &Shape) -> Option<Vec<Pos2>> {
    match s {
        Shape::Arrow { a, b, bends, .. } | Shape::Line { a, b, bends, .. } => Some([&[*a], &bends[..], &[*b]].concat()),
        _ => None,
    }
}

/// Every point of a line, an arrow (in order) or the pen.
fn each_point(s: &mut Shape, mut f: impl FnMut(&mut Pos2)) {
    match s {
        Shape::Arrow { a, b, bends, .. } | Shape::Line { a, b, bends, .. } => {
            f(a);
            bends.iter_mut().for_each(&mut f);
            f(b);
        }
        Shape::Pen { points, .. } => points.iter_mut().for_each(f),
        _ => {}
    }
}

/// The way from point `n` to the next in a smooth curve through all of them, as short straight
/// pieces. With only two points it's straight; with one between them it's one even arc.
fn piece(pts: &[Pos2], n: usize) -> Vec<Pos2> {
    let last = pts.len() - 2;
    if last == 0 {
        return pts.to_vec();
    }
    // The time each way takes grows with the root of its length: no loops where points are uneven.
    let time = |i: usize| pts[i].distance(pts[i + 1]).sqrt().max(0.01);
    let speed = |i: usize| (pts[i + 1] - pts[i]) / time(i);
    // The speed through a point between two ways, and at the ends as an even arc has it.
    let through = |i: usize| (speed(i) * time(i - 1) + speed(i - 1) * time(i)) / (time(i - 1) + time(i));
    let v0 = if n == 0 { speed(0) * 2.0 - through(1) } else { through(n) };
    let v1 = if n == last { speed(last) * 2.0 - through(last) } else { through(n + 1) };
    let (p0, p1, h) = (pts[n], pts[n + 1], time(n));
    let steps = (p0.distance(p1) / 4.0).clamp(16.0, 96.0) as usize;
    (0..=steps)
        .map(|k| {
            let t = k as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            p0 + (p1 - p0) * (3.0 * t2 - 2.0 * t3) + v0 * (h * (t3 - 2.0 * t2 + t)) + v1 * (h * (t3 - t2))
        })
        .collect()
}

/// A line's whole way from `a` to `b` through its bends.
fn curve(a: Pos2, bends: &[Pos2], b: Pos2) -> Vec<Pos2> {
    let pts = [&[a], bends, &[b]].concat();
    let mut way = vec![a];
    for n in 0..pts.len() - 1 {
        way.extend_from_slice(&piece(&pts, n)[1..]);
    }
    way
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
        Shape::Line { a, b, bends, width, .. } => on(path_dist(p, &curve(*a, bends, *b)) <= width / 2.0 + tol),
        Shape::Arrow { a, b, bends, width, .. } => on(path_dist(p, &curve(*a, bends, *b)) <= width * 1.75 + tol),
        Shape::Pen { points, width, .. } => {
            let m = width / 2.0 + tol;
            on(match points.len() {
                1 => points[0].distance(p) <= m,
                _ => path_dist(p, points) <= m,
            })
        }
        Shape::Highlight { a, b, .. } => on(Rect::from_two_pos(*a, *b).expand(tol).contains(p)),
        Shape::Text { .. } => on(bounds(s).expand(tol).contains(p)),
        Shape::Step { pos, size, .. } => on(pos.distance(p) <= size * 0.75 + tol),
    }
}

fn shift(s: &mut Shape, d: Vec2) {
    match s {
        Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } | Shape::Highlight { a, b, .. } => {
            *a += d;
            *b += d;
        }
        Shape::Arrow { .. } | Shape::Line { .. } | Shape::Pen { .. } => each_point(s, |p| *p += d),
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
        let to_r = Rect::from_center_size(m(r.center()), vec2(r.width() * lx, r.height() * ly));
        set_frame(s, &orig, r, to_r);
        return;
    }
    match s {
        Shape::Rect { a, b, .. } | Shape::Ellipse { a, b, .. } | Shape::Highlight { a, b, .. } => {
            *a = m(*a);
            *b = m(*b);
        }
        Shape::Arrow { .. } | Shape::Line { .. } | Shape::Pen { .. } => each_point(s, |p| *p = m(*p)),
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

/// Which of `moving` goes on which of `targets`: the nearest that fits, within `tol`. An edge
/// meets an edge, either the same side (bottoms on one line) or the other side (sitting right
/// against the outside of a line); a middle meets only a middle. A value without a kind (a point)
/// meets anything. The line it was on (`held`) keeps it until it's pulled well away, or clearly
/// nearer to another: it doesn't flicker at the edge or hop between lines that are close together.
fn nearest(moving: &[(f32, Option<u8>)], targets: &[(f32, u8)], tol: f32, held: Option<(usize, f32)>) -> Option<(usize, f32)> {
    let fits = |mk: Option<u8>, tk: u8| mk.is_none_or(|mk| if mk == 1 || tk == 1 { mk == tk } else { true });
    let mut best: Option<(f32, usize, f32)> = None;
    for (i, &(m, mk)) in moving.iter().enumerate() {
        for &(t, tk) in targets {
            let d = (t - m).abs();
            if fits(mk, tk) && d <= tol && best.is_none_or(|b| d < b.0) {
                best = Some((d, i, t));
            }
        }
    }
    if let Some((i, t)) = held {
        if let Some(&(m, mk)) = moving.get(i) {
            let d = (t - m).abs();
            // (Of two lines very close together, both can still be reached.)
            let nearer = |(b, bi, bt): (f32, usize, f32)| {
                let apart = ((bt - moving[bi].0) - (t - m)).abs();
                b + (tol * TAKE_OVER).min(apart / 2.0) + 0.001 < d
            };
            if d <= tol * LET_GO && targets.iter().any(|&(x, k)| x == t && fits(mk, k)) && !best.is_some_and(nearer) {
                return held;
            }
        }
    }
    best.map(|(_, i, t)| (i, t))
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

/// An arrow's line up to its head, and the head's corners. The head points along the last part.
fn arrow_parts(a: Pos2, bends: &[Pos2], b: Pos2, width: f32) -> (Vec<Pos2>, [Pos2; 3]) {
    let mut way = curve(a, bends, b);
    let all: f32 = way.windows(2).map(|w| w[0].distance(w[1])).sum();
    let len = (width * 3.5).max(12.0).min(all * 0.6);
    // Back along the way to where the head starts.
    let mut left = len;
    let mut base = b;
    while let Some(p) = way.pop() {
        let step = p.distance(base);
        if step >= left {
            base = base + (p - base).normalized() * left;
            way.push(p);
            break;
        }
        left -= step;
        base = p;
    }
    let dir = (b - base).normalized();
    let n = vec2(-dir.y, dir.x) * len * 0.55;
    way.push(base + dir * 1.0);
    (way, [b, base + n, base - n])
}

/// On screen, scaled.
fn paint_shape(br: &mut Brush, s: &Shape, to_screen: &dyn Fn(Pos2) -> Pos2, scale: f32) {
    let poly = |r: Rect, a: f32| corners(r, a).map(to_screen);
    let way = |br: &mut Brush, pts: &[Pos2], w: f32, c: Color32| br.round_path(&pts.iter().map(|p| to_screen(*p)).collect::<Vec<_>>(), false, w, c);
    match s {
        Shape::Rect { a, b, color, width, fill, angle } => {
            let r = Rect::from_two_pos(*a, *b);
            let w = width * scale;
            match (*angle == 0.0, *fill) {
                (true, true) => br.fill(screen_rect(r, to_screen), 0.0, *color),
                (true, false) => br.edge(screen_rect(r, to_screen).expand(w / 2.0), 0.0, w, *color),
                (false, true) => br.poly(&poly(r, *angle), *color),
                (false, false) => br.path(&poly(r, *angle), true, w, *color),
            }
        }
        Shape::Ellipse { a, b, color, width, fill, angle } => {
            let r = Rect::from_two_pos(*a, *b);
            let pts: Vec<Pos2> = (0..72)
                .map(|i| {
                    let t = Vec2::angled(i as f32 / 72.0 * std::f32::consts::TAU);
                    to_screen(r.center() + rot(vec2(t.x * r.width() / 2.0, t.y * r.height() / 2.0), *angle))
                })
                .collect();
            if *fill { br.poly(&pts, *color) } else { br.round_path(&pts, true, width * scale, *color) }
        }
        Shape::Arrow { a, b, bends, color, width } => {
            let (shaft, head) = arrow_parts(*a, bends, *b, *width);
            way(br, &shaft, width * scale, *color);
            br.poly(&head.map(to_screen), *color);
        }
        Shape::Line { a, b, bends, color, width } => way(br, &curve(*a, bends, *b), width * scale, *color),
        Shape::Pen { points, color, width } => way(br, points, width * scale, *color),
        Shape::Highlight { a, b, color, angle } => br.poly(&poly(Rect::from_two_pos(*a, *b), *angle), highlight_color(*color)),
        Shape::Text { pos, text, color, size, angle } if *angle == 0.0 => {
            let px = size * scale;
            let at = to_screen(*pos) + vec2(0.0, lift(br.window, text, px, px * 1.2));
            br.text(at, At::LeftTop, text, px, *color);
        }
        Shape::Text { pos, text, color, size, angle } => {
            // Turned about the middle of its letters, as it's saved: their outlines, filled.
            let Some(font) = label_font() else { return };
            let l = layout_text(&font, text, *size);
            let c = l.ink.translate(pos.to_vec2()).center();
            let at = |p: Pos2| to_screen(rotate_about(p, c, *angle)).into();
            let mut pb = PathBuilder::fill();
            letters(&font, &l, *pos, |part| match part {
                Part::Move(p) => pb.move_to(at(p)),
                Part::Line(p) => pb.line_to(at(p)),
                Part::Quad(a, p) => pb.curve_to(at(p), at(a)),
                Part::Cubic(a, b, p) => pb.cubic_bezier_to(at(p), at(a), at(b)),
                Part::Close => pb.close(),
            });
            if let Ok(path) = pb.build() {
                br.window.paint_path(path, *color);
            }
            for (start, sign) in l.signs.iter().filter(|(_, s)| s.outline.is_none()) {
                let row = pos.to_vec2() + vec2(start.x, 0.0);
                let px = size * scale;
                let at = to_screen(row.to_pos2() + aside(sign.ink_at(*start, *size).translate(pos.to_vec2()), c, *angle));
                br.text(at + vec2(0.0, lift(br.window, &sign.text, px, px * 1.2)), At::LeftTop, &sign.text, px, *color);
            }
        }
        Shape::Step { pos, n, color, size, .. } => {
            let c = to_screen(*pos);
            br.dot(c, size * 0.75 * scale, *color);
            br.text(c, At::Mid, &n.to_string(), size * 0.9 * scale, step_text_color(*color));
        }
    }
}

/// How far down a line of text this big goes, in a row `row` high, for its letters to stand where
/// the saved picture has them (the window puts them in the middle of the row).
fn lift(window: &Window, line: &str, size: f32, row: f32) -> f32 {
    use ab_glyph::Font;
    let Some(font) = label_font() else { return 0.0 };
    let saved = size * font.ascent_unscaled() / font.units_per_em().unwrap_or(1.0).max(1.0);
    let text = window.text_system();
    let own = gpui::font(text_font());
    let id = text.resolve_font(&own);
    let (mut up, mut down): (f32, f32) = (text.ascent(id, px(size)).into(), text.descent(id, px(size)).into());
    // (The other fonts of a line can make it higher.)
    if !crate::signs::plain(&font, line) {
        let run = gpui::TextRun { len: line.len(), font: own, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
        let line = text.shape_line(line.replace('\n', " ").into(), px(size), &[run], None);
        (up, down) = (line.ascent.into(), line.descent.into());
    }
    saved - (row - up - down.abs()) / 2.0 - up
}

fn step_text_color(c: Color32) -> Color32 {
    let lum = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
    if lum > 160.0 { Color32::BLACK } else { Color32::WHITE }
}

// ------------------------------------------------------------ full-size drawing

fn font_bytes() -> Option<&'static [u8]> {
    static FONT: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    FONT.get_or_init(crate::sys::fonts::drawing_file).as_deref()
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
    let path_of = |pts: &[Pos2]| {
        let mut pb = PathBuilder::new();
        let f = pts.first()?;
        pb.move_to(f.x, f.y);
        pts[1..].iter().for_each(|q| pb.line_to(q.x, q.y));
        if pts.len() == 1 {
            pb.line_to(f.x + 0.1, f.y);
        }
        pb.finish()
    };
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
            Shape::Arrow { a, b, bends, color, width } => {
                let (shaft, head) = arrow_parts(*a, bends, *b, *width);
                if let Some(path) = path_of(&shaft) {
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
            Shape::Line { a, b, bends, color, width } => {
                if let Some(path) = path_of(&curve(*a, bends, *b)) {
                    pm.stroke_path(&path, &paint_of(*color), &stroke_of(*width), id, None);
                }
            }
            Shape::Pen { points, color, width } => {
                if let Some(path) = path_of(points) {
                    pm.stroke_path(&path, &paint_of(*color), &stroke_of(*width), id, None);
                }
            }
            Shape::Highlight { a, b, color, angle } => {
                if let Some(r) = rect_of(*a, *b) {
                    pm.fill_rect(r, &paint_of(highlight_color(*color)), turn(*a, *b, *angle), None);
                }
            }
            Shape::Step { pos, n, color, size, .. } => {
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
                if let Some(font) = label_font() {
                    draw_label(&mut pm, &font, pos, &text, color, size, centered, angle);
                }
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
    if !crate::signs::plain(&font, text) {
        let em = size * font.units_per_em().unwrap_or(1.0) / font.height_unscaled();
        return draw_label(pm, &font, pos, text, color, em, centered, 0.0);
    }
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

    fn white(w: u32, h: u32) -> Editor {
        Editor::new(RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255])), None, None)
    }

    /// Something was covered and a copy of it saved or uploaded: nothing is unsaved then, but it isn't the
    /// picture as it was taken (whose window's title can hold what was covered).
    #[test]
    fn a_covered_picture_is_not_the_original() {
        let mut e = Editor::new(RgbaImage::from_fn(40, 40, |x, _| image::Rgba([(x * 6) as u8, 90, 200, 255])), None, None);
        let img = e.finish();
        assert!(e.is_original(&img));
        e.raster_op(Tool::Redact, Pos2::new(5.0, 5.0), Pos2::new(35.0, 35.0));
        e.mark_saved();
        let img = e.finish();
        assert!(!e.unsaved() && !e.is_original(&img));
    }

    /// The adjustments go on from the picture as it is: what was redacted, cut or undone stays so.
    #[test]
    fn adjustments_keep_what_was_done() {
        let slide = |e: &mut Editor, light: f32| {
            e.sliding = Some(Adjust { light, ..Default::default() });
            e.apply_levels();
        };
        let secret = RgbaImage::from_fn(40, 40, |x, _| image::Rgba([(x * 6) as u8, 90, 200, 255]));
        let mut e = Editor::new(secret, None, None);
        slide(&mut e, 30.0);
        e.raster_op(Tool::Redact, Pos2::new(5.0, 5.0), Pos2::new(35.0, 35.0));
        slide(&mut e, 10.0);
        let first = *e.base.get_pixel(6, 20);
        assert!((5..35).all(|x| *e.base.get_pixel(x, 20) == first), "redacted text is back");
        e.raster_op(Tool::Crop, Pos2::new(0.0, 0.0), Pos2::new(20.0, 20.0));
        slide(&mut e, 20.0);
        assert_eq!(e.base.dimensions(), (20, 20), "the cut part is back");
        while !e.undo.is_empty() {
            e.undo();
        }
        let plain = e.base.clone();
        slide(&mut e, 0.0);
        assert_eq!(e.base, plain);
    }

    /// The pointer at a place in the picture.
    fn point(e: &mut Editor, press: Press, button: MouseButton, at: Pos2) {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0));
        e.place(rect, 1.0);
        e.touch(Touch { press, at: e.to_screen(at), rect, button, clicks: 1, mods: Modifiers::default() });
    }

    /// Press at `a`, move to `b` in steps and let go (a click when they're the same).
    fn drag(e: &mut Editor, a: Pos2, b: Pos2) {
        point(e, Press::Down, MouseButton::Left, a);
        for k in 1..=8 {
            point(e, Press::Drag, MouseButton::Left, a.lerp(b, k as f32 / 8.0));
        }
        point(e, Press::Up, MouseButton::Left, b);
    }

    fn key(e: &mut Editor, k: &'static str) -> Option<Outcome> {
        let typing = e.typing.is_some();
        e.key(&Keystroke::parse(k).unwrap(), typing, None).1
    }

    #[test]
    fn draws_shapes_into_the_picture() {
        let base = RgbaImage::from_pixel(200, 120, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        let red = COLORS[0];
        e.add_for_test(Shape::Rect { a: Pos2::new(10.0, 10.0), b: Pos2::new(60.0, 50.0), color: red, width: 4.0, fill: false, angle: 0.0 });
        e.add_for_test(Shape::Arrow { a: Pos2::new(80.0, 100.0), b: Pos2::new(180.0, 20.0), bends: vec![], color: red, width: 4.0 });
        e.add_for_test(Shape::Text { pos: Pos2::new(10.0, 70.0), text: "Hi".into(), color: Color32::BLACK, size: 30.0, angle: 0.0 });
        e.add_for_test(Shape::Step { pos: Pos2::new(150.0, 90.0), n: 3, series: 0, color: red, size: 24.0 });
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
        e.add_for_test(Shape::Line { a: Pos2::new(20.0, 250.0), b: Pos2::new(80.0, 250.0), bends: vec![], color: red, width: 3.0 });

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
        e.drag_select(moved.center() + vec2(0.0, 3.0), 6.0, true, false);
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

    /// Deleting or cutting a step closes the gap, and one undo brings back the step and the numbers.
    #[test]
    fn deleted_steps_leave_no_gap() {
        let mut e = white(400, 300);
        for n in 1..=3 {
            e.add_for_test(Shape::Step { pos: Pos2::new(60.0 * n as f32, 90.0), n, series: 0, color: COLORS[0], size: 24.0 });
        }
        e.step.next = 4;
        let numbers = |e: &Editor| (e.shapes.iter().filter_map(|s| if let Shape::Step { n, .. } = s { Some(*n) } else { None }).collect::<Vec<_>>(), e.step.next);
        e.selected = vec![1];
        e.delete_selected();
        assert_eq!(numbers(&e), (vec![1, 2], 3));
        e.undo();
        assert_eq!(numbers(&e), (vec![1, 2, 3], 4));
        e.redo();
        assert_eq!(numbers(&e), (vec![1, 2], 3));
        // Cut and pasted, a step is the last one.
        e.selected = vec![0];
        let cut = e.picked_shapes();
        e.delete_selected();
        e.add_copies(cut, vec2(16.0, 16.0));
        assert_eq!(numbers(&e), (vec![1, 2], 3));
        e.duplicate_selected();
        assert_eq!(numbers(&e), (vec![1, 2, 3], 4));
        e.undo();
        assert_eq!(numbers(&e), (vec![1, 2], 3));
    }

    /// A click with the Box tool on a drawn box picks it, a drag moves it (one undo step), and a
    /// drag on empty space boxes things in.
    #[test]
    fn select_with_the_pointer() {
        let mut e = white(400, 300);
        e.tool = Tool::Rect;
        e.add_for_test(Shape::Rect { a: Pos2::new(50.0, 50.0), b: Pos2::new(150.0, 120.0), color: COLORS[0], width: 4.0, fill: true, angle: 0.0 });
        e.add_for_test(Shape::Step { pos: Pos2::new(300.0, 200.0), n: 1, series: 0, color: COLORS[0], size: 28.0 });
        // Click on the box.
        let p = Pos2::new(100.0, 85.0);
        drag(&mut e, p, p);
        assert_eq!(e.tool, Tool::Select);
        assert_eq!(e.selected, vec![0]);
        // Drag it 40 picture pixels right.
        let undo_before = e.undo.len();
        drag(&mut e, p, p + vec2(40.0, 0.0));
        let b = bounds(&e.shapes[0]);
        assert!((b.min.x - 90.0).abs() < 1.5 && (b.min.y - 50.0).abs() < 1.5, "moved to {b:?}");
        assert_eq!(e.undo.len(), undo_before + 1);
        // A drag on empty space around the step picks it alone.
        drag(&mut e, Pos2::new(250.0, 160.0), Pos2::new(350.0, 250.0));
        assert_eq!(e.selected, vec![1]);
    }

    /// Ctrl+S saves, a text still being typed included; other keys are the typed text's.
    #[test]
    fn ctrl_s_saves_while_typing() {
        let mut e = white(200, 100);
        assert!(!e.unsaved());
        e.tool = Tool::Text;
        e.typing = Some((Pos2::new(10.0, 10.0), "Hello".into()));
        assert!(e.unsaved(), "typed text counts as unsaved");
        assert!(key(&mut e, "r").is_none() && e.tool == Tool::Text);
        match key(&mut e, "ctrl-s") {
            Some(Outcome::Done(img)) => assert_eq!(img.dimensions(), (200, 100)),
            _ => panic!("Ctrl+S didn't save"),
        }
        assert!(matches!(&e.shapes[..], [Shape::Text { text, .. }] if text == "Hello"));
        assert!(matches!(key(&mut e, "ctrl-shift-s"), Some(Outcome::SaveCopy(_))));
        assert!(matches!(key(&mut e, "ctrl-w"), Some(Outcome::Close)));
        assert!(key(&mut e, "r").is_none() && e.tool == Tool::Rect);
        // The picture as opened stays at hand (leaving without the edits).
        assert_eq!(e.original_image().get_pixel(10, 10).0, [255, 255, 255, 255]);
    }

    /// Right-clicking a drawing selects it for the menu; the clipboard keys copy and paste it;
    /// text copied elsewhere becomes a text in the picture, where the pointer is; a colour chosen
    /// in the panel goes to what's selected.
    #[test]
    fn menu_clipboard_keys_and_colour_panel() {
        // The copied drawings are shared: tests that copy take turns.
        let _turn = CLIP_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let mut e = white(400, 300);
        e.add_for_test(Shape::Rect { a: Pos2::new(50.0, 50.0), b: Pos2::new(150.0, 120.0), color: COLORS[0], width: 4.0, fill: true, angle: 0.0 });
        let p = Pos2::new(100.0, 85.0);
        point(&mut e, Press::Down, MouseButton::Right, p);
        point(&mut e, Press::Up, MouseButton::Right, p);
        assert_eq!(e.selected, vec![0]);
        assert_eq!(e.tool, Tool::Select);
        assert!(e.menu_at.is_some_and(|m| m.distance(p) < 0.1), "Paste here goes there");
        assert!(key(&mut e, "ctrl-c").is_none(), "the box is copied, not the picture");
        assert_eq!(clip().len(), 1, "Ctrl+C copied the box");
        key(&mut e, "ctrl-v");
        assert_eq!(e.shapes.len(), 2, "Ctrl+V pasted it");
        // Text from another program.
        point(&mut e, Press::Over, MouseButton::Left, Pos2::new(300.0, 200.0));
        e.key(&Keystroke::parse("ctrl-v").unwrap(), false, Some("Hello\nthere".into()));
        assert!(matches!(&e.shapes[2], Shape::Text { text, .. } if text == "Hello there"), "{:?}", e.shapes.get(2));
        let tb = bounds(&e.shapes[2]);
        assert!(tb.center().distance(Pos2::new(300.0, 200.0)) < 2.0, "placed at the pointer: {tb:?}");
        e.set_color(COLORS[4]);
        assert!(matches!(&e.shapes[2], Shape::Text { color, .. } if *color == COLORS[4]));
        // With nothing selected Ctrl+C copies the picture.
        key(&mut e, "escape");
        assert!(e.selected.is_empty() && matches!(key(&mut e, "ctrl-c"), Some(Outcome::Copy(_))));
    }

    /// A pasted copy over its original: dragging where the original's line runs through the
    /// selected copy moves the copy.
    #[test]
    fn dragging_keeps_to_the_selected_copy() {
        // The copied drawings are shared: tests that copy take turns.
        let _turn = CLIP_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let mut e = white(400, 300);
        e.add_for_test(Shape::Rect { a: Pos2::new(100.0, 100.0), b: Pos2::new(200.0, 180.0), color: COLORS[0], width: 4.0, fill: false, angle: 0.0 });
        e.selected = vec![0];
        assert!(e.copy_selected());
        e.paste(None);
        assert_eq!(e.selected, vec![1], "the copy is selected");
        // The original's right line at x 200 runs through the copy (116 to 216): the copy is picked.
        let spot = Pos2::new(200.0, 150.0);
        assert_eq!(e.hit_at(spot, 2.0), Some(0));
        assert_eq!(e.selected_at(spot, 2.0), Some(1));
        e.guides = false;
        drag(&mut e, spot, spot + vec2(0.0, 30.0));
        assert!(matches!(e.shapes[0], Shape::Rect { a, .. } if a == Pos2::new(100.0, 100.0)), "the original stays");
        assert!(matches!(e.shapes[1], Shape::Rect { a, .. } if (a.y - 146.0).abs() < 1.5), "the copy moved: {:?}", e.shapes[1]);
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

    /// A line holds what's on it: no flicker where it lets go, no hopping between lines that are
    /// close together, and both of those can still be reached.
    #[test]
    fn guidelines_hold() {
        let on = |m: f32, targets: &[(f32, u8)], held| nearest(&[(m, None)], targets, 10.0, held).map(|h| h.1);
        let one = [(100.0, 0)];
        assert_eq!(on(111.0, &one, None), None);
        let held = nearest(&[(109.0, None)], &one, 10.0, None);
        assert_eq!(held, Some((0, 100.0)));
        assert_eq!(on(115.0, &one, held), Some(100.0), "still held");
        assert_eq!(on(117.0, &one, held), None, "pulled away");
        let two = [(100.0, 0), (106.0, 0)];
        for m in [103.0, 103.5, 104.0, 102.5] {
            assert_eq!(on(m, &two, held), Some(100.0));
            assert_eq!(on(m, &two, Some((0, 106.0))), Some(106.0));
        }
        assert_eq!(on(106.0, &two, held), Some(106.0));
        let close = [(100.0, 0), (102.0, 0)];
        assert_eq!(on(102.0, &close, held), Some(102.0), "both can be reached");
        // Something gone (or the wrong kind) holds nothing.
        assert_eq!(on(108.0, &[(300.0, 0)], held), None);
        assert_eq!(nearest(&[(103.0, Some(1))], &one, 10.0, held), None);
    }

    /// A box drawn from one box's side to another's lies with its outside on both lines, and one
    /// that starts on a line isn't pulled flat onto it.
    #[test]
    fn drawn_boxes_line_up_by_their_outside() {
        let mut e = white(900, 700);
        for x in [100.0, 500.0] {
            e.add_for_test(Shape::Rect { a: Pos2::new(x, 60.0), b: Pos2::new(x + 100.0, 120.0), color: COLORS[0], width: 10.0, fill: false, angle: 0.0 });
        }
        e.tool = Tool::Rect;
        e.width = 6.0;
        drag(&mut e, Pos2::new(98.0, 200.0), Pos2::new(608.0, 290.0));
        let r = outer_bounds(&e.shapes[2]);
        assert!((r.min.x - 95.0).abs() < 0.01 && (r.max.x - 605.0).abs() < 0.01, "{r:?}");
        drag(&mut e, Pos2::new(98.0, 400.0), Pos2::new(107.0, 490.0));
        assert!(outer_bounds(&e.shapes[3]).width() > 8.0, "{:?}", e.shapes[3]);
    }

    /// Shift: lines in steps of 45 degrees, true squares and circles, also on a guideline, at the
    /// picture's edge and when the end of a line or a corner is dragged later.
    #[test]
    fn shift_draws_straight() {
        let shift = Modifiers { shift: true, ..Default::default() };
        let mut e = white(900, 700);
        let mut draw = |tool: Tool, a: Pos2, b: Pos2| {
            e.place(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0)), 1.0);
            e.tool = tool;
            e.begin_drag(e.to_screen(a), shift);
            e.drag(e.to_screen(b), shift);
            let s = e.live.clone().unwrap();
            e.end_drag(e.to_screen(b));
            (s, e.guide_lines.clone())
        };
        let p = Pos2::new;
        let (s, _) = draw(Tool::Arrow, p(200.0, 200.0), p(400.0, 230.0));
        assert!(matches!(s, Shape::Arrow { a, b, .. } if a.y == b.y && (b.x - 400.0).abs() < 0.1), "{s:?}");
        let (s, _) = draw(Tool::Line, p(300.0, 500.0), p(390.0, 420.0));
        assert!(matches!(s, Shape::Line { a, b, .. } if ((b.x - a.x) + (b.y - a.y)).abs() < 0.01 && b.x > 380.0), "{s:?}");
        // From the picture's right edge straight down: the square is on the picture.
        let (s, _) = draw(Tool::Rect, p(900.0, 100.0), p(900.0, 200.0));
        let r = outer_bounds(&s);
        assert!(r.width() > 90.0 && r.max.x <= 900.01, "{r:?}");
        // The picture's middle is at 450: the side goes there, and the box stays square.
        let (s, g) = draw(Tool::Rect, p(300.0, 100.0), p(441.0, 130.0));
        let r = outer_bounds(&s);
        assert!((r.max.x - 450.0).abs() < 0.01 && (r.width() - r.height()).abs() < 0.01, "{r:?}");
        assert_eq!(g, [Guide::V(450.0)]);
        // Up and to the left, further than there's room above.
        let (s, _) = draw(Tool::Ellipse, p(800.0, 80.0), p(560.0, 40.0));
        let r = bounds(&s);
        assert!((r.width() - r.height()).abs() < 0.01 && (r.width() - 80.0).abs() < 3.0, "{r:?}");

        // The end of a line that's there.
        e.tool = Tool::Select;
        e.guides = false;
        e.selected = vec![0];
        e.sel_drag = Some(SelDrag::Point { i: 1, orig: e.shapes.clone() });
        e.drag_select(p(212.0, 380.0), 5.0, false, true);
        assert!(matches!(e.shapes[0], Shape::Arrow { a, b, .. } if a.x == b.x && (b.y - 380.0).abs() < 0.1), "{:?}", e.shapes[0]);
        // A corner with Shift: the line shown is the one its side is on.
        e.guides = true;
        e.sel_drag = None;
        let of = |a, b| Shape::Rect { a, b, color: COLORS[0], width: 4.0, fill: false, angle: 0.0 };
        e.shapes = vec![of(p(100.0, 100.0), p(300.0, 200.0)), of(p(452.0, 500.0), p(600.0, 600.0))];
        e.guide_lines.clear();
        e.sel_drag = Some(SelDrag::Resize { sx: 1, sy: 1, start: p(300.0, 200.0), from: bounds(&e.shapes[0]), angle: 0.0, orig: e.shapes.clone() });
        e.drag_select(p(400.0, 271.0), 8.0, false, true);
        let (r, o) = (bounds(&e.shapes[0]), outer_bounds(&e.shapes[0]));
        assert!((r.width() - 2.0 * r.height()).abs() < 0.01, "{r:?}");
        assert!((o.max.x - 450.0).abs() < 0.01 && e.guide_lines == [Guide::V(450.0)], "{o:?} {:?}", e.guide_lines);
        // A narrow one doesn't shoot off to a line its side comes near, nor fall together on one
        // at the side that stays.
        let mut pull = |b: Pos2, top: f32, to: Pos2| {
            e.shapes[0] = of(p(400.0, 100.0), b);
            e.shapes[1] = of(p(452.0, top), p(600.0, top + 60.0));
            e.guide_lines.clear();
            e.held = [None; 2];
            e.sel_drag = Some(SelDrag::Resize { sx: 1, sy: 1, start: b, from: bounds(&e.shapes[0]), angle: 0.0, orig: e.shapes.clone() });
            e.drag_select(to, 10.0, false, true);
            (bounds(&e.shapes[0]).height(), e.guide_lines.clone())
        };
        let (h, g) = pull(p(441.0, 400.0), 600.0, p(441.0, 420.0));
        assert!((h - 320.0).abs() < 0.01 && g.is_empty(), "{h} {g:?}");
        let (h, g) = pull(p(420.0, 200.0), 100.0, p(420.0, 107.0));
        assert!((h - 7.0).abs() < 0.01 && g.is_empty(), "{h} {g:?}");
    }

    /// Bends: added where the arrow is right-clicked, dragged, removed; one undo step each. The
    /// arrow is picked, moved, turned, stretched and saved along its curve.
    #[test]
    fn arrows_bend() {
        let right = |e: &mut Editor, at: Pos2| {
            point(e, Press::Down, MouseButton::Right, at);
            point(e, Press::Up, MouseButton::Right, at);
        };
        let pts = |e: &Editor| line_points(&e.shapes[0]).unwrap();
        let near = |a: Pos2, b: Pos2| a.distance(b) < 0.6;
        let p = Pos2::new;
        let mut e = white(900, 700);
        e.guides = false;
        e.add_for_test(Shape::Arrow { a: p(100.0, 300.0), b: p(500.0, 300.0), bends: vec![], color: Color32::BLACK, width: 6.0 });
        let straight = e.flatten();
        right(&mut e, p(300.0, 303.0));
        assert_eq!(e.selected, [0]);
        e.add_bend();
        assert!(near(pts(&e)[1], p(300.0, 300.0)), "on the arrow itself: {:?}", pts(&e));
        assert_eq!(e.flatten(), straight, "a new bend changes nothing yet");
        // Pulled up, then another one in the second half, pulled down.
        drag(&mut e, p(300.0, 300.0), p(300.0, 200.0));
        assert!(near(pts(&e)[1], p(300.0, 200.0)), "{:?}", pts(&e));
        assert_eq!(e.undo.len(), 3);
        let one = e.shapes[0].clone();
        let on = curve(p(100.0, 300.0), &pts(&e)[1..2], p(500.0, 300.0));
        // One bend in the middle makes an even arc.
        let spot = on.iter().copied().min_by(|a, b| (a.x - 400.0).abs().total_cmp(&(b.x - 400.0).abs())).unwrap();
        assert!((spot.y - 225.0).abs() < 2.0, "{spot:?}");
        right(&mut e, spot);
        assert!(e.bend_at(spot).is_none());
        e.add_bend();
        assert!(near(pts(&e)[2], spot), "in order: {:?}", pts(&e));
        drag(&mut e, spot, p(420.0, 400.0));
        let two = pts(&e);
        assert!(near(two[2], p(420.0, 400.0)) && near(two[1], p(300.0, 200.0)) && near(two[3], p(500.0, 300.0)), "{two:?}");
        // The curve goes through every point, and is picked there and not on the old straight line.
        assert!(two.iter().all(|&q| hit(&e.shapes[0], q, 1.0) == 2));
        assert_eq!(hit(&e.shapes[0], p(200.0, 300.0), 2.0), 0);
        // Dragged beside its points it moves as a whole.
        let way = curve(two[0], &two[1..3], two[3]);
        let grab = way[way.len() / 6];
        drag(&mut e, grab, grab + vec2(50.0, 40.0));
        assert!(pts(&e).iter().zip(&two).all(|(a, b)| near(*a, *b + vec2(50.0, 40.0))), "{:?}", pts(&e));
        e.undo();
        assert_eq!(pts(&e), two);
        // Saved along the curve, inside the box it's said to take.
        let (img, r) = (e.flatten(), outer_bounds(&e.shapes[0]));
        assert!(img.get_pixel(300, 200)[0] < 60 && img.get_pixel(200, 300)[0] > 200);
        let dark = img.enumerate_pixels().filter(|x| x.2[0] < 128).fold(Rect::NOTHING, |r, x| r.union(Rect::from_min_size(p(x.0 as f32, x.1 as f32), vec2(1.0, 1.0))));
        assert!(r.expand(1.0).contains_rect(dark) && dark.expand(2.0).contains_rect(r), "{dark:?} in {r:?}");
        // The head points along the last part: here back up to the right.
        let (_, head) = arrow_parts(two[0], &two[1..3], two[3], 6.0);
        let dir = head[0] - head[1].lerp(head[2], 0.5);
        assert!(dir.x > 0.0 && dir.y < -dir.x, "{dir:?}");
        // Turned and stretched, every point goes along.
        let mut s = e.shapes[0].clone();
        rotate_shape(&mut s, p(0.0, 0.0), std::f32::consts::PI);
        assert!(line_points(&s).unwrap().iter().zip(&two).all(|(a, b)| near(*a, p(-b.x, -b.y))));
        remap(&mut s, Rect::from_two_pos(p(0.0, 0.0), p(1.0, 1.0)), Rect::from_two_pos(p(0.0, 0.0), p(2.0, 2.0)));
        assert!(line_points(&s).unwrap().iter().zip(&two).all(|(a, b)| near(*a, p(-2.0 * b.x, -2.0 * b.y))));
        // Right-click on a bend: it can go again.
        e.selected = vec![0];
        right(&mut e, two[2]);
        assert_eq!(e.bend_at(e.menu_at.unwrap()), Some(1));
        e.remove_bend();
        assert_eq!(e.shapes[0], one);
        // Points on one spot do no harm.
        assert!(curve(p(5.0, 5.0), &[p(5.0, 5.0), p(5.0, 5.0)], p(5.0, 5.0)).iter().all(|q| q.x.is_finite() && q.y.is_finite()));
        let (shaft, head) = arrow_parts(p(5.0, 5.0), &[p(5.0, 5.0)], p(5.0, 5.0), 4.0);
        assert!(shaft.iter().chain(&head).all(|q| q.x.is_finite()));
    }

    /// With one text selected, letters are for it and not for the tools; everything else still is
    /// the editor's.
    #[test]
    fn letters_go_to_the_selected_text() {
        let mut e = white(400, 300);
        for y in [50.0, 150.0] {
            e.add_for_test(Shape::Text { pos: Pos2::new(50.0, y), text: "Note".into(), color: COLORS[0], size: 30.0, angle: 0.0 });
        }
        e.tool = Tool::Select;
        e.selected = vec![0];
        assert_eq!(e.ready_text(), Some(0));
        let press = |e: &mut Editor, k: &'static str| e.key(&Keystroke::parse(k).unwrap(), false, None).0;
        for k in ["r", "v", "shift-a", "space", "1"] {
            assert!(!press(&mut e, k) && e.tool == Tool::Select, "{k} is typed");
        }
        for k in ["ctrl-left", "ctrl-shift-left", "ctrl-home", "end"] {
            assert!(press(&mut e, k), "{k} would move the caret unseen");
        }
        assert!(press(&mut e, "right") && press(&mut e, "ctrl-d"));
        assert_eq!((e.shapes.len(), e.selected.clone()), (3, vec![2]));
        assert!(press(&mut e, "delete") && e.shapes.len() == 2);
        e.selected = vec![0, 1];
        assert!(e.ready_text().is_none(), "two are selected");
        assert!(press(&mut e, "r") && e.tool == Tool::Rect);
        e.set_tool(Tool::Select);
        e.selected = vec![1];
        assert!(press(&mut e, "escape") && e.ready_text().is_none());
        assert!(press(&mut e, "t") && e.tool == Tool::Text);
    }

    /// A double-click retypes a text, also inside a selected box, under a highlight and when the
    /// pointer slips on the second press.
    #[test]
    fn double_click_retypes_a_text() {
        let mut e = white(900, 700);
        let double = |e: &mut Editor, at: Pos2, slip: Vec2| {
            point(e, Press::Down, MouseButton::Left, at);
            point(e, Press::Up, MouseButton::Left, at);
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0));
            e.touch(Touch { press: Press::Down, at: e.to_screen(at), rect, button: MouseButton::Left, clicks: 2, mods: Modifiers::default() });
            point(e, Press::Drag, MouseButton::Left, at + slip);
            point(e, Press::Up, MouseButton::Left, at + slip);
        };
        let (a, b, color) = (Pos2::new(100.0, 100.0), Pos2::new(500.0, 400.0), COLORS[0]);
        e.add_for_test(Shape::Text { pos: Pos2::new(200.0, 200.0), text: "Note".into(), color, size: 40.0, angle: 0.0 });
        e.add_for_test(Shape::Rect { a, b, color, width: 4.0, fill: false, angle: 0.0 });
        let at = bounds(&e.shapes[0]).center();
        for (selected, slip) in [(vec![], 0.0), (vec![0], 0.0), (vec![1], 0.0), (vec![0, 1], 9.0)] {
            (e.tool, e.selected) = (Tool::Select, selected);
            let before = e.shapes.clone();
            double(&mut e, at, vec2(slip, 0.0));
            assert_eq!(e.editing, Some(0), "slip {slip}");
            assert_eq!(e.typing.as_ref().map(|t| t.1.as_str()), Some("Note"));
            e.commit_typing();
            assert_eq!(e.shapes, before, "nothing moved");
        }
        // A turned one that gets longer keeps its beginning where it was.
        let begins = |s: &Shape| {
            let (r, a) = frame_of(s).unwrap();
            rotate_about(r.min, r.center(), a)
        };
        rotate_shape(&mut e.shapes[0], at, 1.2);
        let (turned, was) = (e.shapes[0].clone(), begins(&e.shapes[0]));
        (e.tool, e.selected) = (Tool::Select, vec![0]);
        double(&mut e, at, Vec2::ZERO);
        e.typing.as_mut().unwrap().1 = "Note Note Note".into();
        e.commit_typing();
        assert!(begins(&e.shapes[0]).distance(was) < 0.01 && e.shapes[0] != turned, "{:?}", e.shapes[0]);
        e.shapes[0] = turned;
        e.add_for_test(Shape::Highlight { a, b, color, angle: 0.0 });
        e.selected.clear();
        double(&mut e, at, Vec2::ZERO);
        assert_eq!(e.editing, Some(0), "under a highlight");
        // One click picks a text inside a selected box.
        e.commit_typing();
        e.shapes.pop();
        e.selected = vec![1];
        drag(&mut e, at, at);
        assert_eq!(e.selected, [0]);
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
        // At 40, capitals and an l are about 29 px tall in Arial, and up to 31 in the fonts of Linux.
        let tall = if cfg!(windows) { 27.5..30.5 } else { 27.5..32.0 };
        assert!(tall.contains(&b.height()), "{b:?}");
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
        let start = c + vec2(0.0, -50.0);
        e.sel_drag = Some(SelDrag::Rotate { center: c, start: (start - c).angle(), base: 0.0, turned: 0.0, orig: e.shapes.clone() });
        let a = (87f32 - 90.0).to_radians();
        e.drag_select(c + vec2(a.cos(), a.sin()) * 50.0, 5.0, false, false);
        assert!(matches!(e.shapes[0], Shape::Rect { angle, .. } if (angle - FRAC_PI_2).abs() < 1e-4), "{:?}", e.shapes[0]);
        let b = bounds(&e.shapes[0]);
        assert!((b.width() - 40.0).abs() < 0.01 && (b.height() - 100.0).abs() < 0.01, "a quarter turn swaps its sides: {b:?}");
        // Alt: not settled.
        e.drag_select(c + vec2(a.cos(), a.sin()) * 50.0, 5.0, true, false);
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
        e.drag_select(c + vec2(-10.0, 0.0), 5.0, false, false);
        let b = bounds(&e.shapes[0]);
        assert!((b.width() - 50.0).abs() < 0.01 && (b.height() - 100.0).abs() < 0.01 && (b.max.x - 170.0).abs() < 0.01, "{b:?}");
    }

    /// Signs that the text's font doesn't have come from other fonts: each is itself, where its box says.
    #[test]
    fn signs_are_saved() {
        let Some(font) = label_font() else { return };
        assert!(crate::signs::plain(&font, "Hello, blåbær – 50 €") && !crate::signs::plain(&font, "A ✓"));
        if crate::sys::fonts::other_files().is_empty() {
            return;
        }
        let drawn = |text: &str, angle: f32| {
            let pos = Pos2::new(60.0, 60.0);
            let out = render(&RgbaImage::from_pixel(260, 200, image::Rgba([255; 4])), &[Shape::Text { pos, text: text.into(), color: Color32::BLACK, size: 40.0, angle }]);
            let mut ink = Rect::NOTHING;
            for (x, y, _) in out.enumerate_pixels().filter(|p| p.2 .0[..3].iter().any(|c| *c < 128)) {
                ink = ink.union(Rect::from_min_size(Pos2::new(x as f32, y as f32), vec2(1.0, 1.0)));
            }
            (out, ink, text_ink(pos, text, 40.0))
        };
        let mut seen: Vec<RgbaImage> = Vec::new();
        for text in ["☺", "✓", "✗", "Ok ✓ ja", "❤\u{FE0F}"] {
            let (out, ink, own) = drawn(text, 0.0);
            assert!((ink.min - own.min).length() < 3.0 && (ink.max - own.max).length() < 3.0, "{text}: drawn {ink:?}, box {own:?}");
            assert!(!seen.contains(&out), "{text} looks like another");
            seen.push(out);
            let (_, ink, own) = drawn(text, 1.0);
            assert!((ink.center() - own.center()).length() < 4.0, "{text} turned: {ink:?} {own:?}");
        }
        // Flags stand next to each other, also where the font makes each of two letters.
        let wide = |text: &str| layout_text(&font, text, 40.0).width;
        let (one, two) = (drawn("🇳🇴", 0.0).1, drawn("🇳🇴🇸🇪", 0.0).1);
        assert!(one.width() <= wide("🇳🇴") + 1.0 && two.width() > one.width() * 1.6 && two.width() <= wide("🇳🇴🇸🇪") + 1.0, "{one:?} {two:?} {} {}", wide("🇳🇴"), wide("🇳🇴🇸🇪"));
        // What only says how another sign looks isn't drawn, and takes no place.
        for text in ["©\u{FE0F}", "™\u{FE0F}", "✓\u{FE0F}"] {
            assert!(wide(text) - drawn(text, 0.0).1.width() < 15.0, "{text} {} {:?}", wide(text), drawn(text, 0.0).1);
        }
        assert_eq!(drawn("✓\u{FE0F}", 0.0).1, drawn("✓", 0.0).1);
    }

    /// Marks that nobody sees in the window aren't in the saved picture either.
    #[test]
    fn unseen_marks_are_not_saved() {
        let Some(font) = label_font() else { return };
        let wide = |text: &str| layout_text(&font, text, 40.0).width;
        for text in ["a\u{AD}b", "a\u{2060}b", "a\u{FEFF}b", "a\u{200B}b", "a\u{FE0F}b", "\u{61C}ab", "\u{2066}ab\u{2069}", "\u{202A}ab\u{202C}"] {
            assert!((wide(text) - wide("ab")).abs() < 0.01, "{text:?}: {} instead of {}", wide(text), wide("ab"));
        }
        let drawn = |text: &str| {
            let mut pm = tiny_skia::Pixmap::new(100, 60).unwrap();
            draw_text(&mut pm, Pos2::new(5.0, 5.0), text, Color32::BLACK, 40.0, false);
            pm.pixels().iter().enumerate().filter(|p| p.1.alpha() > 128).map(|p| p.0 % 100).max().unwrap()
        };
        assert!(drawn("a\u{AD}b").abs_diff(drawn("ab")) < 3, "{} {}", drawn("a\u{AD}b"), drawn("ab"));
    }

    /// Letters that change places or stand on each other are saved as the window shows them.
    #[test]
    fn joined_letters_are_saved_as_shown() {
        let Some(font) = label_font() else { return };
        let wide = |text: &str| layout_text(&font, text, 40.0).width;
        // (Each is one sign of several letters, and the next one starts where it ends.)
        for one in ["कि", "को", "কো", "கொ", "കൊ", "ਕਿ", "ကြော", "ក្រោ"] {
            let known = !matches!(crate::signs::split(&font, one)[..], [Piece::Letters(_)]);
            let (one_wide, three) = (wide(one), wide(&one.repeat(3)));
            // (Some fonts move letters a little closer to each other.)
            assert!(!known || (three - one_wide * 3.0).abs() < 3.0, "{one}: {one_wide} wide, three of them {three}");
        }
        // An accent of its own stands on its letter.
        for (parts, whole) in [("e\u{301}", "é"), ("n\u{303}a", "ña")] {
            let (parts, whole) = (layout_text(&font, parts, 40.0), layout_text(&font, whole, 40.0));
            assert!((parts.width - whole.width).abs() < 0.5 && (parts.ink.max - whole.ink.max).length() < 1.5 && (parts.ink.min - whole.ink.min).length() < 1.5, "{:?} {:?}", parts.ink, whole.ink);
        }
    }

    /// Text that is read from right to left is saved in that order and with its letters joined, as the window shows it.
    #[test]
    fn right_to_left_text_is_saved_as_shown() {
        if label_font().is_none() || crate::sys::fonts::other_files().is_empty() {
            return;
        }
        let drawn = |text: &str| {
            let pos = Pos2::new(10.0, 10.0);
            let out = render(&RgbaImage::from_pixel(400, 100, image::Rgba([255; 4])), &[Shape::Text { pos, text: text.into(), color: Color32::BLACK, size: 40.0, angle: 0.0 }]);
            let inked: Vec<u32> = (0..400).filter(|x| (0..100).any(|y| out.get_pixel(*x, y)[0] < 128)).collect();
            let (own, last) = (text_ink(pos, text, 40.0), inked[inked.len() - 1]);
            assert!((own.min.x - inked[0] as f32).abs() < 3.0 && (own.max.x - last as f32).abs() < 3.0, "{text}: {own:?}, drawn from {} to {last}", inked[0]);
            (out, inked)
        };
        // What stands at the left of each.
        for (text, left) in [("של", "ל"), ("שלום עולם", "עולם"), ("שלום ab", "ab"), ("ab של", "ab"), ("ש 12", "12"), ("ש (12) ab", "ab ("), ("ا م", "م"), ("مرحبا بالعالم", "بالعالم"), ("ש ☺", "☺")] {
            let ((all, _), (part, inked)) = (drawn(text), drawn(left));
            let same = |x: u32| (0..100).all(|y| all.get_pixel(x, y)[0].abs_diff(part.get_pixel(x, y)[0]) < 60);
            assert!((0..=inked[inked.len() - 1]).all(same), "{left} isn't at the left of {text}");
        }
        let joined = drawn("بب").1;
        assert_eq!(joined.len() as u32, joined[joined.len() - 1] - joined[0] + 1, "there is a gap between joined letters");
        assert!(joined.len() * 4 < drawn("ب").1.len() * 7, "they have their joined shape");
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
        e.add_for_test(Shape::Arrow { a: Pos2::new(10.0, 10.0), b: Pos2::new(50.0, 10.0), bends: vec![], color: Color32::WHITE, width: 4.0 });
        e.tool = Tool::Select;
        e.selected = vec![0];
        assert_eq!(e.handles(&|p: Pos2| p).len(), 2);
        e.sel_drag = Some(SelDrag::Point { i: 1, orig: e.shapes.clone() });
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

pub(crate) mod photo_edit {
    //! Non-destructive adjustments for the editor.
    use crate::imgtools::{adjust, Adjust};
    use image::{imageops, RgbaImage};

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Turn {
        Left,
        Right,
        Mirror,
        Flip,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Recipe {
        pub levels: Adjust,
        turns: u8,
        mirrored: bool,
    }

    impl Recipe {
        // Canonical form is a horizontal mirror followed by clockwise quarter turns.
        pub fn turn(&mut self, op: Turn) {
            self.turns = match op {
                Turn::Left => self.turns + 3,
                Turn::Right => self.turns + 1,
                Turn::Mirror | Turn::Flip => {
                    self.mirrored = !self.mirrored;
                    (if op == Turn::Flip { 6 } else { 4 }) - self.turns
                }
            } % 4;
        }

        pub fn apply(self, mut pixels: RgbaImage) -> RgbaImage {
            if !self.levels.is_none() {
                pixels = adjust(&pixels, &self.levels);
            }
            if self.mirrored {
                imageops::flip_horizontal_in_place(&mut pixels);
            }
            match self.turns {
                1 => imageops::rotate90(&pixels),
                2 => {
                    imageops::rotate180_in_place(&mut pixels);
                    pixels
                }
                3 => imageops::rotate270(&pixels),
                _ => pixels,
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn rotations_and_reflections_compose() {
            let src = RgbaImage::from_fn(3, 2, |x, y| {
                image::Rgba([x as u8, y as u8, 20, (x + 3 * y) as u8])
            });
            for mut sequence in 0..256 {
                let mut recipe = Recipe::default();
                let mut expected = src.clone();
                for _ in 0..4 {
                    let op = [Turn::Left, Turn::Right, Turn::Mirror, Turn::Flip][sequence % 4];
                    sequence /= 4;
                    recipe.turn(op);
                    expected = match op {
                        Turn::Left => imageops::rotate270(&expected),
                        Turn::Right => imageops::rotate90(&expected),
                        Turn::Mirror => imageops::flip_horizontal(&expected),
                        Turn::Flip => imageops::flip_vertical(&expected),
                    };
                }
                assert_eq!(recipe.apply(src.clone()), expected);
            }
        }
    }
}
