//! What a video file says about how its picture is to look. Windows doesn't pass on all of it.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Marks {
    /// How many quarter turns to the right the pictures need to be upright: phones store them as the
    /// camera sees them. With `gpu::MIRRORED` when they're mirrored first.
    pub turn: u8,
    /// The colour standard, as H.264 numbers them.
    pub matrix: Option<u8>,
    /// What its numbers mean as light, as H.264 numbers it (see `hdrfilm`).
    pub transfer: Option<u8>,
    /// How wide and how high each pixel is.
    pub shape: Option<(u32, u32)>,
}

/// The marks of a video's first picture track.
pub fn of(path: &Path) -> Marks {
    crate::mp4meta::marks(path).or_else(|| mkv(path)).unwrap_or_default()
}

pub const HEADER: u32 = 0x1A45_DFA3;
pub const SEGMENT: u32 = 0x1853_8067;
pub const TRACKS: u32 = 0x1654_AE6B;
pub const CLUSTER: u32 = 0x1F43_B675;
/// The index: where key pictures are.
pub const CUES: u32 = 0x1C53_BB6B;
/// A block with more about it, and a block in one.
pub const GROUP: u32 = 0xA0;
pub const BLOCK: u32 = 0xA1;
pub const SIMPLE_BLOCK: u32 = 0xA3;

/// The number at the start of `d` and its length. The first byte's zeros say how long it is; they
/// stay in it for an id (`whole`). None for a size that isn't known, too.
pub fn number(d: &[u8], whole: bool) -> Option<(u64, usize)> {
    let first = *d.first()?;
    let len = first.leading_zeros() as usize + 1;
    let all = d.get(..len).filter(|_| len <= 8)?.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
    let most = (1u64 << (7 * len)) - 1;
    match all & most {
        n if whole => Some((n | 1 << (7 * len), len)),
        n if n == most => None,
        n => Some((n, len)),
    }
}

/// An element's id, the size of what's in it, and the length of both.
fn head(d: &[u8]) -> Option<(u32, u64, usize)> {
    let (id, a) = number(d, true)?;
    let (size, b) = number(&d[a..], false)?;
    Some((u32::try_from(id).ok()?, size, a + b))
}

/// The elements in `d`, with what is in them.
pub fn elements(mut d: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let (id, size, at) = head(d)?;
        let end = at.checked_add(usize::try_from(size).ok()?)?;
        let body = d.get(at..end)?;
        d = &d[end..];
        Some((id, body))
    })
}

pub fn inside(d: &[u8], id: u32) -> Option<&[u8]> {
    elements(d).find(|e| e.0 == id).map(|e| e.1)
}

