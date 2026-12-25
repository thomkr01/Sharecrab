//! Pictures of the window in front with one colour behind it: white, black and grey. What differs
//! between the first two is see-through, unless the third says that it moved. Only X11 lets a program
//! put a window right behind another, and only a compositor draws windows that are see-through.

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use image::RgbaImage;
use x11rb::{
    COPY_DEPTH_FROM_PARENT,
    connection::Connection as _,
    protocol::xproto::{
        ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux,
        StackMode, WindowClass,
    },
};

use super::{Session, session, windows::Desktop, x11};
use crate::{Can, Place};

/// How far a shadow may go at least. Some programs say how far theirs goes.
const SHADOW: i32 = 32;
/// Until the compositor has drawn the colour.
const DRAWN: Duration = Duration::from_millis(120);
/// Some compositors let a new window fade in.
const LONGEST_FADE: Duration = Duration::from_millis(500);

/// A compositor can come and go while the desktop runs.
pub fn can() -> Can {
    let composited = || {
        let (connection, _) = x11::connect()?;
        x11::is_composited(&connection)
    };
    if session() == Some(Session::X11) && composited().unwrap_or(false) {
        Can::Yes
    } else {
        Can::No
    }
}

/// The front window with its shadow, over white, over black and over this grey. `None` if there is none.
pub fn front(grey: u8) -> Result<Option<[RgbaImage; 3]>> {
    let (connection, root) = x11::connect()?;
    let desk = Desktop::new()?;
    let Some((window, place, shadow)) = desk.front()? else {
        return Ok(None);
    };
    let whole = Place {
        x: 0,
        y: 0,
        width: root.width_in_pixels.into(),
        height: root.height_in_pixels.into(),
    };
    let shadow = shadow.map(|side| side.max(SHADOW));
    let area = around(place, shadow, whole).context("the window is on no screen")?;
    let back = connection.generate_id()?;
    let white = CreateWindowAux::new()
        .override_redirect(1)
        .background_pixel(root.white_pixel);
    connection
        .create_window(
            COPY_DEPTH_FROM_PARENT,
            back,
            root.root,
            area.x.try_into()?,
            area.y.try_into()?,
            area.width.try_into()?,
            area.height.try_into()?,
            0,
            WindowClass::INPUT_OUTPUT,
            root.root_visual,
            &white,
        )?
        .check()?;
    // It is gone with the connection, also after an error.
    let behind = ConfigureWindowAux::new()
        .sibling(desk.outermost(window)?)
        .stack_mode(StackMode::BELOW);
    connection.configure_window(back, &behind)?.check()?;
    connection.map_window(back)?.check()?;
    // The corner is outside the window and its shadow, unless there is no room for them.
    let corner = (area.x < place.x && area.y < place.y).then_some(Place {
        width: 1,
        height: 1,
        ..area
    });
    let over = |pixel, shade| {
        let colour = ChangeWindowAttributesAux::new().background_pixel(pixel);
        connection.change_window_attributes(back, &colour)?;
        connection.clear_area(false, back, 0, 0, 0, 0)?.check()?;
        wait_for(shade, corner);
        x11::part(area)
    };
    let white = over(root.white_pixel, 255)?;
    let black = over(root.black_pixel, 0)?;
    let level = u16::from(grey) * 257;
    let mixed = connection.alloc_color(root.default_colormap, level, level, level)?;
    Ok(Some([white, black, over(mixed.reply()?.pixel, grey)?]))
}

/// Until the ground has this colour in the corner.
fn wait_for(shade: u8, corner: Option<Place>) {
    std::thread::sleep(DRAWN);
    let end = Instant::now() + LONGEST_FADE;
    let is_there =
        |corner| x11::part(corner).is_ok_and(|part| part.get_pixel(0, 0).0[..3] == [shade; 3]);
    while Instant::now() < end && corner.is_some_and(|corner| !is_there(corner)) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The place with the shadow at its left, right, top and bottom, as far as it is on the desktop.
fn around(place: Place, [left, right, top, bottom]: [i32; 4], whole: Place) -> Option<Place> {
    let from = |at: i32, before: i32| (at - before).max(0);
    let to =
        |at: i32, length: u32, after: i32, end: u32| (at + length as i32 + after).min(end as i32);
    let (x, y) = (from(place.x, left), from(place.y, top));
    let width = to(place.x, place.width, right, whole.width) - x;
    let height = to(place.y, place.height, bottom, whole.height) - y;
    (width > 0 && height > 0).then_some(Place {
        x,
        y,
        width: width as u32,
        height: height as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shadow_ends_at_the_edge_of_the_desktop() {
        let place = |x, y, width, height| Place {
            x,
            y,
            width,
            height,
        };
        let whole = place(0, 0, 1000, 500);
        let shadow = [32, 32, 40, 50];
        let at = |window| around(window, shadow, whole);
        assert_eq!(at(place(100, 100, 50, 60)), Some(place(68, 60, 114, 150)));
        assert_eq!(at(place(10, 10, 980, 480)), Some(whole));
        assert_eq!(at(place(2000, 10, 50, 60)), None);
    }
}
