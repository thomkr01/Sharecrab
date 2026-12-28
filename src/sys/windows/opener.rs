//! Opening folders, files and links with Windows' default programs, and making sure they're seen:
//! a program that's already running (a file manager, a browser) often isn't allowed to come to
//! the front by itself, so its window stayed hidden behind Sharecrab's.

use crate::faults::{report, Code};
use crate::locks::Mutex;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED, HWND, LPARAM};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// Where each folder was opened: the file manager's window and its title then. While that window
/// still has that title it still shows that folder, so a click only brings it back; after going
/// anywhere else in it the title is another, and the folder is opened again.
static OPENED: LazyLock<Mutex<HashMap<PathBuf, Place>>> = LazyLock::new(Default::default);

enum Place {
    /// Being opened since; more clicks meanwhile do nothing.
    Opening(Instant),
    Shown(isize, String),
}

#[derive(Debug, PartialEq)]
enum Next {
    Open,
    Wait,
    BringBack(isize),
}

/// What a click on a folder should do. `title`: that window's title now, if it's still there.
fn next(p: Option<&Place>, title: impl Fn(isize) -> Option<String>) -> Next {
    match p {
        Some(Place::Opening(at)) if at.elapsed() < Duration::from_secs(5) => Next::Wait,
        Some(Place::Shown(w, then)) if title(*w).is_some_and(|now| now == *then) => Next::BringBack(*w),
        _ => Next::Open,
    }
}

/// Open anything the way a double-click would. A folder that's still shown where it was opened
/// before is brought to the front instead of being opened once more.
pub fn open(target: &OsStr) {
    let path = PathBuf::from(target);
    if !path.is_dir() {
        return start(target, None);
    }
    let what = {
        let Ok(mut o) = OPENED.lock() else { return start(target, None) };
        let n = next(o.get(&path), |w| unsafe { title_of(w as HWND) });
        if n == Next::Open {
            o.insert(path.clone(), Place::Opening(Instant::now()));
        }
        n
    };
    match what {
        Next::Wait => {}
        Next::BringBack(w) => unsafe {
            // Never over a fullscreen game.
            if crate::gamecap::fullscreen_foreground().is_none() {
                raise(w as HWND);
            }
        },
        Next::Open => start(target, Some(path)),
    }
}

/// `folder`: remember where it's shown.
fn start(target: &OsStr, remember: Option<PathBuf>) {
    let target = target.to_os_string();
    let ours = unsafe { let_others_come_forward() };
    std::thread::spawn(move || unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let folder = Path::new(&target).is_dir();
        let before = remember.as_ref().map(|path| shows(path)).unwrap_or_default();
        // Whatever is set up for folders can't be started: Windows' own.
        let ok = execute(&target, None) || folder && execute(OsStr::new("explorer.exe"), Some(&target));
        CoUninitialize();
        if !ok {
            crate::tasks::not_opened(&target);
        }
        if ours {
            come_forward(kind(&target), folder.then(|| PathBuf::from(&target)), &before);
        }
        if let Some(path) = remember {
            let shown = shown_in(&path, &before);
            if let Ok(mut o) = OPENED.lock() {
                match shown {
                    Some((w, title)) => o.insert(path, Place::Shown(w, title)),
                    None => o.remove(&path),
                };
            }
        }
    });
}

/// The file manager's windows whose title names this folder, with their titles.
unsafe fn shows(path: &Path) -> Vec<(isize, String)> {
    let (Some(exe), Some(name)) = (program("Folder"), path.file_name()) else { return Vec::new() };
    let all = windows_of(&exe, Some(&name.to_string_lossy().to_lowercase()));
    all.into_iter().filter_map(|w| Some((w as isize, title_of(w)?))).collect()
}

