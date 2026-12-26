//! Looking at a picture: all of it in the middle of its area, or nearer and moved along. The wheel moves it,
//! with Ctrl it zooms at the pointer, as in the time line of the video editor. For each window that shows one.

use crate::icons::{geo::*, Brush, Pic};
use gpui::{px, App, PinchEvent, ScrollEvent};
use image::RgbaImage;
use std::ops::Range;
use std::sync::Arc;

pub const TIP: &str = "How large the picture is shown. Ctrl + wheel zooms. The wheel moves the picture, with Shift sideways. You can also drag it with the middle button. Ctrl+0 shows all of it, Ctrl+1 its real size.";

/// Nearest: a pixel of the picture is this many of the screen wide.
const MOST: f32 = 16.0;
/// One step of the wheel or of a key.
const STEP: f32 = 1.25;
/// What a step of the wheel is, in lines, and how far a line moves the picture.
const LINES: f32 = 3.0;
const LINE: f32 = 20.0;
/// Between the picture and the edge of its area, at least.
const BESIDE: f32 = 4.0;

/// Looked at nearer than all of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Zoom {
    /// Pixels of the screen for each one of the picture. (So 1 stays sharp on another screen too.)
    scale: f32,
    /// The place in the picture that's in the middle of its area.
    middle: Pos2,
}

/// How a picture is looked at.
pub struct Zoomed {
    /// Where the picture is in the window, and its scale.
    pub view: (Rect, f32),
    /// The area it's shown in.
    pub canvas: Rect,
    /// Its own size.
    size: [u32; 2],
    /// None: all of it.
    zoom: Option<Zoom>,
    /// It was put somewhere, and nothing moves it.
    fixed: bool,
    /// Pixels of the screen for each of the window's points.
    ppp: f32,
    /// Where the pointer was last while it moves the picture.
    moving: Option<Pos2>,
    near: Option<Near>,
}

/// The seen part of the picture, made for the pixels of the screen: the graphics card alone would blur them,
/// and a picture that is too large for it is there only smaller.
struct Near {
    of: Arc<RgbaImage>,
    scale: f32,
    /// In pixels of the screen, from the picture's corner, across and down.
    part: [Range<u32>; 2],
    pic: Pic,
}

pub enum Key {
    Nearer,
    Farther,
    /// All of it.
    All,
    /// One pixel of the screen for each of its own.
    Real,
}

impl Key {
    /// Which one it is with Ctrl.
    pub fn of(key: &str) -> Option<Key> {
        Some(match key {
            // (The words are the number pad's on Linux.)
            "+" | "=" | "add" => Key::Nearer,
            "-" | "subtract" => Key::Farther,
            "0" => Key::All,
            "1" => Key::Real,
            _ => return None,
        })
    }
}

impl Default for Zoomed {
    fn default() -> Self {
        Zoomed { view: (Rect::NOTHING, 1.0), canvas: Rect::NOTHING, size: [1, 1], zoom: None, fixed: false, ppp: 1.0, moving: None, near: None }
    }
}

impl Zoomed {
    pub fn to_screen(&self, p: Pos2) -> Pos2 {
        self.view.0.min + p.to_vec2() * self.view.1
    }

    /// The place in the picture under one in the window, also beside it.
    pub fn under(&self, p: Pos2) -> Pos2 {
        ((p - self.view.0.min) / self.view.1).to_pos2()
    }

    /// The same without the rounding to whole pixels, that would add up over many steps.
    fn exactly_under(&self, p: Pos2) -> Pos2 {
        self.zoom.map_or(self.under(p), |z| z.middle + (p - self.canvas.center()) / self.view.1)
    }

    /// What can be seen of it, once it's laid somewhere.
    pub fn seen(&self) -> Option<Rect> {
        let c = self.canvas;
        (c != Rect::NOTHING).then(|| Rect::from_min_max(self.under(c.min), self.under(c.max)))
    }

    /// All of the picture in this area: at most one picture pixel per screen pixel (also on scaled-up screens).
    fn whole(&self, canvas: Rect, ppp: f32) -> f32 {
        let [iw, ih] = self.size.map(|v| v as f32);
        ((canvas.width() - 2.0 * BESIDE) / iw).min((canvas.height() - 2.0 * BESIDE) / ih).min(1.0 / ppp).max(0.02)
    }

