//! Reading pixels from the screen (the graphics driver, or Windows GDI) and facts about windows.

use crate::capture::{Rect, WindowInfo};
use image::RgbaImage;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub type Window = HWND;

/// How the screen is copied (BitBlt): the screen's pixels plus layered windows (CAPTUREBLT).
pub const RASTER: u32 = SRCCOPY | CAPTUREBLT;

/// Every screen: where it is and its DPI (96 = 100 %).
pub fn monitor_list() -> Vec<(Rect, u32)> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, r: *mut RECT, lp: LPARAM) -> windows_sys::core::BOOL {
        let out = &mut *(lp as *mut Vec<(Rect, u32)>);
        let r = &*r;
        out.push((Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }, dpi_of(m)));
        1
    }
    let mut v: Vec<(Rect, u32)> = Vec::new();
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(each), &mut v as *mut _ as LPARAM) };
    v
}

/// A monitor's DPI (96 = 100 %).
pub fn dpi_of(monitor: HMONITOR) -> u32 {
    let (mut x, mut y) = (96u32, 96u32);
    let _ = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForMonitor(monitor, windows_sys::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    x.max(1)
}

/// The DPI of the monitor at this place, or of the nearest one.
pub fn dpi_at(x: i32, y: i32) -> u32 {
    dpi_of(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) })
}

pub fn virtual_screen() -> Rect {
    unsafe {
        Rect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

/// Whether a screen shows HDR now.
pub fn shows_hdr() -> Option<bool> {
    Some(!crate::rec_native::hdr_screens().is_empty())
}

/// The monitor under the mouse pointer.
pub fn cursor_monitor() -> Rect {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) != 0 {
            let r = mi.rcMonitor;
            return Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top };
        }
        virtual_screen()
    }
}

/// Copy a part of the screen (screen coordinates, physical pixels).
pub fn grab(r: Rect, with_cursor: bool) -> Option<RgbaImage> {
    picture(r, with_cursor, false)
}

/// The same while the area moves, as when a page scrolls: Windows' own copy can hold a half-drawn
/// step, so this waits for the driver's picture, whatever is shown there.
pub fn grab_moving(r: Rect) -> Option<RgbaImage> {
    picture(r, false, true)
}

/// The screen as Windows copied it: made into a picture only when one is wanted.
pub struct ScreenCopy {
    area: Rect,
    dib: HBITMAP,
    bits: *const u8,
}

// The bitmap belongs to the process, and nothing draws on it any more.
unsafe impl Send for ScreenCopy {}

impl ScreenCopy {
    /// None when `r` isn't all in it. With `cursor` the pointer is on it, where it is now.
    pub fn part(&self, r: Rect, cursor: bool) -> Option<RgbaImage> {
        let a = self.area;
        if r.w <= 0 || r.h <= 0 || r.intersect(&a) != Some(r) {
            return None;
        }
        let all = unsafe { std::slice::from_raw_parts(self.bits, (a.w * a.h * 4) as usize) };
        let (across, row) = (a.w as usize * 4, r.w as usize * 4);
        let from = (r.y - a.y) as usize * across + (r.x - a.x) as usize * 4;
        let mut out = RgbaImage::new(r.w as u32, r.h as u32);
        let mut with = if cursor { GdiGrabber::new(r.w, r.h) } else { None };
        if let Some(g) = &mut with {
            let px = g.compose(r.x, r.y, true, |to| (0..).zip(to.chunks_exact_mut(row)).for_each(|(y, line)| line.copy_from_slice(&all[from + y * across..][..row])));
            crate::cores::copy_swapped(px, &mut out);
            return Some(out);
        }
        crate::cores::rows(&mut out, row, |first, lines| {
            for (y, line) in (first..).zip(lines.chunks_exact_mut(row)) {
                crate::cores::copy_swapped(&all[from + y * across..][..row], line);
            }
        });
        Some(out)
    }
}

impl Drop for ScreenCopy {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.dib as _) };
    }
}

/// Only Windows' own copy, for the keyboard hook: every key press of every program waits for that,
/// so not for the graphics card, nor for making a picture.
pub fn grab_at_once(r: Rect) -> Option<ScreenCopy> {
    let mut g = GdiGrabber::new(r.w, r.h)?;
    unsafe {
        if BitBlt(g.mem, 0, 0, r.w, r.h, g.screen, r.x, r.y, RASTER) == 0 {
            return None;
        }
        GdiFlush();
        SelectObject(g.mem, g.old);
    }
    Some(ScreenCopy { area: r, dib: std::mem::replace(&mut g.dib, null_mut()), bits: g.bits })
}

/// A shown window of another program over `r` is drawn straight on the graphics card
/// (WS_EX_NOREDIRECTIONBITMAP), so Windows' screen copy can't see it. (It does see the desktop, which
/// newer versions of Windows mark in this way too.)
pub fn gpu_drawn_window_over(r: Rect) -> bool {
    drawn_over(r, false)
}

