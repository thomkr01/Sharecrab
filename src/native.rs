//! The background helper thread (Windows): global hotkeys, the tray icon, the region picker
//! and running captures. It works even while the main window is hidden.

use crate::capture::{self, Rect};
use crate::naming::NameInfo;
use crate::settings::Action;
use crate::tasks::{self, Event, Shared};
use image::RgbaImage;
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const WM_RUN: u32 = WM_APP + 1;
pub const WM_RELOAD_HOTKEYS: u32 = WM_APP + 2;
pub const WM_SHOW_MAIN: u32 = WM_APP + 3;
pub const WM_QUIT_HOST: u32 = WM_APP + 4;
pub const WM_RUN_WINDOW: u32 = WM_APP + 5;
/// Asked from outside (the installer): quit as if Exit was chosen.
pub const WM_EXIT_APP: u32 = WM_APP + 6;
/// A hotkey seen in a key press Windows reported (its row + 1 in wparam): games that read the
/// keyboard themselves can keep Windows' own hotkeys from ever arriving.
pub const WM_KEY_COMBO: u32 = WM_APP + 7;
/// Listen for key presses (raw input) again, once the window system runs.
pub const WM_LISTEN_KEYS: u32 = WM_APP + 8;
/// The key helper has started and listens (see adminkeys).
pub const WM_KEY_HELPER_UP: u32 = WM_APP + 9;

/// Replay was switched, or its microphone.
const WM_REPLAY: u32 = WM_APP + 10;
/// The tray icon's picture or tip has changed.
const WM_RENEW_TRAY: u32 = WM_APP + 11;

/// Ask a running Sharecrab to quit (it finishes recordings first).
pub fn ask_to_exit() {
    unsafe {
        let class = wide(HOST_CLASS);
        let h = FindWindowW(class.as_ptr(), null());
        if !h.is_null() {
            PostMessageW(h, WM_EXIT_APP, 0, 0);
        }
    }
}

/// What `WM_EXIT_APP` asks (its wparam): 0, end now, with everything saved.
const ASK: usize = 1;
const RECORDS: usize = 2;
/// These two answer how it was at the last such question, and have the window look again.
const LEAVING: usize = 3;
const WAITS: usize = 4;
/// Exit was asked for and still goes on: a question is open, or work is being finished.
pub static ON_THE_WAY_OUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Something in the main window would be lost: a capture that isn't saved, or a ShareX setup on its way in.
pub static SOMETHING_WAITS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Asks the running Sharecrab when it's one of these programs. None: it's none of them, or it doesn't answer.
fn ask_running(what: usize, of: &[u32]) -> Option<bool> {
    unsafe {
        let h = FindWindowW(wide(HOST_CLASS).as_ptr(), null());
        let mut pid = 0;
        GetWindowThreadProcessId(h, &mut pid);
        let mut says = 0;
        (!h.is_null() && of.contains(&pid) && SendMessageTimeoutW(h, WM_EXIT_APP, what, 0, SMTO_ABORTIFHUNG, 2000, &mut says) != 0).then_some(says == 1)
    }
}

/// Exit as from the menu, with the questions about pictures that aren't saved. Whether it was asked.
pub fn exit_with_questions(of: &[u32]) -> bool {
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    ask_running(ASK, of).is_some()
}

/// That Exit still goes on (as it was at the last call).
pub fn still_leaving(of: &[u32]) -> Option<bool> {
    ask_running(LEAVING, of)
}

pub fn records(of: &[u32]) -> bool {
    ask_running(RECORDS, of) == Some(true)
}

/// Something in its main window waits for an answer. None: it can't be asked, also when it's ending.
pub fn waits(of: &[u32]) -> Option<bool> {
    ask_running(WAITS, of)?;
    std::thread::sleep(std::time::Duration::from_millis(250));
    ask_running(WAITS, of)
}

/// Marks the message that carries a picture's path to the running Sharecrab.
const EDIT_FILE: usize = 0x5343_4544;
/// And the message with the file type the video editor saved in, for the settings.
const EDITOR_FORMAT: usize = 0x5343_5646;

/// Open a picture in the running Sharecrab's editor. False when none is running.
pub fn edit_in_running(p: &std::path::Path) -> bool {
    let path = std::path::absolute(p).unwrap_or_else(|_| p.into());
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    send_running(EDIT_FILE, path.as_os_str())
}

/// Have the running Sharecrab keep this in its settings. False when none is running.
pub fn format_to_running(name: &str) -> bool {
    send_running(EDITOR_FORMAT, name.as_ref())
}

/// Hand a text to the running Sharecrab. Whether it took it.
fn send_running(what: usize, text: &std::ffi::OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    let text: Vec<u16> = text.encode_wide().collect();
    unsafe {
        let h = FindWindowW(wide(HOST_CLASS).as_ptr(), null());
        if h.is_null() {
            return false;
        }
        let data = COPYDATASTRUCT { dwData: what, cbData: (text.len() * 2) as u32, lpData: text.as_ptr() as *mut _ };
        let mut taken = 0;
        SendMessageTimeoutW(h, WM_COPYDATA, 0, &data as *const _ as LPARAM, SMTO_ABORTIFHUNG, 5000, &mut taken) != 0 && taken == 1
    }
}
const AUTO_TIMER: usize = 77;
/// Ticks while recording (or counting down to it): the bar's time, the fixed length, the start.
const REC_TIMER: usize = 78;
/// A capture's delay is over.
const DELAY_TIMER: usize = 79;
/// While replay is on: look every second if it does what the settings want, and what it does.
const REPLAY_TIMER: usize = 80;
static AUTO_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Sharecrab's tray menu is open; a hotkey pressed meanwhile waits until it has closed.
static IN_TRAY_MENU: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PENDING_HOTKEY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// The hotkeys Windows took for Sharecrab, to know them in reported key presses: (row, key,
/// modifier bits).
static COMBOS: std::sync::Mutex<Vec<(usize, u32, u8)>> = std::sync::Mutex::new(Vec::new());
const M_CTRL: u8 = 1;
const M_ALT: u8 = 2;
const M_SHIFT: u8 = 4;
const M_WIN: u8 = 8;

/// Capture one particular window (picked from the list in the Capture menu).
pub fn run_window(hwnd: isize) {
    let h = HOST_HWND.load(Ordering::SeqCst);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_RUN_WINDOW, hwnd as usize, 0) };
    }
}

pub fn auto_capture_on() -> bool {
    AUTO_ON.load(Ordering::SeqCst)
}
const WM_TRAY: u32 = WM_APP + 100;
// The test build has its own, so it runs beside the installed Sharecrab without waking or closing it.
/// The helper window's name: the test build's, then the released one's.
const HOST_CLASSES: [&str; 2] = ["SharecrabDevHost", "SharecrabHost"];
const HOST_CLASS: &str = HOST_CLASSES[if cfg!(debug_assertions) { 0 } else { 1 }];
const REGION_CLASS: &str = "SharecrabRegion";

static HOST_HWND: AtomicIsize = AtomicIsize::new(0);
/// Sharecrab's main window, once it exists (the helper starts before it, so hotkeys and the
/// tray work right away while Windows is still busy starting graphics after sign-in).
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

pub fn set_main_window(hwnd: isize) {
    MAIN_HWND.store(hwnd, Ordering::SeqCst);
}

/// Sharecrab's window is open (not in the tray), or is within 5 seconds: it was just started.
pub fn wait_until_shown() -> bool {
    (0..100).any(|_| {
        let shown = !main_window().is_null() && unsafe { IsWindowVisible(main_window()) != 0 };
        if !shown {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        shown
    })
}

fn main_window() -> HWND {
    MAIN_HWND.load(Ordering::SeqCst) as HWND
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Ask the helper thread to run an action. `from_ui` hides the main window first.
pub fn run(action: Action, from_ui: bool) {
    let h = HOST_HWND.load(Ordering::SeqCst);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_RUN, action.id(), from_ui as isize) };
    }
}

pub fn reload_hotkeys() {
    let h = HOST_HWND.load(Ordering::SeqCst);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_RELOAD_HOTKEYS, 0, 0) };
    }
}

pub fn shutdown() {
    let h = HOST_HWND.load(Ordering::SeqCst);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_QUIT_HOST, 0, 0) };
        // A recording that was running (or is still being written) is finished first: ending the
        // program earlier would leave a broken file.
        let since = std::time::Instant::now();
        while running() && since.elapsed().as_secs() < 180 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

pub fn running() -> bool {
    HOST_HWND.load(Ordering::SeqCst) != 0
}

/// The test build and the installed Sharecrab share one history: as long as this is kept, the other
/// one doesn't start.
pub struct Alone(isize);

impl Drop for Alone {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0 as _) };
    }
}

/// The name of the other one is returned when it's running.
pub fn alone() -> Result<Alone, &'static str> {
    let (mutex, program) = if cfg!(debug_assertions) { ("Local\\SharecrabSingleInstance", "Sharecrab") } else { ("Local\\SharecrabDevSingleInstance", "DevSharecrab") };
    keep_name(mutex).ok_or(program)
}

/// None when a program has this name already.
fn keep_name(mutex: &str) -> Option<Alone> {
    let name = wide(mutex);
    let m = unsafe { windows_sys::Win32::System::Threading::CreateMutexW(null(), 0, name.as_ptr()) };
    if m.is_null() {
        return None;
    }
    let first = unsafe { GetLastError() } != ERROR_ALREADY_EXISTS;
    let kept = Alone(m as isize);
    first.then_some(kept)
}

#[test]
fn one_of_two_programs_at_a_time() {
    let name = format!("Local\\SharecrabTest{:x}", crate::naming::random_u64());
    let first = keep_name(&name);
    assert!(first.is_some() && keep_name(&name).is_none());
    drop(first);
    assert!(keep_name(&name).is_some());
}

/// When another copy is already running, return true; `wake`: it shows its window (only when the
/// person started this one).
pub fn signal_existing_instance(wake: bool) -> bool {
    unsafe {
        let name = wide(if cfg!(debug_assertions) { "Local\\SharecrabDevSingleInstance" } else { "Local\\SharecrabSingleInstance" });
        let m = windows_sys::Win32::System::Threading::CreateMutexW(null(), 1, name.as_ptr());
        if !m.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            let class = wide(HOST_CLASS);
            let h = FindWindowW(class.as_ptr(), null());
            if wake && !h.is_null() {
                AllowSetForegroundWindow(ASFW_ANY);
                PostMessageW(h, WM_SHOW_MAIN, 0, 0);
            }
            return true;
        }
        // Keep the mutex for the life of the process.
        let _ = m;
        false
    }
}

struct Host {
    shared: Arc<Shared>,
    registered: Vec<i32>,
    recording: Option<crate::record::Recording>,
    /// A recording that starts in a moment: its area, GIF or not, when.
    pending: Option<(Planned, std::time::Instant)>,
    /// Replay while it runs, and what it was started with.
    replay: Option<(crate::replay::Plan, crate::replay::Replay)>,
    /// What the settings wanted of it at the last look.
    replay_wanted: Option<crate::replay::Plan>,
    /// A capture that waits out its delay.
    delayed: Option<Delayed>,
    /// Recordings still being written after they were stopped.
    finishing: Vec<std::thread::JoinHandle<()>>,
    busy: bool,
}

struct Delayed {
    action: Action,
    from_ui: bool,
    /// Sharecrab's window was put away for it.
    hidden: bool,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

pub fn spawn(shared: Arc<Shared>) {
    std::thread::Builder::new()
        .name("sharecrab-host".into())
        .spawn(move || unsafe { host_thread(shared) })
        .ok();
}

unsafe fn host_thread(shared: Arc<Shared>) {
    let hinst = GetModuleHandleW(null());
    let class = wide(HOST_CLASS);
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(host_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: null_mut(),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class.as_ptr(),
    };
    RegisterClassW(&wc);
    let title = wide("Sharecrab helper");
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        class.as_ptr(),
        title.as_ptr(),
        WS_POPUP,
        0,
        0,
        0,
        0,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    HOST.with(|h| {
        *h.borrow_mut() = Some(Host {
            shared: shared.clone(),
            registered: Vec::new(),
            recording: None,
            pending: None,
            replay: None,
            replay_wanted: None,
            delayed: None,
            finishing: Vec::new(),
            busy: false,
        })
    });
    HOST_HWND.store(hwnd as isize, Ordering::SeqCst);
    match_windows_menu_theme();
    TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::SeqCst);
    add_tray(hwnd);
    start_key_watch();
    crate::trace("tray icon added");
    register_hotkeys(hwnd);
    crate::trace("hotkeys registered");
    register_raw_keys(hwnd);
    // The actions toolbar, when it was open last time.
    let s = shared.settings();
    if s.toolbar_open {
        crate::screens::toggle_toolbar(s.toolbar_actions.clone(), s.toolbar_place);
    }
    look_after_replay(true);

    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    remove_tray(hwnd);
    HOST_HWND.store(0, Ordering::SeqCst);
}

/// A hotkey's Ctrl, Alt, Shift and Win, as Windows takes them.
fn mods_of(hk: &crate::settings::Hotkey) -> u32 {
    [(hk.ctrl, MOD_CONTROL), (hk.alt, MOD_ALT), (hk.shift, MOD_SHIFT), (hk.win, MOD_WIN)].iter().filter(|m| m.0).fold(MOD_NOREPEAT, |all, m| all | m.1)
}

/// No program has these keys: Windows gives them, and they are given back at once.
pub fn hotkey_free(hk: &crate::settings::Hotkey) -> bool {
    // (0xBFFF is the highest id a program may use.)
    const ID: i32 = 0xBFF0;
    unsafe { RegisterHotKey(null_mut(), ID, mods_of(hk), hk.key) != 0 && UnregisterHotKey(null_mut(), ID) != 0 }
}

/// The test build asks the installed Sharecrab to look at its hotkeys again: it sees the test build
/// and lets go of them, before this returns. (Sharecrab 0.3.1 and older keep them.)
unsafe fn borrow_from_installed() {
    if cfg!(debug_assertions) {
        let installed = FindWindowW(wide(HOST_CLASSES[1]).as_ptr(), null());
        if !installed.is_null() && SendMessageTimeoutW(installed, WM_RELOAD_HOTKEYS, 0, 0, SMTO_ABORTIFHUNG, 5000, null_mut()) == 0 {
            // Busy (finishing a recording, say): asked again until it answers or has ended.
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(2));
                reload_hotkeys();
            });
        }
    }
}

/// In the installed Sharecrab: the test build runs, so the hotkeys are its until it ends, however it
/// ends. Then they are registered here again.
unsafe fn lent_to_test_build() -> bool {
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE};
    static LENT_TO: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if cfg!(debug_assertions) {
        return false;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(FindWindowW(wide(HOST_CLASSES[0]).as_ptr(), null()), &mut pid);
    if pid == 0 {
        return false;
    }
    if LENT_TO.load(Ordering::SeqCst) == pid {
        return true;
    }
    let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
    if process.is_null() {
        return false;
    }
    LENT_TO.store(pid, Ordering::SeqCst);
    crate::applog::line("Hotkeys lent to DevSharecrab until it ends");
    let process = process as isize;
    std::thread::spawn(move || {
        WaitForSingleObject(process as HANDLE, INFINITE);
        CloseHandle(process as HANDLE);
        LENT_TO.store(0, Ordering::SeqCst);
        reload_hotkeys();
    });
    true
}

unsafe fn register_hotkeys(hwnd: HWND) {
    let Some(shared) = HOST.with(|h| h.borrow().as_ref().map(|h| h.shared.clone())) else {
        return;
    };
    HOST.with(|h| {
        if let Some(host) = h.borrow_mut().as_mut() {
            for id in host.registered.drain(..) {
                UnregisterHotKey(hwnd, id);
            }
        }
    });
    let lent = lent_to_test_build();
    borrow_from_installed();
    let settings = shared.settings();
    let mut problems = Vec::new();
    let mut ok = Vec::new();
    let mut used = Vec::new();
    for (i, hk) in settings.hotkeys.iter().enumerate() {
        // A row repeating an earlier row's keys is Sharecrab's own clash, not another
        // program's: the earlier row keeps the keys (Hotkey settings points the repeat out).
        if lent || hk.key == 0 || used.contains(&hk.combo()) {
            continue;
        }
        if HOTKEYS_OFF.load(Ordering::SeqCst) && hk.action != Action::DisableHotkeys {
            continue;
        }
        used.push(hk.combo());
        let mods = mods_of(hk);
        let id = i as i32 + 1;
        if RegisterHotKey(hwnd, id, mods, hk.key) != 0 {
            ok.push(id);
            crate::applog::line(&format!("Hotkey registered: {}, {}", hk.text(), hk.action.label()));
        } else {
            problems.push(format!("{} ({})", hk.text(), hk.action.label()));
            crate::applog::line(&format!("Hotkey register failed: {}, {}", hk.text(), hk.action.label()));
        }
    }
    // The same keys for key presses Windows reports (only those Windows gave us, so nothing
    // another program owns is taken).
    let ours = |id: i32| settings.hotkeys.get(id as usize - 1).map(|hk| (id as usize, hk.key, (hk.ctrl as u8 * M_CTRL) | (hk.alt as u8 * M_ALT) | (hk.shift as u8 * M_SHIFT) | (hk.win as u8 * M_WIN)));
    if let Ok(mut c) = COMBOS.lock() {
        *c = ok.iter().filter_map(|&id| ours(id)).collect();
        let early = c.iter().filter(|(row, _, _)| takes_picture(settings.hotkeys[row - 1].action)).fold(0, |all, (_, _, mods)| all | mods);
        EARLY_KEYS.store(early, Ordering::SeqCst);
    }
    adminkeys::update(hwnd, &shared, COMBOS.lock().map(|c| c.clone()).unwrap_or_default());
    HOST.with(|h| {
        if let Some(host) = h.borrow_mut().as_mut() {
            host.registered = ok;
        }
    });
    shared.send(Event::HotkeyProblems(problems));
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| {
        if let Some(t) = crate::STARTED.get() {
            crate::applog::line(&format!("Startup time: {} ms", t.elapsed().as_millis()));
        }
    });
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Explorer (or another tray) asks every program to add its tray icon
    // again: after Explorer restarts, or when a tray of its own starts.
    let created = TASKBAR_CREATED.load(Ordering::SeqCst);
    if created != 0 && msg == created {
        add_tray(hwnd);
        crate::applog::line("Tray icon added again (the taskbar asked)");
        return 0;
    }
    match msg {
        WM_HOTKEY | WM_KEY_COMBO => {
            let idx = wp as usize;
            // Raw input and Windows' hotkey can both report one press: it runs once.
            if !first_press(idx, pressed_at(msg, lp, GetMessageTime())) {
                return 0;
            }
            let action = HOST.with(|h| {
                h.borrow().as_ref().and_then(|host| {
                    host.shared.settings().hotkeys.get(idx.wrapping_sub(1)).map(|k| k.action)
                })
            });
            if let Some(a) = action {
                if IN_TRAY_MENU.load(Ordering::SeqCst) {
                    // Inside the tray menu's own loop: close the menu, run it right after.
                    PENDING_HOTKEY.store(a.id() + 1, Ordering::SeqCst);
                    EndMenu();
                } else {
                    do_action(a, false);
                }
            }
            0
        }
        WM_RUN => {
            if let Some(a) = Action::from_id(wp) {
                do_action(a, lp != 0);
            }
            0
        }
        WM_RUN_WINDOW => {
            capture_window(wp as HWND);
            0
        }
        WM_TIMER if wp == AUTO_TIMER => {
            auto_capture_tick();
            0
        }
        WM_TIMER if wp == REC_TIMER => {
            recording_tick();
            0
        }
        WM_TIMER if wp == DELAY_TIMER => {
            delay_over();
            0
        }
        WM_REPLAY => {
            look_after_replay(true);
            0
        }
        WM_TIMER if wp == REPLAY_TIMER => {
            look_after_replay(false);
            0
        }
        WM_RENEW_TRAY => {
            renew_tray();
            0
        }
        WM_RELOAD_HOTKEYS => {
            register_hotkeys(hwnd);
            0
        }
        WM_KEY_HELPER_UP => {
            adminkeys::is_up();
            0
        }
        WM_LISTEN_KEYS => {
            register_raw_keys(hwnd);
            0
        }
        WM_INPUT => {
            raw_key(hwnd, lp);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_SHOW_MAIN => {
            open_main();
            0
        }
        WM_COPYDATA => {
            use std::os::windows::ffi::OsStringExt;
            let data = &*(lp as *const windows_sys::Win32::System::DataExchange::COPYDATASTRUCT);
            let shared = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.clone()));
            let Some(shared) = shared.filter(|_| matches!(data.dwData, EDIT_FILE | EDITOR_FORMAT) && !data.lpData.is_null()) else { return 0 };
            let text: Vec<u16> = std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize).chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let text = std::ffi::OsString::from_wide(&text);
            if data.dwData == EDIT_FILE {
                shared.send(Event::EditFile(text.into()));
            } else {
                if let Ok(mut s) = shared.settings.lock() {
                    s.editor_format = text.to_string_lossy().into_owned();
                }
                shared.settings().save();
            }
            1
        }
        // Windows' colours or its transparency changed: the main window looks again.
        WM_SETTINGCHANGE => {
            if let Some(shared) = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.clone())) {
                shared.wake.wake();
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_EXIT_APP if wp == RECORDS => recording() as LRESULT,
        WM_EXIT_APP => {
            let was = match wp {
                LEAVING => ON_THE_WAY_OUT.load(Ordering::SeqCst),
                WAITS => SOMETHING_WAITS.load(Ordering::SeqCst),
                _ => false,
            };
            if let Some(shared) = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.clone())) {
                if wp == ASK {
                    ON_THE_WAY_OUT.store(true, Ordering::SeqCst);
                }
                shared.send(if matches!(wp, LEAVING | WAITS) { Event::LookAgain } else { Event::Exit { ask: wp == ASK } });
            }
            was as LRESULT
        }
        // Windows is about to sign out or shut down. It gives a program with a reason more time.
        WM_QUERYENDSESSION => {
            let busy = tasks::working() || HOST.with(|h| h.borrow().as_ref().is_some_and(|x| x.recording.is_some()));
            if busy {
                windows_sys::Win32::System::Shutdown::ShutdownBlockReasonCreate(hwnd, wide("Saving your recording").as_ptr());
            }
            1
        }
        WM_ENDSESSION => {
            if wp == 0 {
                windows_sys::Win32::System::Shutdown::ShutdownBlockReasonDestroy(hwnd);
                return 0;
            }
            // Windows ends the program when this returns: the way out runs in here, until the program
            // ends itself.
            if let Some(shared) = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.clone())) {
                shared.send(Event::Exit { ask: false });
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
            HOST_HWND.store(0, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_secs(185));
            0
        }
        WM_QUIT_HOST => {
            remove_tray(hwnd);
            crate::recbar::hide();
            // Where the toolbar was, for next time.
            if let Some(place) = crate::screens::toolbar_place() {
                HOST.with(|h| {
                    if let Some(host) = h.borrow().as_ref() {
                        if let Ok(mut s) = host.shared.settings.lock() {
                            s.toolbar_place = Some(place);
                            s.save();
                        }
                    }
                });
            }
            stop_replay();
            // A running recording is finished properly before the program ends.
            let waiting = HOST.with(|h| {
                let mut b = h.borrow_mut();
                let Some(host) = b.as_mut() else { return Vec::new() };
                if let Some(rec) = host.recording.take() {
                    host.finishing.push(crate::record::stop(host.shared.clone(), rec));
                }
                std::mem::take(&mut host.finishing)
            });
            for w in waiting {
                let _ = w.join();
            }
            DestroyWindow(hwnd);
            PostQuitMessage(0);
            0
        }
        WM_TRAY => {
            let event = (lp as u32) & 0xFFFF;
            match event {
                WM_LBUTTONUP => {
                    // With an update waiting (the dot on the icon), straight to it.
                    if UPDATE_BADGE.load(Ordering::SeqCst) {
                        show_main();
                        open_about();
                    } else {
                        open_main();
                    }
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => tray_menu(hwnd),
                NIN_BALLOONUSERCLICK => {
                    if UPDATE_NOTICE.swap(false, Ordering::SeqCst) {
                        show_main();
                        open_about();
                    } else {
                        let f = ANNOUNCED.lock().ok().and_then(|f| f.clone());
                        if let Some(f) = f {
                            tasks::open_path(&f);
                        }
                    }
                }
                _ => {}
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// The window was closed with X: the next time it opens, in the middle of the screen (it keeps
/// its place when it was only minimised or hidden otherwise).
static CENTER_NEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn center_next_show() {
    CENTER_NEXT.store(true, Ordering::SeqCst);
}

pub fn take_center_next() -> bool {
    CENTER_NEXT.swap(false, Ordering::SeqCst)
}

/// Put a window in the middle of the screen the pointer is on (its work area), keeping its size.
pub unsafe fn center_window(hwnd: HWND) {
    let mut r: RECT = std::mem::zeroed();
    if GetWindowRect(hwnd, &mut r) == 0 {
        return;
    }
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(mon, &mut mi) == 0 {
        return;
    }
    let wa = mi.rcWork;
    let x = wa.left + ((wa.right - wa.left) - w).max(0) / 2;
    let y = wa.top + ((wa.bottom - wa.top) - h).max(0) / 2;
    SetWindowPos(hwnd, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
}

/// Give a window this much room inside (at 100 %), in the middle of the screen the pointer is on.
pub unsafe fn center_window_sized(hwnd: HWND, (w, h): (f32, f32)) {
    // There first: it then has that screen's scale.
    center_window(hwnd);
    let k = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let (mut all, mut inside): (RECT, RECT) = std::mem::zeroed();
    GetWindowRect(hwnd, &mut all);
    GetClientRect(hwnd, &mut inside);
    let frame = (all.right - all.left - inside.right, all.bottom - all.top - inside.bottom);
    SetWindowPos(hwnd, null_mut(), 0, 0, (w * k).round() as i32 + frame.0, (h * k).round() as i32 + frame.1, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    center_window(hwnd);
}

/// The window as a bare card: no title bar or frame, round corners, `size` inside (at 100 %), in the
/// middle of the screen.
pub fn as_card(hwnd: isize, size: (f32, f32)) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME};
    let h = hwnd as HWND;
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        SetWindowLongPtrW(h, GWL_STYLE, style & !((WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX) as isize));
        SetWindowPos(h, null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        // Round corners, and no border line around them.
        let (round, no_border): (u32, u32) = (2, 0xFFFF_FFFE);
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(h, 33, &round as *const u32 as _, 4);
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(h, 34, &no_border as *const u32 as _, 4);
        center_window_sized(h, size);
    }
}

/// Move a window with the pointer, as by its title bar (asked after the press, not inside it).
pub fn drag_window(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HTCAPTION, WM_NCLBUTTONDOWN};
    unsafe {
        windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
        PostMessageW(hwnd as HWND, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
    }
}

/// Where a window is: x, y, width, height in the screen's pixels, 1 when maximised, and 1 to say
/// they are pixels (versions before wrote five numbers, in points).
pub fn place_of(hwnd: isize) -> Option<Vec<f32>> {
    unsafe {
        let mut p: WINDOWPLACEMENT = std::mem::zeroed();
        p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        if GetWindowPlacement(hwnd as _, &mut p) == 0 {
            return None;
        }
        let r = p.rcNormalPosition;
        let full = p.showCmd == SW_SHOWMAXIMIZED as u32;
        Some(vec![r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, f32::from(full), 1.0])
    }
}

/// Put a window back where `place_of` found it, and show it.
pub fn put_back(hwnd: isize, at: &[f32]) {
    unsafe {
        let k = if at.len() > 5 { 1.0 } else { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd as _).max(96) as f32 / 96.0 };
        let v = |i: usize| (at[i] * k).round() as i32;
        let mut p: WINDOWPLACEMENT = std::mem::zeroed();
        p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        p.rcNormalPosition = RECT { left: v(0), top: v(1), right: v(0) + v(2), bottom: v(1) + v(3) };
        p.showCmd = if at[4] > 0.5 { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL } as u32;
        // Twice: going to a screen with another scale changes its size on the way.
        SetWindowPlacement(hwnd as _, &p);
        SetWindowPlacement(hwnd as _, &p);
    }
}

/// The person opens Sharecrab itself, not one of its tools: a waiting update asks again.
unsafe fn open_main() {
    crate::updates::opened();
    show_main();
    if let Some(shared) = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.clone())) {
        shared.send(Event::AskUpdate);
    }
}

