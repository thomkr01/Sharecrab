//! What Sharecrab does with its own windows beyond GPUI. A window here can't be hidden and shown
//! again: the main one is closed, which also lets the graphics card go, and opened anew around the
//! same `App`. Where a window comes up is the desktop's choice.

use crate::capture::Rect;
use crate::icons::pal;
use crate::sys::under::Under;
use crate::titlebar::{button, title_bar, Bar, Button};
use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{div, point, prelude::*, px, size, AnyElement, AnyWindowHandle, App, AsyncApp, Bounds, CursorStyle, Decorations, Div, MouseButton, Pixels, Point, ResizeEdge, Size, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions};
use raw_window_handle::RawWindowHandle;
pub use sharecrab_linux::windows::Keyboard as Keys;
use sharecrab_linux::windows::{self, Presses};
use sharecrab_linux::Place;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

/// The main window, whether it's open or not.
pub const MAIN: isize = 1;

type Job = Box<dyn FnOnce(&mut AsyncApp) + Send>;

/// What other threads, and code in the middle of something, ask of the windows.
static JOBS: LazyLock<(async_channel::Sender<Job>, async_channel::Receiver<Job>)> = LazyLock::new(async_channel::unbounded);
static MAIN_OPEN: AtomicBool = AtomicBool::new(false);
/// It's open, but the person went to another window, or to another workspace.
static MAIN_AWAY: AtomicBool = AtomicBool::new(false);
/// It's open, but the desktop says that no part of it is on a screen.
static MAIN_HIDDEN: AtomicBool = AtomicBool::new(false);
/// The main window is being opened: the graphics can take a moment.
static OPENING: AtomicBool = AtomicBool::new(false);

type Closing = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

/// Opens the main window.
type Open = Box<dyn Fn(Option<WindowBounds>, &mut AsyncApp)>;

thread_local! {
    /// A title bar is pressed. (What is dragged from elsewhere can come over it too.)
    static BAR_HELD: Cell<bool> = const { Cell::new(false) };
    static MAIN_WINDOW: RefCell<Option<Open>> = const { RefCell::new(None) };
    static MAIN_HANDLE: Cell<Option<AnyWindowHandle>> = const { Cell::new(None) };
    /// Where the main window is, or was when it closed.
    static MAIN_PLACE: Cell<Option<WindowBounds>> = const { Cell::new(None) };
    /// The shutter that it opens under, until that is gone.
    static UNDER_NOW: Cell<Option<Under>> = const { Cell::new(None) };
    /// What each window does about its close button, for the title bar that Sharecrab draws.
    static CLOSING: RefCell<HashMap<isize, Closing>> = RefCell::new(HashMap::new());
}

/// Do this on the windows' thread, once nothing of the app is in use.
pub fn later(job: impl FnOnce(&mut AsyncApp) + Send + 'static) {
    let _ = JOBS.0.try_send(Box::new(job));
}

/// Start doing what is asked with `later`.
pub fn start(cx: &mut App) {
    cx.on_window_closed(|_, id| {
        let hwnd = id.as_u64() as isize;
        super::leaving::let_go(hwnd);
        CLOSING.with_borrow_mut(|c| c.remove(&hwnd));
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(job) = JOBS.1.recv().await {
            job(cx);
        }
    })
    .detach();
}

