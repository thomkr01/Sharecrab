//! Small windows of their own: the monitor test (whole-screen colours and patterns), the actions
//! toolbar (buttons for chosen actions, always at hand) and the pointer highlighter (a ring that
//! follows the mouse, which clicks go through).

use crate::locks::Mutex;
use crate::monitortest::{self, Block, Colour, Test};
use crate::overlays::{BUTTON, GRIP};
use crate::settings::Action;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

unsafe fn class(name: &str, proc: WNDPROC, cursor: windows_sys::core::PCWSTR) {
    let n = wide(name);
    let wc = WNDCLASSW { lpfnWndProc: proc, hInstance: GetModuleHandleW(null()), lpszClassName: n.as_ptr(), hCursor: LoadCursorW(null_mut(), cursor), ..std::mem::zeroed() };
    RegisterClassW(&wc);
}

/// Run a window's messages on a thread of its own until it closes. It is made when this comes back: switched once
/// more at once, it has to be there to be closed.
pub(super) fn own_thread(f: impl FnOnce() -> HWND + Send + 'static) {
    let (made, is_made) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || unsafe {
        let w = f();
        drop(made);
        if w.is_null() {
            return;
        }
        let mut m: MSG = std::mem::zeroed();
        while IsWindow(w) != 0 && GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    });
    let _ = is_made.recv_timeout(std::time::Duration::from_secs(1));
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

// ---------------------------------------------------------------- monitor test

static TEST: Mutex<Test> = Mutex::new(Test::START);
static TICK: AtomicU32 = AtomicU32::new(0);

/// The test as it is after `change`.
fn test(change: impl FnOnce(&mut Test)) -> Test {
    let mut t = TEST.lock().unwrap_or_else(|e| e.into_inner());
    change(&mut t);
    *t
}

/// Fill the whole monitor the pointer is on; arrows or clicks go on, Esc closes.
pub fn monitor_test() {
    own_thread(|| unsafe {
        class("SharecrabMonitorTest", Some(test_proc), IDC_ARROW);
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        let r = mi.rcMonitor;
        test(|t| *t = Test::START);
        let n = wide("SharecrabMonitorTest");
        let w = CreateWindowExW(WS_EX_TOPMOST, n.as_ptr(), wide("Monitor test").as_ptr(), WS_POPUP | WS_VISIBLE, r.left, r.top, r.right - r.left, r.bottom - r.top, null_mut(), null_mut(), GetModuleHandleW(null()), null());
        SetForegroundWindow(w);
        SetTimer(w, 1, 16, None);
        w
    });
}

unsafe extern "system" fn test_proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::sys::asked(|| test_does(w, msg, wp, lp)).unwrap_or_else(|| DefWindowProcW(w, msg, wp, lp))
}

