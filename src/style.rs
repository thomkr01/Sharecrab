//! The named sizes and colours of the windows. Use a name from here before a new number.

use crate::icons::geo::Color32;
use std::time::Duration;

// ------------------------------------------------------------- text

pub use crate::icons::{BODY, LINE_SIZE, NOTE_SIZE, SMALL};
/// A card's title.
pub const CARD_TITLE: f32 = 14.5;
pub const HEADING_SIZE: f32 = 16.0;
pub const LARGE_TEXT: f32 = 22.0;

// ------------------------------------------------------------- corners

pub const ROUND_SMALL: f32 = 4.0;
pub const ROUND: f32 = 6.0;
pub const ROUND_LARGE: f32 = 8.0;
/// Small squares and marks: the squares of the calendar charts, the chosen row's mark in a theme's
/// preview, a video's volume bars and the drop hint of the gallery.
pub const ROUND_MARK: f32 = 2.0;
/// Tick boxes, thin bars, chart columns, small badges and colour strips.
pub const ROUND_BAR: f32 = 3.0;
/// Tips at the pointer.
pub const ROUND_TIP: f32 = 5.0;
/// The window in the small pictures of glass.
pub const ROUND_PREVIEW: f32 = 5.0;
/// The colour circle of the colour picker.
pub const ROUND_SWATCH: f32 = 7.0;

// ------------------------------------------------------------- heights of buttons and rows

/// A large button: the empty gallery's, and the one that runs a tool.
pub const BUTTON_H: f32 = 32.0;
/// A button in a page's top row or in a row of choices.
pub const CHOICE_H: f32 = 28.0;
/// A line of a menu.
pub const MENU_LINE: f32 = 26.0;
/// The least height of a row that is clicked: a tick box's, or a list's title.
pub const ROW_H: f32 = 22.0;
/// The rows, buttons and boxes in a theme's preview.
pub const PREVIEW_ROW_H: f32 = 24.0;

// ------------------------------------------------------------- animations and waits

/// Seconds to fade between the still logo and the turning one, at the start and at the end.
pub const SPIN_FADE: f32 = 0.3;
/// Seconds of one turn of the About logo.
pub const TURN: f32 = 3.0;
/// Seconds a switch's knob takes to glide over.
pub const SWITCH_GLIDE: f32 = 0.1;
/// The spinning arc: its time starts over after this many milliseconds (about one turn), and it goes
/// one radian in `SPINNER_RADIAN_MS`.
pub const SPINNER_PERIOD_MS: u128 = 1257;
pub const SPINNER_RADIAN_MS: f32 = 200.0;
/// How long the window's loop runs after an update before the update is told that all is well.
pub const LOOP_PROVEN: Duration = Duration::from_secs(1);

/// A button that shows only its sign: how wide and how high.
pub const SIGN_BUTTON: (f32, f32) = (32.0, 28.0);

// ------------------------------------------------------------- space between and around

pub const SPACE_XXS: f32 = 2.0;
pub const SPACE_XS: f32 = 4.0;
pub const SPACE_S: f32 = 6.0;
pub const SPACE_M: f32 = 8.0;
pub const SPACE_L: f32 = 10.0;
pub const SPACE_XL: f32 = 12.0;
pub const SPACE_XXL: f32 = 16.0;
pub const SPACE_WIDE: f32 = 24.0;

// ------------------------------------------------------------- cards and tiles

/// The size of the icons on cards: one of the sizes Windows' icon font is designed on (as Windows'
/// own settings cards use), so its lines fall on whole pixels.
pub const CARD_ICON: f32 = 20.0;
/// A card's rounding, the room between its parts, and where controls under the title start.
pub const CARD_ROUND: f32 = ROUND;
pub const CARD_GAP: f32 = 16.0;
pub const CARD_INDENT: f32 = 40.0;
/// A gallery tile's rounding.
pub const TILE_ROUND: f32 = ROUND_SMALL;

// ------------------------------------------------------------- colours a theme doesn't give

/// Signs and marks on the dark of the viewer and its time line, in every theme.
pub const LIGHT_INK: Color32 = Color32::from_rgb(0xF1, 0xF5, 0xFA);
/// A ping without an answer in the network monitor.
pub const NO_ANSWER: Color32 = Color32::from_rgb(0xE5, 0x40, 0x40);
/// Behind a message that says something went wrong.
pub const TOAST_ERROR: Color32 = Color32::from_rgb(0x6B, 0x1F, 0x1F);
/// Behind a window's close button that is pointed at, as in Windows itself.
pub const CLOSE_HOVER: Color32 = Color32::from_rgb(0xC4, 0x2B, 0x1C);
/// The strip that says something needs an answer.
pub const STRIP_ERROR: Color32 = Color32::from_rgb(0xB3, 0x26, 0x1E);

#[cfg(test)]
mod tests {
    use crate::sys::parity::every_source;

    /// The files that still have corners typed as numbers, and how many each has. It only goes down.
    const TYPED_CORNERS: [(&str, usize); 0] = [];

    #[test]
    fn corners_are_named() {
        let sources = every_source();
        for (name, _) in TYPED_CORNERS {
            assert!(sources.iter().any(|(file, _)| file == name), "{name} is gone: take it off TYPED_CORNERS");
        }
        for (name, text) in sources {
            let found = text.split("rounded(px(").skip(1).filter(|after| after.starts_with(|c: char| c.is_ascii_digit())).count();
            let allowed = TYPED_CORNERS.iter().find(|(file, _)| *file == name).map_or(0, |(_, count)| *count);
            assert!(found <= allowed, "{name} has {found} corners typed as numbers, {allowed} allowed: use a name from style.rs");
            assert!(found >= allowed, "{name} has {found} corners typed as numbers now: put that in TYPED_CORNERS, and use a name from style.rs for new ones");
        }
    }
}
