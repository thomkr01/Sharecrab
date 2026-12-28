//! Packs the pixels of a GIF into fewer bytes: a run of them may be written as one that came before and whose colours
//! are nearly the same.

/// How far a pixel may be from its own colour: 3, 4 and 2 times the squares of the steps in red, green and blue.
/// (Text was a third smaller and films by nearly half or more, for about half a dB. With 200 they lost up to 1.5.)
const NEAR: i32 = 140;
/// The colours of a film can be so far apart that none is near to another. Then the nearest one is near enough, if it's
/// no farther than this.
const FARTHEST: i32 = 1000;
/// Not near enough.
const FAR: i32 = i32::MAX;
/// So many runs are known at once.
const RUNS: usize = 4096;

/// The runs that both sides know: each is a shorter one and the pixel after it.
struct Known {
    /// The first run that goes on from this one, and the next that does so from the same.
    longer: [u16; RUNS],
    beside: [u16; RUNS],
    pixel: [u8; RUNS],
}

/// How far each colour is from each other one.
struct Distances(Vec<i32>);

impl Distances {
    fn of(colours: &[[u8; 3]], clear: Option<u8>) -> Distances {
        let mut all = vec![FAR; 256 * 256];
        for (a, x) in colours.iter().enumerate() {
            for (b, y) in colours.iter().enumerate() {
                let step = |k: usize| (i32::from(x[k]) - i32::from(y[k])).pow(2);
                // (What stays as it is isn't a colour.)
                let one_is_clear = clear.is_some_and(|clear| usize::from(clear) == a || usize::from(clear) == b);
                if a != b && !one_is_clear {
                    all[a << 8 | b] = 3 * step(0) + 4 * step(1) + 2 * step(2);
                }
            }
            let from_here = &mut all[a << 8..][..256];
            // (With fewer colours than there is room for, each of them is exact. And each has its own limit: beside a few
            // strong ones, those of a dark picture lie close together.)
            let limit = if colours.len() < 256 { NEAR } else { from_here.iter().min().map_or(NEAR, |far| (*far).clamp(NEAR, FARTHEST)) };
            from_here.iter_mut().filter(|far| **far > limit).for_each(|far| *far = FAR);
            from_here[a] = 0;
        }
        Distances(all)
    }

    fn between(&self, a: u8, b: u8) -> i32 {
        self.0[usize::from(a) << 8 | usize::from(b)]
    }
}

/// The best run so far: its number, how many pixels it stands for, and how far those are off.
#[derive(Clone, Copy)]
struct Best {
    run: u16,
    /// Its first pixel.
    first: u8,
    long: usize,
    off: i32,
}

/// The pixels that are still to be written.
#[derive(Clone, Copy)]
struct Pixels<'a> {
    pixels: &'a [u8],
    left_out: &'a [u8],
    clear: Option<u8>,
}

/// One of them. `stays`: with just its own colour.
struct Pixel {
    pixel: u8,
    stays: bool,
}

impl<'a> Pixels<'a> {
    fn first(&self, after: usize) -> Option<Pixel> {
        let pixel = *self.pixels.get(after)?;
        Some(Pixel { pixel, stays: self.clear == Some(self.left_out[after]) })
    }

    fn after(self, by: usize) -> Pixels<'a> {
        Pixels { pixels: &self.pixels[by..], left_out: &self.left_out[by..], ..self }
    }
}

impl Pixel {
    /// How far it is from this one, or `FAR`.
    fn to(&self, other: u8, distances: &Distances) -> i32 {
        if self.stays && self.pixel != other { FAR } else { distances.between(self.pixel, other) }
    }
}

impl Known {
    /// Looks for the longest run that these pixels are near to, and of those for the nearest. The first `long` of them
    /// are those of `run` already.
    fn find(&self, pixels: Pixels, distances: &Distances, now: Best, best: &mut Best) {
        if now.long > best.long || now.long == best.long && now.off < best.off {
            *best = now;
        }
        let Some(pixel) = pixels.first(now.long) else { return };
        let mut run = self.longer[usize::from(now.run)];
        while run != 0 {
            let far = pixel.to(self.pixel[usize::from(run)], distances);
            if far != FAR {
                self.find(pixels, distances, Best { run, long: now.long + 1, off: now.off.saturating_add(far), ..now }, best);
            }
            run = self.beside[usize::from(run)];
        }
    }
}

