//! A menu at the pointer, over whatever is on the screen. X11 tells where the pointer is, and the menu is
//! a small window there. Wayland tells it only to a window under the pointer: a see-through one covers
//! each screen, and the menu is drawn in the one that hears of the pointer.

use super::over;
use super::window::{for_desktop, pressed_outside, take_keys, Keys};
use crate::icons::{pal, row, text_font, MENU_LINE};
use crate::locks::Mutex;
use crate::style::{ROUND, ROUND_SMALL, SPACE_M, SPACE_S, SPACE_XS};
use gpui::{canvas, div, point, prelude::*, px, AnyWindowHandle, App, AsyncApp, Bounds, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, Pixels, Point, SharedString, Size, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions};
use sharecrab_linux::screens;
use std::sync::PoisonError;
use std::time::Duration;

type Told = async_channel::Sender<Option<usize>>;

/// The menu that is open.
static OPEN: Mutex<Option<Told>> = Mutex::new(None);

/// Closes the menu that is open, if there is one, as Esc does. From any thread.
pub fn call_off() {
    if let Some(open) = OPEN.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        let _ = open.try_send(None);
    }
}

/// Both ends of what a menu tells when it closes.
pub struct Soon(Told, async_channel::Receiver<Option<usize>>);

/// A menu comes up for `choose` as soon as the window thread is ready. `call_off` closes it from now on.
pub fn soon() -> Soon {
    let (told, chosen) = async_channel::bounded(1);
    *OPEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(told.clone());
    Soon(told, chosen)
}

/// How long to wait for the pointer: it can be hidden, or there is none.
const NO_POINTER: Duration = Duration::from_millis(400);
/// How long a window manager may take to give the keyboard to a window that was clicked.
const CLICKED: Duration = Duration::from_millis(100);

/// What the windows of one menu share: there is one on each screen.
#[derive(Default)]
struct Common {
    lit: Option<usize>,
    /// One of them shows the menu.
    shown: bool,
}

/// A line of a menu, with the keys that do the same on its right.
#[derive(Clone, Default)]
pub struct Line {
    pub text: SharedString,
    pub keys: SharedString,
    /// For a switch: whether it's on.
    pub on: Option<bool>,
}

impl Line {
    /// A line drawn between the others.
    pub const GAP: Line = Line { text: SharedString::new_static(""), keys: SharedString::new_static(""), on: None };

    fn is_gap(&self) -> bool {
        self.text.is_empty()
    }

    fn height(&self) -> f32 {
        if self.is_gap() { GAP } else { MENU_LINE }
    }
}

/// The keys come after a tab.
impl From<&'static str> for Line {
    fn from(line: &'static str) -> Line {
        let (text, keys) = line.split_once('\t').unwrap_or((line, ""));
        Line { text: text.into(), keys: keys.into(), on: None }
    }
}

struct Menu {
    lines: Vec<Line>,
    /// Its upper left corner in the window. None: the menu isn't in this one.
    at: Option<Point<Pixels>>,
    common: Entity<Common>,
    size: Size<Pixels>,
    /// The window is no bigger than the menu.
    fits: bool,
    told: Told,
    focus: FocusHandle,
    /// Looks for clicks elsewhere, until the menu goes.
    _clicks: Option<gpui::Task<()>>,
    /// The window that had the keyboard before gets it back when the menu goes.
    _keys: Option<Keys>,
}

const GAP: f32 = 2.0 * SPACE_XS + 1.0;

/// The room for a tick, in a menu with a switch, and the least between a text and its keys.
const TICK: f32 = 20.0;
const KEYS: f32 = 24.0;

fn size_of(lines: &[Line], cx: &App) -> Size<Pixels> {
    let texts = cx.text_system();
    let font = texts.resolve_font(&gpui::font(text_font()));
    let letter = |c| texts.advance(font, px(crate::icons::BODY), c).map_or(0.0, |a| a.width.into());
    let wide = |t: &str| t.chars().map(letter).sum::<f32>();
    let widest = |of: fn(&Line) -> &SharedString| lines.iter().map(|l| wide(of(l))).fold(0.0, f32::max);
    let (texts, keys) = (widest(|l| &l.text), widest(|l| &l.keys));
    let tick = if lines.iter().any(|l| l.on.is_some()) { TICK } else { 0.0 };
    let widest = tick + texts + if keys > 0.0 { KEYS + keys } else { 0.0 };
    let around = 2.0 * (SPACE_S + 1.0);
    let wide = (widest + 2.0 * SPACE_M).ceil().max(150.0);
    gpui::size(px(wide + around), px(lines.iter().map(Line::height).sum::<f32>() + around))
}

/// Shows these lines and waits for the person. The number of the chosen one, or None. `at`: where the
/// menu goes instead of to the pointer, in the desktop's units.
pub async fn choose(lines: Vec<Line>, at: Option<(i32, i32)>, Soon(told, chosen): Soon, cx: &mut AsyncApp) -> Option<usize> {
    chosen_in(lines, at, told, chosen, cx).await
}

