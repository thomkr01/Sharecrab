//! What makes a video's pictures small. `best` is the one place that chooses it: a new way, such as a
//! graphics card's encoder, or another kind of video, is added there.

use super::cuts::Cuts;
use super::reader::av1_units;
use super::scrolls::Scrolls;
use super::turns::{Encode, Takes, Turns};
use crate::movie::Codec;
use crate::mp4file::sized;
#[cfg(feature = "h264")]
use crate::units::avc_config;
#[cfg(feature = "hevc")]
use crate::units::hevc_config;
#[cfg(any(feature = "h264", feature = "hevc"))]
use crate::units::units_with_lengths;
use crate::units::{keep, Sets};
use nanocodec::encoder::TimingSignal;
use nanocodec::common::colour::{ColourDescription, ColourInfo};
use nanocodec::{av1::Av1Backend, preset_params, vp9::Vp9Backend, CodecBackend, Encoder, EncoderConfig, FrameRate, RateControlConfig, RawFrame, StreamSignal};

/// One picture as it goes into a file.
pub use super::turns::Done as Coded;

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
    cuts: Cuts,
    wide: usize,
    sets: Sets,
}

impl Built {
    fn new<B: CodecBackend + 'static>(codec: nanocodec::Codec, w: u32, h: u32, fps: u32, kbps: u32, takes: Takes) -> Result<Self, String> {
        let turns = Turns::new(move || encoder::<B>(codec, w, h, fps, kbps), (w * h) as usize * 3 / 2, 10_000_000 / i64::from(fps), (fps * KEYS) as usize, takes)?;
        Ok(Built { turns, codec, key_wanted: false, cuts: Cuts::default(), wide: w as usize, sets: Sets::default() })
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
    let mut scrolls = Scrolls::default();
    Ok(Box::new(move |nv12, time, key| {
        if key {
            encoder.request_keyframe();
        }
        let by = scrolls.next(&nv12[..(w * h) as usize], w as usize);
        nc_analysis::motion::expect(by.map(|rows| nc_analysis::Mv::new(0, rows)));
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
        let new = self.cuts.next(&nv12[..nv12.len() / 3 * 2], self.wide, time);
        let key = std::mem::take(&mut self.key_wanted) || new;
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

#[cfg(all(test, feature = "h264"))]
mod tests {
    use super::*;

    #[test]
    fn a_video_with_missing_pictures_has_a_key_picture_every_two_seconds() {
        // 25 pictures a second where 30 are expected: the encoder's own key pictures and ours are the same ones.
        let mut coder = best(Codec::H264, 64, 64, 30, 500).unwrap();
        let mut done = Vec::new();
        for i in 0..175u32 {
            // (It moves by four rows. The same shades: another screen would get a key picture of its own.)
            let px = (0..64 * 64 * 3 / 2).map(|p| ((p + i * 256) % 4096 * 0x9E37 >> 8) as u8).collect();
            done.extend(coder.picture(px, i64::from(i) * 400_000).unwrap());
        }
        done.extend(coder.rest().0);
        let keys: Vec<i64> = done.iter().filter(|d| d.key).map(|d| d.time).collect();
        assert!(keys.len() >= 4 && keys.windows(2).all(|k| k[1] - k[0] > 4_000_000), "{keys:?}");
        assert!(keys.windows(2).all(|k| k[1] - k[0] <= 20_000_000), "{keys:?}");
    }

    #[test]
    fn a_page_that_scrolls_fast_is_not_made_anew_each_time() {
        let (w, h) = (640usize, 368usize);
        // Something like text: dark marks of three pixels in lines, with room between the lines.
        let dot = |x: usize, y: usize| if y % 20 < 13 && (x / 3 * 0x9E37 ^ y / 3 * 0x79B1).wrapping_mul(0x9E37_79B1) >> 16 & 3 == 0 { 30 } else { 235 };
        let page = |scrolled: usize| [(0..w * h).map(|i| dot(i % w, i / w + scrolled)).collect(), vec![128; w * h / 2]].concat();
        for codec in [Codec::H264, Codec::Vp9, Codec::Av1].into_iter().filter(|codec| makes(*codec).is_some()) {
            let mut coder = lean(codec, w as u32, h as u32, 30, 30_000).unwrap();
            let mut done = Vec::new();
            for i in 0..30 {
                done.extend(coder.picture(page(i * 50), i as i64 * 333_333).unwrap());
            }
            done.extend(coder.rest().0);
            let of = |from: usize, to: usize| done[from..to].iter().map(|d| d.data.len()).sum::<usize>();
            let (first, last) = (of(0, 1), of(20, 30) / 10);
            assert!(last * 3 < first, "{codec:?}: {first} bytes for the first picture, then {last} for each");
        }
    }
}
