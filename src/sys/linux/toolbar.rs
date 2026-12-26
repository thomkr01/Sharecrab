//! The actions toolbar: a small bar of buttons over all windows. It never takes the keys.

use super::over::{self, Spot, TakesKeys};
use super::window::{hwnd_of, later};
use crate::icons::geo::{pos2, vec2, Color32, Rect};
use crate::icons::{text_font, Brush};
use crate::locks::Mutex;
use crate::overlays::{BUTTON, GRIP};
use crate::settings::Action;
use crate::style::ROUND_LARGE;
use gpui::{canvas, div, prelude::*, px, Context, MouseButton, Window};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::PoisonError;

/// The same in every theme, as over any program.
const BACK: Color32 = Color32::from_rgb(0x26, 0x26, 0x28);
const LIT: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x3E);
const DOTS: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);
const ICON: Color32 = Color32::from_rgb(0xEE, 0xEE, 0xEE);
/// An icon's.
const SIZE: f32 = 18.0;
/// Under the top of the screen, when it wasn't moved yet.
const DOWN: f32 = 40.0;

/// Its window, once it's there, and its place in the desktop's units.
struct Shown {
    hwnd: Option<isize>,
    /// Which opening it is from: it can be closed and opened again before the window is there.
    opening: u32,
    at: Option<(i32, i32)>,
    /// The person moves it. Else it can stand elsewhere, as when the screen of its place isn't connected:
    /// the place stays for when that is back.
    moves: bool,
}

static BAR: Mutex<Option<Shown>> = Mutex::new(None);
static OPENINGS: AtomicU32 = AtomicU32::new(0);

fn bar() -> std::sync::MutexGuard<'static, Option<Shown>> {
    BAR.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn toolbar_open() -> bool {
    bar().is_some()
}

/// The toolbar's place (to remember it). None: it's closed, or has none yet.
pub fn toolbar_place() -> Option<(i32, i32)> {
    bar().as_ref().and_then(|b| b.at)
}

/// Show the toolbar with these actions at (x, y), or close it when it's open.
pub fn toggle_toolbar(actions: Vec<Action>, at: Option<(i32, i32)>) {
    let mut bar = bar();
    if let Some(open) = bar.take() {
        if let Some(hwnd) = open.hwnd {
            super::window::hide(hwnd);
        }
        return;
    }
    let opening = OPENINGS.fetch_add(1, Ordering::Relaxed);
    *bar = Some(Shown { hwnd: None, opening, at, moves: false });
    let actions: Vec<_> = actions.into_iter().filter(|a| super::offers(*a)).collect();
    later(move |cx| {
        cx.spawn(async move |cx| {
            let size = gpui::size(px((GRIP + actions.len() as i32 * BUTTON) as f32), px(BUTTON as f32));
            let spot = at.map_or(Spot::Down(|_, k| DOWN * k), Spot::At);
            let opened = over::open("Sharecrab actions", spot, TakesKeys::Never, move |_| size, cx, move |window, cx| {
                cx.new(|cx| {
                    let hwnd = hwnd_of(window);
                    cx.on_release(move |_, _| {
                        let mut bar = self::bar();
                        if bar.as_ref().is_some_and(|b| b.hwnd == Some(hwnd)) {
                            *bar = None;
                        }
                    })
                    .detach();
                    cx.observe_window_bounds(window, |toolbar: &mut Toolbar, window, cx| toolbar.keep_place(window, cx)).detach();
                    Toolbar { actions, places: Default::default() }
                })
            })
            .await;
            let hwnd = match opened {
                Ok(w) => w.update(cx, |_, window, _| hwnd_of(window)).ok(),
                Err(e) => {
                    crate::faults::report_as(crate::faults::Code::Action, "The toolbar couldn't be opened.", format!("{e:#}"));
                    None
                }
            };
            let mut bar = self::bar();
            let own = bar.as_mut().filter(|b| b.opening == opening);
            match (own, hwnd) {
                (Some(shown), Some(_)) => shown.hwnd = hwnd,
                (Some(_), None) => *bar = None,
                // Closed again meanwhile.
                (None, Some(hwnd)) => super::window::hide(hwnd),
                (None, None) => {}
            }
        })
        .detach();
    });
}

fn moves(on: bool) {
    if let Some(shown) = bar().as_mut() {
        shown.moves = on;
    }
}

struct Toolbar {
    actions: Vec<Action>,
    places: over::Places,
}

impl Toolbar {
    fn keep_place(&mut self, window: &Window, cx: &gpui::App) {
        if let Some(at) = self.places.of(window, cx) {
            if let Some(shown) = bar().as_mut().filter(|b| b.moves) {
                shown.at = Some(at);
            }
        }
    }
}

impl Render for Toolbar {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let hwnd = hwnd_of(window);
        let grip = canvas(
            |_, _, _| (),
            |b, (), window, cx| {
                let middle = Rect::from(b).center();
                let mut brush = Brush { window, cx };
                for y in [-6.0, 0.0, 6.0] {
                    brush.fill(Rect::from_min_size(pos2(5.0, middle.y + y - 1.0), vec2(3.0, 3.0)), 0.0, DOTS);
                }
            },
        );
        let grip = div()
            .id("grip")
            .flex_none()
            .w(px(GRIP as f32))
            .h_full()
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                moves(true);
                super::window::drag_pin(hwnd);
            })
            .child(grip.size_full());
        let buttons = self.actions.iter().enumerate().map(|(i, a)| {
            let a = *a;
            div()
                .id(i)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(BUTTON as f32))
                .hover(|d| d.bg(LIT))
                .on_click(move |_, _, _| crate::native::run(a, false))
                .child(crate::icons::icon(a.info().icon, SIZE, ICON))
        });
        div()
            .size_full()
            .flex()
            .overflow_hidden()
            .bg(BACK)
            .rounded(px(ROUND_LARGE))
            .font_family(text_font())
            // (The end of a move isn't told on every desktop.)
            .on_mouse_move(|e, _, _| {
                if e.pressed_button.is_none() {
                    moves(false);
                }
            })
            // Closed as by its hotkey: it stays closed at the next start.
            .on_mouse_up(MouseButton::Right, |_, _, _| crate::native::run(Action::ActionsToolbar, false))
            .child(grip)
            .children(buttons)
    }
}
