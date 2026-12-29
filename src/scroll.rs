//! Scrolling capture: pictures of an area taken while the page under it scrolls, joined into one
//! long picture. Joining finds how far the content moved between two pictures by comparing rows;
//! rows that stay put at the top and bottom (headers, footers) are kept only once.
//!
//! Pages change a little while they scroll: the thin scroll bar of browsers fades in at the edge,
//! headers get a shadow, links under the pointer light up. So rows are compared in 16 parts across
//! (leaving out the edges, where scroll bars are) and count as the same when most of their parts
//! with something in them are equal; the offset is the one most rows agree on.

mod floating;
mod pictures;

use image::RgbaImage;
use pictures::{came_in, filled, HIGH};

const PARTS: usize = 16;
/// So many rows at the lower edge of a picture are taken from the next one, if that has them.
const EDGE: usize = 48;

/// A row: a number for each part across (equal parts, equal numbers) and which parts have detail.
#[derive(Clone, PartialEq)]
struct Row {
    parts: [u64; PARTS],
    detail: [bool; PARTS],
    tone: [u16; PARTS],
    /// The first pixel left of the parts (a plain row's colour).
    colour: [u8; 4],
}

impl Row {
    fn of(r: &[u8]) -> Row {
        let w = r.len() / 4;
        let m = margin(w);
        let inner = w - 2 * m;
        let mut row = Row {
            parts: [0; PARTS],
            detail: [false; PARTS],
            tone: [0; PARTS],
            colour: [r[m * 4], r[m * 4 + 1], r[m * 4 + 2], r[m * 4 + 3]],
        };
        for p in 0..PARTS {
            let (a, b) = (m + inner * p / PARTS, m + inner * (p + 1) / PARTS);
            let px = &r[a * 4..b.max(a + 1).min(w) * 4];
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            let mut sum = 0u64;
            for pixel in px.chunks_exact(4) {
                let word = u32::from_le_bytes(pixel.try_into().unwrap());
                h = (h ^ word as u64).wrapping_mul(0x100_0000_01b3);
                sum += u64::from(pixel[0]) + 2 * u64::from(pixel[1]) + u64::from(pixel[2]);
            }
            row.tone[p] = (sum / (px.len() / 4) as u64) as u16;
            row.parts[p] = h;
            row.detail[p] = px.chunks_exact(4).any(|q| q != &px[..4]);
        }
        row
    }

    fn plain(&self) -> bool {
        !self.detail.iter().any(|d| *d)
    }
}

/// Columns left out at each edge (scroll bars live there).
fn margin(w: usize) -> usize {
    if w < 120 {
        0
    } else {
        (w / 30).clamp(20, 40)
    }
}

fn rows(img: &RgbaImage) -> Vec<Row> {
    let lines: Vec<&[u8]> = img.as_raw().chunks_exact(img.width() as usize * 4).collect();
    let least = (1usize << 17).div_ceil(img.width() as usize);
    crate::cores::parts(&lines, least, |_, some| some.iter().map(|line| Row::of(line)).collect())
}

/// A picture that is compared with the one before it and the one after it: its rows are looked at once.
#[derive(Clone)]
pub struct Seen {
    img: RgbaImage,
    rows: std::cell::OnceCell<Vec<Row>>,
}

impl From<RgbaImage> for Seen {
    fn from(img: RgbaImage) -> Seen {
        Seen { img, rows: Default::default() }
    }
}

impl Seen {
    fn rows(&self) -> &[Row] {
        self.rows.get_or_init(|| rows(&self.img))
    }
}

/// Two rows show the same thing: plain rows exactly, others in at least 3 of every 4 parts that
/// have something in them.
fn same(x: &Row, y: &Row) -> bool {
    let mut looked = 0;
    let mut equal = 0;
    for p in 0..PARTS {
        if x.detail[p] || y.detail[p] {
            looked += 1;
            equal += (x.parts[p] == y.parts[p]) as usize;
        }
    }
    if looked == 0 {
        x.parts == y.parts
    } else {
        equal * 4 >= looked * 3
    }
}

/// Vote on displacement using distinctive parts of rows that actually changed.
/// A fixed navigation pane cannot outvote a moving column. Repeated stripes and
/// blank areas provide no unique anchor, so leave them to the full comparison.
fn anchored_shift(a: &[Row], b: &[Row]) -> Option<(i32, bool)> {
    let h = a.len();
    let mut votes = vec![0usize; 2 * h + 1];
    let mut evidence = vec![0usize; 2 * h + 1];
    let mut by_part = vec![[0usize; PARTS]; 2 * h + 1];
    let mut changed = [0usize; PARTS];
    let mut seen = vec![usize::MAX; 2 * h + 1];
    let mut index = std::collections::HashMap::with_capacity(h * PARTS);
    for (i, row) in a.iter().enumerate() {
        for p in 0..PARTS {
            if row.detail[p] {
                index
                    .entry((p, row.parts[p]))
                    .and_modify(|at| *at = h)
                    .or_insert(i);
            }
        }
    }
    for (j, row) in b.iter().enumerate() {
        for p in 0..PARTS {
            if !row.detail[p] || row.parts[p] == a[j].parts[p] {
                continue;
            }
            changed[p] += 1;
            let Some(&i) = index.get(&(p, row.parts[p])) else {
                continue;
            };
            if i == h {
                continue;
            }
            let bin = h + i - j;
            votes[bin] += 1;
            by_part[bin][p] += 1;
            if seen[bin] != j {
                seen[bin] = j;
                evidence[bin] += 1;
            }
        }
    }
    if let Some(dy) = beside_a_list(&by_part, &changed) {
        return Some((dy, true));
    }
    let (best, _) = votes.iter().enumerate().max_by_key(|(_, n)| **n)?;
    // (A browser rounds the place of each picture and of the text by itself: one of them can go a pixel further.)
    let beside = [best.wrapping_sub(1), best + 1].into_iter().filter(|n| evidence.get(*n).is_some_and(|rows| *rows >= 8)).map(|n| votes[n]).max();
    let (count, all) = (votes[best] + beside.unwrap_or(0), votes.iter().sum::<usize>());
    if evidence[best] < 8 || count * 2 <= all {
        return None;
    }
    let dy = best as i32 - h as i32;
    // (A picture that came in on the way tells nothing about it. Where votes are for another distance too, it may be none.)
    let clear = count * 10 >= all * 9;
    let pictures = if clear { came_in(a, b, dy, HIGH) } else { vec![[false; PARTS]; h] };
    let d = dy.unsigned_abs() as usize;
    let new = |i: usize| if dy > 0 { i } else { i + d };
    let (up, down) = if dy > 0 { (a, b) } else { (b, a) };
    let (mut matches, mut total) = (0, 0);
    for i in 0..h - d {
        for p in 0..PARTS {
            if down[i].parts[p] == up[i].parts[p] || (!down[i].detail[p] && !up[i + d].detail[p]) || pictures[new(i)][p] {
                continue;
            }
            let equal = down[i].parts[p] == up[i + d].parts[p];
            // (A picture that has only begun to come in is still nearly the same.)
            total += usize::from(equal || !clear || down[i].tone[p].abs_diff(up[i + d].tone[p]) > 10);
            matches += usize::from(equal);
        }
    }
    (matches >= 8 && matches * 2 >= total).then_some((dy, matches * 10 >= total * 9))
}

/// A list at the side goes with the page until it is held at the edge, or from where it was let go: in the picture
/// where that happens it went less far than the page, and it can have more rows with something in them. A list of
/// contents can also scroll by itself to where the page is. So each part across tells its own distance (`votes` has
/// them for each distance), and what most of them say counts: more than three of five for the longest one, else
/// two of three of all parts that changed. None: all went the same way, or it can't be told.
fn beside_a_list(votes: &[[usize; PARTS]], changed: &[usize; PARTS]) -> Option<i32> {
    let far = |p: usize| {
        let (at, most) = votes.iter().enumerate().max_by_key(|(_, n)| n[p])?;
        let all: usize = votes.iter().map(|n| n[p]).sum();
        (most[p] >= 8 && most[p] * 10 >= all * 9).then_some(at as i32 - (votes.len() / 2) as i32)
    };
    let far: Vec<i32> = (0..PARTS).filter_map(far).collect();
    let with_it = |page: i32| far.iter().filter(|by| **by == page).count();
    let page = far.iter().copied().max_by_key(|by| with_it(*by))?;
    let longest = far.iter().all(|by| by.signum() == page.signum() && by.abs() <= page.abs());
    let most = with_it(page);
    (most < far.len() && if longest { most * 5 > far.len() * 3 } else { most * 3 >= changed.iter().filter(|n| **n >= 8).count() * 2 }).then_some(page)
}

/// Subpixel text and driver colour rounding can change every exact hash.
/// Use the tonal pattern only when many *changed* rows support a clear winner.
fn soft_shift(a: &[Row], b: &[Row]) -> Option<i32> {
    let mut anchors = Vec::new();
    for (i, (old, new)) in a.iter().zip(b).enumerate() {
        let mut active = [false; PARTS];
        let mut count = 0;
        for (p, on) in active.iter_mut().enumerate() {
            *on = old.tone[p].abs_diff(new.tone[p]) > 24;
            count += usize::from(*on);
        }
        if count >= 3 {
            anchors.push((i, active, count));
        }
    }
    let mut votes = vec![0usize; 2 * a.len() + 1];
    let step = anchors.len().div_ceil(160).max(1);
    for (i, active, count) in anchors.iter().step_by(step) {
        for (j, row) in a.iter().enumerate() {
            let mut bad = 0;
            for p in 0..PARTS {
                if active[p] && row.tone[p].abs_diff(b[*i].tone[p]) > 10 {
                    bad += 1;
                    if bad * 5 > *count {
                        break;
                    }
                }
            }
            if bad * 5 <= *count {
                votes[a.len() + j - *i] += 1;
            }
        }
    }
    let mut best = (0.0, 0);
    let mut runner = 0.0f64;
    for (bin, &score) in votes.iter().enumerate() {
        // (Too few to win, but still enough to cast doubt on another one.)
        if score < 5 {
            continue;
        }
        let dy = bin as i32 - a.len() as i32;
        let possible = anchors
            .iter()
            .step_by(step)
            .filter(|(i, _, _)| (0..a.len() as i32).contains(&(*i as i32 + dy)))
            .count();
        if score * 3 < possible * 2 {
            continue;
        }
        let quality = score as f64 / (possible as f64 + 3.);
        if score >= 10 && quality > best.0 {
            runner = runner.max(best.0);
            best = (quality, dy);
        } else {
            runner = runner.max(quality);
        }
    }
    (best.0 > runner + 0.04).then_some(best.1)
}

/// How many rows at the top and at the bottom stay where they are, as headers and footers do.
/// None: all of them.
fn fixed(ra: &[Row], rb: &[Row]) -> Option<(usize, usize)> {
    let h = ra.len();
    let top = (0..h).take_while(|i| ra[*i].parts == rb[*i].parts).count();
    if top == h {
        return None;
    }
    let mut bottom = (0..h)
        .rev()
        .take_while(|i| ra[*i].parts == rb[*i].parts)
        .count();
    // Blank rows look alike everywhere: blank rows in the page's own background colour at the
    // edge of the moving part are page, not a fixed header or footer. (Solid bars in another
    // colour stay fixed.)
    let background: Vec<[u8; 4]> = ra[top..h - bottom]
        .iter()
        .filter(|r| r.plain())
        .map(|r| r.colour)
        .collect();
    let page_blank = |r: &Row| r.plain() && background.contains(&r.colour);
    while bottom > 0 && page_blank(&ra[h - bottom]) && page_blank(&rb[h - bottom]) {
        bottom -= 1;
    }
    let mut top = top;
    while top > 0 && page_blank(&ra[top - 1]) && page_blank(&rb[top - 1]) {
        top -= 1;
    }
    Some((top, bottom))
}

/// The rows repeat after so many of them, from top to bottom (after one: an even area). Then a page that
/// moves by them looks as if it stood still.
fn period(rows: &[Row]) -> Option<usize> {
    (1..=rows.len() / 2).find(|by| rows.iter().zip(&rows[*by..]).all(|(a, b)| a.parts == b.parts))
}

/// The places in these pictures where one row and the next differ. One that comes again somewhere, like the
/// lines of a table, tells no distance: it fits at each of them.
struct Edges<'a> {
    a: &'a [Row],
    b: &'a [Row],
    count: std::collections::HashMap<[&'a [u64; PARTS]; 2], [usize; 2]>,
}

impl<'a> Edges<'a> {
    fn new(a: &'a [Row], b: &'a [Row]) -> Edges<'a> {
        let mut count = std::collections::HashMap::new();
        for (n, rows) in [a, b].into_iter().enumerate() {
            for r in rows.windows(2).filter(|r| r[0].parts != r[1].parts) {
                count.entry([&r[0].parts, &r[1].parts]).or_insert([0; 2])[n] += 1;
            }
        }
        Edges { a, b, count }
    }

    /// This row and the next differ like this once in each of the pictures.
    fn once(&self, r: &'a [Row]) -> bool {
        self.count.get(&[&r[0].parts, &r[1].parts]) == Some(&[1, 1])
    }

    /// The same for colours that are only alike: in one part across, an edge that both have once, at this
    /// distance.
    fn tells(&self, dy: i32) -> bool {
        let pair = |r: &[Row], p: usize| [r[0].tone[p], r[1].tone[p]];
        let alike = |x: [u16; 2], y: [u16; 2]| x[0].abs_diff(y[0]) <= 10 && x[1].abs_diff(y[1]) <= 10;
        let both: Vec<_> = (0..self.b.len()).filter_map(|i| Some((self.a.get(usize::try_from(i as i32 + dy).ok()?)?, &self.b[i], &self.a[i]))).collect();
        (0..PARTS).any(|p| {
            // (Of the rows that changed: a part that stays, such as a list at the side, tells nothing.)
            let moved: Vec<_> = both.iter().filter(|(_, now, before)| now.parts[p] != before.parts[p]).collect();
            let fit = moved.iter().filter(|(from, now, _)| from.tone[p].abs_diff(now.tone[p]) <= 10).count();
            fit * 10 >= moved.len() * 9 && self.b.windows(2).enumerate().any(|(i, r)| {
                let edge = pair(r, p);
                let only = |rows: &[Row], at: i32| {
                    let mut there = rows.windows(2).enumerate().filter(|(_, x)| alike(pair(x, p), edge)).map(|(i, _)| i as i32);
                    there.next() == Some(at) && there.next().is_none()
                };
                edge[0].abs_diff(edge[1]) > 24 && only(self.b, i as i32) && only(self.a, i as i32 + dy)
            })
        })
    }
}

