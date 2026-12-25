//! The picture of one window by itself: without what lies over it, and without what shows behind its
//! round corners. On X11 a compositor keeps such a picture of each window. Sway and GNOME film them.

use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use x11rb::connection::Connection;
use x11rb::protocol::{
    composite::ConnectionExt as _,
    shape::{ConnectionExt as _, SK},
    xproto::{ConnectionExt as _, Pixmap, Window},
};
use x11rb::rust_connection::RustConnection;

use super::{Session, film, gnome, pixels, session, windows::Desktop, x11};
use crate::{Place, Seen};

/// How far from a corner a window can be round, for each dot of an inch that the scale has.
const ROUND: f64 = 24.;

/// Whether the desktop can have pictures of a window by itself.
pub fn can() -> bool {
    match session() {
        Some(Session::X11) => true,
        Some(Session::Wayland) => film::sees_windows() || gnome::is_on(),
        None => false,
    }
}

/// The part of the window that lies at `place`, on Wayland all of it, with the pointer if `pointer`. `None`: the desktop has no picture of it alone, or the window is see-through and belongs
/// to what is behind it.
pub fn picture(seen: &Seen, place: Place, pointer: bool) -> Result<Option<RgbaImage>> {
    if session() == Some(Session::Wayland) {
        let Some(mut picture) = film::of_window_once(&seen.id, pointer)? else {
            return Ok(None);
        };
        if gnome::is_on() {
            let (round, soft) = limits(picture.width(), seen.place);
            if !only_round(&picture, round, soft) {
                return Ok(None);
            }
            pixels::whole(&mut picture);
        }
        return Ok(Some(picture));
    }
    let Some((connection, frame)) = kept(&seen.id)? else {
        return Ok(None);
    };
    let (kept, whole_place) = name(&connection, frame)?;
    ensure!(place.is_in(&whole_place), "the window has moved");
    let inside = Place {
        x: place.x - whole_place.x,
        y: place.y - whole_place.y,
        ..place
    };
    let (mut picture, clear) = x11::read(&connection, kept, inside)?;
    if clear {
        pixels::whole(&mut picture);
    }
    // What the shape leaves out isn't the window.
    if connection
        .shape_query_extents(frame)?
        .reply()?
        .bounding_shaped
    {
        let parts = connection
            .shape_get_rectangles(frame, SK::BOUNDING)?
            .reply()?
            .rectangles;
        let mut shown = vec![false; picture.width() as usize * picture.height() as usize];
        for part in parts {
            let (x, y) = (i32::from(part.x) - inside.x, i32::from(part.y) - inside.y);
            let across = clip(x, part.width, picture.width());
            for row in clip(y, part.height, picture.height()) {
                let row = row * picture.width() as usize;
                shown[row + across.start..row + across.end].fill(true);
            }
        }
        for (pixel, _) in picture.pixels_mut().zip(shown).filter(|(_, shown)| !shown) {
            pixel.0 = [0; 4];
        }
    }
    let round = (ROUND * x11::scale(&connection)) as u32;
    if !only_round(&picture, round, 0) {
        return Ok(None);
    }
    if pointer {
        x11::add_pointer(&connection, &mut picture, place)?;
    }
    Ok(Some(picture))
}

/// The outermost frame of the window with this id. `None`: no compositor keeps pictures of the windows.
pub fn kept(id: &str) -> Result<Option<(RustConnection, Window)>> {
    let (connection, _) = x11::connect()?;
    if !x11::is_composited(&connection)? {
        return Ok(None);
    }
    let number = id.strip_prefix("0x").context("no window has this id")?;
    let frame = Desktop::new()?.outermost(Window::from_str_radix(number, 16)?)?;
    connection.composite_query_version(0, 4)?.reply()?;
    Ok(Some((connection, frame)))
}

/// The picture that is kept of this frame, and its place on the desktop.
pub fn name(connection: &RustConnection, frame: Window) -> Result<(Pixmap, Place)> {
    let kept = connection.generate_id()?;
    // (It goes with the connection.)
    connection
        .composite_name_window_pixmap(frame, kept)?
        .check()?;
    // Its size, which the window can have changed since.
    let size = connection.get_geometry(kept)?.reply()?;
    let at = connection.get_geometry(frame)?.reply()?;
    let place = Place {
        x: at.x.into(),
        y: at.y.into(),
        width: size.width.into(),
        height: size.height.into(),
    };
    Ok((kept, place))
}

/// The part of a length from `at` on that lies within `all`.
fn clip(at: i32, length: u16, all: u32) -> std::ops::Range<usize> {
    let end = (at + i32::from(length)).clamp(0, all as i32);
    at.clamp(0, end) as usize..end as usize
}

/// How far from a corner the film of a window at this place, in the desktop's units, can be see-through,
/// and how many rows of dots along its edges.
fn limits(width: u32, place: Place) -> (u32, u32) {
    // (The film can be finer than the units.)
    let scale = f64::from(width) / f64::from(place.width.max(1));
    // GNOME makes the edges soft when it draws the window finer than its program did.
    let soft = if scale > 1. { 2 } else { 0 };
    ((ROUND * scale.max(1.)) as u32, soft)
}

/// Whether at most the corners are see-through, and this many `soft` rows of dots along the edges.
fn only_round(picture: &RgbaImage, round: u32, soft: u32) -> bool {
    let (width, height) = picture.dimensions();
    let edge = |at: u32, all: u32| at < soft || at + soft >= all;
    let near = |at: u32, all: u32| at < round || at + round >= all;
    picture.enumerate_pixels().all(|(x, y, pixel)| {
        let corner = near(x, width) && near(y, height);
        pixel[3] == 255 || corner || edge(x, width) || edge(y, height)
    })
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn only_corners_may_be_see_through() {
        let mut picture = RgbaImage::from_pixel(100, 80, Rgba([10, 20, 30, 255]));
        assert!(only_round(&picture, 10, 0));
        picture.put_pixel(99, 0, Rgba([0; 4]));
        assert!(only_round(&picture, 10, 0));
        picture.put_pixel(50, 0, Rgba([10, 20, 30, 200]));
        assert!(!only_round(&picture, 10, 0));
        assert!(only_round(&picture, 10, 1));
        picture.put_pixel(50, 1, Rgba([10, 20, 30, 200]));
        assert!(!only_round(&picture, 10, 1));
    }

    #[test]
    fn a_finer_film_has_larger_corners() {
        let place = Place {
            x: 50,
            y: 40,
            width: 600,
            height: 400,
        };
        assert_eq!(limits(600, place), (24, 0));
        assert_eq!(limits(1200, place), (48, 2));
    }

    #[test]
    fn a_part_ends_at_the_edge() {
        assert_eq!(clip(-5, 20, 10), 0..10);
        assert_eq!(clip(4, 3, 10), 4..7);
        assert_eq!(clip(-9, 3, 10), 0..0);
        assert_eq!(clip(12, 3, 10), 10..10);
    }
}
