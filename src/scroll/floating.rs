//! Things that stay at their place in the view while the page moves under them, like a button that goes back to
//! the top. Joined as they are, they would be in the long picture once for each step.

use image::RgbaImage;
use std::ops::Range;

/// The page has to move at least so far to tell them from it. (They are at most twice as high.)
pub const FAR: i32 = 96;
/// Room around one, for its shadow. Below a fixed header there can be a shadow too.
pub const AROUND: usize = 24;
/// A square of the view that is looked at as one.
const TILE: usize = 16;
/// Parts of one thing are at most so far above one another.
const GAP: usize = 3 * TILE;
/// So many pixels of one that stay make it a part of something: a sign can be thin.
const ENOUGH: usize = 12;

/// One of them.
#[derive(Clone, Debug)]
pub struct Thing {
    /// What was found of it, and with the room around it.
    pub tight: Area,
    pub area: Area,
    /// In each row of the area its columns. (What is between two of its pixels is its own too.)
    own: Vec<Range<usize>>,
    /// It goes on in rows that are left out. They can be the same by chance: an empty page with only the thing on it.
    pub cut: bool,
}

impl Thing {
    pub fn has(&self, x: usize, y: usize) -> bool {
        self.own[y - self.area.y.0].contains(&x)
    }

    /// Much of it is the same in both pictures. (Its shadow is as large as a small button, and changes with the page.)
    pub fn still_there(&self, last: &RgbaImage, next: &RgbaImage) -> bool {
        let all: usize = self.own.iter().map(Range::len).sum();
        let same: usize = self.area.y().zip(&self.own).map(|(y, own)| own.clone().filter(|x| pixel(last, *x, y) == pixel(next, *x, y)).count()).sum();
        same * 3 >= all
    }
}

/// Columns and rows of the view: from, and up to but not with.
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub x: (usize, usize),
    pub y: (usize, usize),
}

impl Area {
    fn high(&self) -> usize {
        self.y.1 - self.y.0
    }

    pub fn x(&self) -> Range<usize> {
        self.x.0..self.x.1
    }

    pub fn y(&self) -> Range<usize> {
        self.y.0..self.y.1
    }

    /// With some room on each side, inside the view.
    fn with_room(&self, by: usize, wide: usize, (lo, hi): (usize, usize)) -> Area {
        Area { x: (self.x.0.saturating_sub(by), (self.x.1 + by).min(wide)), y: (self.y.0.saturating_sub(by).max(lo), (self.y.1 + by).min(hi)) }
    }

    /// Above or below one another, whatever is between them.
    pub fn in_line(&self, other: &Area) -> bool {
        self.x.0 <= other.x.1 && other.x.0 <= self.x.1
    }

    fn with(&self, other: &Area) -> Area {
        Area { x: (self.x.0.min(other.x.0), self.x.1.max(other.x.1)), y: (self.y.0.min(other.y.0), self.y.1.max(other.y.1)) }
    }
}

pub fn pixel(img: &RgbaImage, x: usize, y: usize) -> [u8; 4] {
    let at = (y * img.width() as usize + x) * 4;
    img.as_raw()[at..at + 4].try_into().unwrap()
}

/// This is the page's pixel in a shadow: all its colours are darker by the same share, up to a half. (Black text is
/// no shadow on a white page.)
pub fn shaded(has: [u8; 4], page: [u8; 4]) -> bool {
    let [had, all] = [has, page].map(|p| p[..3].iter().map(|c| u32::from(*c)).sum::<u32>());
    had < all && had * 2 >= all && has[..3].iter().zip(&page[..3]).all(|(h, p)| (u32::from(*h) * all).abs_diff(u32::from(*p) * had) <= 4 * all)
}

/// What stays in the rows `lo..hi` while the page moves by `dy` from `last` to `next`.
///
/// After a long way, the place the page moved it away from can be among them, as far away as the page moved:
/// two pictures alone don't tell which of the two is the thing. It's in the other half of the view then.
pub fn find(last: &RgbaImage, next: &RgbaImage, (lo, hi): (usize, usize), dy: i32) -> Vec<Thing> {
    let (w, by) = (next.width() as usize, dy.unsigned_abs() as usize);
    // The picture that shows the page's rows further up, and the one that shows them further down.
    let (up, down) = if dy > 0 { (next, last) } else { (last, next) };
    let row = |img: &RgbaImage, y: usize| -> Range<usize> { y * img.width() as usize * 4..(y + 1) * img.width() as usize * 4 };
    let (wide, high) = (w.div_ceil(TILE), (hi - lo).div_ceil(TILE));
    let mut stays = vec![0usize; wide * high];
    // The same for each pixel.
    let mut own = vec![false; w * (hi - lo)];
    for y in lo..hi {
        let (a, b) = (&last.as_raw()[row(last, y)], &next.as_raw()[row(next, y)]);
        // Where a pixel of the page would be in the other picture.
        let above = (y >= lo + by).then(|| &up.as_raw()[row(up, y - by)]);
        let below = (y + by < hi).then(|| &down.as_raw()[row(down, y + by)]);
        if a == b && above.is_none_or(|o| o == a) && below.is_none_or(|o| o == a) || above.is_none() && below.is_none() {
            continue;
        }
        for x in 0..w {
            let at = x * 4..x * 4 + 4;
            let p = &a[at.clone()];
            if p == &b[at.clone()] && above.is_none_or(|o| p != &o[at.clone()]) && below.is_none_or(|o| p != &o[at.clone()]) {
                stays[(y - lo) / TILE * wide + x / TILE] += 1;
                own[(y - lo) * w + x] = true;
            }
        }
    }
    let mut found: Vec<Area> = Vec::new();
    for (i, _) in stays.iter().enumerate().filter(|(_, n)| **n >= ENOUGH) {
        let (x, y) = (i % wide * TILE, lo + i / wide * TILE);
        let mut one = Area { x: (x, (x + TILE).min(w)), y: (y, (y + TILE).min(hi)) };
        while let Some(at) = found.iter().position(|f| f.in_line(&one) && f.y.0 <= one.y.1 + GAP && one.y.0 <= f.y.1 + GAP) {
            one = one.with(&found.swap_remove(at));
        }
        found.push(one);
    }
    // (A list at the side of the page is no such thing: it's there from top to bottom.)
    found.retain(|f| f.high() * 2 <= hi - lo);
    let thing = |tight: Area| {
        let area = tight.with_room(AROUND, w, (lo, hi));
        let own = area.y().map(|y| {
            let row = &own[(y - lo) * w..][area.x()];
            let first = row.iter().position(|own| *own).unwrap_or(0);
            area.x.0 + first..area.x.0 + row.iter().rposition(|own| *own).map_or(first, |last| last + 1)
        });
        let cut = tight.y.0 == lo && lo > 0 || tight.y.1 == hi && hi < next.height() as usize;
        Thing { own: own.collect(), tight, area, cut }
    };
    found.into_iter().map(thing).collect()
}
