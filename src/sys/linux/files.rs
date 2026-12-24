//! What Sharecrab needs of files beyond the standard library.

use std::ffi::CString;
use std::fs::{File, FileTimes, Metadata, OpenOptions};
use std::io;
use std::os::unix::{ffi::OsStrExt, fs::{DirBuilderExt, MetadataExt}};
use std::path::{Path, PathBuf};

/// Where Sharecrab keeps its own files.
pub fn own_folder() -> Option<PathBuf> {
    sharecrab_linux::folders::list().ok().map(|f| f.data)
}

/// What belongs to this computer only and can be made again.
pub fn local_folder() -> Option<PathBuf> {
    sharecrab_linux::folders::list().ok().map(|f| f.state)
}

/// For files that are needed for a while. Others can read what is in the system's own folder for them,
/// and that is often kept in memory.
pub fn working_folder() -> PathBuf {
    let made = || -> std::io::Result<PathBuf> {
        let folder = sharecrab_linux::folders::list().map_err(std::io::Error::other)?.cache.join("working");
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder)?;
        Ok(folder)
    };
    made().unwrap_or_else(|_| std::env::temp_dir())
}

/// This program, to start it again with other arguments. After an update or an installation another one
/// is in its place, but the system still has this one until it ends.
pub fn own_program() -> io::Result<PathBuf> {
    let path = std::env::current_exe()?;
    Ok(if path.exists() { path } else { "/proc/self/exe".into() })
}

/// The program that is in this one's place now: after an update, the new one.
pub fn program_now() -> io::Result<PathBuf> {
    // (That is how the system names the file of a program that was replaced.)
    let path = std::env::current_exe()?;
    let now = path.as_os_str().as_bytes().strip_suffix(b" (deleted)").map(|p| PathBuf::from(std::ffi::OsStr::from_bytes(p)));
    now.filter(|p| p.exists()).map_or_else(own_program, Ok)
}

/// What the program keeps beside its settings.
pub fn program_folder() -> PathBuf {
    local_folder().unwrap_or_else(std::env::temp_dir)
}

/// Where captures go unless the person chooses another folder.
pub fn pictures_folder() -> Option<PathBuf> {
    sharecrab_linux::folders::list().ok().map(|f| f.pictures)
}

/// Both lie on one drive.
pub fn one_drive(a: &Path, b: &Path) -> bool {
    let drive = |f: &Path| f.ancestors().find(|f| f.is_dir())?.metadata().ok().map(|m| m.dev());
    drive(a).is_some_and(|d| drive(b) == Some(d))
}

fn name(path: &Path) -> io::Result<CString> {
    Ok(CString::new(path.as_os_str().as_bytes())?)
}

fn told(answer: i32) -> io::Result<()> {
    if answer == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// The names in the folders of these files are on the disk. (Not every drive can do that, and the files
/// have their new names already: it is no error.)
fn keep_names(files: [&Path; 2]) {
    for folder in files.iter().filter_map(|f| f.parent()) {
        let _ = File::open(if folder.as_os_str().is_empty() { Path::new(".") } else { folder }).and_then(|f| f.sync_all());
    }
}

/// On the disk before this returns. It never replaces a file and never copies one to another drive.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let (a, b) = (name(from)?, name(to)?);
    match told(unsafe { libc::renameat2(libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_NOREPLACE) }) {
        // (Some network drives can't do both at once.)
        Err(e) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS)) => {
            if to.symlink_metadata().is_ok() {
                return Err(io::Error::from_raw_os_error(libc::EEXIST));
            }
            std::fs::rename(from, to)?;
        }
        done => done?,
    }
    keep_names([from, to]);
    Ok(())
}

/// The same, but it takes the place of a file that's there.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::rename(from, to)?;
    keep_names([from, to]);
    Ok(())
}

/// The name is taken.
pub fn taken(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::AlreadyExists
}

/// A program has the file open. (Here a file can go to another folder meanwhile, so that's rare.)
pub fn used(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::ResourceBusy | io::ErrorKind::ExecutableFileBusy)
}

/// A program has the file open, or it can't be opened at all.
pub fn used_or_refused(e: &io::Error) -> bool {
    used(e) || e.kind() == io::ErrorKind::PermissionDenied
}

/// The new place is on another drive.
pub fn on_other_drive(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::CrossesDevices
}

/// The error of a file that a program has open.
pub fn in_use() -> io::Error {
    io::ErrorKind::ResourceBusy.into()
}

