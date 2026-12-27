//! A file on its way up: read from the disk piece by piece, so that a long video takes no memory, until it is
//! there or the person stops it. And the turns: only some uploads run at the same time.

use crate::locks::Mutex;
use std::fs::File;
use std::io::{Error, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// An upload that takes no longer shows no percentage.
const QUICK: Duration = Duration::from_secs(1);

/// How often "Stop all uploads" was used: each upload notes the number when it starts.
static STOPS: AtomicU64 = AtomicU64::new(0);

/// End every upload that runs or waits (they fail with "stopped").
pub fn stop_all() {
    STOPS.fetch_add(1, SeqCst);
}

/// One upload from the click to its end: whether it goes on, and how far it is.
pub struct Way {
    stops: u64,
    sent: AtomicU64,
    of: AtomicU64,
    /// Why its file can't go up, or not any more.
    broke: std::sync::OnceLock<String>,
    /// How its file was when it went: size and time.
    was: Mutex<Option<(u64, SystemTime)>>,
    state: Mutex<State>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Waits,
    /// Its place in the line, and since when.
    Runs(u64, Instant),
    Ended,
}

impl Way {
    pub fn new() -> Arc<Way> {
        Arc::new(Way { stops: STOPS.load(SeqCst), sent: AtomicU64::new(0), of: AtomicU64::new(0), broke: Default::default(), was: Mutex::new(None), state: Mutex::new(State::Waits) })
    }

    pub fn stopped(&self) -> bool {
        STOPS.load(SeqCst) != self.stops
    }

    /// Why there is no use in going on.
    pub fn over(&self) -> Option<String> {
        if self.stopped() { Some("stopped".into()) } else { self.broke.get().cloned() }
    }

    /// The file itself can't go up, whatever the network and the host do.
    pub fn breaks(&self, why: String) -> String {
        self.broke.get_or_init(|| why).clone()
    }

    /// Whether the file that went up is still the one at its place. Another program can have saved a new one there.
    pub fn still_there(&self, path: &Path) -> std::io::Result<bool> {
        let now = path.metadata()?;
        Ok(*self.was.lock().unwrap_or_else(|e| e.into_inner()) == Some((now.len(), now.modified()?)))
    }

    pub fn file_broke(&self) -> bool {
        self.broke.get().is_some()
    }

    fn state(&self) -> State {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, state: State) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = state;
    }

    /// The server has answered, or nobody waits for that any more.
    pub fn ended(&self) -> bool {
        self.stopped() || self.state() == State::Ended
    }

    /// The text, with how many wait for the first of those that run, and how far it is. None: it waits itself.
    pub fn says(&self, text: &str) -> Option<(String, String)> {
        let State::Runs(id, since) = self.state() else { return None };
        // (Not 100: the server hasn't answered.)
        let percent = (self.sent.load(SeqCst) * 100 / self.of.load(SeqCst).max(1)).min(99);
        // (A small file is up before anybody can read a number.)
        let far = if since.elapsed() > QUICK { format!("{percent}\u{A0}%") } else { String::new() };
        let line = line();
        let waiting = line.len().saturating_sub(MOST);
        let more = if waiting > 0 && line.first() == Some(&id) { format!("\n{waiting} more waiting") } else { String::new() };
        Some((format!("{text}{more}"), far))
    }

    /// Wait so long, or until it is stopped.
    pub fn pause(&self, long: Duration) {
        let since = Instant::now();
        while !self.stopped() && since.elapsed() < long {
            std::thread::sleep(Duration::from_millis(50).min(long));
        }
    }
}

/// So many uploads run at once. More make each other slower, and hosts turn people away who send many.
pub const MOST: usize = 3;

/// Sharecrab ends, and gives them only some minutes: nobody waits for a turn any more.
static HURRY: AtomicBool = AtomicBool::new(false);

pub fn all_at_once() {
    HURRY.store(true, SeqCst);
}

/// The uploads that run, and behind them those that wait.
static LINE: Mutex<Vec<u64>> = Mutex::new(Vec::new());

fn line() -> std::sync::MutexGuard<'static, Vec<u64>> {
    LINE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A place in the line of uploads, until it is dropped.
pub struct Turn(u64, Arc<Way>);

impl Turn {
    pub fn queue(way: &Arc<Way>) -> Turn {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let id = LAST.fetch_add(1, SeqCst);
        line().push(id);
        Turn(id, way.clone())
    }

    fn has_come(&self) -> bool {
        line().iter().take(MOST).any(|id| *id == self.0)
    }

