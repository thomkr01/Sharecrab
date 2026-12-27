//! Writes a lossless WebP on all cores. Each pixel is stored as the difference to the one above it, with codes made
//! for the picture. The pixels are cut into parts, which are written side by side and joined bit by bit. The number of
//! cores changes nothing in the file.

use crate::{codes, cores};

/// The longest side that every reader takes. (One more could be written, but not all can read that.)
const LONGEST: u32 = (1 << 14) - 1;

/// Fewer pixels than these aren't worth a part.
const PART: usize = 1 << 16;

/// Symbols of the first table: the values of green, and behind them how often a pixel comes again.
const GREEN: usize = 256 + 24;

/// A picture as a WebP file. `kind`: 3 bytes for each pixel (RGB), or 4 (RGBA).
pub fn file(at_once: usize, px: &[u8], kind: usize, size: (u32, u32)) -> Result<Vec<u8>, String> {
    let picture = chunk(at_once, px, kind, size)?;
    let mut file = b"RIFF".to_vec();
    file.reserve(picture.len() + 8);
    file.extend((picture.len() as u32 + 4).to_le_bytes());
    file.extend(b"WEBP");
    file.extend(picture);
    Ok(file)
}

/// Only the part of the file that holds the picture, as an animation needs it too.
pub fn chunk(at_once: usize, px: &[u8], kind: usize, (w, h): (u32, u32)) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 || w > LONGEST || h > LONGEST {
        return Err(format!("a WebP holds at most {LONGEST}×{LONGEST} pixels, this picture has {w}×{h}"));
    }
    let pixels = if kind == 3 { stored::<3>(at_once, px, w as usize) } else { stored::<4>(at_once, px, w as usize) };
    // A part ends where the next pixel is another one: what comes again stays together.
    let part = pixels.len().div_ceil(if at_once <= 1 { 1 } else { at_once * 3 }).max(PART);
    let mut parts = Vec::new();
    let mut rest = &pixels[..];
    while !rest.is_empty() {
        let end = (part..rest.len()).find(|i| rest[*i] != rest[i - 1]).unwrap_or(rest.len());
        let (one, after) = rest.split_at(end);
        parts.push(one);
        rest = after;
    }
    let counted = cores::each(at_once, &parts, |part| Counts::of(part));
    let mut all = Counts::default();
    for part in &counted {
        all.add(part);
    }

    let mut bits = Bits { out: b"VP8L\0\0\0\0".to_vec(), ..Default::default() };
    bits.put(0x2F, 8);
    bits.put(u64::from(w - 1), 14);
    bits.put(u64::from(h - 1), 14);
    bits.put(u64::from(kind == 4), 1);
    bits.put(0, 3);
    // Green is taken from red and blue.
    bits.put(0b101, 3);
    // Each pixel is the difference to the one above: a table for blocks of any size with one value only.
    bits.put(0b11_1001, 6);
    bits.put(0, 1);
    bits.only(2);
    (0..4).for_each(|_| bits.only(0));
    // Nothing else is changed, no colours are remembered, and one set of tables is for all.
    bits.put(0, 3);
    let green = bits.table(&all.green);
    let red = bits.table(&all.red);
    let blue = bits.table(&all.blue);
    let alpha = bits.table(&all.alpha);
    // (What comes again is always the pixel to the left.)
    bits.only(1);
    let tables = Tables { green, red, blue, alpha };

    // Each part is written from the place in its first byte where the one before it ends.
    let mut begins = bits.held as u64;
    let work: Vec<_> = parts.iter().zip(&counted).map(|(part, counts)| {
        let held = (begins % 8) as u32;
        begins += tables.bits(counts);
        (*part, held, tables.bits(counts))
    }).collect();
    bits.flush();
    if at_once <= 1 {
        work.iter().for_each(|(part, ..)| tables.write(part, &mut bits));
        bits.flush();
        bits.end();
    } else {
        let written = cores::each(at_once, &work, |(part, held, long)| {
            let mut bits = Bits { out: Vec::with_capacity(*long as usize / 8 + 16), hold: 0, held: *held };
            tables.write(part, &mut bits);
            bits.end();
            bits.out
        });
        // (The bits of the one before are in the first byte.)
        bits.end();
        for (part, (_, held, _)) in written.iter().zip(&work) {
            let mut part = &part[..];
            if let (1.., Some(last), Some((first, after))) = (*held, bits.out.last_mut(), part.split_first()) {
                *last |= first;
                part = after;
            }
            bits.out.extend_from_slice(part);
        }
    }
    let mut out = bits.out;
    let long = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&long.to_le_bytes());
    if out.len() % 2 == 1 {
        out.push(0);
    }
    Ok(out)
}

