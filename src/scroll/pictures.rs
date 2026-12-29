//! Pictures of a page that come in while it scrolls: they are told from a page that moved another way, and they
//! are put into the long picture also when their place was joined before.

use super::{margin, rows, Row, Stitch, PARTS};

/// A picture in a page is at least so high.
pub const HIGH: usize = 40;

/// The parts of the new rows that show a picture which came in while the page moved by `dy`: before, an even area was
/// there, or the same picture, but paler. It's higher than a line of text. Of one at the edge where rows come
/// into the view, `at_the_edge` rows are needed.
pub fn came_in(a: &[Row], b: &[Row], dy: i32, at_the_edge: usize) -> Vec<[bool; PARTS]> {
    let mut pictures = vec![[false; PARTS]; b.len()];
    let first = (-dy).max(0) as usize;
    let end = b.len().min((a.len() as i32 - dy).max(0) as usize);
    let was = |i: usize| &a[(i as i32 + dy) as usize];
    // (It isn't one if it goes with the page, or stays in the view.)
    let other = |i: usize, p: usize| was(i).parts[p] == b[i].parts[p] || dy != 0 && a[i].parts[p] == b[i].parts[p];
    for p in 0..PARTS {
        let mut from = first;
        while from < end {
            let to = (from..end).find(|i| other(*i, p)).unwrap_or(end);
            let high = if dy <= 0 && from == first || dy >= 0 && to == end { at_the_edge } else { HIGH };
            // (An even bar is no picture, also with a line of text on it.)
            let lively = (from..to).filter(|i| b[*i].detail[p] || *i > from && b[*i].parts[p] != b[*i - 1].parts[p]).count();
            if to - from >= high && lively * 3 >= to - from && alike((from..to).map(|i| (was(i).tone[p], b[i].tone[p]))) {
                pictures[from..to].iter_mut().for_each(|row| row[p] = true);
            }
            from = to + 1;
        }
    }
    pictures
}

/// These go up and down together, though not as far, or the first ones don't at all. (The tones are whole numbers.)
fn alike(tones: impl Iterator<Item = (u16, u16)> + Clone) -> bool {
    let n = tones.clone().count() as f64;
    let [x, y] = [tones.clone().map(|t| f64::from(t.0)).sum::<f64>() / n, tones.clone().map(|t| f64::from(t.1)).sum::<f64>() / n];
    let (mut xx, mut yy, mut xy) = (0., 0., 0.);
    for (a, b) in tones {
        let (a, b) = (f64::from(a) - x, f64::from(b) - y);
        (xx, yy, xy) = (xx + a * a, yy + b * b, xy + a * b);
    }
    xx <= n || xy > 0. && (xy * xy > 0.95 * xx * yy || (xx - xy * xy / yy) <= n)
}

/// The page rests, and what changed are pictures that came in. (Two of them can share a part across.)
pub fn filled(a: &[Row], b: &[Row]) -> bool {
    // (At the edge, one can also come into the view beside a list that stays.)
    if !came_in(a, b, 0, usize::MAX).iter().any(|row| row.contains(&true)) {
        return false;
    }
    let (mut stayed, mut rows, mut changed, mut explained) = (0, 0, 0, 0);
    for (i, picture) in came_in(a, b, 0, 1).into_iter().enumerate() {
        // (Rows that are like the one before them look the same after a move too.)
        let another = |p: &usize| i > 0 && b[i].parts[*p] != b[i - 1].parts[*p];
        let (a, b) = (&a[i], &b[i]);
        let new = |p: &usize| a.parts[*p] != b.parts[*p];
        stayed += usize::from((0..PARTS).any(|p| b.detail[p] && another(&p) && !new(&p)));
        rows += usize::from((0..PARTS).any(|p| new(&p)));
        changed += (0..PARTS).filter(new).count();
        explained += (0..PARTS).filter(|p| picture[*p] || new(p) && a.tone[*p].abs_diff(b.tone[*p]) <= 10).count();
    }
    stayed * 16 >= rows && explained * 4 >= changed * 3
}

impl Stitch {
    /// Notes the pictures that came in after their place was joined: they belong in the long one too.
    pub(super) fn note_pictures(&mut self, hashes: &[Row], dy: i32, at_the_edge: usize) {
        let rows = self.edges.0..hashes.len() - self.edges.1;
        for (y, picture) in rows.clone().zip(came_in(&self.hashes[rows.clone()], &hashes[rows], dy, at_the_edge)) {
            self.late.extend((0..PARTS).filter(|p| picture[*p]).map(|p| (p, self.position + y as i32)));
        }
    }

    /// The page moved by `dy` since the last picture. What was noted and went with it is a picture of the page. What
    /// stayed in the view, like a button or a header that came up, is none. (The rest isn't known yet.)
    pub(super) fn take_pictures(&mut self, hashes: &[Row], dy: i32) {
        if self.late.is_empty() {
            return;
        }
        let (last, high) = (rows(&self.last), hashes.len() as i32);
        let seen = |at: i32| (0..high).contains(&at).then_some(at as usize);
        let all: Vec<(usize, i32)> = std::mem::take(&mut self.late).into_iter().collect();
        let mut taken = Vec::new();
        for run in all.chunk_by(|a, b| a.0 == b.0 && a.1 + 1 == b.1) {
            let (mut went, mut stayed) = (0, 0);
            for (p, at) in run {
                let Some(from) = seen(at - self.position) else { continue };
                let same = |to: i32| seen(to).is_some_and(|to| hashes[to].parts[*p] == last[from].parts[*p]);
                match (same(from as i32 - dy), same(from as i32)) {
                    (true, false) => went += 1,
                    (false, true) => stayed += 1,
                    _ => {}
                }
            }
            if went > stayed {
                taken.extend_from_slice(run);
                // (What is under a thing that stays can come out later.)
                let under = run.iter().filter(|(p, at)| seen(at - self.position).is_some_and(|y| self.stays.is_in(self.across(*p), y)));
                let left: Vec<_> = under.filter(|(_, at)| seen(at - self.position - dy).is_some()).copied().collect();
                self.late.extend(left);
            } else if stayed == 0 {
                self.late.extend(run.iter().filter(|(_, at)| seen(at - self.position - dy).is_some()));
            }
        }
        self.write_late(&taken);
    }

    /// The columns of a part. (The edges go with the first and the last one.)
    fn across(&self, p: usize) -> std::ops::Range<usize> {
        let w = self.last.width() as usize;
        let m = margin(w);
        let edge = |p: usize| if p == 0 { 0 } else if p == PARTS { w } else { m + (w - 2 * m) * p / PARTS };
        edge(p)..edge(p + 1)
    }

    /// Takes these rows of parts from the last picture, but nothing that stays in the view: with an even edge, it looks
    /// as if it went with the page.
    pub(super) fn write_late(&mut self, rows: &[(usize, i32)]) {
        if rows.is_empty() {
            return;
        }
        // (Not from under what the page keeps at the top and at the bottom.)
        let page = self.edges.0 as i32..self.last.height() as i32 - self.edges.1 as i32;
        let last = self.last.clone();
        for (p, at) in rows {
            let y = at - self.position;
            if page.contains(&y) {
                // (A thing that is in the long picture where it was first stays whole there.)
                let first = |x: std::ops::Range<usize>| usize::try_from(*at).map(|at| self.first.free(x.clone(), at)).unwrap_or(vec![x]);
                let free: Vec<_> = self.stays.free(self.across(*p), y as usize).into_iter().flat_map(first).collect();
                free.into_iter().for_each(|x| self.write_row(&last, y as usize, x));
            }
        }
    }
}
