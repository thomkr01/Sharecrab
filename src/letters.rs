//! The letters of texts on a picture: laid out as the screen lays them, so that the saved picture
//! shows them where the window did.

use crate::icons::{geo::*, *};
use crate::signs::{Piece, Sign};
use crate::style::{BODY, SPACE_S};
use gpui::{px, Window};

/// The editor's text font: the app's own, so the saved picture shows
/// the same letters as the screen.
pub fn label_font() -> Option<ab_glyph::FontRef<'static>> {
    static FONT: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    let bytes = FONT
        .get_or_init(crate::os::fonts::text_file)
        .as_deref()?;
    ab_glyph::FontRef::try_from_slice(bytes).ok()
}

/// A line of text laid out as the screen lays it (the size is the font's em, as the original sized
/// fonts; the baseline at the ascent from the top).
pub struct TextLayout {
    glyphs: Vec<ab_glyph::Glyph>,
    /// What the font doesn't have, and where on the letters' foot it starts.
    pub signs: Vec<(Pos2, std::sync::Arc<Sign>)>,
    size: f32,
    pub width: f32,
    /// The row's height (ascent, descent and the line gap).
    row: f32,
    /// What's drawn (the letters' own outlines), from the top-left of the row.
    pub ink: Rect,
}

pub fn layout_text(font: &ab_glyph::FontRef, text: &str, size: f32) -> TextLayout {
    use ab_glyph::{Font, ScaleFont};
    let scale = ab_glyph::PxScale::from(size * font.height_unscaled() / font.units_per_em().unwrap_or(1.0).max(1.0));
    let sf = font.as_scaled(scale);
    let (hs, vs) = (sf.h_scale_factor(), sf.v_scale_factor());
    let mut x = 0.0f32;
    let mut glyphs = Vec::new();
    let mut ink = Rect::NOTHING;
    let mut signs = Vec::new();
    for piece in crate::signs::split(font, text) {
        let text = match piece {
            Piece::Letters(text) => text,
            Piece::Sign(s) => {
                let at = pos2(x, sf.ascent());
                if s.ink.is_finite() {
                    ink = ink.union(s.ink_at(at, size));
                }
                x += s.width * size;
                signs.push((at, s));
                continue;
            }
        };
        let mut prev = None;
        for ch in text.chars().filter(|c| !crate::signs::unseen(*c)) {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, gid);
            }
            if let Some(o) = font.outline(gid) {
                // Font units grow upwards; ab_glyph keeps the top in min.y and the bottom in max.y.
                let b = o.bounds;
                ink = ink.union(Rect::from_min_max(Pos2::new(x + b.min.x * hs, sf.ascent() - b.min.y * vs), Pos2::new(x + b.max.x * hs, sf.ascent() - b.max.y * vs)));
            }
            glyphs.push(gid.with_scale_and_position(scale, ab_glyph::point(x, sf.ascent())));
            x += sf.h_advance(gid);
            prev = Some(gid);
        }
    }
    let row = sf.ascent() - sf.descent() + sf.line_gap();
    if !ink.is_finite() || ink.width() <= 0.0 {
        ink = Rect::from_min_size(Pos2::ZERO, vec2(x.max(size * 0.3), row));
    }
    TextLayout { glyphs, signs, size, width: x, row, ink }
}

/// How wide `draw_text` draws it.
pub fn text_width(text: &str, size: f32) -> f32 {
    use ab_glyph::{Font, FontRef};
    // (There the size is the row's height.)
    font_bytes().and_then(|bytes| FontRef::try_from_slice(bytes).ok()).map_or(0.0, |font| layout_text(&font, text, size * font.units_per_em().unwrap_or(1.0) / font.height_unscaled()).width)
}

/// Where a text's letters are, from where it's placed (picture pixels).
pub fn text_ink(pos: Pos2, text: &str, size: f32) -> Rect {
    match label_font() {
        Some(font) => layout_text(&font, text, size).ink.translate(pos.to_vec2()),
        None => Rect::from_min_size(pos, vec2((text.chars().count() as f32 * size * 0.55).max(size * 0.3), size * 1.15)),
    }
}

/// A text's box: its letters with a little room around them, the same on every side (grows with
/// the text). It's what's outlined when the text is selected and what lines up with guidelines.
pub fn text_rect(pos: Pos2, text: &str, size: f32) -> Rect {
    text_ink(pos, text, size).expand(TEXT_MARGIN * size)
}

