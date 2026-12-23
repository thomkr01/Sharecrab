//! Puts the windows of the picker over the screens, as each desktop allows it.

use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, AppContext as _, AsyncApp, Bounds, DisplayId, Entity, Size, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions,
    layer_shell::{
        Anchor, KeyboardInteractivity, Layer, LayerShellNotSupportedError, LayerShellOptions,
    },
    px,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sharecrab_linux::{APP_ID, Screen, windows::Keyboard};
use uuid::Uuid;

use crate::draw::{Pane, Part, Shared, cancel};

/// The windows over the screens. [`Panes::close`] takes them away.
pub struct Panes {
    windows: Vec<WindowHandle<Pane>>,
    _keyboard: Option<Keyboard>,
}

/// X11 has one large screen for all monitors, and GPUI sees only that.
pub fn on_x11(cx: &App) -> bool {
    cx.compositor_name() == "X11"
}

impl Panes {
    pub async fn open(shared: &Entity<Shared>, cx: &mut AsyncApp) -> Result<Self> {
        let mut panes = Self {
            windows: Vec::new(),
            _keyboard: None,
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

    pub fn close(self, cx: &mut AsyncApp) {
        for window in self.windows {
            // It can be gone already, for example with its screen.
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
    }

    async fn over_all(&mut self, shared: &Entity<Shared>, cx: &mut AsyncApp) -> Result<()> {
        let part = |(screen, found): (usize, Screen)| Part {
            screen,
            at: (found.place.x, found.place.y),
        };
        let parts = screens(shared, cx).into_iter().enumerate().map(part);
        let parts = parts.collect();
        let display = cx.update(|cx| cx.primary_display());
        let display = display.context("X11 has no screen")?;
        let bounds = WindowBounds::Windowed(display.bounds());
        let window = open(shared, parts, WindowKind::PopUp, bounds, display.id(), cx).await?;
        self.windows.push(window);
        // No window manager looks after this window, so it asks for the keys itself.
        let id = window.update(cx, |pane, window, cx| {
            pane.find_pointer(window, cx);
            match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
                Ok(RawWindowHandle::Xcb(handle)) => Some(handle.window.get()),
                _ => None,
            }
        })?;
        self._keyboard = Some(Keyboard::give_to(
            id.context("the picker has no X11 window")?,
        )?);
        Ok(())
    }

    async fn over_each(&mut self, shared: &Entity<Shared>, cx: &mut AsyncApp) -> Result<()> {
        let screens = screens(shared, cx);
        let displays = cx.update(|cx| displays(&screens, cx))?;
        let mut layers = true;
        for (screen, display) in displays.into_iter().enumerate() {
            let parts = vec![Part { screen, at: (0, 0) }];
            if layers {
                // The desktop gives the size, because all four edges are held.
                let size = WindowBounds::Windowed(Bounds::default());
                match open(shared, parts.clone(), layer(), size, display, cx).await {
                    Ok(window) => {
                        self.windows.push(window);
                        continue;
                    }
                    Err(error) if error.is::<LayerShellNotSupportedError>() => layers = false,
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
    display: DisplayId,
    cx: &mut AsyncApp,
) -> Result<WindowHandle<Pane>> {
    let options = WindowOptions {
        app_id: Some(APP_ID.into()),
        titlebar: None,
        window_decorations: Some(WindowDecorations::Server),
        window_bounds: Some(bounds),
        display_id: Some(display),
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
        cx.new(|cx| Pane::new(shared, parts, window, cx))
    })
    .await
}
