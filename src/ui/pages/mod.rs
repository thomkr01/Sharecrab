//! The parts of Settings.

use super::*;
use crate::settings::{Hotkey, ImageFormat};

mod glass;

pub(super) use glass::GlassSamples;
pub(super) use destinations::Tested;

mod themes;
mod general;
mod task_settings;
mod recording;
mod hotkeys;
mod destinations;
mod about;
#[cfg(windows)]
mod compare_page;

pub(in crate::ui) use themes::*;
use recording::*;
use hotkeys::*;

/// One of several to choose from, side by side.
fn pick(cx: &Context<App>, label: impl Into<SharedString>, on: bool, set: impl Fn(&mut Settings) + 'static) -> Btn {
    let set = App::put(cx, move |s, ()| set(s));
    btn(label).choice(on).click(move |w, cx| set((), w, cx))
}

/// A card with an On/Off switch that changes a setting.
fn toggle(cx: &Context<App>, id: &'static str, i: &str, title: &str, sub: &str, on: bool, set: impl Fn(&mut Settings, bool) + 'static) -> Div {
    card_switch(id, i, title, sub, on, App::put(cx, set))
}

/// A slider on a card's right: its number is on its left.
fn side(n: Num) -> Div {
    row().child(n.clone().boxed()).child(n.bare(114.0))
}

/// A heading over a group of cards.
fn heading(title: &str) -> Div {
    if !crate::sys::shows(title) {
        return div();
    }
    setsearch::heading(title);
    strong(title.to_string()).text_size(px(HEADING_SIZE)).mt(px(SPACE_XL)).mb(px(SPACE_S))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_hotkeys_point_at_the_first() {
        let hk = |key, ctrl| Hotkey { action: Action::Region, ctrl, alt: false, shift: false, win: false, key };
        // Rows without keys never clash.
        assert_eq!(repeats(&[hk(0x2C, true), hk(0, true), hk(0x2C, false), hk(0x2C, true), hk(0, true), hk(0x2C, true)]), [None, None, None, Some(0), None, Some(0)]);
    }
}
