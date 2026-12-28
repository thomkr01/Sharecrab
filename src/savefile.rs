//! Writing a file whole or not at all, waiting for one that another program has, and room on its drive.

use crate::naming::{self, free_path};
use crate::os::files::Placing;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// How long the window's thread waits for a file; one that nobody waits for can wait longer.
pub const SHORT_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
pub const LONG_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Do this with a file, again for so long while `busy` says that another program (a virus scanner, a
/// sync program) has it.
pub fn when_free<T>(wait: std::time::Duration, busy: fn(&std::io::Error) -> bool, mut what: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    // (Counted, so that a busy PC doesn't take the tries away.)
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(20);
    for _ in 0..wait.as_millis() / PAUSE.as_millis() {
        match what() {
            Err(e) if busy(&e) => std::thread::sleep(PAUSE),
            done => return done,
        }
    }
    what()
}

/// All of a file or an answer from elsewhere, or an error when it holds more than `most` bytes.
pub fn read_at_most(from: impl Read, most: u64) -> std::io::Result<Vec<u8>> {
    let mut all = Vec::new();
    from.take(most + 1).read_to_end(&mut all)?;
    if all.len() as u64 > most {
        return Err(std::io::Error::new(std::io::ErrorKind::FileTooLarge, format!("it's bigger than {} MB", most >> 20)));
    }
    Ok(all)
}

/// The error of a job that was given up.
const TOO_LATE: &str = "it didn't start in time";

thread_local! {
    static GIVEN_UP: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

/// Makes a file, unless the start took too long and is given up: another try can be writing it by now. What takes
/// long before the file is there asks `still_wanted` just before it makes it.
pub fn in_time<T>(given_up: &Arc<AtomicBool>, make: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    GIVEN_UP.set(Some(given_up.clone()));
    let made = still_wanted().and_then(|()| make()).and_then(|made| still_wanted().map(|()| made));
    GIVEN_UP.set(None);
    made
}

/// An error once the job of `in_time` on this thread is given up.
pub fn still_wanted() -> Result<(), String> {
    let gone = GIVEN_UP.with_borrow(|given_up| given_up.as_ref().is_some_and(|g| g.load(Ordering::SeqCst)));
    if gone { Err(TOO_LATE.into()) } else { Ok(()) }
}

/// A name beside a file for what takes its place once it's whole. (`tasks` removes one that was left behind.)
pub fn half_name(file: &Path) -> PathBuf {
    file.with_file_name(format!("sharecrab-{:x}.tmp", crate::naming::random_u64()))
}

/// Puts a file made under such a name into its place, once all of it is on the drive. If it can't, it's removed.
pub fn put(made: &Path, to: &Path) -> std::io::Result<()> {
    on_the_drive(made)?;
    put_kept(made, to)
}

/// The first half of `put`. A large file takes a while, so whoever holds its place (`Placing`) does this before.
pub fn on_the_drive(made: &Path) -> std::io::Result<()> {
    let open = || std::fs::OpenOptions::new().write(true).open(made);
    let kept = when_free(LONG_WAIT, crate::os::files::used, open).and_then(|f| f.sync_all());
    kept.inspect_err(|_| _ = std::fs::remove_file(made))
}

/// The second half.
pub fn put_kept(made: &Path, to: &Path) -> std::io::Result<()> {
    let done = when_free(LONG_WAIT, crate::os::files::used, || crate::os::files::put_over(made, to));
    done.inspect_err(|_| _ = std::fs::remove_file(made))
}

/// The same for a file whose name was free when it was begun: another one that has it by now stays as it is.
pub fn put_new(made: &Path, to: &Path) -> Result<(), String> {
    on_the_drive(made).map_err(|e| e.to_string())?;
    let _only = Placing::start(to);
    if to.metadata().is_ok_and(|m| m.len() > 0) {
        let _ = std::fs::remove_file(made);
        return Err("Another file has its name by now".into());
    }
    put_kept(made, to).map_err(|e| e.to_string())
}

/// Write a whole file or nothing: what was there stays until the new one is complete.
pub fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    Half::make(path, |tmp| std::fs::write(tmp, bytes))?.place(path)
}

/// The same, and all of it is on the drive before it takes the place: also a power cut leaves one of the two whole.
/// (That takes longer.)
pub fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    Half::synced(path, bytes)?.place(path)
}

