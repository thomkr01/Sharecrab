//! What a crash, or the end of the power, left behind.

use super::InUse;
use crate::history::{self, Item, Kind};
use crate::naming;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Working files that were left behind (by a crash, for one), once they're a week old. Only those
/// with Sharecrab's own names for them: captures can be in this place too. (The short videos that try
/// an encoder are done in seconds, so those go sooner, and half a video can be large.)
/// `needed`: those that are still used. On Linux no one else empties this folder, so captures that weren't to be saved and packages of folders go too.
pub fn clean_working_files(temp: &Path, needed: &[PathBuf]) {
    if cfg!(target_os = "linux") {
        let history = std::fs::read(history::path()).unwrap_or_default();
        clean_unsaved(&temp.join("Sharecrab"), &history::parse(&String::from_utf8_lossy(&history)));
    }
    use crate::mf::TRIED;
    let week = Duration::from_secs(7 * 24 * 3600);
    let names: [(PathBuf, &[(&str, &str)]); 2] =
        [(temp.to_path_buf(), &[("sharecrab-gif-", ".tmp"), ("Sharecrab-uninstall-", ".exe"), ("Sharecrab clipboard ", ".png")]), (temp.join("Sharecrab"), &[("text_", ".txt"), ("sharecrab-", ".tmp")])];
    for (dir, names) in names {
        for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let ours = names.iter().any(|(start, end)| name.starts_with(start) && name.ends_with(end));
            let old = |by| f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > by));
            let tried = name.strip_prefix(TRIED.0).and_then(|n| n.strip_suffix(TRIED.1)).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            let half = dir == temp && name.starts_with(crate::imgtools::MADE);
            if needed.contains(&f.path()) {
                continue;
            }
            if ours && old(week) || half && old(week / 7) || tried && old(Duration::from_secs(60)) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
}

/// The folders for the captures of the last 31 days, the newest first. (Each month has one of its own, for one: what
/// broke off just before would stay in the last one.)
pub fn latest_folders(s: &crate::settings::Settings) -> Vec<PathBuf> {
    let (mut clock, now, root) = (naming::clock(), SystemTime::now(), s.screenshots_root());
    let mut folders: Vec<PathBuf> = (0..=31)
        .map(|days| now - Duration::from_secs(days * 24 * 3600))
        .map(|day| root.join(naming::expand_folder(&s.subfolder_pattern, Some((clock(day), 0)))))
        .collect();
    folders.dedup();
    folders
}

#[test]
fn half_files_go_after_the_month_has_changed() {
    let s = crate::settings::Settings { subfolder_pattern: "%y-%mo".into(), ..Default::default() };
    let month = |days: u64| {
        let day = naming::clock()(SystemTime::now() - Duration::from_secs(days * 24 * 3600));
        s.screenshots_root().join(format!("{:04}-{:02}", day.year, day.month))
    };
    let folders = latest_folders(&s);
    assert!(folders[0] == month(0) && folders.contains(&month(31)) && (2..=3).contains(&folders.len()), "{folders:?}");
}

/// Pictures that were only half saved when Sharecrab was ended (by the end of the power, for one), a day later:
/// what `write_whole` had until then, and `write_new`'s empty file of the same moment that holds the name.
pub fn clean_half_saved(dir: &Path) {
    let day = Duration::from_secs(24 * 3600);
    let files = || std::fs::read_dir(dir).into_iter().flatten().flatten().map(|f| (f.file_name().to_string_lossy().into_owned(), f));
    let time = |f: &std::fs::DirEntry| f.metadata().and_then(|m| m.modified()).ok();
    let mut from = Vec::new();
    for (name, f) in files() {
        let ours = name.strip_prefix("sharecrab-").and_then(|n| n.strip_suffix(".tmp")).is_some_and(|n| u64::from_str_radix(n, 16).is_ok());
        if !ours && name.ends_with(".png.tmp") && time(&f).is_some_and(|t| t.elapsed().is_ok_and(|e| e > day)) && crate::squeeze::left_behind(&f.path()) {
            let _ = std::fs::remove_file(f.path());
            continue;
        }
        if let Some(at) = time(&f).filter(|t| ours && t.elapsed().is_ok_and(|e| e > day)) {
            from.push(at);
            let _ = std::fs::remove_file(f.path());
        }
    }
    if from.is_empty() {
        return;
    }
    for (name, f) in files() {
        let empty = [".png", ".jpg", ".jpeg", ".webp"].iter().any(|e| name.ends_with(e)) && f.metadata().is_ok_and(|m| m.len() == 0);
        let same = |at: &SystemTime| time(&f).is_some_and(|t| t <= *at && at.duration_since(t).is_ok_and(|e| e < Duration::from_secs(60)));
        if empty && from.iter().any(same) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Captures and packages of folders in the working folder that are a week old. Not one that was changed since: the person saved it there.
pub(super) fn clean_unsaved(dir: &Path, items: &[Item]) {
    const WEEK: u64 = 7 * 24 * 3600;
    // (Uploaded once more, a capture has another line, without a size. That one doesn't tell when it was taken.)
    let made = |i: &&Item| i.kind == Kind::Image && i.width > 0 || i.source == crate::extras::PACKED;
    for i in items.iter().filter(made).filter(|i| i.unix + WEEK < naming::unix_time()) {
        let file = Path::new(&i.path);
        // (Each has its line right after it was written, in whole seconds.)
        let as_taken = || file.metadata().and_then(|m| m.modified()).is_ok_and(|t| t <= std::time::UNIX_EPOCH + std::time::Duration::from_secs(i.unix + 2));
        if file.parent() == Some(dir) && as_taken() {
            if let Some(_alone) = InUse::alone(file) {
                let _ = std::fs::remove_file(file);
            }
        }
    }
}
