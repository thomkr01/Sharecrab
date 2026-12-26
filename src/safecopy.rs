//! The copies in Backup: every save of the settings and the history keeps the previous good copy there,
//! plus one copy per week (named "settings-2026-11-W48.json"); old weekly copies
//! are kept unless clean-up is on (then the newest 10 stay).

use std::path::{Path, PathBuf};

pub fn dir() -> PathBuf {
    crate::folders::data_dir().join("Backup")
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
    if let Ok(bytes) = std::fs::read(file) {
        self::keep(file, &bytes, keep);
    }
}

/// The same with what the file held.
pub fn keep(file: &Path, bytes: &[u8], keep: Option<usize>) {
    let d = file.with_file_name("Backup");
    let _ = std::fs::create_dir_all(&d);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // (Whole or not at all: on a full drive the copy from before stays.)
    let copy = |to: &Path| crate::savefile::write_whole(to, bytes);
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

#[cfg(test)]
mod tests {
    #[test]
    fn iso_weeks() {
        assert_eq!(super::iso_week(2026, 11, 23), 48);
        assert_eq!(super::iso_week(2026, 10, 23), 43);
        assert_eq!(super::iso_week(2026, 1, 1), 1);
        assert_eq!(super::iso_week(2021, 1, 3), 53);
        assert_eq!(super::iso_week(2024, 12, 30), 1);
    }
}
