//! The small picture of a capture in the corner of the screen, as ShareX's toast window: shown for
//! a few seconds (longer while the pointer is on it), then it fades away. Clicking it opens the
//! picture in the editor; a right-click closes it. Unlike ShareX's it never takes the focus (it
//! can't pull a fullscreen game out of fullscreen): it's only shown, on top. Never over a fullscreen
//! or borderless program.

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "SharecrabToast";
/// How long it stays (ShareX: 3 s, then a 1 s fade), and how long the fade takes.
const SHOW: Duration = Duration::from_millis(3000);
const FADE: Duration = Duration::from_millis(1000);
const TIMER: usize = 1;

/// The toast on screen now (one at a time; a new capture's replaces it).
static CURRENT: AtomicIsize = AtomicIsize::new(0);

struct Toast {
    shown: Instant,
    on_click: Box<dyn Fn() + Send>,
    size: (i32, i32),
    pos: (i32, i32),
    /// Premultiplied BGRA pixels of the whole window.
    bgra: Vec<u8>,
    alpha: u8,
}

thread_local! {
    static TOAST: std::cell::RefCell<Option<Toast>> = const { std::cell::RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The window's picture: the capture fitted into `max` (keeping its shape), on a dark card with a
/// thin border. Returns the size and premultiplied BGRA pixels.
pub fn card(img: &image::RgbaImage, max: (u32, u32), border: u32) -> ((u32, u32), Vec<u8>) {
    let (iw, ih) = (img.width().max(1), img.height().max(1));
    let k = (max.0 as f32 / iw as f32).min(max.1 as f32 / ih as f32).min(1.0);
    let (tw, th) = (((iw as f32 * k).round() as u32).max(1), ((ih as f32 * k).round() as u32).max(1));
    let thumb = image::imageops::resize(img, tw, th, image::imageops::FilterType::Triangle);
    let (w, h) = (tw + 2 * border, th + 2 * border);
    let accent = crate::icons::screen_accent();
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let edge = x == 0 || y == 0 || x == w - 1 || y == h - 1;
            let (r, g, b) = if edge { (accent.r(), accent.g(), accent.b()) } else { (0x22, 0x22, 0x22) };
            let (mut r, mut g, mut b) = (r as f32, g as f32, b as f32);
            if x >= border && y >= border && x < border + tw && y < border + th {
                let p = thumb.get_pixel(x - border, y - border);
                let a = p[3] as f32 / 255.0;
                r = p[0] as f32 * a + r * (1.0 - a);
                g = p[1] as f32 * a + g * (1.0 - a);
                b = p[2] as f32 * a + b * (1.0 - a);
            }
            out[i] = b as u8;
            out[i + 1] = g as u8;
            out[i + 2] = r as u8;
            out[i + 3] = 255;
        }
    }
    ((w, h), out)
}

/// Show a capture's toast (its own thread; returns at once). `on_click` runs when it's clicked.
pub fn show(img: image::RgbaImage, on_click: Box<dyn Fn() + Send>) {
    close();
    std::thread::Builder::new()
        .name("sharecrab-toast".into())
        .spawn(move || unsafe { run(img, on_click) })
        .ok();
}

/// Close the toast on screen, if there is one.
pub fn close() {
    let h = CURRENT.swap(0, Ordering::SeqCst) as HWND;
    if !h.is_null() {
        unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
    }
}

/// A fullscreen or borderless program in front fills this monitor: no toast over it.
fn covered(m: &RECT) -> bool {
    crate::gamecap::filled_monitor().is_some_and(|f| f.x < m.right && f.y < m.bottom && f.x + f.w > m.left && f.y + f.h > m.top)
}

unsafe fn run(img: image::RgbaImage, on_click: Box<dyn Fn() + Send>) {
    let hinst = GetModuleHandleW(null());
    let class = wide(CLASS);
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: LoadCursorW(null_mut(), IDC_HAND),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class.as_ptr(),
    };
    RegisterClassW(&wc); // fails harmlessly when already registered
    // The screen the pointer is on, its lower right corner (as ShareX places it).
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(mon, &mut mi) == 0 {
        return;
    }
    if covered(&mi.rcMonitor) {
        crate::applog::line("Toast not shown: a fullscreen program is in front.");
        return;
    }
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let _ = windows_sys::Win32::UI::HiDpi::GetDpiForMonitor(mon, windows_sys::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    let k = dpi_x.max(96) as f32 / 96.0;
    let ((w, h), bgra) = card(&img, ((400.0 * k) as u32, (225.0 * k) as u32), (2.0 * k).round().max(1.0) as u32);
    let (w, h) = (w as i32, h as i32);
    let margin = (8.0 * k) as i32;
    let work = mi.rcWork;
    let pos = (work.right - w - margin, work.bottom - h - margin);
    let title = wide("Sharecrab capture");
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
        class.as_ptr(),
        title.as_ptr(),
        WS_POPUP,
        pos.0,
        pos.1,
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
    // Kept out of screenshots and recordings.
    SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    TOAST.with(|t| *t.borrow_mut() = Some(Toast { shown: Instant::now(), on_click, size: (w, h), pos, bgra, alpha: 255 }));
    paint(hwnd);
    CURRENT.store(hwnd as isize, Ordering::SeqCst);
    // Shown without taking the focus: a fullscreen game keeps it.
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    SetTimer(hwnd, TIMER, 40, None);
    crate::applog::line("Toast shown.");
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    TOAST.with(|t| *t.borrow_mut() = None);
    let _ = CURRENT.compare_exchange(hwnd as isize, 0, Ordering::SeqCst, Ordering::SeqCst);
}

