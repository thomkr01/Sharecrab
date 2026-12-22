//! History: one compact JSON line per item, newest at the end of the file.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Image,
    Video,
    Gif,
    File,
}

/// One line per item. Kept small: the shown time is made from `unix` when the line is read,
/// and empty or zero fields aren't written.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub kind: Kind,
    pub path: String,
    #[serde(default, skip_serializing)]
    pub time: String,
    pub unix: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "is_zero32")]
    pub width: u32,
    #[serde(default, skip_serializing_if = "is_zero32")]
    pub height: u32,
    #[serde(default, skip_serializing_if = "is_zero64")]
    pub bytes: u64,
    /// The uploads: (link, delete key), the newest last. The key is empty for one that can't be
    /// deleted; a single one of those is only in `url`. A key works like a password, so it never goes
    /// into the log.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uploads: Vec<(String, String)>,
}

fn is_zero32(v: &u32) -> bool {
    *v == 0
}

fn is_zero64(v: &u64) -> bool {
    *v == 0
}

impl Item {
    pub fn file_name(&self) -> String {
        std::path::Path::new(&self.path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.clone())
    }

    pub fn exists(&self) -> bool {
        std::path::Path::new(&self.path).exists()
    }

    /// Remember an upload: its link, and its delete key when it has one.
    pub fn uploaded(&mut self, url: String, key: Option<String>) {
        if self.uploads.is_empty() && !self.url.is_empty() {
            self.uploads.push((std::mem::take(&mut self.url), String::new()));
        }
        // A host can give the same file the same place again: that's one upload.
        let known = self.uploads.iter().find(|(l, _)| *l == url).map(|(_, k)| k.clone());
        let key = key.or(known).unwrap_or_default();
        self.uploads.retain(|(l, k)| *l != url && (key.is_empty() || *k != key));
        if !key.is_empty() || !self.uploads.is_empty() {
            self.uploads.push((url.clone(), key));
        }
        self.url = url;
    }

    /// Can one of its uploads be deleted?
    pub fn deletable(&self) -> bool {
        self.uploads.iter().any(|(_, k)| !k.is_empty())
    }

    /// An upload was deleted: its link goes, and an earlier one that's still online comes back.
    pub fn upload_gone(&mut self, key: &str) {
        self.uploads.retain(|(_, k)| k != key);
        if !self.uploads.iter().any(|(l, _)| *l == self.url) {
            self.url = self.uploads.last().map(|(l, _)| l.clone()).unwrap_or_default();
        }
    }
}

pub fn path() -> PathBuf {
    crate::settings::data_dir().join("history.jsonl")
}

/// Loads every item.
pub fn load() -> Vec<Item> {
    let Ok(bytes) = std::fs::read(path()) else {
        return Vec::new();
    };
    // One damaged line doesn't take the others with it.
    let text = String::from_utf8_lossy(&bytes);
    let items = parse(&text);
    // A file written before lines were kept small: write it again in the small form once.
    // Later lines replace earlier ones; tidy the file when many have piled up.
    if text.lines().count() > items.len() + 50 && !items.is_empty() || text.contains("\"time\":") && !items.is_empty() {
        rewrite(&items);
    }
    items
}

/// The items in a history file's text: later lines with the same id replace earlier ones,
/// and a line with an empty path removes the item.
pub fn parse(text: &str) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for line in text.lines() {
        if let Ok(mut item) = serde_json::from_str::<Item>(line) {
            if item.unix > 0 {
                item.time = local_time_text(std::time::UNIX_EPOCH + std::time::Duration::from_secs(item.unix));
            }
            if let Some(pos) = items.iter().position(|i| i.id == item.id) {
                if item.path.is_empty() {
                    items.remove(pos);
                } else {
                    items[pos] = item;
                }
            } else if !item.path.is_empty() {
                items.push(item);
            }
        }
    }
    items
}