/// Keep how the main window is opened. `opened` makes its contents, each time again.
pub fn keep_main<V: Render>(options: impl Fn(&mut App) -> WindowOptions + 'static, opened: impl Fn(&mut Window, &mut App) -> gpui::Entity<V> + Clone + 'static) {
    let options = Rc::new(options);
    let open = move |bounds: Option<WindowBounds>, cx: &mut AsyncApp| {
        let (opened, options) = (opened.clone(), options.clone());
        cx.spawn(async move |cx| {
            let mut options = cx.update(|cx| {
                let mut options = for_desktop(options(cx));
                let bounds = bounds.or(options.window_bounds);
                options.window_bounds = bounds.map(|b| match b {
                    WindowBounds::Maximized(b) => WindowBounds::Maximized(placed(b, cx)),
                    b => WindowBounds::Windowed(placed(b.get_bounds(), cx)),
                });
                options
            });
            under_shutter(&mut options, cx).await;
            let made = cx.update(|cx| {
                cx.open_window(options, move |window, cx| {
                    MAIN_HANDLE.set(Some(window.window_handle()));
                    MAIN_OPEN.store(true, Ordering::SeqCst);
                    MAIN_AWAY.store(false, Ordering::SeqCst);
                    MAIN_HIDDEN.store(false, Ordering::SeqCst);
                    MAIN_PLACE.set(Some(window.window_bounds()));
                    let view = opened(window, cx);
                    view.update(cx, |_, cx| {
                        cx.observe_window_bounds(window, |_, window, _| MAIN_PLACE.set(Some(window.window_bounds()))).detach();
                        cx.observe_window_activation(window, |_, window, _| MAIN_AWAY.store(!window.is_window_active(), Ordering::SeqCst)).detach();
                        cx.observe_window_visibility(window, |_, now, _, cx| {
                            MAIN_HIDDEN.store(!now.is_visible(), Ordering::SeqCst);
                            // (What goes on only while it's seen begins again with a drawing.)
                            cx.notify();
                        })
                        .detach();
                    });
                    view
                })
            });
            let made = made.await;
            OPENING.store(false, Ordering::SeqCst);
            match made {
                Ok(window) => {
                    // (The second call comes only when its first picture is drawn.)
                    let _ = window.update(cx, |_, window, _| {
                        window.activate_window();
                        window.on_next_frame(|window, _| window.on_next_frame(|_, cx| is_drawn(cx)));
                    });
                }
                Err(e) => {
                    not_opened(&e, cx).await;
                    cx.update(|cx| cx.quit());
                }
            }
        })
        .detach();
    };
    MAIN_WINDOW.set(Some(Box::new(open)));
}

/// Where a window that was there opens again: on X11 at its place, if that is still on a screen. A Wayland
/// desktop never lets a window choose.
fn placed(was: Bounds<Pixels>, cx: &App) -> Bounds<Pixels> {
    if super::over::knows_pointer() && cx.displays().iter().any(|screen| screen.bounds().contains(&was.center())) {
        return Bounds { size: most(was.size, Some(was.center()), cx), ..was };
    }
    middle(was.size, cx)
}

/// The shutter that the main window is under.
pub fn under() -> Option<Under> {
    UNDER_NOW.get()
}

/// The main window opens under this shutter, in the place that it says.
pub fn open_under(under: Under) {
    let [x, y, w, h] = under.at.map(|v| v as f32);
    open_at(&[x, y, w, h, f32::from(under.full)]);
    UNDER_NOW.set(Some(under));
}

/// The main window stays back until the shutter covers its place, if it comes through one.
async fn under_shutter(options: &mut WindowOptions, cx: &mut AsyncApp) {
    let Some(place) = options.window_bounds.as_ref().map(told) else { return };
    if UNDER_NOW.get().is_none() {
        let started = crate::faults::background(cx.background_executor(), crate::faults::Code::Background, move || super::shutter::beside(place)).await;
        UNDER_NOW.set(started.flatten());
    }
    let Some(under) = UNDER_NOW.get() else { return };
    let since = std::time::Instant::now();
    while !under.may_show(since) {
        cx.background_executor().timer(Duration::from_millis(5)).await;
    }
}

/// The main window has its first picture: the shutter may open. The desktop's questions come after it.
fn is_drawn(cx: &mut App) {
    let Some(under) = UNDER_NOW.get() else { return ask_the_desktop() };
    crate::updates::only_setup(&under.name());
    cx.spawn(async move |cx| {
        let since = std::time::Instant::now();
        while under.goes_on() && since.elapsed() < SHUTTER_TAKES {
            cx.background_executor().timer(Duration::from_millis(50)).await;
        }
        UNDER_NOW.set(None);
        ask_the_desktop();
        cx.update(|cx| cx.refresh_windows());
    })
    .detach();
}

/// Longer than any shutter plays.
const SHUTTER_TAKES: Duration = Duration::from_secs(15);

