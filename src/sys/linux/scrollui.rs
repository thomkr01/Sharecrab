//! A scrolling capture on Linux: what it asks of the desktop (`scrollcap`), and its bar. Here nothing
//! keeps a window out of the pictures, so the bar and the outline stay beside the area.

use super::capture::{self, Plane};
use super::{over, window};
use crate::os::words;
use crate::capture::Rect;
use crate::icons;
use crate::locks::Mutex;
use crate::scrollcap::{self, bar, Command, Start, EDGE, EDGE_LINE, NOTCH};
use crate::tasks::{Event, Shared};
use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{div, prelude::*, px, AnyWindowHandle, App, AsyncApp, Bounds, Context, Entity, Pixels, Rgba, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions};
use image::RgbaImage;
use sharecrab_linux::{film, notices, outline, screens, wheel, windows, Can, Place, Screen};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Whether Sharecrab can scroll a page here, with a bar beside it. Asked once: it doesn't change while
/// the desktop runs.
pub fn scrolls() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    *CAN.get_or_init(|| screens::can_follow() == Can::Yes && wheel::can() == Can::Yes && outline::can() == Can::Yes)
}

/// Whether there is a scrolling capture here. Where Sharecrab can't scroll (GNOME, KDE), the person does,
/// and the pictures come from a shared screen.
pub fn can() -> bool {
    // (Right after sign-in, that part of the desktop can come later than Sharecrab.)
    static SHARED: Mutex<Option<(bool, Instant)>> = Mutex::new(None);
    scrolls() || {
        let film = || (film::can() == Can::Yes, Instant::now());
        let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        let (can, asked) = *shared.get_or_insert_with(film);
        if !can && asked.elapsed() > Duration::from_secs(10) {
            // Asked again beside this, as the desktop can take long to answer and this can be the thread that draws.
            *shared = Some((can, Instant::now()));
            std::thread::spawn(move || {
                let told = film();
                *SHARED.lock().unwrap_or_else(|e| e.into_inner()) = Some(told);
            });
        }
        can
    }
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static ASKED_AGAIN: AtomicBool = AtomicBool::new(false);
/// The bar was promised and then couldn't be opened.
static NO_BAR: AtomicBool = AtomicBool::new(false);
static PRESSED: Mutex<Option<Command>> = Mutex::new(None);

fn press(what: Option<Command>) -> Option<Command> {
    std::mem::replace(&mut *PRESSED.lock().unwrap_or_else(|e| e.into_inner()), what)
}

/// It runs, however it ends.
struct Runs;

impl Runs {
    fn start() -> Runs {
        RUNNING.store(true, Ordering::SeqCst);
        Runs
    }
}

impl Drop for Runs {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// The scrolling capture was asked for again, or Sharecrab ends: the running one ends with what it has.
/// False: none runs.
pub fn finish_running() -> bool {
    let running = RUNNING.load(Ordering::SeqCst);
    if running {
        ASKED_AGAIN.store(true, Ordering::SeqCst);
    }
    running
}

/// The page under the area, `first` as it was picked. `turned`: the turn of the wheel that asked for it
/// (above 0 is up), and the person goes on scrolling. None: cancelled, or it couldn't be made, which is said.
pub fn capture(shared: &Arc<Shared>, area: Rect, first: RgbaImage, turned: Option<i32>) -> Option<RgbaImage> {
    let refused = |why: String| {
        shared.send(Event::Failed(why));
        None
    };
    let plane = Plane::now();
    let Some((plane, (screen, on))) = plane.as_ref().and_then(|plane| Some((plane, plane.screen_of(area)?))) else {
        return refused("The page can't be scrolled: the desktop doesn't tell where its screens are.".into());
    };
    // Over screens of different scales, the picture and the screens have no pixels in common.
    if plane.parts(area).iter().any(|(part, _)| part.scale() != screen.scale()) {
        return refused("Scrolling capture needs an area on one screen. Select one that doesn't reach over the edge.".into());
    }
    let (wheel, film) = if scrolls() { (wheel::Wheel::new(screen.clone()).map(Some), Ok(None)) } else { (Ok(None), film_of(screen).map(Some)) };
    let (wheel, film) = match (wheel, film) {
        (Ok(wheel), Ok(film)) => (wheel, film.map(RefCell::new)),
        (Err(e), _) | (_, Err(e)) => return refused(format!("The page can't be scrolled: {e:#}.")),
    };
    let system = Scrolling { screen: screen.clone(), on, wheel, film, offer: RefCell::default(), area, plane, held: turned.is_some() };
    press(None);
    ASKED_AGAIN.store(false, Ordering::SeqCst);
    NO_BAR.store(false, Ordering::SeqCst);
    let _runs = Runs::start();
    // The picker can still be on the screen for a moment. A picture that changes is the page, which the
    // person scrolls already.
    let mut before = None;
    for _ in 0..20 {
        let now = scrollcap::System::grab(&system, area);
        if now.as_ref() == Some(&first) || turned.is_some() && system.wheel.is_some() && before.as_ref().is_some_and(|before| *before != now) {
            break;
        }
        before = Some(now);
        std::thread::sleep(Duration::from_millis(15));
    }
    // Where the desktop doesn't tell when the button is let go, the bar or the message ends it.
    let start = Start { first: Some(first), by_hand: turned.is_some(), hold: turned.is_some() && system.keys().is_some(), wheel: turned.unwrap_or(0) * NOTCH };
    scrollcap::capture(&system, shared, area, start)
}

fn film_of(screen: &Screen) -> Result<Box<dyn film::Film>, sharecrab_linux::Error> {
    capture::asking(|| film::open(std::slice::from_ref(screen), Default::default(), &AtomicBool::new(false)))?.pop().ok_or_else(|| sharecrab_linux::Error::msg("the screen isn't shared"))
}

struct Scrolling<'a> {
    plane: &'a Plane,
    /// The screen with the page, and its place on the plane.
    screen: Screen,
    on: Rect,
    /// None: only the person scrolls.
    wheel: Option<wheel::Wheel>,
    /// The shared screen, where there is no quicker way to its pictures.
    film: Option<RefCell<Box<dyn film::Film>>>,
    /// The message to end it with, where no bar can be beside the page.
    offer: RefCell<Option<notices::Offer>>,
    area: Rect,
    /// Started in the picker, with the button held.
    held: bool,
}

fn middle(r: Rect) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}

