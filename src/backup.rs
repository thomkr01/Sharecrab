//! Export/Import puts settings and history in one backup file for another PC.

use crate::os::files;
use crate::savefile::{read_at_most, when_free, SHORT_WAIT};
use std::io::Write;
use std::path::Path;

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
    /// Lines of the history that couldn't be read.
    pub unread: usize,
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
    let (history, unread) = history_text.map(|t| crate::history::parse_all(&t)).unwrap_or_default();
    Ok(Some(Restored { settings: settings_text, history, unread }))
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
        // A line that nobody can read is told.
        std::fs::write(file("lines.jsonl"), format!("{line}\n{{\"id\": 2, \"ki\n")).unwrap();
        export("settings.json", "lines.jsonl").unwrap();
        let r = super::read(&to).unwrap().unwrap();
        assert_eq!((r.history.len(), r.unread), (1, 1));
        // One wrong byte in the history's part.
        let name = b"history.jsonl";
        let at = made.windows(name.len()).position(|w| w == name).unwrap() + name.len() + 4;
        let mut damaged = made.clone();
        damaged[at] ^= 0xFF;
        std::fs::write(&to, damaged).unwrap();
        assert!(super::read(&to).err().unwrap().contains("history"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