/// A window couldn't be opened, and the program ends without it. There is nothing to say that in but the desktop's
/// messages, and the terminal it was started from.
pub async fn not_opened(why: &impl std::fmt::Display, cx: &AsyncApp) {
    crate::faults::log(crate::faults::Code::Program, format!("the window couldn't be opened: {why}"));
    let says = "The window couldn't be opened, as this system can't draw it. Install your system's Mesa drivers for Vulkan and OpenGL. They also work without a graphics card.";
    let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("{}: {says}\n", crate::APP_NAME));
    super::native::failure(says);
    // (The message goes out from a thread of its own.)
    cx.background_executor().timer(Duration::from_secs(1)).await;
    // An update that watches this start puts the version from before back.
    if std::env::args_os().any(|a| a == "--after-update") {
        std::process::exit(1);
    }
}

/// After an update in the tray: a window with its graphics is made and closed in one go, before the
/// desktop shows it. Without this, a version that can't open one would only be noticed later.
pub async fn try_one(cx: &mut AsyncApp) {
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1.), px(1.)));
    // (An X11 desktop doesn't list this kind. On Wayland a window is only seen once it has a picture.)
    let options = WindowOptions { titlebar: None, focus: false, kind: WindowKind::PopUp, window_bounds: Some(WindowBounds::Windowed(bounds)), window_background: WindowBackgroundAppearance::Transparent, ..Default::default() };
    let made = cx.update(|cx| {
        cx.open_window(options, |window, cx| {
            window.defer(cx, |window, _| window.remove_window());
            cx.new(|_| gpui::Empty)
        })
    });
    if let Err(e) = made.await {
        not_opened(&e, cx).await;
    }
}

/// Where the main window is: x, y, width, height, and 1 when maximised. Where it can't choose its
/// place, also the four numbers of its place on the screen, if the desktop tells them.
pub fn main_place() -> Option<Vec<f32>> {
    let mut place = told(&MAIN_PLACE.get()?).to_vec();
    if !super::over::knows_pointer() {
        // (The update's card grows to there.)
        let own = |w: &sharecrab_linux::Seen| w.process == Some(std::process::id()) && w.title == crate::APP_NAME;
        let seen = sharecrab_linux::around::windows().ok().and_then(|all| all.into_iter().find(own));
        place.extend(seen.map(|w| super::over::in_our_units(w.place)).into_iter().flat_map(|p| [p.x as f32, p.y as f32, p.width as f32, p.height as f32]));
    }
    Some(place)
}

fn told(place: &WindowBounds) -> [f32; 5] {
    let at = place.get_bounds();
    let full = matches!(place, WindowBounds::Maximized(_));
    [at.origin.x.into(), at.origin.y.into(), at.size.width.into(), at.size.height.into(), f32::from(full)]
}

/// The main window opens in the size that `main_place` found, and on X11 in its place.
pub fn open_at(at: &[f32]) {
    let bounds = Bounds::new(point(px(at[0]), px(at[1])), size(px(at[2]), px(at[3])));
    MAIN_PLACE.set(Some(if at[4] == 1.0 { WindowBounds::Maximized(bounds) } else { WindowBounds::Windowed(bounds) }));
}

/// Ask the desktop for the hotkeys and for replay's screen, once. It can show the person questions then, and
/// a window of Sharecrab that opens later would cover them: with a window, this waits until it's on the screen.
pub fn ask_the_desktop() {
    static ASKED: std::sync::Once = std::sync::Once::new();
    ASKED.call_once(|| {
        crate::native::reload_hotkeys();
        crate::native::renew_replay();
    });
}

/// The window's number for Sharecrab.
pub fn hwnd_of(window: &Window) -> isize {
    number(window.window_handle())
}

fn number(handle: AnyWindowHandle) -> isize {
    if MAIN_HANDLE.get() == Some(handle) { MAIN } else { handle.window_id().as_u64() as isize }
}

fn with(hwnd: isize, cx: &mut AsyncApp, act: impl FnOnce(&mut Window, &mut App)) {
    let window = cx.update(|cx| cx.windows()).into_iter().find(|w| number(*w) == hwnd);
    if let Some(window) = window {
        let _ = window.update(cx, |_, window, cx| act(window, cx));
    }
}

