//! File name patterns such as `%pn_%ra{10}` (see MECHANICS.md).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const RANDOM_CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

pub use crate::os::{pc::{clock, now}, Stamp};

pub fn unix_time() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

static SEED: AtomicU64 = AtomicU64::new(0);

pub fn random_u64() -> u64 {
    // xorshift64*
    let next = |mut s: u64| {
        if s == 0 {
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x9E3779B97F4A7C15);
            s = t ^ (std::process::id() as u64).rotate_left(32) ^ 0x9E3779B97F4A7C15;
        }
        s ^= s >> 12;
        s ^= s << 25;
        s ^ (s >> 27)
    };
    // (Taken and put back in one step: else two threads can get the same number.)
    let mut s = SEED.load(Ordering::Relaxed);
    loop {
        let n = next(s);
        match SEED.compare_exchange_weak(s, n, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return n.wrapping_mul(0x2545F4914F6CDD1D),
            Err(now) => s = now,
        }
    }
}

fn random_from(set: &[u8], n: usize) -> String {
    (0..n)
        .map(|_| set[(random_u64() % set.len() as u64) as usize] as char)
        .collect()
}

#[derive(Default, Clone)]
pub struct NameInfo {
    pub process: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// When it was taken: it can be saved later. None: now.
    pub at: Option<Taken>,
    /// The picture was changed in the editor since.
    pub edited: bool,
}

impl NameInfo {
    /// The window's program and title, for the search. The title can hold what was covered in the
    /// picture, so an edited one goes without it.
    pub fn window(&self) -> String {
        let title = if self.edited { "" } else { &self.title };
        format!("{} {title}", self.process).trim().to_string()
    }
}

/// On the clock, and in seconds since 1970.
pub type Taken = (Stamp, u64);

pub fn taken_now() -> Taken {
    (now(), unix_time())
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December",
];

/// Expand a name pattern. Supported: %y %yy %mo %mon %d %h %mi %s %ms %pm %unix
/// %ra{n} %rn{n} %rx{n} %pn %t %width %height %un %cn %i
/// Longest file name before the extension (NamePatternMaxLength, MECHANICS.md).
pub const MAX_NAME_LENGTH: usize = 100;
/// Its longest in bytes: Linux takes 255, with the extension and what else is added.
const MAX_NAME_BYTES: usize = 200;
/// Longest window title used by %t (NamePatternMaxTitleLength).
pub const MAX_TITLE_LENGTH: usize = 50;

/// NameParser.SanitizeInput: trim, spaces become underscores, invalid file-name characters removed.
pub fn sanitize_input(s: &str) -> String {
    remove_invalid(&s.trim().replace(' ', "_"))
}

fn remove_invalid(s: &str) -> String {
    s.trim()
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && !c.is_control())
        .collect()
}

/// `%i`, the number that goes up with each file, is in it.
pub fn has_number(pattern: &str) -> bool {
    pattern.contains("%i")
}

pub fn expand(pattern: &str, info: &NameInfo, counter: u64) -> String {
    sanitize(&filled(pattern, info, counter))
}

