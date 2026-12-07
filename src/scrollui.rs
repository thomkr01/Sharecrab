//! The small bar shown during a scrolling capture: how much has been joined so far, and buttons to
//! let Sharecrab scroll or scroll yourself, finish, or cancel. Like the recording bar it is left
//! out of every picture (Windows keeps it out), never takes the focus (the page keeps the keyboard
//! and the mouse wheel), and can be dragged by its text.

use crate::capture::Rect;
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU8, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// What the person asked for with the bar's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Switch between Sharecrab scrolling and scrolling yourself.
    Switch,
    Done,
    Cancel,
}

static PRESSED: AtomicU8 = AtomicU8::new(0);

/// The button pressed since last asked, if any.
pub fn take() -> Option<Command> {
    match PRESSED.swap(0, Ordering::SeqCst) {
        1 => Some(Command::Switch),
        2 => Some(Command::Done),
        3 => Some(Command::Cancel),
        _ => None,
    }
}

struct Shown {
    text: String,
    auto: bool,
}

thread_local! {
    static SHOWN: RefCell<Shown> = const { RefCell::new(Shown { text: String::new(), auto: false }) };
}

const H: i32 = 38;
const TEXT_W: i32 = 300;
const BUTTONS: [i32; 3] = [126, 70, 76];

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The buttons' words.
pub fn labels(auto: bool) -> [&'static str; 3] {
    [if auto { "I'll scroll" } else { "Scroll for me" }, "Done", "Cancel"]
}

/// The text on the bar.
pub fn status(auto: bool, height: u32, shots: usize, gap: bool) -> String {
    if gap {
        "Lost the join: scroll back to where it was".into()
    } else if auto {
        format!("Scrolling for you \u{00B7} {height} px, {shots} pictures")
    } else {
        format!("Scroll the page yourself \u{00B7} {height} px, {shots} pictures")
    }
}

unsafe fn scale(hwnd: HWND) -> f32 {
    let d = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
    if d == 0 { 1.0 } else { d as f32 / 96.0 }
}

/// Show the bar beside `area` (on the calling thread, which must handle its messages). None when
/// Windows can't keep it out of pictures: then it isn't shown at all.
pub unsafe fn show(area: Rect, auto: bool) -> Option<HWND> {
    PRESSED.store(0, Ordering::SeqCst);
    let hinst = GetModuleHandleW(null());
    let class = wide("SharecrabScrollBar");
    let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: hinst, lpszClassName: class.as_ptr(), hCursor: LoadCursorW(null_mut(), IDC_ARROW), ..std::mem::zeroed() };
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), wide("Sharecrab scrolling capture").as_ptr(), WS_POPUP, area.x, area.y, 10, 10, null_mut(), null_mut(), hinst, null());
    if hwnd.is_null() {
        return None;
    }
    if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
        DestroyWindow(hwnd);
        return None;
    }
    let round: u32 = 2;
    windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 33, &round as *const u32 as _, 4);
    let k = scale(hwnd);
    let (w, h) = (((TEXT_W + BUTTONS.iter().sum::<i32>()) as f32 * k) as i32, (H as f32 * k) as i32);
    let mon = MonitorFromPoint(POINT { x: area.x + area.w / 2, y: area.y + area.h / 2 }, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let monitor = if GetMonitorInfoW(mon, &mut mi) != 0 {
        let r = mi.rcWork;
        Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
    } else {
        crate::capture::virtual_screen()
    };
    let (x, y) = crate::recbar::place(area, monitor, w, h);
    update(hwnd, &status(auto, 0, 1, false), auto);
    SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    Some(hwnd)
}

/// The outline around the area being captured, as a picked window is outlined: a blue frame just
/// outside the area, left out of every picture (Windows keeps it out) and letting clicks and the
/// mouse wheel through to the page.
pub unsafe fn outline(area: Rect) -> Option<HWND> {
    const EDGE: i32 = 3;
    let (x, y, w, h) = (area.x - EDGE, area.y - EDGE, area.w + 2 * EDGE, area.h + 2 * EDGE);
    if w <= 2 * EDGE || h <= 2 * EDGE {
        return None;
    }
    let hinst = GetModuleHandleW(null());
    let class = wide("SharecrabScrollOutline");
    let wc = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: hinst, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
        class.as_ptr(),
        wide("Sharecrab scrolling area").as_ptr(),
        WS_POPUP,
        x,
        y,
        w,
        h,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        return None;
    }
    // Never in the picture; without that it isn't shown at all.
    if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
        DestroyWindow(hwnd);
        return None;
    }
    // The frame: a dark line outside, the accent blue inside it, the area itself clear.
    let px = frame_pixels(w, h, EDGE);
    let screen = GetDC(null_mut());
    let dc = CreateCompatibleDC(screen);
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB as _;
    let mut bits: *mut std::ffi::c_void = null_mut();
    let bmp = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if !bmp.is_null() && !bits.is_null() {
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
        let old = SelectObject(dc, bmp as _);
        let size = SIZE { cx: w, cy: h };
        let src = POINT { x: 0, y: 0 };
        let dst = POINT { x, y };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        UpdateLayeredWindow(hwnd, screen, &dst, &size, dc, &src, 0, &blend, ULW_ALPHA);
        SelectObject(dc, old);
        DeleteObject(bmp as _);
    }
    DeleteDC(dc);
    ReleaseDC(null_mut(), screen);
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    Some(hwnd)
}

