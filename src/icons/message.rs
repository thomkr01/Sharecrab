//! The box of a message that goes by itself, in the main window and in the viewer.

use super::*;
use crate::style::{ROUND, SPACE_M, SPACE_XL, TOAST_ERROR};

/// The box of a message that goes by itself, in a corner. `back`: its ground, when nothing failed.
pub fn message(failed: bool, back: Color32) -> Div {
    let (back, ink) = if failed { (TOAST_ERROR, Color32::WHITE) } else { (back, pal().text) };
    div().px(px(SPACE_XL)).py(px(SPACE_M)).rounded(px(ROUND)).border_1().border_color(pal().sep).bg(back).text_color(ink)
}

/// How long it's there. (`longer`: something failed, or can be taken back.)
pub fn message_stays(longer: bool) -> std::time::Duration {
    std::time::Duration::from_secs(if longer { 8 } else { 4 })
}
