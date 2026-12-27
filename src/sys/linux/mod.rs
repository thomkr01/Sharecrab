//! Linux. What it asks of the desktop is in a crate of its own (crates/system), and the area picker in
//! another (crates/picker); here they become what the rest of Sharecrab expects of a system.

pub mod audio;
pub mod autostart;
pub mod bgremove;
pub mod capture;
pub mod dragout;
pub mod drawing;
pub mod film;
pub mod glass;
pub mod highlight;
pub mod inspect;
pub mod install;
mod late;
pub mod leaving;
pub mod menu;
pub mod native;
pub mod opener;
pub mod over;
pub mod recbar;
pub mod replay;
pub mod recording;
pub mod rulerbar;
pub mod screentest;
pub mod scrollui;
pub mod shutter;
pub mod toast;
pub mod toolbar;
mod unread;
pub mod viewplace;
pub mod webcam;
pub mod window;

use super::{offers, words, Depends};
use crate::action::{Action, Needs};
use crate::locks::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

/// Whether this desktop lets a program do it.
pub fn can_do(needs: Needs) -> bool {
    use sharecrab_linux::{around, Can, Change};
    match needs {
        Needs::Nothing => true,
        Needs::Film => film::can(),
        Needs::FilmWindow => film::can() && (around::can() == Can::Yes || chooses_window()),
        Needs::Window => around::can() == Can::Yes || chooses_window(),
        Needs::Pointer => around::can_point() == Can::Yes,
        Needs::Scroll => scrollui::can(),
        Needs::Clear => live(),
        Needs::Highlight => highlight::can(),
        Needs::Over => over::can(),
        Needs::KeepOnTop => native::can_change(Change::OnTop),
        Needs::TakeBorder => native::can_change(Change::Borderless),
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

/// Why Sharecrab gets no hotkeys (Sway and others, or it isn't installed). None where it has them.
pub fn no_hotkeys() -> Option<&'static str> {
    let known = match HOTKEYS.load(Ordering::SeqCst) {
        UNKNOWN => look_for_hotkeys(),
        known => known,
    };
    match known {
        SOME => None,
        WHEN_INSTALLED => Some(words::HOTKEYS_WHEN_INSTALLED),
        _ => Some(words::NO_HOTKEYS),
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

/// Whether this desktop can have it: what it can't isn't shown anywhere.
pub fn can_have(what: Depends) -> bool {
    use sharecrab_linux::{around, Can};
    match what {
        // The text reader knows all its letters at once: there is no language to choose.
        Depends::TextLanguage => false,
        // Not made yet for recordings.
        Depends::HdrScreens => false,
        // Without H.265 there is one kind of video here.
        Depends::VideoKind => cfg!(feature = "hevc"),
        // Sharecrab makes AV1 itself.
        Depends::Ffmpeg => false,
        // The model that removes a background runs on the processor.
        Depends::BackgroundOnCard => false,
        Depends::StartsWithSystem => autostart::can(),
        // A distribution brings the updates of the copy that it packed.
        Depends::TestVersions | Depends::Updates | Depends::UpdateFound => !install::is_packed(),
        // (A desktop that is filmed gives its pointer too.)
        Depends::ShowPointer => film::can(),
        Depends::HighlightPointer => sharecrab_linux::film::can_point() == Can::Yes,
        Depends::NetworkMonitor => crate::os::ping::can(),
        Depends::Print => opener::can_print(),
        Depends::SeeThroughWindows => composited(),
        Depends::WindowList | Depends::WindowInspector | Depends::KeepFullscreen => around::can() == Can::Yes,
        Depends::Pin => offers(Action::PinRegion),
        Depends::ScrollingCapture => scrollui::scrolls(),
        Depends::ActionsToolbar | Depends::ToolbarButtons => offers(Action::ActionsToolbar),
        Depends::RecordingBar | Depends::QuickTaskMenu => over::can(),
        Depends::GlassEffect => glass::missing().is_none(),
        Depends::BorderlessWindows => offers(Action::BorderlessPicker),
    }
}

/// Before anything else in the program.
pub fn start() {
    crate::os::log_to(crate::applog::line);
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

/// A message while a program without a window waits. It goes when this is dropped.
pub struct Meanwhile {
    open: Option<std::sync::mpsc::Sender<()>>,
    gone: std::sync::mpsc::Receiver<()>,
}

impl Drop for Meanwhile {
    fn drop(&mut self) {
        drop(self.open.take());
        // (The program can end right after this, and the message would stay.)
        let _ = self.gone.recv_timeout(std::time::Duration::from_secs(1));
    }
}

impl Meanwhile {
    pub fn say(says: &str) -> Meanwhile {
        let (says, (open, closed), (goes, gone)) = (says.to_string(), std::sync::mpsc::channel(), std::sync::mpsc::channel());
        // (The desktop's message part can take long to answer, and the start doesn't wait for that.)
        crate::faults::spawn(crate::faults::Code::Program, move || {
            let _goes: std::sync::mpsc::Sender<()> = goes;
            let _offer = sharecrab_linux::notices::offer(crate::APP_NAME, &says, &[], |_| {});
            // (The start waits no longer than that.)
            let _ = closed.recv_timeout(std::time::Duration::from_secs(crate::updates::FINISHING_TAKES + 60));
        });
        Meanwhile { open: Some(open), gone }
    }
}

/// Said by a program that is about to end. (The desktop keeps the message, or shows none.) Whether it was read.
pub fn last_word(says: &str) -> bool {
    crate::native::failure(says);
    std::thread::sleep(std::time::Duration::from_secs(2));
    false
}
