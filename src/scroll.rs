//! Scrolling capture: pictures of an area taken while the page under it scrolls, joined into one
//! long picture. Joining finds how far the content moved between two pictures by comparing rows;
//! rows that stay put at the top and bottom (headers, footers) are kept only once.
//!
//! Pages change a little while they scroll: the thin scroll bar of browsers fades in at the edge,
//! headers get a shadow, links under the pointer light up. So rows are compared in 8 parts across
//! (leaving out the edges, where scroll bars are) and count as the same when most of their parts
//! with something in them are equal; the offset is the one most rows agree on.

use image::RgbaImage;

const PARTS: usize = 8;

/// A row: a number for each part across (equal parts, equal numbers) and which parts have detail.
#[derive(Clone, PartialEq)]
struct Row {
    parts: [u64; PARTS],
    detail: [bool; PARTS],
    /// The first pixel left of the parts (a plain row's colour).
    colour: [u8; 4],
}

impl Row {
    fn plain(&self) -> bool {
        !self.detail.iter().any(|d| *d)
    }
}

/// Columns left out at each edge (scroll bars live there).
fn margin(w: usize) -> usize {
    if w < 120 { 0 } else { (w / 30).clamp(20, 40) }
}

fn rows(img: &RgbaImage) -> Vec<Row> {
    let w = img.width() as usize;
    let m = margin(w);
    let inner = w - 2 * m;
    img.as_raw()
        .chunks_exact(w * 4)
        .map(|r| {
            let mut row = Row { parts: [0; PARTS], detail: [false; PARTS], colour: [r[m * 4], r[m * 4 + 1], r[m * 4 + 2], r[m * 4 + 3]] };
            for p in 0..PARTS {
                let (a, b) = (m + inner * p / PARTS, m + inner * (p + 1) / PARTS);
                let px = &r[a * 4..b.max(a + 1).min(w) * 4];
                let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                for byte in px {
                    h = (h ^ *byte as u64).wrapping_mul(0x100_0000_01b3);
                }
                row.parts[p] = h;
                row.detail[p] = px.chunks_exact(4).any(|q| q != &px[..4]);
            }
            row
        })
        .collect()
}

/// Two rows show the same thing: plain rows exactly, others in at least 3 of every 4 parts that
/// have something in them.
fn same(x: &Row, y: &Row) -> bool {
    let looked: Vec<usize> = (0..PARTS).filter(|p| x.detail[*p] || y.detail[*p]).collect();
    if looked.is_empty() {
        return x.parts == y.parts;
    }
    let equal = looked.iter().filter(|p| x.parts[**p] == y.parts[**p]).count();
    equal * 4 >= looked.len() * 3
}

/// Nothing moved between the two pictures.
fn unmoved(a: &[Row], b: &[Row]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y))
}

/// How the second picture follows the first: rows fixed at the top and bottom, and how far the
/// rest moved up. None when nothing moved (the end of the page) or no match was found.
pub fn movement(a: &RgbaImage, b: &RgbaImage) -> Option<(usize, usize, usize)> {
    if a.dimensions() != b.dimensions() {
        return None;
    }
    let (ra, rb) = (rows(a), rows(b));
    let h = ra.len();
    let top = (0..h).take_while(|i| same(&ra[*i], &rb[*i])).count();
    if top == h {
        return None;
    }
    let mut bottom = (0..h).rev().take_while(|i| same(&ra[*i], &rb[*i])).count();
    // Blank rows look alike everywhere: blank rows in the page's own background colour at the
    // edge of the moving part are page, not a fixed header or footer. (Solid bars in another
    // colour stay fixed.)
    let background: Vec<[u8; 4]> = ra[top..h - bottom].iter().filter(|r| r.plain()).map(|r| r.colour).collect();
    let page_blank = |r: &Row| r.plain() && background.contains(&r.colour);
    while bottom > 0 && page_blank(&ra[h - bottom]) && page_blank(&rb[h - bottom]) {
        bottom -= 1;
    }
    let mut top = top;
    while top > 0 && page_blank(&ra[top - 1]) && page_blank(&rb[top - 1]) {
        top -= 1;
    }
    let (lo, hi) = (top, h - bottom);
    let need = ((hi - lo) / 10).max(8);
    // (score, dy, rows agreeing)
    let mut best: Option<(f64, usize, usize)> = None;
    for dy in 1..(hi - lo) {
        // Row i of the new picture is row i + dy of the old one.
        let (mut agree, mut looked) = (0usize, 0usize);
        for i in lo..hi - dy {
            if rb[i].plain() && ra[i + dy].plain() {
                continue; // plain rows match anywhere: they don't count
            }
            looked += 1;
            agree += same(&rb[i], &ra[i + dy]) as usize;
        }
        if looked < need || agree < 8 {
            continue;
        }
        let score = agree as f64 / looked as f64;
        if score >= 0.6 && best.is_none_or(|b| score > b.0 + 1e-9 || ((score - b.0).abs() <= 1e-9 && agree > b.2)) {
            best = Some((score, dy, agree));
        }
    }
    best.map(|b| (top, bottom, b.1))
}

