//! The text that was read in pictures (textread.rs), and the windows they were taken of, kept for the
//! search: one JSON line for each picture in %LOCALAPPDATA%\Sharecrab\text.jsonl. Not with the
//! history: that is copied into backups and exports, and may lie in OneDrive.
//!
//! A window's title can hold what is in the picture: what's said of text here is also true of it.
//! Text that was redacted or removed may be in no file afterwards. So whatever changes or deletes a
//! picture, or takes it from the history, does it inside `Index::change`: the text goes first, and an
//! answer that was still on its way is thrown away. What other programs do is seen by `Index::check`.
//!
//! The file being there means that the search in pictures is on, for every copy that runs.

use crate::history::{places_in, Item, Kind, Place};
use crate::plaintext::simple;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, ErrorKind, Read, Result, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// What is searched of each picture, as `simple` makes it.
pub type Texts = HashMap<u64, Words>;

#[derive(Clone, Default)]
pub struct Words {
    pub window: String,
    pub text: String,
}

/// (In this order: `Head::of` counts on it.)
#[derive(Serialize, Deserialize)]
struct Line {
    id: u64,
    /// When the picture was last changed. Another time now: the text isn't about it any more.
    time: u64,
    /// None: it wasn't read yet, or isn't a picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    /// What it was taken of: the window's program and title. Older ones don't know it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    window: String,
}

/// The start of a line. The file can be long, and most work is about few of its lines: this says which ones,
/// without taking each apart.
struct Head {
    id: u64,
    time: u64,
    /// Its text was read. (Not when that is empty: a reader that knew less wrote it. This one writes `NOTHING`.)
    read: bool,
}

/// The text of a picture that has none.
const NOTHING: &str = " ";

const START: &[u8] = b"{\"id\":";

impl Head {
    /// None: the line was cut off, or has the next one glued to it. (Inside of a text a quote has a backslash, so
    /// `START` stands in no text.)
    fn of(line: &[u8]) -> Option<Head> {
        fn number<'a>(line: &'a [u8], after: &[u8]) -> Option<(u64, &'a [u8])> {
            let line = line.strip_prefix(after)?;
            let end = line.iter().position(|b| !b.is_ascii_digit())?;
            Some((std::str::from_utf8(&line[..end]).ok()?.parse().ok()?, &line[end..]))
        }
        let (id, rest) = number(line, START)?;
        let (time, rest) = number(rest, b",\"time\":")?;
        // (All of them are looked at, not only up to the first: that way it takes a tenth of the time.)
        let odd = rest.iter().fold(false, |odd, b| odd | (*b < b' '));
        let whole = rest.ends_with(b"}") && !odd && memchr::memmem::find(rest, START).is_none();
        whole.then(|| Head { id, time, read: rest.starts_with(b",\"text\":") && !rest.starts_with(b",\"text\":\"\"") })
    }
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

