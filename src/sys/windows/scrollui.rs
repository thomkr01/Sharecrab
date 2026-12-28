//! The small bar shown during a scrolling capture: how much has been joined so far, and buttons to
//! let Sharecrab scroll or scroll yourself, finish, or cancel. Like the recording bar it is left
//! out of every picture (Windows keeps it out), never takes the focus (the page keeps the keyboard
//! and the mouse wheel), and can be dragged by its text.

use crate::capture::Rect;
use crate::locks::Mutex;
use crate::scrollcap::{bar::{self, labels, status, BUTTONS, H}, step, turned, Command, EDGE, EDGE_LINE};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static PRESSED: AtomicU8 = AtomicU8::new(0);

/// The button pressed since last asked, if any.
pub fn take() -> Option<Command> {
    match PRESSED.swap(0, Ordering::SeqCst) {
        1 => Some(Command::Switch),
        2 => Some(Command::Done),
        3 => Some(Command::Cancel),
        4 => Some(Command::Reverse),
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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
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
    let (w, h) = (((text_w() + BUTTONS.iter().sum::<i32>()) as f32 * k) as i32, (H as f32 * k) as i32);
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

/// The outline's thread. Its window is left out of every picture (Windows keeps it out), covers all the
/// room the frame can grow into and never moves; only the rows that change are drawn again.
pub unsafe fn glide(area: Rect, monitor: Rect, sideways: bool, goal: &Mutex<Rect>, stop: &AtomicBool) {
    let turn = |r: Rect| if sideways { turned(r) } else { r };
    let (area, monitor) = (turn(area), turn(monitor));
    let top = monitor.y.min(area.y - EDGE);
    let bottom = (monitor.y + monitor.h).max(area.y + area.h + EDGE);
    // How far across and along the moving edges go, and the window as it is on the screen.
    let (across, along) = (area.w + 2 * EDGE, bottom - top);
    let Rect { x, y, w, h } = turn(Rect { x: area.x - EDGE, y: top, w: across, h: along });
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
        return;
    }
    // Never in the picture; without that it isn't shown at all.
    if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
        DestroyWindow(hwnd);
        return;
    }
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
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        let old = SelectObject(dc, bmp as _);
        // The moving edges: the frame's first row and the one after its last, in the window.
        let rows = |r: (f32, f32)| (r.0.round() as i32 - EDGE - top, r.1.round() as i32 + EDGE - top);
        let show = |px: &mut [u8], frame: (i32, i32), from: i32, to: i32| {
            let (from, to) = (from.clamp(0, along), to.clamp(0, along));
            let part = turn(Rect { x: 0, y: from, w: across, h: to - from });
            paint_frame(px, w, turn(Rect { x: 0, y: frame.0, w: across, h: frame.1 - frame.0 }), part);
            GdiFlush();
            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let dst = POINT { x, y };
            let dirty = RECT { left: part.x, top: part.y, right: part.x + part.w, bottom: part.y + part.h };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                hdcDst: screen,
                pptDst: &dst,
                psize: &size,
                hdcSrc: dc,
                pptSrc: &src,
                crKey: 0,
                pblend: &blend,
                dwFlags: ULW_ALPHA,
                prcDirty: &dirty,
            };
            UpdateLayeredWindowIndirect(hwnd, &info);
        };
        let mut at = (area.y as f32, (area.y + area.h) as f32);
        let mut drawn = rows(at);
        show(px, drawn, 0, along);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let mut last = std::time::Instant::now();
        while !stop.load(Ordering::SeqCst) {
            let mut m: MSG = std::mem::zeroed();
            while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&m);
            }
            let to = turn(*goal.lock().unwrap_or_else(|e| e.into_inner()));
            let to = (to.y as f32, (to.y + to.h) as f32);
            // The screen's next picture; nothing to move, or no such pace to follow: a short rest.
            if at == to || windows_sys::Win32::Graphics::Dwm::DwmFlush() != 0 {
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
            let dt = last.elapsed().as_secs_f32().min(0.05);
            last = std::time::Instant::now();
            at = (step(at.0, to.0, dt), step(at.1, to.1, dt));
            let new = rows(at);
            if new != drawn {
                let (mut from, mut until) = (along, 0);
                if new.0 != drawn.0 {
                    from = new.0.min(drawn.0);
                    until = new.0.max(drawn.0) + EDGE;
                }
                if new.1 != drawn.1 {
                    from = from.min(new.1.min(drawn.1) - EDGE);
                    until = until.max(new.1.max(drawn.1));
                }
                show(px, new, from, until);
                drawn = new;
            }
        }
        SelectObject(dc, old);
    }
    if !bmp.is_null() {
        DeleteObject(bmp as _);
    }
    DeleteDC(dc);
    ReleaseDC(null_mut(), screen);
    DestroyWindow(hwnd);
}

