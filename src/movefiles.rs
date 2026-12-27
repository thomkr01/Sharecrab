//! Moves the pictures and recordings of the history along when another screenshots folder is chosen.
//!
//! One file at a time, on a thread of its own. The history belongs to the window's thread, so all that
//! touches both the history and a file is done there. `moving.json` holds the one file under way: after
//! a crash or a power cut `repair` puts that file and its entry right.

use crate::history::Item;
use crate::locks::Mutex;
use crate::os::files::{self, one_drive, one_name, rename, taken, used, PER_SECOND};
use crate::working::InUse;
use crate::savefile::when_free;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A move didn't end: `repair` is needed.
pub fn unfinished(data: &Path) -> bool {
    record_file(data).exists()
}

/// What the window's thread has: the history, and what else holds a path.
pub trait Held {
    fn items(&self) -> &[Item];
    /// Which of them are about this file.
    fn at(&mut self, file: &Path) -> Vec<usize> {
        let name = one_name(file);
        let there = |(n, i): (usize, &Item)| (one_name(Path::new(&i.path)) == name).then_some(n);
        self.items().iter().enumerate().filter_map(there).collect()
    }
    /// The window has a question open about this file, or something waits for it.
    fn asks_about(&self, file: &Path) -> bool;
    /// These, which are all of the old file, get the new path.
    fn moved(&mut self, entries: &[usize], old: &Path, new: &Path);
}

/// (At start, before there is a window.)
impl Held for Vec<Item> {
    fn items(&self) -> &[Item] {
        self
    }
    fn asks_about(&self, _: &Path) -> bool {
        false
    }
    fn moved(&mut self, entries: &[usize], _: &Path, new: &Path) {
        entries.iter().for_each(|n| self[*n].moved_to(new));
    }
}

/// Which items are about a file, for all files at once: with a long history a look through all items for
/// each file that moves takes longer than the move.
pub struct Places(std::collections::HashMap<String, Vec<usize>>);

impl Places {
    pub fn of(items: &[Item]) -> Places {
        let mut at: std::collections::HashMap<String, Vec<usize>> = Default::default();
        for (n, i) in items.iter().enumerate() {
            at.entry(one_name(Path::new(&i.path))).or_default().push(n);
        }
        Places(at)
    }

    pub fn at(&self, file: &Path) -> Vec<usize> {
        self.0.get(&one_name(file)).cloned().unwrap_or_default()
    }

    pub fn moved(&mut self, old: &Path, new: &Path) {
        let moved = self.0.remove(&one_name(old)).unwrap_or_default();
        self.0.entry(one_name(new)).or_default().extend(moved);
    }
}

/// Something to do on the window's thread.
pub type Job = Box<dyn FnOnce(&mut dyn Held) + Send>;

#[derive(Default)]
pub struct Control {
    /// Stop after the file under way.
    pub stop: AtomicBool,
    /// Sharecrab ends: stop now, and go on at the next start.
    pub quit: AtomicBool,
    pub done: AtomicUsize,
    pub total: AtomicUsize,
}

pub struct Mover {
    /// More than one when the folder was changed twice before the first move was done.
    pub from: Vec<PathBuf>,
    pub to: PathBuf,
    /// Sharecrab's folder, with the history.
    pub data: PathBuf,
    pub control: Arc<Control>,
    pub ask: Box<dyn Fn(Job) + Send>,
    /// Copy on the same drive too.
    #[cfg(test)]
    pub copy: bool,
}

/// How a move ended.
#[derive(Debug, Default)]
pub struct Report {
    pub moved: usize,
    /// They stay in the old folder because something uses them, or because they couldn't be moved.
    pub in_use: usize,
    pub failed: usize,
    pub early: Option<Early>,
}

/// Why it ended before all files had their turn.
#[derive(Debug, PartialEq)]
pub enum Early {
    Stopped,
    Quit,
    /// This folder's drive is full.
    Full(PathBuf),
    /// This folder's drive isn't there any more. It goes on at a start with the drive.
    Gone(PathBuf),
    /// The history or `moving.json` can't be written.
    Unwritten(String),
}

/// `moving.json`.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    from: Vec<PathBuf>,
    to: PathBuf,
    file: Option<UnderWay>,
    /// The person was told that it waits.
    #[serde(default)]
    told: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct UnderWay {
    old: PathBuf,
    new: PathBuf,
    /// The copy until it is whole; none when the file is only renamed.
    part: Option<PathBuf>,
    was: Stamp,
}

/// A file's size and changed time (since 1601, as exactly as the system keeps it).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Stamp {
    size: u64,
    changed: u64,
}

impl Stamp {
    fn of(m: &std::fs::Metadata) -> Stamp {
        Stamp { size: m.len(), changed: files::changed(m) }
    }

    fn time(&self) -> SystemTime {
        // (1970, counted from 1601.)
        const EPOCH: u64 = 11_644_473_600 * PER_SECOND;
        let steps = self.changed.abs_diff(EPOCH);
        let apart = Duration::new(steps / PER_SECOND, (steps % PER_SECOND * (1_000_000_000 / PER_SECOND)) as u32);
        if self.changed < EPOCH { UNIX_EPOCH - apart } else { UNIX_EPOCH + apart }
    }
}

impl Report {
    /// What the window says at the end, and whether something went wrong.
    pub fn says(&self) -> Option<(String, bool)> {
        let n = self.moved;
        let stay = |n: usize| if n == 1 { "stays" } else { "stay" };
        let early = match &self.early {
            Some(Early::Quit) => return None,
            None => String::new(),
            Some(Early::Stopped) => return Some((format!("Stopped. {n} moved, the others stay in the old folder."), false)),
            Some(Early::Full(f)) => format!("{} {n} moved, the others stay in the old folder.", crate::savefile::is_full(f)),
            Some(Early::Gone(f)) => format!("The drive of {} is gone. {n} moved, the others follow when Sharecrab starts with the drive there.", f.display()),
            Some(Early::Unwritten(e)) => format!("{n} moved. The others follow at the next start: {e}"),
        };
        if !early.is_empty() {
            return Some((early, true));
        }
        if self.in_use + self.failed == 0 {
            return (n > 0).then(|| (format!("{n} picture{} moved.", crate::plaintext::s_of(n)), false));
        }
        let mut says = format!("{n} moved.");
        if self.in_use > 0 {
            let (k, they) = (self.in_use, if self.in_use == 1 { "it is" } else { "they are" });
            says += &format!(" {k} {} in the old folder: {they} in use.", stay(k));
        }
        if self.failed > 0 {
            says += &format!(" {} couldn't be moved and {} in the old folder.", self.failed, stay(self.failed));
        }
        Some((says, true))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum At {
    Gone,
    Right,
    Other,
    Unknown,
}

/// `near`: the drive can keep times less exactly (FAT: 2 seconds).
fn look(file: &Path, was: &Stamp, near: bool) -> At {
    match std::fs::symlink_metadata(file).map(|m| Stamp::of(&m)) {
        Ok(is) if is == *was || near && is.size == was.size && is.changed.abs_diff(was.changed) <= 2 * PER_SECOND => At::Right,
        Ok(_) => At::Other,
        Err(e) if e.kind() == io::ErrorKind::NotFound => At::Gone,
        Err(_) => At::Unknown,
    }
}

fn reachable(folder: &Path) -> bool {
    step("the drive", Ok(())).is_ok() && files::drive_there(folder)
}

/// The way from the folder to the file; none when it isn't in there.
fn way(file: &Path, folder: &Path) -> Option<PathBuf> {
    let mut parts = file.components();
    for f in folder.components() {
        let p = parts.next()?;
        if one_name(Path::new(&p)) != one_name(Path::new(&f)) {
            return None;
        }
    }
    let rest = parts.as_path();
    (rest.file_name().is_some() && rest.components().all(|c| matches!(c, Component::Normal(_)))).then(|| rest.to_path_buf())
}

fn way_in(file: &Path, folders: &[PathBuf]) -> Option<PathBuf> {
    folders.iter().find_map(|f| way(file, f))
}

/// Both are one folder, also through a link.
pub fn same_place(a: &Path, b: &Path) -> bool {
    one_name(a).trim_end_matches(['\\', '/']) == one_name(b).trim_end_matches(['\\', '/']) || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// The history's files in the old folders, the oldest first and each once. Those in the new folder have
/// arrived.
pub fn lying_in(items: &[Item], from: &[PathBuf], to: &Path) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    let mut files: Vec<_> = items.iter().filter(|i| way_in(Path::new(&i.path), from).is_some() && way(Path::new(&i.path), to).is_none()).filter(|i| seen.insert(one_name(Path::new(&i.path)))).collect();
    files.sort_by_key(|i| i.unix);
    files.into_iter().map(|i| PathBuf::from(&i.path)).collect()
}

/// What can be moved: a file that is there, is no link, and isn't in the new folder through one.
fn movable(file: &Path, real_to: Option<&Path>) -> Option<std::fs::Metadata> {
    let m = std::fs::symlink_metadata(file).ok()?;
    let arrived = || real_to.is_some_and(|to| file.canonicalize().is_ok_and(|f| way(&f, to).is_some()));
    (m.is_file() && !arrived()).then_some(m)
}

/// For the question: how much there is to move.
pub struct Found {
    pub files: usize,
    pub bytes: u64,
    /// The bytes needed on the new drive and those free there, when they are too few.
    pub too_little: Option<(u64, u64)>,
}

pub fn look_over(files: &[PathBuf], to: &Path) -> Found {
    let real_to = to.canonicalize().ok();
    let there: Vec<(&PathBuf, u64)> = files.iter().filter_map(|f| Some((f, movable(f, real_to.as_deref())?.len()))).collect();
    // (On one drive nothing is copied. Files lie in few folders: each is asked about once.)
    let mut near = std::collections::HashMap::new();
    let copied: Vec<u64> = there.iter().filter(|(f, _)| !*near.entry(f.parent()).or_insert_with(|| one_drive(f, to))).map(|(_, size)| *size).collect();
    let needed = copied.iter().sum::<u64>() + crate::savefile::LEAST_ROOM;
    let too_little = if copied.is_empty() { None } else { crate::savefile::room(to).filter(|free| *free < needed).map(|free| (needed, free)) };
    Found { files: there.len(), bytes: there.iter().map(|(_, size)| size).sum(), too_little }
}

fn full(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded)
}

fn record_file(data: &Path) -> PathBuf {
    data.join("moving.json")
}

fn write_record(data: &Path, r: &Record) -> io::Result<()> {
    // (The mover has a thread of its own.)
    write_record_within(Duration::from_secs(5), data, r)
}

fn write_record_within(wait: Duration, data: &Path, r: &Record) -> io::Result<()> {
    let (file, new) = (record_file(data), data.join("moving.json.tmp"));
    let write = || {
        crate::savefile::stand_in_full(data)?;
        let mut f = when_free(wait, files::used_or_refused, || std::fs::File::create(&new))?;
        f.write_all(&serde_json::to_vec(r)?)?;
        f.sync_all()?;
        drop(f);
        // (On the disk before the picture's own step is.)
        when_free(wait, files::used_or_refused, || files::replace(&new, &file))
    };
    write().inspect_err(|_| _ = std::fs::remove_file(&new))
}

fn read_record(data: &Path) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(record_file(data)).ok()?).ok()
}