unsafe fn show_main() {
    let (main, shared) = match HOST.with(|h| h.borrow().as_ref().map(|x| (main_window(), x.shared.clone()))) {
        Some(v) => v,
        None => return,
    };
    if !main.is_null() {
        if CENTER_NEXT.swap(false, Ordering::SeqCst) && IsIconic(main) == 0 {
            center_window(main);
        }
        ShowWindow(main, SW_SHOW);
        if IsIconic(main) != 0 {
            ShowWindow(main, SW_RESTORE);
        }
        SetForegroundWindow(main);
    }
    shared.send(Event::ShowWindow);
    crate::updates::check_now();
}

/// Menus Sharecrab shows itself (the tray menu) look like Windows': dark when Windows' app mode
/// is dark. Classic menus only turn dark through uxtheme's unnamed SetPreferredAppMode
/// (ordinal 135) and FlushMenuThemes (136), which Windows' own apps use too; on systems
/// without them nothing changes.
pub unsafe fn match_windows_menu_theme() {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let lib = LoadLibraryW(wide("uxtheme.dll").as_ptr());
    if lib.is_null() {
        return;
    }
    // 2 = always dark, 3 = always light: follow what Windows uses right now.
    let mode = if crate::autostart::windows_apps_dark() { 2 } else { 3 };
    if let Some(f) = GetProcAddress(lib, 135usize as *const u8) {
        let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
        set_mode(mode);
    }
    if let Some(f) = GetProcAddress(lib, 136usize as *const u8) {
        let flush: unsafe extern "system" fn() = std::mem::transmute(f);
        flush();
    }
}

/// A menu of another program is open (say, the taskbar's right-click menu): Windows then
/// refuses to bring the region picker to the front, and the menu keeps the mouse, so the
/// picker looked frozen. The picture is already taken (menu included), so close the menu:
/// ask its owner to cancel, and press Escape if it's still open.
unsafe fn close_open_menus() {
    const MENU_FLAGS: u32 = GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE;
    let in_menu = || {
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        (GetGUIThreadInfo(0, &mut info) != 0 && info.flags & MENU_FLAGS != 0).then_some(info)
    };
    let Some(info) = in_menu() else {
        return;
    };
    for h in [info.hwndMenuOwner, info.hwndCapture] {
        if !h.is_null() {
            PostMessageW(h, WM_CANCELMODE, 0, 0);
        }
    }
    for i in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        if in_menu().is_none() {
            return;
        }
        if i == 10 {
            let mut keys: [INPUT; 2] = std::mem::zeroed();
            for (k, up) in keys.iter_mut().zip([0, KEYEVENTF_KEYUP]) {
                k.r#type = INPUT_KEYBOARD;
                k.Anonymous.ki.wVk = VK_ESCAPE;
                k.Anonymous.ki.dwFlags = up;
            }
            SendInput(2, keys.as_ptr(), std::mem::size_of::<INPUT>() as i32);
        }
    }
}

/// "Replay" in the tray menu (the others are actions, and Exit).
const REPLAY_ITEM: usize = 2001;

unsafe fn tray_menu(hwnd: HWND) {
    match_windows_menu_theme();
    let recording = HOST.with(|h| h.borrow().as_ref().map(|x| x.recording.is_some() || x.pending.is_some()).unwrap_or(false));
    let paused = HOST.with(|h| h.borrow().as_ref().and_then(|x| x.recording.as_ref().map(|r| r.paused())));
    let menu = CreatePopupMenu();
    // Each with its own keys, as they are set.
    let hotkeys = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.settings().hotkeys)).unwrap_or_default();
    let add = |id: usize, text: &str| {
        let keys = hotkeys.iter().find(|h| h.key != 0 && 1000 + h.action.id() == id).map(|h| format!("\t{}", h.text().replace(" + ", "+")));
        AppendMenuW(menu, MF_STRING, id, wide(&format!("{text}{}", keys.unwrap_or_default())).as_ptr());
    };
    add(1000 + Action::Region.id(), "Capture region");
    add(1000 + Action::Fullscreen.id(), "Capture entire screen");
    add(1000 + Action::ActiveWindow.id(), "Capture active window");
    add(1000 + Action::LastRegion.id(), "Capture last region");
    add(1000 + Action::Ocr.id(), "Capture text (OCR)");
    add(1000 + Action::ColorPicker.id(), "Screen colour picker");
    add(1000 + Action::AutoCapture.id(), if auto_capture_on() { "Stop auto capture" } else { "Start auto capture" });
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    if recording {
        add(1000 + Action::StopRecording.id(), "Stop screen recording");
        if let Some(p) = paused {
            add(1000 + Action::PauseRecording.id(), if p { "Resume screen recording" } else { "Pause screen recording" });
        }
        add(1000 + Action::AbortRecording.id(), "Throw the recording away");
    } else {
        add(1000 + Action::RecordVideo.id(), "Screen recording");
        add(1000 + Action::RecordGif.id(), "Screen recording (GIF)");
    }
    let (replay, listens) = HOST.with(|h| h.borrow().as_ref().map(|x| (x.shared.settings().replay, x.replay.as_ref().is_some_and(|r| r.0.mic.is_some())))).unwrap_or_default();
    let label = if listens && crate::audio::microphone_open() { "Replay on, microphone listening" } else { "Replay" };
    AppendMenuW(menu, MF_STRING | if replay { MF_CHECKED } else { MF_UNCHECKED }, REPLAY_ITEM, wide(label).as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    add(1000 + Action::UploadClipboard.id(), "Upload from clipboard");
    add(1000 + Action::OpenScreenshotsFolder.id(), "Screenshots folder");
    add(1000 + Action::OpenMainWindow.id(), "Open main window");
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    add(2000, "Exit");
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    IN_TRAY_MENU.store(true, Ordering::SeqCst);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        hwnd,
        null(),
    );
    IN_TRAY_MENU.store(false, Ordering::SeqCst);
    DestroyMenu(menu);
    PostMessageW(hwnd, WM_NULL, 0, 0);
    let pending = PENDING_HOTKEY.swap(0, Ordering::SeqCst);
    if pending != 0 {
        if let Some(a) = Action::from_id(pending - 1) {
            do_action(a, false);
        }
        return;
    }
    if cmd == 2000 {
        let shared = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.clone()));
        if let Some(s) = shared {
            s.send(Event::Exit { ask: true });
        }
    } else if cmd as usize == REPLAY_ITEM {
        switch_replay();
    } else if cmd >= 1000 {
        if let Some(a) = Action::from_id(cmd as usize - 1000) {
            do_action(a, false);
        }
    }
}

// ---------------------------------------------------------------- tray icon

unsafe fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

/// The message the taskbar sends when tray icons must be added again ("TaskbarCreated").
static TASKBAR_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

unsafe fn add_tray(hwnd: HWND) {
    let mut nid = tray_data(hwnd);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = tray_icon();
    copy_wide(&mut nid.szTip, &tray_tip());
    Shell_NotifyIconW(NIM_ADD, &nid);
}

/// What the tray icon's tip tells about: the recording, else replay and a waiting update. Empty: nothing.
static TIPS: std::sync::Mutex<[String; 3]> = std::sync::Mutex::new([const { String::new() }; 3]);
const RECORDING_TIP: usize = 0;
const REPLAY_TIP: usize = 1;
const UPDATE_TIP: usize = 2;

fn tray_tip() -> String {
    let tips = TIPS.lock().unwrap_or_else(|e| e.into_inner());
    let [recording, rest @ ..] = &*tips;
    let says = if recording.is_empty() { rest.iter().filter(|t| !t.is_empty()).map(|t| t.as_str()).collect::<Vec<_>>().join("\n") } else { recording.clone() };
    if says.is_empty() { crate::APP_NAME.into() } else { format!("{} \u{2014} {says}", crate::APP_NAME) }
}

fn set_tray_tip(which: usize, says: String) {
    {
        let mut tips = TIPS.lock().unwrap_or_else(|e| e.into_inner());
        if tips[which] == says {
            return;
        }
        tips[which] = says;
    }
    renew_tray();
}

unsafe fn remove_tray(hwnd: HWND) {
    let nid = tray_data(hwnd);
    Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn notify(title: &str, text: &str) {
    notify_as(NIIF_INFO, title, text)
}

unsafe fn notify_as(icon: u32, title: &str, text: &str) {
    // A click on this one isn't about an update, until that's said.
    UPDATE_NOTICE.store(false, Ordering::SeqCst);
    let h = HOST_HWND.load(Ordering::SeqCst) as HWND;
    let mut nid = tray_data(h);
    nid.uFlags = NIF_INFO;
    copy_wide(&mut nid.szInfoTitle, title);
    copy_wide(&mut nid.szInfo, text);
    nid.dwInfoFlags = icon;
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

type Colour = (u8, u8, u8);
/// The tray icon's dots: replay keeps what's on the screen; an update waits.
const RED: Colour = (0xE5, 0x40, 0x40);
const AMBER: Colour = (0xFF, 0xA8, 0x00);

/// The logo in the theme's colours as a Windows icon, each made once; `dot`: with one in this colour.
fn logo_icon(size: u32, dot: Option<Colour>) -> HICON {
    static MADE: std::sync::Mutex<Vec<((usize, u32, Option<Colour>), isize)>> = std::sync::Mutex::new(Vec::new());
    let key = (crate::icons::theme(), size, dot);
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, icon)) = made.iter().find(|(k, _)| *k == key) {
        return *icon as HICON;
    }
    // Of the custom theme, the icons of its colours of now and of just before (still on a window until
    // it's given the new one).
    if crate::icons::is_custom(key.0) {
        made.retain(|((theme, _, _), icon)| {
            let old = crate::icons::is_custom(*theme) && theme + 1 < key.0;
            if old {
                unsafe { DestroyIcon(*icon as HICON) };
            }
            !old
        });
    }
    let mut picture = crate::icons::logo_rgba(key.0, size).into_raw();
    if let Some(colour) = dot {
        add_dot(&mut picture, size, colour);
    }
    let icon = unsafe { icon_from_rgba(size, &picture) };
    made.push((key, icon as isize));
    icon
}

fn tray_icon() -> HICON {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
    logo_icon(size, dot(REPLAY_KEEPS.load(Ordering::SeqCst), UPDATE_BADGE.load(Ordering::SeqCst)))
}

fn dot(replay: bool, update: bool) -> Option<Colour> {
    if replay { Some(RED) } else { update.then_some(AMBER) }
}

/// The logo in the theme's colours on a window's title bar and its taskbar button.
pub fn show_logo(hwnd: isize) {
    unsafe {
        for (which, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let icon = logo_icon(GetSystemMetrics(metric).max(16) as u32, None);
            SendMessageW(hwnd as HWND, WM_SETICON, which as WPARAM, icon as LPARAM);
        }
    }
}

/// The tray icon and its tip as they are now, also after another theme was chosen.
pub fn renew_tray() {
    let h = HOST_HWND.load(Ordering::SeqCst) as HWND;
    if h.is_null() {
        return;
    }
    unsafe {
        // Only on the host's thread: of two at once, the older state could come last.
        if GetWindowThreadProcessId(h, null_mut()) != windows_sys::Win32::System::Threading::GetCurrentThreadId() {
            PostMessageW(h, WM_RENEW_TRAY, 0, 0);
            return;
        }
        let mut nid = tray_data(h);
        nid.uFlags = NIF_ICON | NIF_TIP;
        nid.hIcon = tray_icon();
        copy_wide(&mut nid.szTip, &tray_tip());
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe fn icon_from_rgba(size: u32, rgba: &[u8]) -> HICON {
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = size as i32;
    bmi.bmiHeader.biHeight = -(size as i32);
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB as _;
    let mut bits: *mut c_void = null_mut();
    let dc = GetDC(null_mut());
    let color = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    ReleaseDC(null_mut(), dc);
    if color.is_null() {
        return LoadIconW(null_mut(), IDI_APPLICATION);
    }
    let dst = std::slice::from_raw_parts_mut(bits as *mut u8, rgba.len());
    for (d, s) in dst.chunks_exact_mut(4).zip(rgba.chunks_exact(4)) {
        let a = s[3] as u32;
        d[0] = (s[2] as u32 * a / 255) as u8;
        d[1] = (s[1] as u32 * a / 255) as u8;
        d[2] = (s[0] as u32 * a / 255) as u8;
        d[3] = s[3];
    }
    let mask = CreateBitmap(size as i32, size as i32, 1, 1, null());
    let ii = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&ii);
    DeleteObject(mask as _);
    DeleteObject(color as _);
    icon
}

// ---------------------------------------------------------------- menus stay in the picture

/// A picture taken the moment Ctrl, Shift, Alt or Win went down while a menu or a taskbar
/// flyout was open. Those close as soon as a key reaches them, which is before the hotkey's
/// Print Screen arrives, so without this the picture never had the menu in it.
static EARLY: std::sync::Mutex<Option<(std::time::Instant, capture::ScreenCopy)>> = std::sync::Mutex::new(None);
/// The modifiers in hotkeys that take a picture: only those are worth an early one.
static EARLY_KEYS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static MODIFIER_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How long an early picture stays usable (holding the modifier, then pressing Print Screen).
const EARLY_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(3);

/// Watch modifier keys on a thread of its own (a keyboard hook must answer quickly, and the
/// helper thread is sometimes busy saving a capture). Hotkeys don't come this way: see
/// `listen_keys`.
fn start_key_watch() {
    std::thread::Builder::new()
        .name("sharecrab-keys".into())
        .spawn(|| unsafe {
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_watch), GetModuleHandleW(null()), 0);
            if hook.is_null() {
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            UnhookWindowsHookEx(hook);
        })
        .ok();
}

