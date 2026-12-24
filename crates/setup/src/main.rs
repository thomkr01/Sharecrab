#![windows_subsystem = "windows"]
//! Sharecrab-Setup.exe, the Windows download: Sharecrab, packed. It unpacks the program into the folder for
//! temporary files, checks it, and starts it there with its own name and its own arguments. That program does
//! all the rest: it installs, repairs and updates (src/sys/windows/install.rs).

mod packed;

use sha2::{Digest, Sha256};
use sharecrab_swap::{UNPACKED, clean_unpacked, insist};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Error, ErrorKind, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::Foundation::{ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL};
use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, MB_ICONERROR, MB_SETFOREGROUND, MessageBoxW};

static PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/program"));
/// The program's SHA-256.
static SUM: &[u8; 32] = include_bytes!(concat!(env!("OUT_DIR"), "/sum"));

/// Others may read and start the file, not change or delete it.
const READ_ONLY: u32 = 1;

fn main() {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    std::process::exit(run(&arguments).unwrap_or_else(|error| {
        let text = words(&error);
        eprintln!("{text}");
        // (Nobody watches these. `--tray`: an update that Sharecrab does by itself.)
        if !["--quiet", "--prepare", "--tray", "--version", "--release-check"].iter().any(|unseen| arguments.iter().any(|a| a == unseen)) {
            say(&text);
        }
        1
    }));
}

