//! Signs that the text's own font doesn't have: emoji, symbols, other scripts. A window finds other fonts for
//! them by itself. Text that is drawn into a picture gets them here, from the same fonts.

use crate::icons::geo::{pos2, Pos2, Rect, Vec2};
use ab_glyph::{Font, FontRef};
use resvg::usvg::{self, fontdb, tiny_skia_path::PathSegment};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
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

/// It only says how the others are drawn.
fn unseen(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{2060}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0000}'..='\u{E007F}')
}

/// An emoji or a flag. None joins the next one, and some are several signs of their font, which are laid out
/// right only alone.
fn picture(sign: &str) -> bool {
    sign.chars().any(|c| matches!(c, '\u{1F000}'..='\u{1FAFF}'))
}

/// The font has all of this text.
pub fn plain(font: &FontRef, text: &str) -> bool {
    !text.chars().any(|c| missing(font, c))
}

/// What the font has, and the signs between.
pub fn split<'a>(font: &FontRef, text: &'a str) -> Vec<Piece<'a>> {
    if plain(font, text) {
        return vec![Piece::Letters(text)];
    }
    let mut fonts = FONTS.lock().unwrap_or_else(|e| e.into_inner());
    // (Where each part starts, and the other font it needs.)
    let mut parts: Vec<(usize, Option<usize>)> = Vec::new();
    let mut alone = false;
    for (at, sign) in text.grapheme_indices(true) {
        let other = if plain(font, sign) { None } else { fonts.with(sign) };
        let last = std::mem::replace(&mut alone, picture(sign));
        if last || alone || parts.last().is_none_or(|(_, last)| *last != other) {
            parts.push((at, other));
        }
    }
    let ends = parts.iter().skip(1).map(|p| p.0).chain([text.len()]);
    let pieces = parts.iter().zip(ends).map(|((at, other), end)| (&text[*at..end], other));
    pieces.map(|(text, other)| other.and_then(|n| fonts.sign(n, text)).map_or(Piece::Letters(text), Piece::Sign)).collect()
}

static FONTS: Mutex<Fonts> = Mutex::new(Fonts { files: None, signs: None });

/// The other fonts, looked at only when a sign needs them.
struct Fonts {
    files: Option<Vec<Other>>,
    signs: Option<HashMap<String, Option<Arc<Sign>>>>,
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

    fn sign(&mut self, n: usize, text: &str) -> Option<Arc<Sign>> {
        let signs = self.signs.get_or_insert_default();
        if let Some(known) = signs.get(text) {
            return known.clone();
        }
        // (Each letter typed makes a new text.)
        if signs.len() > 500 {
            signs.clear();
        }
        let other = &mut self.files.as_mut()?[n];
        let font = other.font.get_or_insert_with(|| {
            let mut font = fontdb::Database::new();
            font.load_font_data(std::fs::read(&other.file).unwrap_or_default());
            Arc::new(font)
        });
        let sign = Sign::new(font.clone(), other.index, text).map(Arc::new);
        signs.insert(text.into(), sign.clone());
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
    fn new(font: Arc<fontdb::Database>, index: u32, text: &str) -> Option<Sign> {
        // (An empty place, as wide as its signs.)
        if text.trim().is_empty() {
            let width = text.chars().count() as f32;
            return Some(Sign { text: text.into(), width, ink: Rect::NOTHING, outline: Some(Vec::new()), tree: None });
        }
        let mut options = usvg::Options { fontdb: font, ..Default::default() };
        options.font_resolver.select_font = Box::new(move |_, all| all.faces().find(|f| f.index == index).map(|f| f.id));
        options.font_resolver.select_fallback = Box::new(|_, _, _| None);
        let signs: String = text.chars().map(|c| format!("&#{};", c as u32)).collect();
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"><text font-size=\"{EM}\">{signs}</text></svg>");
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
