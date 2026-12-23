//! The small bar shown while recording: the time, pause, stop and throw away. It's left out of
//! everything that's captured (Windows keeps it out), never takes the focus, and isn't shown over
//! fullscreen games. It can be dragged anywhere.

use crate::capture::{self, Rect};
use crate::settings::Action;
use std::cell::Cell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// What the bar shows.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct State {
    /// Seconds recorded, or until it starts.
    pub secs: u64,
    pub paused: bool,
    pub can_pause: bool,
    pub counting_down: bool,
    /// Recording stops by itself after this many seconds (0 = not).
    pub limit: u64,
    /// A microphone is open.
    pub mic: bool,
}

static BAR: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static STATE: Cell<State> = const { Cell::new(State { secs: 0, paused: false, can_pause: false, counting_down: false, limit: 0, mic: false }) };
    /// The bin was pressed once (when): pressing it again throws the recording away.
    static SURE: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
}

const CLASS: &str = "SharecrabRecordingBar";
/// Sizes at 100 %.
const H: i32 = 36;
const TEXT_W: i32 = 118;
/// The microphone, right after the time.
const MIC_W: i32 = 18;
const BUTTON: i32 = 36;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The bar's text.
pub fn text(s: &State, sure: bool) -> String {
    let t = |n: u64| if n >= 3600 { format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60) } else { format!("{:02}:{:02}", n / 60, n % 60) };
    if sure {
        "Throw away?".into()
    } else if s.counting_down {
        format!("Starts in {}", s.secs.max(1))
    } else if s.limit > 0 {
        format!("{} / {}", t(s.secs), t(s.limit))
    } else {
        t(s.secs)
    }
}

/// How wide the part before the buttons is.
fn left(s: &State) -> i32 {
    TEXT_W + if s.mic { MIC_W } else { 0 }
}

/// Where the bar goes: under the recorded area, else above it, else inside at the top; always on
/// the area's monitor.
pub fn place(area: Rect, monitor: Rect, w: i32, h: i32) -> (i32, i32) {
    let x = (area.x + (area.w - w) / 2).clamp(monitor.x, (monitor.x + monitor.w - w).max(monitor.x));
    let gap = 8;
    let y = if area.y + area.h + gap + h <= monitor.y + monitor.h {
        area.y + area.h + gap
    } else if area.y - gap - h >= monitor.y {
        area.y - gap - h
    } else {
        area.y + gap
    };
    (x, y.clamp(monitor.y, (monitor.y + monitor.h - h).max(monitor.y)))
}

unsafe fn scale(hwnd: HWND) -> f32 {
    let d = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
    if d == 0 { 1.0 } else { d as f32 / 96.0 }
}

/// Show the bar for a recording of `area` (on the calling thread, which handles its messages).
pub unsafe fn show(area: Rect, state: State) {
    create(area, state);
    let h = BAR.load(Ordering::SeqCst) as HWND;
    if !h.is_null() {
        ShowWindow(h, SW_SHOWNOACTIVATE);
    }
}

unsafe fn create(area: Rect, state: State) {
    hide();
    STATE.with(|s| s.set(state));
    let hinst = GetModuleHandleW(null());
    let class = wide(CLASS);
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class.as_ptr(),
    };
    RegisterClassW(&wc);
    let title = wide("Sharecrab recording");
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        class.as_ptr(),
        title.as_ptr(),
        WS_POPUP,
        area.x,
        area.y,
        10,
        10,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    // Left out of recordings and screenshots; without that it isn't shown at all.
    if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
        DestroyWindow(hwnd);
        return;
    }
    let round: u32 = 2; // DWMWCP_ROUND
    windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 33, &round as *const u32 as _, 4);
    let (w, h) = size(hwnd, &state);
    let (x, y) = place(area, work_area(area), w, h);
    SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
    BAR.store(hwnd as isize, Ordering::SeqCst);
}

unsafe fn size(hwnd: HWND, state: &State) -> (i32, i32) {
    let k = scale(hwnd);
    (((left(state) + BUTTON * 3) as f32 * k) as i32, (H as f32 * k) as i32)
}

/// The monitor under the middle of `r`, without the taskbar.
unsafe fn work_area(r: Rect) -> Rect {
    let mon = MonitorFromPoint(POINT { x: r.x + r.w / 2, y: r.y + r.h / 2 }, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(mon, &mut mi) == 0 {
        return capture::virtual_screen();
    }
    let r = mi.rcWork;
    Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
}

/// Wider or narrower to the left: the buttons stay under the pointer.
unsafe fn resize(hwnd: HWND, state: &State) {
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(hwnd, &mut r);
    let (w, h) = size(hwnd, state);
    let monitor = work_area(Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top });
    // (Unless it would go off the screen.)
    let x = if r.left >= monitor.x { (r.right - w).max(monitor.x) } else { r.right - w };
    SetWindowPos(hwnd, HWND_TOPMOST, x, r.top, w, h, SWP_NOACTIVATE);
}

pub unsafe fn hide() {
    let h = BAR.swap(0, Ordering::SeqCst) as HWND;
    if !h.is_null() {
        DestroyWindow(h);
    }
    SURE.with(|s| s.set(None));
}

