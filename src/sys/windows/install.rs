//! Installing Sharecrab from its download and taking it off again.
//!
//! The download (Sharecrab-Setup.exe, see crates/setup) holds Sharecrab itself, packed, and starts it
//! under its own name: with "setup" in its name (or with --install), Sharecrab offers to install.
//! Installing is for this Windows user only, so no administrator is needed: the program goes to
//! %LOCALAPPDATA%\Programs\Sharecrab, a Start menu shortcut (and a desktop one if wanted) is made, and
//! it is listed in Settings › Apps (and "Add or remove programs") with an uninstaller.
//! (Only the helper for hotkeys over administrator programs needs one, once: see adminkeys in native.rs.)
//!
//! Uninstalling puts back what Sharecrab changed in Windows: starting with Windows is taken off,
//! the Print Screen key goes back to Windows (as it was before Sharecrab, or Windows' default),
//! sign-ins kept in Credential Manager are forgotten, shortcuts and the Apps entry go. Pictures
//! and recordings are never deleted; settings and history only when asked.

use crate::os::files::{known_folder, KnownFolder};
use crate::takeover::{self, Updated};
use sharecrab_swap::Swap;
use std::path::{Path, PathBuf};

pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Sharecrab";
/// Sharecrab's own notes in the registry (what Print Screen was before, ...).
pub const OWN_KEY: &str = r"Software\Sharecrab";

/// Where things go.
#[derive(Clone, Debug)]
pub struct Places {
    pub dir: PathBuf,
    pub start_menu: PathBuf,
    pub desktop: PathBuf,
    pub uninstall_key: String,
}

impl Places {
    pub fn standard() -> Places {
        let local = known_folder(KnownFolder::LocalAppData).unwrap_or_else(|| std::env::temp_dir());
        let programs = known_folder(KnownFolder::Programs).unwrap_or_else(|| local.join("Microsoft\\Windows\\Start Menu\\Programs"));
        let desktop = known_folder(KnownFolder::Desktop).unwrap_or_else(|| local.clone());
        Places { dir: local.join("Programs").join("Sharecrab"), start_menu: programs.join("Sharecrab.lnk"), desktop: desktop.join("Sharecrab.lnk"), uninstall_key: UNINSTALL_KEY.into() }
    }

    pub fn exe(&self) -> PathBuf {
        self.dir.join("Sharecrab.exe")
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub desktop: bool,
    pub autostart: bool,
    pub print_screen: bool,
    /// Sharecrab installs new versions by itself, silently ("Install silently").
    pub auto_update: bool,
}

impl Options {
    /// What an install begins with: the choices as they are now, or the usual ones where Sharecrab is new.
    pub fn current(p: &Places) -> Options {
        let settings = crate::settings::Settings::load();
        Options::over(p, &settings)
    }

    /// (`autostart_listed`: an install came to its end once, so there are choices to keep.)
    fn over(p: &Places, settings: &crate::settings::Settings) -> Options {
        let auto_update = settings.auto_install_update;
        let desktop = is_ours(p, &p.desktop);
        if installed_version(p).is_none() || !settings.autostart_listed {
            return Options { desktop, auto_update, ..Options::default() };
        }
        Options { desktop, autostart: crate::autostart::installed_is_enabled(), print_screen: crate::autostart::print_screen_is_free(), auto_update }
    }
}

impl Default for Options {
    fn default() -> Self {
        Options { desktop: false, autostart: true, print_screen: true, auto_update: true }
    }
}

/// Where programs for all users go: only an administrator can change what's there.
pub fn program_files() -> Option<PathBuf> {
    known_folder(KnownFolder::ProgramFiles)
}


/// This copy is the installed one.
pub fn is_installed_copy() -> bool {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    here.zip(Some(Places::standard().dir)).is_some_and(|(a, b)| same_path(&a, &b))
}

fn same_path(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_ascii_lowercase();
    n(a) == n(b)
}

/// Started as the download (a name with "setup" in it, or --install), not from where it's installed.
pub fn offers_install(args: &[String]) -> bool {
    if is_installed_copy() {
        return false;
    }
    let named = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase())).is_some_and(|n| n.contains("setup"));
    named || args.iter().any(|a| a == "--install")
}

/// The version of the installed Sharecrab, empty when that isn't known. None: Sharecrab is new here.
/// One of its parts is enough: an install over a damaged copy repairs it, and keeps what was chosen.
pub fn installed_version(p: &Places) -> Option<String> {
    let version = crate::autostart::reg::get_string(&p.uninstall_key, "DisplayVersion");
    let there = version.is_some() || p.exe().is_file() || [&p.start_menu, &p.desktop].iter().any(|lnk| is_ours(p, lnk));
    there.then(|| version.unwrap_or_default())
}

// ---------------------------------------------------------------- running copies

/// Every running Sharecrab but this one: (process id, program path).
fn running_copies() -> Vec<(u32, PathBuf)> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    let me = std::process::id();
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..n]).to_ascii_lowercase();
            if e.th32ProcessID != me && (name == "sharecrab.exe" || name.starts_with("sharecrab")) && !name.contains("setup") && !name.contains("uninstall") {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, e.th32ProcessID);
                let mut path = PathBuf::new();
                if !h.is_null() {
                    let mut buf = [0u16; 1024];
                    let mut len = buf.len() as u32;
                    if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0 {
                        path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
                    }
                    CloseHandle(h);
                }
                out.push((e.th32ProcessID, path));
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

/// Seconds that a Sharecrab which was asked to end gets. (A closed viewer can still be saving a video.)
fn finishing_takes(exe: &Path) -> u64 {
    if crate::updates::held(crate::updates::FINISHING) || takeover::viewer_open(exe) { crate::updates::FINISHING_TAKES } else { 10 }
}

/// Ask the Sharecrabs that run from this program file to quit, then end any still running after 10
/// seconds, or after what they say they finish first. A viewer doesn't know that it's asked, and could
/// be saving a video: nothing is closed while one of this program is open.
fn close_running(exe: &Path) -> Result<(), String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    let running = copies_of(exe);
    if running.is_empty() {
        return Ok(());
    }
    let viewer = || if takeover::viewer_open(exe) { Err("Close Sharecrab's viewer first, then try again.".to_string()) } else { Ok(()) };
    viewer()?;
    // (On its way out it hides its window. One that shows then asks what to do with a capture, which would be lost.)
    let asks = || crate::updates::held(crate::updates::FINISHING) && open_window(exe).is_some();
    let answer_first = || Err("Sharecrab asks you something in its window, or still imports files. Finish that first, then try again.".to_string());
    // (Its question can be open already. Versions before this one end without waiting for the answer.)
    if asks() || crate::native::waits(&running) == Some(true) {
        return answer_first();
    }
    crate::native::ask_to_exit(&running);
    let since = std::time::Instant::now();
    let mut asked = since;
    while since.elapsed().as_secs() < finishing_takes(exe) && !copies_of(exe).is_empty() {
        // (For a moment the window can still be there.)
        if !asks() {
            asked = std::time::Instant::now();
        } else if asked.elapsed().as_secs() >= 3 {
            return answer_first();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // (Also one that was opened since. The copy that was asked is gone by now, so the next start works.)
    viewer()?;
    for pid in copies_of(exe) {
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !h.is_null() {
                TerminateProcess(h, 0);
                CloseHandle(h);
            }
        }
    }
    Ok(())
}

/// What a window of a running Sharecrab is, when it holds something of yours: an editor, a viewer or
/// a capture that waits. None: the update's window, a pinned picture.
fn holds(title: &str) -> Option<&'static str> {
    if title == crate::APP_NAME {
        Some(MAIN)
    } else if ["", crate::titlebar::UPDATE_TITLE, crate::titlebar::PIN_TITLE].contains(&title) {
        None
    } else if title == crate::titlebar::editor_title() {
        Some("editor")
    } else if title == crate::titlebar::after_capture_title() {
        Some(AFTER_CAPTURE)
    } else {
        // (The viewer's title is its file, or for a while what it just did.)
        Some(VIEWER)
    }
}

/// (Counts only when something in it waits.)
const MAIN: &str = "main window";
const VIEWER: &str = "viewer";
const AFTER_CAPTURE: &str = "after-capture window";
const RECORDER: &str = "recorder";

pub(super) fn copies_of(exe: &Path) -> Vec<u32> {
    running_copies().into_iter().filter(|c| same_path(&c.1, exe)).map(|c| c.0).collect()
}

/// What each running copy of this program file was started with.
pub fn arguments_of(exe: &Path) -> Vec<Vec<std::ffi::OsString>> {
    copies_of(exe).into_iter().filter_map(started_with).collect()
}

/// The arguments of a running program, without its own name.
fn started_with(pid: u32) -> Option<Vec<std::ffi::OsString>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, UNICODE_STRING};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryInformationProcess(process: HANDLE, what: i32, into: *mut core::ffi::c_void, size: u32, needs: *mut u32) -> i32;
    }
    /// `ProcessCommandLineInformation`: a `UNICODE_STRING`, and its text after it.
    const COMMAND_LINE: i32 = 60;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut size = 0;
        NtQueryInformationProcess(h, COMMAND_LINE, std::ptr::null_mut(), 0, &mut size);
        // (u64: the struct begins with an aligned pointer or number.)
        let mut buf = vec![0u64; (size as usize).div_ceil(8).max(2)];
        let ok = NtQueryInformationProcess(h, COMMAND_LINE, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut size) >= 0;
        CloseHandle(h);
        let text = &*buf.as_ptr().cast::<UNICODE_STRING>();
        // (No text: `CommandLineToArgvW` would give this program's own name.)
        if !ok || text.Buffer.is_null() || text.Length == 0 {
            return None;
        }
        let line: Vec<u16> = std::slice::from_raw_parts(text.Buffer, text.Length as usize / 2).iter().copied().chain([0]).collect();
        let mut n = 0;
        let args = CommandLineToArgvW(line.as_ptr(), &mut n);
        if args.is_null() {
            return None;
        }
        let list = (1..n.max(1) as usize)
            .map(|i| {
                let a = *args.add(i);
                std::ffi::OsString::from_wide(std::slice::from_raw_parts(a, (0..).take_while(|k| *a.add(*k) != 0).count()))
            })
            .collect();
        LocalFree(args.cast());
        Some(list)
    }
}

