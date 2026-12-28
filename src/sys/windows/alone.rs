//! One Sharecrab at a time.

use super::native::{wide, HOST_CLASS, WM_SHOW_MAIN};
use std::ptr::null;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The test build and the installed Sharecrab share one history: as long as this is kept, the other
/// one doesn't start.
pub struct Alone(isize);

impl Drop for Alone {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0 as _) };
    }
}

/// The name of the other one is returned when it's running.
pub fn alone() -> Result<Alone, &'static str> {
    let (mutex, program) = if cfg!(debug_assertions) { ("Local\\SharecrabSingleInstance", "Sharecrab") } else { ("Local\\SharecrabDevSingleInstance", "DevSharecrab") };
    keep_name(mutex).ok_or(program)
}

/// None when a program has this name already.
fn keep_name(mutex: &str) -> Option<Alone> {
    let name = wide(mutex);
    let m = unsafe { windows_sys::Win32::System::Threading::CreateMutexW(null(), 0, name.as_ptr()) };
    if m.is_null() {
        return None;
    }
    let first = unsafe { GetLastError() } != ERROR_ALREADY_EXISTS;
    let kept = Alone(m as isize);
    first.then_some(kept)
}

#[test]
fn one_of_two_programs_at_a_time() {
    let name = format!("Local\\SharecrabTest{:x}", crate::naming::random_u64());
    let first = keep_name(&name);
    assert!(first.is_some() && keep_name(&name).is_none());
    drop(first);
    assert!(keep_name(&name).is_some());
}

/// When another copy is already running, return true; `wake`: it shows its window (only when the
/// person started this one).
pub fn signal_existing_instance(wake: bool) -> Result<bool, String> {
    unsafe {
        let name = wide(if cfg!(debug_assertions) { "Local\\SharecrabDevSingleInstance" } else { "Local\\SharecrabSingleInstance" });
        let m = windows_sys::Win32::System::Threading::CreateMutexW(null(), 1, name.as_ptr());
        if !m.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            let class = wide(HOST_CLASS);
            // (That copy can still be starting.)
            let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while wake && std::time::Instant::now() < until {
                let h = FindWindowW(class.as_ptr(), null());
                if !h.is_null() {
                    AllowSetForegroundWindow(ASFW_ANY);
                    PostMessageW(h, WM_SHOW_MAIN, 0, 0);
                    return Ok(true);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            return if wake { Err(crate::rescue::no_answer()) } else { Ok(true) };
        }
        // Keep the mutex for the life of the process.
        let _ = m;
        Ok(false)
    }
}
