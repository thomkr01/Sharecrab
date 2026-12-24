//! The film of one window by itself, whatever lies over it.

use std::{
    sync::{OnceLock, atomic::AtomicBool},
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use ashpd::desktop::screencast::CursorMode;
use image::RgbaImage;

use super::{Film, Pointer, Reads, cast::Cast, copy, x11};
use crate::{
    Place, Screen, Seen,
    system::{Session, alone, around, cast, gnome, pixels, screens, session, sway},
};

/// The film of a window as it began. The window can move, and one that gets smaller leaves black.
pub struct Filmed {
    pub film: Box<dyn Film>,
    /// In the pixels of the film.
    pub size: (u32, u32),
    /// The part of the desktop that it shows. `None`: the desktop doesn't tell.
    pub place: Option<Place>,
}

/// Films this window, of which `place` was chosen when it was as `seen`. The film can show less: Sway
/// draws the title bar, and it isn't in the film. `None`: the desktop has no film of a window.
pub fn of_window(seen: &Seen, place: Place, pointer: Pointer) -> Result<Option<Filmed>> {
    match session() {
        Some(Session::X11) => {
            let now = around::windows()?.into_iter().find(|now| now.id == seen.id);
            let now = now.context("the window is gone")?.place;
            let place = Place {
                x: place.x + now.x - seen.place.x,
                y: place.y + now.y - seen.place.y,
                ..place
            };
            // One that is see-through belongs to what is behind it.
            if alone::picture(&seen.id, place, false)?.is_none() {
                return Ok(None);
            }
            let Some((film, at)) = x11::of_window(&seen.id, pointer.drawn)? else {
                return Ok(None);
            };
            let corner = (place.x - at.0, place.y - at.1);
            Ok(Some(Filmed {
                film: Box::new(Own { film, corner }),
                size: (place.width, place.height),
                place: Some(place),
            }))
        }
        // (This film doesn't tell where the pointer is, so it gets no ring.)
        Some(Session::Wayland) if sees_windows() => {
            let Some((name, inside)) = sway::filmed(&seen.id)? else {
                return Ok(None);
            };
            let film = copy::Eye::of_window(&name, pointer.drawn)?;
            let size = film.size();
            let film = Own {
                film,
                corner: (0, 0),
            };
            Ok(Some(Filmed {
                film: Box::new(film),
                size,
                place: Some(inside),
            }))
        }
        Some(Session::Wayland) if gnome::is_on() => on_gnome(&seen.id, pointer).map(Some),
        _ => Ok(None),
    }
}

/// GNOME's film of a window shows all that its program draws, also its own shadow.
fn on_gnome(id: &str, pointer: Pointer) -> Result<Filmed> {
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
    let mut film = Cast::of_window(gnome::film(id, mode)?, pointing, draws)?;
    let whole = now(&mut film)?;
    let all = part_with(&whole, 1).context("the window shows nothing")?;
    let told = film.told().unwrap_or(whole.dimensions());
    let finer = finer(told, all, &scales()?);
    film.set_finer(finer);
    let gnome::Room { place, drawn } = gnome::room(id)?;
    // GNOME draws a window with a whole number of pixels for a unit.
    let scale = f64::from(told.0) * finer / f64::from(drawn.width.max(1));
    let scale = scale.round().max(1.) as i32;
    let corner = ((place.x - drawn.x) * scale, (place.y - drawn.y) * scale);
    let long = |units: u32, all: u32, from: i32| {
        (units * scale as u32).min(all.saturating_sub(from.max(0) as u32))
    };
    let size = (
        long(place.width, whole.width(), corner.0),
        long(place.height, whole.height(), corner.1),
    );
    Ok(Filmed {
        film: Box::new(Own { film, corner }),
        size,
        place: Some(place),
    })
}

fn scales() -> Result<Vec<f64>> {
    Ok(screens::list()?.iter().map(Screen::scale).collect())
}

/// Whether GNOME can tell a wrong size for a window, and draws the pointer at a wrong place in its film.
fn uneven() -> bool {
    let scales = scales().unwrap_or_default();
    let uneven = |scale: &f64| scale.fract() != 0. || *scale != scales[0];
    gnome::is_here() && scales.iter().any(uneven)
}

/// How much finer the picture of a window is than the size that GNOME `told`. `all` is what the window
/// fills, but for what is quite clear at its edges. GNOME draws many windows with the scale of their
/// screen rounded up, and tells the size of what their programs drew.
fn finer(told: (u32, u32), all: Place, scales: &[f64]) -> f64 {
    let finest = scales.iter().copied().fold(1., f64::max).ceil();
    let can_be = scales.iter().flat_map(|scale| {
        let drawn = scale.ceil();
        [drawn, drawn / scale, drawn / finest]
    });
    let off = |finer: f64| {
        let off = |told: u32, end: i32| (f64::from(told) * finer - f64::from(end)).abs();
        off(told.0, all.x + all.width as i32) + off(told.1, all.y + all.height as i32)
    };
    can_be.fold(
        1.,
        |best, one| if off(one) < off(best) { one } else { best },
    )
}

/// Whether the desktop has a list of its own, where the person chooses a window for a film.
pub fn can_choose() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    *CAN.get_or_init(|| session() == Some(Session::Wayland) && cast::can_choose())
}

