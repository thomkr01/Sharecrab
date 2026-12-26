//! Windows.

mod alone;
pub mod autostart;
pub mod bgremove;
pub mod capture;
pub mod dragout;
mod drawing;
pub mod inspect;
pub mod install;
mod keyhook;
pub mod livepick;
pub mod mechcheck;
pub mod native;
pub mod opener;
pub mod place;
pub mod recbar;
pub mod replay;
pub mod rulerbar;
pub mod screens;
pub mod scrollui;
pub mod shutter;
pub mod toast;
pub mod updatecard;
pub mod viewplace;
pub mod window;

/// Windows lets a program do all of it.
pub fn can_do(_: crate::action::Needs) -> bool {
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
pub fn no_hotkeys() -> Option<&'static str> {
    None
}

/// Windows has them all.
pub fn can_have(_: super::Depends) -> bool {
    true
}

/// What Windows asks of one of Sharecrab's windows: a fault must not go on into its code. None: it broke off.
pub fn asked<T>(job: impl FnOnce() -> T) -> Option<T> {
    crate::faults::run(crate::faults::Code::Action, job)
}

/// Said by a program that is about to end, until it's answered. Whether it was read.
pub fn last_word(says: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_SETFOREGROUND};
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(says).as_ptr(), wide(crate::APP_NAME).as_ptr(), MB_ICONERROR | MB_SETFOREGROUND) != 0 }
}