unsafe fn test_does(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let change = |how: &dyn Fn(&mut Test)| {
        test(how);
        InvalidateRect(w, null(), 0);
    };
    match msg {
        WM_KEYDOWN => {
            match wp as u16 {
                VK_ESCAPE => {
                    DestroyWindow(w);
                }
                VK_LEFT | VK_UP | VK_PRIOR | VK_BACK => change(&|t| t.go(false)),
                // (They begin a hotkey, as one for a capture of this picture.)
                VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN | VK_CAPITAL => {}
                VK_F1 | 0x48 => change(&Test::show_help),
                _ => change(&|t| t.go(true)),
            }
            0
        }
        WM_LBUTTONUP => {
            change(&|t| t.go(true));
            0
        }
        WM_RBUTTONUP => {
            change(&|t| t.go(false));
            0
        }
        WM_TIMER => {
            if test(|_| ()).moves() {
                TICK.fetch_add(1, Ordering::SeqCst);
                InvalidateRect(w, null(), 0);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(w, &mut ps);
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(w, &mut r);
            let mem = CreateCompatibleDC(dc);
            let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
            let old = SelectObject(mem, bmp as _);
            paint_test(mem, r.right, r.bottom);
            BitBlt(dc, 0, 0, r.right, r.bottom, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old);
            DeleteObject(bmp as _);
            DeleteDC(mem);
            EndPaint(w, &ps);
            0
        }
        WM_DESTROY => 0,
        _ => DefWindowProcW(w, msg, wp, lp),
    }
}

unsafe fn paint_test(dc: HDC, w: i32, h: i32) {
    let fill = |[x, y, ww, hh]: Block, [r, g, b]: Colour| {
        let b = CreateSolidBrush(rgb(r, g, b));
        FillRect(dc, &RECT { left: x, top: y, right: x + ww, bottom: y + hh }, b);
        DeleteObject(b as _);
    };
    let font = |size: i32, weight: i32| CreateFontW(-size, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
    let t = test(|_| ());
    for (block, colour) in t.blocks(w, h, TICK.load(Ordering::SeqCst) as i32) {
        fill(block, colour);
    }
    if t.checkers() {
        let bits = monitortest::checkerboard(w as u32, h as u32);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
        StretchDIBits(dc, 0, 0, w, h, 0, 0, w, h, bits.as_ptr() as _, &bi, DIB_RGB_COLORS, SRCCOPY);
    }
    SetBkMode(dc, TRANSPARENT as _);
    SetTextColor(dc, 0);
    for (top, size, says) in t.lines() {
        let font = font(size, 400);
        let of = SelectObject(dc, font as _);
        let says: Vec<u16> = says.encode_utf16().collect();
        TextOutW(dc, monitortest::TEXT_LEFT, top, says.as_ptr(), says.len() as i32);
        SelectObject(dc, of);
        DeleteObject(font as _);
    }
    if let Some(says) = t.help() {
        let ((bw, bh), (rx, ry), [under, [r, g, b]]) = (monitortest::HELP, monitortest::HELP_ROOM, monitortest::HELP_COLOURS);
        let (x, y) = (w / 2 - bw / 2, h / 2 - bh / 2);
        fill([x, y, bw, bh], under);
        let says: Vec<u16> = says.encode_utf16().collect();
        let font = font(monitortest::HELP_TEXT, 600);
        let of = SelectObject(dc, font as _);
        SetTextColor(dc, rgb(r, g, b));
        let mut at = RECT { left: x + rx, top: y + ry, right: x + bw - rx, bottom: y + bh };
        DrawTextW(dc, says.as_ptr(), says.len() as i32, &mut at, DT_CENTER | DT_WORDBREAK);
        SelectObject(dc, of);
        DeleteObject(font as _);
    }
}

// ---------------------------------------------------------------- actions toolbar

static BAR: AtomicIsize = AtomicIsize::new(0);
static BAR_ACTIONS: crate::locks::Mutex<Vec<Action>> = crate::locks::Mutex::new(Vec::new());
/// Where the person put the toolbar. It can stand elsewhere, as when the screen of its place isn't
/// connected: the place stays for when that is back.
static BAR_PLACE: crate::locks::Mutex<Option<(i32, i32)>> = crate::locks::Mutex::new(None);

pub fn toolbar_open() -> bool {
    BAR.load(Ordering::SeqCst) != 0
}

/// Show the toolbar with these actions at (x, y), or close it when it's open.
pub fn toggle_toolbar(actions: Vec<Action>, at: Option<(i32, i32)>) {
    let h = BAR.swap(0, Ordering::SeqCst) as HWND;
    if !h.is_null() {
        unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
        return;
    }
    if let Ok(mut a) = BAR_ACTIONS.lock() {
        *a = actions;
    }
    *BAR_PLACE.lock().unwrap_or_else(|e| e.into_inner()) = at;
    // (A window that closes under the pointer doesn't say that this has left it.)
    HOVER.store(-1, Ordering::SeqCst);
    own_thread(move || unsafe {
        class("SharecrabActions", Some(bar_proc), IDC_ARROW);
        let n = BAR_ACTIONS.lock().map(|a| a.len()).unwrap_or(0) as i32;
        let size = |dpi: u32| ((GRIP + n * BUTTON) * dpi as i32 / 96, BUTTON * dpi as i32 / 96);
        let sized = |(x, y)| (x, y, size(crate::capture::dpi_at(x, y)));
        let seen = |&(x, y, (w, h)): &(i32, i32, (i32, i32))| crate::capture::monitor_list().iter().any(|m| crate::actions::on_the_screens([x, y, w, h], m.0).is_some());
        let (x, y, (w, h)) = at.map(sized).filter(seen).unwrap_or_else(|| {
            let r = crate::capture::cursor_monitor();
            let (_, _, size) = sized((r.x, r.y));
            (r.x + (r.w - size.0) / 2, r.y + 40, size)
        });
        let n = wide("SharecrabActions");
        let win = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, n.as_ptr(), wide("Sharecrab actions").as_ptr(), WS_POPUP, x, y, w, h, null_mut(), null_mut(), GetModuleHandleW(null()), null());
        if win.is_null() {
            return win;
        }
        // (Its corner can be on another screen than most of it.)
        let (w, h) = size(windows_sys::Win32::UI::HiDpi::GetDpiForWindow(win).max(96));
        SetWindowPos(win, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        let round: u32 = 2;
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(win, 33, &round as *const u32 as _, 4);
        BAR.store(win as isize, Ordering::SeqCst);
        ShowWindow(win, SW_SHOWNOACTIVATE);
        win
    });
}

/// The toolbar's place (to remember it). None: it's closed, or has none yet.
pub fn toolbar_place() -> Option<(i32, i32)> {
    toolbar_open().then(|| *BAR_PLACE.lock().unwrap_or_else(|e| e.into_inner())).flatten()
}

static HOVER: AtomicIsize = AtomicIsize::new(-1);

unsafe extern "system" fn bar_proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::sys::asked(|| bar_does(w, msg, wp, lp)).unwrap_or_else(|| DefWindowProcW(w, msg, wp, lp))
}

unsafe fn bar_does(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let k = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(w).max(96) as f32 / 96.0;
    let at = |lp: LPARAM| {
        let x = (lp & 0xFFFF) as i16 as f32 / k;
        ((x - GRIP as f32) / BUTTON as f32).floor() as isize
    };
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_DPICHANGED => crate::sys::rescaled(w, lp),
        WM_NCHITTEST => {
            let mut p = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            ScreenToClient(w, &mut p);
            if (p.x as f32) < GRIP as f32 * k { HTCAPTION as LRESULT } else { HTCLIENT as LRESULT }
        }
        // (A click on the grip begins and ends a move too, without one.)
        WM_ENTERSIZEMOVE | WM_EXITSIZEMOVE => {
            static FROM: crate::locks::Mutex<(i32, i32)> = crate::locks::Mutex::new((0, 0));
            let mut r: RECT = std::mem::zeroed();
            if GetWindowRect(w, &mut r) != 0 {
                let at = (r.left, r.top);
                let from = std::mem::replace(&mut *FROM.lock().unwrap_or_else(|e| e.into_inner()), at);
                if msg == WM_EXITSIZEMOVE && at != from {
                    *BAR_PLACE.lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            let i = at(lp);
            if HOVER.swap(i, Ordering::SeqCst) != i {
                InvalidateRect(w, null(), 0);
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: w, dwHoverTime: 0 };
                TrackMouseEvent(&mut t);
            }
            0
        }
        0x02A3 => {
            HOVER.store(-1, Ordering::SeqCst);
            InvalidateRect(w, null(), 0);
            0
        }
        WM_LBUTTONUP => {
            let i = at(lp);
            let a = BAR_ACTIONS.lock().ok().and_then(|v| v.get(i.max(0) as usize).copied()).filter(|_| i >= 0);
            if let Some(a) = a {
                crate::native::run(a, false);
            }
            0
        }
        // Closed as by its hotkey: it stays closed at the next start.
        WM_RBUTTONUP => {
            crate::native::run(crate::settings::Action::ActionsToolbar, false);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(w, &mut ps);
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(w, &mut r);
            let mem = CreateCompatibleDC(dc);
            let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
            let old = SelectObject(mem, bmp as _);
            let b = CreateSolidBrush(rgb(0x26, 0x26, 0x28));
            FillRect(mem, &r, b);
            DeleteObject(b as _);
            let px = |v: i32| (v as f32 * k).round() as i32;
            // The grip: three dots.
            let dot = CreateSolidBrush(rgb(0x80, 0x80, 0x80));
            for i in 0..3 {
                let c = r.bottom / 2 - px(6) + i * px(6);
                FillRect(mem, &RECT { left: px(5), top: c, right: px(8), bottom: c + px(3) }, dot);
            }
            DeleteObject(dot as _);
            let font = CreateFontW(-px(18), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe MDL2 Assets").as_ptr());
            let of = SelectObject(mem, font as _);
            SetBkMode(mem, TRANSPARENT as _);
            let list = BAR_ACTIONS.lock().map(|v| v.clone()).unwrap_or_default();
            for (i, a) in list.iter().enumerate() {
                let x = px(GRIP) + i as i32 * px(BUTTON);
                let mut cell = RECT { left: x, top: 0, right: x + px(BUTTON), bottom: r.bottom };
                if HOVER.load(Ordering::SeqCst) == i as isize {
                    let hb = CreateSolidBrush(rgb(0x3A, 0x3A, 0x3E));
                    FillRect(mem, &cell, hb);
                    DeleteObject(hb as _);
                }
                SetTextColor(mem, rgb(0xEE, 0xEE, 0xEE));
                let t: Vec<u16> = a.info().icon.encode_utf16().collect();
                DrawTextW(mem, t.as_ptr(), t.len() as i32, &mut cell, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            SelectObject(mem, of);
            DeleteObject(font as _);
            BitBlt(dc, 0, 0, r.right, r.bottom, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old);
            DeleteObject(bmp as _);
            DeleteDC(mem);
            EndPaint(w, &ps);
            0
        }
        WM_DESTROY => {
            let _ = BAR.compare_exchange(w as isize, 0, Ordering::SeqCst, Ordering::SeqCst);
            0
        }
        _ => DefWindowProcW(w, msg, wp, lp),
    }
}

// ---------------------------------------------------------------- pointer highlighter

static RING: AtomicIsize = AtomicIsize::new(0);

pub fn highlighter_on() -> bool {
    RING.load(Ordering::SeqCst) != 0
}

/// A ring around the pointer everywhere on screen (clicks go through it), or off again.
pub fn toggle_highlighter() {
    let h = RING.swap(0, Ordering::SeqCst) as HWND;
    if !h.is_null() {
        unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
        return;
    }
    own_thread(|| unsafe {
        class("SharecrabPointerRing", Some(ring_proc), IDC_ARROW);
        let n = wide("SharecrabPointerRing");
        let win = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            n.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            48,
            48,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if win.is_null() {
            return win;
        }
        RING.store(win as isize, Ordering::SeqCst);
        draw_ring(win, false);
        ShowWindow(win, SW_SHOWNOACTIVATE);
        SetTimer(win, 1, 8, None);
        win
    });
}

/// Put the ring picture (premultiplied, see-through around it) on the window, centred on the pointer.
unsafe fn draw_ring(w: HWND, held: bool) {
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    // It has the scale of the screen the pointer is on.
    let dpi = super::capture::dpi_at(p.x, p.y);
    let pic = crate::webcam::ring_at(held, dpi as f32 / 96.0);
    let screen = GetDC(null_mut());
    let mem = CreateCompatibleDC(screen);
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: pic.w as i32, biHeight: -(pic.h as i32), biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
    let mut bits: *mut core::ffi::c_void = null_mut();
    let dib = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if !dib.is_null() {
        std::ptr::copy_nonoverlapping(pic.px.as_ptr(), bits as *mut u8, pic.px.len());
        let old = SelectObject(mem, dib as _);
        let size = SIZE { cx: pic.w as i32, cy: pic.h as i32 };
        let at = POINT { x: p.x - pic.w as i32 / 2, y: p.y - pic.h as i32 / 2 };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        UpdateLayeredWindow(w, screen, &at, &size, mem, &src, 0, &blend, ULW_ALPHA);
        SelectObject(mem, old);
        DeleteObject(dib as _);
    }
    DeleteDC(mem);
    ReleaseDC(null_mut(), screen);
}

static RING_WAS: AtomicIsize = AtomicIsize::new(-1);

unsafe extern "system" fn ring_proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::sys::asked(|| ring_does(w, msg, wp, lp)).unwrap_or_else(|| DefWindowProcW(w, msg, wp, lp))
}

unsafe fn ring_does(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            let held = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|k| GetAsyncKeyState(*k as i32) as u16 & 0x8000 != 0);
            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            // Only redrawn when the pointer moved or a button changed.
            let key = ((p.x as isize) << 32) ^ ((p.y as isize) << 1) ^ held as isize;
            if RING_WAS.swap(key, Ordering::SeqCst) != key {
                draw_ring(w, held);
            }
            0
        }
        WM_DESTROY => {
            let _ = RING.compare_exchange(w as isize, 0, Ordering::SeqCst, Ordering::SeqCst);
            0
        }
        _ => DefWindowProcW(w, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switched_twice_at_once_it_is_closed() {
        toggle_toolbar(Vec::new(), None);
        assert!(toolbar_open());
        toggle_toolbar(Vec::new(), None);
        assert!(!toolbar_open());
    }

    #[test]
    fn the_ring_switched_twice_at_once_is_gone() {
        toggle_highlighter();
        assert!(highlighter_on());
        toggle_highlighter();
        assert!(!highlighter_on());
    }
}