/// Over the panels too, and measured from the corner of the screen.
fn layer() -> WindowKind {
    WindowKind::LayerShell(LayerShellOptions {
        namespace: "sharecrab".into(),
        layer: Layer::Overlay,
        anchor: Anchor::TOP | Anchor::LEFT,
        exclusive_zone: Some(px(-1.0)),
        keyboard_interactivity: KeyboardInteractivity::OnDemand,
        ..Default::default()
    })
}

/// Where a new window of this size opens: in the middle, and no larger than its screen has room for.
pub fn middle(size: Size<Pixels>, cx: &App) -> Bounds<Pixels> {
    let size = most(size, None, cx);
    let Some((free, k)) = free_at(None, cx).filter(|_| super::over::knows_pointer()) else { return Bounds::centered(None, size, cx) };
    // (GPUI has all screens of an X server as one, whose middle can be between two.)
    let [left, _, top, _] = windows::frame().unwrap_or_default().map(|v| v as f32);
    let place = |from: i32, room: u32, long: Pixels, frame: f32| px((from as f32 + ((room as f32 - f32::from(long) * k) / 2.0).max(frame)).round() / k);
    Bounds::new(point(place(free.x, free.width, size.width, left), place(free.y, free.height, size.height, top)), size)
}

/// This size, or what is left of `free` with so many title bars and the sides of a frame.
pub fn within(wanted: Size<Pixels>, free: (f32, f32), bars: f32) -> Size<Pixels> {
    wanted.min(&size(px(free.0 - 2.0 * EDGE), px(free.1 - bars * crate::titlebar::HEIGHT)))
}

/// Whether Sharecrab draws the main window's title bar, for which there is room in its size.
pub fn own_bar(settings: &crate::settings::Settings) -> bool {
    crate::glass::missing().is_none() && settings.glass
}

/// This size, or what the screen with `at` (else the one with the pointer) leaves free under a title bar and
/// between the sides of a frame.
fn most(wanted: Size<Pixels>, at: Option<Point<Pixels>>, cx: &App) -> Size<Pixels> {
    let within = |free: Place, k: f32, bars: f32| within(wanted, (free.width as f32 / k, free.height as f32 / k), bars);
    if !super::over::knows_pointer() {
        // (Sway puts the window in the middle without its bar, which then goes on top.)
        return sharecrab_linux::around::free().map_or(wanted, |free| within(free, 1.0, 2.0));
    }
    free_at(at, cx).map_or(wanted, |(free, k)| within(free, k, 1.0))
}

/// What that screen of an X server leaves free, and how many of its points one of a window's units is.
fn free_at(at: Option<Point<Pixels>>, cx: &App) -> Option<(Place, f32)> {
    let (screens, all) = (windows::screens().unwrap_or_default(), cx.primary_display().map(|all| f32::from(all.bounds().size.width)));
    let right = screens.iter().map(|s| s.place.x + s.place.width as i32).max();
    // (X11 has one scale. GPUI has all screens as one, in units of it.)
    let k = right.zip(all).map_or(1.0, |(right, all)| right as f32 / all);
    let at = at.map(|at| ((f32::from(at.x) * k) as i32, (f32::from(at.y) * k) as i32)).or_else(|| windows::pointer().ok());
    let on = screens.iter().find(|s| at.is_some_and(|at| super::over::holds(s, at))).or(screens.first());
    on.map(|on| (windows::free(&on.place), k))
}

/// These options with what a Linux desktop wants to know. The person sees the name of a window that is
/// ready at once: there is no showing it later.
pub fn for_desktop(options: WindowOptions) -> WindowOptions {
    let over = options.kind == WindowKind::PopUp;
    let layered = over && !super::over::on_x11();
    let options = WindowOptions {
        kind: if layered { layer() } else { options.kind },
        // (Without one, its place comes later, with `over::put`.)
        window_bounds: options.window_bounds.or_else(|| over.then(super::over::first_bounds)),
        ..options
    };
    WindowOptions { focus: true, show: true, app_id: Some(sharecrab_linux::APP_ID.into()), window_decorations: options.window_decorations.or(Some(WindowDecorations::Server)), icon: icon_for_x11(), ..options }
}

