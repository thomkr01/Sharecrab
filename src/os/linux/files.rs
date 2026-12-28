//! What Sharecrab needs of files beyond the standard library.

use crate::os::Kept;
use super::words::BIN;
use std::ffi::CString;
use std::fs::{File, FileTimes, Metadata, OpenOptions};
use std::io;
use std::os::unix::{ffi::{OsStrExt, OsStringExt}, fs::{DirBuilderExt, MetadataExt}};
use std::path::{Path, PathBuf};

/// Where Sharecrab keeps its own files.
pub fn own_folder() -> Option<PathBuf> {
    sharecrab_linux::folders::list().ok().map(|f| f.data)
}

/// Upload keys, the history and the text of pictures lie in these: other people on this computer stay out.
/// (Windows keeps them out by itself.)
pub fn keep_private() {
    [own_folder(), local_folder()].into_iter().flatten().for_each(|folder| only_mine(&folder));
}

fn only_mine(folder: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder);
    let _ = std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700));
}

/// The folder for documents. It has another name where the desktop speaks another language.
pub fn documents(_home: Option<&Path>) -> Option<PathBuf> {
    sharecrab_linux::folders::list().ok().map(|f| f.documents)
}

/// ShareX's names for the folders of Windows mean nothing here.
pub fn named_folder(_: &str) -> Option<PathBuf> {
    None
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

/// Whether it's a link that the system closes to everybody. Here there are none.
pub fn closed_link(_path: &Path) -> bool {
    false
}

/// A folder that the desktop names in a variable. One that is empty, or without its start, counts as not set.
pub fn set_folder(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|folder| folder.is_absolute())
}

#[test]
fn a_folder_that_is_named_empty_is_not_set() {
    let set = |value: &str| set_folder(Some(value.into()));
    assert_eq!((set(""), set("share"), set("/run/user/1")), (None, None, Some("/run/user/1".into())));
}

/// The drive of this path is there. (One that isn't has no root that is missing here, as a letter is on
/// Windows: at most its empty folder is left.)
pub fn drive_there(path: &Path) -> bool {
    let column = |file: &str, n: usize| -> Vec<PathBuf> {
        let lines = std::fs::read(file).unwrap_or_default();
        lines.split(|b| *b == b'\n').filter(|l| !l.starts_with(b"#")).filter_map(|l| l.split(|b| b" \t".contains(b)).filter(|w| !w.is_empty()).nth(n).map(plain)).collect()
    };
    let drives = Drives {
        top: "/".into(),
        user: std::env::var_os("USER").unwrap_or_default(),
        runtime: set_folder(std::env::var_os("XDG_RUNTIME_DIR")),
        mounted: column("/proc/self/mountinfo", 4),
        listed: column("/etc/fstab", 1),
    };
    path.has_root() && drives.there(path)
}

/// A path as the system's lists of drives write it, with `\040` for a space.
fn plain(word: &[u8]) -> PathBuf {
    let mut out = Vec::new();
    let mut rest = word;
    while let Some((first, more)) = rest.split_first() {
        let code = more.get(..3).filter(|_| *first == b'\\').and_then(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 8).ok());
        out.push(code.unwrap_or(*first));
        rest = if code.is_some() { &more[3..] } else { more };
    }
    std::ffi::OsString::from_vec(out).into()
}

/// Where the drives of this computer are.
struct Drives {
    /// `/`, or a test's own folder.
    top: PathBuf,
    user: std::ffi::OsString,
    runtime: Option<PathBuf>,
    mounted: Vec<PathBuf>,
    /// Those that have a fixed place.
    listed: Vec<PathBuf>,
}

impl Drives {
    fn there(&self, path: &Path) -> bool {
        let Some((path, end)) = as_far(path) else { return false };
        // A drive at this place, or at one inside it, holds the path.
        let holds = |place: &Path| self.mounted.iter().any(|m| m.starts_with(place) && end.starts_with(m));
        if self.listed.iter().any(|l| l.parent().is_some() && path.starts_with(l) && !holds(l)) {
            return false;
        }
        // How many folders of the path are there below this place.
        let below = |place: &Path| path.starts_with(place).then(|| end.strip_prefix(place).map_or(0, |d| d.components().count()));
        // Folders of the network: each is there while it is connected.
        if let Some(n) = self.runtime.as_ref().and_then(|r| below(&r.join("gvfs"))) {
            return n > 0;
        }
        let own = |place: &Path| self.mounted.iter().any(|m| m != place && m.starts_with(place) && end.starts_with(m));
        // (Nothing else lies there: it is kept in memory.)
        let run = self.top.join("run/media");
        if below(&run).is_some() {
            return own(&run);
        }
        // Else it can also be an ordinary folder of the system's own drive: that has something in it.
        let filled = || !end.is_dir() || std::fs::read_dir(&end).is_ok_and(|mut d| d.next().is_some());
        let media = self.top.join("media");
        if let Some(n) = below(&media) {
            // (Some systems have a folder for each person there, and the drives in it.)
            let first = if !self.user.is_empty() && path.starts_with(media.join(&self.user)) { 2 } else { 1 };
            return own(&media) || n >= first && filled();
        }
        let mnt = self.top.join("mnt");
        below(&mnt).is_none_or(|n| holds(&mnt) || n > 0 && filled())
    }
}

