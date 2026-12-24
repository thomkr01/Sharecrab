//! Linux. What it asks of the desktop is in a crate of its own (crates/system), and the area picker in
//! another (crates/picker); here they become what the rest of Sharecrab expects of a system.

pub mod audio;
pub mod autostart;
pub mod bgremove;
pub mod capture;
pub mod card;
pub mod clipboard;
pub mod coder;
pub mod dragout;
pub mod files;
pub mod film;
pub mod fonts;
pub mod glass;
pub mod highlight;
pub mod inspect;
pub mod install;
pub mod leaving;
pub mod menu;
pub mod mf;
pub mod native;
pub mod once;
pub mod opener;
pub mod over;
pub mod pc;
pub mod photos;
pub mod ping;
pub mod reader;
pub mod recbar;
pub mod replay;
pub mod recording;
pub mod remux;
pub mod rulerbar;
pub mod screentest;
pub mod scrollui;
pub mod secrets;
pub mod shutter;
pub mod toast;
pub mod toolbar;
pub mod transcode;
pub mod turns;
pub mod viewplace;
pub mod webcam;
pub mod webm;
pub mod window;
pub mod words;

use super::KeyCommands;
use crate::settings::Action;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Whether an action works here: one that can't isn't offered anywhere.
pub fn offers(action: Action) -> bool {
    use sharecrab_linux::{around, Can, Change};
    match action {
        Action::RecordVideo | Action::RecordGif | Action::StopRecording | Action::PauseRecording | Action::AbortRecording | Action::RecordCustomRegion | Action::RecordGifCustomRegion | Action::SaveReplay => film::can(),
        Action::RecordActiveWindow | Action::RecordGifActiveWindow => film::can() && (around::can() == Can::Yes || chooses_window()),
        Action::ScrollingCapture => scrollui::can(),
        Action::ActiveWindow => around::can() == Can::Yes || chooses_window(),
        Action::ActiveMonitor => around::can_point() == Can::Yes,
        Action::RegionLive => live(),
        Action::MouseHighlighter => highlight::can(),
        Action::PinRegion | Action::PinClipboard | Action::ClosePins | Action::ActionsToolbar | Action::RulerBar | Action::TrayMenu => over::can(),
        Action::TopMost => native::can_change(Change::OnTop),
        Action::Borderless | Action::BorderlessPicker => native::can_change(Change::Borderless),
        _ => true,
    }
}

/// Whether the desktop doesn't tell which window is active, but lets the person choose one in a list of
/// its own. The actions for the active window open that list then.
pub fn chooses_window() -> bool {
    sharecrab_linux::around::can() != sharecrab_linux::Can::Yes && sharecrab_linux::film::can_choose()
}

/// Whether Sharecrab is told about the windows, where the person decides that (GNOME), and what to say
/// about it. None: there is nothing to decide.
pub fn sees_windows() -> Option<(bool, &'static str)> {
    use sharecrab_linux::gnome::{can, state, State};
    // (The extension answers one program, and that has to stay where it is.)
    if !can() || !install::is_installed_copy() && !install::is_packed() {
        return None;
    }
    Some(match state() {
        State::Off => (false, words::SEES_WINDOWS_HOW),
        State::On => (true, words::SEES_WINDOWS_HOW),
        State::AfterSignIn => (true, words::SEES_AFTER_SIGN_IN),
        State::NoneAllowed => (true, words::SEES_NONE),
        State::DoesNotFit => (true, words::SEES_NOT_HERE),
    })
}

/// Switches that on or off.
pub fn see_windows(on: bool) -> Result<(), String> {
    sharecrab_linux::gnome::set(on).map_err(|e| format!("GNOME's extension couldn't be switched {}: {e:#}.", if on { "on" } else { "off" }))
}

/// Finishes what `see_windows` began before the person signed in again, and brings it to this version.
pub fn settle_windows() {
    if install::is_installed_copy() || install::is_packed() {
        if let Err(e) = sharecrab_linux::gnome::settle() {
            crate::applog::line(&format!("Error: GNOME's extension isn't ready: {e:#}"));
        }
    }
}

/// Whether X11 has a compositor, which mixes see-through windows with what is behind them. It can start
/// later than Sharecrab, and asking takes too long for each frame.
fn composited() -> bool {
    static ASKED: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    match *asked {
        Some((at, is)) if at.elapsed() < Duration::from_secs(5) => is,
        _ => {
            let is = sharecrab_linux::backdrop::can() == sharecrab_linux::Can::Yes;
            *asked = Some((Instant::now(), is));
            is
        }
    }
}

/// Whether a see-through layer can lie over the screens while they go on.
fn live() -> bool {
    // (The X server above a Wayland desktop always mixes them.)
    over::can() && (!over::knows_pointer() || composited())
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
        WHEN_INSTALLED => Some((words::HOTKEYS_WHEN_INSTALLED, native::commands())),
        _ => Some((words::NO_HOTKEYS, native::commands())),
    }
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
    // The text reader knows all its letters at once: there is no language to choose.
    "Language",
    // Not made yet for recordings.
    "HDR screens",
    // There is one kind of video here: no H.265 to choose.
    #[cfg(not(feature = "hevc"))]
    "Video",
    // Sharecrab makes AV1 itself.
    "ffmpeg",
    // The model that removes a background runs on the processor.
    "Use the graphics card",
];

/// Whether a setting, a step or a tool with this name works here.
pub fn shows(name: &str) -> bool {
    match name {
        words::STARTS => autostart::can(),
        // A distribution brings the updates of the copy that it packed.
        "Take test versions too" | "Updates" | "When an update is found" => !install::is_packed(),
        // (A desktop that is filmed gives its pointer too.)
        "Show the mouse pointer" => film::can(),
        "Highlight the mouse pointer" => sharecrab_linux::film::can_point() == sharecrab_linux::Can::Yes,
        "Network monitor" => ping::can(),
        "Print" => opener::can_print(),
        "Capture windows see-through, with their shadow" => composited(),
        "Window" | "Window inspector" | "Never take me out of fullscreen games" => sharecrab_linux::around::can() == sharecrab_linux::Can::Yes,
        "Pin to screen" => offers(Action::PinRegion),
        "Scrolling capture" => scrollui::scrolls(),
        "Actions toolbar" | "Buttons on the toolbar" => offers(Action::ActionsToolbar),
        "Recording bar" => over::can(),
        "Glass effect" => glass::missing().is_none(),
        "Borderless windows" => offers(Action::BorderlessPicker),
        "Show the quick task menu (choose each time)" => over::can(),
        _ => !LEFT_OUT.contains(&name),
    }
}

/// Before anything else in the program.
pub fn start() {
    // Pictures of a screen are large and come from many threads. With this they are the system's again
    // as soon as they are let go; without it, the C library keeps more of them after each capture.
    // SAFETY: only a number is set, and no other thread runs yet.
    unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20) };
    // (Started for each copy, to hand it out: nothing else of Sharecrab runs in it.)
    if std::env::args_os().nth(1).is_some_and(|a| a == sharecrab_linux::clipboard::KEEP) {
        sharecrab_linux::clipboard::keep();
        std::process::exit(0);
    }
}