/// Films the window that the person chooses in the desktop's own list. (This film doesn't tell where the
/// pointer is: the desktop would ask once more for that.)
pub fn chosen(pointer: bool, called_off: &AtomicBool) -> Result<Filmed> {
    let draws = pointer && uneven();
    let mode = match (pointer, draws) {
        (_, true) => CursorMode::METADATA,
        (true, _) => CursorMode::EMBEDDED,
        _ => CursorMode::HIDDEN,
    };
    let mut film = Cast::of_window(cast::choose(mode, called_off)?, None, draws)?;
    let whole = now(&mut film)?;
    if let (Some(told), Some(all)) = (film.told(), part_with(&whole, 1)) {
        film.set_finer(finer(told, all, &scales()?));
    }
    let part = without_shadow(&whole);
    Ok(Filmed {
        film: Box::new(Own {
            film,
            corner: (part.x, part.y),
        }),
        size: (part.width, part.height),
        place: None,
    })
}

/// How solid a pixel of a window is at least. A shadow is less.
const SOLID: u8 = 128;
/// No shadow is wider, on a screen with a scale of 2.
const WIDEST_SHADOW: i32 = 200;

/// The part of the picture that the window fills, without the shadow that its program draws around it.
fn without_shadow(picture: &RgbaImage) -> Place {
    let (width, height) = picture.dimensions();
    let whole = Place {
        x: 0,
        y: 0,
        width,
        height,
    };
    let (Some(all), Some(solid)) = (part_with(picture, 1), part_with(picture, SOLID)) else {
        return whole;
    };
    let end = |place: Place| (place.x + place.width as i32, place.y + place.height as i32);
    let ((right, bottom), (last_right, last_bottom)) = (end(solid), end(all));
    let margins = [
        solid.x - all.x,
        solid.y - all.y,
        last_right - right,
        last_bottom - bottom,
    ];
    // Wider ones are a part of the window that is see-through itself.
    if margins.iter().all(|margin| *margin <= WIDEST_SHADOW) {
        solid
    } else {
        all
    }
}

/// The smallest part of the picture with all pixels that are at least this solid.
fn part_with(picture: &RgbaImage, solid: u8) -> Option<Place> {
    let dots = picture.enumerate_pixels();
    let dots = dots.filter(|(.., dot)| dot[3] >= solid);
    let dots = dots.map(|(x, y, _)| (x, y, x + 1, y + 1));
    let (left, top, right, bottom) = dots.reduce(|all, dot| {
        (
            all.0.min(dot.0),
            all.1.min(dot.1),
            all.2.max(dot.2),
            all.3.max(dot.3),
        )
    })?;
    Some(Place {
        x: left as i32,
        y: top as i32,
        width: right - left,
        height: bottom - top,
    })
}

