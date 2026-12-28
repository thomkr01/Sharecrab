//! Finds where another screen begins in a video: another page, another program, the end of a film. The encoder begins
//! anew there. Else it makes the new screen out of the old one, with as few bits as the pictures before took, and the
//! first ones of it are blurred.

use super::scrolls::Scrolls;

/// One pixel of so many beside and above each other is looked at.
const EVERY: usize = 4;
/// So much darker or lighter are the shades of a picture on average, of 255. (Movement keeps the shades, and one that
/// fades in changes them a little at a time.)
const OTHER: f32 = 24.;
/// Two pages have the same shades. So this much of a picture changes at once (not more: most of a page is paper),
const SUDDEN: f32 = 0.05;
/// and so many times as much as in any picture of the time before it (100 ns). Something small can move all the
/// time, such as a webcam, and a film with fewer pictures than the recording stands still between two.
const TIMES: f32 = 4.;
const BEFORE: i64 = 3_000_000;
/// A pixel that changed, which noise and what the encoder leaves out don't reach.
const CHANGED: u8 = 24;
/// A flashing screen gets no more than two a second (100 ns): a picture that needs no other is large.
const APART: i64 = 5_000_000;

#[derive(Default)]
pub struct Cuts {
    /// The pixels of the last picture that are looked at.
    last: Vec<u8>,
    /// How much changed in the pictures just before, and when.
    changes: Vec<(i64, f32)>,
    /// A page that jumps a little is made out of the one before.
    scrolls: Scrolls,
    /// When the last one was found.
    at: Option<i64>,
}

impl Cuts {
    /// Whether another screen begins with this picture. (Its brightness, `w` wide, and its time in 100 ns.)
    pub fn next(&mut self, bright: &[u8], w: usize, time: i64) -> bool {
        let now: Vec<u8> = bright.chunks_exact(w).step_by(EVERY).flat_map(|row| row.iter().step_by(EVERY).copied()).collect();
        let scrolled = self.scrolls.next(bright, w).is_some();
        let last = std::mem::replace(&mut self.last, now);
        if last.len() != self.last.len() {
            // (What comes just after the first one is not another screen.)
            self.changes = vec![(time, 1.)];
            return false;
        }
        let part = |pixels: usize| pixels as f32 / last.len() as f32;
        let changed = part(last.iter().zip(&self.last).filter(|(a, b)| a.abs_diff(**b) > CHANGED).count());
        self.changes.retain(|(at, _)| time - at < BEFORE);
        let sudden = changed > SUDDEN && self.changes.iter().all(|(_, before)| before * TIMES < changed);
        self.changes.push((time, changed));
        let other = apart(&shades(&last), &shades(&self.last)) / last.len() as f32;
        let new = (other > OTHER || sudden && !scrolled) && self.at.is_none_or(|at| time - at >= APART);
        if new {
            self.at = Some(time);
        }
        new
    }
}

/// How many pixels have each shade.
fn shades(pixels: &[u8]) -> [i64; 256] {
    let mut of = [0; 256];
    pixels.iter().for_each(|p| of[usize::from(*p)] += 1);
    of
}

/// How far all pixels together have to go, shade by shade, to make one out of the other.
fn apart(one: &[i64; 256], other: &[i64; 256]) -> f32 {
    let carried = one.iter().zip(other).scan(0, |carried, (a, b)| {
        *carried += a - b;
        Some(*carried)
    });
    carried.map(i64::abs).sum::<i64>() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 1920;
    const H: usize = 1080;

    /// Lines of text of page `n`, as it is after `scrolled` rows.
    fn page(n: usize, scrolled: usize) -> Vec<u8> {
        let dot = |x: usize, y: usize| if y % 20 < 13 && ((x / 3 * 0x9E37) ^ (y / 3 * 0x79B1) ^ (n * 0x5BD1)).wrapping_mul(0x9E37_79B1) >> 16 & 3 == 0 { 30 } else { 235 };
        (0..H).flat_map(|y| (0..W).map(move |x| dot(x, y + scrolled))).collect()
    }

    /// The numbers of the pictures where another screen begins, of 10 a second.
    fn found(pictures: &[&Vec<u8>]) -> Vec<usize> {
        let mut cuts = Cuts::default();
        (0..pictures.len()).filter(|i| cuts.next(pictures[*i], W, *i as i64 * 1_000_000)).collect()
    }

    fn dark(page: &[u8]) -> Vec<u8> {
        page.iter().map(|p| 255 - p).collect()
    }

    #[test]
    fn another_page_or_program_is_found() {
        let (one, two) = (page(1, 0), page(2, 0));
        let other = dark(&one);
        assert_eq!(found(&[&one, &one, &one, &one, &two, &two]), [4], "the same shades at other places");
        assert_eq!(found(&[&one, &two, &other, &other]), [2], "other shades, while much moves");
        let [few, others] = [&one, &two].map(|page| [&page[..W * H / 3], &vec![235; W * H / 3 * 2]].concat());
        assert_eq!(found(&[&few, &few, &few, &few, &others, &others]), [4], "pages with little on them");
        // Something moves in a corner all the time.
        let with = |shown: &[u8], n: usize| {
            let (mut shown, moves) = (shown.to_vec(), page(3 + n, 0));
            shown.chunks_exact_mut(W).zip(moves.chunks_exact(W)).take(H / 5).for_each(|(row, moves)| row[..W / 5].copy_from_slice(&moves[..W / 5]));
            shown
        };
        let webcam: Vec<_> = (0..7).map(|n| with(if n < 5 { &one } else { &two }, n)).collect();
        assert_eq!(found(&webcam.iter().collect::<Vec<_>>()), [5], "another page, beside a webcam");
    }

    #[test]
    fn movement_and_flashing_are_not_other_screens() {
        let pages: Vec<_> = (0..8).map(|n| page(n, 0)).collect();
        let (still, lower) = (&pages[0], page(0, 60));
        assert_eq!(found(&[still, still, still, still, &lower, &lower, &lower, &lower, still]), [0; 0], "a page scrolls in steps");
        assert_eq!(found(&pages.iter().collect::<Vec<_>>()), [0; 0], "all moves all the time");
        assert_eq!(found(&pages.iter().flat_map(|page| [page, page]).collect::<Vec<_>>()), [0; 0], "a film with half the pictures");
        let mut window = still.clone();
        window[..W * 40].fill(90);
        assert_eq!(found(&[still, still, still, still, &window]), [0; 0], "a small part changes");
        let fades: Vec<Vec<u8>> = (0..12).map(|n| still.iter().map(|p| (u32::from(*p) * (12 - n) / 12) as u8).collect()).collect();
        assert_eq!(found(&fades.iter().collect::<Vec<_>>()), [0; 0], "it fades out");
        let other = dark(still);
        assert_eq!(found(&(0..13).map(|n| if n % 2 == 0 { still } else { &other }).collect::<Vec<_>>()), [1, 6, 11], "no more than two a second");
    }
}