/// New time or state: repainted only when it looks different.
pub unsafe fn update(state: State) {
    let h = BAR.load(Ordering::SeqCst) as HWND;
    let old_sure = sure();
    if old_sure && SURE.with(|s| s.get()).is_some_and(|t| t.elapsed().as_secs() >= 4) {
        SURE.with(|s| s.set(None));
    }
    let before = STATE.with(|s| s.replace(state));
    if (before != state || sure() != old_sure) && !h.is_null() {
        if before.mic != state.mic {
            resize(h, &state);
        }
        InvalidateRect(h, null(), 0);
    }
}

fn sure() -> bool {
    SURE.with(|s| s.get()).is_some()
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => {
            // The time part drags the bar.
            let mut p = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            ScreenToClient(hwnd, &mut p);
            if (p.x as f32) < STATE.with(|s| left(&s.get())) as f32 * scale(hwnd) { HTCAPTION as LRESULT } else { HTCLIENT as LRESULT }
        }
        WM_LBUTTONUP => {
            let x = (lp & 0xFFFF) as i16 as f32 / scale(hwnd);
            let s = STATE.with(|s| s.get());
            match ((x - left(&s) as f32) / BUTTON as f32).floor() as i32 {
                0 if s.can_pause && !s.counting_down => crate::native::run(Action::PauseRecording, false),
                1 => crate::native::run(Action::StopRecording, false),
                2 => {
                    if sure() || s.counting_down {
                        SURE.with(|s| s.set(None));
                        crate::native::run(Action::AbortRecording, false);
                    } else {
                        SURE.with(|s| s.set(Some(std::time::Instant::now())));
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
                _ => {}
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut r);
            // Drawn off screen first, so it doesn't flash.
            let mem = CreateCompatibleDC(dc);
            let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
            let old = SelectObject(mem, bmp as _);
            paint(mem, r, scale(hwnd));
            BitBlt(dc, 0, 0, r.right, r.bottom, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old);
            DeleteObject(bmp as _);
            DeleteDC(mem);
            EndPaint(hwnd, &ps);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn paint(dc: HDC, r: RECT, k: f32) {
    let rgb = |r: u32, g: u32, b: u32| r | (g << 8) | (b << 16);
    let fill = |r: RECT, c: u32| {
        let b = CreateSolidBrush(c);
        FillRect(dc, &r, b);
        DeleteObject(b as _);
    };
    let s = STATE.with(|s| s.get());
    let sure = sure();
    fill(r, rgb(0x26, 0x26, 0x28));
    let px = |v: f32| (v * k).round() as i32;
    let mid = r.bottom / 2;
    let circle = |cx: i32, rad: i32, c: u32| {
        let (b, p) = (CreateSolidBrush(c), GetStockObject(NULL_PEN));
        let (ob, op) = (SelectObject(dc, b as _), SelectObject(dc, p));
        Ellipse(dc, cx - rad, mid - rad, cx + rad + 1, mid + rad + 1);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        DeleteObject(b as _);
    };
    circle(px(16.0), px(5.0), if s.paused || s.counting_down { rgb(0xF0, 0xB0, 0x30) } else { rgb(0xE5, 0x40, 0x40) });
    let white = rgb(0xEE, 0xEE, 0xEE);
    SetBkMode(dc, TRANSPARENT as _);
    SetTextColor(dc, white);
    let write = |t: &str, face: &str, weight: i32, from: i32, to: i32| {
        let font = CreateFontW(-px(13.0), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, wide(face).as_ptr());
        let of = SelectObject(dc, font as _);
        let t: Vec<u16> = t.encode_utf16().collect();
        let mut tr = RECT { left: px(from as f32), top: 0, right: px(to as f32), bottom: r.bottom };
        DrawTextW(dc, t.as_ptr(), t.len() as i32, &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, of);
        DeleteObject(font as _);
    };
    write(&text(&s, sure), "Segoe UI", 600, 28, TEXT_W);
    if s.mic {
        write("\u{E720}", "Segoe MDL2 Assets", 400, TEXT_W, TEXT_W + MIC_W);
    }
    let at = |i: i32| px((left(&s) + BUTTON * i + BUTTON / 2) as f32);
    let poly = |pts: &[POINT], c: u32| {
        let (b, p) = (CreateSolidBrush(c), GetStockObject(NULL_PEN));
        let (ob, op) = (SelectObject(dc, b as _), SelectObject(dc, p));
        Polygon(dc, pts.as_ptr(), pts.len() as i32);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        DeleteObject(b as _);
    };
    // Pause or go on.
    let c = if s.can_pause && !s.counting_down { white } else { rgb(0x60, 0x60, 0x60) };
    let (x, e) = (at(0), px(6.0));
    if s.paused {
        poly(&[POINT { x: x - px(5.0), y: mid - e }, POINT { x: x + px(7.0), y: mid }, POINT { x: x - px(5.0), y: mid + e }], c);
    } else {
        fill(RECT { left: x - px(5.0), top: mid - e, right: x - px(1.0), bottom: mid + e }, c);
        fill(RECT { left: x + px(1.0), top: mid - e, right: x + px(5.0), bottom: mid + e }, c);
    }
    // Stop.
    let x = at(1);
    fill(RECT { left: x - px(5.0), top: mid - px(5.0), right: x + px(5.0), bottom: mid + px(5.0) }, rgb(0xE5, 0x40, 0x40));
    // Throw away.
    let (x, c, d, w) = (at(2), if sure { rgb(0xF0, 0xB0, 0x30) } else { white }, px(5.0), px(1.2).max(1));
    for (a, b) in [(-1, 1), (1, 1)] {
        let (x1, y1, x2, y2) = (x + a * -d, mid - d, x + a * d, mid + b * d);
        poly(&[POINT { x: x1 - w, y: y1 }, POINT { x: x1 + w, y: y1 }, POINT { x: x2 + w, y: y2 }, POINT { x: x2 - w, y: y2 }], c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_texts() {
        let s = State { secs: 75, ..Default::default() };
        assert_eq!(text(&s, false), "01:15");
        assert_eq!(text(&State { secs: 3725, ..s }, false), "1:02:05");
        assert_eq!(text(&State { limit: 90, ..s }, false), "01:15 / 01:30");
        assert_eq!(text(&State { secs: 3, counting_down: true, ..s }, false), "Starts in 3");
        assert_eq!(text(&s, true), "Throw away?");
    }

    #[test]
    fn bar_stays_on_the_monitor() {
        let mon = Rect { x: 0, y: 0, w: 1920, h: 1040 };
        // Under the area, above it, and inside a full-screen one.
        assert_eq!(place(Rect { x: 100, y: 100, w: 400, h: 300 }, mon, 200, 36), (200, 408));
        assert_eq!(place(Rect { x: 100, y: 700, w: 400, h: 330 }, mon, 200, 36).1, 656);
        assert_eq!(place(mon, mon, 200, 36), (860, 8));
        for a in [Rect { x: 1800, y: 1000, w: 100, h: 30 }, Rect { x: -50, y: -20, w: 80, h: 2000 }] {
            let (x, y) = place(a, mon, 200, 36);
            assert!(x >= 0 && y >= 0 && x + 200 <= 1920 && y + 36 <= 1040);
        }
    }

    /// One bar at a time.
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The microphone comes and goes beside the time; the buttons stay where they are.
    #[test]
    fn an_open_microphone_shows() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            create(Rect { x: 400, y: 200, w: 300, h: 100 }, State::default());
            let h = BAR.load(Ordering::SeqCst) as HWND;
            let place = || {
                let mut r: RECT = std::mem::zeroed();
                GetWindowRect(h, &mut r);
                (r.left, r.top, r.right, r.bottom)
            };
            let picture = || {
                let (l, t, r, b) = place();
                let (w, tall) = (r - l, b - t);
                let screen = GetDC(null_mut());
                let dc = CreateCompatibleDC(screen);
                let bmp = CreateCompatibleBitmap(screen, w, tall);
                let old = SelectObject(dc, bmp as _);
                paint(dc, RECT { left: 0, top: 0, right: w, bottom: tall }, scale(h));
                let px: Vec<u32> = (0..tall).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| GetPixel(dc, x, y)).collect();
                SelectObject(dc, old);
                DeleteObject(bmp as _);
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
                (w as usize, px)
            };
            let (was, (w, plain)) = (place(), picture());
            update(State { mic: true, ..Default::default() });
            let (now, (wider, with)) = (place(), picture());
            let more = wider - w;
            assert_eq!((now.0, now.1, now.2, now.3), (was.0 - more as i32, was.1, was.2, was.3));
            assert_eq!(more, (MIC_W as f32 * scale(h)).round() as usize);
            // Something is drawn in the new part, and the rest is the same.
            let time = (TEXT_W as f32 * scale(h)) as usize;
            let part = |px: &[u32], w: usize, from: usize, to: usize| px.chunks(w).flat_map(|r| r[from..to].to_vec()).collect::<Vec<_>>();
            assert!(part(&with, wider, time, time + more).iter().any(|p| *p != with[0]));
            assert_eq!(part(&with, wider, 0, time), part(&plain, w, 0, time));
            assert_eq!(part(&with, wider, time + more, wider), part(&plain, w, time, w));
            update(State::default());
            assert_eq!(place(), was);
            hide();
        }
    }

    /// Windows keeps the bar out of captures (the bar is made but not shown here).
    #[test]
    fn bar_is_left_out_of_captures() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            create(Rect { x: 0, y: 0, w: 100, h: 100 }, State::default());
            let h = BAR.load(Ordering::SeqCst) as HWND;
            assert!(!h.is_null(), "the bar couldn't be kept out of captures");
            assert!(IsWindowVisible(h) == 0);
            let mut a = 0;
            assert!(GetWindowDisplayAffinity(h, &mut a) != 0 && a == WDA_EXCLUDEFROMCAPTURE);
            let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            assert!(ex & WS_EX_NOACTIVATE != 0, "it never takes the focus");
            hide();
        }
    }
}