/// The pixels as they stand in the file (LZW), after the size of their smallest code. `table`: the colours, R,G,B.
/// `clear`: the pixel that leaves what is there. Where `left_out` has that one and `pixels` doesn't, the pixel didn't
/// change: it's written with just its own colour, else it would flicker. None: it would take `most` bytes or more.
pub fn packed(pixels: &[u8], left_out: &[u8], table: &[u8], clear: Option<u8>, most: usize) -> Option<Vec<u8>> {
    let colours = table.as_chunks::<3>().0;
    let least = (usize::BITS - colours.len().saturating_sub(1).leading_zeros()).clamp(2, 8);
    let distances = Distances::of(colours, clear);
    let mut known = Known { longer: [0; RUNS], beside: [0; RUNS], pixel: [0; RUNS] };
    let (starts_anew, ends) = (1u16 << least, (1u16 << least) + 1);
    let mut to = vec![least as u8];
    let (mut some, mut many) = (0u32, 0);
    // (It tells if there is room for more.)
    let mut put = |code: u16, bits: u32| {
        some |= u32::from(code) << many;
        many += bits;
        while many >= 8 {
            to.push(some as u8);
            some >>= 8;
            many -= 8;
        }
        to.len() < most
    };
    let (mut next, mut bits) = (usize::from(ends) + 1, least + 1);
    put(starts_anew, bits);
    let mut newest = None;
    let mut rest = Pixels { pixels, left_out, clear };
    while let Some(first) = rest.first(0) {
        let mut best = Best { run: u16::from(first.pixel), first: first.pixel, long: 1, off: 0 };
        for one in (0..=255).take(colours.len()) {
            let off = first.to(one, &distances);
            if off != FAR {
                known.find(rest, &distances, Best { run: one.into(), first: one, long: 1, off }, &mut best);
            }
        }
        if !put(best.run, bits) {
            return None;
        }
        rest = rest.after(best.long);
        if let Some(newest) = newest.take() {
            known.pixel[newest] = best.first;
        }
        if rest.pixels.is_empty() {
            // (The reader's runs have grown by one until the end is read.)
            bits += u32::from(next == 1 << bits && next < RUNS);
            break;
        }
        if next == RUNS {
            put(starts_anew, bits);
            known.longer.fill(0);
            (next, bits) = (usize::from(ends) + 1, least + 1);
            continue;
        }
        // The reader knows this run and the first pixel of the next one, which may be another than here. Until that is
        // found it can only be the next one itself, and begins as this one does.
        known.pixel[next] = best.first;
        newest = Some(next);
        known.beside[next] = std::mem::replace(&mut known.longer[usize::from(best.run)], next as u16);
        if next == 1 << bits {
            bits += 1;
        }
        next += 1;
    }
    put(ends, bits);
    put(0, 7).then_some(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A film's colours can be far apart: some are near to each other all the same. Those of a few are exact.
    #[test]
    fn a_film_has_near_colours_too() {
        let grid = |step: usize, many: usize| (0..many).map(|n| [n % 8, n / 8 % 8, n / 64].map(|at| (at * step) as u8)).collect::<Vec<_>>();
        let near = |step, many: usize| {
            let distances = Distances::of(&grid(step, many), Some((many - 1) as u8));
            (0..255).filter(|a| (0..=255).any(|b| b != *a && distances.between(*a, b) != FAR)).count()
        };
        assert!(near(12, 256) >= 128, "{}", near(12, 256));
        assert_eq!(near(12, 200), 0, "each is exact");
        assert_eq!(near(30, 256), 0, "too far");
        // Dark ones that lie close together beside others that don't.
        let mixed: Vec<[u8; 3]> = (0..256).map(|n| if n < 100 { [n as u8; 3] } else { [(n % 13 * 18) as u8, (n / 13 * 12) as u8, 255] }).collect();
        let distances = Distances::of(&mixed, Some(255));
        assert!((0..100u8).all(|a| (0..100).all(|b| distances.between(a, b) == FAR || distances.between(a, b) <= NEAR)));
    }

    /// Another reader gets each pixel near to what it was, and what stays as it is stays.
    #[test]
    fn pixels_stay_near() {
        let mut seed = 3u32;
        for colours in [2usize, 3, 5, 40, 200, 256] {
            let table: Vec<u8> = (0..colours).flat_map(|n| [(n * 3) as u8, (n / 9 * 20) as u8, (n * 7) as u8]).collect();
            let clear = (colours - 1) as u8;
            for alike in [1, 3, 40] {
                let pixels: Vec<u8> = (0..90_000)
                    .map(|n| {
                        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        if n / 300 % 3 == 0 { clear } else { ((n / alike + (seed >> 29) as usize) % colours) as u8 }
                    })
                    .collect();
                let packed = packed(&pixels, &pixels, &table, Some(clear), usize::MAX).unwrap();
                assert!([packed.len() / 3, packed.len()].iter().all(|most| super::packed(&pixels, &pixels, &table, Some(clear), *most).is_none()));
                let mut file = Vec::new();
                let mut gif = gif::Encoder::new(&mut file, 100, 900, &table).unwrap();
                gif.write_lzw_pre_encoded_frame(&gif::Frame { width: 100, height: 900, buffer: packed.into(), ..Default::default() }).unwrap();
                drop(gif);
                let mut gif = gif::DecodeOptions::new();
                gif.set_color_output(gif::ColorOutput::Indexed);
                let back = gif.read_info(&file[..]).unwrap().read_next_frame().unwrap().unwrap().buffer.to_vec();
                assert_eq!(back.len(), pixels.len());
                let distances = Distances::of(table.as_chunks().0, Some(clear));
                assert!(pixels.iter().zip(&back).all(|(a, b)| distances.between(*a, *b) <= NEAR), "{colours} colours, {alike} alike");
            }
        }
    }
}
