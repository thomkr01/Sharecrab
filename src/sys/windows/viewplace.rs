//! Where the viewer's window is, for a viewer in another program that takes its place.

use crate::viewer::{back_from_full, Place, SIZE};

/// On the window of a viewer that asks before it closes, or saves first: another program sees that.
pub const CLOSES: windows_sys::core::PCWSTR = windows_sys::w!("SharecrabCloses");

pub fn say_it_closes(window: isize, on: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{RemovePropW, SetPropW};
    let w = window as _;
    unsafe {
        if on {
            SetPropW(w, CLOSES, 1 as _);
        } else {
            RemovePropW(w, CLOSES);
        }
    }
}

fn edges(r: windows_sys::Win32::Foundation::RECT) -> Place {
    [r.left, r.top, r.right, r.bottom]
}

fn place_of(window: isize) -> Option<windows_sys::Win32::UI::WindowsAndMessaging::WINDOWPLACEMENT> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, WINDOWPLACEMENT};
    unsafe {
        let mut place: WINDOWPLACEMENT = std::mem::zeroed();
        place.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        (GetWindowPlacement(window as _, &mut place) != 0).then_some(place)
    }
}

/// Where a window is. (Windows' own answer for one snapped to a side is its place before that.)
/// Of a maximized one, the place it goes back to.
pub fn place_now(window: &gpui::Window) -> Place {
    let window = crate::sys::window::hwnd_of(window);
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsZoomed};
    unsafe {
        let (mut r, mut screen): (_, MONITORINFO) = (std::mem::zeroed(), std::mem::zeroed());
        screen.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if IsZoomed(window as _) != 0 || GetWindowRect(window as _, &mut r) == 0 || GetMonitorInfoW(MonitorFromWindow(window as _, MONITOR_DEFAULTTONEAREST), &mut screen) == 0 {
            return place_of(window).map_or(Place::default(), |p| edges(p.rcNormalPosition));
        }
        // (Places to go back to are counted from the part of the screen that the taskbar leaves free.)
        let (x, y) = (screen.rcWork.left - screen.rcMonitor.left, screen.rcWork.top - screen.rcMonitor.top);
        [r.left - x, r.top - y, r.right - x, r.bottom - y]
    }
}

/// Put a window (not shown yet) where `old` is, just as big, and close that one. True: `old`
/// filled the screen (it has no title bar then), and was at `before` until then.
/// (Windows tells whether it still does.)
pub fn take_place(new: isize, old: isize, before: Place, _fills: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, IsWindow, PostMessageW, SetWindowPlacement, GWL_STYLE, WM_CLOSE, WS_CAPTION};
    unsafe {
        // (Closed meanwhile: its own place then.)
        let full = IsWindow(old as _) != 0 && GetWindowLongPtrW(old as _, GWL_STYLE) as u32 & WS_CAPTION != WS_CAPTION;
        if let Some(mut place) = place_of(old) {
            if full {
                let [left, top, right, bottom] = back_from_full(edges(place.rcNormalPosition), before);
                place.rcNormalPosition = windows_sys::Win32::Foundation::RECT { left, top, right, bottom };
            }
            // (Twice: a screen of another scale changes the size on the way there.)
            SetWindowPlacement(new as _, &place);
            SetWindowPlacement(new as _, &place);
        } else {
            crate::native::center_window_sized(new as _, SIZE);
        }
        crate::sys::window::raise_window(new);
        PostMessageW(old as _, WM_CLOSE, 0, 0);
        full
    }
}
