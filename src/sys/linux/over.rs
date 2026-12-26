//! Windows that lie over all others: pinned pictures, the actions toolbar and the ruler bar. X11 lets a
//! window say so itself. On Wayland they are layers, which Sway and KDE have. GNOME hasn't, but it has an
//! X server for older programs, and such a window of that one lies over all others too.
//!
//! The desktop counts in units: pixels on X11, the pixels of a screen at 100 % for layers.

use super::window::for_desktop;
use crate::capture::Rect;
use crate::locks::Mutex;
use gpui::layer_shell::KeyboardInteractivity;
use gpui::{point, px, App, AsyncApp, Bounds, DisplayId, Pixels, Point, Render, Size, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions};
use sharecrab_linux::{screens, windows, Above, Can, Place, Screen};
use sharecrab_picker::Pointed;
use std::sync::PoisonError;
use std::time::Duration;

/// Whether this desktop lets a window lie over all others.
pub fn can() -> bool {
    windows::above().is_some()
}

/// Whether they are windows of an X server. It tells where they and the pointer are.
pub fn on_x11() -> bool {
    windows::above() == Some(Above::X11)
}

/// Whether the desktop tells where the pointer is, also over windows of other programs.
pub fn knows_pointer() -> bool {
    windows::can() == Can::Yes
}

/// Where a window goes, in the desktop's units.
#[derive(Clone, Copy)]
pub enum Spot {
    At((i32, i32)),
    /// In the middle of the screen the person works on, this far down it.
    Down(fn(&Screen, f32) -> f32),
}

/// Whether a click gives a window the keyboard. On X11 a window has to ask for it.
#[derive(Clone, Copy, PartialEq)]
pub enum TakesKeys {
    Never,
    WithAClick,
}

/// A screen and GPUI's name for it.
struct On {
    screen: Screen,
    display: Option<DisplayId>,
}

fn screens(cx: &App) -> Vec<On> {
    let display = |screen: &Screen| if on_x11() { None } else { sharecrab_picker::display_of(screen, cx).ok() };
    let all = if on_x11() { windows::screens() } else { screens::list() };
    all.unwrap_or_default().into_iter().map(|screen| On { display: display(&screen), screen }).collect()
}

pub fn holds(screen: &Screen, (x, y): (i32, i32)) -> bool {
    let p = &screen.place;
    x >= p.x && y >= p.y && x < p.x + p.width as i32 && y < p.y + p.height as i32
}

/// How many of the desktop's units one of the window's is.
pub fn units(window: &Window) -> f32 {
    if on_x11() { window.scale_factor() } else { 1.0 }
}

/// Screens of an X server on Wayland, each with how many of its pixels one of the screen's is: all are
/// as fine as the finest there. Looked up when a window opens.
static FINER: Mutex<Vec<(Screen, f32)>> = Mutex::new(Vec::new());

fn look_up_screens() {
    if !on_x11() || knows_pointer() {
        return;
    }
    let real = screens::list().unwrap_or_default();
    let finer = |s: &Screen| real.iter().find(|r| r.name == s.name && r.pixels.0 > 0).map_or(1.0, |r| s.place.width as f32 / r.pixels.0 as f32);
    let all = windows::screens().unwrap_or_default().into_iter().map(|s| (finer(&s), s)).map(|(f, s)| (s, f)).collect();
    *FINER.lock().unwrap_or_else(PoisonError::into_inner) = all;
}

/// How many pixels of its screen one of the window's is.
pub fn pixels(window: &Window) -> f32 {
    let k = window.scale_factor();
    let middle = window.bounds().center();
    let at = ((f32::from(middle.x) * k) as i32, (f32::from(middle.y) * k) as i32);
    let finer = FINER.lock().unwrap_or_else(PoisonError::into_inner);
    k / finer.iter().find(|(screen, _)| holds(screen, at)).map_or(1.0, |f| f.1)
}

/// The place in the window's own coordinates: on Wayland they begin at its screen's corner.
fn inside(screen: &Screen, (x, y): (f32, f32), window: &Window) -> Point<Pixels> {
    let from = if on_x11() { (0, 0) } else { (screen.place.x, screen.place.y) };
    let k = units(window);
    point(px((x - from.0 as f32) / k), px((y - from.1 as f32) / k))
}

/// The screen the window is on. On X11 a new one goes to the one with this place, else where the pointer is.
fn screen_of(window: &Window, near: Option<(i32, i32)>, cx: &App) -> Option<Screen> {
    let all = screens(cx);
    if on_x11() {
        let near = near.or_else(|| windows::pointer().ok());
        let there = near.and_then(|near| all.iter().find(|on| holds(&on.screen, near)));
        return there.or(all.first()).map(|on| on.screen.clone());
    }
    let on = window.display(cx)?.id();
    all.into_iter().find(|s| s.display == Some(on)).map(|on| on.screen)
}

