//! The tools of the editor, each in one place: its name, its key, its tip and what it does.

use super::paint::Screen;
use super::shapes::{Can, Kind, Place, Shape, Style};
use super::Editor;
use crate::icons::{geo::*, At, Brush};

crate::every::every! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Tool {
        /// Pick what was drawn: click one, or drag a box around several; then move, resize, recolour,
        /// retype or delete them.
        Select,
        Rect,
        Ellipse,
        Arrow,
        Line,
        Pen,
        Highlight,
        Text,
        Step,
        Blur,
        Pixelate,
        /// Paint the area solid black: the pixels underneath are gone
        /// from the saved picture, so no text reading (OCR or AI) can bring them back.
        Redact,
        Crop,
    }
}

/// An area of the picture (whole pixels): from the left, from the top, how wide and how high.
pub type Area = (u32, u32, u32, u32);

/// What a tool does.
pub enum Does {
    Pick,
    Draw(Kind),
    /// Changes an area of the picture itself.
    Change(fn(&mut Editor, Area)),
}

pub struct Info {
    pub label: &'static str,
    /// The letter that chooses it.
    pub key: &'static str,
    pub tip: &'static str,
    pub does: Does,
    /// Its sign, for a button without words. None: the shape it draws.
    pub sign: Option<fn(&mut Brush, Rect, Color32)>,
}

impl Tool {
    pub fn info(self) -> Info {
        use Does::*;
        let row = |label, key, tip, does| Info { label, key, tip, does, sign: None };
        let signed = |sign, info| Info { sign: Some(sign), ..info };
        match self {
            Tool::Select => signed(|b, r, c| b.icon(r.center(), "\u{E8B0}", r.height(), c), row("\u{E8B0} Select", "V", "Pick what you drew: click it, or drag a box around several. Then move it, pull its corners, change its colour or size, or type on a text you picked.", Pick)),
            Tool::Rect => row("▭ Box", "R", "", Draw(Kind::Rect)),
            Tool::Ellipse => row("◯ Circle", "E", "", Draw(Kind::Ellipse)),
            Tool::Arrow => row("➜ Arrow", "A", "", Draw(Kind::Arrow)),
            Tool::Line => row("╱ Line", "L", "", Draw(Kind::Line)),
            Tool::Pen => signed(pen, row("\u{F8F0} Pen", "P", "Draw freehand. Hold Shift for a straight line.", Draw(Kind::Pen))),
            Tool::Highlight => signed(highlight, row("▮ Highlight", "H", "", Draw(Kind::Highlight))),
            Tool::Text => signed(|b, r, c| _ = b.text(r.center(), At::Mid, "T", r.height() * 1.15, c), row("T Text", "T", "", Draw(Kind::Text(String::new())))),
            Tool::Step => signed(step, row("① Step", "I", "", Draw(Kind::Step { series: 0, n: 1 }))),
            Tool::Blur => signed(blur, row("◌ Blur", "B", "", Change(Editor::blur))),
            Tool::Pixelate => signed(pixelate, row("▦ Pixelate", "X", "", Change(Editor::pixelate))),
            Tool::Redact => signed(|b, r, c| b.fill(flat(r, 0.6), 1.0, c), row("■ Redact", "D", "", Change(Editor::redact))),
            Tool::Crop => signed(crop, row("⛶ Crop", "C", "", Change(Editor::crop))),
        }
    }

    /// The tip on its button, with its key.
    pub fn tip(self) -> String {
        let Info { key, tip, .. } = self.info();
        format!("{tip} Shortcut: {key}").trim_start().into()
    }

    /// Draws its sign.
    pub fn sign(self, b: &mut Brush, r: Rect, c: Color32) {
        let Info { sign, does, .. } = self.info();
        match (sign, does) {
            (Some(sign), _) => sign(b, r, c),
            (None, Does::Draw(kind)) => {
                let r = r.shrink(1.0);
                Shape::new(kind, r.left_bottom(), r.right_top(), sign_style(r, c)).draw(&mut Screen { b, origin: Pos2::ZERO, scale: 1.0 });
            }
            (None, _) => (),
        }
    }