/// The windows of these programs that hold something, also behind other windows, minimised or on
/// another desktop.
fn open_windows(of: Vec<u32>) -> Vec<(isize, &'static str)> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    struct Find {
        of: Vec<u32>,
        found: Vec<(isize, &'static str)>,
    }
    unsafe extern "system" fn each(w: HWND, lp: LPARAM) -> windows_sys::core::BOOL {
        let f = &mut *(lp as *mut Find);
        let mut pid = 0;
        GetWindowThreadProcessId(w, &mut pid);
        if IsWindowVisible(w) != 0 && f.of.contains(&pid) {
            let (mut class, mut title) = ([0u16; 64], [0u16; 512]);
            let n = GetClassNameW(w, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
            let t = GetWindowTextW(w, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
            // (Not the recording bar and the like. The second name is the one of version 0.4.7 and older.)
            if matches!(String::from_utf16_lossy(&class[..n]).as_str(), "GPUI::Window" | "Zed::Window") {
                f.found.extend(holds(&String::from_utf16_lossy(&title[..t])).map(|what| (w as isize, what)));
            }
        }
        1
    }
    let mut f = Find { of, found: Vec::new() };
    unsafe { EnumWindows(Some(each), &mut f as *mut Find as LPARAM) };
    f.found
}

/// The main window of this running Sharecrab, once it is on the screen.
pub fn main_window_of(pid: u32) -> Option<isize> {
    open_windows(vec![pid]).into_iter().find(|w| w.1 == MAIN).map(|w| w.0)
}

/// The main window of a Sharecrab from this program file, when it's on the screen.
fn open_window(exe: &Path) -> Option<isize> {
    copies_of(exe).into_iter().find_map(main_window_of)
}

/// What you may still be working in, as a title: "The editor is still running".
fn in_use(exe: &Path) -> Option<String> {
    let of = copies_of(exe);
    let mut open: Vec<_> = open_windows(of.clone()).into_iter().map(|w| w.1).collect();
    if crate::native::records(&of) {
        open.push(RECORDER);
    }
    // (Ending, it hides that window. Still there, it asks something.)
    let waits = crate::native::waits(&of).unwrap_or(open.contains(&MAIN));
    open.retain(|w| *w != MAIN);
    if waits && open.is_empty() {
        return Some(SHARECRAB.into());
    }
    open.sort();
    open.dedup();
    still_running(&open)
}

const SHARECRAB: &str = "Sharecrab is still running";

fn still_running(open: &[&str]) -> Option<String> {
    Some(match open {
        [] => return None,
        [a] => format!("The {a} is still running"),
        [a, b] => format!("The {a} and the {b} are still running"),
        _ => "Several parts of Sharecrab are still running".into(),
    })
}

fn viewers(of: &[u32]) -> Vec<isize> {
    open_windows(of.to_vec()).into_iter().filter(|w| w.1 == VIEWER).map(|w| w.0).collect()
}

/// As with their own close button: one with an edit that isn't saved asks.
fn close_viewers(of: &[u32]) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, SendMessageTimeoutW, ASFW_ANY, SMTO_ABORTIFHUNG, WM_CLOSE};
    for w in viewers(of) {
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
            SendMessageTimeoutW(w as _, WM_CLOSE, 0, 0, SMTO_ABORTIFHUNG, 2000, std::ptr::null_mut());
        }
    }
}

/// How the viewers that were asked to close are: Some(true), one asks or saves; Some(false), one
/// stays open; None, none is left.
fn viewers_leaving(of: &[u32]) -> Option<bool> {
    let asks = |w: &isize| unsafe { !windows_sys::Win32::UI::WindowsAndMessaging::GetPropW(*w as _, crate::sys::viewplace::CLOSES).is_null() };
    let open = viewers(of);
    (!open.is_empty()).then(|| open.iter().all(asks))
}

/// Close the viewers of this program that are programs of their own, with their questions. False: one stays.
pub fn close_videos() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    close_viewers(&copies_of(&exe));
    let (mut heard, mut stays) = (std::time::Instant::now(), 0);
    while takeover::viewer_open(&exe) {
        match viewers_leaving(&copies_of(&exe)) {
            Some(true) => (heard, stays) = (std::time::Instant::now(), 0),
            Some(false) => stays += 1,
            // Its window is gone, and it finishes its work.
            None => {}
        }
        if stays > 1 || heard.elapsed().as_secs() > finishing_takes(&exe) {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    true
}

/// Close what's open in this program and end it, as with its own close buttons and Exit: pictures
/// and videos that aren't saved get their question, and a recording is saved. False: it's still open, as you chose
/// in a question. Nothing is ended by force.
fn close_open(exe: &Path) -> bool {
    let of = copies_of(exe);
    close_viewers(&of);
    crate::native::exit_with_questions(&of);
    let (mut heard, mut stays) = (std::time::Instant::now(), 0);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let of = copies_of(exe);
        if of.is_empty() {
            return true;
        }
        match crate::native::still_leaving(&of).or_else(|| viewers_leaving(&of)) {
            Some(true) => (heard, stays) = (std::time::Instant::now(), 0),
            // (Twice: between a question and what follows it there can be a moment.)
            Some(false) => stays += 1,
            // It finishes its work, or it hangs.
            None => {}
        }
        if stays > 1 || heard.elapsed().as_secs() > finishing_takes(exe) {
            return false;
        }
    }
}

/// The uninstaller's window: stop when something is open. `close`: close it first. An error of two
/// lines is that stop: its title, and what "Close and remove" does.
pub fn uninstall_asked(p: &Places, remove_data: bool, close: bool) -> Result<Vec<String>, String> {
    let exe = p.exe();
    if if close { close_open(&exe) } else { in_use(&exe).is_none() } {
        return uninstall(p, remove_data);
    }
    Err(stopped(&in_use(&exe).unwrap_or_else(|| SHARECRAB.into())))
}

pub fn stopped(title: &str) -> String {
    let does = if title.contains(AFTER_CAPTURE) {
        "Choose in that window what to do with the capture first."
    } else if title.contains(RECORDER) && !title.contains(" and ") {
        "The recording is saved before Sharecrab closes."
    } else {
        "Sharecrab asks first if a picture or video isn't saved."
    };
    format!("{title}\n{does}")
}

// ---------------------------------------------------------------- shortcuts

fn shortcut(lnk: &Path, target: &Path, description: &str) -> Result<(), String> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    let e = |e: windows::core::Error| format!("Couldn't make the shortcut: {e}");
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(e)?;
        link.SetPath(&HSTRING::from(target.as_os_str())).map_err(e)?;
        if let Some(d) = target.parent() {
            link.SetWorkingDirectory(&HSTRING::from(d.as_os_str())).map_err(e)?;
        }
        link.SetDescription(&HSTRING::from(description)).map_err(e)?;
        link.SetIconLocation(&HSTRING::from(target.as_os_str()), 0).map_err(e)?;
        if let Some(d) = lnk.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        link.cast::<IPersistFile>().map_err(e)?.Save(&HSTRING::from(lnk.as_os_str()), true).map_err(e)?;
    }
    // The program may be new at the same place: Explorer shows its icon again, not the one it kept.
    icon_changed(target);
    icon_changed(lnk);
    Ok(())
}

/// This shortcut starts the installed Sharecrab.
fn is_ours(p: &Places, lnk: &Path) -> bool {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH};
    let target = || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?.Load(&HSTRING::from(lnk.as_os_str()), STGM_READ)?;
        let mut path = [0u16; 1024];
        link.GetPath(&mut path, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
        windows::core::Result::Ok(PathBuf::from(String::from_utf16_lossy(path.split(|c| *c == 0).next().unwrap_or_default())))
    };
    lnk.is_file() && target().is_ok_and(|t| same_path(&t, &p.exe()))
}

/// How often Explorer was told that an icon changed (for the tests).
static ICONS_TOLD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Tell Explorer that the file's icon may be new, so the taskbar, Start and the desktop draw it again.
/// Explorer keeps icons by path, and an update keeps the path.
fn icon_changed(path: &Path) {
    use windows_sys::Win32::UI::Shell::{SHChangeNotify, SHCNE_UPDATEITEM, SHCNF_FLUSHNOWAIT, SHCNF_PATHW};
    let wide: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).chain([0]).collect();
    unsafe { SHChangeNotify(SHCNE_UPDATEITEM as i32, SHCNF_PATHW | SHCNF_FLUSHNOWAIT, wide.as_ptr().cast(), std::ptr::null()) };
    ICONS_TOLD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// After an install or update: Explorer forgets the icons it kept, as the program's icon may have changed.
fn icons_changed() {
    // FLUSH: waits until Explorer has the news, as setup closes right after an update.
    use windows_sys::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_FLUSH, SHCNF_IDLIST};
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST | SHCNF_FLUSH, std::ptr::null(), std::ptr::null()) };
}

// Remember pre-existing shortcuts once. Never take a fresh snapshot on update.
fn save_shortcuts(p: &Places) -> Result<(), String> {
    if installed_version(p).is_some() { return Ok(()); }
    for (path, name) in [(&p.start_menu, "StartMenuBefore"), (&p.desktop, "DesktopBefore")] {
        if path.is_file() {
            let prior = p.dir.join(name);
            if crate::autostart::reg::get_dword(OWN_KEY, name) == Some(1) { continue; }
            let mut input = std::fs::File::open(path).map_err(|e| e.to_string())?;
            // (One that isn't noted in the registry is no use to anybody.)
            let mut backup = std::fs::File::create(&prior).map_err(|e| format!("Could not back up {}: {e}", path.display()))?;
            if std::io::copy(&mut input, &mut backup).is_err() || !crate::autostart::reg::set_dword(OWN_KEY, name, 1) {
                drop(backup);
                let _ = std::fs::remove_file(&prior);
                return Err(format!("Could not save shortcut state for {}", path.display()));
            }
        }
    }
    Ok(())
}

/// The shortcut that was in the place of Sharecrab's before it was installed. (An earlier setup also
/// kept Sharecrab's own, when it repaired a copy without its program.)
fn shortcut_before(p: &Places, name: &str) -> Option<PathBuf> {
    let prior = p.dir.join(name);
    (crate::autostart::reg::get_dword(OWN_KEY, name) == Some(1) && prior.is_file() && !is_ours(p, &prior)).then_some(prior)
}

/// Sharecrab's shortcut goes, and the one that was there before comes back. One that starts something else
/// stays as it is.
fn put_back(p: &Places, path: &Path, name: &str) -> Result<(), String> {
    if path.is_file() && !is_ours(p, path) {
        return Ok(());
    }
    if let Some(prior) = shortcut_before(p, name) {
        std::fs::copy(prior, path).map_err(|e| format!("Could not restore {}: {e}", path.display()))?;
    } else if path.is_file() {
        std::fs::remove_file(path).map_err(|e| format!("Could not remove {}: {e}", path.display()))?;
    }
    Ok(())
}

fn restore_shortcuts(p: &Places) -> Result<(), String> {
    for (path, name) in [(&p.start_menu, "StartMenuBefore"), (&p.desktop, "DesktopBefore")] {
        put_back(p, path, name)?;
    }
    for name in ["StartMenuBefore", "DesktopBefore"] {
        let _ = std::fs::remove_file(p.dir.join(name));
    }
    Ok(())
}

// ---------------------------------------------------------------- install

/// Setups that would write the same files beside the installed program take turns, until this is dropped.
fn turn(p: &Places) -> crate::sys::files::Placing {
    crate::sys::files::Placing::start(&p.exe())
}

