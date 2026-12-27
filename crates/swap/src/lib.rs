//! Puts a new program in the place of an old one.
//!
//! The new program is written beside the old one, reaches the disk and starts once there. Then one
//! rename puts it in place. Whenever the power goes, one whole program is there: the old or the new.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Error, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A program that lacks a library of this system does not get this far. A virus scanner can hold up
/// the first start.
const START_LIMIT: Duration = Duration::from_secs(30);
/// How long a file may be held by another program, such as a virus scanner.
const HELD_LIMIT: Duration = Duration::from_secs(10);

/// The place of a program, and of the two files beside it.
pub struct Swap {
    program: PathBuf,
    new: PathBuf,
    old: PathBuf,
}

impl Swap {
    pub fn new(program: &Path) -> Swap {
        // "Sharecrab.exe" gives "Sharecrab.new.exe": Windows starts only files that end in .exe.
        let beside = |mark: &str| {
            let mut name = OsString::from(program.file_stem().unwrap_or_default());
            name.push(mark);
            if let Some(end) = program.extension() {
                name.push(".");
                name.push(end);
            }
            program.with_file_name(name)
        };
        Swap { program: program.into(), new: beside(".new"), old: beside(".old") }
    }

    /// Writes the new program beside the old one, unless it is there already, and starts it there
    /// once. Nothing else changes, also after an error.
    pub fn prepare(&self, program: &[u8]) -> io::Result<()> {
        let there = fs::read(&self.new).is_ok_and(|there| there == program) && self.stays().is_ok();
        let made = if there { Ok(()) } else { self.write(program) }.and_then(|()| starts(&self.new));
        if made.is_err() {
            let _ = insist(|| fs::remove_file(&self.new));
        }
        made
    }

    /// The new program that is there already can be started, and is on the disk. (An earlier try can have ended before.)
    fn stays(&self) -> io::Result<()> {
        #[cfg(unix)]
        {
            let file = fs::File::open(&self.new)?;
            file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
            file.sync_all()?;
        }
        Ok(())
    }

    fn write(&self, program: &[u8]) -> io::Result<()> {
        if let Some(folder) = self.program.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut file = insist(|| fs::File::create(&self.new))?;
        file.write_all(program)?;
        #[cfg(unix)]
        file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        // Without this, a power cut after the rename could leave an empty program.
        file.sync_all()
    }

    /// The prepared program isn't wanted any more.
    pub fn unprepare(&self) -> io::Result<()> {
        insist(|| missing_is_fine(fs::remove_file(&self.new)))
    }

    /// Puts the prepared program in place. The old one stays beside it until `finish`.
    pub fn put_in(&self) -> io::Result<()> {
        if self.program.exists() {
            insist(|| missing_is_fine(fs::remove_file(&self.old)))?;
            // A second name for the same file. A rename would leave a moment without a program.
            if fs::hard_link(&self.program, &self.old).is_err()
                && let Err(error) = fs::copy(&self.program, &self.old)
            {
                // (Half a program must not be put back.)
                let _ = fs::remove_file(&self.old);
                return Err(error);
            }
        }
        let done = insist(|| fs::rename(&self.new, &self.program));
        if done.is_err() {
            let _ = fs::remove_file(&self.old);
        }
        done
    }

    /// Puts the old program back in place.
    pub fn put_back(&self) -> io::Result<()> {
        insist(|| fs::rename(&self.old, &self.program))
    }

    /// `put_in` was done and `finish` was not.
    pub fn unfinished(&self) -> bool {
        self.old.exists()
    }

    /// The new program works, or the old one is back: the files beside it go.
    pub fn finish(&self) -> io::Result<()> {
        let new = self.unprepare();
        insist(|| missing_is_fine(fs::remove_file(&self.old))).and(new)
    }
}

/// Tries again while another program holds the file.
pub fn insist<T>(mut work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let start = Instant::now();
    loop {
        match work() {
            Err(error) if held(&error) && start.elapsed() < HELD_LIMIT => std::thread::sleep(Duration::from_millis(20)),
            done => return done,
        }
    }
}

/// The folders for temporary files that a setup unpacks Sharecrab into: this, then the first 16 digits of
/// the program's SHA-256.
pub const UNPACKED: &str = "Sharecrab-Setup-";

/// Deletes the folders that setups left, except `keep`. (A program that runs can't be deleted.)
pub fn clean_unpacked(temporary: &Path, keep: Option<&Path>) {
    for folder in fs::read_dir(temporary).into_iter().flatten().flatten() {
        let name = folder.file_name();
        let sum = name.to_str().and_then(|name| name.strip_prefix(UNPACKED));
        if sum.is_some_and(|sum| sum.len() == 16 && sum.bytes().all(|c| c.is_ascii_hexdigit())) && Some(&*folder.path()) != keep {
            let _ = fs::remove_dir_all(folder.path());
        }
    }
}