/// Whether the person was told before that this move waits: once is enough. From now on they are.
pub fn was_told(data: &Path) -> bool {
    let Some(r) = read_record(data) else { return false };
    if !r.told {
        let _ = write_record_within(crate::savefile::SHORT_WAIT, data, &Record { told: true, ..r });
        return false;
    }
    true
}

/// No move goes on at the next start.
pub fn forget(data: &Path) {
    let _ = std::fs::remove_file(record_file(data));
}

fn has(h: &mut dyn Held, file: &Path) -> bool {
    !h.at(file).is_empty()
}

/// Every entry of a file gets its new path, on the disk first.
fn switch(h: &mut dyn Held, data: &Path, old: &Path, new: &Path) -> io::Result<()> {
    let entries = h.at(old);
    let mut changed: Vec<Item> = entries.iter().map(|n| h.items()[*n].clone()).collect();
    for i in &mut changed {
        i.moved_to(new);
    }
    crate::history::append_synced(&data.join("history.jsonl"), &changed)?;
    h.moved(&entries, old, new);
    Ok(())
}

/// The gallery's kept pictures of the old path: a later redaction couldn't find them.
fn forget_small(data: &Path, spelled: &[String], was: &Stamp) {
    for p in spelled {
        crate::keptthumbs::forget_kept(&data.join(crate::keptthumbs::FOLDER), p, was.size, was.time());
    }
}

/// The search still knows what's in it.
fn keep_text(h: &mut dyn Held, u: &UnderWay) {
    let ids: Vec<u64> = h.at(&u.new).iter().map(|n| h.items()[*n].id).collect();
    if let Err(e) = crate::textindex::Index::new().moved(&ids, u.was.time(), &u.new) {
        crate::applog::line(&format!("Error: the text in a moved picture has to be read again: {e}"));
    }
}

/// The ways the history writes this path.
fn spelled(h: &mut dyn Held, file: &Path) -> Vec<String> {
    h.at(file).iter().map(|n| h.items()[*n].path.clone()).collect()
}

enum Step {
    Moved,
    Busy,
    Failed,
    /// The entry was removed meanwhile, or the file is gone.
    Nothing,
    Taken,
    OtherDrive,
    /// The history can't be written; the file is where it was.
    Unwritten(io::Error),
    /// Nor can it be put back: the next start does that.
    Stuck(io::Error),
}

/// The copy is whole: the history gets the new path and the old file goes. If it can't go, or was changed
/// meanwhile, the history keeps the old path.
fn finish(h: &mut dyn Held, data: &Path, u: &UnderWay, arrived: &Stamp) -> Step {
    // (It can be gone again, as with a drive that was pulled out or a virus scanner.)
    if look(&u.new, arrived, false) != At::Right {
        return Step::Failed;
    }
    let names = spelled(h, &u.old);
    if let Err(e) = switch(h, data, &u.old, &u.new) {
        return Step::Unwritten(e);
    }
    cut();
    let done = finish_old(h, data, u);
    if matches!(done, Step::Moved) {
        forget_small(data, &names, &u.was);
    }
    done
}

/// The last step of that, with the new path in the history.
fn finish_old(h: &mut dyn Held, data: &Path, u: &UnderWay) -> Step {
    let gone = match look(&u.old, &u.was, false) {
        At::Right => std::fs::remove_file(&u.old),
        // (Somebody else deleted it.)
        At::Gone => Ok(()),
        _ => Err(files::in_use()),
    };
    match gone {
        Ok(()) => {
            cut();
            forget_small(data, &[u.old.to_string_lossy().into_owned()], &u.was);
            keep_text(h, u);
            Step::Moved
        }
        Err(e) => match switch(h, data, &u.new, &u.old) {
            Ok(()) => {
                cut();
                if used(&e) { Step::Busy } else { Step::Failed }
            }
            Err(e) => Step::Stuck(e),
        },
    }
}

impl Mover {
    /// Move all of them. `moving.json` stays only when the move is to go on at the next start.
    pub fn run(&self) -> Report {
        let mut r = Report::default();
        let mut left_from = std::collections::BTreeSet::new();
        let told = read_record(&self.data).is_some_and(|r| r.told);
        // (When this can't be written, the first file says so.)
        let _ = write_record(&self.data, &Record { from: self.from.clone(), to: self.to.clone(), file: None, told: false });
        r.early = self.all(&mut r, &mut left_from).err();
        // The longest first: a folder goes before the one it is in.
        let mut folders: Vec<&Path> = left_from.iter().flat_map(|f: &PathBuf| f.ancestors()).filter(|f| way_in(f, &self.from).is_some()).collect();
        folders.sort_by_key(|f| std::cmp::Reverse(f.as_os_str().len()));
        folders.dedup();
        for f in folders {
            // (Only an empty one goes, and no link to another folder.)
            if std::fs::symlink_metadata(f).is_ok_and(|m| m.is_dir()) {
                let _ = std::fs::remove_dir(f);
            }
        }
        if !matches!(r.early, Some(Early::Quit | Early::Gone(_) | Early::Unwritten(_))) {
            forget(&self.data);
        } else if told && r.moved == 0 {
            was_told(&self.data);
        }
        r
    }

    fn all(&self, r: &mut Report, left_from: &mut std::collections::BTreeSet<PathBuf>) -> Result<(), Early> {
        let real_to = self.to.canonicalize().ok();
        let mut tried = std::collections::HashSet::new();
        let mut again: Vec<PathBuf> = Vec::new();
        let mut last = false;
        let mut emptied = cfg!(test);
        let mut gone = None;
        loop {
            // Asked anew each time: a recording can end in the old folder meanwhile.
            let (from, to) = (self.from.clone(), self.to.clone());
            let mut files = self.window(move |h| lying_in(h.items(), &from, &to))?;
            files.retain(|f| tried.insert(one_name(f)));
            // (The others move first.)
            gone = gone.or(self.old_there(&files).err());
            files.retain(|f| movable(f, real_to.as_deref()).is_some());
            if files.is_empty() {
                if last || again.is_empty() {
                    return gone.map_or(Ok(()), Err);
                }
                // Those that were in use get one more try.
                last = true;
                files = std::mem::take(&mut again);
                r.in_use -= files.len();
            } else {
                self.control.total.fetch_add(files.len(), Relaxed);
            }
            for old in files {
                loop {
                    self.go_on()?;
                    let step = self.one(&old, real_to.as_deref())?;
                    if !matches!(step, Step::Moved | Step::Stuck(_)) {
                        if let Err(e) = self.old_there(std::slice::from_ref(&old)) {
                            gone = Some(e);
                            break;
                        }
                    }
                    match step {
                        Step::Moved => {
                            r.moved += 1;
                            self.control.done.store(r.moved, Relaxed);
                            left_from.extend(old.parent().map(Path::to_path_buf));
                        }
                        Step::Busy => {
                            r.in_use += 1;
                            if !last {
                                again.push(old.clone());
                            }
                        }
                        Step::Unwritten(_) if !emptied => {
                            // The most likely cause is a full drive: the gallery's kept pictures can be made again.
                            emptied = true;
                            crate::keptthumbs::keep_only(&self.data.join(crate::keptthumbs::FOLDER), &[]);
                            continue;
                        }
                        Step::Unwritten(e) if full(&e) => {
                            // (The file is where it was, so nothing is left to repair.)
                            forget(&self.data);
                            return Err(Early::Full(self.data.clone()));
                        }
                        Step::Unwritten(e) | Step::Stuck(e) => return Err(Early::Unwritten(e.to_string())),
                        Step::Nothing => {}
                        Step::Failed | Step::Taken | Step::OtherDrive => r.failed += 1,
                    }
                    break;
                }
            }
        }
    }

