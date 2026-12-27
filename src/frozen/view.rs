//! What lies over the frozen screen while its area is drawn on: the editor's picture in the area, the
//! grips around it, its size and the bar.

use super::area::{self, Area, Grip};
use super::{Does, Drawn, End, On};
use crate::capture;
use crate::editor::{Editor, Fit, Outcome, Tool};
use crate::icons::{geo::*, *};
use crate::settings::Settings;
use crate::style::*;
use crate::tasks::Shared;
use gpui::{canvas, div, prelude::*, px, size, AnyElement, App, AvailableSpace, Context, CursorStyle, DispatchPhase, Entity, KeyDownEvent, MouseButton, MouseDownEvent, SharedString, Window};
use std::sync::Arc;

/// How far beside an edge of the area it's still caught.
const REACH: f32 = 6.0;
/// The side of a corner's grip, that lies over the edges' ends.
const CORNER: f32 = 16.0;
/// A grip as it's drawn.
const GRIP: f32 = 7.0;
/// From the area to the bar and to its size.
const APART: f32 = 8.0;
const EDGE: f32 = 2.0;

pub struct Frozen {
    editor: Entity<Editor>,
    area: Area,
    on: On,
    shared: Arc<Shared>,
    tell: async_channel::Sender<()>,
    /// Esc or the cross was pressed with something drawn: once more drops it.
    leaving: bool,
    /// The same until the mouse button that is down now was pressed.
    was_leaving: bool,
}

impl Frozen {
    pub fn new(mut editor: Editor, area: capture::Rect, on: On, shared: Arc<Shared>, tell: async_channel::Sender<()>, cx: &mut Context<Self>) -> Frozen {
        let (w, h) = on.size;
        editor.begin_with(&shared.settings());
        let editor = cx.new(|_| editor);
        cx.subscribe(&editor, |f, _, out: &Outcome, cx| f.hear(out, cx)).detach();
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        let me = cx.entity_id();
        cx.on_release(move |f, cx| {
            if super::NOW.open().is_some_and(|view| view.entity_id() == me) {
                f.screen_went(cx);
            }
            let style = f.editor.update(cx, |e, cx| {
                e.free(cx);
                e.style_left()
            });
            style.into_iter().for_each(|style| f.keep(|s| s.editor_style = Some(style)));
        })
        .detach();
        let area = Area::new(area, capture::Rect { x: 0, y: 0, w, h });
        Frozen { editor, area, on, shared, tell, leaving: false, was_leaving: false }
    }

    fn hear(&mut self, out: &Outcome, cx: &mut Context<Self>) {
        let (picture, does) = match out {
            Outcome::Done(p) => (p, Does::Steps),
            Outcome::SaveOnly(p) => (p, Does::Save),
            Outcome::Copy(p) => (p, Does::Copy),
            Outcome::Upload(p) => (p, Does::Upload),
            // (Only the editor's own bar has that.)
            Outcome::Pin(_) => return,
            Outcome::Close => return self.leave(cx),
            Outcome::Remember => return self.keep(self.editor.read(cx).choices()),
            Outcome::Style(style) => return self.keep(|s| s.editor_style = Some(*style)),
        };
        self.end(Some((picture.clone(), does)), false, cx);
    }

    /// Puts it into the settings.
    fn keep(&self, change: impl FnOnce(&mut Settings)) {
        let kept = self.shared.settings.lock().ok().and_then(|mut s| {
            let before = s.clone();
            change(&mut s);
            (*s != before).then(|| s.clone())
        });
        kept.iter().for_each(|s| s.save());
    }

    fn end(&mut self, with: Option<(image::RgbaImage, Does)>, leaving: bool, cx: &App) {
        let edited = |picture: &_| !self.editor.read(cx).is_original(picture);
        let drawn = with.map(|(picture, does)| Drawn { area: self.area.rect(), end: End { edited: edited(&picture), does, leaving }, picture });
        super::NOW.end(drawn);
        self.over();
    }

    /// Wakes who waits. (Once is enough.)
    fn over(&self) {
        let _ = self.tell.try_send(());
    }

    fn finish(&mut self, does: Does, cx: &mut Context<Self>) {
        let picture = self.editor.update(cx, |e, _| e.finish());
        self.end(Some((picture, does)), false, cx);
    }

    /// The window goes with its screen, before the drawing was over: what is drawn is kept.
    fn screen_went(&mut self, cx: &mut App) {
        if self.editor.read(cx).unsaved() {
            let picture = self.editor.update(cx, |e, _| e.finish());
            self.end(Some((picture, Does::Steps)), false, cx);
        }
    }

    /// Takes it as it is, as Sharecrab ends.
    pub fn finish_now(&mut self, cx: &mut Context<Self>) {
        // (Asked again and again until it's over.)
        if super::NOW.open().is_none() {
            return;
        }
        let picture = self.editor.update(cx, |e, _| e.finish());
        self.end(Some((picture, Does::Steps)), true, cx);
    }

