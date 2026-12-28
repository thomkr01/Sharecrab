//! The small picture of a capture in the corner of the screen: shown for
//! a few seconds (longer while the pointer is on it), then it fades away. Clicking it opens the
//! picture in the editor; a right-click closes it. It never takes the focus (it
//! can't pull a fullscreen game out of fullscreen): it's only shown, on top. Never over a fullscreen
//! or borderless program.

use crate::overlays::preview::{self, card, opacity, Next, Then};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::time::Instant;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "SharecrabToast";
const TIMER: usize = 1;

/// The toast on screen now (one at a time; a new capture's replaces it).
static CURRENT: AtomicIsize = AtomicIsize::new(0);

struct Toast {
    shown: Instant,
    on_click: Box<dyn Fn() + Send>,
    next: Next,
    /// The screen's scale.
    scale: f32,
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

/// Show a capture's toast (its own thread; returns at once). `on_click` runs when it's clicked.
pub fn show(img: image::RgbaImage, on_click: Box<dyn Fn() + Send>) {
    show_until(img, Default::default(), on_click)
}

fn show_until(img: image::RgbaImage, next: Next, on_click: Box<dyn Fn() + Send>) {
    let this = close();
    std::thread::Builder::new()
        .name("sharecrab-toast".into())
        .spawn(move || unsafe { run(img, next, on_click, this) })
        .ok();
}

/// Counts the toasts, and what closes one: only the newest may come up.
static NOW: AtomicU32 = AtomicU32::new(0);

/// Close the toast on screen, if there is one, or that is being drawn. The number of the next one.
pub fn close() -> u32 {
    let next = NOW.fetch_add(1, Ordering::SeqCst) + 1;
    let h = CURRENT.swap(0, Ordering::SeqCst) as HWND;
    if !h.is_null() {
        unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
    }
    next
}

/// A fullscreen or borderless program in front fills this monitor: no toast over it.
fn covered(m: &RECT) -> bool {
    crate::gamecap::filled_monitor().is_some_and(|f| f.x < m.right && f.y < m.bottom && f.x + f.w > m.left && f.y + f.h > m.top)
}

unsafe fn run(img: image::RgbaImage, next: Next, on_click: Box<dyn Fn() + Send>, this: u32) {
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
    // The screen the pointer is on, its lower right corner.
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
    let k = super::capture::dpi_of(mon).max(96) as f32 / 96.0;
    let ((w, h), bgra) = card(&img, k);
    // (The capture itself isn't needed while its preview shows.)
    drop(img);
    let (w, h) = (w as i32, h as i32);
    let margin = (preview::MARGIN * k) as i32;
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
    TOAST.with(|t| *t.borrow_mut() = Some(Toast { shown: Instant::now(), on_click, next, scale: k, size: (w, h), pos, bgra, alpha: 255 }));
    paint(hwnd);
    // (Another one came while this was drawn. It can come between the two looks, too.)
    let newest = || NOW.load(Ordering::SeqCst) == this;
    if newest() {
        CURRENT.store(hwnd as isize, Ordering::SeqCst);
    }
    if !newest() {
        let _ = CURRENT.compare_exchange(hwnd as isize, 0, Ordering::SeqCst, Ordering::SeqCst);
        DestroyWindow(hwnd);
        TOAST.with(|t| *t.borrow_mut() = None);
        return;
    }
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
    crate::sys::asked(|| does(hwnd, msg, wp, lp)).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
}

unsafe fn does(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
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
            let look = TOAST.with(|t| {
                let mut t = t.borrow_mut();
                let t = t.as_mut()?;
                if over {
                    // The pointer is on it: it stays, fully shown.
                    t.shown = Instant::now();
                }
                let next = t.next.lock().ok().and_then(|mut next| next.take());
                let (another, before) = (next.is_some(), t.alpha);
                match next {
                    Some(Then::Shows(img)) => {
                        let ((w, h), bgra) = card(&img, t.scale);
                        (t.size, t.bgra) = ((w as i32, h as i32), bgra);
                    }
                    Some(Then::Goes) => return None,
                    None => {}
                }
                t.alpha = (255.0 * opacity(t.shown.elapsed())) as u8;
                Some((t.alpha, another || t.alpha != before))
            });
            match look {
                Some((0, _)) | None => {
                    DestroyWindow(hwnd);
                }
                Some((_, true)) => paint(hwnd),
                // (It looks as before.)
                Some((_, false)) => {}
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

/// Says that a recording is being saved, and opens it once its file is sent here.
pub fn recording(gif: bool) -> std::sync::mpsc::Sender<std::path::PathBuf> {
    preview::recording(gif, crate::tasks::open_path, show_until)
}
