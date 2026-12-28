//! The writer of JPEG files: one scan with every colour at full resolution, and code tables made for the picture.
//! What the eye hardly sees is stored more coarsely or left out, so a file is smaller at the same look.

use crate::locks::Mutex;
use crate::{codes, cores};

/// The steps that the values of a block are rounded to: brightness, blue, red. Each has the slow changes first, by
/// row. From jpegli (The JPEG XL Project Authors, BSD-3-Clause), with three changes: colour is finer, its rare
/// details have a limit, and the first value is finer still, because plain areas show a wrong colour first.
#[rustfmt::skip]
const STEPS: [[f64; 64]; 3] = [
    [
        1.62, 3.0, 5.08, 4.89, 5.81, 6.03, 6.68, 6.73, 3.0, 3.64, 4.95, 4.7, 5.99, 5.51, 7.0, 7.02,
        5.08, 4.95, 5.15, 5.89, 6.3, 6.79, 6.54, 7.37, 4.89, 4.7, 5.89, 5.88, 7.25, 8.36, 8.32, 8.01,
        5.81, 5.99, 6.3, 7.25, 7.97, 8.56, 9.7, 9.54, 6.03, 5.51, 6.79, 8.36, 8.56, 9.46, 8.86, 10.59,
        6.68, 7.0, 6.54, 8.32, 9.7, 8.86, 9.46, 9.4, 6.73, 7.02, 7.37, 8.01, 9.54, 10.59, 9.4, 7.62,
    ],
    [
        2.58, 7.91, 11.34, 12.97, 13.49, 20.88, 22.48, 24.36, 7.91, 10.83, 10.93, 16.64, 20.15, 20.26, 24.36, 24.36,
        11.34, 10.93, 13.5, 22.17, 24.05, 24.36, 24.36, 24.36, 12.97, 16.64, 22.17, 22.68, 19.54, 24.36, 24.36, 24.36,
        13.49, 20.15, 24.05, 19.54, 23.59, 17.87, 24.29, 24.36, 20.88, 20.26, 24.36, 24.36, 17.87, 24.36, 24.36, 24.36,
        22.48, 24.36, 24.36, 24.36, 24.29, 24.36, 24.36, 24.36, 24.36, 24.36, 24.36, 24.36, 24.36, 24.36, 24.36, 24.36,
    ],
    [
        2.67, 5.48, 8.96, 8.02, 10.39, 10.72, 11.19, 11.55, 5.48, 7.68, 8.55, 8.71, 9.8, 8.54, 8.17, 10.21,
        8.96, 8.55, 8.39, 8.38, 10.69, 8.38, 9.6, 10.57, 8.02, 8.71, 8.38, 8.53, 9.4, 9.69, 9.1, 10.18,
        10.39, 9.8, 10.69, 9.4, 8.25, 11.55, 11.01, 9.81, 10.72, 8.54, 8.38, 9.69, 11.55, 10.48, 12.08, 12.18,
        11.19, 8.17, 9.6, 9.1, 11.01, 12.08, 12.18, 12.18, 11.55, 10.21, 10.57, 10.18, 9.81, 12.18, 12.18, 12.18,
    ],
];

/// The order in which a file has the values of a block.
#[rustfmt::skip]
pub const ORDER: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// The longest side of a JPEG. The format has room for 65535, but many programs open no more than this (libjpeg).
pub const LONGEST: u32 = 65_500;

/// Fewer bytes of pixels than these aren't worth a strip.
const STRIP: usize = 256 << 10;

/// How coarse a quality from 1 to 100 is: 0 is the best, 1 is quality 50. The same scale as in other programs.
fn coarse(quality: u8) -> f64 {
    let q = quality.clamp(1, 100) as f64;
    if q < 50.0 { 50.0 / q } else { 2.0 - q / 50.0 }
}

