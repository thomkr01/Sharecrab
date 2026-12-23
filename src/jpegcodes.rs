//! Code tables made for one JPEG. The encoder writes its single scan with the standard tables.
//! Here the codes in that scan are counted and written again with shorter ones: the picture stays
//! the same bit for bit, and only the two files are held in memory, never the picture's values.

/// Same picture, smaller file. None if the file is not the plain kind the encoder makes: one scan,
/// 8 bits, full colour, no restarts.
pub fn fit(file: &[u8]) -> Option<Vec<u8>> {
    let plain = Plain::read(file)?;
    // Tables 0 and 1 are for the first value of a block, 2 and 3 for the rest of it.
    let mut counts = [[0u64; 256]; 4];
    plain.each_code(|table, symbol, _, _| counts[table][symbol as usize] += 1)?;
    let mut codes = [[(0u32, 0u32); 256]; 4];
    let mut out = Vec::with_capacity(file.len());
    out.extend_from_slice(&file[..plain.tables_at]);
    for (i, counts) in counts.iter().enumerate() {
        let (lengths, symbols) = code_lengths(counts);
        out.extend([0xFF, 0xC4]);
        out.extend((19 + symbols.len() as u16).to_be_bytes());
        out.push(((i / 2) << 4 | i % 2) as u8);
        out.extend(lengths);
        out.extend(&symbols);
        for (code, length, symbol) in numbered(&lengths, &symbols) {
            codes[i][symbol as usize] = (code, length);
        }
    }
    out.extend_from_slice(&file[plain.scan_header_at..plain.scan_at]);
    let mut bits = BitWriter { out, hold: 0, held: 0 };
    plain.each_code(|table, symbol, extra, extra_length| {
        let (code, length) = codes[table][symbol as usize];
        bits.put(code << extra_length | extra, length + extra_length);
    })?;
    Some(bits.finish())
}

/// Where the parts of the file are, and what reading its scan takes.
struct Plain<'a> {
    file: &'a [u8],
    tables_at: usize,
    scan_header_at: usize,
    scan_at: usize,
    tables: [Table; 4],
    /// The table number (0 or 1) of each colour part.
    parts: Vec<usize>,
    /// Groups of one 8×8 block of each part.
    groups: usize,
}

/// Codes of up to this many bits are found in one step. Nearly all are that short.
const SHORT: u32 = 10;

/// What the codes of a table mean.
struct Table {
    /// For each start of a code: its length and symbol. Length 0 is no short code.
    short: [(u8, u8); 1 << SHORT],
    /// The longer codes, from short to long: code, length, symbol.
    long: Vec<(u32, u32, u8)>,
}

impl Table {
    /// Length and symbol of the code that these 16 bits start with.
    #[inline(always)]
    fn find(&self, bits: u32) -> Option<(u32, u8)> {
        match self.short[(bits >> (16 - SHORT)) as usize] {
            (0, _) => self.long.iter().find(|c| bits >> (16 - c.1) == c.0).map(|c| (c.1, c.2)),
            (length, symbol) => Some((length as u32, symbol)),
        }
    }
}

impl<'a> Plain<'a> {
    fn read(file: &'a [u8]) -> Option<Self> {
        let mut tables = [const { Table { short: [(0, 0); 1 << SHORT], long: Vec::new() } }; 4];
        let (mut tables_at, mut groups, mut at) = (None, None, 2);
        loop {
            let size = u16::from_be_bytes([*file.get(at + 2)?, *file.get(at + 3)?]) as usize;
            let body = file.get(at + 4..at + 2 + size)?;
            // The tables stand together, right before the scan.
            if tables_at.is_some() && !matches!(file[at + 1], 0xC4 | 0xDA) {
                return None;
            }
            match file[at + 1] {
                0xC0 => {
                    let [8, h1, h0, w1, w0, _, parts @ ..] = body else { return None };
                    if parts.chunks(3).any(|p| p.get(1) != Some(&0x11)) {
                        return None;
                    }
                    let blocks = |a: &u8, b: &u8| (u16::from_be_bytes([*a, *b]) as usize).div_ceil(8);
                    groups = Some(blocks(h1, h0) * blocks(w1, w0));
                }
                0xC4 => {
                    tables_at.get_or_insert(at);
                    let (&[kind], rest) = body.split_first_chunk()?;
                    let (lengths, symbols) = rest.split_first_chunk::<16>()?;
                    if kind & 0xEE != 0 || lengths.iter().map(|n| *n as usize).sum::<usize>() != symbols.len() {
                        return None;
                    }
                    let table = &mut tables[(kind >> 4) as usize * 2 + (kind & 1) as usize];
                    for (code, length, symbol) in numbered(lengths, symbols) {
                        if length <= SHORT {
                            let from = (code << (SHORT - length)) as usize;
                            table.short.get_mut(from..from + (1 << (SHORT - length)))?.fill((length as u8, symbol));
                        } else {
                            table.long.push((code, length, symbol));
                        }
                    }
                }
                0xDA => {
                    let (&count, rest) = body.split_first()?;
                    let parts = rest.get(..count as usize * 2)?.chunks(2).map(|p| match p[1] {
                        0x00 => Some(0),
                        0x11 => Some(1),
                        _ => None,
                    });
                    return Some(Plain {
                        file,
                        tables_at: tables_at?,
                        scan_header_at: at,
                        scan_at: at + 2 + size,
                        tables,
                        parts: parts.collect::<Option<_>>()?,
                        groups: groups?,
                    });
                }
                0xDB | 0xE0..=0xEF => {}
                _ => return None,
            }
            at += 2 + size;
        }
    }

