//! A still picture in the viewer: all of it as large as the window allows, or at another size and moved along.

use super::{Media, Viewer};
use crate::icons::{geo::*, pad, weak, Brush, Fitted, Press, Tipped, Touch};
use crate::zoom::{self, Key, Pixels};
use gpui::{div, img, prelude::*, Context, CursorStyle, Div, MouseButton, ObjectFit, PinchEvent, ScrollEvent, StyledImage};
use std::sync::Arc;

/// Moved less than this, in points of the window, a press is still a click.
const SLIP: f32 = 3.0;

impl Viewer {
    /// The picture, when it's one that can be looked at nearer. (An animation plays as it is.)
    fn photo(&self) -> Option<&Fitted> {
        match &self.media {
            Media::Picture(p) if p.full.frame_count() == 1 => Some(p),
            _ => None,
        }
    }

    /// The picture on its stage, or an animation that isn't a file for the player.
    pub(super) fn picture(&self, stage: Div, image: &Fitted, cx: &Context<Self>) -> Div {
        let still = self.photo().is_some();
        // (An id of its own: an animation's place in its frames is kept under it.)
        let whole = || img(image.drawn().clone()).id(("photo", Arc::as_ptr(&image.full) as usize)).size_full().object_fit(ObjectFit::Contain);
        stage.when(!still || !self.look.zoomed(), |d| d.child(whole())).when(still, |d| d.child(self.hold(image, cx)))
    }

    /// Lies over the picture: moves it, and draws what can be seen of it when it's nearer than all of it.
    fn hold(&self, image: &Fitted, cx: &Context<Self>) -> impl IntoElement {
        let (size, near) = ([image.size().0, image.size().1], self.look.zoomed().then(|| Pixels::Shown(image.full.clone())));
        let view = cx.weak_entity();
        let paint = move |b: &mut Brush, area: Rect, _: bool| {
            let Brush { window, cx } = b;
            let _ = view.update(&mut **cx, |view, cx| {
                let before = view.look.view;
                view.look.place(size, area, window.scale_factor());
                if view.look.view != before {
                    // (How large it is stands in the bar.)
                    window.request_animation_frame();
                }
                if let Some(near) = &near {
                    Brush { window, cx }.clip(area, |b| view.look.paint_near(b, near));
                }
            });
        };
        let touch = cx.listener(|view, t: &Touch, _, cx| {
            view.touched(t);
            crate::sys::window::own_cursor(Some(view.hand()));
            if t.press != Press::Over {
                cx.notify();
            }
        });
        div().absolute().inset_0().child(pad("photo-hold", paint, move |t, window, cx| touch(&t, window, cx)).cursor(self.hand()))
    }

    fn hand(&self) -> CursorStyle {
        match (self.look.moving(), self.look.has_more()) {
            (true, _) => CursorStyle::ClosedHand,
            (false, true) => CursorStyle::OpenHand,
            _ => CursorStyle::Arrow,
        }
    }

    fn touched(&mut self, t: &Touch) {
        if !matches!(t.button, MouseButton::Left | MouseButton::Middle) {
            return;
        }
        match t.press {
            Press::Down => {
                self.pressed = t.at;
                self.look.move_with(Some(t.at));
            }
            Press::Drag if self.look.moving() => {
                self.look.move_with(Some(t.at));
                // The next press goes on moving it, and isn't the second one of a double-click.
                self.clicked &= t.at.distance(self.pressed) < SLIP;
            }
            Press::Up => self.look.move_with(None),
            Press::Drag | Press::Over => {}
        }
    }

    pub(super) fn zoom_key(&mut self, key: Key) {
        if self.photo().is_some() {
            self.look.key(key);
        }
    }

    /// The wheel, two fingers and a pinch on this are for the picture.
    pub(super) fn looks<E: InteractiveElement>(over: E, cx: &Context<Self>) -> E {
        let wheel = cx.listener(|view, e: &ScrollEvent, window, cx| {
            if view.photo().is_some() {
                view.look.wheel(e, cx.entity_id(), window, cx);
                cx.notify();
            }
        });
        let pinch = cx.listener(|view, e: &PinchEvent, _, cx| {
            if view.photo().is_some() {
                view.look.pinch(e);
                cx.notify();
            }
        });
        over.on_scroll(wheel).on_pinch(pinch)
    }

    /// "63%", in the bar.
    pub(super) fn shown_size(&self) -> Option<impl IntoElement> {
        self.photo().map(|_| weak(self.look.percent()).id("shown-size").tip(zoom::tip("the mouse")))
    }
}
