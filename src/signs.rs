//! Signs that the text's own font doesn't have: emoji, symbols, other scripts. A window finds other fonts for
//! them by itself. Text that is drawn into a picture gets them here, from the same fonts. So does text that is
//! read from right to left, whose letters have to be put in order and joined.

use crate::icons::geo::{pos2, Pos2, Rect, Vec2};
use ab_glyph::{Font, FontRef};
use resvg::usvg::{self, fontdb, tiny_skia_path::PathSegment};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use unicode_bidi::{bidi_class, BidiClass, BidiInfo};
use unicode_segmentation::UnicodeSegmentation;

/// The size they are laid out at.
pub const EM: f32 = 128.0;

/// Some signs in a row, all from one font. Its measures are shares of the text's size.
pub struct Sign {
    pub text: String,
    pub width: f32,
    /// What's drawn, from the start of the line of text (on the letters' foot).
    pub ink: Rect,
    /// Their outlines at the size `EM`, for the text's colour. None: they have colours of their own (`picture`).
    pub outline: Option<Vec<PathSegment>>,
    tree: Option<usvg::Tree>,
}

pub enum Piece<'a> {
    Letters(&'a str),
    Sign(Arc<Sign>),
}

fn missing(font: &FontRef, c: char) -> bool {
    !c.is_control() && font.glyph_id(c).0 == 0
}

/// It only says how the others are drawn, or where a line may end.
pub fn unseen(c: char) -> bool {
    matches!(c, '\u{AD}' | '\u{61C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}')
}

/// An emoji or a flag. None joins the next one, and some are several signs of their font, which are laid out
/// right only alone.
fn picture(sign: &str) -> bool {
    sign.chars().any(|c| matches!(c, '\u{1F000}'..='\u{1FAFF}'))
}

/// It's read from right to left, or makes other signs so.
fn backwards(c: char) -> bool {
    matches!(bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::AN | BidiClass::RLE | BidiClass::RLO | BidiClass::RLI)
}

fn has(font: &FontRef, text: &str) -> bool {
    !text.chars().any(|c| !unseen(c) && missing(font, c))
}

/// The font has all of this text, and it's drawn one letter after the other.
pub fn plain(font: &FontRef, text: &str) -> bool {
    has(font, text) && !text.chars().any(|c| backwards(c) || unseen(c))
}

/// What the font has, and the signs between, as they stand from left to right.
pub fn split<'a>(font: &FontRef, text: &'a str) -> Vec<Piece<'a>> {
    if plain(font, text) {
        return vec![Piece::Letters(text)];
    }
    let mut fonts = FONTS.lock().unwrap_or_else(|e| e.into_inner());
    let mut pieces = Vec::new();
    // (Its first letter says where a line begins, as in a window.)
    let order = BidiInfo::new(text, None);
    for line in &order.paragraphs {
        let (levels, runs) = order.visual_runs(line, line.range.clone());
        for run in runs {
            let from_right = levels[run.start].is_rtl();
            let start = pieces.len();
            for (text, other) in fonts.parts(font, &text[run]) {
                let letters = other.is_none() && (!from_right || text.trim().is_empty());
                let sign = if letters { None } else { fonts.sign(font, other, text, from_right) };
                pieces.push(sign.map_or(Piece::Letters(text), Piece::Sign));
            }
            if from_right {
                pieces[start..].reverse();
            }
        }
    }
    pieces
}

static FONTS: Mutex<Fonts> = Mutex::new(Fonts { files: None, own: BTreeMap::new(), signs: None });

/// The other fonts, looked at only when a sign needs them.
struct Fonts {
    files: Option<Vec<Other>>,
    /// The text's own fonts, by where their bytes are.
    own: BTreeMap<usize, Arc<fontdb::Database>>,
    /// By their font, whether they are read from right to left, and their text.
    signs: Option<HashMap<(usize, bool, String), Option<Arc<Sign>>>>,
}

struct Other {
    file: PathBuf,
    /// Which of the fonts in the file.
    index: u32,
    has: Option<HashSet<char>>,
    font: Option<Arc<fontdb::Database>>,
}