/// Ask Windows to tell the helper about every key press, also while another program is in front
/// ("raw input"). Windows hands key presses to every program that asks for them, before any
/// program's own keyboard hook could swallow them, and takes nothing away from anyone: so
/// Sharecrab's hotkeys work in games that keep Windows' hotkeys from arriving (Arma 3 and other
/// games that read the keyboard themselves). One window per program receives them; the window
/// system asks for them too when it starts, so this is asked again once it runs.
pub fn listen_keys() {
    // The helper may still be starting: it's asked as soon as it's there.
    std::thread::spawn(|| {
        for _ in 0..100 {
            let h = HOST_HWND.load(Ordering::SeqCst);
            if h != 0 {
                unsafe { PostMessageW(h as HWND, WM_LISTEN_KEYS, 0, 0) };
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });
}

unsafe fn register_raw_keys(hwnd: HWND) {
    use windows_sys::Win32::UI::Input::{RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_INPUTSINK};
    let dev = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
    if RegisterRawInputDevices(&dev, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32) == 0 {
        crate::applog::line("Couldn't listen for hotkeys in games (raw input)");
    }
}

/// A key press Windows told us about: Sharecrab's hotkey, when it's one (run once, also when
/// Windows' own hotkey arrives too).
unsafe fn raw_key(hwnd: HWND, lp: LPARAM) {
    use windows_sys::Win32::UI::Input::{GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEKEYBOARD};
    let mut raw: RAWINPUT = std::mem::zeroed();
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    let got = GetRawInputData(lp as HRAWINPUT, RID_INPUT, &mut raw as *mut RAWINPUT as *mut _, &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32);
    if got == u32::MAX || raw.header.dwType != RIM_TYPEKEYBOARD {
        return;
    }
    let k = raw.data.keyboard;
    // RI_KEY_BREAK = 1 (up), RI_KEY_E0 = 2 (an extended key).
    let down = k.Flags & 1 == 0;
    // (Esc in the tray menu, or while an area is picked, is for those.)
    if down && k.VKey == VK_ESCAPE && DELAYED.load(Ordering::SeqCst) && !BUSY.load(Ordering::SeqCst) && !IN_TRAY_MENU.load(Ordering::SeqCst) {
        call_off_delay();
    }
    if let Some(row) = combo_press(k.VKey as u32, k.MakeCode as u32, k.Flags & 2 != 0, down) {
        // (With the time of the press: this can be read long after it.)
        PostMessageW(hwnd, WM_KEY_COMBO, row, GetMessageTime() as LPARAM);
    }
}

/// Modifier keys held now, as Windows reported them.
static HELD_MODS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// The key last pressed and still held (so a held key repeating isn't a new press).
static HELD_KEY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// When a hotkey's press was reported, in ms. Raw input's message carries that time (0: it's the
/// message's own); Windows' own carries the keys there.
fn pressed_at(msg: u32, lp: LPARAM, message: i32) -> i32 {
    if msg == WM_KEY_COMBO && lp != 0 { lp as i32 } else { message }
}

/// A hotkey's press is new: not the same row run a moment ago (Windows' hotkey and raw input
/// both reporting one press). `at`: when it was reported, in ms, not when its turn came, which can
/// be long after when the first one was slow. Only the helper thread calls this.
fn first_press(row: usize, at: i32) -> bool {
    thread_local! {
        static LAST: RefCell<Option<(usize, i32)>> = const { RefCell::new(None) };
    }
    LAST.with(|l| {
        let mut l = l.borrow_mut();
        if l.is_some_and(|(r, t)| r == row && at.wrapping_sub(t).unsigned_abs() < 350) {
            return false;
        }
        *l = Some((row, at));
        true
    })
}

/// Ctrl, Alt, Shift and Win as in a hotkey's modifiers; 0: another key.
fn modifier_bit(vk: u32) -> u8 {
    match vk as u16 {
        VK_LCONTROL | VK_RCONTROL | VK_CONTROL => M_CTRL,
        VK_LMENU | VK_RMENU | VK_MENU => M_ALT,
        VK_LSHIFT | VK_RSHIFT | VK_SHIFT => M_SHIFT,
        VK_LWIN | VK_RWIN => M_WIN,
        _ => 0,
    }
}

/// One key going down or up: Sharecrab's hotkey when it is one. Returns the row to run.
fn combo_press(vk: u32, scan: u32, extended: bool, down: bool) -> Option<usize> {
    // Print Screen comes with a made-up Shift (scan code 2A or 36, marked extended) on many
    // keyboards: it isn't a Shift press. Keys Windows can't name (255) aren't hotkeys.
    if (extended && (scan == 0x2A || scan == 0x36)) || vk == 0xFF {
        return None;
    }
    let bit = modifier_bit(vk);
    if bit != 0 {
        if down {
            HELD_MODS.fetch_or(bit, Ordering::SeqCst);
        } else {
            HELD_MODS.fetch_and(!bit, Ordering::SeqCst);
        }
        return None;
    }
    if !down {
        let _ = HELD_KEY.compare_exchange(vk, 0, Ordering::SeqCst, Ordering::SeqCst);
        return None;
    }
    if HELD_KEY.swap(vk, Ordering::SeqCst) == vk {
        return None;
    }
    let mods = HELD_MODS.load(Ordering::SeqCst);
    COMBOS.lock().ok()?.iter().find(|(_, k, m)| *k == vk && *m == mods).map(|(row, _, _)| *row)
}

unsafe extern "system" fn key_watch(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lp as *const KBDLLHOOKSTRUCT);
        if modifier_bit(k.vkCode) & EARLY_KEYS.load(Ordering::SeqCst) != 0 {
            let down = wp as u32 == WM_KEYDOWN || wp as u32 == WM_SYSKEYDOWN;
            // Only the first press, not the key repeating while held.
            if down && !MODIFIER_DOWN.swap(true, Ordering::SeqCst) && menu_or_flyout_open() {
                // Taken here, before the key reaches the menu, so the menu is still showing.
                if let Some(copy) = capture::grab_at_once(capture::virtual_screen()) {
                    let at = std::time::Instant::now();
                    crate::trace("menu open as a modifier went down: early picture taken");
                    if let Ok(mut e) = EARLY.lock() {
                        *e = Some((at, copy));
                    }
                    // Not used for a capture: let the memory go again.
                    std::thread::spawn(move || {
                        std::thread::sleep(EARLY_MAX_AGE);
                        if let Ok(mut e) = EARLY.lock() {
                            if e.as_ref().is_some_and(|(t, _)| *t == at) {
                                *e = None;
                            }
                        }
                    });
                }
            } else if !down {
                MODIFIER_DOWN.store(false, Ordering::SeqCst);
            }
        }
    }
    CallNextHookEx(null_mut(), code, wp, lp)
}

/// A classic menu (any program's, the taskbar's too) or a Windows 11 taskbar flyout (hidden
/// tray icons, the new right-click menus, Start, search) is open.
unsafe fn menu_or_flyout_open() -> bool {
    let mut info: GUITHREADINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    if GetGUIThreadInfo(0, &mut info) != 0 && info.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE) != 0 {
        return true;
    }
    let menu = FindWindowW(wide("#32768").as_ptr(), null());
    if !menu.is_null() && IsWindowVisible(menu) != 0 {
        return true;
    }
    let fg = GetForegroundWindow();
    if fg.is_null() {
        return false;
    }
    let mut buf = [0u16; 128];
    let n = GetClassNameW(fg, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    is_flyout_class(&class)
}

/// It shows or saves what is on the screen when its hotkey is pressed, open menus too.
fn takes_picture(action: Action) -> bool {
    use Action::*;
    matches!(
        action,
        Region | RegionLive | LastRegion | CustomRegion | PinRegion | Fullscreen | ActiveMonitor | ActiveWindow | ScrollingCapture | Ocr | QrScan | ColorPicker | Ruler | AnalyzeImage | RecordVideo | RecordGif | RecordCustomRegion | RecordGifCustomRegion
    )
}

fn is_flyout_class(class: &str) -> bool {
    matches!(
        class,
        "#32768"
            | "TopLevelWindowForOverflowXamlIsland"
            | "NotifyIconOverflowWindow"
            | "Xaml_WindowedPopupClass"
            | "XamlExplorerHostIslandWindow"
            | "Windows.UI.Core.CoreWindow"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
    )
}

/// The screen (part `r`) as it was when the menu was still open, if such a picture was just
/// taken; otherwise a fresh picture.
fn screen_picture(r: Rect, cursor: bool) -> Option<RgbaImage> {
    let early = EARLY.lock().ok().and_then(|mut e| e.take());
    early.filter(|(at, _)| at.elapsed() <= EARLY_MAX_AGE).and_then(|(_, copy)| copy.part(r)).or_else(|| capture::grab(r, cursor))
}

const UNREAD: &str = "Couldn't read the screen.";

/// All screens, and where they are, to pick on. Says so when they can't be read.
fn whole_screen(shared: &Arc<Shared>) -> Option<(Rect, RgbaImage)> {
    let screen = capture::virtual_screen();
    let picture = screen_picture(screen, false);
    if picture.is_none() {
        shared.send(Event::Failed(UNREAD.into()));
    }
    picture.map(|p| (screen, p))
}

// ---------------------------------------------------------------- actions

unsafe fn do_action(action: Action, from_ui: bool) {
    let Some((shared, busy, recording)) = HOST.with(|h| {
        h.borrow()
            .as_ref()
            .map(|x| (x.shared.clone(), x.busy, x.recording.is_some() || x.pending.is_some()))
    }) else {
        return;
    };
    // Also while a capture is made: the seconds would be gone after it.
    if action == Action::SaveReplay {
        return save_replay(&shared);
    }
    if busy {
        crate::applog::line(&format!("{} skipped: another capture is still busy.", action.label()));
        return;
    }
    crate::applog::line(&format!("Action: {}{}{}", action.label(), if from_ui { " (from the window)" } else { "" }, if recording { " (while recording)" } else { "" }));
    match action {
        Action::OpenMainWindow => return open_main(),
        Action::OpenScreenshotsFolder => {
            let dir = shared.settings().screenshots_root();
            let _ = std::fs::create_dir_all(&dir);
            tasks::open_path(&dir);
            return;
        }
        Action::StopRecording => return stop_recording(&shared),
        Action::PauseRecording => return pause_recording(&shared),
        Action::RecordVideo | Action::RecordGif | Action::RecordCustomRegion | Action::RecordGifCustomRegion | Action::RecordActiveWindow | Action::RecordGifActiveWindow
            if recording =>
        {
            return stop_recording(&shared)
        }
        Action::UploadUrl => return tasks::after_saves(move || upload_link(&shared)),
        Action::StopUploads => {
            crate::upload::stop_all();
            return shared.send(Event::Status("Uploads stopped.".into()));
        }
        Action::MonitorTest => return crate::screens::monitor_test(),
        Action::MouseHighlighter => return crate::screens::toggle_highlighter(),
        Action::ActionsToolbar => {
            let s = shared.settings();
            let was = crate::screens::toolbar_place();
            crate::screens::toggle_toolbar(s.toolbar_actions.clone(), s.toolbar_place);
            if let Ok(mut st) = shared.settings.lock() {
                st.toolbar_open = was.is_none();
                if was.is_some() {
                    st.toolbar_place = was;
                }
            }
            return;
        }
        Action::TrayMenu => return tray_menu(HOST_HWND.load(Ordering::SeqCst) as HWND),
        Action::UploadClipboard => return upload_clipboard(&shared),
        Action::ClipboardPreview => {
            // Over a fullscreen game nothing pops up: it waits in Sharecrab's window.
            let game = shared.settings().never_leave_fullscreen && !from_ui && crate::gamecap::fullscreen_foreground().is_some();
            if game {
                message("Clipboard ready to upload", "Open Sharecrab to see it and upload it.");
            } else {
                show_main();
            }
            return tasks::after_saves(move || shared.send(Event::ClipboardPreview(!game)));
        }
        Action::RulerBar => {
            if !from_ui && !crate::rulerbar::ruler_open() && crate::gamecap::fullscreen_foreground().is_some() && shared.settings().never_leave_fullscreen {
                return message("Ruler bar", "It opens once the game isn't fullscreen (it would take the game out of fullscreen).");
            }
            return crate::rulerbar::toggle_ruler();
        }
        Action::AutoCapture => return toggle_auto_capture(&shared),
        Action::AbortRecording => {
            if cancel_pending(&shared) {
                return;
            }
            let rec = HOST.with(|h| h.borrow_mut().as_mut().and_then(|x| x.recording.take()));
            if let Some(rec) = rec {
                recording_over();
                finish_later(crate::record::abort(shared.clone(), rec));
            }
            return;
        }
        Action::PinClipboard => {
            return tasks::after_saves(move || match tasks::from_clipboard(|mut c| c.get_image().ok()) {
                Some(i) => match RgbaImage::from_raw(i.width as u32, i.height as u32, i.bytes.into_owned()) {
                    Some(img) => shared.send(Event::Pin(Box::new(img))),
                    None => shared.send(Event::Failed("The copied picture couldn't be read.".into())),
                },
                None => shared.send(Event::Failed("There's no picture on the clipboard.".into())),
            });
        }
        Action::ClosePins => return shared.send(Event::ClosePins),
        Action::TopMost => return toggle_top_most(&shared),
        Action::Borderless => return toggle_borderless(&shared),
        Action::DisableHotkeys => {
            let off = !HOTKEYS_OFF.fetch_xor(true, Ordering::SeqCst);
            shared.send(Event::Status(if off { "Hotkeys are off. The same hotkey switches them on again." } else { "Hotkeys are on again." }.into()));
            reload_hotkeys();
            return;
        }
        Action::OpenHistory | Action::OpenImageHistory | Action::OpenEditor | Action::OpenTools | Action::BorderlessPicker | Action::VideoConverter => {
            show_main();
            return shared.send(Event::OpenPage(action));
        }
        Action::Exit => return shared.send(Event::Exit { ask: true }),
        _ => {}
    }
    let delay = shared.settings().capture_delay_secs.clamp(0.0, 60.0);
    if delay > 0.0 && !matches!(action, Action::RecordVideo | Action::RecordGif | Action::RecordCustomRegion | Action::RecordGifCustomRegion | Action::RecordActiveWindow | Action::RecordGifActiveWindow) {
        capture_later(action, from_ui, delay);
    } else {
        capture_now(shared, action, from_ui, false);
    }
}

/// A capture waits out its delay.
static DELAYED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Capture after the delay. Meanwhile everything else goes on; Esc calls it off, and another capture
/// takes its place.
unsafe fn capture_later(action: Action, from_ui: bool, secs: f32) {
    DELAYED.store(true, Ordering::SeqCst);
    let hidden = from_ui && put_away(main_window());
    HOST.with(|h| {
        if let Some(host) = h.borrow_mut().as_mut() {
            let hidden = hidden || host.delayed.as_ref().is_some_and(|d| d.hidden);
            host.delayed = Some(Delayed { action, from_ui, hidden });
        }
    });
    // (A moment more for the window to be gone from the screen.)
    let ms = secs * 1000.0 + if hidden { 250.0 } else { 0.0 };
    SetTimer(HOST_HWND.load(Ordering::SeqCst) as HWND, DELAY_TIMER, ms as u32, None);
}

unsafe fn delay_over() {
    let h = HOST_HWND.load(Ordering::SeqCst) as HWND;
    // Another capture, or the tray menu, is finished first.
    if BUSY.load(Ordering::SeqCst) || IN_TRAY_MENU.load(Ordering::SeqCst) {
        SetTimer(h, DELAY_TIMER, 50, None);
        return;
    }
    KillTimer(h, DELAY_TIMER);
    if let Some((shared, d)) = HOST.with(|h| h.borrow_mut().as_mut().and_then(|x| Some((x.shared.clone(), x.delayed.take()?)))) {
        capture_now(shared, d.action, d.from_ui, d.hidden);
    }
}

unsafe fn call_off_delay() {
    KillTimer(HOST_HWND.load(Ordering::SeqCst) as HWND, DELAY_TIMER);
    let Some((shared, d)) = HOST.with(|h| h.borrow_mut().as_mut().and_then(|x| Some((x.shared.clone(), x.delayed.take()?)))) else { return };
    if d.hidden {
        // (Not in front: Esc can have been meant for another program too.)
        ShowWindow(main_window(), SW_SHOWNA);
    }
    set_busy(false);
    shared.send(Event::Status("The capture was called off.".into()));
}

/// Move our own window out of the way. Whether it was there.
unsafe fn put_away(main: HWND) -> bool {
    let shown = !main.is_null() && IsWindowVisible(main) != 0 && IsIconic(main) == 0;
    if shown {
        ShowWindow(main, SW_HIDE);
    }
    shown
}