fn held(error: &Error) -> bool {
    // Windows: access denied (also for a program that still runs), sharing violation, lock violation
    // and a file with an open picture of itself in memory.
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33 | 1224))
}

fn missing_is_fine(done: io::Result<()>) -> io::Result<()> {
    done.or_else(|error| if error.kind() == ErrorKind::NotFound { Ok(()) } else { Err(error) })
}

/// Runs `program --version`, which has to end with success soon.
fn starts(program: &Path) -> io::Result<()> {
    let start = Instant::now();
    // (On Windows a scanner can hold a file that was just written.)
    let mut child = insist(|| Command::new(program).arg("--version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn())?;
    loop {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                let mut why = String::new();
                if let Some(mut errors) = child.stderr.take() {
                    let _ = errors.read_to_string(&mut why);
                }
                return Err(Error::other(format!("the new program does not start here ({status}) {}", why.trim())));
            }
            None if start.elapsed() > START_LIMIT => {
                child.kill()?;
                child.wait()?;
                return Err(Error::other("the new program does not start here (no answer)"));
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that is really there, and a folder that goes after the test.
    fn place(name: &str) -> (PathBuf, Swap) {
        let folder = std::env::temp_dir().join(format!("sharecrab-swap-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let swap = Swap::new(&folder.join(if cfg!(windows) { "Program.exe" } else { "program" }));
        fs::write(&swap.program, "old").unwrap();
        (folder, swap)
    }

    /// What is in the folder: (the program, a new one, an old one).
    fn there(s: &Swap) -> [Option<String>; 3] {
        [&s.program, &s.new, &s.old].map(|f| fs::read_to_string(f).ok())
    }

    fn some(s: &str) -> Option<String> {
        Some(s.into())
    }

    #[test]
    fn only_what_setups_left_goes() {
        let (folder, _) = place("unpacked");
        let [own, other, not_ours, short] = ["Sharecrab-Setup-0123456789abcdef", "Sharecrab-Setup-1123456789abcdef", "Sharecrab-Setup-my-own-pictures", "Sharecrab-Setup-1"].map(|name| {
            let one = folder.join(name);
            fs::create_dir(&one).unwrap();
            fs::write(one.join("Setup.exe"), "x").unwrap();
            one
        });
        clean_unpacked(&folder, Some(&own));
        assert!(!other.exists() && [&own, &not_ours, &short].iter().all(|one| one.join("Setup.exe").exists()));
        clean_unpacked(&folder, None);
        assert!(!own.exists() && not_ours.exists() && short.exists());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn in_and_back() {
        let (folder, s) = place("back");
        s.write(b"new").unwrap();
        assert_eq!(there(&s), [some("old"), some("new"), None]);
        assert!(!s.unfinished());
        s.put_in().unwrap();
        assert_eq!(there(&s), [some("new"), None, some("old")]);
        assert!(s.unfinished());
        s.put_back().unwrap();
        assert_eq!(there(&s), [some("old"), None, None]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_stopped_update_does_not_stop_the_next_one() {
        let (folder, s) = place("again");
        // The power went between the second name and the rename, and later before `finish`.
        fs::hard_link(&s.program, &s.old).unwrap();
        s.write(b"new").unwrap();
        s.put_in().unwrap();
        s.write(b"newer").unwrap();
        s.put_in().unwrap();
        assert_eq!(there(&s), [some("newer"), None, some("new")]);
        s.finish().unwrap();
        assert_eq!(there(&s), [some("newer"), None, None]);
        s.finish().unwrap();
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_program_that_does_not_start_is_not_kept() {
        let (folder, s) = place("bad");
        assert!(s.prepare(b"not a program").is_err());
        assert_eq!(there(&s), [some("old"), None, None]);
        fs::remove_dir_all(folder).unwrap();
    }

    /// The new file is gone (a scanner took it): the old program stays, and nobody waits.
    #[test]
    fn a_missing_new_program_changes_nothing() {
        let (folder, s) = place("gone");
        let start = Instant::now();
        assert!(s.put_in().is_err());
        assert!(start.elapsed() < Duration::from_secs(8));
        assert_eq!(there(&s)[0], some("old"));
        fs::remove_dir_all(folder).unwrap();
    }

    /// Another program holds the old or the new file for a moment, and lets nobody delete it.
    #[cfg(windows)]
    #[test]
    fn a_held_file_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let (folder, s) = place("held");
        s.write(b"new").unwrap();
        for file in [&s.program, &s.new] {
            let hold = fs::OpenOptions::new().read(true).share_mode(1).open(file).unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                drop(hold);
            });
        }
        let start = Instant::now();
        s.put_in().unwrap();
        assert!(start.elapsed() >= Duration::from_millis(300));
        assert_eq!(there(&s), [some("new"), None, some("old")]);
        fs::remove_dir_all(folder).unwrap();
    }
}