    /// The picture as it is and whether something was drawn. Who waits is told that it's over.
    pub fn take(&mut self, cx: &mut Context<Self>) -> (image::RgbaImage, bool) {
        self.over();
        self.editor.update(cx, |e, _| {
            let picture = e.finish();
            let edited = !e.is_original(&picture);
            (picture, edited)
        })
    }

    /// Esc or the cross: what is drawn is dropped only when it's pressed twice.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if self.leaving || !self.editor.read(cx).unsaved() {
            return self.end(None, false, cx);
        }
        self.leaving = true;
        cx.notify();
    }

    /// Any press of the mouse goes on with the drawing, but the second one on the cross ends it.
    fn cross(&mut self, cx: &mut Context<Self>) {
        self.leaving |= self.was_leaving;
        self.leave(cx);
    }

    fn key(&mut self, e: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        let (k, held) = (&e.keystroke, e.is_held);
        if for_control(e, window, cx) || in_text(window) || k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            return;
        }
        let far = if k.modifiers.shift { 10 } else { 1 };
        match k.key.as_str() {
            // (Still down from what came before: not meant for this.)
            "enter" | "escape" if held => return,
            "enter" => self.finish(Does::Steps, cx),
            "escape" => self.leave(cx),
            "left" => self.area.nudge((-far, 0)),
            "right" => self.area.nudge((far, 0)),
            "up" => self.area.nudge((0, -far)),
            "down" => self.area.nudge((0, far)),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Pulls the area with the pointer.
    fn puller(&self, grip: Grip, scale: f32, cx: &Context<Self>) -> Pad {
        let (on, cursor) = (self.on.at(scale), cursor(grip));
        let touch = cx.processor(move |f: &mut Self, t: Touch, _, cx| {
            let at = on.pixel(t.at);
            match (t.press, t.button) {
                (Press::Down, MouseButton::Left) => f.area.hold(grip, at),
                (Press::Drag, MouseButton::Left) => f.area.pull(at),
                (Press::Up, _) => f.area.let_go(),
                _ => {}
            }
            crate::sys::window::own_cursor(Some(cursor));
            if t.press != Press::Over {
                cx.notify();
            }
        });
        pad(SharedString::from(format!("{grip:?}")), |_, _, _| {}, touch).cursor(cursor)
    }

    /// The bar: what to draw with, and what to do with the picture. On a narrow screen it has more lines.
    fn bar(&self, widest: f32, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity();
        let ways = Does::ALL.map(|does| {
            let (me, (label, tip)) = (me.clone(), does.button());
            let button = btn(label).tip(tip).click(move |_, cx| me.update(cx, |f, cx| f.finish(does, cx)));
            if does == Does::Steps { button.main() } else { button }
        });
        let close = cx.entity();
        let ends = row()
            .flex_none()
            .children(ways)
            .child(btn("✖").id("close").size(SIGN_BUTTON.0, SIGN_BUTTON.1).tip("Close without a picture (Esc)").click(move |_, cx| close.update(cx, |f, cx| f.cross(cx))));
        let (tools, choices) = self.editor.update(cx, |e, cx| {
            let tools = row().flex_none().child(e.tool_buttons(cx, |t| t != Tool::Crop, true)).child(e.undo_buttons(cx, true));
            (tools, row().flex_none().child(e.colors(cx)).child(e.style_controls(cx)))
        });
        let lines = col().gap(px(SPACE_S)).child(wrap().justify_between().child(tools).child(ends)).child(choices);
        let p = pal();
        div().id("frozen-bar").occlude().flex_none().max_w(px(widest)).p(px(SPACE_M)).rounded(px(ROUND_LARGE)).bg(p.window).border_1().border_color(p.sep).shadow_md().child(lines).into_any_element()
    }

    /// The area's size, and what moves the area.
    fn size(&self, scale: f32, cx: &Context<Self>) -> AnyElement {
        let r = self.area.rect();
        let says = if self.leaving { "Press again to drop what you drew".into() } else { format!("{} × {}", r.w, r.h) };
        let back = row().occlude().relative().flex_none().px(px(SPACE_M)).py(px(SPACE_XS)).rounded(px(ROUND_SMALL)).bg(LABEL_BACK).text_color(Color32::WHITE);
        back.child(says).child(div().absolute().inset_0().child(self.puller(Grip::All, scale, cx))).into_any_element()
    }
}

