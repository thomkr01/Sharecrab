//! Packs the pixels of a GIF into fewer bytes: a run of them may be written as one that came before and whose colours
//! are nearly the same.

/// How far a pixel may be from its own colour: 3, 4 and 2 times the squares of the steps in red, green and blue.
/// (Text was a third smaller and films by nearly half or more, for about half a dB. With 200 they lost up to 1.5.)
const NEAR: i32 = 140;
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
                let far = 3 * step(0) + 4 * step(1) + 2 * step(2);
                // (What stays as it is isn't a colour.)
                let one_is_clear = clear.is_some_and(|clear| usize::from(clear) == a || usize::from(clear) == b);
                if a == b || far <= NEAR && !one_is_clear {
                    all[a << 8 | b] = if a == b { 0 } else { far };
                }
            }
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

impl Known {
    /// Looks for the longest run that these pixels are near to, and of those for the nearest. The first `long` of them
    /// are those of `run` already.
    fn find(&self, pixels: &[u8], distances: &Distances, now: Best, best: &mut Best) {
        if now.long > best.long || now.long == best.long && now.off < best.off {
            *best = now;
        }
        let Some(pixel) = pixels.get(now.long) else { return };
        let mut run = self.longer[usize::from(now.run)];
        while run != 0 {
            let far = distances.between(*pixel, self.pixel[usize::from(run)]);
            if far != FAR {
                self.find(pixels, distances, Best { run, long: now.long + 1, off: now.off.saturating_add(far), ..now }, best);
            }
            run = self.beside[usize::from(run)];
        }
    }
}

/// The pixels as they stand in the file (LZW), after the size of their smallest code. `table`: the colours, R,G,B.
/// `clear`: the pixel that leaves what is there.
pub fn packed(pixels: &[u8], table: &[u8], clear: Option<u8>) -> Vec<u8> {
    let colours = table.as_chunks::<3>().0;
    let least = (usize::BITS - colours.len().saturating_sub(1).leading_zeros()).clamp(2, 8);
    let distances = Distances::of(colours, clear);
    let mut known = Known { longer: [0; RUNS], beside: [0; RUNS], pixel: [0; RUNS] };
    let (starts_anew, ends) = (1u16 << least, (1u16 << least) + 1);
    let mut to = vec![least as u8];
    let (mut some, mut many) = (0u32, 0);
    let mut put = |code: u16, bits: u32| {
        some |= u32::from(code) << many;
        many += bits;
        while many >= 8 {
            to.push(some as u8);
            some >>= 8;
            many -= 8;
        }
    };
    let (mut next, mut bits) = (usize::from(ends) + 1, least + 1);
    put(starts_anew, bits);
    let mut newest = None;
    let mut rest = pixels;
    while let Some(first) = rest.first() {
        let mut best = Best { run: u16::from(*first), first: *first, long: 1, off: 0 };
        for one in (0..=255).take(colours.len()) {
            let off = distances.between(*first, one);
            if off != FAR {
                known.find(rest, &distances, Best { run: one.into(), first: one, long: 1, off }, &mut best);
            }
        }
        put(best.run, bits);
        rest = &rest[best.long..];
        if let Some(newest) = newest.take() {
            known.pixel[newest] = best.first;
        }
        if rest.is_empty() {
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
    put(0, 7);
    to
}

#[cfg(test)]
mod tests {
    use super::*;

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
                let packed = packed(&pixels, &table, Some(clear));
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
