//! The text that was read in pictures (textread.rs), kept for the search: one JSON line for each
//! picture in %LOCALAPPDATA%\Sharecrab\text.jsonl. Not with the history: that is copied into
//! backups and exports, and may lie in OneDrive.
//!
//! Text that was redacted or removed may be in no file afterwards. So whatever changes or deletes a
//! picture, or takes it from the history, does it inside `Index::change`: the text goes first, and an
//! answer that was still on its way is thrown away. What other programs do is seen by `Index::check`.
//!
//! The file being there means that the search in pictures is on, for every copy that runs.

use crate::history::{Item, Kind};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{ErrorKind, Read, Result, Seek, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, UNIX_EPOCH};

#[derive(Serialize, Deserialize)]
struct Line {
    id: u64,
    /// When the picture was last changed. Another time now: the text isn't about it any more.
    time: u64,
    text: String,
}

/// A picture as it was before it was read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Before {
    pub time: u64,
    /// How many changes there had been.
    changes: u64,
}

#[derive(Clone)]
pub struct Index {
    file: PathBuf,
    history: PathBuf,
    /// The person's own history can't be reached now (Documents is on a drive that isn't there).
    away: bool,
}

/// Held while the file is used. It also counts the changes.
struct Lock(Option<File>);

impl Lock {
    fn held(&self) -> Result<()> {
        self.0.as_ref().map(|_| ()).ok_or(ErrorKind::TimedOut.into())
    }

    fn count(&mut self) -> Option<u64> {
        let f = self.0.as_mut()?;
        let mut n = [0; 8];
        f.rewind().ok()?;
        // (Empty when it's new.)
        let _ = f.read_exact(&mut n);
        Some(u64::from_le_bytes(n))
    }

    fn counted(&mut self) {
        let Some(n) = self.count() else { return };
        if let Some(f) = &mut self.0 {
            let _ = f.rewind().and_then(|()| f.write_all(&(n + 1).to_le_bytes()));
        }
    }
}

impl Index {
    pub fn new() -> Index {
        // The installed copy and the test build share it, as they share the history.
        // (Tests keep away from the person's own.)
        let dir = std::env::var_os("LOCALAPPDATA").filter(|_| !cfg!(test)).map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Sharecrab");
        let history = crate::history::path();
        Index { file: dir.join("text.jsonl"), away: history.starts_with(std::env::temp_dir()), history }
    }

    fn beside(&self, ending: &str) -> PathBuf {
        self.file.with_extension(ending)
    }

    /// Waits for others that use it, but not for ever: something that hangs may not stop a picture
    /// from being saved.
    fn lock(&self) -> Lock {
        let open = || {
            std::fs::create_dir_all(self.file.parent()?).ok()?;
            File::options().read(true).write(true).create(true).truncate(false).open(self.beside("lock")).ok()
        };
        let Some(f) = open() else { return Lock(None) };
        let since = Instant::now();
        while f.try_lock().is_err() {
            if since.elapsed() > Duration::from_secs(5) {
                return Lock(None);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Lock(Some(f))
    }

    /// Only one copy of Sharecrab reads pictures. This one, for as long as it keeps what it gets.
    pub fn only_reader(&self) -> Option<File> {
        std::fs::create_dir_all(self.file.parent()?).ok()?;
        let f = File::options().write(true).create(true).truncate(false).open(self.beside("reader")).ok()?;
        f.try_lock().ok()?;
        Some(f)
    }

    // ------------------------------------------------------------- on and off

    pub fn is_on(&self) -> bool {
        self.file.is_file()
    }

    /// It was on and somebody switched it off. (The lock file stays then. Without it this is the first time.)
    pub fn was_switched_off(&self) -> bool {
        !self.is_on() && self.beside("lock").is_file()
    }

    /// The switch, and at each start as it is set.
    pub fn switch(&self, on: bool) -> Result<()> {
        let mut lock = self.lock();
        lock.counted();
        // (What a crash may have left.)
        let left = gone(std::fs::remove_file(self.beside("tmp")));
        if on {
            left?;
            return File::options().append(true).create(true).open(&self.file).map(|_| ());
        }
        self.empty().and(left)?;
        // (Whoever still holds it may be writing the file.)
        lock.held()
    }

    /// For uninstall: every file goes.
    pub fn remove(&self) -> Result<()> {
        self.switch(false)?;
        gone(std::fs::remove_file(self.beside("lock")))?;
        gone(std::fs::remove_file(self.beside("reader")))
    }

    /// No text any more. (First emptied: that works also while another program has the file open.)
    fn empty(&self) -> Result<()> {
        gone(File::options().write(true).open(&self.file).and_then(|f| f.set_len(0)))?;
        gone(std::fs::remove_file(&self.file))
    }

    // ------------------------------------------------------------- the file

    /// The lines, and whether there was something else in it: a line that was cut off holds text
    /// too, and nobody could tell whose.
    fn lines(&self) -> Result<(Vec<Line>, bool)> {
        let bytes = match std::fs::read(&self.file) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok((Vec::new(), false)),
            r => r?,
        };
        let mut damaged = !bytes.is_empty() && !bytes.ends_with(b"\n");
        let lines = bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty());
        let lines = lines.filter_map(|l| serde_json::from_slice(l).map_err(|_| damaged = true).ok()).collect();
        Ok((lines, damaged))
    }

