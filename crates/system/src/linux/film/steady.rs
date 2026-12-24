//! GNOME draws a filmed window for the screen that it is on, so the pictures get larger or smaller when
//! it goes to a screen with another scale. Here they keep the scale that they had first.

use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use ashpd::desktop::screencast::CursorMode;
use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{Image, ImageRef},
};
use image::RgbaImage;

use super::{
    Film, Pointer, Reads,
    cast::Cast,
    window::{Changing, SOLID, part_with},
};
use crate::{
    Place, Screen,
    system::{cast, gnome, screens},
};

/// How often it is looked whether a window that GNOME cuts off is on another screen by now. Nothing
/// else tells that.
const LOOK_AGAIN: Duration = Duration::from_millis(500);

/// How often a larger film is asked for while the window stays at one place. Right after it moved,
/// GNOME can still take it for one on the screen before, and one between two screens for one on the other.
const TRIES: u32 = 5;

/// GNOME's film of one window.
pub struct Steady {
    film: Cast,
    of: Of,
    /// What the window fills in the newest picture.
    all: Place,
    told: Option<(u32, u32)>,
    /// Where the window lies in its first scale, also where GNOME cuts it off now.
    own: Lies,
    now: Lies,
    /// The pixels of a picture for one pixel as it was first.
    ratio: f64,
    looked: Instant,
    /// The scale of the newest picture isn't known, as GNOME didn't answer.
    unsure: bool,
    /// Another screen has a larger film or another scale.
    others: bool,
    /// Where the window was when a larger film was asked for, and how many times that was.
    asked: (Option<Place>, u32),
    tool: Resizer,
}

/// Where a window lies in its picture.
#[derive(Clone, Copy, Default)]
struct Lies {
    /// Where it begins to be solid, after its shadow.
    start: (i32, i32),
    /// Where its shadow ends.
    end: (i32, i32),
}

/// Which window it is.
#[derive(Clone)]
enum Of {
    /// The extension tells about it. `scale`: the pixels of a unit in the first picture.
    Known {
        id: String,
        pointer: Pointer,
        scale: f64,
    },
    /// The person chose it in GNOME's list, and nothing tells which it is.
    Chosen,
}

impl Steady {
    /// Also tells where the window is, and the pixels of a unit in its picture.
    pub fn of_window(id: &str, pointer: Pointer) -> Result<(Self, gnome::Room, i32)> {
        let film = open(id, pointer)?;
        let mut steady = Self::of(film, Of::Chosen)?;
        part_with(&steady.bare()?, 1).context("the window shows nothing")?;
        let room = gnome::room(id)?;
        let size = Changing::size(&steady.film);
        let scale = drawn_scale(steady.all, room.drawn, size, &scales(&screens::list()?));
        steady.of = Of::Known {
            id: id.to_owned(),
            pointer,
            scale,
        };
        Ok((steady, room, scale as i32))
    }

    pub fn chosen(pointer: bool, called_off: &AtomicBool) -> Result<Self> {
        let draws = pointer && uneven();
        let mode = match (pointer, draws) {
            (_, true) => CursorMode::METADATA,
            (true, _) => CursorMode::EMBEDDED,
            _ => CursorMode::HIDDEN,
        };
        let film = Cast::of_window(cast::choose(mode, called_off)?, None, draws)?;
        Self::of(film, Of::Chosen)
    }

    fn of(film: Cast, of: Of) -> Result<Self> {
        let mut steady = Self {
            all: whole(Changing::size(&film)),
            film,
            of,
            told: None,
            own: Lies::default(),
            now: Lies::default(),
            ratio: 1.,
            looked: Instant::now(),
            unsure: false,
            others: false,
            asked: (None, 0),
            tool: Resizer::new(),
        };
        let screens = screens::list()?;
        steady.measure(&screens)?;
        steady.own = steady.now;
        steady.correct((0., 0.), &scales(&screens));
        Ok(steady)
    }

