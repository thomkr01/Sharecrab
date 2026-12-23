//! Where the viewer's window is, for a viewer in another program that takes its place. The desktop
//! places windows here, so the new one comes up where the desktop puts it.

use crate::viewer::Place;

pub fn say_it_closes(_: isize, _: bool) {}

pub fn place_now(_: isize) -> Place {
    Place::default()
}

/// Whether the window whose place it takes filled the screen.
pub fn take_place(new: isize, _old: isize, _before: Place) -> bool {
    super::window::raise_window(new);
    false
}
