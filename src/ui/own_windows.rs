//! Windows of their own: how they open, show and look.

use super::*;

// ------------------------------------------------------------- windows of their own

/// How a window of its own (the editor, a lone question) comes up.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Comes {
    /// Straight in front of every other window, as when Windows opens something.
    InFront,
    /// Shown, but whatever is in use stays so (a game has the screen to itself).
    Behind,
    /// Off the screen, for pictures of the app.
    Aside,
}

// The windows on their way, by title.
thread_local!(pub(super) static OPENING: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) });

/// The windows' titles; the uninstaller knows them by these.
pub fn editor_title() -> String {
    format!("{} editor", crate::APP_NAME)
}

pub fn after_capture_title() -> String {
    format!("After capture — {}", crate::APP_NAME)
}

pub const PIN_TITLE: &str = "Pinned picture";

/// Open a window of its own in the middle of the screen the pointer is on. Call it from
/// `cx.defer`: what it draws reads the app. Asked again while it's being opened, nothing more happens.
pub(super) fn own_window<V: Render>(cx: &mut Cx, title: &str, (w, h): (f32, f32), least: Option<(f32, f32)>, comes: Comes, make: impl FnOnce(&mut Window, &mut Cx) -> Entity<V> + 'static) {
    let title = title.to_string();
    if OPENING.with_borrow(|o| o.contains(&title)) {
        return;
    }
    OPENING.with_borrow_mut(|o| o.push(title.clone()));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, gpui::size(px(w), px(h)), cx))),
        titlebar: Some(TitlebarOptions { title: Some(title.clone().into()), ..Default::default() }),
        // Made hidden, then put in its place.
        focus: false,
        show: false,
        is_resizable: least.is_some(),
        is_minimizable: least.is_some(),
        window_min_size: least.map(|(w, h)| gpui::size(px(w), px(h))),
        ..Default::default()
    };
    let made = cx.open_window(options, |window, cx| {
        style_title_bar(hwnd_of(window), pal().dark);
        make(window, cx)
    });
    cx.spawn(async move |cx| {
        let made = made.await;
        OPENING.with_borrow_mut(|o| o.retain(|t| *t != title));
        let hwnd = match made {
            Ok(win) => match win.update(cx, |_, window, _| hwnd_of(window)) {
                Ok(hwnd) => hwnd,
                // It's closed already.
                Err(_) => return,
            },
            Err(e) => return crate::applog::line(&format!("Error: the window \"{title}\" couldn't be opened: {e}")),
        };
        // Placed here, where nothing of the app is in use: the window tells it of its new size.
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
            crate::native::center_window_sized(hwnd as _, (w, h));
            match comes {
                Comes::InFront => raise_window(hwnd),
                Comes::Behind => drop(ShowWindow(hwnd as _, SW_SHOWNOACTIVATE)),
                Comes::Aside => show_aside(hwnd),
            }
        }
    })
    .detach();
}

/// Close a window of its own once it's done with what it's doing.
pub(super) fn close_window(w: AnyWindowHandle, cx: &mut Cx) {
    cx.defer(move |cx| {
        let _ = w.update(cx, |_, window, _| window.remove_window());
    });
}
