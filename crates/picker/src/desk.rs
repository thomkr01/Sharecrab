//! Where the screens are, in pixels, and the picture of a part of them.
//!
//! Screens can have different scales, so there is no grid of pixels that fits
//! all. A place is therefore counted in the pixels of one screen, from its top
//! left corner. It may lie outside that screen, on another one.

use image::{RgbaImage, imageops};
use sharecrab_linux::{Place, Screen};

/// One pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub screen: usize,
    pub x: i32,
    pub y: i32,
}

/// A part of the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub screen: usize,
    pub part: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn from_edges(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }

    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.x..self.right()).contains(&x) && (self.y..self.bottom()).contains(&y)
    }

    pub fn overlap(&self, other: &Self) -> Option<Self> {
        let both = Self::from_edges(
            self.x.max(other.x),
            self.y.max(other.y),
            self.right().min(other.right()),
            self.bottom().min(other.bottom()),
        );
        (both.width > 0 && both.height > 0).then_some(both)
    }
}

/// The box around all of these.
fn around(parts: impl Iterator<Item = Rect>) -> Option<Rect> {
    parts.reduce(|all, one| {
        Rect::from_edges(
            all.x.min(one.x),
            all.y.min(one.y),
            all.right().max(one.right()),
            all.bottom().max(one.bottom()),
        )
    })
}

/// The screens that no other one hides. X11 names each monitor, also when two
/// of them show the same picture.
pub fn apart(places: &[Place]) -> Vec<usize> {
    let part = |place: &Place| {
        let (width, height) = (place.width as i32, place.height as i32);
        Rect::from_edges(place.x, place.y, place.x + width, place.y + height)
    };
    let hides = |over: usize, under: usize| {
        let (above, below) = (part(&places[over]), part(&places[under]));
        // Of two equal ones the first stays.
        above.overlap(&below) == Some(below) && (above != below || over < under)
    };
    let all = 0..places.len();
    all.clone()
        .filter(|under| {
            !all.clone()
                .any(|over| over != *under && hides(over, *under))
        })
        .collect()
}

/// The nearest whole pixel. A half goes up, also when it is a hair too small
/// from the calculation. So an edge that two screens share stays one edge.
fn nearest(pixels: f64) -> i32 {
    (pixels + 0.5 + HAIR).floor() as i32
}

/// Larger than the errors of the calculation, and far smaller than a pixel.
const HAIR: f64 = 1e-6;

/// Where a screen begins and ends in one direction, in the whole units that the
/// desktop tells, and its size without rounding.
struct Side {
    from: i64,
    to: i64,
    size: f64,
}

/// Where the screens begin in one direction. The desktop rounds their sizes, so
/// with a scale of 1.5 the next screen would begin a part of a pixel too early
/// or too late. Screens that touch in units must touch in pixels.
fn close_seams(along: &[Side], beside: &[Side]) -> Vec<f64> {
    let mut begins: Vec<_> = along.iter().map(|side| side.from as f64).collect();
    // In their order, so that a move goes on to the screens after it.
    let mut order: Vec<_> = (0..along.len()).collect();
    order.sort_by_key(|screen| along[*screen].from);
    for screen in order {
        let touches = |before: &usize| {
            along[*before].to == along[screen].from
                && beside[*before].from < beside[screen].to
                && beside[screen].from < beside[*before].to
        };
        let ends = (0..along.len())
            .filter(touches)
            .map(|before| begins[before] + along[before].size);
        if let Some(end) = ends.reduce(f64::max) {
            begins[screen] = end;
        }
    }
    begins
}

pub struct Desk {
    screens: Vec<Screen>,
    /// The top left corner of each screen, in units.
    corners: Vec<(f64, f64)>,
}

impl Desk {
    /// Needs at least one screen.
    pub fn new(screens: Vec<Screen>) -> Self {
        assert!(!screens.is_empty(), "a desktop has a screen");
        let mut desk = Self {
            corners: Vec::new(),
            screens,
        };
        let sides = |side: fn(&Self, usize) -> Side| -> Vec<_> {
            let all = 0..desk.screens.len();
            all.map(|screen| side(&desk, screen)).collect()
        };
        let (across, down) = (sides(Self::across), sides(Self::down));
        desk.corners = close_seams(&across, &down)
            .into_iter()
            .zip(close_seams(&down, &across))
            .collect();
        desk
    }

    fn across(&self, screen: usize) -> Side {
        let Screen { place, pixels, .. } = &self.screens[screen];
        Side {
            from: place.x.into(),
            to: i64::from(place.x) + i64::from(place.width),
            size: f64::from(pixels.0) / self.scale(screen),
        }
    }

    fn down(&self, screen: usize) -> Side {
        let Screen { place, pixels, .. } = &self.screens[screen];
        Side {
            from: place.y.into(),
            to: i64::from(place.y) + i64::from(place.height),
            size: f64::from(pixels.1) / self.scale(screen),
        }
    }