/// Tells where one window is. Its places begin at this corner of its screen, which it never leaves on
/// Wayland: asked only once, as the desktop is asked anew each time.
#[derive(Default)]
pub struct Places(Option<(i32, i32)>);

impl Places {
    /// Where the window is, in the desktop's units.
    pub fn of(&mut self, window: &Window, cx: &App) -> Option<(i32, i32)> {
        let (at, k) = (window.bounds().origin, units(window));
        if self.0.is_none() {
            self.0 = if on_x11() { Some((0, 0)) } else { screen_of(window, None, cx).map(|s| (s.place.x, s.place.y)) };
        }
        let from = self.0?;
        Some((from.0 + (f32::from(at.x) * k).round() as i32, from.1 + (f32::from(at.y) * k).round() as i32))
    }
}

/// An area of the screen with this name, `on` the plane of the captures, in the desktop's units.
pub fn area_on(name: &str, on: Rect, area: Rect) -> Option<Rect> {
    let all = if on_x11() { windows::screens() } else { screens::list() };
    let place = all.ok()?.into_iter().find(|s| s.name == name)?.place;
    let across = |x: i32| place.x + ((x - on.x) as f32 * place.width as f32 / on.w as f32).round() as i32;
    let down = |y: i32| place.y + ((y - on.y) as f32 * place.height as f32 / on.h as f32).round() as i32;
    let (x, y) = (across(area.x), down(area.y));
    Some(Rect { x, y, w: across(area.x + area.w) - x, h: down(area.y + area.h) - y })
}

/// Where the pointer was in the area picker, the last time.
static POINTED: Mutex<Option<Pointed>> = Mutex::new(None);

pub fn pointed(at: Option<Pointed>) {
    *POINTED.lock().unwrap_or_else(PoisonError::into_inner) = at;
}

/// The same place in the desktop's units, else the middle of the first screen: for windows of an X server
/// that doesn't know where the pointer is, as Wayland's. None: it can be asked.
pub fn last_pointed() -> Option<(i32, i32)> {
    if !on_x11() || knows_pointer() {
        return None;
    }
    let screens = windows::screens().ok()?;
    let pointed = POINTED.lock().unwrap_or_else(PoisonError::into_inner).take();
    let found = pointed.and_then(|p| screens.iter().find(|s| s.name == p.screen).map(|s| (s, p.at)));
    let (screen, (across, down)) = found.or(screens.first().map(|s| (s, (0.5, 0.5))))?;
    let s = &screen.place;
    Some((s.x + (s.width as f32 * across) as i32, s.y + (s.height as f32 * down) as i32))
}

/// Opens such a window. The desktop chooses the screen for one without a place, and tells it only once
/// there is something to show: until then the window is small and see-through. `size` gets how many
/// pixels of the screen one of the window's is.
pub async fn open<V: Render>(title: &'static str, spot: Spot, keys: TakesKeys, size: impl FnOnce(f32) -> Size<Pixels>, cx: &mut AsyncApp, made: impl FnOnce(&mut Window, &mut App) -> gpui::Entity<V> + 'static) -> gpui::Result<WindowHandle<V>> {
    let near = match spot {
        Spot::At(at) => Some(at),
        Spot::Down(_) => None,
    };
    let (window, known) = make(title, near, keys, cx, made).await?;
    put(window.into(), near, size, cx, move |screen, size, k| match spot {
        Spot::At((x, y)) if known => (x as f32, y as f32),
        Spot::At(_) => (screen.place.x as f32, screen.place.y as f32),
        Spot::Down(down) => (screen.place.x as f32 + (screen.place.width as f32 - f32::from(size.width) * k) / 2.0, screen.place.y as f32 + down(screen, k)),
    })
    .await?;
    Ok(window)
}

/// Opens one that covers the area that `area` finds, in the desktop's units, on the screen with `near` or the one
/// the person works on. It takes the keys with a click.
pub async fn open_over<V: Render>(title: &'static str, near: Option<(i32, i32)>, cx: &mut AsyncApp, made: impl FnOnce(&mut Window, &mut App) -> gpui::Entity<V> + 'static, area: impl FnOnce(&Screen, &mut Window, &mut App) -> Rect) -> gpui::Result<WindowHandle<V>> {
    let (window, _) = make(title, near, TakesKeys::WithAClick, cx, made).await?;
    lay(window.into(), near, cx, |screen, window, cx| {
        let (area, k) = (area(screen, window, cx), units(window));
        ((area.x as f32, area.y as f32), gpui::size(px(area.w as f32 / k), px(area.h as f32 / k)))
    })
    .await?;
    Ok(window)
}