/// The text of pictures that were taken from the history (`Index::removed`). It is in memory only.
#[derive(Default)]
pub struct Known(Vec<Line>);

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
        let dir = crate::os::files::local_folder().filter(|_| !cfg!(test)).unwrap_or_else(|| std::env::temp_dir().join("Sharecrab"));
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
    #[cfg(any(windows, test))]
    pub fn remove(&self) -> Result<()> {
        self.switch(false)?;
        gone(std::fs::remove_file(self.beside("lock")))?;
        gone(std::fs::remove_file(self.beside("reader")))
    }

    /// No text any more. (First emptied: that works also while another program has the file open.)
    fn empty(&self) -> Result<()> {
        gone(self.open().and_then(|f| f.set_len(0)))?;
        gone(std::fs::remove_file(&self.file))
    }

    // ------------------------------------------------------------- the file

    /// Shows `see` each line with its place, but not those that were made empty. The file is never in memory as a
    /// whole. True: the last line was cut off.
    fn each_line(&self, mut see: impl FnMut(Range<u64>, &[u8]) -> Result<()>) -> Result<bool> {
        let mut file = match File::open(&self.file) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            f => BufReader::with_capacity(1 << 18, f?),
        };
        let (mut line, mut at) = (Vec::new(), 0);
        loop {
            line.clear();
            let long = file.read_until(b'\n', &mut line)? as u64;
            if long == 0 {
                return Ok(false);
            }
            let whole = line.pop_if(|b| *b == b'\n').is_some();
            if line.iter().any(|b| *b != b' ') {
                see(at..at + line.len() as u64, &line)?;
            }
            if !whole {
                return Ok(true);
            }
            at += long;
        }
    }

    /// What is known of each picture.
    fn lines(&self) -> Result<Vec<Line>> {
        let bytes = match std::fs::read(&self.file) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            r => r?,
        };
        let lines: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
        let read = |lines: &[&[u8]]| lines.iter().filter_map(|l| serde_json::from_slice(l).ok()).collect();
        Ok(joined(crate::cores::parts(&lines, LEAST_LINES, |_, lines| read(lines)).into_iter()))
    }

    /// Keep only the lines that fit. The others are written over where they are: the file can be long. A line
    /// that was cut off holds text too, and nobody could tell whose, so that goes as well. When it can't be done,
    /// all text goes: it can be read again.
    fn keep(&self, lock: &Lock, mut fits: impl FnMut(&Head, &[u8]) -> bool) -> Result<()> {
        // (What a crash may have left goes too: this text can be in it.)
        let written = lock.held().and_then(|()| gone(std::fs::remove_file(self.beside("tmp")))).and_then(|()| {
            let (mut out, mut used, mut end, mut damaged) = (Vec::new(), 0, 0, false);
            damaged |= self.each_line(|place, line| {
                end = place.end;
                match Head::of(line) {
                    Some(head) if fits(&head, line) => used += place.end - place.start,
                    Some(_) => out.push(place),
                    None => damaged = true,
                }
                Ok(())
            })?;
            // (Now and then a new file, without what was made empty.)
            if damaged || end > 2 * used + (1 << 20) {
                return self.write_new(fits);
            }
            if out.is_empty() {
                return Ok(());
            }
            again(|| {
                let mut f = self.open()?;
                for place in &out {
                    f.seek(SeekFrom::Start(place.start))?;
                    f.write_all(&vec![b' '; (place.end - place.start) as usize])?;
                }
                f.sync_all()
            })
        });
        written.or_else(|_| again(|| gone(self.open().and_then(|f| f.set_len(0)))))
    }

    /// To change what is in it.
    fn open(&self) -> Result<File> {
        File::options().write(true).open(&self.file)
    }

    /// The lines that fit, in a new file.
    fn write_new(&self, mut fits: impl FnMut(&Head, &[u8]) -> bool) -> Result<()> {
        // Always the same name: what a crash leaves is found and removed at the next start.
        let tmp = self.beside("tmp");
        let mut write = || {
            let mut new = BufWriter::new(File::create(&tmp)?);
            self.each_line(|_, line| {
                if Head::of(line).is_some_and(|head| fits(&head, line)) && serde_json::from_slice::<Line>(line).is_ok() {
                    new.write_all(line)?;
                    new.write_all(b"\n")?;
                }
                Ok(())
            })?;
            new.into_inner()?.sync_all()
        };
        let whole = write().and_then(|()| again(|| std::fs::rename(&tmp, &self.file)));
        if whole.is_err() {
            gone(std::fs::remove_file(&tmp))?;
        }
        whole
    }

    /// The history as it is on the disk: another copy of Sharecrab may have changed it. (See `places_in`.)
    fn history(&self) -> Result<String> {
        match std::fs::read(&self.history) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
            r => Ok(String::from_utf8(r?).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())),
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
        let ids = self.history().ok().filter(|_| known).map(|text| ids(&places_in(&text), paths));
        let mut lock = self.lock();
        self.forget(&mut lock, ids.as_ref());
        let out = what();
        self.once_more(lock, ids);
        out
    }

    /// These were taken from the history just now: their text goes too. (When the program ends before that,
    /// `check` does it at the next start.) What was known of them comes back, for `put_back`.
    pub fn removed(&self, ids: HashSet<u64>) -> Known {
        let mut known = Vec::new();
        if self.is_on() {
            let mut lock = self.lock();
            if lock.held().is_ok() {
                // (What can't be read now is read from the pictures again.)
                let _ = self.each_line(|_, line| {
                    known.extend(Some(line).filter(|l| Head::of(l).is_some_and(|l| ids.contains(&l.id))).and_then(|l| serde_json::from_slice::<Line>(l).ok()));
                    Ok(())
                });
            }
            self.forget(&mut lock, Some(&ids));
            self.once_more(lock, Some(ids));
        }
        Known(joined(known.into_iter()))
    }

    /// They are in the history again: their text leaves `known`. Not the text of a picture that was changed meanwhile.
    pub fn put_back(&self, known: &mut Known, items: &[Item]) -> Result<()> {
        if !self.is_on() || known.0.is_empty() {
            return Ok(());
        }
        // (Before the lock: a drive that doesn't answer takes long.)
        let paths: HashMap<u64, &str> = items.iter().map(|i| (i.id, &*i.path)).collect();
        let same = |l: &Line| paths.get(&l.id).is_some_and(|p| time(Path::new(p)).is_ok_and(|t| t == l.time));
        let lines: Vec<Line> = known.0.extract_if(.., |l| paths.contains_key(&l.id)).filter(same).collect();
        let lock = self.lock();
        lock.held()?;
        // (Switched off meanwhile: nothing may be kept.)
        if !self.is_on() {
            return Ok(());
        }
        self.end_line(&lock)?;
        self.append(lines.into_iter())
    }

    /// Something else held the lock all that time, and may write what it read before, or the reader
    /// came in between: they're forgotten once more, as soon as it lets go.
    fn once_more(&self, lock: Lock, ids: Option<HashSet<u64>>) {
        if lock.held().is_err() {
            let index = self.clone();
            std::thread::spawn(move || {
                let Ok(f) = File::options().read(true).write(true).open(index.beside("lock")) else { return };
                if f.lock().is_ok() {
                    index.forget(&mut Lock(Some(f)), ids.as_ref());
                }
            });
        }
    }

    fn forget(&self, lock: &mut Lock, ids: Option<&HashSet<u64>>) {
        lock.counted();
        if self.is_on() {
            crate::safecopy::check(&self.file, self.keep(lock, |l, _| ids.is_some_and(|ids| !ids.contains(&l.id))));
        }
    }

    /// Text whose picture is no longer in the history, was changed, or is gone while its drive is
    /// there: that goes. At the start, and when Sharecrab looks which files are there.
    pub fn check(&self) -> Result<()> {
        if !self.is_on() || self.away {
            return Ok(());
        }
        // (Before the lock: a drive that doesn't answer takes long.)
        let text = self.history()?;
        let places = places_in(&text);
        let seen: HashSet<u64> = places.iter().map(|p| p.id).collect();
        let now: HashMap<u64, Option<u64>> = crate::cores::parts(&places, LEAST_FILES, |_, places| {
            let time = |p: &Place| match time(Path::new(&*p.path)) {
                Ok(t) => Some((p.id, Some(t))),
                Err(e) if e.kind() == ErrorKind::NotFound && crate::os::files::drive_there(Path::new(&*p.path)) => None,
                Err(_) => Some((p.id, None)),
            };
            places.iter().filter_map(time).collect()
        })
        .into_iter()
        .collect();
        let lock = self.lock();
        lock.held()?;
        // (Those that came meanwhile weren't looked at.)
        let newer = self.history()?;
        let new: HashSet<u64> = if newer == text { HashSet::new() } else { places_in(&newer).iter().map(|p| p.id).filter(|id| !seen.contains(id)).collect() };
        self.keep(&lock, |l, _| new.contains(&l.id) || now.get(&l.id).is_some_and(|t| t.is_none_or(|t| t == l.time)))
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
        let name = key(path);
        let ids: Vec<u64> = places_in(&self.history()?).iter().filter(|p| key(&p.path) == name).map(|p| p.id).collect();
        let mut window = String::new();
        self.keep(&lock, |l, line| {
            if !ids.contains(&l.id) {
                return true;
            }
            let same = l.time == before.time;
            if let Some(line) = Some(line).filter(|_| same && window.is_empty()).and_then(|line| serde_json::from_slice::<Line>(line).ok()) {
                window = line.window;
            }
            // (A new capture's window stays where it is.)
            same && !l.read
        })?;
        let text = Some(text.trim()).filter(|t| !t.is_empty()).unwrap_or(NOTHING);
        self.append(ids.iter().map(|id| Line { id: *id, time: before.time, text: Some(text.to_string()), window: window.clone() }))?;
        Ok(!ids.is_empty())
    }

    /// Keep the window of a new capture, which is in the history already.
    pub fn window(&self, item: &Item) -> Result<()> {
        if !self.is_on() {
            return Ok(());
        }
        let lock = self.lock();
        lock.held()?;
        self.end_line(&lock)?;
        self.append([Line { id: item.id, time: time(Path::new(&item.path))?, text: None, window: item.window.clone() }].into_iter())
    }

    /// A line that was cut off may not take the next one with it. (Looked at without reading it all: this is
    /// done at each capture.)
    fn end_line(&self, lock: &Lock) -> Result<()> {
        let mut last = [b'\n'];
        let mut f = File::open(&self.file)?;
        if f.metadata()?.len() > 0 {
            f.seek(SeekFrom::End(-1))?;
            f.read_exact(&mut last)?;
        }
        drop(f);
        if last != *b"\n" {
            self.keep(lock, |_, _| true)?;
        }
        Ok(())
    }

    /// These pictures lie on another drive now, and are the same. Their text stays theirs: not every drive
    /// keeps a file's time as exactly as the one before.
    pub fn moved(&self, ids: &[u64], was: std::time::SystemTime, to: &Path) -> Result<()> {
        let (was, now) = (count(was), time(to)?);
        if was == now || !self.is_on() {
            return Ok(());
        }
        let lock = self.lock();
        lock.held()?;
        self.end_line(&lock)?;
        let mut lines = Vec::new();
        self.each_line(|_, line| {
            if Head::of(line).is_some_and(|l| l.time == was && ids.contains(&l.id)) {
                lines.extend(serde_json::from_slice::<Line>(line));
            }
            Ok(())
        })?;
        self.append(joined(lines.into_iter()).into_iter().map(|l| Line { time: now, ..l }))
    }

    fn append(&self, lines: impl Iterator<Item = Line>) -> Result<()> {
        let mut new = Vec::new();
        for l in lines {
            serde_json::to_writer(&mut new, &l)?;
            new.push(b'\n');
        }
        File::options().append(true).open(&self.file)?.write_all(&new)
    }

    /// The pictures that weren't read yet, the newest first, and how many there are in all.
    pub fn unread(&self) -> Result<(Vec<Item>, usize)> {
        if !self.is_on() {
            return Ok((Vec::new(), 0));
        }
        let read: HashMap<u64, u64> = {
            let _lock = self.lock();
            // (A line with the window alone, about the same picture, takes nothing back.)
            let mut read = HashMap::new();
            self.each_line(|_, line| {
                match Head::of(line) {
                    Some(l) if l.read => _ = read.insert(l.id, l.time),
                    Some(l) if read.get(&l.id).is_some_and(|t| *t != l.time) => _ = read.remove(&l.id),
                    _ => {}
                }
                Ok(())
            })?;
            read
        };
        let text = self.history()?;
        let mut places = places_in(&text);
        places.sort_by_key(|p| std::cmp::Reverse(p.unix));
        places.retain(|p| p.kind == Kind::Image);
        let times = crate::cores::parts(&places, LEAST_FILES, |_, places| places.iter().map(|p| here(Path::new(&*p.path))).collect());
        let mut seen = HashSet::new();
        let there: Vec<(&Place, u64)> = places.iter().zip(times).filter_map(|(p, t)| Some((p, t?))).filter(|(p, _)| seen.insert(key(&p.path))).collect();
        let left = there.iter().filter(|(p, time)| read.get(&p.id) != Some(time)).filter_map(|(p, _)| p.item()).collect();
        Ok((left, there.len()))
    }

    // ------------------------------------------------------------- the search

    pub fn texts(&self) -> Texts {
        let lines = {
            let _lock = self.lock();
            self.lines()
        };
        let Ok(lines) = lines else { return Texts::new() };
        let words = |l: &Line| (l.id, Words { window: simple(&l.window), text: simple(l.text.as_deref().unwrap_or_default()) });
        crate::cores::parts(&lines, LEAST_LINES, |_, lines| lines.iter().map(words).collect()).into_iter().collect()
    }
}

