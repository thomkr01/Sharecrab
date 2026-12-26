//! Settings safety: every save keeps the previous good copy in Backup\,
//! plus one copy per week (named "settings-2026-11-W48.json"); old weekly copies
//! are kept unless clean-up is on (then the newest 10 stay). Export/Import puts settings and
//! history in one backup file for another PC.

use crate::sys::files;
use crate::savefile::{read_at_most, when_free, SHORT_WAIT};
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn dir() -> PathBuf {
    crate::settings::data_dir().join("Backup")
}

/// ISO week number, for the weekly backups (2026-11-23 → 48).
pub fn iso_week(y: u32, m: u32, d: u32) -> u32 {
    let leap = |y: u32| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    const CUM: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let ordinal = |y: u32, m: u32, d: u32| CUM[(m - 1) as usize] + d + if m > 2 && leap(y) { 1 } else { 0 };
    // Monday = 1 … Sunday = 7 (Sakamoto).
    let weekday = |y: u32, m: u32, d: u32| {
        const T: [u32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let y = if m < 3 { y - 1 } else { y };
        let w = (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d) % 7; // 0 = Sunday
        if w == 0 { 7 } else { w }
    };
    let weeks_in = |y: u32| {
        let p = |y: u32| (y + y / 4 - y / 100 + y / 400) % 7;
        if p(y) == 4 || p(y - 1) == 3 { 53 } else { 52 }
    };
    let w = (ordinal(y, m, d) as i32 - weekday(y, m, d) as i32 + 10) / 7;
    if w < 1 {
        weeks_in(y - 1)
    } else if w as u32 > weeks_in(y) {
        1
    } else {
        w as u32
    }
}

fn weekly_name(stem: &str, ext: &str) -> String {
    let t = crate::naming::now();
    format!("{stem}-{:04}-{:02}-W{:02}.{ext}", t.year, t.month, iso_week(t.year, t.month, t.day))
}

/// Before a file is replaced: keep the current one as the last good copy, and once a week as a
/// dated copy. `keep` = Some(n) removes all but the newest n dated copies of that file.
pub fn before_save(file: &Path, keep: Option<usize>) {
    if !file.is_file() {
        return;
    }
    let d = file.with_file_name("Backup");
    let _ = std::fs::create_dir_all(&d);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // (Whole or not at all: on a full drive the copy from before stays.)
    let copy = |to: &Path| std::fs::read(file).and_then(|bytes| crate::savefile::write_whole(to, &bytes));
    let _ = copy(&d.join(&name));
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = file.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let weekly = d.join(weekly_name(&stem, &ext));
    if !weekly.exists() {
        let _ = copy(&weekly);
    }
    if let Some(n) = keep {
        let prefix = format!("{stem}-");
        let mut dated: Vec<PathBuf> = std::fs::read_dir(&d)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.file_name()
                            .map(|f| {
                                let f = f.to_string_lossy();
                                f.starts_with(&prefix) && f.contains("-W") && f.ends_with(&format!(".{ext}"))
                            })
                            .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        dated.sort(); // the names sort by date
        while dated.len() > n.max(1) {
            let _ = std::fs::remove_file(dated.remove(0));
        }
    }
}

/// The last good copy of `file`, for when it can't be read itself.
pub fn last_good(file: &Path) -> Option<String> {
    std::fs::read_to_string(file.with_file_name("Backup").join(file.file_name()?)).ok()
}

/// Keeps a copy of a file that couldn't be read, under another name in Backup. An empty one has nothing to keep.
pub fn set_aside(file: &Path) -> std::io::Result<Option<PathBuf>> {
    if std::fs::read(file)?.iter().all(|b| *b == 0) {
        return Ok(None);
    }
    let name = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let dir = file.with_file_name("Backup");
    std::fs::create_dir_all(&dir)?;
    let to = crate::naming::free_path(&dir, &format!("{} (not read)", name(file.file_stem())), &name(file.extension()));
    std::fs::copy(file, &to).map(|_| Some(to))
}

/// Were the settings or the history written? It's said when they weren't.
pub fn check(file: &Path, written: std::io::Result<()>) -> bool {
    written.map_err(|e| crate::faults::report_as(crate::faults::Code::Lists, format!("Couldn't save {}: {e}.", file.display()), e)).is_ok()
}

/// Write settings (and history) into one backup file. Returns what was written.
pub fn export(to: &Path, with_history: bool) -> Result<String, String> {
    export_from(&crate::settings::Settings::path(), with_history.then(crate::history::path).as_deref(), to)
}

fn export_from(settings: &Path, history: Option<&Path>, to: &Path) -> Result<String, String> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut parts = Vec::new();
    for (from, name, what) in [(Some(settings), "settings.json", "settings"), (history, "history.jsonl", "history")] {
        let Some(from) = from else { continue };
        // (Only one that isn't there is left out: a backup without a word about what it lacks is none.)
        let bytes = match when_free(SHORT_WAIT, files::used, || std::fs::read(from)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("the {what} can't be read: {e}")),
        };
        zip.start_file(name, opts).map_err(|e| e.to_string())?;
        zip.write_all(&bytes).map_err(|e| e.to_string())?;
        parts.push(what);
    }
    let made = zip.finish().map_err(|e| e.to_string())?.into_inner();
    // (An older backup of that name stays until this one is whole.)
    crate::savefile::write_whole(to, &made).map_err(|e| e.to_string())?;
    Ok(parts.join(" and "))
}

