//! Blur and pixelate, so that what was there can't be read any more, or worked out.
//!
//! A soft blur or the mean of each block still holds the text: someone who knows its font tries all digits
//! and compares. So both begin with the same few large spots. Each gets its colour from only three pixels, picked
//! by chance around it, and nothing else of the picture is used. An even area keeps its colour that way.

use image::{imageops::FilterType, Rgba, RgbaImage};
use std::hash::{BuildHasher, RandomState};
use std::sync::LazyLock;

/// No spot is smaller, in pixels.
const LEAST: u32 = 8;
/// Pixels that a spot gets its colour from.
const PICKED: u32 = 3;
/// Differences between two colours that count as one, as in the noise of a photo.
const EVEN: u8 = 6;

pub fn blur(part: &RgbaImage) -> RgbaImage {
    let mut spots = spots(part);
    // (A see-through colour counts for less, or it would darken what is beside it.)
    let clear = spots.pixels().any(|p| p[3] < 255);
    if clear {
        spots.pixels_mut().for_each(|p| (0..3).for_each(|c| p[c] = (p[c] as u32 * p[3] as u32 / 255) as u8));
    }
    // (Softened while it's small: that takes no time.)
    let soft = image::imageops::blur(&spots, 1.0);
    let mut out = crate::shrink::resize(&soft, part.width(), part.height(), FilterType::Gaussian);
    if clear {
        out.pixels_mut().for_each(|p| (0..3).for_each(|c| p[c] = (p[c] as u32 * 255 / p[3].max(1) as u32).min(255) as u8));
    }
    out
}

pub fn pixelate(part: &RgbaImage) -> RgbaImage {
    let spots = spots(part);
    let (w, h) = part.dimensions();
    let mut out = RgbaImage::new(w, h);
    let row = w as usize * 4;
    let of = |n: usize, spots: u32, long: u32| (n as u64 * spots as u64 / long as u64) as u32;
    crate::cores::rows(&mut out, row, |first, to| {
        for (y, line) in to.chunks_exact_mut(row).enumerate() {
            let from = of(first + y, spots.height(), h);
            for (x, p) in line.chunks_exact_mut(4).enumerate() {
                p.copy_from_slice(&spots.get_pixel(of(x, spots.width(), w), from).0);
            }
        }
    });
    out
}

/// One pixel for each spot.
fn spots(part: &RgbaImage) -> RgbaImage {
    let (w, h) = part.dimensions();
    let size = spot(part);
    let (across, down) = ((w / size).max(1), (h / size).max(1));
    // The numbers can't be guessed: they begin with some of the system's own. The same area gets the same ones
    // again, or several copies of it, each hidden anew, would together show more of it than one.
    static CHANCE: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    let its = CHANCE.hash_one((w, h, part.as_raw()));
    // From half a spot before this one to half a spot after it.
    let near = |n: u32, of: u32, long: u32, by: u32| {
        let at = |halves: u64| (halves * long as u64 / (2 * of as u64)) as u32;
        let (from, to) = (at((2 * n as u64).saturating_sub(1)), at(2 * n as u64 + 3).min(long));
        from + by % (to - from).max(1)
    };
    RgbaImage::from_fn(across, down, |x, y| {
        let mut sum = [0u32; 4];
        for n in 0..PICKED {
            let by = CHANCE.hash_one((its, x, y, n));
            let p = part.get_pixel(near(x, across, w, by as u32), near(y, down, h, (by >> 32) as u32));
            // (A see-through pixel has no colour to give.)
            for c in 0..3 {
                sum[c] += p[c] as u32 * p[3] as u32;
            }
            sum[3] += p[3] as u32;
        }
        let there = sum[3].max(1);
        Rgba([(sum[0] / there) as u8, (sum[1] / there) as u8, (sum[2] / there) as u8, (sum[3] / PICKED) as u8])
    })
}

