//! Packs the rows of a PNG in the shortest time (deflate). Rows are mostly zeros, as they hold what differs from the
//! pixels beside: runs of zeros are looked for, and at some places the bytes that were there last with the same start,
//! as for a letter that comes again. Each part gets codes of its own for all other values.

/// So many bytes share their codes.
const PART: usize = 128 << 10;

/// The codes for a run's length: the shortest run of each, and how many bits say how much longer it is.
const LONG: [(u16, u8); 29] = [
    (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), (10, 0), (11, 1), (13, 1), (15, 1), (17, 1), (19, 2), (23, 2), (27, 2),
    (31, 2), (35, 3), (43, 3), (51, 3), (59, 3), (67, 4), (83, 4), (99, 4), (115, 4), (131, 5), (163, 5), (195, 5), (227, 5), (258, 0),
];
/// The longest run that has a code.
const LONGEST: usize = 258;
/// Which code each length has.
static CODE_OF: [u8; LONGEST + 1] = {
    let (mut of, mut code) = ([0; LONGEST + 1], 0);
    while code < LONG.len() {
        let mut long = LONG[code].0 as usize;
        while long <= LONGEST {
            of[long] = code as u8;
            long += 1;
        }
        code += 1;
    }
    of
};
/// The code that ends a part. Those of the lengths come after it.
const END: usize = 256;
const CODES: usize = END + 1 + LONG.len();

/// The codes for how far back a run begins: the nearest place of each, and how many bits say how much further it is.
const FAR: [(u16, u8); 30] = {
    let (mut far, mut code) = ([(1, 0); 30], 1);
    while code < 30 {
        let before: (u16, u8) = far[code - 1];
        far[code] = (before.0 + (1 << before.1), if code < 4 { 0 } else { (code / 2 - 1) as u8 });
        code += 1;
    }
    far
};
/// The furthest that a run begins.
const FURTHEST: usize = 32 << 10;
/// So many places are remembered, each by a number made of its first eight bytes.
const PLACES: usize = 1 << 12;
/// Fewer bytes than this that were there before are written again: they take about as little room.
const LEAST: usize = 16;

/// Four codes of this length and what is left of a byte fit into the 64 bits that are gathered.
const MOST_BITS: usize = 12;

/// Some bytes as they are, and then a run of bytes that were there before, this far back. (Zeros repeat the one before.)
struct Run {
    before: u32,
    long: u16,
    far: u16,
}

/// Which code this far back has.
fn far_code(far: u16) -> usize {
    let far = u32::from(far) - 1;
    match far.checked_ilog2() {
        Some(bits @ 1..) => (2 * bits + (far >> (bits - 1) & 1)) as usize,
        _ => far as usize,
    }
}

/// What a thread uses again for each block.
#[derive(Default)]
pub struct Quick {
    runs: Vec<Run>,
    /// Where bytes were seen last (0: nowhere yet).
    places: Vec<u32>,
    bits: Bits,
}

impl Quick {
    /// The packed bytes; they end at a whole byte. `last`: nothing comes after them. (There is at least one to pack.)
    pub fn pack(&mut self, data: &[u8], last: bool) -> &[u8] {
        self.bits.at = 0;
        self.places.clear();
        self.places.resize(PLACES, 0);
        for from in (0..data.len()).step_by(PART) {
            let to = (from + PART).min(data.len());
            self.part(&data[..to], from, last && to == data.len());
        }
        if last {
            self.bits.fill_byte();
        } else {
            // (An empty part that isn't packed: it begins at a whole byte.)
            self.bits.put(0, 3);
            self.bits.fill_byte();
            self.bits.put(0xFFFF_0000, 32);
            self.bits.flush();
        }
        &self.bits.to[..self.bits.at]
    }

