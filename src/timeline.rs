//! A time line: a click jumps there, and a drag moves through. And the parts a larger one is drawn
//! from: the part of the time that's in view, its ruler, the playhead and the handles. None of it
//! knows what plays.

use crate::icons::{geo::*, pad, pal, At, Brush, Press, Touch};
use gpui::{div, prelude::*, px, App};

/// The room left and right of a time line.
pub const SIDE: f32 = 16.;

/// Where `t` is on a time line of `length` seconds across `r`.
pub fn x_of(r: Rect, length: f64, t: f64) -> f32 {
    r.left() + SIDE + (t / length) as f32 * (r.width() - SIDE * 2.)
}

/// The time at `x` on it. It goes on past both ends.
pub fn time_at(r: Rect, length: f64, x: f32) -> f64 {
    (x - r.left() - SIDE) as f64 / (r.width() - SIDE * 2.).max(1.) as f64 * length
}

/// A time line is held. Jumps are made one at a time, and only the newest place counts.
pub struct Scrub {
    at: f64,
    /// No jump to `at` was made yet.
    wanted: bool,
    /// It played: it plays on when let go.
    play: bool,
}

impl Scrub {
    pub fn new(at: f64, play: bool) -> Self {
        Self { at, wanted: true, play }
    }

    /// Where it's held.
    pub fn at(&self) -> f64 {
        self.at
    }

    pub fn move_to(&mut self, at: f64) {
        self.wanted |= at != self.at;
        self.at = at;
    }

    /// Whether it plays on when let go.
    pub fn plays(&self) -> bool {
        self.play
    }

    /// `at` needs a jump once more.
    pub fn again(&mut self) {
        self.wanted = true;
    }

    pub fn pause_or_play(&mut self) {
        self.play = !self.play;
    }

    /// The jump to make now. None while the one before is still on its way (`busy`).
    pub fn next(&mut self, busy: bool) -> Option<f64> {
        (!busy && std::mem::take(&mut self.wanted)).then_some(self.at)
    }

    /// The last jump, and whether to play from there. None when it's there already and stays still.
    pub fn let_go(self) -> Option<(f64, bool)> {
        (self.wanted || self.play).then_some((self.at, self.play))
    }
}

/// The line: how far `now` is of `length` (unknown: it stays empty). `on` gets what the left button
/// does on it, with the time there.
pub fn line(length: Option<f64>, now: f64, held: bool, on: impl Fn(Press, f64, &mut App) + 'static) -> impl IntoElement {
    div().h(px(24.)).flex_none().bg(pal().bg).child(
        pad(
            "timeline",
            move |b, r, over| {
                let Some(length) = length else { return };
                let (y, x) = (r.center().y, x_of(r, length, now));
                let large = over || held;
                let thick = if large { 6. } else { 4. };
                let bar = |to: f32| Rect::from_min_max(pos2(r.left() + SIDE, y - thick / 2.), pos2(to, y + thick / 2.));
                b.fill(bar(r.right() - SIDE), thick / 2., pal().button);
                b.fill(bar(x), thick / 2., pal().accent);
                b.dot(pos2(x, y), if large { 8. } else { 6. }, crate::style::LIGHT_INK);
            },
            move |t: Touch, _, cx| {
                let Some(length) = length.filter(|_| t.button == gpui::MouseButton::Left && t.press != Press::Over) else { return };
                on(t.press, time_at(t.rect, length, t.at.x).clamp(0., length), cx);
            },
        )
        .cursor(gpui::CursorStyle::PointingHand),
    )
}

/// The sizes of the larger time line: the column of names, the ruler, a row of pictures, a row of
/// sound, the space between rows, a trim handle, the playhead's head, and the text.
pub const NAMES: f32 = 120.;
pub const RULER: f32 = 28.;
pub const PICTURES: f32 = 72.;
pub const SOUND: f32 = 48.;
pub const GAP: f32 = 4.;
pub const HANDLE: f32 = 10.;
pub const HEAD: f32 = 14.;
pub const SMALL_TEXT: f32 = 12.;
/// The ruler's names are at least this far apart.
const APART: f32 = 80.;
/// Zoomed all the way in, so much time is in view.
const LEAST: f64 = 1.;

/// Where the playhead is, in every time line.
pub fn playhead_colour() -> Color32 {
    Color32::from_rgb(0xff, 0xd2, 0x4d)
}

