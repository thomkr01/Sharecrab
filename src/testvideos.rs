//! Video files for tests, made without any encoder: with exactly known pictures, and with what few
//! programs write. The same on every system.

pub use crate::matroska::{el, num, real};
use crate::playback::{Output, View};
use std::path::{Path, PathBuf};
use symphonia::core::codecs::{audio::well_known::CODEC_ID_AAC, video::well_known::CODEC_ID_H264, CodecParameters};

mod damaged;

/// A box: what MP4 files are made of.
pub fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&((body.len() + 8) as u32).to_be_bytes(), &kind[..], body].concat()
}

fn be(n: &[u32]) -> Vec<u8> {
    n.iter().flat_map(|n| n.to_be_bytes()).collect()
}

/// A track for `mp4`.
struct Stored {
    /// Of its pictures. None: it's sound.
    size: Option<(u32, u32)>,
    /// The boxes that say how it's stored.
    more: Vec<u8>,
    /// Ticks a second, and how many each sample lasts.
    clock: u32,
    long: u32,
    samples: Vec<Vec<u8>>,
}

/// An MP4 file of these tracks. (Decoding can begin at every sample.)
fn mp4(tracks: &[Stored]) -> Vec<u8> {
    let begin = boxed(b"ftyp", b"isom\0\0\0\0isommp42");
    let upright = be(&[1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30]);
    let mut at = begin.len() as u32 + 8;
    let mut last = 0;
    let traks: Vec<u8> = tracks.iter().enumerate().flat_map(|(n, t)| {
        let count = t.samples.len() as u32;
        let ms = (u64::from(count * t.long) * 1000 / u64::from(t.clock)) as u32;
        last = last.max(ms);
        let (w, h) = t.size.unwrap_or((0, 0));
        let (kind, head, name) = match t.size {
            Some(_) => {
                let entry = [&[0, 0, 0, 0, 0, 0, 0, 1][..], &[0; 16], &be(&[w << 16 | h, 72 << 16, 72 << 16, 0]), &[0, 1], &[0; 32], &[0, 24, 0xFF, 0xFF], &t.more].concat();
                (b"vide", boxed(b"vmhd", &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]), boxed(b"avc1", &entry))
            }
            None => (b"soun", boxed(b"smhd", &[0; 8]), boxed(b"mp4a", &[&[0, 0, 0, 0, 0, 0, 0, 1][..], &[0; 8], &[0, 2, 0, 16, 0, 0, 0, 0], &be(&[t.clock << 16]), &t.more].concat())),
        };
        let sizes: Vec<u32> = t.samples.iter().map(|s| s.len() as u32).collect();
        let places: Vec<u32> = sizes.iter().map(|size| {
            at += size;
            at - size
        }).collect();
        let table = boxed(b"stbl", &[
            boxed(b"stsd", &[be(&[0, 1]), name].concat()),
            boxed(b"stts", &be(&[0, 1, count, t.long])),
            boxed(b"stsc", &be(&[0, 1, 1, 1, 1])),
            boxed(b"stsz", &be(&[&[0, 0, count], &sizes[..]].concat())),
            boxed(b"stco", &be(&[&[0, count], &places[..]].concat())),
        ].concat());
        let here = boxed(b"dinf", &boxed(b"dref", &[be(&[0, 1]), boxed(b"url ", &be(&[1]))].concat()));
        let media = boxed(b"mdia", &[
            boxed(b"mdhd", &be(&[0, 0, 0, t.clock, count * t.long, 0x55C4 << 16])),
            boxed(b"hdlr", &[&[0; 8], &kind[..], &[0; 13]].concat()),
            boxed(b"minf", &[head, here, table].concat()),
        ].concat());
        let loud = if t.size.is_none() { 0x100 << 16 } else { 0 };
        let tkhd = [be(&[7, 0, 0, n as u32 + 1, 0, ms, 0, 0, 0, loud]), upright.clone(), be(&[w << 16, h << 16])].concat();
        boxed(b"trak", &[boxed(b"tkhd", &tkhd), media].concat())
    }).collect();
    let mvhd = [be(&[0, 0, 0, 1000, last, 1 << 16, 0x100 << 16, 0, 0]), upright, vec![0; 24], be(&[tracks.len() as u32 + 1])].concat();
    let data: Vec<u8> = tracks.iter().flat_map(|t| t.samples.concat()).collect();
    [begin, boxed(b"mdat", &data), boxed(b"moov", &[boxed(b"mvhd", &mvhd), traks].concat())].concat()
}