impl Render for Frozen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        begin_view(window);
        let scale = window.scale_factor();
        let on = self.on.at(scale);
        crate::onscreen::lies_over(window, self.on.screens.iter().map(|s| on.rect(*s).into()).collect());
        let chosen = self.area.rect();
        let at = on.rect(chosen);
        let screen = self.on.screen_of(chosen);
        let grips = Grip::SIDES.map(|g| spot(reach_of(g, at)).occlude().child(self.puller(g, scale, cx)));
        let (bar, size) = (self.bar(screen.w as f32 * on.scale, cx), self.size(scale, cx));
        // The bar has the first choice, and the size goes where the bar isn't.
        let places = move |sizes: [Vec2; 2]| {
            let pixels = |v: f32| (v / on.scale).ceil() as i32;
            let mut taken = None;
            [(sizes[0], true), (sizes[1], false)].map(|(size, under)| {
                let (w, h) = (pixels(size.x), pixels(size.y));
                let (x, y) = area::beside(chosen, (w, h), pixels(APART), screen, under, taken);
                taken = Some(capture::Rect { x, y, w, h });
                on.place((x, y))
            })
        };
        let (w, h) = self.on.size;
        let over = self.editor.update(cx, |e, cx| {
            e.fit = Fit::Fixed { at: on.rect(capture::Rect { x: 0, y: 0, w, h }), scale: on.scale };
            e.part = Some(Rect::from_min_size(pos2(chosen.x as f32, chosen.y as f32), vec2(chosen.w as f32, chosen.h as f32)));
            let drawn = e.canvas(window, cx);
            e.frame(window, cx).size_full().child(spot(at).flex().child(drawn))
        });
        let over = over.child(edge(at)).children(grips).child(put([bar, size], places));
        crate::titlebar::sheet()
            .bg(Color32::TRANSPARENT)
            .id("frozen")
            .relative()
            .capture_key_down(cx.listener(|f, e, w, cx| {
                f.was_leaving = false;
                if walk(e, w, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|f, e, window, cx| f.key(e, window, cx)))
            .child(every_press(cx.entity()))
            .child(over)
    }
}

/// Hears each press of the mouse first, also one on the bar and the grips: `capture_any_mouse_down` misses
/// those, as they lie over the rest.
fn every_press(frozen: Entity<Frozen>) -> impl IntoElement {
    let hear = move |_, (), window: &mut Window, _: &mut App| {
        window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                mouse_used();
                frozen.update(cx, |f, cx| {
                    f.was_leaving = std::mem::take(&mut f.leaving);
                    cx.notify();
                });
            }
        });
    };
    canvas(|_, _, _| (), hear).absolute().size_0()
}

fn spot(r: Rect) -> gpui::Div {
    div().absolute().left(px(r.min.x)).top(px(r.min.y)).w(px(r.width())).h(px(r.height()))
}

/// Laid out first and then put where `at` says for their sizes.
fn put<const N: usize>(mut all: [AnyElement; N], at: impl FnOnce([Vec2; N]) -> [Pos2; N] + 'static) -> impl IntoElement {
    let lay = move |_, window: &mut Window, cx: &mut App| {
        let sizes = all.each_mut().map(|what| {
            let took = what.layout_as_root(size(AvailableSpace::MaxContent, AvailableSpace::MaxContent), window, cx);
            vec2(took.width.into(), took.height.into())
        });
        for (what, at) in all.iter_mut().zip(at(sizes)) {
            what.prepaint_at(at.into(), window, cx);
        }
        all
    };
    canvas(lay, |_, all, window, cx| all.into_iter().for_each(|mut what| what.paint(window, cx))).absolute().inset_0()
}

fn cursor(grip: Grip) -> CursorStyle {
    match grip {
        Grip::All => CursorStyle::OpenHand,
        Grip::Side(0, _) => CursorStyle::ResizeUpDown,
        Grip::Side(_, 0) => CursorStyle::ResizeLeftRight,
        Grip::Side(x, y) if x == y => CursorStyle::ResizeUpLeftDownRight,
        Grip::Side(..) => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// The middle of a side, or a corner.
fn point_of(grip: Grip, r: Rect) -> Pos2 {
    let Grip::Side(x, y) = grip else { return r.center() };
    r.center() + vec2(x as f32 * r.width() / 2.0, y as f32 * r.height() / 2.0)
}

/// Where the pointer catches it: a side all along.
fn reach_of(grip: Grip, r: Rect) -> Rect {
    let size = match grip {
        Grip::Side(0, _) => vec2(r.width(), 2.0 * REACH),
        Grip::Side(_, 0) => vec2(2.0 * REACH, r.height()),
        _ => vec2(CORNER, CORNER),
    };
    Rect::from_center_size(point_of(grip, r), size)
}

/// The line around the area, just outside it, with its grips.
fn edge(r: Rect) -> impl IntoElement {
    let paint = move |_, _: (), window: &mut Window, cx: &mut App| {
        let (mut b, accent) = (Brush { window, cx }, screen_accent());
        b.edge(r.expand(EDGE), 0.0, EDGE, accent);
        for g in Grip::SIDES {
            b.rect(Rect::from_center_size(point_of(g, r), vec2(GRIP, GRIP)), 0.0, Color32::WHITE, 1.0, accent);
        }
    };
    canvas(|_, _, _| (), paint).absolute().inset_0()
}