/// So many lines, and so many files that are looked at, are worth a thread of their own.
const LEAST_LINES: usize = 500;
const LEAST_FILES: usize = 200;

/// One line for each picture: its window is written when it's taken, its text once it's read. What
/// was written later counts, and an earlier line only when the picture hasn't changed since.
fn joined(lines: impl Iterator<Item = Line>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut places = HashMap::new();
    for mut l in lines {
        let Some(n) = places.get(&l.id) else {
            places.insert(l.id, out.len());
            out.push(l);
            continue;
        };
        let old: &mut Line = &mut out[*n];
        if old.time == l.time {
            l.text = l.text.or(old.text.take());
            if l.window.is_empty() {
                l.window = std::mem::take(&mut old.window);
            }
        }
        *old = l;
    }
    out
}

/// When a file was last changed.
fn time(path: &Path) -> Result<u64> {
    Ok(count(std::fs::metadata(path)?.modified()?))
}

fn count(t: std::time::SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

/// When a file on this PC was last changed. None for one that is only in the cloud: it would be downloaded to
/// be read.
fn here(path: &Path) -> Option<u64> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN};
        if meta.file_attributes() & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN) != 0 {
            return None;
        }
    }
    meta.is_file().then(|| meta.modified().ok().map(count)).flatten()
}

