//! The film of one window by itself, whatever lies over it.

use std::{
    sync::{OnceLock, atomic::AtomicBool},
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use image::RgbaImage;

use super::{Film, Pointer, Reads, copy, steady::Steady, x11};
use crate::{
    Place, Seen,
    system::{Session, alone, around, cast, gnome, pixels, session, sway, windows},
};

/// The film of a window as it began. The window can move, and one that gets smaller leaves black.
pub struct Filmed {
    pub film: Box<dyn Film>,
    /// In the pixels of the film.
    pub size: (u32, u32),
    /// The part of the desktop that it shows. `None`: the desktop doesn't tell.
    pub place: Option<Place>,
}

/// Films this window, of which `place` was chosen when it was as `seen`. The film can show less: Sway and
/// KWin draw the title bar, and it isn't in the film. `None`: the desktop has no film of a window.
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
            let part = windows::kept_part(&seen.id)?.map_or(Some(place), |part| place.common(part));
            let Some(place) = part else {
                return Ok(None);
            };
            // One that is see-through belongs to what is behind it.
            if alone::picture(seen, place, false)?.is_none() {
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
    let (film, gnome::Room { place, drawn }, scale) = Steady::of_window(id, pointer)?;
    let corner = ((place.x - drawn.x) * scale, (place.y - drawn.y) * scale);
    let (width, height) = film.size();
    let long = |units: u32, all: u32, from: i32| {
        (units * scale as u32).min(all.saturating_sub(from.max(0) as u32))
    };
    let size = (
        long(place.width, width, corner.0),
        long(place.height, height, corner.1),
    );
    Ok(Filmed {
        film: Box::new(Own { film, corner }),
        size,
        place: Some(place),
    })
}

/// Whether the desktop has a list of its own, where the person chooses a window for a film.
pub fn can_choose() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    *CAN.get_or_init(|| session() == Some(Session::Wayland) && cast::can_choose())
}

/// Films the window that the person chooses in the desktop's own list. (This film doesn't tell where the
/// pointer is: the desktop would ask once more for that.)
pub fn chosen(pointer: bool, called_off: &AtomicBool) -> Result<Filmed> {
    let film = Steady::chosen(pointer, called_off)?;
    let whole = film.bare()?;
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
pub(super) const SOLID: u8 = 128;
/// No shadow is wider, on a screen with a scale of 2.
const WIDEST_SHADOW: i32 = 200;
/// Nor is the line that GTK draws around a window, which can be far more solid than the shadow, on a
/// screen with a scale of 3.
const WIDEST_LINE: u32 = 3;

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
        without_line(picture, solid)
    } else {
        all
    }
}

/// The part without the line around it. A window that is see-through itself is so up to its edge, but the
/// line is less solid than what follows it.
fn without_line(picture: &RgbaImage, part: Place) -> Place {
    let Place { width, height, .. } = part;
    let (left, top) = (part.x as u32, part.y as u32);
    let dot = |x: u32, y: u32| picture.get_pixel(left + x, top + y)[3];
    let row = |y: u32| (0..width).map(|x| dot(x, y)).max();
    let column = |x: u32| (0..height).map(|y| dot(x, y)).max();
    // How many lines come before the most solid one.
    let before = |solid: &dyn Fn(u32) -> Option<u8>, all: u32| {
        let lines = 0..all.min(WIDEST_LINE + 1);
        lines.rev().max_by_key(|line| solid(*line)).unwrap_or(0)
    };
    let (from_left, from_top) = (before(&column, width), before(&row, height));
    let from_right = before(&|x| column(width - 1 - x), width);
    let from_bottom = before(&|y| row(height - 1 - y), height);
    Place {
        x: part.x + from_left as i32,
        y: part.y + from_top as i32,
        width: width.saturating_sub(from_left + from_right).max(1),
        height: height.saturating_sub(from_top + from_bottom).max(1),
    }
}

/// The smallest part of the picture with all pixels that are at least this solid.
pub(super) fn part_with(picture: &RgbaImage, solid: u8) -> Option<Place> {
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
    /// Makes sure that the size is the one of the newest picture.
    fn renew(&mut self) -> Result<()> {
        Ok(())
    }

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
        self.film.renew()?;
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

    fn comes_back(&self) -> bool {
        self.film.comes_back()
    }

    fn pointer(&self) -> Option<((i32, i32), bool)> {
        let ((x, y), held) = self.film.pointer()?;
        Some(((x - self.corner.0, y - self.corner.1), held))
    }

    fn scale(&self) -> f64 {
        self.film.scale()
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
    fn the_line_around_a_window_is_not_the_window() {
        use image::Rgba;
        // As GTK draws it: a shadow, then a line of two dots, then the window.
        let window = |line: u8, inside: u8| {
            RgbaImage::from_fn(600, 400, |x, y| {
                let within = |by: u32| (by..600 - by).contains(&x) && (by..400 - by).contains(&y);
                let solid = match () {
                    () if within(50) => inside,
                    () if within(48) => line,
                    () => 90,
                };
                Rgba([9, 9, 9, solid])
            })
        };
        let of = |picture| {
            let place = without_shadow(&picture);
            (place.x, place.y, place.width, place.height)
        };
        assert_eq!(of(window(137, 255)), (50, 50, 500, 300));
        assert_eq!(of(window(217, 255)), (50, 50, 500, 300));
        // Without a line, also when it is see-through.
        assert_eq!(of(window(90, 200)), (50, 50, 500, 300));
        assert_eq!(of(window(200, 200)), (48, 48, 504, 304));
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