/// Put the program `from` beside the installed one and try it there, for the swap in `install` and
/// `update`. The installed one runs on. Done already: nothing happens.
pub fn prepare(p: &Places, from: &Path) -> Result<(), String> {
    let _turn = turn(p);
    std::fs::read(from).and_then(|program| Swap::new(&p.exe()).prepare(&program)).map_err(|e| format!("Couldn't copy Sharecrab into {}: {e}", p.dir.display()))
}

fn put_in(p: &Places) -> Result<(), String> {
    Swap::new(&p.exe()).put_in().map_err(|e| format!("Couldn't put the new Sharecrab into {}: {e}", p.dir.display()))
}

/// Install Sharecrab from the program file `from`, also over an installed one. Returns the installed program.
pub fn install(p: &Places, o: &Options, from: &Path) -> Result<PathBuf, String> {
    let exe = p.exe();
    if crate::updates::held(&crate::updates::setup_name()) {
        return Err("Sharecrab is being updated right now. Try again in a moment.".into());
    }
    let _turn = turn(p);
    let new = !same_path(from, &exe);
    // Over an installed copy: an update, said when Sharecrab's window next opens.
    let updating = new && installed_version(p).is_some();
    if new {
        prepare(p, from)?;
    }
    // The installed copy, if running, is asked to close first (it's replaced). Other copies
    // (the builder's DevSharecrab) are left alone.
    close_running(&exe)?;
    save_shortcuts(p)?;
    if new {
        // (The one that ran until now can have taken it away, when a check for updates found nothing.)
        prepare(p, from)?;
        put_in(p)?;
    }
    list(p, o.desktop)?;
    // Starting with Windows and Print Screen as chosen; the first start then leaves them alone.
    crate::autostart::set_enabled_for(&exe, o.autostart);
    if o.print_screen != crate::autostart::print_screen_is_free() {
        crate::autostart::set_print_screen_free(o.print_screen);
    }
    let mut s = crate::settings::Settings::load();
    s.autostart_listed = true;
    s.print_screen_claimed = true;
    s.auto_install_update = o.auto_update;
    if updating {
        s.update_installed = Some(crate::updates::release_of_setup(from).unwrap_or_else(|| crate::VERSION.into()));
        s.update_failed = None;
    }
    s.save();
    let _ = Swap::new(&exe).finish();
    Ok(exe)
}

/// The shortcuts, the licence texts, and the entry in Settings › Apps with the version of this program.
fn list(p: &Places, desktop: bool) -> Result<(), String> {
    use crate::autostart::reg;
    let exe = p.exe();
    if let Err(e) = super::texts::write(&p.dir) {
        // Sharecrab works without them, and the next update writes them again.
        crate::applog::line(&format!("Error: the licence texts couldn't be written into {}: {e}", p.dir.display()));
    }
    shortcut(&p.start_menu, &exe, "Screenshots, recordings and uploads")?;
    if desktop {
        shortcut(&p.desktop, &exe, "Screenshots, recordings and uploads")?;
    } else {
        put_back(p, &p.desktop, "DesktopBefore")?;
    }
    // Settings › Apps.
    let k = &p.uninstall_key;
    let quoted = format!("\"{}\"", exe.display());
    let size_kb = std::fs::metadata(&exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    let today = {
        let now = crate::naming::now().text();
        now.get(..10).unwrap_or("").replace('-', "")
    };
    let ok = [
        reg::set_string(k, "DisplayName", "Sharecrab"),
        reg::set_string(k, "DisplayVersion", &crate::updates::shown_version()),
        reg::set_string(k, "Publisher", "Sharecrab"),
        reg::set_string(k, "DisplayIcon", &format!("{},0", exe.display())),
        reg::set_string(k, "InstallLocation", &p.dir.display().to_string()),
        reg::set_string(k, "UninstallString", &format!("{quoted} --uninstall")),
        reg::set_string(k, "QuietUninstallString", &format!("{quoted} --uninstall --quiet")),
        reg::set_string(k, "InstallDate", &today),
        reg::set_dword(k, "EstimatedSize", size_kb),
        reg::set_dword(k, "NoModify", 1),
        reg::set_dword(k, "NoRepair", 1),
    ];
    if ok.iter().any(|x| !x) {
        return Err("Couldn't list Sharecrab in Settings › Apps".into());
    }
    icons_changed();
    Ok(())
}

// ---------------------------------------------------------------- update

/// The installed Sharecrab, and the setup `from` that takes its place.
struct Taking<'a> {
    p: &'a Places,
    exe: PathBuf,
    from: &'a Path,
}

impl takeover::Place for Taking<'_> {
    fn exe(&self) -> &Path {
        &self.exe
    }
    fn prepare(&self) -> Result<(), String> {
        prepare(self.p, self.from)
    }
    fn close(&self) -> Result<(), String> {
        close_running(&self.exe)
    }
    fn put_in(&self) -> Result<(), String> {
        put_in(self.p)
    }
    fn runs(&self) -> bool {
        !copies_of(&self.exe).is_empty()
    }
    fn settle(&self) -> Result<(), String> {
        list(self.p, is_ours(self.p, &self.p.desktop))
    }
}

/// The setup `from` takes the installed Sharecrab's place (see `takeover::update`).
pub fn update(p: &Places, from: &Path, args: &[&str], shows: impl takeover::Shows) -> Updated {
    let _turn = turn(p);
    takeover::update(&Taking { p, exe: p.exe(), from }, from, args, shows)
}

/// An update that was stopped after its swap is brought to its end.
pub fn finish_update() {
    let p = Places::standard();
    takeover::finish(&Taking { p: &p, exe: p.exe(), from: Path::new("") });
    // What a setup unpacked and couldn't delete, as after a power cut. (One that waits is unpacked already.)
    if crate::updates::pending().is_none() {
        sharecrab_swap::clean_unpacked(&std::env::temp_dir(), None);
    }
}

/// How the setup of a release is named: before its version and after it.
pub const SETUP: (&str, &str) = ("Sharecrab-Setup-", ".exe");
/// The ends of its name on a release, in small letters, the best one first.
pub const SETUP_ENDS: [&str; 2] = [if cfg!(target_arch = "aarch64") { "setup-arm64.exe" } else { "setup-x64.exe" }, "setup.exe"];
/// What every setup begins with.
pub const SETUP_STARTS: &[&[u8]] = &[b"MZ"];
pub const NO_SETUP: &str = "the download isn't a Windows program";

/// Starts a downloaded setup.
pub fn starts(setup: &Path) -> Result<std::process::Command, String> {
    Ok(std::process::Command::new(setup))
}

/// An open viewer of this program stops the update: its program can't be replaced.
pub fn held_by_videos() -> bool {
    std::env::current_exe().is_ok_and(|exe| takeover::viewer_open(&exe))
}

// ---------------------------------------------------------------- uninstall

/// Take Sharecrab off (see the top of this file). `remove_data`: also its settings, history and
/// thumbnails (never pictures or recordings). Returns what was done, in words.
pub fn uninstall(p: &Places, remove_data: bool) -> Result<Vec<String>, String> {
    use crate::autostart::reg;
    let mut done = Vec::new();
    // Nothing is closed that you may still be working in.
    if let Some(open) = in_use(&p.exe()) {
        return Err(format!("{open}. Close it first, then try again."));
    }
    close_running(&p.exe())?;
    // Keep the uninstaller and the baseline available if a registry write fails.
    if !crate::autostart::remove_installed() || !crate::autostart::give_print_screen_back() ||
        !crate::associations::unregister() {
        return Err("Windows could not restore all settings. Sharecrab is still installed. Please retry uninstall.".into());
    }
    done.push("Startup and Print Screen settings restored. Viewer registration removed.".into());
    let n = crate::cloud::forget_all();
    if n > 0 {
        done.push(format!("{n} saved sign-in(s) removed from Credential Manager"));
    }
    restore_shortcuts(p)?;
    done.push("Previous desktop and Start menu shortcuts restored".into());
    reg::delete_tree(&p.uninstall_key);
    reg::delete_tree(OWN_KEY);
    done.push("Removed from Settings › Apps".into());
    if same_path(&p.exe(), &Places::standard().exe()) {
        crate::native::adminkeys::remove();
    }
    // The program files (this program may be one of them when run from there: it goes later).
    let me = std::env::current_exe().ok();
    // Setup owns only its executable and the licence texts. Leave any user-supplied tools or media alone.
    if let Err(e) = super::texts::remove(&p.dir) {
        done.push(format!("The licence texts couldn't be deleted ({e}). Delete this folder yourself: {}", p.dir.display()));
    }
    let gone = if me.as_ref().is_some_and(|m| same_path(m, &p.exe())) {
        Ok(())
    } else {
        // (Windows can hold a program for a moment after it ended.)
        sharecrab_swap::insist(|| std::fs::remove_file(p.exe()))
    };
    let _ = Swap::new(&p.exe()).finish();
    let _ = std::fs::remove_dir(&p.dir);
    done.push(match gone {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => format!("The program couldn't be deleted ({e}). Delete this folder yourself: {}", p.dir.display()),
        _ => format!("Program removed from {}", p.dir.display()),
    });
    let cache = crate::updates::folder();
    crate::updates::remove_downloads(&cache);
    let _ = std::fs::remove_dir(&cache);
    sharecrab_swap::clean_unpacked(&std::env::temp_dir(), None);
    // (Always: it can be read again, and nobody would remove the text of a picture that's deleted later.)
    if let Err(e) = crate::textindex::Index::new().remove() {
        done.push(format!("The text that was read in pictures couldn't be deleted ({e}): it is in text.jsonl in %LOCALAPPDATA%\\Sharecrab"));
    }
    if let Some(parent) = cache.parent() {
        for name in ["release.txt", "releases-cache.json"] {
            let _ = std::fs::remove_file(parent.join(name));
        }
        let _ = std::fs::remove_dir(parent);
    }
    if remove_data {
        crate::unfinished::give_up_all();
        let d = crate::settings::remove_own_files();
        done.push(format!("Settings and history removed (pictures and recordings kept in {})", d.display()));
    } else {
        done.push(format!("Settings, history, pictures and recordings kept in {}", crate::settings::data_dir().display()));
    }
    Ok(done)
}

// ---------------------------------------------------------------- the windows

pub enum Mode {
    Install,
    Uninstall,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the uninstaller waits for, by the windows' own titles.
    #[test]
    fn what_holds_the_uninstaller() {
        assert!([crate::titlebar::UPDATE_TITLE, crate::titlebar::PIN_TITLE, ""].iter().all(|t| holds(t).is_none()));
        assert_eq!(holds(&crate::titlebar::editor_title()), Some("editor"));
        assert_eq!(holds(&crate::titlebar::after_capture_title()), Some(AFTER_CAPTURE));
        assert_eq!(holds(&crate::viewer::title(Path::new("a.mp4"))), Some(VIEWER));
        assert_eq!(holds("Copied to clipboard"), Some(VIEWER));
        assert_eq!(still_running(&[]), None);
        assert_eq!(still_running(&["editor"]).as_deref(), Some("The editor is still running"));
        assert_eq!(still_running(&["editor", VIEWER]).as_deref(), Some("The editor and the viewer are still running"));
    }