/// X11 has the icon from the window; Wayland takes it from the installed program.
fn icon_for_x11() -> Option<Arc<gpui::BgraImage>> {
    let mut logo = crate::icons::logo_rgba(crate::icons::theme(), 128);
    logo.pixels_mut().for_each(|p| p.0.swap(0, 2));
    gpui::BgraImage::from_bgra(logo.width(), logo.height(), logo.into_raw()).ok().map(Arc::new)
}

pub fn visible(hwnd: isize) -> bool {
    hwnd != MAIN || MAIN_OPEN.load(Ordering::SeqCst)
}

pub fn opening() -> bool {
    OPENING.load(Ordering::SeqCst)
}

/// Or it can be: not every desktop tells whether a window is on a screen, so only the active one surely is.
pub fn minimised(hwnd: isize) -> bool {
    hwnd == MAIN && MAIN_AWAY.load(Ordering::SeqCst)
}

/// Whether a window that's shown can be seen, as far as the desktop tells: also beside the active one.
pub fn on_screen(hwnd: isize) -> bool {
    hwnd != MAIN || !MAIN_HIDDEN.load(Ordering::SeqCst)
}

/// (What a window still saves goes on only as long as it's there: it is minimised, or stays open where the
/// desktop minimises nothing. It closes when that is done, or says why it failed.)
pub fn hide(hwnd: isize) {
    later(move |cx| {
        if hwnd != MAIN && super::leaving::holds_window(hwnd) {
            return with(hwnd, cx, |window, _| window.minimize_window());
        }
        with(hwnd, cx, |window, _| window.remove_window());
        if hwnd == MAIN {
            MAIN_HANDLE.set(None);
            MAIN_OPEN.store(false, Ordering::SeqCst);
        }
    });
}

/// The main window goes once the update's card is drawn over it (`native::as_card`).
pub fn gives_way_to_card(_: isize) {}

/// The options of a window that is the update's card from its first picture on: in the middle of the main one,
/// without a title bar.
pub fn opens_as_card(options: WindowOptions) -> WindowOptions {
    let main = MAIN_PLACE.get().filter(|_| visible(MAIN));
    let card = main.or(options.window_bounds).map(|over| WindowBounds::Windowed(card_over(over.get_bounds())));
    WindowOptions { window_bounds: card, window_decorations: Some(WindowDecorations::Client), ..options }
}

/// Where the card is in the middle of a window that was there. (A Wayland desktop puts it in the middle of the screen.)
fn card_over(window: Bounds<Pixels>) -> Bounds<Pixels> {
    let (w, h) = crate::sys::cardpicture::UPDATE_CARD;
    Bounds::centered_at(window.center(), size(px(w), px(h)))
}

/// The update's window becomes the card, if it isn't one yet, and the main window goes once that is drawn.
pub fn become_card(hwnd: isize, wanted: Size<Pixels>) {
    later(move |cx| {
        with(hwnd, cx, |window, cx| {
            if window.window_decorations() == Decorations::Server || window.viewport_size() != wanted {
                own_title_bar(window, true);
                if super::over::knows_pointer() {
                    set_place(window, card_over(window.bounds()), cx);
                } else {
                    window.resize(wanted);
                }
            }
            // (The second call comes only when it's drawn.)
            window.on_next_frame(|window, _| window.on_next_frame(|_, _| hide(MAIN)));
            window.refresh();
        });
    });
}

/// The window comes to the front; the main one is opened when it isn't there.
pub fn raise_window(hwnd: isize) {
    later(move |cx| {
        if hwnd == MAIN && !MAIN_OPEN.load(Ordering::SeqCst) {
            MAIN_WINDOW.with_borrow(|open| {
                if let Some(open) = open.as_ref().filter(|_| !OPENING.swap(true, Ordering::SeqCst)) {
                    open(MAIN_PLACE.get(), cx);
                }
            });
            return;
        }
        with(hwnd, cx, |window, _| window.activate_window());
    });
}