/// The file manager's window that shows a folder just opened, once its title has settled. (Not one that had its title
/// `before`: that can be another folder, with this one's name in its own.)
unsafe fn shown_in(path: &Path, before: &[(isize, String)]) -> Option<(isize, String)> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(3000) {
        if let Some((w, title)) = shows(path).into_iter().find(|w| !before.contains(w)) {
            std::thread::sleep(Duration::from_millis(300));
            if title_of(w as HWND).as_ref() == Some(&title) {
                return Some((w, title));
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

/// A visible window's title; None when it's gone.
unsafe fn title_of(w: HWND) -> Option<String> {
    if IsWindow(w) == 0 || IsWindowVisible(w) == 0 {
        return None;
    }
    let mut t = [0u16; 512];
    let n = GetWindowTextW(w, t.as_mut_ptr(), t.len() as i32).max(0) as usize;
    Some(String::from_utf16_lossy(&t[..n]))
}

/// Show a file in its folder, marked where the file manager can.
/// The program in a shell command line (`"C:\x\y.exe" "%1"` or `C:\x\y.exe %1`).
fn program_of(command: &str) -> Option<PathBuf> {
    let c = command.trim();
    let exe = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => {
            // Unquoted: up to ".exe" (paths may hold spaces).
            let low = c.to_ascii_lowercase();
            &c[..low.find(".exe")? + 4]
        }
    };
    (!exe.is_empty()).then(|| PathBuf::from(exe))
}

/// The program Windows opens folders with (the person's own setting first).
fn folder_program() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let key = wide("Software\\Classes\\Folder\\shell\\open\\command");
        let mut buf = vec![0u16; 2048];
        let mut size = (buf.len() * 2) as u32;
        let ok = unsafe { RegGetValueW(root, key.as_ptr(), null(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr() as _, &mut size) } == 0;
        if ok {
            let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            if let Some(p) = program_of(&String::from_utf16_lossy(&buf[..n])) {
                return Some(p);
            }
        }
    }
    None
}

/// The file manager set up to open folders, when it isn't Windows' own Explorer: its program and
/// whether it understands Explorer's "show this file selected" option (`/select,<file>`).
pub struct FileManager {
    pub exe: PathBuf,
    pub selects: bool,
}

pub fn file_manager() -> Option<FileManager> {
    let exe = folder_program().filter(|p| p.is_file() && !p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe")))?;
    let selects = knows_select(&exe);
    Some(FileManager { exe, selects })
}

/// Whether a program knows `/select,`: its own code has that text (as Explorer-compatible file
/// managers do). Looked up once per version of the program.
fn knows_select(exe: &Path) -> bool {
    static SEEN: LazyLock<Mutex<HashMap<PathBuf, (Option<std::time::SystemTime>, bool)>>> = LazyLock::new(Default::default);
    let stamp = std::fs::metadata(exe).and_then(|m| m.modified()).ok();
    if let Some((s, v)) = SEEN.lock().ok().and_then(|m| m.get(exe).copied()) {
        if s == stamp {
            return v;
        }
    }
    let found = std::fs::read(exe).map(|b| has_select(&b)).unwrap_or(false);
    if let Ok(mut m) = SEEN.lock() {
        m.insert(exe.to_path_buf(), (stamp, found));
    }
    found
}

fn has_select(bytes: &[u8]) -> bool {
    let ascii = b"/select,";
    let utf16: Vec<u8> = ascii.iter().flat_map(|c| [*c, 0]).collect();
    bytes.windows(ascii.len()).any(|w| w.eq_ignore_ascii_case(ascii)) || bytes.windows(utf16.len()).any(|w| w == utf16.as_slice())
}

/// Ask a file manager to show `file` selected, the way Explorer is asked (`/select,<file>`).
fn show_selected(exe: &Path, file: &Path) -> bool {
    let mut arg = OsString::from("/select,");
    arg.push(file.as_os_str());
    std::process::Command::new(exe).arg(arg).spawn().is_ok()
}

pub fn show_in_folder(p: &Path) {
    let path = p.to_path_buf();
    let ours = unsafe { let_others_come_forward() };
    std::thread::spawn(move || unsafe {
        // The person's own file manager (whichever is set up for folders): straight to it,
        // with the file selected when it knows how; otherwise the folder opens in it.
        if let Some(m) = file_manager().filter(|_| path.exists()) {
            if m.selects && show_selected(&m.exe, &path) {
                return;
            }
            if let Some(d) = path.parent().filter(|d| d.is_dir()) {
                start(d.as_os_str(), None);
                return;
            }
        }
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        // The shell's "open folder and select" call: file managers that replace Explorer as the
        // default handle it; otherwise the folder opens in the default way.
        let mut ok = false;
        if path.exists() {
            let pidl = ILCreateFromPathW(wide(&path).as_ptr());
            ok = !pidl.is_null() && SHOpenFolderAndSelectItems(pidl, 0, null(), 0) >= 0;
            if !pidl.is_null() {
                ILFree(pidl);
            }
        }
        let folder = path.parent().filter(|d| d.is_dir()).map(Path::to_path_buf);
        if let (false, Some(d)) = (ok, &folder) {
            ok = execute(d.as_os_str(), None);
        }
        CoUninitialize();
        if !ok {
            crate::tasks::not_opened(path.as_os_str());
        }
        if ours && ok {
            // Nothing came of it (the file manager in use may not know that call): open the folder.
            if !come_forward("Folder".into(), folder.clone(), &[]) {
                if let Some(d) = folder {
                    open(d.as_os_str());
                }
            }
        }
    });
}

/// The command Windows runs to print this kind of file (None: it has none).
pub fn print_command(ext: &str) -> Option<String> {
    use windows_sys::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_NONE, ASSOCSTR_COMMAND};
    let (e, verb) = (wide(format!(".{}", ext.trim_start_matches('.'))), wide("print"));
    let mut buf = vec![0u16; 2048];
    let mut n = buf.len() as u32;
    let hr = unsafe { AssocQueryStringW(ASSOCF_NONE as _, ASSOCSTR_COMMAND, e.as_ptr(), verb.as_ptr(), buf.as_mut_ptr(), &mut n) };
    (hr == 0).then(|| String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)]))
}