    /// Keep only the lines that fit. When that can't be written, all text goes: it can be read again.
    fn keep(&self, lock: &Lock, fits: impl Fn(&Line) -> bool) -> Result<()> {
        // (What a crash may have left goes too: this text can be in it.)
        let written = lock.held().and_then(|()| gone(std::fs::remove_file(self.beside("tmp")))).and_then(|()| self.lines()).and_then(|(lines, damaged)| {
            if !damaged && lines.iter().all(&fits) {
                return Ok(());
            }
            let mut text = Vec::new();
            for l in lines.iter().filter(|l| fits(l)) {
                serde_json::to_writer(&mut text, l)?;
                text.push(b'\n');
            }
            // Always the same name: what a crash leaves is found and removed at the next start.
            let tmp = self.beside("tmp");
            let whole = File::create(&tmp).and_then(|mut f| f.write_all(&text).and_then(|()| f.sync_all())).and_then(|()| again(|| std::fs::rename(&tmp, &self.file)));
            if whole.is_err() {
                gone(std::fs::remove_file(&tmp))?;
            }
            whole
        });
        written.or_else(|_| again(|| gone(File::options().write(true).open(&self.file).and_then(|f| f.set_len(0)))))
    }

    /// The history as it is on the disk: another copy of Sharecrab may have changed it.
    fn items(&self) -> Result<Vec<Item>> {
        match std::fs::read(&self.history) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            r => Ok(crate::history::parse(&String::from_utf8_lossy(&r?))),
        }
    }

    // ------------------------------------------------------------- text goes

    /// Do something that changes or deletes these pictures, or takes them from the history. Their
    /// text is gone before it starts, and until it ends nothing is added. One file can be in the
    /// history more than once: all of them count. Nothing in it may wait for a person, or for
    /// another `change`.
    pub fn change<T>(&self, paths: &[&Path], what: impl FnOnce() -> T) -> T {
        if !self.is_on() {
            return what();
        }
        // (None: whose text it is can't be told, so all of it goes.)
        let known = !self.away && self.history.is_file();
        let ids = self.items().ok().filter(|_| known).map(|items| ids(&items, paths));
        let mut lock = self.lock();
        self.forget(&mut lock, ids.as_ref());
        let out = what();
        if lock.held().is_err() {
            // Something else held it all that time, and may write what it read before, or the reader
            // came in between: once more, as soon as it lets go.
            let index = self.clone();
            std::thread::spawn(move || {
                let Ok(f) = File::options().read(true).write(true).open(index.beside("lock")) else { return };
                if f.lock().is_ok() {
                    index.forget(&mut Lock(Some(f)), ids.as_ref());
                }
            });
        }
        out
    }

    fn forget(&self, lock: &mut Lock, ids: Option<&HashSet<u64>>) {
        lock.counted();
        if self.is_on() {
            crate::backup::check(&self.file, self.keep(lock, |l| ids.is_some_and(|ids| !ids.contains(&l.id))));
        }
    }

    /// Text whose picture is no longer in the history, was changed, or is gone while its drive is
    /// there: that goes. At the start, and when Sharecrab looks which files are there.
    pub fn check(&self) -> Result<()> {
        if !self.is_on() || self.away {
            return Ok(());
        }
        // (Before the lock: a drive that doesn't answer takes long.)
        let items = self.items()?;
        let now: HashMap<u64, Option<u64>> = items
            .iter()
            .filter(|i| i.kind == Kind::Image)
            .filter_map(|i| match time(Path::new(&i.path)) {
                Ok(t) => Some((i.id, Some(t))),
                Err(e) if e.kind() == ErrorKind::NotFound && Path::new(&i.path).ancestors().last().is_some_and(Path::exists) => None,
                Err(_) => Some((i.id, None)),
            })
            .collect();
        let lock = self.lock();
        lock.held()?;
        self.keep(&lock, |l| now.get(&l.id).is_some_and(|t| t.is_none_or(|t| t == l.time)))
    }

    // ------------------------------------------------------------- text comes

    /// Asked before a picture is opened to be read. None: it can't be read now.
    pub fn before(&self, path: &str) -> Option<Before> {
        let mut lock = self.lock();
        Some(Before { changes: lock.count()?, time: time(Path::new(path)).ok()? })
    }

    /// Keep what was read, for every place the picture has in the history. Not when anything was
    /// changed since `before`, or the search in pictures was switched off: then false.
    pub fn add(&self, path: &str, before: Before, text: &str) -> Result<bool> {
        let mut lock = self.lock();
        if !self.is_on() || lock.count() != Some(before.changes) || time(Path::new(path)).ok() != Some(before.time) {
            return Ok(false);
        }
        let ids: Vec<u64> = self.items()?.iter().filter(|i| same(&i.path, path)).map(|i| i.id).collect();
        self.keep(&lock, |l| !ids.contains(&l.id))?;
        let mut new = Vec::new();
        for id in &ids {
            serde_json::to_writer(&mut new, &Line { id: *id, time: before.time, text: text.trim().to_string() })?;
            new.push(b'\n');
        }
        File::options().append(true).open(&self.file)?.write_all(&new)?;
        Ok(!ids.is_empty())
    }

    /// The pictures that weren't read yet, the newest first, and how many there are in all.
    pub fn unread(&self) -> Result<(Vec<Item>, usize)> {
        if !self.is_on() {
            return Ok((Vec::new(), 0));
        }
        let lines = {
            let _lock = self.lock();
            self.lines()?.0
        };
        let read: HashMap<u64, u64> = lines.iter().map(|l| (l.id, l.time)).collect();
        let mut seen = HashSet::new();
        let mut items = self.items()?;
        items.sort_by_key(|i| std::cmp::Reverse(i.unix));
        items.retain(|i| i.kind == Kind::Image && here(Path::new(&i.path)) && seen.insert(key(&i.path)));
        let all = items.len();
        items.retain(|i| read.get(&i.id).copied() != time(Path::new(&i.path)).ok());
        Ok((items, all))
    }

    // ------------------------------------------------------------- the search

    /// All texts, as `simple` makes them.
    pub fn texts(&self) -> HashMap<u64, String> {
        let lines = {
            let _lock = self.lock();
            self.lines()
        };
        lines.map(|(l, _)| l.into_iter().map(|l| (l.id, simple(&l.text))).collect()).unwrap_or_default()
    }
}