/// Joins pictures into one long one.
pub struct Stitch {
    body: Vec<u8>,
    w: u32,
    /// Rows at the bottom that stay put (a footer): left off until the end.
    footer: Option<RgbaImage>,
    last: RgbaImage,
    pub shots: usize,
}

impl Stitch {
    pub fn new(first: RgbaImage) -> Stitch {
        Stitch { body: first.as_raw().clone(), w: first.width(), footer: None, last: first, shots: 1 }
    }

    /// The picture joined last.
    pub fn last(&self) -> &RgbaImage {
        &self.last
    }

    pub fn height(&self) -> u32 {
        (self.body.len() / (self.w as usize * 4)) as u32
    }

    /// Add the next picture; how many new rows it brought (0: nothing moved, None: no match).
    pub fn add(&mut self, next: RgbaImage) -> Option<u32> {
        let (_, bottom, dy) = match movement(&self.last, &next) {
            Some(m) => m,
            None if unmoved(&rows(&self.last), &rows(&next)) => return Some(0),
            None => return None,
        };
        let row = self.w as usize * 4;
        let h = next.height() as usize;
        if self.footer.is_none() && bottom > 0 {
            // The first time the footer shows up: take it off the end for now.
            let cut = self.body.len() - bottom * row;
            self.body.truncate(cut);
        }
        if bottom > 0 {
            self.footer = Some(image::imageops::crop_imm(&next, 0, (h - bottom) as u32, self.w, bottom as u32).to_image());
        }
        let raw = next.as_raw();
        self.body.extend_from_slice(&raw[(h - bottom - dy) * row..(h - bottom) * row]);
        self.last = next;
        self.shots += 1;
        Some(dy as u32)
    }