/// The same at the pointer for one of Sharecrab's own windows: when that closes, its menu goes too.
pub async fn choose_for<T: 'static>(owner: &WeakEntity<T>, lines: Vec<Line>, cx: &mut AsyncApp) -> Option<usize> {
    let (told, chosen) = async_channel::bounded(1);
    let gone = told.clone();
    let _until_then = owner.update(cx, |_, cx| {
        cx.on_release(move |_, _| {
            let _ = gone.try_send(None);
        })
    });
    chosen_in(lines, None, told, chosen, cx).await
}

async fn chosen_in(lines: Vec<Line>, at: Option<(i32, i32)>, told: Told, chosen: async_channel::Receiver<Option<usize>>, cx: &mut AsyncApp) -> Option<usize> {
    *OPEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(told.clone());
    let mut windows = Vec::new();
    let opened = if over::on_x11() { at_pointer(lines, at, told, &mut windows, cx).await } else { over_each_screen(lines, told, &mut windows, cx).await };
    let chosen = match opened {
        Ok(_) => chosen.recv().await.ok().flatten(),
        Err(e) => {
            crate::applog::line(&format!("Error: the menu couldn't be opened: {e:#}"));
            None
        }
    };
    // (Also those before an error: they cover whole screens.)
    for window in windows {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
    chosen
}

async fn open(lines: Vec<Line>, told: Told, common: Entity<Common>, options: WindowOptions, at: Option<Point<Pixels>>, cx: &mut AsyncApp) -> gpui::Result<gpui::WindowHandle<Menu>> {
    let options = WindowOptions { window_background: WindowBackgroundAppearance::Transparent, titlebar: None, is_resizable: false, is_minimizable: false, ..options };
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            sharecrab_picker::feel_pointer(window);
            // (The window went with its screen.)
            cx.on_release(|menu: &mut Menu, _| {
                let _ = menu.told.try_send(None);
            })
            .detach();
            cx.observe(&common, |_, _, cx| cx.notify()).detach();
            Menu { size: size_of(&lines, cx), lines, at, common, fits: at.is_some(), told, focus, _clicks: None, _keys: None }
        })
    })
    .await
}

async fn at_pointer(lines: Vec<Line>, at: Option<(i32, i32)>, told: Told, windows: &mut Vec<AnyWindowHandle>, cx: &mut AsyncApp) -> gpui::Result<()> {
    let options = for_desktop(WindowOptions { kind: WindowKind::PopUp, ..Default::default() });
    let common = cx.new(|_| Common::default());
    let window = open(lines, told, common, options, Some(Point::default()), cx).await?;
    windows.push(window.into());
    let size = window.read_with(cx, |menu, _| menu.size)?;
    let (x, y) = at.map_or_else(sharecrab_linux::windows::pointer, Ok)?;
    over::put(window.into(), Some((x, y)), move |_| size, cx, |screen, size, k| {
        // On the screen, also when the pointer is near its right or lower edge.
        let s = &screen.place;
        let most = ((s.x + s.width as i32) as f32 - f32::from(size.width) * k, (s.y + s.height as i32) as f32 - f32::from(size.height) * k);
        ((x as f32).min(most.0), (y as f32).min(most.1))
    })
    .await?;
    window.update(cx, |menu, window, cx| {
        take_keys(&mut menu._keys, window);
        // A click anywhere else takes the keys, and the menu goes. (Not before it had them: X11 can
        // report them as lost while they are still on their way.)
        let mut had_keys = false;
        cx.observe_window_activation(window, move |menu, window, _| {
            if window.is_window_active() {
                had_keys = true;
            } else if had_keys {
                let _ = menu.told.try_send(None);
            }
        })
        .detach();
        // Nor does a click on a desktop that no program draws take the keys.
        let (place, scale) = (window.bounds(), window.scale_factor());
        let place = Bounds { size, ..place };
        menu._clicks = Some(cx.spawn(async move |menu, cx| {
            if pressed_outside(place, scale).await {
                // A window that was clicked takes the keys first, and with them the menu goes. X11 gives them
                // to nobody who asked before the menu was gone.
                cx.background_executor().timer(CLICKED).await;
                let _ = menu.update(cx, |menu, _| menu.told.try_send(None));
            }
        }));
    })
}