/// The search as the window uses it. The texts are in memory only as long as they're of use, and what
/// was found is kept until something changes: it's asked for at every draw.
#[derive(Default)]
pub struct Search {
    texts: HashMap<u64, String>,
    /// `texts` is what the file holds.
    fresh: bool,
    loading: bool,
    /// How often the texts changed.
    changes: u64,
    found: Option<((String, u64, u64), Rc<Vec<usize>>)>,
}

impl Search {
    /// The places of what is found in `items`, which changed `version` times.
    pub fn find(&mut self, search: &str, items: &[Item], version: u64) -> Rc<Vec<usize>> {
        let this = (search.to_string(), version, self.changes);
        match &self.found {
            Some((f, places)) if *f == this => places.clone(),
            _ => {
                let places = Rc::new(found(search, items, &self.texts));
                self.found = Some((this, places.clone()));
                places
            }
        }
    }

    /// Do the texts have to be read from the file (`Index::texts`)? Then `loaded` gets them and this.
    pub fn to_load(&mut self) -> Option<u64> {
        let load = !self.fresh && !self.loading;
        self.loading |= load;
        load.then_some(self.changes)
    }

    /// Not used when anything changed since they were asked for: text that was removed can be in them.
    pub fn loaded(&mut self, since: u64, texts: HashMap<u64, String>) {
        self.loading = false;
        if since == self.changes {
            self.texts = texts;
            self.fresh = true;
            self.changes += 1;
        }
    }

