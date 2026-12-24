//! The glass where the desktop blurs what is behind a window: the window lets that through, and
//! Sharecrab lays only the tone over it.

use crate::glass::Look;
use gpui::{div, prelude::*, px, AnyElement, Rgba};

/// The pane, to lie under all else in the window.
pub fn panes(look: &Look, round: f32) -> Option<AnyElement> {
    let pane = look.panes.first()?;
    let [r, g, b, a] = pane.flat();
    let rim = gpui::white().opacity((pane.rim * 0.12).min(1.0));
    Some(div().absolute().inset_0().rounded(px(round)).border_1().border_color(rim).bg(Rgba { r, g, b, a }).into_any_element())
}

/// A picture as the desktop would blur it.
pub fn blurred(behind: &image::RgbaImage, look: &Look, (w, h): (u32, u32)) -> image::RgbaImage {
    let small = image::imageops::thumbnail(behind, w, h);
    image::imageops::fast_blur(&small, look.blur.exp2())
}
