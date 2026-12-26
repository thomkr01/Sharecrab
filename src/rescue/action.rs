//! An action on the hotkeys' thread: a capture, a pick, something from the tray menu.

use crate::actions;
use crate::faults::{self, Code};
use std::sync::atomic::{AtomicBool, Ordering};

/// Sharecrab's window was put away for a capture, and isn't back yet.
static PUT_AWAY: AtomicBool = AtomicBool::new(false);

pub fn put_away(away: bool) {
    PUT_AWAY.store(away, Ordering::SeqCst);
}

/// Do this. When it breaks off, the next hotkey works all the same: the capture it made isn't under way any
/// more, and Sharecrab's window comes back when it was put away for it.
pub fn action<T>(job: impl FnOnce() -> T) -> Option<T> {
    // (Windows can ask for a second one in the middle of the first, which goes on after it.)
    let inside = actions::capturing();
    let done = faults::run(Code::Action, job);
    if done.is_none() && !inside {
        if let Some(shared) = crate::tasks::shared().filter(|_| actions::capturing()) {
            actions::set_busy(&shared, false);
        }
        // (One that waits out its delay brings it back itself.)
        if !actions::busy() && PUT_AWAY.load(Ordering::SeqCst) {
            crate::native::bring_back(false);
        }
    }
    done
}