/// Give a window this size, and on X11 this place.
pub fn put(hwnd: isize, place: Bounds<Pixels>) {
    later(move |cx| {
        with(hwnd, cx, |window, cx| {
            if super::over::knows_pointer() {
                set_place(window, place, cx);
            } else {
                window.resize(place.size);
            }
        })
    });
}

/// Let the window fill its screen.
pub fn fill(hwnd: isize) {
    later(move |cx| with(hwnd, cx, |window, _| window.toggle_fullscreen()));
}

pub fn maximise(hwnd: isize) {
    later(move |cx| with(hwnd, cx, |window, _| window.zoom_window()));
}

/// (Not on a screen that is gone.)
fn set_place(window: &mut Window, place: Bounds<Pixels>, cx: &App) {
    if cx.displays().iter().any(|screen| screen.bounds().contains(&place.center())) {
        window.set_bounds(place, None);
    }
}

/// (It came up when it was made.)
pub fn show_sized(_: isize, _: (f32, f32)) {}
pub fn show_behind(_: isize) {}
pub fn show_aside(_: isize) {}
pub fn center(_: isize) {}
pub fn center_sized(_: isize, _: (f32, f32)) {}

/// Sharecrab draws its title bars in the theme's colours, where it draws them itself.
pub fn style_title_bar(_: isize, _: bool) {}

// ------------------------------------------------------------- the title bar

/// How near the pointer has to be to an edge to pull at it.
const EDGE: f32 = 5.0;

/// Asked before the window closes, by its close button too. False: it stays.
pub fn on_closing(window: &mut Window, cx: &mut App, asked: impl Fn(&mut Window, &mut App) -> bool + 'static) {
    let (asked, hwnd): (Closing, _) = (Rc::new(asked), hwnd_of(window));
    CLOSING.with_borrow_mut(|c| c.insert(hwnd, asked.clone()));
    window.on_window_should_close(cx, move |window, cx| asked(window, cx));
}

pub use super::leaving::hold as hold_sign_out;

/// Do what the window's close button does.
pub fn close_asked(hwnd: isize, cx: &mut AsyncApp) {
    let asked = CLOSING.with_borrow(|c| c.get(&hwnd).cloned());
    with(hwnd, cx, |window, cx| {
        if asked.is_none_or(|asked| asked(window, cx)) {
            window.remove_window();
        }
    });
}

/// Whether the title bar is to be Sharecrab's. Not every desktop does it.
pub fn own_title_bar(window: &Window, own: bool) {
    window.request_decorations(if own { WindowDecorations::Client } else { WindowDecorations::Server });
}

/// What a window shows, under a title bar of Sharecrab's own where the desktop gives it none:
/// GNOME, and the main window on glass.
pub fn framed(title: &str, bar: Bar, content: impl IntoElement, window: &Window) -> AnyElement {
    let Decorations::Client { tiling } = window.window_decorations() else { return content.into_any_element() };
    let can = window.window_controls();
    let on_glass = bar.on_glass();
    let part = |which: Button, act: fn(&mut Window, &mut App)| {
        button(which, window).on_mouse_move(|_, _, cx| cx.stop_propagation()).on_click(move |_, window, cx| {
            cx.stop_propagation();
            act(window, cx);
        })
    };
    let bar = title_bar(title, bar, window)
        .on_mouse_down(MouseButton::Left, |_, _, _| BAR_HELD.set(true))
        .on_mouse_up(MouseButton::Left, |_, _, _| BAR_HELD.set(false))
        .on_mouse_up_out(MouseButton::Left, |_, _, _| BAR_HELD.set(false))
        .on_mouse_move(|e, window, _| {
            if e.pressed_button == Some(MouseButton::Left) && BAR_HELD.take() {
                window.start_window_move();
            }
        })
        .on_click(|e, window, _| {
            if e.click_count() == 2 && window.is_resizable() {
                window.zoom_window();
            }
        })
        .children(can.minimize.then(|| part(Button::Minimise, |window, _| window.minimize_window())))
        .children((can.maximize && window.is_resizable()).then(|| part(Button::Maximise, |window, _| window.zoom_window())))
        .child(part(Button::Close, |window, cx| {
            let asked = CLOSING.with_borrow(|c| c.get(&hwnd_of(window)).cloned());
            if asked.is_none_or(|asked| asked(window, cx)) {
                window.remove_window();
            }
        }));
    let edges = (window.is_resizable() && !window.is_maximized()).then(edges).into_iter().flatten();
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .font_family(crate::icons::text_font())
        .text_size(px(crate::icons::BODY))
        // (The glass has its own edge.)
        .when(!tiling.is_tiled() && !on_glass, |d| d.border_1().border_color(pal().edge))
        .child(bar)
        .child(div().flex_1().min_h_0().w_full().child(content))
        .children(edges)
        .into_any_element()
}

