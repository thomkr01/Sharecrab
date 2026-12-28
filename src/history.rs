//! History: one compact JSON line per item, newest at the end of the file.

mod copies;

use crate::locks::Mutex;
use crate::os::files;
use crate::savefile::{when_free, SHORT_WAIT};
use serde::de::{Error, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Image,
    Video,
    Gif,
    File,
}

impl Kind {
    /// What a file is, by its ending.
    pub fn of(path: &Path) -> Kind {
        match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
            Some("gif") => Kind::Gif,
            Some(_) if crate::videothumb::is_video(path) => Kind::Video,
            Some(e) if PICTURES.contains(&e) => Kind::Image,
            _ => Kind::File,
        }
    }
}

/// The endings of the pictures that Sharecrab takes in, beside GIFs.
pub const PICTURES: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "bmp", "avif", "jxl",
    #[cfg(any(windows, feature = "heic"))] "heic",
    #[cfg(any(windows, feature = "heic"))] "heif",
];
pub const PICTURES_AND_GIFS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "bmp", "gif", "avif", "jxl",
    #[cfg(any(windows, feature = "heic"))] "heic",
    #[cfg(any(windows, feature = "heic"))] "heif",
];

/// One line per item. Kept small: the shown time is made from `unix` when the line is read,
/// and empty or zero fields aren't written.
#[derive(Clone, Debug, Serialize)]
pub struct Item {
    pub id: u64,
    pub kind: Kind,
    pub path: String,
    #[serde(skip_serializing)]
    pub time: String,
    pub unix: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(skip_serializing_if = "is_zero32")]
    pub width: u32,
    #[serde(skip_serializing_if = "is_zero32")]
    pub height: u32,
    #[serde(skip_serializing_if = "is_zero64")]
    pub bytes: u64,
    /// The uploads: (link, delete key), the newest last. The key is empty for one that can't be
    /// deleted; a single one of those is only in `url`. A key works like a password, so it never goes
    /// into the log.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uploads: Vec<(String, String)>,
    /// A new capture's window (`NameInfo::window`), on its way to the search (textindex.rs). Never
    /// written here: the history goes into backups.
    #[serde(skip)]
    pub window: String,
    /// What a newer Sharecrab wrote that this one doesn't know. It stays in the line.
    #[serde(flatten)]
    pub more: serde_json::Map<String, serde_json::Value>,
}

/// Read by hand: with `flatten`, serde keeps a copy of every field first, which takes three times as long.
impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Item, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = Item;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an entry of the history")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Item, A::Error> {
                let (mut id, mut kind, mut path, mut unix) = (None, None, None, None);
                let mut item = Item { id: 0, kind: Kind::File, path: String::new(), time: String::new(), unix: 0, url: String::new(), source: String::new(), width: 0, height: 0, bytes: 0, uploads: Vec::new(), window: String::new(), more: Default::default() };
                while let Some(name) = map.next_key::<Cow<str>>()? {
                    match &*name {
                        "id" => id = Some(map.next_value()?),
                        "kind" => kind = Some(map.next_value()?),
                        "path" => path = Some(map.next_value()?),
                        "unix" => unix = Some(map.next_value()?),
                        "time" => item.time = map.next_value()?,
                        "url" => item.url = map.next_value()?,
                        "source" => item.source = map.next_value()?,
                        "width" => item.width = map.next_value()?,
                        "height" => item.height = map.next_value()?,
                        "bytes" => item.bytes = map.next_value()?,
                        "uploads" => item.uploads = map.next_value()?,
                        _ => _ = item.more.insert(name.into_owned(), map.next_value()?),
                    }
                }
                item.id = id.ok_or_else(|| Error::missing_field("id"))?;
                item.kind = kind.ok_or_else(|| Error::missing_field("kind"))?;
                item.path = path.ok_or_else(|| Error::missing_field("path"))?;
                item.unix = unix.ok_or_else(|| Error::missing_field("unix"))?;
                Ok(item)
            }
        }
        d.deserialize_map(Fields)
    }
}

fn is_zero32(v: &u32) -> bool {
    *v == 0
}

fn is_zero64(v: &u64) -> bool {
    *v == 0
}

/// `Item::source` of a saved replay.
pub const REPLAY: &str = "Replay";

/// In `Item::more`: where ShareX had the file.
pub const SHAREX_PATH: &str = "sharex_path";

impl Item {
    pub fn file_name(&self) -> String {
        std::path::Path::new(&self.path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.clone())
    }

    /// What it is, in a word.
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            Kind::Image => "Image",
            Kind::Video => "Video",
            // (The exact copy of a recording moves too.)
            Kind::Gif if Path::new(&self.path).extension().is_some_and(|e| e.eq_ignore_ascii_case("webp")) => "WebP",
            Kind::Gif => "GIF",
            Kind::File => "File",
        }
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

    /// Its file has another place now. ShareX still knows the old one, so that is kept: a later
    /// import finds the entry by it.
    pub fn moved_to(&mut self, new: &std::path::Path) {
        let old = std::mem::replace(&mut self.path, new.to_string_lossy().into_owned());
        if ["ShareX", "Imported"].contains(&self.source.as_str()) {
            self.more.entry(SHAREX_PATH).or_insert_with(|| old.into());
        }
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
    crate::folders::data_dir().join("history.jsonl")
}