/// The steps for a quality.
pub fn steps(quality: u8) -> [[u8; 64]; 3] {
    let by = match coarse(quality) {
        0.0 => 0.0,
        coarse => 0.1 + 4.8 * coarse,
    };
    STEPS.map(|part| part.map(|step| (step * by).round().clamp(1.0, 255.0) as u8))
}

/// The file. `rows` of pixels are RGBA, and see-through parts count as solid.
pub fn write(at_once: usize, px: &[u8], (w, h): (u16, u16), quality: u8) -> Vec<u8> {
    // Strips of whole 8 rows are made side by side. Several for each core, because one with much in it takes longer.
    let row = w as usize * 4;
    let rows = if at_once <= 1 { h as usize } else { (h as usize).div_ceil(at_once * 3).max(STRIP.div_ceil(row)) }.next_multiple_of(8);
    let (steps, look) = (steps(quality), Look::new(quality));
    let pixels: Vec<&[u8]> = px.chunks(rows * row).collect();
    let mut strips = cores::each(at_once, &pixels, |px| Strip::new(px, row, &look));
    // The first values are stored as the difference to the block before, and a strip begins at 0.
    let mut before = [0; 3];
    let mut counts = [[0u64; 256]; 4];
    for strip in &mut strips {
        strip.goes_on_after(before);
        before = strip.last;
        counts.iter_mut().flatten().zip(strip.counts.iter().flatten()).for_each(|(all, n)| *all += *n as u64);
    }

    let mut out = Vec::with_capacity(px.len() / 16 + 1024);
    out.extend([0xFF, 0xD8, 0xFF, 0xE0, 0, 16]);
    out.extend(b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0");
    for (n, steps) in (0u8..).zip(&steps) {
        out.extend([0xFF, 0xDB, 0, 67, n]);
        out.extend(ORDER.map(|i| steps[i]));
    }
    let ([h1, h0], [w1, w0]) = (h.to_be_bytes(), w.to_be_bytes());
    out.extend([0xFF, 0xC0, 0, 17, 8, h1, h0, w1, w0, 3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 2]);
    let codes: Codes = std::array::from_fn(|i| {
        let (lengths, symbols) = code_lengths(&counts[i]);
        out.extend([0xFF, 0xC4, 0, 19 + symbols.len() as u8, ((i / 2) << 4 | i % 2) as u8]);
        out.extend(lengths);
        out.extend(&symbols);
        numbered(&lengths, &symbols)
    });
    out.extend([0xFF, 0xDA, 0, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    // Each strip is written from the place in its first byte where the one before it ends. The first one goes right
    // into the file.
    let (mut begins, mut into) = (0, Some(out));
    let work: Vec<_> = strips.into_iter().map(|strip| {
        let out = into.take().unwrap_or_default();
        let bits = BitWriter { out, hold: 0, held: (begins % 8) as u32 };
        begins += strip.bits(&codes);
        Mutex::new(Some((strip, bits)))
    }).collect();
    let written = cores::each(at_once, &work, |work| {
        let (strip, mut bits) = work.lock().ok()?.take()?;
        strip.write(&codes, &mut bits);
        Some(bits)
    });
    let mut written = written.into_iter().flatten();
    let Some(mut all) = written.next() else { return Vec::new() };
    written.for_each(|strip| all.append(strip));
    all.finish()
}

/// The code and its length for each symbol. Tables 0 and 1 are for the first value of a block, 2 and 3 for the rest
/// of it; 1 and 3 are for the colours.
type Codes = [[(u32, u32); 256]; 4];

/// Eight rows of a block.
type Block = [[f32; 8]; 8];

/// What the values of a block are multiplied with, and which are left out.
struct Look {
    steps: [[f32; 64]; 3],
    /// By column, as `transform` leaves them.
    times: [Block; 3],
    /// Fewer steps than these become 0. By column too.
    least: [f32; 64],
}

impl Look {
    fn new(quality: u8) -> Self {
        /// What the short way of the transform leaves to do.
        const LEFT: [f64; 8] = [1.0, 1.387_039_845, 1.306_562_965, 1.175_875_602, 1.0, 0.785_694_958, 0.541_196_1, 0.275_899_379];
        let steps = steps(quality).map(|part| part.map(f32::from));
        // Rounding turns half a step into a whole one. A bit more is asked for, above all of fine detail: such values
        // are seen the least and cost the most. At the best quality nothing is left out.
        let more = (coarse(quality) / 0.06).min(1.0) as f32;
        Look {
            steps,
            times: steps.map(|part| std::array::from_fn(|x| std::array::from_fn(|y| (1.0 / (part[y * 8 + x] as f64 * LEFT[x] * LEFT[y] * 8.0)) as f32))),
            least: std::array::from_fn(|i| 0.5 + more * (0.12 + 0.15 * ((i / 8 + i % 8) as f32 - 5.0) / 9.0)),
        }
    }

    /// The values that are stored, in the order of the file.
    #[inline(always)]
    fn values(&self, block: &Block, part: usize) -> [i16; 64] {
        /// Where each one is, by column.
        const PLACES: [usize; 64] = {
            let (mut places, mut i) = ([0; 64], 0);
            while i < 64 {
                places[i] = ORDER[i] % 8 * 8 + ORDER[i] / 8;
                i += 1;
            }
            places
        };
        let block = transform(&turned(&transform(block)));
        let mut values = [0i16; 64];
        for x in 0..8 {
            for y in 0..8 {
                let (i, steps) = (x * 8 + y, block[x][y] * self.times[part][x][y]);
                let whole = rounded(steps).clamp(-1023, 1023);
                values[i] = if steps.abs() < self.least[i] { 0 } else { whole as i16 };
            }
        }
        values[0] = rounded(block[0][0] * self.times[part][0][0]).clamp(-1024, 1023) as i16;
        PLACES.map(|i| values[i])
    }

    /// The block as a reader shows it.
    #[inline(always)]
    fn back(&self, values: &[i16; 64], part: usize) -> Block {
        /// The height of each wave at each of the eight places.
        const WAVES: Block = {
            // Half the cosine of 0 to 8 sixteenths of half a turn.
            const COS: [f32; 9] = [0.5, 0.490_392_64, 0.461_939_77, 0.415_734_8, 0.353_553_4, 0.277_785_12, 0.191_341_72, 0.097_545_16, 0.0];
            let (mut waves, mut i) = ([[0.0; 8]; 8], 0);
            while i < 64 {
                let turn = (i / 8 * (i % 8 * 2 + 1)) % 32;
                let turn = if turn > 16 { 32 - turn } else { turn };
                waves[i / 8][i % 8] = if i < 8 { COS[4] } else if turn > 8 { -COS[16 - turn] } else { COS[turn] };
                i += 1;
            }
            waves
        };
        let mut block = [[0.0; 8]; 8];
        for (value, place) in values.iter().zip(ORDER) {
            block[place / 8][place % 8] = *value as f32 * self.steps[part][place];
        }
        // Each row is a sum of waves, and then each column.
        let sums = |block: &Block| {
            let mut to = [[0.0; 8]; 8];
            for (to, from) in to.iter_mut().zip(block) {
                for (value, wave) in from.iter().zip(&WAVES) {
                    for x in 0..8 {
                        to[x] += value * wave[x];
                    }
                }
            }
            to
        };
        turned(&sums(&turned(&sums(&block))))
    }
}

/// A strip of the picture, as symbols that wait for their codes.
struct Strip {
    /// For each block and each of its three parts: the symbols, each with 0 to 2 bytes for the bits behind it.
    symbols: Vec<u8>,
    blocks: usize,
    /// How often each symbol of each table comes.
    counts: Box<[[u32; 256]; 4]>,
    /// The first value of each part: in the first block, and in the last.
    first: [i32; 3],
    last: [i32; 3],
}

impl Strip {
    fn new(px: &[u8], row: usize, look: &Look) -> Self {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2.
            return unsafe { Self::new_avx2(px, row, look) };
        }
        Self::new_any(px, row, look)
    }

    /// The same code, built for processors that do eight numbers at a time.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn new_avx2(px: &[u8], row: usize, look: &Look) -> Self {
        Self::new_any(px, row, look)
    }

    #[inline(always)]
    fn new_any(px: &[u8], row: usize, look: &Look) -> Self {
        let (across, down) = (row.div_ceil(32), (px.len() / row).div_ceil(8));
        let mut strip = Strip { symbols: Vec::with_capacity(px.len() / 16), blocks: across * down, counts: Box::new([[0; 256]; 4]), first: [0; 3], last: [0; 3] };
        for n in 0..strip.blocks {
            let pixels = pixels(px, row, n % across, n / across);
            let plain = pixels.iter().flatten().fold(0, |other, p| other | (p ^ pixels[0][0])) == 0;
            let parts = colours(&pixels);
            for part in 0..3 {
                let values = if plain {
                    let mut values = [0; 64];
                    values[0] = rounded(parts[part][0][0] * 64.0 * look.times[part][0][0]).clamp(-1024, 1023) as i16;
                    values
                } else {
                    let mut values = look.values(&parts[part], part);
                    if part == 0 && pixels.iter().flatten().any(|p| *p == WHITE || *p == BLACK) {
                        values = look.values(&beyond(&parts[0], &pixels, &look.back(&values, 0)), 0);
                    }
                    values
                };
                let value = values[0] as i32;
                if n == 0 {
                    strip.first[part] = value;
                }
                strip.add(part, value - strip.last[part], &values);
                strip.last[part] = value;
            }
        }
        strip.symbols.extend([0; 2]); // two bytes are always read
        strip.symbols.shrink_to_fit(); // all strips wait for the last one
        strip
    }

    /// The symbols of one part of a block. `first` stands for the first value.
    #[inline(always)]
    fn add(&mut self, part: usize, first: i32, values: &[i16; 64]) {
        let table = usize::from(part > 0);
        let (mut some, mut at) = ([0u8; 3 * 64 + 8], 0);
        let mut put = |table: usize, zeros: u32, value: i32| {
            let (bits, length) = unsigned(value);
            let symbol = (zeros << 4 | length) as u8;
            self.counts[table][symbol as usize] += 1;
            some[at] = symbol;
            some[at + 1..at + 3].copy_from_slice(&(bits as u16).to_le_bytes());
            at += 1 + length.div_ceil(8) as usize;
        };
        put(table, 0, first);
        let mut left = (1..64).fold(0u64, |left, i| left | u64::from(values[i] != 0) << i);
        let mut last = 0;
        while left != 0 {
            let place = left.trailing_zeros();
            left &= left - 1;
            let mut zeros = place - last - 1;
            while zeros > 15 {
                put(2 + table, 15, 0);
                zeros -= 16;
            }
            put(2 + table, zeros, values[place as usize] as i32);
            last = place;
        }
        if last < 63 {
            put(2 + table, 0, 0);
        }
        self.symbols.extend_from_slice(&some[..at]);
    }

    /// The strip above ends with these values.
    fn goes_on_after(&mut self, before: [i32; 3]) {
        for part in 0..3 {
            let counts = &mut self.counts[usize::from(part > 0)];
            counts[unsigned(self.first[part]).1 as usize] -= 1;
            self.first[part] -= before[part];
            counts[unsigned(self.first[part]).1 as usize] += 1;
        }
    }

    /// How many bits its codes take, with what is behind them.
    fn bits(&self, codes: &Codes) -> u64 {
        let each = self.counts.iter().flatten().zip(codes.iter().flatten()).enumerate();
        each.map(|(n, (count, (_, length)))| *count as u64 * (*length as u64 + (n as u64 & 15))).sum()
    }

    fn write(&self, codes: &Codes, bits: &mut BitWriter) {
        let mut at = 0;
        let mut next = |table: usize| {
            let symbol = self.symbols[at];
            let length = (symbol & 15) as u32;
            let extra = u16::from_le_bytes([self.symbols[at + 1], self.symbols[at + 2]]) as u32;
            at += 1 + length.div_ceil(8) as usize;
            (symbol, codes[table][symbol as usize], extra & ((1 << length) - 1), length)
        };
        for n in 0..self.blocks * 3 {
            let table = usize::from(n % 3 > 0);
            let (_, (mut code, mut code_length), mut extra, mut length) = next(table);
            if n < 3 {
                (extra, length) = unsigned(self.first[n]);
                (code, code_length) = codes[table][length as usize];
            }
            bits.put(code << length | extra, code_length + length);
            let mut place = 1;
            while place < 64 {
                let (symbol, (code, code_length), extra, length) = next(2 + table);
                bits.put(code << length | extra, code_length + length);
                place = if symbol == 0 { 64 } else { place + (symbol >> 4) + 1 };
            }
        }
    }
}

const WHITE: u32 = 0xFFFFFF;
const BLACK: u32 = 0;

/// The pixels of a block, without see-through parts. At the edges the last ones are repeated.
#[inline(always)]
fn pixels(px: &[u8], row: usize, across: usize, down: usize) -> [[u32; 8]; 8] {
    let mut pixels = [[0; 8]; 8];
    for (y, to) in pixels.iter_mut().enumerate() {
        let from = &px[(down * 8 + y).min(px.len() / row - 1) * row..][..row];
        let mut some = [0; 32];
        if let Some(whole) = from.get(across * 32..across * 32 + 32) {
            some.copy_from_slice(whole);
        } else {
            for (x, to) in some.chunks_exact_mut(4).enumerate() {
                to.copy_from_slice(&from[(across * 32 + x * 4).min(row - 4)..][..4]);
            }
        }
        for x in 0..8 {
            to[x] = u32::from_le_bytes([some[x * 4], some[x * 4 + 1], some[x * 4 + 2], 0]);
        }
    }
    pixels
}

/// Brightness, blue and red of a block, each around 0.
#[inline(always)]
fn colours(pixels: &[[u32; 8]; 8]) -> [Block; 3] {
    let mut parts = [[[0.0; 8]; 8]; 3];
    for y in 0..8 {
        for x in 0..8 {
            let p = pixels[y][x];
            let (r, g, b) = ((p & 255) as f32, (p >> 8 & 255) as f32, (p >> 16) as f32);
            parts[0][y][x] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
            parts[1][y][x] = -0.168_735_9 * r - 0.331_264_1 * g + 0.5 * b;
            parts[2][y][x] = 0.5 * r - 0.418_687_6 * g - 0.081_312_4 * b;
        }
    }
    parts
}

/// A block for the second time. What is brighter than white or darker than black is cut off when the picture is shown,
/// so pixels of these colours may be stored as far beyond as rounding took them. That leaves fewer
/// shadows around text on a white page.
#[inline(always)]
fn beyond(from: &Block, pixels: &[[u32; 8]; 8], came_back: &Block) -> Block {
    /// Not further than this.
    const MOST: f32 = 60.0;
    std::array::from_fn(|y| std::array::from_fn(|x| match pixels[y][x] {
        WHITE => came_back[y][x].clamp(from[y][x], from[y][x] + MOST),
        BLACK => came_back[y][x].clamp(from[y][x] - MOST, from[y][x]),
        _ => from[y][x],
    }))
}

/// To the nearest whole number, halves away from 0.
#[inline(always)]
fn rounded(v: f32) -> i32 {
    (v + 0.5f32.copysign(v)) as i32
}

/// Rows become columns.
#[inline(always)]
fn turned(block: &Block) -> Block {
    let mut to = [[0.0; 8]; 8];
    for y in 0..8 {
        for x in 0..8 {
            to[x][y] = block[y][x];
        }
    }
    to
}

/// Each column as a sum of waves (the discrete cosine transform), in the short way of Arai, Agui and Nakajima: what it
/// leaves out is in `Look::times`.
#[inline(always)]
fn transform(b: &Block) -> Block {
    type Row = [f32; 8];
    #[inline(always)]
    fn add(a: Row, b: Row) -> Row {
        std::array::from_fn(|i| a[i] + b[i])
    }
    #[inline(always)]
    fn sub(a: Row, b: Row) -> Row {
        std::array::from_fn(|i| a[i] - b[i])
    }
    #[inline(always)]
    fn times(a: Row, by: f32) -> Row {
        a.map(|v| v * by)
    }
    let sums: [Row; 4] = [add(b[0], b[7]), add(b[1], b[6]), add(b[2], b[5]), add(b[3], b[4])];
    let [d0, d1, d2, d3] = [sub(b[0], b[7]), sub(b[1], b[6]), sub(b[2], b[5]), sub(b[3], b[4])];

    let (outer, inner) = (add(sums[0], sums[3]), add(sums[1], sums[2]));
    let (o, i) = (sub(sums[0], sums[3]), sub(sums[1], sums[2]));
    let mid = times(add(i, o), 0.707_106_77);

    let (low, half, high) = (add(d3, d2), times(add(d2, d1), 0.707_106_77), add(d1, d0));
    let both = times(sub(low, high), 0.382_683_43);
    let (low, high) = (add(times(low, 0.541_196_1), both), add(times(high, 1.306_562_9), both));
    let (up, under) = (add(d0, half), sub(d0, half));
    [add(outer, inner), add(up, high), add(o, mid), sub(under, low), sub(outer, inner), add(under, low), sub(o, mid), sub(up, high)]
}

/// A value as the bits it is stored in, and their number.
#[inline(always)]
fn unsigned(value: i32) -> (u32, u32) {
    let length = 32 - value.unsigned_abs().leading_zeros();
    (if value < 0 { value + (1 << length) - 1 } else { value } as u32, length)
}

struct BitWriter {
    out: Vec<u8>,
    hold: u64,
    held: u32,
}

impl BitWriter {
    /// 32 bits at most.
    #[inline(always)]
    fn put(&mut self, bits: u32, length: u32) {
        self.hold = self.hold << length | bits as u64;
        self.held += length;
        if self.held >= 32 {
            self.held -= 32;
            let ready = (self.hold >> self.held) as u32;
            if ready & 0x8080_8080 & !ready.wrapping_add(0x0101_0101) == 0 {
                self.out.extend(ready.to_be_bytes());
            } else {
                self.bytes(&ready.to_be_bytes());
            }
        }
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.out.push(b);
            if b == 0xFF {
                self.out.push(0);
            }
        }
    }

    /// Writes the bytes that are whole.
    fn flush(&mut self) {
        while self.held >= 8 {
            self.held -= 8;
            self.bytes(&[(self.hold >> self.held) as u8]);
        }
    }

    /// Goes on with what another one wrote, which began at the place in its first byte where this one ends.
    fn append(&mut self, mut other: BitWriter) {
        self.flush();
        other.flush();
        let Some(&first) = other.out.first() else {
            return self.put(other.hold as u32 & ((1 << other.held) - 1), other.held - self.held);
        };
        self.put(first as u32, 8 - self.held);
        self.flush();
        self.out.extend_from_slice(&other.out[if first == 0xFF { 2 } else { 1 }..]);
        (self.hold, self.held) = (other.hold, other.held);
    }

    /// The last byte is filled up with ones.
    fn finish(mut self) -> Vec<u8> {
        let fill = (8 - self.held % 8) % 8;
        self.put((1 << fill) - 1, fill);
        self.flush();
        self.out.extend([0xFF, 0xD9]);
        self.out
    }
}