/// Whether this is a Sway that films single windows.
pub fn sees_windows() -> bool {
    static SEES: OnceLock<bool> = OnceLock::new();
    *SEES.get_or_init(|| sway::is_here() && copy::Eye::sees_windows())
}

/// One picture of a window by itself, with its see-through places: on Sway without the title bar. `None`:
/// the desktop has none.
pub fn picture(id: &str, pointer: bool) -> Result<Option<RgbaImage>> {
    if sees_windows() {
        let Some((name, _)) = sway::filmed(id)? else {
            return Ok(None);
        };
        return now(&mut copy::Eye::of_window(&name, pointer)?).map(Some);
    }
    if !gnome::is_on() {
        return Ok(None);
    }
    let pointer = Pointer {
        drawn: pointer,
        told: false,
    };
    let Filmed { mut film, size, .. } = on_gnome(id, pointer)?;
    read(film.as_mut(), size).map(Some)
}

/// One picture of the window that the person chooses in the desktop's own list.
pub fn chosen_picture(pointer: bool) -> Result<RgbaImage> {
    let Filmed { mut film, size, .. } = chosen(pointer, &AtomicBool::new(false))?;
    let mut picture = read(film.as_mut(), size)?;
    pixels::whole(&mut picture);
    Ok(picture)
}

fn now(film: &mut impl Changing) -> Result<RgbaImage> {
    let size = film.size();
    read(film, size)
}

/// The newest picture of this size, from the corner.
fn read(film: &mut dyn Film, (width, height): (u32, u32)) -> Result<RgbaImage> {
    let whole = Place {
        x: 0,
        y: 0,
        width,
        height,
    };
    let stride = width as usize * 4;
    let mut dots = vec![0; stride * height as usize];
    film.read(whole, &mut dots, stride)?;
    for pixel in dots.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let picture = RgbaImage::from_raw(width, height, dots);
    picture.context("the picture is too short")
}

/// A film that has a size of its own, and changes it.
pub trait Changing: Film {
    fn size(&self) -> (u32, u32);
}

struct Own<F> {
    film: F,
    /// Where the chosen part begins in the film.
    corner: (i32, i32),
}

impl<F: Changing> Film for Own<F> {
    fn look(&mut self) -> Result<Option<Instant>> {
        self.film.look()
    }

    fn hold(&mut self, part: Place, then: Reads) -> Result<()> {
        let (left, top) = self.corner;
        let in_film = |part: Place| Place {
            x: part.x + left,
            y: part.y + top,
            ..part
        };
        let (width, height) = self.film.size();
        let whole = Place {
            x: 0,
            y: 0,
            width,
            height,
        };
        let Some(seen) = in_film(part).common(whole) else {
            return then(&|part, into, stride| black(part, into, stride));
        };
        self.film.hold(seen, &mut |read| {
            then(&|part, into, stride| {
                let part = in_film(part);
                let shown = part.common(seen);
                if shown == Some(part) {
                    return read(part, into, stride);
                }
                black(part, into, stride)?;
                shown.map_or(Ok(()), |shown| {
                    let down = (shown.y - part.y) as usize;
                    let at = down * stride + (shown.x - part.x) as usize * 4;
                    read(shown, &mut into[at..], stride)
                })
            })
        })
    }

    fn pointer(&self) -> Option<((i32, i32), bool)> {
        let ((x, y), held) = self.film.pointer()?;
        Some(((x - self.corner.0, y - self.corner.1), held))
    }
}

