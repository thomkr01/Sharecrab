//! A time line: a click jumps there, and a drag moves through. It knows nothing about what plays.

use crate::icons::{geo::*, pad, pal, Press, Touch};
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
                b.dot(pos2(x, y), if large { 8. } else { 6. }, Color32::from_rgb(0xf1, 0xf5, 0xfa));
            },
            move |t: Touch, _, cx| {
                let Some(length) = length.filter(|_| t.button == gpui::MouseButton::Left && t.press != Press::Over) else { return };
                on(t.press, time_at(t.rect, length, t.at.x).clamp(0., length), cx);
            },
        )
        .cursor(gpui::CursorStyle::PointingHand),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