/// The colour of its handles and of what's selected.
pub fn handle_colour() -> Color32 {
    crate::style::LIGHT_INK
}

/// The part of a time line that's in view: all of it until it's zoomed in.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct View {
    from: f64,
    /// 0: all of it.
    span: f64,
}

impl View {
    pub fn all() -> View {
        View { from: 0., span: 0. }
    }

    /// The first and the last time in view, of a line `length` long.
    pub fn range(&self, length: f64) -> (f64, f64) {
        let span = if self.span <= 0. { length } else { self.span.min(length) };
        let from = self.from.clamp(0., (length - span).max(0.));
        (from, from + span)
    }

    /// Where `t` is across `r`.
    pub fn x_of(&self, r: Rect, length: f64, t: f64) -> f32 {
        let (from, to) = self.range(length);
        r.left() + ((t - from) / (to - from).max(1e-9)) as f32 * r.width()
    }

    /// The time at `x`, also outside of it.
    pub fn time_at(&self, r: Rect, length: f64, x: f32) -> f64 {
        let (from, to) = self.range(length);
        from + (x - r.left()) as f64 / r.width().max(1.) as f64 * (to - from)
    }

    /// Show `factor` times as much time (under 1: zoom in), with `at` staying where it is.
    pub fn zoom(&mut self, length: f64, at: f64, factor: f64) {
        let (from, to) = self.range(length);
        let span = ((to - from) * factor).clamp(LEAST.min(length), length);
        let share = ((at - from) / (to - from).max(1e-9)).clamp(0., 1.);
        self.from = (at - share * span).clamp(0., (length - span).max(0.));
        self.span = if span >= length { 0. } else { span };
    }

    /// Move by `part` of what's in view (1: all of it, to later).
    pub fn scroll(&mut self, length: f64, part: f64) {
        let (from, to) = self.range(length);
        self.from = (from + (to - from) * part).clamp(0., (length - (to - from)).max(0.));
    }

    /// Bring `t` into view.
    pub fn show(&mut self, length: f64, t: f64) {
        let (from, to) = self.range(length);
        if t < from || t > to {
            self.from = (t - (to - from) * 0.1).clamp(0., (length - (to - from)).max(0.));
        }
    }
}

/// How far apart the ruler's names are, and how many marks each stretch has.
fn step(seconds_per_point: f64) -> (f64, u32) {
    const STEPS: [(f64, u32); 15] = [(0.1, 2), (0.2, 4), (0.5, 5), (1., 10), (2., 4), (5., 5), (10., 10), (15., 3), (30., 6), (60., 6), (120., 4), (300., 5), (600., 10), (1800., 6), (3600., 6)];
    let least = seconds_per_point * APART as f64;
    // (However long a damaged file says that it is.)
    STEPS.into_iter().find(|s| s.0 >= least).unwrap_or(((least / 7200.).ceil().max(1.) * 7200., 4))
}

/// "1:24", or "1:02:03" from an hour on: how every time in a video is written.
pub fn whole_clock(s: u64) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// "0:05", "1:02:03", and "0:05.2" between whole seconds.
pub fn clock(t: f64) -> String {
    let tenths = (t.max(0.) * 10.).round() as u64;
    let (s, part) = (tenths / 10, tenths % 10);
    let whole = whole_clock(s);
    if part == 0 {
        whole
    } else {
        format!("{whole}.{part}")
    }
}

/// The ruler, along the top of `r`.
pub fn ruler(b: &mut Brush, r: Rect, view: View, length: f64) {
    let (from, to) = view.range(length);
    let (every, marks) = step((to - from) / r.width().max(1.) as f64);
    let each = every / marks as f64;
    let mut n = (from / each).ceil() as u64;
    while n as f64 * each <= to + 1e-9 {
        let t = n as f64 * each;
        let x = view.x_of(r, length, t);
        let named = n % marks as u64 == 0;
        let tall = if named { r.height() * 0.6 } else { r.height() * 0.25 };
        b.line(pos2(x, r.bottom() - tall), pos2(x, r.bottom()), 1., pal().sep);
        if named {
            // (The last name goes before its mark when there's no room after it.)
            if x + APART / 2. < r.right() {
                b.text(pos2(x + GAP, r.top()), At::LeftTop, &clock(t), SMALL_TEXT, pal().weak);
            } else {
                b.text(pos2(x - GAP, r.top() + SMALL_TEXT / 2.), At::RightMid, &clock(t), SMALL_TEXT, pal().weak);
            }
        }
        n += 1;
    }
}