    /// The whole newest picture, without the pointer. (Its colours can be in another order.)
    pub fn bare(&self) -> Result<RgbaImage> {
        let (width, height) = Changing::size(&self.film);
        let dots = self.film.bare(whole((width, height)))?;
        RgbaImage::from_raw(width, height, dots).context("the picture is too short")
    }

    /// Looks what the window fills in the newest picture.
    fn measure(&mut self, screens: &[Screen]) -> Result<()> {
        self.told = self.film.told();
        // (A window that shows nothing for a moment keeps its size.)
        let picture = self.bare()?;
        if let Some(all) = part_with(&picture, 1) {
            self.all = all;
            let solid = part_with(&picture, SOLID).unwrap_or(all);
            self.now = Lies {
                start: (solid.x, solid.y),
                end: end(all),
            };
        }
        let size = Changing::size(&self.film);
        let drawn = |screen: &Screen| screen.scale().ceil();
        let differs = |screen| is_longer(screen, size) || drawn(screen) != drawn(&screens[0]);
        self.others = screens.iter().any(differs);
        Ok(())
    }

    /// Finds how much finer the pictures are than GNOME told, once their scale is known. `drawn`: where
    /// the window would end if GNOME didn't cut it off.
    fn correct(&mut self, drawn: (f64, f64), scales: &[f64]) {
        let size = Changing::size(&self.film);
        let ends = |now: i32, drawn: f64, most: u32| {
            let cut = now as u32 >= most && drawn > f64::from(most);
            if cut { drawn } else { f64::from(now) }
        };
        let (right, bottom) = end(self.all);
        let end = (ends(right, drawn.0, size.0), ends(bottom, drawn.1, size.1));
        if let Some(told) = self.told {
            self.film.set_finer(finer(told, end, scales));
        }
    }

    /// Whether the window ends in the newest picture where it ended before. Only the dots beside the
    /// ends are read, as this is asked for each picture.
    fn is_as_before(&self) -> Result<bool> {
        let (width, height) = Changing::size(&self.film);
        let (right, bottom) = end(self.all);
        // A place outside of the picture shows nothing.
        let shows = |x: i32, y: i32, wide: u32, high: u32| {
            let part = Place {
                x,
                y,
                width: wide,
                height: high,
            };
            let Some(part) = part.common(whole((width, height))) else {
                return Ok(false);
            };
            let dots = self.film.bare(part)?;
            anyhow::Ok(dots.as_chunks::<4>().0.iter().any(|dot| dot[3] > 0))
        };
        Ok(self.told == self.film.told()
            && shows(right - 1, 0, 1, height)?
            && shows(0, bottom - 1, width, 1)?
            && !shows(right, 0, 1, height)?
            && !shows(0, bottom, width, 1)?)
    }

    /// Finds the scale of the newest picture.
    fn settle(&mut self, new: bool) -> Result<()> {
        // (Other desktops film a chosen window in one scale.)
        if matches!(self.of, Of::Chosen) && !gnome::is_here() {
            return Ok(());
        }
        let size = Changing::size(&self.film);
        let as_before = !new || self.is_as_before()?;
        let known = matches!(self.of, Of::Known { .. });
        let can_be_cut = known && self.others && is_cut(self.all, size);
        let due = (can_be_cut || self.unsure) && self.looked.elapsed() >= LOOK_AGAIN;
        if as_before && !due {
            return Ok(());
        }
        self.looked = Instant::now();
        let screens = screens::list()?;
        if !as_before || self.unsure {
            self.measure(&screens)?;
        }
        match self.of.clone() {
            Of::Known { id, pointer, scale } => {
                let room = gnome::room(&id)?;
                // GNOME cuts the pictures off at the size of the screen on which the film began.
                if self.asked.0 != Some(room.place) {
                    self.asked = (Some(room.place), 0);
                }
                if is_cut(self.all, size)
                    && self.asked.1 < TRIES
                    && is_larger(&screens, room.place, size)
                {
                    self.asked.1 += 1;
                    self.film = open(&id, pointer)?;
                    self.measure(&screens)?;
                }
                let size = Changing::size(&self.film);
                let scales = scales(&screens);
                let now = drawn_scale(self.all, room.drawn, size, &scales);
                self.ratio = now / scale;
                let long = |units: u32| f64::from(units) * now;
                self.correct((long(room.drawn.width), long(room.drawn.height)), &scales);
            }
            Of::Chosen => {
                let scales = scales(&screens);
                if let Some(ratio) = rescaled(self.own, self.now, size, self.ratio, &scales) {
                    self.ratio = ratio;
                } else {
                    self.own = resized(self.own, self.now, size, self.ratio);
                }
                let long = |own: i32| f64::from(own) * self.ratio;
                self.correct((long(self.own.end.0), long(self.own.end.1)), &scales);
            }
        }
        self.unsure = false;
        Ok(())
    }

