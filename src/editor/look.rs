//! The editor's picture as it is looked at: from places in the window to places in the picture and back, and
//! what is near on the screen. Only here it matters how near it is, never for what's drawn or saved.

use super::{Editor, Fit, CATCH};
use crate::icons::geo::*;
use crate::zoom::{Key, Zoomed};
use gpui::{Context, InteractiveElement, Modifiers};

impl Editor {
    pub(super) fn to_screen(&self, p: Pos2) -> Pos2 {
        self.look.to_screen(p)
    }

    pub(super) fn to_img(&self, p: Pos2) -> Pos2 {
        let area = self.area();
        self.look.under(p).max(area.min).min(area.max)
    }

    /// How near counts for a pick: a few screen points, in picture pixels.
    pub(super) fn tol(&self) -> f32 {
        7.0 / self.look.view.1
    }

    /// How near a guideline catches, in picture pixels.
    pub(super) fn catch(&self) -> f32 {
        CATCH / self.look.view.1
    }

    /// Smaller than this, in picture pixels, a drag was only a slip.
    pub(super) fn slip(&self) -> f32 {
        (3.0 / self.look.view.1).min(3.0)
    }

    /// What can be seen of what is drawn on (picture pixels).
    pub(super) fn seen(&self) -> Rect {
        let area = self.area();
        self.look.seen().map(|r| r.intersect(area)).filter(Rect::is_positive).unwrap_or(area)
    }

    pub(super) fn place(&mut self, canvas: Rect, ppp: f32) {
        match self.fit {
            Fit::Canvas => self.look.place([self.base.width(), self.base.height()], canvas, ppp),
            Fit::Fixed { at, scale } => self.look.put((at, scale), canvas, ppp),
        }
    }

    /// A key with Ctrl. Whether there is something to zoom.
    pub(super) fn zoom_key(&mut self, key: Key) -> bool {
        // (While the mouse draws, only the wheel moves the picture: that knows where the pointer is.)
        self.look.can_zoom() && (self.press.is_some() || self.look.key(key))
    }

    /// The picture is looked at in another way. What is being drawn or dragged goes on to what is under the
    /// pointer then.
    pub(super) fn look_at(&mut self, at: Pos2, mods: Modifiers, change: impl FnOnce(&mut Zoomed)) {
        // (A press that isn't a drag yet would begin at another place.)
        if !self.look.can_zoom() || matches!(self.press, Some((_, false))) {
            return;
        }
        change(&mut self.look);
        self.drag_on(at, mods);
    }

    /// The picture moves with the wheel's glide.
    pub(super) fn glide(&mut self, at: Pos2, mods: Modifiers) {
        if self.look.follow() {
            self.drag_on(at, mods);
        }
    }

    fn drag_on(&mut self, at: Pos2, mods: Modifiers) {
        if self.press.is_some() {
            self.guide_lines.clear();
            self.drag(at, mods);
        }
    }

    /// The wheel and a pinch on what lies over the picture are for the picture.
    pub(super) fn looks(over: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        let wheel = cx.listener(|e, s: &gpui::ScrollEvent, window, cx| {
            e.look_at(s.position.into(), s.modifiers, |look| look.wheel(s, cx.entity_id(), window, cx));
            cx.notify();
        });
        let pinch = cx.listener(|e, p: &gpui::PinchEvent, _, cx| {
            e.look_at(p.position.into(), p.modifiers, |look| look.pinch(p));
            cx.notify();
        });
        over.on_scroll(wheel).on_pinch(pinch)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Kind, Shape, Tool};
    use super::*;
    use crate::icons::{Press, Touch};
    use gpui::{MouseButton, ScrollDelta, ScrollEvent};

    /// As in src/zoom.rs.
    const MOST: f32 = 16.0;
    const STEP: f32 = 1.25;
    const LINES: f32 = 3.0;
    const BESIDE: f32 = 4.0;

