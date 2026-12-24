//! What makes a video's pictures small. `best` is the one place that chooses it: a new way, such as a
//! graphics card's encoder, or another kind of video, is added there.

use super::reader::av1_units;
use super::turns::{Encode, Takes, Turns};
use crate::movie::Codec;
#[cfg(feature = "h264")]
use crate::mp4file::avc_config;
use crate::mp4file::sized;
use nanocodec::encoder::TimingSignal;
use nanocodec::common::colour::{ColourDescription, ColourInfo};
use nanocodec::{av1::Av1Backend, preset_params, vp9::Vp9Backend, CodecBackend, Encoder, EncoderConfig, FrameRate, RateControlConfig, RawFrame, StreamSignal};

/// One picture as it goes into a file.
pub use super::turns::Done as Coded;

/// What describes a video: what holds for all of it, and what holds for its pictures.
#[derive(Default, Debug, PartialEq)]
struct Sets {
    #[cfg(feature = "hevc")]
    whole: Vec<Vec<u8>>,
    sequence: Vec<Vec<u8>>,
    #[cfg(any(feature = "h264", feature = "hevc"))]
    picture: Vec<Vec<u8>>,
}

pub trait Coder {
    fn name(&self) -> String;

    /// The next picture (NV12) and its time in 100 ns. Gives those that are done by now, in order: some of the
    /// ones before it, with their units as an MP4 has them. (No data: it's the same picture as before.)
    fn picture(&mut self, nv12: Vec<u8>, time: i64) -> Result<Vec<Coded>, String>;

    /// Waits for all that aren't done yet, and says why some are missing, if any are.
    fn rest(&mut self) -> (Vec<Coded>, Option<String>);

    /// A buffer for a picture, which can be one from before.
    fn spare(&mut self) -> Vec<u8>;

    /// The next picture becomes a key picture: a video can begin there.
    fn key_picture(&mut self);

    /// What the pictures are called in an MP4, and what a player needs before the first one: known from the
    /// first key picture on. (A WebM needs none.)
    fn config(&self) -> Option<(&'static [u8; 4], Vec<u8>)>;
}

/// A coder for pictures of this size.
pub fn best(codec: Codec, w: u32, h: u32, fps: u32, kbps: u32) -> Result<Box<dyn Coder>, String> {
    of(codec, w, h, fps, kbps, Takes::AsNeeded)
}

/// One that takes little of the computer.
pub fn lean(codec: Codec, w: u32, h: u32, fps: u32, kbps: u32) -> Result<Box<dyn Coder>, String> {
    of(codec, w, h, fps, kbps, Takes::Little)
}

fn of(codec: Codec, w: u32, h: u32, fps: u32, kbps: u32, takes: Takes) -> Result<Box<dyn Coder>, String> {
    match codec {
        #[cfg(feature = "h264")]
        Codec::H264 => Ok(Box::new(Built::new::<nanocodec::h264::H264Backend>(nanocodec::Codec::H264, w, h, fps, kbps, takes)?)),
        Codec::Av1 => Ok(Box::new(Built::new::<Av1Backend>(nanocodec::Codec::Av1, w, h, fps, kbps, takes)?)),
        Codec::Vp9 => Ok(Box::new(Built::new::<Vp9Backend>(nanocodec::Codec::Vp9, w, h, fps, kbps, takes)?)),
        #[cfg(feature = "hevc")]
        Codec::Hevc => Ok(Box::new(Built::new::<nanocodec::hevc::HevcBackend>(nanocodec::Codec::Hevc, w, h, fps, kbps, takes)?)),
        _ => Err("Nothing here makes this kind of video".into()),
    }
}

/// What makes this kind of video here, if anything does.
pub fn makes(codec: Codec) -> Option<String> {
    best(codec, 640, 360, 30, 1000).ok().map(|c| c.name())
}

/// Seconds from one key picture to the next. (A video is cut at them without loss, and playing jumps to them.)
const KEYS: u32 = 2;

/// Our own encoders, several of the same kind for one video when it needs them.
struct Built {
    turns: Turns,
    codec: nanocodec::Codec,
    key_wanted: bool,
    sets: Sets,
}

impl Built {
    fn new<B: CodecBackend + 'static>(codec: nanocodec::Codec, w: u32, h: u32, fps: u32, kbps: u32, takes: Takes) -> Result<Self, String> {
        let turns = Turns::new(move || encoder::<B>(codec, w, h, fps, kbps), (w * h) as usize * 3 / 2, 10_000_000 / i64::from(fps), (fps * KEYS) as usize, takes)?;
        Ok(Built { turns, codec, key_wanted: false, sets: Sets::default() })
    }