    /// Wait until it is this one's turn. False: it was stopped meanwhile.
    pub fn wait(&self) -> bool {
        let way = &self.1;
        while !way.stopped() && !self.has_come() && !HURRY.load(SeqCst) {
            way.pause(Duration::from_millis(100));
        }
        way.set(State::Runs(self.0, Instant::now()));
        !way.stopped()
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.1.set(State::Ended);
        line().retain(|id| *id != self.0);
    }
}

/// A file that goes up. It is opened at the click: an upload that waits still has it when it's replaced or
/// deleted meanwhile.
pub struct Outgoing {
    pub name: String,
    pub long: u64,
    pub way: Arc<Way>,
    file: File,
    changed: Option<SystemTime>,
}

impl Outgoing {
    pub fn open(path: &Path, way: &Arc<Way>) -> Result<Outgoing, String> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        let file = File::open(path).map_err(|e| {
            // (Not when its whole drive is away: then the next one isn't there either.)
            let own = (e.kind() == std::io::ErrorKind::NotFound || crate::os::files::used_or_refused(&e)) && crate::os::files::drive_there(path);
            if own { way.breaks(e.to_string()) } else { e.to_string() }
        })?;
        Outgoing { name, long: 0, way: way.clone(), file, changed: None }.as_it_is_now()
    }

    /// Once it goes: another program can have written into it while it waited.
    pub fn as_it_is_now(self) -> Result<Outgoing, String> {
        let about = self.file.metadata().map_err(|e| e.to_string())?;
        self.way.of.store(about.len(), SeqCst);
        *self.way.was.lock().unwrap_or_else(|e| e.into_inner()) = about.modified().ok().map(|time| (about.len(), time));
        Ok(Outgoing { long: about.len(), changed: about.modified().ok(), ..self })
    }

    /// The bytes from `from` to before `to`. One part at a time: they share the place in the file.
    pub fn part(&self, from: u64, to: u64) -> Result<Part, String> {
        let mut file = self.file.try_clone().map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(from)).map_err(|e| e.to_string())?;
        Ok(Part { file, at: from, to, long: self.long, changed: self.changed, way: self.way.clone() })
    }

    pub fn all(&self) -> Result<Part, String> {
        self.part(0, self.long)
    }
}

pub struct Part {
    file: File,
    at: u64,
    to: u64,
    /// How the file was when the upload began.
    long: u64,
    changed: Option<SystemTime>,
    way: Arc<Way>,
}

impl Part {
    /// Another program wrote into it, so what went up can be half old and half new.
    fn rewritten(&self) -> bool {
        self.file.metadata().is_ok_and(|now| now.modified().ok() != self.changed)
    }
}

impl Read for Part {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(why) = self.way.over() {
            return Err(Error::other(why));
        }
        // Small pieces, so a stop is noticed quickly.
        let most = (self.to - self.at).min(buf.len() as u64).min(64 << 10) as usize;
        if most == 0 {
            return Ok(0);
        }
        let read = match self.file.read(&mut buf[..most]) {
            Err(e) if e.kind() == ErrorKind::Interrupted => return Err(e),
            // (The server was told how much comes.)
            Ok(0) => Err("the file became shorter during the upload".to_string()),
            Ok(n) if self.at + n as u64 == self.long && self.rewritten() => Err("the file was changed during the upload".to_string()),
            other => other.map_err(|e| format!("the file can't be read any more: {e}")),
        };
        let read = read.map_err(|why| Error::other(self.way.breaks(why)))?;
        self.at += read as u64;
        self.way.sent.store(self.at, SeqCst);
        Ok(read)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A file with these bytes, gone from its folder once `with` is done.
    pub fn with_file<T>(bytes: &[u8], with: impl FnOnce(&Path) -> T) -> T {
        let path = std::env::temp_dir().join(format!("sharecrab-outgoing-{:x}.bin", crate::naming::random_u64()));
        std::fs::write(&path, bytes).unwrap();
        let done = with(&path);
        std::fs::remove_file(path).unwrap();
        done
    }

    /// Hold it while uploads take their turns: there is one line for the whole program.
    pub fn line_alone() -> std::sync::MutexGuard<'static, ()> {
        static ALONE: Mutex<()> = Mutex::new(());
        ALONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A way that was stopped, without stopping the uploads of other tests.
    pub fn stopped() -> Arc<Way> {
        let mut way = Way::new();
        Arc::get_mut(&mut way).unwrap().stops = u64::MAX;
        way
    }