/// A new file that is written at once.
pub fn create_alone(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// The same for a file that nobody but this person can open.
pub fn create_private(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

/// The endings of the files that a question offers. The desktops tell capital letters apart, and cameras
/// write `.JPG`.
pub fn kinds(endings: &[&'static str]) -> Vec<String> {
    endings.iter().flat_map(|e| [e.to_string(), e.to_uppercase()]).collect()
}

/// A question for a program. (No name tells one from another file here.)
pub fn programs(question: rfd::FileDialog) -> rfd::FileDialog {
    question.set_directory("/usr/bin")
}

/// When it was changed: 100 ns since 1601, which is how the record of a move has it.
pub fn changed(m: &Metadata) -> u64 {
    (m.mtime() * 10_000_000 + m.mtime_nsec() / 100 + 116_444_736_000_000_000).max(0) as u64
}

/// These times with the one a file was made at: it can't be set here.
pub fn with_made(times: FileTimes, _: &Metadata) -> FileTimes {
    times
}

/// The bytes free on the drive of this folder.
pub fn room(folder: &Path) -> Option<u64> {
    let folder = name(folder).ok()?;
    let mut drive: libc::statvfs = unsafe { std::mem::zeroed() };
    told(unsafe { libc::statvfs(folder.as_ptr(), &mut drive) }).ok()?;
    Some(drive.f_bavail as u64 * drive.f_frsize as u64)
}

/// How large a file on the drive of this folder can be, where that is less than a long video needs.
pub fn largest(folder: &Path) -> Option<u64> {
    const FAT: u32 = 0x4d44;
    let folder = name(folder).ok()?;
    let mut drive: libc::statfs = unsafe { std::mem::zeroed() };
    told(unsafe { libc::statfs(folder.as_ptr(), &mut drive) }).ok()?;
    (drive.f_type as u32 == FAT).then_some(u32::MAX.into())
}

/// Sorts files as a file manager sorts their names: "2" comes before "10".
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub struct ByName(String, String);

pub fn by_name(path: &Path) -> ByName {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut key = String::new();
    let mut number = String::new();
    for c in name.to_lowercase().chars().chain(Some('\0')) {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        if !number.is_empty() {
            key += &format!("{:0>40}", number.trim_start_matches('0'));
            number.clear();
        }
        key.push(c);
    }
    ByName(key, name)
}

/// As long as this is kept, nothing in this or another copy of Sharecrab puts a new file in the place
/// of this one.
pub struct Placing {
    _until_dropped: Option<File>,
}

impl Placing {
    pub fn start(file: &Path) -> Placing {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        crate::tasks::one_name(file).hash(&mut h);
        // (A few files for all names, as they stay in the folder.)
        let lock = || {
            let folder = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, Into::into);
            let lock = OpenOptions::new().create(true).truncate(false).write(true).open(folder.join(format!("sharecrab-placing-{}.lock", h.finish() % 16)))?;
            lock.lock()?;
            io::Result::Ok(lock)
        };
        Placing { _until_dropped: lock().ok() }
    }
}

/// Into the bin. Where there is none, the person is asked before it's deleted for good. True: the
/// file is gone.
pub fn recycle(path: &Path, _owner: isize) -> bool {
    let Err(why) = sharecrab_linux::trash::put(path) else { return true };
    crate::applog::line(&format!("The bin didn't take a file: {why:#}"));
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let sure = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Delete for good?")
        .set_description(format!("{name} can't go to the bin. Delete it for good?"))
        .set_buttons(rfd::MessageButtons::YesNo)
        .show();
    if sure == rfd::MessageDialogResult::Yes {
        let _ = std::fs::remove_file(path);
    }
    path.symlink_metadata().is_err()
}

/// Open for writing, once no other that opens it so has it open. (Any program can write in it here:
/// Sharecrab's own wait for each other.)
pub fn open_alone(p: &Path) -> io::Result<File> {
    use std::os::unix::fs::MetadataExt;
    loop {
        let f = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(p)?;
        // (Not every drive in a network knows locks.)
        if f.lock().is_err() {
            return Ok(f);
        }
        // Meanwhile a new file can have taken its place.
        let (mine, there) = (f.metadata()?, std::fs::metadata(p));
        if there.is_ok_and(|t| (t.dev(), t.ino()) == (mine.dev(), mine.ino())) {
            return Ok(f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renamed_file_replaces_none() {
        let dir = std::env::temp_dir().join(format!("sharecrab-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let [a, b, c] = ["a", "b", "c"].map(|n| dir.join(n));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert!(taken(&rename(&a, &b).unwrap_err()));
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
        rename(&a, &c).unwrap();
        replace(&c, &b).unwrap();
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "a");
        assert!(room(&dir).unwrap() > 0 && one_drive(&a, &dir.join("not/there")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The folder can't be opened, so its names can't be written out: the file is renamed all the same.
    #[test]
    fn a_renamed_file_is_no_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("sharecrab-closed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), "a").unwrap();
        let open = |mode| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
        open(0o300);
        let done = [rename(&dir.join("a"), &dir.join("b")), replace(&dir.join("b"), &dir.join("c"))];
        open(0o700);
        assert!(done.iter().all(|d| d.is_ok()) && dir.join("c").exists(), "{done:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn numbers_in_names_are_sorted_by_size() {
        let mut names = ["b.png", "a10.png", "A2.png", "a2b.png", "a1.png"];
        names.sort_by_cached_key(|n| by_name(Path::new(n)));
        assert_eq!(names, ["a1.png", "A2.png", "a2b.png", "a10.png", "b.png"]);
    }
}