    pub fn screens(&self) -> &[Screen] {
        &self.screens
    }

    fn scale(&self, screen: usize) -> f64 {
        self.screens[screen].scale()
    }

    pub fn whole_screen(&self, screen: usize) -> Rect {
        let (width, height) = self.screens[screen].pixels;
        Rect::from_edges(0, 0, width as i32, height as i32)
    }

    /// A place in the pixels of one screen, in those of another.
    fn convert(&self, from: usize, to: usize, (x, y): (f64, f64)) -> (f64, f64) {
        let ((from_x, from_y), (to_x, to_y)) = (self.corners[from], self.corners[to]);
        let (from, to) = (self.scale(from), self.scale(to));
        (
            (from_x - to_x) * to + x * to / from,
            (from_y - to_y) * to + y * to / from,
        )
    }

    fn convert_rect(&self, from: usize, to: usize, part: Rect) -> Rect {
        if from == to {
            return part;
        }
        let corner = |x: i32, y: i32| {
            let (x, y) = self.convert(from, to, (x.into(), y.into()));
            (nearest(x), nearest(y))
        };
        let ((left, top), (right, bottom)) =
            (corner(part.x, part.y), corner(part.right(), part.bottom()));
        Rect::from_edges(left, top, right, bottom)
    }

    /// The same place, counted in the pixels of another screen.
    pub fn seen_from(&self, spot: Spot, screen: usize) -> Spot {
        if spot.screen == screen {
            return spot;
        }
        // The middle of the pixel, so that rounding never moves it to the next one.
        let middle = (f64::from(spot.x) + 0.5, f64::from(spot.y) + 0.5);
        let (x, y) = self.convert(spot.screen, screen, middle);
        Spot {
            screen,
            x: (x + HAIR).floor() as i32,
            y: (y + HAIR).floor() as i32,
        }
    }

    /// The same place, counted on the screen that shows it. `None` if none does.
    pub fn home(&self, spot: Spot) -> Option<Spot> {
        let others = (0..self.screens.len()).filter(|screen| *screen != spot.screen);
        std::iter::once(spot.screen)
            .chain(others)
            .map(|screen| self.seen_from(spot, screen))
            .find(|spot| self.whole_screen(spot.screen).contains(spot.x, spot.y))
    }

    /// The box around all screens, in the pixels of one.
    pub fn bounds(&self, screen: usize) -> Rect {
        let all = 0..self.screens.len();
        around(all.map(|other| self.convert_rect(other, screen, self.whole_screen(other))))
            .expect("a desktop has a screen")
    }

    /// All screens together.
    pub fn whole(&self) -> Area {
        let screen = self.finest(0..self.screens.len());
        Area {
            screen,
            part: self.bounds(screen),
        }
    }

    /// The screen with the largest scale, the first of them.
    pub fn finest(&self, screens: impl DoubleEndedIterator<Item = usize>) -> usize {
        screens
            .rev()
            .max_by(|a, b| self.scale(*a).total_cmp(&self.scale(*b)))
            .expect("a desktop has a screen")
    }

    /// A window as an area, in the pixels of `screen`.
    pub fn area_of(&self, place: Place, screen: usize) -> Area {
        let (scale, (left, top)) = (self.scale(screen), self.corners[screen]);
        let x = |units: i64| nearest((units as f64 - left) * scale);
        let y = |units: i64| nearest((units as f64 - top) * scale);
        let part = Rect::from_edges(
            x(place.x.into()),
            y(place.y.into()),
            x(i64::from(place.x) + i64::from(place.width)),
            y(i64::from(place.y) + i64::from(place.height)),
        );
        Area { screen, part }
    }

    /// The part of an area that a screen shows, in the pixels of that screen.
    pub fn on_screen(&self, area: Area, screen: usize) -> Option<Rect> {
        self.area_from(area, screen)
            .overlap(&self.whole_screen(screen))
    }

    /// The whole area in the pixels of a screen, also what lies outside it.
    pub fn area_from(&self, area: Area, screen: usize) -> Rect {
        self.convert_rect(area.screen, screen, area.part)
    }

    /// The top left corner of an area, counted over the whole desktop.
    pub fn position(&self, spot: Spot) -> (i32, i32) {
        let (x, y) = self.corner(spot.screen, self.scale(spot.screen));
        (x + spot.x, y + spot.y)
    }

    /// Where a screen begins, if all of the desktop had this scale.
    pub fn corner(&self, screen: usize, scale: f64) -> (i32, i32) {
        let (left, top) = self.corners[screen];
        (nearest(left * scale), nearest(top * scale))
    }

    fn touched(&self, area: Area) -> Vec<usize> {
        (0..self.screens.len())
            .filter(|screen| self.on_screen(area, *screen).is_some())
            .collect()
    }