    /// A viewer could be saving a video: it isn't ended while it's open. The viewer of another copy
    /// holds nothing up, and runs on.
    #[test]
    fn an_open_viewer_is_not_closed() {
        use std::os::windows::process::CommandExt;
        use std::process::{Child, Command, Stdio};
        let dir = std::env::temp_dir().join(format!("sharecrab-close-{}", crate::naming::random_u64()));
        // (It ignores the arguments it doesn't know, and waits for its input.)
        let copy = |name: &str| {
            let exe = dir.join(name).join("sharecrab-stand-in.exe");
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::copy(r"C:\Windows\System32\cmd.exe", &exe).unwrap();
            exe
        };
        let start = |exe: &Path, args: &[&str]| {
            let no_window = windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
            Command::new(exe).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(no_window).spawn().unwrap()
        };
        let runs = |p: &mut Child| p.try_wait().unwrap().is_none();
        let (installed, other) = (copy("installed"), copy("other"));
        let mut own = start(&installed, &["--view", r"C:\two words\é.mp4"]);
        let mut others = start(&other, &["--view", "a.mp4"]);
        assert_eq!(arguments_of(&installed), [["--view", r"C:\two words\é.mp4"].map(std::ffi::OsString::from)]);
        let refused = close_running(&installed).is_err() && runs(&mut own);
        let _ = own.kill();
        let _ = own.wait();
        // Only the other copy's viewer is open now. (This one is no viewer. It ends with its input.)
        let mut tray = start(&installed, &["--tray"]);
        let input = tray.stdin.take();
        let ends = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(input);
        });
        let closed = close_running(&installed).is_ok() && !runs(&mut tray);
        let _ = ends.join();
        let left_alone = runs(&mut others) && takeover::viewer_open(&other);
        for p in [&mut tray, &mut others] {
            let _ = p.kill();
            let _ = p.wait();
        }
        assert!(refused, "its own viewer is open");
        assert!(closed, "only the other copy's viewer is open");
        assert!(left_alone, "the other copy runs on");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Install into a temp folder (shortcuts there too, a test registry key), then uninstall:
    /// everything made is there, then gone. Startup apps and Print Screen aren't touched here
    /// (they're the real ones); the program copied is a stand-in file.
    #[test]
    fn install_then_uninstall_places() {
        use crate::autostart::reg;
        let root = std::env::temp_dir().join(format!("sharecrab-install-{}", crate::naming::random_u64()));
        let p = Places {
            dir: root.join("Programs").join("Sharecrab"),
            start_menu: root.join("Start").join("Sharecrab.lnk"),
            desktop: root.join("Desktop").join("Sharecrab.lnk"),
            uninstall_key: format!(r"Software\SharecrabTest\Uninstall{}", crate::naming::random_u64() % 100_000),
        };
        let src = root.join("Sharecrab-Setup.exe");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), &src).unwrap();
        // Only the parts that don't change this PC's settings: files, shortcuts, the Apps entry.
        let exe = p.exe();
        std::fs::create_dir_all(&p.dir).unwrap();
        std::fs::copy(&src, &exe).unwrap();
        let told = ICONS_TOLD.load(std::sync::atomic::Ordering::Relaxed);
        shortcut(&p.start_menu, &exe, "test").unwrap();
        shortcut(&p.desktop, &exe, "test").unwrap();
        // Each shortcut tells Explorer that its icon and the program's may be new (the old icon stayed
        // on the taskbar after an update).
        assert!(ICONS_TOLD.load(std::sync::atomic::Ordering::Relaxed) >= told + 4);
        assert!(reg::set_string(&p.uninstall_key, "DisplayVersion", "9.9"));
        assert!(p.start_menu.is_file() && p.desktop.is_file() && exe.is_file());
        assert_eq!(installed_version(&p).as_deref(), Some("9.9"));
        // Installing again over it starts from what's there: the desktop shortcut stays ticked.
        assert!(Options::current(&p).desktop);
        // Also over a damaged one: without the program, without the Apps entry, and with one shortcut left.
        std::fs::remove_file(&exe).unwrap();
        assert!(Options::current(&p).desktop);
        assert_eq!(installed_version(&p).as_deref(), Some("9.9"));
        reg::delete_tree(&p.uninstall_key);
        assert_eq!(installed_version(&p).as_deref(), Some(""));
        // An install that never came to its end left no choices to keep.
        let settings = |autostart_listed| crate::settings::Settings { autostart_listed, ..Default::default() };
        assert!(Options::over(&p, &settings(false)).autostart);
        assert_eq!(Options::over(&p, &settings(true)).autostart, crate::autostart::installed_is_enabled());
        // A shortcut to something else isn't one of Sharecrab's parts.
        for lnk in [&p.start_menu, &p.desktop] {
            shortcut(lnk, &src, "test").unwrap();
        }
        assert_eq!(installed_version(&p), None);
        assert!(!Options::current(&p).desktop);
        // It also stays there, and Sharecrab's own goes.
        put_back(&p, &p.desktop, "NoneBefore").unwrap();
        assert!(p.desktop.is_file());
        shortcut(&p.desktop, &exe, "test").unwrap();
        put_back(&p, &p.desktop, "NoneBefore").unwrap();
        assert!(!p.desktop.exists());
        shortcut(&p.desktop, &src, "test").unwrap();
        // An install, a repair and an update list the program: a licence text that is gone comes back.
        for desktop in [false, true] {
            let _ = std::fs::remove_file(p.dir.join("LICENSE"));
            list(&p, desktop).unwrap();
            assert!(["LICENSE", "CREDITS.md", "TRADEMARKS.md"].iter().all(|name| p.dir.join(name).is_file()));
        }
        // Taking off: the same steps as uninstall() for these parts.
        super::super::texts::remove(&p.dir).unwrap();
        std::fs::remove_dir(&p.dir).unwrap();
        for lnk in [&p.start_menu, &p.desktop] {
            std::fs::remove_file(lnk).unwrap();
        }
        reg::delete_tree(&p.uninstall_key);
        assert_eq!(reg::get_string(&p.uninstall_key, "DisplayVersion"), None);
        reg::delete_tree(r"Software\SharecrabTest");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A type with Sharecrab as its default falls back: the choice goes and the earlier app returns.
    #[test]
    fn falls_back_to_the_earlier_app() {
        use crate::autostart::reg;
        let ext = "sharecrabtest";
        let choice = format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}\UserChoice");
        let class = format!(r"Software\Classes\.{ext}");
        assert!(reg::set_string(&choice, "ProgId", "Sharecrab.Media"));
        crate::associations::fall_back_for_test(ext, Some("batfile"));
        assert_eq!(reg::get_string(&choice, "ProgId"), None);
        assert_eq!(reg::get_string(&class, "").as_deref(), Some("batfile"));
        // Not ours: left alone.
        assert!(reg::set_string(&choice, "ProgId", "Applications\\other.exe"));
        crate::associations::fall_back_for_test(ext, Some("batfile"));
        assert_eq!(reg::get_string(&choice, "ProgId").as_deref(), Some("Applications\\other.exe"));
        reg::delete_tree(&format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}"));
        reg::delete_tree(&class);
        // A type nobody chose an app for is claimed, and given back.
        crate::associations::claim_unchosen_for_test(ext);
        assert_eq!(reg::get_string(&class, "").as_deref(), Some("Sharecrab.Media"));
        crate::associations::fall_back_for_test(ext, Some("batfile"));
        assert_eq!(reg::get_string(&class, "").as_deref(), Some("batfile"));
        // A type with an app of the user's own is left alone.
        crate::associations::claim_unchosen_for_test(ext);
        assert_eq!(reg::get_string(&class, "").as_deref(), Some("batfile"));
        reg::delete_tree(&class);
    }

    #[test]
    fn names() {
        assert!(same_path(Path::new(r"C:\A\b\"), Path::new(r"c:\a\B")));
        let p = Places::standard();
        assert!(p.dir.ends_with(r"Programs\Sharecrab"), "{}", p.dir.display());
        assert!(p.start_menu.to_string_lossy().contains("Programs"), "{}", p.start_menu.display());
    }
}

pub(crate) mod associations {
    //! Per-user viewer registration. Only Windows Settings changes the user's defaults.
    use crate::autostart::reg;

    use crate::viewer::{IMAGES, VIDEOS};

    const REGISTERED: &str = r"Software\RegisteredApplications";
    const NAME: &str = "Sharecrab Viewer";
    const CAP: &str = r"Software\Sharecrab\Capabilities";
    const CLASS: &str = r"Software\Classes\Sharecrab.Media";
    const BEFORE: &str = r"Software\Sharecrab\Capabilities\PreviousViewers";
    const ID: &str = "Sharecrab.Media";

    pub fn registered() -> bool {
        reg::get_string(REGISTERED, NAME).as_deref() == Some(CAP)
    }

    fn refresh() {
        use windows_sys::Win32::UI::Shell::*;
        unsafe {
            SHChangeNotify(
                SHCNE_ASSOCCHANGED as i32,
                SHCNF_IDLIST,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
    }

    fn open_with(ext: &str) -> String {
        format!(r"Software\Classes\.{ext}\OpenWithProgids")
    }

    pub fn needs_upgrade() -> bool {
        !registered()
            || IMAGES.iter().chain(VIDEOS).any(|ext| {
                reg::get_string(BEFORE, ext).is_none()
                    || reg::get_string(&open_with(ext), ID).is_none()
                    || reg::get_string(&format!(r"{CAP}\FileAssociations"), &format!(".{ext}"))
                        .as_deref()
                        != Some(ID)
            })
    }

    pub fn toggle(on: bool) -> bool {
        if !crate::install::is_installed_copy() {
            return true;
        }
        configure_installed(on)
    }

    /// Interactive setup runs from the download after copying the program.
    pub fn configure_installed(on: bool) -> bool {
        if on {
            // Set quietly: types nobody has chosen an app for get Sharecrab (see `claim_unchosen`); a type
            // somebody chose another app for stays theirs (Windows only lets its own settings change that).
            if !register() {
                return false;
            }
        } else {
            // The types go back by themselves (see `fall_back`); nothing to choose in Windows.
            if !unregister() {
                return false;
            }
        }
        true
    }

    /// Whether a program id has an open command in Windows (user or machine).
    fn opens(prog: &str) -> bool {
        use windows_sys::Win32::System::Registry::*;
        let key: Vec<u16> = format!(r"{prog}\shell\open\command").encode_utf16().chain(Some(0)).collect();
        // The key is enough: an app from the Store has a command that is only a delegate.
        let mut open: HKEY = std::ptr::null_mut();
        let found = unsafe { RegOpenKeyExW(HKEY_CLASSES_ROOT, key.as_ptr(), 0, KEY_READ, &mut open) } == 0;
        if found {
            unsafe { RegCloseKey(open) };
        }
        found
    }

    fn query(ext: &str, kind: i32) -> Option<String> {
        use windows_sys::Win32::UI::Shell::*;
        let input: Vec<_> = format!(".{ext}").encode_utf16().chain(Some(0)).collect();
        let mut out = [0u16; 1024];
        let mut len = out.len() as u32;
        let result = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                kind,
                input.as_ptr(),
                std::ptr::null(),
                out.as_mut_ptr(),
                &mut len,
            )
        };
        if result != 0 || len < 2 || len as usize > out.len() {
            return None;
        }
        Some(String::from_utf16_lossy(&out[..len as usize - 1]))
    }

    fn ours(ext: &str) -> bool {
        use windows_sys::Win32::UI::Shell::ASSOCSTR_PROGID;
        let key = format!(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}\UserChoice"
        );
        // What the user chose is what counts; else what Windows resolves.
        reg::get_string(&key, "ProgId")
            .or_else(|| query(ext, ASSOCSTR_PROGID))
            .is_some_and(|v| {
                v.eq_ignore_ascii_case(ID) || v.eq_ignore_ascii_case(r"Applications\Sharecrab.exe")
            })
    }

    // An empty value distinguishes an unknown prior app from an extension not yet saved.
    fn remember_defaults() -> bool {
        use windows_sys::Win32::UI::Shell::ASSOCSTR_FRIENDLYAPPNAME;
        IMAGES.iter().chain(VIDEOS).all(|ext| {
            // The program id too, to give the type back to it when Sharecrab goes. Saved once; also
            // for installs made before it was kept (then Sharecrab may be the default already: empty).
            let key = format!("{ext}:progid");
            if reg::get_string(BEFORE, &key).is_none() {
                let prog = if ours(ext) { None } else { query(ext, windows_sys::Win32::UI::Shell::ASSOCSTR_PROGID) };
                reg::set_string(BEFORE, &key, prog.as_deref().unwrap_or(""));
            }
            if reg::get_string(BEFORE, ext).is_some() {
                return true;
            }
            let name = if ours(ext) {
                None
            } else {
                query(ext, ASSOCSTR_FRIENDLYAPPNAME)
            };
            reg::set_string(BEFORE, ext, name.as_deref().unwrap_or(""))
        })
    }

    // Never suggest reverting a type the user already moved to another application.
    pub fn restore_guide() -> Option<String> {
        let mut apps = std::collections::BTreeSet::<String>::new();
        let (mut any, mut unnamed) = (false, false);
        for ext in IMAGES.iter().chain(VIDEOS).filter(|ext| ours(ext)) {
            any = true;
            // An app is named only when its program id is saved too: that is what gets the type back.
            let name = reg::get_string(BEFORE, ext).filter(|a| !a.is_empty() && !a.eq_ignore_ascii_case("Pick an app"));
            let prog = reg::get_string(BEFORE, &format!("{ext}:progid")).filter(|p| !p.is_empty());
            match name.filter(|_| prog.is_some()) {
                Some(name) => {
                    apps.insert(name);
                }
                None => unnamed = true,
            }
        }
        if !any {
            return None;
        }
        Some(match (apps.is_empty(), unnamed) {
            (true, _) => "Pictures and videos use the Windows default apps.".into(),
            (false, false) => format!("Pictures and videos go back to your previous apps: {}.", apps.into_iter().collect::<Vec<_>>().join(", ")),
            (false, true) => format!("Pictures and videos go back to your previous apps ({}) or, where there is none, the Windows default.", apps.into_iter().collect::<Vec<_>>().join(", ")),
        })
    }

    fn register() -> bool {
        let exe = crate::install::Places::standard().exe();
        if !exe.is_file() {
            return false;
        }
        if !remember_defaults() {
            return false;
        }
        let command = format!("\"{}\" --view \"%1\"", exe.display());
        let files = format!(r"{CAP}\FileAssociations");
        let ok = reg::set_string(CLASS, "", NAME)
            && reg::set_string(&format!(r"{CLASS}\shell"), "", "open")
            && reg::set_string(&format!(r"{CLASS}\shell\open\command"), "", &command)
            && reg::set_string(CAP, "ApplicationName", NAME)
            && reg::set_string(
                CAP,
                "ApplicationDescription",
                "View pictures and play videos with Sharecrab",
            )
            && IMAGES.iter().chain(VIDEOS).all(|ext| {
                reg::set_string(&files, &format!(".{ext}"), ID)
                    && reg::set_string(&open_with(ext), ID, "")
            })
            && reg::set_string(REGISTERED, NAME, CAP);
        if !ok {
            unregister();
        } else {
            IMAGES.iter().chain(VIDEOS).for_each(|ext| claim_unchosen(ext));
        }
        refresh();
        ok
    }

    /// Gives a type that has Sharecrab as its default back: the choice is dropped, so Windows uses its own
    /// default, and the app that had it before (`prev`, a program id) when Windows can still open with it.
    fn fall_back(ext: &str, prev: Option<&str>) {
        let class = format!(r"Software\Classes\.{ext}");
        // What `claim_unchosen` set: gone first.
        let claimed = reg::get_string(&class, "").is_some_and(|v| v.eq_ignore_ascii_case(ID));
        if claimed {
            reg::delete(&class, "");
        }
        let chosen = ours(ext);
        if chosen {
            reg::delete_tree(&format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}\UserChoice"));
        }
        if !chosen && !claimed {
            return;
        }
        let Some(prev) = prev.filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case(ID)) else { return };
        if reg::get_string(&class, "").is_some_and(|v| !v.is_empty()) {
            return;
        }
        // Only an app that is still there gets it; else Windows' own default stays.
        if opens(prev) && reg::set_string(&class, "", prev) {
            refresh();
        }
    }

    /// A type nobody has chosen an app for (no choice of the user, no app of the user's own) gets Sharecrab.
    /// Not a choice that is made for the user: Windows keeps what the user chose, and so do we.
    fn claim_unchosen(ext: &str) {
        let choice = format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}\UserChoice");
        let class = format!(r"Software\Classes\.{ext}");
        if reg::get_string(&choice, "ProgId").is_none() && reg::get_string(&class, "").is_none_or(|v| v.is_empty()) {
            reg::set_string(&class, "", ID);
        }
    }

    #[cfg(test)]
    pub fn claim_unchosen_for_test(ext: &str) {
        claim_unchosen(ext)
    }

    #[cfg(test)]
    pub fn fall_back_for_test(ext: &str, prev: Option<&str>) {
        fall_back(ext, prev)
    }

    pub fn unregister() -> bool {
        for ext in IMAGES.iter().chain(VIDEOS) {
            fall_back(ext, reg::get_string(BEFORE, &format!("{ext}:progid")).as_deref());
        }
        if registered() {
            reg::delete(REGISTERED, NAME);
        }
        let mut removed = true;
        for ext in IMAGES.iter().chain(VIDEOS) {
            let key = open_with(ext);
            reg::delete(&key, ID);
            removed &= reg::get_string(&key, ID).is_none();
        }
        reg::delete_tree(CAP);
        reg::delete_tree(CLASS);
        refresh();
        removed
            && !registered()
            && reg::get_string(CLASS, "").is_none()
            && reg::get_string(CAP, "ApplicationName").is_none()
    }
}

