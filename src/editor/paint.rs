//! The two things shapes are drawn on: the screen, and the picture that's saved, at full size.

use crate::letters::{aside, draw_label, label_font, layout_text, letters, lift, Part};
use super::shapes::{corners, Ink, Shape, Surface};
use crate::cores;
use crate::icons::{geo::*, *};
use gpui::PathBuilder;
use image::RgbaImage;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder as Outline, Pixmap, Stroke, Transform};

/// The picture in the window: where its top left is, and its scale.
pub struct Screen<'a, 'b> {
    pub b: &'a mut Brush<'b>,
    pub origin: Pos2,
    pub scale: f32,
}

/// From this size on, text on the screen is drawn from its outlines.
const LARGE: f32 = 160.0;

impl Screen<'_, '_> {
    fn at(&self, p: Pos2) -> Pos2 {
        self.origin + p.to_vec2() * self.scale
    }
}

impl Surface for Screen<'_, '_> {
    fn area(&mut self, r: Rect, angle: f32, ink: Ink, color: Color32) {
        let straight = Rect::from_two_pos(self.at(r.min), self.at(r.max));
        let turned = corners(r, angle).map(|p| self.at(p));
        match ink {
            Ink::Full if angle == 0.0 => self.b.fill(straight, 0.0, color),
            Ink::Edge(width) if angle == 0.0 => {
                let w = width * self.scale;
                self.b.edge(straight.expand(w / 2.0), 0.0, w, color);
            }
            Ink::Full | Ink::Marker => self.b.poly(&turned, color),
            Ink::Edge(width) => self.b.path(&turned, true, width * self.scale, color),
        }
    }

    fn oval(&mut self, r: Rect, angle: f32, ink: Ink, color: Color32) {
        // (So many that no corner shows, however large it is.)
        let many = (8.0 * (r.width().max(r.height()) / 2.0 * self.scale).sqrt()).clamp(72.0, 1000.0) as usize;
        let points: Vec<Pos2> = (0..many)
            .map(|i| {
                let t = Vec2::angled(i as f32 / many as f32 * std::f32::consts::TAU);
                self.at(r.center() + rot(vec2(t.x * r.width() / 2.0, t.y * r.height() / 2.0), angle))
            })
            .collect();
        match ink {
            Ink::Full | Ink::Marker => self.b.poly(&points, color),
            Ink::Edge(width) => self.b.round_path(&points, true, width * self.scale, color),
        }
    }

    fn way(&mut self, points: &[Pos2], width: f32, color: Color32) {
        let points: Vec<Pos2> = points.iter().map(|p| self.at(*p)).collect();
        self.b.round_path(&points, false, width * self.scale, color);
    }

    fn corners(&mut self, points: &[Pos2], color: Color32) {
        let points: Vec<Pos2> = points.iter().map(|p| self.at(*p)).collect();
        self.b.poly(&points, color);
    }

    fn dot(&mut self, at: Pos2, radius: f32, color: Color32) {
        self.b.dot(self.at(at), radius * self.scale, color);
    }

    fn text(&mut self, pos: Pos2, text: &str, size: f32, angle: f32, color: Color32) {
        let px = size * self.scale;
        // (Larger letters would each be kept as a picture.)
        if angle == 0.0 && px <= LARGE {
            let at = self.at(pos) + vec2(0.0, lift(self.b.window, text, px, px * 1.2));
            self.b.text(at, At::LeftTop, text, px, color);
            return;
        }
        // As it's saved, turned about the middle of its letters: their outlines, filled.
        let Some(font) = label_font() else { return };
        let l = layout_text(&font, text, size);
        let c = l.ink.translate(pos.to_vec2()).center();
        let at = |p: Pos2| self.at(rotate_about(p, c, angle)).into();
        let mut pb = PathBuilder::fill();
        letters(&font, &l, pos, |part| match part {
            Part::Move(p) => pb.move_to(at(p)),
            Part::Line(p) => pb.line_to(at(p)),
            Part::Quad(a, p) => pb.curve_to(at(p), at(a)),
            Part::Cubic(a, b, p) => pb.cubic_bezier_to(at(p), at(a), at(b)),
            Part::Close => pb.close(),
        });
        if let Ok(path) = pb.build() {
            self.b.window.paint_path(path, color);
        }
        for (start, sign) in l.signs.iter().filter(|(_, s)| s.outline.is_none()) {
            let row = pos.to_vec2() + vec2(start.x, 0.0);
            let at = self.at(row.to_pos2() + aside(sign.ink_at(*start, size).translate(pos.to_vec2()), c, angle));
            let at = at + vec2(0.0, lift(self.b.window, &sign.text, px, px * 1.2));
            self.b.text(at, At::LeftTop, &sign.text, px, color);
        }
    }