/// The text of a history file, empty when there is none. One damaged line doesn't take the others with it.
fn read(p: &Path) -> std::io::Result<String> {
    match when_free(SHORT_WAIT, files::used, || std::fs::read(p)) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// Loads every item.
pub fn load() -> Vec<Item> {
    let text = match read(&path()) {
        Ok(text) => text,
        // (It stays as it is: each change reads the file again.)
        Err(e) => {
            crate::faults::say(format!("Couldn't read {}: {e}", path().display()));
            return Vec::new();
        }
    };
    let read = read_lines(&text);
    // A file written before lines were kept small is written again in the small form once. What was removed
    // may not stay: the program can have ended just before it was taken out. Lines that were only replaced can wait.
    if !read.removed.is_empty() || read.old_form || read.replaced > 50 {
        tidy_soon();
    }
    read.lines.into_iter().map(|(item, _)| item).collect()
}

/// What a history file's text says.
#[derive(Default)]
struct Lines<'a> {
    /// The items, each with its line.
    lines: Vec<(Item, &'a str)>,
    /// The newest lines of the items that this version can't read, such as those of a kind that only a newer
    /// one has: id, time and line. (A damaged line isn't one.)
    unread: Vec<(u64, u64, &'a str)>,
    /// Lines that nobody can read: something damaged the file.
    damaged: Vec<&'a str>,
    /// The items that a line takes out, if no later one has them again.
    removed: HashSet<u64>,
    /// Those that a line takes out and a later one has again.
    back: HashSet<u64>,
    /// How many lines a later one stands for.
    replaced: usize,
    /// A line from before they were kept small.
    old_form: bool,
}

/// Does this line take its item out of the history?
fn removes(path: &str) -> bool {
    path.is_empty()
}

/// The items in a history file's text: later lines with the same id replace earlier ones,
/// and a line with an empty path removes the item.
pub fn parse(text: &str) -> Vec<Item> {
    parse_all(text).0
}

/// The same, and how many lines couldn't be read.
pub fn parse_all(text: &str) -> (Vec<Item>, usize) {
    let read = read_lines(text);
    let unread = read.damaged.iter().filter(|l| **l != copies::LOST).count() + read.unread.len();
    (read.lines.into_iter().map(|(item, _)| item).collect(), unread)
}

fn read_lines(text: &str) -> Lines<'_> {
    #[derive(Deserialize)]
    struct Any {
        id: u64,
        #[serde(default)]
        unix: u64,
    }
    let mut read = Lines::default();
    let mut clock = crate::naming::clock();
    // (On one thread: several aren't faster, as each text of an item is a piece of memory, and they leave
    // more of it behind.)
    for line in text.lines() {
        match serde_json::from_str::<Item>(line) {
            Ok(mut item) => {
                // (The clock can't go further than the year 9999 on every system.)
                if item.unix > 253_402_300_799 {
                    item.unix = 0;
                }
                read.old_form |= !item.time.is_empty();
                if item.unix > 0 {
                    item.time = clock(std::time::UNIX_EPOCH + std::time::Duration::from_secs(item.unix)).text();
                }
                if !read.unread.is_empty() {
                    read.unread.retain(|l| l.0 != item.id);
                }
                read.lines.push((item, line));
            }
            Err(_) => {
                if let Ok(any) = serde_json::from_str::<Any>(line) {
                    read.unread.retain(|l| l.0 != any.id);
                    read.unread.push((any.id, any.unix, line));
                } else if !line.trim().is_empty() {
                    read.damaged.push(line);
                }
            }
        }
    }
    let before = read.lines.len();
    last_of_each(&mut read.lines, |(item, _)| item.id, |(item, _)| {
        removes(&item.path) && {
            read.removed.insert(item.id);
            true
        }
    });
    read.replaced = before - read.lines.len();
    if !read.removed.is_empty() {
        let there = read.lines.iter().map(|(item, _)| item.id).chain(read.unread.iter().map(|l| l.0));
        read.back.extend(there.filter(|id| read.removed.remove(id)));
    }
    read
}

/// So many lines are worth a thread of their own.
const LEAST_LINES: usize = 2000;

/// Leaves of all with the same id the last one, in the place of the first. One that `removes` takes them out.
fn last_of_each<T>(all: &mut Vec<T>, id: impl Fn(&T) -> u64, mut removes: impl FnMut(&T) -> bool) {
    let mut stays = vec![true; all.len()];
    let mut at: HashMap<u64, usize> = HashMap::with_capacity(all.len());
    for n in 0..all.len() {
        let id = id(&all[n]);
        if removes(&all[n]) {
            stays[n] = false;
            if let Some(first) = at.remove(&id) {
                stays[first] = false;
            }
        } else if let Some(&first) = at.get(&id) {
            all.swap(first, n);
            stays[n] = false;
        } else {
            at.insert(id, n);
        }
    }
    let mut stays = stays.into_iter();
    all.retain(|_| stays.next() == Some(true));
}

/// An item as far as a look over all of them needs it: much less work than `parse`.
#[derive(Deserialize)]
pub struct Place<'a> {
    pub id: u64,
    pub kind: Kind,
    #[serde(borrow)]
    pub path: Cow<'a, str>,
    pub unix: u64,
    #[serde(skip)]
    line: &'a str,
}

fn place(line: &str) -> Option<Place<'_>> {
    serde_json::from_str::<Place>(line).ok().map(|p| Place { line, ..p })
}

impl Place<'_> {
    pub fn item(&self) -> Option<Item> {
        parse(self.line).pop()
    }
}

/// The same items as `parse` gives, in the same order.
pub fn places_in(text: &str) -> Vec<Place<'_>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut all = crate::cores::parts(&lines, LEAST_LINES, |_, lines| lines.iter().filter_map(|line| place(line)).collect());
    last_of_each(&mut all, |p| p.id, |p| removes(&p.path));
    all
}

/// What is done to a history file.
enum Change {
    /// Lines for its end.
    Lines(String),
    /// What `leave` left: its file goes once these lines are written.
    Left(String),
    /// `put_back`: those of its items that come back, and the others of their seconds.
    Back(Vec<(bool, Item)>),
    Edit(Box<dyn Fn(&mut Vec<Item>) + Send>),
}

/// The changes that couldn't be written, oldest first. They go in, once, before anything newer does.
static KEPT: Mutex<Vec<Change>> = Mutex::new(Vec::new());

fn kept() -> std::sync::MutexGuard<'static, Vec<Change>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

fn write_kept(p: &Path, kept: &mut Vec<Change>) -> std::io::Result<()> {
    while let Some(change) = kept.first() {
        match change {
            Change::Lines(lines) => add_lines(p, lines, |f, b| f.write_all(b))?,
            Change::Left(lines) => {
                add_lines(p, lines, |f, b| f.write_all(b))?;
                let _ = std::fs::remove_file(p.with_extension("left"));
            }
            Change::Back(all) => {
                if let Some(dir) = p.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let _turn = turn(p)?;
                let now = if all.iter().all(|(back, _)| *back) { String::new() } else { read(p)? };
                let lines = in_order(all, &now);
                add_in_turn(p, &lines, |f, b| f.write_all(b))?;
            }
            Change::Edit(edit) => change_file(p, edit)?,
        }
        kept.remove(0);
    }
    Ok(())
}

/// Write what couldn't be written before. Whether nothing is left.
pub fn write_left() -> bool {
    write_kept(&path(), &mut kept()).is_ok()
}

/// The last thing before the end: what still can't be written waits in a file of its own for the next start.
/// Whether nothing is lost.
pub fn leave() -> bool {
    let p = path();
    let mut kept = kept();
    write_kept(&p, &mut kept).is_ok() || leave_beside(&p, &kept)
}

fn leave_beside(p: &Path, kept: &[Change]) -> bool {
    let lines = |c: &Change| match c {
        Change::Lines(lines) | Change::Left(lines) => lines.clone(),
        Change::Back(all) => in_order(all, ""),
        Change::Edit(_) => String::new(),
    };
    let lines: String = kept.iter().map(lines).collect();
    let all = !kept.iter().any(|c| matches!(c, Change::Edit(_)));
    (lines.is_empty() || crate::savefile::write_whole(&p.with_extension("left"), lines.as_bytes()).is_ok()) && all
}

/// What `leave` left, at a start.
pub fn take_left() {
    if let Ok(lines) = std::fs::read_to_string(path().with_extension("left")) {
        // (Not written now either, the file stays until it is.)
        save(Change::Left(lines));
    }
}

/// Whether it's written. When it isn't, that was said, and it's tried again until it is.
fn save(change: Change) -> bool {
    let p = path();
    let mut kept = kept();
    // (While others wait, that thread writes them all: the window doesn't stand still for each.)
    let waits = !kept.is_empty();
    match (kept.last_mut(), change) {
        (Some(Change::Lines(all)), Change::Lines(new)) => *all += &new,
        (_, change) => kept.push(change),
    }
    if waits {
        return false;
    }
    let written = crate::safecopy::check(&p, write_kept(&p, &mut kept));
    if !written {
        std::thread::spawn(|| {
            let mut secs = 2;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(secs));
                if write_left() {
                    tidy_soon();
                    break;
                }
                secs = (secs * 2).min(10);
            }
        });
    }
    written
}

