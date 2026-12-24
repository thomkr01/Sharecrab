//! The film of one window by itself, whatever lies over it.

use std::{sync::OnceLock, time::Instant};

use anyhow::{Context, Result, ensure};
use image::RgbaImage;

use super::{Film, Pointer, Reads, copy, x11};
use crate::{
    Place, Seen,
    system::{Session, alone, around, session, sway},
};

/// Films this window, of which `place` was chosen when it was as `seen`. Tells the part of the desktop that the
/// film shows, which can be smaller: Sway draws the title bar, and it isn't in the film. The window can
/// move, and one that gets smaller leaves black. `None`: the desktop has no film of a window.
pub fn of_window(
    seen: &Seen,
    place: Place,
    pointer: Pointer,
) -> Result<Option<(Place, Box<dyn Film>)>> {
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
            Ok(Some((place, Box::new(Own { film, corner }))))
        }
        // (This film doesn't tell where the pointer is, so it gets no ring.)
        Some(Session::Wayland) if sees_windows() => {
            let Some((name, inside)) = sway::filmed(&seen.id)? else {
                return Ok(None);
            };
            let film = copy::Eye::of_window(&name, pointer.drawn)?;
            let film = Own {
                film,
                corner: (0, 0),
            };
            Ok(Some((inside, Box::new(film))))
        }
        _ => Ok(None),
    }
}

/// Whether this is a Sway that films single windows.
pub fn sees_windows() -> bool {
    static SEES: OnceLock<bool> = OnceLock::new();
    *SEES.get_or_init(|| sway::is_here() && copy::Eye::sees_windows())
}

/// One picture of a window on Sway, without the title bar. `None`: this Sway has none.
pub fn picture(id: &str, pointer: bool) -> Result<Option<RgbaImage>> {
    if !sees_windows() {
        return Ok(None);
    }
    let Some((name, _)) = sway::filmed(id)? else {
        return Ok(None);
    };
    let mut film = copy::Eye::of_window(&name, pointer)?;
    let (width, height) = film.size();
    let whole = Place {
        x: 0,
        y: 0,
        width,
        height,
    };
    let stride = width as usize * 4;
    let mut pixels = vec![0; stride * height as usize];
    film.read(whole, &mut pixels, stride)?;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let picture = RgbaImage::from_raw(width, height, pixels);
    picture.context("the picture is too short").map(Some)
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