pub fn uint(d: &[u8], id: u32) -> Option<u64> {
    inside(d, id).filter(|v| v.len() <= 8).map(|v| v.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
}

pub fn float(d: &[u8], id: u32) -> Option<f64> {
    let v = inside(d, id)?;
    Some(match v.len() {
        4 => f32::from_be_bytes(v.try_into().ok()?).into(),
        8 => f64::from_be_bytes(v.try_into().ok()?),
        _ => 0.,
    })
}

/// An element in an MKV file.
pub struct Found {
    pub id: u32,
    /// Where it starts, and where what's in it does.
    pub start: u64,
    pub at: u64,
    /// The size of what's in it.
    pub size: u64,
    /// The file, at what's in it.
    pub file: std::fs::File,
}

/// The first element of an MKV file, from its byte `at` on, that is `wanted` (by its id and the start of what's
/// in it). Only what's in a segment or one of `into` is looked at.
pub fn find(path: &Path, mut at: u64, into: &[u32], wanted: impl Fn(u32, &[u8]) -> bool) -> Option<Found> {
    let mut f = std::fs::File::open(path).ok()?;
    // (They come early. A damaged file could have any number of parts before them.)
    for _ in 0..10_000 {
        f.seek(SeekFrom::Start(at)).ok()?;
        let mut start = Vec::new();
        f.by_ref().take(20).read_to_end(&mut start).ok()?;
        if at == 0 && !start.starts_with(&HEADER.to_be_bytes()) {
            return None;
        }
        // (The size of the segment and of what's in it often isn't known.)
        let (id, long) = number(&start, true)?;
        if into.iter().chain([&SEGMENT]).any(|i| id == u64::from(*i)) {
            at += long as u64 + u64::from(start.get(long)?.leading_zeros()) + 1;
            continue;
        }
        let (id, size, long) = head(&start)?;
        if wanted(id, &start[long..]) {
            let (start, at) = (at, at + long as u64);
            f.seek(SeekFrom::Start(at)).ok()?;
            return Some(Found { id, start, at, size, file: f });
        }
        at = (at + long as u64).checked_add(size)?;
    }
    None
}

/// At most `most` of what's in the element that `find` finds.
pub fn first(path: &Path, into: &[u32], wanted: impl Fn(u32, &[u8]) -> bool, most: u64) -> Option<Vec<u8>> {
    let found = find(path, 0, into, wanted)?;
    let mut d = Vec::new();
    found.file.take(found.size.min(most)).read_to_end(&mut d).ok()?;
    Some(d)
}

/// Whether two shapes differ by no more than how sides are rounded.
pub fn alike(a: (u32, u32), b: (u32, u32)) -> bool {
    let k = |s: (u32, u32)| s.0 as f64 / s.1 as f64;
    (k(a) / k(b) - 1.).abs() < 0.02
}

/// Pixels of this width and height. None when that makes no sense.
pub fn shape(w: u32, h: u32) -> Option<(u32, u32)> {
    let known = (1. / 3.0..=3.).contains(&(w as f64 / h as f64));
    known.then_some(if alike((w, h), (1, 1)) { (1, 1) } else { (w, h) })
}

/// The size with square pixels of a picture that has others. None of its pixels are lost: one side
/// becomes longer.
pub fn squared((w, h): (u32, u32), (x, y): (u32, u32)) -> (u32, u32) {
    // (Even, as the encoders need it.)
    let longer = |v: u32, by: u32, of: u32| (v as f64 * by as f64 / of as f64 / 2.).round() as u32 * 2;
    match x.cmp(&y) {
        std::cmp::Ordering::Greater => (longer(w, x, y), h),
        std::cmp::Ordering::Less => (w, longer(h, y, x)),
        std::cmp::Ordering::Equal => (w, h),
    }
}

/// Gives the next bits of `d` as a number.
fn bits(d: &[u8]) -> impl Fn(usize) -> Option<u32> + '_ {
    let at = std::cell::Cell::new(0usize);
    move |n| {
        (0..n).try_fold(0, |v, _| {
            let i = at.replace(at.get() + 1);
            Some(v << 1 | u32::from(d.get(i / 8)? >> (7 - i % 8) & 1))
        })
    }
}

/// What a picture of VP9 says of itself: its colour standard as H.264 numbers them, and its size. Neither
/// has to be there: a picture can be like an earlier one.
fn vp9(picture: &[u8]) -> Option<(Option<u8>, Option<(u32, u32)>)> {
    let bits = bits(picture);
    let begins = || Some(bits(24)? == 0x49_8342);
    let side = || Some(bits(16)? + 1);
    let (mark, low, high) = (bits(2)?, bits(1)?, bits(1)?);
    let profile = low + 2 * high;
    if profile == 3 {
        bits(1)?;
    }
    // (One that was stored before is shown.)
    if mark != 2 || bits(1)? == 1 {
        return None;
    }
    let (later, shown, alone) = (bits(1)? == 1, bits(1)? == 1, bits(1)? == 1);
    let mut matrix = None;
    if later {
        let inside = !shown && bits(1)? == 1;
        if !alone {
            bits(2)?;
        }
        if inside {
            if !begins()? {
                return None;
            }
            // (How they're stored is only said in the kinds after the first.)
            if profile > 0 {
                colours(&bits, profile)?;
            }
            bits(8)?;
        } else {
            // Which earlier pictures it looks back to, and whether it's as large as one of them.
            bits(8 + 3 * 4)?;
            for _ in 0..3 {
                if bits(1)? == 1 {
                    return Some((None, None));
                }
            }
        }
    } else {
        if !begins()? {
            return None;
        }
        matrix = colours(&bits, profile)?;
    }
    Some((matrix, Some((side()?, side()?))))
}