/// With whether there is a screen with the place `near`.
async fn make<V: Render>(title: &'static str, near: Option<(i32, i32)>, keys: TakesKeys, cx: &mut AsyncApp, made: impl FnOnce(&mut Window, &mut App) -> gpui::Entity<V> + 'static) -> gpui::Result<(WindowHandle<V>, bool)> {
    let known = near.and_then(|at| cx.update(|cx| screens(cx).into_iter().find(|on| holds(&on.screen, at))));
    let options = WindowOptions {
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.into()), ..Default::default() }),
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Transparent,
        is_resizable: false,
        is_minimizable: false,
        display_id: known.as_ref().and_then(|on| on.display),
        // (It never becomes the active window, and one that isn't gets at most 30 pictures a second otherwise.)
        inactive_frame_interval: None,
        ..Default::default()
    };
    let mut options = for_desktop(options);
    if let (WindowKind::LayerShell(layer), TakesKeys::Never) = (&mut options.kind, keys) {
        layer.keyboard_interactivity = KeyboardInteractivity::None;
    }
    Ok((cx.open_window(options, made).await?, known.is_some()))
}

/// Gives a window that was just opened its size and its place. X11 can choose the screen: the one with
/// `near`, else the one with the pointer. `at` gets the screen, the size and how
/// many units one of the window's is. Without a screen for it, the window goes.
pub async fn put(window: gpui::AnyWindowHandle, near: Option<(i32, i32)>, size: impl FnOnce(f32) -> Size<Pixels>, cx: &mut AsyncApp, at: impl FnOnce(&Screen, Size<Pixels>, f32) -> (f32, f32)) -> gpui::Result<()> {
    lay(window, near, cx, |screen, window, _| {
        let finer = FINER.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|f| f.0 == *screen).map_or(1.0, |f| f.1);
        let size = size(window.scale_factor() / finer);
        (at(screen, size, units(window)), size)
    })
    .await
}

/// The same. `find` gives the place in the desktop's units, and the size.
async fn lay(window: gpui::AnyWindowHandle, near: Option<(i32, i32)>, cx: &mut AsyncApp, find: impl FnOnce(&Screen, &mut Window, &mut App) -> ((f32, f32), Size<Pixels>)) -> gpui::Result<()> {
    let mut wanted = Some(find);
    crate::faults::background(cx.background_executor(), crate::faults::Code::Background, look_up_screens).await;
    // (A second at most.)
    for _ in 0..100 {
        let done = window.update(cx, |_, window, cx| {
            let Some(screen) = screen_of(window, near, cx) else { return false };
            if let Some(find) = wanted.take() {
                let (at, size) = find(&screen, window, cx);
                window.set_bounds(Bounds { origin: inside(&screen, at, window), size }, None);
                sharecrab_picker::feel_pointer(window);
                let measured = super::window::x11_number(window).map_or(Ok(()), windows::measure_again);
                measured.unwrap_or_else(|e| crate::applog::line(&format!("Error: the window may not take clicks: {e:#}")));
            }
            true
        });
        // (Or it was closed again.)
        if done.unwrap_or(true) {
            return Ok(());
        }
        cx.background_executor().timer(Duration::from_millis(10)).await;
    }
    window.update(cx, |_, window, _| window.remove_window())?;
    Err(sharecrab_linux::Error::msg("the desktop doesn't tell a screen for the window"))
}

/// A place as the desktop tells it, in the units of these windows. (An X server on Wayland counts in units of its own.)
pub fn in_our_units(place: Place) -> Place {
    if !on_x11() || knows_pointer() {
        return place;
    }
    let (real, ours) = (screens::list().unwrap_or_default(), windows::screens().unwrap_or_default());
    let middle = (place.x + place.width as i32 / 2, place.y + place.height as i32 / 2);
    let Some(on) = real.iter().find(|s| holds(s, middle)) else { return place };
    let Some(as_ours) = ours.iter().find(|s| s.name == on.name) else { return place };
    let k = as_ours.place.width as f32 / on.place.width.max(1) as f32;
    let at = |v: i32, from: i32, to: i32| to + ((v - from) as f32 * k).round() as i32;
    let long = |v: u32| (v as f32 * k).round() as u32;
    Place { x: at(place.x, on.place.x, as_ours.place.x), y: at(place.y, on.place.y, as_ours.place.y), width: long(place.width), height: long(place.height) }
}

/// Where a window over all others begins: see `open`. Smaller than a point of a screen with a large
/// scale, GNOME never shows it, also not once it is larger.
pub fn first_bounds() -> WindowBounds {
    WindowBounds::Windowed(Bounds { origin: Point::default(), size: gpui::size(px(8.0), px(8.0)) })
}