/// For tests: the same, but a plain window over all of `r` ends the search. What lies behind it isn't on the screen.
#[cfg(test)]
pub fn gpu_drawn_window_shown(r: Rect) -> bool {
    drawn_over(r, true)
}

fn drawn_over(r: Rect, until_covered: bool) -> bool {
    struct Find {
        r: Rect,
        me: u32,
        until_covered: bool,
        found: bool,
    }
    unsafe extern "system" fn each(w: HWND, lp: LPARAM) -> i32 {
        let f = &mut *(lp as *mut Find);
        let style = GetWindowLongW(w, GWL_EXSTYLE) as u32;
        let plain = style & WS_EX_NOREDIRECTIONBITMAP == 0;
        if w == GetShellWindow() || IsWindowVisible(w) == 0 || IsIconic(w) != 0 || plain && !(f.until_covered && style & WS_EX_LAYERED == 0) {
            return 1;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, &mut pid);
        if pid == f.me {
            return 1;
        }
        // Hidden by Windows (another desktop, a suspended app): not on the screen.
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(w, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as _, 4) == 0 && cloaked != 0 {
            return 1;
        }
        let mut wr: RECT = std::mem::zeroed();
        if plain {
            // (The windows come from the front to the back.)
            let covers = window_rect_raw(w).is_some_and(|wr| wr.intersect(&f.r) == Some(f.r));
            return !covers as i32;
        }
        if GetWindowRect(w, &mut wr) != 0 && wr.left < f.r.x + f.r.w && wr.right > f.r.x && wr.top < f.r.y + f.r.h && wr.bottom > f.r.y && wr.right > wr.left && wr.bottom > wr.top {
            f.found = true;
            return 0;
        }
        1
    }
    let mut f = Find { r, me: std::process::id(), until_covered, found: false };
    unsafe { EnumWindows(Some(each), &mut f as *mut Find as LPARAM) };
    f.found
}

/// Screens are read through the graphics driver, which sees exactly what's shown; GDI's copy is there
/// for a screen the driver can't read.
fn picture(r: Rect, with_cursor: bool, moving: bool) -> Option<RgbaImage> {
    // (Also a last area that was on a screen that is gone now.)
    if r.w <= 0 || r.h <= 0 || !monitor_list().iter().any(|(m, _)| m.intersect(&r).is_some()) {
        return None;
    }
    // Screens showing HDR are read through the graphics card and turned into normal colours.
    let mut parts = crate::rec_native::hdr_parts(r, crate::gpu::HdrMode::Auto, false);
    let mut all_read = true;
    for (mon, _) in monitor_list() {
        let Some(part) = mon.intersect(&r).filter(|p| !parts.iter().any(|(q, _)| q == p)) else { continue };
        // A window drawn straight on the graphics card (apps made with GPUI or DirectComposition) is empty in GDI's copy: the driver's picture is needed, and waited for.
        let needed = moving || gpu_drawn_window_over(part);
        // GDI is as quick for a small part, and a driver that's ready for most of a screen.
        let quicker = part.w as i64 * part.h as i64 * 2 > mon.w as i64 * mon.h as i64;
        let px = if needed || quicker { crate::gamecap::read_screen(mon, part, needed) } else { None };
        match px {
            Some(px) => parts.push((part, px)),
            None => all_read = false,
        }
    }
    if all_read && !with_cursor {
        return laid_out(r, parts);
    }
    let mut g = GdiGrabber::new(r.w, r.h)?;
    // (Windows refuses while the screen is locked or asks for an administrator: that would be black.)
    if !all_read && unsafe { BitBlt(g.mem, 0, 0, r.w, r.h, g.screen, r.x, r.y, RASTER) } == 0 {
        return None;
    }
    let row = r.w as usize * 4;
    let shown = g.compose(r.x, r.y, with_cursor, |all| {
        crate::cores::rows(all, row, |first, lines| {
            for (y, line) in (first..).zip(lines.chunks_exact_mut(row)) {
                each_part_of_row(r, y, &parts, |at, px| line[at..][..px.len()].copy_from_slice(px));
            }
        })
    });
    let mut out = RgbaImage::new(r.w as u32, r.h as u32);
    crate::cores::rows(&mut out, row, |first, to| crate::cores::copy_swapped(&shown[first * row..], to));
    Some(out)
}

/// What each part (rows of blue, green, red) has in row `y` of `r`, and from which byte of the row on.
fn each_part_of_row(r: Rect, y: usize, parts: &[(Rect, Vec<u8>)], mut each: impl FnMut(usize, &[u8])) {
    for (part, px) in parts {
        if let Some(down) = y.checked_sub((part.y - r.y) as usize).filter(|down| *down < part.h as usize) {
            let n = part.w as usize * 4;
            each((part.x - r.x) as usize * 4, &px[down * n..][..n]);
        }
    }
}

