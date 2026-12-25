//! The named sizes and colours of the windows. Use a name from here before a new number.

use crate::icons::geo::Color32;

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

/// Behind a message that says something went wrong.
pub const TOAST_ERROR: Color32 = Color32::from_rgb(0x6B, 0x1F, 0x1F);
/// Behind a window's close button that is pointed at, as in Windows itself.
pub const CLOSE_HOVER: Color32 = Color32::from_rgb(0xC4, 0x2B, 0x1C);
/// The strip that says something needs an answer.
pub const STRIP_ERROR: Color32 = Color32::from_rgb(0xB3, 0x26, 0x1E);
