//! The screens can't be read: why, and what the person can do about it.

use super::window::{self, MAIN};
use crate::faults::{self, Code};
use crate::locks::Mutex;
use crate::tasks::{Event, Shared};
use sharecrab_linux::NoPicture;
use std::sync::atomic::{AtomicBool, Ordering};

/// Why the screens couldn't be read the last time.
static WHY: Mutex<Option<(String, bool)>> = Mutex::new(None);
/// The desktop has to ask first, and Sharecrab's window has to be in front for that.
pub(super) static ASK_FIRST: AtomicBool = AtomicBool::new(false);

/// The screens couldn't be read: say what the person can do about it. The desktop's or the person's no is no fault.
pub fn say_unread(shared: &Shared) {
    let why = WHY.lock().unwrap_or_else(|e| e.into_inner()).take();
    match why {
        Some((says, true)) => shared.send(Event::Failed(says)),
        // (Asked only now, as it's rare. The answer takes some milliseconds.)
        _ if sharecrab_linux::locked::watch().is_locked() => shared.send(Event::Failed(faults::LOCKED.into())),
        Some((says, false)) => faults::report(Code::Screen, says),
        None => faults::report(Code::Screen, "no picture of the screen"),
    }
}

/// The person got no window from the desktop's list. (They chose none: nothing is said.)
pub fn unchosen(why: &sharecrab_linux::Error) {
    if why.downcast_ref() != Some(&NoPicture::Refused) {
        faults::report_as(Code::Screen, "The window couldn't be read.", format!("{why:#}"));
    }
}

pub fn unread(why: &sharecrab_linux::Error) {
    let says = match why.downcast_ref::<NoPicture>() {
        Some(NoPicture::NeedsWindow) => {
            ASK_FIRST.store(true, Ordering::SeqCst);
            window::raise_window(MAIN);
            "The desktop asks you once if Sharecrab may take pictures, and only while its window is open. Try again now.".into()
        }
        Some(NoPicture::Refused) => "The desktop doesn't let Sharecrab take pictures. Allow screen sharing or screenshots for it in the desktop's settings, or answer yes the next time.".into(),
        Some(NoPicture::SomeScreens) => "Share all screens with Sharecrab: you still choose the area yourself.".into(),
        None => format!("{why:#}"),
    };
    let said = Some((says, why.downcast_ref::<NoPicture>().is_some()));
    let mut before = WHY.lock().unwrap_or_else(|e| e.into_inner());
    if *before != said {
        // (Not at each picture of the auto capture.)
        crate::applog::line(&format!("Error: no picture of the screen: {why:#}"));
    }
    *before = said;
}