    /// Lay the picture into the canvas, all of it or as it's zoomed, and on whole screen pixels, so a picture
    /// shown at its size is exactly sharp.
    pub fn place(&mut self, size: [u32; 2], canvas: Rect, ppp: f32) {
        (self.size, self.canvas, self.ppp, self.fixed) = (size, canvas, ppp, false);
        let whole = self.whole(canvas, ppp);
        let scale = self.zoom.map_or(whole, |z| (z.scale / ppp).max(whole));
        let size = vec2(size[0] as f32, size[1] as f32) * scale;
        let mut corner = canvas.center() - size / 2.0;
        if let Some(z) = &mut self.zoom {
            // It leaves no empty room at a side where there is more of it.
            let along = |middle: f32, start: f32, end: f32, size: f32| {
                let (least, most) = (end - BESIDE - size, start + BESIDE);
                let at = (start + end) / 2.0;
                if least >= most { at - size / 2.0 } else { (at - middle * scale).clamp(least, most) }
            };
            corner = pos2(along(z.middle.x, canvas.min.x, canvas.max.x, size.x), along(z.middle.y, canvas.min.y, canvas.max.y, size.y));
            z.middle = ((canvas.center() - corner) / scale).to_pos2();
        }
        let snap = |v: f32| (v * ppp).round() / ppp;
        self.view = (Rect::from_min_size(pos2(snap(corner.x), snap(corner.y)), size), scale);
    }

    /// Put here in the window, with this scale. Only `canvas` can be seen of it.
    pub fn put(&mut self, view: (Rect, f32), canvas: Rect, ppp: f32) {
        (self.view, self.canvas, self.ppp, self.fixed) = (view, canvas, ppp, true);
    }

    /// Whether it can be zoomed: it's laid into its area, and not put somewhere.
    pub fn can_zoom(&self) -> bool {
        !self.fixed && self.canvas != Rect::NOTHING && self.view.1 > 0.0
    }

    #[cfg(test)]
    pub fn zoomed(&self) -> bool {
        self.zoom.is_some()
    }

    /// Screen pixels for each pixel of the picture.
    pub fn scale(&self) -> f32 {
        self.view.1 * self.ppp
    }

    /// This near, with what's at `at` in the window staying there.
    fn zoom_to(&mut self, scale: f32, at: Pos2) {
        let whole = self.whole(self.canvas, self.ppp) * self.ppp;
        let (point, scale) = (self.exactly_under(at), scale.min(MOST));
        self.zoom = (scale > whole * 1.001).then(|| Zoom { scale, middle: point + (self.canvas.center() - at) * (self.ppp / scale) });
        self.place(self.size, self.canvas, self.ppp);
    }

    /// `factor` times as near. On its way it stops once where one pixel is one of the screen.
    fn zoom_by(&mut self, factor: f32, at: Pos2) {
        let (from, to) = (self.scale(), self.scale() * factor);
        let past = (from < 0.999 && to > 1.0) || (from > 1.001 && to < 1.0);
        self.zoom_to(if past { 1.0 } else { to }, at);
    }

    /// Whether there is more of it than can be seen.
    fn has_more(&self) -> bool {
        let r = self.view.0;
        self.can_zoom() && (r.width() > self.canvas.width() || r.height() > self.canvas.height())
    }

    /// Move it along, as far as there is more of it.
    fn move_by(&mut self, by: Vec2) {
        if !self.has_more() {
            return;
        }
        self.zoom = Some(Zoom { scale: self.scale(), middle: self.exactly_under(self.canvas.center() - by) });
        self.place(self.size, self.canvas, self.ppp);
    }

    /// Whether the pointer moves the picture now.
    pub fn moving(&self) -> bool {
        self.moving.is_some()
    }

    /// The button that moves the picture is down at a place in the window (None: not any more).
    pub fn move_with(&mut self, at: Option<Pos2>) {
        if let (Some(from), Some(at)) = (self.moving, at) {
            self.move_by(at - from);
        }
        self.moving = at.filter(|_| self.has_more());
    }