/// The pixels as they are stored: red and blue without green, and all without the pixel above. The first row has none
/// above it: there it is the one to the left, and before the first pixel solid black. Each is one number, so that the
/// processor does several in one step.
fn stored<const KIND: usize>(at_once: usize, px: &[u8], w: usize) -> Vec<u32> {
    let px = px.as_chunks::<KIND>().0;
    // (Without a fourth byte it is the same everywhere: the difference is 0.)
    let number = |p: &[u8; KIND]| u32::from_le_bytes(std::array::from_fn(|c| if c < KIND { p[c] } else { 0 }));
    let less = |p: u32, before: u32| {
        let p = minus(p, before);
        minus(p, (p >> 8 & 0xFF) * 0x1_0001)
    };
    let mut out = vec![0; px.len()];
    cores::rows_on(at_once, &mut out, w, |first, rows| {
        for (y, to) in (first..).zip(rows.chunks_exact_mut(w)) {
            let row = &px[y * w..][..w];
            if y == 0 {
                let mut before = if KIND == 4 { 0xFF00_0000 } else { 0 };
                for (to, p) in to.iter_mut().zip(row) {
                    *to = less(number(p), before);
                    before = number(p);
                }
            } else {
                for ((to, p), above) in to.iter_mut().zip(row).zip(&px[(y - 1) * w..][..w]) {
                    *to = less(number(p), number(above));
                }
            }
        }
    });
    out
}

/// Each of the four bytes minus the one in the same place, with no loan from its neighbour.
#[inline(always)]
fn minus(a: u32, b: u32) -> u32 {
    const TOP: u32 = 0x8080_8080;
    (a | TOP).wrapping_sub(b & !TOP) ^ ((a ^ !b) & TOP)
}

/// Calls `f` with each pixel and how often it comes again right behind itself.
#[inline(always)]
fn each_run(pixels: &[u32], mut f: impl FnMut([u8; 4], usize)) {
    let mut at = 0;
    while let Some(&p) = pixels.get(at) {
        at += 1;
        let mut again = 0;
        if pixels.get(at) == Some(&p) {
            let rest = &pixels[at..pixels.len().min(at + 4096)];
            // (Eight at a time, and then the last ones.)
            again = 8 * rest.as_chunks::<8>().0.iter().take_while(|some| some.iter().fold(0, |all, next| all | (next ^ p)) == 0).count();
            again += rest[again..].iter().take_while(|next| **next == p).count();
        }
        f(p.to_le_bytes(), again);
        at += again;
    }
}

/// The symbol for "it comes again so often", and the bits behind it with their number.
#[inline(always)]
fn again(times: usize) -> (usize, u64, u32) {
    if times <= 4 {
        return (255 + times, 0, 0);
    }
    let long = times - 1;
    let top = long.ilog2();
    let extra = top - 1;
    (256 + 2 * top as usize + (long >> extra & 1), long as u64 & ((1 << extra) - 1), extra)
}

/// How often each value comes.
struct Counts {
    green: [u64; GREEN],
    red: [u64; 256],
    blue: [u64; 256],
    alpha: [u64; 256],
}

impl Default for Counts {
    fn default() -> Self {
        Counts { green: [0; GREEN], red: [0; 256], blue: [0; 256], alpha: [0; 256] }
    }
}

impl Counts {
    fn of(pixels: &[u32]) -> Counts {
        let mut n = Counts::default();
        each_run(pixels, |[r, g, b, a], times| {
            n.green[g as usize] += 1;
            n.red[r as usize] += 1;
            n.blue[b as usize] += 1;
            n.alpha[a as usize] += 1;
            if times > 0 {
                n.green[again(times).0] += 1;
            }
        });
        n
    }

    fn add(&mut self, other: &Counts) {
        let add = |to: &mut [u64], from: &[u64]| to.iter_mut().zip(from).for_each(|(to, n)| *to += n);
        add(&mut self.green, &other.green);
        add(&mut self.red, &other.red);
        add(&mut self.blue, &other.blue);
        add(&mut self.alpha, &other.alpha);
    }
}

