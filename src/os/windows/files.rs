//! What Sharecrab needs of files beyond the standard library.

use crate::os::Kept;
use std::fs::{File, FileTimes, Metadata, OpenOptions};
use std::io;
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_LOCK_VIOLATION, ERROR_NOT_SAME_DEVICE, ERROR_SHARING_VIOLATION};

/// One of Windows' own programs, by its full path: a program of the same name in another folder isn't started for it.
pub fn system_program(name: &str) -> std::path::PathBuf {
    let mut dir = [0u16; 260];
    let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(dir.as_mut_ptr(), 260) } as usize;
    Path::new(&String::from_utf16_lossy(&dir[..n.min(260)])).join(name)
}

/// The drive a file is on, or will be.
fn drive(f: &Path) -> Option<[u16; 1024]> {
    let f = f.ancestors().find(|f| f.is_dir())?;
    let mut out = [0u16; 1024];
    let told = unsafe { windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW(long(f).ok()?.as_ptr(), out.as_mut_ptr(), out.len() as u32) } != 0;
    told.then_some(out)
}

/// Both lie on one drive.
pub fn one_drive(a: &Path, b: &Path) -> bool {
    drive(a).is_some_and(|d| drive(b) == Some(d))
}

/// Whether it's one of the hidden links under old names that Windows keeps, such as "My Music" in Documents. Nobody may
/// list them, and what they lead to is no part of the folder.
pub fn closed_link(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM};
    const OLD_NAME: u32 = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_REPARSE_POINT;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & OLD_NAME == OLD_NAME)
}

/// The drive of this path is there, or the shared folder.
pub fn drive_there(path: &Path) -> bool {
    path.ancestors().last().is_some_and(Path::exists)
}

/// How large a file on the drive of this folder can be, where that is less than a long video needs.
pub fn largest(folder: &Path) -> Option<u64> {
    use std::ptr::null_mut;
    let (drive, mut kind) = (drive(folder)?, [0u16; 32]);
    let told = unsafe { windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW(drive.as_ptr(), null_mut(), 0, null_mut(), null_mut(), null_mut(), kind.as_mut_ptr(), kind.len() as u32) } != 0;
    // (Its older kinds take less, but aren't used on drives that hold a long video.)
    (told && String::from_utf16_lossy(&kind).starts_with("FAT")).then_some(u32::MAX.into())
}

/// A path as Windows takes it at any length.
fn long(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let path = std::path::absolute(path)?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    let text = |s: &str| s.encode_utf16().collect::<Vec<_>>();
    let start = if wide.starts_with(&text(r"\\?\")) || wide.starts_with(&text(r"\\.\")) {
        Vec::new()
    } else if wide.starts_with(&text(r"\\")) {
        text(r"\\?\UNC")
    } else {
        text(r"\\?\")
    };
    let rest = if start.len() > 4 { &wide[1..] } else { &wide[..] };
    Ok(start.iter().chain(rest).copied().chain(Some(0)).collect())
}

/// On the disk before this returns. It never replaces a file and never copies one to another drive.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    rename_with(from, to, 0)
}

/// The same, but it takes the place of a file that's there.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    rename_with(from, to, windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING)
}

/// It takes the place of a file that's there. Windows refuses alike when a program has that one open and when it can't
/// be replaced at all: asking for the right to delete it tells them apart, so that the caller can wait.
pub fn put_over(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::rename(from, to).or_else(|e| {
        if used(&e) || !to.is_file() {
            return Err(e);
        }
        let asked = OpenOptions::new().access_mode(windows_sys::Win32::Storage::FileSystem::DELETE).open(to);
        asked.map(drop).and_then(|()| std::fs::rename(from, to))
    })
}

fn rename_with(from: &Path, to: &Path, more: u32) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
    let (from, to) = (long(from)?, long(to)?);
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH | more) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn is(e: &io::Error, codes: &[u32]) -> bool {
    e.raw_os_error().is_some_and(|c| codes.contains(&(c as u32)))
}

/// The name is taken.
pub fn taken(e: &io::Error) -> bool {
    is(e, &[ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS])
}

/// A program has the file open.
pub fn used(e: &io::Error) -> bool {
    is(e, &[ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION])
}

/// A program has the file open, or it can't be opened at all.
pub fn used_or_refused(e: &io::Error) -> bool {
    used(e) || is(e, &[ERROR_ACCESS_DENIED])
}