/// The part of `vp9` about colours.
fn colours(bits: &impl Fn(usize) -> Option<u32>, profile: u32) -> Option<Option<u8>> {
    if profile >= 2 {
        bits(1)?;
    }
    let kind = bits(3)?;
    // (Its range, and how much less there is of colour than of brightness.)
    bits(match (kind, profile % 2) {
        (7, 0) => 0,
        (7, _) => 1,
        (_, 0) => 1,
        _ => 4,
    })?;
    Some([None, Some(6), Some(1), Some(6), Some(7), Some(9), None, Some(0)][kind as usize])
}

pub fn vp9_matrix(picture: &[u8]) -> Option<u8> {
    vp9(picture)?.0
}

pub fn vp9_size(picture: &[u8]) -> Option<(u32, u32)> {
    vp9(picture)?.1
}

/// What's between the start codes. (Only Windows gives H.264 that way.)
#[cfg_attr(not(windows), allow(dead_code))]
pub fn units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let starts: Vec<usize> = data.windows(3).enumerate().filter(|w| w.1 == [0, 0, 1]).map(|w| w.0).collect();
    let ends: Vec<usize> = starts.iter().skip(1).copied().chain([data.len()]).collect();
    starts.into_iter().zip(ends).map(|(from, to)| {
        let unit = &data[from + 3..to];
        &unit[..unit.iter().rposition(|b| *b != 0).map_or(0, |n| n + 1)]
    })
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn first_unit(head: &[u8]) -> Option<&[u8]> {
    units(head).find(|u| u.first().is_some_and(|b| b & 0x1F == 7))
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn h264_says(head: &[u8]) -> Option<rusty_h264_decoder::StreamInfo> {
    rusty_h264_decoder::StreamInfo::parse(first_unit(head)?).ok()
}

/// Whether columns on the left or rows at the top aren't shown.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn starts_inside(head: &[u8]) -> bool {
    first_unit(head).is_some_and(|u| rusty_h264_decoder::Sps::parse(&unescaped(&u[1..])).is_ok_and(|s| s.frame_crop_left + s.frame_crop_top > 0))
}

/// The shape of pixels that the first unit of an H.264 file says.
pub fn h264_shape(unit: &[u8]) -> Option<(u32, u32)> {
    h264_looks(unit)?.0
}

/// What the first unit of an H.264 file says about its light, see `Marks`.
pub fn h264_transfer(unit: &[u8]) -> Option<u8> {
    h264_looks(unit)?.1
}

