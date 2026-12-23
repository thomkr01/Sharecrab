//! Linux. What it asks of the desktop is in a crate of its own (crates/system), and the area picker in
//! another (crates/picker); here they become what the rest of Sharecrab expects of a system.

pub mod audio;
pub mod autostart;
pub mod bgremove;
pub mod capture;
pub mod card;
pub mod dragout;
pub mod files;
pub mod fonts;
pub mod glass;
pub mod install;
pub mod mf;
pub mod native;
pub mod once;
pub mod opener;
pub mod pc;
pub mod rec_native;
pub mod secrets;
pub mod toast;
pub mod viewplace;
pub mod webcam;
pub mod window;
pub mod words;

use crate::settings::Action;
use std::sync::atomic::{AtomicU8, Ordering};

/// Whether an action works here: one that can't isn't offered anywhere.
pub fn offers(action: Action) -> bool {
    use sharecrab_linux::{front, windows, Can};
    match action {
        // Not made yet for Linux.
        Action::RecordVideo
        | Action::RecordGif
        | Action::StopRecording
        | Action::PauseRecording
        | Action::AbortRecording
        | Action::RecordCustomRegion
        | Action::RecordGifCustomRegion
        | Action::RecordActiveWindow
        | Action::RecordGifActiveWindow
        | Action::SaveReplay
        | Action::VideoConverter
        | Action::ScrollingCapture
        | Action::RegionLive
        | Action::MonitorTest
        | Action::MouseHighlighter
        | Action::ActionsToolbar
        | Action::RulerBar
        | Action::TopMost
        | Action::Borderless
        | Action::BorderlessPicker
        | Action::TrayMenu => false,
        // Only X11 tells where the windows and the pointer are, and lets a window stay in front.
        Action::ActiveWindow => front::can() != Can::No && windows::can() == Can::Yes,
        Action::ActiveMonitor | Action::PinRegion | Action::PinClipboard | Action::ClosePins => windows::can() == Can::Yes,
        _ => true,
    }
}

/// Where the desktop gives programs no hotkeys (Sway and others): the commands the person binds keys
/// to instead, each with what it does. None where Sharecrab has its hotkeys.
pub fn key_commands() -> Option<&'static [(&'static str, &'static str)]> {
    let hotkeys = match HOTKEYS.load(Ordering::SeqCst) {
        UNKNOWN => look_for_hotkeys(),
        known => known == SOME,
    };
    (!hotkeys).then_some(words::KEY_COMMANDS)
}

/// What the desktop said last: asking it takes too long for each frame.
static HOTKEYS: AtomicU8 = AtomicU8::new(UNKNOWN);
const UNKNOWN: u8 = 0;
const SOME: u8 = 1;
const NONE: u8 = 2;

/// Asks the desktop if it has hotkeys for programs. Right after sign-in that part of it can come later
/// than Sharecrab, so this is asked again each time the hotkeys are.
pub fn look_for_hotkeys() -> bool {
    let some = sharecrab_linux::keys::can() != sharecrab_linux::Can::No;
    HOTKEYS.store(if some { SOME } else { NONE }, Ordering::SeqCst);
    some
}

/// The settings, steps and tools that don't work here (yet): they are left out everywhere.
const LEFT_OUT: &[&str] = &[
    // Nothing is recorded yet, and there is no engine for videos.
    "Screen recording",
    "Trim a video (no quality lost)",
    "Make a GIF from a video",
    "Pictures from across a video (sheet)",
    "Convert a video",
    // Not made for Linux.
    "Actions toolbar",
    "Buttons on the toolbar",
    "Borderless windows",
    "Capture windows see-through, with their shadow",
    "Clipboard viewer",
    "Glass effect",
    "Network monitor",
    "Play capture sound",
    "Never take me out of fullscreen games",
    "Print",
    "Remove the background",
    "Scrolling capture",
    "Show the quick task menu (choose each time)",
    "Window",
    "Window inspector",
    // The desktop chooses what opens a file.
    "Use the built-in viewer",
    // The desktop gives its pictures without the pointer.
    "Show the mouse pointer",
    // An update is a new package.
    "Take test versions too",
    "Updates",
    "When an update is found",
];

/// Whether a setting, a step or a tool with this name works here.
pub fn shows(name: &str) -> bool {
    match name {
        words::STARTS => autostart::can(),
        "Pin to screen" => offers(Action::PinRegion),
        // Only a Wayland desktop (`dragout`).
        "Drag files out" => dragout::can(),
        _ => !LEFT_OUT.contains(&name),
    }
}

/// Before anything else in the program.
pub fn start() {
    // Pictures of a screen are large and come from many threads. With this they are the system's again
    // as soon as they are let go; without it, the C library keeps more of them after each capture.
    // SAFETY: only a number is set, and no other thread runs yet.
    unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20) };
}