    /// The pictures as a file has them.
    fn whole(&mut self, mut done: Vec<Coded>) -> Vec<Coded> {
        for c in &mut done {
            (c.data, c.key) = match self.codec {
                nanocodec::Codec::Av1 => av1_picture(&c.data, &mut self.sets),
                #[cfg(any(feature = "h264", feature = "hevc"))]
                nanocodec::Codec::H264 | nanocodec::Codec::Hevc => units_with_lengths(&c.data, &mut self.sets, self.codec == nanocodec::Codec::H264),
                // (A WebM has VP9 as it comes.)
                _ => continue,
            };
        }
        done
    }
}

/// One encoder for pictures of this size.
fn encoder<B: CodecBackend + 'static>(codec: nanocodec::Codec, w: u32, h: u32, fps: u32, kbps: u32) -> Result<Encode, String> {
    let bt709 = ColourDescription::BT709;
    let mut params = preset_params(codec, 1, if codec == nanocodec::Codec::Hevc { "faster" } else { "veryfast" }).map_err(|e| e.to_string())?;
    // (A picture that is the same as before is a few bytes in the file. Otherwise it would be missing there.)
    params.set("hold.code_skip", 1.);
    let config = EncoderConfig {
        codec,
        width: w as usize,
        height: h as usize,
        frame_rate: FrameRate { num: fps, den: 1 },
        quantizer: 28,
        intra_period: fps * KEYS,
        // (The largest blocks: 16 pixels in H.264, 64 in the newer ones.)
        block_log2: if codec == nanocodec::Codec::H264 { 4 } else { 6 },
        key_qp_offset: None,
        temporal_layers: 1,
        signal: StreamSignal { colour: ColourInfo { description: Some(bt709), full_range: false }, timing: TimingSignal::Variable },
        params,
    };
    let mut encoder = Encoder::<B>::new(config).map_err(|e| format!("The video encoder doesn't accept this size ({w}x{h}): {e}"))?;
    encoder.set_rate_control(RateControlConfig::new(u64::from(kbps) * 1000)).map_err(|e| e.to_string())?;
    Ok(Box::new(move |nv12, time, key| {
        if key {
            encoder.request_keyframe();
        }
        let raw = RawFrame::packed_nv12(nv12, w as usize, h as usize).map_err(|e| e.to_string())?;
        let coded = encoder.encode_raw_at(&raw, time / 10).map_err(|e| e.to_string())?;
        Ok((coded.data, coded.metadata.frame_type == nanocodec::FrameType::Key))
    }))
}

impl Coder for Built {
    fn name(&self) -> String {
        let kind = match self.codec {
            nanocodec::Codec::H264 => "H.264",
            nanocodec::Codec::Vp9 => "VP9",
            nanocodec::Codec::Av1 => "AV1",
            _ => "H.265",
        };
        format!("Sharecrab's own {kind} encoder")
    }

    fn picture(&mut self, nv12: Vec<u8>, time: i64) -> Result<Vec<Coded>, String> {
        let key = std::mem::take(&mut self.key_wanted);
        let done = self.turns.put(nv12, time, key)?;
        Ok(self.whole(done))
    }

    fn rest(&mut self) -> (Vec<Coded>, Option<String>) {
        let (done, why) = self.turns.rest();
        (self.whole(done), why)
    }

    fn spare(&mut self) -> Vec<u8> {
        self.turns.spare()
    }

    fn key_picture(&mut self) {
        self.key_wanted = true;
    }

