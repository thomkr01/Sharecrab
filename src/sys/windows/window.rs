//! What Sharecrab does with its own windows beyond GPUI: where they come up, their title bars, and
//! the pinned pictures.

use crate::icons::{palette, theme};
use crate::icons::geo::Pos2;
use crate::titlebar::{button, title_bar, Bar, Button};
use gpui::{div, prelude::*, AnyElement, App, Window, WindowControlArea};

/// The window's own handle in Windows.
pub fn hwnd_of(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(w)) => w.hwnd.get(),
        _ => 0,
    }
}

pub fn visible(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd as _) } != 0
}

pub fn minimised(hwnd: isize) -> bool {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(hwnd as _) != 0 }
}

/// Whether a window that's shown can be seen, as far as Windows tells.
pub fn on_screen(hwnd: isize) -> bool {
    !minimised(hwnd)
}

/// Off the screen and behind everything, never the window in use: for pictures of the app.
pub fn show_aside(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW};
    unsafe { SetWindowPos(hwnd as _, HWND_BOTTOM, -20000, -20000, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW) };
}

/// Shown, and what is in use stays so.
pub fn show_behind(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
    unsafe { ShowWindow(hwnd as _, SW_SHOWNOACTIVATE) };
}

/// In the middle of the screen the pointer is on.
pub fn center(hwnd: isize) {
    unsafe { crate::native::center_window(hwnd as _) };
}

/// There with this much room inside (at 100 %).
pub fn center_sized(hwnd: isize, size: (f32, f32)) {
    unsafe { crate::native::center_window_sized(hwnd as _, size) };
}

/// Colour the window's title bar to match the theme (Windows 10/11).
pub fn style_title_bar(hwnd: isize, dark: bool) {
    unsafe {
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        if hwnd == 0 {
            return;
        }
        let p = palette(dark, theme());
        let on: i32 = p.dark as i32;
        // DWMWA_USE_IMMERSIVE_DARK_MODE = 20
        DwmSetWindowAttribute(hwnd as _, 20, &on as *const i32 as _, 4);
        crate::native::show_logo(hwnd);
        // COLORREF is 0x00BBGGRR. DWMWA_CAPTION_COLOR = 35, DWMWA_TEXT_COLOR = 36.
        let caption: u32 = (p.bg.b() as u32) << 16 | (p.bg.g() as u32) << 8 | p.bg.r() as u32;
        let text: u32 = (p.text.b() as u32) << 16 | (p.text.g() as u32) << 8 | p.text.r() as u32;
        DwmSetWindowAttribute(hwnd as _, 35, &caption as *const u32 as _, 4);
        DwmSetWindowAttribute(hwnd as _, 36, &text as *const u32 as _, 4);
    }
}

/// Show a window that was opened hidden, with this much room inside (at 100 %), in the middle of the
/// screen the pointer is on. Not while the app is in use: the window wouldn't hear of its new size.
pub fn show_sized(hwnd: isize, size: (f32, f32)) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOW};
    unsafe {
        crate::native::center_window_sized(hwnd as _, size);
        ShowWindow(hwnd as _, SW_SHOW);
    }
}

/// Bring one of this program's windows to the front (restored if minimised) and give it the focus.
pub fn raise_window(hwnd: isize) {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE,
        SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW,
    };
    unsafe {
        let h = hwnd as _;
        ShowWindow(h, if IsIconic(h) != 0 { SW_RESTORE } else { SW_SHOW });
        // Windows only lets the program in use bring a window forward. Joining its input for a
        // moment makes this one count as in use, as when Windows itself opens something.
        let me = GetCurrentThreadId();
        let front = GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut());
        let joined = front != 0 && front != me && AttachThreadInput(me, front, 1) != 0;
        // Above every window, then back among them (so it doesn't stay pinned on top).
        SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        BringWindowToTop(h);
        SetForegroundWindow(h);
        SetFocus(h);
        if joined {
            AttachThreadInput(me, front, 0);
        }
    }
}

pub fn hide(hwnd: isize) {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd as _, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE) };
}

/// The main window goes, and the update's card comes in its middle.
pub fn gives_way_to_card(hwnd: isize) {
    hide(hwnd);
}

/// The options of a window that comes as the update's card. (Here it's made one while it's hidden: `native::as_card`.)
pub fn opens_as_card(options: gpui::WindowOptions) -> gpui::WindowOptions {
    options
}

/// Send the window a pointer message as Windows would; the real pointer stays where it is.
pub fn point_at(hwnd: isize, what: u32, with: usize, at: Pos2, scale: f32) {
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_MOUSEWHEEL};
    let mut p = windows_sys::Win32::Foundation::POINT { x: (at.x * scale) as i32, y: (at.y * scale) as i32 };
    unsafe {
        // (The wheel's place is given on the screen, the others' inside the window.)
        if what == WM_MOUSEWHEEL {
            ClientToScreen(hwnd as _, &mut p);
        }
        PostMessageW(hwnd as _, what, with, ((p.y as i16 as u16 as isize) << 16) | p.x as i16 as u16 as isize);
    }
}

