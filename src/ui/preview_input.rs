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