    /// This part in the size that it had first, blue first.
    fn scaled(&mut self, part: Place) -> Result<Vec<u8>> {
        let along = |from: i32, length: u32, most: u32| {
            let start = f64::from(from) * self.ratio;
            let end = (start + f64::from(length) * self.ratio).min(f64::from(most));
            (start.floor(), start.fract(), end - start, end.ceil())
        };
        let (width, height) = Changing::size(&self.film);
        let (left, inside_left, wide, right) = along(part.x, part.width, width);
        let (top, inside_top, high, bottom) = along(part.y, part.height, height);
        let from = Place {
            x: left as i32,
            y: top as i32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        };
        let mut dots = vec![0; from.width as usize * from.height as usize * 4];
        self.film.read(from, &mut dots, from.width as usize * 4)?;
        let picture = ImageRef::new(from.width, from.height, &dots, PixelType::U8x4)?;
        let mut scaled = Image::new(part.width, part.height, PixelType::U8x4);
        // (What is see-through is dark in the pictures already.)
        let how = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
            .use_alpha(false)
            .crop(inside_left, inside_top, wide, high);
        self.tool.resize(&picture, &mut scaled, &how)?;
        Ok(scaled.into_vec())
    }
}

impl Changing for Steady {
    // (GNOME can have sent a picture in another scale since the last look.)
    fn renew(&mut self) -> Result<()> {
        self.look().map(drop)
    }

    fn size(&self) -> (u32, u32) {
        let (width, height) = Changing::size(&self.film);
        let long = |length: u32| (f64::from(length) / self.ratio) as u32;
        (long(width), long(height))
    }
}

impl Film for Steady {
    fn look(&mut self) -> Result<Option<Instant>> {
        let (new, before) = (self.film.look()?, self.ratio);
        if let Err(error) = self.settle(new.is_some())
            && !std::mem::replace(&mut self.unsure, true)
        {
            log::warn!("the scale of the filmed window: {error:#}");
        }
        let changed = (self.ratio != before).then(Instant::now);
        Ok(new.or(changed))
    }

    fn hold(&mut self, part: Place, then: Reads) -> Result<()> {
        if self.ratio == 1. {
            return self.film.hold(part, then);
        }
        let dots = self.scaled(part)?;
        let long = part.width as usize * 4;
        then(&|piece, into, stride| {
            let left = (piece.x - part.x) as usize * 4;
            let rows = dots.chunks(long).skip((piece.y - part.y) as usize);
            let rows = rows.take(piece.height as usize);
            for (row, into) in rows.zip(into.chunks_mut(stride)) {
                let wide = piece.width as usize * 4;
                let from = row.get(left..left + wide).context("outside of the part")?;
                into.get_mut(..wide)
                    .context("too little memory")?
                    .copy_from_slice(from);
            }
            Ok(())
        })
    }

