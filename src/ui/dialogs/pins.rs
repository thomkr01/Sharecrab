//! Pictures pinned to the screen.

use super::*;

// ------------------------------------------------------------- a picture pinned to the screen

const MENU: [&str; 4] = ["Copy", "Save as…", "Actual size", "Close"];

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
            .spawn(async move { window::size_pin(hwnd, (w, h)) })
            .detach();
        cx.notify();
    }

    /// What was chosen in the menu, from 1 (0: nothing).
    fn chose(&mut self, picked: i32, window: &mut Window, cx: &mut Context<Self>) {
        match picked {
            1 => {
                let _ = tasks::copy_image(&self.img);
            }
            2 => {
                let img = self.img.clone();
                let _ = self.app.update(cx, |app, cx| app.save_as(img, "pinned.png", cx));
            }
            3 => {
                self.scale = 1.0;
                self.resize(cx);
            }
            4 => window.remove_window(),
            _ => {}
        }
    }

    /// Windows' own menu.
    #[cfg(windows)]
    fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hwnd = self.hwnd;
        cx.spawn_in(window, async move |this, cx| {
            let picked = window::pin_menu(hwnd, &MENU);
            let _ = this.update_in(cx, |pin, window, cx| pin.chose(picked, window, cx));
        })
        .detach();
    }

    /// A menu of our own, in a window at the pointer: it can be bigger than the picture.
    #[cfg(not(windows))]
    fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = window.bounds().origin + window.mouse_position();
        pinmenu::open(cx.entity().downgrade(), window.window_handle(), at, window.scale_factor(), cx);
    }
}

#[cfg(not(windows))]
mod pinmenu {
    use super::*;

    /// The lines, with the space and the edge around them.
    const SIZE: (f32, f32) = (170.0, MENU.len() as f32 * MENU_LINE + 2.0 * (SPACE + 1.0));
    const SPACE: f32 = 6.0;

    struct PinMenu {
        pin: WeakEntity<Pin>,
        over: AnyWindowHandle,
        focus: FocusHandle,
        /// Looks for clicks elsewhere, until the menu goes.
        _clicks: gpui::Task<()>,
    }

    pub(super) fn open(pin: WeakEntity<Pin>, over: AnyWindowHandle, at: Point<Pixels>, scale: f32, cx: &mut Context<Pin>) {
        // The screen is told in its own pixels, the places of windows are not.
        let screen = window::screen_of(0);
        cx.spawn(async move |_, cx| {
            let opened = cx.update(move |cx| {
                let size = gpui::size(px(SIZE.0), px(SIZE.1));
                // On the screen, also when the pointer is near its right or lower edge.
                let at = gpui::point(at.x.min(px((screen.x + screen.w) as f32 / scale) - size.width), at.y.min(px((screen.y + screen.h) as f32 / scale) - size.height));
                let options = WindowOptions { titlebar: None, kind: WindowKind::PopUp, window_bounds: Some(WindowBounds::Windowed(Bounds::new(at, size))), is_resizable: false, is_minimizable: false, ..Default::default() };
                cx.open_window(window::for_desktop(options), move |window, cx| {
                    window::take_keys(window);
                    cx.new(move |cx| {
                        let focus = cx.focus_handle();
                        window.focus(&focus, cx);
                        // A click anywhere else takes the keys, and the menu goes. (Not before it had
                        // them: X11 can report them as lost while they are still on their way.)
                        let mut had_keys = false;
                        cx.observe_window_activation(window, move |_, window, _| {
                            if window.is_window_active() {
                                had_keys = true;
                            } else if had_keys {
                                window.remove_window();
                            }
                        })
                        .detach();
                        // Nor does a click on a desktop that no program draws take the keys.
                        let place = window.bounds();
                        let clicks = cx.spawn_in(window, async move |this, cx| {
                            if window::pressed_outside(place, scale).await {
                                let _ = this.update_in(cx, |_, window, _| window.remove_window());
                            }
                        });
                        PinMenu { pin, over, focus, _clicks: clicks }
                    })
                })
            });
            if let Err(e) = opened.await {
                crate::applog::line(&format!("Error: the pinned picture's menu couldn't be opened: {e}"));
            }
        })
        .detach();
    }

    /// Closes the menu and tells the picture what was chosen.
    fn done(pin: &WeakEntity<Pin>, over: AnyWindowHandle, picked: i32, menu: &mut Window, cx: &mut gpui::App) {
        menu.remove_window();
        let pin = pin.clone();
        let _ = over.update(cx, |_, window, cx| {
            window::take_keys(window);
            let _ = pin.update(cx, |pin, cx| pin.chose(picked, window, cx));
        });
    }

    impl Render for PinMenu {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let over = self.over;
            let lines = MENU.iter().zip(1..).map(|(label, picked)| {
                let pin = self.pin.clone();
                mi(*label, move |menu, cx| done(&pin, over, picked, menu, cx))
            });
            let pin = self.pin.clone();
            sheet()
                .p(px(SPACE))
                .border_1()
                .border_color(pal().sep)
                .track_focus(&self.focus)
                .on_key_down(move |e, menu, cx| {
                    if e.keystroke.key == "escape" {
                        done(&pin, over, 0, menu, cx);
                    }
                })
                .child(Menu(lines.collect()))
        }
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
            .on_mouse_down(MouseButton::Left, cx.listener(|pin, e: &gpui::MouseDownEvent, window, _| {
                window::take_keys(window);
                pin.held = Some(e.position);
            }))
            .on_mouse_move(cx.listener(|pin, e: &gpui::MouseMoveEvent, _, _| {
                let Some(from) = pin.held.filter(|_| e.pressed_button == Some(MouseButton::Left)) else { return };
                if Pos2::from(from).distance(e.position.into()) > 4.0 {
                    pin.held = None;
                    window::drag_pin(pin.hwnd);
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
            .tip(crate::sys::words::PIN_TIP)
    }
}

pub(super) fn zoomed(scale: f32, up: bool) -> f32 {
    (scale * if up { 1.1 } else { 1.0 / 1.1 }).clamp(0.05, 4.0)
}

/// Large pictures start smaller so they fit on the screen.
pub(super) fn first_scale((w, h): (u32, u32), screen: crate::capture::Rect) -> f32 {
    (screen.w as f32 * 0.6 / w as f32).min(screen.h as f32 * 0.6 / h as f32).clamp(0.1, 1.0)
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
            let opened = cx.open_window(window::for_desktop(options), |window, cx| {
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
                        pin.scale = first_scale(pin.img.dimensions(), window::screen_of(pin.hwnd));
                        (pin.hwnd, pin.size())
                    });
                    if let Ok((hwnd, size)) = place {
                        window::show_pin(hwnd, size, aside);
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