pub(crate) mod setup {
    //! Interactive setup. Silent updates continue to use the same installation routines.
    use crate::{
        associations,
        install::{self, Mode, Options, Places, Updated},
        settings::Settings,
        takeover::Shows,
    };
    use crate::icons::{geo::Color32, lit, pal, set_colour_blind, set_gradients, set_theme, Turn};
    use crate::native::as_card;
    use crate::sys::cardpicture::UPDATE_CARD;
    use crate::sys::under::Under;
    use crate::sys::updatecard::{go, look, main_place, to_window};
    use crate::sys::shutter::{Running, Shutter, Told, Turned};
    use gpui::{div, prelude::*, px, App, Context, Window, WindowOptions};
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    enum Stage {
        Ask,
        Working,
        /// The shutter closes over the card and opens on Sharecrab.
        Shutter,
        Done(Result<Vec<String>, String>),
    }

    #[derive(Clone, Copy)]
    enum Action {
        Start,
        Close,
        Open,
        Startup,
        Print,
        Desktop,
        Updates,
        Viewer,
        Data,
    }

    /// Where everything on the card stands, from the same sizes the card is drawn with. The block of the
    /// wordmark, title, lines and buttons has as much space above its letters as below it.
    const TEXT_BODY: f32 = 14.0;
    const LINE_HEIGHT: f32 = 1.618;
    /// The buttons: the text and the space above and below it (py_2).
    const BUTTON_H: f32 = TEXT_BODY * LINE_HEIGHT + 16.0;
    /// The space from the title and its line to what stands under them, and between the lines.
    const BELOW_TITLE: f32 = 14.0;
    const BETWEEN_LINES: f32 = 4.0;
    /// The space left and right of the lines (and of the options).
    const SIDE: f32 = crate::icons::BANNER_SIDE;
    /// The space under the buttons and over the wordmark's letters on the card with options.
    const EDGE: f32 = 20.0;

    /// The title and the line under it.
    fn title_block() -> f32 {
        crate::icons::TITLE_SIZE * LINE_HEIGHT + crate::icons::TEXT_GAP + crate::icons::LINE_SIZE * LINE_HEIGHT
    }

    /// From the card's top to the bottom of the title and its line, when the wordmark is `mark_top` down.
    fn work_height(w: f32, h: f32) -> f32 {
        crate::icons::wordmark_height(w) + crate::icons::title_gap(h) + title_block()
    }

    /// The lines of what was done (`n` of them, 12 px each) and the buttons under them.
    fn done_height(w: f32, h: f32, n: usize) -> f32 {
        let lines = if n == 0 { 0.0 } else { n as f32 * crate::icons::NOTE_SIZE * LINE_HEIGHT + (n - 1) as f32 * BETWEEN_LINES };
        work_height(w, h) + BELOW_TITLE + lines + crate::icons::gap_above_buttons(w, h) + BUTTON_H
    }

    /// How many lines the line under the title takes.
    fn lines_of(line: &str, w: f32, window: &Window) -> usize {
        let run = gpui::TextRun { len: line.len(), font: gpui::font(crate::os::fonts::banner_font()), color: Default::default(), background_color: None, underline: None, strikethrough: None };
        let lines = window.text_system().shape_text(line.to_string().into(), px(crate::icons::LINE_SIZE), &[run], Some(px(crate::icons::line_room(w))), None).unwrap_or_default();
        lines.iter().map(|l| 1 + l.wrap_boundaries().len()).sum::<usize>().max(1)
    }

    /// Where the wordmark goes so that a block `block` high (from its top edge) stands in the middle of a card `h`
    /// high: the wordmark's letters are that far from the top as the block's bottom is from the bottom.
    fn centred_top(w: f32, h: f32, block: f32) -> f32 {
        (h - block - crate::icons::wordmark_room(w)) / 2.0
    }

