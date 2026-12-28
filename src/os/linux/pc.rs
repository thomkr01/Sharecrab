//! What Sharecrab asks of the computer itself.

use crate::os::Stamp;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// The time on the person's clock.
pub fn now() -> Stamp {
    clock()(SystemTime::now())
}

/// What the person's clock showed at a time: summer and winter have hours of their own.
pub fn clock() -> impl FnMut(SystemTime) -> Stamp {
    shown_at
}

fn shown_at(time: SystemTime) -> Stamp {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since.as_secs() as libc::time_t;
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut t) };
    Stamp {
        year: (t.tm_year + 1900) as u32,
        month: t.tm_mon as u32 + 1,
        day: t.tm_mday as u32,
        hour: t.tm_hour as u32,
        minute: t.tm_min as u32,
        second: t.tm_sec as u32,
        millis: since.subsec_millis(),
    }
}

/// The memory that was let go is the system's again: the C library keeps small pieces of it for later. (For
/// the end of work that took much, not on the windows' thread: it takes some milliseconds, and another thread that
/// asks for memory then can wait for as long.)
pub fn give_memory_back() {
    #[cfg(target_env = "gnu")]
    // SAFETY: it takes no pointers, and any thread may call it at any time.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// How many bytes of memory programs can still take without others being moved out.
pub fn free_memory() -> u64 {
    let all = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let kb = all.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.trim().strip_suffix(" kB")?.parse::<u64>().ok());
    kb.map_or(u64::MAX, |kb| kb * 1024)
}

/// It has a battery, and no mains power.
pub fn on_battery() -> bool {
    supplies_on_battery(Path::new("/sys/class/power_supply"))
}

fn supplies_on_battery(folder: &Path) -> bool {
    let read = |f: &Path, what: &str| std::fs::read_to_string(f.join(what)).unwrap_or_default().trim().to_string();
    let supplies: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
    // (The battery of a mouse or a headset has the scope "Device".)
    let battery = supplies.iter().any(|s| read(s, "type") == "Battery" && read(s, "scope") != "Device" && read(s, "status") == "Discharging");
    battery && !supplies.iter().any(|s| read(s, "online") == "1")
}

/// The screen stays on, and the computer awake, until the answer is dropped. This can take seconds.
pub fn stay_on(why: &str) -> Option<impl Drop + use<>> {
    sharecrab_linux::awake::keep(why).inspect_err(|e| super::log(&format!("Error: the screen can go dark: {e:#}"))).ok()
}

/// What the desktop said last about animations.
static MOVES: crate::locks::Mutex<Option<bool>> = crate::locks::Mutex::new(None);

/// Whether the desktop lets animations show. Asked at the first time only, as this is for code that draws.
pub fn moves() -> bool {
    let known = MOVES.lock().ok().and_then(|m| *m);
    known.unwrap_or_else(moves_now)
}

/// The same, asked again. The answer can take a moment.
pub fn moves_now() -> bool {
    let moves = sharecrab_linux::motion::wanted();
    if let Ok(mut known) = MOVES.lock() {
        *known = Some(moves);
    }
    moves
}

/// The system's name and version, and the desktop, as the log's start says it.
pub fn name() -> String {
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let system = release.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map_or("Linux", |n| n.trim_matches('"')).to_string();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "no desktop".into());
    let shown = if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) { "Wayland" } else { "X11" };
    format!("{system} ({desktop}, {shown}, {})", std::env::consts::ARCH)
}

/// GNOME takes Print Screen for its own screenshots, also when another program asks for it.
pub fn print_is_taken() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|n| n.eq_ignore_ascii_case("gnome")))
}

/// Plays a short sound of one channel, without waiting for it.
pub fn play(samples: &'static [i16], rate: u32) {
    std::thread::spawn(move || match sharecrab_linux::sound::Speaker::new(rate, 1) {
        Ok(speaker) => {
            speaker.write(samples);
            // (It ends with the speaker, and the sound server takes a moment to begin.)
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        Err(e) => super::log(&format!("Error: no sound: {e:#}")),
    });
}

/// This thread only takes processor time that nothing else wants.
pub fn step_back() {
    // SAFETY: only a number is read. Going down needs no right.
    let done = unsafe { libc::sched_setscheduler(0, libc::SCHED_IDLE, &libc::sched_param { sched_priority: 0 }) };
    if done != 0 {
        super::log(&format!("Error: work in the background doesn't step back: {}", std::io::Error::last_os_error()));
    }
}

/// The same for the thread that does a program's work, before it starts others: Linux counts each by itself, and
/// a new one begins like the one that starts it.
pub fn step_back_whole() {
    step_back();
}

/// The pipe to the program that started this one, for a thread that waits at it.
pub fn pipe() -> impl std::io::Read + Send {
    std::io::stdin()
}

/// This program ends here and now: nothing of it runs any more, also no way out of its own.
pub fn end_now() -> ! {
    unsafe { libc::_exit(101) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of July shows July's hour in winter too.
    #[test]
    fn summer_and_winter_have_their_own_hours() {
        const ZONE: &str = "CET-1CEST,M3.5.0,M10.5.0/3";
        if std::env::var("TZ").as_deref() != Ok(ZONE) {
            let me = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "os::linux::pc::tests::summer_and_winter_have_their_own_hours"])
                .env("TZ", ZONE)
                .output()
                .unwrap();
            assert!(me.status.success() && String::from_utf8_lossy(&me.stdout).contains("1 passed"), "{me:?}");
            return;
        }
        let shown = |unix: u64| crate::history::local_time_text(UNIX_EPOCH + std::time::Duration::from_secs(unix));
        assert_eq!([1_784_109_600, 1_797_156_000, 1_792_889_999, 1_792_890_000].map(shown), ["2026-07-15 12:00:00", "2026-12-13 11:00:00", "2026-10-25 02:59:59", "2026-10-25 02:00:00"]);
        // As the history shows it after a start.
        let item = |unix: u64| crate::history::parse(&format!("{{\"id\":1,\"kind\":\"Image\",\"path\":\"/a.png\",\"unix\":{unix}}}")).remove(0).time;
        assert_eq!(item(1_784_109_600), "2026-07-15 12:00:00");
    }

    #[test]
    fn a_laptop_without_mains_power_is_on_battery() {
        let dir = std::env::temp_dir().join(format!("sharecrab-power-{}", std::process::id()));
        let put = |supply: &str, what: &str, says: &str| {
            std::fs::create_dir_all(dir.join(supply)).unwrap();
            std::fs::write(dir.join(supply).join(what), format!("{says}\n")).unwrap();
        };
        assert!(!supplies_on_battery(&dir), "a PC without any");
        put("mouse", "type", "Battery");
        put("mouse", "scope", "Device");
        put("mouse", "status", "Discharging");
        put("AC", "type", "Mains");
        put("AC", "online", "0");
        assert!(!supplies_on_battery(&dir), "a mouse's battery");
        put("BAT0", "type", "Battery");
        put("BAT0", "status", "Discharging");
        assert!(supplies_on_battery(&dir));
        put("AC", "online", "1");
        assert!(!supplies_on_battery(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
