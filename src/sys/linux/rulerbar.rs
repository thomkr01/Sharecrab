//! The ruler bar: a see-through bar with pixel marks that stays on top.
//! Drag it anywhere; it shows how far the pointer is from its start, live. R turns it upright or
//! flat, the arrow keys move it a pixel (Shift: 10), the mouse wheel makes it longer or shorter,
//! Ctrl+C copies the distance, Esc or the menu closes it. Wayland tells where the pointer is only
//! while it is over the bar.

use super::over::{self, Spot, TakesKeys};
use super::window::{hwnd_of, later, take_keys, Keys};
use crate::icons::geo::{pos2, vec2, Color32, Pos2, Rect};
use crate::icons::{screen_accent, At, Brush};
use crate::overlays::{mark, LENGTH, RULER_MENU, SHORTEST, THICK};
use gpui::{canvas, div, point, prelude::*, px, Bounds, Context, FocusHandle, KeyDownEvent, MouseButton, MouseMoveEvent, Window};
use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering};

/// Its window; `OPENS` before there is one.
static RULER: AtomicIsize = AtomicIsize::new(0);
const OPENS: isize = -1;
/// Length in screen pixels.
static LEN: AtomicI32 = AtomicI32::new(LENGTH);

/// The same in every theme, as over any program.
const BACK: Color32 = Color32::from_rgba_unmultiplied(0x26, 0x26, 0x28, 230);
const MARKS: Color32 = Color32::from_rgb(0xDD, 0xDD, 0xDD);
const TOTAL: Color32 = Color32::from_rgb(0x99, 0x99, 0x99);

pub fn ruler_open() -> bool {
    RULER.load(Ordering::SeqCst) != 0
}

/// Show the ruler bar on the screen the person works on, or close it.
pub fn toggle_ruler() {
    if RULER.compare_exchange(0, OPENS, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        let open = RULER.swap(0, Ordering::SeqCst);
        if open != OPENS {
            super::window::hide(open);
        }
        return;
    }
    later(|cx| {
        cx.spawn(async move |cx| {
            let opened = over::open("Sharecrab ruler", Spot::Down(|s, _| s.place.height as f32 / 3.0), TakesKeys::WithAClick, |k| gpui::size(px(LEN.load(Ordering::SeqCst) as f32 / k), px(THICK)), cx, |window, cx| {
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                cx.new(|cx| Ruler::new(focus, window, cx))
            })
            .await;
            let hwnd = match opened {
                Ok(w) => w
                    .update(cx, |ruler, window, cx| {
                        take_keys(&mut ruler._keys, window);
                        ruler.follow(window, cx);
                        hwnd_of(window)
                    })
                    .unwrap_or(0),
                Err(e) => {
                    crate::applog::line(&format!("Error: the ruler bar couldn't be opened: {e:#}"));
                    0
                }
            };
            if RULER.compare_exchange(OPENS, hwnd, Ordering::SeqCst, Ordering::SeqCst).is_err() && hwnd != 0 {
                // Closed again meanwhile.
                super::window::hide(hwnd);
            }
        })
        .detach();
    });
}

struct Ruler {
    focus: FocusHandle,
    upright: bool,
    /// The pointer from the bar's start, in screen pixels.
    at: Option<i32>,
    /// The wheel's turns that aren't a whole notch yet.
    turned: f32,
    /// Until the bar goes.
    _keys: Option<Keys>,
}

