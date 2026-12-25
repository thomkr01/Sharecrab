//! The colour picker: numbers, a square of shades, and the hues.

use crate::colorpick::{from_hsva, to_hsva};
use crate::icons::{geo::*, *};
use crate::style::ROUND_MARK;
use gpui::{div, linear_color_stop, linear_gradient, prelude::*, px, App as Cx, ElementId, MouseButton, Window};

/// A colour to choose: its red, green and blue, a square of its shades, and the hues.
#[derive(IntoElement)]
pub(super) struct Picker {
    id: ElementId,
    color: Color32,
    set: Set<Color32>,
}
pub(super) fn picker(id: impl Into<ElementId>, color: Color32, set: impl Fn(Color32, &mut Window, &mut Cx) + 'static) -> Picker {
    Picker { id: id.into(), color, set: std::rc::Rc::new(set) }
}
impl RenderOnce for Picker {
    fn render(self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        const WIDE: f32 = 100.0;
        const TALL: f32 = 18.0;
        let (color, set) = (self.color, self.set);
        // Kept, as black and grey have no hue of their own.
        let kept = window.use_keyed_state(self.id, cx, |_, _| to_hsva(color));
        if from_hsva(*kept.read(cx)) != color {
            kept.update(cx, |k, _| *k = to_hsva(color));
        }
        let [h, s, v, _] = *kept.read(cx);
        let pure = from_hsva([h, 1.0, 1.0, 1.0]);
        let part = |id: &'static str, name: &'static str, v: u8, with: fn(Color32, u8) -> Color32| {
            let set = set.clone();
            num(id, v as f64, 0.0..=255.0, move |v, w, cx| set(with(color, v as u8), w, cx)).fmt(move |v| format!("{name} {v:.0}")).boxed()
        };
        let numbers = row()
            .child(btn("📋").tip("Click to copy color values").click(move |_, _| { crate::tasks::copy_text(&format!("{}, {}, {}", color.r(), color.g(), color.b())); }))
            .child(part("red", "R", color.r(), |c, v| Color32::from_rgb(v, c.g(), c.b())))
            .child(part("green", "G", color.g(), |c, v| Color32::from_rgb(c.r(), v, c.b())))
            .child(part("blue", "B", color.b(), |c, v| Color32::from_rgb(c.r(), c.g(), v)));
        // A press on an area: where it is (0..1 each way) changes the colour.
        let pressed = |with: fn([f32; 4], f32, f32) -> [f32; 4]| {
            let (kept, set) = (kept.clone(), set.clone());
            move |t: Touch, w: &mut Window, cx: &mut Cx| {
                if matches!(t.press, Press::Down | Press::Drag) && t.button == MouseButton::Left {
                    let (x, y) = ((t.at.x - t.rect.left()) / t.rect.width(), (t.at.y - t.rect.top()) / t.rect.height());
                    let k = with(*kept.read(cx), x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
                    kept.update(cx, |s, _| *s = k);
                    set(from_hsva(k), w, cx);
                }
            }
        };
        let shades = pad(
            "shades",
            move |b, r, _| {
                blend(b, r, 90.0, Color32::WHITE, pure);
                blend(b, r, 180.0, Color32::from_black_alpha(0), Color32::BLACK);
                let at = pos2(r.left() + s * r.width(), r.bottom() - v * r.height());
                b.dot(at, WIDE / 12.0, color);
                b.ring(at, WIDE / 12.0, 1.0, against(color));
            },
            pressed(|k, x, y| [k[0], x, 1.0 - y, 1.0]),
        );
        let hues = pad(
            "hues",
            move |b, r, _| {
                let hue = |i: f32| from_hsva([i / 6.0, 1.0, 1.0, 1.0]);
                let w = r.width() / 6.0;
                for i in 0..6 {
                    let i = i as f32;
                    blend(b, Rect::from_min_size(pos2(r.left() + i * w, r.top()), vec2(w, r.height())), 90.0, hue(i), hue(i + 1.0));
                }
                let (x, k) = (r.left() + h * r.width(), r.height() / 4.0);
                let mark = [pos2(x, r.center().y), pos2(x + k, r.bottom()), pos2(x - k, r.bottom())];
                b.poly(&mark, pure);
                b.path(&mark, true, 1.0, against(pure));
            },
            pressed(|k, x, _| [x, k[1], k[2], 1.0]),
        );
        col()
            .items_start()
            .child(numbers)
            .child(div().id("chosen").w(px(WIDE)).h(px(TALL)).rounded(px(ROUND_MARK)).bg(color).tip("Selected color"))
            .child(div().size(px(WIDE)).child(shades))
            .child(div().id("hue").w(px(WIDE)).h(px(TALL)).child(hues).tip("Hue"))
    }
}

/// One colour going over into another (90: to the right, 180: down).
fn blend(b: &mut Brush, r: Rect, angle: f32, from: Color32, to: Color32) {
    b.window.paint_quad(gpui::fill(r, linear_gradient(angle, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0))));
}

/// Black or white, whichever shows on this colour.
fn against(c: Color32) -> Color32 {
    if 0.3 * c.r() as f32 + 0.59 * c.g() as f32 + 0.11 * c.b() as f32 > 186.0 { Color32::BLACK } else { Color32::WHITE }
}