pub fn append(item: &Item) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(line) = serde_json::to_string(item) {
        let written = std::fs::OpenOptions::new().create(true).append(true).open(&p).and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()));
        crate::backup::check(&p, written);
    }
}

/// Bring over the history of a run that had to use the temporary folder (Documents was on a drive
/// that wasn't there yet), once. The captures stay where they are.
pub fn take_over(from: &std::path::Path, to: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(from) else { return };
    if from == to {
        return;
    }
    let there = parse(&std::fs::read_to_string(to).unwrap_or_default());
    let new: String = parse(&text).iter().filter(|i| there.iter().all(|t| t.id != i.id)).filter_map(|i| serde_json::to_string(i).ok()).map(|l| l + "\n").collect();
    let added = std::fs::OpenOptions::new().create(true).append(true).open(to).and_then(|mut f| f.write_all(new.as_bytes()).and_then(|()| f.sync_all()));
    if added.is_ok() {
        // (Kept under another name: a line that can't be read isn't lost with it.)
        let _ = std::fs::rename(from, from.with_extension("jsonl.added"));
    }
}

/// Rewrite the whole file (used after deletes, keeps it compact).
pub fn rewrite(items: &[Item]) {
    let p = path();
    // Keep the previous history (and a weekly copy) in Backup\ before it's rewritten.
    crate::backup::before_save(&p, None);
    let mut text = String::new();
    for item in items {
        if let Ok(line) = serde_json::to_string(item) {
            text += &line;
            text.push('\n');
        }
    }
    crate::backup::check(&p, crate::tasks::write_whole(&p, text.as_bytes()));
}

/// First start: list captures made earlier with ShareX (Documents\ShareX\Screenshots, or its
/// custom folder) so switching over keeps them. Files are only listed, never moved.
pub fn import_previous() -> Vec<Item> {
    let Some(base) = crate::settings::documents_dirs().into_iter().map(|d| d.join("ShareX")).find(|d| d.is_dir()) else {
        return Vec::new();
    };
    let mut root = base.join("Screenshots");
    if let Ok(text) = std::fs::read_to_string(base.join("ApplicationConfig.json")) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) {
            let custom = v.get("UseCustomScreenshotsPath").and_then(|b| b.as_bool()).unwrap_or(false);
            if let Some(p) = v.get("CustomScreenshotsPath").and_then(|p| p.as_str()) {
                if custom && !p.is_empty() {
                    root = PathBuf::from(p);
                }
            }
        }
    }
    let mut files = Vec::new();
    collect(&root, 0, &mut files);
    let mut items: Vec<Item> = files
        .into_iter()
        .filter_map(|(p, len, modified)| {
            let ext = p.extension()?.to_str()?.to_ascii_lowercase();
            let kind = match ext.as_str() {
                "png" | "jpg" | "jpeg" | "webp" | "bmp" => Kind::Image,
                "gif" => Kind::Gif,
                "mp4" | "webm" | "mkv" => Kind::Video,
                _ => return None,
            };
            let unix = modified
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            Some(Item {
                id: (unix << 20) | (crate::naming::random_u64() & 0xFFFFF),
                kind,
                path: p.to_string_lossy().into_owned(),
                time: local_time_text(modified),
                unix,
                url: String::new(),
                uploads: Vec::new(),
                source: "Imported".into(),
                width: 0,
                height: 0,
                bytes: len,
            })
        })
        .collect();
    items.sort_by_key(|i| std::cmp::Reverse(i.unix));
    items.truncate(5000);
    items
}

fn collect(dir: &std::path::Path, depth: u32, out: &mut Vec<(PathBuf, u64, std::time::SystemTime)>) {
    if depth > 3 || out.len() > 20000 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let Ok(md) = e.metadata() else {
            continue;
        };
        if md.is_dir() {
            collect(&e.path(), depth + 1, out);
        } else if md.is_file() {
            out.push((e.path(), md.len(), md.modified().unwrap_or(std::time::UNIX_EPOCH)));
        }
    }
}