/// The code of each symbol, and its length.
fn numbered(lengths: &[u8; 16], symbols: &[u8]) -> [(u32, u32); 256] {
    let each = (1u32..).zip(lengths).flat_map(|(length, n)| std::iter::repeat_n(length, *n as usize));
    let (mut codes, mut next, mut before) = ([(0, 0); 256], 0, 0);
    for (length, symbol) in each.zip(symbols) {
        next <<= length - before;
        before = length;
        codes[*symbol as usize] = (next, length);
        next += 1;
    }
    codes
}

/// The best code lengths of up to 16 bits: how many codes have each
/// length, and the symbols from short to long.
fn code_lengths(counts: &[u64; 256]) -> ([u8; 16], Vec<u8>) {
    // A code of ones only is not allowed. The entry that counts nothing gets it, and is left out.
    const ONES: usize = 256;
    let mut single = vec![(0, ONES)];
    single.extend(counts.iter().enumerate().filter(|(_, n)| **n > 0).map(|(s, n)| (*n, s)));
    let mut made = codes::lengths(single, 16);
    made.sort_by_key(|(symbol, long)| (*long, *symbol));
    made.pop(); // ONES: nothing is longer, and it sorts last
    let mut lengths = [0; 16];
    for (_, long) in &made {
        lengths[*long as usize - 1] += 1;
    }
    (lengths, made.iter().map(|(symbol, _)| *symbol as u8).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    /// A picture with hard edges, soft parts and noise; number 0 is white.
    fn picture(w: u32, h: u32, of: u32) -> RgbaImage {
        let mut noise = of;
        RgbaImage::from_fn(w, h, |x, y| {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Rgba(match (of, (x / 9 + y / 13) % 3) {
                (0, _) => [255; 4],
                (_, 0) => [255 * (x % 2) as u8, 0, 255, 255],
                (_, 1) => [(y * 5) as u8, (x * 5) as u8, if y / 8 % 2 == 0 { 0 } else { 255 }, 255],
                _ => (noise | 0xFF).to_be_bytes(),
            })
        })
    }

    fn file(at_once: usize, img: &RgbaImage, quality: u8) -> Vec<u8> {
        write(at_once, img, (img.width() as u16, img.height() as u16), quality)
    }

    fn shown(file: &[u8]) -> RgbaImage {
        image::load_from_memory(file).unwrap().to_rgba8()
    }

    /// The largest difference of a colour, and the mean one.
    fn off(a: &RgbaImage, b: &RgbaImage) -> (u8, f64) {
        assert_eq!(a.dimensions(), b.dimensions());
        let each = || a.iter().zip(b.iter()).map(|(a, b)| a.abs_diff(*b));
        (each().max().unwrap(), each().map(f64::from).sum::<f64>() / a.len() as f64)
    }

    #[test]
    fn every_size_is_whole() {
        for (w, h) in (1..=40).flat_map(|w| (1..=40).map(move |h| (w, h))) {
            let img = picture(w, h, w * 41 + h);
            let best = file(1, &img, 100);
            let (most, mean) = off(&img, &shown(&best));
            assert!(most <= 4 && mean < 0.7, "{w}×{h}: off by {most}, {mean:.2}");
            // Not one bit is missing or left over: the last byte is filled up with ones, and one scan holds it all.
            assert_eq!(best.windows(2).filter(|b| *b == [0xFF, 0xDA]).count(), 1, "{w}×{h}");
            let small = file(1, &img, 1);
            assert!(small.len() < best.len() || w * h < 65, "{w}×{h}");
            assert_eq!(shown(&small).dimensions(), (w, h));
        }
    }

    /// Lower quality never gives a larger file of a real picture, and always one further from it.
    #[test]
    fn quality_goes_in_order() {
        let img = crate::testimage::make();
        let mut before = (usize::MAX, 0.0);
        for quality in [100, 95, 90, 80, 70, 50, 30, 10] {
            let made = file(4, &img, quality);
            let now = (made.len(), off(&img, &shown(&made)).1);
            assert!(now.0 < before.0 && now.1 > before.1, "quality {quality}: {now:?} after {before:?}");
            before = now;
        }
        assert_eq!(steps(100), [[1; 64]; 3]);
    }

    /// The strips of a picture give the same file as the picture in one piece, wherever they end in a byte.
    #[test]
    fn strips_give_the_same_file() {
        for (w, h) in [(1, 1), (640, 8), (640, 104), (701, 1003), (20_000, 41), (3, 40_001)] {
            for (of, quality) in [(0, 90), (1, 1), (2, 50), (3, 90), (4, 100)] {
                let img = picture(w, h, of);
                let whole = file(1, &img, quality);
                assert!((2..=8).all(|cores| file(cores, &img, quality) == whole), "{w}×{h}, picture {of}, quality {quality}");
            }
        }
    }

    /// A processor without AVX2 makes the same file.
    #[test]
    fn every_processor_gives_the_same() {
        for quality in [1, 60, 90, 100] {
            let (img, look) = (picture(333, 95, 7), Look::new(quality));
            let (a, b) = (Strip::new(&img, 333 * 4, &look), Strip::new_any(&img, 333 * 4, &look));
            assert!(a.symbols == b.symbols && a.counts == b.counts && a.first == b.first && a.last == b.last, "quality {quality}");
        }
    }

    /// The hardest blocks there are: values as large as a file can hold, side by side.
    #[test]
    fn black_beside_white() {
        for size in [1, 2, 4, 8] {
            for turn in [false, true] {
                let img = RgbaImage::from_fn(64, 64, |x, y| if (x / size + if turn { y / size } else { 0 }) % 2 == 0 { Rgba([255; 4]) } else { Rgba([0, 0, 0, 255]) });
                for quality in [90, 100] {
                    let (most, _) = off(&img, &shown(&file(1, &img, quality)));
                    assert!(most < 12, "{size} wide, quality {quality}: off by {most}");
                }
            }
        }
    }

    /// Around black text on a white page there is less shadow than the same steps leave without `beyond`.
    #[test]
    fn white_stays_clean_around_text() {
        let page = |white: u8| RgbaImage::from_fn(320, 160, |x, y| if y % 16 > 4 && (x * 7 + y * 3) % 23 < 4 { Rgba([20, 20, 20, 255]) } else { Rgba([white, white, white, 255]) });
        // (One level below white nothing is cut off, so there the step does nothing.)
        let shadow = |white: u8| {
            let img = page(white);
            let back = shown(&file(1, &img, 80));
            img.iter().zip(back.iter()).filter(|(a, _)| **a == white).map(|(a, b)| a.saturating_sub(*b) as u64).sum::<u64>()
        };
        let (with, without) = (shadow(255), shadow(254));
        assert!(with * 10 < without * 9, "{with} against {without}");
    }

    /// Plain areas show a wrong colour first.
    #[test]
    fn plain_colours_stay() {
        for rgb in [[33, 115, 70], [40, 44, 52], [255, 0, 0], [0, 0, 255], [250, 250, 250], [1, 2, 3]] {
            let img = RgbaImage::from_pixel(40, 24, Rgba([rgb[0], rgb[1], rgb[2], 255]));
            let (most, _) = off(&img, &shown(&file(1, &img, 90)));
            assert!(most <= 1, "{rgb:?}: off by {most}");
        }
    }

    #[test]
    fn code_lengths_have_a_limit() {
        // Each count is the sum of the two before it: without the limit, codes of over 40 bits.
        let mut counts = [0u64; 256];
        let (mut a, mut b) = (1, 1);
        for n in &mut counts[..44] {
            *n = a;
            (a, b) = (b, a + b);
        }
        let (lengths, symbols) = code_lengths(&counts);
        assert_eq!(symbols.len(), 44);
        // All codes together leave exactly one free: the one of ones only.
        let used: u32 = lengths.iter().zip(1..).map(|(n, length)| (*n as u32) << (16 - length)).sum();
        assert_eq!(used, (1 << 16) - 1);
    }
}