/// The window's edges and corners, to pull at.
fn edges() -> Vec<Div> {
    use ResizeEdge::*;
    let (e, corner) = (px(EDGE), px(EDGE * 2.0));
    let at = |d: Div, edge: ResizeEdge, cursor: CursorStyle| {
        d.absolute().cursor(cursor).on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        })
    };
    vec![
        at(div().top_0().left_0().right_0().h(e), Top, CursorStyle::ResizeUpDown),
        at(div().bottom_0().left_0().right_0().h(e), Bottom, CursorStyle::ResizeUpDown),
        at(div().left_0().top_0().bottom_0().w(e), Left, CursorStyle::ResizeLeftRight),
        at(div().right_0().top_0().bottom_0().w(e), Right, CursorStyle::ResizeLeftRight),
        at(div().top_0().left_0().size(corner), TopLeft, CursorStyle::ResizeUpLeftDownRight),
        at(div().bottom_0().right_0().size(corner), BottomRight, CursorStyle::ResizeUpLeftDownRight),
        at(div().top_0().right_0().size(corner), TopRight, CursorStyle::ResizeUpRightDownLeft),
        at(div().bottom_0().left_0().size(corner), BottomLeft, CursorStyle::ResizeUpRightDownLeft),
    ]
}

// ------------------------------------------------------------- pinned pictures

/// The screen a window is on.
pub fn screen_of(_: isize) -> Rect {
    crate::capture::cursor_monitor()
}

/// In the middle of the screen.
pub fn show_pin(hwnd: isize, (w, h): (i32, i32), _aside: bool) {
    later(move |cx| {
        cx.spawn(async move |cx| {
            let Some(window) = cx.update(|cx| cx.windows().into_iter().find(|w| number(*w) == hwnd)) else {
                return;
            };
            super::over::put(window, None, move |k| size_in(k, (w, h)), cx, |screen, size, k| {
                let s = &screen.place;
                let middle = |from: i32, room: u32, own: gpui::Pixels| from as f32 + (room as f32 - f32::from(own) * k) / 2.0;
                (middle(s.x, s.width, size.width), middle(s.y, s.height, size.height))
            })
            .await
            .unwrap_or_else(|e| crate::applog::line(&format!("Error: a picture couldn't be pinned: {e:#}")));
        })
        .detach();
    });
}

/// This many screen pixels on a screen with this scale.
fn size_in(scale: f32, (w, h): (i32, i32)) -> gpui::Size<gpui::Pixels> {
    gpui::size(px(w as f32 / scale), px(h as f32 / scale))
}

/// How many pixels of its screen one of the window's is.
pub use super::over::pixels;

/// A pinned picture's window gets this size in screen pixels.
pub fn size_pin(hwnd: isize, size: (i32, i32)) {
    later(move |cx| with(hwnd, cx, |window, _| window.resize(size_in(super::over::pixels(window), size))));
}