/// Print a picture's file with the program Windows prints it with.
pub fn print(file: &Path, _: &image::RgbaImage) {
    let ext = file.extension().unwrap_or_default().to_string_lossy();
    if print_command(&ext).is_none() {
        report(Code::Print, format!("Windows has no printing set up for .{ext} pictures."));
    } else if !start_printing(file) {
        report(Code::Print, "Windows couldn't open its printing window.");
    }
}

fn start_printing(file: &Path) -> bool {
    let (verb, f) = (wide("print"), wide(file));
    unsafe {
        let mut x: SHELLEXECUTEINFOW = std::mem::zeroed();
        x.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        x.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        x.lpVerb = verb.as_ptr();
        x.lpFile = f.as_ptr();
        x.nShow = SW_SHOWNORMAL;
        ShellExecuteExW(&mut x) != 0
    }
}

unsafe fn execute(target: &OsStr, arguments: Option<&OsStr>) -> bool {
    let (verb, file) = (wide("open"), wide(target));
    let args = arguments.map(|a| {
        let mut q = OsString::from("\"");
        q.push(a);
        q.push("\"");
        wide(q)
    });
    let mut x: SHELLEXECUTEINFOW = std::mem::zeroed();
    x.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    // Finished here, before this thread ends (some handlers never got the request otherwise).
    x.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    x.lpVerb = verb.as_ptr();
    x.lpFile = file.as_ptr();
    x.lpParameters = args.as_ref().map(|a| a.as_ptr()).unwrap_or(null());
    x.nShow = SW_SHOWNORMAL;
    // (The person's own no to a question of Windows isn't a failure.)
    ShellExecuteExW(&mut x) != 0 || GetLastError() == ERROR_CANCELLED
}

/// Allow the next program to bring itself to the front. True when the click came from Sharecrab
/// itself (then its window may be brought forward too; never over anything else, such as a game).
unsafe fn let_others_come_forward() -> bool {
    AllowSetForegroundWindow(ASFW_ANY);
    let fg = GetForegroundWindow();
    let mut pid = 0;
    GetWindowThreadProcessId(fg, &mut pid);
    pid == std::process::id()
}

/// What Windows knows the target's program by: a link's "https", a file's ".png", "Folder".
fn kind(target: &OsStr) -> String {
    let s = target.to_string_lossy();
    if let Some((scheme, _)) = s.split_once("://") {
        return scheme.to_string();
    }
    let p = Path::new(target);
    if p.is_dir() {
        return "Folder".into();
    }
    p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default()
}

/// The program set up to open that kind of thing.
fn program(kind: &str) -> Option<PathBuf> {
    if kind.is_empty() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut n = buf.len() as u32;
    let hr = unsafe { AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_EXECUTABLE, wide(kind).as_ptr(), wide("open").as_ptr(), buf.as_mut_ptr(), &mut n) };
    let end = buf.iter().position(|c| *c == 0)?;
    (hr == 0 && end > 0).then(|| PathBuf::from(OsString::from_wide(&buf[..end])))
}

/// Wait for the program's window and bring it forward if it stayed behind. True when something
/// is in front now, or there's nothing to look for.
/// (Not one that was there `before`, unless no other comes: some file managers show each folder in the same window.)
unsafe fn come_forward(kind: String, folder: Option<PathBuf>, before: &[(isize, String)]) -> bool {
    let Some(exe) = program(&kind) else { return true };
    let name = folder.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().to_lowercase());
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(2500) {
        std::thread::sleep(Duration::from_millis(100));
        let fg = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(fg, &mut pid);
        if !fg.is_null() && pid != std::process::id() {
            return true; // it came by itself (or the person went elsewhere)
        }
        if start.elapsed() < Duration::from_millis(500) {
            continue;
        }
        let last = start.elapsed() > Duration::from_millis(2300);
        let found = windows_of(&exe, name.as_deref()).into_iter().find(|w| last || before.iter().all(|b| b.0 != *w as isize));
        if let Some(w) = found {
            raise(w);
            return true;
        }
    }
    false
}

