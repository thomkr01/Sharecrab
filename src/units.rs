//! The units that H.264 and H.265 pictures are made of. An encoder puts a start code before each one, and a
//! file has their lengths, with what describes the video in its head.

/// What describes a video: what holds for all of it, and what holds for its pictures.
#[derive(Default, Debug, PartialEq)]
pub struct Sets {
    #[cfg(any(windows, feature = "hevc"))]
    pub whole: Vec<Vec<u8>>,
    pub sequence: Vec<Vec<u8>>,
    #[cfg(any(windows, test, feature = "h264", feature = "hevc"))]
    pub picture: Vec<Vec<u8>>,
}

/// The configuration of an H.264 track (`avcC`), from its parameter sets: those of the sequence and those
/// of the pictures. None without them.
#[cfg(any(windows, test, feature = "h264"))]
pub fn avc_config(sequence: &[Vec<u8>], picture: &[Vec<u8>]) -> Option<Vec<u8>> {
    let first = sequence.first().filter(|s| s.len() > 3 && !picture.is_empty())?;
    let mut c = vec![1, first[1], first[2], first[3], 0xFF];
    let all = |c: &mut Vec<u8>, sets: &[Vec<u8>]| {
        for set in sets {
            c.extend((set.len() as u16).to_be_bytes());
            c.extend(set);
        }
    };
    c.push(0xE0 | u8::try_from(sequence.len()).ok().filter(|n| *n < 32)?);
    all(&mut c, sequence);
    c.push(picture.len().try_into().ok()?);
    all(&mut c, picture);
    // High and above also say how pictures are stored: 4:2:0 with 8 bits.
    if ![66, 77, 88].contains(&first[1]) {
        c.extend([0xFD, 0xF8, 0xF8, 0]);
    }
    Some(crate::mp4file::sized(b"avcC", &[&c]))
}

/// The configuration of an H.265 track (`hvcC`): 4:2:0 with 8 bits.
#[cfg(any(windows, feature = "hevc"))]
pub fn hevc_config(sets: &Sets) -> Option<Vec<u8>> {
    // (Without the zeros' guards: the profile and the level come early.)
    let mut plain: Vec<u8> = Vec::new();
    for &b in sets.sequence.first()?.iter().take(32) {
        if b != 3 || !plain.ends_with(&[0, 0]) {
            plain.push(b);
        }
    }
    let first = *plain.get(2)?;
    let layers = (first >> 1 & 7) + 1;
    let mut c = vec![1];
    c.extend(plain.get(3..15)?);
    c.extend([0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0, layers << 3 | (first & 1) << 2 | 3, 3]);
    for (kind, all) in [(32, &sets.whole), (33, &sets.sequence), (34, &sets.picture)] {
        c.push(0x80 | kind);
        c.extend((all.len() as u16).to_be_bytes());
        for set in all {
            c.extend((set.len() as u16).to_be_bytes());
            c.extend(set);
        }
    }
    Some(crate::mp4file::sized(b"hvcC", &[&c]))
}

pub fn keep(all: &mut Vec<Vec<u8>>, set: &[u8]) {
    if !all.iter().any(|s| s == set) {
        all.push(set.to_vec());
    }
}

/// A picture as an encoder gives it (units after start codes) in the way files have it, and whether it's a
/// key picture. The parameter sets go into `sets`. H.265 numbers its units in another way than H.264.
#[cfg(any(windows, test, feature = "h264", feature = "hevc"))]
pub fn units_with_lengths(stream: &[u8], sets: &mut Sets, h264: bool) -> (Vec<u8>, bool) {
    let (mut out, mut key) = (Vec::with_capacity(stream.len() + 16), false);
    for unit in units(stream) {
        let kind = if h264 { unit[0] & 0x1F } else { unit[0] >> 1 & 0x3F };
        match (h264, kind) {
            #[cfg(any(windows, feature = "hevc"))]
            (false, 32) => keep(&mut sets.whole, unit),
            (true, 7) | (false, 33) => keep(&mut sets.sequence, unit),
            (true, 8) | (false, 34) => keep(&mut sets.picture, unit),
            // (The end of a picture is told by the file.)
            (true, 9) | (false, 35) => {}
            _ => {
                key |= if h264 { kind == 5 } else { (16..=21).contains(&kind) };
                out.extend((unit.len() as u32).to_be_bytes());
                out.extend(unit);
            }
        }
    }
    (out, key)
}

/// The units between start codes (0 0 1), without the zeros around them.
#[cfg(any(windows, test, feature = "h264", feature = "hevc"))]
fn units(stream: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= stream.len() {
        // (Most bytes are over 1, and then no start code can begin at the next two.)
        if stream[i + 2] > 1 {
            i += 3;
        } else if stream[i..i + 3] == [0, 0, 1] {
            starts.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends: Vec<usize> = starts.iter().skip(1).copied().chain([stream.len()]).collect();
    starts.into_iter().zip(ends).filter_map(|(from, to)| {
        let unit = &stream[from + 3..to];
        let end = unit.iter().rposition(|b| *b != 0)? + 1;
        Some(&unit[..end])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_codes_become_lengths() {
        let mut sets = Sets::default();
        let stream = [&[0, 0, 0, 1, 0x67, 77, 0, 42][..], &[0, 0, 0, 1, 0x68, 1], &[0, 0, 0, 1, 0x68, 2], &[0, 0, 1, 0x65, 9, 0, 0, 3, 1], &[0, 0, 0, 1, 0x65, 8]].concat();
        let (data, key) = units_with_lengths(&stream, &mut sets, true);
        assert!(key);
        assert_eq!(data, [&[0, 0, 0, 6, 0x65, 9, 0, 0, 3, 1][..], &[0, 0, 0, 2, 0x65, 8]].concat());
        assert_eq!(sets, Sets { sequence: vec![vec![0x67, 77, 0, 42]], picture: vec![vec![0x68, 1], vec![0x68, 2]], ..Default::default() });
        // Each key picture has them again.
        units_with_lengths(&stream, &mut sets, true);
        assert_eq!((sets.sequence.len(), sets.picture.len()), (1, 2));
        assert_eq!(units_with_lengths(&[], &mut sets, true), (vec![], false));
    }
}