/// Approximate local time text for an imported file (uses the current UTC offset).
pub fn local_time_text(t: std::time::SystemTime) -> String {
    let now_local = crate::naming::now();
    let now_unix = crate::naming::unix_time() as i64;
    let file_unix = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    // Offset between local clock and UTC, rounded to 15 minutes.
    let local_secs_today = (now_local.hour * 3600 + now_local.minute * 60 + now_local.second) as i64;
    let mut off = local_secs_today - now_unix.rem_euclid(86400);
    if off > 43200 {
        off -= 86400;
    } else if off < -43200 {
        off += 86400;
    }
    off = (off as f64 / 900.0).round() as i64 * 900;
    let secs = file_unix + off;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

pub fn new_id() -> u64 {
    (crate::naming::unix_time() << 20) | (crate::naming::random_u64() & 0xFFFFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_without_documents_is_added_once() {
        let dir = std::env::temp_dir().join(format!("sharecrab-history-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("temp.jsonl"), dir.join("own.jsonl"));
        let line = |id: u32| format!("{{\"id\":{id},\"kind\":\"Image\",\"path\":\"C:/x/{id}.png\",\"unix\":1}}\n");
        std::fs::write(&from, line(2) + &line(3)).unwrap();
        std::fs::write(&to, line(1) + &line(2)).unwrap();
        take_over(&to, &to);
        for _ in 0..2 {
            take_over(&from, &to);
            let ids: Vec<_> = parse(&std::fs::read_to_string(&to).unwrap()).iter().map(|i| i.id).collect();
            assert_eq!(ids, [1, 2, 3]);
        }
        assert!(!from.exists() && dir.join("temp.jsonl.added").is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn uploads_and_their_keys() {
        // A line from before there were delete keys still reads, and is written as it was.
        let old = r#"{"id":1,"kind":"Image","path":"a.png","unix":5,"url":"https://x.test/old"}"#;
        let mut it: Item = serde_json::from_str(old).unwrap();
        assert!(it.uploads.is_empty());
        assert_eq!(serde_json::to_string(&it).unwrap(), old);
        it.uploaded("https://x.test/1".into(), Some("imgur:one".into()));
        it.uploaded("https://x.test/2".into(), Some("imgur:two".into()));
        // The file's last line for an item counts, also from a backup.
        let mut it = parse(&format!("{old}\n{}", serde_json::to_string(&it).unwrap())).remove(0);
        assert_eq!(it.uploads.len(), 3);
        it.upload_gone("imgur:two");
        assert_eq!((it.url.as_str(), it.uploads.len()), ("https://x.test/1", 2));
        // The newest upload can't be deleted: its link stays when an earlier one goes.
        it.uploaded("https://x.test/3".into(), None);
        it.upload_gone("imgur:one");
        assert_eq!((it.url.as_str(), it.uploads.len(), it.deletable()), ("https://x.test/3", 2, false));
        // The old one that can't be deleted comes back when a newer one goes.
        let mut it: Item = serde_json::from_str(old).unwrap();
        it.uploaded("https://x.test/1".into(), Some("imgur:one".into()));
        it.upload_gone("imgur:one");
        assert_eq!(it.url, "https://x.test/old");
        // The same place twice is one upload, and keeps its key.
        let mut it: Item = serde_json::from_str(old).unwrap();
        it.url.clear();
        it.uploaded("https://x.test/1".into(), Some("catbox:a".into()));
        it.uploaded("https://x.test/short".into(), Some("catbox:a".into()));
        it.uploaded("https://x.test/short".into(), None);
        assert_eq!(it.uploads, [("https://x.test/short".to_string(), "catbox:a".to_string())]);
        it.upload_gone("catbox:a");
        assert!(it.url.is_empty() && it.uploads.is_empty());
        // One that can't be deleted needs no more than its link.
        it.uploaded("https://x.test/1".into(), None);
        assert!(it.url == "https://x.test/1" && it.uploads.is_empty());
    }
}