/// The playhead at `x`: a head in the ruler and a line down to `bottom`.
pub fn playhead(b: &mut Brush, x: f32, top: f32, bottom: f32) {
    let (c, half) = (playhead_colour(), HEAD / 2.);
    let y = top + HEAD;
    b.line(pos2(x, top), pos2(x, bottom), 2., c);
    b.poly(&[pos2(x - half, top), pos2(x + half, top), pos2(x + half, y - half), pos2(x, y), pos2(x - half, y - half)], c);
}

/// A handle at the edge `x` of what's kept: it lies outside it, on the side given.
pub fn handle(x: f32, top: f32, bottom: f32, start: bool) -> Rect {
    let left = if start { x - HANDLE } else { x };
    Rect::from_min_max(pos2(left, top), pos2(left + HANDLE, bottom))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ruler_has_few_marks_at_any_length() {
        for length in [1., 60., 1e4, 1e6, 9.2e11] {
            let (every, marks) = step(length / 800.);
            assert!(length / every * marks as f64 <= 800., "{length}");
        }
    }

    #[test]
    fn zoom_keeps_the_place_and_scroll_stays_inside() {
        let r = Rect::from_min_max(pos2(100., 0.), pos2(300., 50.));
        let mut v = View::all();
        assert_eq!((v.range(60.), v.x_of(r, 60., 30.), v.time_at(r, 60., 150.)), ((0., 60.), 200., 15.));
        v.zoom(60., 30., 0.5);
        assert_eq!((v.range(60.), v.x_of(r, 60., 30.)), ((15., 45.), 200.));
        v.scroll(60., 10.);
        assert_eq!(v.range(60.), (30., 60.));
        v.scroll(60., -0.5);
        assert_eq!(v.range(60.), (15., 45.));
        v.show(60., 50.);
        assert_eq!(v.range(60.), (30., 60.));
        v.zoom(60., 45., 0.0001);
        assert_eq!(v.range(60.).1 - v.range(60.).0, LEAST);
        v.zoom(60., 45., 1000.);
        assert_eq!(v, View::all());
        // A video shorter than the closest zoom.
        v.zoom(0.5, 0.2, 0.5);
        assert_eq!(v.range(0.5), (0., 0.5));
    }

    #[test]
    fn the_ruler_has_room_for_its_names() {
        assert_eq!((clock(5.), clock(5.24), clock(65.), clock(3723.)), ("0:05".into(), "0:05.2".into(), "1:05".into(), "1:02:03".into()));
        for per_point in [0.001, 0.0095, 0.1, 1., 7., 100.] {
            let (every, marks) = step(per_point);
            assert!(every / per_point >= APART as f64 - 1e-6 || every == 7200., "{per_point}: {every}");
            assert!(marks >= 2);
        }
    }

    #[test]
    fn a_place_and_its_time_agree() {
        let r = Rect::from_min_max(pos2(10., 0.), pos2(10. + 2. * SIDE + 200., 24.));
        assert_eq!((x_of(r, 100., 0.), x_of(r, 100., 50.)), (10. + SIDE, 110. + SIDE));
        assert_eq!((time_at(r, 100., 110. + SIDE), time_at(r, 100., 10.)), (50., -8.));
    }

    #[test]
    fn only_the_newest_place_counts() {
        let mut s = Scrub::new(1., false);
        assert_eq!(s.next(true), None);
        assert_eq!(s.next(false), Some(1.));
        // Places passed while that jump is on its way are dropped.
        s.move_to(2.);
        s.move_to(3.);
        assert_eq!((s.next(true), s.next(false), s.next(false)), (None, Some(3.), None));
        s.move_to(3.);
        assert_eq!(s.next(false), None, "no jump to the same place again");
        assert_eq!(s.let_go(), None);
        // Let go before its jump was made, or while it played.
        assert_eq!(Scrub::new(4., false).let_go(), Some((4., false)));
        let mut s = Scrub::new(5., true);
        s.next(false);
        assert_eq!(s.let_go(), Some((5., true)));
        // Paused while it's held.
        let mut s = Scrub::new(6., true);
        s.next(false);
        s.pause_or_play();
        assert_eq!(s.let_go(), None);
    }
}
