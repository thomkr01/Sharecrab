//! The parts a page is put together from.

use super::*;

/// A video's length, in the corner of its small picture.
pub(crate) fn length_badge(length: String) -> Div {
    let dark = Color32::from_black_alpha(170);
    div().absolute().right(px(4.0)).bottom(px(4.0)).px(px(5.0)).rounded(px(3.0)).bg(dark).text_color(Color32::WHITE).text_size(px(11.5)).line_height(px(16.0)).child(length)
}

/// A small picture, with its length on it when it's a video's.
pub(super) fn with_length(pic: impl IntoElement, facts: Option<crate::videothumb::Facts>) -> Div {
    div().relative().flex_none().child(pic).children(facts.map(|f| length_badge(f.length())))
}