/// The outline's pixels (premultiplied BGRA): `edge` pixels of frame around a clear middle.
pub fn frame_pixels(w: i32, h: i32, edge: i32) -> Vec<u8> {
    let mut px = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let d = x.min(y).min(w - 1 - x).min(h - 1 - y);
            if d >= edge {
                continue;
            }
            let i = ((y * w + x) * 4) as usize;
            // Outermost pixel dark (seen on light pages), the rest the accent blue.
            let (b, g, r) = if d == 0 { (0x20, 0x20, 0x20) } else { (0xF7, 0xC3, 0x4F) };
            px[i..i + 4].copy_from_slice(&[b, g, r, 255]);
        }
    }
    px
}

/// New text or mode; redrawn only when it changed.
pub unsafe fn update(hwnd: HWND, text: &str, auto: bool) {
    let changed = SHOWN.with(|s| {
        let mut s = s.borrow_mut();
        let c = s.text != text || s.auto != auto;
        s.text = text.to_string();
        s.auto = auto;
        c
    });
    if changed {
        InvalidateRect(hwnd, null(), 0);
    }
}

/// Handle the bar's waiting messages (and hand back hotkeys pressed meanwhile, by index).
pub unsafe fn pump() -> Vec<usize> {
    let mut hotkeys = Vec::new();
    let mut m: MSG = std::mem::zeroed();
    while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
        if m.message == WM_HOTKEY {
            hotkeys.push(m.wParam);
            continue;
        }
        if m.hwnd.is_null() {
            continue;
        }
        TranslateMessage(&m);
        DispatchMessageW(&m);
    }
    hotkeys
}

/// Which button is at x (window pixels), if any.
fn button_at(x: i32, k: f32) -> Option<usize> {
    let mut left = (TEXT_W as f32 * k) as i32;
    for (i, w) in BUTTONS.iter().enumerate() {
        let right = left + (*w as f32 * k) as i32;
        if x >= left && x < right {
            return Some(i);
        }
        left = right;
    }
    None
}

unsafe extern "system" fn proc_(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_NCHITTEST => {
            let mut p = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            ScreenToClient(w, &mut p);
            if button_at(p.x, scale(w)).is_some() { HTCLIENT as LRESULT } else { HTCAPTION as LRESULT }
        }
        WM_LBUTTONUP => {
            if let Some(i) = button_at((lp & 0xFFFF) as i16 as i32, scale(w)) {
                PRESSED.store(i as u8 + 1, Ordering::SeqCst);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(w, &mut ps);
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(w, &mut r);
            paint(dc, r, scale(w));
            EndPaint(w, &ps);
            0
        }
        _ => DefWindowProcW(w, msg, wp, lp),
    }
}