    /// The drives of these files weren't pulled out.
    fn old_there(&self, files: &[PathBuf]) -> Result<(), Early> {
        match self.from.iter().find(|f| !reachable(f) && files.iter().any(|x| way(x, f).is_some())) {
            Some(f) => Err(Early::Gone(f.clone())),
            None => Ok(()),
        }
    }

    fn go_on(&self) -> Result<(), Early> {
        if self.control.quit.load(Relaxed) {
            return Err(Early::Quit);
        }
        if self.control.stop.load(Relaxed) {
            return Err(Early::Stopped);
        }
        Ok(())
    }

    /// Do this on the window's thread and wait for it.
    fn window<R: Send + 'static>(&self, job: impl FnOnce(&mut dyn Held) -> R + Send + 'static) -> Result<R, Early> {
        let (tell, told) = mpsc::channel();
        let job = Arc::new(Mutex::new(Some(job)));
        let theirs = job.clone();
        (self.ask)(Box::new(move |h| {
            let job = theirs.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(job) = job {
                let _ = tell.send(job(h));
            }
        }));
        loop {
            match told.recv_timeout(Duration::from_millis(50)) {
                Ok(r) => return Ok(r),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Early::Quit),
                // Sharecrab ends and its window's thread waits for this one: take the job back.
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if self.control.quit.load(Relaxed) && job.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() {
                        return Err(Early::Quit);
                    }
                }
            }
        }
    }

    fn note(&self, u: &UnderWay) -> io::Result<()> {
        write_record(&self.data, &Record { from: self.from.clone(), to: self.to.clone(), file: Some(u.clone()), told: false })
    }

    /// A free name for the file, in a folder that is there: a number goes after a name that's taken.
    fn free(&self, wanted: &Path) -> Result<PathBuf, Early> {
        let part = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned();
        let (dir, base, end) = (wanted.parent().unwrap_or(Path::new("")), part(wanted.file_stem()), part(wanted.extension()));
        for n in 0.. {
            let new = if n == 0 { crate::naming::fitting(wanted) } else { crate::naming::named(dir, &base, &format!(" ({n})"), &end) };
            if std::fs::symlink_metadata(&new).is_ok() || std::fs::symlink_metadata(part_of(&new)).is_ok() {
                continue;
            }
            // (An entry whose file is gone has its name still.)
            let asked = new.clone();
            if !self.window(move |h| has(h, &asked))? {
                return Ok(new);
            }
        }
        unreachable!()
    }

    /// The new folder can't take a file.
    fn refused(&self, e: &io::Error) -> Result<Step, Early> {
        if !reachable(&self.to) {
            return Err(Early::Gone(self.to.clone()));
        }
        if full(e) {
            return Err(Early::Full(self.to.clone()));
        }
        Ok(Step::Failed)
    }

    fn one(&self, old: &Path, real_to: Option<&Path>) -> Result<Step, Early> {
        let Some(using) = InUse::alone(old).map(Arc::new) else { return Ok(Step::Busy) };
        let Some(was) = movable(old, real_to).map(|m| Stamp::of(&m)) else { return Ok(Step::Nothing) };
        let Some(way) = way_in(old, &self.from) else { return Ok(Step::Nothing) };
        let wanted = self.to.join(way);
        if let Err(e) = std::fs::create_dir_all(wanted.parent().unwrap_or(&self.to)) {
            return self.refused(&e);
        }
        // On the same drive the file gets another name, and that's all.
        let mut u = UnderWay { old: old.to_path_buf(), new: self.free(&wanted)?, part: None, was };
        loop {
            if let Err(e) = self.note(&u) {
                return Ok(Step::Unwritten(e));
            }
            cut();
            match self.rename_with_history(&u, &using)? {
                Step::Taken => u.new = self.free(&wanted)?,
                Step::OtherDrive => break,
                done => return Ok(done),
            }
        }
        let part = part_of(&u.new);
        u.part = Some(part.clone());
        if let Err(e) = self.note(&u) {
            return Ok(Step::Unwritten(e));
        }
        cut();
        let copied = self.copy(old, &part, &was);
        if !matches!(copied, Copied::Whole) {
            let _ = std::fs::remove_file(&part);
        }
        match copied {
            Copied::Whole => {}
            Copied::Quit => return Err(Early::Quit),
            Copied::Changed => return Ok(Step::Busy),
            Copied::Unread(e) => return Ok(if used(&e) { Step::Busy } else { Step::Failed }),
            Copied::Refused(e) => return self.refused(&e),
        }
        cut();
        while let Err(e) = rename(&part, &u.new) {
            let next = if taken(&e) { self.next_name(&mut u, &wanted) } else { self.refused(&e).map(Some) };
            match next {
                Ok(None) => {}
                Ok(Some(end)) => {
                    let _ = std::fs::remove_file(&part);
                    return Ok(end);
                }
                Err(early) => {
                    let _ = std::fs::remove_file(&part);
                    return Err(early);
                }
            }
        }
        // (Some network drives keep another time than the one they were given.)
        let arrived = match step("what arrived", std::fs::symlink_metadata(&u.new)) {
            Ok(m) => Stamp::of(&m),
            Err(e) => {
                let _ = std::fs::remove_file(&u.new);
                return self.refused(&e);
            }
        };
        cut();
        let (data, theirs, using) = (self.data.clone(), u.clone(), using.clone());
        let done = self.window(move |h| {
            if !has(h, &theirs.old) {
                return Step::Nothing;
            }
            if h.asks_about(&theirs.old) || !using.only_one() || look(&theirs.old, &theirs.was, false) != At::Right {
                return Step::Busy;
            }
            finish(h, &data, &theirs, &arrived)
        });
        if !matches!(done, Ok(Step::Moved | Step::Stuck(_))) {
            let _ = std::fs::remove_file(&u.new);
        }
        done
    }

    /// The name was taken at the last moment: note the next one.
    fn next_name(&self, u: &mut UnderWay, wanted: &Path) -> Result<Option<Step>, Early> {
        u.new = self.free(wanted)?;
        Ok(self.note(u).err().map(Step::Unwritten))
    }

    fn rename_with_history(&self, u: &UnderWay, using: &Arc<InUse>) -> Result<Step, Early> {
        #[cfg(test)]
        if self.copy {
            return Ok(Step::OtherDrive);
        }
        let (data, u, using) = (self.data.clone(), u.clone(), using.clone());
        self.window(move |h| {
            if !has(h, &u.old) {
                return Step::Nothing;
            }
            if h.asks_about(&u.old) || !using.only_one() || look(&u.old, &u.was, false) != At::Right {
                return Step::Busy;
            }
            match rename(&u.old, &u.new) {
                Ok(()) => {}
                Err(e) if files::on_other_drive(&e) => return Step::OtherDrive,
                Err(e) if taken(&e) => return Step::Taken,
                Err(e) if used(&e) => return Step::Busy,
                Err(_) => return Step::Failed,
            }
            cut();
            let names = spelled(h, &u.old);
            forget_small(&data, &names, &u.was);
            match switch(h, &data, &u.old, &u.new) {
                Ok(()) => {
                    cut();
                    Step::Moved
                }
                Err(e) => match rename(&u.new, &u.old) {
                    Ok(()) => Step::Unwritten(e),
                    Err(_) => Step::Stuck(e),
                },
            }
        })
    }

    /// Copy to `part`, with the times, and compare what arrived.
    fn copy(&self, old: &Path, part: &Path, was: &Stamp) -> Copied {
        use Copied::*;
        const PIECE: usize = 1 << 20;
        let quit = || self.control.quit.load(Relaxed);
        let mut from = match std::fs::File::open(old) {
            Ok(f) => f,
            Err(e) => return Unread(e),
        };
        let meta = match from.metadata() {
            Ok(m) if Stamp::of(&m) == *was => m,
            Ok(_) => return Changed,
            Err(e) => return Unread(e),
        };
        let write = |from: &mut std::fs::File| -> Result<(), Copied> {
            crate::savefile::stand_in_full(part).map_err(Refused)?;
            let mut to = files::create_alone(part).map_err(Refused)?;
            let mut piece = vec![0; PIECE];
            loop {
                if quit() {
                    return Err(Quit);
                }
                let n = fill(from, &mut piece).map_err(Unread)?;
                if n == 0 {
                    break;
                }
                to.write_all(&piece[..n]).map_err(Refused)?;
                cut();
            }
            let times = files::with_made(std::fs::FileTimes::new().set_modified(was.time()), &meta);
            to.set_times(times).and_then(|()| to.sync_all()).map_err(Refused)
        };
        if let Err(e) = write(&mut from) {
            return e;
        }
        cut();
        let compare = || -> Result<bool, Copied> {
            let mut to = std::fs::File::open(part).map_err(Refused)?;
            let mut from = std::fs::File::open(old).map_err(Unread)?;
            let (mut a, mut b) = (vec![0; PIECE], vec![0; PIECE]);
            loop {
                if quit() {
                    return Err(Quit);
                }
                let n = fill(&mut from, &mut a).map_err(Unread)?;
                let m = fill(&mut to, &mut b).map_err(Refused)?;
                if a[..n] != b[..m] {
                    return Ok(false);
                }
                if n == 0 {
                    return Ok(true);
                }
            }
        };
        match compare() {
            Ok(true) => {}
            Ok(false) => return Changed,
            Err(e) => return e,
        }
        if meta.permissions().readonly() {
            if let Err(e) = std::fs::set_permissions(part, meta.permissions()) {
                return Refused(e);
            }
        }
        Whole
    }
}