/// A text's box when it has a background: as high for every word, with the same room beside the letters as
/// above and below a capital. What hangs lower or stands higher has its place in that room.
pub fn label_rect(pos: Pos2, text: &str, size: f32) -> Rect {
    let (letters, capital) = (text_ink(pos, text, size), text_ink(pos, "H", size));
    let r = Rect::from_min_max(pos2(letters.min.x, capital.min.y), pos2(letters.max.x, capital.max.y)).expand(LABEL_ROOM * size);
    r.union(letters.expand(TEXT_MARGIN * size))
}

/// The room around the letters on a background, as a share of their size: as in a label in the window.
const LABEL_ROOM: f32 = SPACE_S / BODY;

/// The room around a text's letters in its box, as a share of its size.
pub const TEXT_MARGIN: f32 = 0.15;

/// A piece of the letters' outlines; curves with their control points first.
pub enum Part {
    Move(Pos2),
    Line(Pos2),
    Quad(Pos2, Pos2),
    Cubic(Pos2, Pos2, Pos2),
    Close,
}

/// The outlines of laid-out text whose row starts at `origin`.
pub fn letters(font: &ab_glyph::FontRef, l: &TextLayout, origin: Pos2, mut put: impl FnMut(Part)) {
    use ab_glyph::{Font, OutlineCurve, ScaleFont};
    for g in &l.glyphs {
        let Some(outline) = font.outline(g.id) else { continue };
        let sf = font.as_scaled(g.scale);
        let (hs, vs) = (sf.h_scale_factor(), sf.v_scale_factor());
        // Font units grow upwards from the baseline.
        let at = |p: ab_glyph::Point| pos2(origin.x + g.position.x + p.x * hs, origin.y + g.position.y - p.y * vs);
        let mut last: Option<ab_glyph::Point> = None;
        for c in &outline.curves {
            let (start, end, part) = match *c {
                OutlineCurve::Line(p0, p1) => (p0, p1, Part::Line(at(p1))),
                OutlineCurve::Quad(p0, p1, p2) => (p0, p2, Part::Quad(at(p1), at(p2))),
                OutlineCurve::Cubic(p0, p1, p2, p3) => (p0, p3, Part::Cubic(at(p1), at(p2), at(p3))),
            };
            if last != Some(start) {
                if last.is_some() {
                    put(Part::Close);
                }
                put(Part::Move(at(start)));
            }
            put(part);
            last = Some(end);
        }
        if last.is_some() {
            put(Part::Close);
        }
    }
    use resvg::usvg::tiny_skia_path::{PathSegment::*, Point};
    for (start, sign) in &l.signs {
        let k = l.size / crate::signs::EM;
        let at = |p: Point| pos2(origin.x + start.x + p.x * k, origin.y + start.y + p.y * k);
        for s in sign.outline.iter().flatten() {
            put(match *s {
                MoveTo(p) => Part::Move(at(p)),
                LineTo(p) => Part::Line(at(p)),
                QuadTo(a, p) => Part::Quad(at(a), at(p)),
                CubicTo(a, b, p) => Part::Cubic(at(a), at(b), at(p)),
                Close => Part::Close,
            });
        }
    }
}

/// Signs with colours of their own stay upright in turned text, as the window can't turn them. How far this
/// one is moved, in text that is turned about `c`.
pub fn aside(ink: Rect, c: Pos2, angle: f32) -> Vec2 {
    rotate_about(ink.center(), c, angle) - ink.center()
}

/// Draw editor text into the picture exactly as the screen shows it: placed by its top-left (and
/// turned about the middle of its letters), or (a step's number) centred on `pos`. The letters
/// are filled as smooth outlines, so turned text is as sharp as straight text.
pub fn draw_label(pm: &mut tiny_skia::Pixmap, font: &ab_glyph::FontRef, pos: Pos2, text: &str, color: Color32, size: f32, centered: bool, angle: f32) {
    let l = layout_text(font, text, size);
    let origin = if centered { Pos2::new(pos.x - l.width / 2.0, pos.y - l.row / 2.0) } else { pos };
    let mut pb = tiny_skia::PathBuilder::new();
    letters(font, &l, origin, |part| match part {
        Part::Move(p) => pb.move_to(p.x, p.y),
        Part::Line(p) => pb.line_to(p.x, p.y),
        Part::Quad(a, p) => pb.quad_to(a.x, a.y, p.x, p.y),
        Part::Cubic(a, b, p) => pb.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y),
        Part::Close => pb.close(),
    });
    let c = l.ink.translate(origin.to_vec2()).center();
    for (at, sign) in l.signs.iter().filter(|(_, s)| s.outline.is_none()) {
        let ink = sign.ink_at(origin + at.to_vec2(), size);
        let at = ink.min + aside(ink, c, angle);
        let Some(picture) = sign.picture(size) else { continue };
        if let Some(p) = tiny_skia::PixmapRef::from_bytes(&picture, picture.width(), picture.height()) {
            pm.draw_pixmap(at.x.round() as i32, at.y.round() as i32, p, &Default::default(), tiny_skia::Transform::identity(), None);
        }
    }
    let Some(path) = pb.finish() else { return };
    let mut paint = tiny_skia::Paint::default();
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    paint.set_color_rgba8(r, g, b, a);
    paint.anti_alias = true;
    let tf = if angle == 0.0 {
        tiny_skia::Transform::identity()
    } else {
        tiny_skia::Transform::from_rotate_at(angle.to_degrees(), c.x, c.y)
    };
    pm.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tf, None);
}

