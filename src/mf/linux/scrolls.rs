//! Finds how far a page scrolled from one picture of a video to the next. The encoder looks for movement only
//! 16 rows up and down, so it is told where to look. Else a page that goes faster is made nearly anew in each
//! picture, which makes it blurred, large and slow.

use std::collections::HashMap;

/// So many places beside each other are looked at, and so many pixels of a row in each of them.
const PLACES: usize = 6;
const WIDE: usize = 160;

/// So many places in rows have to say the same. A smaller part that moves is found by the encoder.
const AT_LEAST: u32 = 16;
/// The encoder can't look further.
const FURTHEST: i64 = 128;

/// A number for each place in a row of pixels. The same pixels have the same one, and 0 is a place of one
/// colour, which looks the same everywhere.
type Marks = [u32; PLACES];

#[derive(Default)]
pub struct Scrolls {
    last: Vec<Marks>,
}

impl Scrolls {
    /// How many rows lower the most of the next picture was in the one before. (Its brightness, `w` wide.)
    pub fn next(&mut self, bright: &[u8], w: usize) -> Option<i16> {
        let now = marks(bright, w);
        let last = std::mem::replace(&mut self.last, now);
        moved(&last, &self.last)
    }
}

fn marks(bright: &[u8], w: usize) -> Vec<Marks> {
    let apart = w / PLACES;
    let wide = WIDE.min(apart) / 8 * 8;
    if wide == 0 {
        return Vec::new();
    }
    let mark = |pixels: &[u8]| {
        let (eights, _) = pixels.as_chunks();
        let first = u64::from_ne_bytes(eights[0]);
        let (mut mark, mut others) = (0u64, first ^ first.rotate_left(8));
        for eight in eights {
            let eight = u64::from_ne_bytes(*eight);
            others |= eight ^ first;
            mark = (mark.rotate_left(5) ^ eight).wrapping_mul(0x517C_C1B7_2722_0A95);
        }
        if others == 0 { 0 } else { (mark >> 32) as u32 | 1 }
    };
    bright.chunks_exact(w).map(|row| std::array::from_fn(|place| mark(&row[place * apart + (apart - wide) / 2..][..wide]))).collect()
}

fn moved(before: &[Marks], now: &[Marks]) -> Option<i16> {
    if before.len() != now.len() {
        return None;
    }
    let (mut votes, mut changed) = (HashMap::new(), 0);
    for place in 0..PLACES {
        // A row that differs from the one above is known by both. (Rows in thick lines are all the same.)
        let edges = |rows: &[Marks]| -> Vec<(usize, [u32; 2])> {
            let pairs = rows.windows(2).map(|two| [two[0][place], two[1][place]]).enumerate();
            pairs.filter(|(_, pair)| pair[1] != 0 && pair[0] != pair[1]).collect()
        };
        if before.iter().zip(now).all(|(before, now)| before[place] == now[place]) {
            continue;
        }
        // Where each was. One that was there more than once tells nothing.
        let mut was = HashMap::new();
        for (row, pair) in edges(before) {
            was.entry(pair).and_modify(|row| *row = None).or_insert(Some(row));
        }
        for (row, pair) in edges(now) {
            if [before[row][place], before[row + 1][place]] == pair {
                continue;
            }
            changed += 1;
            if let Some(Some(was)) = was.get(&pair) {
                *votes.entry(*was as i64 - row as i64).or_insert(0) += 1;
            }
        }
    }
    let (rows, votes) = votes.into_iter().max_by_key(|&(rows, votes): &(i64, u32)| (votes, -rows.abs(), rows))?;
    let sure = votes >= AT_LEAST && votes * 8 >= changed && rows.abs() <= FURTHEST;
    sure.then_some(rows as i16)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with a still head of 40 rows, and lines of text that is `thick`, with room between them.
    fn page(w: usize, h: usize, thick: usize, scrolled: usize) -> Vec<u8> {
        let row = |y: usize| if y < 40 { y } else { y + scrolled };
        let dot = |x: usize, y: usize| if y % 20 < 13 && (x / thick * 0x9E37 ^ y / thick * 0x79B1).wrapping_mul(0x9E37_79B1) >> 16 & 3 == 0 { 30 } else { 235 };
        (0..h).flat_map(|y| (0..w).map(move |x| dot(x, row(y)))).collect()
    }

    #[test]
    fn a_scrolled_page_is_found() {
        for (w, h, thick) in [(1920, 1080, 1), (1920, 1080, 3), (3840, 720, 4), (322, 241, 2)] {
            let mut scrolls = Scrolls::default();
            assert_eq!(scrolls.next(&page(w, h, thick, 200), w), None, "nothing came before");
            for (to, by) in [(201, Some(1)), (201, None), (274, Some(73)), (250, Some(-24)), (370, Some(120)), (510, None)] {
                assert_eq!(scrolls.next(&page(w, h, thick, to), w), by, "{w} x {h}, {thick} thick, scrolled to {to}");
            }
        }
    }

    #[test]
    fn nothing_is_found_where_nothing_scrolls() {
        let (w, h) = (640, 360);
        let noise = |n: usize| (0..w * h).map(|i| ((i + n * 999_983).wrapping_mul(0x9E37_79B1) >> 13) as u8).collect::<Vec<_>>();
        // The same row again and again, such as stripes, could have come from anywhere.
        let stripes = |n: usize| (0..h).flat_map(|y| (0..w).map(move |x| ((y + n) % 4 * 60 + x % 5) as u8)).collect::<Vec<_>>();
        for pictures in [[noise(1), noise(2)], [stripes(0), stripes(1)], [vec![9; w * h], vec![70; w * h]]] {
            let mut scrolls = Scrolls::default();
            assert_eq!(pictures.map(|picture| scrolls.next(&picture, w)), [None, None]);
        }
        // Too narrow to say anything.
        let mut scrolls = Scrolls::default();
        assert_eq!([0, 9].map(|to| scrolls.next(&page(40, 90, 1, to), 40)), [None, None]);
    }
}