pub const RED: [[u8; 3]; 1] = [[200, 80, 60]];
pub const HD: Look = Look { colours: &RED, matrix: 1, k: (0.2126, 0.0722), full: false };

pub fn temp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("sharecrab-{name}-{}.mp4", crate::naming::random_u64()))
}

/// Colours side by side, stored with `matrix` (1: BT.709, 6: BT.601, 9: BT.2020 with the light of HDR10, 2: it
/// doesn't say), which is `k`, and maybe in full range.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub colours: &'a [[u8; 3]],
    pub matrix: u32,
    pub k: (f64, f64),
    pub full: bool,
}

#[derive(Clone, Copy)]
pub struct Kind {
    pub bits: u32,
    /// Interlaced: each picture is stored as its odd and its even rows.
    pub fields: bool,
    /// Pairs of rows at the bottom that aren't shown, which are white.
    pub hidden: u32,
    /// Pairs of columns on the left and of rows at the top that aren't shown, white too.
    pub before: u32,
    pub sound: bool,
    /// How wide and how high each pixel is, and whether the file itself says it, too.
    pub shape: ((u32, u32), bool),
    /// Only the first picture is one where decoding can begin, though the file says it of all.
    /// Every second one is only said to be the same as the one before.
    pub one_start: bool,
    /// Every so many pictures, decoding can begin.
    pub starts: u32,
}
pub const PLAIN: Kind = Kind { bits: 8, fields: false, hidden: 0, before: 0, sound: false, shape: ((1, 1), true), one_start: false, starts: 1 };

/// An H.264 file of a still picture with exactly these colours in it.
pub fn exact_video(file: &Path, w: u32, h: u32, colours: &[[u8; 3]], matrix: u32, k: (f64, f64), full: bool) {
    exact_pictures(file, w, h, PLAIN, &[Look { colours, matrix, k, full }; 3]);
}