/// The furthest that a page goes from one picture to the next: three steps of the wheel.
const JUMP: usize = 360;

/// The page can also have gone another way, all of what both pictures show then being the same: what is in
/// the new picture came into view, and it only looks like what was in the old one and is gone.
fn another_way(a: &[Row], b: &[Row], dy: i32, most: usize) -> bool {
    let most = (a.len() * 3 / 4).min(most) as i32;
    (-most..=most).any(|by| by != 0 && by != dy && fits(a, b, by))
}

/// All rows that both pictures show are the same when the page moved by `dy`.
fn fits(a: &[Row], b: &[Row], dy: i32) -> bool {
    let (a, b) = if dy > 0 { (a, b) } else { (b, a) };
    a.iter().skip(dy.unsigned_abs() as usize).zip(b).all(|(a, b)| a.parts == b.parts)
}

/// Everything fits at `dy`, and that is hardly by chance.
fn certain(a: &[Row], b: &[Row], dy: i32) -> bool {
    fits(a, b, dy) && by_no_chance(a, b, dy)
}

/// More rows that each picture has only once are the same at `dy` than a line of text is high.
fn by_no_chance(a: &[Row], b: &[Row], dy: i32) -> bool {
    let mut count = std::collections::HashMap::new();
    for (n, rows) in [a, b].into_iter().enumerate() {
        for r in rows.iter().filter(|r| !r.plain()) {
            count.entry(&r.parts).or_insert([0; 2])[n] += 1;
        }
    }
    let (from, d) = (dy.max(0) as usize, dy.unsigned_abs() as usize);
    let onto = (-dy).max(0) as usize;
    let both = a[from..from + a.len() - d].iter().zip(&b[onto..]);
    both.filter(|(a, b)| a.parts == b.parts && count.get(&a.parts) == Some(&[1, 1])).count() >= 24
}

/// Signed change in page position. None: it can't be told, or it can as well be another one.
fn movement(ra: &[Row], rb: &[Row]) -> Option<(usize, usize, i32)> {
    movement_within(ra, rb, JUMP)
}

/// The same when it is known that the page moved no further than `most`.
fn movement_within(ra: &[Row], rb: &[Row], most: usize) -> Option<(usize, usize, i32)> {
    movement_of_all(ra, rb, most).or_else(|| {
        // (What is under a bar in one of two pictures tells nothing, and it can be more than what tells the way.)
        let (from, to) = beside(&bar(ra, rb)?, ra.len());
        let (top, bottom, dy) = movement_of_all(&ra[from..to], &rb[from..to], most)?;
        // (Else it can be a box that scrolls by itself, or advertising that runs through.)
        let page = (to - from - top - bottom) * 2 >= ra.len();
        fixed(ra, rb).filter(|_| dy != 0 && page && by_no_chance(ra, rb, dy)).map(|(top, bottom)| (top, bottom, dy))
    })
}

/// A bar can lie over the page a little away from its edge, like a question about cookies: the page goes on under it
/// and shows again behind it. These are its rows, the most that stay together without reaching an edge. (At the edge
/// itself it is a header or a footer: see `fixed`.)
fn bar(ra: &[Row], rb: &[Row]) -> Option<std::ops::Range<usize>> {
    let h = ra.len();
    let stays = |i: &usize| ra[*i].parts == rb[*i].parts;
    let (mut bar, mut most, mut i) = (0..0, 23, 0);
    while i < h {
        let end = (i..h).take_while(stays).last().map_or(i, |last| last + 1);
        let lines = ra[i..end].iter().filter(|r| !r.plain()).count();
        if i > 0 && end < h && lines > most {
            (bar, most) = (i..end, lines);
        }
        i = end.max(i + 1);
    }
    (!bar.is_empty()).then_some(bar)
}

/// The rows on the longer side of a bar.
fn beside(bar: &std::ops::Range<usize>, h: usize) -> (usize, usize) {
    if bar.start >= h - bar.end { (0, bar.start) } else { (bar.end, h) }
}

/// How the page moved, from all rows between a header and a footer.
fn movement_of_all(ra: &[Row], rb: &[Row], most: usize) -> Option<(usize, usize, i32)> {
    let Some((top, bottom)) = fixed(ra, rb) else {
        return Some((0, 0, 0));
    };
    let (lo, hi) = (top, ra.len() - bottom);
    // (Of a page with boxes, the sides of a box can look like a header: then only the whole pictures tell.)
    let other = |dy: i32, most: usize| another_way(&ra[lo..hi], &rb[lo..hi], dy, most) || another_way(ra, rb, dy, most);
    // (After a longer way less is left to compare, in a list of cards maybe only what all of them have.)
    // (What goes on evenly up to a header, like a large picture that isn't there yet, is page too. With it, fewer other
    // ways fit than in the part that changed.)
    let even = |i: usize| ra[i].parts == ra[i + 1].parts;
    let from = (0..lo.saturating_sub(1)).rev().take_while(|i| even(*i)).last().unwrap_or(lo.saturating_sub(1));
    let to = (hi..ra.len() - 1).take_while(|i| even(*i)).last().map_or(hi, |i| i + 1) + 1;
    let right = |dy: i32| {
        let sure = |from: usize, to: usize, most: usize| !another_way(&ra[from..to], &rb[from..to], dy, most) && !another_way(ra, rb, dy, most) && certain(&ra[from..to], &rb[from..to], dy);
        !other(dy, most) || sure(lo, hi, most.min(dy.unsigned_abs() as usize)) || sure(from, to.min(ra.len()), most)
    };
    // (In a list with little that differs, the few rows that do can be too few to vote. All of them fitting tells it too.)
    let fitting = || (1..=JUMP.min((hi - lo) * 3 / 4) as i32).flat_map(|by| [by, -by]).find(|by| certain(&ra[lo..hi], &rb[lo..hi], *by)).filter(|dy| !other(*dy, most));
    likely(ra, rb, (lo, hi)).filter(|dy| right(*dy)).or_else(fitting).map(|dy| (top, bottom, dy))
}

/// Compare both directions using the same row hashes.
fn likely(ra: &[Row], rb: &[Row], (lo, hi): (usize, usize)) -> Option<i32> {
    let anchor = anchored_shift(&ra[lo..hi], &rb[lo..hi]);
    if let Some((dy, true)) = anchor {
        return Some(dy);
    }
    let edges = Edges::new(ra, rb);
    // (With few rows in both pictures, a few that are alike by chance are enough votes.)
    let enough = |dy: i32, most: usize| dy.unsigned_abs() as usize <= most;
    if let Some(dy) = soft_shift(&ra[lo..hi], &rb[lo..hi]).filter(|dy| enough(*dy, JUMP.max(ra.len() * 3 / 4)) && edges.tells(*dy)) {
        return Some(dy);
    }
    if let Some((dy, _)) = anchor.filter(|(dy, _)| enough(*dy, (hi - lo) * 3 / 4)) {
        return Some(dy);
    }
    full_shift(&ra[lo..hi], &rb[lo..hi], &edges)
}

/// How well two pictures fit when the page moved by `dy`.
struct Fit {
    dy: i32,
    /// Rows with something in them that are the same, of those that were looked at.
    agree: usize,
    looked: usize,
    /// Places where one row and the next differ, in the same way in both pictures.
    pinned: usize,
    /// One of them is nowhere else. Only that tells the distance: inside an even area (a bar, a gradient
    /// from side to side) and between lines that repeat, more than one distance fits.
    tells: bool,
}

impl Fit {
    fn quality(&self) -> f64 {
        self.agree as f64 / (self.looked as f64 + 3.0)
    }
}

/// Tries each distance with all rows. None if none fits, or if another one fits as well: a page that is
/// joined at the wrong place is worse than one that isn't joined.
fn full_shift<'a>(a: &'a [Row], b: &'a [Row], edges: &Edges<'a>) -> Option<i32> {
    let h = a.len();
    let need = (h / 10).clamp(8, 24);
    let changes = |rows: &[Row]| -> Vec<bool> { rows.windows(2).map(|r| r[0].parts != r[1].parts).collect() };
    let (changes_a, changes_b) = (changes(a), changes(b));
    let mut fits = Vec::new();
    for (a, b, changes_a, changes_b, sign) in [(a, b, &changes_a, &changes_b, 1), (b, a, &changes_b, &changes_a, -1)] {
        for dy in 1..h {
            // Row i of the new picture is row i + dy of the old one.
            let mut fit = Fit { dy: sign * dy as i32, agree: 0, looked: 0, pinned: 0, tells: false };
            let mut before = false;
            for i in 0..h - dy {
                let equal = same(&b[i], &a[i + dy]);
                // Plain rows match anywhere: they don't count.
                if !(b[i].plain() && a[i + dy].plain()) {
                    fit.looked += 1;
                    fit.agree += usize::from(equal);
                }
                if before && equal && (changes_b[i - 1] || changes_a[i + dy - 1]) {
                    fit.pinned += 1;
                    fit.tells = fit.tells || b[i - 1].parts == a[i + dy - 1].parts && b[i].parts == a[i + dy].parts && edges.once(&b[i - 1..]);
                }
                before = equal;
            }
            if fit.agree >= 8 && fit.agree * 10 >= fit.looked * 6 {
                fits.push(fit);
            }
        }
    }
    let best = fits.iter().filter(|fit| fit.looked >= need && fit.tells).max_by(|a, b| a.quality().total_cmp(&b.quality()))?;
    // (Also one that tells nothing by itself, where this one fits only in part.)
    let as_good = |other: &Fit| {
        let more = other.quality() - best.quality();
        other.dy != best.dy && more > -0.04 && (more > 0.2 || other.pinned * 2 >= best.pinned || other.agree == other.looked)
    };
    (!fits.iter().any(as_good)).then_some(best.dy)
}

/// The rows that show the scrolled page, from two pictures of the screen around it: its first row
/// and the one after its last. Rows that only changed by themselves don't count.
pub fn page_rows(before: &Seen, after: &Seen) -> Option<(i32, i32)> {
    if before.img == after.img {
        return None;
    }
    let (a, b) = (before.rows(), after.rows());
    let (_, _, dy) = movement(a, b)?;
    let n = b.len() as i32;
    let moved = |y: &i32| {
        let from = y + dy;
        (0..n).contains(&from) && !same(&b[*y as usize], &a[*y as usize]) && same(&b[*y as usize], &a[from as usize])
    };
    let (first, last) = ((0..n).find(moved)?, (0..n).rfind(moved)?);
    // The rows that just came into view have nothing to compare with.
    Some((first + dy.min(0), last + 1 + dy.max(0)))
}

/// Joins pictures into one long one.
pub struct Stitch {
    body: std::collections::VecDeque<u8>,
    last: RgbaImage,
    hashes: Vec<Row>,
    /// After how many rows the last picture repeats.
    period: Option<usize>,
    position: i32,
    /// In each row the parts across in which something moved with the page the last time.
    moved: Vec<[bool; PARTS]>,
    /// How many rows at the top and at the bottom stayed where they are the last time.
    edges: (usize, usize),
    /// The longest step so far.
    longest: usize,
    /// Parts and rows of the page (counted as `position` is) that show a picture which came in late.
    late: std::collections::BTreeSet<(usize, i32)>,
    /// The newest picture, if it couldn't be joined, and whether its surroundings were asked too.
    missed: Option<(RgbaImage, bool)>,
    /// The page at rest: a larger picture, with what is before and after the area, and the position.
    rest: Option<(Seen, i32)>,
    /// What stayed in the view while the page moved the last time.
    stays: floating::Stays,
    /// What stayed in the first view, as far as those rows are still in the long picture.
    first: floating::Stays,
    /// How far it was from the edge of the view where the page came in, with what is there of the browser (`fixed`).
    over: usize,
    pub above: u32,
    pub below: u32,
    pub upward: bool,
    /// The page moves left and right: the pictures are joined with rows and columns swapped.
    pub sideways: bool,
    pub shots: usize,
}

/// Rows become columns and columns rows.
pub fn turned(img: &RgbaImage) -> RgbaImage {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let src = img.as_raw();
    let mut out = vec![0u8; src.len()];
    // In small squares: much faster than whole long columns.
    for y0 in (0..h).step_by(32) {
        for x0 in (0..w).step_by(32) {
            for y in y0..(y0 + 32).min(h) {
                for x in x0..(x0 + 32).min(w) {
                    let (from, to) = ((y * w + x) * 4, (x * h + y) * 4);
                    out[to..to + 4].copy_from_slice(&src[from..from + 4]);
                }
            }
        }
    }
    RgbaImage::from_raw(h as u32, w as u32, out).unwrap_or_default()
}

impl Stitch {
    pub fn new(first: RgbaImage) -> Stitch {
        let hashes = rows(&first);
        Stitch {
            body: first.as_raw().clone().into(),
            period: period(&hashes),
            hashes,
            last: first,
            position: 0,
            moved: Vec::new(),
            edges: (0, 0),
            longest: 0,
            late: Default::default(),
            missed: None,
            rest: None,
            stays: Default::default(),
            first: Default::default(),
            over: 0,
            above: 0,
            below: 0,
            upward: false,
            sideways: false,
            shots: 1,
        }
    }

    pub fn last(&self) -> &RgbaImage {
        &self.last
    }

    /// Captured rows now beyond the view's top and bottom.
    pub fn beyond(&self) -> (i32, i32) {
        (self.above as i32 + self.position, self.below as i32 - self.position)
    }

    pub fn height(&self) -> u32 {
        self.last.height() + self.above + self.below
    }

    /// Add the next picture. The first move decides the direction: sideways only when Shift was
    /// held (`shift`) and the page did move that way. From then on the pictures come turned.
    pub fn join(&mut self, next: RgbaImage, shift: bool) -> Option<u32> {
        if shift && !self.sideways && self.shots == 1 {
            let mut across = Stitch::new(turned(&self.last));
            across.sideways = true;
            if let Some(moved @ 1..) = across.add(turned(&next)) {
                *self = across;
                return Some(moved);
            }
        }
        self.add(next)
    }

