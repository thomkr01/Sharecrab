//! What Sharecrab asks of the computer itself.

use crate::os::Stamp;
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::DYNAMIC_TIME_ZONE_INFORMATION;

/// The time on the person's clock.
pub fn now() -> Stamp {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    stamp(t)
}

/// What the person's clock showed at a time: summer and winter have hours of their own.
pub fn clock() -> impl FnMut(SystemTime) -> Stamp {
    use windows_sys::Win32::System::Time::GetDynamicTimeZoneInformation;
    let mut zone = unsafe { std::mem::zeroed() };
    unsafe { GetDynamicTimeZoneInformation(&mut zone) };
    clock_in(zone)
}

fn clock_in(zone: DYNAMIC_TIME_ZONE_INFORMATION) -> impl FnMut(SystemTime) -> Stamp {
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, GetTimeZoneInformationForYear, SystemTimeToTzSpecificLocalTime};
    // (Asked for once a year, as a history has thousands of times.)
    let mut years = std::collections::HashMap::new();
    move |time| {
        // From 1601, in steps of 100 ns.
        let steps = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64 / 100) + 116_444_736_000_000_000;
        let file = FILETIME { dwLowDateTime: steps as u32, dwHighDateTime: (steps >> 32) as u32 };
        let (mut world, mut here): (SYSTEMTIME, SYSTEMTIME) = unsafe { std::mem::zeroed() };
        unsafe { FileTimeToSystemTime(&file, &mut world) };
        let rules = years.entry(world.wYear).or_insert_with(|| {
            let mut rules = unsafe { std::mem::zeroed() };
            // (Those ask nobody whether the person switched the summer hour off.)
            let has = !zone.DynamicDaylightTimeDisabled && unsafe { GetTimeZoneInformationForYear(world.wYear, &zone, &mut rules) } != 0;
            has.then_some(rules)
        });
        // (Without rules for that year: those that count now.)
        let rules = rules.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        if unsafe { SystemTimeToTzSpecificLocalTime(rules, &world, &mut here) } == 0 {
            here = world;
        }
        stamp(here)
    }
}

fn stamp(t: SYSTEMTIME) -> Stamp {
    Stamp {
        year: t.wYear as u32,
        month: t.wMonth as u32,
        day: t.wDay as u32,
        hour: t.wHour as u32,
        minute: t.wMinute as u32,
        second: t.wSecond as u32,
        millis: t.wMilliseconds as u32,
    }
}

/// Windows' own memory manager gives most of it back by itself.
pub fn give_memory_back() {}

/// How many bytes of memory programs can still take without others being moved out.
pub fn free_memory() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut now = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..unsafe { std::mem::zeroed() } };
    if unsafe { GlobalMemoryStatusEx(&mut now) } == 0 { u64::MAX } else { now.ullAvailPhys.min(now.ullAvailPageFile) }
}

pub fn on_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    unsafe { GetSystemPowerStatus(&mut s) != 0 && s.ACLineStatus == 0 }
}

/// The screen stays on, and the computer awake, until the answer is dropped. That has to be on the same thread:
/// Windows takes it back when the thread ends, too.
pub fn stay_on(_why: &str) -> Option<impl Drop + use<>> {
    use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
    struct Kept;
    impl Drop for Kept {
        fn drop(&mut self) {
            // SAFETY: only a number is given.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        }
    }
    // SAFETY: as above. (0: Windows doesn't know one of them.)
    let done = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) } != 0;
    done.then_some(Kept)
}

/// Whether Windows may show animations (Settings, Accessibility, Visual effects).
pub fn moves() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
    let mut on = 1i32;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as _, 0) };
    on != 0
}

/// The same. (On Linux the answer is kept.)
pub fn moves_now() -> bool {
    moves()
}

/// Windows' build number (22000 and later: Windows 11); 0 when unknown.
pub fn windows_build() -> u32 {
    static BUILD: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *BUILD.get_or_init(|| {
        let v = name();
        v.split("(build ").nth(1).and_then(|s| s.split([',', ')']).next()).and_then(|b| b.trim().parse().ok()).unwrap_or(0)
    })
}

/// Windows' name and version, as the log's start says it (from the registry).
pub fn name() -> String {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let get = |name: &str| -> Option<String> {
        let key: Vec<u16> = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\0".encode_utf16().collect();
        let n: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let mut buf = vec![0u16; 256];
        let mut size = (buf.len() * 2) as u32;
        let ok = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as _, &mut size) } == 0;
        ok.then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
    };
    let display = get("DisplayVersion").unwrap_or_default();
    let build = get("CurrentBuild").unwrap_or_default();
    // Windows 11 still calls itself "Windows 10" there: build 22000
    // and later is Windows 11.
    let mut product = get("ProductName").unwrap_or_else(|| "Windows".into());
    if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
        product = product.replace("Windows 10", "Windows 11");
    }
    format!("{product} {display} (build {build}, {})", std::env::consts::ARCH)
}

/// Plays a short sound of one channel, without waiting for it. (The same one each time: Windows reads it
/// while it plays.)
pub fn play(samples: &'static [i16], rate: u32) {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    static WAV: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let wav = WAV.get_or_init(|| crate::os::wav(samples, rate));
    unsafe {
        PlaySoundW(wav.as_ptr() as _, std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

/// This thread only takes processor time that nothing else wants.
pub fn step_back() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
}

/// The same for the whole program.
pub fn step_back_whole() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, IDLE_PRIORITY_CLASS};
    unsafe { SetPriorityClass(GetCurrentProcess(), IDLE_PRIORITY_CLASS) };
}

/// Whether Windows shows its own dark screen with a question: no other program sees that one.
pub fn asks_for_administrator() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, OpenInputDesktop, DESKTOP_READOBJECTS};
    let shown = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    if !shown.is_null() {
        unsafe { CloseDesktop(shown) };
    }
    shown.is_null()
}

/// The pipe to the program that started this one, for a thread that waits at it. It's no standard input any more:
/// Windows lets whoever asks about a pipe wait while another one reads it, and drivers ask about that one as they load.
pub fn pipe() -> impl std::io::Read + Send {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_INPUT_HANDLE};
    let pipe = unsafe { std::fs::File::from_raw_handle(std::io::stdin().as_raw_handle()) };
    unsafe { SetStdHandle(STD_INPUT_HANDLE, std::ptr::null_mut()) };
    pipe
}

/// This program ends here and now: nothing of it runs any more, also no way out of its own.
pub fn end_now() -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    unsafe { TerminateProcess(GetCurrentProcess(), 101) };
    std::process::abort()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of July shows July's hour in winter too.
    #[test]
    fn summer_and_winter_have_their_own_hours() {
        let mut zone: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        for (to, from) in zone.TimeZoneKeyName.iter_mut().zip("W. Europe Standard Time".encode_utf16()) {
            *to = from;
        }
        let mut clock = clock_in(zone);
        let shown = [1_784_109_600, 1_797_156_000, 1_792_889_999, 1_792_890_000].map(|unix| clock(UNIX_EPOCH + std::time::Duration::from_secs(unix)).text());
        assert_eq!(shown, ["2026-07-15 12:00:00", "2026-12-13 11:00:00", "2026-10-25 02:59:59", "2026-10-25 02:00:00"]);
        // This PC's own zone gives the time that its clock shows.
        let (now, shown) = (now().text(), super::clock()(SystemTime::now()).text());
        assert!(now[..16] == shown[..16] || now[17..] > *"58", "{now} {shown}");
    }
}