    /// Packs what `data` holds after `from`.
    fn part(&mut self, data: &[u8], from: usize, last: bool) {
        let (mut counts, fars) = self.find_runs(data, from);
        counts[END] = 1;
        let long = lengths(&counts, MOST_BITS);
        let mut far_long = lengths(&fars, MOST_BITS);
        // (Two codes at least: the format asks for one, but a strict reader could miss the other half.)
        for n in 0..2 {
            if far_long.iter().filter(|long| **long > 0).count() < 2 {
                far_long[n] = 1;
            }
        }
        let (codes, far_codes) = (codes(&long), codes(&far_long));
        let bits: usize = counts.iter().zip(&long).map(|(n, long)| *n as usize * usize::from(*long)).sum();
        // (A run takes up to 5, 12 and 13 bits more, and the codes themselves less than 1 KB.)
        self.bits.room((bits + self.runs.len() * 30) / 8 + 1024);
        self.bits.codes(&long, &far_long, last);

        let mut rest = &data[from..];
        for run in &self.runs {
            let (before, after) = rest.split_at(run.before as usize);
            rest = &after[usize::from(run.long)..];
            self.bits.values(before, &codes);
            let code = usize::from(CODE_OF[usize::from(run.long)]);
            let (least, more) = LONG[code];
            self.bits.code(codes[END + 1 + code]);
            self.bits.put(u64::from(run.long - least), u32::from(more));
            let code = far_code(run.far);
            self.bits.code(far_codes[code]);
            self.bits.put(u64::from(run.far - FAR[code].0), u32::from(FAR[code].1));
            self.bits.flush();
        }
        self.bits.values(rest, &codes);
        self.bits.code(codes[END]);
        self.bits.flush();
    }

    /// Fills `runs`, and counts how often each code is needed, also of how far back they begin.
    fn find_runs(&mut self, data: &[u8], from: usize) -> ([u32; CODES], [u32; FAR.len()]) {
        self.runs.clear();
        let (mut counts, mut fars) = ([0; CODES], [0; FAR.len()]);
        // (Four counts side by side: the same value twice in a row would wait for itself.)
        let mut values = [[0u32; 256]; 4];
        let (mut done, mut at) = (from, from);
        while let Some(eight) = data[at..].first_chunk() {
            let eight = u64::from_le_bytes(*eight);
            // The first zero is written: the run repeats it.
            let (mut start, mut far, mut end) = (at + 1, 1, at);
            if eight == 0 {
                end += zeros(&data[at..]);
            } else if at == done {
                // (Only where a run has just ended: a letter begins there. Everywhere it took longer for 1 % less.)
                let place = &mut self.places[(eight.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 52) as usize];
                let was = std::mem::replace(place, at as u32) as usize;
                if was > 0 && at - was <= FURTHEST && data[was..].first_chunk() == Some(&eight.to_le_bytes()) {
                    (start, far, end) = (at, at - was, at + alike(&data[was..], &data[at..]));
                }
            }
            if end < start + LEAST && eight != 0 {
                // On to the zeros that they end with.
                at += 8 - eight.leading_zeros() as usize / 8;
                continue;
            }
            count(&data[done..start], &mut values);
            let mut before = (start - done) as u32;
            let mut left = end - start;
            while left >= 3 {
                let long = left.min(LONGEST);
                self.runs.push(Run { before, long: long as u16, far: far as u16 });
                counts[END + 1 + usize::from(CODE_OF[long])] += 1;
                fars[far_code(far as u16)] += 1;
                (before, left) = (0, left - long);
            }
            (done, at) = (end - left, end);
        }
        count(&data[done..], &mut values);
        for (n, to) in counts[..256].iter_mut().enumerate() {
            *to = values.iter().map(|some| some[n]).sum();
        }
        (counts, fars)
    }
}

/// How many bytes both begin with.
fn alike(one: &[u8], other: &[u8]) -> usize {
    let whole = one.as_chunks::<8>().0.iter().zip(other.as_chunks::<8>().0).take_while(|(a, b)| a == b).count() * 8;
    whole + one[whole..].iter().zip(&other[whole..]).take_while(|(a, b)| a == b).count()
}

/// How many zeros it begins with.
fn zeros(data: &[u8]) -> usize {
    let whole = data.as_chunks::<32>().0.iter().take_while(|some| **some == [0; 32]).count() * 32;
    whole + data[whole..].iter().take_while(|v| **v == 0).count()
}

fn count(data: &[u8], to: &mut [[u32; 256]; 4]) {
    let (fours, rest) = data.as_chunks::<4>();
    for four in fours {
        to.iter_mut().zip(four).for_each(|(to, v)| to[usize::from(*v)] += 1);
    }
    rest.iter().for_each(|v| to[0][usize::from(*v)] += 1);
}

