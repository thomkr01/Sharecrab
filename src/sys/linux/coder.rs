//! What makes a video's pictures small. `best` is the one place that chooses it: a new way, such as a
//! graphics card's encoder, or another kind of video, is added there.

use crate::movie::Codec;
use nanocodec::encoder::TimingSignal;
use nanocodec::common::colour::{ColourDescription, ColourInfo};
use nanocodec::{h264::H264Backend, preset_params, Encoder, EncoderConfig, FrameRate, RateControlConfig, RawFrame, StreamSignal};

/// One picture as it goes into a file.
pub struct Coded {
    /// Its units, each after its length (4 bytes). Empty: it's the same picture as before.
    pub data: Vec<u8>,
    pub key: bool,
}

/// The parameter sets of a video: those of the sequence and those of its pictures.
#[derive(Default, Debug, PartialEq)]
pub struct Sets {
    pub sequence: Vec<Vec<u8>>,
    pub picture: Vec<Vec<u8>>,
}

pub trait Coder {
    fn name(&self) -> String;

    /// The next picture (NV12) and its time in 100 ns.
    fn picture(&mut self, nv12: &[u8], time: i64) -> Result<Coded, String>;

    /// The next picture becomes a key picture: a video can begin there.
    fn key_picture(&mut self);

    /// What a player needs before the first picture; known from the first key picture on.
    fn sets(&self) -> &Sets;
}

/// A coder for pictures of this size.
pub fn best(codec: Codec, w: u32, h: u32, fps: u32, kbps: u32) -> Result<Box<dyn Coder>, String> {
    match codec {
        Codec::H264 => Ok(Box::new(Built::new(w, h, fps, kbps)?)),
        _ => Err("Nothing here makes this kind of video".into()),
    }
}

/// Seconds from one key picture to the next. (A video is cut at them without loss, and playing jumps to them.)
const KEYS: u32 = 2;

/// Our own H.264 encoder.
struct Built {
    encoder: Encoder<H264Backend>,
    size: (usize, usize),
    sets: Sets,
}

impl Built {
    fn new(w: u32, h: u32, fps: u32, kbps: u32) -> Result<Built, String> {
        let bt709 = ColourDescription::BT709;
        let config = EncoderConfig {
            codec: nanocodec::Codec::H264,
            width: w as usize,
            height: h as usize,
            frame_rate: FrameRate { num: fps, den: 1 },
            quantizer: 28,
            intra_period: fps * KEYS,
            block_log2: 4,
            key_qp_offset: None,
            temporal_layers: 1,
            signal: StreamSignal { colour: ColourInfo { description: Some(bt709), full_range: false }, timing: TimingSignal::Variable },
            params: preset_params(nanocodec::Codec::H264, 1, "veryfast").map_err(|e| e.to_string())?,
        };
        let mut encoder = Encoder::new(config).map_err(|e| format!("The video encoder doesn't accept this size ({w}x{h}): {e}"))?;
        encoder.set_rate_control(RateControlConfig::new(u64::from(kbps) * 1000)).map_err(|e| e.to_string())?;
        Ok(Built { encoder, size: (w as usize, h as usize), sets: Sets::default() })
    }
}

impl Coder for Built {
    fn name(&self) -> String {
        "Sharecrab's own H.264 encoder".into()
    }

    fn picture(&mut self, nv12: &[u8], time: i64) -> Result<Coded, String> {
        let (w, h) = self.size;
        let raw = RawFrame::packed_nv12(nv12, w, h).map_err(|e| e.to_string())?;
        let coded = self.encoder.encode_raw_at(&raw, time / 10).map_err(|e| e.to_string())?;
        let (data, key) = units_with_lengths(&coded.data, &mut self.sets);
        Ok(Coded { data, key })
    }

    fn key_picture(&mut self) {
        self.encoder.request_keyframe();
    }

    fn sets(&self) -> &Sets {
        &self.sets
    }
}

/// A picture as an encoder gives it (units after start codes) in the way files have it, and whether it's a
/// key picture. The parameter sets go into `sets`.
fn units_with_lengths(stream: &[u8], sets: &mut Sets) -> (Vec<u8>, bool) {
    let (mut out, mut key) = (Vec::with_capacity(stream.len() + 16), false);
    let keep = |all: &mut Vec<Vec<u8>>, set: &[u8]| {
        if !all.iter().any(|s| s == set) {
            all.push(set.to_vec());
        }
    };
    for unit in units(stream) {
        match unit[0] & 0x1F {
            7 => keep(&mut sets.sequence, unit),
            8 => keep(&mut sets.picture, unit),
            // (The end of a picture is told by the file.)
            9 => {}
            kind => {
                key |= kind == 5;
                out.extend((unit.len() as u32).to_be_bytes());
                out.extend(unit);
            }
        }
    }
    (out, key)
}

/// The units between start codes (0 0 1), without the zeros around them.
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
        let (data, key) = units_with_lengths(&stream, &mut sets);
        assert!(key);
        assert_eq!(data, [&[0, 0, 0, 6, 0x65, 9, 0, 0, 3, 1][..], &[0, 0, 0, 2, 0x65, 8]].concat());
        assert_eq!(sets, Sets { sequence: vec![vec![0x67, 77, 0, 42]], picture: vec![vec![0x68, 1], vec![0x68, 2]] });
        // Each key picture has them again.
        units_with_lengths(&stream, &mut sets);
        assert_eq!((sets.sequence.len(), sets.picture.len()), (1, 2));
        assert_eq!(units_with_lengths(&[], &mut sets), (vec![], false));
    }
}
