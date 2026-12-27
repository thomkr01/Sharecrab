//! ShareX's list of what it captured and uploaded.

use crate::history::{Item, Kind};
use std::path::Path;

/// What Sharecrab reads of each entry.
const FIELDS: [&str; 7] = ["FilePath", "DateTime", "Type", "URL", "ShortenedURL", "Tags", "DeletionURL"];

/// The rows of ShareX's History table (`FIELDS`) in Id order, read by Sharecrab's own SQLite reader (plain Rust; ShareX's file is only read).
pub(crate) fn history_rows(db: &[u8]) -> Result<Vec<[String; 7]>, String> {
    let db = crate::sqlite_read::Db::open(db)?;
    let t = db.table("History")?;
    let col = |name: &str| t.columns.iter().position(|c| c.eq_ignore_ascii_case(name));
    let want = FIELDS.map(col);
    let id = col("Id");
    let mut rows = db.read(&t)?;
    // In Id order (the row order already, when Id is the row id).
    if let Some(i) = id.filter(|i| Some(*i) != t.rowid_column) {
        rows.sort_by_key(|r| match r.get(i) {
            Some(crate::sqlite_read::Value::Int(v)) => *v,
            _ => i64::MAX,
        });
    }
    Ok(rows.into_iter().map(|r| want.map(|c| c.and_then(|c| r.get(c)).map(|v| v.text()).unwrap_or_default())).collect())
}

/// The same of a History.json, which ShareX before 18 has: entries with commas between them, and
/// no brackets around them. One that a crash cut off is passed over.
fn json_rows(file: &[u8]) -> Result<Vec<[String; 7]>, String> {
    let text = String::from_utf8_lossy(file.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(file));
    let mut rest = text.as_ref();
    let (mut rows, mut broken) = (Vec::new(), false);
    while let Some(next) = rest.find('{') {
        rest = &rest[next..];
        let mut entries = serde_json::Deserializer::from_str(rest).into_iter::<serde_json::Value>();
        match entries.next() {
            Some(Ok(entry)) => {
                rows.push(FIELDS.map(|f| entry[f].as_str().unwrap_or_default().to_string()));
                rest = &rest[entries.byte_offset()..];
            }
            _ => (broken, rest) = (true, &rest[1..]),
        }
    }
    broken |= !rest.trim_matches(|c: char| c.is_whitespace() || ",[]".contains(c)).is_empty();
    if rows.is_empty() && broken { Err("ShareX's history can't be read".into()) } else { Ok(rows) }
}