/// How large the spots have to be: half as high as the highest line of text.
fn spot(part: &RgbaImage) -> u32 {
    let side = part.width().min(part.height());
    let size = match highest_line(part) {
        Some(high) => high.min(side) / 2,
        // No lines can be told apart, as in a photo. All of it can be one large word; of a larger area only spots as
        // wide as a quarter of it are left, too few to read.
        None => (side / 2).min((side / 4).max(48)),
    };
    size.max(LEAST)
}

/// The highest line of text, or the widest gap between two if that is more: some signs are made of bars with gaps.
/// None: no even row parts anything.
fn highest_line(part: &RgbaImage) -> Option<u32> {
    let even = |row: &[u8]| {
        let mut ends = [(255u8, 0u8); 4];
        for p in row.chunks_exact(4) {
            for (end, v) in ends.iter_mut().zip(p) {
                *end = (end.0.min(*v), end.1.max(*v));
            }
        }
        ends.iter().all(|(low, high)| high - low <= EVEN)
    };
    let rows: Vec<bool> = part.chunks_exact(part.width() as usize * 4).map(even).collect();
    if !rows.contains(&true) {
        return None;
    }
    let (first, last) = (rows.iter().position(|even| !even)?, rows.iter().rposition(|even| !even)?);
    rows[first..=last].chunk_by(|a, b| a == b).map(|same| same.len() as u32).max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::geo::{Color32, Pos2};

    type Way = fn(&RgbaImage) -> RgbaImage;
    const WAYS: [Way; 2] = [blur, pixelate];

    /// Dark text on a light page, with this much room around it.
    fn page(text: &str, size: f32, room: u32) -> RgbaImage {
        let mut pm = tiny_skia::Pixmap::new((text.len() as f32 * size * 0.62) as u32 + 2 * room, (size * 1.1) as u32 + 2 * room).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(247, 248, 250, 255));
        crate::letters::draw_text(&mut pm, Pos2::new(room as f32, room as f32), text, Color32::from_rgb(25, 30, 40), size, false);
        RgbaImage::from_raw(pm.width(), pm.height(), pm.take()).unwrap()
    }

    /// How often someone finds the digit in the middle who knows all the rest: the font, its size and place, the
    /// other digits and how it was hidden. They hide each digit many times and take the one that is most alike.
    fn found(size: f32, room: u32, hide: Way) -> f32 {
        const TRIES: usize = 120;
        const TESTS: usize = 40;
        let step = (size / 6.0).max(2.0) as usize;
        // (One pixel of the edge differs each time: the same area again would be hidden the same way.)
        let count = std::cell::Cell::new(0u32);
        let seen = |img: &RgbaImage| -> Vec<f32> {
            let mut img = img.clone();
            count.set(count.get() + 1);
            img.put_pixel(count.get() % img.width(), 0, Rgba([247, 248, 250, 254 - (count.get() / img.width() % 100) as u8]));
            hide(&img).rows().step_by(step).flat_map(|r| r.step_by(step).map(|p| p[1] as f32).collect::<Vec<_>>()).collect()
        };
        let pages: Vec<RgbaImage> = (0..10).map(|d| page(&format!("83{d}17"), size, room)).collect();
        let known: Vec<Vec<[f32; 2]>> = pages
            .iter()
            .map(|page| {
                let all: Vec<Vec<f32>> = (0..TRIES).map(|_| seen(page)).collect();
                (0..all[0].len())
                    .map(|i| {
                        let mean = all.iter().map(|v| v[i]).sum::<f32>() / TRIES as f32;
                        [mean, all.iter().map(|v| (v[i] - mean).powi(2)).sum::<f32>() / TRIES as f32 + 1.0]
                    })
                    .collect()
            })
            .collect();
        let unlike = |seen: &[f32], known: &[[f32; 2]]| seen.iter().zip(known).map(|(v, [mean, spread])| (v - mean).powi(2) / spread + spread.ln()).sum::<f32>();
        let right = |digit: usize| {
            let seen = seen(&pages[digit]);
            (0..10).min_by(|a, b| unlike(&seen, &known[*a]).total_cmp(&unlike(&seen, &known[*b]))) == Some(digit)
        };
        (0..10).map(|d| (0..TESTS).filter(|_| right(d)).count()).sum::<usize>() as f32 / (10 * TESTS) as f32
    }

    /// Guessing alone finds one digit in ten.
    #[test]
    fn no_digit_can_be_worked_out() {
        let soft: Way = |part| image::imageops::blur(part, (part.height() as f32 / 12.0).clamp(4.0, 18.0));
        assert!(found(24.0, 8, soft) > 0.95, "a soft blur is seen through, or this test tells nothing");
        // The sizes of small text at 100 %, 200 % and 300 %, and a large number.
        for (size, room) in [(14.0, 5), (28.0, 10), (42.0, 4), (110.0, 30)] {
            for (name, hide) in ["blur", "pixelate"].iter().zip(WAYS) {
                let found = found(size, room, hide);
                eprintln!("{name}, letters of {size}: {:.0} % found", found * 100.0);
                assert!(found < 0.3, "{name}, letters of {size}: {found}");
            }
        }
    }

    /// Sharecrab's own reader finds the words before, and none of them after.
    #[test]
    fn the_text_reader_finds_nothing() {
        for size in [18.0, 36.0, 72.0] {
            let page = page("Code 830417 for Robin", size, size as u32);
            let read = crate::textread::read_here(&page);
            assert!(read.contains("830417") && read.contains("Robin"), "{read}");
            for hide in WAYS {
                let read = crate::textread::read_here(&hide(&page));
                assert!(!["Cod", "830", "041", "417", "for", "Rob", "bin"].iter().any(|part| read.contains(part)), "{read}");
            }
        }
    }

    #[test]
    fn spots_fit_what_is_there() {
        let line = page("Hello", 40.0, 30);
        assert!((10..=22).contains(&spot(&line)), "{}", spot(&line));
        // More room around the text changes nothing, and a second line neither.
        let mut two = RgbaImage::from_pixel(line.width(), line.height() * 2, *line.get_pixel(0, 0));
        crate::shrink::put(&mut two, &line, (0, 0));
        assert_eq!(spot(&page("Hello", 40.0, 90)), spot(&line));
        assert_eq!(spot(&two), spot(&line));
        // Text up to the edges, and a photo.
        assert!((8..=10).contains(&spot(&crate::shrink::cut(&line, (30, 45, 80, 20)))));
        assert_eq!(spot(&RgbaImage::from_fn(900, 600, |x, y| Rgba([(x * 7 + y * 3) as u8, y as u8, 9, 255]))), 150);
        assert_eq!(spot(&RgbaImage::new(3, 3)), LEAST);
    }

    #[test]
    fn even_areas_keep_their_colour() {
        for (w, h) in [(3, 3), (300, 9), (90, 200)] {
            for colour in [Rgba([200, 30, 90, 255]), Rgba([0, 0, 0, 0])] {
                let even = RgbaImage::from_pixel(w, h, colour);
                assert!(blur(&even) == even && pixelate(&even) == even, "{w} x {h}, {colour:?}");
            }
        }
        // What is see-through beside a colour doesn't darken it.
        let half = RgbaImage::from_fn(200, 80, |x, _| if x < 100 { Rgba([240, 200, 40, 255]) } else { Rgba([0; 4]) });
        for (hide, least) in [(blur as Way, 24), (pixelate, 1)] {
            // (The fewer parts of it are seen, the less of its colour can be told.)
            let near = |p: &Rgba<u8>| p.0.iter().zip([240u8, 200, 40]).all(|(a, b)| a.abs_diff(b) as u32 <= 1 + 600 / p[3].max(1) as u32);
            assert!(hide(&half).pixels().all(|p| p[3] < least || near(p)));
        }
        // A very long picture.
        for (w, h) in [(200_000, 24), (24, 200_000)] {
            let long = RgbaImage::from_fn(w, h, |x, y| if (x + y) % 9 < 4 { Rgba([0, 0, 0, 255]) } else { Rgba([255; 4]) });
            WAYS.iter().for_each(|hide| assert_eq!(hide(&long).dimensions(), (w, h)));
        }
    }
}
