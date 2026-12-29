//! The picture of one window by itself: without what lies over it, and without what shows behind its
//! round corners. On X11 a compositor keeps such a picture of each window. Sway and GNOME film them.

use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use x11rb::connection::Connection;
use x11rb::protocol::{
    composite::ConnectionExt as _,
    shape::{ConnectionExt as _, SK},
    xproto::{ConnectionExt as _, MapState, Pixmap, Window, WindowClass},
};
use x11rb::rust_connection::RustConnection;

use super::{Session, film, gnome, pixels, session, windows::{self, Desktop}, x11};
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

/// The part of the window that lies at `place`, on Wayland all of it, with the pointer if `pointer`. `None`: the
/// desktop has no picture of it alone, the window is see-through and belongs to what is behind it, or the screen
/// shows more of it: a title bar that isn't in the kept picture. One that the screen doesn't show whole is left out.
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
    let place = match windows::kept_part(&seen.id)? {
        Some(part) if !place.is_in(&part) => {
            if is_in_view(&connection, frame, place)? {
                return Ok(None);
            }
            place.common(part).context("the window has moved")?
        }
        _ => place,
    };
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

/// Whether the screen shows all that this window has at `place`: nothing lies over it.
fn is_in_view(connection: &RustConnection, frame: Window, place: Place) -> Result<bool> {
    let root = connection.query_tree(frame)?.reply()?.root;
    let place_of = |window: Window| -> Result<Place> {
        let at = connection.get_geometry(window)?.reply()?;
        Ok(Place {
            x: at.x.into(),
            y: at.y.into(),
            width: at.width.into(),
            height: at.height.into(),
        })
    };
    // (One can close at any moment, and then it covers nothing.)
    let covers = |window: &Window| -> Result<bool> {
        let how = connection.get_window_attributes(*window)?.reply()?;
        let shown = how.map_state == MapState::VIEWABLE && how.class == WindowClass::INPUT_OUTPUT;
        Ok(shown && place_of(*window)?.common(place).is_some())
    };
    // From the back to the front.
    let layers = connection.query_tree(root)?.reply()?.children;
    let mut over = layers.iter().rev().take_while(|window| **window != frame);
    Ok(place.is_in(&place_of(root)?) && !over.any(|window| covers(window).unwrap_or(false)))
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
    use x11rb::{
        protocol::{
            composite::Redirect,
            xproto::{AtomEnum, ConfigureWindowAux, CreateWindowAux, PropMode},
        },
        wrapper::ConnectionExt as _,
    };

    use super::*;

    /// Run it on a server of its own: `xvfb-run cargo test -p sharecrab-linux -- --ignored title_bar`.
    #[test]
    #[ignore = "needs an X11 server of its own"]
    fn a_title_bar_that_is_only_on_the_screen_is_taken_from_there() -> Result<()> {
        let (server, root) = x11::connect()?;
        let root = root.root;
        let atom = |name: &str| -> Result<u32> {
            Ok(server.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
        let whole = Place { x: 40, y: 30, width: 200, height: 150 };
        let inside = Place { y: 50, height: 130, ..whole };
        let (frame, window) = (server.generate_id()?, server.generate_id()?);
        server.composite_query_version(0, 4)?.reply()?;
        server.composite_redirect_subwindows(root, Redirect::AUTOMATIC)?;
        for (id, parent, x, y, height) in [(frame, root, 40, 30, 150), (window, frame, 0, 20, 130)] {
            let how = CreateWindowAux::new().background_pixel(0);
            let class = WindowClass::INPUT_OUTPUT;
            server.create_window(0, id, parent, x, y, 200, height, 0, class, 0, &how)?;
            server.map_window(id)?;
        }
        server.set_selection_owner(window, atom("_NET_WM_CM_S0")?, x11rb::CURRENT_TIME)?;
        let told = atom("_NET_SUPPORTING_WM_CHECK")?;
        server.change_property32(PropMode::REPLACE, root, told, AtomEnum::WINDOW, &[window])?;
        let seen = Seen {
            id: format!("{window:#x}"),
            program: String::new(),
            title: String::new(),
            kind: String::new(),
            process: None,
            place: whole,
            inside: None,
            front: true,
            states: Vec::new(),
            owner: None,
            parts: None,
        };
        for (manager, title_bar_is_kept) in [("Openbox", true), ("KWin", false)] {
            let text = (atom("_NET_WM_NAME")?, atom("UTF8_STRING")?);
            server.change_property8(PropMode::REPLACE, window, text.0, text.1, manager.as_bytes())?;
            server.sync()?;
            assert_eq!(picture(&seen, whole, false)?.is_some(), title_bar_is_kept, "{manager}");
            assert!(picture(&seen, inside, false)?.is_some(), "{manager}");
        }
        // Another window lies over the title bar, then this one reaches out of the screen.
        let over = server.generate_id()?;
        let how = CreateWindowAux::new().background_pixel(0);
        server.create_window(0, over, root, 60, 20, 30, 20, 0, WindowClass::INPUT_OUTPUT, 0, &how)?;
        server.map_window(over)?;
        server.sync()?;
        let size = |place: Place| -> Result<_> { Ok(picture(&seen, place, false)?.map(|picture| picture.dimensions())) };
        assert_eq!(size(whole)?, Some((200, 130)));
        server.unmap_window(over)?;
        server.sync()?;
        assert_eq!(size(whole)?, None);
        server.configure_window(frame, &ConfigureWindowAux::new().x(-50))?;
        server.sync()?;
        assert_eq!(size(Place { x: -50, ..whole })?, Some((200, 130)));
        Ok(())
    }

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
