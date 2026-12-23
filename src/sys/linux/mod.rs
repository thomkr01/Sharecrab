//! Linux. What it asks of the desktop is in a crate of its own (crates/system), and the area picker in
//! another (crates/picker); here they become what the rest of Sharecrab expects of a system.

pub mod audio;
pub mod autostart;
pub mod bgremove;
pub mod capture;
pub mod card;
pub mod coder;
pub mod dragout;
pub mod files;
pub mod film;
pub mod fonts;
pub mod glass;
pub mod install;
pub mod mf;
pub mod native;
pub mod once;
pub mod opener;
pub mod pc;
pub mod recording;
pub mod scrollui;
pub mod secrets;
pub mod toast;
pub mod viewplace;
pub mod webcam;
pub mod window;
pub mod words;

use super::KeyCommands;
use crate::settings::Action;
use std::sync::atomic::{AtomicU8, Ordering};

/// Whether an action works here: one that can't isn't offered anywhere.
pub fn offers(action: Action) -> bool {
    use sharecrab_linux::{front, windows, Can};
    match action {
        Action::RecordVideo | Action::RecordGif | Action::StopRecording | Action::PauseRecording | Action::AbortRecording | Action::RecordCustomRegion | Action::RecordGifCustomRegion => film::can(),
        Action::RecordActiveWindow | Action::RecordGifActiveWindow => film::can() && windows::can() == Can::Yes,
        // Not made yet for Linux.
        Action::SaveReplay
        | Action::VideoConverter
        | Action::RegionLive
        | Action::MonitorTest
        | Action::MouseHighlighter
        | Action::ActionsToolbar
        | Action::RulerBar
        | Action::TopMost
        | Action::Borderless
        | Action::BorderlessPicker
        | Action::TrayMenu => false,
        Action::ScrollingCapture => scrollui::can(),
        // Only X11 tells where the windows and the pointer are, and lets a window stay in front.
        Action::ActiveWindow => front::can() != Can::No && windows::can() == Can::Yes,
        Action::ActiveMonitor | Action::PinRegion | Action::PinClipboard | Action::ClosePins => windows::can() == Can::Yes,
        _ => true,
    }
}

/// Where Sharecrab gets no hotkeys (Sway and others, or it isn't installed): the commands the person
/// binds keys to instead, each with what it does, after the reason. None where Sharecrab has its hotkeys.
pub fn key_commands() -> Option<KeyCommands> {
    let known = match HOTKEYS.load(Ordering::SeqCst) {
        UNKNOWN => look_for_hotkeys(),
        known => known,
    };
    match known {
        SOME => None,
        WHEN_INSTALLED => Some((words::HOTKEYS_WHEN_INSTALLED, commands())),
        _ => Some((words::NO_HOTKEYS, commands())),
    }
}

fn commands() -> &'static [(&'static str, &'static str)] {
    let all = words::KEY_COMMANDS;
    if offers(Action::ScrollingCapture) { all } else { &all[..all.len() - 1] }
}

/// What the desktop said last: asking it takes too long for each frame.
static HOTKEYS: AtomicU8 = AtomicU8::new(UNKNOWN);
const UNKNOWN: u8 = 0;
const SOME: u8 = 1;
const NONE: u8 = 2;
const WHEN_INSTALLED: u8 = 3;

/// Asks the desktop if it has hotkeys for programs. Right after sign-in that part of it can come later
/// than Sharecrab, so this is asked again each time the hotkeys are.
pub fn look_for_hotkeys() -> u8 {
    use sharecrab_linux::Can;
    let now = match sharecrab_linux::keys::can() {
        Can::Yes => SOME,
        Can::No => NONE,
        Can::WhenInstalled => WHEN_INSTALLED,
    };
    HOTKEYS.store(now, Ordering::SeqCst);
    now
}

/// The settings, steps and tools that don't work here (yet): they are left out everywhere.
const LEFT_OUT: &[&str] = &[
    // Not made yet for recordings.
    "HDR screens",
    "Recording bar",
    "Replay",
    "Webcam",
    "Webcam in recordings",
    // There is one kind of video here, and no engine to change videos.
    "Video",
    "Video converter",
    "ffmpeg",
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
    "Show the quick task menu (choose each time)",
    "Window",
    "Window inspector",
    // The desktop chooses what opens a file.
    "Use the built-in viewer",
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
        "Scrolling capture" => offers(Action::ScrollingCapture),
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