    /// Such a key was pressed. Whether there is something to zoom.
    pub fn key(&mut self, key: Key) -> bool {
        if !self.can_zoom() {
            return false;
        }
        let middle = self.canvas.center();
        match key {
            Key::Nearer => self.zoom_by(STEP, middle),
            Key::Farther => self.zoom_by(1.0 / STEP, middle),
            Key::All => {
                self.show_all();
                self.place(self.size, self.canvas, self.ppp);
            }
            Key::Real => self.zoom_to(1.0, middle),
        }
        true
    }

    /// All of it again, from the next time that it's laid.
    pub fn show_all(&mut self) {
        self.zoom = None;
    }

    /// The wheel or two fingers over the picture: along, or with Ctrl nearer and farther.
    pub fn wheel(&mut self, e: &ScrollEvent) {
        if !self.can_zoom() {
            return;
        }
        let by = Pos2::from(e.delta.pixel_delta(px(LINE))).to_vec2();
        if e.modifiers.control {
            // (Windows can be set to many lines for one step of the wheel. It's one step here.)
            let by = if by.y != 0.0 { by.y } else { by.x };
            self.zoom_by(STEP.powf((by / (LINES * LINE)).clamp(-1.0, 1.0)), e.position.into());
        } else {
            // (Some systems turn it sideways for Shift themselves.)
            let by = if e.modifiers.shift && by.x == 0.0 { vec2(by.y, 0.0) } else { by };
            // (Or to a whole page.)
            let most = self.canvas.size() * 0.9;
            self.move_by(vec2(by.x.clamp(-most.x, most.x), by.y.clamp(-most.y, most.y)));
        }
    }

    pub fn pinch(&mut self, e: &PinchEvent) {
        if self.can_zoom() {
            self.zoom_by((1.0 + e.delta).max(0.1), e.position.into());
        }
    }

    /// "63%": how large it's shown, once it is.
    pub fn percent(&self) -> String {
        if self.canvas == Rect::NOTHING { String::new() } else { format!("{}%", (self.scale() * 100.0).round().max(1.0)) }
    }

    /// The picture, as sharp as the screen can show it.
    pub fn paint(&mut self, b: &mut Brush, base: &Arc<RgbaImage>, pic: &Pic) {
        let scale = self.scale();
        // (Not for one that is put somewhere: that has the size of its pixels.)
        if self.fixed || scale <= pic.finest() * 1.001 {
            self.free(b.cx);
            return b.pic(self.view.0, pic, 0.0);
        }
        let (c, ppp) = (self.canvas, self.ppp);
        let (corner, size) = (self.view.0.min.to_vec2() * ppp, [base.width(), base.height()].map(|v| (v as f32 * scale).ceil() as u32));
        // So much more on each side that it isn't made again for each step.
        let part = |more: f32| -> [Range<u32>; 2] {
            let one = |start: f32, end: f32, corner: f32, size: u32| {
                let more = (end - start) * more;
                let (from, to) = ((start - more - corner.round()).floor().max(0.0) as u32, (end + more - corner.round()).ceil().max(0.0) as u32);
                from.min(size)..to.min(size)
            };
            [one(c.min.x * ppp, c.max.x * ppp, corner.x, size[0]), one(c.min.y * ppp, c.max.y * ppp, corner.y, size[1])]
        };
        let needs = part(0.0);
        if needs.iter().any(|r| r.is_empty()) {
            return;
        }
        let holds = |n: &Near| Arc::ptr_eq(&n.of, base) && n.scale == scale && n.part.iter().zip(&needs).all(|(has, needs)| has.start <= needs.start && has.end >= needs.end);
        if !self.near.as_ref().is_some_and(holds) {
            self.free(b.cx);
            let part = part(0.125);
            let pic = Pic::shown(crate::icons::render_image(crate::shrink::at_scale(base, f64::from(scale), &part)));
            self.near = Some(Near { of: base.clone(), scale, part, pic });
        }
        if let Some(Near { part: [x, y], pic, .. }) = &self.near {
            let at = vec2(corner.x.round() + x.start as f32, corner.y.round() + y.start as f32) / ppp;
            b.pic(Rect::from_min_size(at.to_pos2(), vec2(x.len() as f32, y.len() as f32) / ppp), pic, 0.0);
        }
    }

    /// What it made goes off the graphics card.
    pub fn free(&mut self, cx: &mut App) {
        if let Some(near) = self.near.take() {
            near.pic.free(cx);
        }
    }
}
