//! The windows of the picker once an area is chosen: they close, or stay for the person to draw on it.

use gpui::{AnyView, App, AsyncApp, Entity, RenderImage, Window, WindowHandle};
use std::sync::Arc;

use crate::{
    desk::{Area, Rect},
    draw::{Pane, Shared},
    on_x11,
    open::Panes,
};

/// The windows, with an area chosen in them.
pub(crate) struct Open {
    pub shared: Entity<Shared>,
    pub panes: Panes,
}

impl Open {
    pub fn draws(&self, cx: &AsyncApp) -> bool {
        self.shared
            .read_with(cx, |shared, _| shared.picking.draws())
    }

    pub fn close(self, cx: &mut AsyncApp) {
        cx.update(|cx| {
            for frame in self.shared.read(cx).frames.clone() {
                cx.drop_image(frame, None);
            }
        });
        self.panes.close(cx);
    }

    /// Keeps the window that shows all of the area, if that is drawn on and there is one. Gives
    /// everything that can become a part of the picture, too. The other windows close.
    pub fn stay(mut self, area: Area, draws: bool, cx: &mut AsyncApp) -> Option<(Area, Staying)> {
        let found = draws.then(|| self.place(area, cx)).flatten();
        let Some((all, window, at)) = found else {
            self.close(cx);
            return None;
        };
        self.panes.keep_only(window, cx);
        let (part, screens, frame) = self.shared.update(cx, |shared, cx| {
            shared.stays = Some(area);
            cx.notify();
            let inside = |part: Rect| Rect {
                x: part.x - all.part.x,
                y: part.y - all.part.y,
                ..part
            };
            let desk = &shared.picking.desk;
            let screens = (0..desk.screens().len()).filter_map(|screen| {
                let part = desk.whole_screen(screen);
                let shown = desk.area_from(Area { screen, part }, all.screen);
                shown.overlap(&all.part).map(inside)
            });
            let whole = desk.whole_screen(all.screen) == all.part;
            (inside(area.part), screens.collect(), shared.frames.get(all.screen).filter(|_| whole).cloned())
        });
        let staying = Staying {
            part,
            screens,
            frame,
            window,
            at,
            open: self,
        };
        Some((all, staying))
    }

    /// Everything around the area that its window can show, that window, and where it begins there.
    fn place(&self, area: Area, cx: &AsyncApp) -> Option<(Area, WindowHandle<Pane>, Corner)> {
        // On X11 one window shows all screens, in the same pixels.
        let over_all = cx.update(|cx| on_x11(cx));
        let all = self.shared.read_with(cx, |shared, _| {
            let desk = &shared.picking.desk;
            let own = desk.whole_screen(area.screen);
            let part = if own.overlap(&area.part) == Some(area.part) {
                own
            } else {
                desk.bounds(area.screen)
            };
            let all = Area { part, ..area };
            let same = desk.cut_size(all) == (part.width as u32, part.height as u32);
            (part == own || (over_all && same)).then_some(all)
        })?;
        self.panes.windows.iter().find_map(|window| {
            let part = window
                .read_with(cx, |pane, _| {
                    let part = pane.parts.iter().find(|part| part.screen == all.screen);
                    part.copied()
                })
                .ok()??;
            let from = |begins: i32, at: i32| begins + (at as f32 * part.finer).round() as i32;
            let at = Corner {
                at: (from(part.at.0, all.part.x), from(part.at.1, all.part.y)),
                finer: part.finer,
            };
            Some((all, *window, at))
        })
    }
}

/// Where a picture begins in a window, in the window's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub at: (i32, i32),
    /// How many of those one pixel of the picture is.
    pub finer: f32,
}

/// The windows stay over the screens. They show what is around the area, and `show` puts something
/// over that.
pub struct Staying {
    /// The area, in the pixels of the picture that came with this.
    pub part: Rect,
    /// The screens in that picture, in its pixels.
    pub screens: Vec<Rect>,
    /// That picture as it is on the graphics card already.
    pub frame: Option<Arc<RenderImage>>,
    window: WindowHandle<Pane>,
    at: Corner,
    open: Open,
}

impl Staying {
    pub fn show(
        &self,
        view: impl FnOnce(Corner, &mut Window, &mut App) -> AnyView,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<()> {
        self.window.update(cx, |pane, window, cx| {
            pane.over = Some(view(self.at, window, cx));
            cx.notify();
        })
    }

    pub fn close(self, cx: &mut AsyncApp) {
        self.open.close(cx);
    }
}
