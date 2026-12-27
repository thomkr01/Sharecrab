//! The ruler bar: a see-through bar with pixel marks that stays on top.
//! Drag it anywhere; it shows how far the pointer is from its start, live. R turns it upright or
//! flat, the arrow keys move it a pixel (Shift: 10), the mouse wheel makes it longer or shorter,
//! Ctrl+C copies the distance, Esc or the menu closes it.

use crate::overlays::{mark, LENGTH, RULER_MENU, SHORTEST, THICK};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU64, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static RULER: AtomicIsize = AtomicIsize::new(0);
static UPRIGHT: AtomicBool = AtomicBool::new(false);
/// Length in screen pixels.
static LEN: AtomicI32 = AtomicI32::new(LENGTH);
/// The pointer when last drawn.
static SEEN: AtomicU64 = AtomicU64::new(u64::MAX);

const MENU_TURN: usize = 1;
const MENU_LONGER: usize = 2;
const MENU_SHORTER: usize = 3;
const MENU_COPY: usize = 4;
const MENU_CLOSE: usize = 5;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

pub fn ruler_open() -> bool {
    RULER.load(Ordering::SeqCst) != 0
}

/// Show the ruler bar in the middle of the monitor with the pointer, or close it.
pub fn toggle_ruler() {
    let h = RULER.swap(0, Ordering::SeqCst) as HWND;
    if !h.is_null() {
        unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
        return;
    }
    std::thread::spawn(|| unsafe {
        let n = wide("SharecrabRulerBar");
        let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: GetModuleHandleW(null()), lpszClassName: n.as_ptr(), hCursor: LoadCursorW(null_mut(), IDC_SIZEALL), ..std::mem::zeroed() };
        RegisterClassW(&wc);
        let mon = crate::capture::cursor_monitor();
        let len = LEN.load(Ordering::SeqCst).clamp(SHORTEST, mon.w.max(mon.h).max(200));
        LEN.store(len, Ordering::SeqCst);
        UPRIGHT.store(false, Ordering::SeqCst);
        let t = thick();
        let (x, y) = (mon.x + (mon.w - len) / 2, mon.y + mon.h / 3);
        let w = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED, n.as_ptr(), wide("Sharecrab ruler").as_ptr(), WS_POPUP, x, y, len, t, null_mut(), null_mut(), GetModuleHandleW(null()), null());
        if w.is_null() {
            return;
        }
        SetLayeredWindowAttributes(w, 0, 230, LWA_ALPHA);
        RULER.store(w as isize, Ordering::SeqCst);
        ShowWindow(w, SW_SHOW);
        SetForegroundWindow(w);
        SetTimer(w, 1, 15, None);
        let mut m: MSG = std::mem::zeroed();
        while IsWindow(w) != 0 && GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    });
}

/// How thick the bar is, in screen pixels.
fn thick() -> i32 {
    let k = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForSystem() }.max(96) as i32;
    THICK as i32 * k / 96
}

/// Where the pointer is along the ruler (pixels from its start), and the ruler's place.
unsafe fn pointer_at(w: HWND) -> (i32, RECT) {
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(w, &mut r);
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    let at = if UPRIGHT.load(Ordering::SeqCst) { p.y - r.top } else { p.x - r.left };
    (at, r)
}

/// Set the length and direction, keeping the start where it is.
unsafe fn reshape(w: HWND) {
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(w, &mut r);
    let (len, t) = (LEN.load(Ordering::SeqCst), thick());
    let (cw, ch) = if UPRIGHT.load(Ordering::SeqCst) { (t, len) } else { (len, t) };
    SetWindowPos(w, null_mut(), r.left, r.top, cw, ch, SWP_NOZORDER | SWP_NOACTIVATE);
    InvalidateRect(w, null(), 0);
}

unsafe fn nudge(w: HWND, dx: i32, dy: i32) {
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(w, &mut r);
    SetWindowPos(w, null_mut(), r.left + dx, r.top + dy, 0, 0, SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE);
}

unsafe fn longer(w: HWND, by: i32) {
    let most = crate::capture::virtual_screen();
    let v = (LEN.load(Ordering::SeqCst) + by).clamp(SHORTEST, most.w.max(most.h));
    LEN.store(v, Ordering::SeqCst);
    reshape(w);
}

unsafe fn copy_distance(w: HWND) {
    let (at, _) = pointer_at(w);
    crate::tasks::copy_text(&format!("{at} px"));
}

unsafe fn command(w: HWND, id: usize) {
    match id {
        MENU_TURN => {
            UPRIGHT.fetch_xor(true, Ordering::SeqCst);
            reshape(w);
        }
        MENU_LONGER => longer(w, 100),
        MENU_SHORTER => longer(w, -100),
        MENU_COPY => copy_distance(w),
        MENU_CLOSE => {
            DestroyWindow(w);
        }
        _ => {}
    }
}

