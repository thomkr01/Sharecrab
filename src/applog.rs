//! Sharecrab's own log, kept on this PC only, the way ShareX keeps one (Documents\ShareX\Logs,
//! ShareX-Log-YYYY-MM.txt): one file a month in Documents\Sharecrab\Logs, a line per event in
//! ShareX's form "YYYY-MM-DD HH:MM:SS.mmm - what happened". It holds how Sharecrab started (version,
//! Windows, folders, start-up time), which hotkeys it got, and what it did (captures, uploads,
//! problems). Nothing in it is ever sent anywhere; Settings can switch it off.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

static OFF: AtomicBool = AtomicBool::new(false);
static FILE: Mutex<Option<(String, std::fs::File)>> = Mutex::new(None);

pub fn set_enabled(on: bool) {
    OFF.store(!on, Ordering::SeqCst);
}

pub fn folder() -> PathBuf {
    crate::settings::data_dir().join("Logs")
}

/// This month's log file.
pub fn path() -> PathBuf {
    let now = crate::naming::now().text();
    folder().join(format!("Sharecrab-Log-{}.txt", now.get(..7).unwrap_or("log")))
}

/// Add a line (with the time to the millisecond).
pub fn line(msg: &str) {
    if OFF.load(Ordering::SeqCst) || cfg!(test) {
        return;
    }
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_millis()).unwrap_or(0);
    let text = format!("{}.{ms:03} - {}\r\n", crate::naming::now().text(), msg.replace(['\r', '\n'], " "));
    let p = path();
    let key = p.display().to_string();
    let Ok(mut g) = FILE.lock() else { return };
    if g.as_ref().is_none_or(|(k, _)| *k != key) {
        let _ = std::fs::create_dir_all(folder());
        *g = std::fs::OpenOptions::new().create(true).append(true).open(&p).ok().map(|f| (key, f));
    }
    if let Some((_, f)) = g.as_mut() {
        let _ = f.write_all(text.as_bytes());
    }
}

/// Write down a crash (where and why) before the program ends, so it can be sent along.
pub fn catch_panics() {
    let earlier = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let why = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        line(&format!("CRASH in thread '{thread}' at {place}: {why}"));
        earlier(info);
    }));
}

/// The log's last `n` lines (this month's, then last month's when this one is short).
pub fn last_lines(n: usize) -> Vec<String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder()).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "txt")).collect()).unwrap_or_default();
    files.sort();
    let mut out: Vec<String> = Vec::new();
    for f in files.iter().rev() {
        let text = std::fs::read_to_string(f).unwrap_or_default();
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        lines.append(&mut out);
        out = lines;
        if out.len() >= n {
            break;
        }
    }
    let skip = out.len().saturating_sub(n);
    out.split_off(skip)
}