    pub fn finish(mut self) -> RgbaImage {
        if let Some(f) = &self.footer {
            self.body.extend_from_slice(f.as_raw());
        }
        let h = self.height();
        RgbaImage::from_raw(self.w, h, self.body).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long made-up page with a fixed header and footer, looked at through a window while it
    /// scrolls by uneven steps: joined back, it's exactly the page.
    #[test]
    fn pages_are_joined_exactly() {
        let (w, view, page_h) = (120u32, 200u32, 900u32);
        let noise = |x: u32, y: u32| ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) >> 9) as u8;
        let page = RgbaImage::from_fn(w, page_h, |x, y| image::Rgba([noise(x, y), (y % 251) as u8, if y % 40 < 3 { 255 } else { 30 }, 255]));
        let (head, foot) = (24u32, 16u32);
        let shot = |at: u32| {
            RgbaImage::from_fn(w, view, |x, y| {
                if y < head {
                    image::Rgba([200, 10, 10, 255])
                } else if y >= view - foot {
                    image::Rgba([10, 200, 10, 255])
                } else {
                    *page.get_pixel(x, at + y - head)
                }
            })
        };
        let inner = view - head - foot;
        let mut s = Stitch::new(shot(0));
        let mut at = 0;
        for step in [37u32, 90, 5, 120, 61, 140, 2] {
            at = (at + step).min(page_h - inner);
            assert!(s.add(shot(at)).is_some());
        }
        while at < page_h - inner {
            at = (at + 100).min(page_h - inner);
            s.add(shot(at));
        }
        assert_eq!(s.add(shot(at)), Some(0), "the end: nothing moved");
        let out = s.finish();
        assert_eq!(out.height(), head + page_h + foot);
        for y in 0..page_h {
            assert_eq!(out.get_pixel(5, head + y), page.get_pixel(5, y), "row {y}");
        }
        assert_eq!(out.get_pixel(0, 0).0, [200, 10, 10, 255]);
        assert_eq!(out.get_pixel(0, out.height() - 1).0, [10, 200, 10, 255]);
    }
    /// Scrolling by hand: a jump too big to join and a scroll back up give no join (the bar asks
    /// to scroll back); once the page overlaps again it carries on, and the result is
    /// still exactly the page.
    #[test]
    fn scrolling_by_hand_recovers() {
        let (w, view, page_h) = (100u32, 180u32, 1200u32);
        let noise = |x: u32, y: u32| ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) >> 9) as u8;
        let page = RgbaImage::from_fn(w, page_h, |x, y| image::Rgba([noise(x, y), (y % 251) as u8, 90, 255]));
        let shot = |at: u32| image::imageops::crop_imm(&page, 0, at, w, view).to_image();
        let mut s = Stitch::new(shot(0));
        assert!(s.add(shot(60)).is_some());
        assert_eq!(s.add(shot(60 + view + 40)), None, "too far: no join");
        assert_eq!(s.add(shot(30)), None, "scrolled up: no join");
        assert_eq!(s.last(), &shot(60), "what's joined is kept");
        assert!(s.add(shot(60 + view - 20)).is_some(), "overlapping again");
        let mut at = 60 + view - 20;
        while at < page_h - view {
            at = (at + 70).min(page_h - view);
            assert!(s.add(shot(at)).is_some());
        }
        let out = s.finish();
        assert_eq!(out.height(), page_h);
        assert_eq!(out, page);
    }
    /// A browser-like page: the thin scroll bar fades in at the right edge once scrolling starts
    /// (its thumb moving), the header gets a shadow after the first scroll, and a row of links
    /// under the pointer lights up. Joined anyway, the page comes back exactly (the scroll bar's
    /// edge aside).
    #[test]
    fn browser_changes_while_scrolling() {
        let (w, view, page_h, head) = (400u32, 300u32, 1500u32, 30u32);
        let noise = |x: u32, y: u32| ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) >> 9) as u8;
        // Text-like rows: short lines on some rows, blank gaps between paragraphs.
        let page = RgbaImage::from_fn(w, page_h, |x, y| {
            let line = y / 18;
            let len = 60 + (line * 37 % 300);
            if y % 18 < 12 && x > 24 && x < 24 + len && line % 7 != 6 { image::Rgba([noise(x, y) / 2, noise(x, y) / 3, 40, 255]) } else { image::Rgba([250, 250, 250, 255]) }
        });
        let shot = |at: u32, n: usize| {
            RgbaImage::from_fn(w, view, |x, y| {
                if y < head {
                    // The header: a shadow at its bottom once the page has scrolled.
                    if n > 0 && y >= head - 4 { image::Rgba([180, 180, 180, 255]) } else { image::Rgba([40, 90, 160, 255]) }
                } else if n > 0 && x >= w - 10 {
                    // The scroll bar, faded in, its thumb where the page is.
                    let thumb = head + at * (view - head) / page_h;
                    if y >= thumb && y < thumb + 40 { image::Rgba([120, 120, 120, 255]) } else { image::Rgba([235, 235, 235, 255]) }
                } else {
                    let mut p = *page.get_pixel(x, at + y - head);
                    // Links under the pointer light up (a band across the middle, every other shot).
                    if n % 2 == 1 && (150..168).contains(&y) && (150..250).contains(&x) && p[2] == 40 {
                        p = image::Rgba([0, 0, 255, 255]);
                    }
                    p
                }
            })
        };
        let inner = view - head;
        let mut s = Stitch::new(shot(0, 0));
        let mut at = 0;
        let mut n = 0;
        while at < page_h - inner {
            at = (at + 53 + (n as u32 * 29) % 90).min(page_h - inner);
            n += 1;
            let got = s.add(shot(at, n));
            assert!(got.is_some_and(|d| d > 0), "shot {n} at {at} should join");
        }
        let out = s.finish();
        assert_eq!(out.height(), head + page_h, "joined length");
        for y in 0..page_h {
            for x in [30, 120, 300] {
                assert_eq!(out.get_pixel(x, head + y), page.get_pixel(x, y), "row {y}, column {x}");
            }
        }
    }
}