/// An H.264 file of these pictures, 30 a second (unpacked blocks, nothing lost).
pub fn exact_pictures(file: &Path, w: u32, h: u32, kind: Kind, looks: &[Look]) {
    struct Bits(Vec<u8>, u32);
    impl Bits {
        fn put(&mut self, v: u32, n: u32) {
            for i in (0..n).rev() {
                if self.1 % 8 == 0 {
                    self.0.push(0);
                }
                *self.0.last_mut().unwrap() |= ((v >> i & 1) as u8) << (7 - self.1 % 8);
                self.1 += 1;
            }
        }
        fn ue(&mut self, v: u32) {
            let n = 32 - (v + 1).leading_zeros();
            self.put(0, n - 1);
            self.put(v + 1, n);
        }
        /// With what looks like a start code inside broken up.
        fn nal(mut self, head: u8) -> Vec<u8> {
            self.put(1, 1);
            let mut out = vec![head];
            let mut zeros = 0;
            for b in self.0 {
                if zeros == 2 && b <= 3 {
                    out.push(3);
                    zeros = 0;
                }
                zeros = if b == 0 { zeros + 1 } else { 0 };
                out.push(b);
            }
            out
        }
    }
    let new = || Bits(Vec::new(), 0);
    let parts = 1 + kind.fields as u32;
    let head = |look: &Look| {
        let mut sps = new();
        let profile = if kind.bits > 8 { [110, 0, 51] } else if kind.fields { [77, 0, 51] } else { [66, 0xC0, 51] };
        profile.iter().for_each(|&v| sps.put(v, 8));
        sps.ue(0);
        if kind.bits > 8 {
            [1, kind.bits - 8, kind.bits - 8].iter().for_each(|&v| sps.ue(v));
            sps.put(0, 2);
        }
        [0, 2, 1].iter().for_each(|&v| sps.ue(v));
        sps.put(0, 1);
        [w / 16 - 1, h / 16 / parts - 1].iter().for_each(|&v| sps.ue(v));
        // Whole pictures or fields, the crop, then what it says about its colours.
        if kind.fields { sps.put(0b001, 3) } else { sps.put(0b11, 2) }
        sps.put((kind.hidden + kind.before > 0) as u32, 1);
        if kind.hidden + kind.before > 0 {
            [kind.before, 0, kind.before, kind.hidden].iter().for_each(|&v| sps.ue(v));
        }
        let ((x, y), _) = kind.shape;
        sps.put(1, 1);
        if x == y { sps.put(0, 1) } else { [(1, 1), (255, 8), (x, 16), (y, 16)].iter().for_each(|&(v, n)| sps.put(v, n)) }
        sps.put(0b01, 2);
        sps.put(5, 3);
        sps.put(look.full as u32, 1);
        sps.put(1, 1);
        [look.matrix, if look.matrix == 9 { 16 } else { look.matrix }, look.matrix].iter().for_each(|&v| sps.put(v, 8));
        sps.put(0, 6);
        let mut pps = new();
        [0, 0].iter().for_each(|&v| pps.ue(v));
        pps.put(0, 2);
        [0, 0, 0].iter().for_each(|&v| pps.ue(v));
        pps.put(0, 3);
        [0, 0, 0].iter().for_each(|&v| pps.ue(v));
        pps.put(0, 3);
        [sps.nal(0x67), pps.nal(0x68)]
    };
    let slice = |look: &Look, n: u32, part: u32| {
        let Look { colours, full, .. } = *look;
        let mut slice = new();
        if kind.one_start && n % 2 == 1 {
            [0, 5, 0].iter().for_each(|&v| slice.ue(v));
            slice.put(n % 16, 4);
            slice.put(0, 3);
            [0, w / 16 * (h / 16)].iter().for_each(|&v| slice.ue(v));
            return slice.nal(0x61);
        }
        let since = if kind.one_start { n } else { n % kind.starts };
        let first = part == 0 && since == 0;
        [0, 7, 0].iter().for_each(|&v| slice.ue(v));
        slice.put(since % 16, 4);
        if kind.fields {
            slice.put(0b10 | part, 2);
        }
        // (Only the first part needs no earlier one.)
        if first {
            slice.ue(n / kind.starts % 2);
        }
        slice.put(0, 1 + first as u32);
        slice.ue(0);
        let (kr, kb) = look.k;
        let yuv: Vec<[u32; 3]> = colours
            .iter()
            .map(|c| {
                let [r, g, b] = c.map(|v| v as f64 / 255.);
                let y = kr * r + (1. - kr - kb) * g + kb * b;
                let (u, v) = ((b - y) / (2. - 2. * kb), (r - y) / (2. - 2. * kr));
                let (low, ys, cs) = if full { (0., 255., 255.) } else { (16., 219., 224.) };
                let more = (1 << (kind.bits - 8)) as f64;
                [low + ys * y, 128. + cs * u, 128. + cs * v].map(|v| ((v * more).round() as u32).min((1 << kind.bits) - 1))
            })
            .collect();
        for mb in 0..w / 16 * (h / 16 / parts) {
            let c = yuv[((mb % (w / 16)) as usize * colours.len()) / (w / 16) as usize];
            slice.ue(25);
            while slice.1 % 8 != 0 {
                slice.put(0, 1);
            }
            let below = |i: usize, n: usize| kind.hidden > 0 && mb / (w / 16) == h / 16 - 1 && n == 256 && i / 16 >= 16 - 2 * kind.hidden as usize;
            let above = |i: usize, n: usize| n == 256 && (mb % (w / 16) == 0 && i % 16 < 2 * kind.before as usize || mb < w / 16 && i / 16 < 2 * kind.before as usize);
            for (v, n) in c.into_iter().zip([256, 64, 64]) {
                if kind.hidden + kind.before > 0 {
                    (0..n).for_each(|i| slice.put(if below(i, n) || above(i, n) { 235 } else { v }, 8));
                    continue;
                }
                if kind.bits > 8 {
                    (0..n).for_each(|_| slice.put(v, kind.bits));
                    continue;
                }
                slice.0.extend(std::iter::repeat_n(v as u8, n));
                slice.1 += n as u32 * 8;
            }
        }
        slice.nal(if first { 0x65 } else { 0x61 })
    };
    let first = head(&looks[0]);
    let samples: Vec<Vec<u8>> = looks.iter().enumerate().map(|(i, look)| {
        let head = Some(head(look)).filter(|h| *h != first).into_iter().flatten();
        let units = head.chain((0..parts).map(|part| slice(look, i as u32, part)));
        units.flat_map(|u| [(u.len() as u32).to_be_bytes().to_vec(), u].concat()).collect()
    }).collect();
    let [sps, pps] = &first;
    let long = |unit: &[u8]| [&(unit.len() as u16).to_be_bytes(), unit].concat();
    let mut says = [&[1, sps[1], sps[2], sps[3], 0xFF, 0xE1][..], &long(sps), &[1], &long(pps)].concat();
    if kind.bits > 8 {
        says.extend([0xFD, 0xF8 | (kind.bits - 8) as u8, 0xF8 | (kind.bits - 8) as u8, 0]);
    }
    let mut more = boxed(b"avcC", &says);
    if let ((x, y), true) = kind.shape {
        more.extend(boxed(b"pasp", &be(&[x, y])));
    }
    let size = (w - 2 * kind.before, h - 2 * parts * (kind.hidden + kind.before));
    let mut tracks = vec![Stored { size: Some(size), more, clock: 30_000, long: 1000, samples }];
    if kind.sound {
        // Silence in AAC, and what says how it's stored: 48 kHz stereo.
        let says = [&[0; 4][..], &[3, 25, 0, 2, 0, 4, 17, 0x40, 0x15, 0, 0, 0], &be(&[24_000, 24_000]), &[5, 2, 0x11, 0x90, 6, 1, 2]].concat();
        let silence = vec![0x21, 0x10, 0x04, 0x60, 0x8C, 0x1C];
        tracks.push(Stored { size: None, more: boxed(b"esds", &says), clock: 48_000, long: 1024, samples: vec![silence; (looks.len() * 1600).div_ceil(1024)] });
    }
    std::fs::write(file, mp4(&tracks)).unwrap();
}