/// Each symbol's code, with its first bit lowest, and how long it is.
type Table = Vec<(u16, u8)>;

struct Tables {
    green: Table,
    red: Table,
    blue: Table,
    alpha: Table,
}

impl Tables {
    /// How many bits these pixels take.
    fn bits(&self, n: &Counts) -> u64 {
        let all = |counts: &[u64], table: &Table| counts.iter().zip(table).map(|(n, (_, long))| n * u64::from(*long)).sum::<u64>();
        // (From the fifth symbol on, there are more bits behind each two of them.)
        let behind: u64 = n.green[260..].iter().zip(2u64..).map(|(n, s)| n * (s / 2)).sum();
        all(&n.green, &self.green) + all(&n.red, &self.red) + all(&n.blue, &self.blue) + all(&n.alpha, &self.alpha) + behind
    }

    fn write(&self, pixels: &[u32], bits: &mut Bits) {
        // (Tables of a fixed size: nothing to check for each pixel.)
        let fixed = |table: &Table| -> [(u16, u8); 256] { std::array::from_fn(|n| table[n]) };
        let (green, red, blue, alpha) = (fixed(&self.green), fixed(&self.red), fixed(&self.blue), fixed(&self.alpha));
        each_run(pixels, |[r, g, b, a], times| {
            let (mut code, mut long) = (0, 0);
            for (part, n) in [green[g as usize], red[r as usize], blue[b as usize], alpha[a as usize]] {
                code |= u64::from(part) << long;
                long += u32::from(n);
            }
            bits.put(code, long);
            if times > 0 {
                let (symbol, behind, extra) = again(times);
                let (code, long) = self.green[symbol];
                bits.put(u64::from(code) | behind << long, u32::from(long) + extra);
            }
        });
    }
}

/// Bits in a row, from the lowest one of each byte.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    hold: u64,
    /// Below 64.
    held: u32,
}

impl Bits {
    /// 60 bits at most.
    #[inline(always)]
    fn put(&mut self, bits: u64, long: u32) {
        self.hold |= bits << self.held;
        self.held += long;
        if self.held >= 64 {
            self.out.extend_from_slice(&self.hold.to_le_bytes());
            self.held -= 64;
            // (It was more than 3 before: with less, 60 bits don't fill it.)
            self.hold = bits >> (long - self.held);
        }
    }

    /// Writes the bytes that are whole.
    fn flush(&mut self) {
        while self.held >= 8 {
            self.out.push(self.hold as u8);
            self.hold >>= 8;
            self.held -= 8;
        }
    }

    /// Writes all, the last byte filled up with zeros.
    fn end(&mut self) {
        self.flush();
        if self.held > 0 {
            self.out.push(self.hold as u8);
            (self.hold, self.held) = (0, 0);
        }
    }

    /// A table with this symbol only. It takes no bits where it is used.
    fn only(&mut self, symbol: usize) {
        self.put(1, 2);
        if symbol <= 1 {
            self.put((symbol as u64) << 1, 2);
        } else {
            self.put(1 | (symbol as u64) << 1, 9);
        }
    }

    /// Writes the best table for what comes so often, and gives its codes.
    fn table(&mut self, counts: &[u64]) -> Table {
        let some: Vec<(u64, usize)> = counts.iter().enumerate().filter(|(_, n)| **n > 0).map(|(s, n)| (*n, s)).collect();
        if let [] | [_] = some[..] {
            // (A pixel comes before it comes again, so this is a value.)
            self.only(some.first().map_or(0, |s| s.1));
            return vec![(0, 0); counts.len()];
        }
        let codes = numbered(some, 15, counts.len());
        // The lengths are written with codes too, whose lengths come first, in this order.
        const ORDER: [usize; 19] = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let mut used = [0u64; 19];
        codes.iter().for_each(|(_, long)| used[*long as usize] += 1);
        let some: Vec<(u64, usize)> = used.iter().enumerate().filter(|(_, n)| **n > 0).map(|(s, n)| (*n, s)).collect();
        let alone = if let [(_, only)] = some[..] { Some(only) } else { None };
        let of_lengths = if alone.is_some() { vec![(0, 0); 19] } else { numbered(some, 7, 19) };
        self.put(0, 1);
        self.put(19 - 4, 4);
        for s in ORDER {
            self.put(if alone == Some(s) { 1 } else { u64::from(of_lengths[s].1) }, 3);
        }
        self.put(0, 1);
        for (_, long) in &codes {
            let (code, long) = of_lengths[*long as usize];
            self.put(u64::from(code), u32::from(long));
        }
        codes
    }
}