/// Whether it was written (see `save`).
pub fn append(item: &Item) -> bool {
    serde_json::to_string(item).is_ok_and(|line| save(Change::Lines(line + "\n")))
}

/// The items as they are now, all of them or none, on the disk before this returns.
pub fn append_synced(p: &Path, items: &[Item]) -> std::io::Result<()> {
    let lines = items.iter().map(|i| serde_json::to_string(i).map(|l| l + "\n")).collect::<Result<String, _>>()?;
    crate::savefile::stand_in_full(p)?;
    let mut kept = kept();
    if p == path() {
        write_kept(p, &mut kept)?;
    }
    add_lines(p, &lines, |f, b| f.write_all(b).and_then(|()| f.sync_all()))
}

/// Lines at the end of a history file, all of them or nothing: on a full drive a part of them can be
/// written, and the next line would be glued to that. An end that was left so gets a line of its own.
/// Another Sharecrab can write too: one at a time.
fn add_lines(p: &Path, lines: &str, write: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>) -> std::io::Result<()> {
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _turn = turn(p)?;
    add_in_turn(p, lines, write)
}

fn add_in_turn(p: &Path, lines: &str, write: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>) -> std::io::Result<()> {
    let mut f = when_free(SHORT_WAIT, files::used, || files::open_alone(p))?;
    let end = f.seek(SeekFrom::End(0))?;
    let mut last = [b'\n'];
    if end > 0 {
        f.seek(SeekFrom::End(-1))?;
        f.read_exact(&mut last)?;
    }
    let start = if last == [b'\n'] { "" } else { "\n" };
    let start = if end == 0 && copies::lost(p, "") { copies::LOST.to_string() + "\n" } else { start.to_string() };
    let written = write(&mut f, format!("{start}{lines}").as_bytes());
    if written.is_err() {
        let _ = f.set_len(end);
    }
    written
}

/// All of a history file new.
fn write_all_of(p: &Path, text: &str) -> std::io::Result<()> {
    put_when_free(p, || crate::savefile::write_synced(p, text.as_bytes()))
}

/// `write` puts a new file in the place of `p`.
fn put_when_free(p: &Path, write: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<()> {
    // (Linux puts it there while others write in the old one: it waits for them. On Windows `write` does.)
    #[cfg(not(windows))]
    let _alone = files::open_alone(p);
    #[cfg(windows)]
    let _ = p;
    write()
}

/// The turn to write a history file, held until it's dropped. It is a lock on a file beside it,
/// because a rewrite puts a new history file in the old one's place.
fn turn(p: &Path) -> std::io::Result<Turn> {
    // (Without a queue one could be unlucky at every try. Linux has one in `open_alone`.)
    #[cfg(windows)]
    let queue = files::Placing::start(p);
    let lock = when_free(SHORT_WAIT, files::used, || files::open_alone(&p.with_extension("lock")))?;
    Ok(Turn {
        _lock: lock,
        #[cfg(windows)]
        _queue: queue,
    })
}

/// (Let go in this order.)
struct Turn {
    _lock: std::fs::File,
    #[cfg(windows)]
    _queue: files::Placing,
}

/// Bring over the history of a run that had to use the temporary folder (Documents was on a drive
/// that wasn't there yet), once. The captures stay where they are.
pub fn take_over(from: &std::path::Path, to: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(from) else { return };
    if from == to {
        return;
    }
    let Ok(there) = read(to).map(|t| parse(&t)) else { return };
    let new: String = parse(&text).iter().filter(|i| there.iter().all(|t| t.id != i.id)).filter_map(|i| serde_json::to_string(i).ok()).map(|l| l + "\n").collect();
    let added = add_lines(to, &new, |f, b| f.write_all(b).and_then(|()| f.sync_all()));
    if added.is_ok() {
        // (Kept under another name: a line that can't be read isn't lost with it.)
        let _ = std::fs::rename(from, from.with_extension("jsonl.added"));
    }
}

/// Change the history (after deletes and imports, and to keep it compact). The file is read again
/// first, so lines that another Sharecrab wrote stay: `edit` changes only the lines it's about.
pub fn change(edit: impl Fn(&mut Vec<Item>) + Send + 'static) {
    save(Change::Edit(Box::new(edit)));
    tidy_soon();
}

fn change_file(p: &Path, edit: impl FnOnce(&mut Vec<Item>)) -> std::io::Result<()> {
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _turn = turn(p)?;
    // (One that can't be read stays as it is.)
    let old = read(p)?;
    let read = read_lines(&old);
    if let Err(e) = copies::back_up(p, &old, &read) {
        crate::applog::line(&format!("Error: the copy of the history in Backup couldn't be written: {e}"));
    }
    let mut damaged = copies::damaged(&read);
    if copies::lost(p, &old) {
        damaged.push(copies::LOST);
    }
    let mut items: Vec<Item> = read.lines.into_iter().map(|(item, _)| item).collect();
    let mut gone: HashSet<u64> = items.iter().map(|i| i.id).collect();
    edit(&mut items);
    items.iter().for_each(|i| _ = gone.remove(&i.id));
    let mut lines: Vec<(u64, u64, String)> = items.iter().filter_map(|i| Some((i.id, i.unix, serde_json::to_string(i).ok()?))).collect();
    lines.extend(read.unread.into_iter().filter(|l| !gone.contains(&l.0)).map(|(id, unix, line)| (id, unix, line.to_string())));
    // Oldest first, as lines are added.
    lines.sort_by_key(|l| l.1);
    // (What is still to be done in the copies stays written down.)
    write_all_of(p, &in_lines(&damaged, lines.iter().map(|l| (l.0, &*l.2)), read.removed.into_iter().chain(read.back).collect()))
}

/// The text of a history file. `told`: the items that were taken out, or taken out and put back, and whose lines
/// have to say so.
fn in_lines<'a>(damaged: &[&str], lines: impl Iterator<Item = (u64, &'a str)>, mut told: HashSet<u64>) -> String {
    let mut text: String = damaged.iter().flat_map(|l| [*l, "\n"]).collect();
    for (id, line) in lines {
        if told.remove(&id) {
            text += &removal(id);
        }
        text.extend([line, "\n"]);
    }
    text.extend(told.into_iter().map(removal));
    text
}

/// Take items out of the history. One line at the end for each does it, for every version of Sharecrab, however
/// long the history is. What was there of an item leaves the file right after, off this thread. When the program
/// ends in between, the next start does that.
pub fn remove(ids: &[u64]) {
    save(Change::Lines(ids.iter().map(|id| removal(*id)).collect()));
    tidy_soon();
}