/// How far down a line of text this big goes, in a row `row` high, for its letters to stand where
/// the saved picture has them (the window puts them in the middle of the row).
pub fn lift(window: &Window, line: &str, size: f32, row: f32) -> f32 {
    use ab_glyph::Font;
    let Some(font) = label_font() else { return 0.0 };
    let saved = size * font.ascent_unscaled() / font.units_per_em().unwrap_or(1.0).max(1.0);
    let text = window.text_system();
    let own = gpui::font(text_font());
    let id = text.resolve_font(&own);
    let (mut up, mut down): (f32, f32) = (text.ascent(id, px(size)).into(), text.descent(id, px(size)).into());
    // (The other fonts of a line can make it higher.)
    if !crate::signs::plain(&font, line) {
        let run = gpui::TextRun { len: line.len(), font: own, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
        let line = text.shape_line(line.replace('\n', " ").into(), px(size), &[run], None);
        (up, down) = (line.ascent.into(), line.descent.into());
    }
    saved - (row - up - down.abs()) / 2.0 - up
}

pub fn font_bytes() -> Option<&'static [u8]> {
    static FONT: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    FONT.get_or_init(crate::os::fonts::drawing_file).as_deref()
}

pub fn draw_text(pm: &mut tiny_skia::Pixmap, pos: Pos2, text: &str, color: Color32, size: f32, centered: bool) {
    use ab_glyph::{Font, FontRef, ScaleFont};
    let Some(bytes) = font_bytes() else { return };
    let Ok(font) = FontRef::try_from_slice(bytes) else { return };
    if !crate::signs::plain(&font, text) {
        let em = size * font.units_per_em().unwrap_or(1.0) / font.height_unscaled();
        return draw_label(pm, &font, pos, text, color, em, centered, 0.0);
    }
    let sf = font.as_scaled(size);
    // Lay the glyphs out on one line (as on screen).
    let mut x = 0.0f32;
    let mut glyphs = Vec::new();
    let mut prev = None;
    for ch in text.chars() {
        let gid = font.glyph_id(ch);
        if let Some(p) = prev {
            x += sf.kern(p, gid);
        }
        glyphs.push(gid.with_scale_and_position(size, ab_glyph::point(x, sf.ascent())));
        x += sf.h_advance(gid);
        prev = Some(gid);
    }
    let height = sf.ascent() - sf.descent();
    let origin = if centered { Pos2::new(pos.x - x / 2.0, pos.y - height / 2.0) } else { pos };
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    let data = pm.data_mut();
    for g in glyphs {
        if let Some(outline) = font.outline_glyph(g) {
            let bb = outline.px_bounds();
            outline.draw(|gx, gy, cov| {
                let px = (origin.x + bb.min.x) as i32 + gx as i32;
                let py = (origin.y + bb.min.y) as i32 + gy as i32;
                if px < 0 || py < 0 || px >= w || py >= h {
                    return;
                }
                let a = (cov.clamp(0.0, 1.0) * color.a() as f32 / 255.0) as f32;
                let i = ((py * w + px) * 4) as usize;
                // Source-over in premultiplied colour.
                let [cr, cg, cb, _] = color.to_srgba_unmultiplied();
                let src = [cr as f32 * a, cg as f32 * a, cb as f32 * a, 255.0 * a];
                for k in 0..4 {
                    data[i + k] = (src[k] + data[i + k] as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The width is that of the font it's drawn in.
    #[test]
    fn a_text_is_as_wide_as_it_is_drawn() {
        let (text, size) = ("MMMMMMMMMMMMMMMMMMMM", 40.0);
        let mut pm = tiny_skia::Pixmap::new(1200, 80).unwrap();
        draw_text(&mut pm, pos2(0.0, 0.0), text, Color32::BLACK, size, false);
        let last = pm.pixels().iter().enumerate().filter(|(_, p)| p.alpha() > 0).map(|(i, _)| i % 1200).max().unwrap();
        assert!((text_width(text, size) - last as f32).abs() < size * 0.15);
    }
}