    fn label(&mut self, middle: Pos2, text: &str, size: f32, color: Color32) {
        self.b.text(self.at(middle), At::Mid, text, size * self.scale, color);
    }
}

fn paint_of(c: Color32) -> Paint<'static> {
    let mut p = Paint::default();
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    p.set_color_rgba8(r, g, b, a);
    p.anti_alias = true;
    p
}

fn stroke_of(width: f32) -> Stroke {
    Stroke { width: width.max(0.5), line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }
}

/// (At least half a pixel wide and high.)
fn rect_of(r: Rect) -> Option<tiny_skia::Rect> {
    tiny_skia::Rect::from_ltrb(r.min.x, r.min.y, r.max.x.max(r.min.x + 0.5), r.max.y.max(r.min.y + 0.5))
}

/// A turn about the middle of a box.
fn turn(r: Rect, angle: f32) -> Transform {
    match angle {
        0.0 => Transform::identity(),
        _ => Transform::from_rotate_at(angle.to_degrees(), r.center().x, r.center().y),
    }
}

impl Surface for Pixmap {
    fn area(&mut self, r: Rect, angle: f32, ink: Ink, color: Color32) {
        let Some(area) = rect_of(r) else { return };
        let (path, paint, turn) = (Outline::from_rect(area), paint_of(color), turn(r, angle));
        match ink {
            Ink::Full => self.fill_path(&path, &paint, FillRule::Winding, turn, None),
            Ink::Edge(width) => self.stroke_path(&path, &paint, &Stroke { line_join: LineJoin::Miter, ..stroke_of(width) }, turn, None),
            Ink::Marker => self.fill_rect(area, &paint, turn, None),
        }
    }

    fn oval(&mut self, r: Rect, angle: f32, ink: Ink, color: Color32) {
        let mut pb = Outline::new();
        rect_of(r).into_iter().for_each(|r| pb.push_oval(r));
        let Some(path) = pb.finish() else { return };
        match ink {
            Ink::Full | Ink::Marker => self.fill_path(&path, &paint_of(color), FillRule::Winding, turn(r, angle), None),
            Ink::Edge(width) => self.stroke_path(&path, &paint_of(color), &stroke_of(width), turn(r, angle), None),
        }
    }

    fn way(&mut self, points: &[Pos2], width: f32, color: Color32) {
        let Some((first, rest)) = points.split_first() else { return };
        let mut pb = Outline::new();
        pb.move_to(first.x, first.y);
        rest.iter().for_each(|q| pb.line_to(q.x, q.y));
        if rest.is_empty() {
            pb.line_to(first.x + 0.1, first.y);
        }
        if let Some(path) = pb.finish() {
            self.stroke_path(&path, &paint_of(color), &stroke_of(width), Transform::identity(), None);
        }
    }

    fn corners(&mut self, points: &[Pos2], color: Color32) {
        let Some((first, rest)) = points.split_first() else { return };
        let mut pb = Outline::new();
        pb.move_to(first.x, first.y);
        rest.iter().for_each(|q| pb.line_to(q.x, q.y));
        pb.close();
        if let Some(path) = pb.finish() {
            self.fill_path(&path, &paint_of(color), FillRule::Winding, Transform::identity(), None);
        }
    }