enum Copied {
    Whole,
    Quit,
    /// The old file was changed meanwhile.
    Changed,
    Unread(io::Error),
    Refused(io::Error),
}

fn part_of(new: &Path) -> PathBuf {
    let name = new.file_name().unwrap_or_default().to_string_lossy();
    crate::naming::named(new.parent().unwrap_or(Path::new("")), &name, "", "moving")
}

/// Read until the buffer is full or the file ends.
fn fill(f: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(m) => n += m,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}


/// What `repair` found.
#[derive(Debug, PartialEq)]
pub enum Repaired {
    /// No move was under way.
    Nothing,
    /// It has to wait, for this.
    Waits(String),
    /// The history and the files are right, and the move between these folders can go on. A file that is
    /// in neither place is told.
    Ready { from: Vec<PathBuf>, to: PathBuf, says: Option<String> },
}

/// At start, before the gallery shows, and before another move: put the one file right that was under
/// way. It waits for a drive that isn't there only while the `chosen` folder is still the one they go to.
pub fn repair(h: &mut dyn Held, data: &Path, chosen: &Path) -> Repaired {
    let Ok(text) = std::fs::read(record_file(data)) else { return Repaired::Nothing };
    let Ok(r) = serde_json::from_slice::<Record>(&text) else {
        forget(data);
        return Repaired::Nothing;
    };
    if h.items().is_empty() && std::fs::metadata(data.join("history.jsonl")).map_or(true, |m| m.len() > 0) {
        return Repaired::Waits("Moving your pictures waits: the history can't be read.".into());
    }
    for folder in r.file.iter().flat_map(|u| [&u.old, &u.new]).filter_map(|f| f.parent()) {
        if !reachable(folder) && same_place(&r.to, chosen) {
            return Repaired::Waits(format!("Your pictures are moved on when the drive of {} is there again.", folder.display()));
        }
    }
    match r.file.as_ref().map(|u| put_right(h, data, u)).transpose() {
        Ok(says) => Repaired::Ready { from: r.from, to: r.to, says: says.flatten() },
        Err(e) => Repaired::Waits(format!("Moving your pictures waits for the next start: {e}")),
    }
}

fn put_right(h: &mut dyn Held, data: &Path, u: &UnderWay) -> io::Result<Option<String>> {
    let drop_part = || u.part.iter().for_each(|p| _ = std::fs::remove_file(p));
    // (What was copied has the old file's time, as well as the new drive keeps it.)
    let at = |f: &Path, near| match look(f, &u.was, near) {
        At::Unknown if !reachable(f) => At::Gone,
        at => at,
    };
    let (old, mut new) = (at(&u.old, false), at(&u.new, true));
    let (at_old, at_new) = (has(h, &u.old), has(h, &u.new));
    match (old, new) {
        (At::Unknown, _) | (_, At::Unknown) => return Err(io::Error::other("a file can't be read")),
        (At::Gone, _) => {
            if new == At::Gone && u.part.as_ref().is_some_and(|p| look(p, &u.was, true) == At::Right && rename(p, &u.new).is_ok()) {
                new = At::Right;
            }
            if new == At::Right {
                forget_small(data, &[u.old.to_string_lossy().into_owned()], &u.was);
                if at_old {
                    let names = spelled(h, &u.old);
                    forget_small(data, &names, &u.was);
                    switch(h, data, &u.old, &u.new)?;
                }
                keep_text(h, u);
            } else if at_old {
                return Ok(Some(format!("A file that was being moved can't be found: {}", u.old.display())));
            }
        }
        // Only a rename was planned: a file with the new name is another one.
        _ if u.part.is_none() => {}
        (_, At::Gone) => {
            if at_new && !at_old {
                switch(h, data, &u.new, &u.old)?;
            }
            drop_part();
        }
        (At::Right, At::Right) if same_bytes(&u.old, &u.new)? => {
            if at_new {
                // (One of several entries can have been written.)
                if at_old {
                    switch(h, data, &u.old, &u.new)?;
                }
                match finish_old(h, data, u) {
                    Step::Stuck(e) => return Err(e),
                    Step::Moved => {}
                    // The old one stays, with its entry.
                    _ => std::fs::remove_file(&u.new)?,
                }
            } else {
                std::fs::remove_file(&u.new)?;
            }
            drop_part();
        }
        // Edited since it arrived, or damaged with its drive. Neither is deleted.
        (At::Right, At::Other | At::Right) if at_new && !at_old => {
            drop_part();
            use crate::imgtools::{open, NO_MEMORY, TOO_LARGE};
            if open(&u.new).map_or_else(|why| [TOO_LARGE, NO_MEMORY].contains(&&*why), |_| true) {
                return Ok(Some(format!("{} was changed after it was moved. The one from before is still there: {}", u.new.display(), u.old.display())));
            }
            switch(h, data, &u.new, &u.old)?;
            return Ok(Some(format!("The copy of a picture is damaged: {}. The picture itself is still in the old folder.", u.new.display())));
        }
        (At::Other, At::Right) if !(at_new && at_old) => {
            if at_new {
                switch(h, data, &u.new, &u.old)?;
            }
            std::fs::remove_file(&u.new)?;
            drop_part();
        }
        // A whole copy that the history doesn't know yet, on a drive that keeps other times.
        (At::Right, At::Other) if at_old && !at_new && same_bytes(&u.old, &u.new)? => {
            std::fs::remove_file(&u.new)?;
            drop_part();
        }
        // Nothing is guessed: both stay.
        _ => drop_part(),
    }
    Ok(None)
}