impl Fonts {
    /// The first font with this sign.
    fn with(&mut self, sign: &str) -> Option<usize> {
        let files = self.files.get_or_insert_with(|| crate::sys::fonts::other_files().into_iter().map(|(file, index)| Other { file, index, has: None, font: None }).collect());
        files.iter_mut().position(|f| {
            let has = f.has.get_or_insert_with(|| {
                let Ok(bytes) = std::fs::read(&f.file) else { return HashSet::new() };
                FontRef::try_from_slice_and_index(&bytes, f.index).map(|font| font.codepoint_ids().map(|(_, c)| c).collect()).unwrap_or_default()
            });
            sign.chars().any(|c| !unseen(c)) && sign.chars().all(|c| unseen(c) || has.contains(&c))
        })
    }

    /// The text in parts that one font has, each with the other font it needs.
    fn parts<'a>(&mut self, font: &FontRef, text: &'a str) -> Vec<(&'a str, Option<usize>)> {
        // (Where each part starts.)
        let mut parts: Vec<(usize, Option<usize>)> = Vec::new();
        let mut alone = false;
        for (at, sign) in text.grapheme_indices(true) {
            let other = if has(font, sign) { None } else { self.with(sign) };
            let last = std::mem::replace(&mut alone, picture(sign));
            if last || alone || parts.last().is_none_or(|(_, last)| *last != other) {
                parts.push((at, other));
            }
        }
        let ends = parts.iter().skip(1).map(|p| p.0).chain([text.len()]);
        parts.iter().zip(ends).map(|((at, other), end)| (&text[*at..end], *other)).collect()
    }

    /// A part from the other font `n`, or from the text's own.
    fn sign(&mut self, own: &FontRef, n: Option<usize>, text: &str, from_right: bool) -> Option<Arc<Sign>> {
        let load = |bytes: Vec<u8>| {
            let mut font = fontdb::Database::new();
            font.load_font_data(bytes);
            Arc::new(font)
        };
        let (font, index) = match n {
            Some(n) => {
                let other = &mut self.files.as_mut()?[n];
                (other.font.get_or_insert_with(|| load(std::fs::read(&other.file).unwrap_or_default())), other.index)
            }
            None => {
                let bytes = own.font_data();
                (self.own.entry(bytes.as_ptr() as usize).or_insert_with(|| load(bytes.to_vec())), 0)
            }
        };
        let key = (Arc::as_ptr(font) as usize, from_right, text.to_string());
        let signs = self.signs.get_or_insert_default();
        if let Some(known) = signs.get(&key) {
            return known.clone();
        }
        // (Each letter typed makes a new text.)
        if signs.len() > 500 {
            signs.clear();
        }
        let sign = Sign::new(font.clone(), index, text, from_right).map(Arc::new);
        signs.insert(key, sign.clone());
        sign
    }
}

/// The text in a drawing.
fn text_in(group: &usvg::Group) -> Option<&usvg::Text> {
    group.children().iter().find_map(|n| match n {
        usvg::Node::Text(t) => Some(&**t),
        usvg::Node::Group(g) => text_in(g),
        _ => None,
    })
}

