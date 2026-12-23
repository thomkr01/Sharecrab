//! Sharecrab's own log, kept on this PC only: one file a month in Documents\Sharecrab\Logs, a line per event in
//! the form "YYYY-MM-DD HH:MM:SS.mmm - what happened". It holds how Sharecrab started (version,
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
    let text = format!("{}.{ms:03} - {}\r\n", crate::naming::now().text(), without_names(msg).replace(['\r', '\n'], " "));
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

/// A file's full path becomes its ending, "*.png": the name can hold a program's name or a window's
/// title. Folders stay, and Sharecrab's source files, which a crash names.
fn without_names(msg: &str) -> String {
    let (mut out, mut rest) = (String::new(), msg);
    while let Some((at, head)) = path_start(rest) {
        let path = &rest[at..];
        // Names have spaces too, so it's not clear where one ends: the last ending before a character
        // that no name can have.
        let most = path[head..].find(['"', '<', '>', '|', '?', '*', ':', '\n']).map_or(path.len(), |n| n + head);
        let ending = path[..most].rmatch_indices('.').find_map(|(dot, _)| {
            let ext = &path[dot + 1..most];
            let ext = &ext[..ext.find(|c: char| !c.is_alphanumeric()).unwrap_or(ext.len())];
            let folder = path[dot + 1 + ext.len()..].starts_with(['\\', '/']);
            (ext.starts_with(char::is_alphabetic) && !folder).then_some((dot, ext))
        });
        out += &rest[..at];
        rest = match ending {
            Some((dot, ext)) if ext != "rs" => {
                out += "*.";
                out += ext;
                &path[dot + 1 + ext.len()..]
            }
            _ => {
                out += &path[..head];
                &path[head..]
            }
        };
    }
    out + rest
}

/// Where the first full path begins, and how long its beginning is (C:\, or \\ in a network, also
/// written //; / on Linux). Web addresses have // too, after a colon.
fn path_start(text: &str) -> Option<(usize, usize)> {
    let b = text.as_bytes();
    let slash = |i: usize| matches!(b.get(i), Some(b'\\' | b'/'));
    (0..b.len()).find_map(|i| {
        let drive = b[i].is_ascii_alphabetic() && b.get(i + 1) == Some(&b':') && slash(i + 2) && (i == 0 || !b[i - 1].is_ascii_alphanumeric());
        let network = slash(i) && b.get(i + 1) == Some(&b[i]) && (i == 0 || b[i - 1] != b':');
        // (\\?\ comes first in a long path.)
        let head = if b[i..].starts_with(br"\\?\") { 4 } else { 2 };
        let root = cfg!(not(windows)) && b[i] == b'/' && (i == 0 || !matches!(b[i - 1], b':' | b'/' | b'.') && !b[i - 1].is_ascii_alphanumeric());
        if drive {
            Some((i, 3))
        } else if network {
            Some((i, head))
        } else {
            root.then_some((i, 1))
        }
    })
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
    let _ = writeln!(o, "Installed copy: {}", if crate::install::is_installed_copy() { "yes" } else { "no (run from elsewhere)" });
    let _ = writeln!(o, "{}: {}", if cfg!(windows) { "Windows" } else { "System" }, system_name());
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
    let _ = writeln!(o, "  Recording: {}, {} fps, auto bitrate {}, exact copy {}, desktop sound {}, microphone {}, webcam {}", crate::settings::codec_label(&s.video_codec), s.record_fps, s.auto_bitrate, s.exact_copy, s.record_desktop_audio, !s.record_mic.is_empty(), s.webcam);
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
        // (Lines of an earlier version have the names still.)
        let _ = writeln!(o, "  {}", without_names(&l));
    }
    o
}

pub use crate::sys::pc::name as system_name;

#[cfg(test)]
mod report_tests {
    #[test]
    fn names_of_files_stay_out() {
        for (line, kept) in [
            (r"Region saved: C:\Users\me\Pictures\2026-12\firefox_aB3dE5fG7h.png", "Region saved: *.png"),
            (r"Error: Couldn't save D:\My shots\My bank v1.2 (3).png: Access is denied. (os error 5).", "Error: Couldn't save *.png: Access is denied. (os error 5)."),
            (r"Command line: C:\Program Files\Sharecrab\Sharecrab.exe --edit D:\a b\word_x.jpg /tray", "Command line: *.exe --edit *.jpg /tray"),
            (r#""C:\a\Sharecrab.exe" "\\nas\shots\word_x.mp4""#, r#""*.exe" "*.mp4""#),
            (r"\\?\C:\a\word_x.webp", r"\\?\*.webp"),
            (r"Region saved: \\?\UNC\nas\shots\word_x.png", "Region saved: *.png"),
            (r"Region saved: //nas/shots\2026-12\word_x.png", "Region saved: *.png"),
            (r"Personal path: C:\Users\me\Documents\Sharecrab", r"Personal path: C:\Users\me\Documents\Sharecrab"),
            (r"The drive of D:\my.shots\2026-12 is full. There's no room.", r"The drive of D:\my.shots\2026-12 is full. There's no room."),
            ("Upload completed: https://files.catbox.moe/abc.png", "Upload completed: https://files.catbox.moe/abc.png"),
            (r"CRASH in thread 'main' at C:\src\ui.rs:12: no", r"CRASH in thread 'main' at C:\src\ui.rs:12: no"),
            ("Skjermbilde lagret: C:/bilder/\u{e6}\u{f8}\u{e5}/\u{e5}pen_x.png \u{2026}", "Skjermbilde lagret: *.png \u{2026}"),
        ] {
            assert_eq!(super::without_names(line), kept);
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn names_of_files_stay_out_here_too() {
        for (line, kept) in [
            ("Region saved: /home/me/Pictures/2026-12/firefox_aB3.png", "Region saved: *.png"),
            ("Command line: /home/me/.local/bin/sharecrab --edit \"/data/a b/word_x.jpg\"", "Command line: /home/me/.local/bin/sharecrab --edit \"*.jpg\""),
            ("Upload completed: https://files.catbox.moe/abc.png", "Upload completed: https://files.catbox.moe/abc.png"),
            ("Personal path: /home/me/.local/share/sharecrab", "Personal path: /home/me/.local/share/sharecrab"),
        ] {
            assert_eq!(super::without_names(line), kept);
        }
    }

    /// The debug report says what matters and keeps secrets and folders out.
    #[test]
    fn report_keeps_secrets_out() {
        let mut s = crate::settings::Settings::default();
        s.pushbullet_token = "SECRET-PUSH-TOKEN".into();
        s.imgur_client_id = "SECRET-IMGUR-ID".into();
        s.catbox_userhash = "SECRET-CATBOX-HASH".into();
        s.screenshots_folder = r"C:\Users\Someone\Private".into();
        let r = super::report(&s);
        assert!(r.contains("Sharecrab debug report") && r.contains(if cfg!(windows) { "Windows:" } else { "System:" }) && r.contains("Hotkeys:"), "{r}");
        for secret in ["SECRET-PUSH-TOKEN", "SECRET-IMGUR-ID", "SECRET-CATBOX-HASH", r"C:\Users\Someone\Private"] {
            assert!(!r.contains(secret), "{secret} leaked");
        }
    }
}