/// `hidden`: Sharecrab's window was put away already, and comes back afterwards.
unsafe fn capture_now(shared: Arc<Shared>, action: Action, from_ui: bool, hidden: bool) {
    let main = main_window();
    set_busy(true);
    crate::livepick::take_left();
    // Move our own window out of the way when the capture was started from it.
    let away = from_ui && put_away(main);
    if away {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let hide = hidden || away;
    // For the file name: read before the area picker is in front.
    let front = program_in_front();
    let settings = shared.settings();
    let cursor = settings.show_cursor;
    // A fullscreen game in front: show nothing and take no focus, so the game keeps running.
    let game = if settings.never_leave_fullscreen && !from_ui { crate::gamecap::fullscreen_foreground() } else { None };
    if let Some(mon) = game {
        game_action(&shared, action, mon, cursor, &settings, front);
        if hide {
            ShowWindow(main, SW_SHOWNA);
        }
        set_busy(false);
        return;
    }
    match action {
        Action::Fullscreen => {
            let r = capture::virtual_screen();
            finish(&shared, screen_picture(r, cursor), front, false, "Entire screen");
        }
        Action::ActiveMonitor => {
            let r = capture::cursor_monitor();
            finish(&shared, screen_picture(r, cursor), front, false, "Active monitor");
        }
        Action::ActiveWindow => {
            let w = capture::foreground_window();
            match capture::window_rect(w) {
                Some(r) => {
                    finish_with(&shared, window_picture(w, r, &settings, hide), name_info(w), true, "Active window");
                }
                None => shared.send(Event::Failed("No active window to capture.".into())),
            }
        }
        Action::LastRegion if settings.last_region.is_some() => {
            let [x, y, w, h] = settings.last_region.unwrap_or_default();
            let r = Rect { x, y, w, h };
            finish(&shared, screen_picture(r, cursor), front, false, "Last region");
        }
        Action::ScrollingCapture => {
            if let Some((screen, full)) = whole_screen(&shared) {
                let skip = [HOST_HWND.load(Ordering::SeqCst)];
                SCROLL_OK.with(|c| c.set(true));
                let picked = select_region(&full, screen, capture::visible_windows(&skip));
                SCROLL_OK.with(|c| c.set(false));
                if let Some(sel) = picked {
                    let info = picked_info(sel, front);
                    let wheel = SCROLL_ASKED.with(|a| a.take()).unwrap_or(0);
                    let crop = image::imageops::crop_imm(&full, (sel.x - screen.x) as u32,
                        (sel.y - screen.y) as u32, sel.w as u32, sel.h as u32).to_image();
                    let start = ScrollStart { first: Some(crop), by_hand: wheel != 0, hold: wheel != 0, wheel };
                    match scrolling_capture(&shared, sel, start) {
                        Some(img) => finish(&shared, Some(img), info, false, "Scrolling capture"),
                        None => {}
                    }
                }
            }
        }
        Action::AnalyzeImage | Action::PinRegion => {
            if let Some((screen, full)) = whole_screen(&shared) {
                let skip = [HOST_HWND.load(Ordering::SeqCst)];
                if let Some(sel) = select_region(&full, screen, capture::visible_windows(&skip)) {
                    let crop = image::imageops::crop_imm(&full, (sel.x - screen.x) as u32, (sel.y - screen.y) as u32, sel.w as u32, sel.h as u32).to_image();
                    if action == Action::PinRegion {
                        shared.send(Event::Pin(Box::new(crop)));
                    } else {
                        tasks::start_analysis(shared.clone(), crop);
                    }
                }
            }
        }
        Action::Ruler => {
            if let Some((screen, full)) = whole_screen(&shared) {
                if let Some(sel) = select_region(&full, screen, Vec::new()) {
                    let d = ((sel.w as f64).powi(2) + (sel.h as f64).powi(2)).sqrt();
                    let angle = (sel.h as f64).atan2(sel.w as f64).to_degrees();
                    let text = format!("{} \u{00D7} {} px", sel.w, sel.h);
                    let shared = shared.clone();
                    tasks::after_saves(move || {
                        let copied = if tasks::copy_text(&text) { " (copied)" } else { "" };
                        shared.send(Event::Status(format!("{text}{copied} \u{00B7} from {}, {} \u{00B7} diagonal {d:.0} px at {angle:.1}\u{00B0}", sel.x, sel.y)));
                    });
                }
            }
        }
        Action::CustomRegion => {
            if let Some(r) = fixed_region(&shared) {
                finish(&shared, screen_picture(r, cursor), front, false, "Fixed region");
            }
        }
        Action::RecordCustomRegion | Action::RecordGifCustomRegion => {
            if let Some(r) = fixed_region(&shared) {
                begin_recording(&shared, &settings, Planned { area: r, gif: action == Action::RecordGifCustomRegion, window: None, game: false, info: front });
            }
        }
        Action::RecordActiveWindow | Action::RecordGifActiveWindow => {
            let w = capture::foreground_window();
            match capture::window_rect(w).and_then(|r| r.intersect(&capture::virtual_screen())) {
                Some(r) => begin_recording(&shared, &settings, Planned { area: r, gif: action == Action::RecordGifActiveWindow, window: capture::picked_window(w, r), game: false, info: name_info(w) }),
                None => shared.send(Event::Failed("No active window to record.".into())),
            }
        }
        Action::Region | Action::LastRegion => {
            if let Some((screen, full)) = whole_screen(&shared) {
                let skip = [HOST_HWND.load(Ordering::SeqCst)];
                let windows = capture::visible_windows(&skip);
                // Turning the wheel while dragging starts a scrolling capture of the area.
                SCROLL_OK.with(|c| c.set(true));
                let picked = select_region(&full, screen, windows);
                SCROLL_OK.with(|c| c.set(false));
                if let Some(sel) = picked {
                    if let Ok(mut s) = shared.settings.lock() {
                        s.last_region = Some([sel.x, sel.y, sel.w, sel.h]);
                    }
                    let crop = image::imageops::crop_imm(
                        &full,
                        (sel.x - screen.x) as u32,
                        (sel.y - screen.y) as u32,
                        sel.w as u32,
                        sel.h as u32,
                    )
                    .to_image();
                    let info = picked_info(sel, front);
                    if let Some(wheel) = SCROLL_ASKED.with(|a| a.take()) {
                        // Keep the pre-wheel frame even if the page is already moving.
                        let start = ScrollStart { first: Some(crop), by_hand: true, hold: true, wheel };
                        if let Some(img) = scrolling_capture(&shared, sel, start) {
                            finish(&shared, Some(img), info, false, "Scrolling capture");
                        }
                    } else {
                        // A window was clicked: only that window.
                        let window = window_alone(sel, false);
                        finish_with(&shared, now_or_later(hide, move || window.and_then(|w| w()).or(Some(crop))), info, false, "Region");
                    }
                }
            }
        }
        Action::RegionLive => {
            // Picked on the live screen; the picture is taken once the layer is gone.
            let screen = capture::virtual_screen();
            let skip = [HOST_HWND.load(Ordering::SeqCst)];
            if let Some(sel) = crate::livepick::pick(screen, capture::visible_windows(&skip)) {
                if let Ok(mut s) = shared.settings.lock() {
                    s.last_region = Some([sel.x, sel.y, sel.w, sel.h]);
                }
                let info = picked_info(sel, front);
                // Let the screen redraw without the layer (two frames at 60 Hz and more).
                std::thread::sleep(std::time::Duration::from_millis(60));
                if let Some(wheel) = crate::livepick::take_scroll() {
                    // The wheel turned while dragging: a scrolling capture of the area.
                    let start = ScrollStart { first: None, by_hand: true, hold: true, wheel };
                    if let Some(img) = scrolling_capture(&shared, sel, start) {
                        finish(&shared, Some(img), info, false, "Scrolling capture");
                    }
                } else {
                    match window_alone(sel, cursor) {
                        Some(w) => finish_with(&shared, now_or_later(hide, move || w().or_else(|| capture::grab(sel, cursor))), info, false, "Region"),
                        None => finish(&shared, screen_picture(sel, cursor), info, false, "Region"),
                    }
                }
            }
        }
        Action::ColorPicker => {
            if let Some((screen, full)) = whole_screen(&shared) {
                if let Some((x, y)) = pick_point(&full, screen) {
                    let p = full.get_pixel((x - screen.x) as u32, (y - screen.y) as u32);
                    let hex = format!("#{:02X}{:02X}{:02X}", p[0], p[1], p[2]);
                    let shared = shared.clone();
                    tasks::after_saves(move || {
                        let copied = tasks::copy_text(&hex);
                        shared.send(Event::ColorPicked(hex, copied));
                    });
                }
            }
        }
        Action::QrScan => {
            if let Some((screen, full)) = whole_screen(&shared) {
                let skip = [HOST_HWND.load(Ordering::SeqCst)];
                let windows = capture::visible_windows(&skip);
                if let Some(sel) = select_region(&full, screen, windows) {
                    let crop = image::imageops::crop_imm(&full, (sel.x - screen.x) as u32, (sel.y - screen.y) as u32, sel.w as u32, sel.h as u32).to_image();
                    let shared = shared.clone();
                    tasks::after_saves(move || shared.send(Event::QrFound(crate::extras::qr_read(&crop))));
                }
            }
        }
        Action::Ocr => {
            // Pick an area of the frozen screen, then read its text (nothing is saved).
            if let Some((screen, full)) = whole_screen(&shared) {
                let skip = [HOST_HWND.load(Ordering::SeqCst)];
                let windows = capture::visible_windows(&skip);
                if let Some(sel) = select_region(&full, screen, windows) {
                    let crop = image::imageops::crop_imm(
                        &full,
                        (sel.x - screen.x) as u32,
                        (sel.y - screen.y) as u32,
                        sel.w as u32,
                        sel.h as u32,
                    )
                    .to_image();
                    tasks::start_ocr(shared.clone(), crop);
                }
            }
        }
        Action::RecordVideo | Action::RecordGif => {
            let gif = action == Action::RecordGif;
            if let Some((screen, full)) = whole_screen(&shared) {
                let skip = [HOST_HWND.load(Ordering::SeqCst)];
                let windows = capture::visible_windows(&skip);
                if let Some(sel) = select_region(&full, screen, windows) {
                    let window = capture::window_picked(sel, &skip).and_then(|w| capture::picked_window(w, sel));
                    begin_recording(&shared, &settings, Planned { area: sel, gif, window, game: false, info: picked_info(sel, front) });
                }
            }
        }
        _ => {}
    }
    if hide {
        // (Behind the program that came to the front while an area was picked.)
        ShowWindow(main, if crate::livepick::take_left() { SW_SHOWNA } else { SW_SHOW });
    }
    set_busy(false);
}

/// A picked area that is a window (clicked in region selection): only that window, as the
/// active-window capture takes it, so its see-through border and whatever is behind or in front of
/// it stay out, and its round corners are see-through. None for any other area.
unsafe fn window_alone(sel: Rect, cursor: bool) -> Option<impl FnOnce() -> Option<RgbaImage> + Send> {
    let w = capture::window_picked(sel, &[HOST_HWND.load(Ordering::SeqCst)])?;
    let (drawn, round) = (capture::window_only(w, sel, cursor), capture::corner_radius(w));
    Some(move || {
        let mut img = drawn()?;
        if let Some(rad) = round {
            crate::imgtools::round_corners(&mut img, rad);
        }
        crate::applog::line("Picked window drawn by itself.");
        Some(img)
    })
}

/// Makes a picture on another thread, begun at once; what this returns waits for it. `now`: it's made
/// here, as Sharecrab's window comes back right after this and could be in it.
fn now_or_later(now: bool, picture: impl FnOnce() -> Option<RgbaImage> + Send + 'static) -> Box<dyn FnOnce() -> Option<RgbaImage> + Send> {
    if now {
        let picture = picture();
        return Box::new(move || picture);
    }
    let made = std::thread::spawn(picture);
    Box::new(move || made.join().ok().flatten())
}

/// Captures while a fullscreen game is in front: no area picker and no windows, so the game
/// never loses focus. The game's screen is read through the graphics driver (GDI if it can't).
unsafe fn game_action(shared: &Arc<Shared>, action: Action, mon: Rect, cursor: bool, settings: &crate::settings::Settings, front: NameInfo) {
    let game_screen = || crate::gamecap::grab_monitor(mon).or_else(|| capture::grab(mon, false));
    // The whole desktop with the game's monitor read through the driver.
    let everything = |r: Rect| -> Option<RgbaImage> {
        let mut full = capture::grab(r, cursor)?;
        if let Some(g) = crate::gamecap::grab_monitor(mon) {
            if g.width() as i32 == mon.w && g.height() as i32 == mon.h {
                image::imageops::replace(&mut full, &g, (mon.x - r.x) as i64, (mon.y - r.y) as i64);
            }
        }
        Some(full)
    };
    match action {
        Action::Fullscreen => {
            finish(shared, everything(capture::virtual_screen()), front, false, "Entire screen");
        }
        Action::ActiveMonitor | Action::ActiveWindow => {
            finish(shared, game_screen(), front, true, "Game");
        }
        Action::LastRegion if settings.last_region.is_some() => {
            let [x, y, w, h] = settings.last_region.unwrap_or_default();
            let r = Rect { x, y, w, h };
            let screen = capture::virtual_screen();
            let crop = everything(screen).and_then(|full| {
                let r = r.intersect(&screen)?;
                Some(image::imageops::crop_imm(&full, (r.x - screen.x) as u32, (r.y - screen.y) as u32, r.w as u32, r.h as u32).to_image())
            });
            finish(shared, crop, front, false, "Last region");
        }
        Action::Region | Action::LastRegion | Action::RegionLive => {
            // Picking an area would take the game out of fullscreen: take the whole game screen.
            finish(shared, game_screen(), front, true, "Game");
            shared.send(Event::Status("Fullscreen game: took the whole game screen without leaving the game.".into()));
        }
        Action::AnalyzeImage => match game_screen() {
            Some(img) => tasks::start_analysis(shared.clone(), img),
            None => shared.send(Event::Failed("Couldn't read the game's screen.".into())),
        },
        Action::QrScan => match game_screen() {
            Some(img) => {
                let shared = shared.clone();
                tasks::after_saves(move || shared.send(Event::QrFound(crate::extras::qr_read(&img))));
            }
            None => shared.send(Event::Failed("Couldn't read the game's screen.".into())),
        },
        Action::Ocr => match game_screen() {
            Some(img) => tasks::start_ocr(shared.clone(), img),
            None => shared.send(Event::Failed("Couldn't read the game's screen.".into())),
        },
        Action::CustomRegion if settings.custom_region.is_some() => {
            let [x, y, w, h] = settings.custom_region.unwrap_or_default();
            let screen = capture::virtual_screen();
            let crop = everything(screen).and_then(|full| {
                let r = Rect { x, y, w, h }.intersect(&screen)?;
                Some(image::imageops::crop_imm(&full, (r.x - screen.x) as u32, (r.y - screen.y) as u32, r.w as u32, r.h as u32).to_image())
            });
            finish(shared, crop, front, false, "Fixed region");
        }
        Action::CustomRegion => finish(shared, game_screen(), front, true, "Game"),
        Action::RecordVideo | Action::RecordGif | Action::RecordCustomRegion | Action::RecordGifCustomRegion | Action::RecordActiveWindow | Action::RecordGifActiveWindow => {
            let gif = matches!(action, Action::RecordGif | Action::RecordGifCustomRegion | Action::RecordGifActiveWindow);
            begin_recording(shared, settings, Planned { area: mon, gif, window: None, game: true, info: front });
        }
        _ => {}
    }
}

static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A capture is being made, or waits out its delay.
pub fn busy() -> bool {
    BUSY.load(Ordering::SeqCst) || DELAYED.load(Ordering::SeqCst)
}

fn set_busy(b: bool) {
    BUSY.store(b, Ordering::SeqCst);
    DELAYED.store(HOST.with(|h| h.borrow().as_ref().is_some_and(|x| x.delayed.is_some())), Ordering::SeqCst);
    HOST.with(|h| {
        if let Some(host) = h.borrow_mut().as_mut() {
            host.busy = b;
            if !b {
                host.shared.send(Event::CaptureOver);
            }
        }
    });
}

unsafe fn stop_recording(shared: &Arc<Shared>) {
    if cancel_pending(shared) {
        return;
    }
    let rec = HOST.with(|h| h.borrow_mut().as_mut().and_then(|x| x.recording.take()));
    if let Some(rec) = rec {
        recording_over();
        finish_later(crate::record::stop(shared.clone(), rec));
    }
}

/// A recording that's still being written after it was stopped: Sharecrab waits for it at its end,
/// and replay until the screen is free again.
fn finish_later(job: std::thread::JoinHandle<()>) {
    HOST.with(|h| {
        if let Some(host) = h.borrow_mut().as_mut() {
            host.finishing.retain(|j| !j.is_finished());
            host.finishing.push(job);
        }
    });
}

/// How a scrolling capture starts.
#[derive(Default)]
struct ScrollStart {
    /// The area as it was before scrolling (from the region picker's picture).
    first: Option<RgbaImage>,
    /// The person scrolls (else the setting decides).
    by_hand: bool,
    /// Started by holding the button and turning the wheel: letting go finishes it.
    hold: bool,
    /// The wheel turn that started it, passed on to the page (0 = none).
    wheel: i32,
}

/// Is the main mouse button held (physically; swapped buttons count right).
unsafe fn main_button_held() -> bool {
    let vk = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
    GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0
}

/// Scroll the page under an area and join its pictures into one long one. Stops at the end of the
/// page, when Esc is pressed, or at 30,000 pixels. The pointer is put over the area to scroll it
/// and put back afterwards.
unsafe fn scrolling_capture(shared: &Arc<Shared>, area: Rect, start: ScrollStart) -> Option<RgbaImage> {
    // Shift and the wheel scroll sideways: then everything below is done with rows and columns
    // swapped. Known from the page's first move on.
    let sideways = std::cell::Cell::new(false);
    let turn = |r: Rect| if sideways.get() { crate::scrollui::turned(r) } else { r };
    // Use the same capture path as the picker, including DirectComposition windows.
    let take = |r: Rect| capture::grab(r, false).map(|p| if sideways.get() { crate::scroll::turned(&p) } else { p });
    let grab = || take(area);
    let shift_held = || GetAsyncKeyState(VK_SHIFT as i32) as u16 & 0x8000 != 0;
    let mut shift = shift_held();
    let pause = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
    let mut auto = !start.by_hand && !shared.settings().scroll_yourself;
    let mut back = POINT { x: 0, y: 0 };
    GetCursorPos(&mut back);
    let mut moved_pointer = false;
    // The pointer over the page, so the wheel turns reach it (only when Sharecrab scrolls).
    let mut point_at_page = |moved: &mut bool| {
        if !*moved {
            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            back = p;
            *moved = true;
        }
        SetCursorPos(area.x + area.w / 2, area.y + area.h / 2);
        std::thread::sleep(std::time::Duration::from_millis(150));
    };
    if auto {
        point_at_page(&mut moved_pointer);
    }
    let Some(first) = start.first.or_else(grab) else {
        shared.send(Event::Failed("Nothing could be captured there.".into()));
        return None;
    };
    let mut stitch = crate::scroll::Stitch::new(first);
    stitch.upward = start.wheel > 0;
    let monitor = crate::capture::monitors().into_iter()
        .find(|r| r.contains(area.x + area.w / 2, area.y + area.h / 2))
        .unwrap_or_else(crate::capture::cursor_monitor);
    // How far the page reaches beyond the area, seen as it moves (for the outline). First looked
    // at before anything scrolls, with Shift also from side to side.
    let around = || take(turn(Rect { y: turn(monitor).y, h: turn(monitor).h, ..turn(area) }));
    let mut page = (area.y, area.y + area.h);
    let mut seen = around();
    let mut seen_across = None;
    if shift {
        sideways.set(true);
        seen_across = around();
        sideways.set(false);
    }
    let mut look_at = std::time::Instant::now();
    if start.wheel != 0 {
        // The turn that started it goes on to the page under the pointer.
        let mut wheel: INPUT = std::mem::zeroed();
        wheel.r#type = INPUT_MOUSE;
        wheel.Anonymous.mi.dwFlags = MOUSEEVENTF_WHEEL;
        wheel.Anonymous.mi.mouseData = start.wheel as u32;
        SendInput(1, &wheel, std::mem::size_of::<INPUT>() as i32);
    }
    let mut released_at: Option<std::time::Instant> = None;
    // The bar: progress and buttons, left out of the pictures. Without it, Esc and hotkeys still work.
    let bar = crate::scrollui::show(area, auto);
    // The area outlined while it's captured, so it's clear what is being taken.
    let mut outline = crate::scrollui::outline(area, monitor, false);
    shared.send(Event::Status("Scrolling capture: scroll for yourself or let Sharecrab scroll; Done or the same hotkey finishes, Esc keeps what's joined, Cancel throws it away.".into()));
    let scroll_hotkeys: Vec<usize> = shared.settings().hotkeys.iter().enumerate().filter(|(_, k)| k.action == Action::ScrollingCapture).map(|(i, _)| i + 1).collect();
    let (mut notches, mut still) = (1i32, 0);
    let mut gap = false;
    let mut last_wheel = std::time::Instant::now();
    let mut last_move = last_wheel;
    let mut waiting = false;
    let mut travel = 0u32;
    let mut cancelled = false;
    // Frequent intermediate frames need not shorten the maximum page length.
    while stitch.height() < LONGEST_SCROLL {
        if crate::scrollui::pump().iter().any(|i| scroll_hotkeys.contains(i)) {
            break;
        }
        if let Some(b) = bar {
            let text = if start.hold && !gap && !auto {
                format!("Keep holding and scroll \u{00B7} {} px \u{00B7} let go to finish", stitch.height())
            } else {
                crate::scrollui::status(auto, stitch.height(), stitch.shots, gap)
            };
            let direction = match (sideways.get(), stitch.upward) {
                (false, true) => "↑",
                (false, false) => "↓",
                (true, true) => "←",
                (true, false) => "→",
            };
            crate::scrollui::update(b, &format!("{direction} {text}"), auto);
        }
        if let Some(o) = &outline {
            let (above, below) = stitch.beyond();
            if (above, below) != (0, 0) && std::time::Instant::now() >= look_at {
                let began = std::time::Instant::now();
                let now = around();
                let screen = turn(monitor);
                if let Some((first, end)) = seen.as_ref().zip(now.as_ref()).and_then(|(a, b)| crate::scroll::page_rows(a, b)) {
                    // (Inside the screen by the frame's own width, so it stays in sight.)
                    page = (page.0.min((screen.y + first).max(screen.y + 3)), page.1.max((screen.y + end).min(screen.y + screen.h - 3)));
                }
                seen = now;
                // A big area takes longer to look at: then less often, so no scrolling is missed.
                look_at = std::time::Instant::now() + (began.elapsed() * 10).max(std::time::Duration::from_millis(100));
            }
            o.go(turn(crate::scrollui::extent(turn(area), page, above, below)));
        }
        match crate::scrollui::take() {
            Some(crate::scrollui::Command::Done) => break,
            Some(crate::scrollui::Command::Cancel) => {
                cancelled = true;
                break;
            }
            Some(crate::scrollui::Command::Reverse) => {
                stitch.upward = !stitch.upward;
                auto = true;
                (still, notches) = (0, 1);
                waiting = false;
                point_at_page(&mut moved_pointer);
                continue;
            }
            Some(crate::scrollui::Command::Switch) => {
                auto = !auto;
                still = 0;
                waiting = false;
                if auto {
                    point_at_page(&mut moved_pointer);
                }
                continue;
            }
            None => {}
        }
        if GetAsyncKeyState(VK_ESCAPE as i32) as u16 & 0x8000 != 0 {
            break;
        }
        if start.hold && !auto {
            // Let go (for a moment, not a flicker) and it's done, with what's on screen now.
            if main_button_held() {
                released_at = None;
            } else if released_at.get_or_insert_with(std::time::Instant::now).elapsed().as_millis() >= 120 {
                break;
            }
        }
        // Sample throughout each wheel gesture. A single settled frame can be a
        // whole viewport away, even when the intermediate frames overlap.
        if auto && !waiting {
            let mut wheel: INPUT = std::mem::zeroed();
            wheel.r#type = INPUT_MOUSE;
            // (A sideways wheel counts the other way: to the right is more.)
            wheel.Anonymous.mi.dwFlags = if sideways.get() { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL };
            wheel.Anonymous.mi.mouseData = (if stitch.upward != sideways.get() { 120 * notches } else { -120 * notches }) as u32;
            if SendInput(1, &wheel, std::mem::size_of::<INPUT>() as i32) != 1 {
                auto = false;
                gap = true;
                if bar.is_none() { break; }
                continue;
            }
            last_wheel = std::time::Instant::now();
            waiting = true;
            travel = 0;
        }
        pause(22);
        shift |= shift_held();
        let Some(now) = grab() else { gap = true; break };
        if &now == stitch.last() {
            gap = false;
        } else {
            let joined = stitch.join(now, shift);
            if stitch.sideways && !sideways.replace(true) {
                page = (area.x, area.x + area.w);
                outline = crate::scrollui::outline(area, monitor, true);
                seen = seen_across.take().or_else(around);
            }
            match joined {
                Some(dy) => {
                    gap = false;
                    if dy != 0 {
                        last_move = std::time::Instant::now();
                        travel += dy;
                    }
                }
                None => gap = true,
            }
        }
        if !auto || last_wheel.elapsed().as_millis() < 220 || last_move.elapsed().as_millis() < 100 {
            continue;
        }
        waiting = false;
        if gap {
            // Do not issue more wheel events after a missed join. They only widen the gap.
            auto = false;
            if bar.is_none() { break; }
        } else if travel == 0 {
            still += 1;
            if still >= 2 {
                auto = false;
                still = 0;
                if bar.is_none() { break; }
            }
        } else {
            still = 0;
            let length = turn(area).h as u32;
            if travel < length / 5 {
                notches = (notches + 1).min(3);
            } else if travel > length / 2 {
                notches = 1;
            }
        }
    }
    // Done, the hotkey and mouse release can all precede the final animation frames.
    if !cancelled && stitch.height() < LONGEST_SCROLL {
        let mut quiet = 0;
        for _ in 0..12 {
            pause(25);
            let Some(frame) = grab() else { gap = true; break };
            if &frame == stitch.last() {
                gap = false;
                quiet += 1;
                if quiet >= 4 { break; }
            } else {
                quiet = 0;
                gap = stitch.join(frame, shift).is_none();
                sideways.set(stitch.sideways);
            }
            if stitch.height() >= LONGEST_SCROLL { break; }
        }
    }
    drop(outline);
    if let Some(b) = bar {
        DestroyWindow(b);
    }
    if moved_pointer {
        SetCursorPos(back.x, back.y);
    }
    if cancelled {
        shared.send(Event::Status("Scrolling capture cancelled.".into()));
        return None;
    }
    if stitch.shots == 1 && !gap {
        // Nothing scrolled (a short page, or stopped right away): the selection is still a capture.
        shared.send(Event::Status("The page didn't scroll, so the selected area was saved.".into()));
        return Some(stitch.finish());
    }
    if stitch.shots == 1 {
        shared.send(Event::Failed("No scrolling overlap found. Select a taller area inside the page and scroll in smaller steps.".into()));
        return None;
    }
    if stitch.height() >= LONGEST_SCROLL {
        shared.send(Event::Status(format!("The scrolling capture stopped at its limit: {LONGEST_SCROLL} pixels.")));
    } else if gap {
        shared.send(Event::Status("Only the continuous part of the scrolling capture could be joined.".into()));
    }
    Some(stitch.finish())
}

/// A scrolling capture ends at this many pixels.
const LONGEST_SCROLL: u32 = 30_000;

/// The window with see-through corners and its shadow: it's photographed over white and over
/// black (a plain window put right behind it for a moment), and the difference gives how
/// see-through each pixel is.
unsafe fn transparent_window(hwnd: HWND, r: Rect) -> Option<RgbaImage> {
    let screen = capture::virtual_screen();
    let area = Rect { x: r.x - 32, y: r.y - 32, w: r.w + 64, h: r.h + 64 }.intersect(&screen)?;
    let class = wide("SharecrabBackdrop");
    let hinst = GetModuleHandleW(null());
    let wc = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: hinst, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
    RegisterClassW(&wc);
    let shot = |colour: u32| -> Option<RgbaImage> {
        let back = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), null(), WS_POPUP, area.x, area.y, area.w, area.h, null_mut(), null_mut(), hinst, null());
        if back.is_null() {
            return None;
        }
        // Right behind the window, without taking the focus.
        SetWindowPos(back, hwnd, area.x, area.y, area.w, area.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let dc = GetDC(back);
        let brush = CreateSolidBrush(colour);
        let rc = RECT { left: 0, top: 0, right: area.w, bottom: area.h };
        FillRect(dc, &rc, brush);
        DeleteObject(brush as _);
        ReleaseDC(back, dc);
        std::thread::sleep(std::time::Duration::from_millis(120));
        let img = capture::grab(area, false);
        DestroyWindow(back);
        img
    };
    let white = shot(0x00FF_FFFF)?;
    let black = shot(0)?;
    std::thread::sleep(std::time::Duration::from_millis(30));
    let mut out = RgbaImage::new(area.w as u32, area.h as u32);
    for ((o, w), b) in out.pixels_mut().zip(white.pixels()).zip(black.pixels()) {
        let diff = (0..3).map(|c| w[c] as i32 - b[c] as i32).max().unwrap_or(0).clamp(0, 255);
        let a = 255 - diff;
        if a == 0 {
            continue;
        }
        // Over black, a colour c with see-through a shows as c × a.
        for c in 0..3 {
            o[c] = ((b[c] as i32 * 255 + a / 2) / a).min(255) as u8;
        }
        o[3] = a as u8;
    }
    // Only as big as what's not fully see-through.
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in out.enumerate_pixels() {
        if p[3] > 2 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    (x0 <= x1).then(|| image::imageops::crop_imm(&out, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image())
}

/// What is to be recorded. `game`: a fullscreen game, read through the driver, with no bar over it.
#[derive(Clone)]
struct Planned {
    area: Rect,
    gif: bool,
    window: Option<capture::PickedWindow>,
    game: bool,
    info: NameInfo,
}

/// Start recording now, or after the start delay.
unsafe fn begin_recording(shared: &Arc<Shared>, settings: &crate::settings::Settings, plan: Planned) {
    let wait = settings.record_delay_secs.min(60) as u64;
    if wait > 0 {
        HOST.with(|h| {
            if let Some(host) = h.borrow_mut().as_mut() {
                host.pending = Some((plan.clone(), std::time::Instant::now() + std::time::Duration::from_secs(wait)));
            }
        });
        shared.send(Event::Recording(true));
        recording_begins(settings, plan.area, plan.game);
    } else {
        start_recording(shared, plan);
    }
}

/// The fixed region from the settings (kept on the screens there are now). Without one yet, it's
/// picked once on screen and kept.
unsafe fn fixed_region(shared: &Arc<Shared>) -> Option<Rect> {
    let screen = capture::virtual_screen();
    if let Some([x, y, w, h]) = shared.settings().custom_region {
        let on_screen = Rect { x, y, w, h }.intersect(&screen).filter(|r| r.w > 1 && r.h > 1);
        if on_screen.is_none() {
            shared.send(Event::Failed("Your fixed region is on a screen that isn't connected. Settings › Capture changes it.".into()));
        }
        return on_screen;
    }
    let (screen, full) = whole_screen(shared)?;
    let skip = [HOST_HWND.load(Ordering::SeqCst)];
    let sel = select_region(&full, screen, capture::visible_windows(&skip))?;
    if let Ok(mut s) = shared.settings.lock() {
        s.custom_region = Some([sel.x, sel.y, sel.w, sel.h]);
    }
    shared.send(Event::Status("Kept as your fixed region; Settings › Capture changes it.".into()));
    Some(sel)
}

unsafe fn start_recording(shared: &Arc<Shared>, plan: Planned) {
    let Planned { area, gif, window, game, info } = plan;
    // Windows lets a program read a screen only once at a time. (It starts again by itself.)
    if stop_replay() {
        shared.send(Event::Status("Replay stops for the recording, and starts again after it.".into()));
    }
    match if game { crate::record::start_game(shared, area, gif, info) } else { crate::record::start(shared, area, gif, window, info) } {
        Ok(rec) => {
            HOST.with(|h| {
                if let Some(host) = h.borrow_mut().as_mut() {
                    host.recording = Some(rec);
                }
            });
            tell_recording();
            shared.send(Event::Recording(true));
            recording_begins(&shared.settings(), area, game);
        }
        Err(e) => {
            recording_over();
            shared.send(Event::Recording(false));
            let folder = shared.settings().screenshots_root();
            shared.send(if tasks::nearly_full(&folder) {
                Event::NotSaved(Box::new(tasks::NotSaved { full: true, says: format!("{} There's no room for a recording.", tasks::is_full(&folder)), folder, held: tasks::Held::Nothing }))
            } else {
                Event::Failed(e)
            });
        }
    }
}

/// The bar (when it's wanted) and the ticking.
unsafe fn recording_begins(s: &crate::settings::Settings, area: Rect, game: bool) {
    RECORDING.store(true, Ordering::SeqCst);
    if let (true, Some(state)) = (s.record_bar && !game, bar_state()) {
        crate::recbar::show(area, state);
    }
    SetTimer(HOST_HWND.load(Ordering::SeqCst) as HWND, REC_TIMER, 200, None);
}

/// A recording runs, or counts down. (One before it may still be being saved.)
pub fn recording() -> bool {
    RECORDING.load(Ordering::SeqCst)
}

static RECORDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

unsafe fn recording_over() {
    RECORDING.store(false, Ordering::SeqCst);
    KillTimer(HOST_HWND.load(Ordering::SeqCst) as HWND, REC_TIMER);
    crate::recbar::hide();
    tell_recording();
}

/// The recording in the tray icon's tip.
fn tell_recording() {
    let now = HOST.with(|h| h.borrow().as_ref().and_then(|x| x.recording.as_ref().map(|r| (r.paused(), r.game, r.microphone()))));
    set_tray_tip(RECORDING_TIP, now.map(|(paused, game, mic)| recording_tip(paused, game, mic)).unwrap_or_default());
}

fn recording_tip(paused: bool, game: bool, mic: bool) -> String {
    let what = match (paused, game) {
        (true, _) => "recording paused",
        (false, true) => "recording the game",
        (false, false) => "recording",
    };
    // (It's open during a pause too.)
    let mic = if mic { ", microphone on" } else { "" };
    let how = match (paused, game) {
        (true, _) => "",
        (false, true) => " (press the hotkey again to stop)",
        (false, false) => " (click tray menu to stop)",
    };
    format!("{what}{mic}{how}")
}

/// A recording counting down is called off.
unsafe fn cancel_pending(shared: &Arc<Shared>) -> bool {
    let had = HOST.with(|h| h.borrow_mut().as_mut().and_then(|x| x.pending.take())).is_some();
    if had {
        recording_over();
        shared.send(Event::Recording(false));
        shared.send(Event::Status("The recording was called off before it started.".into()));
    }
    had
}

fn bar_state() -> Option<crate::recbar::State> {
    HOST.with(|h| {
        let b = h.borrow();
        let host = b.as_ref()?;
        if let Some((_, at)) = &host.pending {
            let left = at.saturating_duration_since(std::time::Instant::now());
            return Some(crate::recbar::State { secs: left.as_secs_f64().ceil() as u64, counting_down: true, ..Default::default() });
        }
        let r = host.recording.as_ref()?;
        Some(crate::recbar::State { secs: r.elapsed().as_secs(), paused: r.paused(), counting_down: false, limit: r.limit, mic: r.microphone() })
    })
}

unsafe fn recording_tick() {
    let Some((shared, due, over)) = HOST.with(|h| {
        let mut b = h.borrow_mut();
        let host = b.as_mut()?;
        let due = host.pending.take_if(|(_, at)| *at <= std::time::Instant::now());
        let over = host.recording.as_mut().is_some_and(|r| r.ended() || r.limit > 0 && r.elapsed().as_secs() >= r.limit);
        Some((host.shared.clone(), due, over))
    }) else {
        return;
    };
    if let Some((plan, _)) = due {
        start_recording(&shared, plan);
        return;
    }
    if over {
        stop_recording(&shared);
        return;
    }
    if let Some(s) = bar_state() {
        crate::recbar::update(s);
    }
    tell_recording();
}

unsafe fn pause_recording(shared: &Arc<Shared>) {
    let now = HOST.with(|h| h.borrow().as_ref().and_then(|x| x.recording.as_ref().map(|r| r.toggle_pause())));
    match now {
        Some(true) => shared.send(Event::Status("Recording paused. The same hotkey or button goes on.".into())),
        Some(false) => shared.send(Event::Status("Recording again.".into())),
        None => {}
    }
    if let Some(s) = bar_state() {
        crate::recbar::update(s);
    }
    tell_recording();
}

// ---------------------------------------------------------------- replay

/// Replay keeps what's on the screen: the tray icon has its dot.
static REPLAY_KEEPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Do at once what the settings say about replay.
pub fn renew_replay() {
    let h = HOST_HWND.load(Ordering::SeqCst);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_REPLAY, 0, 0) };
    }
}

