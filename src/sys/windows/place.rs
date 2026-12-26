//! Where windows are on the screens: what is free there, and a window's place kept over an update.

use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST};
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

/// Put a window in the middle of another one's place on its screen (found by `placed`).
pub unsafe fn center_over(hwnd: HWND, &(at, full): &(RECT, bool)) {
    let (mut r, Some(work)) = (std::mem::zeroed::<RECT>(), work_area(&at)) else { return };
    if GetWindowRect(hwnd, &mut r) == 0 {
        return;
    }
    let at = if full { work } else { at };
    let place = |a: i32, b: i32, long: i32, from: i32, to: i32| ((a + b - long) / 2).min(to - long).max(from);
    let x = place(at.left, at.right, r.right - r.left, work.left, work.right);
    let y = place(at.top, at.bottom, r.bottom - r.top, work.top, work.bottom);
    SetWindowPos(hwnd, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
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
        let r = p.rcNormalPosition;
        let full = p.showCmd == SW_SHOWMAXIMIZED as u32;
        Some(vec![r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, f32::from(full), 1.0])
    }
}

/// Where on the screen a window was that `place_of` found, and whether it was maximised (the place is then the
/// one that `put_back` takes). None: it isn't told in pixels.
pub fn placed(at: &[f32]) -> Option<(RECT, bool)> {
    let &[x, y, w, h, full, _] = at else { return None };
    if w < 200.0 || h < 150.0 {
        return None;
    }
    let r = RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 };
    // (Windows counts this place from where the taskbar ends, when that is at the left or the top.)
    let full = full > 0.5;
    let (dx, dy) = unsafe { screen_of(&r) }.filter(|_| !full).map_or((0, 0), |s| (s.rcWork.left - s.rcMonitor.left, s.rcWork.top - s.rcMonitor.top));
    Some((RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy }, full))
}

/// Put a window back where `place_of` found it, and show it.
pub fn put_back(hwnd: isize, at: &[f32]) {
    unsafe {
        let k = if at.len() > 5 { 1.0 } else { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd as _).max(96) as f32 / 96.0 };
        let v = |i: usize| (at[i] * k).round() as i32;
        let mut p: WINDOWPLACEMENT = std::mem::zeroed();
        p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        let mut place = RECT { left: v(0), top: v(1), right: v(0) + v(2), bottom: v(1) + v(3) };
        let (w, h) = at_most_free(&place, (v(2), v(3)));
        (place.right, place.bottom) = (place.left + w, place.top + h);
        p.rcNormalPosition = place;
        p.showCmd = if at[4] > 0.5 { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL } as u32;
        // Twice: going to a screen with another scale changes its size on the way.
        SetWindowPlacement(hwnd as _, &p);
        SetWindowPlacement(hwnd as _, &p);
    }
}
