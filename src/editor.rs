//! The image editor: draw on a capture (box, circle, arrow, line, pen, highlighter, text,
//! numbered steps), hide parts (blur, pixelate), crop, undo/redo, then save, copy, upload or pin.
//! Shapes stay editable vectors until the picture is saved; then they're drawn into it at full
//! resolution with the same font as on screen.

mod hide;
mod kept;
mod look;
mod paint;
mod pen;
mod shapes;
mod steps;
#[cfg(test)]
mod sums;
mod tools;

use crate::faults::{self, Code};
use crate::stepnumbers::Numbering;
use crate::style::*;
use crate::icons::{geo::*, *};
use crate::zoom::{self, Zoomed};
use gpui::{div, prelude::*, px, AnyElement, App, Context, CursorStyle, FocusHandle, KeyDownEvent, Keystroke, Modifiers, MouseButton, Window};
use crate::letters::{lift, text_rect};
use paint::{drawing_picture, render, Screen};
use pen::Hand;
use shapes::{corners, grows, keep_proportions, norm_angle, piece, seg_near, Can, Drawn, Kind, Place, Shape, Style};
use steps::{State, Steps};
pub(crate) use tools::Tool;
use tools::{Area, Does};
use crate::kinds::EditorStyle;
use crate::imgtools::{adjust, Adjust};
use image::RgbaImage;
use std::borrow::Cow;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// A capture waiting for its after-capture steps (save, copy, upload…) until "Done".
#[derive(Clone)]
pub struct Pending {
    pub info: crate::naming::NameInfo,
    pub window: bool,
    pub source: String,
    /// The steps chosen for this capture (None: the settings').
    pub steps: Option<crate::tasks::Steps>,
    /// It's only in the window so far.
    pub held: Option<Arc<crate::rescue::Held>>,
}

pub enum Outcome {
    /// Finished: run the after-capture steps (new capture) or save it as a new picture (opened file).
    Done(RgbaImage),
    /// Only save it, whatever the after-capture steps are.
    SaveOnly(RgbaImage),
    Copy(RgbaImage),
    Upload(RgbaImage),
    Pin(RgbaImage),
    /// The guides switch or the kept colours changed: they go into the settings.
    Remember,
    /// Another colour or size to draw with: the next picture begins with it.
    Style(EditorStyle),
    Close,
}

impl gpui::EventEmitter<Outcome> for Editor {}

/// Drawn things copied with Ctrl+C, for Ctrl+V here or in another picture.
static SHAPE_CLIP: crate::locks::Mutex<Vec<Shape>> = crate::locks::Mutex::new(Vec::new());

/// The copied drawings (still usable after a panic elsewhere held them).
fn clip() -> std::sync::MutexGuard<'static, Vec<Shape>> {
    SHAPE_CLIP.lock().unwrap_or_else(|e| e.into_inner())
}

/// Copies of drawn things on their way to the clipboard.
static COPYING: AtomicUsize = AtomicUsize::new(0);

/// A picture and its drawings, to know them again.
type Mark = (std::sync::Weak<RgbaImage>, Vec<Shape>);

pub struct Editor {
    /// The file that was opened. Nothing here writes to it.
    pub source: Option<PathBuf>,
    /// The picture in the history (its id) that it was saved as last.
    saved: Option<u64>,
    /// The picture and its drawings as they were opened or saved last. (Its pixels aren't held for that.)
    last: Mark,
    /// Both as they were before, while it is still being saved.
    before: (Option<u64>, Mark),
    _used: Option<crate::working::InUse>,
    pub pending: Option<Pending>,
    base: Arc<RgbaImage>,
    shapes: Vec<Shape>,
    steps: Steps,
    /// The picture on the graphics card, and which one that is.
    tex: Option<(Arc<RgbaImage>, Pic)>,
    tool: Tool,
    /// The look of what's drawn next.
    style: Style,
    /// Waits until the look isn't changed any more, to keep it.
    style_rests: Option<gpui::Task<()>>,
    step: Numbering,
    drag_start: Option<Pos2>,
    live: Option<Shape>,
    /// The pointer's way, while the pen draws.
    hand: Option<Hand>,
    typing: Option<(Pos2, String)>,
    /// How many texts were typed: each has its own text box, with its own caret.
    typed: usize,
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
    /// How the picture lies in the area it's shown in.
    pub fit: Fit,
    /// Only this part of the picture (its pixels, at least one of them) is drawn on, changed and in the
    /// finished picture. None: all of it.
    pub part: Option<Rect>,
    /// Where the picture is in the window, and how near.
    look: Zoomed,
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

/// How the picture lies in the area it's shown in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// In the middle and all of it to be seen, never larger than its pixels.
    Canvas,
    /// Here in the window, with this many of its points for each pixel of the picture.
    Fixed { at: Rect, scale: f32 },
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

/// The sizes to choose from, in picture pixels: of text, and how wide a line is.
const TEXT_SIZES: RangeInclusive<f32> = 10.0..=120.0;
const LINE_WIDTHS: RangeInclusive<f32> = 1.0..=24.0;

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
    pub fn new(img: impl Into<Arc<RgbaImage>>, source: Option<PathBuf>, pending: Option<Pending>) -> Editor {
        let base = img.into();
        Editor {
            _used: source.as_deref().map(crate::working::InUse::start),
            source,
            saved: None,
            last: (Arc::downgrade(&base), Vec::new()),
            before: Default::default(),
            pending,
            original: base.clone(),
            base,
            shapes: Vec::new(),
            steps: Steps::default(),
            tex: None,
            tool: Tool::Arrow,
            style: Style { color: COLORS[0], width: 4.0, fill: false, size: 28.0, back: false },
            style_rests: None,
            step: Numbering::new(),
            drag_start: None,
            live: None,
            hand: None,
            typing: None,
            typed: 0,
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
            fit: Fit::Canvas,
            part: None,
            look: Default::default(),
            recent_colors: Vec::new(),
            favorite_colors: Vec::new(),
            paste_count: 0,
            pointer: None,
            press: None,
            focus: None,
            menu_at: None,
        }
    }

    /// Something is drawn on it, for trying out what asks about that.
    pub fn draw_something(&mut self) {
        self.commit(Shape::new(Kind::Rect, pos2(1.0, 1.0), pos2(5.0, 5.0), self.style));
    }

    /// Edits that aren't saved yet (a text still being typed counts).
    pub fn unsaved(&self) -> bool {
        // (What was drawn and deleted again leaves the picture as it was, too.)
        let as_it_was = self.last.0.as_ptr() == Arc::as_ptr(&self.base) && self.last.1 == self.shapes;
        !(self.steps.is_saved() || as_it_was) || self.dragged() || self.typed()
    }

    /// The text that is being typed changes something: one from before is another now, or a new one says something.
    fn typed(&self) -> bool {
        let before = self.editing.and_then(|i| self.shapes.get(i)).and_then(Shape::words);
        self.typing.as_ref().is_some_and(|(_, text)| before.map_or(!text.trim().is_empty(), |before| before != text))
    }

    /// Closing it now would lose something: edits, what is being drawn, or a new capture that isn't finished.
    pub fn at_stake(&self) -> bool {
        self.unsaved() || self.pending.is_some() || self.drag_start.is_some()
    }

    /// Saved as this picture in the history: nothing left to ask about.
    pub fn mark_saved(&mut self, id: u64) {
        self.steps.mark_saved();
        let last = std::mem::replace(&mut self.last, (Arc::downgrade(&self.base), self.shapes.clone()));
        self.before = (self.saved.replace(id), last);
    }

    /// It was saved under this number last, or is being saved so.
    pub fn is_number(&self, id: u64) -> bool {
        self.saved == Some(id)
    }

    /// The picture that is saved under this number has this one now, or none: it was never changed.
    pub fn is_saved_as(&mut self, before: u64, now: Option<u64>) {
        // (Also the one from before a save that still runs, which can fail.)
        for saved in [&mut self.saved, &mut self.before.0] {
            if *saved == Some(before) {
                *saved = now;
            }
        }
    }

    /// Saving it went wrong: it's as unsaved as before.
    pub fn not_saved(&mut self, id: u64) {
        if self.saved == Some(id) {
            (self.saved, self.last) = std::mem::take(&mut self.before);
            self.steps.not_saved();
        }
    }

    /// The picture in the history that holds all of this already.
    pub fn saved(&self) -> Option<u64> {
        self.saved.filter(|_| !self.unsaved())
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
        self.look.free(cx);
        if let Some((_, pic)) = self.tex.take() {
            pic.free(cx);
        }
    }

    /// The finished picture, with a text still being typed put in first.
    pub fn finish(&mut self) -> RgbaImage {
        self.commit_typing();
        self.end_select_drag(f32::INFINITY);
        self.flatten()
    }

    /// The picture as it was opened, without any edits.
    pub fn original_image(&self) -> RgbaImage {
        self.keep(&self.original).0.into_owned()
    }

    /// Is this the picture as it was opened, or was something in it covered, cut off or drawn on?
    pub fn is_original(&self, img: &RgbaImage) -> bool {
        *img == *self.keep(&self.original).0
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
        // (A part that's drawn on stays the size it has.)
        if t == Tool::Crop && self.part.is_some() {
            return;
        }
        self.commit_typing();
        if t != Tool::Select {
            // (What was moved up to here is a step. A box that isn't done picks nothing.)
            self.end_select_drag(f32::INFINITY);
            self.selected.clear();
        }
        self.tool = t;
    }

    /// Change every picked shape; the first change of a selection is one undo step.
    fn edit_selected(&mut self, f: impl Fn(&mut Shape)) {
        if self.selected.is_empty() {
            return;
        }
        self.end_select_drag(f32::INFINITY);
        let mut shapes = self.shapes.clone();
        for &i in &self.selected {
            if let Some(s) = shapes.get_mut(i) {
                f(s);
            }
        }
        // (Nothing is another: no step, and what was undone can still come back.)
        if shapes == self.shapes {
            return;
        }
        if !self.sel_snapped {
            self.snapshot();
            self.sel_snapped = true;
        }
        self.shapes = shapes;
        self.steps.touched();
    }