/// The picture of `r` from the parts that the screens show. Beside them it is black.
fn laid_out(r: Rect, mut parts: Vec<(Rect, Vec<u8>)>) -> Option<RgbaImage> {
    let row = r.w as usize * 4;
    let px = if parts.len() == 1 && parts[0].0 == r {
        // (In its own memory: new memory takes longer than the work.)
        let mut px = parts.pop()?.1;
        crate::cores::rows(&mut px, row, |_, part| part.as_chunks_mut::<4>().0.iter_mut().for_each(|p| *p = [p[2], p[1], p[0], 255]));
        px
    } else {
        let mut px = vec![0; row * r.h as usize];
        crate::cores::rows(&mut px, row, |first, lines| {
            for (y, line) in (first..).zip(lines.chunks_exact_mut(row)) {
                line.as_chunks_mut::<4>().0.fill([0, 0, 0, 255]);
                each_part_of_row(r, y, &parts, |at, px| crate::cores::copy_swapped(px, &mut line[at..][..px.len()]));
            }
        });
        px
    };
    RgbaImage::from_raw(r.w as u32, r.h as u32, px)
}

/// Copies the same screen area again and again into one buffer that's made once (for
/// recording: no new buffer per frame). Rows are top-down B,G,R,X.
pub struct GdiGrabber {
    screen: HDC,
    mem: HDC,
    dib: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

// The handles are only used by the one thread that owns the grabber.
unsafe impl Send for GdiGrabber {}

impl GdiGrabber {
    pub fn new(w: i32, h: i32) -> Option<GdiGrabber> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let screen = GetDC(null_mut());
            if screen.is_null() {
                return None;
            }
            let mem = CreateCompatibleDC(screen);
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB as _;
            let mut bits: *mut c_void = null_mut();
            let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if dib.is_null() || bits.is_null() {
                DeleteDC(mem);
                ReleaseDC(null_mut(), screen);
                return None;
            }
            let old = SelectObject(mem, dib as _);
            Some(GdiGrabber { screen, mem, dib, old, bits: bits as *mut u8, w, h })
        }
    }

    pub fn grab(&mut self, x: i32, y: i32, cursor: bool) -> &[u8] {
        unsafe {
            BitBlt(self.mem, 0, 0, self.w, self.h, self.screen, x, y, RASTER);
            if cursor {
                draw_cursor(self.mem, x, y);
            }
            GdiFlush();
            std::slice::from_raw_parts(self.bits, (self.w * self.h * 4) as usize)
        }
    }
}

impl GdiGrabber {
    /// Like `grab`, but the pixels come from `fill` (the graphics card's copy of the same
    /// area); the pointer is then drawn on top exactly as `grab` does.
    pub fn compose(&mut self, x: i32, y: i32, cursor: bool, fill: impl FnOnce(&mut [u8])) -> &[u8] {
        unsafe {
            GdiFlush();
            let len = (self.w * self.h * 4) as usize;
            fill(std::slice::from_raw_parts_mut(self.bits, len));
            if cursor {
                draw_cursor(self.mem, x, y);
            }
            GdiFlush();
            std::slice::from_raw_parts(self.bits, len)
        }
    }
}

impl Drop for GdiGrabber {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem, self.old);
            DeleteObject(self.dib as _);
            DeleteDC(self.mem);
            ReleaseDC(null_mut(), self.screen);
        }
    }
}

/// Where the pointer's picture starts on the screen (its position minus its hot spot), when shown.
pub fn cursor_top_left() -> Option<(i32, i32)> {
    unsafe {
        let mut ci: CURSORINFO = std::mem::zeroed();
        ci.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
        if GetCursorInfo(&mut ci) == 0 || ci.flags & CURSOR_SHOWING == 0 || ci.hCursor.is_null() {
            return None;
        }
        let mut ii: ICONINFO = std::mem::zeroed();
        if GetIconInfo(ci.hCursor as _, &mut ii) == 0 {
            return None;
        }
        if !ii.hbmMask.is_null() {
            DeleteObject(ii.hbmMask as _);
        }
        if !ii.hbmColor.is_null() {
            DeleteObject(ii.hbmColor as _);
        }
        Some((ci.ptScreenPos.x - ii.xHotspot as i32, ci.ptScreenPos.y - ii.yHotspot as i32))
    }
}

/// Asks the window now; what this returns waits for its picture.
fn print_later(hwnd: HWND, frame: Rect, with_cursor: bool) -> impl FnOnce() -> Option<RgbaImage> + Send {
    // Windows waits for the program to draw, however long that takes. So it's asked on a thread of
    // its own: one that has stopped answering holds up that thread, not the hotkeys.
    let (window, (done, picture)) = (hwnd as isize, std::sync::mpsc::channel());
    std::thread::spawn(move || done.send(print_window(window as HWND, frame, with_cursor)));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
    move || picture.recv_timeout(until.saturating_duration_since(std::time::Instant::now())).ok().flatten()
}