/// Put the picture on the window at the toast's current see-through amount.
unsafe fn paint(hwnd: HWND) {
    TOAST.with(|t| {
        let t = t.borrow();
        let Some(t) = t.as_ref() else { return };
        let (w, h) = t.size;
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
            std::ptr::copy_nonoverlapping(t.bgra.as_ptr(), bits as *mut u8, t.bgra.len());
            let old = SelectObject(dc, bmp as _);
            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let dst = POINT { x: t.pos.0, y: t.pos.1 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: t.alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
            UpdateLayeredWindow(hwnd, screen, &dst, &size, dc, &src, 0, &blend, ULW_ALPHA);
            SelectObject(dc, old);
            DeleteObject(bmp as _);
        }
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
    });
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // Clicking it never activates it (or takes the focus from a game).
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_TIMER => {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut r);
            // A fullscreen program came to the front after it was shown.
            if covered(&r) {
                DestroyWindow(hwnd);
                return 0;
            }
            let over = pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom;
            let alpha = TOAST.with(|t| {
                let mut t = t.borrow_mut();
                let t = t.as_mut()?;
                if over {
                    // The pointer is on it: it stays, fully shown.
                    t.shown = Instant::now();
                }
                let age = t.shown.elapsed();
                let a = if age <= SHOW { 255.0 } else { 255.0 * (1.0 - (age - SHOW).as_secs_f32() / FADE.as_secs_f32()) };
                t.alpha = a.clamp(0.0, 255.0) as u8;
                Some(t.alpha)
            });
            match alpha {
                Some(0) | None => {
                    DestroyWindow(hwnd);
                }
                Some(_) => paint(hwnd),
            }
            0
        }
        WM_LBUTTONUP => {
            TOAST.with(|t| {
                if let Some(t) = t.borrow().as_ref() {
                    (t.on_click)();
                }
            });
            DestroyWindow(hwnd);
            0
        }
        WM_RBUTTONUP => {
            DestroyWindow(hwnd);
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card keeps the picture's shape, fits the box, and has its border.
    #[test]
    fn card_fits_and_frames() {
        let img = image::RgbaImage::from_pixel(1600, 900, image::Rgba([255, 0, 0, 255]));
        let ((w, h), px) = card(&img, (400, 225), 2);
        assert_eq!((w, h), (404, 229));
        assert_eq!(px.len(), (w * h * 4) as usize);
        // Border (BGRA) is the accent colour; the middle is the red picture.
        assert_eq!(&px[0..4], &crate::livepick::accent());
        let mid = (((h / 2) * w + w / 2) * 4) as usize;
        assert_eq!(&px[mid..mid + 4], &[0, 0, 255, 255]);
        // A small picture isn't enlarged.
        let small = image::RgbaImage::new(100, 50);
        assert_eq!(card(&small, (400, 225), 2).0, (104, 54));
    }
}

/// Give each recording its own receiver so a slow GIF cannot open another capture.
pub fn recording(gif: bool) -> std::sync::mpsc::Sender<std::path::PathBuf> {
    use crate::icons::geo::{pos2, Color32};
    let (tx, rx) = std::sync::mpsc::channel::<std::path::PathBuf>();
    if let Some(mut pm) = tiny_skia::Pixmap::new(300, 76) {
        let back = crate::icons::palette(true, crate::icons::theme()).bg;
        pm.fill(tiny_skia::Color::from_rgba8(back.r(), back.g(), back.b(), 255));
        let title = if gif { "Saving GIF" } else { "Saving video" };
        crate::editor::draw_text(&mut pm, pos2(18.0, 10.0), title, Color32::WHITE, 22.0, false);
        crate::editor::draw_text(&mut pm, pos2(18.0, 40.0), "Click to open when ready", crate::icons::screen_accent(), 18.0, false);
        if let Some(img) = image::RgbaImage::from_raw(300, 76, pm.take()) {
            let rx = std::sync::Mutex::new(Some(rx));
            show(img, Box::new(move || {
                if let Some(rx) = rx.lock().ok().and_then(|mut slot| slot.take()) {
                    std::thread::spawn(move || {
                        if let Ok(path) = rx.recv() {
                            crate::tasks::open_path(&path);
                        }
                    });
                }
            }));
        }
    }
    tx
}