    fn delete_selected(&mut self) {
        self.commit_typing();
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
                removed.extend(self.shapes.remove(i).step());
            }
        }
        let kept = self.shapes.iter_mut().filter_map(Shape::step_mut).map(|(series, n)| (*series, n));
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
        if let Some(img) = drawing_picture(&picked, self.area()) {
            COPYING.fetch_add(1, Ordering::SeqCst);
            let copied = crate::tasks::copy_in_turn(move || Ok(img));
            crate::working::spawn_as(Code::CopyPicture, move || {
                let done = copied().unwrap_or(Ok(false));
                COPYING.fetch_sub(1, Ordering::SeqCst);
                faults::attempt(Code::CopyPicture, || done);
            });
        }
        true
    }

    /// Put copies of shapes in, moved by `d`, and select them.
    fn add_copies(&mut self, mut shapes: Vec<Shape>, d: Vec2) {
        if shapes.is_empty() {
            return;
        }
        self.commit_typing();
        self.snapshot();
        let here: Vec<_> = self.shapes.iter().filter_map(Shape::step).collect();
        self.step.number_copies(&here, shapes.iter_mut().filter_map(Shape::step_mut));
        let start = self.shapes.len();
        for mut s in shapes {
            s.shift(d);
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
        let there = clip.iter().map(Shape::bounds).reduce(|a, b| a.union(b)).filter(|r| r.is_finite());
        let d = match (at, there) {
            (Some(p), Some(r)) => p - r.center(),
            _ => {
                self.paste_count += 1;
                let k = 16.0 * self.paste_count as f32;
                let d = vec2(k, k);
                let seen = self.seen();
                match there {
                    // What would land out of sight comes into the middle of what's seen.
                    // The next one goes on from there.
                    Some(r) if !seen.intersects(r.translate(d)) => {
                        self.paste_count = 0;
                        let d = seen.center() - r.center();
                        self::clip().iter_mut().for_each(|s| s.shift(d));
                        d
                    }
                    _ => d,
                }
            }
        };
        self.add_copies(clip, d);
    }

    /// Text copied in another program, as a text in the picture: centred on `at`, else where the
    /// pointer was over the picture, else its middle. Lines are joined into one.
    fn paste_text(&mut self, t: &str, at: Option<Pos2>) {
        const MOST: usize = 500;
        let mut line = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some((end, _)) = line.char_indices().nth(MOST) {
            line.truncate(end);
            faults::say(format!("Only the first {MOST} characters were pasted."));
        }
        if line.is_empty() {
            return;
        }
        let c = at.or(self.pointer.map(|p| self.to_img(p))).unwrap_or(self.seen().center());
        let r = text_rect(Pos2::ZERO, &line, self.style.size);
        let s = self.text(c - r.center().to_vec2(), line);
        self.add_copies(vec![s], Vec2::ZERO);
    }

    /// Turn what's selected by `d` radians: a single shape about its middle, several about the
    /// middle of them all.
    fn turn_selected(&mut self, d: f32) {
        let Some((r, _)) = self.sel_frame() else { return };
        let (c, mut shapes) = (r.center(), self.shapes.clone());
        for &i in &self.selected {
            if let Some(s) = shapes.get_mut(i) {
                s.rotate(c, d);
            }
        }
        self.put_shapes(shapes);
    }

    fn duplicate_selected(&mut self) {
        self.commit_typing();
        let picked = self.picked_shapes();
        self.add_copies(picked, vec2(16.0, 16.0));
    }

    /// Bring the picked shapes in front of the rest (or behind it), keeping their own order.
    fn restack_selected(&mut self, front: bool) {
        self.commit_typing();
        if self.selected.is_empty() {
            return;
        }
        let mut idx = self.selected.clone();
        idx.sort_unstable();
        idx.dedup();
        let picked: Vec<Shape> = idx.iter().filter_map(|&i| self.shapes.get(i).cloned()).collect();
        let rest: Vec<Shape> = self.shapes.iter().enumerate().filter(|(i, _)| !idx.contains(i)).map(|(_, s)| s.clone()).collect();
        let n = picked.len();
        let start = if front { rest.len() } else { 0 };
        self.put_shapes(if front { [rest, picked] } else { [picked, rest] }.concat());
        self.selected = (start..start + n).collect();
    }

    /// The drawings as they are from now on: a step of its own, if anything is another.
    fn put_shapes(&mut self, shapes: Vec<Shape>) {
        if shapes != self.shapes {
            self.snapshot();
            self.shapes = shapes;
        }
        self.sel_snapped = false;
    }

    /// Retype a text that's already placed.
    fn edit_text(&mut self, i: usize) {
        self.commit_typing();
        self.end_select_drag(f32::INFINITY);
        self.sel_snapped = false;
        if let Some(Shape { kind: Kind::Text(text), place: Place::Spot { pos, .. }, style }) = self.shapes.get(i).cloned() {
            self.style = Style { color: style.color, size: style.size, back: style.back, ..self.style };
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
        sel.into_iter().rev().find(|&i| self.shapes.get(i).is_some_and(|s| s.hit(p, tol) > 0 || s.bounds().expand(tol).contains(p)))
    }

    fn hit_at(&self, p: Pos2, tol: f32) -> Option<usize> {
        let mut weak = None;
        for (i, s) in self.shapes.iter().enumerate().rev() {
            if self.editing == Some(i) {
                continue;
            }
            match s.hit(p, tol) {
                2 => return Some(i),
                1 if weak.is_none() => weak = Some(i),
                _ => {}
            }
        }
        weak
    }

    fn selection_bounds(&self) -> Option<Rect> {
        self.selected.iter().filter_map(|&i| self.shapes.get(i)).map(Shape::bounds).reduce(|a, b| a.union(b))
    }

    /// Where things line up: the other shapes' edges and middles, and the picture's. Each comes
    /// with its kind (0 the left or top, 1 the middle, 2 the right or bottom): an edge lines up
    /// with the same kind of edge, so bottoms meet bottoms on one line.
    fn snap_targets(&self, skip: &[usize]) -> (Vec<(f32, u8)>, Vec<(f32, u8)>) {
        let r = self.area();
        let mut xs = vec![(r.min.x, 0), (r.center().x, 1), (r.max.x, 2)];
        let mut ys = vec![(r.min.y, 0), (r.center().y, 1), (r.max.y, 2)];
        for (i, s) in self.shapes.iter().enumerate() {
            if skip.contains(&i) || self.editing == Some(i) {
                continue;
            }
            let r = s.outer_bounds();
            if !r.is_finite() {
                continue;
            }
            xs.extend([(r.min.x, 0), (r.center().x, 1), (r.max.x, 2)]);
            ys.extend([(r.min.y, 0), (r.center().y, 1), (r.max.y, 2)]);
        }
        // A box being drawn isn't pulled flat onto the lines it starts on.
        if let Some(a) = self.drag_start.filter(|_| self.tool.can().is_some_and(|c| c.drawn == Drawn::Across)) {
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
        let area = self.area();
        let sign = |v: f32, from: f32, end: f32| if v < 0.0 || (v <= out + 0.01 && from + out + 0.01 >= end) { -1.0 } else { 1.0 };
        let (way, t) = if square {
            (vec2(sign(d.x, from.x, area.max.x), sign(d.y, from.y, area.max.y)), d.x.abs().max(d.y.abs()))
        } else {
            use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_4};
            const H: f32 = FRAC_1_SQRT_2;
            let ways = [vec2(1.0, 0.0), vec2(H, H), vec2(0.0, 1.0), vec2(-H, H), vec2(-1.0, 0.0), vec2(-H, -H), vec2(0.0, -1.0), vec2(H, -H)];
            let way = ways[((d.angle() / FRAC_PI_4).round() as i32).rem_euclid(8) as usize];
            (way, d.dot(way))
        };
        let room = |from: f32, way: f32, start: f32, end: f32| if way == 0.0 { f32::INFINITY } else { ((if way > 0.0 { end } else { start }) - from) / way };
        let t = t.min(room(from.x, way.x, area.min.x, area.max.x)).min(room(from.y, way.y, area.min.y, area.max.y)).max(0.0);
        let t = self.snap_along((from, way, t), 0.0, way * out, [None; 2], skip, tol, alt);
        from + way * t
    }

    /// The box the selection's grips sit on, and its turn: a single turnable shape's own (turned)
    /// box, else the box around everything selected.
    fn sel_frame(&self) -> Option<(Rect, f32)> {
        if self.selected.len() == 1 {
            if let Some(f) = self.shapes.get(self.selected[0]).and_then(Shape::frame) {
                return Some(f);
            }
        }
        self.selection_bounds().filter(|r| r.is_finite()).map(|r| (r, 0.0))
    }

    /// The one selected line or arrow: its place in the drawing order and its points.
    fn one_line(&self) -> Option<(usize, Vec<Pos2>)> {
        match self.selected[..] {
            [i] => Some((i, self.shapes.get(i)?.line()?.to_vec())),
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
        if let Some(points) = self.shapes[i].line_mut() {
            points.insert(n + 1, at);
        }
        self.sel_snapped = false;
    }

    fn remove_bend(&mut self) {
        let (Some((i, _)), Some(k)) = (self.one_line(), self.menu_at.and_then(|p| self.bend_at(p))) else { return };
        self.snapshot();
        if let Some(points) = self.shapes[i].line_mut() {
            points.remove(k + 1);
        }
        self.sel_snapped = false;
    }

    /// The grips of the selection, on screen: the ends and bends of a single line or arrow, else the
    /// corners and sides of the selection's box (corners only for those that keep their
    /// proportions), and the turning grip above it.
    fn handles(&self, to_screen: &dyn Fn(Pos2) -> Pos2) -> Vec<(Handle, Pos2)> {
        if self.tool != Tool::Select || self.selected.is_empty() || self.typing.is_some() {
            return Vec::new();
        }
        if let Some((_, pts)) = self.one_line() {
            return pts.into_iter().enumerate().map(|(i, p)| (Handle::Point(i), to_screen(p))).collect();
        }
        let Some((r, angle)) = self.sel_frame() else { return Vec::new() };
        let corners_only = keep_proportions(&self.selected, &self.shapes);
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
        if self.selected.len() > 1 || self.shapes.get(self.selected[0]).is_none_or(|s| s.can().turns) {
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
                let ob = sel.iter().filter_map(|&i| orig.get(i)).map(Shape::outer_bounds).reduce(|a, b| a.union(b));
                let d = match ob {
                    Some(r) if r.is_finite() => d0 + self.snap_rect(r.translate(d0), &sel, tol, alt),
                    _ => d0,
                };
                for &i in &sel {
                    if let (Some(s), Some(o)) = (self.shapes.get_mut(i), orig.get(i)) {
                        *s = o.clone();
                        s.shift(d);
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
                        s.rotate(center, d);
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
                let only_text = keep_proportions(&sel, &orig);
                if (only_text || keep_shape) && sx != 0 && sy != 0 && from.height() > 0.5 {
                    let (least, most) = grows(only_text, &sel, &orig);
                    let k = ((max.y - min.y) / from.height()).abs().max(least).min(most);
                    let w = from.width() * k;
                    let h = from.height() * k;
                    if sx < 0 { min.x = max.x - w } else { max.x = min.x + w }
                    if sy < 0 { min.y = max.y - h } else { max.y = min.y + h }
                }
                let local = Rect::from_two_pos(min, max);
                let to = Rect::from_center_size(from.center() + rot(local.center() - from.center(), angle), local.size());
                for &i in &sel {
                    if let (Some(s), Some(o)) = (self.shapes.get_mut(i), orig.get(i)) {
                        *s = o.clone();
                        s.set_frame(from, to);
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
                let pad = sel.iter().filter_map(|&i| orig.get(i)).map(Shape::outer_bounds).reduce(|a, b| a.union(b)).filter(|r| r.is_finite()).map(|o| (from.min - o.min, o.max - from.max)).unwrap_or_default();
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
                let only_text = keep_proportions(&sel, &orig);
                let to = if (only_text || keep_shape) && sx != 0 && sy != 0 && from.height() > 0.5 {
                    // From the corner that stays, by its height.
                    let stays = pos2(if sx < 0 { max.x } else { min.x }, if sy < 0 { max.y } else { min.y });
                    let way = vec2(sx as f32 * from.width() / from.height(), sy as f32);
                    let (least, most) = grows(only_text, &sel, &orig);
                    let (least, most) = (least * from.height(), most * from.height());
                    let t = (max.y - min.y).abs().max(least).min(most);
                    let out = vec2(if sx < 0 { -pad.0.x } else { pad.1.x }, if sy < 0 { -pad.0.y } else { pad.1.y });
                    let t = self.snap_along((stays, way, t), least, out, [mx[0].1, my[0].1], &sel, tol, alt).min(most);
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
                        s.remap(from, to);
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
                    if let Some(point) = self.shapes[s].line_mut().and_then(|points| points.get_mut(i)) {
                        *point = q;
                    }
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
                    self.steps.add(orig, self.step);
                    self.sel_snapped = false;
                }
            }
            Some(SelDrag::Marquee { a, b }) => {
                let r = Rect::from_two_pos(a, b);
                if r.width() > min_size || r.height() > min_size {
                    for (i, s) in self.shapes.iter().enumerate() {
                        let sb = s.bounds();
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

    /// (A drag that is still held is a step of its own before that. What is changed on the selection after it is one too.)
    fn snapshot(&mut self) {
        self.end_select_drag(f32::INFINITY);
        self.steps.add(self.shapes.clone(), self.step);
        self.sel_snapped = false;
    }

    fn state(&mut self) -> State {
        (self.base.clone(), std::mem::take(&mut self.shapes), self.step)
    }

    fn undo(&mut self) {
        self.commit_typing();
        self.end_select_drag(f32::INFINITY);
        self.drop_selection();
        if self.steps.can_undo() {
            let now = self.state();
            let before = self.steps.undo(now);
            self.go_to(before);
        }
    }

    fn redo(&mut self) {
        // (A new text goes on being typed.)
        if self.editing.is_some() {
            self.commit_typing();
        }
        self.end_select_drag(f32::INFINITY);
        self.drop_selection();
        if self.steps.can_redo() {
            let now = self.state();
            let after = self.steps.redo(now);
            self.go_to(after);
        }
    }

    fn go_to(&mut self, (base, shapes, step): State) {
        self.show_base(base);
        (self.shapes, self.step) = (shapes, step);
        // (An undone blur is taken back in a new picture that looks as the saved one.)
        if self.steps.is_saved() {
            self.last = (Arc::downgrade(&self.base), self.shapes.clone());
        }
    }

    /// The picture is changed, after `snapshot`: only in this area, or (None) all of it.
    fn new_base(&mut self, base: Arc<RgbaImage>, area: Option<Area>) {
        self.steps.changes(&self.base, area);
        self.show_base(base);
    }

    /// Another picture under the shapes. The adjustments start again from this one: they would
    /// bring the old one back, with what was redacted in it.
    fn show_base(&mut self, base: Arc<RgbaImage>) {
        // (Cut or turned: all of it is shown again.)
        if self.base.dimensions() != base.dimensions() {
            self.look.show_all();
        }
        self.base = base;
        (self.adjusting, self.sliding) = (None, None);
    }

    /// The finished picture with every shape drawn in.
    pub fn flatten(&self) -> RgbaImage {
        let (base, from) = self.keep(&self.base);
        if from == Vec2::ZERO {
            return render(base.into_owned(), &self.shapes);
        }
        let mut shapes = self.shapes.clone();
        shapes.iter_mut().for_each(|s| s.shift(-from));
        render(base.into_owned(), &shapes)
    }

    /// The part to be drawn on, in whole pixels of the picture.
    fn area(&self) -> Rect {
        let all = Rect::from_min_size(Pos2::ZERO, vec2(self.base.width() as f32, self.base.height() as f32));
        self.part.map_or(all, |part| Rect::from_min_max(part.min.round(), part.max.round()).intersect(all))
    }

    /// What stays of this picture when it's finished, and where that begins.
    fn keep<'a>(&self, img: &'a RgbaImage) -> (Cow<'a, RgbaImage>, Vec2) {
        if self.part.is_none() {
            return (Cow::Borrowed(img), Vec2::ZERO);
        }
        let r = self.area();
        let cut = crate::shrink::cut(img, (r.min.x as u32, r.min.y as u32, r.width() as u32, r.height() as u32));
        (Cow::Owned(cut), r.min.to_vec2())
    }

    fn commit(&mut self, shape: Shape) {
        self.snapshot();
        self.shapes.push(shape);
    }

    /// The whole pixels that a tool changes from `a` to `b`: a cut goes to the nearest ones, the others
    /// take each pixel that was touched, so nothing that should be hidden stays at an edge.
    fn pixels(&self, tool: Tool, a: Pos2, b: Pos2) -> Rect {
        let area = self.area();
        let r = Rect::from_two_pos(a, b);
        let r = if tool == Tool::Crop {
            Rect::from_min_max(r.min.round(), r.max.round())
        } else {
            // (What is off by less than this is only the arithmetic.)
            const NONE: f32 = 0.01;
            Rect::from_min_max(pos2((r.min.x + NONE).floor(), (r.min.y + NONE).floor()), pos2((r.max.x - NONE).ceil(), (r.max.y - NONE).ceil()))
        };
        r.intersect(area)
    }

    /// A tool that changes the picture itself, from `a` to `b`.
    fn raster_op(&mut self, tool: Tool, a: Pos2, b: Pos2) {
        let (r, drawn) = (self.pixels(tool, a, b), Rect::from_two_pos(a, b));
        if drawn.width() < self.slip() || drawn.height() < self.slip() || !r.is_positive() {
            return;
        }
        // (A crop to the whole picture changes nothing.)
        if tool == Tool::Crop && self.shapes.is_empty() && (r.width() as u32, r.height() as u32) == self.base.dimensions() {
            return;
        }
        if let Does::Change(change) = tool.info().does {
            self.snapshot();
            change(self, (r.min.x as u32, r.min.y as u32, r.width() as u32, r.height() as u32));
        }
    }

    /// (A step of its own, or undo takes the drawing before it too.)
    fn restart_steps(&mut self) {
        if self.step.next != 1 {
            self.snapshot();
            self.step.restart();
        }
    }

    /// Draws the shapes in first, so nothing drawn is lost, then cuts.
    fn crop(&mut self, area: Area) {
        let flat = render(RgbaImage::clone(&self.base), &self.shapes);
        self.new_base(Arc::new(crate::shrink::cut(&flat, area)), None);
        self.shapes.clear();
        self.drop_selection();
    }

    /// Solid black over the area: the pixels underneath are replaced, not hidden.
    fn redact(&mut self, area: Area) {
        self.change_area(area, |part| RgbaImage::from_pixel(part.width(), part.height(), image::Rgba([0, 0, 0, 255])));
    }

    /// (How long a text was can still be seen. Redact leaves nothing at all.)
    fn blur(&mut self, area: Area) {
        self.change_area(area, hide::blur);
    }

    fn pixelate(&mut self, area: Area) {
        self.change_area(area, hide::pixelate);
    }

    fn change_area(&mut self, area: Area, change: impl FnOnce(&RgbaImage) -> RgbaImage) {
        let done = change(&crate::shrink::cut(&self.base, area));
        let mut img = (*self.base).clone();
        crate::shrink::put(&mut img, &done, (area.0, area.1));
        self.new_base(Arc::new(img), Some(area));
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
                Some(old) => match (old.frame(), old.pivot()) {
                    (Some((_, angle)), Some(was)) if angle != 0.0 => {
                        let by = text_rect(pos, &text, self.style.size).center() - was;
                        (pos + rot(by, angle) - by, angle)
                    }
                    _ => (pos, 0.0),
                },
                None => (pos, 0.0),
            };
            let mut new = self.text(pos, text.clone());
            new.place = Place::Spot { pos, angle };
            match editing {
                Some(i) if self.shapes.get(i).is_some_and(|s| s.words().is_some()) => {
                    // (What a text doesn't show stays as it was, so it isn't a change.)
                    new.style = Style { color: new.style.color, size: new.style.size, back: new.style.back, ..self.shapes[i].style };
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

    /// What the tool draws from `a` to `b`.
    fn make(&self, a: Pos2, b: Pos2) -> Option<Shape> {
        self.tool.draws().filter(|k| k.can().drawn != Drawn::Click).map(|kind| Shape::new(kind, a, b, self.style))
    }

    fn text(&self, pos: Pos2, text: String) -> Shape {
        Shape::new(Kind::Text(text), pos, pos, self.style)
    }

    /// For previews (pictures of the app): a few drawn things, two of them selected.
    pub fn preview_drawing(&mut self) {
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let c = Pos2::new(w * 0.35, h * 0.45);
        let style = |color| Style { color, width: 6.0, fill: false, size: (h * 0.05).max(20.0), back: false };
        let (d, at) = (vec2(w * 0.12, h * 0.08), c + vec2(w * 0.2, -h * 0.03));
        let mut turned = Shape::new(Kind::Rect, c - d, c + d, style(COLORS[0]));
        turned.rotate(c, 0.35);
        self.shapes.push(turned);
        self.shapes.push(Shape::new(Kind::Text("Turned and lined up".into()), at, at, style(COLORS[2])));
        self.shapes.push(Shape::new(Kind::Arrow, c + vec2(-w * 0.25, h * 0.25), c + vec2(-w * 0.13, h * 0.1), style(COLORS[4])));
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

fn screen_rect(r: Rect, to_screen: &dyn Fn(Pos2) -> Pos2) -> Rect {
    Rect::from_two_pos(to_screen(r.min), to_screen(r.max))
}

// ------------------------------------------------------------ keys and the pointer

impl Editor {
    /// A key pressed; `typing`: a text box has the keys, and only saving and closing work.
    /// `pasted` is text copied in another program. Returns whether the key was the editor's, and
    /// what was chosen with it.
    fn key(&mut self, k: &Keystroke, typing: bool, pasted: Option<String>) -> (bool, Option<Outcome>) {
        let held = k.modifiers.shift;
        // Ctrl+Alt is AltGr: it types characters.
        let ctrl = k.modifiers.control && !k.modifiers.alt;
        let key = k.key.as_str();
        // Save and close work even while a text is typed (it's put in first).
        match key {
            "s" if ctrl && held => return (true, Some(Outcome::SaveOnly(self.finish()))),
            "s" if ctrl => return (true, Some(Outcome::Done(self.finish()))),
            "w" if ctrl => return (true, Some(Outcome::Close)),
            _ if ctrl && zoom::Key::of(key).is_some_and(|z| self.zoom_key(z)) => return (true, None),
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
            _ if nudge != Vec2::ZERO && !self.selected.is_empty() => self.edit_selected(|s| s.shift(nudge)),
            _ if self.ready_text().is_some() => return (false, None),
            _ => match Tool::ALL.into_iter().find(|t| !k.modifiers.alt && t.info().key.eq_ignore_ascii_case(key)) {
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
            [i] => self.shapes.get(i)?.words(),
            _ => None,
        }
    }

    /// The one selected text, when letters typed now go on at its end.
    fn ready_text(&self) -> Option<usize> {
        (self.tool == Tool::Select && self.typing.is_none() && self.one_text().is_some()).then(|| self.selected[0])
    }

    /// A key that isn't typed text goes to the editor. Returns whether it was for it.
    fn take_key(&mut self, KeyDownEvent { keystroke: k, is_held, .. }: &KeyDownEvent, typing: bool, cx: &mut Context<Self>) -> bool {
        if k.key == "escape" && close_popup(cx) {
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        // (A drawing that isn't on the clipboard yet was copied last: `paste` has it.)
        let pasted = if !typing && k.key == "v" && k.modifiers.control && COPYING.load(Ordering::SeqCst) == 0 { cx.read_from_clipboard().and_then(|c| c.text()) } else { None };
        let (used, out) = self.key(k, typing, pasted);
        // (One press saves or closes once.)
        if let Some(out) = out.filter(|_| !is_held) {
            cx.emit(out);
        }
        if used {
            cx.stop_propagation();
            cx.notify();
        }
        used
    }

    /// The pointer on the canvas: a press that moves is a drag, one that doesn't a click.
    fn touch(&mut self, t: Touch) {
        self.guide_lines.clear();
        self.pointer = Some(t.at);
        if t.press == Press::Down {
            // What's pressed stays under the pointer.
            self.look.stay();
        }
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
            (Press::Down | Press::Drag, MouseButton::Middle) => self.look.move_with(Some(t.at)),
            (Press::Up, MouseButton::Middle) => self.look.move_with(None),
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
        let on = |i: &usize| self.shapes.get(*i).is_some_and(|s| s.words().is_some() && s.hit(p, self.tol()) > 0);
        self.selected.iter().copied().find(on).or_else(|| (0..self.shapes.len()).rev().find(on))
    }

    /// What's drawn lines up as it's drawn (the pen draws freely).
    fn snaps(&self) -> bool {
        self.tool.can().is_some_and(|c| matches!(c.drawn, Drawn::Across | Drawn::Along))
    }

    /// A drag began at `p`: drawing, or dragging with Select.
    fn begin_drag(&mut self, p: Pos2, mods: Modifiers) {
        self.commit_typing();
        let a = self.to_img(p);
        if self.tool != Tool::Select {
            let a = if self.snaps() { self.snap_point(a, &[], self.catch(), mods.alt) } else { a };
            // (The other end isn't held by what the start is on.)
            self.start_on = std::mem::take(&mut self.held).map(|h| h.is_some());
            self.guide_lines.clear();
            self.drag_start = Some(a);
            self.live = self.make(a, a);
            self.hand = self.live.as_ref().filter(|s| s.can().drawn == Drawn::Freely).map(|_| Hand::new(a, 1.0 / self.look.view.1));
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
        // (Also when another tool was chosen meanwhile.)
        if let Some(mut hand) = self.hand.take() {
            if mods.shift {
                // (Its own way: no line holds it.)
                hand.straight(|from| self.straight(from, b, false, 0.0, &[], 0.0, true));
            } else {
                hand.go(b, 1.0 / self.look.view.1);
            }
            self.live.iter_mut().for_each(|s| s.place = Place::Way(hand.way()));
            self.hand = Some(hand);
        } else {
            let (a, b) = if self.snaps() { self.line_up(a, b, mods) } else { (a, b) };
            self.live = self.make(a, b);
        }
    }

    /// Both ends of what's drawn from `a` to `b`, on the guidelines near them: a box with its
    /// outside, as it's drawn. Shift: a straight line, a square or a circle.
    fn line_up(&mut self, a: Pos2, b: Pos2, mods: Modifiers) -> (Pos2, Pos2) {
        let across = self.tool.can().is_some_and(|c| c.drawn == Drawn::Across);
        let half = self.make(a, b).filter(|_| across).map_or(0.0, |s| s.line_pad());
        let back = |a: f32, b: f32, end: f32| if b < a || (b == a && a >= end) { -half } else { half };
        let end = self.area().max;
        let out = vec2(back(a.x, b.x, end.x), back(a.y, b.y, end.y));
        let a = a + vec2(if self.start_on[0] { out.x } else { 0.0 }, if self.start_on[1] { out.y } else { 0.0 });
        if mods.shift {
            return (a, self.straight(a, b, across, half, &[], self.catch(), mods.alt));
        }
        (a, self.snap_point(b + out, &[], self.catch(), mods.alt) - out)
    }

    fn end_drag(&mut self, p: Pos2) {
        let live = self.live.take();
        self.hand = None;
        // (Also when another tool was chosen meanwhile, or its frame would go on following the pointer.)
        let from = self.drag_start.take();
        if self.tool == Tool::Select {
            self.end_select_drag(3.0 / self.look.view.1);
        } else if let Some(a) = from {
            let b = self.to_img(p);
            if self.tool.changes() {
                self.raster_op(self.tool, a, b);
            } else if let Some(shape) = live {
                if a.distance(b) > self.slip() || shape.can().drawn == Drawn::Freely {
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
                Some(i) if self.shapes[i].hit(at, self.tol()) < 2 => self.text_at(at).or(Some(i)),
                on => on,
            },
            _ => self.hit_at(at, self.tol()),
        };
        let is_text = |e: &Editor, i: usize| e.shapes.get(i).is_some_and(|s| s.words().is_some());
        match self.tool.info().does {
            Does::Pick => match hit {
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
            Does::Draw(Kind::Text(_)) => match hit {
                // A click on a text that's there: retype it.
                Some(i) if is_text(self, i) => self.edit_text(i),
                _ => {
                    let at = self.snap_point(at, &[], self.catch(), mods.alt);
                    // What is chosen now is for the new text, not for the one before it.
                    self.selected.clear();
                    self.sel_snapped = false;
                    self.typing = Some((at, String::new()));
                }
            },
            Does::Draw(Kind::Step { .. }) => {
                let at = self.snap_point(at, &[], self.catch(), mods.alt);
                let Numbering { series, next } = self.step;
                self.commit(Shape::new(Kind::Step { series, n: next }, at, at, self.style));
                self.step.next += 1;
            }
            Does::Draw(kind) if kind.can().drawn == Drawn::Click => {
                let at = self.snap_point(at, &[], self.catch(), mods.alt);
                self.commit(Shape::new(kind, at, at, self.style));
            }
            // A click (not a drag) on something drawn picks it.
            Does::Draw(_) => {
                if let Some(i) = hit {
                    self.set_tool(Tool::Select);
                    self.selected = vec![i];
                    self.sel_snapped = false;
                }
            }
            Does::Change(_) => {}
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
        if self.look.moving() {
            return Some(CursorStyle::ClosedHand);
        }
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

    /// The same for a colour or size to draw with, which is kept for the next picture.
    fn styles<T: 'static>(cx: &Context<Self>, f: impl Fn(&mut Self, T) + 'static) -> impl Fn(T, &mut Window, &mut App) + 'static {
        let ed = cx.entity();
        move |v, _, cx| {
            ed.update(cx, |e, cx| {
                f(e, v);
                e.style_chosen(cx);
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

    /// The buttons of these tools. `short`: only the sign on each, its name and key are in the tip.
    pub(crate) fn tool_buttons(&self, cx: &Context<Self>, which: impl Fn(Tool) -> bool, short: bool) -> gpui::Div {
        let tools = Tool::ALL.into_iter().filter(|t| which(*t)).map(|t| {
            let b = btn(t.info().label).choice(self.tool == t).click(Self::act(cx, move |e| e.set_tool(t)));
            if short { b.tip(format!("{}. {}", split(t.info().label).1, t.tip())).sign(move |b, r, c| t.sign(b, r, c)) } else { b.tip(t.tip()) }
        });
        wrap().flex_none().gap_x(px(SPACE_XS)).children(tools)
    }

    /// The tools, and the guides switch.
    fn tools(&self, cx: &Context<Self>) -> gpui::Div {
        let guides = btn("\u{E80A} Guides")
            .choice(self.guides)
            .tip("Guidelines: what you place or move lines up with the other things and with the picture's edges and middle. Hold Alt to place freely.")
            .click(Self::say(cx, |e| {
                e.guides = !e.guides;
                Outcome::Remember
            }));
        self.tool_buttons(cx, |_| true, false).child(split_line()).child(guides)
    }

    /// The colour of what's selected (of the first one), else of what's drawn next.
    fn color_now(&self) -> Color32 {
        self.selected.first().and_then(|&i| self.shapes.get(i)).map_or(self.style.color, |s| s.style.color)
    }

    fn set_color(&mut self, c: Color32) {
        self.style.color = c;
        self.edit_selected(|s| s.style.color = c);
    }

    /// Colour and size, for what's selected, else for what's drawn next; the adjustments and undo.
    fn options(&self, cx: &Context<Self>) -> gpui::Div {
        let adjust = Self::act(cx, |e| {
            e.adjust_open = !e.adjust_open;
            e.adjusting = None;
        });
        wrap()
            .flex_none()
            .children(self.color_buttons(cx))
            .child(split_line())
            .children(self.style_sliders(cx))
            .child(split_line())
            .child(btn("🎚 Adjust").choice(self.adjust_open).tip("Light, contrast, colour, warmth, sharpness, turning and the background").click(adjust))
            .children(self.undo_steps(cx, false))
    }

    fn undo_steps(&self, cx: &Context<Self>, short: bool) -> [Btn; 2] {
        let step = |label: &'static str, sign: &'static str, keys: &str, on: bool, f: fn(&mut Self)| {
            let b = btn(label).enabled(on).click(Self::act(cx, f));
            if short { b.tip(format!("{}. Shortcut: {keys}", split(label).1)).sign(move |b, r, c| b.icon(r.center(), sign, r.height(), c)) } else { b.tip(keys.to_string()) }
        };
        [step("↶ Undo", "↩", "Ctrl+Z", self.steps.can_undo(), Self::undo), step("↷ Redo", "↪", "Ctrl+Y", self.steps.can_redo(), Self::redo)]
    }

    /// Undo and redo, `short` as for the tools.
    pub(crate) fn undo_buttons(&self, cx: &Context<Self>, short: bool) -> gpui::Div {
        row().flex_none().gap(px(SPACE_XS)).children(self.undo_steps(cx, short))
    }

    /// The colours, on one line.
    pub(crate) fn colors(&self, cx: &Context<Self>) -> gpui::Div {
        row().flex_none().children(self.color_buttons(cx))
    }

    /// Size, line and filling, on one line.
    pub(crate) fn style_controls(&self, cx: &Context<Self>) -> gpui::Div {
        row().flex_none().children(self.style_sliders(cx))
    }

    fn color_buttons(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let colors = COLORS.iter().enumerate().map(|(i, &c)| {
            // Round, the one in use ringed.
            let (on, set) = (self.color_now() == c, Self::styles(cx, move |e, ()| e.set_color(c)));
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
                        set((), w, cx);
                    }
                },
            )).into_any_element()
        });
        // The rainbow circle: every colour, opacity, typed colours, recent and favourites.
        let kept = crate::colorpick::Kept { recent: self.recent_colors.clone(), favorites: self.favorite_colors.clone() };
        let keep = cx.processor(|e, (recent, favorites), _, cx| {
            (e.recent_colors, e.favorite_colors) = (recent, favorites);
            cx.emit(Outcome::Remember);
            cx.notify();
        });
        let more = crate::colorpick::button("editor-colour", self.color_now(), kept, Self::styles(cx, Self::set_color), move |r, f, w, cx| keep((r, f), w, cx));
        colors.chain([more.into_any_element()]).collect()
    }

    /// What can be set of what's selected, else of what's drawn next.
    fn style_sliders(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let picked: Vec<&Shape> = self.selected.iter().filter_map(|&i| self.shapes.get(i)).collect();
        let has_sel = !picked.is_empty();
        let mut line = Vec::new();
        let slider = |name: &'static str, v: f32, sizes: RangeInclusive<f32>, set: fn(&mut Editor, f32)| {
            let (lo, hi) = (f64::from(*sizes.start()), f64::from(*sizes.end()));
            row().flex_none().child(name).child(num(name, v as f64, lo..=hi, Self::styles(cx, move |e, v: f64| set(e, v as f32))).step(0.1).bare(100.0))
        };
        // The controls of what's selected, with the first one's value, else of what the tool draws.
        let drawn = self.tool.draws().or(self.typing.is_some().then(|| Kind::Text(String::new()))).filter(|_| !has_sel).map(|k| (k.can(), self.style));
        let shown = |has: fn(&Can) -> bool| picked.iter().map(|s| (s.can(), s.style)).chain(drawn).find(|(can, _)| has(can)).map(|x| x.1);
        if let Some(Style { size, .. }) = shown(|c| c.size.is_some()) {
            line.push(slider("Size", size, TEXT_SIZES, |e, v| {
                e.style.size = v;
                e.edit_selected(|s| if s.can().size.is_some() { s.style.size = v });
            }).into_any_element());
        }
        if let Some(Style { width, .. }) = shown(|c| c.width) {
            line.push(slider("Line", width, LINE_WIDTHS, |e, v| {
                e.style.width = v;
                e.edit_selected(|s| if s.can().width { s.style.width = v });
            }).into_any_element());
        }
        if let Some(Style { fill, .. }) = shown(|c| c.fill) {
            let set = Self::set(cx, |e, v| {
                e.style.fill = v;
                e.edit_selected(|s| if s.can().fill { s.style.fill = v });
            });
            line.push(check("filled", fill, "Filled", set).into_any_element());
        }
        if let Some(Style { back, .. }) = shown(|c| c.back) {
            let set = Self::styles(cx, |e, v| {
                e.style.back = v;
                e.edit_selected(|s| if s.can().back { s.style.back = v });
            });
            line.push(check("text-back", back, "Background", set).tip("Behind the text, light or dark by itself, so that it is easy to read").into_any_element());
        }
        if self.tool == Tool::Step && !has_sel {
            line.extend([weak(format!("next: {}", self.step.next)).into_any_element(), btn("restart at 1").small().click(Self::act(cx, |e| e.restart_steps())).into_any_element()]);
        }
        line
    }

    /// The adjustments as the sliders show them.
    fn levels(&self) -> Adjust {
        self.sliding.or(self.adjusting.as_ref().map(|x| x.1)).unwrap_or_default()
    }

    /// A slider was let go: the picture changes.
    fn apply_levels(&mut self) {
        let Some(a) = self.sliding.take() else { return };
        if self.adjusting.as_ref().map_or(Adjust::default(), |x| x.1) == a {
            return;
        }
        if self.adjusting.is_none() {
            self.snapshot();
        }
        let (orig, set) = self.adjusting.get_or_insert_with(|| (self.base.clone(), a));
        *set = a;
        let base = if a.is_none() { orig.clone() } else { Arc::new(adjust(orig, &a)) };
        self.steps.changes(&self.base, None);
        self.base = base;
        // (Saved with the panel open: this is a new change, and no new step.)
        self.steps.touched();
    }

    /// Turn or mirror the picture. Drawings are turned with it: drawn in first.
    fn turn_picture(&mut self, t: crate::photo_edit::Turn) {
        self.commit_typing();
        self.snapshot();
        let mut recipe = crate::photo_edit::Recipe::default();
        recipe.turn(t);
        self.new_base(Arc::new(recipe.apply(render(RgbaImage::clone(&self.base), &self.shapes))), None);
        self.shapes.clear();
        self.drop_selection();
    }

    fn remove_background(&mut self, model: PathBuf, gpu: bool, cx: &mut Context<Self>) {
        self.removing = true;
        self.note = None;
        let base = self.base.clone();
        let with = model.clone();
        let work = faults::background(cx.background_executor(), Code::Action, {
            let base = base.clone();
            move || crate::bgremove::remove(&base, &with, gpu)
        });
        cx.spawn(async move |this, cx| {
            let done = work.await.unwrap_or_else(|| Err(Code::Action.what().into()));
            let _ = this.update(cx, |e, cx| {
                e.removing = false;
                let failed = match done {
                    // The picture itself was changed meanwhile: once more, as it is now. (Undone, it's the same again.)
                    Ok(_) if e.base != base => return e.remove_background(model, gpu, cx),
                    Ok(img) => {
                        e.snapshot();
                        e.new_base(Arc::new(img), None);
                        None
                    }
                    Err(m) => Some(faults::noted(Code::Action, &m)),
                };
                match failed {
                    // (The note stands in that panel.)
                    Some(why) if !e.adjust_open => faults::say(why),
                    why => e.note = why,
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
            ("💾 Save", "Save your edit as a new picture. The original stays as it is (Ctrl+S)")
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
            .child(btn("Copy").tip("Ctrl+C").click(Self::say(cx, |e| Outcome::Copy(e.finish()))))
            .child(btn("Upload").click(Self::say(cx, |e| Outcome::Upload(e.finish()))))
            .children(crate::sys::can_have(crate::sys::Depends::Pin).then(|| btn(crate::sys::Depends::Pin.name()).click(Self::say(cx, |e| Outcome::Pin(e.finish())))))
            .child(btn("Close").tip("Ctrl+W").click(Self::say(cx, |_| Outcome::Close)))
            .child(weak(format!("{} × {}", self.base.width(), self.base.height())))
            // (As wide with every number, so nothing moves.)
            .child(weak(self.look.percent()).id("shown-size").min_w(px(44.0)).tip(zoom::tip("the middle button")))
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

    /// How large a text's letters are while it's typed (screen points).
    fn typed_size(&self) -> f32 {
        (self.style.size * self.look.view.1).max(12.0)
    }

    /// The text being typed, its letters exactly where they'll stay. It's there, but not shown,
    /// for a selected text too: the first letter typed then goes straight into it, also one made
    /// with an accent key or an input method.
    fn typing_box(&self, focus: &FocusHandle, window: &Window, cx: &Context<Self>) -> Option<impl IntoElement> {
        let ready = self.ready_text().and_then(|i| self.shapes.get(i));
        let (pos, t) = match (&self.typing, ready) {
            (Some((pos, t)), _) => (pos, t),
            (None, Some(Shape { kind: Kind::Text(text), place: Place::Spot { pos, .. }, .. })) => (pos, text),
            _ => return None,
        };
        let hidden = self.typing.is_none().then(|| gpui::ContentMask { bounds: gpui::Bounds::default() });
        let size = self.typed_size();
        let at = self.to_screen(*pos) + vec2(0.0, lift(window, t, size, (size * 1.3).round()));
        const HINT: &str = "Type, then Enter";
        let shown = if t.is_empty() { HINT } else { t };
        let wide = ((shown.chars().count() as f32 + 4.0) * size * 0.6).max(160.0).min((self.look.canvas.right() - at.x).max(40.0));
        let change = Self::set(cx, |e, t| {
            if let Some(i) = e.ready_text() {
                e.edit_text(i);
            }
            if let Some(typing) = &mut e.typing {
                typing.1 = t;
            }
        });
        let text = field(format!("editor-text-{}", self.typed), t.clone(), change).bare().focus(focus).width(wide).font_size(size).color(self.style.color).hint(HINT);
        // (The hint is read on it. Typed text shows as it will be, on the picture.)
        let text = Self::looks(div(), cx).w(px(wide)).occlude().when(t.is_empty(), |d| d.bg(pal().field)).child(text);
        // Put there by hand: laid out with the rest, it would go to the nearest whole point.
        let put = move |_, window: &mut Window, cx: &mut App| {
            let mut text = text.into_any_element();
            window.with_content_mask(hidden, |window| text.prepaint_as_root(at.into(), gpui::AvailableSpace::min_size(), window, cx));
            text
        };
        Some(gpui::canvas(put, move |_, mut text, window, cx| window.with_content_mask(hidden, |window| text.paint(window, cx))).absolute().inset_0())
    }

    fn paint(&mut self, b: &mut Brush, canvas: Rect, over: bool) {
        let before = self.look.view;
        // While the button is down the picture stays where it is, whatever happens around it.
        if self.press.is_none() {
            self.place(canvas, b.window.scale_factor());
        }
        if self.look.view != before {
            // The picture moved: the typed text and the cursor follow.
            b.window.request_animation_frame();
        }
        if !over {
            self.pointer = None;
        }
        b.fill(canvas, ROUND_SMALL, Color32::from_gray(18));
        b.clip(canvas, |b| self.paint_inside(b));
    }

    fn paint_inside(&mut self, b: &mut Brush) {
        if let Some((base, pic)) = &self.tex {
            self.look.paint(b, base, pic);
        }
        let accent = pal().accent;
        let (img_rect, scale) = self.look.view;
        let to_screen = |p: Pos2| self.to_screen(p);
        // Behind what's drawn, so the edges that meet on a line stay in sight.
        self.paint_guides(b);
        let draw = |b: &mut Brush| {
            let there = self.shapes.iter().enumerate().filter(|(i, _)| self.editing != Some(*i)).map(|(_, s)| s);
            for s in there.chain(&self.live) {
                s.draw(&mut Screen { b, origin: img_rect.min, scale });
            }
        };
        match self.part {
            Some(_) => b.clip(screen_rect(self.area(), &to_screen), draw),
            None => draw(b),
        }
        // What is typed has its background already, as large as its letters are shown.
        if let Some((pos, t)) = self.typing.as_ref().filter(|(_, t)| self.style.back && !t.trim().is_empty()) {
            let mut text = self.text(*pos, t.clone());
            text.style.size = self.typed_size() / scale;
            text.draw_back(&mut Screen { b, origin: img_rect.min, scale });
        }
        // Area tools show the area being chosen.
        if let (true, Some(a), Some(p)) = (self.tool.changes(), self.drag_start, self.pointer) {
            let r = screen_rect(self.pixels(self.tool, a, self.to_img(p)), &to_screen);
            b.edge(r.expand(1.5), 0.0, 1.5, Color32::WHITE);
            b.edge(r.expand(2.5), 0.0, 1.0, Color32::BLACK);
        }

        // What's under the pointer, the selection with its grips, the box being dragged and the
        // guidelines. Outlines follow a turned shape.
        let outline = |s: &Shape| s.outline(s.can().outline / scale).map(to_screen);
        if self.tool == Tool::Select && self.sel_drag.is_none() {
            if let Some(i) = self.pointer.and_then(|p| self.hit_at(self.to_img(p), self.tol())).filter(|i| !self.selected.contains(i)) {
                b.path(&outline(&self.shapes[i]), true, 1.0, accent.gamma_multiply(0.7));
            }
        }
        for s in self.selected.iter().filter(|i| self.editing != Some(**i)).filter_map(|&i| self.shapes.get(i)) {
            b.dashed_in(self.look.canvas, &outline(s), 1.5, 5.0, 3.0, accent);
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
        let Rect { min: start, max: end } = screen_rect(self.area(), &|p| self.to_screen(p));
        for g in &self.guide_lines {
            let (from, to) = match *g {
                Guide::V(x) => {
                    let x = on_pixel(self.to_screen(pos2(x, 0.0)).x);
                    (pos2(x, start.y), pos2(x, end.y))
                }
                Guide::H(y) => {
                    let y = on_pixel(self.to_screen(pos2(0.0, y)).y);
                    (pos2(start.x, y), pos2(end.x, y))
                }
            };
            for (w, c) in [(core + 4.0 * edge, Color32::from_black_alpha(120)), (core + 2.0 * edge, Color32::WHITE), (core, Color32::from_rgb(0xF5, 0x00, 0x6A))] {
                b.line(from, to, w / k, c);
            }
        }
    }
}

impl Editor {
    /// The editor without anything on it: it has the focus and all of the editor's keys.
    pub(crate) fn frame(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        // The keys are the editor's from the start, the typed text's while there is one, and
        // another text box's (the colour's) while that one is typed in.
        let first = self.focus.is_none();
        let (focus, text) = self.focuses(cx);
        if first || window.focused(cx).is_none_or(|f| f == text || f.contains(&focus, window)) {
            window.focus(if self.typing.is_some() || self.ready_text().is_some() { &text } else { &focus }, cx);
        }
        let text_keys = text.clone();
        div()
            .id("editor")
            .track_focus(&focus)
            .capture_key_down(cx.listener(move |e, k: &KeyDownEvent, window, cx| {
                if !text_keys.is_focused(window) {
                    return;
                }
                if e.typing.is_none() {
                    e.take_key(k, false, cx);
                    return;
                }
                match k.keystroke.key.as_str() {
                    "enter" => e.commit_typing(),
                    // Esc closes an open panel first. (A retyped text stays as it was.)
                    "escape" if close_popup(cx) => {}
                    "escape" => _ = e.stop_typing(),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_key_down(cx.listener(move |e, k: &KeyDownEvent, window, cx| {
                let typing = text.is_focused(window) || crate::icons::in_text(window);
                e.take_key(k, typing, cx);
            }))
            // Alt and Shift count at once, also while the pointer rests.
            .on_modifiers_changed(cx.listener(|e, m: &gpui::ModifiersChangedEvent, _, cx| {
                if let (Some((_, true)), Some(p)) = (e.press, e.pointer) {
                    e.guide_lines.clear();
                    e.drag(p, m.modifiers);
                    cx.notify();
                }
            }))
    }

    fn focuses(&mut self, cx: &mut Context<Self>) -> (FocusHandle, FocusHandle) {
        self.focus.get_or_insert_with(|| (cx.focus_handle(), cx.focus_handle())).clone()
    }

    /// The picture to draw on, with its right-click menu and the text being typed.
    pub(crate) fn canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        // The picture goes to the graphics card again only when it changed.
        if !self.tex.as_ref().is_some_and(|t| Arc::ptr_eq(&t.0, &self.base)) {
            self.free(cx);
            // (One that is put somewhere isn't shown smaller.)
            let pic = if self.fit == Fit::Canvas { Pic::new(&self.base) } else { Pic::exact(&self.base) };
            self.tex = Some((self.base.clone(), pic));
        }
        // (Before the typed text gets its place.)
        self.glide(window.mouse_position().into(), window.modifiers());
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
        let text = self.focuses(cx).1;
        Self::looks(div(), cx).relative().flex().flex_1().min_h_0().w_full().overflow_hidden().child(canvas).children(self.typing_box(&text, window, cx))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frame(window, cx)
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(SPACE_S))
            .child(self.tools(cx))
            .child(self.options(cx))
            .children(self.adjust_open.then(|| self.adjust_panel(cx)))
            .child(self.actions(cx))
            .child(self.canvas(window, cx))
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

#[cfg(test)]
mod tests {
    use crate::letters::*;
    use super::shapes::*;
    use crate::signs::Piece;
    use super::*;

    #[test]
    fn the_colour_shown_is_the_selected_ones() {
        let mut e = white(200, 100);
        e.commit(Shape::new(Kind::Rect, pos2(10.0, 10.0), pos2(60.0, 60.0), STYLE));
        e.selected.clear();
        e.set_color(COLORS[4]);
        e.selected = vec![0];
        assert!(e.color_now() == COLORS[0]);
        e.selected.clear();
        assert!(e.color_now() == COLORS[4]);
    }

    #[test]
    fn what_is_being_drawn_is_at_stake() {
        let mut e = white(200, 100);
        let (a, b) = (pos2(10.0, 10.0), pos2(80.0, 60.0));
        (e.press, e.drag_start, e.live) = (Some((a, true)), Some(a), e.make(a, b));
        assert!(e.at_stake());
    }

    /// Renamed while a later save runs that then fails: it is still the saved one.
    #[test]
    fn a_renamed_file_is_known_after_a_failed_save() {
        let mut e = white(200, 100);
        let draw = |e: &mut Editor| {
            let shape = e.make(pos2(10.0, 10.0), pos2(80.0, 60.0));
            e.shapes.extend(shape);
        };
        e.mark_saved(5);
        draw(&mut e);
        e.mark_saved(6);
        e.is_saved_as(5, Some(50));
        e.not_saved(6);
        assert_eq!(e.saved, Some(50));
    }

    /// A change that changes nothing is no step: what was undone can still come back.
    #[test]
    fn nothing_changed_is_no_step() {
        let mut e = white(200, 100);
        let draw = |e: &mut Editor, x: f32| e.commit(Shape::new(Kind::Rect, pos2(x, 10.0), pos2(x + 20.0, 40.0), STYLE));
        draw(&mut e, 10.0);
        draw(&mut e, 60.0);
        e.undo();
        e.selected = vec![0];
        e.set_color(STYLE.color);
        e.restack_selected(true);
        e.turn_selected(0.0);
        e.sliding = Some(Adjust::default());
        e.apply_levels();
        assert!(e.steps.can_redo());
        e.turn_selected(0.5);
        assert!(!e.steps.can_redo() && e.steps.len() == 2);
    }

    /// Closing asks only when the picture is another one than the one that was opened or saved last.
    #[test]
    fn undone_changes_ask_nothing() {
        let mut e = white(200, 100);
        let draw = |e: &mut Editor, x: f32| e.commit(Shape::new(Kind::Rect, pos2(x, 10.0), pos2(x + 20.0, 40.0), STYLE));
        draw(&mut e, 10.0);
        e.raster_op(Tool::Redact, pos2(20.0, 20.0), pos2(60.0, 50.0));
        assert!(e.unsaved());
        e.undo();
        assert!(e.unsaved());
        e.undo();
        assert!(!e.unsaved());
        e.redo();
        assert!(e.unsaved());
        // Back past what was saved is a change, and forward to it again is none.
        e.mark_saved(7);
        e.undo();
        assert!(e.unsaved() && e.saved().is_none());
        e.redo();
        assert_eq!(e.saved(), Some(7));
        // Another drawing in its place can't be undone to it any more.
        e.undo();
        draw(&mut e, 50.0);
        e.undo();
        assert!(e.unsaved());
        // More steps than are kept: the first one can't be reached.
        let mut e = white(200, 100);
        (0..70).for_each(|x| draw(&mut e, x as f32));
        while e.steps.can_undo() {
            e.undo();
        }
        assert!(e.unsaved());
        // Drawn and deleted again: nothing is left of it.
        let mut e = white(200, 100);
        draw(&mut e, 10.0);
        e.selected = vec![0];
        e.delete_selected();
        assert!(!e.unsaved());
    }

    #[test]
    fn as_it_was_saved_asks_nothing() {
        let mut e = white(200, 100);
        let draw = |e: &mut Editor, x: f32| e.commit(Shape::new(Kind::Rect, pos2(x, 10.0), pos2(x + 20.0, 40.0), STYLE));
        draw(&mut e, 10.0);
        e.mark_saved(7);
        draw(&mut e, 60.0);
        assert!(e.unsaved());
        e.selected = vec![1];
        e.delete_selected();
        assert!(!e.unsaved() && e.saved() == Some(7));
        // What was opened isn't what was saved.
        e.selected = vec![0];
        e.delete_selected();
        assert!(e.unsaved());
    }

    #[test]
    fn a_drawing_that_is_left_leaves_no_frame() {
        let mut e = white(400, 300);
        e.set_tool(Tool::Rect);
        e.begin_drag(pos2(20.0, 20.0), Modifiers::default());
        e.set_tool(Tool::Select);
        e.end_drag(pos2(90.0, 90.0));
        assert!(e.drag_start.is_none());
    }

    /// Tests that copy drawings take turns (the copied drawings are one for the whole program).
    static CLIP_TURN: crate::locks::Mutex<()> = crate::locks::Mutex::new(());

    const STYLE: Style = Style { color: COLORS[0], width: 4.0, fill: false, size: 28.0, back: false };

    fn words(text: &str, pos: Pos2, color: Color32, size: f32) -> Shape {
        Shape::new(Kind::Text(text.into()), pos, pos, Style { color, size, ..STYLE })
    }

    fn turned(mut s: Shape, by: f32) -> Shape {
        s.rotate(s.frame().unwrap().0.center(), by);
        s
    }

    /// The first and the last of the points it stands on.
    fn ends(s: &Shape) -> (Pos2, Pos2) {
        match &s.place {
            Place::Area { a, b, .. } => (*a, *b),
            Place::Way(points) => (points[0], points[points.len() - 1]),
            Place::Spot { pos, .. } => (*pos, *pos),
        }
    }

    /// What was hidden stays as it was: other drawings, undo and saving again don't hide it anew, and hiding the
    /// same area again gives the same pixels. So copies of a picture tell no more than one of them.
    #[test]
    fn hidden_once_is_hidden_for_good() {
        let img = RgbaImage::from_fn(200, 100, |x, y| image::Rgba([(x * 37 + y * 91) as u8, (x * y) as u8, 90, 255]));
        let (a, b) = (Pos2::new(10.0, 10.0), Pos2::new(150.0, 60.0));
        for tool in [Tool::Blur, Tool::Pixelate] {
            let mut e = Editor::new(img.clone(), None, None);
            e.raster_op(tool, a, b);
            let hidden = e.flatten();
            assert!(hidden != img && e.drawn()().0.as_ref() == &hidden, "what is seen is what is saved");
            e.commit(words("Text", Pos2::new(20.0, 70.0), COLORS[0], 20.0));
            assert!(e.finish() == e.finish());
            e.undo();
            assert!(e.finish() == hidden);
            e.undo();
            assert!(e.finish() == img);
            e.redo();
            assert!(e.finish() == hidden);
            e.undo();
            e.raster_op(tool, a, b);
            assert!(e.finish() == hidden);
        }
    }

    /// Only a part of the picture is drawn on: the guidelines, the tools and the finished picture keep to it.
    #[test]
    fn a_part_of_the_picture() {
        let img = RgbaImage::from_fn(200, 150, |x, y| image::Rgba([x as u8, y as u8, 200, 255]));
        let mut e = Editor::new(img.clone(), None, None);
        e.fit = Fit::Fixed { at: Rect::from_min_size(Pos2::new(-10.0, 5.0), vec2(100.0, 75.0)), scale: 0.5 };
        e.place(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0)), 2.0);
        assert_eq!(e.to_img(Pos2::new(20.0, 25.0)), Pos2::new(60.0, 40.0), "where it was put, and not fitted");
        let part = Rect::from_min_max(Pos2::new(50.0, 30.0), Pos2::new(150.0, 110.0));
        e.part = Some(part);
        assert_eq!(e.to_img(Pos2::new(-10.0, 200.0)), Pos2::new(50.0, 110.0));
        assert_eq!(e.snap_targets(&[]).0, [(50.0, 0), (100.0, 1), (150.0, 2)]);
        let cut = image::imageops::crop_imm(&img, 50, 30, 100, 80).to_image();
        let out = e.finish();
        assert!(out == cut && e.is_original(&out) && e.is_original(&e.original_image()));
        // A square drawn with Shift goes to the side where the part has room.
        let square = e.straight(Pos2::new(150.0, 40.0), Pos2::new(150.0, 90.0), true, 0.0, &[], 0.0, true);
        assert_eq!(square, Pos2::new(100.0, 90.0));
        // What's drawn stays where it was put, and what reaches out of the part is cut.
        let r = |a, b| Shape::new(Kind::Rect, a, b, Style { fill: true, ..STYLE });
        e.commit(r(Pos2::new(40.0, 20.0), Pos2::new(70.0, 50.0)));
        e.raster_op(Tool::Redact, Pos2::new(100.0, 60.0), Pos2::new(190.0, 140.0));
        e.set_tool(Tool::Crop);
        assert_ne!(e.tool, Tool::Crop);
        let out = e.finish();
        assert_eq!(out.dimensions(), (100, 80));
        assert_eq!((out[(10, 10)], out[(30, 10)], out[(60, 40)]), (image::Rgba([COLORS[0].r(), COLORS[0].g(), COLORS[0].b(), 255]), cut[(30, 10)], image::Rgba([0, 0, 0, 255])));
        assert_eq!(e.base[(170, 120)], img[(170, 120)], "nothing outside changes");
        assert!(!e.is_original(&out));
        // Copied from elsewhere, it comes into the part.
        let _turn = CLIP_TURN.lock().unwrap_or_else(|e| e.into_inner());
        *clip() = vec![r(Pos2::new(180.0, 130.0), Pos2::new(190.0, 140.0))];
        e.paste(None);
        assert_eq!(e.shapes.last().unwrap().bounds().center(), part.center());
        *clip() = vec![r(Pos2::new(130.0, 90.0), Pos2::new(140.0, 100.0))];
        for at in [Pos2::new(151.0, 111.0), part.center(), part.center() + vec2(16.0, 16.0)] {
            e.paste(None);
            assert_eq!(e.shapes.last().unwrap().bounds().center(), at);
        }
    }

    fn white(w: u32, h: u32) -> Editor {
        Editor::new(RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255])), None, None)
    }

    #[test]
    fn a_save_that_failed_leaves_it_as_it_was() {
        let mut e = white(200, 100);
        let fails = |e: &mut Editor| {
            e.mark_saved(5);
            e.not_saved(5);
        };
        fails(&mut e);
        assert!(!e.unsaved() && e.saved().is_none(), "nothing was changed");
        e.raster_op(Tool::Redact, pos2(10.0, 10.0), pos2(60.0, 60.0));
        fails(&mut e);
        assert!(e.unsaved());
        e.undo();
        assert!(!e.unsaved(), "undone");
        // Saved, changed, failed: the first one is still known.
        e.mark_saved(6);
        e.draw_something();
        fails(&mut e);
        assert!(e.unsaved());
        e.undo();
        assert_eq!(e.saved(), Some(6));
    }

    #[test]
    fn a_crop_to_the_whole_picture_changes_nothing() {
        let mut e = white(200, 100);
        e.raster_op(Tool::Crop, pos2(0.0, 0.0), pos2(200.0, 100.0));
        assert!(!e.unsaved() && !e.steps.can_undo());
    }

    #[test]
    fn a_restart_of_the_numbers_is_a_step_of_its_own() {
        let mut e = white(200, 100);
        e.commit(Shape::new(Kind::Step { series: 0, n: 1 }, pos2(50.0, 50.0), pos2(50.0, 50.0), STYLE));
        e.step.next = 2;
        e.restart_steps();
        e.undo();
        assert_eq!((e.shapes.len(), e.step.next), (1, 2));
    }

    #[test]
    fn a_text_typed_again_is_a_change_only_when_it_is_another() {
        let mut e = white(400, 300);
        e.commit(words("Hi", pos2(50.0, 50.0), COLORS[0], 28.0));
        e.mark_saved(7);
        e.edit_text(0);
        assert!(!e.unsaved());
        e.typing.as_mut().unwrap().1.clear();
        assert!(e.unsaved(), "an emptied text is gone");
    }

    #[test]
    fn an_undone_redaction_leaves_it_as_it_was() {
        let mut e = white(200, 100);
        e.raster_op(Tool::Redact, pos2(10.0, 10.0), pos2(60.0, 60.0));
        e.undo();
        e.commit(Shape::new(Kind::Rect, pos2(10.0, 10.0), pos2(30.0, 40.0), STYLE));
        e.selected = vec![0];
        e.delete_selected();
        assert!(!e.unsaved());
    }

    #[test]
    fn a_colour_after_the_light_is_a_step_of_its_own() {
        let mut e = white(200, 100);
        e.commit(Shape::new(Kind::Rect, pos2(10.0, 10.0), pos2(30.0, 40.0), STYLE));
        e.selected = vec![0];
        e.set_color(COLORS[4]);
        e.sliding = Some(Adjust { light: -30.0, ..Default::default() });
        e.apply_levels();
        let darker = e.base.clone();
        e.set_color(COLORS[3]);
        e.undo();
        assert!(e.base == darker && e.shapes[0].style.color == COLORS[4]);
    }

    #[test]
    fn a_text_at_its_largest_stays_at_its_corner() {
        for angle in [0.0, 0.5] {
            let mut e = white(4000, 3000);
            e.guides = false;
            let mut text = words("Hello", pos2(3000.0, 2500.0), COLORS[0], 28.0);
            text.rotate(text.bounds().center(), angle);
            e.commit(text);
            (e.tool, e.selected) = (Tool::Select, vec![0]);
            let (from, angle) = e.sel_frame().unwrap();
            let corner = |r: Rect| r.center() + rot(r.max - r.center(), angle);
            e.sel_drag = Some(SelDrag::Resize { sx: -1, sy: -1, start: from.min, from, angle, orig: e.shapes.clone() });
            e.drag_select(from.min - from.size() * 29.0, 1.0, true, false);
            assert!(corner(e.sel_frame().unwrap().0).distance(corner(from)) < 3.0);
        }
    }

    #[test]
    fn a_drawing_beside_the_picture_is_copied_too() {
        let beside = Shape::new(Kind::Rect, pos2(110.0, 90.0), pos2(130.0, 110.0), STYLE);
        assert!(drawing_picture(&[beside], white(100, 80).area()).is_some());
    }

    /// Something was covered and a copy of it saved or uploaded: nothing is unsaved then, but it isn't the
    /// picture as it was taken (whose window's title can hold what was covered).
    #[test]
    fn a_covered_picture_is_not_the_original() {
        let mut e = Editor::new(RgbaImage::from_fn(40, 40, |x, _| image::Rgba([(x * 6) as u8, 90, 200, 255])), None, None);
        let img = e.finish();
        assert!(e.is_original(&img));
        e.raster_op(Tool::Redact, Pos2::new(5.0, 5.0), Pos2::new(35.0, 35.0));
        e.mark_saved(1);
        let img = e.finish();
        assert!(!e.unsaved() && !e.is_original(&img));
    }

    /// The next picture is drawn on with the colour and sizes that were chosen last. A file can hold any number.
    #[test]
    fn the_last_look_is_kept() {
        use crate::settings::Settings;
        let before = white(10, 10).style;
        let mut s = Settings::parse("{}").unwrap();
        let mut e = white(10, 10);
        e.begin_with(&s);
        assert!(e.style == before, "nothing was chosen yet");
        (e.style.color, e.style.width, e.style.size, e.style.back) = (Color32::from_rgba_unmultiplied(10, 200, 30, 128), 7.5, 44.0, true);
        s.editor_style = Some(e.style_now());
        let s = Settings::parse(&serde_json::to_string(&s).unwrap()).unwrap();
        let mut next = white(10, 10);
        next.begin_with(&s);
        assert!(next.style == e.style);
        for (odd, right) in [(-3.0, 1.0), (1e30, 24.0)] {
            next.set_style(EditorStyle { line: odd, ..e.style_now() });
            assert_eq!(next.style.width, right);
        }
    }

    /// A background is as high for every word and has the same room on both sides. The letters stay where they
    /// are, also turned, and what turns, picks and lines up goes by it.
    #[test]
    fn a_background_goes_round_its_letters() {
        let Some(font) = label_font() else { return };
        const SIZE: f32 = 40.0;
        let at = pos2(120.0, 130.0);
        let on = |s: &Shape| Shape { style: Style { back: true, ..s.style }, ..s.clone() };
        let capital = text_ink(at, "H", SIZE);
        for (word, angle) in ["new", "New", "page", "Ågj", "x"].into_iter().flat_map(|w| [0.0, 0.4, 1.5707964, -2.0].map(|a| (w, a))) {
            let plain = turned(words(word, at, COLORS[7], SIZE), angle);
            let label = on(&plain);
            let (r, turn) = label.frame().unwrap();
            let mut own = on(&words(word, at, COLORS[7], SIZE));
            own.rotate(words(word, at, COLORS[7], SIZE).bounds().center(), angle);
            assert!(ends(&own).0.distance(ends(&plain).0) < 0.01 && turn == plain.frame().unwrap().1, "{word}: turned with or without it");
            // As it lies before it's turned about the middle of the letters.
            let ink = text_ink(ends(&plain).0, word, SIZE);
            let r = Rect::from_center_size(rotate_about(r.center(), ink.center(), -angle), r.size());
            let room = [ink.min.x - r.min.x, r.max.x - ink.max.x, capital.min.y - at.y + ends(&plain).0.y - r.min.y, r.max.y - capital.max.y + at.y - ends(&plain).0.y];
            assert!(room.iter().all(|v| (v - room[0]).abs() < 0.01) && r.contains_rect(ink), "{word} at {angle}: {room:?}");
            // Saved: the letters are where they are without it, and it's all in the box it says.
            let mut e = Editor::new(RgbaImage::from_pixel(300, 300, image::Rgba([90, 90, 90, 255])), None, None);
            e.commit(plain);
            let without = e.finish();
            e.undo();
            let bounds = label.bounds();
            assert!(label.hit(bounds.center(), 0.0) == 2);
            e.commit(label);
            let with = e.finish();
            for (x, y, p) in with.enumerate_pixels() {
                assert!(without[(x, y)][0] < 250 || p[0] > 250, "{word} at {angle}: a letter moved");
                assert!(p[0] == 90 || bounds.expand(1.0).contains(pos2(x as f32 + 0.5, y as f32 + 0.5)));
            }
        }
        // A sign that is higher than letters has room too.
        assert!(layout_text(&font, "\u{1F600}", SIZE).ink.is_finite());
        let sign = words("\u{1F600}", at, COLORS[7], SIZE);
        assert!(on(&sign).bounds().contains_rect(sign.bounds()));
    }

    /// White on white, yellow on white: letters of every colour can be read on what is put behind them, and the
    /// digits on a step of every colour, as large letters need it.
    #[test]
    fn every_colour_is_read_with_its_other() {
        let light = |c: Color32| {
            let part = |c: u8| if c <= 10 { c as f32 / 255.0 / 12.92 } else { ((c as f32 / 255.0 + 0.055) / 1.055).powf(2.4) };
            0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b()) + 0.05
        };
        let grays = (0..=255).map(Color32::from_gray);
        let mixed = (0..18 * 18 * 18).map(|i| Color32::from_rgb((i % 18 * 15) as u8, (i / 18 % 18 * 15) as u8, (i / 324 * 15) as u8));
        for c in COLORS.into_iter().chain(grays).chain(mixed) {
            for other in [back_color(c), step_text_color(c)] {
                let (a, b) = (light(c), light(other));
                assert!(a.max(b) / a.min(b) >= 3.0, "{c:?} with {other:?}");
            }
        }
    }

    /// Typed again, a text has the background that is chosen then, and one step takes that back.
    #[test]
    fn a_text_typed_again_can_get_a_background() {
        let mut e = white(400, 300);
        e.commit(words("Text", pos2(50.0, 50.0), COLORS[7], 30.0));
        e.edit_text(0);
        assert!(!e.style.back);
        e.style.back = true;
        e.commit_typing();
        assert!(e.shapes[0].style.back && e.finish()[(52, 45)] != image::Rgba([255; 4]));
        e.edit_text(0);
        assert!(e.style.back);
        e.undo();
        assert!(!e.shapes[0].style.back);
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
        while e.steps.can_undo() {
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
        e.add_for_test(Shape::new(Kind::Rect, Pos2::new(10.0, 10.0), Pos2::new(60.0, 50.0), Style { color: red, width: 4.0, fill: false, ..STYLE }));
        e.add_for_test(Shape::new(Kind::Arrow, Pos2::new(80.0, 100.0), Pos2::new(180.0, 20.0), Style { color: red, width: 4.0, ..STYLE }));
        e.add_for_test(words("Hi", Pos2::new(10.0, 70.0), Color32::BLACK, 30.0));
        e.add_for_test(Shape::new(Kind::Step { series: 0, n: 3 }, Pos2::new(150.0, 90.0), Pos2::new(150.0, 90.0), Style { color: red, size: 24.0, ..STYLE }));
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
        e.add_for_test(Shape::new(Kind::Rect, Pos2::new(100.0, 100.0), Pos2::new(200.0, 160.0), Style { color: red, width: 4.0, fill: false, ..STYLE }));
        e.add_for_test(words("Note", Pos2::new(250.0, 40.0), red, 20.0));
        e.add_for_test(Shape::new(Kind::Line, Pos2::new(20.0, 250.0), Pos2::new(80.0, 250.0), Style { color: red, width: 3.0, ..STYLE }));

        // A click on the box's edge picks it; inside it too when nothing else is there.
        assert_eq!(e.hit_at(Pos2::new(101.0, 130.0), 5.0), Some(0));
        assert_eq!(e.hit_at(Pos2::new(150.0, 130.0), 5.0), Some(0));
        assert_eq!(e.hit_at(Pos2::new(260.0, 48.0), 5.0), Some(1));
        assert_eq!(e.hit_at(Pos2::new(50.0, 252.0), 5.0), Some(2));
        assert_eq!(e.hit_at(Pos2::new(350.0, 200.0), 5.0), None);

        // Move the text so its middle is 3 px off the box's middle: it lines up.
        e.tool = Tool::Select;
        e.selected = vec![1];
        let tb = e.shapes[1].bounds();
        let start = tb.center();
        e.sel_drag = Some(SelDrag::Move { start, orig: e.shapes.clone() });
        let goal = Pos2::new(300.0, 130.0 + 3.0);
        e.drag_select(goal, 6.0, false, false);
        let moved = e.shapes[1].bounds();
        assert!((moved.center().y - 130.0).abs() < 0.01, "middle {:?}", moved.center());
        assert!(e.guide_lines.contains(&Guide::H(130.0)));
        e.end_select_drag(1.0);
        assert_eq!(e.steps.len(), 4, "the move is one undo step");
        // Alt: placed freely.
        e.guide_lines.clear();
        e.sel_drag = Some(SelDrag::Move { start: moved.center(), orig: e.shapes.clone() });
        e.drag_select(moved.center() + vec2(0.0, 3.0), 6.0, true, false);
        assert!((e.shapes[1].bounds().center().y - 133.0).abs() < 0.01);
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
        e.edit_selected(|s| s.style.color = blue);
        e.edit_selected(|s| s.style.width = 9.0);
        assert!(e.shapes[0].kind == Kind::Rect && e.shapes[0].style.color == blue && e.shapes[0].style.width == 9.0);
        assert!(e.shapes[2].kind == Kind::Line && e.shapes[2].style.color == blue);
        assert!(e.shapes[1].words().is_some() && e.shapes[1].style.color == red);
        e.undo();
        assert!(e.shapes[0].style.color == red && e.shapes[0].style.width == 4.0);
        assert!(e.selected.is_empty(), "undo forgets the selection");

        // Retype the text.
        e.edit_text(1);
        assert_eq!(e.editing, Some(1));
        if let Some((_, t)) = e.typing.as_mut() {
            *t = "Changed".into();
        }
        e.commit_typing();
        assert!(e.shapes[1].words() == Some("Changed"));
        assert_eq!(e.shapes.len(), 3, "retyped in place, not added");

        // Resize the box from its bottom-right corner to twice its size.
        e.selected = vec![0];
        let from = e.selection_bounds().unwrap();
        e.sel_drag = Some(SelDrag::Resize { sx: 1, sy: 1, start: from.max, from, angle: 0.0, orig: e.shapes.clone() });
        e.guides = false;
        e.drag_select(from.max + from.size(), 6.0, false, false);
        e.end_select_drag(1.0);
        assert_eq!(e.shapes[0].bounds(), Rect::from_min_size(from.min, from.size() * 2.0));

        // To the back, then delete.
        e.restack_selected(false);
        assert!(e.shapes[0].kind == Kind::Rect);
        e.selected = vec![2];
        e.restack_selected(true);
        assert_eq!(e.selected, vec![2]);
        e.selected = vec![0, 1];
        e.delete_selected();
        assert_eq!(e.shapes.len(), 1);
        e.undo();
        assert_eq!(e.shapes.len(), 3);
    }

    /// The buttons for what's selected work while a text is typed again.
    #[test]
    fn a_text_typed_again_keeps_its_place_when_the_order_changes() {
        let texts = |e: &Editor| e.shapes.iter().filter_map(|s| s.words().map(str::to_string)).collect::<Vec<_>>();
        let typing = || {
            let mut e = white(400, 300);
            for (k, words) in ["one", "two"].into_iter().enumerate() {
                let text = e.text(pos2(20.0, 40.0 + 100.0 * k as f32), words.into());
                e.add_for_test(text);
            }
            e.edit_text(0);
            e.typing.as_mut().unwrap().1 = "changed".into();
            e
        };
        let mut e = typing();
        e.restack_selected(true);
        e.commit_typing();
        assert_eq!((texts(&e), &e.selected[..]), (vec!["two".to_string(), "changed".into()], &[1][..]));
        let mut e = typing();
        e.duplicate_selected();
        assert_eq!(texts(&e), ["changed", "two", "changed"]);
        let mut e = typing();
        e.undo();
        assert_eq!(texts(&e), ["one", "two"], "only the typing is taken back");
        e.redo();
        assert_eq!(texts(&e), ["changed", "two"]);
        let mut e = typing();
        e.turn_picture(crate::photo_edit::Turn::Right);
        e.undo();
        assert_eq!(texts(&e), ["changed", "two"]);
        let mut e = typing();
        e.delete_selected();
        e.commit_typing();
        assert_eq!(texts(&e), ["two"]);
        e.undo();
        assert_eq!(texts(&e), ["changed", "two"], "what was typed isn't lost");
    }

    #[test]
    fn a_new_text_leaves_the_one_before_it_alone() {
        let mut e = white(400, 300);
        e.place(Rect::from_min_size(Pos2::ZERO, vec2(408.0, 308.0)), 1.0);
        let text = e.text(pos2(20.0, 40.0), "one".into());
        e.add_for_test(text);
        e.set_tool(Tool::Text);
        e.edit_text(0);
        e.commit_typing();
        let was = e.shapes[0].clone();
        e.click(pos2(200.0, 200.0), Modifiers::default());
        assert!(e.typing.is_some());
        e.set_color(Color32::from_rgb(1, 2, 3));
        assert!(e.shapes[0] == was);
    }

    /// The colour of a text that is typed again is a step of its own, also right after another shape's.
    #[test]
    fn one_undo_takes_back_one_colour() {
        let mut e = white(400, 300);
        for (y, words) in [(40.0, "one"), (90.0, "two")] {
            let text = e.text(pos2(20.0, y), words.into());
            e.add_for_test(text);
        }
        let blue = Color32::from_rgb(0, 0, 250);
        e.selected = vec![0];
        e.set_color(blue);
        e.set_tool(Tool::Text);
        e.edit_text(1);
        e.set_color(Color32::from_rgb(250, 0, 0));
        e.commit_typing();
        e.undo();
        assert_eq!((e.shapes[0].style.color, e.shapes[1].style.color == blue), (blue, false));
        assert_ne!(e.shapes[1].style.color, Color32::from_rgb(250, 0, 0));
    }

    /// Moved since it was saved, and the button is still down: that is a change.
    #[test]
    fn a_drag_after_saving_is_unsaved() {
        let mut e = white(400, 300);
        let text = e.text(pos2(20.0, 40.0), "one".into());
        e.add_for_test(text);
        e.mark_saved(7);
        assert_eq!(e.saved(), Some(7));
        e.selected = vec![0];
        e.sel_drag = Some(SelDrag::Move { start: pos2(20.0, 40.0), orig: e.shapes.clone() });
        assert_eq!(e.saved(), Some(7), "nothing was moved yet");
        e.drag_select(pos2(90.0, 90.0), 1.0, false, false);
        assert!(e.unsaved() && e.saved().is_none());
    }

    /// Redo with nothing to redo, in the middle of a drag: what was moved is a step and a change.
    #[test]
    fn redo_during_a_drag_keeps_the_move_as_a_change() {
        let mut e = white(400, 300);
        let text = e.text(pos2(20.0, 40.0), "one".into());
        e.add_for_test(text);
        e.mark_saved(7);
        let was = e.shapes.clone();
        e.selected = vec![0];
        e.sel_drag = Some(SelDrag::Move { start: pos2(20.0, 40.0), orig: was.clone() });
        e.drag_select(pos2(90.0, 90.0), 1.0, false, false);
        assert!(e.shapes != was);
        e.redo();
        assert!(e.unsaved() && e.saved().is_none());
        e.undo();
        assert!(e.shapes == was);
    }

    /// A key that changes what is dragged, before the button is let go: two steps, in their order.
    #[test]
    fn a_change_during_a_drag_comes_after_it() {
        let mut e = white(400, 300);
        let text = e.text(pos2(20.0, 40.0), "one".into());
        e.add_for_test(text);
        let was = e.shapes.clone();
        e.selected = vec![0];
        for snapped in [false, true] {
            e.sel_snapped = snapped;
            e.sel_drag = Some(SelDrag::Move { start: pos2(20.0, 40.0), orig: was.clone() });
            e.drag_select(pos2(90.0, 90.0), 1.0, false, false);
            let moved = e.shapes.clone();
            e.edit_selected(|s| s.shift(vec2(1.0, 0.0)));
            assert!(e.sel_drag.is_none() && e.shapes != moved);
            e.undo();
            assert!(e.shapes == moved);
            e.undo();
            assert!(e.shapes == was);
            e.selected = vec![0];
        }
    }

    /// The key of another tool in the middle of a drag: what was moved can be undone, and isn't lost by closing.
    #[test]
    fn a_tool_taken_during_a_drag_ends_it() {
        let mut e = white(400, 300);
        let text = e.text(pos2(20.0, 40.0), "one".into());
        e.add_for_test(text);
        let was = e.shapes.clone();
        (e.selected, e.steps) = (vec![0], Steps::default());
        e.sel_drag = Some(SelDrag::Move { start: pos2(20.0, 40.0), orig: was.clone() });
        e.drag_select(pos2(90.0, 90.0), 1.0, false, false);
        assert!(e.shapes != was);
        e.set_tool(Tool::Rect);
        assert!(e.unsaved() && e.sel_drag.is_none());
        e.undo();
        assert!(e.shapes == was);
    }

    /// Whatever tool is taken and used while a text is typed, its words are in the picture.
    #[test]
    fn typed_words_stay_with_every_tool() {
        let red = Color32::from_rgb(250, 0, 0);
        let typing = || {
            let mut e = white(400, 300);
            e.place(Rect::from_min_size(Pos2::ZERO, vec2(408.0, 308.0)), 1.0);
            e.set_tool(Tool::Text);
            e.set_color(red);
            e.click(pos2(40.0, 40.0), Modifiers::default());
            e.typing.as_mut().unwrap().1 = "words".into();
            e
        };
        let written = |mut e: Editor| e.finish().pixels().any(|p| p.0 == [250, 0, 0, 255]);
        for tool in Tool::ALL {
            let mut e = typing();
            e.set_tool(tool);
            if tool.changes() {
                // (Beside the words. The crop has them in it.)
                let from = if tool == Tool::Crop { pos2(2.0, 2.0) } else { pos2(300.0, 200.0) };
                e.raster_op(tool, from, pos2(390.0, 290.0));
            }
            assert!(written(e), "{tool:?}");
        }
        use crate::photo_edit::Turn::*;
        for turn in [Left, Right, Mirror, Flip] {
            let mut e = typing();
            e.turn_picture(turn);
            assert!(written(e), "after a turn");
        }
    }

    /// What is changed after the picture was saved is a change again, also in a step that had begun before.
    #[test]
    fn a_change_after_saving_counts() {
        let mut e = white(40, 40);
        let lighter = |light| Some(crate::imgtools::Adjust { light, ..Default::default() });
        e.sliding = lighter(-30.0);
        e.apply_levels();
        assert_eq!(e.saved(), None);
        e.mark_saved(1);
        assert_eq!(e.saved(), Some(1), "saved again as it is, it's the same picture");
        e.sliding = lighter(-60.0);
        e.apply_levels();
        assert!(e.unsaved() && e.saved().is_none());
        e.mark_saved(2);
        e.undo();
        assert!(e.unsaved() && e.saved().is_none());
    }

    /// Deleting or cutting a step closes the gap, and one undo brings back the step and the numbers.
    #[test]
    fn deleted_steps_leave_no_gap() {
        let mut e = white(400, 300);
        for n in 1..=3 {
            e.add_for_test(Shape::new(Kind::Step { series: 0, n }, Pos2::new(60.0 * n as f32, 90.0), Pos2::new(60.0 * n as f32, 90.0), Style { color: COLORS[0], size: 24.0, ..STYLE }));
        }
        e.step.next = 4;
        let numbers = |e: &Editor| (e.shapes.iter().filter_map(|s| Some(s.step()?.1)).collect::<Vec<_>>(), e.step.next);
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
        e.add_for_test(Shape::new(Kind::Rect, Pos2::new(50.0, 50.0), Pos2::new(150.0, 120.0), Style { color: COLORS[0], width: 4.0, fill: true, ..STYLE }));
        e.add_for_test(Shape::new(Kind::Step { series: 0, n: 1 }, Pos2::new(300.0, 200.0), Pos2::new(300.0, 200.0), Style { color: COLORS[0], size: 28.0, ..STYLE }));
        // Click on the box.
        let p = Pos2::new(100.0, 85.0);
        drag(&mut e, p, p);
        assert_eq!(e.tool, Tool::Select);
        assert_eq!(e.selected, vec![0]);
        // Drag it 40 picture pixels right.
        let undo_before = e.steps.len();
        drag(&mut e, p, p + vec2(40.0, 0.0));
        let b = e.shapes[0].bounds();
        assert!((b.min.x - 90.0).abs() < 1.5 && (b.min.y - 50.0).abs() < 1.5, "moved to {b:?}");
        assert_eq!(e.steps.len(), undo_before + 1);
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
        assert!(e.shapes.len() == 1 && e.shapes[0].words() == Some("Hello"));
        assert!(matches!(key(&mut e, "ctrl-shift-s"), Some(Outcome::SaveOnly(_))));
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
        e.add_for_test(Shape::new(Kind::Rect, Pos2::new(50.0, 50.0), Pos2::new(150.0, 120.0), Style { color: COLORS[0], width: 4.0, fill: true, ..STYLE }));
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
        assert!(e.shapes[2].words() == Some("Hello there"), "{:?}", e.shapes.get(2));
        let tb = e.shapes[2].bounds();
        assert!(tb.center().distance(Pos2::new(300.0, 200.0)) < 2.0, "placed at the pointer: {tb:?}");
        e.set_color(COLORS[4]);
        assert!(e.shapes[2].words().is_some() && e.shapes[2].style.color == COLORS[4]);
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
        e.add_for_test(Shape::new(Kind::Rect, Pos2::new(100.0, 100.0), Pos2::new(200.0, 180.0), Style { color: COLORS[0], width: 4.0, fill: false, ..STYLE }));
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
        assert!(ends(&e.shapes[0]).0 == Pos2::new(100.0, 100.0), "the original stays");
        assert!((ends(&e.shapes[1]).0.y - 146.0).abs() < 1.5, "the copy moved: {:?}", e.shapes[1]);
    }

    /// Things line up with the outside of a line, not its middle; a box's middle still counts.
    #[test]
    fn guides_use_the_outside_of_lines() {
        let base = RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        e.add_for_test(Shape::new(Kind::Rect, Pos2::new(100.0, 100.0), Pos2::new(200.0, 160.0), Style { color: COLORS[0], width: 10.0, fill: false, ..STYLE }));
        e.add_for_test(words("Hi", Pos2::new(300.0, 250.0), COLORS[0], 20.0));
        e.tool = Tool::Select;
        e.selected = vec![1];
        let tb = e.shapes[1].bounds();
        e.sel_drag = Some(SelDrag::Move { start: tb.min, orig: e.shapes.clone() });
        // The text's top 3 px under the box's drawn bottom (160 + 5): it sits right against the
        // outside of the line.
        e.drag_select(Pos2::new(300.0, 168.0), 6.0, false, false);
        assert!((e.shapes[1].bounds().min.y - 165.0).abs() < 0.01, "top {:?}", e.shapes[1].bounds());
        assert!(e.guide_lines.contains(&Guide::H(165.0)));
        // Its left 3 px right of the box's drawn right side (200 + 5): against it too.
        e.guide_lines.clear();
        e.drag_select(Pos2::new(208.0, 230.0), 6.0, false, false);
        assert!((e.shapes[1].bounds().min.x - 205.0).abs() < 0.01, "left {:?}", e.shapes[1].bounds());
        assert!(e.guide_lines.contains(&Guide::V(205.0)));
        e.guide_lines.clear();
        // Its bottom 2 px above the box's drawn bottom: bottoms meet on one line.
        e.drag_select(Pos2::new(300.0, 163.0 - tb.height()), 6.0, false, false);
        assert!((e.shapes[1].bounds().max.y - 165.0).abs() < 0.01, "bottom {:?}", e.shapes[1].bounds());
        assert!(e.guide_lines.contains(&Guide::H(165.0)));
        // Its left edge to the box's drawn left (100 - 5).
        e.guide_lines.clear();
        e.drag_select(Pos2::new(97.0, 230.0), 6.0, false, false);
        assert!((e.shapes[1].bounds().min.x - 95.0).abs() < 0.01);
        e.end_select_drag(1.0);
        // Resizing a box: its drawn bottom meets the other's drawn bottom.
        e.add_for_test(Shape::new(Kind::Rect, Pos2::new(250.0, 20.0), Pos2::new(300.0, 60.0), Style { color: COLORS[0], width: 10.0, fill: false, ..STYLE }));
        e.selected = vec![2];
        let from = e.selection_bounds().unwrap();
        e.sel_drag = Some(SelDrag::Resize { sx: 0, sy: 1, start: from.max, from, angle: 0.0, orig: e.shapes.clone() });
        // Bottom pulled to 158: drawn bottom 163, 2 px from the other box's drawn bottom (165).
        e.drag_select(Pos2::new(from.max.x, 158.0), 6.0, false, false);
        assert!((ends(&e.shapes[2]).1.y - 160.0).abs() < 0.01, "{:?}", e.shapes[2]);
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
            e.add_for_test(Shape::new(Kind::Rect, Pos2::new(x, 60.0), Pos2::new(x + 100.0, 120.0), Style { color: COLORS[0], width: 10.0, fill: false, ..STYLE }));
        }
        e.tool = Tool::Rect;
        e.style.width = 6.0;
        drag(&mut e, Pos2::new(98.0, 200.0), Pos2::new(608.0, 290.0));
        let r = e.shapes[2].outer_bounds();
        assert!((r.min.x - 95.0).abs() < 0.01 && (r.max.x - 605.0).abs() < 0.01, "{r:?}");
        drag(&mut e, Pos2::new(98.0, 400.0), Pos2::new(107.0, 490.0));
        assert!(e.shapes[3].outer_bounds().width() > 8.0, "{:?}", e.shapes[3]);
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
        let (a, b) = ends(&s);
        assert!(s.kind == Kind::Arrow && a.y == b.y && (b.x - 400.0).abs() < 0.1, "{s:?}");
        let (s, _) = draw(Tool::Line, p(300.0, 500.0), p(390.0, 420.0));
        let (a, b) = ends(&s);
        assert!(s.kind == Kind::Line && ((b.x - a.x) + (b.y - a.y)).abs() < 0.01 && b.x > 380.0, "{s:?}");
        // From the picture's right edge straight down: the square is on the picture.
        let (s, _) = draw(Tool::Rect, p(900.0, 100.0), p(900.0, 200.0));
        let r = s.outer_bounds();
        assert!(r.width() > 90.0 && r.max.x <= 900.01, "{r:?}");
        // The picture's middle is at 450: the side goes there, and the box stays square.
        let (s, g) = draw(Tool::Rect, p(300.0, 100.0), p(441.0, 130.0));
        let r = s.outer_bounds();
        assert!((r.max.x - 450.0).abs() < 0.01 && (r.width() - r.height()).abs() < 0.01, "{r:?}");
        assert_eq!(g, [Guide::V(450.0)]);
        // Up and to the left, further than there's room above.
        let (s, _) = draw(Tool::Ellipse, p(800.0, 80.0), p(560.0, 40.0));
        let r = s.bounds();
        assert!((r.width() - r.height()).abs() < 0.01 && (r.width() - 80.0).abs() < 3.0, "{r:?}");

        // The end of a line that's there.
        e.tool = Tool::Select;
        e.guides = false;
        e.selected = vec![0];
        e.sel_drag = Some(SelDrag::Point { i: 1, orig: e.shapes.clone() });
        e.drag_select(p(212.0, 380.0), 5.0, false, true);
        let (a, b) = ends(&e.shapes[0]);
        assert!(a.x == b.x && (b.y - 380.0).abs() < 0.1, "{:?}", e.shapes[0]);
        // A corner with Shift: the line shown is the one its side is on.
        e.guides = true;
        e.sel_drag = None;
        let of = |a, b| Shape::new(Kind::Rect, a, b, Style { color: COLORS[0], width: 4.0, fill: false, ..STYLE });
        e.shapes = vec![of(p(100.0, 100.0), p(300.0, 200.0)), of(p(452.0, 500.0), p(600.0, 600.0))];
        e.guide_lines.clear();
        e.sel_drag = Some(SelDrag::Resize { sx: 1, sy: 1, start: p(300.0, 200.0), from: e.shapes[0].bounds(), angle: 0.0, orig: e.shapes.clone() });
        e.drag_select(p(400.0, 271.0), 8.0, false, true);
        let (r, o) = (e.shapes[0].bounds(), e.shapes[0].outer_bounds());
        assert!((r.width() - 2.0 * r.height()).abs() < 0.01, "{r:?}");
        assert!((o.max.x - 450.0).abs() < 0.01 && e.guide_lines == [Guide::V(450.0)], "{o:?} {:?}", e.guide_lines);
        // A narrow one doesn't shoot off to a line its side comes near, nor fall together on one
        // at the side that stays.
        let mut pull = |b: Pos2, top: f32, to: Pos2| {
            e.shapes[0] = of(p(400.0, 100.0), b);
            e.shapes[1] = of(p(452.0, top), p(600.0, top + 60.0));
            e.guide_lines.clear();
            e.held = [None; 2];
            e.sel_drag = Some(SelDrag::Resize { sx: 1, sy: 1, start: b, from: e.shapes[0].bounds(), angle: 0.0, orig: e.shapes.clone() });
            e.drag_select(to, 10.0, false, true);
            (e.shapes[0].bounds().height(), e.guide_lines.clone())
        };
        let (h, g) = pull(p(441.0, 400.0), 600.0, p(441.0, 420.0));
        assert!((h - 320.0).abs() < 0.01 && g.is_empty(), "{h} {g:?}");
        let (h, g) = pull(p(420.0, 200.0), 100.0, p(420.0, 107.0));
        assert!((h - 7.0).abs() < 0.01 && g.is_empty(), "{h} {g:?}");
    }

    /// The pen goes straight while Shift is down, in steps of 45 degrees, and then on as the hand goes.
    #[test]
    fn shift_holds_the_pen_straight() {
        let mut e = white(1000, 800);
        e.set_tool(Tool::Pen);
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0));
        e.place(rect, 1.0);
        let mut touch = |press, x: f32, y: f32, shift| {
            let at = e.to_screen(pos2(x, y));
            e.touch(Touch { press, at, rect, button: MouseButton::Left, clicks: 1, mods: Modifiers { shift, ..Default::default() } });
        };
        touch(Press::Down, 100.0, 100.0, false);
        touch(Press::Drag, 100.0, 200.0, false);
        touch(Press::Drag, 300.0, 210.0, true);
        touch(Press::Drag, 400.0, 215.0, true);
        // (Shift is let go first, and the hand slips a little.)
        touch(Press::Drag, 400.0, 215.0, false);
        touch(Press::Drag, 402.0, 217.0, false);
        touch(Press::Drag, 420.0, 300.0, false);
        // Held again: straight on from here.
        touch(Press::Drag, 424.0, 400.0, true);
        touch(Press::Drag, 424.0, 400.0, false);
        // And once more, another way.
        touch(Press::Drag, 500.0, 404.0, true);
        touch(Press::Drag, 500.0, 404.0, false);
        touch(Press::Up, 500.0, 404.0, false);
        let Place::Way(points) = &e.shapes[0].place else { panic!() };
        let near = |p: Pos2, x: f32, y: f32| p.distance(pos2(x, y)) < 0.1;
        assert!(near(points[0], 100.0, 100.0) && near(points[1], 100.0, 200.0) && near(points[2], 400.0, 200.0) && near(points[3], 420.0, 300.0) && near(points[4], 420.0, 400.0) && near(points[5], 500.0, 400.0), "{points:?}");
        assert_eq!((e.shapes.len(), points.len()), (1, 6));
    }

    /// Bends: added where the arrow is right-clicked, dragged, removed; one undo step each. The
    /// arrow is picked, moved, turned, stretched and saved along its curve.
    #[test]
    fn arrows_bend() {
        let right = |e: &mut Editor, at: Pos2| {
            point(e, Press::Down, MouseButton::Right, at);
            point(e, Press::Up, MouseButton::Right, at);
        };
        let pts = |e: &Editor| e.shapes[0].line().unwrap().to_vec();
        let near = |a: Pos2, b: Pos2| a.distance(b) < 0.6;
        let p = Pos2::new;
        let mut e = white(900, 700);
        e.guides = false;
        e.add_for_test(Shape::new(Kind::Arrow, p(100.0, 300.0), p(500.0, 300.0), Style { color: Color32::BLACK, width: 6.0, ..STYLE }));
        let straight = e.flatten();
        right(&mut e, p(300.0, 303.0));
        assert_eq!(e.selected, [0]);
        e.add_bend();
        assert!(near(pts(&e)[1], p(300.0, 300.0)), "on the arrow itself: {:?}", pts(&e));
        assert_eq!(e.flatten(), straight, "a new bend changes nothing yet");
        // Pulled up, then another one in the second half, pulled down.
        drag(&mut e, p(300.0, 300.0), p(300.0, 200.0));
        assert!(near(pts(&e)[1], p(300.0, 200.0)), "{:?}", pts(&e));
        assert_eq!(e.steps.len(), 3);
        let one = e.shapes[0].clone();
        let on = curve(&pts(&e));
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
        assert!(two.iter().all(|&q| e.shapes[0].hit(q, 1.0) == 2));
        assert_eq!(e.shapes[0].hit(p(200.0, 300.0), 2.0), 0);
        // Dragged beside its points it moves as a whole.
        let way = curve(&two);
        let grab = way[way.len() / 6];
        drag(&mut e, grab, grab + vec2(50.0, 40.0));
        assert!(pts(&e).iter().zip(&two).all(|(a, b)| near(*a, *b + vec2(50.0, 40.0))), "{:?}", pts(&e));
        e.undo();
        assert_eq!(pts(&e), two);
        // Saved along the curve, inside the box it's said to take.
        let (img, r) = (e.flatten(), e.shapes[0].outer_bounds());
        assert!(img.get_pixel(300, 200)[0] < 60 && img.get_pixel(200, 300)[0] > 200);
        let dark = img.enumerate_pixels().filter(|x| x.2[0] < 128).fold(Rect::NOTHING, |r, x| r.union(Rect::from_min_size(p(x.0 as f32, x.1 as f32), vec2(1.0, 1.0))));
        assert!(r.expand(1.0).contains_rect(dark) && dark.expand(2.0).contains_rect(r), "{dark:?} in {r:?}");
        // The head points along the last part: here back up to the right.
        let (_, head) = arrow_parts(&two, 6.0);
        let dir = head[0] - head[1].lerp(head[2], 0.5);
        assert!(dir.x > 0.0 && dir.y < -dir.x, "{dir:?}");
        // Turned and stretched, every point goes along.
        let mut s = e.shapes[0].clone();
        s.rotate(p(0.0, 0.0), std::f32::consts::PI);
        assert!(s.line().unwrap().iter().zip(&two).all(|(a, b)| near(*a, p(-b.x, -b.y))));
        s.remap(Rect::from_two_pos(p(0.0, 0.0), p(1.0, 1.0)), Rect::from_two_pos(p(0.0, 0.0), p(2.0, 2.0)));
        assert!(s.line().unwrap().iter().zip(&two).all(|(a, b)| near(*a, p(-2.0 * b.x, -2.0 * b.y))));
        // Right-click on a bend: it can go again.
        e.selected = vec![0];
        right(&mut e, two[2]);
        assert_eq!(e.bend_at(e.menu_at.unwrap()), Some(1));
        e.remove_bend();
        assert_eq!(e.shapes[0], one);
        // Points on one spot do no harm.
        assert!(curve(&[p(5.0, 5.0); 4]).iter().all(|q| q.x.is_finite() && q.y.is_finite()));
        let (shaft, head) = arrow_parts(&[p(5.0, 5.0); 3], 4.0);
        assert!(shaft.iter().chain(&head).all(|q| q.x.is_finite()));
    }

    /// With one text selected, letters are for it and not for the tools; everything else still is
    /// the editor's.
    #[test]
    fn letters_go_to_the_selected_text() {
        let mut e = white(400, 300);
        for y in [50.0, 150.0] {
            e.add_for_test(words("Note", Pos2::new(50.0, y), COLORS[0], 30.0));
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
        e.add_for_test(words("Note", Pos2::new(200.0, 200.0), color, 40.0));
        e.add_for_test(Shape::new(Kind::Rect, a, b, Style { color: color, width: 4.0, fill: false, ..STYLE }));
        let at = e.shapes[0].bounds().center();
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
            let (r, a) = s.frame().unwrap();
            rotate_about(r.min, r.center(), a)
        };
        e.shapes[0].rotate(at, 1.2);
        let (turned, was) = (e.shapes[0].clone(), begins(&e.shapes[0]));
        (e.tool, e.selected) = (Tool::Select, vec![0]);
        double(&mut e, at, Vec2::ZERO);
        e.typing.as_mut().unwrap().1 = "Note Note Note".into();
        e.commit_typing();
        assert!(begins(&e.shapes[0]).distance(was) < 0.01 && e.shapes[0] != turned, "{:?}", e.shapes[0]);
        e.shapes[0] = turned;
        e.add_for_test(Shape::new(Kind::Highlight, a, b, Style { color: color, ..STYLE }));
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
        e.add_for_test(Shape::new(Kind::Rect, Pos2::new(10.0, 10.0), Pos2::new(60.0, 40.0), Style { color: COLORS[0], width: 4.0, fill: false, ..STYLE }));
        e.add_for_test(words("Note", Pos2::new(100.0, 100.0), COLORS[1], 24.0));
        assert!(!e.copy_selected(), "nothing selected: the picture is copied instead");
        e.selected = vec![0];
        assert!(e.copy_selected());
        e.paste(None);
        e.paste(None);
        assert_eq!(e.shapes.len(), 4);
        assert!(ends(&e.shapes[2]).0 == Pos2::new(26.0, 26.0));
        assert!(ends(&e.shapes[3]).0 == Pos2::new(42.0, 42.0));
        assert_eq!(e.selected, vec![3]);
        // Into another picture too.
        let mut other = Editor::new(base, None, None);
        other.paste(None);
        assert_eq!(other.shapes.len(), 1);
        // Duplicate the text; cut it.
        e.selected = vec![1];
        e.duplicate_selected();
        assert!(ends(&e.shapes[4]).0 == Pos2::new(116.0, 116.0) && e.shapes[4].words() == Some("Note"));
        e.selected = vec![4];
        assert!(e.copy_selected());
        e.delete_selected();
        assert_eq!(e.shapes.len(), 4);
        let pic = drawing_picture(&[e.shapes[0].clone()], e.area()).unwrap();
        assert_eq!(pic.dimensions(), (54, 34), "the box with its line, cut to size");
        assert_eq!(pic.get_pixel(27, 17)[3], 0, "see-through inside");
        // Each is the part of the whole drawing where it is, also at an edge and between the pixels.
        let marks = Style { color: COLORS[0], width: 5.0, fill: false, ..STYLE };
        let (w, h) = e.base.dimensions();
        for shape in [e.shapes[0].clone(), Shape::new(Kind::Ellipse, pos2(31.25, 20.5), pos2(77.5, 61.75), marks), Shape::new(Kind::Arrow, pos2(-9.5, 12.0), pos2(40.25, 33.5), marks)] {
            let r = shape.outer_bounds().intersect(e.area());
            let (x, y) = (r.min.x.floor() as u32, r.min.y.floor() as u32);
            let some = [shape];
            let (got, all) = (drawing_picture(&some, e.area()).unwrap(), render(RgbaImage::new(w, h), &some));
            for (at_x, at_y, p) in got.enumerate_pixels() {
                let right = all.get_pixel(x + at_x, y + at_y);
                assert!(p.0.iter().zip(right.0).all(|(a, b)| a.abs_diff(b) <= 2), "{p:?} is not {right:?} at {at_x}, {at_y}");
            }
        }
    }

    /// Text is saved with the font and size the screen shows, and its box is where its letters are.
    #[test]
    fn saved_text_matches_its_box() {
        if label_font().is_none() {
            return;
        }
        let base = RgbaImage::from_pixel(300, 120, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        let t = words("Hello", Pos2::new(20.0, 20.0), Color32::BLACK, 40.0);
        // Its box is its letters with the same room on every side.
        assert_eq!(t.bounds(), text_ink(Pos2::new(20.0, 20.0), "Hello", 40.0).expand(TEXT_MARGIN * 40.0));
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

    /// Also in a part of the picture: nothing is left of a drawing that was taken back.
    #[test]
    fn a_drawing_taken_back_is_no_edit() {
        let mut e = Editor::new(RgbaImage::from_pixel(60, 60, image::Rgba([9, 9, 9, 255])), None, None);
        e.part = Some(Rect::from_min_size(pos2(10.0, 10.0), vec2(30.0, 20.0)));
        e.add_for_test(Shape::new(Kind::Rect, pos2(12.0, 12.0), pos2(30.0, 25.0), Style { fill: true, ..STYLE }));
        let drawn = e.finish();
        assert!(!e.is_original(&drawn));
        e.undo();
        let back = e.finish();
        assert!(e.is_original(&back) && !e.unsaved(), "nothing is left to ask about");
    }

    /// Turning with the grip: near a quarter turn it settles on it (Alt: freely); a turned box is
    /// picked, drawn and saved turned, and resizes along its own sides.
    #[test]
    fn turn_shapes() {
        use std::f32::consts::FRAC_PI_2;
        let base = RgbaImage::from_pixel(300, 300, image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(base, None, None);
        e.add_for_test(Shape::new(Kind::Rect, Pos2::new(100.0, 130.0), Pos2::new(200.0, 170.0), Style { color: Color32::BLACK, width: 4.0, fill: true, ..STYLE }));
        e.tool = Tool::Select;
        e.selected = vec![0];
        assert!(e.handles(&|p: Pos2| p).iter().any(|h| h.0 == Handle::Rotate), "a turning grip");
        let c = Pos2::new(150.0, 150.0);
        // From straight above the middle to 3 degrees short of straight right: a quarter turn.
        let start = c + vec2(0.0, -50.0);
        e.sel_drag = Some(SelDrag::Rotate { center: c, start: (start - c).angle(), base: 0.0, turned: 0.0, orig: e.shapes.clone() });
        let a = (87f32 - 90.0).to_radians();
        e.drag_select(c + vec2(a.cos(), a.sin()) * 50.0, 5.0, false, false);
        assert!((e.shapes[0].frame().unwrap().1 - FRAC_PI_2).abs() < 1e-4, "{:?}", e.shapes[0]);
        let b = e.shapes[0].bounds();
        assert!((b.width() - 40.0).abs() < 0.01 && (b.height() - 100.0).abs() < 0.01, "a quarter turn swaps its sides: {b:?}");
        // Alt: not settled.
        e.drag_select(c + vec2(a.cos(), a.sin()) * 50.0, 5.0, true, false);
        assert!((e.shapes[0].frame().unwrap().1 - 87f32.to_radians()).abs() < 1e-3);
        e.end_select_drag(1.0);
        assert_eq!(e.steps.len(), 2, "the turn is one undo step");
        // Turned 87 degrees: picked where it is now, not where it was.
        assert_eq!(e.hit_at(Pos2::new(150.0, 105.0), 1.0), Some(0));
        assert_eq!(e.hit_at(Pos2::new(110.0, 150.0), 1.0), None);
        // Saved turned (a quarter turn: dark at the top middle, light at the left middle).
        e.shapes[0] = turned(Shape::new(Kind::Rect, Pos2::new(100.0, 130.0), Pos2::new(200.0, 170.0), Style { color: Color32::BLACK, width: 4.0, fill: true, ..STYLE }), FRAC_PI_2);
        let out = e.flatten();
        assert!(out.get_pixel(150, 108)[0] < 50 && out.get_pixel(108, 150)[0] > 200);
        // Resized from its own bottom side (on screen the right, a quarter turn on).
        e.selected = vec![0];
        let (from, angle) = e.sel_frame().unwrap();
        e.sel_drag = Some(SelDrag::Resize { sx: 0, sy: 1, start: c, from, angle, orig: e.shapes.clone() });
        // Its own "down" now points left on screen: 10 px further left adds 10 to its height.
        e.drag_select(c + vec2(-10.0, 0.0), 5.0, false, false);
        let b = e.shapes[0].bounds();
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
            let out = render(RgbaImage::from_pixel(260, 200, image::Rgba([255; 4])), &[turned(words(text, pos, Color32::BLACK, 40.0), angle)]);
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
            let out = render(RgbaImage::from_pixel(400, 100, image::Rgba([255; 4])), &[words(text, pos, Color32::BLACK, 40.0)]);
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
        let mut t = words("WIDE TEXT", Pos2::new(40.0, 80.0), Color32::BLACK, 24.0);
        let c = t.bounds().center();
        t.rotate(c, std::f32::consts::FRAC_PI_2);
        // The letters, turned: the box around them.
        let b = hull(&corners(text_ink(ends(&t).0, "WIDE TEXT", 24.0), t.frame().unwrap().1));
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
        let mut t = words("Hi", Pos2::new(10.0, 10.0), Color32::BLACK, 20.0);
        let from = t.bounds();
        let to = Rect::from_min_size(from.min, from.size() * 2.0);
        t.remap(from, to);
        assert!((t.style.size - 40.0).abs() < 0.01);

        let base = RgbaImage::from_pixel(200, 200, image::Rgba([0, 0, 0, 255]));
        let mut e = Editor::new(base, None, None);
        e.add_for_test(Shape::new(Kind::Arrow, Pos2::new(10.0, 10.0), Pos2::new(50.0, 10.0), Style { color: Color32::WHITE, width: 4.0, ..STYLE }));
        e.tool = Tool::Select;
        e.selected = vec![0];
        assert_eq!(e.handles(&|p: Pos2| p).len(), 2);
        e.sel_drag = Some(SelDrag::Point { i: 1, orig: e.shapes.clone() });
        e.drag_select(Pos2::new(98.0, 60.0), 4.0, false, false);
        e.end_select_drag(1.0);
        // The end lands on the picture's middle (100), a guideline.
        assert!(ends(&e.shapes[0]) == (Pos2::new(10.0, 10.0), Pos2::new(100.0, 60.0)));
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
                0 => pixels,
                turns => crate::imgtools::turned(&pixels, turns),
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