unsafe fn paint(dc: HDC, r: RECT, k: f32) {
    let mem = CreateCompatibleDC(dc);
    let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
    let old = SelectObject(mem, bmp as _);
    let rgb = |r: u8, g: u8, b: u8| r as u32 | (g as u32) << 8 | (b as u32) << 16;
    let bg = CreateSolidBrush(rgb(0x26, 0x26, 0x28));
    FillRect(mem, &r, bg);
    DeleteObject(bg as _);
    let px = |v: i32| (v as f32 * k) as i32;
    let font = CreateFontW(-px(14), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
    let of = SelectObject(mem, font as _);
    SetBkMode(mem, TRANSPARENT as _);
    let (text, auto) = SHOWN.with(|s| {
        let s = s.borrow();
        (s.text.clone(), s.auto)
    });
    let draw = |t: &str, mut rc: RECT, colour: u32, flags: u32| {
        SetTextColor(mem, colour);
        let v: Vec<u16> = t.encode_utf16().collect();
        DrawTextW(mem, v.as_ptr(), v.len() as i32, &mut rc, flags | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
    };
    draw(&text, RECT { left: px(12), top: 0, right: px(TEXT_W - 6), bottom: r.bottom }, rgb(0xEE, 0xEE, 0xEE), DT_LEFT | DT_END_ELLIPSIS);
    let mut left = px(TEXT_W);
    for (i, (label, bw)) in labels(auto).iter().zip(BUTTONS).enumerate() {
        let right = left + px(bw);
        let cell = RECT { left: left + px(3), top: px(5), right: right - px(3), bottom: r.bottom - px(5) };
        let fill = CreateSolidBrush(if i == 1 { rgb(0x2A, 0x6F, 0x8E) } else { rgb(0x3A, 0x3A, 0x3E) });
        FillRect(mem, &cell, fill);
        DeleteObject(fill as _);
        draw(label, cell, rgb(0xFF, 0xFF, 0xFF), DT_CENTER);
        left = right;
    }
    SelectObject(mem, of);
    DeleteObject(font as _);
    BitBlt(dc, 0, 0, r.right, r.bottom, mem, 0, 0, SRCCOPY);
    SelectObject(mem, old);
    DeleteObject(bmp as _);
    DeleteDC(mem);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The outline: a frame around a clear middle (the captured area shows through untouched).
    #[test]
    fn outline_frames_a_clear_middle() {
        let (w, h) = (40, 30);
        let px = frame_pixels(w, h, 3);
        let at = |x: i32, y: i32| &px[((y * w + x) * 4) as usize..][..4];
        assert_eq!(at(0, 0), &[0x20, 0x20, 0x20, 255], "dark outer line");
        assert_eq!(at(1, 15), &[0xF7, 0xC3, 0x4F, 255], "blue frame");
        assert_eq!(at(39, 29), &[0x20, 0x20, 0x20, 255]);
        assert_eq!(at(3, 3), &[0, 0, 0, 0], "the area itself clear");
        assert_eq!(at(20, 15), &[0, 0, 0, 0]);
    }

    #[test]
    fn words_and_buttons() {
        assert_eq!(labels(true)[0], "I'll scroll");
        assert_eq!(labels(false)[0], "Scroll for me");
        assert!(status(false, 2400, 3, false).contains("2400 px"));
        assert!(status(true, 0, 1, true).contains("scroll back"));
        // Buttons follow the text, left to right.
        assert_eq!(button_at(TEXT_W + 1, 1.0), Some(0));
        assert_eq!(button_at(TEXT_W + BUTTONS[0] + 1, 1.0), Some(1));
        assert_eq!(button_at(TEXT_W + BUTTONS[0] + BUTTONS[1] + 1, 1.0), Some(2));
        assert_eq!(button_at(5, 1.0), None);
    }
}

#[cfg(test)]
mod picture {
    /// The bar drawn into memory (never shown), saved with SHARECRAB_SHOT_DIR to look at.
    #[test]
    fn bar_drawing() {
        use super::*;
        unsafe {
            for (auto, gap) in [(false, false), (true, false), (false, true)] {
                SHOWN.with(|s| *s.borrow_mut() = Shown { text: status(auto, 4210, 7, gap), auto });
                let (w, h) = (TEXT_W + BUTTONS.iter().sum::<i32>(), H);
                let screen = GetDC(null_mut());
                let mem = CreateCompatibleDC(screen);
                let bmp = CreateCompatibleBitmap(screen, w, h);
                let old = SelectObject(mem, bmp as _);
                paint(mem, RECT { left: 0, top: 0, right: w, bottom: h }, 1.0);
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
                let mut px = vec![0u8; (w * h * 4) as usize];
                SelectObject(mem, old);
                GetDIBits(mem, bmp, 0, h as u32, px.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS);
                DeleteObject(bmp as _);
                DeleteDC(mem);
                ReleaseDC(null_mut(), screen);
                let at = |x: i32, y: i32| {
                    let i = ((y * w + x) * 4) as usize;
                    [px[i + 2], px[i + 1], px[i]]
                };
                assert_eq!(at(2, 2), [0x26, 0x26, 0x28]);
                assert_eq!(at(TEXT_W + BUTTONS[0] + 6, 8), [0x2A, 0x6F, 0x8E], "Done is the blue one");
                if let Ok(dir) = std::env::var("SHARECRAB_SHOT_DIR") {
                    let img = image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
                        let [r, g, b] = at(x as i32, y as i32);
                        image::Rgba([r, g, b, 255])
                    });
                    img.save(std::path::Path::new(&dir).join(format!("scrollbar-{auto}-{gap}.png"))).unwrap();
                }
            }
        }
    }
}