fn filled(pattern: &str, info: &NameInfo, counter: u64) -> String {
    let (t, unix) = info.at.unwrap_or_else(taken_now);
    let process = sanitize_input(&info.process);
    let title: String = sanitize_input(&info.title).chars().take(MAX_TITLE_LENGTH).collect();
    let mut out = String::new();
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    let rest = |i: usize| -> String { chars[i..].iter().collect() };
    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let r = rest(i + 1);
        // Longest tokens first.
        let tokens: [(&str, Box<dyn Fn(Option<usize>) -> String>); 20] = [
            ("height", Box::new(|_| info.height.to_string())),
            ("width", Box::new(|_| info.width.to_string())),
            ("unix", Box::new(|_| unix.to_string())),
            ("mon", Box::new(|_| MONTHS[(t.month.max(1) - 1) as usize % 12].to_string())),
            ("ms", Box::new(|_| format!("{:03}", t.millis))),
            ("mi", Box::new(|_| format!("{:02}", t.minute))),
            ("mo", Box::new(|_| format!("{:02}", t.month))),
            ("yy", Box::new(|_| format!("{:02}", t.year % 100))),
            ("ra", Box::new(|n| random_from(RANDOM_CHARS, n.unwrap_or(1)))),
            ("rn", Box::new(|n| random_from(b"0123456789", n.unwrap_or(1)))),
            ("rx", Box::new(|n| random_from(b"0123456789abcdef", n.unwrap_or(1)))),
            ("pn", Box::new(|_| process.clone())),
            ("pm", Box::new(|_| if t.hour < 12 { "AM".into() } else { "PM".into() })),
            ("un", Box::new(|_| std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default())),
            ("cn", Box::new(|_| std::env::var("COMPUTERNAME").unwrap_or_default())),
            ("y", Box::new(|_| format!("{:04}", t.year))),
            ("d", Box::new(|_| format!("{:02}", t.day))),
            ("h", Box::new(|_| format!("{:02}", t.hour))),
            ("s", Box::new(|_| format!("{:02}", t.second))),
            ("t", Box::new(|_| title.clone())),
        ];
        let mut matched = false;
        for (name, f) in tokens.iter() {
            if r.starts_with(name) {
                let mut consumed = 1 + name.chars().count();
                let mut arg = None;
                let after: String = chars[i + consumed..].iter().collect();
                if after.starts_with('{') {
                    if let Some(end) = after.find('}') {
                        if let Ok(n) = after[1..end].parse::<usize>() {
                            arg = Some(n.min(256));
                            consumed += after[..=end].chars().count();
                        }
                    }
                }
                out += &f(arg);
                i += consumed;
                // No program: what parts it from the rest goes too.
                if *name == "pn" && process.is_empty() && chars.get(i).is_some_and(|c| ['_', '-', ' '].contains(c)) {
                    i += 1;
                } else if *name == "pn" && process.is_empty() && i == chars.len() && out.ends_with(['_', '-', ' ']) {
                    out.pop();
                }
                matched = true;
                break;
            }
        }
        if !matched {
            if r.starts_with('i') {
                out += &counter.to_string();
                i += 2;
            } else {
                out.push('%');
                i += 1;
            }
        }
    }
    out
}

/// Make text safe as a file name: invalid characters are removed (SanitizeFileName with ""),
/// then the name is cut to MAX_NAME_LENGTH characters and MAX_NAME_BYTES. A file has to have a name: a random one when
/// nothing is left.
pub fn sanitize(s: &str) -> String {
    let cleaned = cleaned(s);
    if cleaned.is_empty() { random_from(RANDOM_CHARS, 10) } else { cleaned }
}

fn cleaned(s: &str) -> String {
    let mut cleaned: String = remove_invalid(s).chars().take(MAX_NAME_LENGTH).collect();
    cleaned.truncate(cleaned.floor_char_boundary(MAX_NAME_BYTES));
    cleaned.trim().trim_end_matches('.').to_string()
}

/// Subfolder names may contain `/` to make nested folders. One that comes to nothing is no folder.
/// `at`: as in `NameInfo`.
pub fn expand_folder(pattern: &str, at: Option<Taken>) -> String {
    let info = NameInfo { at, ..Default::default() };
    pattern
        .split(['/', '\\'])
        .map(|part| cleaned(&filled(part, &info, 0)))
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(std::path::MAIN_SEPARATOR_STR)
}

/// `base`, what goes after it, and the ending, as a file in `dir`. A name that is longer than the
/// drive takes loses the end of `base`.
pub fn named(dir: &Path, base: &str, after: &str, ext: &str) -> PathBuf {
    let mut base = base.to_string();
    let dot = if ext.is_empty() { "" } else { "." };
    loop {
        let name = format!("{base}{after}{dot}{ext}");
        if crate::os::files::takes_name(dir, name.as_ref()) || base.pop().is_none() {
            return dir.join(name);
        }
    }
}