impl Ruler {
    fn new(focus: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Ruler {
        let hwnd = hwnd_of(window);
        cx.on_release(move |_, _| {
            let _ = RULER.compare_exchange(hwnd, 0, Ordering::SeqCst, Ordering::SeqCst);
        })
        .detach();
        Ruler { focus, upright: false, at: None, turned: 0.0, _keys: None }
    }

    /// Set the length and direction, keeping the start where it is.
    fn reshape(&self, window: &mut Window) {
        let len = px(LEN.load(Ordering::SeqCst) as f32 / over::pixels(window));
        let size = if self.upright { gpui::size(px(THICK), len) } else { gpui::size(len, px(THICK)) };
        window.set_bounds(Bounds { origin: window.bounds().origin, size }, None);
    }

    /// By so many pixels, or by the smallest step that the desktop can make.
    fn nudge(&self, (x, y): (i32, i32), window: &mut Window) {
        let (b, k) = (window.bounds(), over::pixels(window));
        let least = if over::on_x11() { 0.0 } else { 1.0 };
        let step = |by: i32| px((by as f32 / k).abs().max(least) * by.signum() as f32);
        window.set_bounds(Bounds { origin: b.origin + point(step(x), step(y)), size: b.size }, None);
    }

    fn longer(&self, by: i32, window: &mut Window) {
        let most = crate::capture::virtual_screen();
        let len = LEN.load(Ordering::SeqCst) + by;
        LEN.store(len.clamp(SHORTEST, most.w.max(most.h).max(SHORTEST)), Ordering::SeqCst);
        self.reshape(window);
    }

    fn turn(&mut self, window: &mut Window) {
        self.upright = !self.upright;
        self.reshape(window);
    }

    fn copy(&self) {
        if let Some(at) = self.at {
            crate::tasks::copy_text(&format!("{at} px"));
        }
    }

    fn see(&mut self, at: i32, cx: &mut Context<Self>) {
        if self.at != Some(at) {
            self.at = Some(at);
            cx.notify();
        }
    }

    /// On X11, the pointer is followed wherever it is.
    fn follow(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !over::knows_pointer() {
            return;
        }
        let (tell, told) = async_channel::bounded(1);
        std::thread::spawn(move || {
            // (Ends with the first move after the bar has closed.)
            let ended = sharecrab_linux::windows::pointer_moves(|x, y| tell.force_send((x, y)).is_ok());
            if let Err(e) = ended {
                crate::applog::line(&format!("Error: the ruler bar can't follow the pointer: {e:#}"));
            }
        });
        cx.spawn_in(window, async move |ruler, cx| {
            while let Ok((x, y)) = told.recv().await {
                let seen = ruler.update_in(cx, |ruler, window, cx| {
                    let (from, k) = (window.bounds().origin, window.scale_factor());
                    let (pointer, from) = if ruler.upright { (y, from.y) } else { (x, from.x) };
                    ruler.see(pointer - (f32::from(from) * k).round() as i32, cx);
                });
                if seen.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn moved(&mut self, e: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        if !over::knows_pointer() {
            let at = if self.upright { e.position.y } else { e.position.x };
            self.see((f32::from(at) * over::pixels(window)).floor() as i32, cx);
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // (A keystroke that is a sign, such as +, doesn't tell of Shift.)
        let step = if window.modifiers().shift { 10 } else { 1 };
        match e.keystroke.key.as_str() {
            "escape" => window.remove_window(),
            "left" => self.nudge((-step, 0), window),
            "right" => self.nudge((step, 0), window),
            "up" => self.nudge((0, -step), window),
            "down" => self.nudge((0, step), window),
            "r" => self.turn(window),
            "c" if e.keystroke.modifiers.control => self.copy(),
            key => match longer_by(key) {
                Some(by) => self.longer(by * step, window),
                None => return,
            },
        }
        cx.notify();
    }

    fn wheel(&mut self, e: &gpui::ScrollEvent, window: &mut Window) {
        let line = window.line_height();
        self.turned += f32::from(e.delta.pixel_delta(line).y) / (f32::from(line) * NOTCH);
        let notches = self.turned.trunc();
        self.turned -= notches;
        if notches != 0.0 {
            self.longer(notches as i32 * if e.modifiers.shift { 10 } else { 50 }, window);
        }
    }

    fn menu(&self, window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |ruler, cx| {
            let chosen = super::menu::choose_for(&ruler, RULER_MENU.map(Into::into).into(), cx).await;
            let _ = ruler.update_in(cx, |ruler, window, cx| {
                match chosen {
                    Some(0) => ruler.turn(window),
                    Some(1) => ruler.longer(100, window),
                    Some(2) => ruler.longer(-100, window),
                    Some(3) => ruler.copy(),
                    Some(4) => window.remove_window(),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Everything is drawn on whole screen pixels: that's what the bar measures.
    fn paint(b: Bounds<gpui::Pixels>, upright: bool, pointer: Option<i32>, brush: &mut Brush) {
        let k = over::pixels(brush.window);
        let b = Rect::from(b);
        let (along, across) = if upright { (b.height(), b.width()) } else { (b.width(), b.height()) };
        let len = (along * k).round() as i32;
        // A pixel along the bar, and how far across it.
        let at = |a: f32, c: f32| if upright { pos2(c, a / k) } else { pos2(a / k, c) };
        let line = |brush: &mut Brush, a: i32, from: f32, to: f32, colour| {
            let (p, q): (Pos2, Pos2) = (at(a as f32, from), at(a as f32 + 1.0, to));
            brush.fill(Rect::from_min_max(p, q), 0.0, colour);
        };
        let whole = |v: f32| (v * k).round() / k;
        for a in (0..len).step_by(2) {
            let size = whole(mark(a));
            line(brush, a, 0.0, size, MARKS);
            // The other edge too, shorter.
            line(brush, a, across - whole(size / 2.0), across, MARKS);
            if a % 100 == 0 && a > 0 {
                let beside = if upright { vec2(0.0, 1.0) } else { vec2(2.0, 0.0) };
                brush.text(at(a as f32, 23.0) + beside, At::LeftTop, &a.to_string(), 11.0, MARKS);
            }
        }
        let accent = screen_accent();
        let room = |v: f32| (v * k) as i32;
        let words = if upright { 28.0 } else { 38.0 };
        // Upright, there is only room for the number.
        let says = |v: i32| if upright { v.to_string() } else { format!("{v} px") };
        let on_bar = pointer.filter(|p| (0..len).contains(p));
        if let Some(p) = on_bar {
            line(brush, p, 0.0, across, accent);
            let beside = (p + room(4.0)).min(len - room(60.0)).max(0);
            brush.text_as(at(beside as f32, words), At::LeftTop, &says(p), 13.0, accent, true);
        }
        if on_bar.is_none_or(|p| (p - (len - room(52.0))).abs() > room(70.0)) {
            let from = len - room(if upright { 20.0 } else { 52.0 });
            brush.text_as(at(from as f32, words), At::LeftTop, &says(len), 13.0, TOTAL, true);
        }
    }
}

/// How much longer this key makes the bar.
fn longer_by(key: &str) -> Option<i32> {
    match key {
        "+" | "=" | "add" => Some(10),
        "-" | "_" | "subtract" => Some(-10),
        _ => None,
    }
}

/// A notch of the wheel, in lines.
const NOTCH: f32 = 3.0;

impl Render for Ruler {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (hwnd, upright, at) = (hwnd_of(window), self.upright, self.at);
        div()
            .id("ruler")
            .size_full()
            .bg(BACK)
            .cursor_move()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|ruler, e, window, cx| ruler.key(e, window, cx)))
            // Dragging anywhere moves the bar.
            .on_mouse_down(MouseButton::Left, cx.listener(move |ruler, _, window, _| {
                take_keys(&mut ruler._keys, window);
                super::window::drag_pin(hwnd);
            }))
            .on_mouse_up(MouseButton::Right, cx.listener(|ruler, _, window, cx| ruler.menu(window, cx)))
            .on_mouse_move(cx.listener(|ruler, e, window, cx| ruler.moved(e, window, cx)))
            .on_hover(cx.listener(|ruler, on: &bool, _, cx| {
                if !on && !over::knows_pointer() {
                    ruler.at = None;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|ruler, e, window, _| ruler.wheel(e, window)))
            .child(canvas(|_, _, _| (), move |b, (), window, cx| Self::paint(b, upright, at, &mut Brush { window, cx })).size_full())
    }
}

#[cfg(test)]
mod tests {
    use super::longer_by;

    #[test]
    fn the_number_pad_makes_it_longer_too() {
        assert_eq!(["+", "=", "add"].map(longer_by), [Some(10); 3]);
        assert_eq!(["-", "_", "subtract"].map(longer_by), [Some(-10); 3]);
        assert_eq!(longer_by("a"), None);
    }
}