    /// Follow the viewport even on a reversal. Only add pixels beyond the visited range.
    /// Return travel distance so automatic scrolling can cross previously captured rows.
    pub fn add(&mut self, next: RgbaImage) -> Option<u32> {
        if next.dimensions() != self.last.dimensions() {
            return None;
        }
        let hashes = rows(&next);
        // (Asked first: a picture in the page can itself move up or down.)
        // (Something can have come up over the page while it rested, like a preview under the pointer. Then the picture
        // from before that has too little in common with this one, and the last one tells.)
        let since = || Some(rows(&self.last)).filter(|was| was.iter().zip(&self.hashes).any(|(a, b)| a.parts != b.parts)).and_then(|was| movement(&was, &hashes));
        let moved = if self.rests(&hashes) { Some((0, 0, 0)) } else { movement(&self.hashes, &hashes).or_else(since).or_else(|| (self.missed.is_none() && filled(&self.hashes, &hashes)).then_some((0, 0, 0))) };
        let Some((top, bottom, dy)) = moved else {
            if self.missed.as_ref().is_none_or(|(missed, _)| *missed != next) {
                self.missed = Some((next, false));
            }
            return None;
        };
        self.missed = None;
        if dy == 0 {
            // (Only something at the side may stay, while all the rest goes on: then nothing came in.)
            if !anchored_shift(&self.hashes, &hashes).is_some_and(|(by, _)| by != 0) {
                self.note_pictures(&hashes, 0, HIGH);
            }
            // (What changed is no thing that stays.)
            (self.stays, self.first) = (self.stays.still(&self.last, &next), self.first.still(&self.last, &next));
            // (The scroll bar can have moved. The next picture is compared with this one, also there.)
            self.last = next;
            return Some(0);
        }
        self.place(next, hashes, (top, bottom), dy);
        Some(dy.unsigned_abs())
    }

    /// The page rests, and only something in it changes by itself, like an animated picture: most of what moved with the
    /// page before is where it was, and what changed is little, like falling snow, or nearly all of it is close together,
    /// as lines of a page aren't. (Rows that are like the one before them look the same after a move too.)
    fn rests(&self, now: &[Row]) -> bool {
        let (mut stayed, mut changed, mut rows) = ([0; PARTS], [0; PARTS], Vec::new());
        for (i, moved) in self.moved.iter().enumerate() {
            let new = |p: &usize| now[i].parts[*p] != self.hashes[i].parts[*p];
            let there = |p: &usize| moved[*p];
            (0..PARTS).filter(there).filter(new).for_each(|p| changed[p] += 1);
            (0..PARTS).filter(there).filter(|p| !new(p) && i > 0 && now[i].parts[*p] != now[i - 1].parts[*p]).for_each(|p| stayed[p] += 1);
            if (0..PARTS).filter(there).any(|p| new(&p)) {
                rows.push(i);
            }
        }
        // (A list at the side can move with the page at first and then stay, while all beside it goes on. A box that
        // scrolls by itself is the smaller part.)
        let parts = |of: fn(usize, usize) -> bool| (0..PARTS).filter(|p| of(changed[*p], stayed[*p])).count();
        let goes_on = || parts(|changed, stayed| changed >= 8 && stayed * 8 <= changed) * 2 > parts(|changed, stayed| changed + stayed >= 8) && anchored_shift(&self.hashes, now).is_some();
        let [stayed, changed] = [stayed, changed].map(|parts| parts.iter().sum::<usize>());
        let few = rows.len() / 8;
        let near = rows.is_empty() || (0..=few).any(|from| (rows[from + rows.len() - 1 - few] - rows[from]) * 2 < now.len());
        // (In a list of equal rows most looks as if it stayed. There all of it fits at another distance.)
        let page = |m: &[bool; PARTS]| m.contains(&true);
        let all = |lo: usize, hi: usize, by: i32| fits(&self.hashes[lo..=hi], &now[lo..=hi], by) && now[lo + (-by).max(0) as usize..=hi - by.max(0) as usize].iter().filter(|r| !r.plain()).count() >= 8;
        let moves = |lo: usize, hi: usize| (1..=JUMP.min((hi - lo).saturating_sub(24)) as i32).any(|by| all(lo, hi, by) || all(lo, hi, -by));
        let moves = || self.moved.iter().position(page).zip(self.moved.iter().rposition(page)).is_some_and(|(lo, hi)| moves(lo, hi) || moves(0, now.len() - 1));
        self.period.is_none() && stayed > changed && (near || stayed > 8 * changed) && !moves() && !goes_on()
    }

    /// The newest picture couldn't be joined, and `look_around` hasn't been asked yet.
    pub fn undecided(&self) -> bool {
        self.missed.as_ref().is_some_and(|(_, asked)| !asked)
    }

    /// The same, and this is that picture again: the page has come to rest there.
    pub fn rests_undecided(&self, next: &RgbaImage) -> bool {
        self.undecided() && self.missed.as_ref().is_some_and(|(missed, _)| missed == next)
    }

    /// Whether a larger picture is of use now, while the page rests: the first one at this place, and
    /// more where the area alone doesn't show if the page moves.
    pub fn wants_around(&self) -> bool {
        self.period.is_some() || self.rest.as_ref().is_none_or(|(_, at)| *at != self.position)
    }

    /// `around` is the page at rest with what is before and after the area, which begins at its row
    /// `first`. Two of them tell the distance where the area alone doesn't. None: they don't either, and the
    /// place isn't known until the page is back where it was.
    pub fn look_around(&mut self, around: RgbaImage, first: u32) -> Option<u32> {
        let (w, h) = self.last.dimensions();
        if around.width() != w || first + h > around.height() {
            // Of no use: the area alone counts.
            return match &mut self.missed {
                Some((_, asked)) => {
                    *asked = true;
                    None
                }
                None => Some(0),
            };
        }
        if let Some((_, asked)) = &mut self.missed {
            *asked = true;
        }
        let next = image::imageops::crop_imm(&around, 0, first, w, h).to_image();
        let (high, around) = (around.height(), Seen::from(around));
        let to = match &self.rest {
            Some((was, at)) if was.img == around.img => Some((*at, high)),
            Some((was, at)) if was.img.dimensions() == around.img.dimensions() => movement_within(was.rows(), around.rows(), h as usize).map(|(top, bottom, dy)| (at + dy, high - (top + bottom) as u32)),
            _ => None,
        };
        // The same picture is the same place, but for an area that repeats itself.
        let stays = next == self.last;
        // After a short way the surroundings are right: the area was joined at the wrong place. (After a longer
        // one two pictures of them have too little in common, and another place can look alike.)
        let short = self.rest.as_ref().zip(to).is_some_and(|((_, at), (_, moved))| at.abs_diff(self.position) * 4 <= moved * 3);
        let to = to.map(|(to, _)| to);
        if stays && self.period.is_none() && short && to.is_some_and(|to| to != self.position) {
            return None;
        }
        let to = if stays && (self.period.is_none() || self.rest.is_none()) { self.position } else { to? };
        let dy = to - self.position;
        if dy != 0 {
            let hashes = rows(&next);
            // (Lines of a table that moved by whole rows look as if they stayed, but all of it moved.)
            let all_moved = fits(&self.hashes, &hashes, dy);
            let (mut top, mut bottom) = fixed(&self.hashes, &hashes).filter(|_| !all_moved).unwrap_or((0, 0));
            // Rows of the page that go on or repeat up to the edge aren't a header or a footer.
            let by = [Some(1), self.period, period(&hashes)];
            let goes_on = |i: usize| by.iter().flatten().any(|by| [&self.hashes, &hashes].iter().any(|rows| i + by < rows.len() && rows[i].parts == rows[i + by].parts));
            let goes_back = |i: usize| by.iter().flatten().any(|by| [&self.hashes, &hashes].iter().any(|rows| i >= *by && rows[i].parts == rows[i - by].parts));
            while top > 0 && goes_on(top - 1) {
                top -= 1;
            }
            while bottom > 0 && goes_back(h as usize - bottom) {
                bottom -= 1;
            }
            if dy.unsigned_abs() as usize > h as usize - top - bottom {
                return None; // Rows between the two were never seen.
            }
            self.place(next, hashes, (top, bottom), dy);
        }
        self.missed = None;
        self.rest = Some((around, to));
        Some(dy.unsigned_abs())
    }

    fn place(&mut self, next: RgbaImage, hashes: Vec<Row>, (top, bottom): (usize, usize), dy: i32) {
        let edge = if dy > 0 { bottom } else { top };
        self.longest = self.longest.max(dy.unsigned_abs() as usize);
        let (stays, over) = floating::over(&self.last, &next, (top, next.height() as usize - bottom), dy, self.longest.max(120));
        // (Also where it lay before: it can be gone now.)
        let before = if self.upward == (dy < 0) { self.over.saturating_sub(edge) } else { 0 };
        self.over = if over > 0 { over + edge } else { 0 };
        self.stays = stays.with(&self.stays, &self.last, &next);
        self.first = self.first.still(&self.last, &next);
        self.take_pictures(&hashes, dy);
        self.position += dy;
        self.upward = dy < 0;
        let stride = next.width() as usize * 4;
        let raw = next.as_raw();
        let was = (self.above, self.below);
        // (What lies over the page would be left in each piece. So all from there to the edge comes from the newest picture.
        // With the rows that are left the page goes on without a gap.)
        let edges = (top, bottom);
        let most = (next.height() as usize - top - bottom).saturating_sub(dy.unsigned_abs() as usize);
        let anew = over.max(before).min(most);
        let (top, bottom) = if dy > 0 { (top, bottom + anew) } else { (top + anew, bottom) };
        if self.position == dy && was == (0, 0) {
            self.first = self.stays.clone();
        }
        if self.position < -(self.above as i32) {
            let extra = (-self.position) as u32 - self.above;
            self.first.keep((top as i32 - self.above as i32).max(0) as usize..usize::MAX);
            self.above += extra;
            self.body.drain(..top * stride);
            let new = &raw[..(top + extra as usize) * stride];
            self.body.extend(new);
            self.body.rotate_right(new.len());
        } else if self.position > self.below as i32 {
            let extra = self.position as u32 - self.below;
            // (What lay on the page at the edge, like a browser's note of where a link goes, isn't there any more.)
            let bottom = bottom.max(EDGE.min((next.height() as usize).saturating_sub(top + extra as usize)));
            self.first.keep(0..(self.below + next.height()) as usize - bottom);
            self.below += extra;
            self.body.truncate(self.body.len() - bottom * stride);
            self.body
                .extend(&raw[raw.len() - (bottom + extra as usize) * stride..]);
        }
        self.edges = edges;
        // (On the way back, what comes in at the edge can be a header.)
        self.note_pictures(&hashes, dy, if was == (self.above, self.below) { usize::MAX } else { 1 });
        let before = |i: usize| self.hashes.get(i.checked_add_signed(dy as isize)?);
        let went = |i: usize, p: usize| hashes[i].detail[p] && hashes[i].parts[p] != self.hashes[i].parts[p] && before(i).is_some_and(|row| row.parts[p] == hashes[i].parts[p]);
        self.moved = (0..hashes.len()).map(|i| std::array::from_fn(|p| went(i, p))).collect();
        self.period = period(&hashes);
        self.hashes = hashes;
        self.last = next;
        self.shots += 1;
    }

    /// Where the long picture has a pixel of the newest one's view.
    fn index(&self, x: usize, y: usize) -> usize {
        (((self.above as i32 + self.position) as usize + y) * self.last.width() as usize + x) * 4
    }

    fn write_row(&mut self, next: &RgbaImage, y: usize, x: std::ops::Range<usize>) {
        let first = y * next.width() as usize;
        let from = &next.as_raw()[(first + x.start) * 4..(first + x.end) * 4];
        let there = self.index(x.start, y);
        self.body.range_mut(there..there + from.len()).zip(from).for_each(|(to, v)| *to = *v);
    }