/// The codes for these symbols, of so many: short ones first, and those of one length in the order of the symbols.
fn numbered(some: Vec<(u64, usize)>, limit: usize, all: usize) -> Table {
    let mut lengths = codes::lengths(some, limit);
    lengths.sort_by_key(|(symbol, long)| (*long, *symbol));
    let (mut table, mut next, mut before) = (vec![(0, 0); all], 0u16, 0);
    for (symbol, long) in lengths {
        next <<= long - before;
        before = long;
        table[symbol] = (next.reverse_bits() >> (16 - long), long);
        next = next.wrapping_add(1);
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, of: u32) -> Vec<u8> {
        let mut noise = of + 1;
        (0..w * h).flat_map(|i| {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let (x, y) = (i % w, i / w);
            match (of, (x / 90 + y / 30) % 4) {
                (0, _) => [255; 4],
                (1, _) => noise.to_be_bytes(),
                (_, 0) => [30, 40, 50, 255],
                (_, 1) => [(x / 3) as u8, (y * 2) as u8, 90, 255],
                (_, 2) => [(noise >> 28) as u8, 7, (noise >> 24) as u8, 200],
                _ => [255 * (x % 7 / 6) as u8, 0, 0, 255],
            }
        }).collect()
    }

    /// The reader gives back each pixel, any number of cores makes the same file, and it is as small as the one from
    /// the library (a few bytes aside: the tables can be written a little longer).
    #[test]
    fn every_pixel_comes_back_from_any_number_of_cores() {
        for (w, h) in [(1, 1), (2, 1), (1, 7), (5, 3), (16_383, 2), (3, 16_383), (333, 95), (701, 503)] {
            for of in 0..4 {
                let rgba = picture(w, h, of);
                let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
                for (px, kind, colours) in [(&rgba, 4, image::ExtendedColorType::Rgba8), (&rgb, 3, image::ExtendedColorType::Rgb8)] {
                    let what = format!("{w} x {h}, picture {of}, {kind} bytes");
                    let made = file(1, px, kind, (w, h)).unwrap();
                    let back = image::load_from_memory_with_format(&made, image::ImageFormat::WebP).unwrap_or_else(|why| panic!("{what}: {why}"));
                    assert!(back.color().bytes_per_pixel() as usize == kind && back.as_bytes() == &px[..], "{what}");
                    for at_once in [2, 3, 8] {
                        assert!(file(at_once, px, kind, (w, h)).unwrap() == made, "{what}, {at_once} cores");
                    }
                    let mut library = Vec::new();
                    image::codecs::webp::WebPEncoder::new_lossless(&mut library).encode(px, w, h, colours).unwrap();
                    assert!(made.len() <= library.len() + 8, "{what}: {} and {} bytes", made.len(), library.len());
                }
            }
        }
        for size in [(0, 5), (5, 0), (16_384, 1), (1, 16_384)] {
            assert!(file(4, &vec![0; 16_384 * 4], 4, size).is_err());
        }
    }

    /// Each value comes once, so all codes of a table have the same length.
    #[test]
    fn a_table_with_one_length() {
        let mut alpha = 255u8;
        let px: Vec<u8> = (0..=255).flat_map(|n| {
            alpha = alpha.wrapping_add(n);
            [1, 2, 3, alpha]
        }).collect();
        let made = file(1, &px, 4, (256, 1)).unwrap();
        assert!(image::load_from_memory(&made).unwrap().as_bytes() == &px[..]);
    }

    /// Each number of times it comes again has its symbol, as far as one can say.
    #[test]
    fn pixels_that_come_again() {
        for times in [1, 2, 3, 4, 5, 6, 7, 8, 9, 63, 64, 65, 4095, 4096, 4097, 4098, 9000] {
            let px: Vec<u8> = [[9, 8, 7, 6]].into_iter().chain(std::iter::repeat_n([1, 2, 3, 4], times)).chain([[9; 4]]).flatten().collect();
            let made = file(1, &px, 4, (times as u32 + 2, 1)).unwrap();
            assert!(image::load_from_memory(&made).unwrap().as_bytes() == &px[..], "{times} times");
        }
    }
}
