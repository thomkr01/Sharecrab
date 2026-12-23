//! Pictures pinned to the screen.

use super::*;

// ------------------------------------------------------------- a picture pinned to the screen

pub(super) struct Pin {
    pub(super) app: WeakEntity<App>,
    pub(super) img: Arc<image::RgbaImage>,
    pub(super) pic: Pic,
    /// Screen pixels for each of the picture's.
    pub(super) scale: f32,
    /// The screen's scale it was last sized on.
    pub(super) dpi: f32,
    pub(super) hwnd: isize,
    /// Where it was pressed, until it's dragged or let go.
    pub(super) held: Option<Point<Pixels>>,
    pub(super) focus: FocusHandle,
}

impl Pin {
    /// The window's size in screen pixels.
    pub(super) fn size(&self) -> (i32, i32) {
        let side = |v: u32| ((v as f32 * self.scale).round() as i32).max(1);
        (side(self.img.width()), side(self.img.height()))
    }

    /// Give the window its size, once the app is done with what it's doing.
    pub(super) fn resize(&self, cx: &mut Context<Self>) {
        let (hwnd, (w, h)) = (self.hwnd, self.size());
        cx.foreground_executor()
            .spawn(async move {
                use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER};
                unsafe { SetWindowPos(hwnd as _, std::ptr::null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
            })
            .detach();
        cx.notify();
    }

    pub(super) fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hwnd = self.hwnd;
        cx.spawn_in(window, async move |this, cx| {
            let picked = pin_menu(hwnd);
            let _ = this.update_in(cx, |pin, window, cx| match picked {
                1 => {
                    let _ = tasks::copy_image(&pin.img);
                }
                2 => {
                    let img = pin.img.clone();
                    let _ = pin.app.update(cx, |app, cx| app.save_as(img, "pinned.png", cx));
                }
                3 => {
                    pin.scale = 1.0;
                    pin.resize(cx);
                }
                4 => window.remove_window(),
                _ => {}
            });
        })
        .detach();
    }
}

impl Render for Pin {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // On a screen with another scale Windows resizes it: back to its own pixels.
        if self.dpi != window.scale_factor() {
            self.dpi = window.scale_factor();
            self.resize(cx);
        }
        let size = window.viewport_size();
        sheet()
            .id("pin")
            .relative()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(|e, window, _| {
                if e.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .on_mouse_down(MouseButton::Left, cx.listener(|pin, e: &gpui::MouseDownEvent, _, _| pin.held = Some(e.position)))
            .on_mouse_move(cx.listener(|pin, e: &gpui::MouseMoveEvent, _, _| {
                let Some(from) = pin.held.filter(|_| e.pressed_button == Some(MouseButton::Left)) else { return };
                if Pos2::from(from).distance(e.position.into()) > 4.0 {
                    pin.held = None;
                    drag_window(pin.hwnd);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|pin, e: &gpui::MouseUpEvent, window, _| {
                pin.held = None;
                if e.click_count == 2 {
                    window.remove_window();
                }
            }))
            .on_mouse_up(MouseButton::Right, cx.listener(|pin, _, window, cx| pin.menu(window, cx)))
            .on_scroll(cx.listener(|pin, e: &gpui::ScrollEvent, window, cx| {
                // The wheel only: a finger's swipe would zoom on and on.
                if e.source == gpui::ScrollSource::Touch {
                    return;
                }
                let by = f32::from(e.delta.pixel_delta(window.line_height()).y);
                if by != 0.0 {
                    pin.scale = zoomed(pin.scale, by > 0.0);
                    pin.resize(cx);
                }
            }))
            .child(self.pic.sized(size.width.into(), size.height.into()))
            .child(div().absolute().inset_0().border_1().border_color(pal().accent))
            .tip("Drag to move · scroll to zoom · double-click or Esc to close")
    }
}

pub(super) fn zoomed(scale: f32, up: bool) -> f32 {
    (scale * if up { 1.1 } else { 1.0 / 1.1 }).clamp(0.05, 4.0)
}

/// Large pictures start smaller so they fit on the screen.
pub(super) fn first_scale((w, h): (u32, u32), screen: crate::capture::Rect) -> f32 {
    (screen.w as f32 * 0.6 / w as f32).min(screen.h as f32 * 0.6 / h as f32).clamp(0.1, 1.0)
}

/// The screen a window is on.
pub(super) fn screen_of(hwnd: isize) -> crate::capture::Rect {
    let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd as _, &mut r) };
    crate::capture::monitor_list().into_iter().map(|(m, _)| m).find(|m| m.contains(r.left, r.top)).unwrap_or_else(crate::capture::cursor_monitor)
}

/// Only the picture, without a frame, in front of every window, where Windows puts new ones.
pub(super) fn show_pin(hwnd: isize, (w, h): (i32, i32), aside: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_SHOWWINDOW, WS_CLIPSIBLINGS, WS_POPUP};
    unsafe {
        SetWindowLongPtrW(hwnd as _, GWL_STYLE, (WS_POPUP | WS_CLIPSIBLINGS) as isize);
        SetWindowPos(hwnd as _, HWND_TOPMOST, 0, 0, w, h, SWP_NOMOVE | SWP_FRAMECHANGED | if aside { SWP_NOACTIVATE } else { SWP_SHOWWINDOW });
        if aside {
            show_aside(hwnd);
        } else {
            SetForegroundWindow(hwnd as _);
        }
    }
}

