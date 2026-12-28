//! Pictures pinned to the screen.

use super::*;

// ------------------------------------------------------------- a picture pinned to the screen

const MENU: [&str; 4] = ["Copy", "Save as…", "Actual size", "Close"];

pub(super) struct Pin {
    pub(super) app: WeakEntity<App>,
    pub(super) img: Arc<image::RgbaImage>,
    /// Without copies larger than are shown. The pixels of one that was drawn are on the graphics card alone.
    pub(super) pic: Pic,
    /// How wide the largest copy in it is, or in the one that is being made.
    pub(super) copy: u32,
    /// When the graphics card lost one last.
    pub(super) lost: Option<Instant>,
    /// Another is on its way.
    pub(super) making: bool,
    /// How many were made: only the newest counts.
    pub(super) made: u32,
    /// Screen pixels for each of the picture's.
    pub(super) scale: f32,
    /// The screen's scale it was last sized on.
    pub(super) dpi: f32,
    pub(super) hwnd: isize,
    /// Where it was pressed, until it's dragged or let go.
    pub(super) held: Option<Point<Pixels>>,
    pub(super) focus: FocusHandle,
    /// The keyboard, from the first click until it's closed.
    pub(super) _keys: Option<window::Keys>,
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

    /// Is the picture still there, and fine enough for this size? Else it's made again, and shown as it is until then.
    fn look_after(&mut self, cx: &mut Context<Self>) {
        let copy = Pic::copy_for(self.img.width(), self.size().0 as u32);
        // (Not while one is made for it already.)
        let lost = self.pic.is_lost() && !self.making;
        if !lost && copy <= self.copy {
            return;
        }
        // One that isn't shown for some time can go. A card that loses each at once never keeps one: the pixels then
        // stay in memory, so that it isn't made on and on.
        let stays = lost && self.lost.replace(Instant::now()).is_some_and(|last| last.elapsed() < Duration::from_secs(5));
        (self.copy, self.making, self.made) = (copy, true, self.made + 1);
        let (img, number) = (self.img.clone(), self.made);
        in_background(cx, move || Some((Pic::no_larger(&img, copy, stays), number)), |pin, (pic, number), cx| {
            if number == pin.made {
                pin.making = false;
                std::mem::replace(&mut pin.pic, pic).free(cx);
                cx.notify();
            }
        });
    }

    /// What was chosen in the menu, from 1 (0: nothing).
    fn chose(&mut self, picked: i32, window: &mut Window, cx: &mut Context<Self>) {
        match picked {
            1 => {
                let img = self.img.clone();
                let copied = tasks::copy_in_turn(move || Ok(Arc::unwrap_or_clone(img)));
                in_background(cx, move || faults::attempt(Code::CopyPicture, || copied().unwrap_or(Ok(false))), |_, _, _| {});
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

    /// A menu of our own.
    #[cfg(not(windows))]
    fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let chosen = crate::sys::menu::choose_for(&this, MENU.map(Into::into).into(), cx).await;
            let _ = this.update_in(cx, |pin, window, cx| {
                pin.chose(chosen.map_or(0, |i| i as i32 + 1), window, cx);
            });
        })
        .detach();
    }
}

impl Render for Pin {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // On a screen with another scale Windows resizes it: back to its own pixels.
        let dpi = window::pixels(window);
        if self.dpi != dpi {
            self.dpi = dpi;
            self.resize(cx);
        }
        self.look_after(cx);
        let (drawn, me) = (self.pic.clone(), cx.weak_entity());
        let size = window.viewport_size();
        sheet()
            .id("pin")
            .relative()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(|e, window, _| {
                if e.keystroke.key == "escape" && !e.is_held {
                    window.remove_window();
                }
            })
            .on_mouse_down(MouseButton::Left, cx.listener(|pin, e: &gpui::MouseDownEvent, window, _| {
                window::take_keys(&mut pin._keys, window);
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
            // (That it's lost can show only when it's drawn: once more, to have it made again.)
            .children((!self.making).then(|| gpui::canvas(|_, _, _| {}, move |_, _, _, cx| {
                if drawn.is_lost() {
                    cx.defer(move |cx| _ = me.update(cx, |_, cx| cx.notify()));
                }
            })))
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
        // (As it's shown on the screen with the app. On another one it's made again if that shows it larger.)
        let scale = first_scale(img.dimensions(), window::screen_of(self.hwnd));
        let copy = Pic::copy_for(img.width(), (img.width() as f32 * scale).round() as u32);
        let made = faults::background(cx.background_executor(), Code::Action, move || Pic::no_larger(&of, copy, false));
        cx.spawn(async move |this, cx| {
            let Some(pic) = made.await else { return };
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions { title: Some(super::PIN_TITLE.into()), ..Default::default() }),
                kind: WindowKind::PopUp,
                focus: false,
                show: false,
                is_resizable: false,
                is_minimizable: false,
                ..Default::default()
            };
            let opened = cx.open_window(window::for_desktop(options), move |window, cx| {
                let me = window.window_handle();
                let _ = this.update(cx, |app, _| app.pins.push(me));
                cx.new(|cx| {
                    cx.on_release(move |pin: &mut Pin, cx| {
                        let _ = pin.app.update(cx, |app, _| app.pins.retain(|p| *p != me));
                    })
                    .detach();
                    Pin { app: this, img, pic, copy, lost: None, making: false, made: 0, scale, dpi: window::pixels(window), hwnd: hwnd_of(window), held: None, focus: cx.focus_handle(), _keys: None }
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
                Err(e) => faults::report_as(Code::Action, "The picture couldn't be pinned.", e),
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