/// `back` are in the history again. `all`: the history, the newest first. The others of the same seconds are written
/// anew too, as only the order of the lines tells which of those is newer.
pub fn put_back(back: &HashSet<u64>, all: &[Item]) {
    let seconds: HashSet<u64> = all.iter().filter(|i| back.contains(&i.id)).map(|i| i.unix).collect();
    save(Change::Back(all.iter().filter(|i| seconds.contains(&i.unix)).map(|i| (back.contains(&i.id), i.clone())).collect()));
    tidy_soon();
}

/// Their lines, the oldest first. `now`, the history's text: another Sharecrab can have changed or removed one of those
/// that were there all the time. (A line that is written again stays in its place, unless its item was removed before.)
fn in_order(all: &[(bool, Item)], now: &str) -> String {
    let others: HashSet<u64> = all.iter().filter(|(back, _)| !back).map(|(_, i)| i.id).collect();
    let now: HashMap<u64, &str> = if others.is_empty() { HashMap::new() } else { places_in(now).into_iter().filter(|p| others.contains(&p.id)).map(|p| (p.id, p.line)).collect() };
    let line = |(back, item): &(bool, Item)| if *back { serde_json::to_string(item).ok() } else { now.get(&item.id).map(|l| l.to_string()) };
    all.iter().rev().filter_map(|one| Some(removal(one.1.id) + &line(one)? + "\n")).collect()
}

/// The items of a history file as the lists have them: the newest first, also those of the same second.
pub fn newest_first(items: &mut [Item]) {
    items.reverse();
    items.sort_by_key(|i| std::cmp::Reverse(i.unix));
}

fn removal(id: u64) -> String {
    format!("{{\"id\":{id},\"kind\":\"Image\",\"path\":\"\",\"unix\":0}}\n")
}

/// Take what later lines replace or remove out of the file, on a thread of its own. Many removals at once need
/// few rewrites: one that is asked for and hasn't begun takes them all.
fn tidy_soon() {
    tidy_again(0);
}

/// `tries`: how often it failed since it was asked for.
fn tidy_again(tries: u32) {
    static ASKED: AtomicBool = AtomicBool::new(false);
    static WAITS: AtomicBool = AtomicBool::new(false);
    static ONE: Mutex<()> = Mutex::new(());
    if ASKED.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::working::spawn_as(crate::faults::Code::Lists, move || {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        ASKED.store(false, Ordering::SeqCst);
        // (No reason to disturb anybody: the change itself is saved, and the next start does this too.)
        if let Err(e) = tidy(&path()) {
            crate::applog::line(&format!("Error: the history couldn't be made tidy: {e}"));
            // (A copy can be in use for long. The pauses grow to 43 minutes.)
            if !WAITS.swap(true, Ordering::SeqCst) {
                crate::faults::spawn(crate::faults::Code::Lists, move || {
                    std::thread::sleep(std::time::Duration::from_secs(5 << tries.min(9)));
                    WAITS.store(false, Ordering::SeqCst);
                    tidy_again(tries + 1);
                });
            }
        }
    });
}

/// (The window can add a line meanwhile: the file is held only to put the new one in its place.)
fn tidy(p: &Path) -> std::io::Result<()> {
    let mut again = false;
    // (What another Sharecrab writes each time is left for the next start.)
    for _ in 0..10 {
        let mut old = read(p)?;
        if !old.is_empty() && !old.ends_with('\n') {
            // A line that is being written now, or one that was cut off: nobody writes in one's turn.
            let _turn = turn(p)?;
            old = read(p)?;
        }
        let read = read_lines(&old);
        if !again && read.removed.is_empty() && !read.old_form && read.replaced == 0 {
            return Ok(());
        }
        // (When a copy can't be written now, the lines that say what to do there stay until it can.)
        let copied = copies::renew(p, &old, &read);
        let text = tidied(&read, copied.is_err());
        // (Written before its turn: a line that the window adds may not wait for the drive.)
        let new = if text == old { None } else { Some(crate::savefile::Half::synced(p, text.as_bytes())?) };
        let _turn = turn(p)?;
        // (Another Sharecrab can have written all of it anew. Then the copy may be older than its own.)
        let now = self::read(p)?;
        let Some(added) = now.strip_prefix(&*old).filter(|added| !again || added.is_empty()) else {
            again = true;
            continue;
        };
        if let Some(new) = new {
            let added = added.trim_start_matches('\n');
            if !added.is_empty() {
                new.add(added.as_bytes())?;
            }
            put_when_free(p, || new.place(p))?;
        }
        return copied.map_err(|e| std::io::Error::other(format!("a copy in Backup: {e}")));
    }
    Err(files::in_use())
}

/// The text with one line for each item, oldest first, and if `told` with those that take items out.
fn tidied(read: &Lines, told: bool) -> String {
    // (The lines stay as they are, but for those from before they were kept small.)
    let small = |item: &Item, line| if read.old_form { serde_json::to_string(item).map_or(Cow::Borrowed(line), Cow::Owned) } else { Cow::Borrowed(line) };
    let mut lines: Vec<(u64, u64, Cow<str>)> = read.lines.iter().map(|(item, line)| (item.id, item.unix, small(item, *line))).collect();
    lines.extend(read.unread.iter().map(|(id, unix, line)| (*id, *unix, Cow::Borrowed(*line))));
    lines.sort_by_key(|l| l.1);
    let told = if told { read.removed.union(&read.back).copied().collect() } else { HashSet::new() };
    in_lines(&copies::damaged(read), lines.iter().map(|l| (l.0, &*l.2)), told)
}

/// Each of `changed` takes the place of the item with its id, or is added.
pub fn put(items: &mut Vec<Item>, changed: Vec<Item>) {
    let mut at: HashMap<u64, usize> = items.iter().enumerate().map(|(n, i)| (i.id, n)).collect();
    for item in changed {
        match at.get(&item.id) {
            Some(&n) => items[n] = item,
            None => {
                at.insert(item.id, items.len());
                items.push(item);
            }
        }
    }
}

/// Where a file is, and where ShareX had it, as one text for each file.
pub fn places(i: &Item) -> impl Iterator<Item = String> + use<> {
    let name = |p: &str| crate::os::files::one_name(Path::new(p));
    [Some(name(&i.path)), i.more.get(SHAREX_PATH).and_then(|p| p.as_str()).map(name)].into_iter().flatten()
}

/// Add those of `new` whose id and file aren't listed yet (also not at the place where ShareX had it). How many were added.
/// Two entries of one file in `new` stay two: each upload of a file has a link of its own.
pub fn add_missing(items: &mut Vec<Item>, new: Vec<Item>) -> usize {
    let mut ids: std::collections::HashSet<u64> = items.iter().map(|i| i.id).collect();
    let paths: std::collections::HashSet<String> = items.iter().flat_map(places).collect();
    let before = items.len();
    items.extend(new.into_iter().filter(|i| !paths.contains(&crate::os::files::one_name(Path::new(&i.path))) && ids.insert(i.id)));
    items.len() - before
}

/// The same for the window's list, in the order that the file gives at the next start.
pub fn add_to_list(items: &mut Vec<Item>, new: Vec<Item>) -> usize {
    let there = items.len();
    let added = add_missing(items, new);
    items[there..].reverse();
    items.rotate_right(added);
    items.sort_by_key(|i| std::cmp::Reverse(i.unix));
    added
}

