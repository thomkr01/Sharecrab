//! Puts the windows of the picker over the screens, as each desktop allows it.

use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, AppContext as _, AsyncApp, Bounds, DisplayId, Entity, Size, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowKind,
    WindowOptions,
    layer_shell::{
        Anchor, KeyboardInteractivity, Layer, LayerShellNotSupportedError, LayerShellOptions,
    },
    point, px,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sharecrab_linux::{
    APP_ID, Place, Screen, around,
    windows::{self, Keyboard},
};
use uuid::Uuid;

use crate::draw::{Pane, Part, Shared, cancel};

/// The windows over the screens. [`Panes::close`] takes them away.
pub struct Panes {
    pub windows: Vec<WindowHandle<Pane>>,
}

/// X11 has one large screen for all monitors, and GPUI sees only that.
pub fn on_x11(cx: &App) -> bool {
    cx.compositor_name() == "X11"
}

fn close(windows: Vec<WindowHandle<Pane>>, cx: &mut AsyncApp) {
    for window in windows {
        // It can be gone already, for example with its screen.
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
}

impl Panes {
    pub async fn open(shared: &Entity<Shared>, cx: &mut AsyncApp) -> Result<Self> {
        let mut panes = Self {
            windows: Vec::new(),
        };
        let opened = if cx.update(|cx| on_x11(cx)) {
            panes.over_all(shared, cx).await
        } else {
            panes.over_each(shared, cx).await
        };
        match opened {
            Ok(()) => Ok(panes),
            Err(error) => {
                panes.close(cx);
                Err(error)
            }
        }
    }

    /// Closes the others, so that no other one can have the keys.
    pub fn keep_only(&mut self, window: WindowHandle<Pane>, cx: &mut AsyncApp) {
        let (kept, others) = std::mem::take(&mut self.windows)
            .into_iter()
            .partition(|pane| *pane == window);
        self.windows = kept;
        close(others, cx);
    }

    pub fn close(self, cx: &mut AsyncApp) {
        close(self.windows, cx);
    }

    async fn over_all(&mut self, shared: &Entity<Shared>, cx: &mut AsyncApp) -> Result<()> {
        let part =
            |(screen, found): (usize, Screen)| Part::new(screen, (found.place.x, found.place.y));
        let parts = screens(shared, cx).into_iter().enumerate().map(part);
        let parts = parts.collect();
        let display = cx.update(|cx| cx.primary_display());
        let display = display.context("X11 has no screen")?;
        let bounds = WindowBounds::Windowed(display.bounds());
        let window = open(shared, parts, WindowKind::PopUp, bounds, display.id(), cx).await?;
        self.windows.push(window);
        // No window manager looks after this window, so it asks for the keys itself.
        window.update(cx, |pane, window, cx| {
            pane.find_pointer(window, cx);
            pane.keyboard = Some(keyboard(window)?);
            Ok(())
        })?
    }

    async fn over_each(&mut self, shared: &Entity<Shared>, cx: &mut AsyncApp) -> Result<()> {
        let screens = screens(shared, cx);
        let displays = cx.update(|cx| displays(&screens, cx))?;
        let mut layers = true;
        for (screen, display) in displays.into_iter().enumerate() {
            let parts = vec![Part::new(screen, (0, 0))];
            if layers {
                // The desktop gives the size, because all four edges are held.
                let size = WindowBounds::Windowed(Bounds::default());
                match open(shared, parts.clone(), layer(), size, display, cx).await {
                    Ok(window) => {
                        self.windows.push(window);
                        continue;
                    }
                    Err(error) if error.is::<LayerShellNotSupportedError>() => {
                        if cx.update(|cx| shared.read(cx).is_live()) {
                            return self.above_wayland(shared, cx).await;
                        }
                        layers = false;
                    }
                    Err(error) => return Err(error),
                }
            }
            let place = screens[screen].place;
            let size = Size::new(px(place.width as f32), px(place.height as f32));
            let bounds = WindowBounds::Fullscreen(Bounds::new(Default::default(), size));
            let window = open(shared, parts, WindowKind::Normal, bounds, display, cx).await?;
            self.windows.push(window);
        }
        Ok(())
    }
}

impl Panes {
    /// GNOME has no layers, and paints black behind a window that fills its screen. A window of its X
    /// server can lie over all screens and stay see-through, but it never has the keyboard. A small
    /// window of the desktop itself, which nobody sees, gets the keys.
    async fn above_wayland(&mut self, shared: &Entity<Shared>, cx: &mut AsyncApp) -> Result<()> {
        let small = || {
            let size = Size::new(px(SMALL), px(SMALL));
            WindowBounds::Windowed(Bounds::new(Default::default(), size))
        };
        let keys = open(shared, Vec::new(), WindowKind::Normal, small(), None, cx).await?;
        self.windows.push(keys);
        // Without the keys, Escape would no longer end the picker, which lies over everything.
        keys.update(cx, |_, window, cx| {
            let shared = shared.clone();
            let mut had_them = window.is_window_active();
            cx.observe_window_activation(window, move |_, window, cx| {
                let has_them = window.is_window_active();
                if had_them && !has_them {
                    cancel(&shared, cx);
                }
                had_them = has_them;
            })
            .detach();
        })?;
        // The X server counts in pixels of its own.
        let there = windows::screens()?;
        let screens = screens(shared, cx).into_iter().map(|screen| {
            let found = there.iter().find(|there| there.name == screen.name);
            let found = found.context("the X server doesn't have this screen")?;
            let finer = found.pixels.0 as f32 / screen.pixels.0 as f32;
            anyhow::Ok((found.place, finer))
        });
        let screens: Vec<_> = screens.collect::<Result<_>>()?;
        let edges = |from: fn(&Place) -> i32, to: fn(&Place) -> i32| {
            let places = || screens.iter().map(|(place, _)| place);
            let from = places().map(from).min().unwrap_or_default();
            (from, places().map(to).max().unwrap_or_default() - from)
        };
        let (left, width) = edges(|p| p.x, |p| p.x + p.width as i32);
        let (top, height) = edges(|p| p.y, |p| p.y + p.height as i32);
        let parts = screens.iter().enumerate();
        let parts = parts.map(|(screen, (place, finer))| Part {
            finer: *finer,
            ..Part::new(screen, (place.x - left, place.y - top))
        });
        let parts = parts.collect();
        let window = open(shared, parts, WindowKind::PopUp, small(), None, cx).await?;
        self.windows.push(window);
        // How many pixels one of its units is, only the window knows.
        window.update(cx, |_, window, _| {
            let units = |pixels: i32| px(pixels as f32 / window.scale_factor());
            let origin = point(units(left), units(top));
            let size = Size::new(units(width), units(height));
            window.set_bounds(Bounds { origin, size }, None);
            let id = x11_number(window).context("the picker has no X11 window")?;
            windows::measure_again(id)
        })?
    }
}

/// The pointer can rest where this new window comes up: tells the window of it once it is shown.
pub fn feel_pointer(window: &Window) {
    // The next frame draws it, and the one after begins when the desktop has shown that.
    window.on_next_frame(|window, _| {
        window.on_next_frame(|_, cx| {
            cx.background_spawn(async {
                if let Err(error) = around::touch() {
                    log::warn!("a new window may not know of the pointer: {error:#}");
                }
            })
            .detach();
        });
    });
}

/// The keyboard for a window that no window manager looks after.
pub fn keyboard(window: &Window) -> Result<Keyboard> {
    Keyboard::give_to(x11_number(window).context("the picker has no X11 window")?)
}

fn x11_number(window: &Window) -> Option<u32> {
    match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Xcb(handle)) => Some(handle.window.get()),
        _ => None,
    }
}