/// The window's own pixels, drawn by the window itself (PrintWindow, full content): nothing
/// behind it and nothing in front of it, only the window. `frame` is its visible frame (on the
/// screen); the result is that part. None when the window can't draw itself this way (some
/// games and protected video show black). It waits for the window, which may be the caller's own.
pub fn print_window(hwnd: HWND, frame: Rect, with_cursor: bool) -> Option<RgbaImage> {
    unsafe {
        let mut wr: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut wr) == 0 {
            return None;
        }
        let (w, h) = (wr.right - wr.left, wr.bottom - wr.top);
        if w <= 0 || h <= 0 || w > 16_384 || h > 16_384 {
            return None;
        }
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB as _;
        let mut bits: *mut c_void = null_mut();
        let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if dib.is_null() || bits.is_null() {
            DeleteDC(mem);
            ReleaseDC(null_mut(), screen);
            return None;
        }
        let old = SelectObject(mem, dib as _);
        // PW_RENDERFULLCONTENT (2): also windows drawn by the graphics card (browsers, apps).
        let ok = windows_sys::Win32::Storage::Xps::PrintWindow(hwnd, mem, 2) != 0;
        if ok && with_cursor {
            draw_cursor(mem, wr.left, wr.top);
        }
        GdiFlush();
        // Only the visible frame (the invisible resize borders, or a maximised window's
        // edges past its screen, left out).
        let (x0, y0) = ((frame.x - wr.left).clamp(0, w), (frame.y - wr.top).clamp(0, h));
        let (cw, ch) = (frame.w.min(w - x0), frame.h.min(h - y0));
        let img = (ok && cw > 0 && ch > 0).then(|| {
            let src = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            let (across, row) = (w as usize * 4, cw as usize * 4);
            let from = y0 as usize * across + x0 as usize * 4;
            let mut out = vec![0; row * ch as usize];
            crate::cores::rows(&mut out, row, |first, lines| {
                for (y, line) in (first..).zip(lines.chunks_exact_mut(row)) {
                    crate::cores::copy_swapped(&src[from + y * across..][..row], line);
                }
            });
            RgbaImage::from_raw(cw as u32, ch as u32, out)
        });
        SelectObject(mem, old);
        DeleteObject(dib as _);
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);
        let img = img??;
        // All black: the window didn't draw itself (a game, protected video).
        let dark = img.pixels().filter(|p| p[0] < 4 && p[1] < 4 && p[2] < 4).count();
        if dark * 100 >= img.pixels().len() * 98 {
            return None;
        }
        Some(img)
    }
}

/// Only this window, whatever is behind it or in front of it. Windows doesn't let a program that
/// runs as administrator (Task Manager) draw itself for us: that one is read from the graphics card,
/// and so is one that has stopped answering.
/// The window is asked now; what this returns waits for its picture.
pub fn window_only(hwnd: HWND, frame: Rect, with_cursor: bool) -> impl FnOnce() -> Option<RgbaImage> + Send {
    let (window, drawn) = (hwnd as isize, print_later(hwnd, frame, with_cursor));
    move || drawn().or_else(|| picked_window(window as HWND, frame).and_then(|w| crate::rec_native::window_picture(w, frame, with_cursor)))
}

/// Draw the pointer into a device context whose top-left is screen point (ox, oy).
pub fn draw_cursor_on(dc: isize, ox: i32, oy: i32) {
    unsafe { draw_cursor(dc as HDC, ox, oy) }
}

unsafe fn draw_cursor(dc: HDC, ox: i32, oy: i32) {
    let mut ci: CURSORINFO = std::mem::zeroed();
    ci.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
    if GetCursorInfo(&mut ci) == 0 || ci.flags & CURSOR_SHOWING == 0 || ci.hCursor.is_null() {
        return;
    }
    let mut ii: ICONINFO = std::mem::zeroed();
    if GetIconInfo(ci.hCursor as _, &mut ii) == 0 {
        return;
    }
    let x = ci.ptScreenPos.x - ox - ii.xHotspot as i32;
    let y = ci.ptScreenPos.y - oy - ii.yHotspot as i32;
    DrawIconEx(dc, x, y, ci.hCursor as _, 0, 0, 0, null_mut(), DI_NORMAL);
    if !ii.hbmMask.is_null() {
        DeleteObject(ii.hbmMask as _);
    }
    if !ii.hbmColor.is_null() {
        DeleteObject(ii.hbmColor as _);
    }
}

pub fn foreground_window() -> HWND {
    unsafe { GetForegroundWindow() }
}

/// A maximised window reaches a few pixels past its screen (its hidden borders): only the
/// screen's work area is the window.
fn maximised_area(hwnd: HWND) -> Option<Rect> {
    unsafe {
        if IsZoomed(hwnd) == 0 {
            return None;
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return None;
        }
        let w = mi.rcWork;
        Some(Rect { x: w.left, y: w.top, w: w.right - w.left, h: w.bottom - w.top })
    }
}