    pub fn finish(mut self) -> RgbaImage {
        // (These came in at the end. The page didn't move any more.)
        let late: Vec<_> = std::mem::take(&mut self.late).into_iter().collect();
        self.write_late(&late);
        let long = RgbaImage::from_raw(self.last.width(), self.height(), self.body.into()).unwrap_or_default();
        if self.sideways { turned(&long) } else { long }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An animated picture in the page changes while the page rests: that is no lost join.
    #[test]
    fn a_page_with_an_animated_picture_rests() {
        let page = text_page(3000);
        let shot = |at: u32, n: i32| {
            RgbaImage::from_fn(600, 700, |x, y| {
                if (300..560).contains(&x) && (900..1100).contains(&(at + y)) {
                    let v = hash([(x / 6) as i32 + n * 7, ((at + y) / 6) as i32, 3]) as u8;
                    image::Rgba([v, v, 90, 255])
                } else {
                    *page.get_pixel(x, at + y)
                }
            })
        };
        let mut s = Stitch::new(shot(500, 0));
        assert_eq!(s.add(shot(560, 1)), Some(60));
        for n in 2..6 {
            assert_eq!(s.add(shot(560, n)), Some(0));
        }
        assert_eq!((s.add(shot(680, 7)), s.height()), (Some(120), 880));
        // One in which stripes go up isn't the page.
        let stripes = |n: u32| {
            let mut now = shot(680, 7);
            (0..260).flat_map(|x| (0..200).map(move |y| (x, y))).for_each(|(x, y)| now.put_pixel(300 + x, 220 + y, image::Rgba([hash([((y + n * 9) / 4) as i32, 1, 1]) as u8, 90, 90, 255])));
            now
        };
        for n in 0..4 {
            assert_eq!((s.add(stripes(n)), s.height()), (Some(0), 880));
        }
        // Snow that falls all over it isn't either.
        for n in 0..4 {
            let mut now = shot(680, 7);
            (0..60).for_each(|i| (0..9).for_each(|d| now.put_pixel(hash([i, 1, 2]) as u32 % 590 + d % 3, (hash([i, 2, 2]) as u32 + n * 7) % 690 + d / 3, image::Rgba([120, 160, 255, 255]))));
            assert_eq!((s.add(now), s.height()), (Some(0), 880));
        }
        // A jump past the view is lost, and nothing of it is joined.
        for (at, n) in [(1500, 8), (1500, 9), (1560, 10)] {
            assert_eq!((s.add(shot(at, n)), s.height()), (None, 880), "{at}");
        }
        // Back where it was, it goes on.
        assert_eq!((s.add(shot(740, 11)), s.height()), (Some(60), 940));
    }

    /// Blank rows at both edges fit at any distance, and that is no movement.
    #[test]
    fn stripes_between_blank_edges_are_not_the_page() {
        let page = text_page(1000);
        let shot = |at: u32, n: u32| {
            RgbaImage::from_fn(600, 300, |x, y| match (x, y) {
                (_, 0..26 | 274..) => image::Rgba([250, 250, 252, 255]),
                (400..560, 100..180) => image::Rgba([hash([((y + n * 9) / 4) as i32, 1, 1]) as u8, 90, 90, 255]),
                _ => *page.get_pixel(x, at + y),
            })
        };
        let mut s = Stitch::new(shot(0, 0));
        assert_eq!(s.add(shot(20, 0)), Some(20));
        for n in 1..5 {
            assert_eq!((s.add(shot(20, n)), s.height()), (Some(0), 320), "{n}");
        }
    }

    /// A button over the page is in the long picture once, also while a picture in the page moves.
    #[test]
    fn a_button_beside_an_animated_picture_is_there_once() {
        let page = text_page(3000);
        let shot = |at: u32| {
            RgbaImage::from_fn(800, 700, |x, y| match (x, y) {
                (700..750, 630..680) => image::Rgba([20, 90, 220, 255]),
                (300..600, _) if (600..800).contains(&(at + y)) => image::Rgba([hash([(x / 6) as i32 + at as i32, ((at + y) / 6) as i32, 3]) as u8, 90, 90, 255]),
                _ => *page.get_pixel(x % 600, at + y),
            })
        };
        let mut s = Stitch::new(shot(0));
        for n in 1..=8 {
            assert_eq!(s.add(shot(n * 100)), Some(100), "step {n}");
        }
        let long = s.finish();
        assert_eq!((0..long.height()).filter(|y| long.get_pixel(725, *y).0 == [20, 90, 220, 255]).count(), 50);
    }

    /// In a list of equal rows most looks as if it stayed, though the page moved by whole rows.
    #[test]
    fn a_list_of_equal_rows_goes_on() {
        let page = RgbaImage::from_fn(800, 3000, |x, y| {
            let (row, x, y) = (y as i32 / 30, x as i32, y as i32 % 30 - 9);
            let word = |from: i32, long: i32, n: i32| (from..from + long).contains(&x) && (0..12).contains(&y) && hash([(x - from) / 2, y, n]) % 5 < 2;
            let ink = word(40, 44, if row % 5 == 0 { row + 100 } else { 3 }) || (0..12).any(|c| word(110 + c * 55, 45, 7 + c));
            image::Rgba(if ink { [30, 30, 40, 255] } else { [250, 250, 252, 255] })
        });
        let mut s = Stitch::new(crop(&page, 0, 700));
        for n in 1..=12 {
            assert_eq!(s.add(crop(&page, n * 120, 700)), Some(120), "step {n}");
        }
        assert_eq!(s.finish(), crop(&page, 0, 2140));
    }

    /// A table in which only every fifth row differs, and that by a digit that comes again.
    #[test]
    fn a_table_with_few_other_rows_is_joined() {
        let page = RgbaImage::from_fn(800, 3000, |x, y| {
            let (row, x, y) = (y as i32 / 30, x as i32, y as i32 % 30 - 9);
            let word = |from: i32, long: i32, n: i32| (from..from + long).contains(&x) && (0..12).contains(&y) && hash([(x - from) / 2, y, n]) % 5 < 2;
            let first = if row % 5 == 0 { word(40, 34, 90) || word(76, 20, 100 + row / 10) || word(122, 20, 100 + row / 5 % 2) } else { word(40, 44, 3) };
            image::Rgba(if first || y == 20 || (0..4).any(|c| word(180 + c * 110, 45, 7 + c)) { [30, 30, 40, 255] } else { [250, 250, 252, 255] })
        });
        let mut s = Stitch::new(crop(&page, 0, 640));
        for n in 1..=16 {
            assert_eq!(s.add(crop(&page, n * 120, 640)), Some(120), "step {n}");
        }
        assert_eq!(s.finish(), crop(&page, 0, 2560));
    }

    fn crop(page: &RgbaImage, at: u32, high: u32) -> RgbaImage {
        image::imageops::crop_imm(page, 0, at, page.width(), high).to_image()
    }

    /// A browser's note of where a link goes comes and goes at the lower edge.
    #[test]
    fn a_note_at_the_edge_is_not_the_page() {
        let page = text_page(4000);
        let mut s = Stitch::new(crop(&page, 0, 700));
        for n in 1..=20 {
            let mut now = crop(&page, n * 90, 700);
            if n % 3 == 0 {
                (0..320).for_each(|x| (678..700).for_each(|y| now.put_pixel(x, y, image::Rgba([210, 225, (x % 7 * 30) as u8, 255]))));
            }
            assert_eq!(s.add(now), Some(90));
        }
        assert_eq!(s.finish(), crop(&page, 0, 2500));
    }

    /// A jump is lost too while the picture stays in the view, as one at a fixed place does.
    #[test]
    fn a_jump_beside_a_moving_picture_that_stays_is_lost() {
        let page = text_page(3000);
        let shot = |at: u32, n: i32| {
            RgbaImage::from_fn(600, 700, |x, y| {
                if (300..560).contains(&x) && (420..660).contains(&y) {
                    let v = hash([(x / 6) as i32 + n * 7, (y / 6) as i32, 3]) as u8;
                    image::Rgba([v, v, 90, 255])
                } else {
                    *page.get_pixel(x, at + y)
                }
            })
        };
        let mut s = Stitch::new(shot(0, 0));
        assert_eq!(s.add(shot(60, 1)), Some(60));
        assert_eq!(s.add(shot(60, 2)), Some(0));
        for (at, n) in [(1300, 3), (1300, 4), (2100, 5)] {
            assert_eq!((s.add(shot(at, n)), s.height()), (None, 760), "{at}");
        }
    }

    /// Few lines that move are the page, also beside a picture that stays in the view.
    #[test]
    fn a_page_with_few_lines_moves_beside_a_picture_that_stays() {
        let page = text_page(3000);
        let shot = |at: u32| {
            RgbaImage::from_fn(600, 700, |x, y| {
                let line = (at + y) / 22;
                if (320..580).contains(&x) && (480..680).contains(&y) {
                    let v = hash([(x / 6) as i32, y as i32, 3]) as u8;
                    image::Rgba([v, v, 90, 255])
                } else if line % 4 == 0 && x < if line / 4 % 4 == 0 { 600 } else { 200 } {
                    *page.get_pixel(x, at + y)
                } else {
                    image::Rgba([250, 250, 252, 255])
                }
            })
        };
        let mut s = Stitch::new(shot(0));
        for n in 1..=10 {
            assert_eq!(s.add(shot(n * 120)), Some(120), "step {n}");
        }
        assert_eq!(s.height(), 1900);
    }

    /// A long made-up page with a fixed header and footer, looked at through a window while it
    /// scrolls by uneven steps: joined back, it's exactly the page.
    #[test]
    fn pages_are_joined_exactly() {
        let (w, view, page_h) = (120u32, 200u32, 900u32);
        let noise = |x: u32, y: u32| {
            ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) >> 9) as u8
        };
        let page = RgbaImage::from_fn(w, page_h, |x, y| {
            image::Rgba([
                noise(x, y),
                (y % 251) as u8,
                if y % 40 < 3 { 255 } else { 30 },
                255,
            ])
        });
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
        let mut s = Stitch::new(shot(135));
        for offset in [60, 120, 45, 0] {
            s.add(shot(offset)).unwrap();
        }
        assert_eq!((s.above, s.below), (135, 0));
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
    /// Around a page with a toolbar above (where something blinks) and a bar below, scrolled
    /// either way: only the page's rows are found.
    #[test]
    fn page_is_found_on_the_screen() {
        let noise = |x: u32, y: u32| ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) >> 9) as u8;
        let screen = |at: u32, blink: u8| {
            RgbaImage::from_fn(90, 400, |x, y| match y {
                0..60 => image::Rgba([40, y as u8, if y == 20 { blink } else { 0 }, 255]),
                360.. => image::Rgba([9, 9, y as u8, 255]),
                _ => image::Rgba([noise(x, at + y), (at + y) as u8, 90, 255]),
            })
        };
        assert_eq!(page_rows(&screen(100, 0).into(), &screen(150, 200).into()), Some((60, 360)));
        assert_eq!(page_rows(&screen(150, 0).into(), &screen(100, 200).into()), Some((60, 360)));
        assert_eq!(page_rows(&screen(100, 0).into(), &screen(100, 0).into()), None);
    }

    /// A page with text of its own on each line, 600 wide.
    fn text_page(high: u32) -> RgbaImage {
        RgbaImage::from_fn(600, high, |x, y| {
            let line = y / 22;
            let ink = y % 22 < 12 && x > 30 && x < 300 + hash([line as i32, 1, 2]) % 280 && hash([(x / 3) as i32, (y / 3) as i32, 5]) % 3 == 0;
            if ink { image::Rgba([30, 30, 40, 255]) } else { image::Rgba([250, 250, 252, 255]) }
        })
    }

    /// Such a page with something that stays in the view, scrolled by these steps: it's in the long picture once,
    /// where the last picture that made that longer has it, and the rest is the page.
    fn once_in(name: &str, steps: &[i32], stays: impl Fn(u32, u32) -> Option<image::Rgba<u8>>) {
        once_on(&text_page(9000), name, steps, |x, y, page| stays(x, y).unwrap_or(page));
    }

    /// The same on any page: `shown` is what the view has at a place where the page has this pixel.
    fn once_on(page: &RgbaImage, name: &str, steps: &[i32], shown: impl Fn(u32, u32, image::Rgba<u8>) -> image::Rgba<u8>) {
        const HEADER: u32 = 50;
        let blue = image::Rgba([20, 60, 120, 255]);
        let shot = |at: i32| RgbaImage::from_fn(page.width(), 700, |x, y| if y < HEADER { blue } else { shown(x, y, *page.get_pixel(x, at as u32 + y)) });
        let (mut at, mut top, mut end, mut newest) = (3000, 3000, 3000, 3000);
        let mut s = Stitch::new(shot(at));
        for step in steps {
            at += step;
            assert_eq!(s.add(shot(at)), Some(step.unsigned_abs()), "{name}, {steps:?}");
            if at < top || at > end {
                (top, end, newest) = (top.min(at), end.max(at), at);
            }
        }
        let out = s.finish();
        assert_eq!(out.height(), (end - top) as u32 + 700);
        let right = |x: u32, y: u32| {
            let page = *page.get_pixel(x, top as u32 + y);
            if y < HEADER { blue } else { (y + top as u32).checked_sub(newest as u32).filter(|y| *y < 700).map_or(page, |y| shown(x, y, page)) }
        };
        let wrong: Vec<u32> = out.enumerate_pixels().filter(|(x, y, p)| **p != right(*x, *y)).map(|(_, y, _)| y).collect();
        assert!(wrong.is_empty(), "{name}, {steps:?}: {} pixels wrong, rows {:?} to {:?}", wrong.len(), wrong.iter().min(), wrong.iter().max());
    }

    /// A box with a sign in it, at this place.
    fn sign((x0, y0): (u32, u32), (w, h): (u32, u32), colour: [u8; 4]) -> impl Fn(u32, u32) -> Option<image::Rgba<u8>> {
        move |x, y| {
            let (x, y) = (x.checked_sub(x0).filter(|x| *x < w)?, y.checked_sub(y0).filter(|y| *y < h)?);
            let edge = x.min(w - 1 - x).min(y).min(h - 1 - y) < 2;
            Some(image::Rgba(if edge || x.abs_diff(w / 2) < 3 && y > h / 4 && y < h * 3 / 4 { [200, 40, 60, 255] } else { colour }))
        }
    }

    #[test]
    fn a_button_that_stays_is_there_once() {
        let round = |x: u32, y: u32| ((x as f32 - 539.5).hypot(y as f32 - 639.5) < 28.0).then_some(image::Rgba([200, 40, 60, 255]));
        for steps in [vec![120; 12], vec![360; 8], vec![100, 7, 300, 33, 33, 210, 5, 5, 250], vec![200, 200, -150, -90, 300, 300], vec![17; 40]] {
            once_in("round", &steps, round);
        }
        // Whatever a step is: shorter than the button, just as long, or longer.
        let red = [200, 40, 60, 255];
        for step in (10..=200).step_by(5).chain([33, 47, 51, 56, 101, 300, 430]) {
            let steps = vec![step; (400 / step as usize).max(5)];
            once_in("round", &steps, round);
            once_in("square", &steps, sign((530, 630), (50, 50), red));
            once_in("light pill", &steps, sign((400, 620), (150, 50), [255, 255, 255, 255]));
            once_in("bar", &steps, sign((0, 600), (600, 100), [240, 244, 200, 255]));
        }
        // Upwards it's the same at the top.
        for step in [40, 55, 120] {
            once_in("upwards", &vec![-step; 12], sign((530, 90), (50, 50), red));
        }
        // Without one all of it is the page.
        once_in("nothing", &[120; 12], |_, _| None);
    }

    /// The shadow of a button is see-through: over coloured things it is never the same twice. On a page with little
    /// on it, the rows at the end of the view can be the same by chance, with a part of the button in them.
    #[test]
    fn a_button_with_a_shadow_is_there_once() {
        let boxes = |many: i32| {
            let mut page = text_page(9000);
            for n in 0..many {
                let at = |k: i32, to: i32| hash([n, k, 11]) % to as u32;
                let (x, y, w, h, colour) = (at(1, 560), at(2, 8900), 20 + at(3, 140), 8 + at(4, 252), image::Rgba([at(5, 256) as u8, at(6, 256) as u8, at(7, 256) as u8, 255]));
                (y..(y + h).min(9000)).for_each(|y| (x..(x + w).min(600)).for_each(|x| page.put_pixel(x, y, colour)));
            }
            // (Between its parts there is nothing.)
            (0..9000).filter(|y| many < 99 && y % 330 > 220).for_each(|y| (0..600).for_each(|x| page.put_pixel(x, y, image::Rgba([250, 250, 252, 255]))));
            page
        };
        let shown = |x: u32, y: u32, page: image::Rgba<u8>| {
            let from = |down: f32| (x as f32 - 529.5).hypot(y as f32 - 629.5 - down);
            let dark = (1.0 - (from(4.0) - 28.0).max(0.0) / 14.0).max(0.0) * 0.4;
            if from(0.0) < 32.0 { image::Rgba([26, 115, 232, 255]) } else { image::Rgba([0, 1, 2, 3].map(|c| if c == 3 { 255 } else { (f32::from(page[c]) * (1.0 - dark)).round() as u8 })) }
        };
        for page in [boxes(600), boxes(40)] {
            for step in [40, 57, 100, 120, 240, 360] {
                once_on(&page, "shadow", &vec![step; (900 / step as usize).max(5)], shown);
            }
            for n in 0..16 {
                let steps: Vec<i32> = (0..30).map(|i| 1 + (hash([n, i, 3]) % [30, 60, 110, 170][n as usize % 4]) as i32).collect();
                once_on(&page, "shadow", &steps, shown);
            }
        }
    }

    /// A picture that was joined at a wrong place changes nothing but its own new rows and those at the edge, also on a page with little on it.
    #[test]
    fn a_wrong_place_spoils_nothing() {
        let page = RgbaImage::from_fn(1000, 4000, |x, y| {
            let line = y / 90;
            let ink = y % 90 < 9 && x > 40 && x < 300 + hash([line as i32, 4, 4]) % 640 && hash([(x / 2) as i32, (y / 2) as i32, 8]) % 3 == 0;
            if ink { image::Rgba([30, 30, 40, 255]) } else { image::Rgba([250, 250, 252, 255]) }
        });
        for (button, by) in [((924..980, 720..776), [0, -22, -5, 3, 22]), ((580..980, 720..780), [0, -44, -9, 6, 30])] {
            let (across, down) = &button;
            let shot = |at: u32| RgbaImage::from_fn(1000, 800, |x, y| if across.contains(&x) && down.contains(&y) { image::Rgba([200, 40, 60, 255]) } else { *page.get_pixel(x, at + y) });
            for wrong in by {
                let mut s = Stitch::new(shot(0));
                (1..=6).for_each(|n| s.place(shot(n * 120), s.hashes.clone(), (0, 0), 120));
                let (was, high) = (s.body.clone(), s.height() as usize);
                let next = shot(780);
                let hashes = rows(&next);
                s.place(next, hashes, (0, 0), 60 + wrong);
                // (At most the lower half of the view is from the newest picture.)
                let kept = (high - 400 - 24) * 4000;
                assert!(wrong == 0 || s.body.range(..kept).eq(was.range(..kept)), "{across:?} {wrong}");
                // (At the right place, the button before it goes.)
                let red = |body: &std::collections::VecDeque<u8>| body.iter().skip(across.start as usize * 4 + 4).step_by(4000).filter(|v| **v == 200).count();
                assert!(red(&was) > 0 && (wrong != 0 || red(&s.body) == down.len()), "{across:?} {wrong}");
            }
        }
    }

    /// A box in a corner, like a question about cookies or a small chat, is in the long picture once, also when it goes
    /// away on the way.
    #[test]
    fn a_box_in_a_corner_is_there_once() {
        for (at, size) in [((20, 420), (260, 260)), ((280, 300), (300, 380)), ((310, 500), (270, 180))] {
            for steps in [vec![120; 12], vec![9, 21, 33, 60, 33, 14, 120, 5], vec![120, 120, -90, -60, 150, 150]] {
                once_in("box", &steps, sign(at, size, [46, 46, 52, 255]));
            }
        }
        let page = text_page(4000);
        let stays = sign((20, 420), (260, 260), [46, 46, 52, 255]);
        let shot = |at: u32| RgbaImage::from_fn(600, 700, |x, y| stays(x, y).filter(|_| at < 500).unwrap_or(*page.get_pixel(x, at + y)));
        let mut s = Stitch::new(shot(0));
        for n in 1..=9 {
            assert_eq!(s.add(shot(n * 90)), Some(90));
        }
        assert_eq!(s.finish(), crop(&page, 0, 1510));
    }

    /// The even edge of a box near the top looks as if it went with the page. It is no picture that came in late.
    #[test]
    fn a_box_near_the_top_leaves_no_line() {
        let text = text_page(5000);
        // (Beside the text, boxes and nothing by turns.)
        let page = |x: u32, y: u32| if x < 170 { *text.get_pixel(x, y) } else { image::Rgba(if y % 420 < 60 { [230, 235, 240, 255] } else { [250, 250, 252, 255] }) };
        for left in 292..300 {
            let stays = sign((left, 84), (240, 130), [46, 46, 52, 255]);
            let shot = |at: u32| RgbaImage::from_fn(600, 700, |x, y| stays(x, y).unwrap_or(page(x, at + y)));
            let mut s = Stitch::new(shot(0));
            let mut at = 0;
            for step in [34, 74, 120, 33, 96, 120, 51].into_iter().cycle().take(30) {
                at += step;
                assert_eq!(s.add(shot(at)), Some(step));
            }
            let out = s.finish();
            let wrong = (214..at).filter(|y| (0..600).any(|x| *out.get_pixel(x, *y) != page(x, *y))).count();
            assert_eq!(wrong, 0, "{left}");
        }
    }

    /// Wherever a thing stays, whatever the steps are, and also when it goes away: each is in the long picture once at most,
    /// and all the rest is the page.
    #[test]
    fn what_stays_is_never_there_twice() {
        type Shown<'a> = &'a dyn Fn(usize, u32, u32) -> Option<image::Rgba<u8>>;
        let page = text_page(6000);
        let dark = [46, 46, 52, 255];
        let mut wrong = Vec::new();
        let mut look = |name: &str, steps: &[i32], shown: Shown| {
            let shot = |n: usize, at: i32| RgbaImage::from_fn(600, 700, |x, y| shown(n, x, y).unwrap_or(*page.get_pixel(x, at as u32 + y)));
            let (mut at, mut top, mut s) = (2000, 2000, Stitch::new(shot(0, 2000)));
            for (n, step) in steps.iter().enumerate() {
                at += step;
                top = top.min(at);
                if s.add(shot(n + 1, at)) != Some(step.unsigned_abs()) {
                    wrong.push(format!("{name}, {steps:?}: step {n} is lost"));
                }
            }
            let most = (0..700).flat_map(|y| (0..600).map(move |x| (x, y))).filter(|(x, y)| shown(0, *x, *y).is_some()).count();
            let other = s.finish().enumerate_pixels().filter(|(x, y, p)| *p != page.get_pixel(*x, top as u32 + y)).count();
            if other > most {
                wrong.push(format!("{name}, {steps:?}: {other} pixels are not the page, and the things have {most}"));
            }
        };
        for step in [120, 180, 240] {
            look("near the top", &[step; 6], &|_, x, y| sign((20, 84), (100, 50), dark)(x, y));
        }
        look("near the top", &[300; 6], &|_, x, y| sign((330, 84), (150, 130), dark)(x, y));
        look("near the bottom, upwards", &[-300; 6], &|_, x, y| sign((330, 490), (150, 130), dark)(x, y));
        for (high, step) in [(350, 120), (350, 100), (250, 200)] {
            look("contents and a button", &[step; 6], &|_, x, y| sign((20, 84), (220, high), dark)(x, y).or(sign((20, 630), (60, 50), dark)(x, y)));
        }
        for (step, list) in [(240, (0, 84)), (240, (350, 90)), (120, (350, 90))] {
            look("a list", &[step; 6], &|_, x, y| {
                let x = x.checked_sub(list.0).filter(|x| *x < 250 && (list.1..list.1 + 310).contains(&y))?;
                let ink = y % 26 < 13 && x > 20 && x < 200 && hash([(x / 3) as i32, y as i32, 4]) % 5 < 2;
                Some(image::Rgba(if ink { [235, 235, 235, 255] } else { dark }))
            });
        }
        for (top, step) in [(16, 60), (60, 60), (60, 120), (120, 120)] {
            // (One without a colour of its own, and one that the page shows through.)
            look("words on the page", &[step; 6], &|_, x, y| {
                let ink = y % 26 < 12 && hash([(x / 3) as i32, (y / 2) as i32, 9]) % 3 == 0;
                ((20..220).contains(&x) && (top..top + 260).contains(&y)).then_some(image::Rgba(if ink { [90, 90, 200, 255] } else { [250, 250, 252, 255] }))
            });
        }
        look("turns", &[40, -200, -120], &|_, x, y| sign((330, 420), (250, 260), dark)(x, y));
        look("turns", &[-40, 200, 120], &|_, x, y| sign((330, 60), (250, 200), dark)(x, y));
        for high in [440, 500, 560] {
            look("a chat", &[120; 5], &|_, x, y| sign((300, 690 - high), (280, high), dark)(x, y));
        }
        for step in [60, 200, 240, 300] {
            look("a film", &[step; 5], &|n, x, y| {
                let v = hash([(x / 6) as i32, (y / 2) as i32, n as i32]) as u8;
                ((200..580).contains(&x) && (460..680).contains(&y)).then_some(image::Rgba([v, v, 90, 255]))
            });
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A white question with a soft shadow and no edge, over white cards: most of it looks like the page around it.
    #[test]
    fn a_white_box_with_a_shadow_is_there_once() {
        // (Letters of forty kinds, in lines.)
        let words = |x: u32, y: u32, of: i32| {
            let letter = hash([(x / 9) as i32, (y / 26) as i32, of]);
            x % 9 < 7 && y % 26 < 12 && letter % 6 != 0 && hash([(letter / 6 % 40) as i32, (x % 9 / 2) as i32, (y % 26) as i32]) % 2 == 0
        };
        let page = RgbaImage::from_fn(900, 6000, |x, y| {
            let (card, x, y) = ((x / 300 + y / 260 * 3) as i32, x % 300, y % 260);
            image::Rgba(match (x, y) {
                (..12, _) | (_, ..12) => [240, 240, 240, 255],
                (_, ..150) => [(x + hash([card, 5, 0]) % 200) as u8, (y * 2) as u8, (x * y / 16) as u8, 255],
                _ if x > 25 && words(x, y, card) => [60, 60, 60, 255],
                _ => [255; 4],
            })
        });
        for (step, high) in [(30, 160), (30, 220), (60, 160), (60, 220), (120, 220)] {
            once_on(&page, "white box", &vec![step; 8], |x, y, page| {
                let (from, to) = ((504, 684 - high), (884, 684));
                let out = |at: u32, (from, to): (u32, u32)| from.saturating_sub(at).max((at + 1).saturating_sub(to)) as f32;
                let far = out(x, (from.0, to.0)).hypot(out(y, (from.1, to.1)));
                if far > 0. {
                    let dark = 0.3 * (1. - far / 20.).max(0.);
                    return image::Rgba([0, 1, 2, 3].map(|c| if c == 3 { 255 } else { (f32::from(page[c]) * (1. - dark)).round() as u8 }));
                }
                let inside = (518..870).contains(&x) && (from.1 + 8..to.1 - 8).contains(&y);
                image::Rgba(if inside && words(x - from.0, y - from.1 - 8, 999) { [40, 40, 40, 255] } else { [255; 4] })
            });
        }
    }

    /// A high chat with round corners and a shadow, and little in it: at its end, only the two corners tell that it is there.
    /// And an even box, on whose left side only a few pixels lie in one square, over a picture where each row is another.
    #[test]
    fn a_chat_and_an_even_box_leave_nothing() {
        let words = |x: u32, y: u32, of: i32| {
            let letter = hash([(x / 9) as i32, (y / 24) as i32, of]);
            x % 9 < 7 && y % 24 < 12 && letter % 6 != 0 && hash([(letter / 6 % 40) as i32, (x % 9 / 2) as i32, (y % 24) as i32]) % 2 == 0
        };
        let page = RgbaImage::from_fn(900, 6000, |x, y| {
            image::Rgba(match y % 500 {
                at @ ..200 if (40..860).contains(&x) => [(40 + at) as u8, 180 - (at / 2) as u8, 90, 255],
                200.. if (40..860).contains(&x) && words(x, y, 1) => [20, 20, 20, 255],
                _ => [255; 4],
            })
        });
        let chat = |x: u32, y: u32, page: image::Rgba<u8>| {
            let far = |by: f32, down: f32| {
                let out = |at: u32, from: f32, to: f32| (from + by - at as f32).max(at as f32 - to + by).max(0.);
                out(x, 451., 750.).hypot(out(y, 260. + down, 679. + down)) - by
            };
            if far(16., 0.) > 0. {
                let dark = 0.35 * (1. - far(16., 6.) / 26.).clamp(0., 1.);
                return image::Rgba([0, 1, 2, 3].map(|c| if c == 3 { 255 } else { (f32::from(page[c]) * (1. - dark)).round() as u8 }));
            }
            image::Rgba(match y {
                ..320 => [0, 170, 119, 255],
                340..380 if (470..730).contains(&x) => [238, 238, 238, 255],
                _ => [255; 4],
            })
        };
        let even = |x: u32, y: u32, page: image::Rgba<u8>| {
            let its = (185..609).contains(&x) && (100..216).contains(&y);
            image::Rgba(if !its { page.0 } else if (120..132).contains(&y) && (200..420).contains(&x) && words(x, y, 2) { [255; 4] } else { [34, 68, 102, 255] })
        };
        let steps = [125, 75, 1, 13, 120, 89, 6, 4, 151, 72, 1, 43, 124, 61, 24, 124, 63, 17, 4, 109, 114, 7, 115, 96, 10, 116, 95, 9, 57, 148, 76];
        once_on(&page, "chat", &steps, chat);
        let more = [
            [55, 10, 97, 126, 113, 142, 97, 89, 2, 115, 134],
            [6, 113, 122, 9, 148, 9, 32, 51, 95, 50, 144],
            [95, 113, 148, 3, 5, 119, 32, 145, 126, 51, 17],
            [149, 99, 81, 142, 97, 99, 140, 126, 81, 126, 123],
            [112, 83, 85, 125, 154, 66, 127, 109, 149, 125, 117],
        ];
        for steps in more {
            once_on(&page, "chat", &steps, chat);
        }
        // (This one stays where it was first.)
        let shot = |at: u32| RgbaImage::from_fn(900, 700, |x, y| even(x, y, *page.get_pixel(x, at + y)));
        for steps in [&steps[..], &[117, 9, 76, 157, 1, 114, 133, 20, 1, 45, 117, 62, 1, 87], &[77, 37, 139, 122, 125, 53, 50, 80, 51, 143, 103, 96, 77, 95]] {
            let (mut s, mut at) = (Stitch::new(shot(0)), 0);
            for step in steps.iter().map(|step| step.unsigned_abs()) {
                at += step;
                assert_eq!(s.add(shot(at)), Some(step));
            }
            let wrong = s.finish().enumerate_pixels().filter(|(x, y, p)| **p != if *y < 700 { even(*x, *y, *page.get_pixel(*x, *y)) } else { *page.get_pixel(*x, *y) }).count();
            assert_eq!(wrong, 0, "even box, {steps:?}");
        }
    }

    /// A box that goes away over an empty part of the page isn't in the long picture at all.
    #[test]
    fn a_box_that_goes_away_leaves_nothing() {
        let text = text_page(4000);
        let page = |x: u32, y: u32| if (1700..2100).contains(&y) { image::Rgba([250, 250, 252, 255]) } else { *text.get_pixel(x, y) };
        for gone in [4, 5] {
            let stays = sign((330, 420), (250, 260), [46, 46, 52, 255]);
            let shot = |n: u32| RgbaImage::from_fn(600, 700, |x, y| stays(x, y).filter(|_| n < gone).unwrap_or(page(x, 1000 + n * 90 + y)));
            let mut s = Stitch::new(shot(0));
            (1..9).for_each(|n| assert_eq!(s.add(shot(n)), Some(90)));
            let out = s.finish();
            assert_eq!(out.enumerate_pixels().filter(|(x, y, p)| **p != page(*x, 1000 + y)).count(), 0, "{gone}");
        }
    }

    /// The first steps of a page that starts softly are short. A box far from the edge is there once all the same.
    #[test]
    fn a_box_is_there_once_after_short_first_steps() {
        for steps in [[4, 20, 60, 120, 120, 120, 120, 120], [60, 90, 120, 120, 120, 120, 120, 120]] {
            once_in("box", &steps, sign((300, 360), (240, 200), [46, 46, 52, 255]));
        }
    }

    /// A list at the side that stays is no button: it is where it was.
    #[test]
    fn a_list_at_the_side_is_left_alone() {
        let page = text_page(4000);
        let list = |y: u32| (40..560).contains(&y) && y % 40 < 14;
        let shot = |at: u32| RgbaImage::from_fn(600, 700, |x, y| if x > 500 { if list(y) && x % 5 < 3 { image::Rgba([0, 90, 0, 255]) } else { image::Rgba([255; 4]) } } else { *page.get_pixel(x, at + y) });
        let mut s = Stitch::new(shot(0));
        for n in 1..=9 {
            assert_eq!(s.add(shot(n * 110)), Some(110));
        }
        let out = s.finish();
        assert!((0..700).all(|y| out.get_pixel(502, y) == shot(0).get_pixel(502, y)));
        assert!((0..out.height()).all(|y| (0..500).step_by(7).all(|x| out.get_pixel(x, y) == page.get_pixel(x, y))));
    }

    /// A question across the page has its text at one side, with much empty space around it, and the page goes on in small
    /// steps. It is there once, at the end.
    #[test]
    fn a_question_with_little_text_is_there_once() {
        let ink = |x: u32, y: u32, of: i32| y % 24 < 13 && hash([x as i32 / 3, y as i32, of]) % 3 == 0;
        let page = |x: u32, y: u32| image::Rgba(if (20..980).contains(&x) && ink(x, y, 1) { [30, 30, 30, 255] } else { [250, 250, 250, 255] });
        let shot = |at: u32| {
            RgbaImage::from_fn(1000, 780, |x, y| match (x, y) {
                (40..340, 650..730) if ink(x, y, 2) => image::Rgba([240, 240, 240, 255]),
                (10..990, 610..770) => image::Rgba([40, 40, 46, 255]),
                _ => page(x, at + y),
            })
        };
        let mut s = Stitch::new(shot(0));
        for n in 1..=30 {
            assert_eq!(s.add(shot(n * 10)), Some(10));
        }
        let out = s.finish();
        let wrong = (0..300 + 610).filter(|y| (0..1000).any(|x| *out.get_pixel(x, *y) != page(x, *y)));
        assert_eq!(wrong.count(), 0);
    }

    /// Beside a list at the side the page can be empty between two pictures. That makes no
    /// bar across the page of it: the list of the first picture stays whole.
    #[test]
    fn a_list_at_the_side_of_an_empty_page_stays_whole() {
        let ink = |x: u32, y: u32, of: i32| y % 26 < 13 && hash([x as i32 / 3, y as i32, of]) % 3 == 0;
        let shown = |lit: bool, ground: u8| image::Rgba(if lit { [128, 128, 128, 255] } else { [ground, ground, ground, 255] });
        let shot = |at: u32| {
            RgbaImage::from_fn(1160, 780, |x, y| match (x, y) {
                (_, 0..64) => shown(ink(x, y, 1), 40),
                (0..240, 64..700) => shown(ink(x, y, 2), 40),
                _ => shown((290..1100).contains(&x) && (at + y) % 260 < 170 && hash([x as i32 / 3, (at + y) as i32, 3]) % 3 == 0, 250),
            })
        };
        let steps = [0, 74, 194, 227, 323, 563, 614, 688];
        for down in [true, false] {
            let way: Vec<u32> = if down { steps.to_vec() } else { steps.iter().rev().copied().collect() };
            let mut s = Stitch::new(shot(way[0]));
            for step in way.windows(2) {
                assert_eq!(s.add(shot(step[1])), Some(step[1].abs_diff(step[0])));
            }
            let (out, first) = (s.finish(), shot(way[0]));
            let other = (64..700).filter(|y| (0..240).any(|x| out.get_pixel(x, way[0] + y) != first.get_pixel(x, *y)));
            assert_eq!(other.count(), 0, "down {down}");
        }
    }

    /// A list at the side goes with the page until it reaches the edge, and stays there. The few lines beside it tell how
    /// far the page went, there and back.
    #[test]
    fn a_page_goes_on_beside_a_list_that_stops() {
        let ink = |x: u32, y: u32, of: i32| y % 22 < 14 && hash([(x / 3) as i32, y as i32, of]) % 3 == 0;
        let shot = |at: u32| {
            let list = 160u32.saturating_sub(at).max(20);
            RgbaImage::from_fn(600, 700, |x, y| match (x, y.checked_sub(list)) {
                (30..200, Some(row)) if ink(x, row, 8) => image::Rgba([0, 60, 160, 255]),
                (220..560, _) if (at + y) / 22 % 4 == 0 && ink(x, at + y, 5) => image::Rgba([30, 30, 40, 255]),
                _ => image::Rgba([250, 250, 252, 255]),
            })
        };
        // (It stops between two pictures, and just where one was taken.)
        for steps in [[0, 60, 120, 180, 240, 330, 450], [0, 60, 140, 170, 200, 290, 410]] {
            let mut s = Stitch::new(shot(steps[0]));
            let there = steps.windows(2).map(|by| (by[1], by[1] - by[0]));
            let back = steps.windows(2).rev().map(|by| (by[0], by[1] - by[0]));
            for (at, by) in there.chain(back) {
                assert_eq!(s.add(shot(at)), Some(by), "{at} of {steps:?}");
            }
            let (out, right) = (s.finish(), |img: &RgbaImage, high| crop(img, 0, high).pixels().skip(220).step_by(600).copied().collect::<Vec<_>>());
            assert_eq!(out.height(), 700 + steps[6]);
            assert_eq!(right(&out, 700), right(&shot(0), 700));
        }
    }

    /// A list of contents scrolls by itself to where the page is, further than the page goes in that picture.
    #[test]
    fn a_page_goes_on_beside_a_list_that_scrolls_itself() {
        let ink = |x: u32, y: u32, of: i32| y % 22 < 14 && hash([(x / 3) as i32, y as i32, of]) % 3 == 0;
        let shot = |(at, list): (u32, u32)| {
            RgbaImage::from_fn(700, 700, |x, y| match x {
                30..180 if ink(x, list + y, 8) => image::Rgba([0, 60, 160, 255]),
                200..660 if (at + y) / 22 % 4 == 0 && ink(x, at + y, 5) => image::Rgba([30, 30, 40, 255]),
                _ => image::Rgba([250, 250, 252, 255]),
            })
        };
        let mut s = Stitch::new(shot((0, 0)));
        for (to, by) in [((60, 0), 60), ((62, 17), 2), ((100, 17), 38), ((130, 95), 30), ((128, 60), 2)] {
            assert_eq!(s.add(shot(to)), Some(by), "{to:?}");
        }
        assert_eq!(s.finish().height(), 830);
        // (One that is as wide as the page doesn't tell how far the page went.)
        let wide = |(at, list): (u32, u32)| RgbaImage::from_fn(1200, 700, |x, y| match x {
            30..600 if ink(x, list + y, 8) => image::Rgba([0, 60, 160, 255]),
            660..1170 if ink(x, at + y, 5) => image::Rgba([30, 30, 40, 255]),
            _ => image::Rgba([250, 250, 252, 255]),
        });
        assert_ne!(Stitch::new(wide((0, 0))).add(wide((36, 116))), Some(116));
    }

    /// A box that moved with the page scrolls by itself while the page rests, like a chat: it doesn't take the page along.
    #[test]
    fn a_page_rests_beside_a_box_that_scrolls_itself() {
        let ink = |x: u32, y: u32, of: i32| y % 22 < 14 && hash([(x / 3) as i32, y as i32, of]) % 3 == 0;
        let shot = |at: u32, chat: u32| {
            RgbaImage::from_fn(900, 700, |x, y| match (at + y).checked_sub(200) {
                Some(row @ ..260) if x >= 700 => if ink(x, row + chat, 8) { image::Rgba([0, 60, 160, 255]) } else { image::Rgba([240, 244, 250, 255]) },
                _ if (30..660).contains(&x) && ink(x, at + y, 5) => image::Rgba([30, 30, 40, 255]),
                _ => image::Rgba([250, 250, 252, 255]),
            })
        };
        let mut s = Stitch::new(shot(0, 0));
        for (at, chat, by) in [(60, 0, 60), (60, 32, 0), (60, 64, 0), (90, 64, 30)] {
            assert_eq!(s.add(shot(at, chat)), Some(by), "{at} {chat}");
        }
    }

    /// A preview comes up under the pointer while the page rests, and more of it changes than stays. Then it goes on with the page.
    /// Pictures come in while the page scrolls or rests, at once or paler at first. They are whole in the long one.
    #[test]
    fn a_page_goes_on_while_its_pictures_come_in() {
        let page = |high: u32, there: f32| {
            RgbaImage::from_fn(700, high, move |x, y| match (y % 420).checked_sub(60) {
                Some(row @ ..340) if (30..670).contains(&x) => {
                    let of = |k: u32| ((x * k + row * 3) / 40 % 7 * 30 + hash([(x / 60) as i32, (row / 45) as i32, (y / 420 * 3 + k) as i32]) % 60) as f32;
                    image::Rgba([1, 2, 3, 0].map(|k| if k == 0 { 255 } else { (230. + (of(k) - 230.) * there) as u8 }))
                }
                None if y % 22 < 14 && (30..500).contains(&x) && hash([(x / 3) as i32, y as i32, 5]) % 3 == 0 => image::Rgba([30, 30, 40, 255]),
                _ => image::Rgba([250, 250, 252, 255]),
            })
        };
        for steps in [[(0, 1.), (60, 1.), (140, 1.), (200, 1.)], [(0, 0.), (0, 1.), (90, 1.), (150, 1.)], [(3, 0.3), (17, 0.7), (45, 1.), (105, 1.)], [(0, 0.02), (7, 0.1), (45, 0.5), (45, 1.)]] {
            for down in [true, false] {
                let place = |at: u32| if down { at } else { 400 - at };
                let mut s = Stitch::new(crop(&page(1200, 0.), place(0), 700));
                let mut was = 0;
                for (at, there) in steps {
                    assert_eq!(s.add(crop(&page(1200, there), place(at), 700)), Some(at - was), "{steps:?} {at} {down}");
                    was = at;
                }
                // (What went out of the view before stays as it was.)
                let (long, whole) = (s.finish(), crop(&page(1200, 1.), place(was).min(place(0)), 700 + was));
                assert_eq!(long.dimensions(), whole.dimensions());
                let seen = if down { was..was + 700 } else { 0..700 };
                assert!(seen.clone().all(|y| (0..700).all(|x| long.get_pixel(x, y) == whole.get_pixel(x, y))), "{steps:?} {down}");
            }
        }
    }

    /// What comes up over an even part of the page, and doesn't go with it, isn't a picture of the page.
    #[test]
    fn what_comes_up_over_the_page_is_not_in_it() {
        let page = RgbaImage::from_fn(700, 1600, |x, y| {
            let text = (150..450).contains(&x) && y % 22 < 14 && hash([(x / 3) as i32, y as i32, 5]) % 3 == 0;
            image::Rgba(if text { [30, 30, 40, 255] } else { [250, 250, 252, 255] })
        });
        let shot = |at: u32, over: Option<(u32, u32, u32, u32)>| {
            let mut shot = crop(&page, at, 700);
            if let Some((left, top, w, h)) = over {
                let dots = RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 3) as u8, (y * 5) as u8, (hash([x as i32 / 4, y as i32 / 4, 1]) % 90) as u8, 255]));
                image::imageops::replace(&mut shot, &dots, left.into(), top.into());
            }
            shot
        };
        let joined = |shots: &[(u32, Option<(u32, u32, u32, u32)>)]| {
            let mut s = Stitch::new(shot(shots[0].0, shots[0].1));
            shots[1..].iter().for_each(|(at, over)| assert!(s.add(shot(*at, *over)).is_some(), "{at}"));
            s.finish()
        };
        // A preview while the page rests, also when the page then goes on with it.
        let preview = Some((470, 200, 200, 120));
        assert!(joined(&[(0, None), (60, None), (60, preview), (60, None), (120, None)]) == crop(&page, 0, 820));
        // A header that slides in on the way back.
        let header = Some((0, 0, 700, 90));
        for step in [15, 30, 60] {
            let back = (1..4).map(|n| (300 - n * step, header));
            let all: Vec<_> = [0, 100, 200, 300].map(|at| (at, None)).into_iter().chain(back).chain([(300, None), (400, None)]).collect();
            assert!(joined(&all) == crop(&page, 0, 1100), "{step}");
        }
        // A button in the margin stays only where the last picture has it.
        for step in [15, 40, 60] {
            let all: Vec<_> = (0..9).map(|n| (n * step, (n > 2).then_some((600, 300, 60, 60)))).collect();
            let (long, up) = (joined(&all), 3 * step + 300);
            assert!((up..up + step).all(|y| (600..660).all(|x| long.get_pixel(x, y) == page.get_pixel(x, y))), "{step}");
        }
    }

    /// A picture that comes into an even column beside a list that stays: the page moved, and it isn't known how far.
    #[test]
    fn a_picture_at_the_edge_is_no_rest() {
        let shot = |at: u32| {
            RgbaImage::from_fn(700, 700, |x, y| match x {
                0..200 if y % 22 < 14 && hash([(x / 3) as i32, y as i32, 5]) % 3 == 0 => image::Rgba([30, 30, 40, 255]),
                220.. if y + at >= 700 => image::Rgba([(x / 3) as u8, (y + at) as u8, (hash([x as i32 / 9, (y + at) as i32 / 9, 2]) % 99) as u8, 255]),
                _ => image::Rgba([250, 250, 252, 255]),
            })
        };
        let mut s = Stitch::new(shot(0));
        assert_eq!(s.add(shot(60)), None);
        assert_eq!(s.add(shot(0)), Some(0));
    }

    /// Large even areas, like pictures that aren't there yet, reach to the edges of the view or to a header. What is
    /// between them is enough to tell the way.
    #[test]
    fn a_page_goes_on_between_even_pictures() {
        for head in [0, 40] {
            let shot = |at: u32| {
                RgbaImage::from_fn(700, 700 + head, |x, y| match y.checked_sub(head).map(|y| (y + at, (y + at) % 700)) {
                    None => image::Rgba([40, 90, (x / 90) as u8, 255]),
                    Some((_, 70..)) if (30..670).contains(&x) => image::Rgba([228, 230, 234, 255]),
                    Some((y, 10..62)) if (30..500).contains(&x) && y % 22 < 14 && hash([(x / 3) as i32, y as i32, 5]) % 3 == 0 => image::Rgba([30, 30, 40, 255]),
                    _ => image::Rgba([250, 250, 252, 255]),
                })
            };
            for down in [true, false] {
                let place = |n: u32| if down { 280 + n * 120 } else { 520 - n * 120 };
                let mut s = Stitch::new(shot(place(0)));
                for n in 1..3 {
                    assert_eq!(s.add(shot(place(n))), Some(120), "head {head} down {down} step {n}");
                }
            }
        }
    }

    /// Of equal cards, the next one's lines can look like the ones that are gone: then it isn't known how far the page went.
    #[test]
    fn equal_cards_with_even_pictures_are_not_joined_the_wrong_way() {
        let shot = |at: u32| {
            RgbaImage::from_fn(700, 700, |x, y| match (y + at) % 500 {
                70.. if (30..670).contains(&x) => image::Rgba([228, 230, 234, 255]),
                row @ 10..62 if (30..500).contains(&x) && row % 22 < 14 && hash([x as i32 / 3, row as i32, 5]) % 3 == 0 => image::Rgba([30, 30, 40, 255]),
                _ => image::Rgba([250, 250, 252, 255]),
            })
        };
        let moved = Stitch::new(shot(240)).add(shot(600));
        assert!(moved.is_none_or(|by| by == 360), "{moved:?}");
    }

    /// A browser rounds the place of a picture and of the text by itself. While the next picture comes in, the text and
    /// the picture a pixel further still tell the same way.
    #[test]
    fn a_picture_can_go_a_pixel_further_than_the_text() {
        let shot = |at: u32, further: u32, came: bool| {
            RgbaImage::from_fn(700, 700, |x, y| match y + at {
                500.. if (30..670).contains(&x) && came => image::Rgba([(x / 4) as u8, (y / 4) as u8, hash([x as i32 / 9, (y + at) as i32 / 9, 7]) as u8, 255]),
                500.. if (30..670).contains(&x) => image::Rgba([228, 230, 234, 255]),
                y @ 380..500 if (30..500).contains(&x) && y % 22 < 14 && hash([x as i32 / 3, y as i32, 5]) % 3 == 0 => image::Rgba([30, 30, 40, 255]),
                y @ ..370 if (30..160).contains(&x) => image::Rgba([90, 120, 100 + hash([x as i32 / 5, (y + further) as i32, 3]) as u8 % 12, 255]),
                _ => image::Rgba([250, 250, 252, 255]),
            })
        };
        for further in [0, 1] {
            assert_eq!(Stitch::new(shot(20, 0, false)).add(shot(170, further, true)), Some(150), "further {further}");
        }
    }

    /// Of a large even picture and what is above and below it, only the lines below look like those above. That fits in
    /// part, and the picture that goes on fits in full: neither of them tells where the page is.
    #[test]
    fn lines_that_look_alike_are_not_the_way() {
        let screen = |at: u32, count: i32| {
            RgbaImage::from_fn(700, 900, |x, y| {
                let ink = |of: i32| hash([x as i32 / 3, y as i32, of]) % 3 == 0;
                match (y, (y + at) % 737) {
                    (..100, _) => image::Rgba([40, 90, (x / 90) as u8, 255]),
                    (850..860, _) if ink(count) => image::Rgba([250, 250, 252, 255]),
                    (840.., _) => image::Rgba([30, 30, 40, 255]),
                    (_, 90..) if (30..600).contains(&x) => image::Rgba([228, 230, 234, 255]),
                    (_, row @ 10..24) if (30..160).contains(&x) && hash([x as i32 / 3, row as i32, if x < 60 { ((y + at) / 737) as i32 } else { 9 }]) % 3 == 0 => image::Rgba([30, 30, 40, 255]),
                    (_, 40) => image::Rgba([210, 212, 216, 255]),
                    (_, row @ 50..64) if (30..90 + 60 * ((y + at) / 737)).contains(&x) && hash([x as i32 / 3, row as i32, ((y + at) / 737) as i32]) % 3 == 0 => image::Rgba([30, 30, 40, 255]),
                    _ => image::Rgba([250, 250, 252, 255]),
                }
            })
        };
        let moved = movement_within(&rows(&screen(620, 1)), &rows(&screen(848, 2)), 800);
        assert!(moved.is_none_or(|(.., dy)| dy == 228), "{moved:?}");
    }

    /// A question lies over the page, a little away from its edge. More comes out from under it than there is beside it
    /// to tell the way, and none of that was seen before. In the long picture it is there once, at the end.
    #[test]
    fn a_page_goes_on_under_a_question() {
        let ink = |x: u32, row: u32| hash([x as i32 / 3, row as i32, 5]) % 3 == 0;
        let shown = |lit: bool, ground: u8| image::Rgba(if lit { [240, 240, 240, 255] } else { [ground, ground, ground, 255] });
        let page = |x: u32, row: u32| shown(row % 24 < 14 && x > 30 && x < if row < 1210 { 110 } else { 640 } && ink(x, row), 38);
        // (The narrower one has the page beside it, also beside its even rows.)
        for (across, lines, at_the_top) in [(10..690, 528..768, false), (10..690, 528..768, true), (90..610, 570..730, false), (90..610, 570..730, true)] {
            let turned = |img: RgbaImage| if at_the_top { image::imageops::flip_vertical(&img) } else { img };
            let shot = |at: u32| {
                let question = |x: u32, y: u32| (528..768).contains(&y) && across.contains(&x);
                turned(RgbaImage::from_fn(700, 780, |x, y| if question(x, y) { shown(lines.contains(&y) && y % 20 < 12 && ink(x, y), 60) } else { page(x, y + at) }))
            };
            let steps = [600, 620, 700, 780, 860, 890, 980];
            let mut long = Stitch::new(shot(steps[0]));
            for step in steps.windows(2) {
                assert_eq!(long.add(shot(step[1])), Some(step[1] - step[0]), "to {}, {across:?}, at the top {at_the_top}", step[1]);
            }
            let long = turned(long.finish());
            assert_eq!(long.height(), 380 + 780);
            for (x, y, p) in long.enumerate_pixels().filter(|(_, y, _)| *y < 380 + 528) {
                assert!(*p == page(x, y + 600), "{x}, {y}, {across:?}, at the top {at_the_top}");
            }
        }
    }

    /// An even bar that comes into view isn't a picture that came in: the page moved.
    #[test]
    fn a_bar_at_the_end_is_not_a_picture() {
        let page = RgbaImage::from_fn(700, 1400, |x, y| match y {
            900.. => image::Rgba([0, 110, 170, 255]),
            _ if x < 200 && y % 22 < 14 && hash([(x / 3) as i32, (y % 22) as i32, 5]) % 3 == 0 => image::Rgba([30, 30, 40, 255]),
            _ => image::Rgba([250, 250, 252, 255]),
        });
        // (The list at the side stays.)
        let shot = |at: u32| {
            let mut shot = crop(&page, at, 700);
            image::imageops::replace(&mut shot, &image::imageops::crop_imm(&page, 0, 0, 200, 700).to_image(), 0, 0);
            shot
        };
        assert_eq!(Stitch::new(shot(100)).add(shot(400)), None);
    }

    #[test]
    fn a_page_goes_on_with_a_preview_that_came_up() {
        let ink = |x: u32, y: u32, of: i32| y % 22 < 14 && hash([(x / 3) as i32, y as i32, of]) % 3 == 0;
        let shot = |at: u32, preview: bool| {
            RgbaImage::from_fn(700, 700, |x, y| match (at + y).checked_sub(300) {
                Some(row @ ..240) if preview && (60..420).contains(&x) => if ink(x, row, 8) { image::Rgba([0, 0, 0, 255]) } else { image::Rgba([255; 4]) },
                _ if (30..660).contains(&x) && (at + y) / 22 % 5 == 0 && ink(x, at + y, 5) => image::Rgba([30, 30, 40, 255]),
                _ => image::Rgba([228, 240, 255, 255]),
            })
        };
        let mut s = Stitch::new(shot(0, false));
        for (to, by) in [((60, false), 60), ((60, true), 0), ((80, true), 20), ((140, true), 60), ((110, true), 30)] {
            assert_eq!(s.add(shot(to.0, to.1)), Some(by), "{to:?}");
        }
        assert_eq!(s.finish().height(), 840);
    }

    /// A wide page scrolled right and back past the start with Shift: joined exactly.
    /// When the page moves up and down all the same, it's joined as always.
    #[test]
    fn wide_pages_are_joined_sideways() {
        let noise = |x: u32, y: u32| ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) >> 9) as u8;
        let page = RgbaImage::from_fn(900, 900, |x, y| image::Rgba([noise(x, y), (x % 251) as u8, (y % 241) as u8, 255]));
        let shot = |x: u32, y: u32| image::imageops::crop_imm(&page, x, y, 240, 150).to_image();
        let mut s = Stitch::new(shot(200, 0));
        assert_eq!(s.join(shot(260, 0), true), Some(60));
        assert!(s.sideways && !s.upward);
        for x in [340, 250, 120, 60] {
            assert!(s.join(turned(&shot(x, 0)), true).is_some());
        }
        assert!(s.upward);
        assert_eq!(s.beyond(), (0, 280));
        assert_eq!(s.finish(), image::imageops::crop_imm(&page, 60, 0, 520, 150).to_image());
        let mut s = Stitch::new(shot(0, 100));
        assert_eq!(s.join(shot(0, 150), true), Some(50));
        assert!(!s.sideways);
        assert_eq!(s.finish(), image::imageops::crop_imm(&page, 0, 100, 240, 200).to_image());
    }

    /// A gap does not discard the last viewport. Backtracking adds no duplicate rows.
    #[test]
    fn scrolling_by_hand_recovers() {
        let (w, view, page_h) = (100u32, 180u32, 1200u32);
        let noise = |x: u32, y: u32| {
            ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) >> 9) as u8
        };
        let page = RgbaImage::from_fn(w, page_h, |x, y| {
            image::Rgba([noise(x, y), (y % 251) as u8, 90, 255])
        });
        let shot = |at: u32| image::imageops::crop_imm(&page, 0, at, w, view).to_image();
        let mut s = Stitch::new(shot(0));
        assert!(s.add(shot(60)).is_some());
        assert_eq!(s.add(shot(60 + view + 40)), None, "too far: no join");
        assert_eq!(s.add(shot(30)), Some(30), "backtrack");
        assert_eq!(s.last(), &shot(30));
        assert_eq!(s.add(shot(60)), Some(30));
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
        let noise = |x: u32, y: u32| {
            ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) >> 9) as u8
        };
        // Text-like rows: short lines on some rows, blank gaps between paragraphs.
        let page = RgbaImage::from_fn(w, page_h, |x, y| {
            let line = y / 18;
            let len = 60 + (line * 37 % 300);
            if y % 18 < 12 && x > 24 && x < 24 + len && line % 7 != 6 {
                image::Rgba([noise(x, y) / 2, noise(x, y) / 3, 40, 255])
            } else {
                image::Rgba([250, 250, 250, 255])
            }
        });
        let shot = |at: u32, n: usize| {
            RgbaImage::from_fn(w, view, |x, y| {
                if y < head {
                    // The header: a shadow at its bottom once the page has scrolled.
                    if n > 0 && y >= head - 4 {
                        image::Rgba([180, 180, 180, 255])
                    } else {
                        image::Rgba([40, 90, 160, 255])
                    }
                } else if n > 0 && x >= w - 10 {
                    // The scroll bar, faded in, its thumb where the page is.
                    let thumb = head + at * (view - head) / page_h;
                    if y >= thumb && y < thumb + 40 {
                        image::Rgba([120, 120, 120, 255])
                    } else {
                        image::Rgba([235, 235, 235, 255])
                    }
                } else {
                    let mut p = *page.get_pixel(x, at + y - head);
                    // Links under the pointer light up (a band across the middle, every other shot).
                    if n % 2 == 1
                        && (150..168).contains(&y)
                        && (150..250).contains(&x)
                        && p[2] == 40
                    {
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
                assert_eq!(
                    out.get_pixel(x, head + y),
                    page.get_pixel(x, y),
                    "row {y}, column {x}"
                );
            }
        }
    }

    #[test]
    fn narrow_moving_column_between_fixed_sidebars() {
        let shot = |offset: u32| {
            RgbaImage::from_fn(400, 240, |x, y| {
                let line = if (160..230).contains(&x) && (20..220).contains(&y) {
                    offset + y
                } else {
                    y
                };
                image::Rgba([
                    (line * 37 + x) as u8,
                    (x * line) as u8,
                    (line / 7) as u8,
                    255,
                ])
            })
        };
        let mut s = Stitch::new(shot(160));
        for offset in [110, 60, 0, 90, 170, 260, 360] {
            assert!(s.add(shot(offset)).unwrap() > 0);
        }
        assert_eq!((s.above, s.below), (160, 200));
        let out = s.finish();
        assert_eq!(out.height(), 600);
        for y in 20..580 {
            assert_eq!(out.get_pixel(180, y)[0], (y * 37 + 180) as u8);
        }
        assert_eq!(out.get_pixel(180, 599), shot(360).get_pixel(180, 239));
    }

    #[test]
    fn short_text_on_sparse_page() {
        let page = RgbaImage::from_fn(280, 600, |x, y| {
            if y % 75 < 10 && (55..135).contains(&x) {
                image::Rgba([(x * y) as u8, y as u8, 10, 255])
            } else {
                image::Rgba([250, 250, 250, 255])
            }
        });
        let shot = |at| image::imageops::crop_imm(&page, 0, at, 280, 300).to_image();
        let mut s = Stitch::new(shot(0));
        for at in [150, 300] {
            assert_eq!(s.add(shot(at)), Some(150));
        }
        assert_eq!(s.finish(), page);
    }

    #[test]
    fn intermediate_frames_bridge_a_fast_gesture() {
        let page = RgbaImage::from_fn(168, 880, |x, y| {
            image::Rgba([x as u8, (y * 11) as u8, (y / 5) as u8, 255])
        });
        let shot = |at| image::imageops::crop_imm(&page, 0, at, 168, 160).to_image();
        let mut s = Stitch::new(shot(0));
        assert_eq!(s.add(shot(720)), None);
        for at in (24..=720).step_by(24) {
            assert_eq!(s.add(shot(at)), Some(24));
        }
        assert_eq!(s.finish(), page);
    }

    #[test]
    fn minor_colour_drift_during_capture() {
        let shot = |offset: u32, delta: u8| {
            RgbaImage::from_fn(340, 220, |x, y| {
                let v =
                    ((x / 20 * 37 + (y + offset) * 53 + (y + offset) / 7 * 23) % 220) as u8 + delta;
                image::Rgba([v, v, v, 255])
            })
        };
        let mut s = Stitch::new(shot(100, 0));
        assert_eq!(s.add(shot(42, 1)), Some(58));
        assert_eq!(s.add(shot(160, 2)), Some(118));
        assert_eq!(s.height(), 338);
    }

    /// Bars that are the same from top to bottom, between lines of text. Where a bar fills all that two
    /// pictures share, nobody can tell the distance: then it isn't joined, and never at a wrong place.
    #[test]
    fn even_areas_are_never_joined_wrongly() {
        let noise = |x: u32, y: u32| ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) >> 9) as u8;
        let page = RgbaImage::from_fn(340, 1100, |x, y| match (y / 220, y % 220) {
            (_, 0..60) if y % 20 < 11 => image::Rgba([noise(x, y), 40, 40, 255]),
            (bar, 70..210) => image::Rgba([noise(x / 20, bar), noise(bar, x / 20), 90, 255]),
            _ => image::Rgba([250, 250, 250, 255]),
        });
        let shot = |at: u32| rows(&image::imageops::crop_imm(&page, 0, at, 340, 200).to_image());
        let shots: Vec<_> = (0..=900).step_by(9).map(shot).collect();
        let (mut joined, mut left) = (0, 0);
        for (i, a) in shots.iter().enumerate() {
            for (j, b) in shots.iter().enumerate().skip(i.saturating_sub(24)).take(49) {
                let moved = (j as i32 - i as i32) * 9;
                match movement(a, b) {
                    Some((_, _, dy)) => {
                        assert_eq!(dy, moved, "from {} to {}", i * 9, j * 9);
                        joined += 1;
                    }
                    None => left += 1,
                }
            }
        }
        assert!(joined > left, "{joined} joined, {left} not");
    }

    /// The lines of a table come again and again, and only few of its rows hold text: they alone tell the
    /// distance.
    #[test]
    fn the_lines_of_a_table_are_no_distance() {
        let page = RgbaImage::from_fn(400, 1500, |x, y| {
            let (row, line) = (y / 30, y % 30);
            // Text of uneven length in every fifth row, another one each time.
            let text = row % 5 == 2 && (8..20).contains(&line) && (60..60 + row * 7 % 90 + 60).contains(&x) && (x * (row + 3) / 7 + line * row) % 5 < 2;
            image::Rgba(if text { [30, 30, 30, 255] } else if line == 0 { [200, 200, 200, 255] } else { [255; 4] })
        });
        let at = |y: u32| image::imageops::crop_imm(&page, 0, y, 400, 150).to_image();
        let mut found = 0;
        for y in (0..1200).step_by(10) {
            for dy in [10, 30, 60, 90, 120] {
                let (a, b) = (at(y), at(y + dy));
                // (The same picture is asked for its surroundings.)
                if let Some((.., d)) = movement(&rows(&a), &rows(&b)).filter(|_| a != b) {
                    assert_eq!(d, dy as i32, "from row {y}");
                    found += 1;
                }
            }
        }
        // (The others are asked for their surroundings.)
        assert!(found > 90, "{found}");
    }

    /// A table that moves by whole rows: its lines are not a header, so nothing is missing between two pictures.
    #[test]
    fn a_table_goes_on_by_whole_rows() {
        let page = RgbaImage::from_fn(400, 3000, |x, y| {
            let (row, line) = (y / 30, y % 30);
            let text = row % 5 == 2 && (8..20).contains(&line) && (60..60 + row * 7 % 90 + 60).contains(&x) && (x * (row + 3) / 7 + line * row) % 5 < 2;
            image::Rgba(if text { [30, 30, 30, 255] } else if line == 0 { [200, 200, 200, 255] } else { [255; 4] })
        });
        let cut = |y: u32, h: u32| image::imageops::crop_imm(&page, 0, y, 400, h).to_image();
        for step in [30, 60, 90, 120, 150] {
            let mut s = Stitch::new(cut(400, 150));
            assert_eq!(s.look_around(cut(0, 900), 400), Some(0));
            let mut at = 0;
            while at + step <= 2000 {
                at += step;
                let next = cut(400 + at, 150);
                if next != *s.last() {
                    s.add(next);
                }
                if s.undecided() || s.wants_around() {
                    assert!(s.look_around(cut(at, 900), 400).is_some(), "to {at} by {step}");
                }
            }
            assert!(s.finish() == cut(400, at + 150), "by {step}");
        }
    }

    /// The same text in every fifth row: one that is gone and the next one that comes look like one that
    /// moved. What is around the area tells them apart.
    #[test]
    fn the_same_text_again_is_no_distance() {
        let page = RgbaImage::from_fn(400, 1500, |x, y| {
            let (row, line) = (y / 30, y % 30);
            let text = row % 5 == 2 && (8..20).contains(&line) && (60..150).contains(&x) && (x * 3 / 7 + line * 11) % 5 < 2;
            // (One row on the page is another one.)
            let title = row == 24 && (8..20).contains(&line) && (200..320).contains(&x) && (x * 5 / 7 + line * 3) % 7 < 3;
            image::Rgba(if text || title { [30, 30, 30, 255] } else if line == 0 { [200, 200, 200, 255] } else { [255; 4] })
        });
        let at = |y: u32, h: u32| image::imageops::crop_imm(&page, 0, y, 400, h).to_image();
        let (mut asked, mut told) = (0, 0);
        for y in (500..700).step_by(10) {
            for dy in [10, 30, 60, 90] {
                let (a, b) = (at(y, 150), at(y + dy, 150));
                if a == b {
                    continue;
                }
                match movement(&rows(&a), &rows(&b)) {
                    Some((.., d)) => assert_eq!(d, dy as i32, "from row {y}"),
                    None => {
                        asked += 1;
                        let mut s = Stitch::new(a);
                        assert_eq!(s.look_around(at(y - 300, 800), 300), Some(0));
                        assert_eq!(s.add(b), None);
                        if let Some(d) = s.look_around(at(y + dy - 300, 800), 300) {
                            assert_eq!(d, dy, "around row {y}");
                            told += 1;
                        }
                    }
                }
            }
        }
        assert!(asked > 0 && told * 10 >= asked * 9, "{asked} {told}");
    }

    /// An area that is the same after a scroll, as it is even or its lines repeat: what is around it
    /// tells the distance, and if that doesn't either, the place is lost until the page comes back.
    #[test]
    fn a_page_that_looks_the_same_is_asked_for_its_surroundings() {
        let noise = |x: u32, y: u32| ((x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(97) >> 9) as u8;
        for every in [1, 25, 50] {
            let page = RgbaImage::from_fn(340, 1500, |x, y| match y {
                400..1200 => image::Rgba([if y % every == 0 { 200 } else { 250 }, 250, 250, 255]),
                _ => image::Rgba([noise(x, y), (y % 251) as u8, 90, 255]),
            });
            let cut = |at: u32, h: u32| image::imageops::crop_imm(&page, 0, at, 340, h).to_image();
            // The area begins 150 rows below the top of what is seen.
            let (area, around) = (|at: u32| cut(at + 150, 200), |at: u32| cut(at, 500));
            let mut s = Stitch::new(area(300));
            assert_eq!(s.look_around(around(300), 150), Some(0));
            assert_eq!(s.join(area(350), false), Some(0), "it looks the same");
            assert!(s.wants_around());
            assert_eq!(s.look_around(around(350), 150), Some(50), "rows repeat after {every}");
            // Now nothing but these lines is around it, or something else.
            for far in [500, 750] {
                assert_eq!(s.look_around(around(far), 150), None, "to {far}, rows repeat after {every}");
            }
            assert_eq!(s.look_around(around(350), 150), Some(0), "back again");
            assert_eq!(s.look_around(around(300), 150), Some(50));
            assert!(s.finish() == cut(450, 250));
        }
    }

    #[test]
    fn blinking_cursor_is_not_scrolling() {
        let a = RgbaImage::from_fn(300, 200, |x, y| image::Rgba([x as u8, y as u8, 10, 255]));
        let mut b = a.clone();
        for y in 37..55 {
            b.put_pixel(80, y, image::Rgba([0, 0, 0, 255]));
        }
        let mut s = Stitch::new(a);
        assert_eq!(s.add(b).unwrap_or(0), 0);
        assert_eq!(s.height(), 200);
    }

    /// Boxes with a border at equal distances, each with another line of text: the page went one box down.
    #[test]
    fn boxes_in_a_row_are_not_joined_wrongly() {
        let row = |x: i32, y: i32| {
            let (n, at) = ((y - 10).div_euclid(120), (y - 10).rem_euclid(120));
            let line = (30..270).contains(&x) && at < 100 && (at == 0 || at == 99 || x == 30 || x == 269);
            let text = (41..240).contains(&x) && (10..22).contains(&at) && (x * 7 + at * 13 + n * 31) % 11 < 4;
            image::Rgba([if text { 20 } else if line { 100 } else { 255 }, 90, 90, 255])
        };
        let shot = |from: i32, rows: u32| RgbaImage::from_fn(300, rows, |x, y| row(x as i32, from + y as i32));
        let mut s = Stitch::new(shot(60, 200));
        s.look_around(shot(0, 320), 60);
        let moved = s.add(shot(180, 200));
        let told = s.look_around(shot(120, 320), 60);
        assert!(told.is_none() || s.beyond() == (120, 0), "joined at {:?}: {moved:?}, then {told:?}", s.beyond());
    }

    /// Cards of one height: a frame, three lines of text of their own, and the same button at the end of each.
    fn card(x: i32, y: i32, high: i32) -> image::Rgba<u8> {
        let (n, at) = (y.div_euclid(high), y.rem_euclid(high));
        let ink = |seed: i32| hash([x / 2, at, seed]) % 3 == 0;
        let grey = match at {
            _ if at == 0 || at == high - 13 || at < high - 13 && (x == 4 || x == 295) => 190,
            20..80 if (30..270).contains(&x) && at % 20 < 12 => if ink(n) { 20 } else { 255 },
            _ if (high - 50..high - 22).contains(&at) && (30..150).contains(&x) => if ink(-1) { 60 } else { 225 },
            _ => 255,
        };
        image::Rgba([grey, grey, grey, 255])
    }

    fn hash(of: [i32; 3]) -> u32 {
        of.iter().fold(7, |h: u32, v| ((h ^ *v as u32).wrapping_mul(0x9E37_79B1)).rotate_left(13).wrapping_mul(0x85EB_CA77)) >> 8
    }

    /// The part that is the same in each card fits at another distance too. With the text of their own in both
    /// pictures the distance is certain all the same, also below a header that stays.
    #[test]
    fn cards_of_one_height_are_joined() {
        for head in [0, 40] {
            let shot = |from: i32| RgbaImage::from_fn(300, 400 + head, |x, y| match y.checked_sub(head) {
                Some(y) => card(x as i32, from + y as i32, 340),
                None => image::Rgba([40, 90, (x / 40) as u8, 255]),
            });
            for step in [20, 100] {
                let mut s = Stitch::new(shot(0));
                for at in (step..=1500).step_by(step as usize) {
                    assert_eq!(s.add(shot(at)), Some(step as u32), "to {at}, below {head}");
                }
                assert_eq!(s.beyond(), (1500, 0));
            }
        }
    }

    /// Two pictures from before and after a long way have nearly nothing in common, and a list looks alike at
    /// more than one place: the small steps between them are right.
    #[test]
    fn a_long_way_by_hand_is_not_lost() {
        for (from, far) in [(101, 360), (909, 345), (909, 390)] {
            let shot = |at: i32| RgbaImage::from_fn(300, 400, |x, y| card(x as i32, from + at + y as i32, 280));
            let mut s = Stitch::new(shot(0));
            assert_eq!(s.look_around(shot(0), 0), Some(0));
            assert!((15..=far).step_by(15).all(|at| s.add(shot(at)) == Some(15)));
            assert_eq!(s.look_around(shot(far), 0), Some(0), "from {from} by {far}");
            assert_eq!(s.beyond(), (far, 0));
        }
    }

    /// The scroll bar at the edge moves while the area itself is even: the page is still seen to rest.
    #[test]
    fn a_moving_scroll_bar_does_not_hide_that_the_page_rests() {
        let shot = |bar: u32| RgbaImage::from_fn(300, 100, |x, y| image::Rgba([if x > 290 && y / 10 == bar { 90 } else { 255 }, 255, 255, 255]));
        let mut s = Stitch::new(shot(1));
        assert_eq!(s.add(shot(2)), Some(0));
        assert!(s.last() == &shot(2));
    }
}