/// What ShareX made before.
#[derive(Default)]
pub struct Previous {
    pub items: Vec<Item>,
    /// Folders that couldn't be opened.
    pub shut: Vec<PathBuf>,
    /// Its custom folders whose drive isn't there now.
    pub away: Vec<PathBuf>,
}

/// First start: list captures made earlier with ShareX (Documents\ShareX\Screenshots, or its
/// custom folder) so switching over keeps them. Files are only listed, never moved.
/// `again`: only the custom folders are looked at whose drive wasn't there before (`then`; without a name all of them).
pub fn import_previous(again: bool, then: &[PathBuf]) -> Previous {
    // (One folder can be written in several ways.)
    let name = |p: &Path| PathBuf::from(crate::os::files::one_name(p));
    // (When the folder was moved, captures from before are still in the old one.)
    let own = crate::folders::documents_dirs().into_iter().map(|d| d.join("ShareX")).find(|d| d.is_dir());
    let moved = crate::sharex_import::find_local().filter(|p| Some(name(p)) != own.as_deref().map(name));
    let bases: Vec<PathBuf> = moved.into_iter().chain(own).collect();
    let named = || {
        let text = std::fs::read_to_string(bases.first()?.join("ApplicationConfig.json")).ok()?;
        let v = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')).ok()?;
        // (A folder of another system is none here, and no drive to wait for.)
        Some(crate::sharex_import::custom_folders(&v).filter(|p| p.is_absolute()).collect::<Vec<_>>())
    };
    // (Those that were away are known, also when ShareX is gone by now.)
    let named = if again && !then.is_empty() { then.to_vec() } else { named().unwrap_or_default() };
    let (mut roots, mut away) = (bases.iter().map(|b| b.join("Screenshots")).collect::<Vec<_>>(), Vec::new());
    roots.retain(|r| !again && r.exists());
    for root in named {
        if !crate::os::files::drive_there(&root) {
            away.push(root);
            continue;
        }
        // (One can be inside the other.)
        roots.retain(|r| !name(r).starts_with(name(&root)));
        if !roots.iter().any(|r| name(&root).starts_with(name(r))) {
            roots.push(root);
        }
    }
    let (mut own_id, mut clock) = (ids_beside(&[]), crate::naming::clock());
    let (mut files, mut shut) = (Vec::new(), Vec::new());
    for root in roots {
        let (found, closed) = crate::sharex_import::media_files(&root);
        files.extend(found);
        shut.extend(closed);
    }
    let mut items: Vec<Item> = files
        .into_iter()
        .map(|(p, len, modified)| {
            let unix = modified
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            Item {
                id: own_id(unix),
                kind: crate::sharex_import::kind(&p),
                path: p.to_string_lossy().into_owned(),
                time: clock(modified).text(),
                unix,
                url: String::new(),
                uploads: Vec::new(),
                source: "Imported".into(),
                width: 0,
                height: 0,
                bytes: len,
                window: String::new(),
                more: Default::default(),
            }
        })
        .collect();
    items.sort_by_key(|i| std::cmp::Reverse(i.unix));
    Previous { items, shut, away }
}

/// What the person's clock showed at a time.
pub fn local_time_text(t: std::time::SystemTime) -> String {
    crate::naming::clock()(t).text()
}

pub fn new_id() -> u64 {
    (crate::naming::unix_time() << 20) | (crate::naming::random_u64() & 0xFFFFF)
}

