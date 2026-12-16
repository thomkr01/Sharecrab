//! Starting with Windows, through the same list Task Manager shows under "Startup apps":
//! a value in HKCU\...\Run, and Task Manager's own Enable/Disable switch in
//! HKCU\...\Explorer\StartupApproved\Run (first byte 02 = enabled, 03 = disabled).

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
// The test build lists itself as "DevSharecrab", so it never changes the installed Sharecrab's entry.
const NAME: &str = crate::APP_NAME;
/// The installed Sharecrab's entry (the installer and uninstaller always mean that one).
const INSTALLED: &str = "Sharecrab";

#[cfg(windows)]
pub(crate) mod reg {
    use windows_sys::Win32::System::Registry::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn get_string(key: &str, name: &str) -> Option<String> {
        let (k, n) = (wide(key), wide(name));
        let mut buf = vec![0u16; 2048];
        let mut size = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as _, &mut size)
        } == 0;
        ok.then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
    }

    pub fn get_binary(key: &str, name: &str) -> Option<Vec<u8>> {
        let (k, n) = (wide(key), wide(name));
        let mut buf = vec![0u8; 64];
        let mut size = buf.len() as u32;
        let ok = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), buf.as_mut_ptr() as _, &mut size)
        } == 0;
        ok.then(|| {
            buf.truncate(size as usize);
            buf
        })
    }

    pub fn set_string(key: &str, name: &str, value: &str) -> bool {
        let (k, n, v) = (wide(key), wide(name), wide(value));
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr() as _, (v.len() * 2) as u32) == 0 }
    }

    pub fn set_binary(key: &str, name: &str, value: &[u8]) -> bool {
        let (k, n) = (wide(key), wide(name));
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_BINARY, value.as_ptr() as _, value.len() as u32) == 0 }
    }

    pub fn get_dword(key: &str, name: &str) -> Option<u32> {
        let (k, n) = (wide(key), wide(name));
        let mut v = 0u32;
        let mut size = 4u32;
        let ok = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut v as *mut u32 as _, &mut size)
        } == 0;
        ok.then_some(v)
    }

    pub fn set_dword(key: &str, name: &str, value: u32) -> bool {
        let (k, n) = (wide(key), wide(name));
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_DWORD, &value as *const u32 as _, 4) == 0 }
    }

    /// Remove a key with everything under it.
    pub fn delete_tree(key: &str) {
        let k = wide(key);
        unsafe {
            RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr());
            RegDeleteKeyW(HKEY_CURRENT_USER, k.as_ptr());
        }
    }

    pub fn delete(key: &str, name: &str) {
        let (k, n) = (wide(key), wide(name));
        unsafe {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr());
        }
    }
}

/// The command Windows runs at sign-in: this program, starting quietly in the tray.
pub fn command() -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    format!("\"{exe}\" --minimized")
}

/// Listed and switched on (Task Manager's switch included).
#[cfg(windows)]
pub fn is_enabled() -> bool {
    enabled_as(NAME)
}

/// The installed Sharecrab starts with Windows.
#[cfg(windows)]
pub fn installed_is_enabled() -> bool {
    enabled_as(INSTALLED)
}

#[cfg(windows)]
fn enabled_as(name: &str) -> bool {
    reg::get_string(RUN, name).is_some() && reg::get_binary(APPROVED, name).map(|b| b.first().map(|x| x % 2 == 0).unwrap_or(true)).unwrap_or(true)
}

/// An upgrade keeps the original baseline. Never restore a stale path to an
/// older Sharecrab executable after that executable has been removed.
#[cfg(windows)]
fn remember_startup(name: &str) -> bool {
    use crate::install::OWN_KEY;
    if name != INSTALLED || reg::get_dword(OWN_KEY, "StartupNoted") == Some(1) {
        return true;
    }
    let command = reg::get_string(RUN, name);
    let prior_install = reg::get_string(crate::install::UNINSTALL_KEY, "DisplayName").is_some()
        && command.as_deref().is_some_and(|s| s.to_ascii_lowercase().ends_with("sharecrab.exe\" --minimized"));
    if !prior_install {
        if let Some(s) = command {
            if !reg::set_string(OWN_KEY, "RunBefore", &s) { return false; }
        }
        if let Some(bytes) = reg::get_binary(APPROVED, name) {
            if !reg::set_binary(OWN_KEY, "ApprovedBefore", &bytes) { return false; }
        }
    }
    reg::set_dword(OWN_KEY, "StartupNoted", 1)
}

/// Switch starting with Windows on or off. Off keeps Sharecrab in Task Manager's list, shown
/// as Disabled, exactly like switching it off there.
#[cfg(windows)]
pub fn set_enabled(on: bool) {
    if !remember_startup(NAME) { return; }
    reg::set_string(RUN, NAME, &command());
    let mut flag = vec![0u8; 12];
    flag[0] = if on { 2 } else { 3 };
    if !on {
        // Task Manager stores when it was disabled (a FILETIME); do the same.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64 / 100 + 116_444_736_000_000_000)
            .unwrap_or(0);
        flag[4..12].copy_from_slice(&now.to_le_bytes());
    }
    reg::set_binary(APPROVED, NAME, &flag);
}