async fn over_each_screen(lines: Vec<Line>, told: Told, windows: &mut Vec<AnyWindowHandle>, cx: &mut AsyncApp) -> gpui::Result<()> {
    use gpui::layer_shell::{Anchor, KeyboardInteractivity, LayerShellOptions};
    let screens = screens::list()?;
    let common = cx.new(|_| Common::default());
    let mut first = None;
    for screen in &screens {
        let display = cx.update(|cx| sharecrab_picker::display_of(screen, cx))?;
        let layer = LayerShellOptions { namespace: "sharecrab-menu".into(), anchor: Anchor::all(), exclusive_zone: Some(px(-1.0)), keyboard_interactivity: KeyboardInteractivity::Exclusive, ..Default::default() };
        let options = WindowOptions { kind: WindowKind::LayerShell(layer), window_bounds: Some(WindowBounds::Windowed(Bounds::default())), display_id: Some(display), ..Default::default() };
        let window = open(lines.clone(), told.clone(), common.clone(), options, None, cx).await?;
        windows.push(window.into());
        first.get_or_insert(window);
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(NO_POINTER).await;
        if let Some(first) = first {
            let _ = first.update(cx, |menu, window, cx| {
                let (all, own) = (window.viewport_size(), menu.size);
                menu.show(point((all.width - own.width) / 2.0, (all.height - own.height) / 2.0), window, cx);
            });
        }
    })
    .detach();
    Ok(())
}

impl Menu {
    /// The pointer is here. The menu stays where it was first, also when the pointer goes to another screen.
    fn show(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        if !self.common.read(cx).shown {
            let room = window.viewport_size();
            let within = |at: Pixels, room: Pixels, own: Pixels| at.min(room - own).max(px(0.0)).round();
            self.at = Some(point(within(at.x, room.width, self.size.width), within(at.y, room.height, self.size.height)));
            self.common.update(cx, |common, cx| {
                common.shown = true;
                cx.notify();
            });
        }
    }

    fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let count = self.lines.len();
        let next = |from: usize, step: usize| (1..=count).map(|n| (from + n * step) % count).find(|i| !self.lines[*i].is_gap());
        let lit = self.common.read(cx).lit;
        match e.keystroke.key.as_str() {
            "escape" => self.done(None),
            "enter" | "space" if lit.is_some() && !e.is_held => self.done(lit),
            "down" => self.light(next(lit.unwrap_or(count - 1), 1), cx),
            "up" => self.light(next(lit.unwrap_or(0), count - 1), cx),
            _ => {}
        }
    }

    fn light(&self, line: Option<usize>, cx: &mut Context<Self>) {
        self.common.update(cx, |common, cx| {
            if common.lit != line {
                common.lit = line;
                cx.notify();
            }
        });
    }

    fn done(&self, chosen: Option<usize>) {
        let _ = self.told.try_send(chosen);
    }

    fn line(&self, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = pal();
        let line = self.lines[i].clone();
        if line.is_gap() {
            return div().flex_none().h(px(1.0)).my(px(SPACE_XS)).bg(p.button_hover).into_any_element();
        }
        row()
            .id(i)
            .flex_none()
            .h(px(MENU_LINE))
            .px(px(SPACE_M))
            .rounded(px(ROUND_SMALL))
            .whitespace_nowrap()
            .cursor_pointer()
            .when(self.common.read(cx).lit == Some(i), |d| d.bg(p.button))
            // The pointer and the keys light the same line.
            .on_mouse_move(cx.listener(move |menu, _, _, cx| menu.light(Some(i), cx)))
            .on_click(cx.listener(move |menu, _, _, _| menu.done(Some(i))))
            .when(self.lines.iter().any(|l| l.on.is_some()), |d| {
                let tick = (line.on == Some(true)).then(|| crate::icons::icon("✔", 12.0, p.accent));
                d.child(div().flex_none().w(px(TICK)).children(tick))
            })
            .child(line.text)
            .when(!line.keys.is_empty(), |d| d.child(div().flex_1()).child(div().text_color(p.weak).child(line.keys)))
            .into_any_element()
    }
}

impl Render for Menu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        let lines: Vec<_> = (0..self.lines.len()).map(|i| self.line(i, cx)).collect();
        let menu = self.at.map(|at| {
            div()
                .absolute()
                .left(at.x)
                .top(at.y)
                .w(self.size.width)
                .h(self.size.height)
                .occlude()
                .flex()
                .flex_col()
                .p(px(SPACE_S))
                .bg(p.window)
                .border_1()
                .border_color(p.button_hover)
                // (A window on X11 can have no see-through corners everywhere.)
                .when(!self.fits, |d| d.rounded(px(ROUND)))
                .text_color(p.text)
                .children(lines)
        });
        let elsewhere = |button| (button, cx.listener(|menu: &mut Self, _: &gpui::MouseDownEvent, _, _| menu.done(None)));
        let ((left, on_left), (right, on_right)) = (elsewhere(MouseButton::Left), elsewhere(MouseButton::Right));
        let this = cx.entity().downgrade();
        div()
            .size_full()
            .font_family(text_font())
            .text_size(px(crate::icons::BODY))
            .line_height(px(18.0))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|menu, e, _, cx| menu.key(e, cx)))
            .on_mouse_down(left, on_left)
            .on_mouse_down(right, on_right)
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        window.on_mouse_event(move |e: &gpui::MouseMoveEvent, _, window, cx| {
                            let _ = this.update(cx, |menu, cx| menu.show(e.position, window, cx));
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .children(menu)
    }
}