/// An area of the plane, counted from the corner of its screen.
fn on_screen(r: Rect, on: Rect) -> Place {
    Place { x: r.x - on.x, y: r.y - on.y, width: r.w.max(0) as u32, height: r.h.max(0) as u32 }
}

fn worked(done: Result<(), sharecrab_linux::Error>) -> bool {
    done.inspect_err(|e| crate::applog::line(&format!("Error: scrolling capture: {e:#}"))).is_ok()
}

impl Scrolling<'_> {
    fn keys(&self) -> Option<wheel::Held> {
        self.wheel.as_ref()?.held()
    }

    /// Without a bar, a message ends it where the keys can't.
    fn offer_ending(&self) {
        if self.wheel.is_some() {
            return;
        }
        let done = |button| {
            press(Some(if button == 0 { Command::Done } else { Command::Cancel }));
        };
        let how = if super::no_hotkeys().is_some() { words::SCROLL_COMMAND } else { words::SCROLL_HOTKEY };
        match notices::offer(if self.held { words::SCROLL_LET_GO } else { words::SCROLL_NOW }, how, &["Done", "Cancel"], done) {
            Ok(offer) => *self.offer.borrow_mut() = Some(offer),
            Err(e) => crate::applog::line(&format!("Error: a message couldn't be shown: {e:#}")),
        }
    }
}

/// A part of the newest picture of a film.
fn read(film: &mut dyn film::Film, part: Place) -> Result<RgbaImage, sharecrab_linux::Error> {
    let mut pixels = vec![0; part.width as usize * part.height as usize * 4];
    film.read(part, &mut pixels, part.width as usize * 4)?;
    // (Films have blue first, and the fourth byte can be anything.)
    pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|p| *p = [p[2], p[1], p[0], 255]);
    RgbaImage::from_raw(part.width, part.height, pixels).ok_or_else(|| sharecrab_linux::Error::msg("the area has no size"))
}