/// The window moves with the pointer until the button is let go. (On X11 the desktop doesn't move a
/// window that lies over all others, so this does.)
pub fn drag_pin(hwnd: isize) {
    later(move |cx| {
        with(hwnd, cx, |window, _| {
            if !super::over::on_x11() {
                return window.start_window_move();
            }
            let (start, k) = (window.bounds(), window.scale_factor());
            // (Where the pointer was at this press or move. It can be further already.)
            let from = start.origin + window.mouse_position();
            let from = ((f32::from(from.x) * k).round() as i32, (f32::from(from.y) * k).round() as i32);
            std::thread::spawn(move || {
                let moved = sharecrab_linux::windows::dragged(from, |x, y| {
                    later(move |cx| {
                        with(hwnd, cx, |window, _| {
                            let by = gpui::point(px(x as f32 / k), px(y as f32 / k));
                            // (The recording bar can get another width meanwhile.)
                            window.set_bounds(gpui::Bounds { origin: start.origin + by, size: window.bounds().size }, None);
                        })
                    });
                });
                if let Err(e) = moved {
                    crate::applog::line(&format!("Error: the pinned picture couldn't be moved: {e:#}"));
                }
            });
        })
    });
}

/// Pinned pictures, the ruler bar and menus are windows that the window manager does not look after, so
/// it gives them no keys: this does, as long as `keys` is kept.
pub fn take_keys(keys: &mut Option<Keys>, window: &Window) {
    let Some(number) = x11_number(window) else { return };
    // Given back first: who has them now is who gets them in the end.
    drop(keys.take());
    *keys = Keys::give_to(number).inspect_err(|e| crate::applog::line(&format!("Error: no keys for the window: {e:#}"))).ok();
}

/// The number of a window that is on X11.
pub fn x11_number(window: &Window) -> Option<u32> {
    match raw_window_handle::HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Xcb(handle)) => Some(handle.window.get()),
        _ => None,
    }
}

/// Once the menu is gone, nothing waits for a press any more.
struct Until(Arc<Presses>);

impl Drop for Until {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// Waits for a press of a mouse button that isn't in this place. False: it can't be seen.
pub async fn pressed_outside(place: gpui::Bounds<Pixels>, scale: f32) -> bool {
    let seen = |e: &sharecrab_linux::Error| crate::applog::line(&format!("Error: clicks beside the menu aren't seen: {e:#}"));
    let Ok(presses) = Presses::watch().map(Arc::new).inspect_err(seen) else { return false };
    let _until = Until(presses.clone());
    let (tell, told) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let outside = |(x, y): (i32, i32)| !place.contains(&gpui::point(px(x as f32 / scale), px(y as f32 / scale)));
        loop {
            match presses.next() {
                Ok(Some(at)) if outside(at) => {
                    let _ = tell.try_send(());
                    return;
                }
                Ok(Some(_)) => {}
                Ok(None) => return,
                Err(e) => return seen(&e),
            }
        }
    });
    told.recv().await.is_ok()
}

/// The window system, for GPUI.
pub fn platform() -> Rc<dyn gpui::Platform> {
    gpui_platform_linux::current_platform(false)
}

/// GPUI shows every pointer of the desktop here.
pub fn own_cursor(_: Option<CursorStyle>) {}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;

    impl gpui::Render for Nothing {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// What a window still saves would go with it: it stays until that is done.
    #[test]
    fn a_window_that_saves_is_not_removed() {
        static DONE: AtomicBool = AtomicBool::new(false);
        gpui::Application::new_inaccessible(gpui_platform_linux::current_platform(true)).run(|cx| {
            start(cx);
            cx.spawn(async |cx| {
                let mut open = [None; 2];
                for window in &mut open {
                    let made = cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Nothing)));
                    *window = made.await.ok().map(AnyWindowHandle::from);
                }
                let [saves, other] = open.map(Option::unwrap);
                super::super::leaving::hold(number(saves), Some("Your edited video is being saved."), false);
                hide(number(saves));
                hide(number(other));
                later(move |cx| {
                    let left = cx.update(|cx| cx.windows());
                    super::super::leaving::let_go(number(saves));
                    hide(number(saves));
                    later(move |cx| {
                        DONE.store(left == [saves] && cx.update(|cx| cx.windows()).is_empty(), Ordering::SeqCst);
                        cx.update(|cx| cx.quit());
                    });
                });
            })
            .detach();
        });
        assert!(DONE.load(Ordering::SeqCst));
    }
}
