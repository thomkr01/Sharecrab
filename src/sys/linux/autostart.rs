//! Starting with the desktop.

use sharecrab_linux::{autostart, install, Can};

pub fn can() -> bool {
    autostart::can() == Can::Yes && install::is_installed_copy()
}

pub fn is_enabled() -> bool {
    autostart::is_on()
}

pub fn set_enabled(on: bool) {
    let done = install::program().and_then(|p| autostart::set(on, &p));
    if let Err(e) = done {
        crate::applog::line(&format!("Error: starting with the desktop couldn't be changed: {e:#}"));
        crate::tasks::failed("Whether Sharecrab starts when you sign in couldn't be changed.".into());
    }
}

/// `first_time`: the person hasn't chosen yet, so it's switched on.
/// Whether it was listed: only an installed copy can be.
pub fn ensure_listed(first_time: bool) -> bool {
    let now = first_time && can();
    if now {
        set_enabled(true);
    }
    now || !first_time
}