/// The places these files have in the history. A file can be written in more than one way (by a
/// link, or a drive's letter for a shared folder).
fn ids(places: &[Place], paths: &[&Path]) -> HashSet<u64> {
    let last = |p: &Path| p.file_name().map(|n| key(&n.to_string_lossy()));
    struct One {
        name: String,
        last: Option<String>,
        real: Option<PathBuf>,
        real_last: Option<String>,
    }
    let these: Vec<One> = paths
        .iter()
        .map(|p| {
            let real = std::fs::canonicalize(p).ok();
            One { name: key(&p.to_string_lossy()), last: last(p), real_last: real.as_deref().and_then(last), real }
        })
        .collect();
    // (Both lists can be long.)
    let mut named: HashMap<&Option<String>, Vec<&One>> = HashMap::new();
    for t in &these {
        named.entry(&t.last).or_default().push(t);
        if t.real_last != t.last {
            named.entry(&t.real_last).or_default().push(t);
        }
    }
    let is = |path: &str| {
        let (name, own) = (key(path), last(Path::new(path)));
        // (Only asked of the disk when the names fit.)
        named.get(&own).is_some_and(|these| these.iter().any(|t| name == t.name || t.real.is_some() && std::fs::canonicalize(path).ok() == t.real))
    };
    crate::cores::parts(places, LEAST_FILES, |_, places| places.iter().filter(|p| is(&p.path)).map(|p| p.id).collect()).into_iter().collect()
}