    const AREA: Rect = Rect::from_min_max(pos2(13.0, 97.0), pos2(913.0, 697.0));
    const CTRL: Modifiers = Modifiers { control: true, alt: false, shift: false, platform: false, function: false };

    fn editor(w: u32, h: u32, ppp: f32) -> Editor {
        let mut e = Editor::new(image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 7) as u8, (y * 5) as u8, (x ^ y) as u8, 255])), None, None);
        e.guides = false;
        e.place(AREA, ppp);
        e
    }

    /// The wheel turned this many steps, at a place in the window.
    fn turn(e: &mut Editor, at: Pos2, across: f32, up: f32, modifiers: Modifiers) {
        for _ in 0..(across.abs().max(up.abs()).ceil() as u32) {
            let one = |all: f32| all / across.abs().max(up.abs()).ceil() * LINES;
            let delta = ScrollDelta::Lines(gpui::point(one(across), one(up)));
            wheel(e, &ScrollEvent { position: at.into(), delta, modifiers, ..Default::default() });
        }
    }

    fn wheel(e: &mut Editor, s: &ScrollEvent) {
        e.look_at(s.position.into(), s.modifiers, |look| look.wheel_for_test(s, 1.0));
    }

    fn mouse(e: &mut Editor, press: Press, button: MouseButton, at: Pos2) {
        e.touch(Touch { press, at, rect: AREA, button, clicks: 1, mods: Modifiers::default() });
    }

    fn pull(e: &mut Editor, from: Pos2, to: Pos2) {
        mouse(e, Press::Down, MouseButton::Left, from);
        mouse(e, Press::Drag, MouseButton::Left, to);
        mouse(e, Press::Up, MouseButton::Left, to);
    }

    /// What's under the pointer stays there at every zoom and on every screen, on whole pixels of the screen.
    #[test]
    fn it_zooms_at_the_pointer() {
        for ppp in [1.0, 1.25, 1.5, 2.0] {
            for (w, h) in [(3840, 2160), (700, 9000), (40, 30)] {
                let mut e = editor(w, h, ppp);
                let first = e.look.view;
                let at = e.to_screen(pos2(w as f32 * 0.4, h as f32 * 0.6));
                for up in [[1.0; 6], [0.3; 6], [1.0; 6], [-1.0; 6], [1.0; 6], [-0.2; 6]].concat() {
                    let (before, was) = (e.look.under(at), e.look.view.0);
                    turn(&mut e, at, 0.0, up, CTRL);
                    let (r, scale) = e.look.view;
                    assert!(e.look.scale() <= MOST + 0.01);
                    // (Half a pixel before and after. Where the picture is smaller than its area, it's in the middle.)
                    let off = (e.look.under(at) - before) * scale * ppp;
                    let free = |size: f32, room: f32, was: f32| size > room - 2.0 * BESIDE && was > room - 2.0 * BESIDE;
                    if free(r.width(), AREA.width(), was.width()) && up > 0.0 {
                        assert!(off.x.abs() <= 1.2, "{off:?} at {ppp}, {w}x{h}, {up}");
                    }
                    if free(r.height(), AREA.height(), was.height()) && up > 0.0 {
                        assert!(off.y.abs() <= 1.2, "{off:?} at {ppp}, {w}x{h}, {up}");
                    }
                    for v in [r.min.x * ppp, r.min.y * ppp] {
                        assert!((v - v.round()).abs() < 0.02, "between two pixels of the screen");
                    }
                    let p = pos2(w as f32 * 0.3, h as f32 * 0.9);
                    assert!(e.to_img(e.to_screen(p)).distance(p) * scale * ppp < 0.1);
                }
                // There and back many times, it's still the same place.
                turn(&mut e, at, 0.0, -60.0, CTRL);
                turn(&mut e, at, 0.0, 12.0, CTRL);
                let was = e.look.under(at);
                for _ in 0..50 {
                    turn(&mut e, at, 0.0, 1.0, CTRL);
                    turn(&mut e, at, 0.0, -1.0, CTRL);
                }
                assert!((e.look.under(at) - was).length() * e.look.scale() < 1.5);
                turn(&mut e, at, 0.0, -60.0, CTRL);
                assert_eq!((e.look.view, e.look.zoomed()), (first, false), "all of it again, as it was");
            }
        }
    }

    #[test]
    fn it_stops_at_its_real_size_and_leaves_no_empty_room() {
        let mut e = editor(4000, 3000, 1.5);
        e.zoom_key(Key::Real);
        assert_eq!((e.look.scale(), e.look.percent().as_str()), (1.0, "100%"));
        e.zoom_key(Key::Farther);
        e.zoom_key(Key::Farther);
        for _ in 0..3 {
            e.zoom_key(Key::Nearer);
            if e.look.scale() >= 1.0 {
                break;
            }
        }
        assert_eq!(e.look.scale(), 1.0);
        // Along, by the wheel, sideways, and with the middle button, up to its edges.
        turn(&mut e, AREA.center(), 0.0, 1.0, Modifiers::default());
        let was = e.look.view.0;
        turn(&mut e, AREA.center(), 0.0, 1.0, Modifiers { shift: true, ..Default::default() });
        assert_eq!(e.look.view.0.min - was.min, vec2(60.0, 0.0));
        mouse(&mut e, Press::Down, MouseButton::Middle, pos2(500.0, 300.0));
        assert!(e.look.moving());
        mouse(&mut e, Press::Drag, MouseButton::Middle, pos2(480.0, 290.0));
        assert_eq!(e.look.view.0.min - was.min, vec2(40.0, -10.0));
        mouse(&mut e, Press::Up, MouseButton::Middle, pos2(480.0, 290.0));
        assert!(!e.look.moving() && !e.steps.can_undo() && !e.unsaved());
        turn(&mut e, AREA.center(), 1000.0, 1000.0, Modifiers::default());
        assert!((e.look.view.0.min - AREA.min - vec2(BESIDE, BESIDE)).length() < 1.0);
        turn(&mut e, AREA.center(), -1000.0, -1000.0, Modifiers::default());
        assert!((e.look.view.0.max - AREA.max + vec2(BESIDE, BESIDE)).length() < 1.0);
        // A smaller window keeps the place, and the keys work while a text is typed.
        let middle = e.look.under(AREA.center());
        let small = Rect::from_min_size(AREA.min, vec2(500.0, 400.0));
        e.place(small, 1.5);
        assert!(e.look.under(small.center()).distance(middle) < 1.0);
        let k = gpui::Keystroke { modifiers: CTRL, key: "0".into(), ..Default::default() };
        assert!(e.key(&k, true, None).0 && !e.look.zoomed());
        // Cut, it's all to be seen.
        e.zoom_key(Key::Real);
        e.raster_op(Tool::Crop, pos2(1000.0, 1000.0), pos2(1400.0, 1300.0));
        assert!(!e.look.zoomed());
        // A wheel that turns a whole page or many lines at once.
        let all = |modifiers| ScrollEvent { position: AREA.center().into(), delta: ScrollDelta::Lines(gpui::point(0.0, -4294967295.0)), modifiers, ..Default::default() };
        let mut big = editor(4000, 3000, 1.0);
        big.zoom_key(Key::Real);
        let was = big.look.view.0;
        wheel(&mut big, &all(Modifiers::default()));
        assert_eq!(big.look.view.0.min - was.min, vec2(0.0, -540.0));
        wheel(&mut big, &all(CTRL));
        assert_eq!(big.look.scale(), 1.0 / STEP);
        // Without more of it, the wheel moves nothing.
        e.place(AREA, 1.5);
        let was = e.look.view;
        turn(&mut e, AREA.center(), 1.0, 1.0, Modifiers::default());
        assert_eq!((e.look.view, e.look.zoomed()), (was, false));
    }

    /// The same places give the same picture, however near it's looked at.
    #[test]
    fn what_is_saved_does_not_know_the_zoom() {
        let spots = [pos2(320.0, 200.0), pos2(360.0, 230.0)];
        for tool in Tool::ALL {
            let mut first: Option<image::RgbaImage> = None;
            for (ppp, up) in [(1.0, 0.0), (1.0, 5.0), (1.5, 9.0), (1.25, 4.0), (2.0, 7.0)] {
                let mut e = editor(640, 400, ppp);
                let at = e.to_screen(pos2(340.0, 215.0));
                turn(&mut e, at, 0.0, up, CTRL);
                e.set_tool(tool);
                let [a, b] = spots.map(|p| e.to_screen(p));
                match tool {
                    Tool::Text | Tool::Step => {
                        mouse(&mut e, Press::Down, MouseButton::Left, a);
                        mouse(&mut e, Press::Up, MouseButton::Left, a);
                        e.typing.iter_mut().for_each(|t| t.1 = "Abc".into());
                    }
                    _ => pull(&mut e, a, b),
                }
                let made = e.finish();
                assert!(made.dimensions() == (640, 400) || tool == Tool::Crop && made.dimensions() == (40, 30));
                match &first {
                    // (A place is off by less than a thousandth of a pixel.)
                    Some(first) => assert!(made.iter().zip(first.iter()).all(|(a, b)| a.abs_diff(*b) <= 2), "{tool:?} at {ppp}, {up}"),
                    None => first = Some(made),
                }
            }
        }
    }

    /// Small things can be drawn when they are large on the screen, and a slip of the hand draws nothing.
    #[test]
    fn a_few_pixels_can_be_drawn_on() {
        let mut e = editor(640, 400, 1.0);
        e.set_tool(Tool::Redact);
        let before = e.finish();
        let at = pos2(100.0, 100.0);
        let from = e.to_screen(at);
        pull(&mut e, from, from + vec2(9.0, 1.0));
        assert!(e.finish() == before);
        turn(&mut e, from, 0.0, 20.0, CTRL);
        let (from, to) = (e.to_screen(at), e.to_screen(at + vec2(2.0, 1.0)));
        pull(&mut e, from, to);
        let done = e.finish();
        let black: Vec<_> = done.enumerate_pixels().filter(|(x, y, p)| **p != before[(*x, *y)]).map(|(x, y, _)| (x, y)).collect();
        assert_eq!(black, [(100, 100), (101, 100)]);
        e.set_tool(Tool::Line);
        pull(&mut e, from, vec2(to.x, from.y).to_pos2());
        assert_eq!(e.shapes.len(), 1);
    }

    /// What hides something takes every pixel that the drag touched, at each zoom.
    #[test]
    fn nothing_stays_at_the_edge_of_what_is_hidden() {
        for (tool, notches) in [Tool::Redact, Tool::Blur, Tool::Pixelate].into_iter().flat_map(|t| [0.0, 1.0, 3.0, 7.0, 12.0].map(|n| (t, n))) {
            let mut e = editor(1000, 700, 1.5);
            e.set_tool(tool);
            turn(&mut e, AREA.center(), 0.0, notches, CTRL);
            for (x, y) in [(41.3, 33.7), (-52.9, 27.1), (-38.6, -44.4)] {
                let (from, to) = (AREA.center(), AREA.center() + vec2(x, y));
                let (a, b) = (e.to_img(from), e.to_img(to));
                let (hidden, drawn) = (e.pixels(tool, a, b), Rect::from_two_pos(a, b));
                assert!(hidden.expand(0.01).contains_rect(drawn) && drawn.expand(1.0).contains_rect(hidden), "{hidden:?} {drawn:?}");
                assert_eq!(hidden.min, hidden.min.round());
                if tool == Tool::Redact {
                    pull(&mut e, from, to);
                    let done = e.finish();
                    let [x, y, w, h] = [hidden.min.x, hidden.min.y, hidden.width(), hidden.height()].map(|v| v as u32);
                    let inside = image::imageops::crop_imm(&done, x, y, w, h).to_image();
                    assert!(inside.pixels().all(|p| p.0 == [0, 0, 0, 255]));
                }
            }
        }
    }

    /// The wheel turns while something is drawn: it began where it did, and ends under the pointer.
    #[test]
    fn a_drag_goes_on_while_it_moves() {
        let mut e = editor(4000, 3000, 1.0);
        e.set_tool(Tool::Rect);
        e.zoom_key(Key::Real);
        let (from, at) = (AREA.center(), AREA.center() + vec2(100.0, 80.0));
        let a = e.to_img(from);
        mouse(&mut e, Press::Down, MouseButton::Left, from);
        let was = e.look.view;
        turn(&mut e, from, 0.0, 2.0, CTRL);
        assert_eq!(e.look.view, was, "a press that isn't a drag yet");
        mouse(&mut e, Press::Drag, MouseButton::Left, at);
        turn(&mut e, at, 0.0, -3.0, Modifiers::default());
        turn(&mut e, at, 0.0, 2.0, CTRL);
        assert!(e.look.view != was);
        let b = e.to_img(at);
        assert_eq!(e.live.as_ref().map(Shape::bounds), Some(Rect::from_two_pos(a, b)));
        mouse(&mut e, Press::Up, MouseButton::Left, at);
        assert_eq!(e.shapes[0].bounds(), Rect::from_two_pos(a, b));
        assert!(e.shapes[0].kind == Kind::Rect);
    }

    /// The same while the picture glides. A press holds it, and what's pressed is what was seen there.
    #[test]
    fn a_drag_goes_on_while_it_glides() {
        let mut e = editor(4000, 3000, 1.0);
        e.set_tool(Tool::Rect);
        e.zoom_key(Key::Real);
        let (from, at) = (AREA.center(), AREA.center() + vec2(100.0, 80.0));
        let half = |e: &mut Editor| {
            let s = ScrollEvent { position: at.into(), delta: ScrollDelta::Lines(gpui::point(0.0, -LINES)), ..Default::default() };
            e.look_at(at, Modifiers::default(), |look| look.wheel_for_test(&s, 0.5));
        };
        half(&mut e);
        let (was, a) = (e.look.view, e.to_img(from));
        mouse(&mut e, Press::Down, MouseButton::Left, from);
        e.glide(from, Modifiers::default());
        assert_eq!(e.look.view, was);
        mouse(&mut e, Press::Drag, MouseButton::Left, at);
        half(&mut e);
        e.glide(at, Modifiers::default());
        assert_eq!(e.look.view.0.min - was.0.min, vec2(0.0, -60.0));
        let b = e.to_img(at);
        assert_eq!(e.live.as_ref().map(Shape::bounds), Some(Rect::from_two_pos(a, b)));
        assert!((b - a - vec2(100.0, 140.0)).length() < 0.1);
    }

    /// On the frozen screen the picture lies over the screen itself: nothing moves it.
    #[test]
    fn one_that_is_put_somewhere_stays() {
        let mut e = editor(900, 600, 1.0);
        e.fit = Fit::Fixed { at: AREA, scale: 1.0 };
        e.place(AREA, 1.0);
        turn(&mut e, AREA.center(), 0.0, 3.0, CTRL);
        turn(&mut e, AREA.center(), 0.0, 3.0, Modifiers::default());
        e.look.move_with(Some(AREA.min));
        e.look.move_with(Some(AREA.max));
        assert!(!e.zoom_key(Key::Nearer) && !e.look.moving());
        assert_eq!(e.look.view, (AREA, 1.0));
    }
}
