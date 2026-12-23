//! Small windows of their own: the monitor test (whole-screen colours and patterns), the actions
//! toolbar (buttons for chosen actions, always at hand) and the pointer highlighter (a ring that
//! follows the mouse, which clicks go through).

use crate::settings::Action;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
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

/// Run a window's messages on a thread of its own until it closes.
fn own_thread(f: impl FnOnce() -> HWND + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let w = f();
        if w.is_null() {
            return;
        }
        let mut m: MSG = std::mem::zeroed();
        while IsWindow(w) != 0 && GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    });
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

// ---------------------------------------------------------------- monitor test

/// The test's modes and their steps.
const MODES: [&str; 5] = ["Grey", "Colours", "Gradients", "Patterns", "Motion"];
static MODE: AtomicU32 = AtomicU32::new(0);
static STEP: AtomicU32 = AtomicU32::new(0);
static TICK: AtomicU32 = AtomicU32::new(0);
static HELP: AtomicBool = AtomicBool::new(true);

fn steps(mode: u32) -> u32 {
    match mode {
        0 => 6,
        1 => 8,
        2 => 2,
        3 => 4,
        _ => 2,
    }
}

/// What the test shows now, in words.
pub fn test_label(mode: u32, step: u32) -> String {
    let what = match (mode, step) {
        (0, s) => ["Black", "20 % grey", "40 % grey", "60 % grey", "80 % grey", "White"][s as usize % 6].to_string(),
        (1, s) => ["Red", "Green", "Blue", "White", "Black", "Cyan", "Magenta", "Yellow"][s as usize % 8].to_string(),
        (2, 0) => "Grey and colour gradients (look for bands)".into(),
        (2, _) => "Dark gradient (look for steps in the shadows)".into(),
        (3, s) => ["1-pixel checkerboard", "1-pixel lines", "Grid", "Text sharpness"][s as usize % 4].to_string(),
        (_, 0) => "Moving bar (look for blur and trails)".into(),
        _ => "Moving squares".into(),
    };
    format!("{}: {what}", MODES[mode as usize % 5])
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
        (MODE.store(0, Ordering::SeqCst), STEP.store(0, Ordering::SeqCst), HELP.store(true, Ordering::SeqCst));
        let n = wide("SharecrabMonitorTest");
        let w = CreateWindowExW(WS_EX_TOPMOST, n.as_ptr(), wide("Monitor test").as_ptr(), WS_POPUP | WS_VISIBLE, r.left, r.top, r.right - r.left, r.bottom - r.top, null_mut(), null_mut(), GetModuleHandleW(null()), null());
        SetForegroundWindow(w);
        SetTimer(w, 1, 16, None);
        w
    });
}

