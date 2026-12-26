//! Where windows are on the screens: what is free there, and a window's place kept over an update.

use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// This size, or what the taskbar leaves free of the screen that has most of `at`.
pub unsafe fn at_most_free(at: &RECT, (w, h): (i32, i32)) -> (i32, i32) {
    free_of(at).map_or((w, h), |free| (w.min(free.0), h.min(free.1)))
}

/// The screen that has most of `at`.
unsafe fn screen_of(at: &RECT) -> Option<MONITORINFO> {
    let mut screen: MONITORINFO = std::mem::zeroed();
    screen.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    (GetMonitorInfoW(MonitorFromRect(at, MONITOR_DEFAULTTONEAREST), &mut screen) != 0).then_some(screen)
}

unsafe fn work_area(at: &RECT) -> Option<RECT> {
    screen_of(at).map(|screen| screen.rcWork)
}

/// What the taskbar leaves free of the screen that has most of `at`: width, height.
pub unsafe fn free_of(at: &RECT) -> Option<(i32, i32)> {
    let free = work_area(at)?;
    Some((free.right - free.left, free.bottom - free.top))
}

/// Where this window or card is when it lies in the middle of another one's place on its screen (found by `placed`).
pub fn middle_over(r: &RECT, &(at, full): &(RECT, bool)) -> Option<RECT> {
    let work = unsafe { work_area(&at) }?;
    let at = if full { work } else { at };
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let place = |a: i32, b: i32, long: i32, from: i32, to: i32| ((a + b - long) / 2).min(to - long).max(from);
    let (left, top) = (place(at.left, at.right, w, work.left, work.right), place(at.top, at.bottom, h, work.top, work.bottom));
    Some(RECT { left, top, right: left + w, bottom: top + h })
}

/// Put a window there.
pub unsafe fn center_over(hwnd: HWND, over: &(RECT, bool)) {
    let mut r: RECT = std::mem::zeroed();
    if GetWindowRect(hwnd, &mut r) == 0 {
        return;
    }
    if let Some(to) = middle_over(&r, over) {
        SetWindowPos(hwnd, null_mut(), to.left, to.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Where a window is: x, y, width, height in the screen's pixels, 1 when maximised, and 1 to say
/// they are pixels (versions before wrote five numbers, in points).
pub fn place_of(hwnd: isize) -> Option<Vec<f32>> {
    unsafe {
        let mut p: WINDOWPLACEMENT = std::mem::zeroed();
        p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        if GetWindowPlacement(hwnd as _, &mut p) == 0 {
            return None;
        }
        let r = side_by_side(hwnd).unwrap_or(p.rcNormalPosition);
        // (Minimised, it goes back to how it was before.)
        let full = p.showCmd == SW_SHOWMAXIMIZED as u32 || (IsIconic(hwnd as _) != 0 && p.flags & WPF_RESTORETOMAXIMIZED != 0);
        Some(vec![r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, f32::from(full), 1.0])
    }
}

/// The place of a window that Windows put beside others, in a half or a quarter of the screen, counted as in a
/// WINDOWPLACEMENT. (That one tells where it was before.)
pub fn side_by_side(hwnd: isize) -> Option<RECT> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    unsafe {
        // (Not in every Windows 10.)
        let asks = GetProcAddress(GetModuleHandleA(c"user32.dll".as_ptr().cast()), c"IsWindowArranged".as_ptr().cast())?;
        let asks: unsafe extern "system" fn(HWND) -> i32 = std::mem::transmute(asks);
        let mut r: RECT = std::mem::zeroed();
        if IsIconic(hwnd as _) != 0 || asks(hwnd as _) == 0 || GetWindowRect(hwnd as _, &mut r) == 0 {
            return None;
        }
        let (dx, dy) = taskbar_before(&r);
        Some(RECT { left: r.left - dx, top: r.top - dy, right: r.right - dx, bottom: r.bottom - dy })
    }
}

/// How much of the left and the top of its screen the taskbar takes: a WINDOWPLACEMENT is counted from there.
fn taskbar_before(r: &RECT) -> (i32, i32) {
    unsafe { screen_of(r) }.map_or((0, 0), |s| (s.rcWork.left - s.rcMonitor.left, s.rcWork.top - s.rcMonitor.top))
}

/// Where on the screen a window was that `place_of` found, and whether it was maximised (the place is then the
/// one that `put_back` takes). None: it isn't told in pixels.
pub fn placed(at: &[f32]) -> Option<(RECT, bool)> {
    let &[x, y, w, h, full, _] = at else { return None };
    if w < 200.0 || h < 150.0 {
        return None;
    }
    let r = RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 };
    let full = full > 0.5;
    let (dx, dy) = if full { (0, 0) } else { taskbar_before(&r) };
    Some((RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy }, full))
}

/// Put a window back where `place_of` found it, and show it.
pub fn put_back(hwnd: isize, at: &[f32]) {
    unsafe {
        let dpi = GetDpiForWindow(hwnd as _).max(96);
        let k = if at.len() > 5 { 1.0 } else { dpi as f32 / 96.0 };
        let v = |i: usize| (at[i] * k).round() as i32;
        let mut p: WINDOWPLACEMENT = std::mem::zeroed();
        p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        let mut place = RECT { left: v(0), top: v(1), right: v(0) + v(2), bottom: v(1) + v(3) };
        // (Its unseen borders at the sides and below don't count.)
        let border = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        let (w, h) = at_most_free(&place, (v(2) - 2 * border, v(3) - border));
        (place.right, place.bottom) = (place.left + w + 2 * border, place.top + h + border);
        p.rcNormalPosition = place;
        p.showCmd = if at[4] > 0.5 { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL } as u32;
        // Twice: going to a screen with another scale changes its size on the way.
        SetWindowPlacement(hwnd as _, &p);
        SetWindowPlacement(hwnd as _, &p);
    }
}