    /// Calls `f` with each code in the scan: table, symbol, and the bits behind it with their number.
    #[inline(always)]
    fn each_code(&self, mut f: impl FnMut(usize, u8, u32, u32)) -> Option<()> {
        let mut bits = BitReader { file: self.file, at: self.scan_at, hold: 0, held: 0 };
        for _ in 0..self.groups {
            for part in &self.parts {
                let mut code = |table: usize| {
                    let start = bits.peek16();
                    let (length, symbol) = self.tables[table].find(start)?;
                    let extra_length = (symbol & 15) as u32;
                    let extra = bits.take(length, extra_length);
                    f(table, symbol, extra, extra_length);
                    Some(symbol)
                };
                code(*part)?;
                let mut place = 1;
                while place < 64 {
                    match code(2 + part)? {
                        0 => break,
                        symbol => place += (symbol >> 4) + 1,
                    }
                }
            }
        }
        // All of the scan was read, and nothing but the end mark follows.
        ((0..8).contains(&bits.held) && self.file.get(bits.at..) == Some(&[0xFF, 0xD9])).then_some(())
    }
}

/// Reads a scan, in which a 0 follows each byte 0xFF.
struct BitReader<'a> {
    file: &'a [u8],
    at: usize,
    /// The next bits, from the top.
    hold: u64,
    /// Below 0 when the scan ended too early.
    held: i32,
}

impl BitReader<'_> {
    #[inline(always)]
    fn peek16(&mut self) -> u32 {
        if self.held < 32 {
            self.fill();
        }
        (self.hold >> 48) as u32
    }

    /// Skips the code just seen and takes the bits behind it, 32 at most together.
    #[inline(always)]
    fn take(&mut self, skip: u32, length: u32) -> u32 {
        let v = ((self.hold << skip) >> 32) as u32;
        self.hold <<= skip + length;
        self.held -= (skip + length) as i32;
        ((v as u64) >> (32 - length)) as u32
    }

    #[inline(always)]
    fn fill(&mut self) {
        // Most often none of the next 8 bytes is 0xFF: then as many as fit go in at once.
        if let Some(Ok(next)) = self.file.get(self.at..self.at + 8).map(|b| b.try_into().map(u64::from_be_bytes)) {
            if next & 0x8080_8080_8080_8080 & !next.wrapping_add(0x0101_0101_0101_0101) == 0 {
                let bytes = (64 - self.held as usize) / 8;
                self.hold |= next >> (64 - bytes * 8) << (64 - bytes * 8 - self.held as usize);
                self.at += bytes;
                self.held += bytes as i32 * 8;
                return;
            }
        }
        while self.held <= 56 {
            let Some(&byte) = self.file.get(self.at) else { return };
            if byte == 0xFF {
                if self.file.get(self.at + 1) != Some(&0) {
                    return;
                }
                self.at += 1;
            }
            self.at += 1;
            self.hold |= (byte as u64) << (56 - self.held);
            self.held += 8;
        }
    }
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

    /// The last byte is filled up with ones.
    fn finish(mut self) -> Vec<u8> {
        let fill = (8 - self.held % 8) % 8;
        let last = (self.hold << fill | ((1 << fill) - 1)) << (64 - self.held - fill).min(63);
        let count = ((self.held + fill) / 8) as usize;
        self.bytes(&last.to_be_bytes()[..count]);
        self.out.extend([0xFF, 0xD9]);
        self.out
    }
}

