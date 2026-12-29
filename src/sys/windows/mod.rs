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
mod pickpaint;
pub mod place;
pub mod recbar;
pub mod replay;
pub mod rulerbar;
pub mod screens;
pub mod scrollui;
pub mod shutter;
mod texts;
pub mod toast;
pub mod uninstallcopy;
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

/// A small window of Sharecrab's own came to a screen of another scale: it takes the place and size that Windows
/// proposes (`WM_DPICHANGED`).
pub unsafe fn rescaled(w: windows_sys::Win32::Foundation::HWND, lp: windows_sys::Win32::Foundation::LPARAM) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
    let r = &*(lp as *const windows_sys::Win32::Foundation::RECT);
    SetWindowPos(w, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
    windows_sys::Win32::Graphics::Gdi::InvalidateRect(w, std::ptr::null(), 0);
    0
}

/// A message while a program without a window waits. It goes when it is answered, or when this is dropped.
pub struct Meanwhile {
    thread: Option<u32>,
    // (While this is kept, no other thread gets that number.)
    shows: std::thread::JoinHandle<()>,
}

impl Meanwhile {
    pub fn say(says: &str) -> Meanwhile {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_SETFOREGROUND};
        let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (says, name) = (wide(says), wide(crate::APP_NAME));
        let (tx, rx) = std::sync::mpsc::channel();
        let shows = std::thread::spawn(move || unsafe {
            let _ = tx.send(windows_sys::Win32::System::Threading::GetCurrentThreadId());
            MessageBoxW(std::ptr::null_mut(), says.as_ptr(), name.as_ptr(), MB_ICONINFORMATION | MB_SETFOREGROUND);
        });
        Meanwhile { thread: rx.recv_timeout(std::time::Duration::from_secs(1)).ok(), shows }
    }
}

impl Drop for Meanwhile {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, PostMessageW, WM_CLOSE};
        unsafe extern "system" fn close(window: HWND, _: LPARAM) -> i32 {
            unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
            1
        }
        let Some(thread) = self.thread else { return };
        // (It can still be on its way to the screen.)
        for _ in 0..100 {
            if self.shows.is_finished() {
                break;
            }
            unsafe { EnumThreadWindows(thread, Some(close), 0) };
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

/// Said by a program that is about to end, until it's answered. Whether it was read.
pub fn last_word(says: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_SETFOREGROUND};
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(says).as_ptr(), wide(crate::APP_NAME).as_ptr(), MB_ICONERROR | MB_SETFOREGROUND) != 0 }
}