    fn pointer(&self) -> Option<((i32, i32), bool)> {
        let ((x, y), held) = self.film.pointer()?;
        let at = |at: i32| (f64::from(at) / self.ratio).round() as i32;
        Some(((at(x), at(y)), held))
    }

    fn scale(&self) -> f64 {
        match self.of {
            Of::Known { scale, .. } => scale,
            Of::Chosen => 1.,
        }
    }
}

/// Films this window, and tells where the pointer is, if that is wanted.
fn open(id: &str, pointer: Pointer) -> Result<Cast> {
    let draws = pointer.drawn && uneven();
    let mode = if pointer.drawn && !draws {
        gnome::Pointer::Drawn
    } else {
        gnome::Pointer::Hidden
    };
    // (As with the screens, a film that also tells the pointer has fewer pictures.)
    let pointing = (pointer.told || draws).then(|| gnome::film(id, gnome::Pointer::Told));
    let pointing = pointing.transpose().unwrap_or_else(|error| {
        log::warn!("no place of the pointer: {error:#}");
        None
    });
    Cast::of_window(gnome::film(id, mode)?, pointing, draws)
}

fn scales(screens: &[Screen]) -> Vec<f64> {
    screens.iter().map(Screen::scale).collect()
}

/// Whether GNOME can tell a wrong size for a window, and draws the pointer at a wrong place in its film.
fn uneven() -> bool {
    let scales = scales(&screens::list().unwrap_or_default());
    let uneven = |scale: &f64| scale.fract() != 0. || *scale != scales[0];
    gnome::is_here() && scales.iter().any(uneven)
}

/// How much finer the picture of a window is than the size that GNOME `told`. The window has its `end`
/// there, but for what is quite clear at its edges. GNOME draws many windows with the scale of their
/// screen rounded up, and tells the size of what their programs drew.
fn finer(told: (u32, u32), end: (f64, f64), scales: &[f64]) -> f64 {
    let finest = scales.iter().copied().fold(1., f64::max).ceil();
    let can_be = scales.iter().flat_map(|scale| {
        let drawn = scale.ceil();
        [drawn, drawn / scale, drawn / finest]
    });
    let off = |finer: f64| {
        let off = |told: u32, end: f64| (f64::from(told) * finer - end).abs();
        off(told.0, end.0) + off(told.1, end.1)
    };
    can_be.fold(
        1.,
        |best, one| if off(one) < off(best) { one } else { best },
    )
}

/// The pixels of a unit in a film of this size. GNOME draws a window with the scale of a screen, rounded
/// up. `drawn` is what its program draws, in units.
fn drawn_scale(all: Place, drawn: Place, size: (u32, u32), scales: &[f64]) -> f64 {
    let off = |scale: f64| {
        let off = |units: u32, most: u32, end: i32| {
            ((f64::from(units) * scale).min(most.into()) - f64::from(end)).abs()
        };
        off(drawn.width, size.0, end(all).0) + off(drawn.height, size.1, end(all).1)
    };
    let nearer = |best: f64, one: f64| if off(one) < off(best) { one } else { best };
    scales.iter().map(|scale| scale.ceil()).fold(1., nearer)
}