/// The codes of a table in order: code, its length, symbol.
fn numbered<'a>(lengths: &'a [u8; 16], symbols: &'a [u8]) -> impl Iterator<Item = (u32, u32, u8)> + 'a {
    let each = (1u32..).zip(lengths).flat_map(|(length, n)| std::iter::repeat_n(length, *n as usize));
    let (mut next, mut before) = (0, 0);
    each.zip(symbols).map(move |(length, symbol)| {
        next <<= length - before;
        before = length;
        next += 1;
        (next - 1, length, *symbol)
    })
}

/// The best code lengths of up to 16 bits (the package-merge way): how many codes have each
/// length, and the symbols from short to long.
fn code_lengths(counts: &[u64; 256]) -> ([u8; 16], Vec<u8>) {
    // A code of ones only is not allowed. The entry that counts nothing gets it, and is left out.
    const ONES: usize = 256;
    let mut single: Vec<(u64, Vec<usize>)> = vec![(0, vec![ONES])];
    single.extend(counts.iter().enumerate().filter(|(_, n)| **n > 0).map(|(s, n)| (*n, vec![s])));
    if single.len() == 1 {
        single.push((1, vec![0])); // not every reader takes an empty table
    }
    single.sort_by_key(|p| p.0);
    let mut packs = single.clone();
    for _ in 1..16 {
        let pairs = packs.chunks_exact(2).map(|p| (p[0].0 + p[1].0, [&p[0].1[..], &p[1].1[..]].concat()));
        packs = single.iter().cloned().chain(pairs).collect();
        packs.sort_by_key(|p| p.0);
    }
    let mut length = [0usize; 257];
    for symbol in packs.iter().take(2 * single.len() - 2).flat_map(|p| &p.1) {
        length[*symbol] += 1;
    }
    let mut symbols: Vec<usize> = single.iter().map(|p| p.1[0]).collect();
    symbols.sort_by_key(|s| (length[*s], *s));
    symbols.pop(); // ONES: nothing is longer, and it sorts last
    let mut lengths = [0; 16];
    for s in &symbols {
        lengths[length[*s] - 1] += 1;
    }
    (lengths, symbols.iter().map(|s| *s as u8).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture with hard edges, soft parts and noise, as the encoder writes it.
    fn encoded(w: u16, h: u16, quality: u8) -> Vec<u8> {
        let mut noise = 1u32;
        let rgb: Vec<u8> = (0..w as u32 * h as u32)
            .flat_map(|i| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let (x, y) = (i % w as u32, i / w as u32);
                match (x / 9 + y / 13) % 3 {
                    0 => [255 * (x % 2) as u8, 0, 255],
                    1 => [(x * 5) as u8, (y * 5) as u8, 90],
                    _ => [(noise >> 24) as u8, (noise >> 16) as u8, (noise >> 8) as u8],
                }
            })
            .collect();
        let mut file = Vec::new();
        let mut enc = jpeg_encoder::Encoder::new(&mut file, quality);
        enc.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
        enc.encode(&rgb, w, h, jpeg_encoder::ColorType::Rgb).unwrap();
        file
    }

    fn pixels(file: &[u8]) -> image::RgbImage {
        image::load_from_memory(file).unwrap().to_rgb8()
    }

    #[test]
    fn the_picture_stays_the_same_at_every_size() {
        for (w, h) in (1..=40).flat_map(|w| (1..=40).map(move |h| (w, h))) {
            for quality in [1, 90, 100] {
                let file = encoded(w, h, quality);
                let small = fit(&file).unwrap();
                assert!(small.len() < file.len(), "{w}×{h}, quality {quality}");
                assert!(pixels(&small) == pixels(&file), "{w}×{h}, quality {quality}");
                let scans = small.windows(2).filter(|b| *b == [0xFF, 0xDA]).count();
                assert_eq!(scans, 1, "{w}×{h}, quality {quality}");
            }
        }
    }

    /// Each case gives a file or None, never a crash, and a file that was cut off gives None.
    #[test]
    fn damaged_files() {
        let file = encoded(24, 17, 90);
        assert!((0..file.len()).all(|n| fit(&file[..n]).is_none()));
        for i in 0..file.len() {
            for v in [0, 1, 0x7F, 0xFF, file[i] ^ 0x10] {
                let mut bad = file.clone();
                bad[i] = v;
                fit(&bad);
            }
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
        assert_eq!(code_lengths(&[0; 256]).1, [0]);
    }
}
