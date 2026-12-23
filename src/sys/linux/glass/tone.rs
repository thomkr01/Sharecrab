//! The glass where the desktop blurs what is behind a window: the window lets that through, and
//! Sharecrab lays only the tone over it.

use crate::glass::{Look, Pane};
use gpui::{div, prelude::*, px, AnyElement, Div, Rgba};

/// The panes, to lie under all else in the window.
pub fn panes(look: &Look, scale: f32, round: f32) -> Option<AnyElement> {
    let [page, menu] = &look.panes[..] else { return None };
    let [left, top, right, bottom] = menu.area.map(|v| px(v / scale));
    let rim = gpui::white().opacity((menu.rim * 0.12).min(1.0));
    let menu = div().absolute().left(left).top(top).bottom(-bottom).w(right - left).rounded(px(menu.corners / scale)).border_1().border_color(rim);
    Some(toned(page).rounded(px(round)).child(menu).into_any_element())
}

fn toned(pane: &Pane) -> Div {
    let [r, g, b, a] = pane.flat();
    div().absolute().inset_0().bg(Rgba { r, g, b, a })
}

/// A picture as the desktop would blur it.
pub fn blurred(behind: &image::RgbaImage, look: &Look, (w, h): (u32, u32)) -> image::RgbaImage {
    let small = image::imageops::thumbnail(behind, w, h);
    image::imageops::fast_blur(&small, look.blur.exp2())
}