/// The pixels of a picture for one pixel as it was first, judged by where the window lies: `own` in its
/// first scale, `now` in a film of this size. `ratio` is what it was before. `None`: the window has
/// another size of its own.
fn rescaled(own: Lies, now: Lies, size: (u32, u32), ratio: f64, scales: &[f64]) -> Option<f64> {
    // (Its own size is a whole number of units, but what is quite clear at the edges can differ.)
    let near = |own: i32, now: i32, most: u32, by: f64| {
        let wanted = f64::from(own) * by;
        let cut = wanted > f64::from(most) && now as u32 == most;
        let near = cut || (wanted - f64::from(now)).abs() <= 2. * by.max(1.);
        near.then_some(cut)
    };
    // (One that fills the film can also have become as large as that, and then it has no shadow.)
    let begins = |by: f64| {
        let near = |own: i32, now: i32| (f64::from(own) * by - f64::from(now)).abs() <= by.max(1.);
        let ((x, y), (now_x, now_y)) = (own.start, now.start);
        now_x > 1 && now_y > 1 && near(x, now_x) && near(y, now_y)
    };
    let fits = |by: f64| {
        let wide = near(own.end.0, now.end.0, size.0, by);
        let high = near(own.end.1, now.end.1, size.1, by);
        wide.zip(high)
            .is_some_and(|(wide, high)| by == ratio || !(wide && high) || begins(by))
    };
    if fits(ratio) {
        return Some(ratio);
    }
    let whole: Vec<f64> = scales.iter().map(|scale| scale.ceil()).collect();
    let mut can_be = whole
        .iter()
        .flat_map(|to| whole.iter().map(move |from| to / from));
    can_be.find(|by| fits(*by))
}

/// Where a window lies in its first scale after it got another size. Where GNOME still cuts it off,
/// nothing tells its new end, so the old one stays.
fn resized(own: Lies, now: Lies, size: (u32, u32), ratio: f64) -> Lies {
    let first = |now: i32| (f64::from(now) / ratio).round() as i32;
    let ends = |own: i32, now: i32, most: u32| {
        let cut = now as u32 >= most && f64::from(own) * ratio > f64::from(most);
        if cut { own } else { first(now) }
    };
    Lies {
        start: (first(now.start.0), first(now.start.1)),
        end: (
            ends(own.end.0, now.end.0, size.0),
            ends(own.end.1, now.end.1, size.1),
        ),
    }
}

/// Whether the screen that shows most of this place has a larger film than this one.
fn is_larger(screens: &[Screen], place: Place, size: (u32, u32)) -> bool {
    let shown = |screen: &&Screen| {
        let part = screen.place.common(place);
        part.map_or(0, |part| u64::from(part.width) * u64::from(part.height))
    };
    let most = screens.iter().max_by_key(shown);
    most.is_some_and(|screen| is_longer(screen, size))
}

/// Whether the film of a window on this screen is wider or higher than one of this size.
fn is_longer(screen: &Screen, (width, height): (u32, u32)) -> bool {
    let long = |units: u32| units * screen.scale().ceil() as u32;
    long(screen.place.width) > width || long(screen.place.height) > height
}

/// Whether the window can go on beyond the end of its film.
fn is_cut(all: Place, (width, height): (u32, u32)) -> bool {
    let (right, bottom) = end(all);
    right >= width as i32 || bottom >= height as i32
}

fn end(place: Place) -> (i32, i32) {
    (place.x + place.width as i32, place.y + place.height as i32)
}

