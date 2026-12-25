//! The area that is drawn on: its sides and corners are pulled, and all of it is moved. In pixels of the
//! picture. Knows no window and no system.

use crate::capture::Rect;

/// What is pulled: which sides go along (-1 left or top, 1 right or bottom, 0 neither), or all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    Side(i32, i32),
    All,
}

impl Grip {
    /// Corners last: they lie over the ends of the sides.
    pub const SIDES: [Grip; 8] = [
        Grip::Side(0, -1),
        Grip::Side(0, 1),
        Grip::Side(-1, 0),
        Grip::Side(1, 0),
        Grip::Side(-1, -1),
        Grip::Side(1, 1),
        Grip::Side(1, -1),
        Grip::Side(-1, 1),
    ];
}

/// It never gets smaller than this each way.
pub const LEAST: i32 = 8;

pub struct Area {
    rect: Rect,
    /// All that there is: the area stays in it.
    within: Rect,
    /// What is pulled, from where, and the area as it was then.
    held: Option<(Grip, (i32, i32), Rect)>,
}

impl Area {
    pub fn new(rect: Rect, within: Rect) -> Area {
        let (w, h) = (rect.w.max(LEAST).min(within.w), rect.h.max(LEAST).min(within.h));
        let rect = moved(Rect { w, h, ..rect }, (0, 0), &within);
        Area { rect, within, held: None }
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    pub fn hold(&mut self, grip: Grip, at: (i32, i32)) {
        self.held = Some((grip, at, self.rect));
    }

    /// The pointer is here now. (Counted from where it began, so that the area is under it again when it
    /// comes back from outside.)
    pub fn pull(&mut self, at: (i32, i32)) {
        let Some((grip, from, was)) = self.held else { return };
        let by = (at.0 - from.0, at.1 - from.1);
        self.rect = match grip {
            Grip::All => moved(was, by, &self.within),
            Grip::Side(x, y) => {
                let (left, w) = side(x, by.0, (was.x, was.w), (self.within.x, self.within.w));
                let (top, h) = side(y, by.1, (was.y, was.h), (self.within.y, self.within.h));
                Rect { x: left, y: top, w, h }
            }
        };
    }

    pub fn let_go(&mut self) {
        self.held = None;
    }

    /// The arrow keys.
    pub fn nudge(&mut self, by: (i32, i32)) {
        self.rect = moved(self.rect, by, &self.within);
    }
}

fn moved(r: Rect, (x, y): (i32, i32), within: &Rect) -> Rect {
    let x = (r.x + x).min(within.x + within.w - r.w).max(within.x);
    let y = (r.y + y).min(within.y + within.h - r.h).max(within.y);
    Rect { x, y, ..r }
}

/// One way: where it begins and how long it is, once this end was pulled this far.
fn side(end: i32, by: i32, (from, long): (i32, i32), (first, all): (i32, i32)) -> (i32, i32) {
    let to = from + long;
    match end {
        -1 => {
            let from = (from + by).min(to - LEAST).max(first);
            (from, to - from)
        }
        1 => (from, (to + by).max(from + LEAST).min(first + all) - from),
        _ => (from, long),
    }
}

/// Where something of this size goes beside `area`, at its left edge: under it or above it where `on` has
/// the room (`under`: which is tried first), else in it. Never over `taken`, as long as there is any room.
pub fn beside(area: Rect, (w, h): (i32, i32), gap: i32, on: Rect, under: bool, taken: Option<Rect>) -> (i32, i32) {
    let (above, below, end) = (area.y - gap - h, area.y + area.h + gap, on.y + on.h);
    let x = area.x.min(on.x + on.w - w).max(on.x);
    let fits = |y: &i32| *y >= on.y && *y + h <= end && !taken.is_some_and(|t| t.intersect(&Rect { x, y: *y, w, h }).is_some());
    let inside = if under { (area.y + area.h).min(end) - gap - h } else { area.y.max(on.y) + gap };
    let tried = if under { [below, above] } else { [above, below] };
    let past = taken.into_iter().flat_map(|t| [t.y - gap - h, t.y + t.h + gap]);
    let y = tried.into_iter().chain(past).find(fits).unwrap_or(inside.max(on.y));
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Rect = Rect { x: 0, y: 0, w: 1000, h: 800 };

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    fn pulled(grip: Grip, by: (i32, i32)) -> Rect {
        let mut a = Area::new(rect(100, 200, 300, 150), ALL);
        a.hold(grip, (50, 60));
        a.pull((900, -900));
        a.pull((50 + by.0, 60 + by.1));
        a.let_go();
        a.pull((0, 0));
        a.rect()
    }

    #[test]
    fn sides_and_corners_are_pulled() {
        assert_eq!(pulled(Grip::Side(1, 0), (25, 99)), rect(100, 200, 325, 150));
        assert_eq!(pulled(Grip::Side(-1, -1), (-10, 20)), rect(90, 220, 310, 130));
        assert_eq!(pulled(Grip::Side(0, 1), (7, -50)), rect(100, 200, 300, 100));
        // Never past the other side, nor out of the picture.
        assert_eq!(pulled(Grip::Side(-1, 0), (5000, 0)), rect(400 - LEAST, 200, LEAST, 150));
        assert_eq!(pulled(Grip::Side(1, 1), (-5000, -5000)), rect(100, 200, LEAST, LEAST));
        assert_eq!(pulled(Grip::Side(1, 1), (5000, 5000)), rect(100, 200, 900, 600));
        assert_eq!(pulled(Grip::Side(-1, -1), (-5000, -5000)), rect(0, 0, 400, 350));
    }

    #[test]
    fn all_of_it_is_moved() {
        assert_eq!(pulled(Grip::All, (10, -20)), rect(110, 180, 300, 150));
        assert_eq!(pulled(Grip::All, (5000, 5000)), rect(700, 650, 300, 150));
        let mut a = Area::new(rect(100, 200, 300, 150), ALL);
        a.nudge((-1, 10));
        assert_eq!(a.rect(), rect(99, 210, 300, 150));
        a.nudge((-500, 0));
        assert_eq!(a.rect(), rect(0, 210, 300, 150));
    }

    #[test]
    fn a_tiny_area_can_be_pulled() {
        assert_eq!(Area::new(rect(999, 0, 1, 1), ALL).rect(), rect(1000 - LEAST, 0, LEAST, LEAST));
    }

    #[test]
    fn the_bar_finds_room() {
        let bar = (400, 60);
        assert_eq!(beside(rect(100, 200, 300, 150), bar, 8, ALL, true, None), (100, 358));
        assert_eq!(beside(rect(100, 200, 300, 150), bar, 8, ALL, false, None), (100, 132));
        // Too low for it: above. All of the screen: in it.
        assert_eq!(beside(rect(900, 600, 90, 180), bar, 8, ALL, true, None), (600, 532));
        assert_eq!(beside(ALL, bar, 8, ALL, true, None), (0, 732));
        assert_eq!(beside(ALL, bar, 8, ALL, false, None), (0, 8));
        // The second screen of a picture of both.
        let right = rect(1000, 0, 500, 400);
        assert_eq!(beside(rect(1300, 300, 100, 90), bar, 8, right, true, None), (1100, 232));
    }

    #[test]
    fn the_size_is_never_under_the_bar() {
        let (bar, size) = ((400, 60), (90, 24));
        for area in [rect(300, 600, 300, 180), rect(300, 10, 300, 700), rect(900, 600, 90, 180), rect(100, 2, 8, 8), rect(100, 200, 300, 150), ALL] {
            let (x, y) = beside(area, bar, 8, ALL, true, None);
            let bar = rect(x, y, bar.0, bar.1);
            let (x, y) = beside(area, size, 8, ALL, false, Some(bar));
            let size = rect(x, y, size.0, size.1);
            assert_eq!(size.intersect(&bar), None, "{area:?}");
            assert_eq!(size.intersect(&ALL), Some(size), "{area:?}");
        }
        // Over the bar that is above the area, and not in the picture.
        assert_eq!(beside(rect(300, 600, 300, 180), size, 8, ALL, false, Some(rect(300, 532, 400, 60))), (300, 500));
    }
}
