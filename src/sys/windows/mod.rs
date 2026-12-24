//! Windows.

pub mod autostart;
pub mod bgremove;
pub mod capture;
pub mod card;
pub mod clipboard;
pub mod dragout;
pub mod files;
pub mod fonts;
pub mod inspect;
pub mod install;
pub mod livepick;
pub mod mechcheck;
pub mod native;
pub mod once;
pub mod opener;
pub mod pc;
pub mod photos;
pub mod ping;
pub mod recbar;
pub mod replay;
pub mod rulerbar;
pub mod screens;
pub mod scrollui;
pub mod secrets;
pub mod shutter;
pub mod toast;
pub mod viewplace;
pub mod window;
pub mod words;

/// Whether an action works here: one that can't isn't offered anywhere.
pub fn offers(_: crate::settings::Action) -> bool {
    true
}

/// Windows tells which window is active.
pub fn chooses_window() -> bool {
    false
}

/// Every program sees the windows here: there is nothing to decide.
pub fn sees_windows() -> Option<(bool, &'static str)> {
    None
}

pub fn see_windows(_: bool) -> Result<(), String> {
    Ok(())
}

/// Sharecrab listens for its hotkeys itself here, so there are no commands to bind keys to.
pub fn key_commands() -> Option<super::KeyCommands> {
    None
}

/// Whether a setting, a step or a tool with this name works here.
pub fn shows(_: &str) -> bool {
    true
}