impl Sign {
    fn new(font: Arc<fontdb::Database>, index: u32, text: &str, from_right: bool) -> Option<Sign> {
        // (An empty place, as wide as its signs.)
        if text.trim().is_empty() {
            let width = text.chars().count() as f32;
            return Some(Sign { text: text.into(), width, ink: Rect::NOTHING, outline: Some(Vec::new()), tree: None });
        }
        let mut options = usvg::Options { fontdb: font, ..Default::default() };
        options.font_resolver.select_font = Box::new(move |_, all| all.faces().find(|f| f.index == index).map(|f| f.id));
        options.font_resolver.select_fallback = Box::new(|_, _, _| None);
        // (Alone, a sign without a direction of its own would go the other way, and so would spaces at the end.)
        let whole = match text.trim_end() {
            seen if from_right => format!("{}\u{202E}{seen}", &text[seen.len()..]),
            _ => text.to_string(),
        };
        let signs: String = whole.chars().map(|c| format!("&#{};", c as u32)).collect();
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"><text xml:space=\"preserve\" font-size=\"{EM}\">{signs}</text></svg>");
        let tree = usvg::Tree::from_str(&svg, &options).ok()?;
        let drawn = text_in(tree.root())?;
        let outline = drawn.flattened().children().iter().map(|n| if let usvg::Node::Path(p) = n { Some(p.data().segments()) } else { None }).collect::<Option<Vec<_>>>();
        let b = drawn.stroke_bounding_box();
        // (Its box is only as wide as the widest of the signs that belong together, such as the two of a flag.)
        let glyphs = || drawn.layouted().iter().flat_map(|s| &s.positioned_glyphs);
        let face = glyphs().next()?.font;
        let right = tree.fontdb().with_face_data(face, |bytes, index| {
            let font = FontRef::try_from_slice_and_index(bytes, index).ok()?;
            // (A sign that only says how another one looks becomes a space here, which takes no place.)
            let space = font.glyph_id(' ').0;
            let end = |g: &usvg::layout::PositionedGlyph| {
                let at = g.transform();
                at.tx + at.sx * font.h_advance_unscaled(ab_glyph::GlyphId(g.id.0))
            };
            Some(glyphs().filter(|g| g.id.0 != space).map(end).fold(0.0, f32::max))
        });
        let right = right.flatten().unwrap_or(0.0).max(drawn.bounding_box().right());
        Some(Sign {
            text: text.into(),
            width: right / EM,
            ink: Rect::from_min_max(pos2(b.left() / EM, b.top() / EM), pos2(b.right() / EM, b.bottom() / EM)),
            outline: outline.map(|paths| paths.into_iter().flatten().collect()),
            tree: Some(tree),
        })
    }

    /// What's drawn of it in text this big, which it's in at `at`.
    pub fn ink_at(&self, at: Pos2, size: f32) -> Rect {
        Rect::from_min_size(at + self.ink.min.to_vec2() * size, self.ink.size() * size)
    }

    /// Signs with colours of their own, for text this big: premultiplied.
    pub fn picture(&self, size: f32) -> Option<image::RgbaImage> {
        use resvg::tiny_skia::{Pixmap, Transform};
        let drawn = text_in(self.tree.as_ref()?.root())?.flattened();
        // (Pictures in fonts have one size, and most are bigger than the text: made smaller in one go they'd be rough.)
        let big = size.max(EM);
        let whole = |s: Vec2| (s.x.ceil().max(1.0) as u32, s.y.ceil().max(1.0) as u32);
        let (w, h) = whole(self.ink.size() * big);
        let mut pixmap = Pixmap::new(w, h)?;
        let at = Transform::from_scale(big / EM, big / EM).pre_translate(-self.ink.min.x * EM, -self.ink.min.y * EM);
        resvg::render(self.tree.as_ref()?, at, &mut pixmap.as_mut());
        put_pictures(drawn, at, &mut pixmap);
        let img = image::RgbaImage::from_raw(w, h, pixmap.take())?;
        let (w, h) = whole(self.ink.size() * size);
        Some(if big == size { img } else { image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle) })
    }
}

/// Emoji that are pictures in their font (resvg is built without them).
fn put_pictures(group: &usvg::Group, at: resvg::tiny_skia::Transform, to: &mut resvg::tiny_skia::Pixmap) {
    use resvg::tiny_skia::{FilterQuality, Pixmap, PixmapPaint};
    let at = at.pre_concat(group.transform());
    for n in group.children() {
        match n {
            usvg::Node::Group(g) => put_pictures(g, at, to),
            usvg::Node::Image(i) => {
                if let usvg::ImageKind::PNG(png) = i.kind() {
                    if let Ok(picture) = Pixmap::decode_png(png) {
                        to.draw_pixmap(0, 0, picture.as_ref(), &PixmapPaint { quality: FilterQuality::Bicubic, ..Default::default() }, at, None);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font of this computer.
    fn file(name: &str) -> Option<Vec<u8>> {
        crate::sys::fonts::other_files().iter().find(|f| f.0.ends_with(name)).and_then(|f| std::fs::read(&f.0).ok())
    }

    /// Groups of Arabic digits stand from right to left, also where the text's own font has them.
    #[test]
    fn arabic_digits_are_put_in_order() {
        let Some(bytes) = file("DejaVuSans.ttf").or_else(|| file("segoeui.ttf")) else { return };
        let font = FontRef::try_from_slice(&bytes).unwrap();
        let text = "٠١٢ ٣٤٥";
        assert!(!plain(&font, text));
        let first = match &split(&font, text)[0] {
            Piece::Letters(text) => text.to_string(),
            Piece::Sign(s) => s.text.clone(),
        };
        assert_eq!(first, "٣٤٥");
    }
}