/// How long the code of each value is, up to `most` bits: the more often it comes, the shorter (Huffman).
fn lengths<const N: usize>(counts: &[u32; N], most: usize) -> [u8; N] {
    let mut long = [0; N];
    let mut used: Vec<(u32, usize)> = counts.iter().copied().zip(0..).filter(|(n, _)| *n > 0).collect();
    if let [(_, only)] = used[..] {
        long[only] = 1;
    }
    if used.len() < 2 {
        return long;
    }
    used.sort_unstable();
    // The two rarest become one, again and again. Those that were made come in order by themselves.
    let all = 2 * used.len() - 1;
    let mut weight: Vec<u64> = used.iter().map(|(n, _)| u64::from(*n)).collect();
    let mut within = vec![0; all];
    let (mut single, mut made) = (0, used.len());
    for new in used.len()..all {
        let mut sum = 0;
        for _ in 0..2 {
            let next = if single < used.len() && (made == new || weight[single] <= weight[made]) { &mut single } else { &mut made };
            within[*next] = new;
            sum += weight[*next];
            *next += 1;
        }
        weight.push(sum);
    }
    let mut deep = vec![0usize; all];
    let mut many = vec![0usize; most + 1];
    for n in (0..all - 1).rev() {
        deep[n] = deep[within[n]] + 1;
        if n < used.len() {
            many[deep[n].min(most)] += 1;
        }
    }
    // Those that were cut take too much room: a shorter one goes a step down, with one of them beside it.
    let mut room: usize = (1..=most).map(|bits| many[bits] << (most - bits)).sum();
    while room > 1 << most {
        let above = (1..most).rev().find(|bits| many[*bits] > 0).unwrap_or(1);
        many[above] -= 1;
        many[above + 1] += 2;
        many[most] -= 1;
        room -= 1;
    }
    let longest_first = (1..=most).rev().flat_map(|bits| std::iter::repeat_n(bits as u8, many[bits]));
    used.iter().zip(longest_first).for_each(|((_, value), bits)| long[*value] = bits);
    long
}

/// A code's bits, the first one lowest, and how many they are.
#[derive(Clone, Copy, Default)]
struct Code {
    bits: u16,
    long: u8,
}

/// The codes that belong to these lengths.
fn codes<const N: usize>(long: &[u8; N]) -> [Code; N] {
    let (mut next, mut to) = (0u16, [Code::default(); N]);
    for bits in 1..=15 {
        next <<= 1;
        for (to, _) in to.iter_mut().zip(long).filter(|(_, long)| **long == bits) {
            *to = Code { bits: next.reverse_bits() >> (16 - bits), long: bits };
            next += 1;
        }
    }
    to
}

/// Bits on their way into bytes.
#[derive(Default)]
struct Bits {
    to: Vec<u8>,
    at: usize,
    some: u64,
    many: u32,
}

impl Bits {
    /// So many bytes more will fit. (What was in it before is written over: it isn't cleared each time.)
    fn room(&mut self, bytes: usize) {
        let need = self.at + bytes;
        if self.to.len() < need {
            self.to.resize(need, 0);
        }
    }

    /// (Up to 57 bits fit after a `flush`.)
    #[inline(always)]
    fn put(&mut self, bits: u64, many: u32) {
        self.some |= bits << self.many;
        self.many += many;
    }

    #[inline(always)]
    fn code(&mut self, code: Code) {
        self.put(u64::from(code.bits), u32::from(code.long));
    }

    /// The whole bytes go to their place.
    #[inline(always)]
    fn flush(&mut self) {
        let bytes = self.many / 8;
        self.to[self.at..][..8].copy_from_slice(&self.some.to_le_bytes());
        self.at += bytes as usize;
        self.some >>= bytes * 8;
        self.many %= 8;
    }

    fn fill_byte(&mut self) {
        self.many = self.many.next_multiple_of(8);
        self.flush();
    }

    fn values(&mut self, values: &[u8], codes: &[Code; CODES]) {
        let (fours, rest) = values.as_chunks::<4>();
        for four in fours {
            four.iter().for_each(|v| self.code(codes[usize::from(*v)]));
            self.flush();
        }
        rest.iter().for_each(|v| self.code(codes[usize::from(*v)]));
        self.flush();
    }