/// The shape of its pixels and what they mean as light, as far as it says it.
#[allow(clippy::type_complexity)]
fn h264_looks(unit: &[u8]) -> Option<(Option<(u32, u32)>, Option<u8>)> {
    let d = unescaped(unit.get(1..)?);
    let bits = bits(&d);
    // Numbers of any length: as many bits as zeros come before the first one.
    let number = || {
        let mut zeros = 0;
        while bits(1)? == 0 {
            zeros += 1;
        }
        (zeros < 32).then(|| Some(((1u64 << zeros) - 1) as u32 + bits(zeros)?))?
    };
    let numbers = |n: u32| (0..n).try_for_each(|_| number().map(|_| ()));
    let profile = bits(8)?;
    bits(16)?;
    number()?;
    if [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135].contains(&profile) {
        let colours = number()?;
        if colours == 3 {
            bits(1)?;
        }
        numbers(2)?;
        bits(1)?;
        if bits(1)? == 1 {
            for list in 0..if colours == 3 { 12 } else { 8 } {
                if bits(1)? == 0 {
                    continue;
                }
                // (Each is the difference to the last one; at zero the rest isn't stored.)
                let mut last = 8;
                for _ in 0..if list < 6 { 16 } else { 64 } {
                    let v = number()? as i64;
                    last = (last + if v % 2 == 1 { (v + 1) / 2 } else { -v / 2 }).rem_euclid(256);
                    if last == 0 {
                        break;
                    }
                }
            }
        }
    }
    number()?;
    match number()? {
        0 => numbers(1)?,
        1 => {
            bits(1)?;
            numbers(2)?;
            numbers(number()?.min(255))?;
        }
        _ => {}
    }
    number()?;
    bits(1)?;
    numbers(2)?;
    if bits(1)? == 0 {
        bits(1)?;
    }
    bits(1)?;
    if bits(1)? == 1 {
        numbers(4)?;
    }
    // Whether it says how it's to look.
    if bits(1)? == 0 {
        return None;
    }
    const KNOWN: [(u32, u32); 16] = [(1, 1), (12, 11), (10, 11), (16, 11), (40, 33), (24, 11), (20, 11), (32, 11), (80, 33), (18, 11), (15, 11), (64, 33), (160, 99), (4, 3), (3, 2), (2, 1)];
    let shaped = match if bits(1)? == 1 { bits(8)? } else { 0 } {
        255 => shape(bits(16)?, bits(16)?),
        n => (n as usize).checked_sub(1).and_then(|n| KNOWN.get(n)).and_then(|s| shape(s.0, s.1)),
    };
    let light = || {
        // (Whether edges may be left out. Then the kind of picture and its range, and which colours it has.)
        if bits(1)? == 1 {
            bits(1)?;
        }
        (bits(1)? == 1 && bits(4).and(bits(1))? == 1).then(|| bits(8).and(bits(8)))?.map(|n| n as u8)
    };
    Some((shaped, light()))
}

/// A unit of H.264 without the fillers in it: a 3 after two zeros is only there so that they aren't taken
/// for the start of the next one.
pub fn unescaped(unit: &[u8]) -> Vec<u8> {
    let mut zeros = 0;
    let mut out = unit.to_vec();
    out.retain(|&b| {
        let filler = zeros >= 2 && b == 3;
        zeros = if b == 0 { zeros + 1 } else { 0 };
        !filler
    });
    out
}