/// The new place is on another drive.
pub fn on_other_drive(e: &io::Error) -> bool {
    is(e, &[ERROR_NOT_SAME_DEVICE])
}

/// The error of a file that a program has open.
pub fn in_use() -> io::Error {
    io::Error::from_raw_os_error(ERROR_SHARING_VIOLATION as i32)
}

/// A new file that nobody else opens while it's written.
pub fn create_alone(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).share_mode(0).open(path)
}

/// The endings of the files that a question offers, as Windows wants them.
pub fn kinds(endings: &[&'static str]) -> Vec<&'static str> {
    endings.to_vec()
}

/// A question for a file that offers only programs.
pub fn programs(question: rfd::FileDialog) -> rfd::FileDialog {
    question.add_filter("Programs", &["exe", "bat", "cmd"])
}

/// When it was changed, in `PER_SECOND` steps since 1601.
pub fn changed(m: &Metadata) -> u64 {
    m.last_write_time()
}

/// Windows keeps a file's times in steps of 100 ns.
pub const PER_SECOND: u64 = 10_000_000;

/// These times with the one a file was made at.
pub fn with_made(times: FileTimes, m: &Metadata) -> FileTimes {
    m.created().map_or(times, |made| times.set_created(made))
}

/// Whether the drive of this folder takes a file name this long. (They all take 255 UTF-16 units.)
pub fn takes_name(_folder: &Path, name: &std::ffi::OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    name.encode_wide().count() <= 255
}

/// The bytes free on the drive of this folder.
pub fn room(folder: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let name: Vec<u16> = folder.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    let told = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(name.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0;
    told.then_some(free)
}

/// Sorts files as Explorer sorts their names.
#[derive(PartialEq, Eq)]
pub struct ByName(Vec<u16>);

pub fn by_name(path: &Path) -> ByName {
    ByName(path.file_name().unwrap_or_default().to_string_lossy().encode_utf16().chain([0]).collect())
}

impl Ord for ByName {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        unsafe { windows_sys::Win32::UI::Shell::StrCmpLogicalW(self.0.as_ptr(), other.0.as_ptr()) }.cmp(&0)
    }
}

impl PartialOrd for ByName {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// One text for each file: small and capital letters, and both slashes, are alike in a path.
pub fn one_name(file: &Path) -> String {
    file.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// As long as this is kept, nothing in this or another copy of Sharecrab puts a new file in the place
/// of this one.
pub struct Placing(windows_sys::Win32::Foundation::HANDLE);

impl Placing {
    pub fn start(file: &Path) -> Placing {
        use std::hash::{Hash, Hasher};
        use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject, INFINITE};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        one_name(file).hash(&mut h);
        let name: Vec<u16> = format!("Local\\SharecrabPlacing{:x}\0", h.finish()).encode_utf16().collect();
        unsafe {
            let m = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            WaitForSingleObject(m, INFINITE);
            Placing(m)
        }
    }
}

impl Drop for Placing {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Whether nothing keeps this file or folder from being deleted.
fn can_go(path: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
    OpenOptions::new().access_mode(DELETE).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path).map(drop)
}

/// Into the Recycle Bin. Where there is none, Windows asks before it deletes for good, once for all of them.
/// Which files are gone is seen after it.
pub fn recycle(paths: &[&Path], owner: isize) -> Result<(), Kept> {
    all_that_can(paths, |go| into_bin(go, owner))
}

/// Windows stops at the first one that can't go, says nothing, and leaves all that come after it. So `job` gets
/// only those that can, and again what is left when it stopped: without the one that it stops at twice.
fn all_that_can(paths: &[&Path], mut job: impl FnMut(&[&Path]) -> Result<(), i32>) -> Result<(), Kept> {
    let look = |failed: &[(&Path, io::Error)]| {
        let (mut go, mut stay) = (Vec::new(), Vec::new());
        for path in paths.iter().filter(|path| failed.iter().all(|(f, _)| f != *path)) {
            match can_go(path) {
                Ok(()) => go.push(*path),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => stay.push((*path, e)),
            }
        }
        (go, stay)
    };
    let (mut failed, mut before, mut stopped) = (Vec::new(), None, None);
    let mut stay = loop {
        let (go, stay) = look(&failed);
        let Some(&first) = go.first() else { break stay };
        if let Some(code) = stopped {
            if before == Some(first) {
                failed.push((first, no_bin(code)));
                continue;
            }
            before = Some(first);
        }
        match job(&go) {
            Ok(()) => break stay,
            Err(code) => stopped = Some(code),
        }
    };
    stay.append(&mut failed);
    Kept::those(&stay)
}

/// What a number of Windows' own delete says: it has some that mean something else everywhere else.
fn no_bin(code: i32) -> io::Error {
    match code {
        0x71..=0x88 | 0xB7 | 0x402 | 0x10000.. => io::Error::other(format!("Windows gives the number {code:#x}.")),
        _ => io::Error::from_raw_os_error(code),
    }
}

/// Fine also when the person said no.
fn into_bin(paths: &[&Path], owner: isize) -> Result<(), i32> {
    use windows_sys::Win32::Foundation::ERROR_CANCELLED;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW};
    let from: Vec<u16> = paths.iter().flat_map(|path| path.as_os_str().encode_wide().chain([0])).chain([0]).collect();
    unsafe {
        let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0;
        let mut job: SHFILEOPSTRUCTW = std::mem::zeroed();
        job.hwnd = owner as _;
        job.wFunc = FO_DELETE;
        job.pFrom = from.as_ptr();
        job.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_WANTNUKEWARNING) as u16;
        let code = SHFileOperationW(&mut job);
        if com {
            CoUninitialize();
        }
        if code == 0 || code == ERROR_CANCELLED as i32 || job.fAnyOperationsAborted != 0 { Ok(()) } else { Err(code) }
    }
}

/// This program, to start it again with other arguments.
pub fn own_program() -> std::io::Result<std::path::PathBuf> {
    std::env::current_exe()
}

/// The program that is in this one's place now. (The setup replaces it only when no copy runs.)
pub fn program_now() -> std::io::Result<std::path::PathBuf> {
    std::env::current_exe()
}

/// What the program keeps beside its settings: %LOCALAPPDATA%\Sharecrab.
pub fn program_folder() -> std::path::PathBuf {
    std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join(crate::APP_NAME)
}

pub enum KnownFolder {
    Profile,
    Documents,
    LocalAppData,
    Programs,
    Desktop,
    Pictures,
    Videos,
    Music,
    RoamingAppData,
    ProgramFiles,
    ProgramFilesX86,
}

/// A folder by the name that ShareX writes for it, as in `%MyPictures%\Shots`. (They are those of .NET, and no
/// variables of the environment.)
pub fn named_folder(name: &str) -> Option<std::path::PathBuf> {
    known_folder(match name.to_ascii_lowercase().as_str() {
        "mypictures" => KnownFolder::Pictures,
        "mydocuments" | "personal" => KnownFolder::Documents,
        "desktop" | "desktopdirectory" => KnownFolder::Desktop,
        "myvideos" => KnownFolder::Videos,
        "mymusic" => KnownFolder::Music,
        "userprofile" => KnownFolder::Profile,
        "applicationdata" => KnownFolder::RoamingAppData,
        "localapplicationdata" => KnownFolder::LocalAppData,
        "programfiles" => KnownFolder::ProgramFiles,
        "programfilesx86" => KnownFolder::ProgramFilesX86,
        _ => return None,
    })
}

pub fn known_folder(which: KnownFolder) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_LocalAppData, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Programs, FOLDERID_RoamingAppData, FOLDERID_Videos};
    let id = match which {
        KnownFolder::Profile => &FOLDERID_Profile,
        KnownFolder::Documents => &FOLDERID_Documents,
        KnownFolder::LocalAppData => &FOLDERID_LocalAppData,
        KnownFolder::Programs => &FOLDERID_Programs,
        KnownFolder::Desktop => &FOLDERID_Desktop,
        KnownFolder::Pictures => &FOLDERID_Pictures,
        KnownFolder::Videos => &FOLDERID_Videos,
        KnownFolder::Music => &FOLDERID_Music,
        KnownFolder::RoamingAppData => &FOLDERID_RoamingAppData,
        KnownFolder::ProgramFiles => &FOLDERID_ProgramFiles,
        KnownFolder::ProgramFilesX86 => &FOLDERID_ProgramFilesX86,
    };
    unsafe {
        let mut p: windows_sys::core::PWSTR = std::ptr::null_mut();
        // (Where it is said to be, also when that drive isn't there: a first look would give none.)
        if SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, std::ptr::null_mut(), &mut p) != 0 || p.is_null() {
            return None;
        }
        let n = (0..).take_while(|i| *p.add(*i) != 0).count();
        let s = std::ffi::OsString::from_wide(std::slice::from_raw_parts(p, n));
        windows_sys::Win32::System::Com::CoTaskMemFree(p as _);
        Some(std::path::PathBuf::from(s))
    }
}