    /// The file changed. What's here stays in use until it's read again, while something is searched.
    pub fn stale(&mut self) {
        if self.found.as_ref().is_none_or(|((search, ..), _)| search.trim().is_empty()) {
            self.texts = HashMap::new();
        }
        self.fresh = false;
        self.changes += 1;
    }

    /// The text of these is removed.
    pub fn forget(&mut self, ids: &[u64]) {
        self.texts.retain(|id, _| !ids.contains(id));
        self.stale();
    }

    pub fn let_go(&mut self) {
        self.texts = HashMap::new();
        self.found = None;
        self.stale();
    }
}

/// The items in which every searched word is found: in the path, the date, the link or the text.
pub fn found(search: &str, items: &[Item], texts: &HashMap<u64, String>) -> Vec<usize> {
    let search = simple(search);
    let words: Vec<&str> = search.split_whitespace().collect();
    let fits = |i: &Item| {
        let own = [simple(&i.path), i.time.clone(), simple(&i.url)];
        words.iter().all(|w| own.iter().any(|t| t.contains(w)) || texts.get(&i.id).is_some_and(|t| t.contains(w)))
    };
    items.iter().enumerate().filter(|(_, i)| words.is_empty() || fits(i)).map(|(n, _)| n).collect()
}

/// In small letters and without accents, as both what is searched and what is searched for: the
/// reader sometimes takes one accent for another.
pub fn simple(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        out.push_str(match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => "a",
            'æ' => "ae",
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
            'ð' | 'ď' | 'đ' => "d",
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
            'ĥ' | 'ħ' => "h",
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
            'ĵ' => "j",
            'ķ' => "k",
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
            'ñ' | 'ń' | 'ņ' | 'ň' => "n",
            'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
            'œ' => "oe",
            'ŕ' | 'ŗ' | 'ř' => "r",
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
            'ß' => "ss",
            'þ' => "th",
            'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
            'ŵ' => "w",
            'ý' | 'ÿ' | 'ŷ' => "y",
            'ź' | 'ż' | 'ž' => "z",
            // An accent of its own, after its letter.
            '\u{300}'..='\u{36f}' => "",
            c => {
                out.push(c);
                continue;
            }
        });
    }
    out
}

/// When a file was last changed.
fn time(path: &Path) -> Result<u64> {
    let t = std::fs::metadata(path)?.modified()?;
    Ok(t.duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0))
}

/// Is the file on this PC? One that is only in the cloud would be downloaded to be read.
fn here(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN};
        if meta.file_attributes() & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN) != 0 {
            return false;
        }
    }
    meta.is_file()
}

/// The places these files have in the history. A file can be written in more than one way (by a
/// link, or a drive's letter for a shared folder).
fn ids(items: &[Item], paths: &[&Path]) -> HashSet<u64> {
    let name = |p: &Path| p.file_name().map(|n| key(&n.to_string_lossy()));
    let real: Vec<(&Path, Option<PathBuf>)> = paths.iter().map(|p| (*p, std::fs::canonicalize(p).ok())).collect();
    let is = |i: &Item| {
        real.iter().any(|(p, real)| {
            let own = Path::new(&i.path);
            // (Only asked of the disk when the names fit: the history can be long.)
            let fits = || name(own) == name(p) || name(own) == real.as_deref().and_then(name);
            same(&i.path, &p.to_string_lossy()) || real.is_some() && fits() && std::fs::canonicalize(own).ok() == *real
        })
    };
    items.iter().filter(|i| is(i)).map(|i| i.id).collect()
}