fn run(arguments: &[OsString]) -> io::Result<i32> {
    let temporary = std::env::temp_dir();
    let own: String = SUM[..8].iter().map(|byte| format!("{byte:02x}")).collect();
    let folder = temporary.join(format!("{UNPACKED}{own}"));
    // (What other versions left.)
    clean_unpacked(&temporary, Some(&folder));
    let program = folder.join(name(&std::env::current_exe()?));
    no_link(&folder)?;
    // Held until the program has ended: what was checked is what runs.
    let held = place(&program, SUM, || packed::unpack(PROGRAM)).inspect_err(|_| _ = fs::remove_dir(&folder))?;
    alone(&folder, &program);
    let ended = insist(|| Command::new(&program).args(arguments).spawn()).and_then(|mut child| {
        // The person started this one: the program's window may come to the front in its place.
        unsafe { AllowSetForegroundWindow(child.id()) };
        child.wait()
    });
    drop(held);
    // (`--prepare` comes before `--update`, which starts at once when the program is there already.)
    let kept = ended.as_ref().is_ok_and(|status| status.success()) && arguments.iter().any(|a| a == "--prepare");
    if !kept {
        // (Windows can hold a program for a moment after it ended. A second setup that still uses it deletes it.)
        for _ in 0..50 {
            if fs::remove_file(&program).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = fs::remove_dir(&folder);
    }
    Ok(ended?.code().unwrap_or(1))
}

/// The folder must be a real one: a link would lead the setup into a folder of someone else's.
fn no_link(folder: &Path) -> io::Result<()> {
    // (Only the link goes, not what it leads to.)
    if fs::symlink_metadata(folder).is_ok_and(|there| there.is_symlink()) { fs::remove_dir(folder) } else { Ok(()) }
}

/// Windows looks for libraries beside a program first: nothing else may be there. (A program of a second
/// setup that runs can't be deleted.)
fn alone(folder: &Path, program: &Path) {
    for other in fs::read_dir(folder).into_iter().flatten().flatten().map(|other| other.path()).filter(|other| other != program) {
        let _ = fs::remove_file(&other).or_else(|_| fs::remove_dir_all(&other));
    }
}

/// The program knows by this name that it installs, and which version it is.
fn name(setup: &Path) -> OsString {
    let name = setup.file_name().unwrap_or_default();
    if name.to_string_lossy().to_ascii_lowercase().contains("setup") { name.into() } else { "Sharecrab-Setup.exe".into() }
}

/// Puts the program there, unless it's there already, and checks it. While the file is held, it stays as it is.
fn place(program: &Path, sum: &[u8; 32], unpack: impl Fn() -> io::Result<Vec<u8>>) -> io::Result<File> {
    let mut last = Error::from(ErrorKind::InvalidData);
    // (Another setup can come or go in the same moment.)
    for _ in 0..5 {
        match checked(program, sum) {
            Ok(file) => return Ok(file),
            Err(error) => last = error,
        }
        let bytes = unpack().ok().filter(|bytes| Sha256::digest(bytes)[..] == sum[..]).ok_or(ErrorKind::InvalidData)?;
        if let Err(error) = write(program, &bytes) {
            if full(&error) {
                return Err(error);
            }
            last = error;
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    Err(last)
}

fn checked(program: &Path, sum: &[u8; 32]) -> io::Result<File> {
    let mut file = OpenOptions::new().read(true).share_mode(READ_ONLY).open(program)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if Sha256::digest(&bytes)[..] == sum[..] { Ok(file) } else { Err(ErrorKind::InvalidData.into()) }
}

/// Under another name first: a program with the right name is a whole one.
fn write(program: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = program.parent() {
        fs::create_dir_all(folder)?;
    }
    let part = PathBuf::from(format!("{}.{}", program.display(), std::process::id()));
    let done = OpenOptions::new().write(true).create(true).truncate(true).share_mode(0).open(&part).and_then(|mut file| file.write_all(bytes)).and_then(|()| fs::rename(&part, program));
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    done
}

fn full(error: &Error) -> bool {
    error.raw_os_error().is_some_and(|code| [ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL].contains(&(code as u32)))
}

fn words(error: &Error) -> String {
    if full(error) {
        "There isn't enough free space on this drive to unpack Sharecrab. Free some space, then try again.".into()
    } else if error.kind() == ErrorKind::InvalidData {
        "This download is damaged. Download Sharecrab again.".into()
    } else {
        format!("Sharecrab Setup couldn't start. {error}")
    }
}

fn say(text: &str) {
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("Sharecrab Setup").as_ptr(), MB_ICONERROR | MB_SETFOREGROUND) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test's own, gone after it.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let folder = std::env::temp_dir().join(format!("sharecrab-packed-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Folder(folder)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sum(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes).into()
    }

    #[test]
    fn the_packed_program_is_the_one_of_the_sum() {
        assert_eq!(sum(&packed::unpack(PROGRAM).unwrap()), *SUM);
    }

    /// Whatever is wrong with the packed program, nothing that differs from the right one is started.
    #[test]
    fn a_damaged_program_is_not_placed() {
        let folder = Folder::new("damaged");
        let program = folder.0.join("a/Setup.exe");
        for at in [2, 3, 20, 40, PROGRAM.len() / 2, PROGRAM.len() - 40] {
            let mut damaged = PROGRAM.to_vec();
            damaged[at] ^= 1;
            let error = place(&program, SUM, || packed::unpack(&damaged)).unwrap_err();
            assert!(!program.exists() && words(&error).contains("damaged"), "{at}: {error}");
        }
        assert!(packed::unpack(&PROGRAM[..PROGRAM.len() / 2]).is_err() && packed::unpack(&[]).is_err());
    }

    #[test]
    fn what_was_checked_stays() {
        let folder = Folder::new("stays");
        let program = folder.0.join("Setup.exe");
        fs::write(&program, "something else").unwrap();
        let held = place(&program, &sum(b"right"), || Ok(b"right".to_vec())).unwrap();
        assert_eq!(fs::read(&program).unwrap(), b"right");
        assert!(fs::write(&program, "wrong").is_err() && fs::remove_file(&program).is_err() && fs::rename(&program, folder.0.join("b")).is_err());
        // A second setup uses the same one, without unpacking it.
        drop(place(&program, &sum(b"right"), || unreachable!()).unwrap());
        drop(held);
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1);
        fs::remove_file(&program).unwrap();
    }

    #[test]
    fn nothing_lies_beside_the_program() {
        let folder = Folder::new("alone");
        let [program, library] = ["Setup.exe", "version.dll"].map(|name| folder.0.join(name));
        fs::write(&library, "x").unwrap();
        fs::create_dir(folder.0.join("Setup.exe.local")).unwrap();
        let held = place(&program, &sum(b"right"), || Ok(b"right".to_vec())).unwrap();
        alone(&folder.0, &program);
        drop(held);
        assert_eq!(fs::read_dir(&folder.0).unwrap().map(|one| one.unwrap().path()).collect::<Vec<_>>(), [program]);
    }

    #[test]
    fn a_link_is_not_followed() {
        let folder = Folder::new("link");
        let [link, documents] = ["link", "documents"].map(|name| folder.0.join(name));
        fs::create_dir(&documents).unwrap();
        fs::write(documents.join("letter.txt"), "x").unwrap();
        assert!(Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).args([&link, &documents]).output().unwrap().status.success());
        assert!(link.join("letter.txt").exists());
        no_link(&link).unwrap();
        assert!(!link.exists() && documents.join("letter.txt").exists());
        no_link(&documents).unwrap();
        assert!(documents.join("letter.txt").exists());
    }

    #[test]
    fn it_keeps_its_name() {
        assert_eq!(name(Path::new(r"C:\a\Sharecrab-Setup-0.5.0.exe")), "Sharecrab-Setup-0.5.0.exe");
        // (Under any other name, the program would open instead of installing.)
        assert_eq!(name(Path::new(r"C:\setup\Sharecrab.exe")), "Sharecrab-Setup.exe");
    }

    #[test]
    fn a_full_drive_is_said() {
        assert!(words(&Error::from_raw_os_error(ERROR_DISK_FULL as i32)).contains("free space"));
    }
}
