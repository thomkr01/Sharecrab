//! Names that one program of this session holds at a time.

/// The first one to ask, in this Windows session, until this program ends. Two setups of one update
/// would get in each other's way, and the last one decides if Sharecrab's window comes back.
pub fn only_setup(name: &str) -> bool {
    use windows_sys::Win32::{Foundation::*, System::Threading::CreateMutexW};
    // (Never closed: it is held for the life of the process.)
    unsafe { !(!CreateMutexW(std::ptr::null(), 0, session_name(name).as_ptr()).is_null() && GetLastError() == ERROR_ALREADY_EXISTS) }
}

/// A name that is held until this goes.
pub struct Held(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: a handle belongs to the whole process.
unsafe impl Send for Held {}

impl Held {
    pub fn new(name: &str) -> Held {
        Held(unsafe { windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, session_name(name).as_ptr()) })
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
        }
    }
}

/// Some program of this Windows session holds this name (`only_setup`, `Held`).
pub fn held(name: &str) -> bool {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE}};
    unsafe {
        let it = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, session_name(name).as_ptr());
        !it.is_null() && CloseHandle(it) != 0
    }
}

fn session_name(name: &str) -> Vec<u16> {
    format!("Local\\{name}").encode_utf16().chain(Some(0)).collect()
}