impl scrollcap::System for Scrolling<'_> {
    fn grab(&self, r: Rect) -> Option<RgbaImage> {
        if !capture::within(&r, &self.on) {
            return capture::grab(r, false);
        }
        let place = on_screen(r, self.on);
        let part = match &self.film {
            Some(film) => read(film.borrow_mut().as_mut(), place),
            None => screens::part(&self.screen, place),
        };
        part.inspect_err(|e| crate::applog::line(&format!("Error: scrolling capture: {e:#}"))).ok()
    }

    fn monitor_of(&self, _: Rect) -> Rect {
        self.on
    }

    /// Where the desktop doesn't tell, it's left where the page was scrolled.
    fn pointer(&self) -> (i32, i32) {
        self.wheel.as_ref().and_then(|wheel| wheel.pointer()).map_or(middle(self.area), |(x, y)| (x + self.on.x, y + self.on.y))
    }

    fn point_at(&self, x: i32, y: i32) {
        if let Some(wheel) = &self.wheel {
            worked(wheel.point_at(x - self.on.x, y - self.on.y));
        }
    }

    fn wheel(&self, turn: i32, sideways: bool) -> bool {
        let steps = turn / NOTCH;
        self.wheel.as_ref().is_some_and(|wheel| worked(wheel.turn(if sideways { steps } else { -steps }, sideways)))
    }

    fn scrolls(&self) -> bool {
        self.wheel.is_some()
    }

    fn shift_held(&self) -> bool {
        self.keys().is_some_and(|held| held.shift)
    }

    fn esc_held(&self) -> bool {
        self.keys().is_some_and(|held| held.escape)
    }

    fn hears_esc(&self) -> bool {
        self.keys().is_some()
    }

    fn main_button_held(&self) -> bool {
        self.keys().is_some_and(|held| held.left_button)
    }

    fn asked_again(&self) -> bool {
        ASKED_AGAIN.swap(false, Ordering::SeqCst)
    }

    fn show_bar(&self, area: Rect, auto: bool) -> bool {
        let screens: Vec<_> = self.plane.screens().map(|(screen, on)| (screen.clone(), on)).collect();
        let (tell, told) = channel();
        let scrolls = self.wheel.is_some();
        window::later(move |cx| {
            BAR_WANTED.set(true);
            // (Nothing told, as nothing opened: there is no bar.)
            let shown = Bar { text: bar::status(auto, area.h as u32, 1, false), auto, scrolls };
            if over::on_x11() && !over::knows_pointer() {
                open_bar(None, Some((area, screens)), shown, tell, cx);
            } else if let Some(place) = over::can().then(|| place_bar(area, &screens, cx)).flatten() {
                // The first one can take long to open, and the page is scrolled already.
                let _ = tell.send(true);
                open_bar(Some(place), None, shown, tell, cx);
            }
        });
        let shown = super::native::answer(&told).unwrap_or(false);
        if !shown {
            self.offer_ending();
        }
        shown
    }

    fn update_bar(&self, text: &str, auto: bool) {
        let text = text.to_string();
        window::later(move |cx| {
            let Some((_, shown)) = BAR.with_borrow(|bar| bar.clone()) else { return };
            shown.update(cx, |shown, cx| {
                if (&shown.text, shown.auto) != (&text, auto) {
                    (shown.text, shown.auto) = (text, auto);
                    cx.notify();
                }
            });
        });
    }

    fn hide_bar(&self) {
        window::later(|cx| {
            BAR_WANTED.set(false);
            if let Some((window, _)) = BAR.take() {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
        });
    }

    fn pressed(&self) -> Option<Command> {
        if NO_BAR.swap(false, Ordering::SeqCst) {
            self.offer_ending();
        }
        press(None)
    }

    fn glide(area: Rect, _: Rect, _: bool, goal: &Mutex<Rect>, stop: &AtomicBool) {
        if outline::can() == Can::Yes {
            worked(glide(area, goal, stop));
        }
    }
}

/// A screen as the windows above all others see it. They can belong to an X server that counts its pixels
/// differently, on a desktop that keeps to Wayland otherwise.
struct There {
    screen: Screen,
    /// The same screen on the plane.
    on: Rect,
}

impl There {
    fn of(screen: &Screen, on: Rect) -> Option<There> {
        let another = over::on_x11() && !over::knows_pointer();
        let screen = if another { windows::screens().ok()?.into_iter().find(|s| s.name == screen.name)? } else { screen.clone() };
        Some(There { screen, on })
    }

    /// An area of the plane, counted from the corner of the screen. None of its pixels is left out.
    fn part(&self, r: Rect) -> Place {
        let edges = |from: i32, length: i32, ours: i32, theirs: u32| {
            let at = |edge: i32| edge as f64 * theirs as f64 / ours.max(1) as f64;
            let (first, end) = (at(from).floor() as i32, at(from + length).ceil() as i32);
            (first, (end - first).max(0) as u32)
        };
        let (x, width) = edges(r.x - self.on.x, r.w, self.on.w, self.screen.pixels.0);
        let (y, height) = edges(r.y - self.on.y, r.h, self.on.h, self.screen.pixels.1);
        Place { x, y, width, height }
    }

