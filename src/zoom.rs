//! Looking at a picture: all of it in the middle of its area, or nearer and moved along. The wheel moves it,
//! with Ctrl it zooms at the pointer, as in the time line of the video editor. For each window that shows one.

use crate::icons::{geo::*, Brush, Pic};
use gpui::{point, px, App, EntityId, PinchEvent, Pixels as Points, Point, RenderImage, ScrollDelta, ScrollEvent, ScrollHandle, Window};
use image::RgbaImage;
use std::ops::Range;
use std::sync::Arc;

/// What the size in percent says. `drags`: what moves the picture there.
pub fn tip(drags: &str) -> String {
    format!("How large the picture is shown. Ctrl + wheel zooms. The wheel moves the picture, with Shift sideways. You can also drag it with {drags}. Ctrl+0 shows all of it, Ctrl+1 its real size.")
}

/// Nearest: a pixel of the picture is this many of the screen wide.
const MOST: f32 = 16.0;
/// One step of the wheel or of a key.
const STEP: f32 = 1.25;
/// What a step of the wheel is, in lines, and how far a line moves the picture.
const LINES: f32 = 3.0;
const LINE: f32 = 20.0;
/// Between the picture and the edge of its area, at least.
const BESIDE: f32 = 4.0;
/// All of a very long picture isn't smaller than this, unless it fills its area.
const LEAST: f32 = 0.02;

/// Another size than all of it has.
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
    /// All of it is as large as its area, also a small one, and goes to its edges.
    fills: bool,
    /// It was put somewhere, and nothing moves it.
    fixed: bool,
    /// Pixels of the screen for each of the window's points.
    ppp: f32,
    /// Where the pointer was last while it moves the picture.
    moving: Option<Pos2>,
    along: Option<Along>,
    near: Option<Near>,
}

/// The wheel moves the picture along, as it does the pages. Only until something else moves it.
struct Along {
    /// How far it's scrolled: 0 at its start, below 0 further on.
    scroll: ScrollHandle,
    /// Where the picture has followed it to.
    at: Point<Points>,
}

/// The seen part of the picture, made for the pixels of the screen: the graphics card alone would blur them,
/// and a picture that is too large for it is there only smaller.
struct Near {
    of: Pixels,
    scale: f32,
    /// In pixels of the screen, from the picture's corner, across and down.
    part: [Range<u32>; 2],
    pic: Pic,
}

/// The picture's own pixels, as the one who shows it has them.
#[derive(Clone)]
pub enum Pixels {
    Kept(Arc<RgbaImage>),
    /// Made for the graphics card (blue, green, red). Its first picture counts.
    Shown(Arc<RenderImage>),
}

impl Pixels {
    fn size(&self) -> [u32; 2] {
        match self {
            Pixels::Kept(p) => [p.width(), p.height()],
            Pixels::Shown(p) => [p.size(0).width.0 as u32, p.size(0).height.0 as u32],
        }
    }