fn same_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    // A copy that can't be read isn't the same, unless a program has it open now.
    let copy = |r: io::Result<usize>| match r {
        Err(e) if !used(&e) => Ok(usize::MAX),
        r => r,
    };
    let mut a = std::fs::File::open(a)?;
    let mut b = match std::fs::File::open(b) {
        Err(e) if files::used_or_refused(&e) => return Err(e),
        Err(_) => return Ok(false),
        Ok(b) => b,
    };
    let (mut x, mut y) = (vec![0; 1 << 20], vec![0; 1 << 20]);
    loop {
        let (n, m) = (fill(&mut a, &mut x)?, copy(step("the copy", fill(&mut b, &mut y)))?);
        if n != m || x[..n] != y[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

#[cfg(not(test))]
fn cut() {}

/// A test can let this step fail.
#[cfg(not(test))]
fn step<T>(_: &str, done: io::Result<T>) -> io::Result<T> {
    done
}

#[cfg(test)]
use tests::{cut, step};

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    #[cfg(windows)]
    use std::os::windows::fs::OpenOptionsExt;

    thread_local! {
        static AT: RefCell<Option<(usize, Box<dyn FnOnce()>)>> = const { RefCell::new(None) };
        static BAD: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
    }

    fn link_folder(link: &Path, real: &Path) {
        #[cfg(not(windows))]
        std::os::unix::fs::symlink(real, link).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut cmd = std::process::Command::new("cmd");
            // (No console window comes up.)
            cmd.creation_flags(0x0800_0000).args(["/c", "mklink", "/J"]).arg(link).arg(real);
            assert!(cmd.output().unwrap().status.success());
        }
    }

    /// The step fails as on a damaged drive, while `BAD` names it.
    pub fn step<T>(name: &str, done: io::Result<T>) -> io::Result<T> {
        if BAD.get() == name { Err(io::Error::from_raw_os_error(if cfg!(windows) { 23 } else { 5 })) } else { done }
    }

    /// One step is done: something can happen here.
    pub fn cut() {
        let now = AT.with(|a| {
            let mut a = a.borrow_mut();
            match a.take() {
                Some((0, what)) => Some(what),
                Some((n, what)) => {
                    *a = Some((n - 1, what));
                    None
                }
                None => None,
            }
        });
        if let Some(what) = now {
            what();
        }
    }

    /// After so many steps, this happens.
    fn at(step: usize, what: impl FnOnce() + 'static) {
        AT.with(|a| *a.borrow_mut() = Some((step, Box::new(what))));
    }

    fn power_cut_at(step: usize) {
        at(step, || std::panic::resume_unwind(Box::new("the power went")));
    }

    /// Until it's dropped, this file can't be read.
    #[cfg(windows)]
    fn unread(file: &Path) -> std::fs::File {
        std::fs::OpenOptions::new().read(true).share_mode(0).open(file).unwrap()
    }

    /// It can be read, and neither changed, renamed nor deleted.
    #[cfg(windows)]
    fn undeletable(file: &Path) -> std::fs::File {
        std::fs::OpenOptions::new().read(true).share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ).open(file).unwrap()
    }

    #[cfg(not(windows))]
    struct Shut(PathBuf, std::fs::Permissions);

    #[cfg(not(windows))]
    impl Shut {
        fn new(p: &Path, mode: u32) -> Shut {
            use std::os::unix::fs::PermissionsExt;
            let was = std::fs::metadata(p).unwrap().permissions();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
            Shut(p.into(), was)
        }
    }

    #[cfg(not(windows))]
    impl Drop for Shut {
        fn drop(&mut self) {
            std::fs::set_permissions(&self.0, self.1.clone()).unwrap();
        }
    }

    #[cfg(not(windows))]
    fn unread(file: &Path) -> Shut {
        Shut::new(file, 0)
    }

    /// (Its folder lets no name go.)
    #[cfg(not(windows))]
    fn undeletable(file: &Path) -> Shut {
        Shut::new(file.parent().unwrap(), 0o500)
    }

    #[derive(Default)]
    struct Keep {
        items: Vec<Item>,
        asked: Vec<PathBuf>,
    }

    impl Held for Keep {
        fn items(&self) -> &[Item] {
            &self.items
        }
        fn at(&mut self, file: &Path) -> Vec<usize> {
            Places::of(&self.items).at(file)
        }
        fn asks_about(&self, file: &Path) -> bool {
            self.asked.iter().any(|f| f == file)
        }
        fn moved(&mut self, entries: &[usize], old: &Path, new: &Path) {
            let mut places = Places::of(&self.items);
            self.items.moved(entries, old, new);
            // (It is kept up to date, and not made again.)
            places.moved(old, new);
            for i in self.items.clone() {
                let there = Path::new(&i.path);
                let mut kept = places.at(there);
                kept.sort_unstable();
                assert_eq!(kept, self.items.at(there));
            }
        }
    }

    /// A folder on a drive that isn't there.
    const GONE: &str = if cfg!(windows) { r"\\?\Volume{00000000-0000-0000-0000-000000000000}\Shots" } else { "/media/nobody/USB/Shots" };

    struct World {
        dir: PathBuf,
        from: PathBuf,
        to: PathBuf,
        data: PathBuf,
        keep: Arc<Mutex<Keep>>,
        copy: bool,
        next: u64,
    }

    impl Drop for World {
        fn drop(&mut self) {
            AT.with(|a| *a.borrow_mut() = None);
            BAD.set("");
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl World {
        fn new(copy: bool) -> World {
            let dir = std::env::temp_dir().join(format!("sharecrab-move-{:x}", crate::naming::random_u64()));
            let (from, to, data) = (dir.join("Old"), dir.join("New"), dir.join("data"));
            std::fs::create_dir_all(&from).unwrap();
            std::fs::create_dir_all(&data).unwrap();
            World { dir, from, to, data, keep: Default::default(), copy, next: 1 }
        }

        fn entry(&mut self, path: &Path) {
            let item = Item { id: self.next, kind: crate::history::Kind::Image, path: path.to_string_lossy().into_owned(), time: String::new(), unix: self.next, url: String::new(), source: String::new(), width: 0, height: 0, bytes: 0, uploads: Vec::new(), window: String::new(), more: Default::default() };
            self.next += 1;
            crate::history::append_synced(&self.data.join("history.jsonl"), std::slice::from_ref(&item)).unwrap();
            self.held().items.push(item);
        }

        fn picture(&mut self, name: &str, bytes: &[u8]) -> PathBuf {
            let p = self.from.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, bytes).unwrap();
            self.entry(&p);
            p
        }

        fn held(&self) -> std::sync::MutexGuard<'_, Keep> {
            self.keep.lock().unwrap_or_else(|e| e.into_inner())
        }

        fn mover(&self) -> Mover {
            let keep = self.keep.clone();
            Mover {
                from: vec![self.from.clone()],
                to: self.to.clone(),
                data: self.data.clone(),
                control: Default::default(),
                ask: Box::new(move |job| job(&mut *keep.lock().unwrap_or_else(|e| e.into_inner()))),
                copy: self.copy,
            }
        }

        /// Sharecrab starts: the history is read, the file that was under way is put right.
        fn start(&self) -> Repaired {
            let items = self.written();
            self.held().items = items;
            let to = std::fs::read(record_file(&self.data)).ok().and_then(|t| serde_json::from_slice::<Record>(&t).ok()).map(|r| r.to).unwrap_or_default();
            repair(&mut *self.held(), &self.data, &to)
        }

        fn written(&self) -> Vec<Item> {
            crate::history::parse(&std::fs::read_to_string(self.data.join("history.jsonl")).unwrap())
        }

        fn paths(&self) -> Vec<PathBuf> {
            let there: Vec<PathBuf> = self.held().items.iter().map(|i| PathBuf::from(&i.path)).collect();
            assert_eq!(there, self.written().iter().map(|i| PathBuf::from(&i.path)).collect::<Vec<_>>(), "the file and the list say the same");
            there
        }

        fn files(&self) -> Vec<String> {
            fn all(d: &Path, out: &mut Vec<PathBuf>) {
                for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                    if e.path().is_dir() { all(&e.path(), out) } else { out.push(e.path()) }
                }
            }
            let mut out = Vec::new();
            all(&self.dir, &mut out);
            let mut out: Vec<_> = out.iter().map(|p| p.strip_prefix(&self.dir).unwrap().to_string_lossy().replace('\\', "/")).filter(|p| !matches!(p.as_str(), "data/history.jsonl" | "data/history.lock")).collect();
            out.sort();
            out
        }
    }

    fn counts(r: &Report) -> (usize, usize, usize) {
        (r.moved, r.in_use, r.failed)
    }

    #[test]
    fn files_move_with_their_entries() {
        for copy in [false, true] {
            let mut w = World::new(copy);
            let a = w.picture("2026-11/a.png", b"first");
            w.entry(&a);
            w.picture("2026-12/b.png", &vec![7; 2_500_000]);
            w.picture("2026-12/c", b"no ending");
            std::fs::write(w.from.join("2026-12/other.txt"), b"not in the history").unwrap();
            let elsewhere = w.dir.join("elsewhere.png");
            std::fs::write(&elsewhere, b"e").unwrap();
            w.entry(&elsewhere);
            // Already there under the same names, and an entry without its file.
            std::fs::create_dir_all(w.to.join("2026-12")).unwrap();
            std::fs::write(w.to.join("2026-12/c"), b"another").unwrap();
            w.entry(&w.to.join("2026-11/a.png").clone());
            let time = UNIX_EPOCH + Duration::new(1_700_000_000, if cfg!(windows) { 123_456_700 } else { 123_456_789 });
            std::fs::File::options().write(true).open(&a).unwrap().set_modified(time).unwrap();
            let r = w.mover().run();
            assert_eq!((counts(&r), &r.early), ((3, 0, 0), &None), "copy {copy}");
            assert_eq!(w.files(), ["New/2026-11/a (1).png", "New/2026-12/b.png", "New/2026-12/c", "New/2026-12/c (1)", "Old/2026-12/other.txt", "elsewhere.png"]);
            let new = w.to.join("2026-11/a (1).png");
            assert_eq!(w.paths(), [new.clone(), new.clone(), w.to.join("2026-12/b.png"), w.to.join("2026-12/c (1)"), elsewhere, w.to.join("2026-11/a.png")]);
            assert_eq!(std::fs::read(&new).unwrap(), b"first");
            // (To the last digit: the text index and the gallery's kept pictures go by it.)
            assert_eq!(std::fs::metadata(&new).unwrap().modified().unwrap(), time);
            assert_eq!(Stamp::of(&std::fs::metadata(&new).unwrap()).time(), time);
            // And back again.
            std::mem::swap(&mut w.from, &mut w.to);
            assert_eq!(counts(&w.mover().run()), (3, 0, 0));
            assert_eq!(std::fs::read(w.to.join("2026-11/a (1).png")).unwrap(), b"first");
        }
    }

    /// The power goes after every single step: each picture is still there, and the move ends well.
    #[test]
    fn a_power_cut_loses_nothing() {
        for copy in [false, true] {
            let mut cuts = 0;
            for step in 0.. {
                let mut w = World::new(copy);
                let (one, two) = (vec![1u8; 1_200_000], vec![2u8; 300]);
                let first = w.picture("m/one.png", &one);
                w.entry(&first);
                w.picture("m/two.png", &two);
                power_cut_at(step);
                let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.mover().run())).is_ok();
                AT.with(|a| *a.borrow_mut() = None);
                if ended {
                    break;
                }
                cuts += 1;
                let whole = |w: &World| {
                    for (p, bytes) in w.paths().iter().zip([&one, &one, &two]) {
                        assert!(std::fs::read(p).is_ok_and(|b| b == *bytes), "copy {copy}, step {step}: {}", p.display());
                    }
                };
                let says = w.start();
                assert!(matches!(says, Repaired::Ready { says: None, .. }), "copy {copy}, step {step}: {says:?}");
                whole(&w);
                assert_eq!(w.files().iter().filter(|f| f.ends_with(".png") || f.ends_with(".moving")).count(), 2, "copy {copy}, step {step}: {:?}", w.files());
                // Twice is like once.
                w.start();
                whole(&w);
                let r = w.mover().run();
                assert_eq!((r.in_use, r.failed, &r.early), (0, 0, &None));
                whole(&w);
                assert_eq!(w.files(), ["New/m/one.png", "New/m/two.png"], "copy {copy}, step {step}");
            }
            assert!(cuts >= if copy { 14 } else { 6 }, "{cuts}");
        }
    }

    /// An edit during any step isn't lost, and no second copy stays.
    #[test]
    fn changed_while_it_moves() {
        for step in 0..=5 {
            let mut w = World::new(true);
            let old = w.picture("a.png", b"secret");
            let file = old.clone();
            at(step, move || {
                std::fs::write(&file, b"redacted").unwrap();
            });
            let r = w.mover().run();
            // (The second try moves it.)
            assert_eq!(counts(&r), (1, 0, 0), "step {step}");
            assert_eq!((w.files(), std::fs::read(&w.paths()[0]).unwrap()), (vec!["New/a.png".to_string()], b"redacted".to_vec()), "step {step}");
        }
        // Just before the old file goes.
        let mut w = World::new(true);
        let old = w.picture("a.png", b"secret");
        let file = old.clone();
        at(6, move || std::fs::write(&file, b"redacted").unwrap());
        assert_eq!(counts(&w.mover().run()), (1, 0, 0));
        assert_eq!((w.files(), std::fs::read(&w.paths()[0]).unwrap()), (vec!["New/a.png".to_string()], b"redacted".to_vec()));
    }

    #[test]
    fn the_entry_goes_while_it_moves() {
        for (copy, steps) in [(false, 1), (true, 6)] {
            for step in 0..steps {
                let mut w = World::new(copy);
                w.picture("a.png", b"a");
                let keep = w.keep.clone();
                at(step, move || keep.lock().unwrap().items.clear());
                assert_eq!(counts(&w.mover().run()), (0, 0, 0));
                assert_eq!(w.files(), ["Old/a.png"], "copy {copy}, step {step}");
            }
        }
    }

    #[test]
    fn a_name_is_taken_at_the_last_moment() {
        for (copy, step) in [(false, 0), (true, 1), (true, 4)] {
            let mut w = World::new(copy);
            w.picture("a.png", b"mine");
            let name = w.to.join("a.png");
            at(step, move || std::fs::write(name, b"another").unwrap());
            assert_eq!(counts(&w.mover().run()), (1, 0, 0));
            assert_eq!(w.files(), ["New/a (1).png", "New/a.png"]);
            assert_eq!((std::fs::read(w.to.join("a.png")).unwrap(), std::fs::read(&w.paths()[0]).unwrap()), (b"another".to_vec(), b"mine".to_vec()));
        }
    }

    #[cfg(windows)]
    #[test]
    fn files_in_use_stay() {
        for copy in [false, true] {
            let mut w = World::new(copy);
            let names = ["asked.png", "editor.png", "open.png", "undeletable.png"].map(|n| w.picture(n, n.as_bytes()));
            w.held().asked.push(names[0].clone());
            let _editor = InUse::start(&names[1]);
            let _open = std::fs::OpenOptions::new().read(true).share_mode(0).open(&names[2]).unwrap();
            // Open in a player: it can be read, and neither renamed nor deleted.
            let _player = std::fs::OpenOptions::new().read(true).share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ).open(&names[3]).unwrap();
            w.picture("free.png", b"free");
            assert_eq!(counts(&w.mover().run()), (1, 4, 0), "copy {copy}");
            assert_eq!(w.files(), ["New/free.png", "Old/asked.png", "Old/editor.png", "Old/open.png", "Old/undeletable.png"]);
            assert_eq!(w.paths()[..4], names);
            // The editor opens it while it's copied.
            let mut w = World::new(true);
            let p = w.picture("a.png", b"a");
            at(3, move || std::mem::forget(InUse::start(&p)));
            assert_eq!((counts(&w.mover().run()), w.files()), ((0, 1, 0), vec!["Old/a.png".to_string()]));
        }
    }

    #[test]
    fn read_only_files() {
        for copy in [false, true] {
            let mut w = World::new(copy);
            let p = w.picture("a.png", b"a");
            let mut only = std::fs::metadata(&p).unwrap().permissions();
            only.set_readonly(true);
            std::fs::set_permissions(&p, only).unwrap();
            assert_eq!((counts(&w.mover().run()), w.files()), ((1, 0, 0), vec!["New/a.png".to_string()]));
            let new = w.to.join("a.png");
            let mut free = std::fs::metadata(&new).unwrap().permissions();
            assert!(free.readonly());
            #[allow(clippy::permissions_set_readonly_false)]
            free.set_readonly(false);
            std::fs::set_permissions(&new, free).unwrap();
        }
    }

    /// (`stand_in_full`: a folder with that file in it takes nothing.)
    #[test]
    fn a_full_drive() {
        for copy in [false, true] {
            // The old one: the history can't be written.
            let mut w = World::new(copy);
            let old = w.picture("a.png", b"a");
            for step in 0..if copy { 6 } else { 2 } {
                let sign = w.data.join("drive is full");
                let there = sign.clone();
                at(step, move || std::fs::write(there, b"").unwrap());
                let r = w.mover().run();
                assert_eq!((counts(&r), r.early), ((0, 0, 0), Some(Early::Full(w.data.clone()))), "copy {copy}, step {step}");
                std::fs::remove_file(sign).unwrap();
                assert_eq!((w.files(), w.paths()), (vec!["Old/a.png".to_string()], vec![old.clone()]), "copy {copy}, step {step}");
            }
        }
        // The new one.
        let mut w = World::new(true);
        w.picture("a.png", b"a");
        w.picture("b.png", b"b");
        let sign = w.to.join("drive is full");
        at(8, move || std::fs::write(sign, b"").unwrap());
        let r = w.mover().run();
        assert_eq!((counts(&r), r.early), ((1, 0, 0), Some(Early::Full(w.to.clone()))));
        assert_eq!(w.files(), ["New/a.png", "New/drive is full", "Old/b.png"]);
        let found = look_over(&lying_in(&w.held().items.clone(), std::slice::from_ref(&w.from), &w.to), &w.to);
        assert_eq!((found.files, found.bytes, found.too_little), (1, 1, None), "one drive needs no room");
    }

    #[test]
    fn stop_and_exit() {
        for copy in [false, true] {
            let mut w = World::new(copy);
            w.picture("a.png", b"a");
            w.picture("b.png", b"b");
            let m = w.mover();
            let c = m.control.clone();
            at(0, move || c.stop.store(true, Relaxed));
            let r = m.run();
            assert_eq!((counts(&r), r.early), ((1, 0, 0), Some(Early::Stopped)));
            assert_eq!((w.files(), w.start()), (vec!["New/a.png".to_string(), "Old/b.png".to_string()], Repaired::Nothing));
        }
        // Exit in the middle of a large one: its part goes, and the next start goes on.
        let mut w = World::new(true);
        w.picture("a.mp4", &vec![3; 5 << 20]);
        let m = w.mover();
        let c = m.control.clone();
        at(3, move || c.quit.store(true, Relaxed));
        assert_eq!(m.run().early, Some(Early::Quit));
        assert_eq!(w.files(), ["Old/a.mp4", "data/moving.json"]);
        assert_eq!(w.start(), Repaired::Ready { from: vec![w.from.clone()], to: w.to.clone(), says: None });
        assert_eq!(counts(&w.mover().run()), (1, 0, 0));
    }

    /// Exit while the window's thread waits for the mover: the job is taken back, and never runs later.
    #[test]
    fn exit_while_the_window_is_busy() {
        let mut w = World::new(true);
        w.picture("a.png", b"a");
        let late = Arc::new(Mutex::new(Vec::<Job>::new()));
        let (jobs, mut m) = (late.clone(), w.mover());
        m.ask = Box::new(move |job| jobs.lock().unwrap().push(job));
        let c = m.control.clone();
        let t = std::thread::spawn(move || m.run());
        std::thread::sleep(Duration::from_millis(100));
        c.quit.store(true, Relaxed);
        assert_eq!(t.join().unwrap().early, Some(Early::Quit));
        for job in late.lock().unwrap().drain(..) {
            job(&mut *w.held());
        }
        assert_eq!(w.files(), ["Old/a.png", "data/moving.json"]);
    }

    /// What `repair` finds when somebody changed the files meanwhile.
    #[test]
    fn repair_never_guesses() {
        let under_way = |w: &World, part: bool| {
            let (old, new) = (w.from.join("a.png"), w.to.join("a.png"));
            let u = UnderWay { was: Stamp::of(&std::fs::metadata(&old).unwrap()), part: part.then(|| part_of(&new)), old, new };
            write_record(&w.data, &Record { from: vec![w.from.clone()], to: w.to.clone(), file: Some(u), told: false }).unwrap();
        };
        let world = |part: bool| {
            let mut w = World::new(part);
            w.picture("a.png", b"a");
            std::fs::create_dir_all(&w.to).unwrap();
            under_way(&w, part);
            w
        };
        let (old, new) = ("Old/a.png".to_string(), "New/a.png".to_string());
        // Another capture took the name: both stay, with their own entries.
        for part in [false, true] {
            let mut w = world(part);
            let other = w.to.join("a.png");
            std::fs::write(&other, b"another").unwrap();
            w.entry(&other);
            w.start();
            assert_eq!((w.files(), w.paths()), (vec![new.clone(), old.clone(), "data/moving.json".into()], vec![w.from.join("a.png"), other]));
        }
        // It's in neither place: said, and the entry stays.
        let w = world(true);
        std::fs::remove_file(w.from.join("a.png")).unwrap();
        assert!(matches!(w.start(), Repaired::Ready { says: Some(_), .. }));
        assert_eq!(w.paths(), [w.from.join("a.png")]);
        // The new one isn't what arrived. Edited: its entry stays there. Damaged, as by a drive that was
        // pulled out: the entry goes back. Both files stay.
        let time = |f: &Path| std::fs::metadata(f).unwrap().modified().unwrap();
        let mut edited = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(2, 2).write_to(&mut edited, image::ImageFormat::Png).unwrap();
        for (is, entry) in [(edited.into_inner(), "New"), (Vec::new(), "Old"), (b"\0".to_vec(), "Old")] {
            let mut w = World::new(true);
            w.picture("a.png", b"a");
            power_cut_at(6);
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.mover().run())).is_err());
            std::fs::write(w.to.join("a.png"), &is).unwrap();
            if is == b"\0" {
                // (Only its bytes are wrong.)
                std::fs::File::options().write(true).open(w.to.join("a.png")).unwrap().set_modified(time(&w.from.join("a.png"))).unwrap();
            }
            assert!(matches!(w.start(), Repaired::Ready { says: Some(_), .. }));
            assert_eq!((w.files(), w.paths()), (vec![new.clone(), old.clone(), "data/moving.json".into()], vec![w.dir.join(entry).join("a.png")]));
        }
        // The copy has another time, and the history doesn't know it yet: it goes.
        let mut w = World::new(true);
        w.picture("a.png", b"a");
        power_cut_at(5);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.mover().run())).is_err());
        std::fs::File::options().write(true).open(w.to.join("a.png")).unwrap().set_modified(UNIX_EPOCH).unwrap();
        w.start();
        assert_eq!((w.files(), w.paths()), (vec![old.clone(), "data/moving.json".into()], vec![w.from.join("a.png")]));
        // One of two entries was written.
        let mut w = World::new(true);
        let first = w.picture("a.png", b"a");
        w.entry(&first);
        power_cut_at(5);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.mover().run())).is_err());
        let half = Item { path: w.to.join("a.png").to_string_lossy().into_owned(), ..w.held().items[0].clone() };
        crate::history::append_synced(&w.data.join("history.jsonl"), &[half]).unwrap();
        w.start();
        assert_eq!((w.files(), w.paths()), (vec![new, "data/moving.json".into()], vec![w.to.join("a.png"); 2]));
        // A file or the history that can't be read now: it waits, and nothing is forgotten.
        let mut w = World::new(true);
        w.picture("a.png", b"a");
        power_cut_at(6);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.mover().run())).is_err());
        let held = unread(&w.from.join("a.png"));
        assert!(matches!(w.start(), Repaired::Waits(_)) && unfinished(&w.data));
        drop(held);
        // It can be read and not deleted: its entry goes back, and no second copy stays.
        let player = undeletable(&w.from.join("a.png"));
        assert!(matches!(w.start(), Repaired::Ready { says: None, .. }));
        assert_eq!((w.files(), w.paths()), (vec!["Old/a.png".to_string(), "data/moving.json".into()], vec![w.from.join("a.png")]));
        drop(player);
        // (Told once.)
        assert_eq!((was_told(&w.data), was_told(&w.data)), (false, true));
        power_cut_at(6);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.mover().run())).is_err());
        assert!(matches!(repair(&mut Vec::new(), &w.data, &w.to), Repaired::Waits(_)));
        assert!(matches!(w.start(), Repaired::Ready { says: None, .. }));
        assert_eq!((w.files(), w.paths()), (vec!["New/a.png".to_string(), "data/moving.json".into()], vec![w.to.join("a.png")]));
        // The drive isn't there: it waits, unless there's no reason to.
        let w = world(true);
        let gone = PathBuf::from(GONE);
        let mut r: Record = serde_json::from_slice(&std::fs::read(record_file(&w.data)).unwrap()).unwrap();
        r.to = gone.clone();
        r.file.as_mut().unwrap().new = gone.join("a.png");
        write_record(&w.data, &r).unwrap();
        assert!(matches!(w.start(), Repaired::Waits(_)));
        assert!(matches!(repair(&mut *w.held(), &w.data, &w.to), Repaired::Ready { .. }));
        assert_eq!(w.paths(), [w.from.join("a.png")]);
        // Half a record, as nothing here writes one.
        std::fs::write(record_file(&w.data), b"{\"from\":").unwrap();
        assert_eq!((w.start(), record_file(&w.data).exists()), (Repaired::Nothing, false));
    }

    /// The drive is pulled out during a copy.
    #[test]
    fn the_new_drive_goes() {
        let mut w = World::new(true);
        w.to = PathBuf::from(GONE);
        w.picture("a.png", b"a");
        assert_eq!(w.mover().run().early, Some(Early::Gone(w.to.clone())));
        assert_eq!(w.files(), ["Old/a.png", "data/moving.json"]);
        // The old one: its files aren't counted as done.
        let mut w = World::new(true);
        w.picture("a.png", b"a");
        let gone = std::mem::replace(&mut w.from, PathBuf::from(GONE));
        w.entry(&w.from.join("b.png").clone());
        let mut m = w.mover();
        m.from.push(gone);
        let r = m.run();
        assert_eq!((r.moved, r.early), (1, Some(Early::Gone(w.from.clone()))), "the other folder's move");
        assert_eq!(w.files(), ["New/a.png", "data/moving.json"]);
        // Said once, not at every start.
        assert!(!was_told(&w.data));
        assert_eq!(w.start(), Repaired::Ready { from: vec![w.from.clone(), w.dir.join("Old")], to: w.to.clone(), says: None });
        m.run();
        assert!(was_told(&w.data));
        // Another program has `moving.json` open for a while.
        let open = undeletable(&record_file(&w.data));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            drop(open);
        });
        write_record(&w.data, &Record { from: Vec::new(), to: w.to.clone(), file: None, told: false }).unwrap();
        assert!(read_record(&w.data).unwrap().from.is_empty());
    }

    /// The new file goes while it waits for the window: the old one stays.
    #[test]
    fn the_new_file_goes() {
        let mut w = World::new(true);
        let old = w.picture("a.png", b"a");
        let new = w.to.join("a.png");
        at(5, move || std::fs::remove_file(new).unwrap());
        assert_eq!(counts(&w.mover().run()), (0, 0, 1));
        assert_eq!((w.files(), w.paths()), (vec!["Old/a.png".to_string()], vec![old]));
        // The old one goes: the new one stays.
        let mut w = World::new(true);
        let old = w.picture("a.png", b"a");
        at(6, move || std::fs::remove_file(old).unwrap());
        assert_eq!(counts(&w.mover().run()), (1, 0, 0));
        assert_eq!((w.files(), w.paths()), (vec!["New/a.png".to_string()], vec![w.to.join("a.png")]));
    }

    /// The drives fail in the middle: no picture is lost, and none is there twice without an entry.
    #[test]
    fn a_damaged_drive() {
        // The copy can't be read at the next start: the entry goes back to the picture itself.
        let mut w = World::new(true);
        let old = w.picture("a.png", b"a");
        power_cut_at(6);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.mover().run())).is_err());
        BAD.set("the copy");
        assert!(matches!(w.start(), Repaired::Ready { says: Some(_), .. }));
        assert_eq!((w.files(), w.paths()), (vec!["New/a.png".to_string(), "Old/a.png".into(), "data/moving.json".into()], vec![old]));
        // What arrived can't be looked at: it goes.
        let mut w = World::new(true);
        let old = w.picture("a.png", b"a");
        BAD.set("what arrived");
        assert_eq!(counts(&w.mover().run()), (0, 0, 1));
        assert_eq!((w.files(), w.paths()), (vec!["Old/a.png".to_string()], vec![old]));
        BAD.set("");
        // The old file was edited, the history can't be written back, and then the old drive goes: the move
        // ends there, and the next start puts it right.
        let mut w = World::new(true);
        let old = w.picture("a.png", b"secret");
        w.picture("b.png", b"b");
        let (file, sign) = (old.clone(), w.data.join("drive is full"));
        let there = sign.clone();
        at(6, move || {
            std::fs::write(file, b"redacted").unwrap();
            std::fs::write(there, b"").unwrap();
            BAD.set("the drive");
        });
        let early = w.mover().run().early;
        assert!(matches!(early, Some(Early::Unwritten(_))), "{early:?}");
        assert_eq!(read_record(&w.data).unwrap().file.unwrap().old, old);
        std::fs::remove_file(sign).unwrap();
        BAD.set("");
        assert!(matches!(w.start(), Repaired::Ready { says: None, .. }));
        assert_eq!((w.files(), &w.paths()[0], std::fs::read(&old).unwrap()), (vec!["Old/a.png".to_string(), "Old/b.png".into(), "data/moving.json".into()], &old, b"redacted".to_vec()));
    }

    /// The folder was changed twice: from both, to the last one.
    #[test]
    fn from_two_folders() {
        let mut w = World::new(false);
        w.picture("m/a.png", b"a");
        let first = std::mem::replace(&mut w.from, w.dir.join("Second"));
        w.picture("m/a.png", b"b");
        // A month folder that is a link stays, also when what it shows is empty.
        let (real, link) = (w.dir.join("real"), w.from.join("link"));
        std::fs::create_dir_all(&real).unwrap();
        link_folder(&link, &real);
        w.picture("link/c.png", b"c");
        let mut m = w.mover();
        m.from.push(first);
        assert_eq!(counts(&m.run()), (3, 0, 0));
        assert_eq!(w.files(), ["New/link/c.png", "New/m/a (1).png", "New/m/a.png"]);
        assert!(link.is_dir() && !w.from.join("m").exists());
        if cfg!(windows) { std::fs::remove_dir(link) } else { std::fs::remove_file(link) }.unwrap();
    }

    #[test]
    fn folders_in_each_other() {
        let way = |f: &str, d: &str| way(Path::new(f), Path::new(d)).map(|p| p.to_string_lossy().into_owned());
        #[cfg(not(windows))]
        assert_eq!([way("/pics/Dec/a.png", "/pics/").as_deref(), way("/Pics/a.png", "/pics").as_deref()], [Some("Dec/a.png"), None]);
        #[cfg(windows)]
        assert_eq!(way(r"C:\Pics\Dec\a.png", "c:/pics/").as_deref(), Some(r"Dec\a.png"));
        #[cfg(windows)]
        assert_eq!(way(r"D:\a.png", r"D:\").as_deref(), Some("a.png"));
        #[cfg(windows)]
        assert_eq!([way(r"C:\Pics2\a.png", r"C:\Pics"), way(r"C:\Pics", r"C:\Pics"), way(r"C:\Pics\..\a.png", r"C:\Pics")], [None, None, None]);
        assert!(same_place(Path::new("C:/Pics"), Path::new(if cfg!(windows) { "c:\\pics\\" } else { "C:/Pics/" })));
        // Through a link: the same place, or files that have arrived.
        let mut w = World::new(true);
        w.to = w.dir.join("Link");
        link_folder(&w.to, &w.from);
        w.picture("a.png", b"a");
        assert!(same_place(&w.from, &w.to));
        assert_eq!(counts(&w.mover().run()), (0, 0, 0));
        if cfg!(windows) { std::fs::remove_dir(&w.to) } else { std::fs::remove_file(&w.to) }.unwrap();
        for copy in [false, true] {
            // The new one inside the old one.
            let mut w = World::new(copy);
            w.to = w.from.join("New");
            w.picture("a.png", b"a");
            w.picture("New/b.png", b"b");
            assert_eq!(counts(&w.mover().run()), (1, 0, 0));
            assert_eq!(w.files(), ["Old/New/a.png", "Old/New/b.png"]);
            // The other way round: they are in the new folder already.
            std::mem::swap(&mut w.from, &mut w.to);
            assert_eq!(counts(&w.mover().run()), (0, 0, 0));
        }
    }

    /// Paths longer than Windows' usual 260 letters.
    #[test]
    fn long_paths() {
        for copy in [false, true] {
            let mut w = World::new(copy);
            let name = format!("{}/{}/{}.png", "a".repeat(120), "b".repeat(120), "c".repeat(100));
            w.picture(&name, b"long");
            assert_eq!(counts(&w.mover().run()), (1, 0, 0));
            assert_eq!((w.files(), std::fs::read(&w.paths()[0]).unwrap()), (vec![format!("New/{name}")], b"long".to_vec()));
            // (Its folders went, as they are empty.)
            assert!(std::fs::read_dir(&w.from).unwrap().next().is_none());
        }
    }

    /// Half a line at the end of the history, and a line that can't be read.
    #[test]
    fn a_damaged_history() {
        let mut w = World::new(false);
        w.picture("a.png", b"a");
        let file = w.data.join("history.jsonl");
        let mut text = std::fs::read_to_string(&file).unwrap();
        text += "nonsense\n{\"id\":9,\"ki";
        std::fs::write(&file, text).unwrap();
        assert_eq!((counts(&w.mover().run()), w.paths()), ((1, 0, 0), vec![w.to.join("a.png")]));
    }

    #[test]
    fn what_is_said_at_the_end() {
        let says = |moved, in_use, failed, early| Report { moved, in_use, failed, early }.says().map(|s| s.0).unwrap_or_default();
        assert_eq!(says(324, 0, 0, None), "324 pictures moved.");
        assert_eq!(says(1, 0, 0, None), "1 picture moved.");
        assert_eq!(says(320, 4, 0, None), "320 moved. 4 stay in the old folder: they are in use.");
        assert_eq!(says(0, 1, 2, None), "0 moved. 1 stays in the old folder: it is in use. 2 couldn't be moved and stay in the old folder.");
        assert_eq!(says(3, 0, 0, Some(Early::Stopped)), "Stopped. 3 moved, the others stay in the old folder.");
        assert_eq!((says(0, 0, 0, None), says(3, 0, 0, Some(Early::Quit))), (String::new(), String::new()));
    }

    #[test]
    fn many_entries_are_found_fast() {
        let items: Vec<Item> = (0..5000).map(|n| serde_json::from_str(&format!("{{\"id\":{n},\"kind\":\"Image\",\"path\":\"C:/Pics/2026-12/{n}.png\",\"unix\":{}}}", 5000 - n)).unwrap()).collect();
        let since = std::time::Instant::now();
        let files = lying_in(&items, &[PathBuf::from(if cfg!(windows) { r"C:\Pics" } else { "C:/Pics" })], Path::new(r"D:\Pics"));
        assert_eq!((files.len(), &files[0]), (5000, &PathBuf::from("C:/Pics/2026-12/4999.png")));
        assert!(since.elapsed() < Duration::from_millis(500), "{:?}", since.elapsed());
    }

    /// A move between two real drives, with `SHARECRAB_TEST_DRIVE` as an empty folder on the other one.
    #[test]
    #[ignore = "needs a second drive"]
    fn between_two_drives() {
        let Some(other) = std::env::var_os("SHARECRAB_TEST_DRIVE").map(PathBuf::from) else { panic!("which drive?") };
        let mut w = World::new(false);
        w.to = other.join(format!("sharecrab-move-{:x}", crate::naming::random_u64()));
        let bytes = |n: usize| (0..4_000_000 + n).map(|i| (i * 31 + n * 7 + i / 977) as u8).collect::<Vec<u8>>();
        for n in 0..300 {
            w.picture(&format!("2026-{:02}/{n}.png", 1 + n % 12), &bytes(n));
        }
        let made = std::fs::metadata(&w.paths()[0]).unwrap();
        assert!(!one_drive(&w.from, &w.to));
        assert_eq!(look_over(&w.paths(), &w.to).files, 300);
        for back in [false, true] {
            if back {
                std::mem::swap(&mut w.from, &mut w.to);
            }
            let since = std::time::Instant::now();
            let r = w.mover().run();
            eprintln!("300 pictures, 1.2 GB: {:.1} s", since.elapsed().as_secs_f32());
            assert_eq!((counts(&r), &r.early), ((300, 0, 0), &None));
            for (n, p) in w.paths().iter().enumerate() {
                assert!(way(p, &w.to).is_some() && std::fs::read(p).unwrap() == bytes(n));
            }
            let is = std::fs::metadata(&w.paths()[0]).unwrap();
            assert_eq!((is.modified().unwrap(), is.created().unwrap()), (made.modified().unwrap(), made.created().unwrap()));
        }
        std::fs::remove_dir_all(&w.from).unwrap();
    }

    /// Times with many captures (see `history_speed_with_many`): each file that moves asks four times.
    #[test]
    #[ignore]
    fn move_speed_with_many() {
        use crate::history::many;
        for n in many::COUNTS {
            let mut items = crate::history::parse(&many::history(n, Path::new("/home/x/Pictures/Sharecrab")));
            let file = PathBuf::from(&items[n / 2].path);
            let said = |what: &str, job: &mut dyn FnMut()| many::said("move", n, what, job);
            said("whose file it is, by a look through all", &mut || assert_eq!(items.at(&file).len(), 1));
            said("the table of all files", &mut || _ = std::hint::black_box(Places::of(&items)));
            let places = Places::of(&items);
            said("whose file it is, by the table", &mut || assert_eq!(places.at(&file).len(), 1));
        }
    }
}