/// How round a window's corners are drawn (Windows 11), in pixels; None when they're square
/// (Windows 10, maximised or snapped to the screen's edges, or the program asked for square).
pub fn corner_radius(hwnd: HWND) -> Option<f32> {
    if crate::sys::pc::windows_build() < 22000 {
        return None;
    }
    unsafe {
        if IsZoomed(hwnd) != 0 {
            return None;
        }
        // DWMWA_WINDOW_CORNER_PREFERENCE (33): 1 square, 3 small round, else round.
        let mut pref: i32 = 0;
        DwmGetWindowAttribute(hwnd, 33, &mut pref as *mut i32 as *mut c_void, 4);
        if pref == 1 {
            return None;
        }
        // Snapped to fill a screen edge to edge: drawn square too.
        if let Some(r) = window_rect_raw(hwnd) {
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(mon, &mut mi) != 0 {
                let w = mi.rcWork;
                let touches = (r.x <= w.left) as u8 + (r.y <= w.top) as u8 + (r.x + r.w >= w.right) as u8 + (r.y + r.h >= w.bottom) as u8;
                if touches >= 3 {
                    return None;
                }
            }
        }
        let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as f32;
        Some(if pref == 3 { 4.0 } else { 8.0 } * dpi / 96.0)
    }
}

/// The window's frame, also where it is past the edge of the screen.
pub fn window_rect_raw(hwnd: HWND) -> Option<Rect> {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        let ok = DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut rc as *mut RECT as *mut c_void, std::mem::size_of::<RECT>() as u32) == 0;
        if !ok && GetWindowRect(hwnd, &mut rc) == 0 {
            return None;
        }
        Some(Rect { x: rc.left, y: rc.top, w: rc.right - rc.left, h: rc.bottom - rc.top })
    }
}

/// The visible frame of a window (without the invisible resize borders; a maximised one
/// only on its screen).
pub fn window_rect(hwnd: HWND) -> Option<Rect> {
    if let (Some(max), Some(r)) = (maximised_area(hwnd), window_rect_raw(hwnd)) {
        return r.intersect(&max).and_then(|r| r.intersect(&virtual_screen()));
    }
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        let ok = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut rc as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        ) == 0;
        if !ok && GetWindowRect(hwnd, &mut rc) == 0 {
            return None;
        }
        let r = Rect { x: rc.left, y: rc.top, w: rc.right - rc.left, h: rc.bottom - rc.top };
        r.intersect(&virtual_screen())
    }
}

pub fn window_info(hwnd: HWND) -> WindowInfo {
    unsafe {
        let mut title = [0u16; 512];
        let n = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
        let title = String::from_utf16_lossy(&title[..n.max(0) as usize]);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let mut process = program(pid);
        // The frame around a Store app: the app itself is in it.
        if process == "ApplicationFrameHost" {
            let mut found = (pid, 0u32);
            EnumChildWindows(hwnd, Some(another), &mut found as *mut (u32, u32) as LPARAM);
            if found.1 != 0 {
                pid = found.1;
                process = program(pid);
            }
        }
        WindowInfo { process, pid, title }
    }
}

/// Finds the first window of another process than the one given.
unsafe extern "system" fn another(w: HWND, lp: LPARAM) -> windows_sys::core::BOOL {
    let found = &mut *(lp as *mut (u32, u32));
    let mut pid = 0;
    GetWindowThreadProcessId(w, &mut pid);
    if pid != 0 && pid != found.0 {
        found.1 = pid;
        return 0;
    }
    1
}

/// A process's program, without its folder and ending.
fn program(pid: u32) -> String {
    unsafe {
        let mut process = String::new();
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !h.is_null() {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0 {
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                process = std::path::Path::new(&full)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
            }
            CloseHandle(h);
        }
        process
    }
}

/// Whether a visible window can be picked in region selection: every visible, uncloaked window except
/// tool windows that never take focus (shadows, tooltips: WS_EX_TOOLWINDOW together with
/// WS_EX_NOACTIVATE) and NVIDIA's overlay (class CEF-OSC-WIDGET). So pop-ups such as the
/// taskbar's hidden-icons window count. Click-through overlays spread over everything are also
/// left out, so they don't hide the windows under them.
/// Adapted from ShareX (WindowsRectangleList.CheckHandle), changed for Rust.
pub fn snappable(ex: u32, class: &str, w: i32, h: i32) -> bool {
    if w <= 4 || h <= 4 || class == "CEF-OSC-WIDGET" {
        return false;
    }
    if ex & WS_EX_TRANSPARENT != 0 && ex & WS_EX_LAYERED != 0 {
        return false;
    }
    !(ex & WS_EX_TOOLWINDOW != 0 && ex & WS_EX_NOACTIVATE != 0)
}

