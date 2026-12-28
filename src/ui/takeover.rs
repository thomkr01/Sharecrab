//! Taking hotkeys back from Windows and other programs.

#[cfg(windows)]
use super::*;

// ------------------------------------------------------------- taking hotkeys back

/// Whether keys can be taken back at all: only Windows lets a program do that.
pub(super) const CAN_TAKE: bool = cfg!(windows);

/// Who holds the keys Sharecrab couldn't register, as far as can be told.
#[derive(Clone, Default)]
pub(super) struct Takeover {
    /// Windows' Snipping Tool owns Print Screen.
    pub(super) snipping: bool,
    /// The original ShareX is running (it registers the same keys).
    pub(super) sharex: bool,
    /// "Take them over" was already tried once.
    pub(super) tried: bool,
    /// It was asked for now, and its answer comes later.
    pub(super) asked: bool,
}

impl Takeover {
    pub(super) fn detect(problems: &[String], tried: bool) -> Takeover {
        let prtsc = problems.iter().any(|p| p.contains("Print Screen"));
        Takeover { snipping: prtsc && snipping_uses_print_screen(), sharex: sharex_running(), tried, asked: false }
    }
}

#[cfg(windows)]
pub(super) fn hidden_output(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> String {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(program)
        .args(args)
        .creation_flags(0x08000000)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Where Windows 11 keeps the Print Screen → Snipping Tool switch, and the page that shows it.
pub(super) const PRINT_SCREEN_SETTING: &str = "Accessibility > Keyboard > Use the Print screen key to open screen capture";

pub(super) const PRINT_SCREEN_SETTING_PAGE: &str = "ms-settings:easeofaccess-keyboard";

#[cfg(windows)]
pub(super) fn snipping_uses_print_screen() -> bool {
    // On Windows 11 the Snipping Tool takes Print Screen unless this is set to 0.
    !crate::autostart::print_screen_is_free()
}

/// (The window's thread asks this, so no other program is started for it.)
#[cfg(windows)]
pub(super) fn sharex_running() -> bool {
    !crate::compare::sharex_running().is_empty()
}

#[cfg(not(windows))]
pub(super) fn sharex_running() -> bool {
    false
}

#[cfg(not(windows))]
pub(super) fn snipping_uses_print_screen() -> bool {
    false
}

/// Free the keys: switch off the Snipping Tool's Print Screen key, close the original ShareX,
/// then register Sharecrab's hotkeys again. The result comes back as a HotkeyProblems event.
pub(super) fn take_over_hotkeys(snipping: bool, sharex: bool) {
    #[cfg(windows)]
    std::thread::spawn(move || {
        if snipping {
            crate::autostart::set_print_screen_free(true);
        }
        if sharex {
            let _ = hidden_output(crate::os::files::system_program("taskkill.exe"), &["/IM", "ShareX.exe"]);
            std::thread::sleep(Duration::from_millis(1500));
            if sharex_running() {
                let _ = hidden_output(crate::os::files::system_program("taskkill.exe"), &["/F", "/IM", "ShareX.exe"]);
            }
        }
        std::thread::sleep(Duration::from_millis(800));
        crate::native::reload_hotkeys();
    });
    #[cfg(not(windows))]
    let _ = (snipping, sharex);
}
