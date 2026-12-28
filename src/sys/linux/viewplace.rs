//! Where the viewer's window is, for a viewer in another program that takes its place. Only X11 lets a
//! window choose its place; on Wayland the new one gets the size.

use crate::viewer::Place;
use gpui::{point, px, size, Bounds, Window};

pub fn say_it_closes(_: isize, _: bool) {}

/// Where the window is, in its own units. Of a maximised one, the place it goes back to.
pub fn place_now(window: &Window) -> Place {
    let at = window.window_bounds().get_bounds();
    [at.left(), at.top(), at.right(), at.bottom()].map(|edge| f32::from(edge).round() as i32)
}

/// Put this new window where the old one of the running Sharecrab is, just as big, and have that one
/// closed. `fills`: the old one fills the screen (`FULL`) or is maximised (`LARGE`), and was at `before` until then.
/// The new one is too then.
pub fn take_place(new: isize, old: isize, before: Place, fills: &str) -> bool {
    let [left, top, right, bottom] = before.map(|edge| px(edge as f32));
    if right > left && bottom > top {
        super::window::put(new, Bounds::new(point(left, top), size(right - left, bottom - top)));
    }
    // (After it has its place, as `put` waits its turn too.)
    match fills {
        crate::viewer::FULL => super::window::fill(new),
        crate::viewer::LARGE => super::window::maximise(new),
        _ => {}
    }
    super::window::raise_window(new);
    crate::native::close_in_running(old);
    false
}