/// Draw a part of the outline's window (premultiplied BGRA, `w` wide): `EDGE` pixels of `frame`
/// around a clear middle, nothing outside it.
fn paint_frame(px: &mut [u8], w: i32, frame: Rect, part: Rect) {
    let accent = crate::livepick::accent();
    let [r, g, b] = EDGE_LINE;
    for y in part.y..part.y + part.h {
        let row = &mut px[(y * w * 4) as usize..][..(w * 4) as usize];
        let dy = (y - frame.y).min(frame.y + frame.h - 1 - y);
        for x in part.x..part.x + part.w {
            let d = (x - frame.x).min(frame.x + frame.w - 1 - x).min(dy);
            // Outermost pixel dark (seen on light pages), the rest the accent colour.
            let colour = match d {
                0 => [b, g, r, 255],
                1..EDGE => accent,
                _ => [0; 4],
            };
            row[(x * 4) as usize..][..4].copy_from_slice(&colour);
        }
    }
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

const FONT: (&str, i32) = ("Segoe UI", 400);

/// The room for the text: it says how to end the capture, so none of it is cut off.
fn text_w() -> i32 {
    static KNOWN: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *KNOWN.get_or_init(|| {
        let text = bar::longest().iter().map(|text| super::recbar::measured(text, bar::TEXT_SIZE, FONT)).max().unwrap_or(0);
        bar::TEXT_W.max(text + bar::TEXT_GAP.0 + bar::TEXT_GAP.1)
    })
}

/// Which button is at x (window pixels), if any.
fn button_at(x: i32, k: f32) -> Option<usize> {
    let mut left = (text_w() as f32 * k) as i32;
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
    crate::sys::asked(|| does(w, msg, wp, lp)).unwrap_or_else(|| DefWindowProcW(w, msg, wp, lp))
}

unsafe fn does(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_DPICHANGED => crate::sys::rescaled(w, lp),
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
    let rgb = |[r, g, b]: [u8; 3]| r as u32 | (g as u32) << 8 | (b as u32) << 16;
    let bg = CreateSolidBrush(rgb(bar::BACK));
    FillRect(mem, &r, bg);
    DeleteObject(bg as _);
    let px = |v: i32| (v as f32 * k) as i32;
    let font = CreateFontW(-px(bar::TEXT_SIZE), 0, 0, 0, FONT.1, 0, 0, 0, 1, 0, 0, 5, 0, wide(FONT.0).as_ptr());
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
    draw(&text, RECT { left: px(bar::TEXT_GAP.0), top: 0, right: px(text_w() - bar::TEXT_GAP.1), bottom: r.bottom }, rgb(bar::TEXT), DT_LEFT | DT_END_ELLIPSIS);
    let main = crate::icons::screen_palette().select;
    let mut left = px(text_w());
    for (i, (label, bw)) in labels(auto).iter().zip(BUTTONS).enumerate() {
        let right = left + px(bw);
        let (beside, above) = bar::BUTTON_GAP;
        let cell = RECT { left: left + px(beside), top: px(above), right: right - px(beside), bottom: r.bottom - px(above) };
        let fill = CreateSolidBrush(if i == bar::MAIN { rgb([main.r(), main.g(), main.b()]) } else { rgb(bar::BUTTON) });
        FillRect(mem, &cell, fill);
        DeleteObject(fill as _);
        draw(label, cell, rgb(bar::BUTTON_TEXT), DT_CENTER);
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
        let mut px = vec![0u8; (w * h * 4) as usize];
        paint_frame(&mut px, w, Rect { x: 0, y: 0, w, h }, Rect { x: 0, y: 0, w, h });
        let at = |x: i32, y: i32| &px[((y * w + x) * 4) as usize..][..4];
        assert_eq!(at(0, 0), &[0x20, 0x20, 0x20, 255], "dark outer line");
        assert_eq!(at(1, 15), &crate::livepick::accent(), "accent frame");
        assert_eq!(at(39, 29), &[0x20, 0x20, 0x20, 255]);
        assert_eq!(at(3, 3), &[0, 0, 0, 0], "the area itself clear");
        assert_eq!(at(20, 15), &[0, 0, 0, 0]);
    }

    /// Moving the frame redraws only some rows (or columns), and leaves just what drawing it all would.
    #[test]
    fn moved_frame_leaves_nothing_behind() {
        for turn in [|r: Rect| r, turned] {
            let all = turn(Rect { x: 0, y: 0, w: 30, h: 90 });
            let rows = |from: i32, to: i32| turn(Rect { x: 0, y: from, w: 30, h: to - from });
            let whole = |frame| {
                let mut px = vec![7u8; (all.w * all.h * 4) as usize];
                paint_frame(&mut px, all.w, frame, all);
                px
            };
            let mut px = whole(rows(40, 60));
            paint_frame(&mut px, all.w, rows(40, 75), rows(60 - EDGE, 75));
            assert!(px == whole(rows(40, 75)), "grown down");
            paint_frame(&mut px, all.w, rows(22, 75), rows(22, 40 + EDGE));
            assert!(px == whole(rows(22, 75)), "grown up");
        }
    }

    #[test]
    fn buttons_follow_the_text() {
        assert_eq!(button_at(text_w() + 1, 1.0), Some(0));
        assert_eq!(button_at(text_w() + BUTTONS[0] + 1, 1.0), Some(1));
        assert_eq!(button_at(text_w() + BUTTONS[0] + BUTTONS[1] + 1, 1.0), Some(2));
        assert_eq!(button_at(text_w() + 273, 1.0), Some(3));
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
                let (w, h) = (text_w() + BUTTONS.iter().sum::<i32>(), H);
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
                let main = crate::icons::screen_palette().select;
                assert_eq!(at(text_w() + BUTTONS[0] + 6, 8), [main.r(), main.g(), main.b()], "Done is the main one");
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