    const UPDATER: &str = "Updater";

    /// What the window is called, in its title bar and on the card: the wordmark already shows the name.
    fn tool_name(installing: bool, had: Option<&str>) -> &'static str {
        if !installing {
            "Uninstaller"
        } else if had.is_some_and(|v| !v.is_empty() && v != crate::VERSION) {
            UPDATER
        } else {
            "Installer"
        }
    }

    /// The size inside Sharecrab's window.
    fn app_room() -> (f32, f32) {
        crate::titlebar::with_bar(crate::titlebar::ROOM, true)
    }

    /// The card's size: the uninstall card has less in it.
    fn card_size(installing: bool) -> (f32, f32) {
        (520.0, if installing { 500.0 } else { 450.0 })
    }

    fn card_window() -> WindowOptions {
        WindowOptions {
            show: false,
            focus: false,
            is_resizable: false,
            // (Another window can be the active one, and this one gets at most 30 pictures a second then otherwise.)
            inactive_frame_interval: None,
            ..Default::default()
        }
    }

    /// Seconds: from the options to the working card; the working card at least; fading in what's done; a
    /// title changing.
    const MOVE: f32 = 0.7;
    const HOLD: f32 = 1.8;
    const FADE: f32 = 0.4;
    const SWAP: f32 = 0.5;

    /// Smooth at both ends.
    fn ease(x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    }

    struct Setup {
        installing: bool,
        places: Places,
        had: Option<String>,
        options: Options,
        viewer: bool,
        remove_data: bool,
        stage: Stage,
        preview: bool,
        /// Where the window of the Sharecrab that is replaced was.
        was: Option<Vec<f32>>,
        restore: Option<String>,
        /// It closes what is open before it removes anything.
        closing: bool,
        /// How far the C on the card is, for the shutter.
        turn: Rc<Cell<Turn>>,
        /// The scale the card is drawn at, for the shutter.
        scale: f32,
        /// When the work began and when its end was shown.
        began: Option<Instant>,
        done_at: Option<Instant>,
        /// The title and line shown, and the ones before them while they change.
        text: (String, String),
        swap: Option<(Instant, (String, String))>,
        /// The preview of the whole way, from when it began.
        flow: Option<Instant>,
    }

    fn not_turned() -> Rc<Cell<Turn>> {
        Rc::new(Cell::new(Turn { at: 0.0, then: Instant::now() }))
    }

    impl Setup {
        fn new(mode: Mode, preview: bool) -> Self {
            let places = Places::standard();
            let installing = matches!(mode, Mode::Install);
            let had = installing
                .then(|| install::installed_version(&places))
                .flatten();
            let options = Options::current(&places);
            let settings = Settings::load();
            set_colour_blind(settings.colour_blind);
            set_theme(settings.dark_theme);
            set_gradients(settings.gradients);
            Self {
                installing,
                places,
                had,
                options,
                viewer: settings.internal_viewer || associations::registered(),
                remove_data: false,
                stage: match std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() {
                    Ok("installing") if preview => Stage::Working,
                    Ok("installed") if preview => Stage::Done(Ok(vec![r"Installed in C:\Programs\Sharecrab".into()])),
                    Ok("uninstall-blocked") if preview => Stage::Done(Err(install::stopped("The editor is still running"))),
                    Ok("uninstalled") if preview => Stage::Done(Ok(vec![
                        "Startup and Print Screen settings restored. Viewer registration removed.".into(),
                        "Previous desktop and Start menu shortcuts restored".into(),
                        "Removed from Settings › Apps".into(),
                        r"Program removed from C:\Users\me\AppData\Local\Programs\Sharecrab".into(),
                        r"Settings, history, pictures and recordings kept in C:\Users\me\Documents\Sharecrab".into(),
                    ])),
                    _ => Stage::Ask,
                },
                closing: false,
                turn: not_turned(),
                scale: 1.0,
                began: None,
                done_at: None,
                text: Default::default(),
                swap: None,
                flow: (preview && std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("setup-flow")).then(Instant::now),
                preview,
                was: None,
                restore: if !installing && associations::registered() {
                    associations::restore_guide()
                } else {
                    None
                },
            }
        }

        fn start(&mut self, hwnd: isize, cx: &mut Context<Self>) {
            // (The uninstaller also starts again after something was in its way.)
            let again = !self.installing && matches!(self.stage, Stage::Done(Err(_)));
            if !(again || matches!(self.stage, Stage::Ask)) || self.preview {
                return;
            }
            self.done_at = None;
            // (Only after it said what is open.)
            self.closing = matches!(&self.stage, Stage::Done(Err(e)) if e.contains('\n'));
            let close = self.closing;
            self.stage = Stage::Working;
            self.began = Some(Instant::now());
            let (installing, places, options, remove, viewer) = (
                self.installing,
                self.places.clone(),
                self.options,
                self.remove_data,
                self.viewer,
            );
            if installing {
                cx.background_spawn(async { crate::sys::shutter::prepare() }).detach();
                // (Before the install closes it.)
                self.was = install::open_window(&self.places.exe()).and_then(crate::native::place_of);
            }
            let was = self.was.clone();
            let work = cx.background_spawn(async move {
                if !installing { return install::uninstall_asked(&places, remove, close); }
                let me = std::env::current_exe().map_err(|e| e.to_string())?;
                install::install(&places, &options, &me)?;
                let guide = if !viewer && associations::registered() { associations::restore_guide() } else { None };
                let mut settings = Settings::load();
                if (viewer && associations::needs_upgrade()) || (!viewer && associations::registered()) {
                    if !associations::configure_installed(viewer) {
                        settings.internal_viewer = associations::registered();
                        settings.save();
                        return Err("Sharecrab was installed. Windows could not change the viewer registration. Try the viewer switch in Settings.".into());
                    }
                }
                settings.internal_viewer = viewer;
                settings.save();
                let mut lines = vec![format!("Installed in {}", places.dir.display())];
                lines.extend(guide);
                Ok(lines)
            });
            cx.spawn(async move |this, cx| {
                if let Some(goal) = was.and_then(|was| to_window(hwnd, card_size(true), &was)) {
                    crate::faults::background(cx.background_executor(), crate::faults::Code::Background, move || go(hwnd, &goal)).await;
                }
                let result = work.await;
                let shutter = this.update(cx, |view, _| view.has_shutter(&result)).unwrap_or(false);
                if shutter && Self::shutter(&this, hwnd, cx).await {
                    return cx.update(|cx| cx.quit());
                }
                let _ = this.update(cx, |view, cx| {
                    view.stage = Stage::Done(result);
                    cx.notify();
                });
            })
            .detach();
        }

        /// The card has nothing more to say than where Sharecrab is.
        fn has_shutter(&self, result: &Result<Vec<String>, String>) -> bool {
            self.installing && result.as_ref().is_ok_and(|lines| lines.len() == 1)
        }

        /// The shutter goes from the turning C to Sharecrab. False: Sharecrab didn't come up.
        async fn shutter(this: &gpui::WeakEntity<Self>, hwnd: isize, cx: &mut gpui::AsyncApp) -> bool {
            // (The working card is there a while, however fast the work is.)
            let Ok((early, exe)) = this.update(cx, |view, cx| {
                view.stage = Stage::Shutter;
                cx.notify();
                (HOLD - view.began.map_or(0.0, |b| b.elapsed().as_secs_f32()), view.places.exe())
            }) else {
                return false;
            };
            cx.background_executor().timer(std::time::Duration::from_secs_f32(early.max(0.0))).await;
            let Ok((turn, scale, was)) = this.update(cx, |view, _| (view.turn.get(), view.scale, view.was.clone())) else { return false };
            let (w, h) = card_size(true);
            let (at, half) = crate::icons::banner_c(w, centred_top(w, h, work_height(w, h)));
            let Some(shutter) = Shutter::over(hwnd, Turned { scale, at, half, turn }, app_room(), was.as_deref()) else { return false };
            cx.background_executor().spawn(async move { shutter.play_and_start(&exe) }).await
        }

        fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
            use Action::*;
            if self.preview || matches!(self.stage, Stage::Working | Stage::Shutter) {
                return;
            }
            match action {
                Close => window.remove_window(),
                Start => self.start(crate::sys::window::hwnd_of(window), cx),
                Open => match std::process::Command::new(self.places.exe())
                    .args(self.was.as_deref().and_then(Under::no_shutter).iter().flat_map(Under::arguments))
                    .current_dir(&self.places.dir)
                    .spawn()
                {
                    Ok(_) => window.remove_window(),
                    Err(e) => self.stage = Stage::Done(Err(format!("Could not start Sharecrab. {e}"))),
                },
                Startup => self.options.autostart ^= true,
                Print => self.options.print_screen ^= true,
                Desktop => self.options.desktop ^= true,
                Updates => self.options.auto_update ^= true,
                Viewer => self.viewer ^= true,
                Data => self.remove_data ^= true,
            }
            cx.notify();
        }

        fn button(
            &self,
            label: &'static str,
            action: Action,
            cx: &Context<Self>,
        ) -> impl IntoElement + use<> {
            let primary = matches!(action, Action::Start | Action::Open);
            let danger = primary && !self.installing;
            // The card is dark in every theme.
            let p = pal();
            let (bg, fg) = if danger {
                (Color32::from_rgb(0xb5, 0x36, 0x42), Color32::WHITE)
            } else if primary {
                (p.accent, p.on_accent())
            } else {
                (Color32::from_rgba_unmultiplied(255, 255, 255, 26), Color32::from_rgb(0xee, 0xf2, 0xf8))
            };
            let hover = if primary { lit(bg, fg) } else { Color32::from_rgba_unmultiplied(255, 255, 255, 46) };
            div()
                .id(label)
                .block_mouse_except_scroll()
                .cursor_pointer()
                .px_4()
                .py_2()
                .rounded_md()
                .bg(bg)
                .text_color(fg)
                .hover(move |s| s.bg(hover))
                .child(label)
                .on_click(cx.listener(move |view, _, w, cx| view.act(action, w, cx)))
        }

        fn choice(
            &self,
            label: gpui::SharedString,
            on: bool,
            action: Action,
            cx: &Context<Self>,
        ) -> impl IntoElement + use<> {
            let p = pal();
            let (tile, tile_hover) = (Color32::from_rgba_unmultiplied(255, 255, 255, 14), Color32::from_rgba_unmultiplied(255, 255, 255, 30));
            div()
                .id(label.clone())
                .block_mouse_except_scroll()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .px_3()
                .py(px(6.))
                .rounded_md()
                .text_color(gpui::rgb(0xeef2f8))
                .bg(tile)
                .hover(move |s| s.bg(tile_hover))
                .child(label)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .w(px(36.))
                        .h(px(20.))
                        .px(px(3.))
                        .rounded_full()
                        .bg(if on { p.accent } else { Color32::from_rgb(0x5a, 0x64, 0x78) })
                        .when(on, |d| d.justify_end())
                        .child(div().size(px(14.)).rounded_full().bg(p.on_accent())),
                )
                .on_click(cx.listener(move |view, _, w, cx| view.act(action, w, cx)))
        }
    }

    impl Render for Setup {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            use Action::*;
            let hwnd = crate::sys::window::hwnd_of(window);
            self.scale = window.scale_factor();
            // The preview of the whole way: the options, then the work, then done (nothing is installed).
            if let Some(flow) = self.flow {
                let e = flow.elapsed().as_secs_f32();
                if e > 1.5 && matches!(self.stage, Stage::Ask) {
                    self.stage = Stage::Working;
                    self.began = Some(Instant::now());
                }
                if e > 4.5 && matches!(self.stage, Stage::Working) {
                    self.stage = Stage::Done(Ok(vec![r"Installed in C:\Programs\Sharecrab".into()]));
                }
                if e < 4.5 {
                    window.request_animation_frame();
                }
            }
            let since = self.began.map(|b| b.elapsed().as_secs_f32());
            // The working card is shown a while, however fast the work is.
            let holding = matches!(self.stage, Stage::Done(_)) && since.is_some_and(|s| s < HOLD);
            let asking = matches!(self.stage, Stage::Ask);
            let done = matches!(self.stage, Stage::Done(_)) && !holding;
            if done && self.done_at.is_none() {
                self.done_at = Some(Instant::now());
            }
            let moved = if asking { 0.0 } else { since.map_or(1.0, |s| ease(s / MOVE)) };
            let after = self.done_at.map_or(0.0, |d| ease(d.elapsed().as_secs_f32() / FADE));
            if holding || since.is_some_and(|s| s < MOVE) || self.done_at.is_some_and(|d| d.elapsed().as_secs_f32() < FADE) {
                window.request_animation_frame();
            }
            let updating = self.had.as_deref().is_some_and(|v| !v.is_empty() && v != crate::VERSION);
            let verb = if !self.installing {
                "Uninstall"
            } else if updating {
                "Update"
            } else if self.had.is_some() {
                "Reinstall"
            } else {
                "Install"
            };
            let kept = "Your pictures and recordings are kept.";
            let (title, line): (String, String) = match &self.stage {
                Stage::Ask if self.installing => (
                    // The wordmark above already says the name.
                    tool_name(true, self.had.as_deref()).to_string(),
                    match &self.had {
                        Some(v) if crate::updates::newer(v, crate::VERSION) => format!("This replaces newer version {v} with {}.", crate::VERSION),
                        Some(v) if updating => format!("From {v} to {}. Your settings and captures are kept.", crate::VERSION),
                        Some(_) => "This version is already installed. Your captures are kept.".into(),
                        None => "For your Windows account. No administrator rights needed.".into(),
                    },
                ),
                Stage::Ask => (tool_name(false, None).into(), kept.into()),
                _ if !done && self.installing => (if updating { "Updating" } else { "Installing" }.into(), "Setting things up\u{2026}".into()),
                _ if !done && self.closing => ("Closing Sharecrab".into(), "Then it's removed.".into()),
                _ if !done => ("Removing".into(), kept.into()),
                Stage::Done(Ok(_)) if self.installing => ("Installed".into(), "Everything is ready.".into()),
                Stage::Done(Ok(_)) => ("Removed".into(), "Your pictures and recordings were kept.".into()),
                Stage::Done(Err(e)) => match e.split_once('\n') {
                    Some((open, does)) => (open.into(), does.into()),
                    None => (if self.installing { "Setup needs attention" } else { "Not removed yet" }.into(), e.clone()),
                },
                _ => Default::default(),
            };
            // A new title fades in where the old one fades out.
            let now = (title, line);
            if self.text.0.is_empty() {
                self.text = now.clone();
            } else if self.text != now {
                self.swap = Some((Instant::now(), std::mem::replace(&mut self.text, now.clone())));
            }
            let ((title, line), text_shown) = match &self.swap {
                Some((at, old)) if at.elapsed().as_secs_f32() < SWAP => {
                    window.request_animation_frame();
                    let e = at.elapsed().as_secs_f32() / SWAP;
                    if e < 0.5 { (old.clone(), ease(1.0 - 2.0 * e)) } else { (now, ease(2.0 * e - 1.0)) }
                }
                _ => (now, 1.0),
            };
            // The wordmark glides from the top (over the options) to the middle.
            let (w, h) = card_size(self.installing);
            let n = match &self.stage {
                Stage::Done(Ok(lines)) => lines.len(),
                _ => 0,
            };
            // Working: the wordmark with the title in the middle. Done: all of it, with the lines and buttons.
            // (What went wrong can take several lines, and the buttons go below them.)
            let more = (lines_of(&self.text.1, w, window) - 1) as f32 * crate::icons::LINE_SIZE * LINE_HEIGHT;
            let work_top = centred_top(w, h, work_height(w, h));
            let done_top = centred_top(w, h, done_height(w, h, n) + more);
            let (ask_top, work_top) = (EDGE - crate::icons::wordmark_room(w), work_top + (done_top - work_top) * after);
            let mark_top = ask_top + (work_top - ask_top) * moved;
            let below = mark_top + work_height(w, h) + more + BELOW_TITLE;
            let weak = gpui::rgb(0xaebbd4);
            let mut card = crate::icons::banner(
                crate::icons::Banner {
                    key: "setup-banner",
                    width: w,
                    height: h,
                    mark_top: Some(mark_top),
                    title: Some(&title),
                    line: Some(line),
                    text_shown,
                    busy: !asking,
                    done,
                    turn: Some(self.turn.clone()),
                    waves: 0.5 + 0.5 * moved,
                    ..Default::default()
                },
                window,
                cx,
            )
            .text_size(px(14.))
            .font_family("Segoe UI")
            .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| crate::native::drag_card(hwnd, (w, h), cx));
            // The options, until they've faded out.
            let options_shown = if asking { 1.0 } else { 1.0 - since.map_or(1.0, |s| ease(s / (MOVE * 0.5))) };
            if options_shown > 0.0 {
                let mut list = div().absolute().top(px(below)).left(px(SIDE)).right(px(SIDE)).flex().flex_col().gap(px(6.)).opacity(options_shown);
                if self.installing {
                    let updates = format!("{}: {}", crate::sys::Depends::UpdateFound.name(), crate::settings::UPDATE_WHEN[3]);
                    list = list
                        .child(self.choice(crate::sys::words::STARTS.into(), self.options.autostart, Startup, cx))
                        .child(self.choice(crate::sys::words::PRINT_SCREEN.into(), self.options.print_screen, Print, cx))
                        .child(self.choice("Add a desktop shortcut".into(), self.options.desktop, Desktop, cx))
                        .child(self.choice(updates.into(), self.options.auto_update, Updates, cx))
                        .child(self.choice(crate::settings::USE_VIEWER.into(), self.viewer, Viewer, cx));
                } else {
                    list = list.child(div().text_color(weak).child("Sharecrab removes its shortcuts and viewer registration and restores your saved Windows settings."));
                    if let Some(back) = self.restore.clone() {
                        list = list.child(div().text_color(weak).child(back));
                    }
                    list = list.child(self.choice("Remove settings, history, logs and model".into(), self.remove_data, Data, cx));
                }
                card = card.child(list);
            }
            // What was done, and the way on, fade in at the end.
            // The buttons of the options card stand in the middle, as those of the done card do.
            let mut actions = div().absolute().bottom(px(EDGE)).left_0().right_0().flex().justify_center().gap_2();
            match &self.stage {
                Stage::Ask => actions = actions.opacity(options_shown).child(self.button("Cancel", Close, cx)).child(self.button(verb, Start, cx)),
                Stage::Done(result) if done => {
                    {
                        let lines = match result {
                            Ok(lines) => lines.as_slice(),
                            Err(_) => &[],
                        };
                        // The lines, then the buttons in the middle under them, as far from the last line
                        // as the title is from the wordmark (icons::gap_above_buttons works that out from the same value).
                        let mut buttons = div().flex().justify_center().gap_2().h(px(BUTTON_H));
                        // (Clickable once they can be seen.)
                        if after > 0.3 {
                            buttons = buttons.child(self.button("Close", Close, cx));
                            // (After a first installation that failed there is nothing to open.)
                            if self.installing && (result.is_ok() || self.places.exe().is_file()) {
                                buttons = buttons.child(self.button("Open Sharecrab", Open, cx));
                            } else if let (false, Err(e)) = (self.installing, result) {
                                buttons = buttons.child(self.button(if e.contains('\n') { "Close and remove" } else { "Try again" }, Start, cx));
                            }
                        }
                        card = card.child(
                            div()
                                .absolute()
                                .top(px(below))
                                .left(px(SIDE))
                                .right(px(SIDE))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(crate::icons::gap_above_buttons(w, h)))
                                .opacity(after)
                                .child(div().flex().flex_col().items_center().gap(px(BETWEEN_LINES)).text_size(px(crate::icons::NOTE_SIZE)).text_color(weak).children(lines.iter().map(|l| div().text_center().child(l.clone()))))
                                .child(buttons),
                        );
                    }
                }
                _ => {}
            }
            card.child(actions)
        }
    }

    pub fn run(mode: Mode, shot: Option<PathBuf>) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        crate::sys::run(move |cx: &mut App| {
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let card = card_size(matches!(mode, Mode::Install));
            let preview = shot.is_some();
            let made = cx.open_window(card_window(), move |window, cx| {
                let setup = Setup::new(mode, preview);
                crate::sys::window::style_title_bar(crate::sys::window::hwnd_of(window), pal().dark);
                window.set_window_title(tool_name(setup.installing, setup.had.as_deref()));
                let view = cx.new(|_| setup);
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    weak.upgrade()
                        .is_none_or(|v| !matches!(v.read(cx).stage, Stage::Working | Stage::Shutter))
                });
                if let Some(path) = shot {
                    let hwnd =
                        HasWindowHandle::window_handle(window)
                            .ok()
                            .and_then(|h| match h.as_raw() {
                                RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
                                _ => None,
                            });
                    cx.spawn(async move |cx| {
                        // (The preview of the whole way is shot to its end.)
                        let flow = std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("setup-flow");
                        cx.background_executor().timer(std::time::Duration::from_millis(if flow { 15000 } else { 600 })).await;
                        if let Some(handle) = hwnd {
                            let h = handle as *mut std::ffi::c_void;
                            if let Some(img) = crate::capture::window_rect(h)
                                .and_then(|r| crate::capture::print_window(h, r, false))
                            {
                                let _ = img.save(path);
                            }
                        }
                        cx.update(|cx| cx.quit());
                    })
                    .detach();
                }
                view
            });
            cx.spawn(async move |cx| {
                let err = match made.await {
                    Ok(made) => {
                        if let Ok(hwnd) = made.update(cx, |_, window, _| crate::sys::window::hwnd_of(window)) {
                            as_card(hwnd, card, None);
                            show(hwnd, preview);
                        }
                        return;
                    }
                    Err(err) => err,
                };
                let msg = format!("Could not open Sharecrab setup. {err}\0")
                    .encode_utf16()
                    .collect::<Vec<_>>();
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                        std::ptr::null_mut(),
                        msg.as_ptr(),
                        std::ptr::null(),
                        0x10,
                    );
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }

    /// Show a window that was opened hidden. `aside`: what is in use stays so (for a picture of it).
    fn show(hwnd: isize, aside: bool) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOW, SW_SHOWNOACTIVATE};
        unsafe { ShowWindow(hwnd as _, if aside { SW_SHOWNOACTIVATE } else { SW_SHOW }) };
    }

    /// How long the card says why nothing was installed.
    const FAILED_HOLD: std::time::Duration = std::time::Duration::from_secs(6);

    /// How long the update waits at most for the card to say whether the shutter comes.
    const ASKED: Duration = Duration::from_secs(1);

    /// The update. It tells the card how far it is.
    type Work = Box<dyn FnOnce(ToCard) -> Updated + Send>;

    /// From the update, on its own thread, to its card.
    pub struct ToCard {
        /// The new Sharecrab starts now: the card answers with what else to start it with.
        starts: async_channel::Sender<mpsc::SyncSender<Vec<String>>>,
        app: mpsc::Sender<Told>,
        up: async_channel::Sender<()>,
    }

    impl Shows for ToCard {
        fn starts(&mut self) -> Vec<String> {
            let (answer, answered) = mpsc::sync_channel(0);
            let _ = self.starts.try_send(answer);
            answered.recv_timeout(ASKED).unwrap_or_default()
        }

        fn started(&mut self, process: u32) {
            let _ = self.app.send(Told::Runs(Running::Watched(process)));
        }

        fn up(&mut self) {
            let _ = self.up.try_send(());
        }

        fn failed(&mut self) {
            let _ = self.app.send(Told::Gone);
        }
    }

    /// The card while a downloaded update installs, after "Install now".
    struct UpdateCard {
        version: String,
        /// Where Sharecrab's window was.
        was: Option<Vec<f32>>,
        /// Why nothing was installed.
        failed: Option<String>,
        /// When the C and the waves of the card that Sharecrab showed began to move.
        began: Option<[Instant; 2]>,
        /// How far the C on the card is, and the scale the card is drawn at, for the shutter.
        turn: Rc<Cell<Turn>>,
        scale: f32,
    }

    impl UpdateCard {
        /// The shutter over this card, to where Sharecrab's window was.
        fn shutter(&self, hwnd: isize) -> Option<Shutter> {
            let (at, half) = crate::icons::banner_c(UPDATE_CARD.0, crate::icons::titled_top(UPDATE_CARD.1));
            let c = Turned { scale: self.scale, at, half, turn: self.turn.get() };
            Shutter::over(hwnd, c, app_room(), self.was.as_deref())
        }

        /// The card is on the screen (over the one Sharecrab showed): the update may close that copy now.
        /// `goes`: the card's way to its place.
        fn start(&mut self, work: Work, hwnd: isize, goes: impl FnOnce() + Send + 'static, cx: &mut Context<Self>) {
            let gone = crate::faults::background(cx.background_executor(), crate::faults::Code::Background, goes);
            cx.background_spawn(async { crate::sys::shutter::prepare() }).detach();
            let ((starts, starting), (app, told), (up, there)) = (async_channel::bounded(1), mpsc::channel(), async_channel::bounded(1));
            let done = cx.background_spawn(async move { work(ToCard { starts, app, up }) });
            cx.spawn(async move |this, cx| {
                // (It fails when the update ends before.)
                if let Ok(answer) = starting.recv().await {
                    gone.await;
                    let shutter = this.update(cx, |card, _| card.shutter(hwnd)).ok().flatten();
                    let more = shutter.as_ref().map_or_else(Vec::new, |s| s.arguments().to_vec());
                    // (Asked too long ago, it started without the shutter.)
                    let heard = answer.send(more).is_ok();
                    let shutter = shutter.filter(|_| heard);
                    let played = match shutter {
                        Some(shutter) => cx.background_executor().spawn(async move { shutter.play(told) }).await,
                        None => false,
                    };
                    // The new Sharecrab's window takes the card's place at once; what's left to do is unseen.
                    if !played && there.recv().await.is_ok() {
                        // (It's up before its window shows, and it may hang there. The card stays until then.)
                        let exe = Places::standard().exe();
                        while !done.is_ready() && crate::install::open_window(&exe).is_none() {
                            cx.background_executor().timer(Duration::from_millis(30)).await;
                        }
                        crate::sys::window::hide(hwnd);
                    }
                }
                if let Updated::Not(e) = done.await {
                    let _ = this.update(cx, |card, cx| {
                        card.failed = Some(e);
                        cx.notify();
                    });
                    cx.background_executor().timer(FAILED_HOLD).await;
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
    }

    impl Render for UpdateCard {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let hwnd = crate::sys::window::hwnd_of(window);
            self.scale = window.scale_factor();
            let (title, line) = match &self.failed {
                None => ("Update in progress", format!("Installing {}\u{2026}", self.version)),
                Some(e) => ("The update needs attention", e.clone()),
            };
            let room = window.viewport_size();
            crate::icons::banner(
                crate::icons::Banner {
                    key: "update-banner",
                    width: f32::from(room.width),
                    height: f32::from(room.height),
                    title: Some(title),
                    line: Some(line),
                    progress: Some(1.0),
                    done: self.failed.is_some(),
                    began: self.began,
                    turn: Some(self.turn.clone()),
                    ..Default::default()
                },
                window,
                cx,
            )
            .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| crate::native::drag_card(hwnd, UPDATE_CARD, cx))
        }
    }

    /// Do a downloaded update (`work`) on a card. `shot`: a picture of the card instead (nothing is installed).
    pub fn run_update(version: String, work: impl FnOnce(ToCard) -> Updated + Send + 'static, shot: Option<PathBuf>) {
        crate::sys::run(move |cx: &mut App| {
            let settings = Settings::load();
            set_colour_blind(settings.colour_blind);
            set_theme(settings.dark_theme);
            set_gradients(settings.gradients);
            let preview = shot.is_some();
            let exe = Places::standard().exe();
            let was = main_place(&exe).or(settings.after_update_window);
            let looked = (!preview).then(|| look(exe));
            let before = was.clone();
            let made = cx.open_window(card_window(), move |window, cx| {
                crate::sys::window::style_title_bar(crate::sys::window::hwnd_of(window), pal().dark);
                window.set_window_title(UPDATER);
                if let Some(path) = shot {
                    let hwnd = crate::sys::window::hwnd_of(window);
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                        let h = hwnd as *mut std::ffi::c_void;
                        if let Some(img) = crate::capture::window_rect(h).and_then(|r| crate::capture::print_window(h, r, false)) {
                            let _ = img.save(path);
                        }
                        cx.update(|cx| cx.quit());
                    })
                    .detach();
                }
                let card = cx.new(|_| UpdateCard { version, was: before, failed: None, began: None, turn: not_turned(), scale: window.scale_factor() });
                let weak = card.downgrade();
                // Closed, as with Alt+F4: not while it installs.
                window.on_window_should_close(cx, move |_, cx| weak.update(cx, |card, _| card.failed.is_some()).unwrap_or(true));
                card
            });
            cx.spawn(async move |cx| {
                let shown = made.await.and_then(|card| {
                    let before = looked.and_then(|looked| looked());
                    let hwnd = card.update(cx, |card, window, _| {
                        card.began = before.and_then(|b| b.began);
                        crate::sys::window::hwnd_of(window)
                    })?;
                    as_card(hwnd, UPDATE_CARD, was.as_deref());
                    let goal = before.and_then(|b| b.cover(hwnd, was.as_deref()));
                    show(hwnd, preview);
                    let goes = move || {
                        if let Some(before) = before {
                            before.hide(hwnd);
                        }
                        if let Some(goal) = goal {
                            go(hwnd, &goal);
                        }
                    };
                    Ok((card, hwnd, goes))
                });
                match shown {
                    _ if preview => {}
                    Ok((card, hwnd, goes)) => drop(card.update(cx, |card, _, cx| card.start(Box::new(work), hwnd, goes, cx))),
                    // No card: the update is done all the same.
                    Err(_) => {
                        let (starts, app, up) = (async_channel::bounded(1).0, mpsc::channel().0, async_channel::bounded(1).0);
                        work(ToCard { starts, app, up });
                        cx.update(|cx| cx.quit());
                    }
                }
            })
            .detach();
        });
    }

    /// On every screen of the card, what stands on it has as much space above as below, and as much left as right.
    #[cfg(test)]
    mod layout {
        use super::*;

        /// The window and its card are named by what they do, not by the program.
        #[test]
        fn the_window_is_named_by_its_job() {
            assert_eq!(tool_name(true, None), "Installer");
            assert_eq!(tool_name(true, Some(crate::VERSION)), "Installer");
            assert_eq!(tool_name(true, Some("0.0.1")), "Updater");
            assert_eq!(tool_name(false, Some("0.0.1")), "Uninstaller");
        }

        /// The whole card, with its buttons, is on every screen, and as large as anywhere where there is room.
        #[test]
        fn the_card_fits_every_screen() {
            for size in [card_size(true), card_size(false), UPDATE_CARD] {
                for (wide, high) in [(640, 432), (800, 552), (1024, 720), (1280, 672), (1366, 720), (672, 1280), (1920, 1032), (3840, 2112)] {
                    for dpi in (96..=480).step_by(6) {
                        let drawn = crate::native::scale_in(dpi, size, (wide, high));
                        let long = |points: f32, dpi: u32| (points * dpi as f32 / 96.0).round() as i32;
                        assert!(long(size.0, drawn) <= wide && long(size.1, drawn) <= high, "{size:?} on {wide}x{high} at {dpi}: {drawn}");
                        let room = long(size.0, dpi) <= wide && long(size.1, dpi) <= high;
                        assert!(drawn == dpi || !room, "{size:?} on {wide}x{high} at {dpi}: {drawn}, needlessly small");
                    }
                }
            }
        }

        #[test]
        fn the_card_is_centred() {
            for installing in [true, false] {
                let (w, h) = card_size(installing);
                let room = crate::icons::wordmark_room(w);
                // Working, and done with any number of lines (the buttons are the last of the block).
                let blocks = std::iter::once(work_height(w, h)).chain((0..=8).map(|n| done_height(w, h, n)));
                for block in blocks {
                    let top = centred_top(w, h, block);
                    let space_above = top + room;
                    let space_below = h - (top + block);
                    assert!((space_above - space_below).abs() < 0.001, "{installing} {block}: {space_above} {space_below}");
                    assert!(space_above > 0.0);
                }
                // Left and right: the lines and options use SIDE on both sides, and the buttons stand in the middle.
                assert!(2.0 * SIDE < w);
            }
        }
    }
}