/// Start replay, stop it or start it anew, as the settings want it, but never beside a recording.
/// And tell in the tray what it does. Every start loses what was kept, so without `at_once` it waits
/// until a setting (a volume that's being dragged) stays the same for a second.
unsafe fn look_after_replay(at_once: bool) {
    let Some((wanted, settled, now, may)) = HOST.with(|h| {
        let mut b = h.borrow_mut();
        let host = b.as_mut()?;
        host.finishing.retain(|j| !j.is_finished());
        let wanted = crate::replay::Plan::of(&host.shared.settings());
        let settled = at_once || wanted.is_none() || wanted == host.replay_wanted;
        host.replay_wanted = wanted.clone();
        Some((wanted, settled, host.replay.take(), host.recording.is_none() && host.finishing.is_empty()))
    }) else {
        return;
    };
    let on = wanted.is_some();
    // (Another plan: what was kept goes first.)
    let now = now.filter(|(plan, _)| may && (!settled || wanted.as_ref() == Some(plan)));
    let now = now.or_else(|| {
        let plan = wanted.filter(|_| may)?;
        crate::replay::Replay::start(plan.clone()).ok().map(|r| (plan, r))
    });
    let tip = match &now {
        Some((plan, r)) => replay_tip(&r.state(), plan.seconds, plan.mic.is_some().then(crate::audio::microphone_open)),
        None if on && may => "Replay couldn't start".into(),
        None if on => "Replay waits until the recording is saved".into(),
        None => String::new(),
    };
    let keeps = now.as_ref().is_some_and(|(_, r)| r.state() == crate::replay::State::On);
    HOST.with(|h| {
        if let Some(host) = h.borrow_mut().as_mut() {
            host.replay = now;
        }
    });
    show_replay(keeps, tip);
    let h = HOST_HWND.load(Ordering::SeqCst) as HWND;
    if on {
        SetTimer(h, REPLAY_TIMER, 1000, None);
    } else {
        KillTimer(h, REPLAY_TIMER);
    }
}

/// Whether it ran. Nothing it kept is left.
unsafe fn stop_replay() -> bool {
    // (It ends outside of the borrow: that takes a moment.)
    let was = HOST.with(|h| h.borrow_mut().as_mut().and_then(|x| x.replay.take()));
    let ran = was.is_some();
    drop(was);
    if ran {
        show_replay(false, String::new());
    }
    ran
}

fn show_replay(keeps: bool, tip: String) {
    if REPLAY_KEEPS.swap(keeps, Ordering::SeqCst) != keeps {
        renew_tray();
    }
    set_tray_tip(REPLAY_TIP, tip);
}

/// `mic`: whether the wanted microphone is really open; None when none is wanted.
fn replay_tip(state: &crate::replay::State, seconds: u32, mic: Option<bool>) -> String {
    use crate::replay::State;
    let with = match (state, mic) {
        (State::Starting, _) => return "Replay starts".into(),
        (State::Waiting(why), _) => {
            let mut why = why.chars();
            return format!("Replay waits. {}{}", why.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default(), why.as_str());
        }
        (State::On, None) => "",
        (State::On, Some(true)) => ", microphone listening",
        (State::On, Some(false)) => " without the microphone",
    };
    format!("Replay on{with}: last {seconds} s")
}

/// The tray menu's switch.
unsafe fn switch_replay() {
    let Some(shared) = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.clone())) else { return };
    let s = {
        let Ok(mut s) = shared.settings.lock() else { return };
        let on = !s.replay;
        s.set_replay(on, hotkey_free);
        s.clone()
    };
    s.save();
    look_after_replay(true);
    reload_hotkeys();
    shared.send(Event::Status(if s.replay { "Replay is on." } else { "Replay is off. What it kept is gone." }.into()));
}

unsafe fn save_replay(shared: &Arc<Shared>) {
    let saver = HOST.with(|h| h.borrow().as_ref().and_then(|x| x.replay.as_ref().map(|r| r.1.saver())));
    match saver {
        Some(saver) => {
            crate::record::save_replay(shared.clone(), saver, program_in_front());
        }
        None => shared.send(Event::Failed(
            if shared.settings().replay { "Replay is stopped until the recording is saved: there is nothing to save." } else { "Replay is off. Settings \u{203A} Screen recording switches it on." }.into(),
        )),
    }
}

unsafe fn finish(shared: &Arc<Shared>, img: Option<RgbaImage>, info: NameInfo, window: bool, source: &'static str) {
    let Some(img) = img else {
        shared.send(Event::Failed(UNREAD.into()));
        return;
    };
    finish_with(shared, move || Some(img), info, window, source);
}

/// The same with a picture that is still being made (by the window itself, which can take its time):
/// that is waited for on the thread that saves it.
unsafe fn finish_with(shared: &Arc<Shared>, picture: impl FnOnce() -> Option<RgbaImage> + Send + 'static, mut info: NameInfo, window: bool, source: &'static str) {
    info.at = Some(crate::naming::taken_now());
    let s = shared.settings();
    if s.play_sound {
        crate::extras::play_capture_sound();
    }
    // Windows would pull a fullscreen game out of fullscreen: no menus, windows, editor or pin then.
    let in_game = s.never_leave_fullscreen && crate::gamecap::fullscreen_foreground().is_some();
    let mut steps = tasks::Steps::from(&s);
    if s.quick_task_menu && !in_game {
        match quick_task_menu() {
            Some(chosen) => steps = chosen,
            None => return,
        }
    }
    if in_game {
        (steps.pin, steps.annotate) = (false, false);
    }
    let review = s.after_capture_window && !in_game;
    // (The dialog belongs in front, before Sharecrab's window comes back: that one is waited for here.)
    let here = steps.save_dialog && !review && !steps.annotate;
    let shared = shared.clone();
    let rest = move || {
        let Some(img) = picture() else { return shared.send(Event::Failed(UNREAD.into())) };
        let pending = |steps| crate::editor::Pending { info: info.clone(), window, source: source.into(), steps: Some(steps) };
        if review {
            return shared.send(Event::AfterCaptureWindow(Box::new((img, pending(steps)))));
        }
        if steps.pin {
            shared.send(Event::Pin(Box::new(img.clone())));
        }
        if steps.annotate {
            // The editor's Done button runs the remaining after-capture steps.
            return shared.send(Event::EditCapture(Box::new((img, pending(steps)))));
        }
        tasks::after_capture_with(&shared, img, info, window, source, steps);
    };
    if here {
        tasks::saves_done();
        rest();
    } else {
        tasks::save_in_order(rest);
    }
}

/// The quick task menu: right after a capture, a menu at the pointer says what to do with
/// it. None: called off (the capture is dropped).
unsafe fn quick_task_menu() -> Option<tasks::Steps> {
    let host = HOST_HWND.load(Ordering::SeqCst) as HWND;
    let menu = CreatePopupMenu();
    let tasks = tasks::quick_tasks();
    for (i, (label, _)) in tasks.iter().enumerate() {
        AppendMenuW(menu, MF_STRING, i + 1, wide(label).as_ptr());
    }
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    AppendMenuW(menu, MF_STRING, 999, wide("Cancel").as_ptr());
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    SetForegroundWindow(host);
    let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, 0, host, null()) as usize;
    PostMessageW(host, WM_NULL, 0, 0);
    DestroyMenu(menu);
    tasks.into_iter().nth(id.wrapping_sub(1)).map(|t| t.1)
}

/// A picture of a window that's in front.
unsafe fn window_picture(w: HWND, r: Rect, s: &crate::settings::Settings, now: bool) -> Box<dyn FnOnce() -> Option<RgbaImage> + Send> {
    let cursor = s.show_cursor;
    // See-through corners and the shadow, when wanted (the window must be in front).
    if s.window_transparent {
        let picture = transparent_window(w, r).or_else(|| screen_picture(r, cursor));
        return Box::new(move || picture);
    }
    // Only the window: drawn by itself, so nothing behind it or on top of it comes along (the
    // screen when it can't draw itself, as some games).
    let (drawn, round) = (capture::window_only(w, r, cursor), capture::corner_radius(w));
    now_or_later(now, move || {
        let mut picture = drawn().or_else(|| screen_picture(r, cursor))?;
        // Windows 11's round corners: what shows behind them isn't the window.
        if let Some(rad) = round {
            crate::imgtools::round_corners(&mut picture, rad);
        }
        Some(picture)
    })
}