/// `base`, short enough for what a recording has beside it, such as "(desktop sound).wav".
pub fn with_room(dir: &Path, base: &str) -> String {
    let after = " (desktop sound) (99)";
    let file = named(dir, base, after, "webp");
    file.file_stem().and_then(|s| s.to_str()?.strip_suffix(after)).unwrap_or(base).into()
}

/// `file`, by a shorter name when its drive doesn't take the one it has.
pub fn fitting(file: &Path) -> PathBuf {
    let (dir, part) = (file.parent().unwrap_or(Path::new("")), |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned());
    match crate::os::files::takes_name(dir, file.file_name().unwrap_or_default()) {
        true => file.into(),
        false => named(dir, &part(file.file_stem()), "", &part(file.extension())),
    }
}

/// A file with this name, or with a number after it when that is taken.
pub fn free_path(dir: &Path, base: &str, ext: &str) -> PathBuf {
    free_with(dir, base, ext, |_| Vec::new())
}

/// The same for a file that others are made with: a name is free when `beside` it all of them are.
pub fn free_with(dir: &Path, base: &str, ext: &str, beside: impl Fn(&Path) -> Vec<PathBuf>) -> PathBuf {
    let (mut path, mut n) = (named(dir, base, "", ext), 1);
    while path.exists() || beside(&path).iter().any(|p| p.exists()) {
        path = named(dir, base, &format!(" ({n})"), ext);
        n += 1;
    }
    path
}