/// A report to send along with a problem: the version and build, Windows, the screens, the
/// settings that shape what happens (no keys, passwords, tokens or folders) and the log's last
/// lines. Nothing is sent by itself; the person copies or saves it.
pub fn report(s: &crate::settings::Settings) -> String {
    use std::fmt::Write as _;
    let mut o = String::new();
    let _ = writeln!(o, "Sharecrab debug report");
    let _ = writeln!(o, "=====================");
    let _ = writeln!(o, "Version: {} ({}){}{}", crate::updates::shown_version(), if cfg!(debug_assertions) { "test build" } else { "release build" },
        option_env!("SHARECRAB_COMMIT").filter(|c| !c.is_empty()).map(|c| format!(", commit {c}")).unwrap_or_default(),
        option_env!("SHARECRAB_BUILT").filter(|c| !c.is_empty()).map(|c| format!(", built {c}")).unwrap_or_default());
    #[cfg(windows)]
    let _ = writeln!(o, "Installed copy: {}", if crate::install::is_installed_copy() { "yes" } else { "no (run from elsewhere)" });
    let _ = writeln!(o, "Windows: {}", windows_version());
    #[cfg(windows)]
    {
        let screens = crate::capture::monitor_list();
        let _ = writeln!(o, "Screens: {}", screens.len());
        for (i, (r, dpi)) in screens.iter().enumerate() {
            let _ = writeln!(o, "  {}: {}x{} at ({}, {}), scale {}%", i + 1, r.w, r.h, r.x, r.y, dpi * 100 / 96);
        }
    }
    let _ = writeln!(o, "Report made: {}", crate::naming::now().text());
    let _ = writeln!(o);
    let _ = writeln!(o, "Settings that matter");
    let _ = writeln!(o, "  Picture format: {:?}, JPEG quality {}, shrink PNGs {}, fast PNG {}", s.image_format, s.jpeg_quality, s.shrink_png, s.fast_png);
    let _ = writeln!(o, "  Capture: pointer {}, delay {} s, never leave fullscreen {}, see-through windows {}", s.show_cursor, s.capture_delay_secs, s.never_leave_fullscreen, s.window_transparent);
    let _ = writeln!(o, "  After capture: copy picture {}, save {}, upload {}, copy file {}, copy path {}, editor {}, pin {}, toast {}", s.copy_image, s.save_image, s.upload_image, s.copy_file, s.copy_file_path, s.open_editor, s.pin_to_screen, s.toast_preview);
    let _ = writeln!(o, "  Recording: built-in {}, codec {}, {} fps, auto bitrate {}, exact copy {}, desktop sound {}, microphone {}, webcam {}", s.recorder_native, s.video_codec, s.record_fps, s.auto_bitrate, s.exact_copy, s.record_desktop_audio, !s.record_mic.is_empty(), s.webcam);
    let _ = writeln!(o, "  Upload to: {:?}", s.service);
    let _ = writeln!(o, "  Updates: check {}, download {}, test versions {}", s.auto_check_update, s.auto_download_update, s.check_prerelease);
    let _ = writeln!(o, "  Screenshots folder: {}", if s.screenshots_folder.trim().is_empty() { "the default" } else { "chosen" });
    let _ = writeln!(o, "  Hotkeys:");
    for k in &s.hotkeys {
        let _ = writeln!(o, "    {} = {}", k.text(), k.action.label());
    }
    let _ = writeln!(o);
    let _ = writeln!(o, "Log (last lines)");
    for l in last_lines(300) {
        let _ = writeln!(o, "  {l}");
    }
    o
}

/// Windows' name and version, as the log's start says it (from the registry).
/// Windows' build number (22000 and later: Windows 11); 0 when unknown.
pub fn windows_build() -> u32 {
    static BUILD: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *BUILD.get_or_init(|| {
        let v = windows_version();
        v.split("(build ").nth(1).and_then(|s| s.split([',', ')']).next()).and_then(|b| b.trim().parse().ok()).unwrap_or(0)
    })
}

pub fn windows_version() -> String {
    #[cfg(windows)]
    {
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
        // Windows 11 still calls itself "Windows 10" there (ShareX's log repeats that): build 22000
        // and later is Windows 11.
        let mut product = get("ProductName").unwrap_or_else(|| "Windows".into());
        if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
            product = product.replace("Windows 10", "Windows 11");
        }
        format!("{product} {display} (build {build}, {})", std::env::consts::ARCH)
    }
    #[cfg(not(windows))]
    {
        std::env::consts::OS.to_string()
    }
}

#[cfg(test)]
mod report_tests {
    /// The debug report says what matters and keeps secrets and folders out.
    #[test]
    fn report_keeps_secrets_out() {
        let mut s = crate::settings::Settings::default();
        s.pushbullet_token = "SECRET-PUSH-TOKEN".into();
        s.imgur_client_id = "SECRET-IMGUR-ID".into();
        s.catbox_userhash = "SECRET-CATBOX-HASH".into();
        s.screenshots_folder = r"C:\Users\Someone\Private".into();
        let r = super::report(&s);
        assert!(r.contains("Sharecrab debug report") && r.contains("Windows:") && r.contains("Hotkeys:"), "{r}");
        for secret in ["SECRET-PUSH-TOKEN", "SECRET-IMGUR-ID", "SECRET-CATBOX-HASH", r"C:\Users\Someone\Private"] {
            assert!(!r.contains(secret), "{secret} leaked");
        }
    }
}