/// The path with its links followed, also one to a place that isn't there, and how far it is there.
fn as_far(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut path = path.to_path_buf();
    // (Links can go round in a circle.)
    for _ in 0..40 {
        let end = path.ancestors().find(|p| p.symlink_metadata().is_ok())?;
        let rest = path.strip_prefix(end).ok()?;
        if let Ok(real) = end.canonicalize() {
            return Some((real.join(rest), real));
        }
        path = end.parent()?.join(end.read_link().ok()?).join(rest);
    }
    None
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

/// It takes the place of a file that's there.
pub fn put_over(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::rename(from, to)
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

/// When it was changed, in `PER_SECOND` steps since 1601, which is how the record of a move has it.
pub fn changed(m: &Metadata) -> u64 {
    // (From 1601 to 1970. The steps fit in 64 bits until the year 2185.)
    ((i128::from(m.mtime()) + 11_644_473_600) * i128::from(PER_SECOND) + i128::from(m.mtime_nsec())).max(0) as u64
}

/// The drives keep a file's times to the nanosecond.
pub const PER_SECOND: u64 = 1_000_000_000;

/// These times with the one a file was made at: it can't be set here.
pub fn with_made(times: FileTimes, _: &Metadata) -> FileTimes {
    times
}

/// Whether the drive of this folder takes a file name this long. (An encrypted home folder can take
/// 143 bytes, others take 255. Some made by a program say nothing, or 0.)
pub fn takes_name(folder: &Path, name: &std::ffi::OsStr) -> bool {
    name.len() <= drive(folder).map(|drive| drive.f_namemax as usize).filter(|most| *most > 0).unwrap_or(255)
}

/// The bytes free on the drive of this folder.
pub fn room(folder: &Path) -> Option<u64> {
    drive(folder).map(|drive| drive.f_bavail as u64 * drive.f_frsize as u64)
}

fn drive(folder: &Path) -> Option<libc::statvfs> {
    let folder = name(folder).ok()?;
    let mut drive: libc::statvfs = unsafe { std::mem::zeroed() };
    told(unsafe { libc::statvfs(folder.as_ptr(), &mut drive) }).ok()?;
    Some(drive)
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

/// One text for each file. (Two ways to write a path are two files here, small and capital letters too.)
pub fn one_name(file: &Path) -> String {
    file.to_string_lossy().into_owned()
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
        one_name(file).hash(&mut h);
        // (A few files for all names, as they stay in the folder.)
        let lock = || {
            let folder = set_folder(std::env::var_os("XDG_RUNTIME_DIR")).unwrap_or_else(working_folder);
            let lock = OpenOptions::new().create(true).truncate(false).write(true).open(folder.join(format!("sharecrab-placing-{}.lock", h.finish() % 16)))?;
            lock.lock()?;
            io::Result::Ok(lock)
        };
        Placing { _until_dropped: lock().ok() }
    }
}

/// Into the bin. Where there is none, the person is asked before they're deleted for good, once for all of them.
/// Which files are gone is seen after it.
pub fn recycle(paths: &[&Path], _owner: isize) -> Result<(), Kept> {
    let (mut left, mut why) = (Vec::new(), String::new());
    for path in paths {
        if let Err(e) = sharecrab_linux::trash::put(path) {
            super::log(&format!("A file didn't go to {BIN}: {e:#}"));
            left.push(*path);
            why = format!("{e:#}");
        }
    }
    let name = match left.as_slice() {
        [] => return Ok(()),
        [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        all => format!("{} files", all.len()),
    };
    let it = if left.len() == 1 { "it" } else { "them" };
    let sure = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Delete for good?")
        .set_description(format!("{name} can't go to {BIN}. Delete {it} for good?"))
        .set_buttons(rfd::MessageButtons::YesNo)
        .show();
    // (A desktop without a program for questions: nobody saw it.)
    if sure == rfd::MessageDialogResult::Cancel {
        return Err(Kept { says: format!("{name} can't go to {BIN}, and this desktop couldn't ask whether to delete {it} for good."), why });
    }
    if sure == rfd::MessageDialogResult::Yes { delete_all(&left) } else { Ok(()) }
}

/// For good. One that can't go doesn't stop the others.
fn delete_all(paths: &[&Path]) -> Result<(), Kept> {
    let failed = |path: &&Path| std::fs::remove_file(path).err().filter(|e| e.kind() != io::ErrorKind::NotFound);
    let stay: Vec<_> = paths.iter().filter_map(|path| Some((*path, failed(path)?))).collect();
    Kept::those(&stay)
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

/// Waits until all of a file is on its drive.
pub fn on_drive(file: &Path) -> std::io::Result<()> {
    std::fs::File::open(file)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new folder and one from before.
    #[test]
    fn other_people_stay_out() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("sharecrab-private-{:x}", crate::naming::random_u64()));
        for _ in 0..2 {
            only_mine(&dir);
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }

    /// (A folder can't be deleted as a file.)
    #[test]
    fn files_that_stay_are_named_or_counted() {
        let dir = std::env::temp_dir().join(format!("sharecrab-stays-{:x}", crate::naming::random_u64()));
        let [a, b, c] = ["a", "b", "c"].map(|n| dir.join(n));
        [&a, &b].iter().for_each(|folder| std::fs::create_dir_all(folder).unwrap());
        std::fs::write(&c, "c").unwrap();
        let says = |paths: &[&Path]| delete_all(paths).err().map(|kept| kept.says).unwrap_or_default();
        assert!(says(&[&a, &c]).starts_with("Couldn't delete a: ") && !c.exists());
        assert!(says(&[&a, &b, &c]).starts_with("Couldn't delete 2 files: "));
        assert_eq!(says(&[&c]), "");
        std::fs::remove_dir_all(&dir).unwrap();
    }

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
    fn a_drive_that_is_gone() {
        assert!(!drive_there(Path::new("/media/nobody/USB/shots")) && !drive_there(Path::new("/run/media/nobody/USB")));
        assert!(drive_there(Path::new("/home/nobody/Pictures/a.png")) && drive_there(&std::env::temp_dir()));
        assert_eq!(plain(br"/mnt/My\040drive\"), Path::new(r"/mnt/My drive\"));
        let top = std::env::temp_dir().join(format!("sharecrab-drives-{}", std::process::id()));
        for folder in ["media/me/USB/shots", "media/me/empty", "media/own/shots", "media/old", "mnt/disk", "mnt/own/shots", "mnt/nas/left", "run/media/me/USB/left", "run/user/gvfs/share", "home"] {
            std::fs::create_dir_all(top.join(folder)).unwrap();
        }
        let top = top.canonicalize().unwrap();
        // (One that goes round, and those to a drive.)
        for (link, to) in [("home/round", "round"), ("home/usb", "../media/me/USB/shots"), ("home/gone", "../media/me/GONE/shots")] {
            std::os::unix::fs::symlink(to, top.join(link)).unwrap();
        }
        let with = |mounted: &[&str], path: &str| {
            let all = |of: &[&str]| of.iter().map(|m| top.join(m)).collect();
            Drives { top: top.clone(), user: "me".into(), runtime: Some(top.join("run/user")), mounted: all(mounted), listed: [all(&["mnt/nas"]), vec!["none".into(), "/".into()]].concat() }.there(&top.join(path))
        };
        let on = ["media/me/USB", "mnt/disk", "mnt/nas", "run/media/me/USB", "run/user/gvfs"];
        for path in ["media/me/USB/shots/a.png", "media/me/USB/no/a.png", "mnt/disk/a.png", "mnt/nas/a.png", "run/media/me/USB/a.png", "home/usb/a.png"] {
            assert!(with(&on, path), "{path}");
        }
        for path in ["media/me/GONE/a.png", "media/me/empty/a.png", "media/you/USB/a.png", "media/old/a.png", "mnt/a.png", "mnt/gone/a.png", "run/media/me/a.png", "run/user/gvfs/gone/a.png", "home/gone/a.png", "home/round/a.png"] {
            assert!(!with(&on, path), "{path}");
        }
        for path in ["mnt/disk/a.png", "mnt/nas/left/a.png", "run/media/me/USB/left/a.png"] {
            assert!(!with(&[], path), "{path}");
        }
        // Ordinary folders, and a drive that has the whole folder.
        for path in ["media/own/gone.png", "mnt/own/a.png", "run/user/gvfs/share/a.png", "home/no/a.png"] {
            assert!(with(&[], path), "{path}");
        }
        assert!(with(&["mnt"], "mnt/a.png"));
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn numbers_in_names_are_sorted_by_size() {
        let mut names = ["b.png", "a10.png", "A2.png", "a2b.png", "a1.png"];
        names.sort_by_cached_key(|n| by_name(Path::new(n)));
        assert_eq!(names, ["a1.png", "A2.png", "a2b.png", "a10.png", "b.png"]);
    }
}