/// How large a window is at first that gets its real size later. GNOME never shows a smaller one.
const SMALL: f32 = 8.;

fn screens(shared: &Entity<Shared>, cx: &AsyncApp) -> Vec<Screen> {
    shared.read_with(cx, |shared, _| shared.picking.desk.screens().to_vec())
}

/// Above everything, panels and fullscreen windows too.
fn layer() -> WindowKind {
    WindowKind::LayerShell(LayerShellOptions {
        namespace: "sharecrab-picker".into(),
        layer: Layer::Overlay,
        anchor: Anchor::all(),
        // Do not make room for panels, lie over them.
        exclusive_zone: Some(px(-1.)),
        keyboard_interactivity: KeyboardInteractivity::Exclusive,
        ..Default::default()
    })
}

/// GPUI's display for each screen.
fn displays(screens: &[Screen], cx: &App) -> Result<Vec<DisplayId>> {
    let found: Vec<_> = screens
        .iter()
        .map(|screen| display_of(screen, cx))
        .collect::<Result<_>>()?;
    ensure!(!found.is_empty(), "no screen is on");
    Ok(found)
}

/// GPUI's display for a screen, on Wayland. The name is the only thing that both
/// know for sure: some desktops tell GPUI the same place for all displays.
pub fn display_of(screen: &Screen, cx: &App) -> Result<DisplayId> {
    let name = Uuid::new_v5(&Uuid::NAMESPACE_DNS, screen.name.as_bytes());
    cx.displays()
        .iter()
        .find(|display| display.uuid().is_ok_and(|uuid| uuid == name))
        .map(|display| display.id())
        .with_context(|| format!("there is no window for the screen {}", screen.name))
}

async fn open(
    shared: &Entity<Shared>,
    parts: Vec<Part>,
    kind: WindowKind,
    bounds: WindowBounds,
    display: impl Into<Option<DisplayId>>,
    cx: &mut AsyncApp,
) -> Result<WindowHandle<Pane>> {
    let options = WindowOptions {
        app_id: Some(APP_ID.into()),
        titlebar: None,
        window_decorations: Some(WindowDecorations::Server),
        window_bounds: Some(bounds),
        display_id: display.into(),
        kind,
        window_background: if shared.read_with(cx, |shared, _| shared.is_live()) {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        },
        ..Default::default()
    };
    let shared = shared.clone();
    cx.open_window(options, |window, cx| {
        let closing = shared.clone();
        window.on_window_should_close(cx, move |_, cx| {
            cancel(&closing, cx);
            // The picker closes all its windows together.
            false
        });
        feel_pointer(window);
        cx.new(|cx| Pane::new(shared, parts, window, cx))
    })
    .await
}