fn key(path: &str) -> String {
    crate::os::files::one_name(Path::new(path))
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

        fn items(&self) -> Vec<Item> {
            crate::history::parse(&self.1.history().unwrap())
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

        /// A new capture of a window that isn't read yet.
        fn taken(&self, id: u64, name: &str, window: &str) -> String {
            let path = self.picture(id, name);
            let item = Item { window: window.into(), ..self.items().into_iter().find(|i| i.id == id).unwrap() };
            self.1.window(&item).unwrap();
            path
        }

        fn history_without(&self, id: u64) {
            let left: String = std::fs::read_to_string(&self.1.history).unwrap().lines().filter(|l| !l.contains(&format!("\"id\":{id},"))).map(|l| format!("{l}\n")).collect();
            std::fs::write(&self.1.history, left).unwrap();
        }

        /// Is a word in any file of the folder, and is it found?
        fn anywhere(&self, word: &str) -> bool {
            let file = std::fs::read_dir(&self.0).unwrap().flatten().any(|e| String::from_utf8_lossy(&std::fs::read(e.path()).unwrap_or_default()).contains(word));
            assert_eq!(file, self.1.texts().values().any(|t| t.text.contains(word) || t.window.contains(word)), "in a file, but not found, or the other way round");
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

    /// Moved to a drive that keeps times less exactly: what was read stays, for that picture only.
    #[test]
    fn a_moved_picture_keeps_its_text() {
        let place = Place::new();
        let path = place.read(1, "a.png", "sign in");
        place.taken(2, "b.png", "The title");
        let was = std::fs::metadata(&path).unwrap().modified().unwrap();
        let cut = |path: &str, to: u64| File::options().write(true).open(path).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(to)).unwrap();
        let time = was.duration_since(UNIX_EPOCH).unwrap().as_secs() / 2 * 2;
        cut(&path, time);
        place.1.moved(&[1], was, Path::new(&path)).unwrap();
        place.1.check().unwrap();
        let texts = place.1.texts();
        assert!(texts[&1].text == simple("sign in") && texts[&2].window == simple("The title"));
        // One that was changed before it was moved has other text.
        cut(&path, time - 60);
        place.1.moved(&[1], was, Path::new(&path)).unwrap();
        place.1.check().unwrap();
        assert!(!place.1.texts().contains_key(&1));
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

    /// Taken from the history first, its text after: gone also when the program ended in between. What another
    /// place of the same picture has stays.
    #[test]
    fn text_goes_after_its_entry() {
        let p = Place::new();
        let a = p.read(1, "a.png", "secret one");
        p.read(2, "b.png", "secret two");
        p.read(3, "c.png", "stays");
        let late = p.1.before(&a).unwrap();
        p.history_without(1);
        p.1.removed([1].into());
        assert!(!p.1.add(&a, late, "secret late").unwrap());
        assert!(!std::fs::read_to_string(&p.1.file).unwrap().contains("secret one"));
        p.history_without(2);
        p.1.check().unwrap();
        assert!(!p.anywhere("secret") && p.anywhere("stays"));
    }

    /// Taken back: the text is there again as it was, also the window of one that isn't read yet. Not when the
    /// picture was changed or the search in pictures was switched off meanwhile.
    #[test]
    fn removed_text_can_come_back() {
        let p = Place::new();
        p.read(1, "a.png", "first words");
        p.taken(2, "b.png", "The title");
        let c = p.read(3, "c.png", "secret");
        p.read(4, "d.png", "stays");
        let items = p.items();
        let mut known = p.1.removed([1, 2, 3].into());
        assert!(!p.anywhere("first words") && !p.anywhere(&simple("The title")) && p.anywhere("stays"));
        p.later(&c);
        p.1.put_back(&mut known, &items).unwrap();
        let texts = p.1.texts();
        assert!(texts[&1].text == "first words" && texts[&2].window == simple("The title") && texts[&4].text == "stays");
        assert!(!texts.contains_key(&3) && !p.anywhere("secret"));
        let mut known = p.1.removed([1].into());
        p.1.switch(false).unwrap();
        p.1.put_back(&mut known, &items).unwrap();
        assert!(!p.1.is_on() && !p.anywhere("first words"));
    }

    /// Text goes where it is, and a line that isn't whole goes with it, wherever it was cut.
    #[test]
    fn lines_are_known_by_their_start() {
        let line = |id: u64, text: Option<&str>| serde_json::to_string(&Line { id, time: 7, text: text.map(String::from), window: "a {\"id\":3 \n ü".into() }).unwrap();
        let of = |line: &str| Head::of(line.as_bytes()).map(|h| (h.id, h.time, h.read));
        let whole = line(12, Some("say \"{\"id\":4,\"\t\\"));
        assert_eq!((of(&whole), of(&line(9, None))), (Some((12, 7, true)), Some((9, 7, false))));
        for cut in (0..whole.len()).filter(|n| whole.is_char_boundary(*n)) {
            let half = &whole[..cut];
            assert!(of(half).is_none() || serde_json::from_str::<Line>(half).is_ok(), "{half}");
            assert_eq!(of(&format!("{half}{}", line(1, None))).is_some(), cut == 0, "{half}");
        }
        let p = Place::new();
        p.read(1, "a.png", "secret one");
        p.read(2, "b.png", "stays");
        let long = std::fs::metadata(&p.1.file).unwrap().len();
        p.1.removed([1].into());
        assert!(!p.anywhere("secret") && std::fs::metadata(&p.1.file).unwrap().len() == long, "written over in its place");
        // Half a line of the removed picture is found by nothing: it goes too, and the file is made anew.
        write!(File::options().append(true).open(&p.1.file).unwrap(), "{{\"id\":1,\"time\":7,\"text\":\"secret").unwrap();
        p.1.removed([9].into());
        assert!(!p.anywhere("secret") && p.anywhere("stays") && std::fs::metadata(&p.1.file).unwrap().len() < long);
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
        // A drive that isn't there now: its text stays.
        let away = Line { id: 5, time: 1, text: Some("away".into()), window: String::new() };
        writeln!(File::options().append(true).open(&p.1.file).unwrap(), "{}", serde_json::to_string(&away).unwrap()).unwrap();
        let line = serde_json::json!({"id": 5, "kind": "Image", "path": if cfg!(windows) { "Q:\\x\\e.png" } else { "/media/nobody/USB/e.png" }, "unix": 5});
        writeln!(File::options().append(true).open(&p.1.history).unwrap(), "{line}").unwrap();
        p.1.check().unwrap();
        assert!(!p.anywhere("secret") && p.anywhere("stays"));
        assert!(p.anywhere("away"));
    }

    /// A window's title goes wherever text goes, stays when the picture is read, and is never in the history.
    #[test]
    fn a_window_is_kept_like_text() {
        let p = Place::new();
        let a = p.taken(1, "a.png", "app secret a");
        let b = p.taken(2, "b.mp4", "app secret b");
        let c = p.taken(3, "c.png", "app secret c");
        let d = p.taken(4, "d.png", "app stays");
        assert!(!std::fs::read_to_string(&p.1.history).unwrap().contains("secret"));
        let item = Item { window: "secret".into(), ..p.items().remove(0) };
        assert!(!serde_json::to_string(&item).unwrap().contains("secret"));
        // It isn't read by that. Then it is, also for its second place in the history.
        let unread = |p: &Place| p.1.unread().unwrap().0.iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(p.1.texts().len(), 4);
        assert!(unread(&p).contains(&4) && unread(&p).contains(&1));
        p.picture(5, "d.png");
        assert!(p.1.add(&d, p.1.before(&d).unwrap(), "words").unwrap());
        let texts = p.1.texts();
        assert!([4, 5].iter().all(|id| texts[id].window == "app stays" && texts[id].text == "words") && !unread(&p).contains(&4));
        // Its window written after its text: both stay. Reading it wrote no new file.
        let n = std::fs::read_to_string(&p.1.file).unwrap().lines().count();
        p.1.window(&Item { window: "app stays".into(), ..p.items().into_iter().find(|i| i.id == 4).unwrap() }).unwrap();
        assert!(n == 6 && p.1.texts()[&4].text == "words" && p.1.texts()[&4].window == "app stays" && !unread(&p).contains(&4));
        // Redacted, removed from the history, and changed by another program.
        p.1.change(&[Path::new(&a)], || std::fs::write(&a, "redacted").unwrap());
        p.1.change(&[Path::new(&b)], || p.history_without(2));
        p.later(&c);
        p.1.check().unwrap();
        assert!(!p.anywhere("secret") && p.anywhere("stays"));
        // Changed since, and read before anybody looked: the old window isn't taken along.
        let e = p.taken(6, "e.png", "secret e");
        p.later(&e);
        assert!(p.1.add(&e, p.1.before(&e).unwrap(), "new").unwrap() && !p.anywhere("secret"));
        // Text of the picture as it was before goes from the file too.
        assert!(p.1.add(&e, p.1.before(&e).unwrap(), "secret text").unwrap());
        p.later(&e);
        assert!(p.1.add(&e, p.1.before(&e).unwrap(), "new").unwrap() && !p.anywhere("secret"));
        // A line that was cut off doesn't take the next one with it.
        write!(File::options().append(true).open(&p.1.file).unwrap(), "{{\"id\":9,\"text\":\"secret").unwrap();
        p.taken(7, "f.png", "app seven");
        assert!(!p.anywhere("secret") && p.anywhere("seven") && p.anywhere("stays"));
        // A file that isn't there, and switched off: nothing is kept.
        let gone = Item { path: p.path("none.png"), ..item };
        assert!(p.1.window(&gone).is_err() && !p.anywhere("secret"));
        p.1.switch(false).unwrap();
        p.taken(8, "g.png", "secret g");
        assert!(!p.1.is_on() && !p.anywhere("secret") && !p.anywhere("stays"));
    }

    /// A new capture comes while the files of the others are looked at: its window can't be read again.
    #[test]
    fn a_capture_during_a_check_keeps_its_window() {
        let p = Place::new();
        p.read(1, "a.png", "stays");
        let lock = p.1.lock();
        std::thread::scope(|s| {
            let check = s.spawn(|| p.1.check());
            // (It has looked at the history by then, and waits for the lock.)
            std::thread::sleep(Duration::from_secs(1));
            let path = p.picture(2, "b.png");
            p.1.append([Line { id: 2, time: time(Path::new(&path)).unwrap(), text: None, window: "app new".into() }].into_iter()).unwrap();
            drop(lock);
            // (On a very busy PC it has given up: then nothing is taken away either.)
            let _ = check.join().unwrap();
        });
        assert!(p.anywhere("app new") && p.anywhere("stays"));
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
            // (It's done by a thread that waits for the other. On a busy PC that can take a while.)
            let since = Instant::now();
            while std::fs::read_to_string(&p.1.file).unwrap().contains("secret") && since.elapsed() < Duration::from_secs(60) {
                std::thread::sleep(Duration::from_millis(50));
            }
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

    /// Times with many captures (see `history_speed_with_many`).
    #[test]
    #[ignore]
    fn index_speed_with_many() {
        use crate::history::many;
        for n in many::COUNTS {
            let p = Place::new();
            (2020..2027).for_each(|y| std::fs::create_dir(p.0.join(y.to_string())).unwrap());
            std::fs::write(&p.1.history, many::history(n, &p.0)).unwrap();
            let items = p.items();
            let mut lines = Vec::new();
            for (n, i) in items.iter().enumerate() {
                std::fs::write(&i.path, "").unwrap();
                if i.kind == Kind::Image {
                    let text = format!("Lorem ipsum {n} dolor sit amet ").repeat(30);
                    serde_json::to_writer(&mut lines, &Line { id: i.id, time: time(Path::new(&i.path)).unwrap(), text: Some(text), window: "firefox Some page or other".into() }).unwrap();
                    lines.push(b'\n');
                }
            }
            std::fs::write(&p.1.file, &lines).unwrap();
            let one = items[n / 2].path.clone();
            let said = |what: &str, job: &mut dyn FnMut()| many::said("text", n, what, job);
            said("what isn't read yet", &mut || assert_eq!(p.1.unread().unwrap().0.len(), 0));
            said("keep the text of one picture", &mut || assert!(p.1.add(&one, p.1.before(&one).unwrap(), "words").unwrap()));
            let mut at = 0;
            said("the text of one goes", &mut || { at += 10; p.1.change(&[Path::new(&items[at].path)], || ()) });
            said("look over all", &mut || p.1.check().unwrap());
            said("texts for the search", &mut || assert!(p.1.texts().len() >= n / 2));
        }
    }
}
