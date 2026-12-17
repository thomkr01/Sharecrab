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
/// Marks the message that carries a picture's path to the running Sharecrab.
const EDIT_FILE: usize = 0x5343_4544;

/// Open a picture in the running Sharecrab's editor. False when none is running.
pub fn edit_in_running(p: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    let path: Vec<u16> = std::path::absolute(p).unwrap_or_else(|_| p.into()).as_os_str().encode_wide().collect();
    unsafe {
        let h = FindWindowW(wide(HOST_CLASS).as_ptr(), null());
        if h.is_null() {
            return false;
        }
        AllowSetForegroundWindow(ASFW_ANY);
        let data = COPYDATASTRUCT { dwData: EDIT_FILE, cbData: (path.len() * 2) as u32, lpData: path.as_ptr() as *mut _ };
        let mut taken = 0;
        SendMessageTimeoutW(h, WM_COPYDATA, 0, &data as *const _ as LPARAM, SMTO_ABORTIFHUNG, 5000, &mut taken) != 0 && taken == 1
    }
}
const AUTO_TIMER: usize = 77;
/// Ticks while recording (or counting down to it): the bar's time, the fixed length, the start.
const REC_TIMER: usize = 78;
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
pub const HOST_CLASSES: [&str; 2] = ["SharecrabDevHost", "SharecrabHost"];
const HOST_CLASS: &str = HOST_CLASSES[if cfg!(debug_assertions) { 0 } else { 1 }];
const REGION_CLASS: &str = "SharecrabRegion";

static HOST_HWND: AtomicIsize = AtomicIsize::new(0);
/// Sharecrab's main window, once it exists (the helper starts before it, so hotkeys and the
/// tray work right away while Windows is still busy starting graphics after sign-in).
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

pub fn set_main_window(hwnd: isize) {
    MAIN_HWND.store(hwnd, Ordering::SeqCst);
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
                PostMessageW(h, WM_SHOW_MAIN, 0, 0);
            }
            return true;
        }
        // Keep the mutex for the life of the process.
        let _ = m;
        false
    }
}

