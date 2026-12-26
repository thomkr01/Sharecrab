//! A file on its way up: read from the disk piece by piece, so that a long video takes no memory, until it is
//! there or the person stops it.

use std::fs::File;
use std::io::{Error, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Arc;
use std::time::SystemTime;

/// How often "Stop all uploads" was used: each upload notes the number when it starts.
static STOPS: AtomicU64 = AtomicU64::new(0);

/// End every upload that runs (they fail with "stopped").
pub fn stop_all() {
    STOPS.fetch_add(1, SeqCst);
}

/// One upload from the click to its end: whether it goes on.
pub struct Way {
    stops: u64,
    /// Its file can't be read any more.
    broke: std::sync::OnceLock<String>,
}

impl Way {
    pub fn new() -> Arc<Way> {
        Arc::new(Way { stops: STOPS.load(SeqCst), broke: Default::default() })
    }

    pub fn stopped(&self) -> bool {
        STOPS.load(SeqCst) != self.stops
    }

    /// Why there is no use in going on.
    pub fn over(&self) -> Option<String> {
        if self.stopped() { Some("stopped".into()) } else { self.broke.get().cloned() }
    }
}

/// A file that goes up.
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
        let file = File::open(path).map_err(|e| e.to_string())?;
        let about = file.metadata().map_err(|e| e.to_string())?;
        Ok(Outgoing { name, long: about.len(), way: way.clone(), file, changed: about.modified().ok() })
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
        let read = read.map_err(|why| Error::other(self.way.broke.get_or_init(|| why).clone()))?;
        self.at += read as u64;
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
            assert!(all(file.all().unwrap()).unwrap() == old);
        });
 
    }
}