/// The same file in parts, as browsers record: its head doesn't say how long it is, and nothing lists the
/// parts. Each has so many pictures, 30 a second from a time in seconds on, the
/// first of them a key picture, and maybe as long a sound.
pub fn in_parts(file: &Path, parts: &[(usize, f64, bool)]) {
    use crate::mp4meta::{boxes, inside, u32_at};
    fn emptied(d: &[u8]) -> Vec<u8> {
        boxes(d).flat_map(|(kind, d)| {
            let mut new = d.to_vec();
            match kind {
                b"trak" | b"mdia" | b"minf" | b"stbl" => new = emptied(d),
                b"stts" | b"stsc" | b"stco" => new = vec![0; 8],
                b"stsz" => new = vec![0; 12],
                b"mvhd" | b"mdhd" => new[16..20].fill(0),
                b"tkhd" => new[20..24].fill(0),
                _ => {}
            }
            boxed(kind.try_into().unwrap(), &new)
        }).collect()
    }
    let whole = std::fs::read(file).unwrap();
    let moov = inside(&whole, b"moov").unwrap();
    let mut tracks: Vec<(u32, bool, Vec<&[u8]>)> = boxes(moov).filter(|b| b.0 == b"trak").map(|(_, trak)| {
        let media = inside(trak, b"mdia").unwrap();
        let table = [b"minf", b"stbl"].iter().fold(media, |d, kind| inside(d, kind).unwrap());
        let (sizes, places) = (inside(table, b"stsz").unwrap(), inside(table, b"stco").unwrap());
        let samples = (0..u32_at(sizes, 8).unwrap() as usize).map(|n| &whole[u32_at(places, 8 + n * 4).unwrap() as usize..][..u32_at(sizes, 12 + n * 4).unwrap() as usize]).collect();
        (u32_at(inside(media, b"mdhd").unwrap(), 12).unwrap(), inside(media, b"minf").and_then(|d| inside(d, b"smhd")).is_some(), samples)
    }).collect();
    let usual: Vec<u8> = (1..=tracks.len() as u32).flat_map(|id| boxed(b"trex", &be(&[0, id, 1, 0, 0, 0]))).collect();
    let mut out = [boxed(b"ftyp", inside(&whole, b"ftyp").unwrap()), boxed(b"moov", &[emptied(moov), boxed(b"mvex", &usual)].concat())].concat();
    for &(count, start, sound) in parts {
        let mut data = Vec::new();
        let mut runs: Vec<(Vec<u8>, Vec<u8>, usize)> = Vec::new();
        for (n, (clock, heard, samples)) in tracks.iter_mut().enumerate().filter(|t| sound || !t.1.1) {
            let (count, long) = if *heard { (count * 1600 / 1024, 1024) } else { (count, 1000) };
            let head = [boxed(b"tfhd", &be(&[0x02_0028, n as u32 + 1, long, 0x101_0000])), boxed(b"tfdt", &be(&[0, (start * f64::from(*clock)).round() as u32]))].concat();
            let samples: Vec<&[u8]> = samples.drain(..count).collect();
            runs.push((head, samples.iter().flat_map(|s| be(&[s.len() as u32])).collect(), data.len()));
            data.extend(samples.concat());
        }
        let moof = |far: usize| {
            let trafs = runs.iter().map(|(head, sizes, at)| boxed(b"traf", &[&head[..], &boxed(b"trun", &[&be(&[0x205, sizes.len() as u32 / 4, (far + at) as u32, 0x200_0000]), &sizes[..]].concat())].concat()));
            boxed(b"moof", &[boxed(b"mfhd", &be(&[0, 1])), trafs.collect::<Vec<_>>().concat()].concat())
        };
        out.extend([moof(moof(0).len() + 8), boxed(b"mdat", &data)].concat());
    }
    std::fs::write(file, out).unwrap();
}