/// A small file can unpack to more than the memory holds.
pub const MOST_IN_A_PART: u64 = 256 << 20;

/// What a Sharecrab backup file holds.
pub struct Restored {
    /// The text of the file (see `Settings::restored`).
    pub settings: Option<String>,
    pub history: Vec<crate::history::Item>,
}

/// Read a Sharecrab backup. Returns None when the file isn't one (it may be a ShareX backup).
pub fn read(from: &Path) -> Result<Option<Restored>, String> {
    let file = std::fs::File::open(from).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("not a backup file: {e}"))?;
    let mut text = |name: &str, what: &str| -> Result<Option<String>, String> {
        let damaged = |e: String| format!("the {what} in it can't be read: {e}");
        let f = match zip.by_name(name) {
            Ok(f) => f,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(damaged(e.to_string())),
        };
        let bytes = read_at_most(f, MOST_IN_A_PART).map_err(|e| damaged(e.to_string()))?;
        // (A line of the history that is damaged doesn't take the others with it.)
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    };
    let settings_text = text("settings.json", "settings")?;
    let history_text = text("history.jsonl", "history")?;
    if settings_text.is_none() && history_text.is_none() {
        return Ok(None);
    }
    if let Some(t) = &settings_text {
        crate::settings::Settings::parse(t).map_err(|e| format!("the settings in it can't be read: {e}"))?;
    }
    let history = history_text
        .map(|t| crate::history::parse(&t))
        .unwrap_or_default();
    Ok(Some(Restored { settings: settings_text, history }))
}

#[cfg(test)]
mod tests {
    /// Export to a temporary file and read it back (only reads the real settings).
    #[test]
    fn export_round_trip() {
        if !crate::settings::Settings::path().is_file() {
            return;
        }
        let to = std::env::temp_dir().join(format!("sharecrab-backup-test-{}.zip", crate::naming::random_u64()));
        let what = super::export(&to, true).unwrap();
        assert!(what.contains("settings"));
        let r = super::read(&to).unwrap().expect("a Sharecrab backup");
        assert!(r.settings.is_some());
        let _ = std::fs::remove_file(&to);
    }

    /// A backup lacks nothing without a word, neither when it's made nor when it's read, and an older one stays
    /// until the new one is whole.
    #[test]
    fn a_backup_is_whole_or_an_error() {
        let dir = std::env::temp_dir().join(format!("sharecrab-backup-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(dir.join("closed")).unwrap();
        let file = |name: &str| dir.join(name);
        let line = serde_json::json!({"id": 1, "kind": crate::history::Kind::Image, "path": "a.png", "unix": 1, "width": 9}).to_string();
        std::fs::write(file("settings.json"), "{}").unwrap();
        std::fs::write(file("history.jsonl"), &line).unwrap();
        let to = file("backup.zip");
        let export = |settings: &str, history: &str| super::export_from(&file(settings), Some(&file(history)), &to);
        assert_eq!(export("settings.json", "none.jsonl").unwrap(), "settings");
        assert!(super::read(&to).unwrap().unwrap().history.is_empty());
        assert_eq!(export("settings.json", "history.jsonl").unwrap(), "settings and history");
        let made = std::fs::read(&to).unwrap();
        // (A folder can't be read as a file.)
        assert!(export("closed", "history.jsonl").is_err() && export("settings.json", "closed").is_err());
        assert_eq!(std::fs::read(&to).unwrap(), made);
        assert_eq!(super::read(&to).unwrap().unwrap().history.len(), 1);
        // One wrong byte in the history's part.
        let name = b"history.jsonl";
        let at = made.windows(name.len()).position(|w| w == name).unwrap() + name.len() + 4;
        let mut damaged = made.clone();
        damaged[at] ^= 0xFF;
        std::fs::write(&to, damaged).unwrap();
        assert!(super::read(&to).err().unwrap().contains("history"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn iso_weeks() {
        assert_eq!(super::iso_week(2026, 11, 23), 48);
        assert_eq!(super::iso_week(2026, 10, 23), 43);
        assert_eq!(super::iso_week(2026, 1, 1), 1);
        assert_eq!(super::iso_week(2021, 1, 3), 53);
        assert_eq!(super::iso_week(2024, 12, 30), 1);
    }
}
