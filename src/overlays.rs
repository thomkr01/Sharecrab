//! What the small windows over all others have in common on every system: the actions toolbar, the
//! ruler bar and the recording bar. Each system draws them itself.

use crate::settings::Action;

// ------------------------------------------------------------- area picker

/// The parts of its help, each system draws them in its own way. `scrolls`: turning the wheel takes a scrolling
/// capture. `windows`: a click takes one.
pub fn picker_hint(scrolls: bool, windows: bool) -> Vec<&'static str> {
    let drag = if scrolls { "Drag over an area (and turn the wheel to scroll it)" } else { "Drag over an area" };
    let click = windows.then_some("Click a window");
    [Some(drag), click, Some("Arrow keys = move"), Some("F = this screen"), Some("Enter = everything"), Some("Esc = cancel")].into_iter().flatten().collect()
}

/// The same when one pixel's colour is picked.
pub const COLOUR_HINT: [&str; 3] = ["Click or Enter = pick this colour (copied as #RRGGBB)", "Arrow keys = move", "Esc = cancel"];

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

/// Its menu, each line with the keys that do the same after a tab.
pub const RULER_MENU: [&str; 5] = ["Turn\tR", "Longer\tWheel up", "Shorter\tWheel down", "Copy the distance\tCtrl+C", "Close\tEsc"];

// ------------------------------------------------------------- recording bar

/// The time, pause, stop and throw away.
pub mod recording {
    /// What the bar shows.
    #[derive(Clone, Copy, Debug, PartialEq, Default)]
    pub struct State {
        /// Seconds recorded, or until it starts.
        pub secs: u64,
        pub paused: bool,
        pub counting_down: bool,
        /// Recording stops by itself after this many seconds (0 = not).
        pub limit: u64,
        /// A microphone is open.
        pub mic: bool,
    }

    /// Sizes at 100 %.
    pub const H: i32 = 36;
    /// The dot, and the time from `TEXT_X`.
    pub const TEXT_W: i32 = 118;
    pub const TEXT_X: i32 = 28;
    pub const TEXT_SIZE: i32 = 13;
    /// The microphone, right after the time.
    pub const MIC_W: i32 = 18;
    pub const BUTTON: i32 = 36;

    pub const BACK: [u8; 3] = [0x26, 0x26, 0x28];
    pub const TEXT: [u8; 3] = [0xEE, 0xEE, 0xEE];
    /// A button that does nothing now.
    pub const OFF: [u8; 3] = [0x60, 0x60, 0x60];
    pub const RED: [u8; 3] = [0xE5, 0x40, 0x40];
    pub const AMBER: [u8; 3] = [0xF0, 0xB0, 0x30];

    /// The bin asks again. After this many seconds it has forgotten that.
    pub const SURE_FOR: u64 = 4;

    pub fn text(s: &State, sure: bool) -> String {
        let t = |n: u64| if n >= 3600 { format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60) } else { format!("{:02}:{:02}", n / 60, n % 60) };
        if sure {
            "Throw away?".into()
        } else if s.counting_down {
            format!("Starts in {}", s.secs.max(1))
        } else if s.limit > 0 {
            format!("{} / {}", t(s.secs), t(s.limit))
        } else {
            t(s.secs)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn bar_texts() {
            let s = State { secs: 75, ..Default::default() };
            assert_eq!(text(&s, false), "01:15");
            assert_eq!(text(&State { secs: 3725, ..s }, false), "1:02:05");
            assert_eq!(text(&State { limit: 90, ..s }, false), "01:15 / 01:30");
            assert_eq!(text(&State { secs: 3, counting_down: true, ..s }, false), "Starts in 3");
            assert_eq!(text(&s, true), "Throw away?");
        }
    }
}