/// Marks a file's pictures as stored turned, as phones do.
pub fn mark(file: &Path, turn: u8) {
    let mut d = std::fs::read(file).unwrap();
    let at = d.windows(4).position(|b| b == b"tkhd").unwrap() + 4;
    let at = at + if d[at] == 1 { 52 } else { 40 };
    let [a, b, c, e] = [[1, 0, 0, 1], [0, 1, -1, 0], [-1, 0, 0, -1], [0, -1, 1, 0]][turn as usize].map(|v: i32| v << 16);
    for (n, v) in [a, b, 0, c, e].into_iter().enumerate() {
        d[at + n * 4..][..4].copy_from_slice(&v.to_be_bytes());
    }
    std::fs::write(file, d).unwrap();
}

/// Every track's marks, in the file's order.
pub fn set_marks(file: &Path, marks: &[[i32; 4]]) {
    let mut d = std::fs::read(file).unwrap();
    let places: Vec<usize> = (0..d.len() - 4).filter(|&i| &d[i..i + 4] == b"tkhd").collect();
    for (at, m) in places.iter().zip(marks) {
        let at = at + 4 + if d[at + 4] == 1 { 52 } else { 40 };
        for (n, v) in [m[0], m[1], 0, m[2], m[3]].into_iter().enumerate() {
            d[at + n * 4..][..4].copy_from_slice(&(v << 16).to_be_bytes());
        }
    }
    std::fs::write(file, d).unwrap();
}

/// A track for `mkv`: what it is, and its packets with their times in milliseconds.
pub struct Track {
    pub head: Vec<u8>,
    /// H.264's description of the pictures, as it's put before a picture.
    pub first: Vec<u8>,
    pub packets: Vec<(i64, Vec<u8>)>,
    /// Every so many packets are marked as key pictures.
    pub keys: usize,
}