/// Capture one window: bring it to the front, then take its picture.
unsafe fn capture_window(target: HWND) {
    let Some((shared, main, busy)) = HOST.with(|h| h.borrow().as_ref().map(|x| (x.shared.clone(), main_window(), x.busy))) else {
        return;
    };
    if busy || IsWindow(target) == 0 {
        return;
    }
    set_busy(true);
    let hide = !main.is_null() && IsWindowVisible(main) != 0 && IsIconic(main) == 0;
    if hide {
        ShowWindow(main, SW_HIDE);
    }
    if IsIconic(target) != 0 {
        // (Not waiting for a program that has stopped answering.)
        ShowWindowAsync(target, SW_RESTORE);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while IsIconic(target) != 0 && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    SetForegroundWindow(target);
    std::thread::sleep(std::time::Duration::from_millis(350));
    let s = shared.settings();
    match capture::window_rect(target) {
        Some(r) => finish_with(&shared, window_picture(target, r, &s, hide), name_info(target), true, "Window"),
        None => shared.send(Event::Failed("That window can't be captured (it may be closed or off screen).".into())),
    }
    if hide {
        ShowWindow(main, SW_SHOW);
    }
    set_busy(false);
}

/// Auto capture: a capture every N seconds until switched off.
/// Every hotkey but the one that switches them back on is off.
static HOTKEYS_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Windows made borderless: their style and place before.
static BORDERLESS: std::sync::Mutex<Vec<(isize, isize, Rect)>> = std::sync::Mutex::new(Vec::new());

/// The window in front, if it's a program's (not the desktop, the taskbar or Sharecrab itself).
unsafe fn active_program() -> Option<HWND> {
    let w = GetForegroundWindow();
    if w.is_null() {
        return None;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(w, &mut pid);
    (pid != std::process::id() && !is_shell(w)).then_some(w)
}

/// The desktop or the taskbar.
fn is_shell(w: HWND) -> bool {
    let mut b = [0u16; 64];
    let n = unsafe { GetClassNameW(w, b.as_mut_ptr(), 64) }.max(0) as usize;
    let class = String::from_utf16_lossy(&b[..n]);
    ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"].contains(&class.as_str())
}

/// A window's program and title, for the file name. The desktop, the taskbar and Sharecrab (its viewer
/// too) aren't named as programs.
fn name_info(w: HWND) -> NameInfo {
    let wi = capture::window_info(w);
    let named = !is_shell(w) && !wi.process.to_lowercase().contains("sharecrab");
    NameInfo { process: if named { wi.process } else { String::new() }, title: wi.title, ..Default::default() }
}

/// Those of the program in front.
unsafe fn program_in_front() -> NameInfo {
    active_program().map(name_info).unwrap_or_default()
}

/// Those of the window that was picked; for another area, of the program that was in front.
unsafe fn picked_info(sel: Rect, front: NameInfo) -> NameInfo {
    capture::window_picked(sel, &[HOST_HWND.load(Ordering::SeqCst)]).map(|w| name_info(w)).unwrap_or(front)
}

unsafe fn toggle_top_most(shared: &Arc<Shared>) {
    let Some(w) = active_program() else { return };
    let on = GetWindowLongPtrW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0;
    let ok = SetWindowPos(w, if on { HWND_TOPMOST } else { HWND_NOTOPMOST }, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) != 0;
    shared.send(if !ok {
        Event::Failed("That window doesn't allow it (it may run as administrator).".into())
    } else if on {
        Event::Status("That window stays on top now.".into())
    } else {
        Event::Status("That window is normal again.".into())
    });
}

unsafe fn toggle_borderless(shared: &Arc<Shared>) {
    let Some(w) = active_program() else { return };
    let on = !is_borderless(w as isize);
    shared.send(match set_borderless(w as isize, on) {
        Err(e) => Event::Failed(e),
        Ok(()) if on => Event::Status("That window is borderless now; the same again puts it back.".into()),
        Ok(()) => Event::Status("That window has its border again.".into()),
    });
}

/// Whether Sharecrab made this window borderless (and can put its border back).
pub fn is_borderless(w: isize) -> bool {
    BORDERLESS.lock().map(|l| l.iter().any(|b| b.0 == w)).unwrap_or(false)
}

/// Make any program's window borderless, filling its monitor, or put
/// its border and place back.
pub fn set_borderless(w: isize, on: bool) -> Result<(), String> {
    unsafe {
        let hw = w as HWND;
        if IsWindow(hw) == 0 {
            return Err("That window is gone.".into());
        }
        let Ok(mut list) = BORDERLESS.lock() else { return Err("busy".into()) };
        list.retain(|b| IsWindow(b.0 as HWND) != 0);
        let known = list.iter().position(|b| b.0 == w);
        if !on {
            if let Some(i) = known {
                let (_, style, r) = list.remove(i);
                SetWindowLongPtrW(hw, GWL_STYLE, style);
                SetWindowPos(hw, null_mut(), r.x, r.y, r.w, r.h, SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            return Ok(());
        }
        if known.is_some() {
            return Ok(());
        }
        // A minimised or maximised window first goes back to normal, so its place is remembered right.
        if IsIconic(hw) != 0 || IsZoomed(hw) != 0 {
            ShowWindow(hw, SW_RESTORE);
        }
        let mut rc: RECT = std::mem::zeroed();
        GetWindowRect(hw, &mut rc);
        let style = GetWindowLongPtrW(hw, GWL_STYLE);
        let bare = style & !((WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU) as isize);
        SetWindowLongPtrW(hw, GWL_STYLE, bare);
        if GetWindowLongPtrW(hw, GWL_STYLE) == style && style != bare {
            return Err("That window doesn't allow it (it may run as administrator).".into());
        }
        list.push((w, style, Rect { x: rc.left, y: rc.top, w: rc.right - rc.left, h: rc.bottom - rc.top }));
        let mon = MonitorFromWindow(hw, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        let m = mi.rcMonitor;
        SetWindowPos(hw, null_mut(), m.left, m.top, m.right - m.left, m.bottom - m.top, SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE);
        Ok(())
    }
}

/// Whether a window stays on top of the others.
pub fn is_on_top(w: isize) -> bool {
    unsafe { GetWindowLongPtrW(w as HWND, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 }
}

/// Keep any program's window on top, or not.
pub fn set_on_top(w: isize, on: bool) -> Result<(), String> {
    let ok = unsafe { SetWindowPos(w as HWND, if on { HWND_TOPMOST } else { HWND_NOTOPMOST }, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) != 0 };
    if ok && is_on_top(w) == on {
        Ok(())
    } else {
        Err("That window doesn't allow it (it may run as administrator).".into())
    }
}

unsafe fn toggle_auto_capture(shared: &Arc<Shared>) {
    let h = HOST_HWND.load(Ordering::SeqCst) as HWND;
    if AUTO_ON.swap(false, Ordering::SeqCst) {
        KillTimer(h, AUTO_TIMER);
        shared.send(Event::AutoCapture(false));
    } else {
        let secs = shared.settings().auto_capture_secs.clamp(1, 86_400);
        SetTimer(h, AUTO_TIMER, secs * 1000, None);
        AUTO_ON.store(true, Ordering::SeqCst);
        shared.send(Event::AutoCapture(true));
    }
}

unsafe fn auto_capture_tick() {
    let Some((shared, busy)) = HOST.with(|h| h.borrow().as_ref().map(|x| (x.shared.clone(), x.busy))) else {
        return;
    };
    // (On a slow drive: not more than it can take.)
    if busy || tasks::saving() {
        return;
    }
    let s = shared.settings();
    let r = match (s.auto_capture_last_region, s.last_region) {
        (true, Some([x, y, w, h])) => Rect { x, y, w, h },
        _ => capture::virtual_screen(),
    };
    // Straight to the after-capture steps: no editor or pin popping up every time.
    let img = crate::gamecap::fullscreen_foreground()
        .filter(|m| s.never_leave_fullscreen && *m == r)
        .and_then(crate::gamecap::grab_monitor)
        .or_else(|| capture::grab(r, s.show_cursor));
    // Said once, not at each picture (the screen can be locked for hours).
    static UNREAD_BEFORE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let told = UNREAD_BEFORE.swap(img.is_none(), Ordering::SeqCst);
    match img {
        Some(img) => {
            let info = NameInfo { at: Some(crate::naming::taken_now()), ..program_in_front() };
            tasks::save_in_order(move || tasks::after_capture(&shared, img, info, false, tasks::AUTO))
        }
        None if told => {}
        None => shared.send(Event::Failed("Auto capture couldn't read the screen.".into())),
    }
}

/// Pick one point on a frozen picture of the screen (colour picker). Screen coordinates.
unsafe fn pick_point(img: &RgbaImage, origin: Rect) -> Option<(i32, i32)> {
    PICK.with(|p| p.set(true));
    let r = select_region(img, origin, Vec::new());
    PICK.with(|p| p.set(false));
    r.map(|r| (r.x, r.y))
}

thread_local! {
    static PICK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The region picker may turn into a scrolling capture (the wheel while dragging).
    static SCROLL_OK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// It did: the wheel turn that asked for it.
    static SCROLL_ASKED: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

/// Called by the UI when a capture was saved, to show a tray balloon (click opens the file).
pub fn announce(title: &str, path: &str) {
    let name = std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if HOST_HWND.load(Ordering::SeqCst) == 0 {
        return;
    }
    if let Ok(mut f) = ANNOUNCED.lock() {
        *f = Some(PathBuf::from(path));
    }
    unsafe { notify(title, &format!("{name}\nClick to open it.")) };
}

static ANNOUNCED: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
/// The last notification was about an update: clicking it opens About.
static UPDATE_NOTICE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The tray icon shows the update dot.
static UPDATE_BADGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

unsafe fn open_about() {
    if let Some(shared) = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.clone())) {
        shared.send(Event::OpenAbout);
    }
}

/// Tell about a new version even while Sharecrab sits hidden in the tray (it starts that way
/// with Windows): a Windows notification that opens About when clicked, and a dot on the tray
/// icon (seen wherever the icon is, the hidden-icons pop-up included) until it's installed.
/// `ready`: downloaded and waiting for "Install now" (else only found). Nothing is installed
/// until the person says so.
/// `say`: also as a Windows notification ("Notify me when updates are available"); the tray dot shows either way.
pub fn update_notice(version: &str, ready: bool, say: bool) {
    if HOST_HWND.load(Ordering::SeqCst) == 0 {
        return;
    }
    let name = crate::APP_NAME;
    if say {
        // A click on this notification opens About.
        if let Ok(mut f) = ANNOUNCED.lock() {
            *f = None;
        }
        unsafe {
            if ready {
                notify(&format!("{name} {version} is downloaded"), "Click to install it when it suits you.");
            } else {
                notify(&format!("A new {name}: {version}"), "Click to see it, then Download and install.");
            }
        }
        UPDATE_NOTICE.store(true, Ordering::SeqCst);
    }
    UPDATE_BADGE.store(true, Ordering::SeqCst);
    set_tray_tip(UPDATE_TIP, format!("update {version} {}", if ready { "ready" } else { "available" }));
}

/// A dot in the lower right corner of an icon.
fn add_dot(px: &mut [u8], size: u32, colour: Colour) {
    let s = size as f32;
    let (cx, cy, r) = (s * 0.76, s * 0.76, s * 0.25);
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let i = ((y * size + x) * 4) as usize;
            // A dark ring keeps the dot apart from the icon, then the dot itself.
            let ring = (r + 1.0 - d).clamp(0.0, 1.0);
            let dot = (r - 0.5 - d).clamp(0.0, 1.0);
            if ring > 0.0 {
                let (cr, cg, cb) = if dot > 0.0 { colour } else { (0x20, 0x20, 0x20) };
                let a = ring.max(dot);
                px[i] = cr;
                px[i + 1] = cg;
                px[i + 2] = cb;
                px[i + 3] = (px[i + 3] as f32).max(a * 255.0) as u8;
            }
        }
    }
}

/// A plain tray message.
pub fn message(title: &str, text: &str) {
    say(NIIF_INFO, title, text);
}

/// Something didn't work, and there's no window to say it in.
pub fn failure(text: &str) {
    say(NIIF_WARNING, crate::APP_NAME, text);
}

fn say(icon: u32, title: &str, text: &str) {
    if HOST_HWND.load(Ordering::SeqCst) != 0 {
        if let Ok(mut f) = ANNOUNCED.lock() {
            *f = None;
        }
        unsafe { notify_as(icon, title, text) };
    }
}

/// Upload the file a copied link points to.
fn upload_link(shared: &Arc<Shared>) {
    let link = tasks::from_clipboard(|mut c| c.get_text().ok()).unwrap_or_default();
    let link = link.trim();
    if link.starts_with("http://") || link.starts_with("https://") {
        tasks::upload_from_link(shared.clone(), link.to_string());
    } else {
        shared.send(Event::Failed("Copy a link (http:// or https://) first, then use this hotkey; Upload › Upload from a link also takes one typed in.".into()));
    }
}

fn upload_clipboard(shared: &Arc<Shared>) {
    let shared = shared.clone();
    tasks::after_saves(move || match tasks::read_clipboard() {
        Some(c) => tasks::upload_content_here(&shared, c),
        None => shared.send(Event::Failed("The clipboard has no picture, file or text to upload.".into())),
    });
}

// ---------------------------------------------------------------- region picker

use crate::livepick::Look;

struct Region {
    bright: HDC,
    dim: HDC,
    back: HDC,
    bitmaps: [HBITMAP; 3],
    olds: [HGDIOBJ; 3],
    look: Look,
    w: i32,
    h: i32,
    origin: Rect,
    windows: Vec<Rect>,
    hover: Option<Rect>,
    drag_start: Option<(i32, i32)>,
    /// The right button went down in the picker.
    right_down: bool,
    cursor: (i32, i32),
    result: Option<Rect>,
    done: bool,
    front: Option<crate::livepick::Front>,
}

thread_local! {
    static REGION: RefCell<Option<Region>> = const { RefCell::new(None) };
}

unsafe fn dib_from(dc: HDC, w: i32, h: i32, f: impl FnOnce(&mut [u8])) -> (HDC, HBITMAP, HGDIOBJ) {
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB as _;
    let mut bits: *mut c_void = null_mut();
    let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if !bits.is_null() {
        f(std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize));
    }
    let mem = CreateCompatibleDC(dc);
    let old = SelectObject(mem, bmp as _);
    (mem, bmp, old)
}

/// Full-screen picker over a frozen picture of the screen. Returns screen coordinates.
unsafe fn select_region(img: &RgbaImage, origin: Rect, windows: Vec<Rect>) -> Option<Rect> {
    let hinst = GetModuleHandleW(null());
    let class = wide(REGION_CLASS);
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(region_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: LoadCursorW(null_mut(), IDC_CROSS),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class.as_ptr(),
    };
    RegisterClassW(&wc); // fails harmlessly when already registered
    capture::clicked(None);

    let (w, h) = (origin.w, origin.h);
    let screen_dc = GetDC(null_mut());
    let src = img.as_raw();
    let (bright, b1, o1) = dib_from(screen_dc, w, h, |dst| {
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        }
    });
    let (dim, b2, o2) = dib_from(screen_dc, w, h, |dst| {
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            d[0] = dim_value(s[2]);
            d[1] = dim_value(s[1]);
            d[2] = dim_value(s[0]);
            d[3] = 255;
        }
    });
    let (back, b3, o3) = dib_from(screen_dc, w, h, |_| {});
    ReleaseDC(null_mut(), screen_dc);

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    let cursor = (pt.x - origin.x, pt.y - origin.y);
    REGION.with(|r| {
        *r.borrow_mut() = Some(Region {
            bright,
            dim,
            back,
            bitmaps: [b1, b2, b3],
            olds: [o1, o2, o3],
            look: Look::new(origin, cursor),
            w,
            h,
            origin,
            windows,
            hover: None,
            drag_start: None,
            right_down: false,
            cursor,
            result: None,
            done: false,
            front: None,
        })
    });
    update_hover();

    close_open_menus();
    let title = wide("Select a region");
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        class.as_ptr(),
        title.as_ptr(),
        WS_POPUP | WS_VISIBLE,
        origin.x,
        origin.y,
        w,
        h,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if !hwnd.is_null() {
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        let front = crate::livepick::Front::watch(hwnd);
        REGION.with(|r| r.borrow_mut().as_mut().map(|st| st.front = Some(front)));
        let mut msg: MSG = std::mem::zeroed();
        loop {
            let done = REGION.with(|r| r.borrow().as_ref().map(|x| x.done).unwrap_or(true));
            if done {
                break;
            }
            let got = GetMessageW(&mut msg, null_mut(), 0, 0);
            if got <= 0 {
                PostQuitMessage(0);
                break;
            }
            if msg.hwnd.is_null() || msg.message == WM_HOTKEY {
                continue; // ignore hotkeys and thread messages while picking
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        DestroyWindow(hwnd);
    }
    let state = REGION.with(|r| r.borrow_mut().take())?;
    for i in 0..3 {
        let dc = [state.bright, state.dim, state.back][i];
        SelectObject(dc, state.olds[i]);
        DeleteObject(state.bitmaps[i] as _);
        DeleteDC(dc);
    }
    state.result.map(|r| Rect { x: r.x + origin.x, y: r.y + origin.y, w: r.w, h: r.h })
}

fn update_hover() {
    REGION.with(|r| {
        if let Some(st) = r.borrow_mut().as_mut() {
            st.look.at(st.cursor);
            let (cx, cy) = (st.cursor.0 + st.origin.x, st.cursor.1 + st.origin.y);
            st.hover = st
                .windows
                .iter()
                .find(|w| w.contains(cx, cy))
                .and_then(|w| w.intersect(&st.origin))
                .map(|w| Rect { x: w.x - st.origin.x, y: w.y - st.origin.y, w: w.w, h: w.h });
        }
    });
}

fn current_selection(st: &Region) -> Option<Rect> {
    if PICK.with(|p| p.get()) {
        return None;
    }
    if let Some((sx, sy)) = st.drag_start {
        let (cx, cy) = st.cursor;
        let x = sx.min(cx).clamp(0, st.w);
        let y = sy.min(cy).clamp(0, st.h);
        let x2 = (sx.max(cx) + 1).clamp(0, st.w);
        let y2 = (sy.max(cy) + 1).clamp(0, st.h);
        return Some(Rect { x, y, w: x2 - x, h: y2 - y });
    }
    st.hover
}

unsafe extern "system" fn region_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let x = (lp & 0xFFFF) as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
    match msg {
        WM_ERASEBKGND => 1,
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(null_mut(), IDC_CROSS));
            1
        }
        WM_MOUSEMOVE => {
            REGION.with(|r| {
                if let Some(st) = r.borrow_mut().as_mut() {
                    st.cursor = (x, y);
                }
            });
            update_hover();
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            REGION.with(|r| {
                if let Some(st) = r.borrow_mut().as_mut() {
                    st.drag_start = Some((x, y));
                    st.cursor = (x, y);
                }
            });
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            REGION.with(|r| {
                // (Without a press here it isn't a click: the button was down when the picker opened,
                // or Esc has ended the drag.)
                if let Some(st) = r.borrow_mut().as_mut().filter(|st| st.drag_start.is_some()) {
                    st.cursor = (x, y);
                    if PICK.with(|p| p.get()) {
                        st.result = Some(Rect { x, y, w: 1, h: 1 });
                        st.done = true;
                        return;
                    }
                    let dragged = st
                        .drag_start
                        .map(|(sx, sy)| (sx - x).abs() > 3 || (sy - y).abs() > 3)
                        .unwrap_or(false);
                    let sel = if dragged {
                        current_selection(st)
                    } else {
                        st.drag_start = None;
                        capture::clicked(Some((x + st.origin.x, y + st.origin.y)));
                        st.hover.or(Some(Rect { x: 0, y: 0, w: st.w, h: st.h }))
                    };
                    if let Some(s) = sel.filter(|s| s.w > 0 && s.h > 0) {
                        st.result = Some(s);
                        st.done = true;
                    } else {
                        st.drag_start = None;
                    }
                }
            });
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_MOUSEWHEEL => {
            // Holding the button over an area and turning the wheel: a scrolling capture of it.
            let delta = ((wp >> 16) & 0xFFFF) as u16 as i16 as i32;
            if SCROLL_OK.with(|c| c.get()) && !PICK.with(|p| p.get()) {
                REGION.with(|r| {
                    if let Some(st) = r.borrow_mut().as_mut() {
                        if st.drag_start.is_some() {
                            if let Some(s) = current_selection(st).filter(|s| s.w >= 16 && s.h >= 16) {
                                st.result = Some(s);
                                st.done = true;
                                SCROLL_ASKED.with(|a| a.set(Some(delta)));
                            }
                        }
                    }
                });
            }
            0
        }
        WM_RBUTTONDOWN => {
            REGION.with(|r| r.borrow_mut().as_mut().map(|st| st.right_down = true));
            0
        }
        WM_RBUTTONUP => {
            if REGION.with(|r| r.borrow_mut().as_mut().is_some_and(|st| std::mem::take(&mut st.right_down))) {
                cancel_or_reset();
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_TIMER => {
            REGION.with(|r| {
                if let Some(st) = r.borrow_mut().as_mut() {
                    if st.front.as_mut().is_some_and(|f| f.left()) {
                        st.result = None;
                        st.done = true;
                    }
                }
            });
            0
        }
        // Alt+F4, or a screen came, went or changed its size: called off. (The window goes once the
        // picking has ended.)
        WM_CLOSE | WM_DISPLAYCHANGE => {
            REGION.with(|r| {
                if let Some(st) = r.borrow_mut().as_mut() {
                    st.result = None;
                    st.done = true;
                }
            });
            0
        }
        WM_KEYDOWN => {
            if wp as u16 == VK_ESCAPE {
                cancel_or_reset();
                InvalidateRect(hwnd, null(), 0);
            } else if wp as u16 == VK_RETURN || wp as u16 == VK_F {
                // Still down from the hotkey that opened the picker: not meant for it.
                if lp & crate::livepick::REPEATED != 0 {
                    return 0;
                }
                REGION.with(|r| {
                    if let Some(st) = r.borrow_mut().as_mut() {
                        st.result = Some(match (PICK.with(|p| p.get()), wp as u16) {
                            (true, _) => Rect { x: st.cursor.0, y: st.cursor.1, w: 1, h: 1 },
                            (_, VK_F) => st.look.screen,
                            _ => Rect { x: 0, y: 0, w: st.w, h: st.h },
                        });
                        st.done = true;
                    }
                });
            } else {
                crate::livepick::move_pointer(wp as u16);
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            REGION.with(|r| {
                if let Some(st) = r.borrow().as_ref() {
                    paint_region(st);
                    BitBlt(dc, 0, 0, st.w, st.h, st.back, 0, 0, SRCCOPY);
                }
            });
            EndPaint(hwnd, &ps);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn cancel_or_reset() {
    REGION.with(|r| {
        if let Some(st) = r.borrow_mut().as_mut() {
            if st.drag_start.is_some() {
                st.drag_start = None;
            } else {
                st.result = None;
                st.done = true;
            }
        }
    });
}

unsafe fn paint_region(st: &Region) {
    let dc = st.back;
    BitBlt(dc, 0, 0, st.w, st.h, st.dim, 0, 0, SRCCOPY);
    let [b, g, r, _] = crate::livepick::accent();
    let accent = u32::from_be_bytes([0, b, g, r]);
    if let Some(sel) = current_selection(st) {
        BitBlt(dc, sel.x, sel.y, sel.w, sel.h, st.bright, sel.x, sel.y, SRCCOPY);
        let brush = CreateSolidBrush(accent);
        for i in 0..2 {
            let rc = RECT { left: sel.x - i, top: sel.y - i, right: sel.x + sel.w + i, bottom: sel.y + sel.h + i };
            FrameRect(dc, &rc, brush);
        }
        DeleteObject(brush as _);
        // Selection info as the original words it: "X: … Y: … W: … H: …".
        let label = format!(
            " X: {} Y: {} W: {} H: {} ",
            sel.x + st.origin.x,
            sel.y + st.origin.y,
            sel.w,
            sel.h
        );
        draw_label(st, dc, &label, |size| st.look.label_at(sel, size));
    }
    // crosshair lines while not dragging
    if st.drag_start.is_none() {
        let pen = CreatePen(PS_DOT, 1, 0x00FFFFFF);
        let old = SelectObject(dc, pen as _);
        SetBkMode(dc, TRANSPARENT as _);
        MoveToEx(dc, 0, st.cursor.1, null_mut());
        LineTo(dc, st.w, st.cursor.1);
        MoveToEx(dc, st.cursor.0, 0, null_mut());
        LineTo(dc, st.cursor.0, st.h);
        SelectObject(dc, old);
        DeleteObject(pen as _);
    }
    draw_magnifier(st, dc);
    let hint = if PICK.with(|p| p.get()) {
        " Click or Enter = pick this colour (copied as #RRGGBB)  \u{00B7}  Arrow keys = move  \u{00B7}  Esc = cancel ".into()
    } else {
        crate::livepick::hint(SCROLL_OK.with(|c| c.get()))
    };
    if label_size(st, dc, &hint).0 <= st.look.screen.w {
        draw_label(st, dc, &hint, |size| st.look.hint_at(size));
    } else {
        draw_label(st, dc, crate::livepick::SHORT_HINT, |size| st.look.hint_at(size));
    }
}

/// The zoomed square follows the pointer, and is as large on a
/// screen with a larger scale.
const MAGNIFIER_CELL: i32 = 10;
const MAGNIFIER_PIXELS: i32 = 15;

unsafe fn draw_magnifier(st: &Region, dc: HDC) {
    let (cx, cy) = st.cursor;
    let half = MAGNIFIER_PIXELS / 2;
    let cell = st.look.px(MAGNIFIER_CELL);
    let size = cell * MAGNIFIER_PIXELS;
    // Pointer info under the magnifier: position and colour.
    let px = GetPixel(st.bright, cx, cy);
    let (r, g, b) = (px & 0xFF, (px >> 8) & 0xFF, (px >> 16) & 0xFF);
    let info = format!(" X: {} Y: {}  #{:02X}{:02X}{:02X} ", cx + st.origin.x, cy + st.origin.y, r, g, b);
    let (info_w, info_h) = label_size(st, dc, &info);
    let gap = st.look.px(4);
    let (x, y) = st.look.beside(st.cursor, (size.max(info_w), size + gap + info_h));
    SetStretchBltMode(dc, COLORONCOLOR as _);
    StretchBlt(dc, x, y, size, size, st.bright, cx - half, cy - half, MAGNIFIER_PIXELS, MAGNIFIER_PIXELS, SRCCOPY);
    // Grid between the zoomed pixels and a box around the centre pixel.
    let grid = CreatePen(PS_SOLID, 1, 0x00404040);
    let old = SelectObject(dc, grid as _);
    for i in 1..MAGNIFIER_PIXELS {
        let o = i * cell;
        MoveToEx(dc, x + o, y, null_mut());
        LineTo(dc, x + o, y + size);
        MoveToEx(dc, x, y + o, null_mut());
        LineTo(dc, x + size, y + o);
    }
    SelectObject(dc, old);
    DeleteObject(grid as _);
    let white = CreateSolidBrush(0x00FFFFFF);
    let (c0, c1) = (half * cell, (half + 1) * cell);
    FrameRect(dc, &RECT { left: x + c0, top: y + c0, right: x + c1 + 1, bottom: y + c1 + 1 }, white);
    FrameRect(dc, &RECT { left: x - 1, top: y - 1, right: x + size + 1, bottom: y + size + 1 }, white);
    DeleteObject(white as _);
    draw_label(st, dc, &info, |_| (x, y + size + gap));
}

unsafe fn label_size(st: &Region, dc: HDC, text: &str) -> (i32, i32) {
    let old = SelectObject(dc, st.look.font as _);
    let w = wide(text);
    let mut sz = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32 - 1, &mut sz);
    SelectObject(dc, old);
    let pad = st.look.px(8);
    (sz.cx + pad, sz.cy + pad)
}

/// A label, put where `at` says for its size.
unsafe fn draw_label(st: &Region, dc: HDC, text: &str, at: impl FnOnce((i32, i32)) -> (i32, i32)) {
    let (lw, lh) = label_size(st, dc, text);
    let ((x, y), pad) = (at((lw, lh)), st.look.px(8) / 2);
    let rc = RECT { left: x, top: y, right: x + lw, bottom: y + lh };
    let bg = CreateSolidBrush(0x00202020);
    FillRect(dc, &rc, bg);
    DeleteObject(bg as _);
    let old = SelectObject(dc, st.look.font as _);
    SetBkMode(dc, TRANSPARENT as _);
    SetTextColor(dc, 0x00FFFFFF);
    let w = wide(text);
    TextOutW(dc, x + pad, y + pad, w.as_ptr(), w.len() as i32 - 1);
    SelectObject(dc, old);
}

#[cfg(test)]
mod wheel_tests {
    use super::*;

    unsafe fn picker(drag: Option<(i32, i32)>, cursor: (i32, i32)) {
        REGION.with(|r| {
            *r.borrow_mut() = Some(Region {
                bright: null_mut(),
                dim: null_mut(),
                back: null_mut(),
                bitmaps: [null_mut(); 3],
                olds: [null_mut(); 3],
                look: Look::on(vec![(Rect { x: 0, y: 0, w: 500, h: 800 }, 96), (Rect { x: 500, y: 0, w: 500, h: 800 }, 96)], cursor),
                w: 1000,
                h: 800,
                origin: Rect { x: 0, y: 0, w: 1000, h: 800 },
                windows: Vec::new(),
                hover: None,
                drag_start: drag,
                right_down: false,
                cursor,
                result: None,
                done: false,
                front: None,
            })
        });
        SCROLL_ASKED.with(|a| a.set(None));
    }

    unsafe fn turn() -> (Option<Rect>, Option<i32>) {
        // Wheel down one notch: -120 in the high word.
        region_proc(null_mut(), WM_MOUSEWHEEL, ((-120i16 as u16 as usize) << 16) as WPARAM, 0);
        let st = REGION.with(|r| r.borrow_mut().take()).unwrap();
        (st.result.filter(|_| st.done), SCROLL_ASKED.with(|a| a.take()))
    }

    /// Letting go of a button that wasn't pressed in the picker takes nothing; a click does.
    #[test]
    fn a_click_begins_in_the_picker() {
        unsafe {
            let up = || region_proc(null_mut(), WM_LBUTTONUP, 0, (300 << 16) | 200);
            picker(None, (200, 300));
            up();
            region_proc(null_mut(), WM_RBUTTONUP, 0, 0);
            assert_eq!(REGION.with(|r| r.borrow().as_ref().map(|st| (st.done, st.result))), Some((false, None)));
            region_proc(null_mut(), WM_LBUTTONDOWN, 0, (300 << 16) | 200);
            up();
            let st = REGION.with(|r| r.borrow_mut().take()).unwrap();
            assert_eq!((st.done, st.result), (true, Some(Rect { x: 0, y: 0, w: 1000, h: 800 })));
        }
    }

    /// F takes the pointer's screen and Enter everything; in the colour picker Enter takes the colour
    /// at the pointer.
    #[test]
    fn keys_take_a_screen_or_a_colour() {
        unsafe {
            let press = |colour: bool, key: u16| {
                picker(None, (700, 300));
                PICK.with(|p| p.set(colour));
                region_proc(null_mut(), WM_KEYDOWN, key as WPARAM, 0);
                PICK.with(|p| p.set(false));
                REGION.with(|r| r.borrow_mut().take()).unwrap().result
            };
            assert_eq!(press(false, VK_F), Some(Rect { x: 500, y: 0, w: 500, h: 800 }));
            assert_eq!(press(false, VK_RETURN), Some(Rect { x: 0, y: 0, w: 1000, h: 800 }));
            assert_eq!(press(true, VK_RETURN), Some(Rect { x: 700, y: 300, w: 1, h: 1 }));
        }
    }

    /// The wheel while dragging an area in the region picker asks for a scrolling capture of
    /// exactly that area; not without a drag, not for a tiny one, not in other pickers.
    #[test]
    fn wheel_while_dragging() {
        unsafe {
            SCROLL_OK.with(|c| c.set(true));
            picker(Some((10, 20)), (409, 319));
            assert_eq!(turn(), (Some(Rect { x: 10, y: 20, w: 400, h: 300 }), Some(-120)));
            picker(None, (409, 319));
            assert_eq!(turn(), (None, None), "no drag: nothing");
            picker(Some((10, 20)), (15, 25));
            assert_eq!(turn(), (None, None), "too small: nothing");
            SCROLL_OK.with(|c| c.set(false));
            picker(Some((10, 20)), (409, 319));
            assert_eq!(turn(), (None, None), "other pickers (text, QR, recording): nothing");
        }
    }
}

/// What the region picker draws, measured off screen (no window): it's given a made-up screen
/// picture, the pointer placed, and its own drawing code paints the picker into memory.
pub struct PickerFacts {
    /// Brightness kept outside the selection (1 = none taken away).
    pub dim: f64,
    /// Side of the magnifier square, in screen pixels (from its white frame).
    pub magnifier: i32,
    /// Screen pixels across the magnifier (distinct zoomed pixels in its middle row).
    pub magnified: usize,
    /// A window under the pointer is offered as the selection.
    pub window_hover: bool,
}

pub fn measure_picker() -> Option<PickerFacts> {
    unsafe {
        let (w, h) = (800i32, 600i32);
        // Every pixel its own colour, on a 200-grey middle (so the dimming can be read).
        let img = RgbaImage::from_fn(w as u32, h as u32, |x, y| image::Rgba([((x * 7 + y) % 200) as u8 + 20, ((y * 5 + x / 3) % 200) as u8 + 20, 200, 255]));
        let screen = GetDC(null_mut());
        let src = img.as_raw();
        let (bright, b1, o1) = dib_from(screen, w, h, |dst| {
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                (d[0], d[1], d[2], d[3]) = (s[2], s[1], s[0], 255);
            }
        });
        let (dim_dc, b2, o2) = dib_from(screen, w, h, |dst| {
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                (d[0], d[1], d[2], d[3]) = (dim_value(s[2]), dim_value(s[1]), dim_value(s[0]), 255);
            }
        });
        let mut back_bits: *mut u8 = null_mut();
        let (back, b3, o3) = dib_from(screen, w, h, |px| back_bits = px.as_mut_ptr());
        ReleaseDC(null_mut(), screen);
        let origin = Rect { x: 0, y: 0, w, h };
        let win = Rect { x: 560, y: 380, w: 200, h: 150 };
        let mut st = Region {
            bright,
            dim: dim_dc,
            back,
            bitmaps: [b1, b2, b3],
            olds: [o1, o2, o3],
            look: Look::on(vec![(origin, 96)], (200, 150)),
            w,
            h,
            origin,
            windows: vec![win],
            hover: None,
            drag_start: None,
            right_down: false,
            cursor: (200, 150),
            result: None,
            done: false,
            front: None,
        };
        REGION.with(|r| *r.borrow_mut() = None);
        paint_region(&st);
        GdiFlush();
        let px = |x: i32, y: i32| {
            let p = back_bits.add(((y * w + x) * 4) as usize);
            [*p.add(2), *p.add(1), *p]
        };
        // Dimming: a spot away from the pointer, its lines, the labels and the magnifier.
        let (sx, sy) = (100, 450);
        let orig = img.get_pixel(sx as u32, sy as u32);
        let shown = px(sx, sy);
        let dim = (0..3).map(|c| shown[c] as f64 / orig[c] as f64).sum::<f64>() / 3.0;
        // The magnifier: right and below the pointer, framed in white.
        let (mx, my) = (st.cursor.0 + 20, st.cursor.1 + 20);
        let mut right = mx;
        while right < w - 1 && px(right, my + 3) != [255, 255, 255] {
            right += 1;
        }
        let magnifier = right - mx;
        // Distinct colours along its middle row, not counting the grid lines.
        let mid = my + 5;
        let mut colours: Vec<[u8; 3]> = Vec::new();
        for x in mx..mx + magnifier {
            let c = px(x, mid);
            if c != [0x40, 0x40, 0x40] && colours.last() != Some(&c) {
                colours.push(c);
            }
        }
        colours.dedup();
        // Window under the pointer.
        st.cursor = (win.x + 20, win.y + 20);
        REGION.with(|r| *r.borrow_mut() = Some(st));
        update_hover();
        let st = REGION.with(|r| r.borrow_mut().take())?;
        let window_hover = st.hover == Some(win);
        for i in 0..3 {
            let dc = [st.bright, st.dim, st.back][i];
            SelectObject(dc, st.olds[i]);
            DeleteObject(st.bitmaps[i] as _);
            DeleteDC(dc);
        }
        Some(PickerFacts { dim, magnifier, magnified: colours.len(), window_hover })
    }
}

/// How bright the region picker keeps what's outside the selection (one colour channel).
pub fn dim_value(v: u8) -> u8 {
    (v as u16 * 4 / 5) as u8
}

#[cfg(test)]
mod tray_tests {
    use super::*;

    #[test]
    fn the_tip_tells_the_microphone() {
        assert_eq!(recording_tip(false, false, false), "recording (click tray menu to stop)");
        assert_eq!(recording_tip(false, false, true), "recording, microphone on (click tray menu to stop)");
        assert_eq!(recording_tip(false, true, true), "recording the game, microphone on (press the hotkey again to stop)");
        assert_eq!(recording_tip(true, false, true), "recording paused, microphone on");
    }

    #[test]
    fn the_tip_tells_what_replay_does() {
        use crate::replay::State;
        assert_eq!(replay_tip(&State::On, 30, None), "Replay on: last 30 s");
        assert_eq!(replay_tip(&State::On, 60, Some(true)), "Replay on, microphone listening: last 60 s");
        assert_eq!(replay_tip(&State::On, 15, Some(false)), "Replay on without the microphone: last 15 s");
        // (Whatever the flag says for a moment: nothing is kept then.)
        assert_eq!(replay_tip(&State::Waiting("The PC is locked.".into()), 30, Some(true)), "Replay waits. The PC is locked.");
        assert_eq!(replay_tip(&State::Waiting("no graphics card".into()), 30, None), "Replay waits. No graphics card");
    }

    #[test]
    fn replays_dot_comes_first() {
        assert_eq!((dot(true, true), dot(true, false), dot(false, true), dot(false, false)), (Some(RED), Some(RED), Some(AMBER), None));
        let mut px = vec![0u8; 32 * 32 * 4];
        add_dot(&mut px, 32, RED);
        let at = (24 * 32 + 24) * 4;
        assert_eq!(px[at..at + 4], [0xE5, 0x40, 0x40, 0xFF]);
    }

    /// A recording comes before the rest, which is told again after it.
    #[test]
    fn a_recording_hides_the_rest_for_now() {
        let name = crate::APP_NAME;
        assert_eq!(tray_tip(), name);
        set_tray_tip(UPDATE_TIP, "update 9.9.9 ready".into());
        set_tray_tip(REPLAY_TIP, "Replay on: last 30 s".into());
        assert_eq!(tray_tip(), format!("{name} \u{2014} Replay on: last 30 s\nupdate 9.9.9 ready"));
        set_tray_tip(REPLAY_TIP, String::new());
        set_tray_tip(RECORDING_TIP, "recording".into());
        assert_eq!(tray_tip(), format!("{name} \u{2014} recording"));
        set_tray_tip(RECORDING_TIP, String::new());
        assert_eq!(tray_tip(), format!("{name} \u{2014} update 9.9.9 ready"));
        set_tray_tip(UPDATE_TIP, String::new());
    }
}

#[cfg(test)]
mod hotkey_watch_tests {
    use super::*;

    /// Reported key presses are known as Sharecrab's hotkeys: Print Screen alone (also with the made-up
    /// Shift many keyboards send with it), Shift + Print Screen, Ctrl + Shift + a letter; a held
    /// key repeating isn't a new press; keys that aren't hotkeys pass by. One press seen twice
    /// (Windows and the watch) runs once.
    #[test]
    fn hotkeys_are_known_in_key_presses() {
        let snap = VK_SNAPSHOT as u32;
        *COMBOS.lock().unwrap() = vec![(1, snap, 0), (2, snap, M_SHIFT), (3, 'G' as u32, M_CTRL | M_SHIFT)];
        HELD_MODS.store(0, Ordering::SeqCst);
        HELD_KEY.store(0, Ordering::SeqCst);
        // Print Screen with the made-up Shift before it: still plain Print Screen.
        assert_eq!(combo_press(VK_LSHIFT as u32, 0x2A, true, true), None);
        assert_eq!(combo_press(snap, 0x37, true, true), Some(1));
        assert_eq!(combo_press(snap, 0x37, true, true), None, "held, repeating");
        assert_eq!(combo_press(snap, 0x37, true, false), None);
        assert_eq!(combo_press(VK_LSHIFT as u32, 0x2A, true, false), None);
        // A real Shift.
        combo_press(VK_LSHIFT as u32, 0x2A, false, true);
        assert_eq!(combo_press(snap, 0x37, true, true), Some(2));
        combo_press(snap, 0x37, true, false);
        combo_press(VK_LSHIFT as u32, 0x2A, false, false);
        // Ctrl + Shift + G; G alone isn't a hotkey.
        assert_eq!(combo_press('G' as u32, 0x22, false, true), None);
        combo_press('G' as u32, 0x22, false, false);
        combo_press(VK_RCONTROL as u32, 0x1D, true, true);
        combo_press(VK_RSHIFT as u32, 0x36, false, true);
        assert_eq!(combo_press('G' as u32, 0x22, false, true), Some(3));
        // Windows' own hotkey too, a moment later: once.
        assert_eq!(pressed_at(WM_HOTKEY, 0x2C_0002, 500), 500, "the keys aren't a time");
        assert_eq!((pressed_at(WM_KEY_COMBO, 480, 500), pressed_at(WM_KEY_COMBO, 0, 500)), (480, 500));
        assert!(first_press(3, i32::MAX));
        assert!(!first_press(3, i32::MIN + 9));
        assert!(first_press(3, i32::MIN + 400));
        assert!(first_press(1, i32::MIN + 401));
        *COMBOS.lock().unwrap() = Vec::new();
    }
}

#[cfg(test)]
mod raw_input_tests {
    use super::*;
    use std::sync::atomic::AtomicU32;
    static SEEN: AtomicU32 = AtomicU32::new(0);

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        use windows_sys::Win32::UI::Input::{GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEKEYBOARD};
        if msg == WM_INPUT {
            let mut raw: RAWINPUT = std::mem::zeroed();
            let mut size = std::mem::size_of::<RAWINPUT>() as u32;
            if GetRawInputData(lp as HRAWINPUT, RID_INPUT, &mut raw as *mut RAWINPUT as *mut _, &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32) != u32::MAX && raw.header.dwType == RIM_TYPEKEYBOARD {
                SEEN.store(raw.data.keyboard.VKey as u32, Ordering::SeqCst);
            }
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    /// A hidden window that isn't in front is told about key presses (F24, which nothing uses).
    /// Sends a real key press, so it's run by hand.
    #[test]
    #[ignore]
    fn raw_input_reaches_a_window_in_the_background() {
        unsafe {
            let class = wide("SharecrabRawInputTest");
            let wc = WNDCLASSW { style: 0, lpfnWndProc: Some(proc_), cbClsExtra: 0, cbWndExtra: 0, hInstance: GetModuleHandleW(null()), hIcon: null_mut(), hCursor: null_mut(), hbrBackground: null_mut(), lpszMenuName: null(), lpszClassName: class.as_ptr() };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), class.as_ptr(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            assert!(!hwnd.is_null());
            register_raw_keys(hwnd);
            let key = |up: bool| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_F24, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 } } };
            let keys = [key(false), key(true)];
            SendInput(2, keys.as_ptr(), std::mem::size_of::<INPUT>() as i32);
            let start = std::time::Instant::now();
            let mut msg: MSG = std::mem::zeroed();
            while start.elapsed() < std::time::Duration::from_millis(500) && SEEN.load(Ordering::SeqCst) == 0 {
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            DestroyWindow(hwnd);
            assert_eq!(SEEN.load(Ordering::SeqCst), VK_F24 as u32);
        }
    }
}

pub mod adminkeys {
    //! Hotkeys while a program that runs as administrator is in front (Task Manager, some games' tools).
    //!
    //! Windows gives a program with normal rights only the hotkeys with Ctrl or Alt there. The others
    //! (Print Screen, Shift + Print Screen) are held back. So a small helper, this same program with
    //! administrator rights, does one thing: when one of those hotkeys is pressed over such a window, it
    //! tells Sharecrab. Sharecrab itself keeps normal rights, and so does everything it opens.
    //!
    //! The helper runs only while it is needed. Windows tells Sharecrab when another window comes to the
    //! front; an administrator's window starts the helper, and the helper ends soon after that window is
    //! no longer in front, or when Sharecrab ends.
    //!
    //! Sharecrab writes these hotkeys on its own (never shown) window, as window properties; the helper
    //! looks a pressed combination up there. It only looks up combinations nobody types text with, so no
    //! program can use it to read what's typed.
    //!
    //! Windows asks once. The helper is then a copy in Program Files, where only an administrator can
    //! change it, with a scheduled task that starts it without a question. Uninstalling removes both.
    //! That copy stays the same when Sharecrab updates: a change in how the two talk needs a new name.

    use crate::native::{wide, HOST_CLASS, WM_KEY_COMBO, WM_KEY_HELPER_UP};
    use crate::tasks::Shared;
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const START: &str = "--keys-start";
    const LISTEN: &str = "--keys-listen";
    const SET_UP: &str = "--keys-setup";
    const REMOVE: &str = "--keys-remove";
    /// Sharecrab 0.3.1's task (its helper ran all the time).
    const OLD_TASK: &str = "Sharecrab keys";
    /// How long the helper stays after the administrator's window has left the front: switching back and
    /// forth doesn't start it each time.
    const STAYS: Duration = Duration::from_secs(10);

    /// One row of Sharecrab's hotkeys: its number, the key, and Ctrl 1, Alt 2, Shift 4, Win 8.
    type Combo = (usize, u32, u8);

    fn property(key: u32, mods: u8) -> Vec<u16> {
        wide(&format!("SharecrabAdminKey{key}.{mods}"))
    }

    /// Held back by Windows (no Ctrl or Alt), and not something typed as text: with Win, or Print Screen,
    /// Pause, Scroll Lock, F1 to F24.
    fn needs_help(key: u32, mods: u8) -> bool {
        mods & 3 == 0 && (mods & 8 != 0 || matches!(key as u16, VK_SNAPSHOT | VK_PAUSE | VK_SCROLL | VK_F1..=VK_F24))
    }

    /// Write the hotkeys on Sharecrab's window, in place of the ones before.
    fn publish(host: HWND, before: &[Combo], now: &[Combo]) {
        unsafe {
            for (_, key, mods) in before {
                RemovePropW(host, property(*key, *mods).as_ptr());
            }
            for (row, key, mods) in now {
                SetPropW(host, property(*key, *mods).as_ptr(), *row as HANDLE);
            }
        }
    }

    /// The row of this hotkey, if it is one.
    fn lookup(host: HWND, key: u32, mods: u8) -> Option<usize> {
        if !needs_help(key, mods) {
            return None;
        }
        let row = unsafe { GetPropW(host, property(key, mods).as_ptr()) } as usize;
        (row != 0).then_some(row)
    }

    /// The running Sharecrab's window (for the test build's helper: the test build's).
    fn host() -> Option<HWND> {
        let h = unsafe { FindWindowW(wide(HOST_CLASS).as_ptr(), null()) };
        (!h.is_null()).then_some(h)
    }

    /// Read one fixed-size fact about a program's rights.
    unsafe fn token_fact(process: HANDLE, what: TOKEN_INFORMATION_CLASS, into: &mut [u64]) -> bool {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut n = 0;
        let ok = GetTokenInformation(token, what, into.as_mut_ptr() as _, std::mem::size_of_val(into) as u32, &mut n) != 0;
        CloseHandle(token);
        ok
    }

    /// A program's rights, as Windows' integrity level (0x2000: a normal program). None: it can't be read.
    unsafe fn level(process: HANDLE) -> Option<u32> {
        let mut label = [0u64; 16];
        if !token_fact(process, TokenIntegrityLevel, &mut label) {
            return None;
        }
        let sid = (*(label.as_ptr() as *const TOKEN_MANDATORY_LABEL)).Label.Sid;
        Some(*GetSidSubAuthority(sid, (*GetSidSubAuthorityCount(sid)).saturating_sub(1) as u32))
    }

    /// The window in front has more rights than a normal program. `unreadable`: the answer when its rights
    /// can't be read (a normal program isn't told an administrator's).
    unsafe fn admin_in_front(unreadable: bool) -> bool {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let level = level(process);
        CloseHandle(process);
        level.map_or(unreadable, |l| l > 0x2000)
    }

    // ------------------------------------------------------------ in Sharecrab

    /// Hotkeys for the helper are set: it is started when an administrator's window comes to the front.
    static WANTED: AtomicBool = AtomicBool::new(false);
    /// When it was last started, until it says that it listens.
    static STARTED: Mutex<Option<Instant>> = Mutex::new(None);
    static SHARED: std::sync::OnceLock<Arc<Shared>> = std::sync::OnceLock::new();

    /// This person can give the helper its rights with a click: an administrator who runs programs with
    /// normal rights, as Windows does by default. (Another user would need someone else's password.)
    pub fn possible() -> bool {
        static ANSWER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ANSWER.get_or_init(|| {
            let mut kind = [0u64; 1];
            // (3 = TokenElevationTypeLimited.)
            let limited = unsafe { token_fact(GetCurrentProcess(), TokenElevationType, &mut kind) } && kind[0] as u32 == 3;
            limited && (cfg!(debug_assertions) || crate::install::is_installed_copy())
        })
    }

    fn is_set_up() -> bool {
        helper_exe(crate::APP_NAME).is_some_and(|e| e.exists())
    }

    /// The hotkeys or the setting changed (in the thread of Sharecrab's window, which also gets the news
    /// about the window in front).
    pub fn update(window: HWND, shared: &Arc<Shared>, combos: Vec<Combo>) {
        thread_local! {
            static NOW: RefCell<(Vec<Combo>, HWINEVENTHOOK)> = const { RefCell::new((Vec::new(), null_mut())) };
        }
        SHARED.get_or_init(|| shared.clone());
        let mut now = combos;
        now.retain(|(_, key, mods)| needs_help(*key, *mods));
        if !shared.settings().admin_keys || !possible() {
            now.clear();
        }
        let wanted = !now.is_empty();
        WANTED.store(wanted, Ordering::SeqCst);
        NOW.with(|n| unsafe {
            let mut n = n.borrow_mut();
            publish(window, &n.0, &now);
            n.0 = now;
            if wanted && n.1.is_null() {
                n.1 = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, null_mut(), Some(in_front), 0, 0, WINEVENT_OUTOFCONTEXT);
            } else if !wanted && !n.1.is_null() {
                UnhookWinEvent(n.1);
                n.1 = null_mut();
            }
        });
        if wanted {
            if is_set_up() {
                start_if_needed();
            } else {
                ask();
            }
        }
    }

    unsafe extern "system" fn in_front(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
        start_if_needed();
    }

    /// An administrator's window is in front: get the helper going.
    fn start_if_needed() {
        if !WANTED.load(Ordering::SeqCst) || !unsafe { admin_in_front(true) } || runs() || !is_set_up() {
            return;
        }
        let Ok(mut started) = STARTED.lock() else { return };
        // (On its way already.)
        if started.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        *started = Some(Instant::now());
        std::thread::spawn(|| {
            if schtasks(&["/run".as_ref(), "/tn".as_ref(), task(crate::APP_NAME).as_ref()]) {
                return;
            }
            // Its task is gone, or another Windows user set it up: Windows asks again, but only once.
            static AGAIN: AtomicBool = AtomicBool::new(false);
            crate::applog::line("The key helper for administrator programs didn't start.");
            if AGAIN.swap(true, Ordering::SeqCst) {
                set_up_or_off(false);
            } else {
                ask();
            }
        });
    }

    /// It listens now.
    pub fn is_up() {
        if let Some(t) = STARTED.lock().ok().and_then(|mut t| t.take()) {
            crate::applog::line(&format!("An administrator program is in front: the key helper started in {} ms", t.elapsed().as_millis()));
        }
    }

    /// Keep how setting it up went: where it isn't, the setting is off.
    fn set_up_or_off(ok: bool) {
        let Some(shared) = SHARED.get() else { return };
        if let Ok(mut s) = shared.settings.lock() {
            s.admin_keys_asked = false;
            s.admin_keys &= ok;
            s.save();
        }
        crate::applog::line(if ok { "The key helper for administrator programs is set up." } else { "The key helper for administrator programs is not set up, so its setting is off." });
        crate::native::reload_hotkeys();
    }

    /// Not set up yet: Windows asks. A no switches the setting off.
    fn ask() {
        static ASKING: AtomicBool = AtomicBool::new(false);
        if ASKING.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(move || {
            // Nothing may come up over a game.
            while crate::gamecap::fullscreen_foreground().is_some() {
                std::thread::sleep(Duration::from_secs(30));
            }
            // (Switched off meanwhile: no question.)
            let answer = WANTED.load(Ordering::SeqCst).then(|| {
                // Sharecrab 0.3.1 asked the same: its helper isn't there when the answer was no.
                let said_no = SHARED.get().is_some_and(|s| s.settings().admin_keys_asked) && !old_helper().is_some_and(|e| e.exists());
                !said_no && as_admin(SET_UP)
            });
            ASKING.store(false, Ordering::SeqCst);
            if let Some(ok) = answer {
                set_up_or_off(ok);
            }
        });
    }

    /// The helper already runs. (One with more rights than ours may be seen but not opened.)
    fn runs() -> bool {
        unsafe {
            let m = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, running_name().as_ptr());
            if m.is_null() {
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            CloseHandle(m);
            true
        }
    }

    fn running_name() -> Vec<u16> {
        wide(&format!("Local\\{}AdminKeys", crate::APP_NAME))
    }

    // ------------------------------------------------------------ the helper

    /// This process is the helper, or sets it up or removes it. Returns the exit code.
    pub fn command() -> Option<i32> {
        match std::env::args_os().nth(1)?.to_str()? {
            START => Some(unsafe { start_under_sharecrab() }),
            LISTEN => Some(unsafe { listen() }),
            SET_UP => Some(set_up().is_err() as i32),
            REMOVE => Some(take_away().is_err() as i32),
            _ => None,
        }
    }

    /// Started by the task: start the helper once more as a child of Sharecrab, so that Task Manager can
    /// show the two together. Where that fails, this process is the helper.
    unsafe fn start_under_sharecrab() -> i32 {
        let (Some(host), Ok(me)) = (host(), std::env::current_exe()) else { return 0 };
        let mut pid = 0;
        GetWindowThreadProcessId(host, &mut pid);
        let parent = OpenProcess(PROCESS_CREATE_PROCESS, 0, pid);
        if !parent.is_null() {
            let child = start_under(parent, &format!("\"{}\" {LISTEN}", me.display()));
            CloseHandle(parent);
            if !child.is_null() {
                CloseHandle(child);
                return 0;
            }
        }
        listen()
    }

    /// Start a program as the child of `parent`, with this process's own rights (not the parent's).
    /// Returns its process, or null.
    unsafe fn start_under(parent: HANDLE, command: &str) -> HANDLE {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY, &mut token) == 0 {
            return null_mut();
        }
        let mut size = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
        let mut room = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = room.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        let mut p: PROCESS_INFORMATION = std::mem::zeroed();
        if InitializeProcThreadAttributeList(list, 1, 0, &mut size) != 0 {
            let mut x: STARTUPINFOEXW = std::mem::zeroed();
            x.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            x.lpAttributeList = list;
            let mut line = wide(command);
            let flags = CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT;
            let started = UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_PARENT_PROCESS as usize, &parent as *const HANDLE as _, size_of::<HANDLE>(), null_mut(), null()) != 0
                && CreateProcessAsUserW(token, null(), line.as_mut_ptr(), null(), null(), 0, flags, null(), null(), &x.StartupInfo, &mut p) != 0;
            DeleteProcThreadAttributeList(list);
            if started {
                // With fewer rights it would be of no use.
                let rights = level(p.hProcess);
                if rights.is_some() && rights == level(GetCurrentProcess()) {
                    ResumeThread(p.hThread);
                } else {
                    TerminateProcess(p.hProcess, 1);
                    CloseHandle(p.hProcess);
                    p.hProcess = null_mut();
                }
                CloseHandle(p.hThread);
            }
        }
        CloseHandle(token);
        p.hProcess
    }

    unsafe extern "system" fn on_key(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // The hotkey that's held, and when it was last heard of (a held key repeats; its end can be missed).
        static TAKEN: AtomicU32 = AtomicU32::new(0);
        static HEARD: AtomicU32 = AtomicU32::new(0);
        if code == HC_ACTION as i32 {
            let k = &*(lp as *const KBDLLHOOKSTRUCT);
            let down = wp as u32 == WM_KEYDOWN || wp as u32 == WM_SYSKEYDOWN;
            if TAKEN.load(Ordering::SeqCst) == k.vkCode {
                let repeats = down && k.time.wrapping_sub(HEARD.swap(k.time, Ordering::SeqCst)) < 1100;
                if !down {
                    TAKEN.store(0, Ordering::SeqCst);
                }
                if repeats || !down {
                    return 1;
                }
            }
            if down {
                let held = |vk: u16, bit: u8| if GetAsyncKeyState(vk as i32) < 0 { bit } else { 0 };
                let mods = held(VK_CONTROL, 1) | held(VK_MENU, 2) | held(VK_SHIFT, 4) | held(VK_LWIN, 8) | held(VK_RWIN, 8);
                if needs_help(k.vkCode, mods) && admin_in_front(false) {
                    if let Some((host, row)) = host().and_then(|h| Some((h, lookup(h, k.vkCode, mods)?))) {
                        TAKEN.store(k.vkCode, Ordering::SeqCst);
                        HEARD.store(k.time, Ordering::SeqCst);
                        // So that Sharecrab's own windows (the area picker) may come to the front.
                        let mut pid = 0;
                        GetWindowThreadProcessId(host, &mut pid);
                        AllowSetForegroundWindow(pid);
                        PostMessageW(host, WM_KEY_COMBO, row, 0);
                        // Win let go with nothing in between would open the Start menu: a key without meaning.
                        if mods & 8 != 0 {
                            keybd_event(0xFF, 0, 0, 0);
                            keybd_event(0xFF, 0, KEYEVENTF_KEYUP, 0);
                        }
                        return 1;
                    }
                }
            }
        }
        CallNextHookEx(null_mut(), code, wp, lp)
    }

    /// Nothing to do: the news itself wakes `listen`.
    unsafe extern "system" fn wake(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {}

    /// Listen until no administrator's window has been in front for a while, or Sharecrab ends.
    unsafe fn listen() -> i32 {
        loop {
            let one = CreateMutexW(null(), 1, running_name().as_ptr());
            if one.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
                return 0;
            }
            let Some(host) = host() else { return 0 };
            let mut pid = 0;
            GetWindowThreadProcessId(host, &mut pid);
            let sharecrab = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null()), 0);
            if sharecrab.is_null() || hook.is_null() {
                return 1;
            }
            let news = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, null_mut(), Some(wake), 0, 0, WINEVENT_OUTOFCONTEXT);
            PostMessageW(host, WM_KEY_HELPER_UP, 0, 0);
            let mut left: Option<Instant> = None;
            loop {
                let wait = if admin_in_front(false) {
                    left = None;
                    INFINITE
                } else {
                    let gone = left.get_or_insert_with(Instant::now).elapsed();
                    if gone >= STAYS {
                        break;
                    }
                    (STAYS - gone).as_millis() as u32 + 1
                };
                // Asleep until Sharecrab ends, a key is pressed, another window comes to the front, or the
                // time is up.
                if MsgWaitForMultipleObjects(1, &sharecrab, 0, wait, QS_ALLINPUT) == WAIT_OBJECT_0 {
                    break;
                }
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
            }
            UnhookWinEvent(news);
            UnhookWindowsHookEx(hook);
            CloseHandle(sharecrab);
            CloseHandle(one);
            // For an administrator's window that came this very moment, or a Sharecrab that has just started
            // again, we were still running: go on.
            if !admin_in_front(false) {
                return 0;
            }
        }
    }

    // ------------------------------------------------------------ set up and removed

    fn folder() -> Option<PathBuf> {
        Some(crate::install::program_files()?.join("Sharecrab"))
    }

    fn helper_exe(app: &str) -> Option<PathBuf> {
        Some(folder()?.join(format!("{app}Helper.exe")))
    }

    /// Each Windows user has a task of their own.
    fn task(app: &str) -> String {
        format!("{app} helper {}", std::env::var("USERNAME").unwrap_or_default())
    }

    fn old_helper() -> Option<PathBuf> {
        Some(folder()?.join("SharecrabKeys.exe"))
    }

    /// Every helper there can be, with its task: the installed Sharecrab's, the test build's and 0.3.1's.
    fn helpers() -> Vec<(PathBuf, String)> {
        let own = ["Sharecrab", "DevSharecrab"].into_iter().filter_map(|app| Some((helper_exe(app)?, task(app))));
        own.chain(old_helper().map(|e| (e, OLD_TASK.to_string()))).collect()
    }

    /// Uninstalling: Windows asks for administrator rights, when there is something to remove.
    pub fn remove() {
        if helpers().iter().any(|(exe, _)| exe.exists()) {
            as_admin(REMOVE);
        }
    }

    /// Windows' own schtasks, by its full path.
    fn schtasks(args: &[&std::ffi::OsStr]) -> bool {
        use std::os::windows::process::CommandExt;
        let mut dir = [0u16; 260];
        let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(dir.as_mut_ptr(), 260) } as usize;
        let exe = Path::new(&String::from_utf16_lossy(&dir[..n.min(260)])).join("schtasks.exe");
        std::process::Command::new(exe).args(args).creation_flags(CREATE_NO_WINDOW).status().is_ok_and(|s| s.success())
    }

    /// The task: started only when asked for, for this user, also on battery, without an end time.
    fn task_xml(user: &str, exe: &str) -> String {
        let safe = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Sharecrab's hotkeys while a program that runs as administrator is in front.</Description></RegistrationInfo>
  <Principals><Principal id="Author"><UserId>{}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>4</Priority></Settings>
  <Actions Context="Author"><Exec><Command>{}</Command><Arguments>{START}</Arguments></Exec></Actions>
</Task>"#,
            safe(user),
            safe(exe)
        )
    }

    /// With administrator rights: the copy in Program Files and its task.
    fn set_up() -> Result<(), String> {
        let err = |e: std::io::Error| e.to_string();
        let exe = helper_exe(crate::APP_NAME).ok_or("no Program Files")?;
        let dir = exe.parent().ok_or("no folder")?;
        std::fs::create_dir_all(dir).map_err(err)?;
        // (One that's there already and can't be replaced is running, for another Windows user.)
        let me = std::env::current_exe().map_err(err)?;
        match std::fs::copy(&me, &exe) {
            Ok(_) => {
                // It works the same under Sharecrab's name; a half-written copy wouldn't.
                if !unsafe { give_name(&exe) } {
                    std::fs::copy(&me, &exe).map_err(err)?;
                }
            }
            Err(e) if !exe.exists() => return Err(err(e)),
            Err(_) => {}
        }
        let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
        let xml = dir.join("task.xml");
        let text: Vec<u8> = std::iter::once(0xFEFF).chain(task_xml(&user, &exe.display().to_string()).encode_utf16()).flat_map(u16::to_le_bytes).collect();
        std::fs::write(&xml, text).map_err(err)?;
        let made = schtasks(&["/create".as_ref(), "/f".as_ref(), "/tn".as_ref(), task(crate::APP_NAME).as_ref(), "/xml".as_ref(), xml.as_os_str()]);
        let _ = std::fs::remove_file(&xml);
        if !made {
            let _ = std::fs::remove_file(&exe);
            let _ = std::fs::remove_dir(dir);
            return Err("the task couldn't be made".into());
        }
        // (The test build leaves the installed Sharecrab's alone.)
        if let Some(old) = old_helper().filter(|_| !cfg!(debug_assertions)) {
            delete(&old, OLD_TASK);
        }
        Ok(())
    }

    /// Task Manager shows the name in a program's version details. The helper's are in this program as
    /// number 2 (build.rs); in the copy they replace number 1, Sharecrab's own.
    unsafe fn give_name(copy: &Path) -> bool {
        use windows_sys::Win32::System::LibraryLoader::*;
        const ENGLISH: u16 = 0x409; // What the resource compiler marks them with.
        let details = FindResourceExW(null_mut(), RT_VERSION, 2 as _, ENGLISH);
        if details.is_null() {
            return false;
        }
        let data = LockResource(LoadResource(null_mut(), details));
        let file = BeginUpdateResourceW(wide(&copy.display().to_string()).as_ptr(), 0);
        if data.is_null() || file.is_null() {
            return false;
        }
        let ok = UpdateResourceW(file, RT_VERSION, 1 as _, ENGLISH, data, SizeofResource(null_mut(), details)) != 0;
        EndUpdateResourceW(file, !ok as i32) != 0 && ok
    }

    /// With administrator rights: every helper and its task gone again.
    fn take_away() -> Result<(), String> {
        let left = helpers().iter().filter(|(exe, task)| exe.exists() && !delete(exe, task)).count();
        if let Some(dir) = folder() {
            let _ = std::fs::remove_dir(dir);
        }
        if left == 0 { Ok(()) } else { Err("a helper is still there".into()) }
    }

    /// One helper and its task. It may still run for a moment.
    fn delete(exe: &Path, task: &str) -> bool {
        schtasks(&["/end".as_ref(), "/tn".as_ref(), task.as_ref()]);
        for _ in 0..50 {
            if std::fs::remove_file(exe).is_ok() || !exe.exists() {
                schtasks(&["/delete".as_ref(), "/f".as_ref(), "/tn".as_ref(), task.as_ref()]);
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    /// Start this program once more with administrator rights (Windows asks), and wait until it has ended.
    /// True: it did its work.
    fn as_admin(argument: &str) -> bool {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
        let Ok(me) = std::env::current_exe() else { return false };
        let file: Vec<u16> = me.as_os_str().encode_wide().chain([0]).collect();
        let (verb, args) = (wide("runas"), wide(argument));
        unsafe {
            let mut x: SHELLEXECUTEINFOW = std::mem::zeroed();
            x.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
            x.fMask = SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS;
            x.lpVerb = verb.as_ptr();
            x.lpFile = file.as_ptr();
            x.lpParameters = args.as_ptr();
            x.nShow = SW_HIDE;
            if ShellExecuteExW(&mut x) == 0 || x.hProcess.is_null() {
                return false;
            }
            let mut code = 1;
            WaitForSingleObject(x.hProcess, 60_000);
            GetExitCodeProcess(x.hProcess, &mut code);
            CloseHandle(x.hProcess);
            code == 0
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The hotkeys are found on Sharecrab's window, only while they're set; nothing typed as text is,
        /// and nothing Windows gives us itself.
        #[test]
        fn hotkeys_are_found_on_the_window() {
            unsafe {
                let w = CreateWindowExW(0, wide("STATIC").as_ptr(), null(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), null_mut(), null());
                assert!(!w.is_null());
                let (snap, g) = (VK_SNAPSHOT as u32, 'G' as u32);
                let first = [(1, snap, 0), (2, snap, 1), (3, g, 0), (4, g, 4), (5, g, 8), (6, snap, 4), (7, snap, 2)];
                publish(w, &[], &first);
                assert_eq!(lookup(w, snap, 0), Some(1));
                assert_eq!(lookup(w, snap, 4), Some(6), "with Shift");
                assert_eq!(lookup(w, snap, 1), None, "Windows gives it");
                assert_eq!(lookup(w, snap, 2), None, "Windows gives it");
                assert_eq!(lookup(w, g, 0), None, "typed");
                assert_eq!(lookup(w, g, 4), None, "typed");
                assert_eq!(lookup(w, g, 8), Some(5));
                assert_eq!(lookup(w, VK_F9 as u32, 0), None, "not set");
                publish(w, &first, &[(1, snap, 4)]);
                assert_eq!(lookup(w, snap, 0), None);
                assert_eq!(lookup(w, snap, 4), Some(1));
                DestroyWindow(w);
            }
        }

        /// A program started under another one is that one's child, and has our rights.
        #[test]
        fn a_program_starts_under_another() {
            use std::os::windows::io::AsRawHandle;
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
            let mut other = std::process::Command::new("ping.exe").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).creation_flags(CREATE_NO_WINDOW).spawn().unwrap();
            unsafe {
                let child = start_under(other.as_raw_handle(), "ping.exe -n 30 127.0.0.1");
                let mut parent = None;
                let mut same = false;
                if !child.is_null() {
                    let pid = GetProcessId(child);
                    let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
                    let mut e: PROCESSENTRY32W = std::mem::zeroed();
                    e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
                    let mut more = Process32FirstW(all, &mut e) != 0;
                    while more {
                        if e.th32ProcessID == pid {
                            parent = Some(e.th32ParentProcessID);
                        }
                        more = Process32NextW(all, &mut e) != 0;
                    }
                    CloseHandle(all);
                    same = level(child) == level(GetCurrentProcess());
                    TerminateProcess(child, 0);
                    CloseHandle(child);
                }
                other.kill().unwrap();
                other.wait().unwrap();
                assert_eq!(parent, Some(other.id()));
                assert!(same);
            }
        }

        /// The copy gets the helper's name, and is still a program that runs.
        #[test]
        fn the_helper_has_its_own_name() {
            use windows_sys::Win32::Storage::FileSystem::*;
            let copy = std::env::temp_dir().join(format!("sharecrab-name-{}.exe", std::process::id()));
            std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
            let path = wide(&copy.display().to_string());
            unsafe {
                let name = || {
                    let mut info = vec![0u8; GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) as usize];
                    let (mut text, mut n) = (null_mut(), 0);
                    assert!(GetFileVersionInfoW(path.as_ptr(), 0, info.len() as u32, info.as_mut_ptr() as _) != 0);
                    assert!(VerQueryValueW(info.as_ptr() as _, wide(r"\StringFileInfo\000004b0\FileDescription").as_ptr(), &mut text, &mut n) != 0);
                    String::from_utf16_lossy(std::slice::from_raw_parts(text as *const u16, n as usize - 1))
                };
                assert_eq!(name(), crate::APP_NAME);
                assert!(give_name(&copy));
                assert_eq!(name(), format!("{} hotkey helper", crate::APP_NAME));
            }
            assert!(std::process::Command::new(&copy).arg("--list").output().unwrap().status.success());
            std::fs::remove_file(&copy).unwrap();
        }

        #[test]
        fn the_task_names_user_and_program() {
            let x = task_xml(r"PC\A & B", r"C:\Program Files\Sharecrab\SharecrabHelper.exe");
            assert!(x.contains(r"<UserId>PC\A &amp; B</UserId>") && x.contains(r"<Command>C:\Program Files\Sharecrab\SharecrabHelper.exe</Command>"));
            assert!(x.contains("<Arguments>--keys-start</Arguments>"));
        }
    }
}