/// Windows moves the window with the pointer until the button is let go.
pub(super) fn drag_window(hwnd: isize) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HTCAPTION, SC_MOVE, WM_SYSCOMMAND};
    unsafe {
        ReleaseCapture();
        PostMessageW(hwnd as _, WM_SYSCOMMAND, (SC_MOVE | HTCAPTION) as usize, 0);
    }
}

/// A pinned picture's menu: one of Windows' own, as it can be bigger than the window. Returns which
/// was chosen, from 1 (0: none). It waits for the answer, so never call it while the app is in use.
pub(super) fn pin_menu(hwnd: isize) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, TrackPopupMenu, MF_STRING, TPM_RETURNCMD, TPM_RIGHTBUTTON};
    let mut at = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    unsafe {
        crate::native::match_windows_menu_theme();
        let menu = CreatePopupMenu();
        for (i, s) in ["Copy", "Save as…", "Actual size", "Close"].into_iter().enumerate() {
            let s: Vec<u16> = s.encode_utf16().chain([0]).collect();
            AppendMenuW(menu, MF_STRING, i + 1, s.as_ptr());
        }
        GetCursorPos(&mut at);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, 0, hwnd as _, std::ptr::null());
        DestroyMenu(menu);
        picked
    }
}

impl App {
    // ------------------------------------------------------------- pin to screen

    /// Keep a picture on the screen, in front of everything, in a window of its own.
    pub(in crate::ui) fn add_pin(&mut self, img: image::RgbaImage, cx: &mut Context<Self>) {
        let aside = self.shot.is_some();
        let img = Arc::new(img);
        let of = img.clone();
        let made = cx.background_executor().spawn(async move { Pic::new(&of) });
        cx.spawn(async move |this, cx| {
            let pic = made.await;
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions { title: Some(super::PIN_TITLE.into()), ..Default::default() }),
                kind: WindowKind::PopUp,
                focus: false,
                show: false,
                is_resizable: false,
                is_minimizable: false,
                ..Default::default()
            };
            let opened = cx.open_window(options, |window, cx| {
                let me = window.window_handle();
                let _ = this.update(cx, |app, _| app.pins.push(me));
                cx.new(|cx| {
                    cx.on_release(move |pin: &mut Pin, cx| {
                        let _ = pin.app.update(cx, |app, _| app.pins.retain(|p| *p != me));
                    })
                    .detach();
                    Pin { app: this, img, pic, scale: 1.0, dpi: window.scale_factor(), hwnd: hwnd_of(window), held: None, focus: cx.focus_handle() }
                })
            });
            // Placed here, where nothing of the app is in use: the window tells it of its new size.
            match opened.await {
                Ok(w) => {
                    let place = w.update(cx, |pin, window, cx| {
                        window.focus(&pin.focus, cx);
                        pin.scale = first_scale(pin.img.dimensions(), screen_of(pin.hwnd));
                        (pin.hwnd, pin.size())
                    });
                    if let Ok((hwnd, size)) = place {
                        show_pin(hwnd, size, aside);
                    }
                }
                Err(e) => crate::applog::line(&format!("Error: a pinned picture couldn't be opened: {e}")),
            }
        })
        .detach();
    }

    pub(in crate::ui) fn close_pins(&mut self, cx: &mut Context<Self>) {
        for w in std::mem::take(&mut self.pins) {
            close_window(w, cx);
        }
    }
}