/// The pictures of an MP4 from number `first` on are shown so many seconds later, and still decoded as before: a still
/// scene in a video whose pictures are stored out of order.
pub fn stands_before(file: &Path, first: u32, later: f64) {
    let mut d = std::fs::read(file).unwrap();
    let find = |kind: &[u8; 4]| d.windows(4).rposition(|w| w == kind).unwrap() + 4;
    let be = |at: usize| u32::from_be_bytes(d[at..at + 4].try_into().unwrap());
    let (table, video) = (find(b"ctts"), d.windows(4).position(|w| w == b"vide").unwrap());
    let head = d[..video].windows(4).rposition(|w| w == b"mdhd").unwrap() + 4;
    // (The file says how long it is, and Windows goes to no time past that.)
    let movie = find(b"mvhd");
    let (scale, long) = if d[movie] == 1 { (movie + 20, movie + 28) } else { (movie + 12, movie + 16) };
    let longer = be(long) + (later * f64::from(be(scale))) as u32;
    let later = (later * f64::from(be(head + if d[head] == 1 { 20 } else { 12 }))) as u32;
    let mut number = 0;
    for run in 0..be(table + 4) as usize {
        let at = table + 8 + run * 8;
        let (count, moved) = (u32::from_be_bytes(d[at..at + 4].try_into().unwrap()), u32::from_be_bytes(d[at + 4..at + 8].try_into().unwrap()));
        assert!(number >= first || number + count <= first, "one run has pictures from both sides");
        if number >= first {
            d[at + 4..at + 8].copy_from_slice(&(moved + later).to_be_bytes());
        }
        number += count;
    }
    d[long..long + 4].copy_from_slice(&longer.to_be_bytes());
    std::fs::write(file, d).unwrap();
}

/// The tracks of a file as they're stored there, each video track with `more` in its description of the picture.
pub fn stored(file: &Path, more: &[u8]) -> Vec<Track> {
    use symphonia::core::{formats::probe::Hint, io::MediaSourceStream};
    let source = MediaSourceStream::new(Box::new(std::fs::File::open(file).unwrap()), Default::default());
    let mut reader = symphonia::default::get_probe().probe(&Hint::new(), source, Default::default(), Default::default()).unwrap();
    let mut out = Vec::new();
    for t in reader.tracks() {
        let mut inline = Vec::new();
        let head = match t.codec_params.as_ref().unwrap() {
            CodecParameters::Video(v) => {
                let h264 = v.codec == CODEC_ID_H264;
                let first = v.extra_data.first().map(|e| e.data.to_vec()).filter(|_| h264);
                // (One of each, with lengths of 2 bytes there and of 4 bytes in a packet.)
                if let Some(d) = &first {
                    let long = usize::from(d[6]) << 8 | usize::from(d[7]);
                    for unit in [&d[6..8 + long], &d[9 + long..]] {
                        inline.extend([0, 0]);
                        inline.extend(unit);
                    }
                }
                let (w, h) = (v.width.unwrap(), v.height.unwrap());
                let look = [num(0xB0, w.into()), num(0xBA, h.into()), more.to_vec()].concat();
                [num(0x83, 1), el(0x86, if h264 { b"V_MPEG4/ISO/AVC" } else { b"V_VP9" }), first.map_or(Vec::new(), |f| el(0x63A2, &f)), el(0xE0, &look)].concat()
            }
            CodecParameters::Audio(a) => {
                assert_eq!(a.codec, CODEC_ID_AAC);
                let sound = [real(0xB5, 48_000.), num(0x9F, 2)].concat();
                [num(0x83, 2), el(0x86, b"A_AAC"), el(0x63A2, a.extra_data.as_ref().unwrap()), el(0xE1, &sound)].concat()
            }
            _ => panic!("another kind of track"),
        };
        out.push((t.id, t.time_base.unwrap(), Track { head, first: inline, packets: Vec::new(), keys: 1 }));
    }
    while let Ok(Some(p)) = reader.next_packet() {
        let (_, clock, track) = out.iter_mut().find(|t| t.0 == p.track_id).unwrap();
        track.packets.push(((clock.calc_time_saturating(p.pts).as_secs_f64() * 1000.).round() as i64, p.data.to_vec()));
    }
    out.into_iter().map(|t| t.2).collect()
}

