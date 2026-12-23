//! Every colour, size and word of the picker, each named once. Sizes are in
//! units: on a screen with a scale of 2, one unit is two pixels.

/// How dark the screen is outside the chosen area: one fifth of the light goes.
pub const DIM: f32 = 0.2;
/// The same while the screen goes on: movement has to stand back too.
pub const DIM_LIVE: f32 = 0.43;
pub const LABEL_BACK: u32 = 0x202020;
pub const LABEL_TEXT: u32 = 0xffffff;
pub const CROSS: u32 = 0xffffff;
pub const LENS_GRID: u32 = 0x404040;
pub const LENS_FRAME: u32 = 0xffffff;
/// Around the chosen area, until the app gives the accent of its theme.
pub const ACCENT: u32 = 0xff7a58;

/// The frame of the chosen area has one such line inside its edge and one outside.
pub const FRAME: f32 = 1.;
/// The lines through the pointer: so long is each dot, and so long the gap after it.
pub const CROSS_DOT: f32 = 3.;
pub const CROSS_WIDTH: f32 = 1.;

/// The magnifier shows so many pixels across, an odd number, so that one is in the middle.
pub const LENS_PIXELS: i32 = 15;
pub const LENS_CELL: f32 = 10.;
pub const LENS_LINE: f32 = 1.;
/// From the pointer to the magnifier.
pub const LENS_GAP: f32 = 20.;
/// From the magnifier to the line of text under it.
pub const LENS_TEXT_GAP: f32 = 4.;
/// Kept free under the magnifier for that line.
pub const LENS_TEXT_ROOM: f32 = 40.;

pub const TEXT: f32 = 15.;
pub const TEXT_LINE: f32 = 20.;
pub const LABEL_PAD_X: f32 = 8.;
pub const LABEL_PAD_Y: f32 = 4.;
/// From the top of the size label to the area under it.
pub const SIZE_ABOVE: f32 = 30.;
/// A label stays so far away from the edge of the screen.
pub const EDGE: f32 = 4.;
/// The shortest side of an area whose page can be scrolled, in pixels.
pub const WHEEL_AREA: i32 = 16;
/// From the top of the screen to the help.
pub const HELP_TOP: f32 = 16.;

/// The pointer may move so far during a click.
pub const CLICK_SLACK: f32 = 3.;
/// An arrow key moves so many pixels, and with Shift so many.
pub const STEP: i32 = 1;
pub const STEP_FAR: i32 = 10;

pub const HELP_DRAG: &str = "Drag to select an area";
pub const HELP_WHEEL: &str = "turn the wheel while you drag to scroll the page";
pub const HELP_WINDOW: &str = "click a window to take it";
pub const HELP_KEYS: &str = "arrow keys = one pixel";
pub const HELP_WHOLE: &str = "Enter = whole screen";
pub const HELP_CANCEL: &str = "Esc = cancel";
pub const HELP_COLOUR: &str = "Click or Enter = pick this colour (copied as #RRGGBB)";
pub const HELP_BETWEEN: &str = "  \u{b7}  ";