unsafe fn raise(w: HWND) {
    if IsIconic(w) != 0 {
        ShowWindow(w, SW_RESTORE);
    }
    if SetForegroundWindow(w) == 0 {
        // At least above the others.
        for at in [HWND_TOPMOST, HWND_NOTOPMOST] {
            SetWindowPos(w, at, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

/// The windows of a program, the front-most first; those whose title names the folder when that's known.
unsafe fn windows_of(exe: &Path, name: Option<&str>) -> Vec<HWND> {
    struct Find<'a> {
        exe: &'a Path,
        name: Option<&'a str>,
        found: Vec<HWND>,
    }
    unsafe extern "system" fn each(w: HWND, lp: LPARAM) -> i32 {
        let f = &mut *(lp as *mut Find);
        if IsWindowVisible(w) == 0 || GetWindowTextLengthW(w) == 0 || GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 {
            return 1;
        }
        let title = title_of(w).unwrap_or_default().to_lowercase();
        if title == "program manager" || f.name.is_some_and(|x| !title.contains(x)) || !image_of(w).is_some_and(|p| same_file(&p, f.exe)) {
            return 1;
        }
        f.found.push(w);
        1
    }
    let mut f = Find { exe, name, found: Vec::new() };
    EnumWindows(Some(each), &mut f as *mut Find as LPARAM);
    f.found
}

fn same_file(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

/// The program a window belongs to.
unsafe fn image_of(w: HWND) -> Option<PathBuf> {
    let mut pid = 0;
    GetWindowThreadProcessId(w, &mut pid);
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if h == null_mut() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut n = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) != 0;
    CloseHandle(h);
    ok.then(|| PathBuf::from(OsString::from_wide(&buf[..n as usize])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_their_programs() {
        assert_eq!(kind(OsStr::new("https://example.com/a.png")), "https");
        assert_eq!(kind(OsStr::new("C:\\a\\b.PNG")), ".PNG");
        assert_eq!(kind(std::env::temp_dir().as_os_str()), "Folder");
        // Only looked up, nothing is opened.
        for k in ["Folder", "https"] {
            let p = program(k);
            eprintln!("{k}: {p:?}");
            assert!(p.is_some_and(|p| p.is_file()), "no program for {k}");
        }
        assert_eq!(program(""), None);
    }

    /// A folder is opened once, and again only after its window went elsewhere or was closed.
    #[test]
    fn folders_open_once() {
        let is = |t: &'static str| move |_: isize| Some(t.to_string());
        assert_eq!(next(None, is("Screenshots")), Next::Open);
        assert_eq!(next(Some(&Place::Opening(Instant::now())), is("")), Next::Wait, "clicked again while it's opening");
        let p = Place::Shown(7, "Screenshots \u{2014} files".into());
        assert_eq!(next(Some(&p), is("Screenshots \u{2014} files")), Next::BringBack(7));
        assert_eq!(next(Some(&p), is("Downloads \u{2014} files")), Next::Open, "went somewhere else");
        assert_eq!(next(Some(&p), |_| None), Next::Open, "closed");
        if let Some(old) = Instant::now().checked_sub(Duration::from_secs(9)) {
            assert_eq!(next(Some(&Place::Opening(old)), is("")), Next::Open, "never came up");
        }
    }

    /// The windows of the file manager in use are recognised (looked at only, not moved).
    #[test]
    fn windows_are_found_by_program() {
        unsafe {
            let exe = program("Folder").unwrap();
            eprintln!("{exe:?}: {:?}", !windows_of(&exe, None).is_empty());
            assert!(windows_of(&exe, Some("no window is called this \u{1F980}")).is_empty());
            assert!(windows_of(Path::new("C:\\nothing\\here.exe"), None).is_empty());
        }
    }
}

#[cfg(test)]
mod folder_program_tests {
    use super::*;

    #[test]
    fn reads_command_lines() {
        assert_eq!(program_of(r#""C:\Users\x\AppData\Local\rustyfiles\current\rustyfiles.exe" "%1""#), Some(PathBuf::from(r"C:\Users\x\AppData\Local\rustyfiles\current\rustyfiles.exe")));
        assert_eq!(program_of(r"C:\Windows\Explorer.exe"), Some(PathBuf::from(r"C:\Windows\Explorer.exe")));
        assert_eq!(program_of(r"C:\Program Files\My Files\files.exe %1"), Some(PathBuf::from(r"C:\Program Files\My Files\files.exe")));
        assert_eq!(program_of(""), None);
        // On this PC (nothing is started): which file manager opens folders.
        assert!(has_select(b"xx /SELECT,yy"));
        assert!(has_select(&"a/select,b".encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>()));
        assert!(!has_select(b"/select x"));
        let m = file_manager();
        eprintln!("folders open with {:?}; file manager: {:?}, knows /select: {:?}", folder_program(), m.as_ref().map(|m| &m.exe), m.as_ref().map(|m| m.selects));
    }
}
