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
}

/// The marks of a video's first picture track.
pub fn of(path: &Path) -> Marks {
    crate::mp4meta::marks(path).or_else(|| mkv(path)).unwrap_or_default()
}

const SEGMENT: u32 = 0x1853_8067;
const TRACKS: u32 = 0x1654_AE6B;

/// The number at the start of `d` and its length. The first byte's zeros say how long it is; they
/// stay in it for an id (`whole`). None for a size that isn't known, too.
fn number(d: &[u8], whole: bool) -> Option<(u64, usize)> {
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
fn elements(mut d: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let (id, size, at) = head(d)?;
        let end = at.checked_add(usize::try_from(size).ok()?)?;
        let body = d.get(at..end)?;
        d = &d[end..];
        Some((id, body))
    })
}

fn inside(d: &[u8], id: u32) -> Option<&[u8]> {
    elements(d).find(|e| e.0 == id).map(|e| e.1)
}

fn uint(d: &[u8], id: u32) -> Option<u64> {
    inside(d, id).filter(|v| v.len() <= 8).map(|v| v.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
}

fn float(d: &[u8], id: u32) -> Option<f64> {
    let v = inside(d, id)?;
    Some(match v.len() {
        4 => f32::from_be_bytes(v.try_into().ok()?).into(),
        8 => f64::from_be_bytes(v.try_into().ok()?),
        _ => 0.,
    })
}

/// The file's list of tracks.
fn tracks(path: &Path) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut at = 0u64;
    // (They come early. A damaged file could have any number of parts before them.)
    for _ in 0..10_000 {
        f.seek(SeekFrom::Start(at)).ok()?;
        let mut first = Vec::new();
        f.by_ref().take(12).read_to_end(&mut first).ok()?;
        if at == 0 && !first.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
            return None;
        }
        // (The size of the segment often isn't known. What's in it is looked into in any case.)
        if first.starts_with(&SEGMENT.to_be_bytes()) {
            at += 4 + u64::from(first.get(4)?.leading_zeros()) + 1;
            continue;
        }
        let (id, size, long) = head(&first)?;
        at += long as u64;
        if id == TRACKS {
            let mut d = Vec::new();
            f.seek(SeekFrom::Start(at)).ok()?;
            f.take(size.min(64 << 20)).read_to_end(&mut d).ok()?;
            return Some(d);
        }
        at = at.checked_add(size)?;
    }
    None
}

/// A unit of H.264 without the fillers in it: a 3 after two zeros is only there so that they aren't taken
/// for the start of the next one.
#[cfg(windows)]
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
    let tracks = tracks(path)?;
    let track = elements(&tracks).filter(|e| e.0 == 0xAE).map(|e| e.1).find(|t| uint(t, 0x83) == Some(1))?;
    let video = inside(track, 0xE0)?;
    let matrix = inside(video, 0x55B0).and_then(|c| uint(c, 0x55B1)).and_then(|m| u8::try_from(m).ok()).filter(|m| *m != 2);
    // A flat picture (0) can be mirrored and then turned; anything else is a view all around.
    let turn = inside(video, 0x7670).filter(|p| uint(p, 0x7671).unwrap_or(0) == 0).map_or(0, |p| {
        let [yaw, pitch, roll] = [0x7673, 0x7674, 0x7675].map(|id| float(p, id).unwrap_or(0.));
        let quarters = -roll / 90.;
        if pitch != 0. || ![0., 180.].contains(&yaw.abs()) || (quarters - quarters.round()).abs() > 0.01 {
            return 0;
        }
        quarters.round().rem_euclid(4.) as u8 + if yaw == 0. { 0 } else { crate::gpu::MIRRORED }
    });
    Some(Marks { turn, matrix })
}

#[cfg(test)]
mod tests {
    use super::*;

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