/// Those of an MKV or WebM file. None: it's no such file.
fn mkv(path: &Path) -> Option<Marks> {
    let tracks = first(path, &[], |id, _| id == TRACKS, 64 << 20)?;
    let track = elements(&tracks).filter(|e| e.0 == 0xAE).map(|e| e.1).find(|t| uint(t, 0x83) == Some(1))?;
    let video = inside(track, 0xE0)?;
    let matrix = inside(video, 0x55B0).and_then(|c| uint(c, 0x55B1)).and_then(|m| u8::try_from(m).ok()).filter(|m| *m != 2);
    let matrix = matrix.or_else(|| {
        let nth = uint(track, 0xD7).filter(|_| inside(track, 0x86) == Some(b"V_VP9"))?;
        let of_it = |id, start: &[u8]| [BLOCK, SIMPLE_BLOCK].contains(&id) && number(start, false).is_some_and(|n| n.0 == nth);
        let block = first(path, &[CLUSTER, GROUP], of_it, 64)?;
        // (Its track, its time and what kind of block it is.)
        vp9_matrix(block.get(number(&block, false)?.1 + 3..)?).or_else(|| {
            // The one that mostly goes with its colours.
            match inside(video, 0x55B0).and_then(|c| uint(c, 0x55BB))? {
                1 => Some(1),
                5 | 6 => Some(6),
                _ => None,
            }
        })
    });
    let light = inside(video, 0x55B0).and_then(|c| uint(c, 0x55BA)).and_then(|t| u8::try_from(t).ok()).filter(|t| *t != 2);
    // (An H.264 track has the head of an MP4 with it.)
    let transfer = light.or_else(|| h264_transfer(inside(track, 0x63A2).filter(|_| inside(track, 0x86) == Some(b"V_MPEG4/ISO/AVC"))?.get(8..)?));
    // A flat picture (0) can be mirrored and then turned; anything else is a view all around.
    let turn = inside(video, 0x7670).filter(|p| uint(p, 0x7671).unwrap_or(0) == 0).map_or(0, |p| {
        let [yaw, pitch, roll] = [0x7673, 0x7674, 0x7675].map(|id| float(p, id).unwrap_or(0.));
        let quarters = -roll / 90.;
        if pitch != 0. || ![0., 180.].contains(&yaw.abs()) || (quarters - quarters.round()).abs() > 0.01 {
            return 0;
        }
        quarters.round().rem_euclid(4.) as u8 + if yaw == 0. { 0 } else { crate::gpu::MIRRORED }
    });
    // The size it's shown at, in pixels or as a shape. (Where edges are left out, that's of the rest.)
    let shape = || {
        let [w, h, across, down] = [0xB0, 0xBA, 0x54B0, 0x54BA].map(|id| uint(video, id).and_then(|v| u32::try_from(v).ok()));
        let cut = [0x54AA, 0x54BB, 0x54CC, 0x54DD].iter().any(|&id| uint(video, id).unwrap_or(0) > 0);
        if cut || ![0, 3].contains(&uint(video, 0x54B2).unwrap_or(0)) {
            return None;
        }
        self::shape(across?.checked_mul(h?)?, down?.checked_mul(w?)?)
    };
    Some(Marks { turn, matrix, transfer, shape: shape() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_get_square_pixels() {
        assert_eq!([(4, 3), (3, 4), (1, 1)].map(|s| squared((720, 576), s)), [(960, 576), (720, 768), (720, 576)]);
        assert_eq!([shape(1920, 1917), shape(64, 45), shape(1, 0), shape(0, 1), shape(9, 2)], [Some((1, 1)), Some((64, 45)), None, None, None]);
    }

    #[test]
    fn vp9_pictures_say_their_size() {
        // (As 0 and 1, padded to whole bytes.)
        let picture = |parts: &[&str]| {
            let all = parts.concat();
            all.as_bytes().chunks(8).map(|c| c.iter().enumerate().fold(0, |b, (n, v)| b | (v - b'0') << (7 - n))).collect::<Vec<u8>>()
        };
        let begins = format!("{:024b}", 0x49_8342);
        let size = format!("{:016b}{:016b}", 1279, 719);
        let all = Some((1280, 720));
        // One of its own, in the first kind and in the one with more bits and colours.
        assert_eq!(vp9(&picture(&["10000", "010", &begins, "0100", &size])), Some((Some(1), all)));
        assert_eq!(vp9(&picture(&["1011", "00", "010", &begins, "1", "1010", "110", &size])), Some((Some(9), all)));
        // One that looks back: with a size of its own, as large as another one, and one that is not shown.
        let back = ["10000", "110", "00", "00000001", "000000100100"];
        assert_eq!(vp9(&picture(&[&back[..], &["000", &size]].concat())), Some((None, all)));
        assert_eq!(vp9(&picture(&[&back[..], &["01", &size]].concat())), Some((None, None)));
        assert_eq!(vp9(&picture(&["10000", "100", "1", "00", &begins, "00000001", &size])), Some((None, all)));
        // An earlier one shown again, one that is cut short, and none at all.
        assert_eq!([picture(&["10001", "000"]), picture(&["10000", "010", &begins, "0100"]), vec![0; 20]].map(|p| vp9(&p)), [None; 3]);
    }

    #[test]
    fn sizes_and_ids_are_read() {
        assert_eq!(number(&[0x1A, 0x45, 0xDF, 0xA3], true), Some((0x1A45_DFA3, 4)));
        assert_eq!(number(&[0x82], false), Some((2, 1)));
        assert_eq!(number(&[1, 0, 0, 0, 0, 0, 1, 2], false), Some((258, 8)));
        // Not known, cut short, and no number at all.
        assert_eq!(number(&[0xFF], false), None);
        assert_eq!(number(&[0x40], false), None);
        assert_eq!(number(&[0; 9], false), None);
        assert_eq!(elements(&[0xAE, 0x81, 7, 0xAE, 0x85, 1]).collect::<Vec<_>>(), [(0xAE, &[7u8][..])]);
    }
}