    fn rect(&self) -> Rect {
        let place = &self.screen.place;
        Rect { x: place.x, y: place.y, w: self.screen.pixels.0 as i32, h: self.screen.pixels.1 as i32 }
    }

    /// The same area on the X server's desktop.
    fn area(&self, r: Rect) -> Rect {
        let part = self.part(r);
        Rect { x: self.screen.place.x + part.x, y: self.screen.place.y + part.y, w: part.width as i32, h: part.height as i32 }
    }
}

/// Moves the outline to where `goal` is, until `stop`.
fn glide(area: Rect, goal: &Mutex<Rect>, stop: &AtomicBool) -> Result<(), sharecrab_linux::Error> {
    let Some(plane) = Plane::now() else { return Ok(()) };
    let Some((screen, on)) = plane.screen_of(area) else { return Ok(()) };
    let Some(there) = There::of(screen, on) else { return Ok(()) };
    let accent = icons::screen_accent();
    let colour = |[r, g, b]: [u8; 3]| u32::from_be_bytes([0, r, g, b]);
    let mut frame = outline::Outline::new(there.screen.clone(), [colour(EDGE_LINE), colour([accent.r(), accent.g(), accent.b()])], EDGE)?;
    let edges = |r: Rect| [r.x, r.y, r.x + r.w, r.y + r.h].map(|edge| edge as f32);
    let mut at = edges(area);
    let mut drawn = None;
    let mut last = std::time::Instant::now();
    while !stop.load(Ordering::SeqCst) {
        let dt = last.elapsed().as_secs_f32().min(0.05);
        last = std::time::Instant::now();
        let to = edges(*goal.lock().unwrap_or_else(|e| e.into_inner()));
        at = std::array::from_fn(|i| scrollcap::step(at[i], to[i], dt));
        let [x, y, right, bottom] = at.map(|edge| edge.round() as i32);
        let now = Rect { x, y, w: right - x, h: bottom - y };
        if drawn != Some(now) {
            frame.show(there.part(now))?;
            drawn = Some(now);
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}

// ---------------------------------------------------------------- the bar

/// Space between the area and the bar.
const GAP: i32 = 8;

/// Where the bar goes on these screens, the area's first, each with the bar's size there: under the
/// area, else above it or beside it, else at the bottom of another screen. Never over the area.
pub(super) fn beside(area: Rect, screens: &[(Rect, (i32, i32))]) -> Option<(usize, Rect)> {
    let kept = Rect { x: area.x - EDGE, y: area.y - EDGE, w: area.w + 2 * EDGE, h: area.h + 2 * EDGE };
    screens.iter().enumerate().find_map(|(i, &(on, (w, h)))| {
        let x = (area.x + (area.w - w) / 2).min(on.x + on.w - w).max(on.x);
        let y = (area.y + (area.h - h) / 2).min(on.y + on.h - h).max(on.y);
        [
            (x, area.y + area.h + GAP),
            (x, area.y - GAP - h),
            (area.x + area.w + GAP, y),
            (area.x - GAP - w, y),
            (on.x + (on.w - w) / 2, on.y + on.h - GAP - h),
        ]
        .into_iter()
        .map(|(x, y)| Rect { x, y, w, h })
        .find(|r| capture::within(r, &on) && r.intersect(&kept).is_none())
        .map(|r| (i, r))
    })
}

type BarPlace = (WindowKind, Bounds<Pixels>, Option<gpui::DisplayId>);

/// How wide the text is with this desktop's font, which can be much wider than the one of Windows.
fn text_width(cx: &App) -> i32 {
    let fonts = cx.text_system();
    let (font, size) = (fonts.resolve_font(&gpui::font(icons::text_font())), px(bar::TEXT_SIZE as f32));
    let wide = |text: String| text.chars().map(|c| fonts.advance(font, size, c).map_or(size, |a| a.width)).fold(px(0.0), |a, b| a + b);
    let texts = [bar::status(true, 30_000, 999, false), bar::status(false, 30_000, 999, false), bar::status(true, 30_000, 999, true), bar::holding(30_000)];
    let text = texts.map(|text| f32::from(wide(format!("\u{2193} {text}")))).into_iter().fold(0.0, f32::max).ceil() as i32;
    bar::TEXT_W.max(text + bar::TEXT_GAP.0 + bar::TEXT_GAP.1)
}

fn bar_size(cx: &mut AsyncApp) -> (i32, i32) {
    (cx.update(|cx| text_width(cx)) + bar::BUTTONS.iter().sum::<i32>(), bar::H)
}

fn place_bar(area: Rect, screens: &[(Screen, Rect)], cx: &mut AsyncApp) -> Option<BarPlace> {
    let (width, height) = bar_size(cx);
    let x11 = cx.update(|cx| sharecrab_picker::on_x11(cx));
    let mut screens: Vec<_> = screens.iter().collect();
    let (x, y) = middle(area);
    screens.sort_by_key(|(_, on)| !on.contains(x, y));
    let scale = |screen: &Screen| {
        if !x11 {
            return screen.scale() as f32;
        }
        // GPUI has a scale of its own there, and one display for all screens.
        let across = screens.iter().map(|(_, on)| on.x + on.w).max().unwrap_or(1);
        let display = cx.update(|cx| cx.primary_display()).map(|display| f32::from(display.bounds().size.width));
        display.map_or(1.0, |units| across as f32 / units.max(1.0))
    };
    let sized: Vec<_> = screens
        .iter()
        .map(|(screen, on)| {
            let k = scale(screen);
            (*on, ((width as f32 * k).ceil() as i32, (height as f32 * k).ceil() as i32))
        })
        .collect();
    let (found, place) = beside(area, &sized)?;
    let (screen, on) = screens[found];
    let k = scale(screen);
    let size = gpui::size(px(width as f32), px(height as f32));
    if x11 {
        let at = gpui::point(px(place.x as f32 / k), px(place.y as f32 / k));
        return Some((WindowKind::PopUp, Bounds::new(at, size), None));
    }
    let edge = |pixels: i32| px((pixels as f32 / k).round());
    let layer = LayerShellOptions {
        namespace: "sharecrab-bar".into(),
        layer: Layer::Overlay,
        anchor: Anchor::TOP | Anchor::LEFT,
        // Over panels too, and they don't move it.
        exclusive_zone: Some(px(-1.0)),
        margin: Some((edge(place.y - on.y), px(0.0), px(0.0), edge(place.x - on.x))),
        // The page keeps the keyboard.
        keyboard_interactivity: KeyboardInteractivity::None,
        ..Default::default()
    };
    let display = cx.update(|cx| sharecrab_picker::display_of(screen, cx)).ok()?;
    Some((WindowKind::LayerShell(layer), Bounds::new(Default::default(), size), Some(display)))
}

thread_local! {
    static BAR: RefCell<Option<(WindowHandle<Bar>, Entity<Bar>)>> = const { RefCell::new(None) };
    /// Else the capture ended before its bar was open.
    static BAR_WANTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct Bar {
    text: String,
    auto: bool,
    /// Whether Sharecrab can scroll: only then there are buttons for that.
    scrolls: bool,
}

/// With no place, the bar gets its place on the `screens` of the X server once it's open: only the window
/// tells how large it is there.
fn open_bar(place: Option<BarPlace>, screens: Option<(Rect, Vec<(Screen, Rect)>)>, bar: Bar, tell: Sender<bool>, cx: &mut AsyncApp) {
    let (kind, bounds, display_id) = place.map_or((WindowKind::PopUp, None, None), |(kind, bounds, display)| (kind, Some(WindowBounds::Windowed(bounds)), display));
    let options = WindowOptions { titlebar: None, kind, window_bounds: bounds, display_id, is_resizable: false, is_minimizable: false, ..Default::default() };
    let options = WindowOptions { focus: false, ..window::for_desktop(options) };
    let opened = cx.update(|cx| cx.open_window(options, move |_, cx| cx.new(|_| bar)));
    let promised = screens.is_none();
    cx.spawn(async move |cx| match opened.await {
        Ok(window) => {
            let fits = match screens {
                Some((area, screens)) => put_beside(window.into(), area, &screens, cx).await,
                None => true,
            };
            if !fits || !BAR_WANTED.get() {
                let _ = window.update(cx, |_, window, _| window.remove_window());
                return;
            }
            if let Ok(shown) = window.update(cx, |_, _, cx| cx.entity()) {
                BAR.set(Some((window, shown)));
                let _ = tell.send(true);
            }
        }
        Err(e) => {
            NO_BAR.store(promised, Ordering::SeqCst);
            crate::applog::line(&format!("Error: the bar of the scrolling capture couldn't be opened: {e}"));
        }
    })
    .detach();
}

/// False: there is no room for it.
async fn put_beside(window: AnyWindowHandle, area: Rect, screens: &[(Screen, Rect)], cx: &mut AsyncApp) -> bool {
    let Ok(k) = window.update(cx, |_, window, _| window.scale_factor()) else { return false };
    let mut screens: Vec<_> = screens.iter().filter_map(|(screen, on)| There::of(screen, *on)).collect();
    let (x, y) = middle(area);
    screens.sort_by_key(|there| !there.on.contains(x, y));
    let Some(area) = screens.first().map(|there| there.area(area)) else { return false };
    let (width, height) = bar_size(cx);
    let pixels = |units: i32| (units as f32 * k).ceil() as i32;
    let sized: Vec<_> = screens.iter().map(|there| (there.rect(), (pixels(width), pixels(height)))).collect();
    let Some((_, place)) = beside(area, &sized) else { return false };
    let size = gpui::size(px(width as f32), px(height as f32));
    let put = over::put(window, Some((place.x, place.y)), move |_| size, cx, move |_, _, _| (place.x as f32, place.y as f32)).await;
    put.inspect_err(|e| crate::applog::line(&format!("Error: the bar of the scrolling capture couldn't be placed: {e:#}"))).is_ok()
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let colour = |[r, g, b]: [u8; 3]| -> Rgba { gpui::rgb(u32::from_be_bytes([0, r, g, b])) };
        let main = icons::screen_palette().select;
        let (beside, above) = bar::BUTTON_GAP;
        let does = [Command::Switch, Command::Done, Command::Cancel, Command::Reverse];
        let scrolls = self.scrolls;
        let buttons = bar::labels(self.auto).into_iter().zip(bar::BUTTONS).zip(does).enumerate().filter(move |(_, (_, what))| scrolls || matches!(what, Command::Done | Command::Cancel)).map(move |(i, ((label, width), what))| {
            div()
                .id(label)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px((width - 2 * beside) as f32))
                .h(px((bar::H - 2 * above) as f32))
                .mx(px(beside as f32))
                .bg(if i == bar::MAIN { colour([main.r(), main.g(), main.b()]) } else { colour(bar::BUTTON) })
                .text_color(colour(bar::BUTTON_TEXT))
                .child(label)
                .on_click(move |_, _: &mut Window, _: &mut App| {
                    press(Some(what));
                })
        });
        div()
            .flex()
            .items_center()
            .size_full()
            .bg(colour(bar::BACK))
            .font_family(icons::text_font())
            .text_size(px(bar::TEXT_SIZE as f32))
            .text_color(colour(bar::TEXT))
            .child(div().flex_1().min_w_0().pl(px(bar::TEXT_GAP.0 as f32)).pr(px(bar::TEXT_GAP.1 as f32)).truncate().child(self.text.clone()))
            .children(buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_is_never_over_the_area() {
        let (one, two) = (Rect { x: 0, y: 0, w: 1000, h: 800 }, Rect { x: 1000, y: 0, w: 900, h: 700 });
        let size = (300, 40);
        let at = |area, screens: &[Rect]| beside(area, &screens.iter().map(|s| (*s, size)).collect::<Vec<_>>()).map(|(i, r)| (i, r.x, r.y));
        let area = |x, y, w, h| Rect { x, y, w, h };
        assert_eq!(at(area(100, 100, 400, 300), &[one]), Some((0, 150, 408)), "under it");
        assert_eq!(at(area(100, 100, 400, 700), &[one]), Some((0, 150, 52)), "above it");
        assert_eq!(at(area(0, 0, 600, 800), &[one]), Some((0, 608, 380)), "to the right");
        assert_eq!(at(area(400, 0, 600, 800), &[one]), Some((0, 92, 380)), "to the left");
        assert_eq!(at(area(0, 100, 100, 100), &[one]), Some((0, 0, 208)), "on the screen");
        assert_eq!(at(one, &[one, two]), Some((1, 1008, 380)), "on the other screen");
        assert_eq!(at(area(0, 0, 1000, 800), &[one, Rect { x: 0, y: 800, w: 1000, h: 700 }]), Some((1, 350, 808)));
        assert_eq!(at(one, &[one, Rect { x: 1400, y: 900, w: 900, h: 700 }]), Some((1, 1700, 1552)), "at its bottom");
        assert_eq!(at(one, &[one]), None, "nowhere");
    }
}