/// Visible top-level windows, topmost first, for click-to-pick in region selection.
pub fn visible_windows(skip: &[isize]) -> Vec<Rect> {
    visible_window_handles(skip).into_iter().map(|(r, _)| r).collect()
}

/// A window to record by itself, and where the recorded area begins in it. (The window may move
/// before the recording starts.)
#[derive(Clone, Copy)]
pub struct PickedWindow {
    pub hwnd: isize,
    pub offset: (i32, i32),
}

impl PickedWindow {
    /// Not closed, hidden or minimised.
    pub fn shown(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd as HWND) != 0 && IsIconic(self.hwnd as HWND) == 0 }
    }
}

/// `area` is the window's frame, or the part of it on the screen.
pub fn picked_window(hwnd: HWND, area: Rect) -> Option<PickedWindow> {
    let at = window_rect_raw(hwnd)?;
    Some(PickedWindow { hwnd: hwnd as isize, offset: ((area.x - at.x).max(0), (area.y - at.y).max(0)) })
}

thread_local! {
    static CLICKED: std::cell::Cell<Option<(i32, i32)>> = const { std::cell::Cell::new(None) };
}

/// Where a window was clicked in region selection; None: an area was dragged, or Enter took the
/// whole screen.
pub fn clicked(at: Option<(i32, i32)>) {
    CLICKED.with(|c| c.set(at));
}

/// The window that was clicked to pick this area: the topmost one there, as the picker shows it.
/// The desktop isn't one: a click on it takes the screen.
pub fn window_picked(area: Rect, skip: &[isize]) -> Option<HWND> {
    let (x, y) = CLICKED.with(|c| c.get())?;
    let (r, h) = visible_window_handles(skip).into_iter().find(|(r, _)| r.contains(x, y))?;
    let mut class = [0u16; 64];
    let n = unsafe { GetClassNameW(h as HWND, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
    let class = String::from_utf16_lossy(&class[..n]);
    (r == area && class != "Progman" && class != "WorkerW").then_some(h as HWND)
}

/// The same windows, with their handles.
pub fn visible_window_handles(skip: &[isize]) -> Vec<(Rect, isize)> {
    struct Ctx {
        out: Vec<(Rect, isize)>,
        skip: Vec<isize>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> windows_sys::core::BOOL {
        let ctx = &mut *(lp as *mut Ctx);
        if ctx.skip.contains(&(hwnd as isize)) {
            return 1;
        }
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return 1;
        }
        let mut cloaked: u32 = 0;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            &mut cloaked as *mut u32 as *mut c_void,
            4,
        );
        if cloaked != 0 {
            return 1;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&cls[..n]);
        if let Some(r) = window_rect(hwnd) {
            if snappable(ex, &class, r.w, r.h) {
                ctx.out.push((r, hwnd as isize));
            }
        }
        1
    }
    let mut ctx = Ctx { out: Vec::new(), skip: skip.to_vec() };
    unsafe {
        EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM);
    }
    ctx.out
}

/// Windows that can be captured, front to back, with their titles (for the Capture menu).
pub fn window_list() -> Vec<(isize, String)> {
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> windows_sys::core::BOOL {
        let out = &mut *(lp as *mut Vec<(isize, String)>);
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut cloaked: u32 = 0;
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as *mut c_void, 4);
        if cloaked != 0 {
            return 1;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOOLWINDOW != 0 && ex & WS_EX_APPWINDOW == 0 {
            return 1;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == std::process::id() {
            return 1;
        }
        let mut title = [0u16; 256];
        let n = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
        if n <= 0 {
            return 1;
        }
        let t = String::from_utf16_lossy(&title[..n as usize]);
        if t == "Program Manager" {
            return 1;
        }
        out.push((hwnd as isize, t));
        1
    }
    let mut v: Vec<(isize, String)> = Vec::new();
    unsafe {
        EnumWindows(Some(cb), &mut v as *mut Vec<(isize, String)> as LPARAM);
    }
    v.truncate(40);
    v
}

/// For tests: whether they run where nothing is on a screen (another desktop than the one that is shown,
/// a locked PC, or a display that is off). Says so, also when the test passes.
#[cfg(test)]
pub fn no_screen(test: &str) -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetThreadDesktop(thread: u32) -> *mut c_void;
        fn GetUserObjectInformationW(object: *mut c_void, index: i32, info: *mut c_void, length: u32, needed: *mut u32) -> i32;
    }
    const UOI_IO: i32 = 6;
    let mut shown = 1i32;
    // (Not known: the test runs, so that a real fault shows.)
    let known = unsafe { GetUserObjectInformationW(GetThreadDesktop(GetCurrentThreadId()), UOI_IO, (&raw mut shown).cast(), 4, null_mut()) } != 0;
    let why = if known && shown == 0 {
        "this desktop is not on a screen"
    } else if display_off() {
        "the display is off"
    } else {
        return false;
    };
    crate::rec_native::tests::say(&format!("{test}: skipped, {why}"));
    true
}