/// A new file for a place, whole but not there yet. Without `place` it goes again.
pub struct Half(PathBuf);

impl Half {
    fn make(path: &Path, write: impl FnOnce(&Path) -> std::io::Result<()>) -> std::io::Result<Half> {
        stand_in_full(path)?;
        // (A name of its own: two threads can write the same file. A short one: the file's can be as long as names can be.)
        let half = Half(half_name(path));
        write(&half.0).map(|()| half)
    }

    /// All of it is on the drive.
    pub fn synced(path: &Path, bytes: &[u8]) -> std::io::Result<Half> {
        Half::make(path, |tmp| std::fs::File::create(tmp).and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all())))
    }

    /// More for its end.
    pub fn add(&self, bytes: &[u8]) -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().append(true).open(&self.0)?;
        f.write_all(bytes).and_then(|()| f.sync_all())
    }

    pub fn place(&self, path: &Path) -> std::io::Result<()> {
        let _only = Placing::start(path);
        when_free(SHORT_WAIT, crate::os::files::used, || crate::os::files::put_over(&self.0, path))
    }
}

impl Drop for Half {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn is_full(folder: &Path) -> String {
    format!("The drive of {} is full.", folder.display())
}

/// What a recording leaves free: closing its file needs some, and a video that isn't closed can't
/// be played.
pub const LEAST_ROOM: u64 = 100 << 20;

/// The bytes free for a file in this folder; None when that can't be told.
pub fn room(folder: &Path) -> Option<u64> {
    if stand_in_full(folder).is_err() {
        return Some(0);
    }
    // (A folder that isn't made yet: the one it goes in.)
    crate::os::files::room(folder.ancestors().find(|f| f.is_dir())?)
}

/// There's (almost) no room left on this folder's drive.
pub fn nearly_full(folder: &Path) -> bool {
    room(folder).is_some_and(|free| free < LEAST_ROOM)
}

/// Says it when the drive of this folder has less room than a new file of about so many bytes takes.
pub fn has_room(folder: &Path, bytes: u64) -> Result<(), String> {
    let free = room(folder).filter(|free| *free < bytes);
    let size = |bytes: u64| match bytes as f64 / f64::from(1 << 20) {
        mb if mb >= 1000. => format!("{:.1} GB", mb / 1024.),
        mb => format!("{:.0} MB", mb.ceil()),
    };
    free.map_or(Ok(()), |free| Err(format!("The drive of {} has no room for this: it takes about {}, and {} is free.", folder.display(), size(bytes), size(free))))
}

/// This folder can take files of so many bytes now (0: a recording). It's tried with a small one.
pub fn takes(folder: &Path, bytes: u64) -> bool {
    let needed = if bytes == 0 { LEAST_ROOM } else { bytes + (1 << 20) };
    if room(folder).is_some_and(|free| free < needed) || std::fs::create_dir_all(folder).is_err() {
        return false;
    }
    let trial = folder.join(format!("sharecrab-{:x}", naming::random_u64()));
    let fits = write_whole(&trial, b"room?").is_ok();
    let _ = std::fs::remove_file(trial);
    fits
}

/// For trying it out in the test build: a folder with a file "drive is full" in it takes nothing.
pub fn stand_in_full(folder: &Path) -> std::io::Result<()> {
    if cfg!(debug_assertions) && folder.ancestors().any(|f| f.join("drive is full").exists()) {
        return Err(std::io::ErrorKind::StorageFull.into());
    }
    Ok(())
}

/// Write a new file. When another one took the name in the meantime, a number goes after it.
pub fn write_new(mut path: PathBuf, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let base = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = path.extension().unwrap_or_default().to_string_lossy().into_owned();
    // (Empty at first: from here on the name is taken.)
    while let Err(e) = std::fs::File::create_new(&path) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e);
        }
        path = free_path(path.parent().unwrap_or(Path::new("")), &base, &ext);
    }
    if let Err(e) = write_whole(&path, bytes) {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Something that another program has for a moment, such as a file that a virus scanner reads.
    pub fn let_go_later<T: Send + 'static>(held: T) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            drop(held)
        })
    }

    /// A virus scanner that reads a new file for a moment keeps it neither from its place nor from the drive.
    #[cfg(windows)]
    #[test]
    fn a_new_file_that_a_scanner_reads_gets_its_place() {
        use std::os::windows::fs::OpenOptionsExt;
        let to = std::env::temp_dir().join(format!("sharecrab-held-{:x}.png", naming::random_u64()));
        // (1: others may only read.)
        let read = |file: &Path| let_go_later(std::fs::File::options().read(true).share_mode(1).open(file).unwrap());
        let half = Half::synced(&to, b"whole").unwrap();
        let reads = read(&half.0);
        let done = half.place(&to);
        reads.join().unwrap();
        assert!(done.is_ok() && std::fs::read(&to).unwrap() == b"whole");
        let reads = read(&to);
        let kept = on_the_drive(&to);
        reads.join().unwrap();
        assert!(kept.is_ok() && to.exists());
        // One whose place another takes, also when others may write in it (3), only not delete it.
        for share in [1, 3] {
            let reads = let_go_later(std::fs::File::options().read(true).share_mode(share).open(&to).unwrap());
            let done = write_whole(&to, &[share as u8]);
            reads.join().unwrap();
            assert!(done.is_ok() && std::fs::read(&to).unwrap() == [share as u8]);
        }
        // One that stays in use is given up in time.
        let held = std::fs::File::options().read(true).share_mode(1).open(&to).unwrap();
        let since = std::time::Instant::now();
        assert!(write_whole(&to, b"new").is_err() && since.elapsed() < 5 * SHORT_WAIT);
        drop(held);
        std::fs::remove_file(&to).unwrap();
    }

    /// A slow drive holds up only the file that goes there.
    #[cfg(target_os = "linux")]
    #[test]
    fn no_one_waits_while_a_file_goes_to_the_drive() {
        let dir = std::env::temp_dir().join(format!("sharecrab-slow-{:x}", naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (made, to) = (dir.join("made.tmp"), dir.join("film.webp"));
        // (Opening this one waits for a reader. That one gets it once the other end is on its way to the drive.)
        assert!(std::process::Command::new("mkfifo").arg(&made).status().unwrap().success());
        let held = Placing::start(&to);
        let (from, file) = (made.clone(), to.clone());
        let puts = std::thread::spawn(move || put_new(&from, &file));
        let (tell, told) = std::sync::mpsc::channel();
        let reads = std::thread::spawn(move || tell.send(std::fs::File::open(made)));
        let before = told.recv_timeout(std::time::Duration::from_secs(10));
        drop(held);
        let _ = (puts.join(), reads.join());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(before.is_ok(), "it waits for its place first");
    }

    /// A job that is given up while it still gets ready makes no file, and none made later is held up by it.
    #[test]
    fn a_job_that_was_given_up_makes_no_file() {
        let given_up = Arc::new(AtomicBool::new(false));
        let mut made = false;
        let done = in_time(&given_up, || {
            still_wanted()?;
            given_up.store(true, Ordering::SeqCst);
            still_wanted()?;
            made = true;
            Ok(())
        });
        assert_eq!((done, made, still_wanted()), (Err(TOO_LATE.into()), false, Ok(())));
    }

    /// A file whose name is as long as names can be is saved too.
    #[test]
    fn a_long_name_is_written() {
        let file = std::env::temp_dir().join("あ".repeat(83) + ".png");
        write_whole(&file, b"picture").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"picture");
        std::fs::remove_file(&file).unwrap();
    }
}
