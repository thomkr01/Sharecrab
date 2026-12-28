//! The copies in Backup: every save of the settings and the history keeps the previous good copy there,
//! plus one copy per week (named "settings-2026-11-W48.json"); old weekly copies
//! are kept, unless the clean-up is on: then only the newest ones.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// So many weekly copies stay, as the settings say. 0: all.
static WEEKS: AtomicUsize = AtomicUsize::new(0);

pub fn keep_weeks(most: Option<usize>) {
    WEEKS.store(most.unwrap_or(0), Ordering::Relaxed);
}

pub fn weeks_kept() -> Option<usize> {
    Some(WEEKS.load(Ordering::Relaxed)).filter(|n| *n > 0)
}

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
    format!("{stem}-{}.{ext}", week_of(t.year, t.month, t.day))
}

/// The week a day is in, with the year and the month of its Monday: the same for all its days, also when
/// a month ends in it.
fn week_of(y: u32, m: u32, d: u32) -> String {
    let day = crate::dates::days(y.into(), m.into(), d.into());
    let (year, month, _) = crate::dates::date(day - crate::dates::weekday(day) as i64);
    format!("{year:04}-{month:02}-W{:02}", iso_week(y, m, d))
}

/// Before a file is replaced: keep the current one as the last good copy, and once a week as a
/// dated copy. `keep` = Some(n) removes all but the newest n dated copies of that file.
pub fn before_save(file: &Path, keep: Option<usize>) {
    if let Ok(bytes) = std::fs::read(file) {
        let _ = self::keep(file, &bytes, keep, crate::savefile::write_whole);
    }
}

/// The same with what the file held. Whether the last good copy is written.
/// `write` is one of `savefile`'s, that write a file whole or not at all: on a full drive the copy from before stays.
pub fn keep(file: &Path, bytes: &[u8], keep: Option<usize>, write: fn(&Path, &[u8]) -> std::io::Result<()>) -> std::io::Result<()> {
    let d = file.with_file_name("Backup");
    let _ = std::fs::create_dir_all(&d);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let written = write(&d.join(&name), bytes);
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = file.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let weekly = d.join(weekly_name(&stem, &ext));
    if !weekly.exists() {
        let _ = write(&weekly, bytes);
    }
    if let Some(n) = keep {
        // (Only those whose whole name was made here.)
        let own = |copy: &PathBuf| {
            let name = copy.file_stem().unwrap_or_default().to_string_lossy();
            let week = name.strip_prefix(&*stem).unwrap_or_default().as_bytes();
            week.len() == 12 && week.iter().zip(b"-0000-00-W00").all(|(c, like)| if *like == b'0' { c.is_ascii_digit() } else { c == like })
        };
        let mut dated: Vec<_> = dated(file).unwrap_or_default().into_iter().filter(own).collect();
        // (Later ones are from a time when the clock was wrong, or it is now: they count when their week has come.)
        if let Some(now) = dated.iter().position(|copy| *copy == weekly) {
            dated.truncate(now + 1);
        }
        while dated.len() > n.max(1) {
            let _ = std::fs::remove_file(dated.remove(0));
        }
    }
    written
}

/// The dated copies of `file`, the oldest first.
pub fn dated(file: &Path) -> std::io::Result<Vec<PathBuf>> {
    let part = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let (start, end) = (part(file.file_stem()) + "-", format!(".{}", part(file.extension())));
    let is_dated = |f: &str| f.starts_with(&start) && f.contains("-W") && f.ends_with(&end);
    let folder = match std::fs::read_dir(file.with_file_name("Backup")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        folder => folder?,
    };
    let all = folder.map(|e| e.map(|e| e.path())).collect::<std::io::Result<Vec<_>>>()?;
    let mut dated: Vec<PathBuf> = all.into_iter().filter(|p| is_dated(&part(p.file_name()))).collect();
    // The names sort by date, but for a week that lies in two years: January can begin in week 53, and December end in week 1.
    dated.sort_by_cached_key(|p| part(p.file_name()).replace("-01-W5", "-01-W-5").replace("-12-W01", "-12-W~"));
    Ok(dated)
}

