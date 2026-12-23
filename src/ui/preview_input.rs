//! Pictures of the app: input played into its windows.

use super::*;

// ------------------------------------------------------------- pictures of the app

pub(super) enum Played {
    /// A pointer message to the window: which one, what comes with it, and where.
    Pointer(u32, usize, Pos2),
    Key(gpui::Keystroke),
}

/// One step of SHARECRAB_PREVIEW_INPUT as what the window gets.
pub(super) fn preview_input(step: &str) -> Vec<Played> {
    use gpui::{Keystroke, Modifiers};
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP};
    const LEFT: usize = 1;
    let (what, rest) = step.split_once(' ').unwrap_or((step, ""));
    let n: Vec<f32> = rest.split(',').filter_map(|v| v.trim().parse().ok()).collect();
    let nth = |i: usize| n.get(i).copied().unwrap_or(0.0);
    let (a, b) = (pos2(nth(0), nth(1)), pos2(nth(2), nth(3)));
    let moved = Played::Pointer(WM_MOUSEMOVE, 0, a);
    let press = |down, up, with| vec![Played::Pointer(WM_MOUSEMOVE, 0, a), Played::Pointer(down, with, a), Played::Pointer(up, with, a)];
    match what {
        "click" => press(WM_LBUTTONDOWN, WM_LBUTTONUP, 0),
        "dclick" => press(WM_LBUTTONDOWN, WM_LBUTTONUP, 0).into_iter().chain(press(WM_LBUTTONDOWN, WM_LBUTTONUP, 0)).collect(),
        "rclick" => press(WM_RBUTTONDOWN, WM_RBUTTONUP, 0),
        "back" => press(WM_XBUTTONDOWN, WM_XBUTTONUP, 1 << 16),
        "move" => vec![moved],
        "drag" => vec![
            moved,
            Played::Pointer(WM_LBUTTONDOWN, LEFT, a),
            Played::Pointer(WM_MOUSEMOVE, LEFT, a.lerp(b, 0.5)),
            Played::Pointer(WM_MOUSEMOVE, LEFT, b),
            Played::Pointer(WM_LBUTTONUP, 0, b),
        ],
        "wheel" => vec![moved, Played::Pointer(WM_MOUSEWHEEL, ((nth(2) * 120.0) as i16 as u16 as usize) << 16, a)],
        "key" => Keystroke::parse_with_os(rest.trim(), gpui::OperatingSystem::Windows).into_iter().map(Played::Key).collect(),
        "type" => rest.chars().map(|c| Played::Key(Keystroke { modifiers: Modifiers::default(), key: c.to_lowercase().to_string(), key_char: Some(c.to_string()) })).collect(),
        _ => Vec::new(),
    }
}

/// Send the window a pointer message as Windows would; the real pointer stays where it is.
pub(super) fn point_at(hwnd: isize, what: u32, with: usize, at: Pos2, scale: f32) {
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_MOUSEWHEEL};
    let mut p = windows_sys::Win32::Foundation::POINT { x: (at.x * scale) as i32, y: (at.y * scale) as i32 };
    unsafe {
        // (The wheel's place is given on the screen, the others' inside the window.)
        if what == WM_MOUSEWHEEL {
            ClientToScreen(hwnd as _, &mut p);
        }
        PostMessageW(hwnd as _, what, with, ((p.y as i16 as u16 as isize) << 16) | p.x as i16 as u16 as isize);
    }
}

/// The inside of one of this program's windows as it's drawn (also off the screen).
pub(super) fn client_picture(hwnd: isize) -> Option<image::RgbaImage> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let (mut r, mut o) = (RECT { left: 0, top: 0, right: 0, bottom: 0 }, POINT { x: 0, y: 0 });
    unsafe {
        GetClientRect(hwnd as _, &mut r);
        ClientToScreen(hwnd as _, &mut o);
    }
    crate::capture::print_window(hwnd as _, crate::capture::Rect { x: o.x, y: o.y, w: r.right, h: r.bottom }, false)
}