/// Put `exe` in the startup list, on or off (the installer, for the installed copy).
#[cfg(windows)]
pub fn set_enabled_for(exe: &std::path::Path, on: bool) {
    if !remember_startup(INSTALLED) { return; }
    reg::set_string(RUN, INSTALLED, &format!("\"{}\" --minimized", exe.display()));
    let mut flag = vec![0u8; 12];
    flag[0] = if on { 2 } else { 3 };
    reg::set_binary(APPROVED, INSTALLED, &flag);
}

/// Take the installed Sharecrab out of the startup list (the uninstaller).
#[cfg(windows)]
pub fn remove_installed() -> bool {
    use crate::install::OWN_KEY;
    let previous = reg::get_string(OWN_KEY, "RunBefore");
    let approved = reg::get_binary(OWN_KEY, "ApprovedBefore");
    match &previous {
        Some(s) => { reg::set_string(RUN, INSTALLED, s); }
        None => reg::delete(RUN, INSTALLED),
    }
    match &approved {
        Some(bytes) => { reg::set_binary(APPROVED, INSTALLED, bytes); }
        None => reg::delete(APPROVED, INSTALLED),
    }
    reg::get_string(RUN, INSTALLED) == previous && reg::get_binary(APPROVED, INSTALLED) == approved
}

/// At every start: the first time, add Sharecrab to the startup list (switched on); later,
/// keep the program path current if it was moved, without touching the on/off switch.
#[cfg(windows)]
pub fn ensure_listed(first_time: bool) {
    match reg::get_string(RUN, NAME) {
        None if first_time => set_enabled(true),
        Some(cmd) if cmd != command() && remember_startup(NAME) => {
            reg::set_string(RUN, NAME, &command());
        }
        _ => {}
    }
}

/// Windows' "Choose your app mode" is Dark (Settings > Personalization > Colors).
#[cfg(windows)]
pub fn windows_apps_dark() -> bool {
    reg::get_dword(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme") == Some(0)
}
#[cfg(not(windows))]
pub fn windows_apps_dark() -> bool {
    false
}

/// Windows 11's switch "Use the Print screen key to open screen capture" (Accessibility >
/// Keyboard): HKCU\Control Panel\Keyboard, PrintScreenKeyForSnippingEnabled. Missing or 1 means
/// the Snipping Tool takes the key; 0 leaves it to other programs. Per user, no admin needed.
const KEYBOARD: &str = r"Control Panel\Keyboard";
const SNIPPING: &str = "PrintScreenKeyForSnippingEnabled";

/// Print Screen is left to programs like Sharecrab (the Snipping Tool doesn't take it).
#[cfg(windows)]
pub fn print_screen_is_free() -> bool {
    reg::get_dword(KEYBOARD, SNIPPING) == Some(0)
}

/// Give Print Screen to Sharecrab (`free`) or back to the Snipping Tool, exactly as the switch
/// in Windows Settings does, and tell running programs the keyboard settings changed.
#[cfg(windows)]
pub fn set_print_screen_free(free: bool) -> bool {
    // The first time Sharecrab takes the key: note how it was, to give it back as it was.
    if reg::get_dword(crate::install::OWN_KEY, "PrintScreenNoted").is_none() {
        let saved = match reg::get_dword(KEYBOARD, SNIPPING) {
            Some(v) => reg::set_dword(crate::install::OWN_KEY, "PrintScreenBefore", v),
            None => true,
        };
        if !saved || !reg::set_dword(crate::install::OWN_KEY, "PrintScreenNoted", 1) { return false; }
    }
    let ok = reg::set_dword(KEYBOARD, SNIPPING, if free { 0 } else { 1 });
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};
        let area: Vec<u16> = "Keyboard".encode_utf16().chain(std::iter::once(0)).collect();
        let mut result = 0usize;
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, area.as_ptr() as isize, SMTO_ABORTIFHUNG, 2000, &mut result);
    }
    ok
}

/// Restore only when a previous state was recorded.
#[cfg(windows)]
pub fn give_print_screen_back() -> bool {
    if reg::get_dword(crate::install::OWN_KEY, "PrintScreenNoted") != Some(1) { return true; }
    let before = reg::get_dword(crate::install::OWN_KEY, "PrintScreenBefore");
    match before {
        Some(v) => {
            reg::set_dword(KEYBOARD, SNIPPING, v);
        }
        None => reg::delete(KEYBOARD, SNIPPING),
    }
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};
        let area: Vec<u16> = "Keyboard".encode_utf16().chain(std::iter::once(0)).collect();
        let mut result = 0usize;
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, area.as_ptr() as isize, SMTO_ABORTIFHUNG, 2000, &mut result);
    }
    reg::get_dword(KEYBOARD, SNIPPING) == before
}

#[cfg(not(windows))]
pub fn print_screen_is_free() -> bool {
    true
}
#[cfg(not(windows))]
pub fn set_print_screen_free(_free: bool) -> bool {
    true
}

#[cfg(not(windows))]
pub fn is_enabled() -> bool {
    false
}
#[cfg(not(windows))]
pub fn set_enabled(_on: bool) {}
#[cfg(not(windows))]
pub fn ensure_listed(_first_time: bool) {}
