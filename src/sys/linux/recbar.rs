//! The small bar shown while recording: the time, pause, stop and throw away. No desktop here keeps a
//! window out of what is captured, so it stays beside the recorded area, or on another screen. Where
//! there is no room for it, there is none.

use super::over::{self, Spot, TakesKeys};
use super::scrollui::beside;
use super::window::{drag_pin, hwnd_of, later};
use super::{capture::Plane, native, recording};
use crate::capture::Rect;
use crate::icons::geo::{self, pos2, vec2, Color32, Pos2};
use crate::icons::{icon, text_font, Brush};
use crate::overlays::recording::{text, State, AMBER, BACK, BUTTON, H, MIC_W, OFF, RED, SURE_FOR, TEXT, TEXT_SIZE, TEXT_W, TEXT_X};
use crate::scrollcap::EDGE;
use crate::settings::Action;
use crate::style::ROUND_LARGE;
use gpui::{canvas, div, point, prelude::*, px, App, AsyncApp, Bounds, Context, FontWeight, MouseButton, Pixels, Window, WindowHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static FOLLOWS: AtomicBool = AtomicBool::new(false);

/// Shows the bar as long as a recording runs or counts down.
pub fn follow() {
    if recording::state().is_none() || !over::can() || FOLLOWS.swap(true, Ordering::SeqCst) {
        return;
    }
    later(|cx| {
        cx.spawn(async |cx| {
            loop {
                show(cx).await;
                FOLLOWS.store(false, Ordering::SeqCst);
                // (The next one can have begun just now.)
                if recording::state().is_none() || FOLLOWS.swap(true, Ordering::SeqCst) {
                    return;
                }
            }
        })
        .detach();
    });
}

/// One recording.
async fn show(cx: &mut AsyncApp) {
    let Some((area, state)) = recording::state() else { return };
    let bar = if native::wants_recording_bar() { open(area, state, cx).await } else { None };
    while let Some((_, state)) = recording::state().filter(|(now, _)| *now == area) {
        if let Some(bar) = &bar {
            let _ = bar.update(cx, |bar, window, cx| bar.tell(state, window, cx));
        }
        cx.background_executor().timer(Duration::from_millis(200)).await;
    }
    if let Some(bar) = bar {
        let _ = bar.update(cx, |_, window, _| window.remove_window());
    }
}

/// Where the bar goes in the desktop's units, when it is this wide, and the area it must not cover. `k`:
/// how many units one of the window's is.
fn place(area: Rect, width: f32, k: f32) -> Option<((i32, i32), Rect)> {
    let plane = Plane::now()?;
    let screens: Vec<_> = plane.screens().collect();
    let (x, y) = (area.x + area.w / 2, area.y + area.h / 2);
    let mut order: Vec<_> = (0..screens.len()).collect();
    order.sort_by_key(|i| !screens[*i].1.contains(x, y));
    // (Over screens of different scales, each has its part of the area elsewhere than the plane says.)
    let parts = plane.parts(area);
    let mixed = parts.iter().any(|(screen, _)| screen.scale() != parts[0].0.scale());
    let (found, bar) = order.into_iter().find_map(|i| {
        let (screen, on) = screens[i];
        // How many pixels one of the desktop's units is there.
        let pixels = over::area_on(&screen.name, on, on).map_or(1.0, |units| on.w as f32 / units.w.max(1) as f32);
        let size = ((width * k * pixels).ceil() as i32, (H as f32 * k * pixels).ceil() as i32);
        let area = parts.iter().find(|(s, _)| mixed && s.name == screen.name).map_or(area, |part| part.1);
        beside(area, &[(on, size)]).map(|(_, bar)| (i, bar))
    })?;
    let from = plane.area_of(area).map_or(0, |area| area.screen);
    let on = |i: usize, r: Rect| over::area_on(&screens[i].0.name, screens[i].1, r);
    let kept = Rect { x: area.x - EDGE, y: area.y - EDGE, w: area.w + 2 * EDGE, h: area.h + 2 * EDGE };
    let (bar, kept) = (on(found, bar)?, on(from, kept)?);
    Some(((bar.x, bar.y), kept))
}

/// How wide the part with the time is: the person can have chosen a wider font.
fn time_width(state: &State, cx: &App) -> f32 {
    let fonts = cx.text_system();
    let font = fonts.resolve_font(&gpui::Font { weight: FontWeight::SEMIBOLD, ..gpui::font(text_font()) });
    let size = px(TEXT_SIZE as f32);
    let wide = |text: String| text.chars().map(|c| f32::from(fonts.advance(font, size, c).map_or(size, |a| a.width))).sum::<f32>();
    let longest = State { secs: state.limit, counting_down: false, ..*state };
    let text = wide(text(&longest, false)).max(wide(text(state, true)));
    (TEXT_W as f32).max((TEXT_X as f32 + text).ceil() + GAP)
}

/// After the time, before the first button.
const GAP: f32 = 6.0;

async fn open(area: Rect, state: State, cx: &mut AsyncApp) -> Option<WindowHandle<Bar>> {
    let time = cx.update(|cx| time_width(&state, cx));
    // (With room for the microphone, which can come later: the bar gets wider to the left.)
    let most = time + (MIC_W + 3 * BUTTON) as f32;
    let width = width(time, &state);
    let place = |k: f32| place(area, most, k).map(|((x, y), kept)| ((x + ((most - width) * k).round() as i32, y), kept));
    let (at, kept) = place(1.0)?;
    let size = gpui::size(px(width), px(H as f32));
    let made = move |_: &mut Window, cx: &mut App| cx.new(|_| Bar { state, time, first: Some(width), asked: None, kept, places: Default::default(), sure: None, placed: false, good: None, last: None });
    let opened = over::open("Sharecrab recording", Spot::At(at), TakesKeys::Never, move |_| size, cx, made).await;
    let bar = opened.inspect_err(|e| crate::applog::line(&format!("Error: the recording bar couldn't be opened: {e:#}"))).ok()?;
    let k = bar.update(cx, |_, window, _| over::units(window)).ok()?;
    // (Its scale on X11 is known only now.)
    let placed = if k == 1.0 { Some(at) } else { place(k).map(|p| p.0) };
    let _ = bar.update(cx, |bar, window, cx| {
        let Some((x, y)) = placed else { return window.remove_window() };
        if k != 1.0 {
            window.set_bounds(Bounds { origin: point(px(x as f32 / k), px(y as f32 / k)), size }, None);
        }
        bar.placed = true;
        cx.notify();
    });
    placed.map(|_| bar)
}

fn width(time: f32, state: &State) -> f32 {
    time + (if state.mic { MIC_W } else { 0 } + 3 * BUTTON) as f32
}

/// Whether a bar is so wide. (The desktop rounds, more on a small scale.)
fn is_wide(now: Bounds<Pixels>, wide: f32) -> bool {
    (now.size.width - px(wide)).abs() < px(4.0)
}

/// The place of a bar that gets so wide: its right edge stays, or its left one.
fn widened(now: Bounds<Pixels>, wide: f32, right_stays: bool) -> Bounds<Pixels> {
    let more = if right_stays { px(wide) - now.size.width } else { px(0.0) };
    Bounds { origin: point(now.origin.x - more, now.origin.y), size: gpui::size(px(wide), now.size.height) }
}

struct Bar {
    state: State,
    /// The width of the part with the time.
    time: f32,
    /// How wide it was made at first, until the desktop has given it that size: its bounds are older ones till then.
    first: Option<f32>,
    /// What the desktop was asked for last. It can have the place already, and the width only later.
    asked: Option<Bounds<Pixels>>,
    /// What it must not cover, in the desktop's units.
    kept: Rect,
    places: over::Places,
    /// The bin was pressed once (when): pressing it again throws the recording away.
    sure: Option<Instant>,
    /// It's where it belongs, and can be seen.
    placed: bool,
    /// Where it was the last time, and where it last covered nothing.
    last: Option<Bounds<Pixels>>,
    good: Option<Bounds<Pixels>>,
}

impl Bar {
    /// New time or state: drawn again only when it looks different.
    fn tell(&mut self, state: State, window: &mut Window, cx: &mut Context<Self>) {
        let sure = self.sure;
        self.sure = self.sure.filter(|at| at.elapsed().as_secs() < SURE_FOR);
        let before = std::mem::replace(&mut self.state, state);
        let wide = width(self.time, &state);
        let now = window.bounds();
        self.first = self.first.filter(|first| !is_wide(now, *first));
        // (Also when it lost its width while it was dragged.)
        if self.first.is_none() && !is_wide(now, wide) {
            // Its buttons stay under the pointer.
            let from = self.asked.filter(|asked| asked.origin == now.origin).unwrap_or(now);
            self.ask(if is_wide(from, wide) { from } else { widened(from, wide, true) }, window);
        }
        if before != state || self.sure != sure {
            cx.notify();
        }
        self.keep_off(window, cx);
    }

    fn ask(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        self.asked = Some(bounds);
        window.set_bounds(bounds, None);
    }

    /// Left over the recorded area, it goes back: it would be in the recording.
    fn keep_off(&mut self, window: &mut Window, cx: &App) {
        let now = window.bounds();
        let rests = self.last.replace(now) == Some(now);
        if self.good == Some(now) {
            return;
        }
        let Some((x, y)) = self.places.of(window, cx) else { return };
        let k = over::units(window);
        let own = Rect { x, y, w: (f32::from(now.size.width) * k).ceil() as i32, h: (f32::from(now.size.height) * k).ceil() as i32 };
        if own.intersect(&self.kept).is_none() {
            self.good = Some(now);
        } else if let Some(good) = self.good.filter(|_| rests) {
            // (It can have another width now. That goes to the side where the recorded area isn't.)
            let middle = own.x as f32 + f32::from(good.center().x - now.origin.x) * k;
            let left_of_it = middle < self.kept.x as f32 + self.kept.w as f32 / 2.0;
            self.ask(widened(good, width(self.time, &self.state), left_of_it), window);
        }
    }

    fn press(&mut self, button: usize, cx: &mut Context<Self>) {
        match button {
            0 if !self.state.counting_down => native::run(Action::PauseRecording, false),
            1 => native::run(Action::StopRecording, false),
            2 if self.sure.take().is_some() || self.state.counting_down => native::run(Action::AbortRecording, false),
            2 => self.sure = Some(Instant::now()),
            _ => {}
        }
        cx.notify();
    }
}

fn colour([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Pause or go on, stop, throw away.
fn sign(button: usize, state: &State, sure: bool, middle: Pos2, brush: &mut Brush) {
    let block = |x: f32, y: f32, w: f32, h: f32| geo::Rect::from_min_size(middle + vec2(x, y), vec2(w, h));
    match button {
        0 => {
            let c = colour(if state.counting_down { OFF } else { TEXT });
            if state.paused {
                brush.poly(&[middle + vec2(-5.0, -6.0), middle + vec2(7.0, 0.0), middle + vec2(-5.0, 6.0)], c);
            } else {
                brush.fill(block(-5.0, -6.0, 4.0, 12.0), 0.0, c);
                brush.fill(block(1.0, -6.0, 4.0, 12.0), 0.0, c);
            }
        }
        1 => brush.fill(block(-5.0, -5.0, 10.0, 10.0), 0.0, colour(RED)),
        _ => {
            let c = colour(if sure { AMBER } else { TEXT });
            brush.line(middle + vec2(-5.0, -5.0), middle + vec2(5.0, 5.0), 1.7, c);
            brush.line(middle + vec2(5.0, -5.0), middle + vec2(-5.0, 5.0), 1.7, c);
        }
    }
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.placed {
            return div();
        }
        let (hwnd, state, sure) = (hwnd_of(window), self.state, self.sure.is_some());
        let dot = colour(if state.paused || state.counting_down { AMBER } else { RED });
        let dot = canvas(|_, _, _| (), move |b, (), window, cx| Brush { window, cx }.dot(pos2(b.origin.x.into(), 0.0) + vec2(16.0, geo::Rect::from(b).center().y), 5.0, dot));
        let time = div()
            .id("time")
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .h_full()
            .w(px(self.time))
            .pl(px(TEXT_X as f32))
            .whitespace_nowrap()
            .child(dot.absolute().inset_0())
            .child(text(&state, sure));
        let buttons = (0..3).map(|i| {
            let shape = canvas(|_, _, _| (), move |b, (), window, cx| sign(i, &state, sure, geo::Rect::from(b).center(), &mut Brush { window, cx }));
            div().id(i).flex_none().w(px(BUTTON as f32)).h_full().child(shape.size_full()).on_click(cx.listener(move |bar, _, _, cx| bar.press(i, cx)))
        });
        // The time part drags the bar.
        let grip = div()
            .id("grip")
            .flex()
            .flex_none()
            .items_center()
            .h_full()
            .on_mouse_down(MouseButton::Left, move |_, _, _| drag_pin(hwnd))
            .child(time)
            .children(state.mic.then(|| div().flex_none().w(px(MIC_W as f32)).child(icon("\u{E720}", TEXT_SIZE as f32, colour(TEXT)))));
        div()
            .size_full()
            .flex()
            .overflow_hidden()
            .bg(colour(BACK))
            .rounded(px(ROUND_LARGE))
            .font_family(text_font())
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(TEXT_SIZE as f32))
            .text_color(colour(TEXT))
            .child(grip)
            .children(buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the microphone the bar gets wider, and it can still have the size of a new window then.
    #[test]
    fn a_bar_keeps_the_edge_it_is_to_keep() {
        let bar = |x: f32, w: f32| Bounds { origin: point(px(x), px(708.)), size: gpui::size(px(w), px(36.)) };
        assert!(!is_wide(bar(0., 8.), 226.) && is_wide(bar(0., 226.4), 226.));
        assert_eq!(widened(bar(587., 226.), 244., true), bar(569., 244.));
        assert_eq!(widened(bar(569., 244.), 226., true), bar(587., 226.));
        assert_eq!(widened(bar(587., 226.), 244., false), bar(587., 244.));
    }
}