    fn same(&self, other: &Pixels) -> bool {
        match (self, other) {
            (Pixels::Kept(a), Pixels::Kept(b)) => Arc::ptr_eq(a, b),
            (Pixels::Shown(a), Pixels::Shown(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// A part of it at another scale (see `at_scale`), for the graphics card.
    fn part(&self, scale: f32, part: &[Range<u32>; 2]) -> Pic {
        let made = |px: &[u8]| crate::shrink::at_scale(px, self.size(), f64::from(scale), part);
        Pic::shown(match self {
            Pixels::Kept(p) => crate::icons::render_image(made(p.as_raw())),
            Pixels::Shown(p) => crate::icons::frames_to_show(vec![image::Frame::new(made(p.as_bytes(0).unwrap_or_default()))]),
        })
    }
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
        Zoomed { view: (Rect::NOTHING, 1.0), canvas: Rect::NOTHING, size: [1, 1], zoom: None, fills: false, fixed: false, ppp: 1.0, moving: None, along: None, near: None }
    }
}

impl Zoomed {
    /// For a view that shows all of a picture as large as its area allows.
    pub fn filling() -> Self {
        Zoomed { fills: true, ..Default::default() }
    }

    fn beside(&self) -> f32 {
        if self.fills { 0.0 } else { BESIDE }
    }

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

    /// All of the picture in this area: at most one picture pixel per screen pixel (also on scaled-up screens),
    /// unless it fills it.
    fn whole(&self, canvas: Rect, ppp: f32) -> f32 {
        let [iw, ih] = self.size.map(|v| v as f32);
        let beside = 2.0 * self.beside();
        let (least, most) = if self.fills { (f32::MIN_POSITIVE, f32::MAX) } else { (LEAST, 1.0 / ppp) };
        ((canvas.width() - beside) / iw).min((canvas.height() - beside) / ih).min(most).max(least)
    }

    /// Lay the picture into the canvas, all of it or as it's zoomed, and on whole screen pixels, so a picture
    /// shown at its size is exactly sharp.
    pub fn place(&mut self, size: [u32; 2], canvas: Rect, ppp: f32) {
        if (size, canvas, ppp) != (self.size, self.canvas, self.ppp) {
            self.stay();
        }
        (self.size, self.canvas, self.ppp, self.fixed) = (size, canvas, ppp, false);
        let whole = self.whole(canvas, ppp);
        // (A small one that fills its area can be shown at its real size too.)
        let scale = self.zoom.map_or(whole, |z| (z.scale / ppp).max(whole.min(1.0 / ppp)));
        let size = vec2(size[0] as f32, size[1] as f32) * scale;
        let mut corner = canvas.center() - size / 2.0;
        let beside = self.beside();
        if let Some(z) = &mut self.zoom {
            // It leaves no empty room at a side where there is more of it.
            let along = |middle: f32, start: f32, end: f32, size: f32| {
                let (least, most) = (end - beside - size, start + beside);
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
        self.stay();
        (self.view, self.canvas, self.ppp, self.fixed) = (view, canvas, ppp, true);
    }

    /// Whether it can be zoomed: it's laid into its area, and not put somewhere.
    pub fn can_zoom(&self) -> bool {
        !self.fixed && self.canvas != Rect::NOTHING && self.view.1 > 0.0
    }

    /// It isn't all of it, as large as that is.
    pub fn zoomed(&self) -> bool {
        self.zoom.is_some()
    }

    /// Screen pixels for each pixel of the picture.
    pub fn scale(&self) -> f32 {
        let scale = self.view.1 * self.ppp;
        // (At 170 % and some others it comes out beside 1.)
        if (scale - 1.0).abs() < 1e-5 { 1.0 } else { scale }
    }

    /// This near, with what's at `at` in the window staying there.
    fn zoom_to(&mut self, scale: f32, at: Pos2) {
        self.stay();
        let whole = self.whole(self.canvas, self.ppp) * self.ppp;
        let (point, scale) = (self.exactly_under(at), scale.clamp(whole.min(1.0), whole.max(MOST)));
        self.zoom = ((scale / whole - 1.0).abs() > 0.001).then(|| Zoom { scale, middle: point + (self.canvas.center() - at) * (self.ppp / scale) });
        self.place(self.size, self.canvas, self.ppp);
    }

    /// `factor` times as near. On its way it stops once where one pixel is one of the screen.
    fn zoom_by(&mut self, factor: f32, at: Pos2) {
        let (from, to) = (self.scale(), self.scale() * factor);
        let past = (from < 0.999 && to > 1.0) || (from > 1.001 && to < 1.0);
        self.zoom_to(if past { 1.0 } else { to }, at);
    }

    /// Whether there is more of it than can be seen.
    pub fn has_more(&self) -> bool {
        // (Less than half a pixel of the screen comes from rounding.)
        let (r, least) = (self.view.0, 0.5 / self.ppp);
        self.can_zoom() && (r.width() > self.canvas.width() + least || r.height() > self.canvas.height() + least)
    }

    /// Move it along, as far as there is more of it.
    fn move_by(&mut self, by: Vec2) {
        if self.has_more() {
            self.show_at(self.exactly_under(self.canvas.center() - by));
        }
    }

    /// This place in the picture is in the middle.
    fn show_at(&mut self, middle: Pos2) {
        self.zoom = Some(Zoom { scale: self.scale(), middle });
        self.place(self.size, self.canvas, self.ppp);
    }

    /// The way that the wheel gave it ends here.
    pub fn stay(&mut self) {
        if let Some(along) = self.along.take() {
            // A glide ends when it finds another place than its last one. (None is above 0.)
            along.scroll.set_offset(point(px(1.0), px(1.0)));
        }
    }

    /// Goes as far as the wheel has moved it by now. Whether that's another place.
    pub fn follow(&mut self) -> bool {
        let Some(along) = &mut self.along else { return false };
        let at = along.scroll.offset();
        if std::mem::replace(&mut along.at, at) == at {
            return false;
        }
        let corner = self.start() + Pos2::from(at).to_vec2();
        self.show_at(((self.canvas.center() - corner) / self.view.1).to_pos2());
        true
    }

    /// Where the corner of the picture is when its start is seen.
    fn start(&self) -> Pos2 {
        self.canvas.min + vec2(1.0, 1.0) * self.beside()
    }

    /// Whether the pointer moves the picture now.
    pub fn moving(&self) -> bool {
        self.moving.is_some()
    }

    /// The button that moves the picture is down at a place in the window (None: not any more).
    pub fn move_with(&mut self, at: Option<Pos2>) {
        match (self.moving, at) {
            (Some(from), Some(at)) if at != from => {
                self.stay();
                self.move_by(at - from);
            }
            (None, Some(_)) => self.stay(),
            _ => {}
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
        self.stay();
        self.zoom = None;
    }

    /// The wheel or two fingers over the picture: along, or with Ctrl nearer and farther. A wheel glides, and
    /// `view` is drawn for each step of that: it has to `follow`.
    pub fn wheel(&mut self, e: &ScrollEvent, view: EntityId, window: &mut Window, cx: &mut App) {
        if let Some((scroll, way, most)) = self.way_of(e) {
            scroll.scroll_by_event(&way, px(LINE), most, view, window, cx);
            self.follow();
        }
    }

    /// Zooms with Ctrl. Else: what moves, the way it's to go, and how far it can.
    fn way_of(&mut self, e: &ScrollEvent) -> Option<(ScrollHandle, ScrollEvent, Point<Points>)> {
        if !self.can_zoom() {
            return None;
        }
        let by = Pos2::from(e.delta.pixel_delta(px(LINE))).to_vec2();
        if e.modifiers.control {
            // (Windows can be set to many lines for one step of the wheel. It's one step here.)
            let by = if by.y != 0.0 { by.y } else { by.x };
            self.zoom_by(STEP.powf((by / (LINES * LINE)).clamp(-1.0, 1.0)), e.position.into());
            return None;
        }
        if !self.has_more() {
            return None;
        }
        // (Some systems turn it sideways for Shift themselves.)
        let by = if e.modifiers.shift && by.x == 0.0 { vec2(by.y, 0.0) } else { by };
        // (Or to a whole page.)
        let page = self.canvas.size() * 0.9;
        let by = point(px(by.x.clamp(-page.x, page.x)), px(by.y.clamp(-page.y, page.y)));
        let shown = self.canvas.size() - vec2(2.0, 2.0) * self.beside();
        let most = vec2(self.size[0] as f32, self.size[1] as f32) * self.view.1 - shown;
        let most = point(px(most.x.max(0.0)), px(most.y.max(0.0)));
        if self.along.is_none() {
            let middle = self.exactly_under(self.canvas.center());
            let corner = self.canvas.center() - middle.to_vec2() * self.view.1 - self.start();
            let at = point(px(corner.x).clamp(-most.x, px(0.0)), px(corner.y).clamp(-most.y, px(0.0)));
            let scroll = ScrollHandle::new();
            scroll.set_offset(at);
            self.along = Some(Along { scroll, at });
        }
        let scroll = self.along.as_ref()?.scroll.clone();
        Some((scroll, ScrollEvent { delta: ScrollDelta::Pixels(by), ..e.clone() }, most))
    }

    /// The same without a window: a part of the way at once, and what's left of it at the next `follow`.
    /// (Who glides, and for how long, is the handle's: this doesn't show that.)
    #[cfg(test)]
    pub fn wheel_for_test(&mut self, e: &ScrollEvent, part: f32) {
        if let Some((scroll, way, most)) = self.way_of(e) {
            let (from, by) = (scroll.offset(), way.delta.pixel_delta(px(LINE)));
            let to = |part: f32| point((from.x + by.x * part).clamp(-most.x, px(0.0)), (from.y + by.y * part).clamp(-most.y, px(0.0)));
            scroll.set_offset(to(part));
            self.follow();
            scroll.set_offset(to(1.0));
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
        self.paint_near(b, &Pixels::Kept(base.clone()));
    }

    /// What can be seen of it, from its own pixels.
    pub fn paint_near(&mut self, b: &mut Brush, base: &Pixels) {
        let (c, ppp, scale) = (self.canvas, self.ppp, self.scale());
        let (corner, size) = (self.view.0.min.to_vec2() * ppp, base.size().map(|v| (v as f32 * scale).ceil() as u32));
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
        let holds = |n: &Near| n.of.same(base) && n.scale == scale && n.part.iter().zip(&needs).all(|(has, needs)| has.start <= needs.start && has.end >= needs.end);
        if !self.near.as_ref().is_some_and(holds) {
            self.free(b.cx);
            let part = part(0.125);
            let pic = base.part(scale, &part);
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, ScrollDelta};

    const AREA: Rect = Rect::from_min_max(pos2(0.0, 32.0), pos2(960.0, 640.0));

    fn wheel(z: &mut Zoomed, up: f32, control: bool) {
        turn(z, up, control, 1.0);
    }

    fn turn(z: &mut Zoomed, up: f32, control: bool, part: f32) {
        z.wheel_for_test(&ScrollEvent { position: AREA.center().into(), delta: ScrollDelta::Lines(point(0.0, up * LINES)), modifiers: Modifiers { control, ..Default::default() }, ..Default::default() }, part);
    }

    /// It goes the way of the wheel in steps, and what's left of it is gone once something else moves it.
    #[test]
    fn a_glide_ends_when_something_else_moves_it() {
        for ppp in [1.0, 1.5] {
            let start = || {
                let mut z = Zoomed::filling();
                z.place([3000, 9000], AREA, ppp);
                z.key(Key::Real);
                let was = z.view.0.min;
                turn(&mut z, -1.0, false, 0.4);
                assert!((z.view.0.min - was - vec2(0.0, -24.0)).length() <= 0.5 / ppp);
                (z, was)
            };
            let (mut z, was) = start();
            z.place([3000, 9000], AREA, ppp);
            assert!(z.follow() && !z.follow());
            assert!((z.view.0.min - was - vec2(0.0, -60.0)).length() <= 0.5 / ppp);
            let others: [fn(&mut Zoomed); 6] = [
                |z| z.move_with(Some(AREA.center())),
                |z| assert!(z.key(Key::Nearer)),
                |z| assert!(z.key(Key::All)),
                |z| turn(z, 1.0, true, 1.0),
                |z| z.place([3000, 9000], AREA.expand(-5.0), 1.0),
                |z| z.put((AREA, 1.0), AREA, 1.0),
            ];
            for other in others {
                let (mut z, _) = start();
                let glides = z.along.as_ref().map(|a| a.scroll.clone()).unwrap();
                let last = glides.offset();
                other(&mut z);
                assert_ne!(glides.offset(), last, "so its glide ends too");
                let there = z.view;
                assert!(!z.follow());
                assert_eq!(z.view, there);
            }
        }
    }

    /// A long capture in the viewer: all of it, at its real size, up to its ends, and all of it again.
    #[test]
    fn a_long_picture_is_read_at_its_real_size() {
        for (ppp, high) in [(1.0, 20000), (1.25, 30000), (1.5, 90000), (1.7, 30000), (2.0, 20000)] {
            let mut z = Zoomed::filling();
            z.place([1200, high], AREA, ppp);
            let all = z.view;
            assert!((all.0.height() - AREA.height()).abs() < 0.1, "{all:?}");
            wheel(&mut z, -1.0, false);
            assert_eq!((z.view, z.zoomed(), z.has_more()), (all, false, false), "the wheel does nothing while all of it is there");
            assert!(z.key(Key::Real) && z.has_more());
            assert_eq!((z.scale(), z.percent().as_str()), (1.0, "100%"));
            wheel(&mut z, 1000.0, false);
            (0..2000).for_each(|_| wheel(&mut z, 1.0, false));
            assert!((z.view.0.min.y - AREA.min.y).abs() <= 0.5 / ppp, "its upper end is at the upper edge");
            (0..2000).for_each(|_| wheel(&mut z, -1000.0, false));
            assert!((z.view.0.max.y - AREA.max.y).abs() <= 1.0 / ppp);
            // Held and moved, with the pointer.
            let from = z.view.0.min;
            z.move_with(Some(pos2(300.0, 300.0)));
            z.move_with(Some(pos2(300.0, 340.0)));
            assert!(z.moving() && (z.view.0.min - from - vec2(0.0, 40.0)).length() <= 1.0 / ppp);
            z.move_with(None);
            wheel(&mut z, -40.0, true);
            (0..40).for_each(|_| wheel(&mut z, -1.0, true));
            assert_eq!((z.view, z.zoomed()), (all, false));
        }
    }

    /// A small picture fills the area, has its real size when that's asked for, and gets no smaller.
    #[test]
    fn a_small_picture_can_have_its_real_size() {
        let mut z = Zoomed::filling();
        z.place([40, 20], AREA, 1.5);
        let all = z.view;
        assert!((all.0.width() - AREA.width()).abs() < 0.1 && z.scale() > MOST);
        z.key(Key::Nearer);
        assert_eq!((z.view, z.zoomed()), (all, false));
        z.key(Key::Real);
        z.key(Key::Farther);
        assert_eq!((z.scale(), z.zoomed(), z.has_more()), (1.0, true, false));
        assert!((z.view.0.center() - AREA.center()).length() < 1.0);
        // Another window, and it still has it.
        z.place([40, 20], Rect::from_min_size(AREA.min, vec2(2000.0, 1000.0)), 1.5);
        assert_eq!(z.scale(), 1.0);
        z.place([40, 20], AREA, 1.5);
        (0..30).for_each(|_| assert!(z.key(Key::Nearer)));
        assert_eq!((z.view, z.zoomed()), (all, false));
    }

    /// At its real size each pixel is just what it was, from both kinds of pixels.
    #[test]
    fn its_own_pixels_are_shown() {
        let own = Arc::new(RgbaImage::from_fn(50, 40, |x, y| image::Rgba([x as u8, y as u8, 7, 255])));
        let part = [10..30, 5..40];
        for from in [Pixels::Kept(own.clone()), Pixels::Shown(crate::icons::render_image((*own).clone()))] {
            assert_eq!(from.size(), [50, 40]);
            let pic = from.part(1.0, &part);
            let made = pic.at(20.0);
            for (i, p) in made.as_bytes(0).unwrap().as_chunks::<4>().0.iter().enumerate() {
                assert_eq!(*p, [7, 5 + (i / 20) as u8, 10 + (i % 20) as u8, 255]);
            }
        }
    }

    /// All of a picture has nothing more to show, however its size was rounded.
    #[test]
    fn a_fitted_picture_stays_fitted() {
        for area in [vec2(960.0, 580.0), vec2(1920.0, 1020.0)].map(|size| Rect::from_min_size(pos2(0.0, 0.0), size)) {
            for size in [[1920, 1080], [2560, 1440], [3440, 1440], [1600, 900], [1200, 9000]] {
                let mut z = Zoomed::filling();
                z.place(size, area, 1.0);
                assert!(!z.has_more(), "{size:?}");
                z.move_with(Some(pos2(300.0, 300.0)));
                z.move_with(Some(pos2(301.0, 300.0)));
                assert!(!z.zoomed(), "{size:?}");
            }
        }
    }
}