    /// The scale of the finest screen that shows a part of the area: its
    /// pixels are all kept, and the others are made larger.
    fn cut_scale(&self, area: Area) -> f64 {
        let touched = self.touched(area);
        if touched.is_empty() {
            return self.scale(area.screen);
        }
        self.scale(self.finest(touched.into_iter()))
    }

    /// The same area in the pixels of the finest screen that shows a part of it,
    /// so it is as large as its picture. What lies beyond those screens is left
    /// out. `None` if none shows it.
    pub fn shown(&self, area: Area) -> Option<Area> {
        let touched = self.touched(area);
        let screen = (!touched.is_empty()).then(|| self.finest(touched.iter().copied()))?;
        let screens = touched
            .iter()
            .map(|other| self.convert_rect(*other, screen, self.whole_screen(*other)));
        let part = self.area_from(area, screen).overlap(&around(screens)?)?;
        Some(Area { screen, part })
    }

    /// The pixels of a screen that an area needs, also those it needs in part.
    fn source(&self, area: Area, screen: usize) -> Option<Rect> {
        let Rect { x, y, .. } = area.part;
        let edge = (area.part.right().into(), area.part.bottom().into());
        let (left, top) = self.convert(area.screen, screen, (x.into(), y.into()));
        let (right, bottom) = self.convert(area.screen, screen, edge);
        Rect::from_edges(
            (left + HAIR).floor() as i32,
            (top + HAIR).floor() as i32,
            (right - HAIR).ceil() as i32,
            (bottom - HAIR).ceil() as i32,
        )
        .overlap(&self.whole_screen(screen))
    }

    /// The pixels of a screen that the picture of an area needs, and where they
    /// come to lie in it. Made larger, those at an edge can reach beyond it.
    pub fn laid(&self, area: Area, screen: usize) -> Option<(Rect, Rect)> {
        let part = self.source(area, screen)?;
        let larger = self.cut_scale(area) / self.scale(area.screen);
        let place = |x: i32, y: i32| {
            let (x, y) = self.convert(screen, area.screen, (x.into(), y.into()));
            (
                nearest((x - f64::from(area.part.x)) * larger),
                nearest((y - f64::from(area.part.y)) * larger),
            )
        };
        let ((left, top), (right, bottom)) =
            (place(part.x, part.y), place(part.right(), part.bottom()));
        Some((part, Rect::from_edges(left, top, right, bottom)))
    }

    /// The size of the picture that [`Self::cut`] makes.
    pub fn cut_size(&self, area: Area) -> (u32, u32) {
        let larger = self.cut_scale(area) / self.scale(area.screen);
        let size = |pixels: i32| (f64::from(pixels) * larger).round() as u32;
        (size(area.part.width), size(area.part.height))
    }

    /// The picture of an area. `frames` are the pixels of the screens, in the
    /// order blue, green, red, alpha. What no screen shows is black.
    pub fn cut(&self, area: Area, frames: &[&[u8]]) -> RgbaImage {
        let (width, height) = self.cut_size(area);
        let black = || RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 255]));
        let mut cut = None;
        let scale = self.cut_scale(area);
        for (screen, frame) in frames.iter().enumerate() {
            let Some((part, to)) = self.laid(area, screen) else {
                continue;
            };
            let source = crop(frame, self.screens[screen].pixels.0, part);
            // (Mostly the area is on one screen: that is the picture.)
            if (to.x, to.y) == (0, 0) && source.dimensions() == (width, height) && self.scale(screen) == scale {
                return source;
            }
            let (left, top) = (to.x.into(), to.y.into());
            if self.scale(screen) == scale {
                imageops::replace(cut.get_or_insert_with(black), &source, left, top);
                continue;
            }
            let times = scale / self.scale(screen);
            // Twice as large is every pixel twice. Anything between needs a filter.
            let filter = if times.fract() == 0. {
                imageops::FilterType::Nearest
            } else {
                imageops::FilterType::CatmullRom
            };
            let (width, height) = (to.width.max(1) as u32, to.height.max(1) as u32);
            let source = imageops::resize(&source, width, height, filter);
            imageops::replace(cut.get_or_insert_with(black), &source, left, top);
        }
        cut.unwrap_or_else(black)
    }
}

/// `part` must lie inside the frame.
fn crop(frame: &[u8], across: u32, part: Rect) -> RgbaImage {
    let (across, row) = (across as usize * 4, part.width as usize * 4);
    let from = part.y as usize * across + part.x as usize * 4;
    let mut pixels = vec![0; row * part.height as usize];
    sharecrab_cores::rows(&mut pixels, row, |first, lines| {
        for (y, line) in (first..).zip(lines.chunks_exact_mut(row)) {
            sharecrab_cores::copy_swapped(&frame[from + y * across..][..row], line);
        }
    });
    RgbaImage::from_raw(part.width as u32, part.height as u32, pixels)
        .expect("the part lies inside the frame")
}