/// The key with this code comes up in the window.
pub fn key_up(hwnd: isize, vk: usize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYUP};
    unsafe { PostMessageW(hwnd as _, WM_KEYUP, vk, 0) };
}

/// The inside of one of this program's windows as it's drawn (also off the screen).
pub fn client_picture(hwnd: isize) -> Option<image::RgbaImage> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let (mut r, mut o) = (RECT { left: 0, top: 0, right: 0, bottom: 0 }, POINT { x: 0, y: 0 });
    unsafe {
        GetClientRect(hwnd as _, &mut r);
        ClientToScreen(hwnd as _, &mut o);
    }
    crate::capture::print_window(hwnd as _, crate::capture::Rect { x: o.x, y: o.y, w: r.right, h: r.bottom }, false)
}

/// The screen a window is on.
pub fn screen_of(hwnd: isize) -> crate::capture::Rect {
    let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd as _, &mut r) };
    crate::capture::monitor_list().into_iter().map(|(m, _)| m).find(|m| m.contains(r.left, r.top)).unwrap_or_else(crate::capture::cursor_monitor)
}

/// Only the picture, without a frame, in front of every window, where Windows puts new ones.
pub fn show_pin(hwnd: isize, (w, h): (i32, i32), aside: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_SHOWWINDOW, WS_CLIPSIBLINGS, WS_POPUP};
    unsafe {
        SetWindowLongPtrW(hwnd as _, GWL_STYLE, (WS_POPUP | WS_CLIPSIBLINGS) as isize);
        SetWindowPos(hwnd as _, HWND_TOPMOST, 0, 0, w, h, SWP_NOMOVE | SWP_FRAMECHANGED | if aside { SWP_NOACTIVATE } else { SWP_SHOWWINDOW });
        if aside {
            show_aside(hwnd);
        } else {
            SetForegroundWindow(hwnd as _);
        }
    }
}

/// Only what is drawn in it, in front of every window and with the keys, over this part of the desktop.
pub fn cover(hwnd: isize, r: crate::capture::Rect) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_SHOWWINDOW, WS_CLIPSIBLINGS, WS_POPUP};
    unsafe {
        SetWindowLongPtrW(hwnd as _, GWL_STYLE, (WS_POPUP | WS_CLIPSIBLINGS) as isize);
        // (Twice: the first one can bring it to a screen with another scale, and Windows changes its size then.)
        for _ in 0..2 {
            SetWindowPos(hwnd as _, HWND_TOPMOST, r.x, r.y, r.w, r.h, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
        }
        SetForegroundWindow(hwnd as _);
    }
}

/// How many pixels of its screen one of the window's is.
pub fn pixels(window: &Window) -> f32 {
    window.scale_factor()
}

/// A pinned picture's window gets this size in screen pixels.
pub fn size_pin(hwnd: isize, (w, h): (i32, i32)) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER};
    unsafe { SetWindowPos(hwnd as _, std::ptr::null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
}

/// Windows moves the window with the pointer until the button is let go.
pub fn drag_pin(hwnd: isize) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HTCAPTION, SC_MOVE, WM_SYSCOMMAND};
    unsafe {
        ReleaseCapture();
        PostMessageW(hwnd as _, WM_SYSCOMMAND, (SC_MOVE | HTCAPTION) as usize, 0);
    }
}

/// Windows gives a pinned picture the keys when it's clicked.
pub struct Keys;
pub fn take_keys(_: &mut Option<Keys>, _: &Window) {}

/// A pinned picture's menu: one of Windows' own, as it can be bigger than the window. Returns which
/// was chosen, from 1 (0: none). It waits for the answer, so never call it while the app is in use.
pub fn pin_menu(hwnd: isize, lines: &[&str]) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, TrackPopupMenu, MF_STRING, TPM_RETURNCMD, TPM_RIGHTBUTTON};
    let mut at = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    unsafe {
        crate::native::match_windows_menu_theme();
        let menu = CreatePopupMenu();
        for (i, s) in lines.iter().enumerate() {
            let s: Vec<u16> = s.encode_utf16().chain([0]).collect();
            AppendMenuW(menu, MF_STRING, i + 1, s.as_ptr());
        }
        GetCursorPos(&mut at);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, 0, hwnd as _, std::ptr::null());
        DestroyMenu(menu);
        picked
    }
}

/// The window system, for GPUI.
pub fn platform() -> std::rc::Rc<dyn gpui::Platform> {
    std::rc::Rc::new(gpui_platform_windows::WindowsPlatform::new(false).expect("the window system couldn't start"))
}

/// The person closes the window: `asked` says whether it goes.
pub fn on_closing(window: &mut Window, cx: &mut App, asked: impl Fn(&mut Window, &mut App) -> bool + 'static) {
    window.on_window_should_close(cx, asked);
}

/// The main window's bar is always Sharecrab's: Windows lets that be chosen only once.
pub fn own_title_bar(_: &Window, _: bool) {}