    /// The kind of shape it draws, and what that can do.
    pub fn draws(self) -> Option<Kind> {
        match self.info().does {
            Does::Draw(kind) => Some(kind),
            Does::Pick | Does::Change(_) => None,
        }
    }

    pub fn can(self) -> Option<Can> {
        self.draws().map(|k| k.can())
    }

    /// Changes an area of the picture itself.
    pub fn changes(self) -> bool {
        matches!(self.info().does, Does::Change(_))
    }
}

fn sign_style(r: Rect, color: Color32) -> Style {
    Style { color, width: (r.height() / 9.0).max(1.0), fill: false, size: r.height(), back: false }
}

/// As wide, and only this part of the height.
fn flat(r: Rect, part: f32) -> Rect {
    Rect::from_center_size(r.center(), vec2(r.width(), r.height() * part))
}

/// A line drawn by hand.
fn pen(b: &mut Brush, r: Rect, c: Color32) {
    let at = |i: u8| {
        let t = i as f32 / 16.0;
        r.min + vec2(t * r.width(), (0.5 + 0.36 * (t * std::f32::consts::TAU).cos()) * r.height())
    };
    let line = Shape { kind: Kind::Pen, place: Place::Way((0..=16).map(at).collect()), style: sign_style(r, c) };
    line.draw(&mut Screen { b, origin: Pos2::ZERO, scale: 1.0 });
}

/// A line of text with the marker over it.
fn highlight(b: &mut Brush, r: Rect, c: Color32) {
    b.fill(flat(r, 0.64), 1.0, c.gamma_multiply(0.45));
    let half = vec2(r.width() / 2.0 - 2.0, 0.0);
    b.line(r.center() - half, r.center() + half, 1.5, c);
}

/// A number in a ring.
fn step(b: &mut Brush, r: Rect, c: Color32) {
    b.ring(r.center(), r.height() / 2.0 - 1.0, 1.5, c);
    b.text(r.center(), At::Mid, "1", r.height() * 0.65, c);
}

/// A spot without an edge.
fn blur(b: &mut Brush, r: Rect, c: Color32) {
    for (size, there) in [(0.5, 0.25), (0.36, 0.35), (0.2, 0.7)] {
        b.dot(r.center(), r.height() * size, c.gamma_multiply(there));
    }
}

fn pixelate(b: &mut Brush, r: Rect, c: Color32) {
    let size = r.size() / 3.0;
    for i in 0..9 {
        let at = r.min + vec2((i % 3) as f32 * size.x, (i / 3) as f32 * size.y);
        b.fill(Rect::from_min_size(at, size), 0.0, c.gamma_multiply(if i % 2 == 0 { 1.0 } else { 0.35 }));
    }
}

/// Two corners that reach over each other.
fn crop(b: &mut Brush, r: Rect, c: Color32) {
    let (near, far) = (r.width() * 0.22, r.width() * 0.78);
    let at = |x: f32, y: f32| r.min + vec2(x, y);
    b.path(&[at(near, 0.0), at(near, far), at(r.width(), far)], false, 1.5, c);
    b.path(&[at(0.0, near), at(far, near), at(far, r.height())], false, 1.5, c);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_its_own_key() {
        for (i, t) in Tool::ALL.iter().enumerate() {
            let same = Tool::ALL[i + 1..].iter().find(|o| o.info().key == t.info().key);
            assert!(same.is_none(), "{t:?} and {same:?} have the same key");
        }
    }

    #[test]
    fn every_tool_has_a_sign() {
        for t in Tool::ALL {
            assert!(t.info().sign.is_some() || t.draws().is_some(), "{t:?} has no sign");
        }
    }
}