unsafe extern "system" fn proc_(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::sys::asked(|| does(w, msg, wp, lp)).unwrap_or_else(|| DefWindowProcW(w, msg, wp, lp))
}

unsafe fn does(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            // Dragging anywhere moves the bar.
            ReleaseCapture();
            SendMessageW(w, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
            0
        }
        WM_RBUTTONUP => {
            let m = CreatePopupMenu();
            for (id, text) in [MENU_TURN, MENU_LONGER, MENU_SHORTER, MENU_COPY, MENU_CLOSE].into_iter().zip(RULER_MENU) {
                AppendMenuW(m, MF_STRING, id, wide(text).as_ptr());
            }
            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, 0, w, null());
            DestroyMenu(m);
            command(w, id as usize);
            0
        }
        WM_MOUSEWHEEL => {
            // (A touchpad turns it by small parts of a notch: they add up.)
            static TURNED: AtomicI32 = AtomicI32::new(0);
            let turned = TURNED.load(Ordering::SeqCst) + ((wp >> 16) as u16 as i16) as i32;
            let notches = turned / 120;
            TURNED.store(turned % 120, Ordering::SeqCst);
            let shift = GetKeyState(VK_SHIFT as i32) < 0;
            longer(w, notches * if shift { 10 } else { 50 });
            0
        }
        WM_KEYDOWN => {
            let step = if GetKeyState(VK_SHIFT as i32) < 0 { 10 } else { 1 };
            match wp as u16 {
                VK_ESCAPE => {
                    DestroyWindow(w);
                }
                VK_LEFT => nudge(w, -step, 0),
                VK_RIGHT => nudge(w, step, 0),
                VK_UP => nudge(w, 0, -step),
                VK_DOWN => nudge(w, 0, step),
                0x52 => command(w, MENU_TURN),
                VK_OEM_PLUS | VK_ADD => longer(w, 10 * step),
                VK_OEM_MINUS | VK_SUBTRACT => longer(w, -10 * step),
                0x43 if GetKeyState(VK_CONTROL as i32) < 0 => copy_distance(w),
                _ => {}
            }
            0
        }
        WM_TIMER => {
            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            let key = ((p.x as u32 as u64) << 32) | p.y as u32 as u64;
            if SEEN.swap(key, Ordering::SeqCst) != key {
                InvalidateRect(w, null(), 0);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(w, &mut ps);
            paint(w, dc);
            EndPaint(w, &ps);
            0
        }
        WM_DESTROY => {
            let _ = RULER.compare_exchange(w as isize, 0, Ordering::SeqCst, Ordering::SeqCst);
            0
        }
        _ => DefWindowProcW(w, msg, wp, lp),
    }
}