/// An MKV file of these tracks, with 30 pictures a second.
pub fn mkv(file: &Path, tracks: &[Track]) {
    let last = tracks.iter().flat_map(|t| &t.packets).map(|p| p.0).max().unwrap();
    mkv_with(file, tracks, last as f64 + 33., false);
}

/// One that says it's `long` milliseconds (0: it doesn't say, nor how long its parts are, as in a browser's). Only with an `index` can Windows jump in it.
pub fn mkv_with(file: &Path, tracks: &[Track], long: f64, index: bool) {
    let mut all: Vec<(i64, usize, u8, &[u8])> = tracks.iter().enumerate().flat_map(|(n, t)| t.packets.iter().enumerate().map(move |(i, p)| (p.0, n, if i % t.keys == 0 { 0x80 } else { 0 }, &p.1[..]))).collect();
    all.sort_by_key(|p| p.0);
    let head: Vec<u8> = tracks.iter().enumerate().flat_map(|(n, t)| el(0xAE, &[num(0xD7, n as u64 + 1), num(0x73C5, n as u64 + 1), num(0x9C, 0), num(0x23_E383, 33_333_333), t.head.clone()].concat())).collect();
    let mut body = [el(0x1549_A966, &[num(0x2A_D7B1, 1_000_000), if long > 0. { real(0x4489, long) } else { Vec::new() }, el(0x4D80, b"test"), el(0x5741, b"test")].concat()), el(0x1654_AE6B, &head)].concat();
    let (mut clusters, mut starts) = (Vec::new(), Vec::new());
    for part in all.chunk_by(|a, b| a.0 / 1000 == b.0 / 1000) {
        let start = part[0].0;
        let blocks: Vec<u8> = part.iter().flat_map(|(t, n, key, data)| el(0xA3, &[&[0x81 + *n as u8][..], &((t - start) as i16).to_be_bytes(), &[*key], data].concat())).collect();
        // (An index names only places where decoding can begin.)
        if part[0].2 != 0 {
            starts.push((start as u64, clusters.len() as u64));
        }
        let mut cluster = el(0x1F43_B675, &[num(0xE7, start as u64), blocks].concat());
        if long == 0. {
            cluster[5..12].fill(0xFF);
        }
        clusters.extend(cluster);
    }
    if index {
        // (It comes before what it names the places of. Its size is the same with any place.)
        let cues = |first: u64| el(0x1C53_BB6B, &starts.iter().flat_map(|(t, at)| el(0xBB, &[num(0xB3, *t), el(0xB7, &[num(0xF7, 1), num(0xF1, first + at)].concat())].concat())).collect::<Vec<_>>());
        body.extend(cues((body.len() + cues(0).len()) as u64));
    }
    body.extend(clusters);
    let first = [num(0x4286, 1), num(0x42F7, 1), num(0x42F2, 4), num(0x42F3, 8), el(0x4282, b"matroska"), num(0x4287, 4), num(0x4285, 2)].concat();
    std::fs::write(file, [el(0x1A45_DFA3, &first), el(0x1853_8067, &body)].concat()).unwrap();
}

pub fn as_mkv(file: &Path, more: &[u8]) -> PathBuf {
    let to = file.with_extension("mkv");
    mkv(&to, &stored(file, more));
    to
}

/// The pictures of these files one after the other in one file.
pub fn joined(files: &[PathBuf]) -> PathBuf {
    let mut all: Vec<Track> = Vec::new();
    for file in files {
        for mut t in stored(file, &[]) {
            let after = all.first().map_or(0, |a| a.packets.last().unwrap().0 + 33);
            for p in &mut t.packets {
                p.0 += after;
                p.1.splice(..0, t.first.clone());
            }
            if after == 0 { all.push(t) } else { all[0].packets.extend(t.packets) }
        }
        std::fs::remove_file(file).unwrap();
    }
    let to = temp("joined").with_extension("mkv");
    let last = all[0].packets.last().unwrap().0;
    mkv_with(&to, &all, last as f64 + 33., true);
    to
}

