//! The window of the monitor test (monitortest.rs).

use super::window;
use crate::monitortest::{self, Block, Colour, Test};
use gpui::{canvas, div, fill, point, prelude::*, px, rgb, size, App, Bounds, Context, Corners, FocusHandle, FontWeight, KeyDownEvent, MouseButton, Pixels, RenderImage, TextAlign, TextRun, Window, WindowBounds, WindowOptions};
use sharecrab_linux::windows;
use std::sync::Arc;
use std::time::Instant;

struct Screen {
    test: Test,
    focus: FocusHandle,
    since: Instant,
    /// The checkerboard for this size of the screen.
    checkers: Option<(u32, u32, Arc<RenderImage>)>,
}

/// Fill the whole monitor the pointer is on (Wayland: the one the desktop chooses); arrows or clicks go
/// on, Esc closes.
pub fn open() {
    window::later(|cx| {
        cx.update(|cx| {
            // (X11 counts all monitors in one, and puts a window that fills one where it was opened. Some of
            // its window managers only listen once the window is there, and on Wayland the desktop then knows
            // the monitor.)
            let on = crate::capture::cursor_monitor();
            let bounds = Bounds { origin: point(px(on.x as f32), px(on.y as f32)), size: size(px(on.w as f32), px(on.h as f32)) };
            let options = WindowOptions { titlebar: None, window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
            let opened = cx.open_window(window::for_desktop(options), move |window, cx| {
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                window.set_window_title("Monitor test");
                window.on_next_frame(move |window, _| {
                    if windows::can() == sharecrab_linux::Can::Yes {
                        // Only now the scale is known, and the monitors are in pixels there.
                        let k = window.scale_factor();
                        window.set_bounds(Bounds { origin: bounds.origin / k, size: bounds.size / k }, None);
                    }
                    window.toggle_fullscreen();
                });
                cx.new(|_| Screen { test: Test::START, focus, since: Instant::now(), checkers: None })
            });
            cx.spawn(async move |_| {
                if let Err(e) = opened.await {
                    crate::faults::report(crate::faults::Code::Action, format!("The monitor test couldn't open: {e}."));
                }
            })
            .detach();
        })
    });
}

impl Screen {
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "escape" => return window.remove_window(),
            "left" | "up" | "pageup" | "backspace" => self.test.go(false),
            "f1" | "h" => self.test.show_help(),
            _ => self.test.go(true),
        }
        cx.notify();
    }

    /// The picture with a white and a black pixel in turn, as large as the screen.
    fn checkers(&mut self, (w, h): (u32, u32), window: &mut Window) -> Option<Arc<RenderImage>> {
        let shown = self.test.checkers();
        if let Some((.., old)) = self.checkers.take_if(|c| !shown || (c.0, c.1) != (w, h)) {
            let _ = window.drop_image(old);
        }
        if shown && self.checkers.is_none() {
            let still = std::time::Duration::ZERO;
            let picture = gpui::ImageFrame::from_bgra(w, h, monitortest::checkerboard(w, h), still).ok()?;
            self.checkers = Some((w, h, Arc::new(RenderImage::from_frames([picture]))));
        }
        self.checkers.as_ref().map(|c| c.2.clone())
    }
}

fn colour([r, g, b]: Colour) -> gpui::Rgba {
    rgb(u32::from_be_bytes([0, r, g, b]))
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.test.moves() {
            window.request_animation_frame();
        }
        let (test, k) = (self.test, window.scale_factor());
        let tick = (self.since.elapsed().as_millis() / 16) as i32;
        let all = window.viewport_size();
        let (w, h) = ((f32::from(all.width) * k).round() as i32, (f32::from(all.height) * k).round() as i32);
        let checkers = self.checkers((w as u32, h as u32), window);
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_up(MouseButton::Left, cx.listener(|view, _, _, cx| {
                view.test.go(true);
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Right, cx.listener(|view, _, _, cx| {
                view.test.go(false);
                cx.notify();
            }))
            .child(canvas(|_, _, _| (), move |_, (), window, cx| paint(test, tick, (w, h), checkers, window, cx)).size_full())
    }
}

/// Everything is counted in the screen's own pixels.
fn paint(test: Test, tick: i32, (w, h): (i32, i32), checkers: Option<Arc<RenderImage>>, window: &mut Window, cx: &mut App) {
    let k = window.scale_factor();
    let at = move |pixels: i32| px(pixels as f32 / k);
    let place = move |[x, y, w, h]: Block| Bounds { origin: point(at(x), at(y)), size: size(at(w), at(h)) };
    for (block, c) in test.blocks(w, h, tick) {
        window.paint_quad(fill(place(block), colour(c)));
    }
    if let Some(picture) = checkers {
        let whole = place([0, 0, w, h]);
        let _ = window.paint_image(whole, whole, Corners::default(), picture, 0, false);
    }
    for (top, size, says) in test.lines() {
        write(&says, (monitortest::TEXT_LEFT, top), size, FontWeight::NORMAL, [0; 3], None, at, window, cx);
    }
    if let Some(says) = test.help() {
        let ((bw, bh), (rx, ry), [under, over]) = (monitortest::HELP, monitortest::HELP_ROOM, monitortest::HELP_COLOURS);
        let (x, y) = (w / 2 - bw / 2, h / 2 - bh / 2);
        window.paint_quad(fill(place([x, y, bw, bh]), colour(under)));
        write(&says, (x + rx, y + ry), monitortest::HELP_TEXT, FontWeight::SEMIBOLD, over, Some(bw - 2 * rx), at, window, cx);
    }
}

/// Text from this place on; with a `width` it's wrapped there and in the middle.
#[allow(clippy::too_many_arguments)]
fn write(says: &str, (x, y): (i32, i32), size: i32, weight: FontWeight, c: Colour, width: Option<i32>, at: impl Fn(i32) -> Pixels, window: &mut Window, cx: &mut App) {
    let font = gpui::Font { weight, ..gpui::font(crate::icons::text_font()) };
    let run = TextRun { len: says.len(), font, color: colour(c).into(), background_color: None, underline: None, strikethrough: None };
    let (wrap, align) = (width.map(&at), if width.is_some() { TextAlign::Center } else { TextAlign::Left });
    let line = at(size * 4 / 3);
    let Ok(lines) = window.text_system().shape_text(says.to_string().into(), at(size), &[run], wrap, None) else { return };
    let mut top = at(y);
    for text in lines {
        let room = wrap.map(|w| Bounds { origin: point(at(x), top), size: gpui::size(w, line) });
        let _ = text.paint(point(at(x), top), line, align, room, window, cx);
        top += text.size(line).height;
    }
}