unsafe extern "system" fn test_proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let next = |d: i32| {
        let (m, s) = (MODE.load(Ordering::SeqCst), STEP.load(Ordering::SeqCst) as i32 + d);
        if s < 0 {
            let m = (m + 4) % 5;
            MODE.store(m, Ordering::SeqCst);
            STEP.store(steps(m) - 1, Ordering::SeqCst);
        } else if s as u32 >= steps(m) {
            MODE.store((m + 1) % 5, Ordering::SeqCst);
            STEP.store(0, Ordering::SeqCst);
        } else {
            STEP.store(s as u32, Ordering::SeqCst);
        }
        HELP.store(false, Ordering::SeqCst);
        InvalidateRect(w, null(), 0);
    };
    match msg {
        WM_KEYDOWN => {
            match wp as u16 {
                VK_ESCAPE => {
                    DestroyWindow(w);
                }
                VK_LEFT | VK_UP | VK_PRIOR | VK_BACK => next(-1),
                VK_F1 | 0x48 => {
                    HELP.fetch_xor(true, Ordering::SeqCst);
                    InvalidateRect(w, null(), 0);
                }
                _ => next(1),
            }
            0
        }
        WM_LBUTTONUP => {
            next(1);
            0
        }
        WM_RBUTTONUP => {
            next(-1);
            0
        }
        WM_TIMER => {
            if MODE.load(Ordering::SeqCst) == 4 {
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
    let fill = |x: i32, y: i32, ww: i32, hh: i32, c: u32| {
        let b = CreateSolidBrush(c);
        FillRect(dc, &RECT { left: x, top: y, right: x + ww, bottom: y + hh }, b);
        DeleteObject(b as _);
    };
    let (mode, step) = (MODE.load(Ordering::SeqCst), STEP.load(Ordering::SeqCst));
    match mode {
        0 => {
            let v = (step * 255 / 5) as u8;
            fill(0, 0, w, h, rgb(v, v, v));
        }
        1 => {
            let c = [rgb(255, 0, 0), rgb(0, 255, 0), rgb(0, 0, 255), rgb(255, 255, 255), 0, rgb(0, 255, 255), rgb(255, 0, 255), rgb(255, 255, 0)][step as usize % 8];
            fill(0, 0, w, h, c);
        }
        2 => {
            // Bands of gradients, one column per pixel.
            let rows: &[[f32; 3]] = if step == 0 { &[[1.0, 1.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] } else { &[[0.15, 0.15, 0.15]] };
            let band = h / rows.len() as i32;
            for (i, c) in rows.iter().enumerate() {
                for x in 0..w {
                    let t = x as f32 / (w - 1).max(1) as f32 * 255.0;
                    let v = |k: usize| (t * c[k]).round() as u8;
                    fill(x, i as i32 * band, 1, band, rgb(v(0), v(1), v(2)));
                }
            }
        }
        3 => {
            fill(0, 0, w, h, 0);
            match step {
                0 => {
                    // 1-pixel checkerboard, drawn as a bitmap.
                    let mut bits = vec![0u32; (w * h) as usize];
                    for y in 0..h {
                        for x in 0..w {
                            bits[(y * w + x) as usize] = if (x + y) % 2 == 0 { 0xFFFFFF } else { 0 };
                        }
                    }
                    let mut bi: BITMAPINFO = std::mem::zeroed();
                    bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
                    StretchDIBits(dc, 0, 0, w, h, 0, 0, w, h, bits.as_ptr() as _, &bi, DIB_RGB_COLORS, SRCCOPY);
                }
                1 => {
                    for y in (0..h).step_by(2) {
                        fill(0, y, w, 1, rgb(255, 255, 255));
                    }
                }
                2 => {
                    for x in (0..w).step_by(32) {
                        fill(x, 0, 1, h, rgb(200, 200, 200));
                    }
                    for y in (0..h).step_by(32) {
                        fill(0, y, w, 1, rgb(200, 200, 200));
                    }
                }
                _ => {
                    fill(0, 0, w, h, rgb(255, 255, 255));
                    SetBkMode(dc, TRANSPARENT as _);
                    SetTextColor(dc, 0);
                    for (i, size) in [8, 9, 10, 11, 12, 14, 16, 20, 28].iter().enumerate() {
                        let font = CreateFontW(-size, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
                        let of = SelectObject(dc, font as _);
                        let t: Vec<u16> = format!("{size} px  The quick brown fox jumps over the lazy dog 0123456789").encode_utf16().collect();
                        TextOutW(dc, 40, 40 + i as i32 * 46, t.as_ptr(), t.len() as i32);
                        SelectObject(dc, of);
                        DeleteObject(font as _);
                    }
                }
            }
        }
        _ => {
            fill(0, 0, w, h, rgb(40, 40, 40));
            let t = TICK.load(Ordering::SeqCst) as i32;
            if step == 0 {
                let x = (t * 16) % (w + 80) - 80;
                fill(x, 0, 80, h, rgb(255, 255, 255));
            } else {
                for k in 0..6 {
                    let x = (t * (6 + k * 4)) % (w + 120) - 120;
                    fill(x, 60 + k * (h - 120) / 6, 120, 120, rgb(255, 255, 255));
                }
            }
        }
    }
    if HELP.load(Ordering::SeqCst) {
        let text = format!("{}\n\nClick or → for the next, right-click or ← for the one before, H shows this again, Esc closes.", test_label(mode, step));
        let t: Vec<u16> = text.encode_utf16().collect();
        let font = CreateFontW(-20, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
        let of = SelectObject(dc, font as _);
        fill(w / 2 - 360, h / 2 - 70, 720, 140, rgb(30, 30, 30));
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, rgb(240, 240, 240));
        let mut r = RECT { left: w / 2 - 340, top: h / 2 - 54, right: w / 2 + 340, bottom: h / 2 + 60 };
        DrawTextW(dc, t.as_ptr(), t.len() as i32, &mut r, DT_CENTER | DT_WORDBREAK);
        SelectObject(dc, of);
        DeleteObject(font as _);
    }
}

// ---------------------------------------------------------------- actions toolbar

static BAR: AtomicIsize = AtomicIsize::new(0);
static BAR_ACTIONS: std::sync::Mutex<Vec<Action>> = std::sync::Mutex::new(Vec::new());
const BUTTON: i32 = 40;
const GRIP: i32 = 14;

/// The icon each action shows on the toolbar.
pub fn icon(a: Action) -> &'static str {
    match a {
        Action::Region => "\u{F407}",
        Action::Fullscreen => "\u{E7F4}",
        Action::ActiveWindow => "\u{E737}",
        Action::ActiveMonitor => "\u{E7F8}",
        Action::LastRegion => "\u{E72C}",
        Action::RecordVideo => "\u{E714}",
        Action::RecordGif => "\u{E786}",
        Action::Ocr => "\u{E8D2}",
        Action::ColorPicker => "\u{E790}",
        Action::QrScan => "\u{ED14}",
        Action::UploadClipboard => "\u{E898}",
        Action::OpenMainWindow => "\u{E80F}",
        Action::OpenScreenshotsFolder => "\u{E8B7}",
        Action::ScrollingCapture => "\u{E8CB}",
        Action::Ruler | Action::RulerBar => "\u{ECC6}",
        Action::RegionLive => "\u{F407}",
        Action::ClipboardPreview => "\u{E77F}",
        Action::VideoConverter => "\u{E8AB}",
        Action::SaveReplay => "\u{E81C}",
        Action::PinRegion => "\u{E718}",
        Action::AnalyzeImage => "\u{E9D9}",
        _ => "\u{E700}",
    }
}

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
    own_thread(move || unsafe {
        class("SharecrabActions", Some(bar_proc), IDC_ARROW);
        let n = BAR_ACTIONS.lock().map(|a| a.len()).unwrap_or(0) as i32;
        let k = windows_sys::Win32::UI::HiDpi::GetDpiForSystem() as f32 / 96.0;
        let (w, h) = (((GRIP + n * BUTTON) as f32 * k) as i32, (BUTTON as f32 * k) as i32);
        let (x, y) = at.unwrap_or_else(|| {
            let r = crate::capture::cursor_monitor();
            (r.x + (r.w - w) / 2, r.y + 40)
        });
        let n = wide("SharecrabActions");
        let win = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, n.as_ptr(), wide("Sharecrab actions").as_ptr(), WS_POPUP, x, y, w, h, null_mut(), null_mut(), GetModuleHandleW(null()), null());
        if win.is_null() {
            return win;
        }
        let round: u32 = 2;
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(win, 33, &round as *const u32 as _, 4);
        BAR.store(win as isize, Ordering::SeqCst);
        ShowWindow(win, SW_SHOWNOACTIVATE);
        win
    });
}

/// Where the toolbar is (to remember it).
pub fn toolbar_place() -> Option<(i32, i32)> {
    let h = BAR.load(Ordering::SeqCst) as HWND;
    if h.is_null() {
        return None;
    }
    let mut r: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetWindowRect(h, &mut r) };
    Some((r.left, r.top))
}

static HOVER: AtomicIsize = AtomicIsize::new(-1);

unsafe extern "system" fn bar_proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let k = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(w).max(96) as f32 / 96.0;
    let at = |lp: LPARAM| {
        let x = (lp & 0xFFFF) as i16 as f32 / k;
        ((x - GRIP as f32) / BUTTON as f32).floor() as isize
    };
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_NCHITTEST => {
            let mut p = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            ScreenToClient(w, &mut p);
            if (p.x as f32) < GRIP as f32 * k { HTCAPTION as LRESULT } else { HTCLIENT as LRESULT }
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
                let t: Vec<u16> = icon(*a).encode_utf16().collect();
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
    let pic = crate::webcam::ring(held);
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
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
    #[test]
    fn test_steps_have_names() {
        for m in 0..5 {
            for s in 0..super::steps(m) {
                let l = super::test_label(m, s);
                assert!(l.contains(':') && l.len() > 8, "{l}");
            }
        }
        assert_eq!(super::test_label(1, 2), "Colours: Blue");
    }
}