/// A picture with its time, its size and its pixels as B,G,R,X.
pub type Seen = (f64, u32, u32, Vec<u8>);

/// The colour at a place given in thousandths of the sides.
pub fn at((_, w, h, px): &Seen, x: u32, y: u32) -> [u8; 3] {
    let p = &px[((h * y / 1000 * w + w * x / 1000) * 4) as usize..][..3];
    [p[2], p[1], p[0]]
}

pub const THREE: [[u8; 3]; 3] = [[200, 80, 60], [60, 160, 80], [50, 70, 190]];

/// The pictures the decoder here makes of a file.
fn played(file: &Path) -> Vec<Seen> {
    let mut all = Vec::new();
    let done = crate::playback::play_for(&View::default(), file, 0., |t, out| {
        if let Output::Picture { width, height, bgra, .. } = out {
            all.push((t, width, height, bgra));
        }
        true
    });
    assert_eq!(done, Ok(()));
    all
}

/// Marks, hidden edges, the shape of pixels and another size on the way, in both kinds of files, as they
/// look without the system's decoders.
#[test]
fn odd_videos_play_with_the_decoder_here() {
    let file = temp("here");
    let looks = [Look { colours: &THREE, ..HD }; 4];
    let near = |p: &Seen, places: [(u32, u32); 3], what: &str| {
        let colours = places.map(|(x, y)| at(p, x, y));
        assert!(colours.as_flattened().iter().zip(THREE.as_flattened()).all(|(a, b)| a.abs_diff(*b) < 25), "{what}: {colours:?}");
    };
    let across = [(3, 500), (500, 500), (997, 500)];
    let down = across.map(|(x, y)| (y, x));
    for (kind, size) in [(PLAIN, (320, 240)), (Kind { before: 4, ..PLAIN }, (312, 232)), (Kind { shape: ((4, 3), true), ..PLAIN }, (426, 240)), (Kind { shape: ((4, 3), false), ..PLAIN }, (426, 240)), (Kind { bits: 10, sound: true, ..PLAIN }, (320, 240))] {
        exact_pictures(&file, 320, 240, kind, &looks);
        let mkv = (!kind.sound).then(|| as_mkv(&file, &[]));
        for f in [Some(&file), mkv.as_ref()].into_iter().flatten() {
            let all = played(f);
            assert_eq!((all.len(), all[0].1, all[0].2), (4, size.0, size.1), "{}", f.display());
            all.iter().for_each(|p| near(p, across, "as stored"));
            assert_eq!(crate::playback::largest(f, 0., 0., &Default::default()), Ok(None));
        }
        mark(&file, 1);
        assert_eq!((played(&file)[0].1, played(&file)[0].2), (size.1, size.0));
        near(&played(&file)[0], down, "turned");
        mkv.into_iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }
    std::fs::remove_file(&file).unwrap();
    let parts = [(320, 240), (480, 368), (160, 480)].map(|(w, h)| {
        let part = temp("part");
        exact_pictures(&part, w, h, PLAIN, &looks);
        part
    });
    let file = joined(&parts);
    let all = played(&file);
    assert_eq!(all.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>(), [[(320, 240); 4], [(480, 368); 4], [(160, 480); 4]].concat());
    all.iter().for_each(|p| near(p, across, "of three sizes"));
    // (Four pictures of each, 30 a second.)
    for (start, end, is) in [(0., 0., Some((480, 368))), (0., 0.1, None), (0.15, 0.2, Some((480, 368))), (0.3, 0., Some((160, 480)))] {
        assert_eq!(crate::playback::largest(&file, start, end, &Default::default()), Ok(is), "{start} {end}");
    }
    let look = crate::movie::Look::default();
    look.go(Some(0.5)).unwrap();
    assert!(look.says().is_some_and(|s| s.ends_with(" 50 %")));
    look.stop();
    assert!(crate::playback::largest(&file, 0., 0., &look).is_err());
    std::fs::remove_file(file).unwrap();
}