/// The name and the ending a download gets: the link's own when they are usable.
pub fn of_link(link: &str, content_type: &str) -> (String, String) {
    let path = link.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    let last = remove_invalid(path.rsplit('/').next().unwrap_or(""));
    let own = last.rsplit_once('.').filter(|(name, ext)| !name.is_empty() && (1..=20).contains(&ext.len()));
    if let Some((name, ext)) = own.filter(|_| path.matches('/').count() > 2) {
        return (name.chars().take(MAX_NAME_LENGTH).collect(), ext.into());
    }
    let ext = match content_type.split(';').next().unwrap_or("").trim() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/jxl" => "jxl",
        "image/heic" | "image/heif" => "heic",
        "video/mp4" => "mp4",
        "text/plain" => "txt",
        "text/html" => "html",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        _ => "bin",
    };
    ("download".into(), ext.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name as long as the drive takes has room for what goes after it, and keeps its ending.
    #[test]
    fn a_long_name_is_cut_to_what_the_drive_takes() {
        let dir = std::env::temp_dir().join(format!("sharecrab-names-{}", random_u64()));
        std::fs::create_dir(&dir).unwrap();
        let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        // (No more letters than a drive takes anywhere, and each is more than one byte.)
        let base = "\u{e9}\u{4e00}".repeat(200);
        let mut had = Vec::new();
        for after in 0..3 {
            let to = free_path(&dir, &base, "png");
            std::fs::write(&to, [after]).unwrap();
            assert!(name(&to).ends_with(".png") && !had.contains(&to), "{to:?}");
            had.push(to);
        }
        assert!(name(&had[1]).ends_with(" (1).png"));
        let room = with_room(&dir, &base);
        assert!(room.len() > 100 && base.starts_with(&room));
        std::fs::write(dir.join(format!("{room} (desktop sound) (12).wav")), "").unwrap();
        assert_eq!(with_room(&dir, "short"), "short");
        let edited = crate::imgtools::beside(&had[0], "edited", "png");
        std::fs::write(&edited, "").unwrap();
        assert!(name(&edited).ends_with(" (edited).png"));
        assert_eq!(name(&fitting(&dir.join("short.png"))), "short.png");
        std::fs::write(fitting(&dir.join(format!("{base}.png"))), "").unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_download_is_named_after_its_link() {
        let named = |link: &str, kind: &str| { let (name, ext) = of_link(link, kind); format!("{name}.{ext}") };
        assert_eq!(named("https://example.com/a/pic.jpg?w=1#x", "image/png"), "pic.jpg");
        assert_eq!(named("https://example.com", "text/html; charset=utf-8"), "download.html");
        assert_eq!(named("https://example.com/pics/", "image/webp"), "download.webp");
        // (The ending isn't cut off with the name.)
        assert_eq!(named(&format!("https://example.com/{}.jpg", "\u{4e00}".repeat(150)), ""), format!("{}.jpg", "\u{4e00}".repeat(100)));
        assert_eq!(named(&format!("https://example.com/v1.{}", "x".repeat(300)), "image/png"), "download.png");
    }

    /// Two threads that ask at the same time don't get the same number: names and ids are made of it.
    #[test]
    fn random_on_several_threads() {
        let all: Vec<u64> = std::thread::scope(|s| {
            let threads: Vec<_> = (0..8).map(|_| s.spawn(|| (0..10_000).map(|_| random_u64()).collect::<Vec<_>>())).collect();
            threads.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), all.len());
    }

    /// An edited picture's title can hold what was covered in it.
    #[test]
    fn a_window_for_the_search() {
        let info = NameInfo { process: "browser".into(), title: "A page ".into(), ..Default::default() };
        assert_eq!(info.window(), "browser A page");
        assert_eq!(NameInfo { edited: true, ..info }.window(), "browser");
        assert_eq!(NameInfo::default().window(), "");
    }

    #[test]
    fn random_names() {
        let n = expand("%ra{10}", &NameInfo::default(), 0);
        assert_eq!(n.len(), 10);
        assert!(n.bytes().all(|b| RANDOM_CHARS.contains(&b)));
        let info = NameInfo { process: "firefox".into(), ..Default::default() };
        let n = expand("%pn_%ra{10}", &info, 0);
        assert!(n.starts_with("firefox_"));
        assert_eq!(n.len(), 18);
        // Without a program, nothing is left of its place.
        for apart in ['_', '-', ' '] {
            assert_eq!(expand(&format!("%pn{apart}%ra{{10}}"), &NameInfo::default(), 0).len(), 10);
        }
        assert_eq!(expand("a_%pn", &NameInfo::default(), 0), "a");
        assert_eq!(expand("a_%pn_b", &NameInfo::default(), 0), "a_b");
        assert_eq!(expand("%y-%mo", &info, 0).len(), 7);
        // One that waited has the time it was taken at.
        let at = Some((Stamp { year: 2026, month: 3, day: 9, hour: 23, minute: 59, second: 58, millis: 7 }, 1773100798));
        assert_eq!(expand("%y-%mo-%d %h-%mi-%s %ms %unix", &NameInfo { at, ..Default::default() }, 0), "2026-03-09 23-59-58 007 1773100798");
        assert_eq!(expand_folder("%y/%mo", at), format!("2026{}03", std::path::MAIN_SEPARATOR));
        // No folder, and not one with a random name.
        for none in ["", " ", "/", "%pn", "..", "?/*"] {
            assert_eq!(expand_folder(none, at), "", "{none}");
        }
        assert_eq!(expand_folder("%pn/%mo/", at), "03");
        let info = NameInfo { title: "  My Doc: draft?  ".into(), ..Default::default() };
        assert_eq!(expand("%t", &info, 0), "My_Doc_draft");
        let long = NameInfo { title: "x".repeat(80), ..Default::default() };
        assert_eq!(expand("%t", &long, 0).len(), 50);
        assert_eq!(expand(&"a".repeat(150), &NameInfo::default(), 0).len(), 100);
        // A Japanese letter has three bytes.
        assert_eq!(expand(&"あ".repeat(90), &NameInfo::default(), 0), "あ".repeat(66));
    }
}

/// A recording doesn't write over the sounds of an earlier one whose video is gone.
#[test]
fn a_name_is_free_with_all_that_is_made_beside_it() {
    let dir = std::env::temp_dir().join(format!("sharecrab-beside-{:x}", random_u64()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("clip (microphone).wav"), b"an earlier one").unwrap();
    let wav = |p: &Path| vec![p.with_file_name(format!("{} (microphone).wav", p.file_stem().unwrap().to_string_lossy()))];
    assert_eq!(free_with(&dir, "clip", "mp4", wav), dir.join("clip (1).mp4"));
    std::fs::remove_dir_all(&dir).unwrap();
}
