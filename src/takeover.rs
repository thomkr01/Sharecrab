//! A new version takes the place of the one that runs. The new version does it, and watches itself:
//! if it doesn't work, the version from before is put back.

use sharecrab_swap::Swap;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

/// What became of an update.
pub enum Updated {
    /// The new version runs.
    Runs,
    /// The new version didn't start or couldn't be put in: the one from before runs again.
    PutBack(String),
    /// Nothing was changed.
    Not(String),
}

/// A viewer runs from this program file as a program of its own (also one whose window is closed, while it
/// still saves a video). The update waits for these only: another copy of Sharecrab isn't replaced.
pub fn viewer_open(exe: &Path) -> bool {
    crate::install::arguments_of(exe).iter().any(|args| crate::viewer::is_viewer(args))
}

/// How long a new version may take until its window (or its tray icon) is there.
const COMES_UP: Duration = Duration::from_secs(60);
/// How long it's watched after that at least, before the old one is deleted.
const STAYS_UP: Duration = Duration::from_secs(3);
/// And how long until its window answers.
const ANSWERS: Duration = Duration::from_secs(30);

/// What each system does in its own way.
pub trait Place {
    /// The installed program.
    fn exe(&self) -> &Path;
    /// The new program beside the old one, tried once.
    fn prepare(&self) -> Result<(), String>;
    /// Close the installed program.
    fn close(&self) -> Result<(), String>;
    /// The prepared program becomes the installed one.
    fn put_in(&self) -> Result<(), String>;
    /// An installed Sharecrab runs.
    fn runs(&self) -> bool;
    /// The new version works: what tells the system about it is written.
    fn settle(&self) -> Result<(), String>;
}

/// What shows an update while it runs. It must answer at once: the update waits for it. (`()` shows nothing.)
pub trait Shows {
    /// The new version starts now, with these arguments too.
    fn starts(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// It started, as this process.
    fn started(&mut self, _process: u32) {}
    /// It's there.
    fn up(&mut self) {}
    /// It doesn't work: the one from before comes back.
    fn failed(&mut self) {}
}

impl Shows for () {}

/// Close the installed Sharecrab, put the program from the setup `from` in its place and start it with
/// `args`. If it doesn't come up, the old one is put back and started.
pub fn update(p: &impl Place, from: &Path, args: &[&str], mut shows: impl Shows) -> Updated {
    let exe = p.exe();
    if let Err(e) = p.prepare() {
        return Updated::Not(e);
    }
    let start = |more: Vec<String>| Command::new(exe).arg("--after-update").args(args).args(more).current_dir(exe.parent().unwrap_or(Path::new("."))).spawn();
    if let Err(e) = p.close() {
        // (Closed already, when only a viewer stays open. Else the one that runs stays.)
        let _ = start(Vec::new());
        return Updated::Not(e);
    }
    let kept = crate::updates::Kept::now();
    let swap = Swap::new(exe);
    let runs = p.put_in().and_then(|()| {
        crate::updates::note_installed(from);
        // (With arguments, it opens no window: there is nothing to show.)
        let more = if args.is_empty() { shows.starts() } else { Vec::new() };
        let mut new = start(more).map_err(|e| format!("The new Sharecrab didn't start: {e}"))?;
        shows.started(new.id());
        comes_up(&mut new, p).inspect_err(|_| {
            let _ = new.kill();
            let _ = new.wait();
        })?;
        shows.up();
        stays_up(&mut new).inspect_err(|_| {
            let _ = new.kill();
            let _ = new.wait();
        })
    });
    if let Err(e) = runs {
        shows.failed();
        kept.put_back(from);
        match if swap.unfinished() { swap.put_back() } else { Ok(()) } {
            Ok(()) => drop(swap.finish()),
            // (It stays beside the new one.)
            Err(e) => crate::applog::line(&format!("Error: the Sharecrab from before couldn't be put back: {e}")),
        }
        let _ = start(Vec::new());
        return Updated::PutBack(e);
    }
    if let Err(e) = p.settle() {
        crate::applog::line(&format!("Error: {e}"));
    }
    let _ = swap.finish();
    Updated::Runs
}

/// Writes into the log what became of the update from the setup `from`.
pub fn log(from: &Path, done: &Updated) {
    let version = crate::updates::release_of_setup(from).unwrap_or_else(|| crate::VERSION.into());
    crate::applog::line(&match done {
        Updated::Runs => format!("Updated to {version}."),
        Updated::PutBack(e) => format!("Error: the update to {version} failed, the version from before is back: {e}"),
        Updated::Not(e) => format!("Error: the update to {version} failed, nothing was changed: {e}"),
    });
}

/// An update that was stopped after its swap (the power went) is brought to its end.
pub fn finish(p: &impl Place) {
    let swap = Swap::new(p.exe());
    if swap.unfinished() && p.settle().is_ok() {
        let _ = swap.finish();
    }
}

/// Waits until the new Sharecrab says that it's up.
fn comes_up(new: &mut Child, p: &impl Place) -> Result<(), String> {
    let since = Instant::now();
    while since.elapsed() < COMES_UP {
        if crate::updates::held(crate::updates::UP) {
            return Ok(());
        }
        if let Ok(Some(status)) = new.try_wait() {
            // (One that was opened by hand in the same moment is the one that stays.)
            return if status.success() && p.runs() { Ok(()) } else { Err(stopped("at its start", status)) };
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err("The new Sharecrab didn't open".into())
}

/// Waits until the new Sharecrab's window has answered for a while. Closed by hand is fine too.
fn stays_up(new: &mut Child) -> Result<(), String> {
    let since = Instant::now();
    while since.elapsed() < ANSWERS {
        match new.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(stopped("right after its start", status)),
            _ if since.elapsed() >= STAYS_UP && crate::updates::held(crate::updates::ANSWERS) => return Ok(()),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    Err("The new Sharecrab's window doesn't answer".into())
}

fn stopped(when: &str, status: ExitStatus) -> String {
    format!("The new Sharecrab stopped {when} ({status})")
}