    fn all(part: Part) -> std::io::Result<Vec<u8>> {
        let mut read = Vec::new();
        std::io::BufReader::new(part).read_to_end(&mut read).map(|_| read)
    }

    #[test]
    fn parts_of_a_file() {
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        with_file(&bytes, |path| {
            let file = Outgoing::open(path, &Way::new()).unwrap();
            assert_eq!(file.long, 200_000);
            for (from, to) in [(0, 200_000), (100, 90_000), (90_000, 200_000), (5, 5), (0, 1)] {
                assert!(all(file.part(from, to).unwrap()).unwrap() == bytes[from as usize..to as usize], "{from} to {to}");
            }
        });
        with_file(b"", |path| assert!(all(Outgoing::open(path, &Way::new()).unwrap().all().unwrap()).unwrap().is_empty()));
    }

    #[test]
    fn a_stop_and_a_changed_file_end_it() {
        let (old, new) = ([1; 200_000], [2; 200_000]);
        with_file(&old, |path| {
            assert_eq!(all(Outgoing::open(path, &stopped()).unwrap().all().unwrap()).unwrap_err().to_string(), "stopped");
            let changed = |now: &[u8]| {
                std::fs::write(path, old).unwrap();
                std::fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
                let file = Outgoing::open(path, &Way::new()).unwrap();
                std::fs::write(path, now).unwrap();
                (all(file.all().unwrap()).map_err(|e| e.to_string()), file.way.over())
            };
            for (now, why) in [(&new[..], "changed"), (&[&new[..], &new[..]].concat(), "changed"), (&new[..9], "shorter")] {
                let (read, over) = changed(now);
                assert!(read.unwrap_err().contains(why) && over.unwrap().contains(why));
            }
            // Replaced or deleted, as Sharecrab does it: the file from the click goes up.
            std::fs::write(path, old).unwrap();
            let file = Outgoing::open(path, &Way::new()).unwrap();
            crate::savefile::write_whole(path, &new).unwrap();
            assert!(all(file.as_it_is_now().unwrap().all().unwrap()).unwrap() == old);
        });
    }

    /// Three run, the others follow in order, and the first that runs says how many wait.
    /// Another program saved a new file at the place of the one that goes up, or wrote into it afterwards.
    #[test]
    fn a_new_file_at_its_place_is_seen() {
        with_file(b"old", |path| {
            let way = Way::new();
            let file = Outgoing::open(path, &way).unwrap().as_it_is_now().unwrap();
            assert!(way.still_there(path).unwrap());
            let new = path.with_extension("new");
            std::fs::write(&new, "new").unwrap();
            File::options().write(true).open(&new).unwrap().set_modified(file.changed.unwrap() + Duration::from_secs(5)).unwrap();
            std::fs::rename(&new, path).unwrap();
            assert!(!way.still_there(path).unwrap());
            // (It still has the old one.)
            let mut sent = String::new();
            file.all().unwrap().read_to_string(&mut sent).unwrap();
            assert_eq!(sent, "old");
            assert!(way.still_there(&new).is_err());
        });
    }

    #[test]
    fn uploads_take_turns() {
        let _alone = line_alone();
        let mut ways: Vec<_> = (0..5).map(|_| Way::new()).collect();
        ways[4] = stopped();
        let mut turns: Vec<_> = ways.iter().map(Turn::queue).collect();
        assert_eq!(turns.iter().map(Turn::has_come).collect::<Vec<_>>(), [true, true, true, false, false]);
        assert_eq!(ways[0].says("Up\u{2026}"), None);
        assert!(turns[..3].iter().all(Turn::wait) && !turns[4].wait());
        let says = |way: &Way| way.says("Up\u{2026}").unwrap();
        assert_eq!(says(&ways[1]), ("Up\u{2026}".into(), String::new()));
        let State::Runs(id, since) = ways[0].state() else { panic!("it doesn't run") };
        ways[0].set(State::Runs(id, since - 2 * QUICK));
        ways[0].of.store(200, SeqCst);
        ways[0].sent.store(87, SeqCst);
        assert_eq!(says(&ways[0]), ("Up\u{2026}\n2 more waiting".into(), "43\u{A0}%".into()));
        assert_eq!(says(&ways[1]).0, "Up\u{2026}");
        assert_eq!(ways[3].says("Up\u{2026}"), None);
        // One that breaks off gives its place away too.
        turns.remove(1);
        assert!(ways[1].ended() && turns[2].wait() && !ways[3].ended() && ways[4].ended());
        turns.clear();
        assert!(ways.iter().all(|w| w.ended()) && line().is_empty());
    }
}