/// Where the last good copy of `file` is.
pub fn of(file: &Path) -> PathBuf {
    file.with_file_name("Backup").join(file.file_name().unwrap_or_default())
}

/// The last good copy of `file`, for when it can't be read itself.
pub fn last_good(file: &Path) -> Option<String> {
    std::fs::read_to_string(of(file)).ok()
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
    fn a_week_in_two_years_is_in_its_place() {
        let dir = std::env::temp_dir().join(format!("sharecrab-weeks-{:x}", crate::naming::random_u64()));
        let weeks = ["2026-12-W53", "2027-01-W53", "2027-01-W01", "2027-01-W04", "2029-12-W52", "2029-12-W01", "2030-01-W01"];
        std::fs::create_dir_all(dir.join("Backup")).unwrap();
        weeks.iter().for_each(|w| std::fs::write(dir.join(format!("Backup/settings-{w}.json")), "").unwrap());
        let found = super::dated(&dir.join("settings.json")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(found.iter().map(|p| p.file_stem().unwrap().to_str().unwrap()).eq(weeks.iter().map(|w| format!("settings-{w}"))), "{found:?}");
    }

    #[test]
    fn a_clean_up_takes_only_old_copies_made_here() {
        let dir = std::env::temp_dir().join(format!("sharecrab-weeks-{:x}", crate::naming::random_u64()));
        let backup = dir.join("Backup");
        std::fs::create_dir_all(&backup).unwrap();
        let own = ["history-2020-01-W01.jsonl", "history-2020-01-W02.jsonl", "history-2020-01-W03.jsonl"];
        let others = ["history-2019-01-W01 (2).jsonl", "history-2019-WEEK.jsonl", "history-2019-01-W01.json", "settings-2019-01-W01.json", "history.jsonl"];
        own.iter().chain(&others).for_each(|f| std::fs::write(backup.join(f), "x").unwrap());
        let there = |f: &str| backup.join(f).exists();
        let keep = |most| super::keep(&dir.join("history.jsonl"), b"now", most, crate::savefile::write_whole).unwrap();
        keep(None);
        assert!(own.iter().all(|f| there(f)));
        // (The one of this week is made too.)
        keep(Some(2));
        assert_eq!(own.map(there), [false, false, true]);
        assert!(others.iter().all(|f| there(f)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_week_has_one_name() {
        for (first, last, name) in [((2026, 11, 30), (2026, 12, 6), "2026-11-W49"), ((2026, 12, 28), (2027, 1, 3), "2026-12-W53"), ((2029, 12, 31), (2030, 1, 6), "2029-12-W01")] {
            for (y, m, d) in [first, last] {
                assert_eq!(super::week_of(y, m, d), name);
            }
        }
    }

    #[test]
    fn iso_weeks() {
        assert_eq!(super::iso_week(2026, 11, 23), 48);
        assert_eq!(super::iso_week(2026, 10, 23), 43);
        assert_eq!(super::iso_week(2026, 1, 1), 1);
        assert_eq!(super::iso_week(2021, 1, 3), 53);
        assert_eq!(super::iso_week(2024, 12, 30), 1);
    }

    #[test]
    fn a_copy_of_the_future_goes_first() {
        let dir = std::env::temp_dir().join(format!("sharecrab-future-{:x}", crate::naming::random_u64()));
        let backup = dir.join("Backup");
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(backup.join("history-2099-01-W01.jsonl"), "x").unwrap();
        super::keep(&dir.join("history.jsonl"), b"now", Some(1), crate::savefile::write_whole).unwrap();
        let there = backup.join(super::weekly_name("history", "jsonl")).exists();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(there);
    }
}