    fn config(&self) -> Option<(&'static [u8; 4], Vec<u8>)> {
        match self.codec {
            #[cfg(feature = "h264")]
            nanocodec::Codec::H264 => Some((b"avc1", avc_config(&self.sets.sequence, &self.sets.picture)?)),
            nanocodec::Codec::Av1 => Some((b"av01", av1_config(self.sets.sequence.first()?)?)),
            #[cfg(feature = "hevc")]
            nanocodec::Codec::Hevc => Some((b"hvc1", hevc_config(&self.sets)?)),
            _ => None,
        }
    }
}

/// The same for AV1, whose units stay as they are. The mark of a new picture has no place in an MP4, and
/// no player needs the encoder's notes about itself.
fn av1_picture(stream: &[u8], sets: &mut Sets) -> (Vec<u8>, bool) {
    let (mut out, mut key) = (Vec::with_capacity(stream.len()), false);
    for (kind, unit) in av1_units(stream).filter(|u| ![2, 5].contains(&u.0)) {
        if kind == 1 {
            key = true;
            keep(&mut sets.sequence, unit);
        }
        out.extend(unit);
    }
    (out, key)
}

/// The configuration of an AV1 track (`av1C`), from the unit that describes all pictures as our encoder
/// writes it: with a clock, without a constant rate.
fn av1_config(first: &[u8]) -> Option<Vec<u8>> {
    let (mut at, head) = (1, first.first()?);
    while first.get(at)? & 0x80 != 0 {
        at += 1;
    }
    let bits = |from: usize, n: usize| (from..from + n).try_fold(0u8, |v, i| Some(v << 1 | first.get(at + 1 + i / 8)? >> (7 - i % 8) & 1));
    // (No still pictures, a clock, no model of the decoder and no delay.)
    if head >> 2 & 1 == 1 || bits(0, 6)? != 1 || bits(70, 3)? != 0 {
        return None;
    }
    let level = bits(90, 5)?;
    let tier = if level > 7 { bits(95, 1)? } else { 0 };
    // (8 bits, 4:2:0.)
    Some(sized(b"av1C", &[&[0x81, level, tier << 7 | 0x0C, 0], first]))
}

/// The configuration of an H.265 track (`hvcC`): 4:2:0 with 8 bits.
#[cfg(feature = "hevc")]
fn hevc_config(sets: &Sets) -> Option<Vec<u8>> {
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
    Some(sized(b"hvcC", &[&c]))
}

fn keep(all: &mut Vec<Vec<u8>>, set: &[u8]) {
    if !all.iter().any(|s| s == set) {
        all.push(set.to_vec());
    }
}

/// A picture as an encoder gives it (units after start codes) in the way files have it, and whether it's a
/// key picture. The parameter sets go into `sets`. H.265 numbers its units in another way than H.264.
#[cfg(any(feature = "h264", feature = "hevc"))]
fn units_with_lengths(stream: &[u8], sets: &mut Sets, h264: bool) -> (Vec<u8>, bool) {
    let (mut out, mut key) = (Vec::with_capacity(stream.len() + 16), false);
    for unit in units(stream) {
        let kind = if h264 { unit[0] & 0x1F } else { unit[0] >> 1 & 0x3F };
        match (h264, kind) {
            #[cfg(feature = "hevc")]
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
#[cfg(any(feature = "h264", feature = "hevc"))]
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

#[cfg(all(test, feature = "h264"))]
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

    #[test]
    fn a_video_with_missing_pictures_has_a_key_picture_every_two_seconds() {
        // 25 pictures a second where 30 are expected: the encoder's own key pictures and ours are the same ones.
        let mut coder = best(Codec::H264, 64, 64, 30, 500).unwrap();
        let mut done = Vec::new();
        for i in 0..175u32 {
            let px = (0..64 * 64 * 3 / 2).map(|p| (p * i >> 4) as u8).collect();
            done.extend(coder.picture(px, i64::from(i) * 400_000).unwrap());
        }
        done.extend(coder.rest().0);
        let keys: Vec<i64> = done.iter().filter(|d| d.key).map(|d| d.time).collect();
        assert!(keys.len() >= 4 && keys.windows(2).all(|k| k[1] - k[0] > 4_000_000), "{keys:?}");
        assert!(keys.windows(2).all(|k| k[1] - k[0] <= 20_000_000), "{keys:?}");
    }
}
