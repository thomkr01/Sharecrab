//! The row of the open page is a small lens. The rows say where they lie while the window is drawn, and
//! then the glass gets its panes there. On Windows it is drawn on a layer of its own, a moment after the
//! window, so a row that moves (while its list scrolls) has a plain fill until it rests.

use super::{Look, Pane};
use crate::icons::{geo::Color32, pal, SCROLL_BAR_ROOM};
use crate::style::ROUND_SMALL;
use gpui::{fill, point, prelude::*, px, size, Bounds, Pixels, ScrollHandle, Window};
use std::cell::RefCell;

#[derive(Default)]
struct Rows {
    shown: bool,
    /// Where the open rows lie, and whether each is a lens now.
    now: Vec<(Bounds<Pixels>, bool)>,
    before: Vec<(Bounds<Pixels>, bool)>,
}

thread_local! {
    static ROWS: RefCell<Rows> = RefCell::default();
}

/// The window is drawn from here on. `shown`: its glass can have lenses.
pub fn begin(shown: bool) {
    ROWS.with_borrow_mut(|r| (r.shown, r.before) = (shown, std::mem::take(&mut r.now)));
}

/// What lies under the text of an open row: the lens's place, or a plain fill with a mark.
/// `list`: the row goes on under this list's scroll bar, where the lens must end before it.
pub fn under_row(list: Option<ScrollHandle>) -> impl IntoElement {
    let (plain, mark): (Color32, Color32) = (pal().hover, pal().accent);
    let paint = move |mut b: Bounds<Pixels>, _: (), window: &mut Window, _: &mut gpui::App| {
        if ROWS.with_borrow(|r| r.shown) && list.as_ref().is_some_and(|l| l.max_offset().y >= px(1.0)) {
            b.size.width -= px(SCROLL_BAR_ROOM);
        }
        // The glass knows nothing of the list's edges. (Rounding can put the row a little over them.)
        let list = window.content_mask().bounds;
        let whole = b.top() > list.top() - px(1.0) && b.bottom() < list.bottom() + px(1.0);
        let rests = ROWS.with_borrow_mut(|r| {
            if !r.shown {
                return None;
            }
            let rests = r.before.iter().any(|(at, _)| *at == b);
            r.now.push((b, rests && whole));
            Some(rests)
        });
        if rests == Some(false) {
            window.on_next_frame(|window, _| window.refresh());
        }
        if !(rests == Some(true) && whole) {
            window.paint_quad(fill(b, plain).corner_radii(px(ROUND_SMALL)));
            let at = Bounds { origin: b.origin + point(px(0.0), px(7.0)), size: size(px(3.0), px(16.0)) };
            let at = window.pixel_snap_bounds(at);
            window.paint_quad(fill(at, mark).corner_radii(at.size.width / 2.0));
        }
    };
    gpui::canvas(|_, _, _| {}, paint).absolute().inset_0()
}

/// The window is drawn: its look with a lens under each open row.
pub fn laid(mut look: Look, lens: Pane, scale: f32) -> Look {
    let at = |b: &Bounds<Pixels>| [b.left(), b.top(), b.right(), b.bottom()].map(|v| (f32::from(v) * scale).round());
    ROWS.with_borrow(|r| look.panes.extend(r.now.iter().filter(|(_, lens)| *lens).map(|(b, _)| Pane { area: at(b), ..lens })));
    look
}