/// What a window shows, with the title bar where that isn't the system's. Windows is told what lies
/// where in it, and does the rest: moving, the double-click, its menu at a right-click and the snap layouts.
pub fn framed(title: &str, bar: Bar, content: impl IntoElement, window: &Window) -> AnyElement {
    if bar == Bar::Other {
        return content.into_any_element();
    }
    let part = |which: Button, area: WindowControlArea| button(which, window).occlude().window_control_area(area);
    let bar = title_bar(title, bar, window)
        .window_control_area(WindowControlArea::Drag)
        .child(part(Button::Minimise, WindowControlArea::Min))
        .child(part(Button::Maximise, WindowControlArea::Max))
        .child(part(Button::Close, WindowControlArea::Close));
    div()
        .flex()
        .flex_col()
        .size_full()
        .font_family(crate::icons::text_font())
        .child(bar)
        .child(div().flex_1().min_h_0().w_full().child(content))
        .into_any_element()
}

/// GPUI shows a plain arrow for the moving and corner cursors on Windows: show Windows' own.
/// None hides it.
pub fn own_cursor(c: Option<gpui::CursorStyle>) {
    use gpui::CursorStyle;
    use windows_sys::Win32::UI::WindowsAndMessaging::{LoadCursorW, SetCursor, IDC_ARROW, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENWSE};
    let Some(c) = c else {
        unsafe { SetCursor(std::ptr::null_mut()) };
        return;
    };
    let name = match c {
        // Back in sight at once after it was hidden.
        CursorStyle::Arrow => IDC_ARROW,
        CursorStyle::OpenHand | CursorStyle::ClosedHand => IDC_SIZEALL,
        CursorStyle::ResizeUpLeftDownRight => IDC_SIZENWSE,
        CursorStyle::ResizeUpRightDownLeft => IDC_SIZENESW,
        _ => return,
    };
    unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), name)) };
}

/// As long as there is a `why`, Windows doesn't sign out or shut down over this window: it shows
/// `why`, and with `asks` the window asks as when it's closed. (Forced to, or without power, Windows
/// does it anyway.)
pub fn hold_sign_out(hwnd: isize, why: Option<&str>, asks: bool) {
    use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;
    if held_for(hwnd).as_deref() == why {
        return;
    }
    unsafe {
        ShutdownBlockReasonDestroy(hwnd as _);
        if let Some(why) = why {
            let why: Vec<u16> = why.encode_utf16().chain([0]).collect();
            SetWindowSubclass(hwnd as _, Some(asks_at_sign_out), 1, asks as usize);
            ShutdownBlockReasonCreate(hwnd as _, why.as_ptr());
        }
    }
}

/// Why Windows shouldn't sign out now, as this window says it.
fn held_for(hwnd: isize) -> Option<String> {
    let mut why = [0u16; 256];
    let mut len = why.len() as u32;
    let held = unsafe { windows_sys::Win32::System::Shutdown::ShutdownBlockReasonQuery(hwnd as _, why.as_mut_ptr(), &mut len) } != 0;
    held.then(|| String::from_utf16_lossy(why.split(|c| *c == 0).next().unwrap_or_default()))
}

/// (Windows ends a program that says no without a window on the screen. Its reason still gives it time.)
unsafe extern "system" fn asks_at_sign_out(w: windows_sys::Win32::Foundation::HWND, msg: u32, wp: usize, lp: isize, _: usize, asks: usize) -> isize {
    use windows_sys::Win32::UI::Shell::DefSubclassProc;
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindowVisible, PostMessageW, ENDSESSION_CRITICAL, WM_CLOSE, WM_QUERYENDSESSION};
    if msg == WM_QUERYENDSESSION && lp as u32 & ENDSESSION_CRITICAL == 0 && held_for(w as isize).is_some() && IsWindowVisible(w) != 0 {
        if asks != 0 {
            PostMessageW(w, WM_CLOSE, 0, 0);
        }
        return 0;
    }
    DefSubclassProc(w, msg, wp, lp)
}

type Job = Box<dyn FnOnce(&mut gpui::AsyncApp) + Send>;
static JOBS: std::sync::LazyLock<(async_channel::Sender<Job>, async_channel::Receiver<Job>)> = std::sync::LazyLock::new(async_channel::unbounded);

/// Do this on the windows' thread, once nothing of the app is in use.
pub fn later(job: impl FnOnce(&mut gpui::AsyncApp) + Send + 'static) {
    let _ = JOBS.0.try_send(Box::new(job));
}

/// Start doing what is asked with `later`.
pub fn start(cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Ok(job) = JOBS.1.recv().await {
            job(cx);
        }
    })
    .detach();
}

/// Where a new window of this size is made. (`center_sized` puts it in its place, before it's shown.)
pub fn middle(size: gpui::Size<gpui::Pixels>, cx: &gpui::App) -> gpui::Bounds<gpui::Pixels> {
    gpui::Bounds::centered(None, size, cx)
}

/// These options with what the desktop wants to know.
pub fn for_desktop(options: gpui::WindowOptions) -> gpui::WindowOptions {
    options
}

/// A window couldn't be opened, and the program ends without it.
pub async fn not_opened(why: &impl std::fmt::Display, _: &gpui::AsyncApp) {
    crate::applog::line(&format!("Error: the window couldn't be opened: {why}"));
}