fn whole((width, height): (u32, u32)) -> Place {
    Place {
        x: 0,
        y: 0,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_told_size_of_a_window_is_put_right() {
        // What GNOME told, where the window ends in the picture, and the scales of the screens.
        let cases: [(_, _, &[f64], f64); 7] = [
            ((628, 429), (624., 425.), &[1.], 1.),
            ((1256, 858), (1250., 852.), &[2., 1.], 1.),
            ((785, 536), (1250., 852.), &[1.25, 1.], 1.6),
            ((1047, 715), (1250., 852.), &[4. / 3., 5. / 3.], 1.2),
            // One for X11, on the coarser screen.
            ((400, 288), (200., 144.), &[2., 1.], 0.5),
            ((200, 144), (400., 288.), &[2., 1.], 2.),
            // A film of 1280 dots cuts it off.
            ((1125, 487), (1800., 780.), &[1., 1.25], 1.6),
        ];
        for (told, end, scales, wanted) in cases {
            assert!(
                (finer(told, end, scales) - wanted).abs() < 0.001,
                "{told:?}"
            );
        }
    }

    #[test]
    fn a_window_that_is_cut_off_keeps_its_width() {
        let lies = |end| Lies { start: (0, 0), end };
        let scales = [1., 2.];
        // It is cut off on the finer screen, gets less high there, and goes back.
        let own = resized(lies((700, 390)), lies((1280, 700)), (1280, 800), 2.);
        assert_eq!(own.end, (700, 350));
        let back = rescaled(own, lies((700, 350)), (1280, 800), 2., &scales);
        assert_eq!(back, Some(1.));
        // It gets narrower, or fills the film.
        let own = |now, ratio| resized(lies((700, 390)), lies(now), (1280, 800), ratio).end;
        assert_eq!(own((1000, 780), 2.), (500, 390));
        assert_eq!(own((1280, 800), 1.), (1280, 800));
    }

    #[test]
    fn a_new_scale_is_not_a_new_size() {
        let lies = |start, end| Lies { start, end };
        let by = |own, now, ratio, scales: &[f64]| {
            let (own, now) = (lies((0, 0), own), lies((0, 0), now));
            rescaled(own, now, (1280, 800), ratio, scales)
        };
        let scales = [1., 2.];
        // To the finer screen, and back. A clear edge is a dot wider.
        assert_eq!(by((624, 390), (1249, 780), 1., &scales), Some(2.));
        assert_eq!(by((624, 390), (624, 390), 2., &scales), Some(1.));
        // It began on the finer screen.
        assert_eq!(by((1249, 780), (624, 390), 1., &scales), Some(0.5));
        // GNOME cuts off what is wider than the film, and doesn't on the way back.
        assert_eq!(by((700, 390), (1280, 780), 1., &[1., 1.25]), Some(2.));
        assert_eq!(by((700, 390), (1280, 780), 2., &[1., 1.25]), Some(2.));
        assert_eq!(by((700, 390), (700, 390), 2., &[1., 1.25]), Some(1.));
        // The person made it larger, or the whole screen.
        assert_eq!(by((624, 390), (900, 780), 1., &scales), None);
        assert_eq!(by((700, 500), (1280, 800), 1., &scales), None);
        // It is cut off on both sides, as its shadow shows. Without one it fills the whole screen.
        let own = lies((14, 12), (900, 600));
        let fills = |start| rescaled(own, lies(start, (1280, 800)), (1280, 800), 1., &scales);
        assert_eq!(fills((28, 24)), Some(2.));
        assert_eq!(fills((0, 0)), None);
        // All screens draw it alike.
        assert_eq!(by((624, 390), (1248, 780), 1., &[2., 2.]), None);
        assert_eq!(by((624, 390), (1248, 780), 1., &[1.25, 2.]), None);
    }

    #[test]
    fn the_scale_is_known_from_the_units() {
        let units = |width, height| whole((width, height));
        let scale = |all, drawn| drawn_scale(all, drawn, (1280, 800), &[1., 1.25]);
        // (The outermost dots of a shadow are quite clear.)
        assert_eq!(scale(units(624, 425), units(628, 429)), 1.);
        assert_eq!(scale(units(1250, 800), units(628, 429)), 2.);
        // It is larger and on another screen at once.
        assert_eq!(scale(units(1280, 800), units(700, 500)), 2.);
    }

    #[test]
    fn only_a_larger_film_is_opened() {
        let screen = |x, width, height, scale| Screen {
            name: String::new(),
            place: Place {
                x,
                ..whole((width, height))
            },
            pixels: (width * scale, height * scale),
        };
        let screens = [screen(0, 800, 500, 2), screen(800, 1280, 800, 1)];
        let at = |x| Place {
            x,
            ..whole((700, 400))
        };
        // Most of the window is still on the coarser screen, then on the finer one.
        assert!(!is_larger(&screens, at(700), (1280, 800)));
        assert!(is_larger(&screens, at(100), (1280, 800)));
        assert!(!is_larger(&screens, at(100), (1600, 1000)));
    }
}