    /// The beginning of a part: how long each code is, itself packed.
    fn codes(&mut self, long: &[u8; CODES], far: &[u8; FAR.len()], last: bool) {
        /// The order in which the lengths of the codes for the lengths are written.
        const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
        let used = CODES - long.iter().rev().take_while(|long| **long == 0).count();
        let fars = FAR.len() - far.iter().rev().take_while(|long| **long == 0).count();
        let all: Vec<u8> = long[..used].iter().chain(&far[..fars]).copied().collect();
        // Each with the bits that say how often it comes.
        let mut says: Vec<(u8, u8, u8)> = Vec::new();
        for same in all.chunk_by(|a, b| a == b) {
            let (value, mut left) = (same[0], same.len());
            if value != 0 {
                says.push((value, 0, 0));
                left -= 1;
            }
            while left > 0 {
                let (many, how) = match (value, left) {
                    (_, ..3) => (1, (value, 0, 0)),
                    (0, ..11) => (left, (17, left - 3, 3)),
                    (0, _) => (left.min(138), (18, left.min(138) - 11, 7)),
                    _ => (left.min(6), (16, left.min(6) - 3, 2)),
                };
                says.push((how.0, how.1 as u8, how.2));
                left -= many;
            }
        }
        let mut counts = [0; 19];
        says.iter().for_each(|(code, ..)| counts[usize::from(*code)] += 1);
        let their = lengths(&counts, 7);
        let codes = codes(&their);
        let written = 19 - ORDER.iter().rev().take_while(|n| their[**n] == 0).count();
        self.put(u64::from(last) | 2 << 1, 3);
        self.put(used as u64 - 257, 5);
        self.put(fars as u64 - 1, 5);
        self.put(written as u64 - 4, 4);
        self.flush();
        for n in &ORDER[..written] {
            self.put(u64::from(their[*n]), 3);
            self.flush();
        }
        for (code, more, bits) in says {
            self.code(codes[usize::from(code)]);
            self.put(u64::from(more), u32::from(bits));
            self.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn same(data: &[u8], quick: &mut Quick) {
        let mut packed = quick.pack(data, false).to_vec();
        packed.extend(quick.pack(data, true));
        let mut back = Vec::new();
        flate2::read::DeflateDecoder::new(&packed[..]).read_to_end(&mut back).unwrap();
        assert!(back[..data.len()] == *data && back[data.len()..] == *data, "{} bytes", data.len());
    }

    /// Runs of every length at every place, values that are rare and that aren't there, and parts that end in a run.
    #[test]
    fn all_bytes_come_back() {
        let mut quick = Quick::default();
        for long in (1..700).chain([PART - 1, PART, PART + 1, 3 * PART + 77]) {
            same(&vec![0; long], &mut quick);
            same(&vec![9; long], &mut quick);
        }
        let mut seed = 5u32;
        let mut some = |below: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % below
        };
        for kind in [1, 2, 4, 40, 255] {
            let mut data = Vec::new();
            while data.len() < 2 * PART + 1000 {
                (0..some(20)).for_each(|_| data.push(some(kind + 1) as u8));
                let most = some(900) + 1;
                data.resize(data.len() + some(most) as usize, 0);
            }
            same(&data, &mut quick);
        }
    }

    /// Bytes that come again, from near to as far as may be and a little further, and in the next part.
    #[test]
    fn what_was_there_before_comes_back() {
        let letter: Vec<u8> = (0..400u32).map(|n| (n * 7 % 251 + 1) as u8).collect();
        for far in [401, 500, 1000, 5000, FURTHEST - 1, FURTHEST, FURTHEST + 1, 3 * PART] {
            let mut data: Vec<u8> = vec![0; 20];
            for long in [LEAST - 1, LEAST, LONGEST, LONGEST + 2, 400] {
                let begin = data.len();
                data.extend(&letter);
                data.resize(begin + far, 0);
                data.extend(&letter[..long]);
                data.extend([0; 30]);
            }
            let mut quick = Quick::default();
            same(&data, &mut quick);
            let packed = quick.pack(&data, true).len();
            assert!(far > FURTHEST || packed < 2700, "{far}: {packed}");
        }
        // Every distance has its code.
        for far in 1..=FURTHEST {
            let (least, more) = FAR[far_code(far as u16)];
            assert!((usize::from(least)..usize::from(least) + (1 << more)).contains(&far));
        }
    }

    /// The more a value comes, the shorter its code, and none is longer than it may be. (Each count is the sum of the
    /// two before it: that makes the longest codes there are.)
    #[test]
    fn codes_are_never_too_long() {
        let mut counts = [0u32; 40];
        (counts[0], counts[1]) = (1, 1);
        (2..40).for_each(|n| counts[n] = counts[n - 1] + counts[n - 2]);
        for most in [6, 7, 12, 15] {
            let long = lengths(&counts, most);
            assert!(long.iter().all(|bits| (1..=most).contains(&usize::from(*bits))) && long.is_sorted_by(|a, b| a >= b), "{long:?}");
            assert_eq!(long.iter().map(|bits| 1 << (most - usize::from(*bits))).sum::<usize>(), 1 << most);
        }
        // What is as common as the codes allow stays in the 64 bits, and comes back.
        let data: Vec<u8> = (0..24).flat_map(|n| std::iter::repeat_n(n as u8 + 1, counts[n] as usize)).collect();
        same(&data, &mut Quick::default());
    }
}