/// For tests: whether Windows has switched the display off. (Then no screen gives a new picture.)
#[cfg(test)]
fn display_off() -> bool {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    #[repr(C)]
    struct Subscriber {
        callback: unsafe extern "system" fn(*mut c_void, u32, *const c_void) -> u32,
        context: *mut c_void,
    }
    #[link(name = "powrprof")]
    unsafe extern "system" {
        fn PowerSettingRegisterNotification(setting: *const windows_sys::core::GUID, flags: u32, to: *const Subscriber, handle: *mut *mut c_void) -> u32;
        fn PowerSettingUnregisterNotification(handle: *mut c_void) -> u32;
    }
    // GUID_CONSOLE_DISPLAY_STATE: 0 is off, 1 is on and 2 is dimmed.
    const STATE: windows_sys::core::GUID = windows_sys::core::GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
    const DEVICE_NOTIFY_CALLBACK: u32 = 2;
    // (Never freed: Windows doesn't say that no call comes late.)
    let now: &'static AtomicU32 = Box::leak(Box::new(AtomicU32::new(u32::MAX)));
    // (`now`: the one above. `setting` is the GUID, a length, and the state.)
    unsafe extern "system" fn told(now: *mut c_void, _: u32, setting: *const c_void) -> u32 {
        (*now.cast::<AtomicU32>()).store(setting.cast::<u32>().add(5).read_unaligned(), SeqCst);
        0
    }
    let (to, mut handle) = (Subscriber { callback: told, context: std::ptr::from_ref(now).cast_mut().cast() }, null_mut());
    unsafe {
        if PowerSettingRegisterNotification(&STATE, DEVICE_NOTIFY_CALLBACK, &to, &mut handle) != 0 {
            return false;
        }
        // Windows tells the state of now at once, on a thread of its own.
        for _ in 0..100 {
            if now.load(SeqCst) != u32::MAX {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        PowerSettingUnregisterNotification(handle);
    }
    now.load(SeqCst) == 0
}

pub fn monitors() -> Vec<Rect> {
    unsafe extern "system" fn cb(_m: HMONITOR, _dc: HDC, rc: *mut RECT, lp: LPARAM) -> windows_sys::core::BOOL {
        let v = &mut *(lp as *mut Vec<Rect>);
        let r = *rc;
        v.push(Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top });
        1
    }
    let mut v: Vec<Rect> = Vec::new();
    unsafe {
        EnumDisplayMonitors(null_mut(), null(), Some(cb), &mut v as *mut Vec<Rect> as LPARAM);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two screens of unlike height, with a gap between them, and an area on one screen alone.
    #[test]
    fn screens_are_put_together() {
        // (Large enough for several cores, and no two rows alike.)
        let number = |x: i32, y: i32| [(x % 251) as u8, (y % 241) as u8, (x / 251 + y / 241) as u8];
        let part = |x, y, w, h| {
            let px = (y..y + h).flat_map(|y| (x..x + w).flat_map(move |x| [number(x, y)[2], number(x, y)[1], number(x, y)[0], 9])).collect();
            (Rect { x, y, w, h }, px)
        };
        let screens = [Rect { x: 10, y: 20, w: 300, h: 500 }, Rect { x: 350, y: 120, w: 200, h: 310 }];
        let all = Rect { x: 10, y: 20, w: 540, h: 500 };
        let both = laid_out(all, screens.iter().map(|s| part(s.x, s.y, s.w, s.h)).collect()).unwrap();
        for (x, y, px) in both.enumerate_pixels() {
            let (x, y) = (all.x + x as i32, all.y + y as i32);
            let shown = screens.iter().any(|s| (s.x..s.x + s.w).contains(&x) && (s.y..s.y + s.h).contains(&y));
            let [r, g, b] = if shown { number(x, y) } else { [0; 3] };
            assert_eq!(px.0, [r, g, b, 255], "{x} {y}");
        }
        let one = part(7, 8, 400, 300);
        let alone = laid_out(one.0, vec![one]).unwrap();
        assert!(alone.enumerate_pixels().all(|(x, y, px)| px.0[..3] == number(7 + x as i32, 8 + y as i32) && px.0[3] == 255));
    }

    /// Which windows region selection can snap to.
    #[test]
    fn snappable_windows() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT};
        assert!(snappable(0, "Window Class", 1280, 1392), "an ordinary window");
        assert!(!snappable(WS_EX_LAYERED | WS_EX_TRANSPARENT, "Overlay", 2560, 1440), "a click-through overlay over everything");
        assert!(snappable(WS_EX_LAYERED, "x", 800, 600), "a see-through window that takes clicks");
        assert!(snappable(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, "TopLevelWindowForOverflowXamlIsland", 220, 120), "the taskbar's hidden-icons pop-up");
        assert!(snappable(WS_EX_TOOLWINDOW, "", 300, 200), "a floating tool window, titled or not");
        assert!(!snappable(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, "", 300, 200), "a helper that never takes focus (a shadow)");
        assert!(!snappable(0, "CEF-OSC-WIDGET", 2560, 1440), "NVIDIA's overlay");
        assert!(!snappable(0, "x", 3, 300));
    }

    #[test]
    fn grabs_the_screen() {
        if no_screen("grabs_the_screen") {
            return;
        }
        let v = virtual_screen();
        assert!(v.w > 0 && v.h > 0);
        let r = Rect { x: v.x, y: v.y, w: 64.min(v.w), h: 48.min(v.h) };
        let img = grab(r, true).expect("screen pixels");
        assert_eq!((img.width(), img.height()), (r.w as u32, r.h as u32));
        let s = crate::settings::Settings::default();
        let (bytes, ext) = crate::tasks::encode(&img, &s).unwrap();
        assert_eq!(ext, "png");
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}

#[cfg(test)]
mod window_only {
    use super::*;

    /// An area on no screen gives no picture, not a black one.
    #[test]
    fn nothing_outside_the_screens() {
        assert!(grab(Rect { x: -30_000, y: -30_000, w: 200, h: 100 }, false).is_none());
    }

    /// A window whose program has stopped answering holds nobody up. Its picture comes from the graphics
    /// card, where Windows gives pictures of a window.
    #[test]
    fn a_hung_window_is_not_waited_for() {
        use windows_sys::Win32::Graphics::Gdi::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let frame = Rect { x: -20_000, y: -20_000, w: 200, h: 100 };
        let (shown, shows) = std::sync::mpsc::channel();
        let (end, ends) = std::sync::mpsc::channel::<()>();
        let program = std::thread::spawn(move || unsafe {
            let (name, null) = ("Static\0".encode_utf16().collect::<Vec<u16>>(), std::ptr::null_mut());
            let w = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, name.as_ptr(), std::ptr::null(), WS_POPUP, frame.x, frame.y, frame.w, frame.h, null, null, null, std::ptr::null());
            // Layered: Windows keeps what is painted outside the screens too.
            SetLayeredWindowAttributes(w, 0, 255, LWA_ALPHA);
            ShowWindow(w, SW_SHOWNOACTIVATE);
            let (dc, brush) = (GetDC(w), CreateSolidBrush(0x0000FF));
            FillRect(dc, &windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 200, bottom: 100 }, brush);
            DeleteObject(brush as _);
            ReleaseDC(w, dc);
            GdiFlush();
            shown.send(w as isize).unwrap();
            // It answers nothing until the end.
            let _ = ends.recv();
            DestroyWindow(w);
        });
        let w = shows.recv().unwrap() as windows_sys::Win32::Foundation::HWND;
        let began = std::time::Instant::now();
        let picture = window_only(w, frame, false);
        assert!(began.elapsed().as_secs() < 2, "asking waited {:?}", began.elapsed());
        let picture = picture();
        assert!(began.elapsed().as_secs() < 20, "took {:?}", began.elapsed());
        match picture {
            Some(p) => assert_eq!(p.get_pixel(100, 50).0, [255, 0, 0, 255]),
            None => eprintln!("no pictures of a window here"),
        }
        drop(end);
        program.join().unwrap();
    }

    /// A window by its title, drawn by itself (nothing behind it), saved for a look. Run on
    /// purpose with --ignored and SHARECRAB_TEST_WINDOW=<title>.
    #[test]
    #[ignore]
    fn prints_a_window_alone() {
        let Ok(title) = std::env::var("SHARECRAB_TEST_WINDOW") else { return };
        let t: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        // The visible one of that name (programs can have hidden windows called the same).
        let mut h = std::ptr::null_mut();
        loop {
            h = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::FindWindowExW(std::ptr::null_mut(), h, std::ptr::null(), t.as_ptr()) };
            if h.is_null() || (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(h) } != 0 && window_rect(h).is_some_and(|r| r.w > 100)) {
                break;
            }
        }
        assert!(!h.is_null(), "no window called {title}");
        eprintln!("rect {:?} screen {:?}", window_rect(h), virtual_screen());
        let r = window_rect(h).unwrap();
        let mut img = window_only(h, r, false)().expect("drawn");
        if let Some(rad) = corner_radius(h) {
            crate::imgtools::round_corners(&mut img, rad);
        }
        assert_eq!((img.width(), img.height()), (r.w as u32, r.h as u32));
        std::fs::create_dir_all("target").unwrap();
        img.save("target/print-window-test.png").unwrap();
        eprintln!("{}x{}, corner alpha {}, middle alpha {}", img.width(), img.height(), img.get_pixel(0, 0)[3], img.get_pixel(img.width() / 2, img.height() / 2)[3]);
    }
}
