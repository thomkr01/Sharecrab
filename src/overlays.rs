//! What the small windows over all others have in common on every system: the actions toolbar and the
//! ruler bar. Each system draws them itself.

use crate::settings::Action;

// ------------------------------------------------------------- actions toolbar

/// A button's side, and the width of the grip before the first one.
pub const BUTTON: i32 = 40;
pub const GRIP: i32 = 14;

/// The icon each action shows on the toolbar.
pub fn icon(a: Action) -> &'static str {
    match a {
        Action::Region => "\u{F407}",
        Action::Fullscreen => "\u{E7F4}",
        Action::ActiveWindow => "\u{E737}",
        Action::ActiveMonitor => "\u{E7F8}",
        Action::LastRegion => "\u{E72C}",
        Action::RecordVideo => "\u{E714}",
        Action::RecordGif => "\u{E786}",
        Action::Ocr => "\u{E8D2}",
        Action::ColorPicker => "\u{E790}",
        Action::QrScan => "\u{ED14}",
        Action::UploadClipboard => "\u{E898}",
        Action::OpenMainWindow => "\u{E80F}",
        Action::OpenScreenshotsFolder => "\u{E8B7}",
        Action::ScrollingCapture => "\u{E8CB}",
        Action::Ruler | Action::RulerBar => "\u{ECC6}",
        Action::RegionLive => "\u{F407}",
        Action::ClipboardPreview => "\u{E77F}",
        Action::VideoConverter => "\u{E8AB}",
        Action::SaveReplay => "\u{E81C}",
        Action::PinRegion => "\u{E718}",
        Action::AnalyzeImage => "\u{E9D9}",
        _ => "\u{E700}",
    }
}

// ------------------------------------------------------------- ruler bar

/// The bar's thickness at 100 %.
pub const THICK: f32 = 64.0;
/// How long it can be at least, and is at first, in screen pixels.
pub const SHORTEST: i32 = 100;
pub const LENGTH: i32 = 600;

/// How long the mark at this pixel is, for a bar that is `THICK`: longer every 10, 50 and 100.
pub fn mark(at: i32) -> f32 {
    match at {
        a if a % 100 == 0 => 22.0,
        a if a % 50 == 0 => 16.0,
        a if a % 10 == 0 => 10.0,
        _ => 5.0,
    }
}
