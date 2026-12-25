//! Signs that the text's own font doesn't have: emoji, symbols, other scripts. A window finds other fonts for
//! them by itself. Text that is drawn into a picture gets them here, from the same fonts. So does text that is
//! read from right to left, whose letters have to be put in order and joined.

use crate::icons::geo::{pos2, Pos2, Rect, Vec2};
use crate::locks::Mutex;
use ab_glyph::{Font, FontRef};
use resvg::usvg::{self, fontdb, tiny_skia_path::PathSegment};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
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

/// It stands on the letter before it, such as an accent.
fn on_another(c: char) -> bool {
    bidi_class(c) == BidiClass::NSM && !unseen(c)
}

fn has(font: &FontRef, text: &str) -> bool {
    !text.chars().any(|c| !unseen(c) && missing(font, c))
}

/// The font has all of this text, and it's drawn one letter after the other.
pub fn plain(font: &FontRef, text: &str) -> bool {
    has(font, text) && !text.chars().any(|c| backwards(c) || on_another(c) || unseen(c))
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
                let letters = other.is_none() && (text.trim().is_empty() || !from_right && !text.chars().any(on_another));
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
        let files = self.files.get_or_insert_with(|| crate::os::fonts::other_files().into_iter().map(|(file, index)| Other { file, index, has: None, font: None }).collect());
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

/// Several glyphs can make one sign together, such as a letter and a vowel before it, and usvg goes on after
/// the widest of them. How much further each letter has to stand for them all to fit, at the size `EM`; the last
/// one is for what follows the text.
fn further(font: &fontdb::Database, index: u32, text: &str, from_right: bool) -> Option<Vec<f32>> {
    let shape = |bytes: &[u8]| {
        let font = rustybuzz::Face::from_slice(bytes, index)?;
        let mut letters = rustybuzz::UnicodeBuffer::new();
        letters.push_str(text);
        letters.set_direction(if from_right { rustybuzz::Direction::RightToLeft } else { rustybuzz::Direction::LeftToRight });
        let glyphs = rustybuzz::shape(&font, &[], letters);
        let wide: Vec<(u32, i32)> = glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()).map(|(g, at)| (g.cluster, at.x_advance)).collect();
        let mut more = vec![0.0; text.chars().count() + 1];
        let mut left = 0;
        for sign in wide.chunk_by(|a, b| a.0 == b.0) {
            more[text[..sign[0].0 as usize].chars().count()] = left as f32 * EM / font.units_per_em() as f32;
            left = sign.iter().map(|g| g.1).sum::<i32>() - sign.iter().map(|g| g.1).max()?.max(0);
        }
        *more.last_mut()? = left as f32 * EM / font.units_per_em() as f32;
        Some(more)
    };
    font.with_face_data(font.faces().find(|f| f.index == index)?.id, |bytes, _| shape(bytes))?
}

impl Sign {
    fn new(font: Arc<fontdb::Database>, index: u32, text: &str, from_right: bool) -> Option<Sign> {
        // (An empty place, as wide as its signs.)
        if text.trim().is_empty() {
            let width = text.chars().count() as f32;
            return Some(Sign { text: text.into(), width, ink: Rect::NOTHING, outline: Some(Vec::new()), tree: None });
        }
        let seen = text.trim_end();
        let shaped = if from_right { seen } else { text };
        let mut more = further(&font, index, shaped, from_right)?;
        let after = more.pop()?;
        let mut options = usvg::Options { fontdb: font, ..Default::default() };
        options.font_resolver.select_font = Box::new(move |_, all| all.faces().find(|f| f.index == index).map(|f| f.id));
        options.font_resolver.select_fallback = Box::new(|_, _, _| None);
        // (Alone, a sign without a direction of its own would go the other way, and so would spaces at the end.)
        let first = if from_right { format!("{}\u{202E}", &text[seen.len()..]) } else { String::new() };
        let signs: String = first.chars().chain(shaped.chars()).map(|c| format!("&#{};", c as u32)).collect();
        let more: String = first.chars().map(|_| 0.0).chain(more).map(|x| format!("{x} ")).collect();
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"><text xml:space=\"preserve\" font-size=\"{EM}\" dx=\"{more}\">{signs}</text></svg>");
        let tree = usvg::Tree::from_str(&svg, &options).ok()?;
        let drawn = text_in(tree.root())?;
        let outline = drawn.flattened().children().iter().map(|n| if let usvg::Node::Path(p) = n { Some(p.data().segments()) } else { None }).collect::<Option<Vec<_>>>();
        let b = drawn.stroke_bounding_box();
        Some(Sign {
            text: text.into(),
            width: (drawn.bounding_box().right() + after) / EM,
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
        crate::os::fonts::other_files().iter().find(|f| f.0.ends_with(name)).and_then(|f| std::fs::read(&f.0).ok())
    }

    /// A window doesn't look at the marks after a sign that ask for colours or for none, so they change nothing here.
    #[test]
    fn marks_choose_no_other_font() {
        let Some(own) = crate::os::fonts::text_file() else { return };
        let own = FontRef::try_from_slice(&own).unwrap();
        let mut fonts = Fonts { files: None, own: BTreeMap::new(), signs: None };
        for sign in ["❤", "☺", "©", "™", "✓", "1", "a"] {
            let alone = fonts.parts(&own, sign)[0].1;
            for mark in ['\u{FE0F}', '\u{FE0E}'] {
                assert_eq!(fonts.parts(&own, &format!("{sign}{mark}"))[0].1, alone, "{sign}");
            }
        }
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