/// ShareX's history as items of Sharecrab's, each with the key that deletes its upload.
pub(super) fn read_history(file: &[u8]) -> Result<Vec<(Item, Option<String>)>, String> {
    let rows = if file.starts_with(b"SQLite format 3") { history_rows(file) } else { json_rows(file) };
    let mut out = Vec::new();
    for [path, when, kind, url, short, _tags, delete] in rows? {
        if path.is_empty() && url.is_empty() && short.is_empty() {
            continue;
        }
        let ext = Path::new(&path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let kind = match (kind.as_str(), ext.as_str()) {
            (_, "gif") => Kind::Gif,
            (_, ending) if crate::videothumb::EXTENSIONS.contains(&ending) => Kind::Video,
            ("Image", _) => Kind::Image,
            _ => Kind::File,
        };
        let url = if short.is_empty() { url } else { short };
        // An upload without a file here is known by its link: an empty path means "removed".
        let path = if path.is_empty() { url.clone() } else { path };
        let (time, unix) = parse_time(&when);
        let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        // The address of the host's page to delete it, as of an upload of Sharecrab's own.
        let delete = Some(format!("page:{delete}")).filter(|_| !url.is_empty() && ["http://", "https://"].iter().any(|s| delete.starts_with(s)));
        let item = Item {
            // (`apply` gives it one.)
            id: 0,
            kind,
            path,
            time,
            unix,
            url,
            uploads: Vec::new(),
            source: "ShareX".into(),
            width: 0,
            height: 0,
            bytes,
            window: String::new(),
            more: Default::default(),
        };
        out.push((item, delete));
    }
    Ok(out)
}

/// "2026-10-23T12:18:00.9373230+02:00" → ("2026-10-23 12:18:00", unix seconds).
fn parse_time(s: &str) -> (String, u64) {
    let num = |a: usize, b: usize| s.get(a..b).and_then(|x| x.parse::<i64>().ok());
    let (Some(y), Some(mo), Some(d)) = (num(0, 4), num(5, 7), num(8, 10)) else {
        return (s.to_string(), 0);
    };
    let (h, mi, se) = (num(11, 13).unwrap_or(0), num(14, 16).unwrap_or(0), num(17, 19).unwrap_or(0));
    let text = format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{se:02}");
    // Offset at the end (+hh:mm / -hh:mm / Z).
    let mut offset = 0i64;
    if let Some(pos) = s.rfind(['+', '-']).filter(|p| *p > 18) {
        let sign = if &s[pos..pos + 1] == "-" { -1 } else { 1 };
        let oh = s.get(pos + 1..pos + 3).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        let om = s.get(pos + 4..pos + 6).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        offset = sign * (oh * 3600 + om * 60);
    }
    let days = days_from_civil(y, mo, d);
    let unix = days * 86400 + h * 3600 + mi * 60 + se - offset;
    (text, unix.max(0) as u64)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The History.json of older versions, with entries that were cut off.
    #[test]
    fn the_older_history_file_is_read() {
        let file = [
            r#"{"FileName":"a.png","FilePath":"C:\\S\\a.png","DateTime":"2023-10-23T12:18:00+02:00","Type":"Image","URL":"https://x.test/a","DeletionURL":"https://x.test/del/a","Tags":{"ProcessName":"x"}}"#,
            r#"{"FilePath":"C:\\S\\half"#,
            r#"{"FilePath":"C:\\S\\b.mp4","DateTime":"2023-10-24T12:18:00+02:00","Type":"File"}"#,
            r#"{"FilePath":"C:"#,
        ];
        let file = format!("\u{feff}{}", file.join(",\r\n"));
        let found = read_history(file.as_bytes()).unwrap();
        let said: Vec<_> = found.iter().map(|(i, delete)| (i.path.as_str(), i.kind.clone(), i.url.as_str(), delete.as_deref())).collect();
        assert_eq!(said, [(r"C:\S\a.png", Kind::Image, "https://x.test/a", Some("page:https://x.test/del/a")), (r"C:\S\b.mp4", Kind::Video, "", None)]);
        assert_eq!(found[0].0.time, "2023-10-23 12:18:00");
        assert!(read_history(b"").unwrap().is_empty() && read_history(b"not a history").is_err());
    }

    /// ShareX's own History.db on this PC (when there is one), read by Sharecrab's Rust reader
    /// and by SQLite's C library: the same rows, and how long each takes.
    #[test]
    fn history_db_same_as_sqlite() {
        let Some(dir) = crate::sharex_import::find_local() else { return };
        let Ok(bytes) = std::fs::read(dir.join("History.db")) else { return };
        let t = std::time::Instant::now();
        let ours = history_rows(&bytes).unwrap();
        let rust_ms = t.elapsed().as_secs_f64() * 1000.0;
        let tmp = std::env::temp_dir().join(format!("sharecrab-hist-{}.db", crate::naming::random_u64()));
        std::fs::write(&tmp, &bytes).unwrap();
        let t = std::time::Instant::now();
        let theirs: Vec<[String; 7]> = {
            let c = rusqlite::Connection::open_with_flags(&tmp, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            let mut st = c.prepare("SELECT FilePath, DateTime, Type, URL, ShortenedURL, Tags, DeletionURL FROM History ORDER BY Id").unwrap();
            let v = st
                .query_map([], |r| Ok([0, 1, 2, 3, 4, 5, 6].map(|i| r.get::<_, Option<String>>(i).ok().flatten().unwrap_or_default())))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            v
        };
        let c_ms = t.elapsed().as_secs_f64() * 1000.0;
        let _ = std::fs::remove_file(&tmp);
        eprintln!("History.db: {} rows, {} KB; Rust reader {rust_ms:.1} ms, SQLite (C) {c_ms:.1} ms", ours.len(), bytes.len() / 1024);
        assert_eq!(ours, theirs);
    }

    #[test]
    fn times() {
        let (t, u) = parse_time("2026-10-23T12:18:00.9373230+02:00");
        assert_eq!(t, "2026-10-23 12:18:00");
        assert_eq!(u, 1792750680); // 2026-10-23 10:18:00 UTC
    }
}