#[allow(dead_code)]
struct Host {
    shared: Arc<Shared>,
    icon: HICON,
    registered: Vec<i32>,
    recording: Option<crate::record::Recording>,
    /// A recording that starts in a moment: its area, GIF or not, when.
    pending: Option<(Rect, bool, std::time::Instant)>,
    /// Recordings still being written after they were stopped.
    finishing: Vec<std::thread::JoinHandle<()>>,
    busy: bool,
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
    let icon = make_icon();
    HOST.with(|h| {
        *h.borrow_mut() = Some(Host {
            shared: shared.clone(),
            icon,
            registered: Vec::new(),
            recording: None,
            pending: None,
            finishing: Vec::new(),
            busy: false,
        })
    });
    HOST_HWND.store(hwnd as isize, Ordering::SeqCst);
    match_windows_menu_theme();
    TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::SeqCst);
    add_tray(hwnd, icon, crate::APP_NAME);
    start_key_watch();
    crate::trace("tray icon added");
    register_hotkeys(hwnd);
    crate::trace("hotkeys registered");
    if !cfg!(debug_assertions) {
        register_raw_keys(hwnd);
    }
    // The actions toolbar, when it was open last time.
    let s = shared.settings();
    if s.toolbar_open {
        crate::screens::toggle_toolbar(s.toolbar_actions.clone(), s.toolbar_place);
    }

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
    let settings = shared.settings();
    let mut problems = Vec::new();
    let mut ok = Vec::new();
    let mut used = Vec::new();
    for (i, hk) in settings.hotkeys.iter().enumerate() {
        // A row repeating an earlier row's keys is Sharecrab's own clash, not another
        // program's: the earlier row keeps the keys (Hotkey settings points the repeat out).
        if hk.key == 0 || used.contains(&hk.combo()) {
            continue;
        }
        if HOTKEYS_OFF.load(Ordering::SeqCst) && hk.action != Action::DisableHotkeys {
            continue;
        }
        used.push(hk.combo());
        let mods = mods_of(hk);
        let id = i as i32 + 1;
        // The test build takes its keys in `take_key`: registered, the installed Sharecrab couldn't.
        if cfg!(debug_assertions) || RegisterHotKey(hwnd, id, mods, hk.key) != 0 {
            ok.push(id);
            crate::applog::line(&format!("Hotkey registered: {}, {}", hk.text(), hk.action.label()));
        } else {
            problems.push(format!("{} ({})", hk.text(), hk.action.label()));
            crate::applog::line(&format!("Hotkey register failed: {}, {}", hk.text(), hk.action.label()));
        }
    }
    // The same keys for key presses Windows reports (only those Windows gave us, so nothing
    // another program owns is taken).
    if let Ok(mut c) = COMBOS.lock() {
        let before = std::mem::take(&mut *c);
        *c = ok
            .iter()
            .filter_map(|&id| settings.hotkeys.get(id as usize - 1).map(|hk| (id as usize, hk.key, (hk.ctrl as u8 * M_CTRL) | (hk.alt as u8 * M_ALT) | (hk.shift as u8 * M_SHIFT) | (hk.win as u8 * M_WIN))))
            .collect();
        adminkeys::publish(hwnd, &before, &c);
    }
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
    // Explorer (or another tray, such as RustyFiles') asks every program to add its tray icon
    // again: after Explorer restarts, or when a tray of its own starts.
    let created = TASKBAR_CREATED.load(Ordering::SeqCst);
    if created != 0 && msg == created {
        let icon = HOST.with(|h| h.borrow().as_ref().map(|x| x.icon)).unwrap_or(null_mut());
        add_tray(hwnd, icon, crate::APP_NAME);
        if UPDATE_BADGE.load(Ordering::SeqCst) {
            set_badge(true, &format!("{} \u{2014} update ready", crate::APP_NAME));
        }
        crate::applog::line("Tray icon added again (the taskbar asked)");
        return 0;
    }
    match msg {
        WM_HOTKEY | WM_KEY_COMBO => {
            let idx = wp as usize;
            // Raw input and Windows' hotkey can both report one press: it runs once.
            if !first_press(idx) {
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
        WM_RELOAD_HOTKEYS => {
            register_hotkeys(hwnd);
            0
        }
        WM_LISTEN_KEYS => {
            // (Not the test build: with its window in front, Windows would then leave out its
            // keyboard hook, and the installed Sharecrab would get the keys.)
            if !cfg!(debug_assertions) {
                register_raw_keys(hwnd);
            }
            0
        }
        WM_INPUT => {
            raw_key(hwnd, lp);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_SHOW_MAIN => {
            show_main();
            0
        }
        WM_COPYDATA => {
            use std::os::windows::ffi::OsStringExt;
            let data = &*(lp as *const windows_sys::Win32::System::DataExchange::COPYDATASTRUCT);
            let shared = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.clone()));
            let Some(shared) = shared.filter(|_| data.dwData == EDIT_FILE && !data.lpData.is_null()) else { return 0 };
            let path: Vec<u16> = std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize).chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            shared.send(Event::EditFile(std::ffi::OsString::from_wide(&path).into()));
            1
        }
        WM_EXIT_APP => {
            if let Some(shared) = HOST.with(|h| h.borrow().as_ref().map(|x| x.shared.clone())) {
                shared.send(Event::Exit);
            }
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
                    show_main();
                    // With an update waiting (the dot on the icon), straight to it.
                    if UPDATE_BADGE.load(Ordering::SeqCst) {
                        open_about();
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

unsafe fn tray_menu(hwnd: HWND) {
    match_windows_menu_theme();
    let recording = HOST.with(|h| h.borrow().as_ref().map(|x| x.recording.is_some() || x.pending.is_some()).unwrap_or(false));
    let paused = HOST.with(|h| h.borrow().as_ref().and_then(|x| x.recording.as_ref().filter(|r| r.can_pause()).map(|r| r.paused())));
    let menu = CreatePopupMenu();
    let add = |id: usize, text: &str| {
        let t = wide(text);
        AppendMenuW(menu, MF_STRING, id, t.as_ptr());
    };
    add(1000 + Action::Region.id(), "Capture region\tCtrl+PrtSc");
    add(1000 + Action::Fullscreen.id(), "Capture entire screen\tPrtSc");
    add(1000 + Action::ActiveWindow.id(), "Capture active window\tAlt+PrtSc");
    add(1000 + Action::LastRegion.id(), "Capture last region");
    add(1000 + Action::Ocr.id(), "Capture text (OCR)\tCtrl+Alt+PrtSc");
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
        add(1000 + Action::RecordVideo.id(), "Screen recording\tShift+PrtSc");
        add(1000 + Action::RecordGif.id(), "Screen recording (GIF)\tCtrl+Shift+PrtSc");
    }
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
            s.send(Event::Exit);
        }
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

unsafe fn add_tray(hwnd: HWND, icon: HICON, tip: &str) {
    let mut nid = tray_data(hwnd);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = icon;
    copy_wide(&mut nid.szTip, tip);
    Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn set_tray_tip(tip: &str) {
    let h = HOST_HWND.load(Ordering::SeqCst) as HWND;
    let mut nid = tray_data(h);
    nid.uFlags = NIF_TIP;
    copy_wide(&mut nid.szTip, tip);
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

unsafe fn remove_tray(hwnd: HWND) {
    let nid = tray_data(hwnd);
    Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn notify(title: &str, text: &str) {
    let h = HOST_HWND.load(Ordering::SeqCst) as HWND;
    let mut nid = tray_data(h);
    nid.uFlags = NIF_INFO;
    copy_wide(&mut nid.szInfoTitle, title);
    copy_wide(&mut nid.szInfo, text);
    nid.dwInfoFlags = NIIF_INFO;
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

/// The app icon drawn in code (a rounded square with a lens), 32 x 32.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // rounded square
            let r = s * 0.22;
            let dx = (fx - s / 2.0).abs() - (s / 2.0 - r);
            let dy = (fy - s / 2.0).abs() - (s / 2.0 - r);
            let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
            let a = (0.5 - d).clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let t = (fx + fy) / (2.0 * s);
            let mut c = [
                (40.0 + 200.0 * t) as f32,
                (150.0 - 60.0 * t) as f32,
                (230.0 - 150.0 * t) as f32,
            ];
            // lens ring
            let cd = ((fx - s / 2.0).powi(2) + (fy - s / 2.0).powi(2)).sqrt();
            let ring = (cd - s * 0.25).abs();
            if ring < s * 0.07 {
                c = [255.0, 255.0, 255.0];
            } else if cd < s * 0.12 {
                c = [255.0, 255.0, 255.0];
            }
            let i = ((y * size + x) * 4) as usize;
            px[i] = c[0] as u8;
            px[i + 1] = c[1] as u8;
            px[i + 2] = c[2] as u8;
            px[i + 3] = (a * 255.0) as u8;
        }
    }
    px
}

unsafe fn make_icon() -> HICON {
    icon_from_rgba(&tray_rgba(false))
}

unsafe fn icon_from_rgba((size, rgba): &(u32, Vec<u8>)) -> HICON {
    let size = *size;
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
static EARLY: std::sync::Mutex<Option<(std::time::Instant, Rect, RgbaImage)>> = std::sync::Mutex::new(None);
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
    if let Some(row) = combo_press(k.VKey as u32, k.MakeCode as u32, k.Flags & 2 != 0, down) {
        PostMessageW(hwnd, WM_KEY_COMBO, row, 0);
    }
}

/// Modifier keys held now, as Windows reported them.
static HELD_MODS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// The key last pressed and still held (so a held key repeating isn't a new press).
static HELD_KEY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A hotkey's press is new: not the same row run a moment ago (Windows' hotkey and raw input
/// both reporting one press). Only the helper thread calls this.
fn first_press(row: usize) -> bool {
    thread_local! {
        static LAST: RefCell<Option<(usize, std::time::Instant)>> = const { RefCell::new(None) };
    }
    LAST.with(|l| {
        let now = std::time::Instant::now();
        let mut l = l.borrow_mut();
        if l.is_some_and(|(r, t)| r == row && now.duration_since(t) < std::time::Duration::from_millis(350)) {
            return false;
        }
        *l = Some((row, now));
        true
    })
}

/// One key going down or up: Sharecrab's hotkey when it is one. Returns the row to run.
fn combo_press(vk: u32, scan: u32, extended: bool, down: bool) -> Option<usize> {
    // Print Screen comes with a made-up Shift (scan code 2A or 36, marked extended) on many
    // keyboards: it isn't a Shift press. Keys Windows can't name (255) aren't hotkeys.
    if (extended && (scan == 0x2A || scan == 0x36)) || vk == 0xFF {
        return None;
    }
    let bit = match vk as u16 {
        VK_LCONTROL | VK_RCONTROL | VK_CONTROL => M_CTRL,
        VK_LMENU | VK_RMENU | VK_MENU => M_ALT,
        VK_LSHIFT | VK_RSHIFT | VK_SHIFT => M_SHIFT,
        VK_LWIN | VK_RWIN => M_WIN,
        _ => 0,
    };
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

/// The test build runs beside the installed Sharecrab, which holds the same hotkeys. So it takes
/// its keys here, before any other program gets them: true means nobody else is told. Windows
/// removes the hook when the program ends, however it ends, and the keys are the installed one's
/// again.
unsafe fn take_key(k: &KBDLLHOOKSTRUCT, down: bool) -> bool {
    static TAKEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    // As they are now: a key let go on the lock screen isn't told.
    let held = |vk: u16, bit: u8| if GetAsyncKeyState(vk as i32) < 0 { bit } else { 0 };
    HELD_MODS.store(held(VK_CONTROL, M_CTRL) | held(VK_MENU, M_ALT) | held(VK_SHIFT, M_SHIFT) | held(VK_LWIN, M_WIN) | held(VK_RWIN, M_WIN), Ordering::SeqCst);
    if let Some(row) = combo_press(k.vkCode, k.scanCode, k.flags & LLKHF_EXTENDED != 0, down) {
        TAKEN.store(k.vkCode, Ordering::SeqCst);
        PostMessageW(HOST_HWND.load(Ordering::SeqCst) as HWND, WM_KEY_COMBO, row, 0);
        return true;
    }
    // Held or let go: that key's still ours.
    if TAKEN.load(Ordering::SeqCst) != k.vkCode {
        return false;
    }
    if !down {
        TAKEN.store(0, Ordering::SeqCst);
    }
    true
}

unsafe extern "system" fn key_watch(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lp as *const KBDLLHOOKSTRUCT);
        let modifier = matches!(
            k.vkCode as u16,
            VK_LCONTROL | VK_RCONTROL | VK_LSHIFT | VK_RSHIFT | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN
        );
        if modifier {
            let down = wp as u32 == WM_KEYDOWN || wp as u32 == WM_SYSKEYDOWN;
            // Only the first press, not the key repeating while held.
            if down && !MODIFIER_DOWN.swap(true, Ordering::SeqCst) && menu_or_flyout_open() {
                // Taken here, before the key reaches the menu, so the menu is still showing.
                let r = capture::virtual_screen();
                if let Some(img) = capture::grab(r, false) {
                    let at = std::time::Instant::now();
                    crate::trace("menu open as a modifier went down: early picture taken");
                    if let Ok(mut e) = EARLY.lock() {
                        *e = Some((at, r, img));
                    }
                    // Not used for a capture: let the memory go again.
                    std::thread::spawn(move || {
                        std::thread::sleep(EARLY_MAX_AGE);
                        if let Ok(mut e) = EARLY.lock() {
                            if e.as_ref().is_some_and(|(t, _, _)| *t == at) {
                                *e = None;
                            }
                        }
                    });
                }
            } else if !down {
                MODIFIER_DOWN.store(false, Ordering::SeqCst);
            }
        } else if cfg!(debug_assertions) && take_key(k, wp as u32 == WM_KEYDOWN || wp as u32 == WM_SYSKEYDOWN) {
            return 1;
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
    if let Some((at, area, img)) = early {
        if at.elapsed() <= EARLY_MAX_AGE {
            if let Some(part) = r.intersect(&area).filter(|p| *p == r) {
                return Some(
                    image::imageops::crop_imm(&img, (part.x - area.x) as u32, (part.y - area.y) as u32, part.w as u32, part.h as u32)
                        .to_image(),
                );
            }
        }
    }
    capture::grab_shown(r, cursor)
}

// ---------------------------------------------------------------- actions

unsafe fn do_action(action: Action, from_ui: bool) {
    let Some((shared, main, busy, recording)) = HOST.with(|h| {
        h.borrow()
            .as_ref()
            .map(|x| (x.shared.clone(), main_window(), x.busy, x.recording.is_some() || x.pending.is_some()))
    }) else {
        return;
    };
    if busy {
        crate::applog::line(&format!("{} skipped: another capture is still busy.", action.label()));
        return;
    }
    crate::applog::line(&format!("Action: {}{}{}", action.label(), if from_ui { " (from the window)" } else { "" }, if recording { " (while recording)" } else { "" }));
    match action {
        Action::OpenMainWindow => return show_main(),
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
        Action::UploadUrl => return upload_link(&shared),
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
            return shared.send(Event::ClipboardPreview(!game));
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
                crate::record::abort(shared.clone(), rec);
            }
            return;
        }
        Action::PinClipboard => {
            match arboard::Clipboard::new().and_then(|mut c| c.get_image()) {
                Ok(i) => match RgbaImage::from_raw(i.width as u32, i.height as u32, i.bytes.into_owned()) {
                    Some(img) => shared.send(Event::Pin(Box::new(img))),
                    None => shared.send(Event::Failed("The copied picture couldn't be read.".into())),
                },
                Err(_) => shared.send(Event::Failed("There's no picture on the clipboard.".into())),
            }
            return;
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
        Action::Exit => return shared.send(Event::Exit),
        _ => {}
    }
    set_busy(true);
    // Move our own window out of the way when the capture was started from it.
    let hide = from_ui && !main.is_null() && IsWindowVisible(main) != 0 && IsIconic(main) == 0;
    if hide {
        ShowWindow(main, SW_HIDE);
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let settings = shared.settings();
    let delay = settings.capture_delay_secs.clamp(0.0, 60.0);
    if delay > 0.0 && !matches!(action, Action::RecordVideo | Action::RecordGif) {
        std::thread::sleep(std::time::Duration::from_secs_f32(delay));
    }
    let cursor = settings.show_cursor;
    // A fullscreen game in front: show nothing and take no focus, so the game keeps running.
    let game = if settings.never_leave_fullscreen && !from_ui { crate::gamecap::fullscreen_foreground() } else { None };
    if let Some(mon) = game {
        game_action(&shared, action, mon, cursor, &settings);
        set_busy(false);
        return;
    }
    match action {
        Action::Fullscreen => {
            let r = capture::virtual_screen();
            finish(&shared, screen_picture(r, cursor), NameInfo::default(), false, "Entire screen");
        }
        Action::ActiveMonitor => {
            let r = capture::cursor_monitor();
            finish(&shared, screen_picture(r, cursor), NameInfo::default(), false, "Active monitor");
        }
        Action::ActiveWindow => {
            let w = capture::foreground_window();
            match capture::window_rect(w) {
                Some(r) => {
                    let wi = capture::window_info(w);
                    let info = NameInfo { process: wi.process, title: wi.title, width: r.w as u32, height: r.h as u32 };
                    // See-through corners and the shadow, when wanted (the window must be in front).
                    // Only the window: drawn by itself, so nothing behind it or on top of it comes
                    // along (the screen when it can't draw itself, as some games).
                    let mut picture = if settings.window_transparent {
                        transparent_window(w, r).or_else(|| screen_picture(r, cursor))
                    } else {
                        capture::print_window(w, r, cursor).or_else(|| screen_picture(r, cursor))
                    };
                    // Windows 11's round corners: what shows behind them isn't the window.
                    if !settings.window_transparent {
                        if let (Some(p), Some(rad)) = (picture.as_mut(), capture::corner_radius(w)) {
                            crate::imgtools::round_corners(p, rad);
                        }
                    }
                    finish(&shared, picture, info, true, "Active window");
                }
                None => shared.send(Event::Failed("No active window to capture.".into())),
            }
        }
        Action::LastRegion if settings.last_region.is_some() => {
            let [x, y, w, h] = settings.last_region.unwrap_or_default();
            let r = Rect { x, y, w, h };
            finish(&shared, screen_picture(r, cursor), NameInfo::default(), false, "Last region");
        }
        Action::ScrollingCapture => {
            let screen = capture::virtual_screen();
            if let Some(full) = screen_picture(screen, false) {
                let skip = [HOST_HWND.load(Ordering::SeqCst)];
                SCROLL_OK.with(|c| c.set(true));
                let picked = select_region(&full, screen, capture::visible_windows(&skip));
                SCROLL_OK.with(|c| c.set(false));
                if let Some(sel) = picked {
                    let wheel = SCROLL_ASKED.with(|a| a.take()).unwrap_or(0);
                    let crop = image::imageops::crop_imm(&full, (sel.x - screen.x) as u32,
                        (sel.y - screen.y) as u32, sel.w as u32, sel.h as u32).to_image();
                    let start = ScrollStart { first: Some(crop), by_hand: wheel != 0, hold: wheel != 0, wheel };
                    match scrolling_capture(&shared, sel, start) {
                        Some(img) => {
                            let info = NameInfo { width: img.width(), height: img.height(), ..Default::default() };
                            finish(&shared, Some(img), info, false, "Scrolling capture");
                        }
                        None => {}
                    }
                }
            }
        }
        Action::AnalyzeImage | Action::PinRegion => {
            let screen = capture::virtual_screen();
            if let Some(full) = screen_picture(screen, false) {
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
            let screen = capture::virtual_screen();
            if let Some(full) = screen_picture(screen, false) {
                if let Some(sel) = select_region(&full, screen, Vec::new()) {
                    let d = ((sel.w as f64).powi(2) + (sel.h as f64).powi(2)).sqrt();
                    let angle = (sel.h as f64).atan2(sel.w as f64).to_degrees();
                    let text = format!("{} \u{00D7} {} px", sel.w, sel.h);
                    tasks::copy_text(&text);
                    shared.send(Event::Status(format!("{text} (copied) \u{00B7} from {}, {} \u{00B7} diagonal {d:.0} px at {angle:.1}\u{00B0}", sel.x, sel.y)));
                }
            }
        }
        Action::CustomRegion => {
            if let Some(r) = fixed_region(&shared) {
                let info = NameInfo { width: r.w as u32, height: r.h as u32, ..Default::default() };
                finish(&shared, screen_picture(r, cursor), info, false, "Fixed region");
            }
        }
        Action::RecordCustomRegion | Action::RecordGifCustomRegion => {
            if let Some(r) = fixed_region(&shared) {
                begin_recording(&shared, &settings, r, action == Action::RecordGifCustomRegion);
            }
        }
        Action::RecordActiveWindow | Action::RecordGifActiveWindow => match capture::window_rect(capture::foreground_window()).and_then(|r| r.intersect(&capture::virtual_screen())) {
            Some(r) => begin_recording(&shared, &settings, r, action == Action::RecordGifActiveWindow),
            None => shared.send(Event::Failed("No active window to record.".into())),
        },
        Action::Region | Action::LastRegion => {
            let screen = capture::virtual_screen();
            if let Some(full) = screen_picture(screen, false) {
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
                    if let Some(wheel) = SCROLL_ASKED.with(|a| a.take()) {
                        // Keep the pre-wheel frame even if the page is already moving.
                        let start = ScrollStart { first: Some(crop), by_hand: true, hold: true, wheel };
                        if let Some(img) = scrolling_capture(&shared, sel, start) {
                            let info = NameInfo { width: img.width(), height: img.height(), ..Default::default() };
                            finish(&shared, Some(img), info, false, "Scrolling capture");
                        }
                    } else {
                        let info = NameInfo { width: sel.w as u32, height: sel.h as u32, ..Default::default() };
                        // A window was clicked: only that window.
                        let picture = window_alone(sel, false).unwrap_or(crop);
                        finish(&shared, Some(picture), info, false, "Region");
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
                // Let the screen redraw without the layer (two frames at 60 Hz and more).
                std::thread::sleep(std::time::Duration::from_millis(60));
                if let Some(wheel) = crate::livepick::take_scroll() {
                    // The wheel turned while dragging: a scrolling capture of the area.
                    let start = ScrollStart { first: None, by_hand: true, hold: true, wheel };
                    if let Some(img) = scrolling_capture(&shared, sel, start) {
                        let info = NameInfo { width: img.width(), height: img.height(), ..Default::default() };
                        finish(&shared, Some(img), info, false, "Scrolling capture");
                    }
                } else {
                    let info = NameInfo { width: sel.w as u32, height: sel.h as u32, ..Default::default() };
                    let picture = window_alone(sel, cursor).or_else(|| screen_picture(sel, cursor));
                    finish(&shared, picture, info, false, "Region");
                }
            }
        }
        Action::ColorPicker => {
            let screen = capture::virtual_screen();
            if let Some(full) = screen_picture(screen, false) {
                if let Some((x, y)) = pick_point(&full, screen) {
                    let p = full.get_pixel((x - screen.x) as u32, (y - screen.y) as u32);
                    let hex = format!("#{:02X}{:02X}{:02X}", p[0], p[1], p[2]);
                    tasks::copy_text(&hex);
                    shared.send(Event::ColorPicked(hex));
                }
            }
        }
        Action::QrScan => {
            let screen = capture::virtual_screen();
            if let Some(full) = screen_picture(screen, false) {
                let skip = [HOST_HWND.load(Ordering::SeqCst)];
                let windows = capture::visible_windows(&skip);
                if let Some(sel) = select_region(&full, screen, windows) {
                    let crop = image::imageops::crop_imm(&full, (sel.x - screen.x) as u32, (sel.y - screen.y) as u32, sel.w as u32, sel.h as u32).to_image();
                    shared.send(Event::QrFound(crate::extras::qr_read(&crop)));
                }
            }
        }
        Action::Ocr => {
            // Pick an area of the frozen screen, then read its text (nothing is saved).
            let screen = capture::virtual_screen();
            if let Some(full) = screen_picture(screen, false) {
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
            let screen = capture::virtual_screen();
            if let Some(full) = capture::grab(screen, false) {
                let skip = [HOST_HWND.load(Ordering::SeqCst)];
                let windows = capture::visible_windows(&skip);
                if let Some(sel) = select_region(&full, screen, windows) {
                    begin_recording(&shared, &settings, sel, gif);
                }
            }
        }
        _ => {}
    }
    if hide {
        ShowWindow(main, SW_SHOW);
    }
    set_busy(false);
}

/// A picked area that is exactly a window (clicked in region selection): the window drawn by
/// itself, as the active-window capture takes it, so its see-through border and whatever is behind
/// or in front of it stay out, and its round corners are see-through. None for any other area.
unsafe fn window_alone(sel: Rect, cursor: bool) -> Option<RgbaImage> {
    let w = capture::window_exactly(sel, &[HOST_HWND.load(Ordering::SeqCst)])?;
    let mut img = capture::print_window(w, sel, cursor)?;
    if let Some(rad) = capture::corner_radius(w) {
        crate::imgtools::round_corners(&mut img, rad);
    }
    crate::applog::line("Picked window drawn by itself.");
    Some(img)
}

/// Captures while a fullscreen game is in front: no area picker and no windows, so the game
/// never loses focus. The game's screen is read through the graphics driver (GDI if it can't).
unsafe fn game_action(shared: &Arc<Shared>, action: Action, mon: Rect, cursor: bool, settings: &crate::settings::Settings) {
    let game_screen = || crate::gamecap::grab_monitor(mon).or_else(|| capture::grab(mon, false));
    // The whole desktop with the game's monitor read through the driver.
    let everything = |r: Rect| -> Option<RgbaImage> {
        let mut full = capture::grab_shown(r, cursor)?;
        if let Some(g) = crate::gamecap::grab_monitor(mon) {
            if g.width() as i32 == mon.w && g.height() as i32 == mon.h {
                image::imageops::replace(&mut full, &g, (mon.x - r.x) as i64, (mon.y - r.y) as i64);
            }
        }
        Some(full)
    };
    let fg = capture::foreground_window();
    let wi = capture::window_info(fg);
    let game_info = NameInfo { process: wi.process.clone(), title: wi.title.clone(), width: mon.w as u32, height: mon.h as u32 };
    match action {
        Action::Fullscreen => {
            finish(shared, everything(capture::virtual_screen()), NameInfo::default(), false, "Entire screen");
        }
        Action::ActiveMonitor | Action::ActiveWindow => {
            finish(shared, game_screen(), game_info, true, "Game");
        }
        Action::LastRegion if settings.last_region.is_some() => {
            let [x, y, w, h] = settings.last_region.unwrap_or_default();
            let r = Rect { x, y, w, h };
            let screen = capture::virtual_screen();
            let crop = everything(screen).and_then(|full| {
                let r = r.intersect(&screen)?;
                Some(image::imageops::crop_imm(&full, (r.x - screen.x) as u32, (r.y - screen.y) as u32, r.w as u32, r.h as u32).to_image())
            });
            finish(shared, crop, NameInfo::default(), false, "Last region");
        }
        Action::Region | Action::LastRegion | Action::RegionLive => {
            // Picking an area would take the game out of fullscreen: take the whole game screen.
            finish(shared, game_screen(), game_info, true, "Game");
            shared.send(Event::Status("Fullscreen game: took the whole game screen without leaving the game.".into()));
        }
        Action::AnalyzeImage => match game_screen() {
            Some(img) => tasks::start_analysis(shared.clone(), img),
            None => shared.send(Event::Failed("Couldn't read the game's screen.".into())),
        },
        Action::QrScan => match game_screen() {
            Some(img) => shared.send(Event::QrFound(crate::extras::qr_read(&img))),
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
            finish(shared, crop, NameInfo::default(), false, "Fixed region");
        }
        Action::CustomRegion => finish(shared, game_screen(), game_info, true, "Game"),
        Action::RecordVideo | Action::RecordGif | Action::RecordCustomRegion | Action::RecordGifCustomRegion | Action::RecordActiveWindow | Action::RecordGifActiveWindow => {
            let gif = matches!(action, Action::RecordGif | Action::RecordGifCustomRegion | Action::RecordGifActiveWindow);
            match crate::record::start_game(shared, mon, gif) {
                Ok(rec) => {
                    HOST.with(|h| {
                        if let Some(host) = h.borrow_mut().as_mut() {
                            host.recording = Some(rec);
                        }
                    });
                    set_tray_tip(&format!("{} \u{2014} recording the game (press the hotkey again to stop)", crate::APP_NAME));
                    shared.send(Event::Recording(true));
                    // No bar over a fullscreen game.
                    recording_begins(settings, None);
                }
                Err(e) => shared.send(Event::Failed(e)),
            }
        }
        _ => {}
    }
}

fn set_busy(b: bool) {
    HOST.with(|h| {
        if let Some(host) = h.borrow_mut().as_mut() {
            host.busy = b;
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
        let job = crate::record::stop(shared.clone(), rec);
        HOST.with(|h| {
            if let Some(host) = h.borrow_mut().as_mut() {
                host.finishing.retain(|j| !j.is_finished());
                host.finishing.push(job);
            }
        });
    }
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
    let take = |r: Rect| capture::grab_shown(r, false).map(|p| if sideways.get() { crate::scroll::turned(&p) } else { p });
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
    while stitch.height() < 30_000 {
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
    if !cancelled && stitch.height() < 30_000 {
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
            if stitch.height() >= 30_000 { break; }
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
    if gap {
        shared.send(Event::Status("Only the continuous part of the scrolling capture could be joined.".into()));
    }
    Some(stitch.finish())
}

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

/// Start recording an area now, or after the start delay.
unsafe fn begin_recording(shared: &Arc<Shared>, settings: &crate::settings::Settings, area: Rect, gif: bool) {
    let wait = settings.record_delay_secs.min(60) as u64;
    if wait > 0 {
        HOST.with(|h| {
            if let Some(host) = h.borrow_mut().as_mut() {
                host.pending = Some((area, gif, std::time::Instant::now() + std::time::Duration::from_secs(wait)));
            }
        });
        shared.send(Event::Recording(true));
        recording_begins(settings, Some(area));
    } else {
        start_recording(shared, area, gif);
    }
}

/// The fixed region from the settings (kept on the screens there are now). Without one yet, it's
/// picked once on screen and kept.
unsafe fn fixed_region(shared: &Arc<Shared>) -> Option<Rect> {
    let screen = capture::virtual_screen();
    if let Some([x, y, w, h]) = shared.settings().custom_region {
        return Rect { x, y, w, h }.intersect(&screen).filter(|r| r.w > 1 && r.h > 1);
    }
    let full = screen_picture(screen, false)?;
    let skip = [HOST_HWND.load(Ordering::SeqCst)];
    let sel = select_region(&full, screen, capture::visible_windows(&skip))?;
    if let Ok(mut s) = shared.settings.lock() {
        s.custom_region = Some([sel.x, sel.y, sel.w, sel.h]);
    }
    shared.send(Event::Status("Kept as your fixed region; Task settings › Capture changes it.".into()));
    Some(sel)
}

unsafe fn start_recording(shared: &Arc<Shared>, area: Rect, gif: bool) {
    match crate::record::start(shared, area, gif) {
        Ok(rec) => {
            HOST.with(|h| {
                if let Some(host) = h.borrow_mut().as_mut() {
                    host.recording = Some(rec);
                }
            });
            set_tray_tip(&format!("{} \u{2014} recording (click tray menu to stop)", crate::APP_NAME));
            shared.send(Event::Recording(true));
            recording_begins(&shared.settings(), Some(area));
        }
        Err(e) => {
            recording_over();
            shared.send(Event::Recording(false));
            shared.send(Event::Failed(e));
        }
    }
}

/// The bar (when it's wanted and `area` is given) and the ticking.
unsafe fn recording_begins(s: &crate::settings::Settings, area: Option<Rect>) {
    if let (true, Some(area), Some(state)) = (s.record_bar, area, bar_state()) {
        crate::recbar::show(area, state);
    }
    SetTimer(HOST_HWND.load(Ordering::SeqCst) as HWND, REC_TIMER, 200, None);
}

unsafe fn recording_over() {
    KillTimer(HOST_HWND.load(Ordering::SeqCst) as HWND, REC_TIMER);
    crate::recbar::hide();
    set_tray_tip(crate::APP_NAME);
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
        if let Some((_, _, at)) = &host.pending {
            let left = at.saturating_duration_since(std::time::Instant::now());
            return Some(crate::recbar::State { secs: left.as_secs_f64().ceil() as u64, counting_down: true, ..Default::default() });
        }
        let r = host.recording.as_ref()?;
        Some(crate::recbar::State { secs: r.elapsed().as_secs(), paused: r.paused(), can_pause: r.can_pause(), counting_down: false, limit: r.limit })
    })
}

unsafe fn recording_tick() {
    let Some((shared, due, over)) = HOST.with(|h| {
        let b = h.borrow();
        let host = b.as_ref()?;
        let due = host.pending.filter(|(_, _, at)| *at <= std::time::Instant::now());
        let over = host.recording.as_ref().is_some_and(|r| r.limit > 0 && r.elapsed().as_secs() >= r.limit);
        Some((host.shared.clone(), due, over))
    }) else {
        return;
    };
    if let Some((area, gif, _)) = due {
        HOST.with(|h| {
            if let Some(host) = h.borrow_mut().as_mut() {
                host.pending = None;
            }
        });
        start_recording(&shared, area, gif);
        return;
    }
    if over {
        stop_recording(&shared);
        return;
    }
    if let Some(s) = bar_state() {
        crate::recbar::update(s);
    }
}

unsafe fn pause_recording(shared: &Arc<Shared>) {
    let now = HOST.with(|h| h.borrow().as_ref().and_then(|x| x.recording.as_ref().map(|r| r.toggle_pause())));
    match now {
        Some(Some(true)) => {
            set_tray_tip(&format!("{} \u{2014} recording paused", crate::APP_NAME));
            shared.send(Event::Status("Recording paused. The same hotkey or button goes on.".into()));
        }
        Some(Some(false)) => {
            set_tray_tip(&format!("{} \u{2014} recording (click tray menu to stop)", crate::APP_NAME));
            shared.send(Event::Status("Recording again.".into()));
        }
        Some(None) => shared.send(Event::Failed("This recording runs through ffmpeg, which can't pause.".into())),
        None => {}
    }
    if let Some(s) = bar_state() {
        crate::recbar::update(s);
    }
}

unsafe fn finish(shared: &Arc<Shared>, img: Option<RgbaImage>, info: NameInfo, window: bool, source: &str) {
    let Some(img) = img else {
        shared.send(Event::Failed("Couldn't read the screen.".into()));
        return;
    };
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
    if s.after_capture_window && !in_game {
        let pending = crate::editor::Pending { info, window, source: source.to_string(), steps: Some(steps) };
        shared.send(Event::AfterCaptureWindow(Box::new((img, pending))));
        return;
    }
    if in_game {
        (steps.pin, steps.annotate) = (false, false);
    }
    if steps.pin {
        shared.send(Event::Pin(Box::new(img.clone())));
    }
    if steps.annotate {
        // The editor's Done button runs the remaining after-capture steps.
        let pending = crate::editor::Pending { info, window, source: source.to_string(), steps: Some(steps) };
        shared.send(Event::EditCapture(Box::new((img, pending))));
        return;
    }
    tasks::after_capture_with(shared, img, info, window, source, steps);
}

/// ShareX's quick task menu: right after a capture, a menu at the pointer says what to do with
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
        ShowWindow(target, SW_RESTORE);
    }
    SetForegroundWindow(target);
    std::thread::sleep(std::time::Duration::from_millis(350));
    let s = shared.settings();
    match capture::window_rect(target) {
        Some(r) => {
            let wi = capture::window_info(target);
            let info = NameInfo { process: wi.process, title: wi.title, width: r.w as u32, height: r.h as u32 };
            finish(&shared, capture::grab_shown(r, s.show_cursor), info, true, "Window");
        }
        None => shared.send(Event::Failed("That window can't be captured (it may be closed or off screen).".into())),
    }
    if hide {
        ShowWindow(main, SW_SHOW);
    }
    set_busy(false);
}

/// Auto capture (ShareX's AutoCapture): a capture every N seconds until switched off.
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
    let mut b = [0u16; 64];
    let n = GetClassNameW(w, b.as_mut_ptr(), 64).max(0) as usize;
    let class = String::from_utf16_lossy(&b[..n]);
    let shell = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"].contains(&class.as_str());
    (pid != std::process::id() && !shell).then_some(w)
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

/// Make any program's window borderless, filling its monitor (ShareX's borderless window), or put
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
    if busy {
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
        .or_else(|| capture::grab_shown(r, s.show_cursor));
    match img {
        Some(img) => tasks::after_capture(&shared, img, NameInfo::default(), false, "Auto capture"),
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
pub fn update_notice(version: &str, ready: bool) {
    if HOST_HWND.load(Ordering::SeqCst) == 0 {
        return;
    }
    if let Ok(mut f) = ANNOUNCED.lock() {
        *f = None;
    }
    UPDATE_NOTICE.store(true, Ordering::SeqCst);
    let name = crate::APP_NAME;
    unsafe {
        if ready {
            notify(&format!("{name} {version} is downloaded"), "Click to install it when it suits you.");
        } else {
            notify(&format!("A new {name}: {version}"), "Click to see it, then Download and install.");
        }
        set_badge(true, &format!("{name} \u{2014} update {version} {}", if ready { "ready" } else { "available" }));
    }
}

/// The tray icon with or without the update dot.
unsafe fn set_badge(on: bool, tip: &str) {
    UPDATE_BADGE.store(on, Ordering::SeqCst);
    let h = HOST_HWND.load(Ordering::SeqCst) as HWND;
    let mut nid = tray_data(h);
    nid.uFlags = NIF_ICON | NIF_TIP;
    nid.hIcon = icon_from_rgba(&tray_rgba(on));
    copy_wide(&mut nid.szTip, tip);
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

/// The tray icon's picture, with an amber dot in the lower right corner for a waiting update.
fn tray_rgba(badge: bool) -> (u32, Vec<u8>) {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
    let mut px = icon_rgba(size);
    if badge {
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
                    let (cr, cg, cb) = if dot > 0.0 { (0xFF, 0xA8, 0x00) } else { (0x20, 0x20, 0x20) };
                    let a = ring.max(dot);
                    px[i] = cr;
                    px[i + 1] = cg;
                    px[i + 2] = cb;
                    px[i + 3] = (px[i + 3] as f32).max(a * 255.0) as u8;
                }
            }
        }
    }
    (size, px)
}

/// A plain tray message.
pub fn message(title: &str, text: &str) {
    if HOST_HWND.load(Ordering::SeqCst) != 0 {
        if let Ok(mut f) = ANNOUNCED.lock() {
            *f = None;
        }
        unsafe { notify(title, text) };
    }
}

/// Upload the file a copied link points to.
fn upload_link(shared: &Arc<Shared>) {
    let link = arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default();
    let link = link.trim();
    if link.starts_with("http://") || link.starts_with("https://") {
        tasks::upload_from_link(shared.clone(), link.to_string());
    } else {
        shared.send(Event::Failed("Copy a link (http:// or https://) first, then use this hotkey; Upload › Upload from a link also takes one typed in.".into()));
    }
}

fn upload_clipboard(shared: &Arc<Shared>) {
    let shared = shared.clone();
    std::thread::spawn(move || match tasks::read_clipboard() {
        Some(c) => tasks::upload_content(&shared, c),
        None => shared.send(Event::Failed("The clipboard has no picture, file or text to upload.".into())),
    });
}

// ---------------------------------------------------------------- region picker

struct Region {
    bright: HDC,
    dim: HDC,
    back: HDC,
    bitmaps: [HBITMAP; 3],
    olds: [HGDIOBJ; 3],
    font: HFONT,
    w: i32,
    h: i32,
    origin: Rect,
    windows: Vec<Rect>,
    hover: Option<Rect>,
    drag_start: Option<(i32, i32)>,
    cursor: (i32, i32),
    result: Option<Rect>,
    done: bool,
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
    let dpi = GetDeviceCaps(screen_dc, LOGPIXELSY as i32).max(96);
    ReleaseDC(null_mut(), screen_dc);
    let face = wide("Segoe UI");
    let font = CreateFontW(-(15 * dpi / 96), 0, 0, 0, 600, 0, 0, 0, 0, 0, 0, 5, 0, face.as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    REGION.with(|r| {
        *r.borrow_mut() = Some(Region {
            bright,
            dim,
            back,
            bitmaps: [b1, b2, b3],
            olds: [o1, o2, o3],
            font,
            w,
            h,
            origin,
            windows,
            hover: None,
            drag_start: None,
            cursor: (pt.x - origin.x, pt.y - origin.y),
            result: None,
            done: false,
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
    DeleteObject(state.font as _);
    state.result.map(|r| Rect { x: r.x + origin.x, y: r.y + origin.y, w: r.w, h: r.h })
}

fn update_hover() {
    REGION.with(|r| {
        if let Some(st) = r.borrow_mut().as_mut() {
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
                if let Some(st) = r.borrow_mut().as_mut() {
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
        WM_RBUTTONUP => {
            cancel_or_reset();
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_KEYDOWN => {
            if wp as u16 == VK_ESCAPE {
                cancel_or_reset();
                InvalidateRect(hwnd, null(), 0);
            } else if wp as u16 == VK_RETURN {
                REGION.with(|r| {
                    if let Some(st) = r.borrow_mut().as_mut() {
                        st.result = Some(Rect { x: 0, y: 0, w: st.w, h: st.h });
                        st.done = true;
                    }
                });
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
    let accent = 0x00F7C34F; // BGR of #4FC3F7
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
        draw_label(st, dc, sel.x, (sel.y - 30).max(4), &label);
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
        " Click to pick a colour (copied as #RRGGBB)  \u{00B7}  Esc = cancel "
    } else {
        " Drag to select an area (keep holding and turn the wheel for a scrolling capture, with Shift sideways)  \u{00B7}  click a window to take it  \u{00B7}  Enter = whole screen  \u{00B7}  Esc = cancel "
    };
    let mon = capture::cursor_monitor();
    let mx = mon.x - st.origin.x + mon.w / 2;
    let my = mon.y - st.origin.y + 16;
    let size = text_size(st, dc, hint);
    draw_label(st, dc, mx - size.0 / 2, my, hint);
}

/// RegionCaptureOptions defaults (ScreenCaptureLib token 0x060001a0): MagnifierSize 150 px,
/// MagnifierPixelCount 15, ShowInfo on. The zoomed square follows the pointer.
const MAGNIFIER_SIZE: i32 = 150;
const MAGNIFIER_PIXELS: i32 = 15;

unsafe fn draw_magnifier(st: &Region, dc: HDC) {
    let (cx, cy) = st.cursor;
    let half = MAGNIFIER_PIXELS / 2;
    let size = MAGNIFIER_SIZE;
    let gap = 20;
    let mut x = cx + gap;
    let mut y = cy + gap;
    if x + size > st.w {
        x = cx - gap - size;
    }
    if y + size + 40 > st.h {
        y = cy - gap - size - 40;
    }
    SetStretchBltMode(dc, COLORONCOLOR as _);
    StretchBlt(dc, x, y, size, size, st.bright, cx - half, cy - half, MAGNIFIER_PIXELS, MAGNIFIER_PIXELS, SRCCOPY);
    // Grid between the zoomed pixels and a box around the centre pixel.
    let cell = size as f32 / MAGNIFIER_PIXELS as f32;
    let grid = CreatePen(PS_SOLID, 1, 0x00404040);
    let old = SelectObject(dc, grid as _);
    for i in 1..MAGNIFIER_PIXELS {
        let o = (i as f32 * cell) as i32;
        MoveToEx(dc, x + o, y, null_mut());
        LineTo(dc, x + o, y + size);
        MoveToEx(dc, x, y + o, null_mut());
        LineTo(dc, x + size, y + o);
    }
    SelectObject(dc, old);
    DeleteObject(grid as _);
    let white = CreateSolidBrush(0x00FFFFFF);
    let c0 = (half as f32 * cell) as i32;
    let c1 = ((half + 1) as f32 * cell) as i32;
    FrameRect(dc, &RECT { left: x + c0, top: y + c0, right: x + c1 + 1, bottom: y + c1 + 1 }, white);
    FrameRect(dc, &RECT { left: x - 1, top: y - 1, right: x + size + 1, bottom: y + size + 1 }, white);
    DeleteObject(white as _);
    // Pointer info under the magnifier: position and colour.
    let px = GetPixel(st.bright, cx, cy);
    let (r, g, b) = (px & 0xFF, (px >> 8) & 0xFF, (px >> 16) & 0xFF);
    let info = format!(" X: {} Y: {}  #{:02X}{:02X}{:02X} ", cx + st.origin.x, cy + st.origin.y, r, g, b);
    draw_label(st, dc, x, y + size + 4, &info);
}

unsafe fn text_size(st: &Region, dc: HDC, text: &str) -> (i32, i32) {
    let old = SelectObject(dc, st.font as _);
    let w = wide(text);
    let mut sz = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32 - 1, &mut sz);
    SelectObject(dc, old);
    (sz.cx, sz.cy)
}

unsafe fn draw_label(st: &Region, dc: HDC, x: i32, y: i32, text: &str) {
    let (tw, th) = text_size(st, dc, text);
    let pad = 4;
    let rc = RECT { left: x, top: y, right: x + tw + pad * 2, bottom: y + th + pad * 2 };
    let bg = CreateSolidBrush(0x00202020);
    FillRect(dc, &rc, bg);
    DeleteObject(bg as _);
    let old = SelectObject(dc, st.font as _);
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
                font: null_mut(),
                w: 1000,
                h: 800,
                origin: Rect { x: 0, y: 0, w: 1000, h: 800 },
                windows: Vec::new(),
                hover: None,
                drag_start: drag,
                cursor,
                result: None,
                done: false,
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
        let face = wide("Segoe UI");
        let font = CreateFontW(-15, 0, 0, 0, 600, 0, 0, 0, 0, 0, 0, 5, 0, face.as_ptr());
        let origin = Rect { x: 0, y: 0, w, h };
        let win = Rect { x: 560, y: 380, w: 200, h: 150 };
        let mut st = Region {
            bright,
            dim: dim_dc,
            back,
            bitmaps: [b1, b2, b3],
            olds: [o1, o2, o3],
            font,
            w,
            h,
            origin,
            windows: vec![win],
            hover: None,
            drag_start: None,
            cursor: (200, 150),
            result: None,
            done: false,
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
        DeleteObject(st.font as _);
        Some(PickerFacts { dim, magnifier, magnified: colours.len(), window_hover })
    }
}

/// How bright the region picker keeps what's outside the selection (one colour channel).
pub fn dim_value(v: u8) -> u8 {
    (v as u16 * 4 / 5) as u8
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
        assert!(first_press(3));
        assert!(!first_press(3));
        assert!(first_press(1));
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
    //! Windows keeps the keys pressed there from every program with normal rights. So a small helper,
    //! this same program started with `--keys`, runs with administrator rights and does one thing: when
    //! one of Sharecrab's hotkeys is pressed over such a window, it tells Sharecrab. Sharecrab itself
    //! keeps normal rights, and so does everything it opens.
    //!
    //! Sharecrab writes its hotkeys on its own (never shown) window, as window properties; the helper
    //! looks a pressed combination up there. It only looks up combinations nobody types text with, so no
    //! program can use it to read what's typed. It ends when Sharecrab does.
    //!
    //! Installed: Windows asks once. The helper is then a copy in Program Files, where only an
    //! administrator can change it, started by a scheduled task that needs no question any more.
    //! Uninstalling removes both. The test build leaves nothing behind: it asks at each start.

    use crate::native::{HOST_CLASSES, WM_KEY_COMBO};
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const TASK: &str = "Sharecrab keys";
    const RUNNING: &str = "Local\\SharecrabKeysHelper";

    fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
    }

    /// Ctrl 1, Alt 2, Shift 4, Win 8 (as in native.rs).
    fn property(key: u32, mods: u8) -> Vec<u16> {
        wide(format!("SharecrabKey{key}.{mods}"))
    }

    /// Not something typed as text: with Ctrl, Alt or Win, or Print Screen, Pause, Scroll Lock, F1 to F24.
    /// (Ctrl + Alt is AltGr, which types @ and others on many keyboards.)
    fn allowed(key: u32, mods: u8) -> bool {
        !matches!(mods & !4, 0 | 3) || matches!(key as u16, VK_SNAPSHOT | VK_PAUSE | VK_SCROLL | VK_F1..=VK_F24)
    }

    /// Write Sharecrab's hotkeys (row, key, modifiers) on its window, in place of the ones before.
    pub fn publish(host: HWND, before: &[(usize, u32, u8)], now: &[(usize, u32, u8)]) {
        unsafe {
            for (_, key, mods) in before {
                RemovePropW(host, property(*key, *mods).as_ptr());
            }
            for (row, key, mods) in now.iter().filter(|(_, key, mods)| allowed(*key, *mods)) {
                SetPropW(host, property(*key, *mods).as_ptr(), *row as HANDLE);
            }
        }
    }

    /// The running Sharecrabs' windows: the test build's first, it has the hotkeys while it runs.
    fn hosts() -> Vec<HWND> {
        HOST_CLASSES.iter().map(|c| unsafe { FindWindowW(wide(c).as_ptr(), null()) }).filter(|h| !h.is_null()).collect()
    }

    /// Whose hotkey this is, and its row.
    fn lookup(hosts: &[HWND], key: u32, mods: u8) -> Option<(HWND, usize)> {
        if !allowed(key, mods) {
            return None;
        }
        let name = property(key, mods);
        hosts.iter().map(|h| (*h, unsafe { GetPropW(*h, name.as_ptr()) } as usize)).find(|(_, row)| *row != 0)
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

    /// The window in front has more rights than a normal program, so Windows tells only us about keys.
    unsafe fn admin_in_front() -> bool {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut label = [0u64; 16];
        let ok = token_fact(process, TokenIntegrityLevel, &mut label);
        CloseHandle(process);
        if !ok {
            return false;
        }
        let sid = (*(label.as_ptr() as *const TOKEN_MANDATORY_LABEL)).Label.Sid;
        let last = (*GetSidSubAuthorityCount(sid)).saturating_sub(1) as u32;
        // 0x2000: a normal program.
        *GetSidSubAuthority(sid, last) > 0x2000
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
                if allowed(k.vkCode, mods) {
                    if let Some((host, row)) = lookup(&hosts(), k.vkCode, mods).filter(|_| admin_in_front()) {
                        TAKEN.store(k.vkCode, Ordering::SeqCst);
                        HEARD.store(k.time, Ordering::SeqCst);
                        // So that Sharecrab's own windows (the area picker) may come to the front.
                        let mut pid = 0;
                        GetWindowThreadProcessId(host, &mut pid);
                        AllowSetForegroundWindow(pid);
                        PostMessageW(host, WM_KEY_COMBO, row, 0);
                        // Alt or Win let go with nothing in between would open a menu: a key without meaning.
                        if mods & (2 | 8) != 0 {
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

    /// `--keys`, `--keys-setup` and `--keys-remove`: this process is the helper, or sets it up or removes
    /// it. Returns the exit code.
    pub fn command(args: &[String]) -> Option<i32> {
        match args.get(1).map(String::as_str) {
            Some("--keys") => Some(unsafe { help() }),
            Some("--keys-setup") => Some(set_up().is_err() as i32),
            Some("--keys-remove") => Some(take_away().is_err() as i32),
            _ => None,
        }
    }

    unsafe fn help() -> i32 {
        let one = CreateMutexW(null(), 1, wide(RUNNING).as_ptr());
        if one.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            return 0;
        }
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null()), 0);
        if hook.is_null() {
            return 1;
        }
        // Asleep until a key is pressed or the Sharecrab it waits for ends.
        while let Some(&host) = hosts().first() {
            let mut pid = 0;
            GetWindowThreadProcessId(host, &mut pid);
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if process.is_null() {
                break;
            }
            while MsgWaitForMultipleObjects(1, &process, 0, INFINITE, QS_ALLINPUT) == WAIT_OBJECT_0 + 1 {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
            }
            CloseHandle(process);
        }
        UnhookWindowsHookEx(hook);
        0
    }

    fn helper_exe() -> Option<PathBuf> {
        Some(crate::install::program_files()?.join("Sharecrab").join("SharecrabKeys.exe"))
    }

    /// Windows' own schtasks, by its full path.
    fn schtasks(args: &[&std::ffi::OsStr]) -> bool {
        use std::os::windows::process::CommandExt;
        let mut dir = [0u16; 260];
        let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(dir.as_mut_ptr(), 260) } as usize;
        let exe = Path::new(&String::from_utf16_lossy(&dir[..n.min(260)])).join("schtasks.exe");
        std::process::Command::new(exe).args(args).creation_flags(0x0800_0000).status().is_ok_and(|s| s.success())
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
      <Actions Context="Author"><Exec><Command>{}</Command><Arguments>--keys</Arguments></Exec></Actions>
    </Task>"#,
            safe(user),
            safe(exe)
        )
    }

    /// With administrator rights: the copy in Program Files and its task.
    fn set_up() -> Result<(), String> {
        let err = |e: std::io::Error| e.to_string();
        let exe = helper_exe().ok_or("no Program Files")?;
        let dir = exe.parent().ok_or("no folder")?;
        std::fs::create_dir_all(dir).map_err(err)?;
        std::fs::copy(std::env::current_exe().map_err(err)?, &exe).map_err(err)?;
        let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
        let xml = dir.join("task.xml");
        let text: Vec<u8> = std::iter::once(0xFEFF).chain(task_xml(&user, &exe.display().to_string()).encode_utf16()).flat_map(u16::to_le_bytes).collect();
        std::fs::write(&xml, text).map_err(err)?;
        let made = schtasks(&["/create".as_ref(), "/f".as_ref(), "/tn".as_ref(), TASK.as_ref(), "/xml".as_ref(), xml.as_os_str()]);
        let _ = std::fs::remove_file(&xml);
        if !made {
            let _ = std::fs::remove_file(&exe);
            let _ = std::fs::remove_dir(dir);
            return Err("the task couldn't be made".into());
        }
        Ok(())
    }

    /// With administrator rights: both gone again.
    fn take_away() -> Result<(), String> {
        let exe = helper_exe().ok_or("no Program Files")?;
        schtasks(&["/end".as_ref(), "/tn".as_ref(), TASK.as_ref()]);
        schtasks(&["/delete".as_ref(), "/f".as_ref(), "/tn".as_ref(), TASK.as_ref()]);
        for _ in 0..50 {
            if std::fs::remove_file(&exe).is_ok() || !exe.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if let Some(dir) = exe.parent() {
            let _ = std::fs::remove_dir(dir);
        }
        if exe.exists() { Err("the helper is still there".into()) } else { Ok(()) }
    }

    /// Start this program once more with administrator rights (Windows asks). `wait`: until it has ended.
    fn as_admin(argument: &str, wait: bool) -> bool {
        use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
        let Ok(me) = std::env::current_exe() else { return false };
        let (verb, file, args) = (wide("runas"), wide(me), wide(argument));
        unsafe {
            let mut x: SHELLEXECUTEINFOW = std::mem::zeroed();
            x.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            x.fMask = SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS;
            x.lpVerb = verb.as_ptr();
            x.lpFile = file.as_ptr();
            x.lpParameters = args.as_ptr();
            x.nShow = SW_HIDE;
            if ShellExecuteExW(&mut x) == 0 {
                return false;
            }
            let mut code = 0;
            if wait && !x.hProcess.is_null() {
                WaitForSingleObject(x.hProcess, 60_000);
                GetExitCodeProcess(x.hProcess, &mut code);
            }
            CloseHandle(x.hProcess);
            code == 0
        }
    }

    /// The helper already runs. (One with more rights than ours may be seen but not opened.)
    fn runs() -> bool {
        unsafe {
            let m = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide(RUNNING).as_ptr());
            if m.is_null() {
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            CloseHandle(m);
            true
        }
    }

    /// Sharecrab has started: get the helper going, beside it.
    pub fn start(shared: std::sync::Arc<crate::tasks::Shared>) {
        std::thread::spawn(move || {
            // Only for an administrator who runs programs with normal rights, as Windows does by default
            // (3 = TokenElevationTypeLimited). Another user would need someone else's password.
            let mut kind = [0u64; 1];
            if !unsafe { token_fact(GetCurrentProcess(), TokenElevationType, &mut kind) } || kind[0] as u32 != 3 {
                return;
            }
            // It looks for Sharecrab's window, and nothing may come up over a game.
            while !crate::native::running() || crate::gamecap::fullscreen_foreground().is_some() {
                std::thread::sleep(Duration::from_secs(if crate::native::running() { 30 } else { 1 }));
            }
            if runs() {
                return;
            }
            let ok = if cfg!(debug_assertions) {
                as_admin("--keys", false)
            } else if !crate::install::is_installed_copy() {
                return;
            } else {
                let there = || helper_exe().is_some_and(|e| e.exists());
                if !there() {
                    // Asked once: a no is respected.
                    let Ok(mut s) = shared.settings.lock() else { return };
                    if std::mem::replace(&mut s.admin_keys_asked, true) {
                        return;
                    }
                    s.save();
                    drop(s);
                    as_admin("--keys-setup", true);
                }
                there() && schtasks(&["/run".as_ref(), "/tn".as_ref(), TASK.as_ref()])
            };
            crate::applog::line(if ok { "Hotkeys also work over programs that run as administrator." } else { "Hotkeys don't work over programs that run as administrator: the helper didn't start." });
        });
    }

    /// Uninstalling: Windows asks once more, when there is something to remove.
    pub fn remove() {
        if helper_exe().is_some_and(|e| e.exists()) {
            as_admin("--keys-remove", true);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Sharecrab's hotkeys are found on its window, only while they're set; nothing typed as text is.
        #[test]
        fn hotkeys_are_found_on_the_window() {
            unsafe {
                let w = CreateWindowExW(0, wide("STATIC").as_ptr(), null(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), null_mut(), null());
                assert!(!w.is_null());
                let (snap, g) = (VK_SNAPSHOT as u32, 'G' as u32);
                let first = [(1, snap, 0), (2, snap, 1), (3, g, 0), (4, g, 4), (5, g, 5), (6, g, 3), (7, snap, 3)];
                publish(w, &[], &first);
                assert_eq!(lookup(&[w], snap, 0), Some((w, 1)));
                assert_eq!(lookup(&[w], snap, 1), Some((w, 2)));
                assert_eq!(lookup(&[w], snap, 2), None);
                assert_eq!(lookup(&[w], g, 0), None, "typed");
                assert_eq!(lookup(&[w], g, 4), None, "typed");
                assert_eq!(lookup(&[w], g, 5), Some((w, 5)));
                assert_eq!(lookup(&[w], g, 3), None, "typed with AltGr");
                assert_eq!(lookup(&[w], snap, 3), Some((w, 7)));
                publish(w, &first, &[(1, snap, 1)]);
                assert_eq!(lookup(&[w], snap, 0), None);
                assert_eq!(lookup(&[w], snap, 1), Some((w, 1)));
                DestroyWindow(w);
            }
        }

        /// This test runs as a normal program or as administrator; its own rights can be read either way.
        #[test]
        fn rights_can_be_read() {
            let mut label = [0u64; 16];
            unsafe {
                assert!(token_fact(GetCurrentProcess(), TokenIntegrityLevel, &mut label));
                let sid = (*(label.as_ptr() as *const TOKEN_MANDATORY_LABEL)).Label.Sid;
                assert!(*GetSidSubAuthority(sid, (*GetSidSubAuthorityCount(sid)) as u32 - 1) >= 0x2000);
                let mut kind = [0u64; 1];
                assert!(token_fact(GetCurrentProcess(), TokenElevationType, &mut kind) && (1..=3).contains(&kind[0]));
            }
        }

        #[test]
        fn the_task_names_user_and_program() {
            let x = task_xml(r"PC\A & B", r"C:\Program Files\Sharecrab\SharecrabKeys.exe");
            assert!(x.contains(r"<UserId>PC\A &amp; B</UserId>") && x.contains(r"<Command>C:\Program Files\Sharecrab\SharecrabKeys.exe</Command>"));
        }
    }
}