/// Whether upper or lower case and the kind of slash don't matter in a path is up to Windows.
fn key(path: &str) -> String {
    if cfg!(windows) { path.replace('/', "\\").to_lowercase() } else { path.to_string() }
}

fn same(a: &str, b: &str) -> bool {
    key(a) == key(b)
}

/// Tried for a second: a virus scanner can hold a file for a moment.
fn again(what: impl Fn() -> Result<()>) -> Result<()> {
    let since = Instant::now();
    loop {
        match what() {
            Err(_) if since.elapsed() < Duration::from_secs(1) => std::thread::sleep(Duration::from_millis(50)),
            r => return r,
        }
    }
}

/// A file that isn't there needs no removing.
fn gone(r: Result<()>) -> Result<()> {
    r.or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own with pictures, a history and an index that is on.
    struct Place(PathBuf, Index);

    impl Place {
        fn new() -> Place {
            let dir = std::env::temp_dir().join(format!("sharecrab-text-{:x}", crate::naming::random_u64()));
            std::fs::create_dir_all(&dir).unwrap();
            let index = Index { file: dir.join("text.jsonl"), history: dir.join("history.jsonl"), away: false };
            index.switch(true).unwrap();
            Place(dir, index)
        }

        fn path(&self, name: &str) -> String {
            self.0.join(name).to_string_lossy().into_owned()
        }

        /// A picture (what's in the file doesn't matter here), and its place in the history.
        fn picture(&self, id: u64, name: &str) -> String {
            let path = self.path(name);
            if !Path::new(&path).exists() {
                std::fs::write(&path, "pixels").unwrap();
            }
            let line = serde_json::json!({"id": id, "kind": "Image", "path": path, "unix": id});
            let mut f = File::options().create(true).append(true).open(&self.1.history).unwrap();
            writeln!(f, "{line}").unwrap();
            path
        }

        fn read(&self, id: u64, name: &str, text: &str) -> String {
            let path = self.picture(id, name);
            let before = self.1.before(&path).unwrap();
            assert!(self.1.add(&path, before, text).unwrap());
            path
        }

        fn history_without(&self, id: u64) {
            let left: String = std::fs::read_to_string(&self.1.history).unwrap().lines().filter(|l| !l.contains(&format!("\"id\":{id},"))).map(|l| format!("{l}\n")).collect();
            std::fs::write(&self.1.history, left).unwrap();
        }

        /// Is a word in any file of the folder, and is it found?
        fn anywhere(&self, word: &str) -> bool {
            let file = std::fs::read_dir(&self.0).unwrap().flatten().any(|e| String::from_utf8_lossy(&std::fs::read(e.path()).unwrap_or_default()).contains(word));
            assert_eq!(file, self.1.texts().values().any(|t| t.contains(word)), "in a file, but not found, or the other way round");
            file
        }

        fn later(&self, path: &str) {
            let t = std::fs::metadata(path).unwrap().modified().unwrap();
            File::options().write(true).open(path).unwrap().set_modified(t + Duration::from_secs(9)).unwrap();
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn redacted_text_is_in_no_file() {
        let p = Place::new();
        let path = p.read(1, "a.png", "secret one");
        p.read(2, "b.png", "other");
        // The same file a second time, as after its upload from the gallery.
        p.picture(3, "a.png");
        assert!(p.1.add(&path, p.1.before(&path).unwrap(), "secret two").unwrap());
        assert_eq!(p.1.texts().len(), 3);
        // The reader is busy with the picture while it's redacted.
        let before = p.1.before(&path).unwrap();
        p.1.change(&[Path::new(&path)], || {
            assert!(!std::fs::read_to_string(&p.1.file).unwrap().contains("secret"));
            std::fs::write(&path, "redacted").unwrap();
        });
        assert!(!p.1.add(&path, before, "secret late").unwrap());
        assert!(!p.anywhere("secret") && p.anywhere("other"));
        assert_eq!(p.1.unread().unwrap().0.len(), 1);
        assert!(p.1.add(&path, p.1.before(&path).unwrap(), "nothing left").unwrap());
        assert!(p.anywhere("nothing left"));
    }

    /// Also when the file's time says nothing: some drives only know every second second.
    #[test]
    fn a_late_answer_is_thrown_away_whatever_the_time_says() {
        let p = Place::new();
        let path = p.picture(1, "a.png");
        let before = p.1.before(&path).unwrap();
        let t = std::fs::metadata(&path).unwrap().modified().unwrap();
        p.1.change(&[Path::new(&path)], || {
            std::fs::write(&path, "redacted").unwrap();
            File::options().write(true).open(&path).unwrap().set_modified(t).unwrap();
        });
        assert!(!p.1.add(&path, before, "secret").unwrap() && !p.anywhere("secret"));
    }

    #[test]
    fn removed_and_deleted() {
        let p = Place::new();
        let (a, b) = (p.read(1, "a.png", "secret one"), p.read(2, "b.png", "secret two"));
        p.read(3, "c.png", "stays");
        let late = p.1.before(&a).unwrap();
        p.1.change(&[Path::new(&a), Path::new(&b)], || {
            std::fs::remove_file(&b).unwrap();
            p.history_without(1);
            p.history_without(2);
        });
        assert!(!p.1.add(&a, late, "secret late").unwrap());
        assert!(!p.anywhere("secret") && p.anywhere("stays"));
        // Taken from the history by a copy that knows nothing of this: seen when the answer comes.
        let c = p.path("c.png");
        let late = p.1.before(&c).unwrap();
        p.history_without(3);
        assert!(!p.1.add(&c, late, "secret late").unwrap() && !p.anywhere("secret"));
    }

    #[test]
    fn what_others_did_is_seen() {
        let p = Place::new();
        let changed = p.read(1, "a.png", "secret changed");
        let deleted = p.read(2, "b.png", "secret deleted");
        p.read(3, "c.png", "secret removed");
        p.read(4, "d.png", "stays");
        p.later(&changed);
        std::fs::remove_file(&deleted).unwrap();
        p.history_without(3);
        // A drive that isn't there now: its text stays. (Only Windows has drives.)
        let away = Line { id: 5, time: 1, text: "away".into() };
        writeln!(File::options().append(true).open(&p.1.file).unwrap(), "{}", serde_json::to_string(&away).unwrap()).unwrap();
        let line = serde_json::json!({"id": 5, "kind": "Image", "path": "Q:\\x\\e.png", "unix": 5});
        writeln!(File::options().append(true).open(&p.1.history).unwrap(), "{line}").unwrap();
        p.1.check().unwrap();
        assert!(!p.anywhere("secret") && p.anywhere("stays"));
        assert!(!cfg!(windows) || p.anywhere("away"));
    }

    #[test]
    fn switched_off() {
        let p = Place::new();
        let path = p.read(1, "a.png", "secret");
        std::fs::write(p.1.beside("tmp"), "secret").unwrap();
        let late = p.1.before(&path).unwrap();
        p.1.switch(false).unwrap();
        assert!(!p.1.is_on() && !p.1.add(&path, late, "secret").unwrap() && !p.anywhere("secret"));
        assert!(p.1.unread().unwrap().1 == 0 && p.1.was_switched_off());
        // On again at once: an answer from before still doesn't count, and all is read again.
        p.1.switch(true).unwrap();
        assert!(!p.1.add(&path, late, "secret").unwrap() && !p.anywhere("secret"));
        assert_eq!(p.1.unread().unwrap().0.len(), 1);
        p.1.remove().unwrap();
        for ending in ["jsonl", "tmp", "lock", "reader"] {
            assert!(!p.1.beside(ending).exists(), "{ending}");
        }
        assert!(!p.1.was_switched_off());
    }

    /// A crash while the file was written: a line that was cut off, and the file beside it.
    #[test]
    fn after_a_crash() {
        let p = Place::new();
        p.read(1, "a.png", "stays");
        let b = p.picture(2, "b.png");
        std::fs::write(p.1.beside("tmp"), "{\"id\":2,\"text\":\"secret").unwrap();
        write!(File::options().append(true).open(&p.1.file).unwrap(), "{{\"id\":2,\"time\":1,\"text\":\"secret").unwrap();
        p.1.check().unwrap();
        assert!(!p.anywhere("secret") && p.anywhere("stays"));
        // The file beside it, without a start in between.
        std::fs::write(p.1.beside("tmp"), "secret").unwrap();
        p.1.change(&[Path::new(&b)], || ());
        assert!(!p.anywhere("secret") && p.anywhere("stays"));
        // The same without a start in between: the next text isn't lost in the cut line.
        write!(File::options().append(true).open(&p.1.file).unwrap(), "{{\"id\":2,\"time\":1,\"text\":\"secret").unwrap();
        assert!(p.1.add(&b, p.1.before(&b).unwrap(), "read again").unwrap());
        assert!(!p.anywhere("secret") && p.anywhere("stays") && p.anywhere("read again"));
        write!(File::options().append(true).open(&p.1.file).unwrap(), "{{\"id\":2,\"time\":1,\"text\":\"secret").unwrap();
        p.1.change(&[Path::new(&b)], || ());
        assert!(!p.anywhere("secret") && p.anywhere("stays") && !p.anywhere("read again"));
    }

    /// The new file can't be written (as on a full drive): better no text than the removed one.
    #[test]
    fn when_nothing_can_be_written() {
        let p = Place::new();
        let path = p.read(1, "a.png", "secret");
        p.read(2, "b.png", "other");
        std::fs::create_dir(p.1.beside("tmp")).unwrap();
        p.1.change(&[Path::new(&path)], || ());
        assert!(!p.anywhere("secret") && !p.anywhere("other") && p.1.is_on());
    }

    #[test]
    fn two_writers_at_once() {
        let p = Place::new();
        let paths: Vec<String> = (0..20).map(|i| p.picture(i + 1, &format!("{i}.png"))).collect();
        std::thread::scope(|s| {
            for part in paths.chunks(10) {
                let index = Index { file: p.1.file.clone(), history: p.1.history.clone(), away: false };
                s.spawn(move || {
                    for path in part {
                        assert!(index.add(path, index.before(path).unwrap(), &format!("text of {path}")).unwrap());
                    }
                });
            }
        });
        let (left, all) = p.1.unread().unwrap();
        assert_eq!((p.1.texts().len(), left.len(), all), (20, 0, 20));
        let one = p.1.only_reader();
        assert!(one.is_some() && p.1.only_reader().is_none());
        drop(one);
        assert!(p.1.only_reader().is_some());
    }

    /// Another copy holds the file for too long, and the reader comes in as soon as it lets go.
    #[test]
    fn redacted_while_another_holds_the_file() {
        let p = Place::new();
        let path = p.read(1, "a.png", "secret");
        let other = p.1.lock();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(5500));
                drop(other);
            });
            p.1.change(&[Path::new(&path)], || {
                assert!(!std::fs::read_to_string(&p.1.file).unwrap().contains("secret"));
                std::thread::sleep(Duration::from_secs(1));
                assert!(p.1.add(&path, p.1.before(&path).unwrap(), "secret again").unwrap());
                std::fs::write(&path, "redacted").unwrap();
            });
            // (It's done by a thread that waits for the other.)
            std::thread::sleep(Duration::from_millis(500));
            assert!(!p.anywhere("secret"));
            // Switched off while it's held: said, as it may come back.
            let other = p.1.lock();
            assert!(p.1.switch(false).is_err() && p.1.check().is_ok());
            drop(other);
            assert!(p.1.switch(false).is_ok() && !p.1.is_on());
        });
    }

    /// The history isn't there, so nobody can tell whose text it is.
    #[test]
    fn redacted_without_the_history() {
        let mut p = Place::new();
        let path = p.read(1, "a.png", "secret");
        p.1.away = true;
        p.1.change(&[Path::new(&path)], || ());
        assert!(!p.anywhere("secret"));
        p.1.away = false;
        assert!(p.1.add(&path, p.1.before(&path).unwrap(), "secret").unwrap());
        std::fs::remove_file(&p.1.history).unwrap();
        p.1.change(&[Path::new(&path)], || ());
        assert!(!p.anywhere("secret") && p.1.is_on());
    }

    #[cfg(unix)]
    #[test]
    fn a_picture_with_two_paths() {
        let p = Place::new();
        p.read(1, "a.png", "secret");
        p.read(2, "b.png", "stays");
        std::os::unix::fs::symlink(&p.0, p.0.join("link")).unwrap();
        std::os::unix::fs::symlink(p.0.join("a.png"), p.0.join("c.png")).unwrap();
        for way in ["link/a.png", "c.png"] {
            p.1.change(&[&p.0.join(way)], || ());
            assert!(!p.anywhere("secret") && p.anywhere("stays"), "{way}");
            let a = p.path("a.png");
            assert!(p.1.add(&a, p.1.before(&a).unwrap(), "secret").unwrap());
        }
    }

    #[test]
    fn found_by_text() {
        let item = |id, path: &str| serde_json::from_value::<Item>(serde_json::json!({"id": id, "kind": "Image", "path": path, "unix": 1, "url": "https://x.test/Abc"})).unwrap();
        let mut items = vec![item(1, "C:/x/firefox_1.png"), item(2, "C:/x/2.png")];
        items[1].time = "2026-12-22 20:09:00".into();
        let texts = HashMap::from([(1, simple("Blåbær og\nRØD grøt")), (2, simple("Faktura\nCafe\u{301} Straße"))]);
        for (search, ids) in [
            ("", vec![0, 1]), (" ", vec![0, 1]), ("firefox", vec![0]), ("blabaer", vec![0]), ("rød BLÅBÆR", vec![0]), ("grot firefox", vec![0]),
            ("faktura 2026-12-22", vec![1]), ("café strasse", vec![1]), ("abc", vec![0, 1]), ("blåbær faktura", vec![]),
        ] {
            assert_eq!(found(search, &items, &texts), ids, "{search}");
        }
    }

    /// Removed text leaves the memory too, also when it was just being read from the file.
    #[test]
    fn the_search_in_the_window() {
        let items: Vec<Item> = [1, 2].map(|id| serde_json::from_value(serde_json::json!({"id": id, "kind": "Image", "path": format!("{id}.png"), "unix": 1})).unwrap()).into();
        let texts = || HashMap::from([(1, "secret".to_string()), (2, "other".to_string())]);
        let mut s = Search::default();
        assert!(s.find("secret", &items, 0).is_empty());
        let since = s.to_load().unwrap();
        assert!(s.to_load().is_none());
        s.loaded(since, texts());
        assert!(s.to_load().is_none() && *s.find("secret", &items, 0) == [0]);
        assert!(Rc::ptr_eq(&s.find("secret", &items, 0), &s.find("secret", &items, 0)));
        assert!(s.find("secret", &items[1..], 1).is_empty());
        s.stale();
        assert_eq!(*s.find("secret", &items, 1), [0]);
        let since = s.to_load().unwrap();
        s.forget(&[1]);
        s.loaded(since, texts());
        assert!(s.find("secret", &items, 1).is_empty() && *s.find("other", &items, 1) == [1]);
        assert!(s.to_load().is_some());
        s.let_go();
        assert!(s.texts.is_empty() && s.find("other", &items, 1).is_empty());
    }

    /// Time of one search: cargo test --release -- --ignored text_search_speed --nocapture
    #[test]
    #[ignore]
    fn text_search_speed() {
        let items: Vec<Item> = (0..5000).map(|i| serde_json::from_value(serde_json::json!({"id": i, "kind": "Image", "path": format!("C:/Users/x/Documents/Sharecrab/Screenshots/2026-12/firefox_{i}.png"), "unix": 1})).unwrap()).collect();
        let texts: HashMap<u64, String> = (0..5000).map(|i| (i, simple(&format!("Lorem ipsum {i} dolor sit amet ").repeat(100)))).collect();
        let t = Instant::now();
        let n = found("nowhere dolor", &items, &texts).len();
        eprintln!("{n} found in {:?}", t.elapsed());
    }
}