fn black(part: Place, into: &mut [u8], stride: usize) -> Result<()> {
    let row = part.width as usize * 4;
    ensure!(stride >= row, "too little memory");
    for into in into.chunks_mut(stride).take(part.height as usize) {
        into.get_mut(..row).context("too little memory")?.fill(0);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_told_size_of_a_window_is_put_right() {
        // What GNOME told, where the window ends in the picture, and the scales of the screens.
        let cases: [(_, _, &[f64], f64); 6] = [
            ((628, 429), (624, 425), &[1.], 1.),
            ((1256, 858), (1250, 852), &[2., 1.], 1.),
            ((785, 536), (1250, 852), &[1.25, 1.], 1.6),
            ((1047, 715), (1250, 852), &[4. / 3., 5. / 3.], 1.2),
            // One for X11, on the coarser screen.
            ((400, 288), (200, 144), &[2., 1.], 0.5),
            ((200, 144), (400, 288), &[2., 1.], 2.),
        ];
        for (told, (width, height), scales, wanted) in cases {
            let all = Place {
                x: 0,
                y: 0,
                width,
                height,
            };
            assert!(
                (finer(told, all, scales) - wanted).abs() < 0.001,
                "{told:?}"
            );
        }
    }

    /// A film of 3 x 2 dots, each with its own number.
    struct Dots;

    impl Film for Dots {
        fn look(&mut self) -> Result<Option<Instant>> {
            Ok(None)
        }

        fn hold(&mut self, held: Place, then: Reads) -> Result<()> {
            then(&|part, into, stride| {
                assert!(part.is_in(&held), "{part:?} isn't held");
                for y in 0..part.height as usize {
                    for x in 0..part.width as usize {
                        let dot = (part.y as usize + y) * 3 + part.x as usize + x + 1;
                        into[y * stride + x * 4..][..4].fill(dot as u8);
                    }
                }
                Ok(())
            })
        }

        fn pointer(&self) -> Option<((i32, i32), bool)> {
            Some(((2, 1), false))
        }
    }

    impl Changing for Dots {
        fn size(&self) -> (u32, u32) {
            (3, 2)
        }
    }

    #[test]
    fn a_shadow_is_not_the_window() {
        use image::Rgba;
        // Nothing, then a shadow, then the window.
        let mut picture = RgbaImage::new(600, 400);
        for (x, y, dot) in picture.enumerate_pixels_mut() {
            let within = |by: u32| (by..500 - by).contains(&x) && (by..300 - by).contains(&y);
            *dot = Rgba([
                9,
                9,
                9,
                if within(20) {
                    255
                } else {
                    40 * u8::from(within(5))
                },
            ]);
        }
        let window = without_shadow(&picture);
        let of = |place: Place| (place.x, place.y, place.width, place.height);
        assert_eq!(of(window), (20, 20, 460, 260));
        // A see-through window with a solid title bar is taken whole.
        let mut clear = RgbaImage::from_pixel(600, 400, Rgba([9, 9, 9, 90]));
        for (_, _, dot) in clear.enumerate_pixels_mut().filter(|(_, y, _)| *y < 40) {
            dot[3] = 255;
        }
        assert_eq!(of(without_shadow(&clear)), (0, 0, 600, 400));
    }

    #[test]
    fn what_the_window_lost_is_black() {
        let mut film = Own {
            film: Dots,
            corner: (1, 0),
        };
        let mut read = |x, y, width, height| {
            let part = Place {
                x,
                y,
                width,
                height,
            };
            let stride = width as usize * 4;
            let mut into = vec![9; stride * height as usize];
            film.read(part, &mut into, stride).unwrap();
            into.chunks(4).map(|dot| dot[0]).collect::<Vec<_>>()
        };
        assert_eq!(read(0, 0, 2, 2), [2, 3, 5, 6]);
        assert_eq!(read(0, 1, 3, 2), [5, 6, 0, 0, 0, 0]);
        assert_eq!(read(-2, 0, 2, 1), [0, 1]);
        assert_eq!(read(5, 5, 1, 1), [0]);
        assert_eq!(film.pointer(), Some(((1, 1), false)));
    }
}