    fn dot(&mut self, at: Pos2, radius: f32, color: Color32) {
        if let Some(circle) = Outline::from_circle(at.x, at.y, radius) {
            self.fill_path(&circle, &paint_of(color), FillRule::Winding, Transform::identity(), None);
        }
    }

    fn text(&mut self, pos: Pos2, text: &str, size: f32, angle: f32, color: Color32) {
        if let Some(font) = label_font() {
            draw_label(self, &font, pos, text, color, size, false, angle);
        }
    }

    fn label(&mut self, middle: Pos2, text: &str, size: f32, color: Color32) {
        if let Some(font) = label_font() {
            draw_label(self, &font, middle, text, color, size, true, 0.0);
        }
    }
}

/// Just these shapes on a see-through background, cut to their size and to the picture (`within`).
#[cfg_attr(test, allow(dead_code))]
pub fn drawing_picture(shapes: &[Shape], within: Rect) -> Option<RgbaImage> {
    let r = shapes.iter().map(Shape::outer_bounds).reduce(|a, b| a.union(b)).filter(|r| r.is_finite())?;
    // (Only that part is drawn: moved by whole pixels, it looks the same.)
    let all = Rect::from_min_max(Pos2::new(r.min.x.floor(), r.min.y.floor()), Pos2::new(r.max.x.ceil(), r.max.y.ceil()));
    // (What lies beside the picture isn't cut.)
    let cut = Some(all.intersect(within)).filter(|r| r.width() >= 1.0 && r.height() >= 1.0).unwrap_or(all);
    let mut shapes = shapes.to_vec();
    shapes.iter_mut().for_each(|s| s.shift(-cut.min.to_vec2()));
    Some(render(RgbaImage::new(cut.width() as u32, cut.height() as u32), &shapes))
}

/// Draw the shapes into the picture at full resolution.
pub fn render(base: RgbaImage, shapes: &[Shape]) -> RgbaImage {
    let (w, h) = base.dimensions();
    let Some(size) = tiny_skia::IntSize::from_wh(w, h).filter(|_| !shapes.is_empty()) else { return base };
    // tiny-skia works in premultiplied colour.
    let mut data = base.into_raw();
    cores::rows(&mut data, 4, |_, some| {
        for px in some.as_chunks_mut::<4>().0.iter_mut().filter(|px| px[3] < 255) {
            let a = px[3] as u32;
            px[..3].iter_mut().for_each(|c| *c = (*c as u32 * a / 255) as u8);
        }
    });
    let mut pm = Pixmap::from_vec(data, size).expect("so many bytes make a picture of this size");
    for s in shapes {
        s.draw(&mut pm);
    }
    // Back to straight colour.
    let mut out = pm.take();
    cores::rows(&mut out, 4, |_, some| {
        for px in some.as_chunks_mut::<4>().0.iter_mut().filter(|px| (1..255).contains(&px[3])) {
            let a = px[3] as u32;
            px[..3].iter_mut().for_each(|c| *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8);
        }
    });
    RgbaImage::from_raw(w, h, out).expect("it has the size that it had")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{Kind, Style};

    /// The drawing library wants colours that aren't multiplied by their opacity. Multiplied twice they get too dark.
    #[test]
    fn a_see_through_box_has_the_right_colour() {
        let half = Style { color: Color32::from_rgba_unmultiplied(200, 0, 0, 128), width: 4.0, fill: true, size: 20.0, back: false };
        let shape = Shape::new(Kind::Rect, Pos2::new(2.0, 2.0), Pos2::new(18.0, 18.0), half);
        let near = |got: image::Rgba<u8>, want: [u8; 4]| got.0.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2);
        let on = |ground: [u8; 4]| render(RgbaImage::from_pixel(20, 20, image::Rgba(ground)), std::slice::from_ref(&shape))[(10, 10)];
        assert!(near(on([255; 4]), [227, 127, 127, 255]), "{:?}", on([255; 4]));
        assert!(near(on([0, 0, 0, 255]), [100, 0, 0, 255]), "{:?}", on([0, 0, 0, 255]));
        assert!(near(on([0; 4]), [200, 0, 0, 128]), "{:?}", on([0; 4]));
    }
}