unsafe fn paint(w: HWND, dc: HDC) {
    let mut r: RECT = std::mem::zeroed();
    GetClientRect(w, &mut r);
    let mem = CreateCompatibleDC(dc);
    let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
    let old = SelectObject(mem, bmp as _);
    let bg = CreateSolidBrush(rgb(0x26, 0x26, 0x28));
    FillRect(mem, &r, bg);
    DeleteObject(bg as _);
    let up = UPRIGHT.load(Ordering::SeqCst);
    let (len, t) = if up { (r.bottom, r.right) } else { (r.right, r.bottom) };
    // (along, across) to the window's (x, y).
    let at = |a: i32, b: i32| if up { (b, a) } else { (a, b) };
    let k = t as f32 / THICK;
    let px = |v: f32| (v * k).round() as i32;
    let font = CreateFontW(-px(11.0), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
    let of = SelectObject(mem, font as _);
    SetBkMode(mem, TRANSPARENT as _);
    SetTextColor(mem, rgb(0xDD, 0xDD, 0xDD));
    let pen = CreatePen(PS_SOLID, 1, rgb(0xDD, 0xDD, 0xDD));
    let op = SelectObject(mem, pen as _);
    let text = |mem: HDC, x: i32, y: i32, s: &str| {
        let v: Vec<u16> = s.encode_utf16().collect();
        TextOutW(mem, x, y, v.as_ptr(), v.len() as i32);
    };
    // Marks every 2 pixels, longer every 10, 50 and 100, numbers every 100 (50 when there's room).
    let mut a = 0;
    while a < len {
        let size = px(mark(a));
        let (x1, y1) = at(a, 0);
        let (x2, y2) = at(a, size);
        MoveToEx(mem, x1, y1, null_mut());
        LineTo(mem, x2, y2);
        // The other edge too, shorter.
        let (x3, y3) = at(a, t);
        let (x4, y4) = at(a, t - size / 2);
        MoveToEx(mem, x3, y3, null_mut());
        LineTo(mem, x4, y4);
        if a % 100 == 0 && a > 0 {
            let (x, y) = at(a, px(23.0));
            text(mem, x + if up { 0 } else { 2 }, y + if up { 1 } else { 0 }, &a.to_string());
        }
        a += 2;
    }
    SelectObject(mem, op);
    DeleteObject(pen as _);
    // The pointer: a line across where it is along the ruler, with the distance.
    let (p, _) = pointer_at(w);
    let accent = crate::icons::screen_accent();
    let accent = rgb(accent.r(), accent.g(), accent.b());
    if (0..len).contains(&p) {
        let ap = CreatePen(PS_SOLID, 1, accent);
        let o = SelectObject(mem, ap as _);
        let (x1, y1) = at(p, 0);
        let (x2, y2) = at(p, t);
        MoveToEx(mem, x1, y1, null_mut());
        LineTo(mem, x2, y2);
        SelectObject(mem, o);
        DeleteObject(ap as _);
    }
    let big = CreateFontW(-px(13.0), 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
    SelectObject(mem, big as _);
    SetTextColor(mem, accent);
    // Upright, there is only room for the number.
    let info = if up { p.to_string() } else { format!("{p} px") };
    let across = if up { px(28.0) } else { px(38.0) };
    if (0..len).contains(&p) {
        let (x, y) = at((p + px(4.0)).min(len - px(60.0)).max(0), across);
        text(mem, x, y, &info);
    }
    SetTextColor(mem, rgb(0x99, 0x99, 0x99));
    let total = if up { len.to_string() } else { format!("{len} px") };
    let (x, y) = at(len - px(if up { 20.0 } else { 52.0 }), across);
    if !(0..len).contains(&p) || (p - (len - px(52.0))).abs() > px(70.0) {
        text(mem, x, y, &total);
    }
    SelectObject(mem, of);
    DeleteObject(font as _);
    DeleteObject(big as _);
    BitBlt(dc, 0, 0, r.right, r.bottom, mem, 0, 0, SRCCOPY);
    SelectObject(mem, old);
    DeleteObject(bmp as _);
    DeleteDC(mem);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bar drawn into memory from a window that is never shown, flat and upright.
    #[test]
    fn ruler_drawing() {
        unsafe {
            let n = wide("SharecrabRulerBarTest");
            let wc = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: GetModuleHandleW(null()), lpszClassName: n.as_ptr(), ..std::mem::zeroed() };
            RegisterClassW(&wc);
            for (up, w, h) in [(false, 600, thick()), (true, thick(), 400)] {
                UPRIGHT.store(up, Ordering::SeqCst);
                let win = CreateWindowExW(WS_EX_TOOLWINDOW, n.as_ptr(), null(), WS_POPUP, -10_000, -10_000, w, h, null_mut(), null_mut(), GetModuleHandleW(null()), null());
                assert!(!win.is_null());
                let screen = GetDC(null_mut());
                let mem = CreateCompatibleDC(screen);
                let bmp = CreateCompatibleBitmap(screen, w, h);
                let old = SelectObject(mem, bmp as _);
                paint(win, mem);
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
                let mut px = vec![0u8; (w * h * 4) as usize];
                SelectObject(mem, old);
                GetDIBits(mem, bmp, 0, h as u32, px.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS);
                DeleteObject(bmp as _);
                DeleteDC(mem);
                ReleaseDC(null_mut(), screen);
                DestroyWindow(win);
                let at = |x: i32, y: i32| {
                    let i = ((y * w + x) * 4) as usize;
                    [px[i + 2], px[i + 1], px[i]]
                };
                // The 100-pixel mark is a light line from the edge; between marks is the dark bar.
                let (mx, my) = if up { (2, 100) } else { (100, 2) };
                assert_eq!(at(mx, my), [0xDD, 0xDD, 0xDD], "mark at 100 (upright {up})");
                let (bx, by) = if up { (w / 2, 101) } else { (101, h / 2) };
                assert_eq!(at(bx, by), [0x26, 0x26, 0x28], "bar (upright {up})");
                if let Ok(dir) = std::env::var("SHARECRAB_SHOT_DIR") {
                    let img = image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
                        let [r, g, b] = at(x as i32, y as i32);
                        image::Rgba([r, g, b, 255])
                    });
                    img.save(std::path::Path::new(&dir).join(format!("ruler-{}.png", if up { "upright" } else { "flat" }))).unwrap();
                }
            }
            UPRIGHT.store(false, Ordering::SeqCst);
        }
    }
}