/// Ids for many new items, by their second: none has that of another one or of `items`. (All files of a folder that
/// was unpacked can have the same second, and the history goes by the id.)
pub fn ids_beside(items: &[Item]) -> impl FnMut(u64) -> u64 + use<> {
    let mut taken: std::collections::HashSet<u64> = items.iter().map(|i| i.id).collect();
    move |unix| loop {
        let id = (unix << 20) | (crate::naming::random_u64() & 0xFFFFF);
        if taken.insert(id) {
            return id;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_was_away_needs_no_sharex() {
        const NAME: &str = "history::tests::a_folder_that_was_away_needs_no_sharex";
        let Some(home) = crate::oldfiles::in_a_folder_of_its_own(NAME) else { return };
        let shots = home.join("shots");
        std::fs::create_dir_all(&shots).unwrap();
        std::fs::write(shots.join("a.png"), b"png").unwrap();
        assert_eq!(import_previous(true, &[shots]).items.len(), 1);
    }

    /// (The captures in the others were listed the first time, and can have been removed since.)
    #[cfg(windows)]
    #[test]
    fn only_the_folder_that_was_away_is_looked_at_again() {
        const NAME: &str = "history::tests::only_the_folder_that_was_away_is_looked_at_again";
        let Some(home) = crate::oldfiles::in_a_folder_of_its_own(NAME) else { return };
        let (sharex, second) = (home.join("Documents").join("ShareX"), home.join("second"));
        let shots = sharex.join("Screenshots");
        for folder in [&shots, &second] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("a.png"), b"png").unwrap();
        }
        let settings = |one: &Path, two: &Path| {
            let all = serde_json::json!({"UseCustomScreenshotsPath": true, "CustomScreenshotsPath": one, "CustomScreenshotsPath2": two});
            std::fs::write(sharex.join("ApplicationConfig.json"), all.to_string()).unwrap();
        };
        // (Q: must not be there.)
        settings(Path::new(r"Q:\gone"), &second);
        let first = import_previous(false, &[]);
        assert!(first.away == [PathBuf::from(r"Q:\gone")] && first.items.len() == 2);
        let later = import_previous(true, &first.away);
        assert!(later.away == first.away && later.items.is_empty(), "listed the first time");
        // One folder in two ways is one.
        settings(Path::new(&shots.to_string_lossy().to_lowercase()), &second);
        assert_eq!(import_previous(false, &[]).items.len(), 2);
    }

    #[test]
    fn files_of_one_second_have_their_own_ids() {
        let line = |id: u64| format!("{{\"id\":{id},\"kind\":\"Image\",\"path\":\"/{id}.png\",\"unix\":1700000000}}\n");
        let mut own_id = ids_beside(&[]);
        let items = parse(&(0..10_000).map(|_| line(own_id(1_700_000_000))).collect::<String>());
        let mut own_id = ids_beside(&items);
        let more: String = items.iter().map(|i| line(i.id)).chain((0..10_000).map(|_| line(own_id(1_700_000_000)))).collect();
        assert_eq!((items.len(), parse(&more).len()), (10_000, 20_000));
    }

    /// Its lines can't be written at the start either: a kill then doesn't lose them.
    #[test]
    fn what_was_left_stays_until_it_is_written() {
        if crate::oldfiles::in_a_folder_of_its_own("history::tests::what_was_left_stays_until_it_is_written").is_none() {
            return;
        }
        let (p, left) = (path(), path().with_extension("left"));
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(&left, "{\"id\":5,\"kind\":\"Image\",\"path\":\"/5.png\",\"unix\":1700000000}\n").unwrap();
        take_left();
        assert!(left.exists());
        // (Another change that waits too.)
        remove(&[7]);
        std::fs::remove_dir(&p).unwrap();
        assert!(write_left());
        assert!(!left.exists() && load().iter().map(|i| i.id).eq([5]));
    }

    #[test]
    fn a_time_that_no_clock_has() {
        assert_eq!(parse(r#"{"id":1,"kind":"Image","path":"/a.png","unix":18446744073709551615}"#)[0].unix, 0);
    }

    #[test]
    fn a_moving_webp_is_named_so() {
        let of = |kind, path: &str| parse(&format!("{{\"id\":1,\"kind\":\"{kind}\",\"path\":\"{path}\",\"unix\":1}}"))[0].kind_name();
        assert_eq!([of("Gif", "/a/b.webp"), of("Gif", "/a/b.gif"), of("Image", "/a/b.webp"), of("Video", "/a/b.mp4")], ["WebP", "GIF", "Image", "Video"]);
    }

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

    /// A full drive: nothing of the new line stays, and half a line from before doesn't take the next one.
    #[test]
    fn a_line_is_written_whole_or_not_at_all() {
        let p = std::env::temp_dir().join(format!("sharecrab-history-{}.jsonl", crate::naming::random_u64()));
        let line = |id: u32| format!("{{\"id\":{id},\"kind\":\"Image\",\"path\":\"C:/x/{id}.png\",\"unix\":1}}\n");
        let ids = || parse(&std::fs::read_to_string(&p).unwrap()).iter().map(|i| i.id).collect::<Vec<_>>();
        let all = |f: &mut std::fs::File, b: &[u8]| f.write_all(b);
        add_lines(&p, &line(1), all).unwrap();
        let full = |f: &mut std::fs::File, b: &[u8]| f.write_all(&b[..b.len() / 2]).and(Err(std::io::ErrorKind::StorageFull.into()));
        assert!(add_lines(&p, &line(2), full).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), line(1));
        // Left by a version that didn't cut it off, and a whole line without its end.
        for (left, after) in [(&line(3)[..20], vec![1, 4]), (line(5).trim_end(), vec![1, 4, 5, 4])] {
            std::fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(left.as_bytes()).unwrap();
            add_lines(&p, &line(4), all).unwrap();
            assert_eq!(ids(), after.into_iter().fold(vec![], |mut v, i| { if !v.contains(&i) { v.push(i) } v }));
        }
        // Several at the same time.
        std::fs::remove_file(&p).unwrap();
        std::thread::scope(|s| (0..4).for_each(|t| _ = s.spawn({ let p = &p; move || (1..=25).for_each(|n| add_lines(p, &line(t * 100 + n), all).unwrap()) })));
        assert_eq!(ids().len(), 100);
        // The whole file is written once the one that adds a line is done.
        let (holds, held) = std::sync::mpsc::channel();
        let slow = move |f: &mut std::fs::File, b: &[u8]| {
            holds.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            f.write_all(b)
        };
        std::thread::scope(|s| {
            s.spawn(|| add_lines(&p, &line(1000), slow).unwrap());
            held.recv().unwrap();
            write_all_of(&p, &line(7)).unwrap();
        });
        assert_eq!(ids(), [7]);
        std::fs::remove_file(p).unwrap();
    }

    /// Two Sharecrabs on the same history: a change by one keeps what the other wrote meanwhile.
    #[test]
    fn a_change_keeps_the_other_copys_lines() {
        let dir = std::env::temp_dir().join(format!("sharecrab-history-{}", crate::naming::random_u64()));
        let p = dir.join("history.jsonl");
        let line = |id: u32| format!("{{\"id\":{id},\"kind\":\"Image\",\"path\":\"C:/x/{id}.png\",\"unix\":{id}}}\n");
        let item = |id: u32| parse(&line(id)).remove(0);
        let ids = || parse(&std::fs::read_to_string(&p).unwrap()).iter().map(|i| i.id).collect::<Vec<_>>();
        let all = |f: &mut std::fs::File, b: &[u8]| f.write_all(b);
        change_file(&p, |items| put(items, vec![item(2), item(1)])).unwrap();
        assert_eq!(ids(), [1, 2]);
        // The other one added a line since this one read the file.
        add_lines(&p, &line(3), all).unwrap();
        change_file(&p, |items| items.retain(|i| i.id != 1)).unwrap();
        assert_eq!(ids(), [2, 3]);
        // And one that is added while the file is changed waits its turn.
        let (inside, is_inside) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                change_file(&p, |items| {
                    inside.send(()).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    items.retain(|i| i.id != 2);
                })
                .unwrap()
            });
            is_inside.recv().unwrap();
            add_lines(&p, &line(4), all).unwrap();
        });
        assert_eq!(ids(), [3, 4]);
        // A restore adds what's missing; neither a listed id nor a listed file comes twice.
        let mut same_file = item(9);
        same_file.path = if cfg!(windows) { "c:/X/3.PNG".into() } else { item(3).path };
        change_file(&p, |items| assert_eq!(add_missing(items, vec![item(4), same_file, item(5), item(5)]), 1)).unwrap();
        assert_eq!(ids(), [3, 4, 5]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Removed with one line, and then really gone from the file: also when the program ended in between.
    #[test]
    fn a_removed_entry_leaves_the_file() {
        let dir = std::env::temp_dir().join(format!("sharecrab-removed-{}", crate::naming::random_u64()));
        let p = dir.join("history.jsonl");
        let all = |f: &mut std::fs::File, b: &[u8]| f.write_all(b);
        let file = || std::fs::read_to_string(&p).unwrap();
        // (Of a kind that only a newer version has.)
        let newer = r#"{"id":5,"kind":"Sound","path":"b.wav","unix":6,"length":3}"#.to_string() + "\n";
        let before = a_line(1, "one") + &a_line(2, "secret") + &a_line(2, "secret again") + &newer + &a_line(3, "three");
        add_lines(&p, &before, all).unwrap();
        add_lines(&p, &removal(2), all).unwrap();
        // The program ends here: the next start doesn't list it, and sees that it's still there.
        let text = file();
        let read = read_lines(&text);
        assert!(read.removed.contains(&2) && read.lines.iter().map(|l| l.0.id).eq([1, 3]));
        tidy(&p).unwrap();
        assert_eq!(file(), a_line(1, "one") + &a_line(3, "three") + &newer);
        // It isn't in the copies either.
        let copies = || std::fs::read_dir(dir.join("Backup")).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect::<Vec<_>>();
        assert_eq!(copies(), [file(), file()]);
        // One that isn't there, one that this version can't read, and the same one captured again.
        add_lines(&p, &(removal(9) + &removal(5) + &removal(1) + &a_line(1, "new")), all).unwrap();
        tidy(&p).unwrap();
        assert_eq!(file(), a_line(3, "three") + &a_line(1, "new"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Taken back within the second that others were captured in.
    #[test]
    fn what_comes_back_has_its_place() {
        let line = |id: u32| format!("{{\"id\":{id},\"kind\":\"Image\",\"path\":\"C:/x/{id}.png\",\"unix\":7}}\n");
        let before: String = (1..=5).map(line).collect();
        let mut all = parse(&before);
        newest_first(&mut all);
        assert!(all.iter().map(|i| i.id).eq([5, 4, 3, 2, 1]));
        // Those of a backup have the order of its file.
        let mut list = parse(&(line(6) + &line(7)));
        newest_first(&mut list);
        assert_eq!(add_to_list(&mut list, parse(&before)), 5);
        let mut next = parse(&(line(6) + &line(7) + &before));
        newest_first(&mut next);
        assert!(list.iter().map(|i| i.id).eq(next.iter().map(|i| i.id)));
        let all: Vec<_> = all.into_iter().map(|i| (i.id == 2 || i.id == 4, i)).collect();
        let now = before + &removal(2) + &removal(4);
        let text = now.clone() + &in_order(&all, &now);
        let ids = |text: &str| parse(text).iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(&text), [1, 2, 3, 4, 5]);
        assert_eq!(ids(&tidied(&read_lines(&text), false)), [1, 2, 3, 4, 5]);
        // Another Sharecrab has uploaded one of them meanwhile, and removed one.
        let linked = line(3).replace("\"unix\"", "\"url\":\"https://x.test/a\",\"unix\"");
        let now = now + &linked + &removal(5);
        let text = now.clone() + &in_order(&all, &now);
        assert_eq!(ids(&text), [1, 2, 3, 4]);
        assert_eq!(parse(&text)[2].url, "https://x.test/a");
    }

    /// The window goes on adding and removing while the file is made tidy.
    #[test]
    fn nothing_is_lost_while_it_is_tidied() {
        let dir = std::env::temp_dir().join(format!("sharecrab-tidy-{}", crate::naming::random_u64()));
        let p = dir.join("history.jsonl");
        let all = |f: &mut std::fs::File, b: &[u8]| f.write_all(b);
        add_lines(&p, &(1000..3000).map(|n| a_line(n, "before")).collect::<String>(), all).unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| while !done.load(Ordering::SeqCst) { tidy(&p).unwrap() });
            for n in 0..100 {
                add_lines(&p, &(a_line(n, "added") + &removal(1000 + n as u64)), all).unwrap();
            }
            done.store(true, Ordering::SeqCst);
        });
        tidy(&p).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        let mut ids: Vec<_> = parse(&text).iter().map(|i| i.id).collect();
        ids.sort_unstable();
        assert!(ids.into_iter().eq((0..100).chain(1100..3000)) && text.lines().count() == 2000);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A line that is half written while the file is read is there afterwards, and so is what comes after one
    /// that was cut off for good.
    #[test]
    fn a_half_written_line_is_waited_for() {
        let dir = std::env::temp_dir().join(format!("sharecrab-half-{}", crate::naming::random_u64()));
        let p = dir.join("history.jsonl");
        let all = |f: &mut std::fs::File, b: &[u8]| f.write_all(b);
        add_lines(&p, &(a_line(1, "one") + &a_line(2, "two") + &removal(1)), all).unwrap();
        std::thread::scope(|s| {
            let (half, wrote) = std::sync::mpsc::channel();
            let (end, ended) = std::sync::mpsc::channel();
            let file = &p;
            s.spawn(move || {
                add_lines(file, &a_line(3, "three"), |f, b| {
                    f.write_all(&b[..20])?;
                    half.send(()).unwrap();
                    // (The file isn't made tidy before the line is whole.)
                    assert!(ended.recv_timeout(std::time::Duration::from_millis(150)).is_err());
                    f.write_all(&b[20..])
                })
                .unwrap();
            });
            wrote.recv().unwrap();
            tidy(&p).unwrap();
            let _ = end.send(());
        });
        let ids = || parse(&std::fs::read_to_string(&p).unwrap()).iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(), [2, 3]);
        std::fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(&a_line(4, "cut").as_bytes()[..20]).unwrap();
        add_lines(&p, &(a_line(5, "five") + &removal(2)), all).unwrap();
        tidy(&p).unwrap();
        assert_eq!(ids(), [3, 5]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The quick look over all sees the same items as the reading of all.
    #[test]
    fn a_quick_look_sees_the_same() {
        let mut text = String::new();
        for n in 0..9000u32 {
            text += &match n % 9 {
                0 => a_line(n, "a \\\"name\\\" \\u00e5"),
                1 => removal(u64::from(n / 2)),
                2 => a_line(n / 3, "again"),
                3 => format!("{{\"id\":{},\"kind\":\"Sound\",\"path\":\"x\",\"unix\":2}}\n", n / 4),
                4 => a_line(n, "cut")[..30].to_string() + "\n",
                5 => format!("{{\"unix\":{n},\"more\":[1],\"path\":\"C:/ä.png\",\"kind\":\"Video\",\"id\":{n}}}\n"),
                _ => a_line(n, "b"),
            };
        }
        let short = |id, kind, path: &str, unix| (id, kind, path.to_string(), unix);
        let all = parse(&text);
        assert!(all.len() > 4000);
        assert!(all.iter().map(|i| short(i.id, i.kind.clone(), &i.path, i.unix)).eq(places_in(&text).iter().map(|p| short(p.id, p.kind.clone(), &p.path, p.unix))));
        let last = places_in(&text).pop().unwrap().item().unwrap();
        assert_eq!((last.id, last.time.is_empty()), (all[all.len() - 1].id, false));
    }

    #[test]
    fn a_line_is_read_by_its_names() {
        let read = |line: &str| serde_json::from_str::<Item>(line);
        let whole = r#"{"id":1,"kind":"Gif","path":"/ä.gif","unix":5,"url":"https://x.test/1","source":"Region","width":2,"height":3,"bytes":4,"uploads":[["https://x.test/1","k"]],"stars":[4],"b":null}"#;
        assert_eq!(serde_json::to_string(&read(whole).unwrap()).unwrap(), whole);
        for without in [r#""id":1,"#, r#""kind":"Gif","#, r#""path":"/ä.gif","#, r#""unix":5,"#] {
            assert!(whole.contains(without) && read(&whole.replace(without, "")).is_err(), "{without}");
        }
        for wrong in ["", "[]", "7", r#"{"id":"1","kind":"Gif","path":"","unix":5}"#, r#"{"id":1,"kind":"Sound","path":"","unix":5}"#] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }

    pub(super) fn a_line(id: u32, name: &str) -> String {
        format!("{{\"id\":{id},\"kind\":\"Image\",\"path\":\"C:/x/{name}.png\",\"unix\":1}}\n")
    }

    /// What can't be written before the end waits beside the history. (A change to all of it can't.)
    #[test]
    fn lines_that_are_left_wait_beside() {
        let dir = std::env::temp_dir().join(format!("sharecrab-left-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("history.jsonl");
        assert!(leave_beside(&p, &[]) && !p.with_extension("left").exists());
        assert!(leave_beside(&p, &[Change::Lines("a\n".into()), Change::Lines("b\n".into())]));
        assert!(!leave_beside(&p, &[Change::Edit(Box::new(|_| {})), Change::Lines("c\n".into())]));
        assert_eq!(std::fs::read_to_string(p.with_extension("left")).unwrap(), "c\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What couldn't be written is kept, and goes in once, before what is newer. Another Sharecrab's lines stay.
    #[test]
    fn what_is_kept_is_written_once() {
        let dir = std::env::temp_dir().join(format!("sharecrab-history-{}", crate::naming::random_u64()));
        let p = dir.join("history.jsonl");
        // A folder has the name: nothing can be read or written.
        std::fs::create_dir_all(&p).unwrap();
        let edit = |edit: fn(&mut Vec<Item>)| Change::Edit(Box::new(edit));
        let mut kept = vec![Change::Lines(a_line(1, "one") + &a_line(2, "old")), edit(|all| all.retain(|i| i.id != 1)), Change::Lines(a_line(2, "new"))];
        assert!(write_kept(&p, &mut kept).is_err());
        assert_eq!(kept.len(), 3);
        std::fs::remove_dir(&p).unwrap();
        // The other one writes first, and again before the next try.
        for other in [8, 9] {
            add_lines(&p, &a_line(other, "other"), |f, b| f.write_all(b)).unwrap();
            write_kept(&p, &mut kept).unwrap();
            assert!(kept.is_empty());
        }
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text, a_line(8, "other") + &a_line(2, "old") + &a_line(2, "new") + &a_line(9, "other"));
        // One that can't be changed stays the first: what is newer waits behind it.
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        kept.extend([edit(|all| all.clear()), Change::Lines(a_line(3, "three"))]);
        assert!(write_kept(&p, &mut kept).is_err());
        assert!(matches!(kept[..], [Change::Edit(_), Change::Lines(_)]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Two programs write to one history: every line is there once.
    #[test]
    fn a_second_sharecrab_writes_too() {
        const FILE: &str = "SHARECRAB_TEST_HISTORY";
        let write = |p: &Path, from: u32| {
            for n in from..from + 40 {
                let mut kept = vec![Change::Lines(a_line(n, &n.to_string()))];
                // (It's kept while the other one has the file.)
                while write_kept(p, &mut kept).is_err() {}
                assert!(kept.is_empty());
            }
        };
        if let Some(p) = std::env::var_os(FILE) {
            return write(Path::new(&p), 100);
        }
        let p = std::env::temp_dir().join(format!("sharecrab-history-{}.jsonl", crate::naming::random_u64()));
        let mut other = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "history::tests::a_second_sharecrab_writes_too"])
            .env(FILE, &p)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        // (Both at the same time.)
        crate::replay::tests::until("the other one", || p.exists() || other.try_wait().unwrap().is_some());
        write(&p, 200);
        assert!(other.wait().unwrap().success());
        let text = std::fs::read_to_string(&p).unwrap();
        let mut ids: Vec<_> = text.lines().map(|l| serde_json::from_str::<Item>(l).unwrap().id).collect();
        ids.sort();
        assert_eq!(ids, (100..140).chain(200..240).collect::<Vec<u64>>());
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn what_a_newer_version_wrote_stays() {
        let dir = std::env::temp_dir().join(format!("sharecrab-history-newer-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("history.jsonl");
        let known = |more: &str| format!(r#"{{"id":1,"kind":"Image","path":"a.png","unix":5{more}}}"#);
        let (old, new) = (r#"{"id":2,"kind":"Sound","path":"b.old","unix":6}"#, r#"{"id":2,"kind":"Sound","path":"b.wav","unix":6,"length":3}"#);
        let last = r#"{"id":3,"kind":"Image","path":"c.png","unix":7}"#;
        std::fs::write(&p, [&known(r#","stars":[4]"#), old, "{\"id\":9,\"ki", new, last, ""].join("\n")).unwrap();
        assert_eq!(parse(&std::fs::read_to_string(&p).unwrap()).len(), 2);
        change_file(&p, |items| items[0].url = "https://x.test/1".into()).unwrap();
        // (What is damaged stays, to be seen as that.)
        let expected = ["{\"id\":9,\"ki", &known(r#","url":"https://x.test/1","stars":[4]"#), new, last, ""].join("\n");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), expected);
        // An item goes with its newest line, which can't be read here.
        std::fs::write(&p, [last, r#"{"id":3,"kind":"Image","path":"c.png","unix":7,"url":[1]}"#, ""].join("\n")).unwrap();
        change_file(&p, |items| items.clear()).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "");
        // The newer one took it from the history.
        assert!(read_lines(&format!("{new}\n{}", r#"{"id":2,"kind":"Image","path":"","unix":6}"#)).unread.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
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

    /// Times with many captures: cargo test --release -- --ignored speed_with_many --nocapture --test-threads=1
    #[test]
    #[ignore]
    fn history_speed_with_many() {
        for n in super::many::COUNTS {
            let dir = std::env::temp_dir().join(format!("sharecrab-many-{:x}", crate::naming::random_u64()));
            std::fs::create_dir_all(&dir).unwrap();
            let p = dir.join("history.jsonl");
            let text = super::many::history(n, &dir);
            std::fs::write(&p, &text).unwrap();
            let said = |what: &str, job: &mut dyn FnMut()| super::many::said("history", n, what, job);
            said("read all", &mut || assert_eq!(parse(&text).len(), n));
            said("a quick look", &mut || assert_eq!(places_in(&text).len(), n));
            said("read all, and what is unknown", &mut || {
                let read = read_lines(&text);
                assert_eq!((read.lines.len(), read.unread.len()), (n, 0));
            });
            said("one line at the end", &mut || add_lines(&p, &a_line(1, "one"), |f, b| f.write_all(b)).unwrap());
            said("one removed, out of the file and its copy", &mut || {
                add_lines(&p, &removal(1), |f, b| f.write_all(b)).unwrap();
                tidy(&p).unwrap();
            });
            said("one removed, all written again", &mut || change_file(&p, |all| all.retain(|i| i.id != 1)).unwrap());
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}

/// Many captures, to measure with.
#[cfg(test)]
pub mod many {
    pub const COUNTS: [usize; 3] = [1_000, 10_000, 100_000];

    pub fn history(n: usize, dir: &std::path::Path) -> String {
        (0..n).map(|i| {
            let path = dir.join(format!("{}", 2020 + i % 7)).join(format!("firefox_{i:010}.png"));
            let url = if i % 3 == 0 { format!("https://files.example.test/{i:06x}.png") } else { String::new() };
            let mut line = serde_json::json!({"id": (1_600_000_000 + i as u64 * 1800) << 20 | i as u64, "kind": if i % 10 == 9 { "Video" } else { "Image" }, "path": path, "unix": 1_600_000_000 + i as u64 * 1800, "source": "Region", "width": 1920, "height": 1080, "bytes": 200_000 + i});
            if !url.is_empty() {
                line["url"] = url.into();
            }
            line.to_string() + "\n"
        }).collect()
    }

    /// The middle one of some runs.
    pub fn said(of: &str, n: usize, what: &str, job: &mut dyn FnMut()) {
        let mut took: Vec<f64> = (0..5).map(|_| { let t = std::time::Instant::now(); job(); t.elapsed().as_secs_f64() * 1000. }).collect();
        took.sort_by(f64::total_cmp);
        eprintln!("{of:8} {n:>7} {what:45} {:9.2} ms", took[2]);
    }
}