/// The folder for documents, which can have been moved. Another `home` than Windows' own was set
/// to keep a run apart: it stays in there.
pub fn documents(home: Option<&Path>) -> Option<std::path::PathBuf> {
    (home == known_folder(KnownFolder::Profile).as_deref()).then(|| known_folder(KnownFolder::Documents)).flatten()
}

/// What belongs to this computer only and can be made again.
pub fn local_folder() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("Sharecrab"))
}

/// For files that are needed for a while. (It's the person's own.)
pub fn working_folder() -> std::path::PathBuf {
    std::env::temp_dir()
}

/// Open for writing, while others can only read.
pub fn open_alone(p: &Path) -> std::io::Result<File> {
    let mut how = std::fs::OpenOptions::new();
    how.create(true).truncate(false).read(true).write(true);
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut how, windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ);
    how.open(p)
}

#[test]
fn files_that_are_open_stay_and_are_told_about() {
    let dir = std::env::temp_dir().join(format!("sharecrab-stays-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let files = ["a.txt", "b.txt"].map(|name| dir.join(name));
    let open = files.each_ref().map(|f| create_alone(f).unwrap());
    let says = |of: &[&Path]| recycle(of, 0).err().map(|kept| kept.says);
    assert_eq!(says(&[&files[0]]).as_deref(), Some("Another program uses a.txt."));
    assert_eq!(says(&[&files[0], &files[1]]).as_deref(), Some("Another program uses 2 files."));
    drop(open);
    assert!(files.iter().all(|f| can_go(f).is_ok()) && can_go(&dir).is_ok());
    // The first one is opened after it was looked at: the job stops there, and is done once more for the other.
    let (all, mut open, mut jobs) = (files.each_ref().map(|f| f.as_path()), None, Vec::new());
    let kept = all_that_can(&all, |go| {
        open.get_or_insert_with(|| open_alone(&files[0]).unwrap());
        jobs.push(go.len());
        go.iter().try_for_each(|f| std::fs::remove_file(f).map_err(|e| e.raw_os_error().unwrap()))
    });
    assert_eq!((kept.err().map(|kept| kept.says).as_deref(), jobs, files[1].exists()), (Some("Another program uses a.txt."), vec![2, 1], false));
    // One that never goes is told about, and tried twice.
    drop(open);
    let mut jobs = 0;
    let kept = all_that_can(&all, |_| { jobs += 1; Err(0x78) });
    assert_eq!((kept.err().map(|kept| kept.says).as_deref(), jobs), (Some("Couldn't delete a.txt: Windows gives the number 0x78."), 2));
    // It doesn't stop those after it.
    std::fs::write(&files[1], "").unwrap();
    let kept = all_that_can(&all, |go| go.iter().try_for_each(|f| if *f == files[0] { Err(0xB7) } else { std::fs::remove_file(f).map_err(|_| 1) }));
    assert_eq!((kept.err().map(|kept| kept.says).as_deref(), files[1].exists()), (Some("Couldn't delete a.txt: Windows gives the number 0xb7."), false));
    std::fs::remove_dir_all(&dir).unwrap();
}
/// Waits until all of a file is on its drive. Windows wants one for that that can be written, so a read-only one can be
/// for as long as that takes.
pub fn on_drive(file: &Path) -> std::io::Result<()> {
    let wait = || std::fs::OpenOptions::new().write(true).open(file)?.sync_all();
    let as_it_was = std::fs::metadata(file)?.permissions();
    if !as_it_was.readonly() {
        return wait();
    }
    let mut can = as_it_was.clone();
    // (Only on Unix would that let everybody write to it.)
    #[allow(clippy::permissions_set_readonly_false)]
    can.set_readonly(false);
    std::fs::set_permissions(file, can)?;
    let done = wait();
    std::fs::set_permissions(file, as_it_was).and(done)
}
