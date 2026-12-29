//! Reads video files: the pictures of the first picture track and all the sound, about in the order
//! they are stored in. Pictures come in the order they're shown, sound as 48 kHz stereo.

use crate::sound::{Converter, Follows, RATE};
use crate::gpu::Yuv;
use crate::icons::Room;
use crate::marks::Marks;
use crate::mixfirst::Layout;
use crate::mp4read::{Sample, Track};
use crate::playback::{self, eight, Timed, Times};
use nanocodec::{av1, common::{BitDepths, ChromaFormat, ShownPicture}, vp9, PlaneIndex};
use opus_pure::OpusMSDecoder;
use rusty_aac::{config::StreamConfig, AacDecoder};
use rusty_h264_decoder::{StreamInfo, YuvFrame, YuvFrame16};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use symphonia::core::codecs::audio::{well_known::{CODEC_ID_AAC, CODEC_ID_OPUS}, AudioCodecParameters, AudioDecoder};
use symphonia::core::codecs::video::{well_known as video, VideoCodecParameters};
use symphonia::core::formats::FormatReader;
use symphonia::core::packet::Packet as Coded;
use symphonia::core::units::{Duration, TimeBase, Timestamp};

type Answer<T> = Result<T, String>;

const SECOND: i64 = 10_000_000;

/// Sound is decoded from so long before the place it's wanted from: each piece is built on earlier ones.
const RUN_UP: i64 = SECOND / 10;

/// A decoded picture, before it gets the screen's colours.
pub struct Picture {
    /// When it's shown, and how long it stays as far as the file says it (100 ns).
    pub time: i64,
    pub stays: i64,
    frame: YuvFrame,
    look: Look,
}

/// How a stored picture is to look.
#[derive(Clone, Copy)]
struct Look {
    matrix: u8,
    /// What its numbers mean as light, see `Marks`.
    transfer: Option<u8>,
    full: bool,
    turn: u8,
    shape: (u32, u32),
}

pub enum Next {
    Picture(Picture),
    /// 48 kHz stereo samples of a track, and where they go (48 kHz frames).
    Sound { track: usize, start: u64, samples: Vec<i16> },
}

impl Picture {
    /// The size it's stored in, upright and with square pixels.
    pub fn whole_size(&self) -> (u32, u32) {
        let stored = (self.frame.width as u32, self.frame.height as u32);
        crate::gpu::turned_size(crate::marks::squared(stored, self.look.shape), self.look.turn)
    }

    /// Its width, its height and its solid B,G,R,X pixels, upright.
    pub fn pixels(&self) -> Answer<(u32, u32, Vec<u8>)> {
        self.look.pixels(&self.frame)
    }

    /// The same for a place of this size: much larger pictures are made half as large, or a quarter.
    pub fn pixels_for(&self, room: &Room) -> Answer<(u32, u32, Vec<u8>)> {
        let mut size = self.whole_size();
        let Some(want) = room.smaller(size) else { return self.pixels() };
        let mut small = None;
        while size.0 / 2 >= want.0 && size.1 / 2 >= want.1 && want.0.min(want.1) > 0 {
            small = Some(halved(small.as_ref().unwrap_or(&self.frame)));
            size = (size.0 / 2, size.1 / 2);
        }
        // (A picture that doesn't say its colours is taken by the height it's stored in.)
        let look = Look { matrix: self.look.known(self.frame.height), ..self.look };
        look.pixels(small.as_ref().unwrap_or(&self.frame))
    }
}

impl Look {
    fn known(&self, h: usize) -> u8 {
        match self.matrix {
            2 if crate::hdrfilm::Light::of(self.transfer).is_some() => 9,
            0 | 2 => if h <= 576 { 6 } else { 1 },
            known => known,
        }
    }

    fn pixels(&self, f: &YuvFrame) -> Answer<(u32, u32, Vec<u8>)> {
        let (w, h) = (f.width, f.height);
        if w == 0 || h == 0 || w * h > 1 << 27 {
            return Err("Unsupported video dimensions".into());
        }
        let mut bgrx = Yuv::new(crate::hdrfilm::matrix(self.matrix, self.transfer), self.full, h as u32).picture(w, &f.y, &f.u, &f.v);
        if let Some(light) = crate::hdrfilm::Light::of(self.transfer) {
            light.on_screen(&mut bgrx, w);
        }
        let stored = (w as u32, h as u32);
        let size = crate::marks::squared(stored, self.shape);
        let bgrx = crate::gpu::turned(crate::gpu::stretched(bgrx, stored, size)?, size.0 as usize, self.turn);
        let (w, h) = crate::gpu::turned_size(size, self.turn);
        Ok((w, h, bgrx))
    }
}

/// A picture of half the width and height.
fn halved(f: &YuvFrame) -> YuvFrame {
    let plane = |px: &[u8], w: usize, (to_w, to_h): (usize, usize)| {
        let mut out = vec![0; to_w * to_h];
        crate::cores::rows(&mut out, to_w, |first, part| {
            for (row, two) in part.chunks_exact_mut(to_w).zip(px.chunks(w * 2).skip(first)) {
                let (a, b) = two.split_at(w.min(two.len()));
                let b = if b.len() < w { a } else { b };
                for ((o, a), b) in row.iter_mut().zip(a.chunks(2)).zip(b.chunks(2)) {
                    let sum = |p: &[u8]| u16::from(p[0]) + u16::from(p[p.len() - 1]);
                    *o = ((sum(a) + sum(b) + 2) / 4) as u8;
                }
            }
        });
        out
    };
    let size = ((f.width / 2).max(1), (f.height / 2).max(1));
    let (chroma, small) = (f.width.div_ceil(2), (size.0.div_ceil(2), size.1.div_ceil(2)));
    YuvFrame { width: size.0, height: size.1, y: plane(&f.y, f.width, size), u: plane(&f.u, chroma, small), v: plane(&f.v, chroma, small) }
}

/// A packet as it's stored: of the pictures (track 0) or of the sound track before this number.
struct Packet {
    track: usize,
    time: i64,
    stays: i64,
    /// Which of the ways the file names its pictures are stored in.
    kind: usize,
    data: Vec<u8>,
}

enum Source {
    Mp4 { file: File, tracks: Vec<Mp4Track> },
    Other { path: PathBuf, reader: Box<dyn FormatReader>, tracks: Vec<OtherTrack>, over: bool },
}

struct Mp4Track {
    track: Track,
    next: usize,
    /// Its number for `Packet`.
    number: usize,
}

struct OtherTrack {
    id: u32,
    clock: TimeBase,
    number: usize,
}

pub fn time_of(clock: TimeBase, at: Timestamp) -> i64 {
    (clock.calc_time_saturating(at).as_secs_f64() * 1e7).round() as i64
}

impl Source {
    /// None: that was all. (A file that was cut off ends there.)
    fn next(&mut self) -> Answer<Option<Packet>> {
        match self {
            Source::Mp4 { file, tracks } => {
                let due = |t: &Mp4Track| t.track.samples.get(t.next).map(|s| t.track.decoded(s));
                let t = tracks.iter_mut().filter_map(|t| due(t).map(|at| (at, t))).min_by_key(|t| t.0);
                let Some((_, t)) = t else { return Ok(None) };
                let sample = t.track.samples[t.next];
                t.next += 1;
                let whole = |data| Packet { track: t.number, time: t.track.shown(&sample), stays: t.track.from_clock(sample.stays.into()), kind: sample.kind.into(), data };
                Ok(stored(file, &sample)?.map(whole))
            }
            Source::Other { reader, tracks, over, .. } => loop {
                if *over {
                    return Ok(None);
                }
                let Some(p) = next_packet(reader.as_mut())? else {
                    *over = true;
                    return Ok(None);
                };
                let Some(t) = tracks.iter().find(|t| t.id == p.track_id) else { continue };
                let stays = time_of(t.clock, Timestamp::new(p.dur.get() as i64));
                return Ok(Some(Packet { track: t.number, time: time_of(t.clock, p.pts), stays, kind: 0, data: p.data.into_vec() }));
            },
        }
    }

    /// To the last picture at or before `time` that needs no earlier one. False: that one is still to come,
    /// after others.
    fn jump(&mut self, time: i64, key: &dyn Fn(&[u8]) -> bool) -> Answer<bool> {
        match self {
            Source::Mp4 { file, tracks } => {
                for t in tracks {
                    if t.number > 0 {
                        t.next = t.track.samples.partition_point(|s| t.track.shown(s) <= time - RUN_UP).saturating_sub(1);
                        continue;
                    }
                    t.next = key_place(Some(file), &t.track, time);
                }
                Ok(true)
            }
            Source::Other { path, reader, tracks, over } => {
                *over = false;
                // (Without an index a used one only goes forwards.)
                let fresh = playback::reader(path)?;
                let pictures = tracks.iter().find(|t| t.number == 0);
                let Some(t) = pictures.or(tracks.first()).filter(|_| time > 0) else {
                    *reader = fresh;
                    return Ok(true);
                };
                let at_key = |d: &[u8]| pictures.is_none() || key(d);
                let looks;
                (*reader, looks) = playback::jump(path, fresh, t.id, t.clock, &at_key, time as f64 / 1e7)?;
                Ok(!looks)
            }
        }
    }

    /// No more of this track is read.
    fn leave(&mut self, number: usize) {
        match self {
            Source::Mp4 { tracks, .. } => tracks.retain(|t| t.number != number),
            Source::Other { tracks, .. } => tracks.retain(|t| t.number != number),
        }
    }
}

/// The last picture shown at or before `time` (100 ns) that decoding can begin with, or the first one.
pub fn key_place(file: Option<&mut File>, track: &Track, time: i64) -> usize {
    let mut place = track.key_before(time);
    // (Some pictures are only marked as such.)
    if let (Some(file), Ok(kind)) = (file, Kind::of_mp4(&track.entries[0])) {
        while place > 0 && !stored(file, &track.samples[place]).ok().flatten().is_some_and(|d| kind.is_key(&d)) {
            place = track.samples[..place].iter().rposition(|s| s.key).unwrap_or(0);
        }
    }
    place
}

/// None: that was all. (A file that breaks off ends there, but not one whose drive is gone.)
pub fn next_packet(reader: &mut dyn FormatReader) -> Answer<Option<symphonia::core::packet::Packet>> {
    match reader.next_packet() {
        Err(symphonia::core::errors::Error::IoError(e)) if e.kind() != std::io::ErrorKind::UnexpectedEof => Err(format!("Couldn't read the file: {e}")),
        packet => Ok(packet.ok().flatten()),
    }
}

/// None: the file ends before. (An error is another thing: its drive is gone, say, and more would come.)
pub fn stored(file: &mut File, sample: &Sample) -> Answer<Option<Vec<u8>>> {
    let mut data = Vec::new();
    let read = file.seek(SeekFrom::Start(sample.at)).and_then(|_| file.take(sample.size.into()).read_to_end(&mut data));
    read.map_err(|e| format!("Couldn't read the file: {e}"))?;
    Ok((data.len() == sample.size as usize).then_some(data))
}

/// How a file's pictures are coded, with what it says about them all.
pub enum Kind {
    H264 { length: usize, first: Vec<Vec<u8>>, says: StreamInfo },
    Vp9,
    /// With the unit that comes before all pictures.
    Av1(Vec<u8>),
    #[cfg(feature = "hevc")]
    Hevc { length: usize, first: Vec<Vec<u8>> },
}

impl Kind {
    fn h264(config: &[u8]) -> Option<Kind> {
        let (length, first) = playback::config(config)?;
        let says = StreamInfo::parse(first.first()?).ok()?;
        Some(Kind::H264 { length, says, first: first.into_iter().map(<[u8]>::to_vec).collect() })
    }

    /// Of an MP4, from the box that says it.
    fn of_mp4(entry: &[u8]) -> Answer<Kind> {
        let name = entry.get(4..8).unwrap_or_default();
        let part = |kind: &[u8; 4]| crate::mp4meta::inside(entry.get(86..)?, kind);
        match name {
            b"avc1" | b"avc3" => part(b"avcC").and_then(Kind::h264).ok_or("Missing AVC configuration".into()),
            b"vp09" => Ok(Kind::Vp9),
            b"av01" => Ok(Kind::Av1(part(b"av1C").and_then(|d| d.get(4..)).unwrap_or_default().to_vec())),
            #[cfg(feature = "hevc")]
            b"hvc1" | b"hev1" => part(b"hvcC").and_then(Kind::hevc).ok_or("Missing HEVC configuration".into()),
            _ => Err(unknown(&String::from_utf8_lossy(name))),
        }
    }

    pub fn of_other(video: &VideoCodecParameters) -> Answer<Kind> {
        let config = video.extra_data.first().map(|d| &d.data[..]);
        match video.codec {
            video::CODEC_ID_H264 => config.and_then(Kind::h264).ok_or("Missing AVC configuration".into()),
            video::CODEC_ID_VP9 => Ok(Kind::Vp9),
            video::CODEC_ID_AV1 => Ok(Kind::Av1(config.and_then(|d| d.get(4..)).unwrap_or_default().to_vec())),
            #[cfg(feature = "hevc")]
            video::CODEC_ID_HEVC => config.and_then(Kind::hevc).ok_or("Missing HEVC configuration".into()),
            other => Err(unknown(&other.to_string())),
        }
    }

    #[cfg(feature = "hevc")]
    fn hevc(config: &[u8]) -> Option<Kind> {
        let length = (config.get(21)? & 3) as usize + 1;
        let mut rest = config.get(23..)?;
        let mut first = Vec::new();
        for _ in 0..config[22] {
            let count = u16::from_be_bytes(rest.get(1..3)?.try_into().ok()?);
            rest = &rest[3..];
            for _ in 0..count {
                let unit = playback::units(rest, 2).next()?;
                rest = &rest[2 + unit.len()..];
                first.push(unit.to_vec());
            }
        }
        Some(Kind::Hevc { length, first })
    }

    /// Whether decoding can begin with this packet.
    pub fn is_key(&self, data: &[u8]) -> bool {
        match self {
            Kind::H264 { length, .. } => playback::is_key(data, *length),
            Kind::Vp9 => vp9_full(data).is_some(),
            Kind::Av1(_) => av1_names_all(data),
            #[cfg(feature = "hevc")]
            Kind::Hevc { length, .. } => playback::units(data, *length).any(|u| u.first().is_some_and(|b| (16..=21).contains(&(b >> 1 & 0x3F)))),
        }
    }
}

fn unknown(name: &str) -> String {
    if ["hvc1", "hev1", &video::CODEC_ID_HEVC.to_string()].contains(&name) {
        return "This video is H.265, which Sharecrab can't open on Linux.".into();
    }
    format!("Sharecrab can't read this kind of video ({}).", name.trim())
}

/// Whether a VP9 picture that needs no earlier one is in full range.
fn vp9_full(data: &[u8]) -> Option<bool> {
    let bit = |at: usize| Some(data.get(at / 8)? >> (7 - at % 8) & 1);
    let bits = |at: usize, n: usize| (at..at + n).try_fold(0u8, |v, i| Some(v << 1 | bit(i)?));
    let profile = bit(2)? | bit(3)? << 1;
    let at = if profile == 3 { 5 } else { 4 };
    // A mark, no repeated picture, a key picture; two more bits; and three known bytes.
    if bits(0, 2)? != 2 || bits(at, 2)? != 0 || [0x49, 0x83, 0x42].iter().enumerate().any(|(i, b)| bits(at + 4 + i * 8, 8) != Some(*b)) {
        return None;
    }
    // (Behind the depth of the colours and their standard.)
    Some(bit(at + 28 + usize::from(profile >= 2) + 3)? == 1)
}

/// The units of AV1 data: the kind of each, and all of it.
pub fn av1_units(mut data: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let head = *data.first()?;
        let mut at = 1 + usize::from(head >> 2 & 1);
        let mut size = if head >> 1 & 1 == 0 { data.len().saturating_sub(at) } else { 0 };
        if head >> 1 & 1 == 1 {
            for i in 0..8 {
                let b = *data.get(at)?;
                at += 1;
                size |= usize::from(b & 0x7F) << (7 * i);
                if b & 0x80 == 0 {
                    break;
                }
            }
        }
        let (unit, rest) = data.split_at(at.saturating_add(size).min(data.len()));
        data = rest;
        Some((head >> 3 & 15, unit))
    })
}

/// Whether AV1 data has the unit that says how all pictures are stored. It comes with key pictures only.
fn av1_names_all(data: &[u8]) -> bool {
    av1_units(data).any(|u| u.0 == 1)
}

enum Decoder {
    H264(Box<Timed>),
    Vp9(Box<vp9::Decoder>),
    Av1(Box<av1::Decoder>),
    #[cfg(feature = "hevc")]
    Hevc(Box<nanocodec::hevc::Decoder>),
}

impl Decoder {
    fn new(kind: &Kind) -> Answer<Decoder> {
        Ok(match kind {
            Kind::H264 { first, says, .. } => {
                let mut timed = Timed::new(says);
                timed.head(first.iter().map(Vec::as_slice))?;
                Decoder::H264(Box::new(timed))
            }
            Kind::Vp9 => Decoder::Vp9(Box::default()),
            Kind::Av1(_) => Decoder::Av1(Box::default()),
            #[cfg(feature = "hevc")]
            Kind::Hevc { first, .. } => {
                let mut decoder = nanocodec::hevc::Decoder::new();
                first.iter().try_for_each(|unit| decoder.push_nal(unit)).map_err(|e| e.to_string())?;
                Decoder::Hevc(Box::new(decoder))
            }
        })
    }
}

/// A decoder's picture as 8 bits a colour, and one colour for each two by two pixels.
fn plain(eight_bits: Option<ShownPicture<'_>>, more: Option<(ShownPicture<'_, u16>, BitDepths)>) -> Option<YuvFrame> {
    if let Some(p) = eight_bits {
        let (w, h) = (p.width(), p.height());
        let [y, u, v] = planes(&p, |sum, n| ((sum + n / 2) / n) as u8);
        return Some(YuvFrame { width: w, height: h, y, u, v });
    }
    let (p, depth) = more?;
    let (luma, chroma) = (depth.luma.bits() as u8, depth.chroma.bits() as u8);
    let [y, u, v] = planes(&p, |sum, n| ((sum + n / 2) / n) as u16);
    Some(eight(&YuvFrame16 { width: p.width(), height: p.height(), y, u, v, bit_depth: luma, bit_depth_chroma: chroma }))
}

fn planes<T: nanocodec::common::Sample + Into<u32>>(p: &ShownPicture<'_, T>, mean: impl Fn(u32, u32) -> T) -> [Vec<T>; 3] {
    let (w, h) = (p.width(), p.height());
    // How many columns and rows of colour are for one here.
    let (across, down) = match p.chroma_format() {
        ChromaFormat::Yuv444 => (2, 2),
        ChromaFormat::Yuv422 => (1, 2),
        ChromaFormat::Yuv440 => (2, 1),
        _ => (1, 1),
    };
    // (Row by row: one number after the other takes about twenty times as long.)
    let whole = |index| {
        let plane = p.plane(index);
        let mut out = Vec::with_capacity(plane.width() * plane.height());
        plane.rows().for_each(|row| out.extend_from_slice(row));
        out
    };
    let colour = |index| {
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        if (across, down) == (1, 1) {
            return whole(index);
        }
        let plane = p.plane(index);
        let mut out = Vec::with_capacity(cw * ch);
        for row in 0..ch {
            let rows = [plane.row(row * down), plane.row((row * down + down - 1).min(plane.height() - 1))];
            for x in 0..cw {
                let cells = [x * across, (x * across + across - 1).min(plane.width() - 1)];
                out.push(mean(rows.iter().flat_map(|r| cells.map(|c| -> u32 { r[c].into() })).sum(), 4));
            }
        }
        out
    };
    [whole(PlaneIndex::Y), colour(PlaneIndex::U), colour(PlaneIndex::V)]
}

/// The pictures of a file.
struct Pictures {
    kinds: Vec<Kind>,
    /// The kind of the packet before.
    kind: usize,
    decoder: Decoder,
    look: Look,
    /// Shown so long: times of packets whose pictures are still to come.
    stays: Vec<(i64, i64)>,
    /// A picture came out of it.
    works: bool,
}

impl Pictures {
    fn new(kinds: Vec<Kind>, marks: &Marks, said: Option<u8>) -> Answer<Pictures> {
        let first = kinds.first().ok_or("There is no picture in this file.")?;
        let decoder = Decoder::new(first)?;
        let mut look = Look { matrix: marks.matrix.or(said).unwrap_or(2), transfer: marks.transfer, full: false, turn: marks.turn, shape: marks.shape.unwrap_or((1, 1)) };
        if let Kind::H264 { first, says, .. } = first {
            look.matrix = if says.matrix == 2 { look.matrix } else { says.matrix };
            look.full = says.full_range;
            look.shape = marks.shape.or_else(|| crate::marks::h264_shape(&first[0])).unwrap_or((1, 1));
        }
        Ok(Pictures { kinds, kind: 0, decoder, look, stays: Vec::new(), works: false })
    }

    /// Ready for a packet that needs no earlier one.
    fn again(&mut self) -> Answer<()> {
        self.decoder = Decoder::new(&self.kinds[self.kind])?;
        self.stays.clear();
        Ok(())
    }

    fn give(&mut self, time: f64, frame: YuvFrame, to: &mut VecDeque<Next>) {
        self.works = true;
        let time = (time * 1e7).round() as i64;
        // (Those before it gave no picture.)
        let stays = self.stays.iter().find(|s| s.0 == time).map_or(0, |s| s.1);
        self.stays.retain(|s| s.0 > time);
        to.push_back(Next::Picture(Picture { time, stays, frame, look: self.look }));
    }

    fn take(&mut self, p: &Packet, to: &mut VecDeque<Next>) -> Answer<()> {
        let mut stays = p.stays;
        if p.kind != self.kind && p.kind < self.kinds.len() {
            self.end(to)?;
            self.kind = p.kind;
            self.again()?;
        }
        if stays <= 0 {
            stays = 0;
        }
        self.stays.push((p.time, stays));
        let seconds = p.time as f64 / 1e7;
        let mut one = None;
        let done = match (&mut self.decoder, &self.kinds[self.kind]) {
            (Decoder::H264(timed), Kind::H264 { length, .. }) => {
                let made = timed.take(playback::units(&p.data, *length), seconds)?;
                for (time, frame) in made {
                    self.give(time, frame, to);
                }
                return Ok(());
            }
            (Decoder::Vp9(d), _) => {
                // (`Marks` has what these pictures say of their colours, but for the range.)
                self.look.full = vp9_full(&p.data).unwrap_or(self.look.full);
                d.decode_and_show_any_depth(&p.data).map(|shows| if shows { one = plain(d.shown(), d.shown_high()) }).map_err(|e| e.to_string())
            }
            (Decoder::Av1(d), Kind::Av1(first)) => {
                let whole = if d.colour().is_none() && !av1_names_all(&p.data) { [first, &p.data[..]].concat() } else { Vec::new() };
                let data = if whole.is_empty() { &p.data } else { &whole };
                let done = d.decode_any_depth(data).map(|shows| if shows { one = plain(d.shown(), d.shown_high()) }).map_err(|e| e.to_string());
                self.look = said(self.look, d.colour());
                done
            }
            #[cfg(feature = "hevc")]
            (Decoder::Hevc(d), Kind::Hevc { length, .. }) => {
                let done = playback::units(&p.data, *length).try_for_each(|unit| d.push_nal(unit)).map_err(|e| e.to_string());
                self.look = said(self.look, d.colour());
                done.map(|()| self.outputs(to))
            }
            _ => return Err("The way the pictures are stored changes.".into()),
        };
        // A video that can't be decoded from the beginning on isn't for this decoder. Later on, damaged
        // pictures are left out.
        if let Err(why) = done {
            return if self.works { Ok(()) } else { Err(why) };
        }
        if let Some(frame) = one {
            self.give(seconds, frame, to);
        }
        Ok(())
    }

    /// The pictures that came out of a decoder that puts them in order itself.
    #[cfg(feature = "hevc")]
    fn outputs(&mut self, to: &mut VecDeque<Next>) {
        loop {
            let Decoder::Hevc(d) = &mut self.decoder else { return };
            let Some(p) = d.next_output() else { return };
            let frame = match &p {
                nanocodec::hevc::DecodedPicture::Eight(p) => plain(Some(p.view()), None),
                nanocodec::hevc::DecodedPicture::High(p) => plain(None, Some((p.view(), p.depths))),
            };
            // The earliest time that's left is its.
            let time = self.stays.iter().map(|s| s.0).min().unwrap_or(0);
            if let Some(frame) = frame {
                self.give(time as f64 / 1e7, frame, to);
            }
        }
    }

    /// Sound for `at` was read, see `Timed::alone`.
    fn alone(&mut self, at: i64, times: &Times, to: &mut VecDeque<Next>) -> Answer<()> {
        if let Decoder::H264(timed) = &mut self.decoder {
            for (time, frame) in timed.alone(at as f64 / 1e7, times)? {
                self.give(time, frame, to);
            }
        }
        Ok(())
    }

    /// The pictures that are left at the end.
    fn end(&mut self, to: &mut VecDeque<Next>) -> Answer<()> {
        match &mut self.decoder {
            Decoder::H264(timed) => {
                for (time, frame) in timed.end()? {
                    self.give(time, frame, to);
                }
            }
            #[cfg(feature = "hevc")]
            Decoder::Hevc(d) => {
                let _ = d.flush();
                self.outputs(to);
            }
            _ => {}
        }
        Ok(())
    }
}

/// What the pictures themselves say about their colours counts where the file doesn't say it.
fn said(look: Look, colour: Option<nanocodec::common::ColourInfo>) -> Look {
    let Some(c) = colour else { return look };
    let matrix = c.description.map_or(2, |d| d.matrix);
    let transfer = look.transfer.or(c.description.map(|d| d.transfer));
    Look { matrix: if look.matrix == 2 { matrix } else { look.matrix }, transfer, full: c.full_range, ..look }
}

enum Voice {
    /// With its speakers, where they aren't the usual ones of so many (`downmix`).
    Aac(Box<AacDecoder>, u32),
    Opus { decoder: Box<OpusMSDecoder>, channels: usize },
    Other(Box<dyn AudioDecoder>),
}

struct Sound {
    says: AudioCodecParameters,
    voice: Voice,
    converter: Option<((u32, usize, u32), Converter)>,
    follows: Follows,
}

/// Where Opus' channels go when there are more than two: the order that `Converter` takes them in.
fn opus_order(channels: usize) -> &'static [usize] {
    match channels {
        3 => &[0, 2, 1],
        5 => &[0, 2, 1, 3, 4],
        6 => &[0, 2, 1, 5, 3, 4],
        7 => &[0, 2, 1, 6, 5, 3, 4],
        8 => &[0, 2, 1, 7, 5, 6, 3, 4],
        _ => &[0, 1, 2, 3, 4, 5, 6, 7],
    }
}

impl Sound {
    /// None: it can't be decoded here.
    fn new(says: &AudioCodecParameters) -> Option<Sound> {
        let head = says.extra_data.as_deref().unwrap_or_default();
        let voice = if says.codec == CODEC_ID_OPUS {
            let channels = usize::from(*head.get(9).unwrap_or(&2)).max(1);
            let decoder = OpusMSDecoder::new(RATE as i32, channels, *head.get(18).unwrap_or(&0)).ok()?;
            // (What the encoder puts before the sound has times before the beginning, in every kind of file.)
            Voice::Opus { decoder: Box::new(decoder), channels }
        } else if says.codec == CODEC_ID_AAC {
            // Only plain AAC, whose patents have ended. Of the newer kinds that add high tones to it, those
            // tones are missing; others aren't read.
            let plain = rusty_aac::config::parse(head).ok().filter(|c| c.object_type <= 4)?;
            let plain = StreamConfig { sbr: false, sbr_explicitly_absent: true, ps: false, ext_sample_rate: plain.sample_rate, ext_rate_signalled: false, ..plain };
            // (With a speaker in the middle of the back.)
            let speakers = match plain.channel_config {
                4 => 0x107,
                11 => 0x13F,
                _ => 0,
            };
            Voice::Aac(Box::new(AacDecoder::with_stream_config(plain)), speakers)
        } else {
            Voice::Other(symphonia::default::get_codecs().make_audio_decoder(says, &Default::default()).ok()?)
        };
        Some(Sound { says: says.clone(), voice, converter: None, follows: Follows::default() })
    }

    /// The samples of a packet, and where they go. Sound before `from` isn't wanted, and
    /// the file has none after `end` (48 kHz frames).
    fn read(&mut self, p: Packet, from: u64, end: i64) -> Option<(u64, Vec<i16>)> {
        let (kind, floats) = match &mut self.voice {
            Voice::Opus { decoder, channels } => {
                // (The longest packet there is: 120 ms.)
                let most = RATE as usize * 12 / 100;
                let mut out = vec![0f32; most * *channels];
                // (A damaged one is silent for as long as it is.)
                let n = decoder.decode(&p.data, most, &mut out).ok()?;
                out.truncate(n * *channels);
                if *channels > 2 {
                    let order = opus_order(*channels);
                    out = out.chunks_exact(*channels).flat_map(|f| order.iter().take(*channels).map(|c| f[*c])).collect();
                }
                ((RATE, *channels, 0), out)
            }
            Voice::Aac(decoder, speakers) => {
                let made = decoder.decode(&p.data, None).ok()?;
                ((made.sample_rate, usize::from(made.channels), *speakers), made.samples)
            }
            Voice::Other(decoder) => {
                let packet = Coded::new(0, Timestamp::new(0), Duration::new(0), p.data);
                let made = decoder.decode(&packet).ok()?;
                let mut out = vec![0f32; made.samples_interleaved()];
                made.copy_to_slice_interleaved(&mut out);
                let channels = made.spec().channels();
                let mask = if let symphonia::core::audio::Channels::Positioned(p) = channels { p.bits() as u32 } else { 0 };
                ((made.spec().rate(), channels.count(), mask), out)
            }
        };
        if self.converter.as_ref().is_none_or(|c| c.0 != kind) {
            self.converter = Some((kind, Converter::new(kind.0, kind.1, kind.2)));
        }
        let samples = self.converter.as_mut()?.1.run(&floats);
        let place = i128::from(p.time) * i128::from(RATE) / i128::from(SECOND);
        let start = self.follows.start(place as i64, samples.len() / 2, end);
        // What's before the beginning isn't heard.
        let skip = (from as i64).saturating_sub(start).clamp(0, samples.len() as i64 / 2);
        let samples = if skip == 0 { samples } else { samples[skip as usize * 2..].to_vec() };
        (!samples.is_empty()).then_some(((start + skip) as u64, samples))
    }
}

pub struct Reader {
    source: Source,
    pictures: Option<Pictures>,
    sounds: Vec<Sound>,
    /// How the file's sounds belong together.
    pub layout: Layout,
    ready: VecDeque<Next>,
    /// Only packets after a picture that needs no earlier one can be decoded: that one was read.
    keyed: bool,
    over: bool,
    /// Where sound begins (48 kHz frames).
    from: u64,
    /// Where the file ends (48 kHz frames).
    end: i64,
    times: Times,
}

impl Reader {
    /// The file's pictures, its sound, or both.
    pub fn open(path: &Path, pictures: bool, sounds: bool) -> Answer<Reader> {
        let mp4 = crate::mp4read::open(path);
        let mut names = Vec::new();
        let long = mp4.as_ref().and_then(|(_, tracks)| tracks.iter().map(Track::length).max()).filter(|l| *l > 0);
        // (Some files don't say how long they are.)
        let end = long.map_or(24 * 3600, |l| (l / SECOND + 1).min(100 * 3600)) * i64::from(RATE);
        let opened = if mp4.is_none() || sounds { Some(playback::reader(path)) } else { None };
        let (source, kinds, said) = if let Some((file, tracks)) = mp4 {
            if let Some(Ok(reader)) = &opened {
                names = reader.tracks().iter().map(|t| (t.id, t.codec_params.as_ref().and_then(|c| c.audio()).cloned())).collect();
            }
            let mut own = Vec::new();
            let (mut kinds, mut said) = (Vec::new(), None);
            for track in tracks {
                if track.sound {
                    own.push(Mp4Track { track, next: 0, number: usize::MAX });
                } else if pictures && kinds.is_empty() {
                    kinds = track.entries.iter().map(|e| Kind::of_mp4(e)).collect::<Answer<Vec<_>>>()?;
                    said = track.matrix();
                    own.push(Mp4Track { track, next: 0, number: 0 });
                }
            }
            (Source::Mp4 { file, tracks: own }, kinds, said)
        } else {
            let reader = opened.ok_or("not opened")??;
            let mut own = Vec::new();
            let mut kinds = Vec::new();
            for t in reader.tracks() {
                let (Some(says), Some(clock)) = (&t.codec_params, t.time_base) else { continue };
                if let Some(video) = says.video().filter(|_| pictures && kinds.is_empty()) {
                    kinds.push(Kind::of_other(video)?);
                    own.push(OtherTrack { id: t.id, clock, number: 0 });
                } else if let Some(audio) = says.audio() {
                    names.push((t.id, Some(audio.clone())));
                    own.push(OtherTrack { id: t.id, clock, number: usize::MAX });
                }
            }
            (Source::Other { path: path.to_owned(), reader, tracks: own, over: false }, kinds, None)
        };
        // The sound tracks that can be decoded get their numbers in the file's order.
        let mut source = source;
        let layout = Layout::of(path);
        // (The mix isn't one of them: they are mixed here.)
        let mut voices = Vec::new();
        let mut number = |id: u32, number: &mut usize, skip: bool| {
            if *number == 0 {
                return true;
            }
            if skip {
                return false;
            }
            let says = names.iter().find(|n| n.0 == id && sounds).and_then(|n| n.1.as_ref());
            let Some(voice) = says.and_then(|says| Sound::new(says)) else { return false };
            voices.push(voice);
            *number = voices.len();
            true
        };
        match &mut source {
            Source::Mp4 { tracks, .. } => tracks.retain_mut(|t| number(t.track.id, &mut t.number, layout.leaves_out(t.track.heard))),
            Source::Other { tracks, .. } => {
                let mix = tracks.iter().find(|t| t.number > 0).filter(|_| layout.left_out() > 0).map(|t| t.id);
                tracks.retain_mut(|t| number(t.id, &mut t.number, mix == Some(t.id)));
            }
        }
        let pictures = if pictures { Some(Pictures::new(kinds, &crate::marks::of(path), said)?) } else { None };
        Ok(Reader { source, pictures, sounds: voices, layout, ready: VecDeque::new(), keyed: true, over: false, from: 0, end, times: Times::of(path) })
    }

    /// How many sound tracks it reads.
    pub fn sounds(&self) -> usize {
        self.sounds.len()
    }

    /// Read on from `time` (100 ns): pictures from the last one at or before it that needs no earlier
    /// one, sound from there exactly.
    pub fn jump(&mut self, time: i64) -> Answer<()> {
        let time = time.max(0);
        let Reader { source, pictures, .. } = self;
        let key = |data: &[u8]| pictures.as_ref().is_none_or(|p| p.kinds.iter().any(|k| k.is_key(data)));
        self.keyed = source.jump(time, &key)?;
        if let Some(p) = pictures {
            p.again()?;
        }
        for sound in &mut self.sounds {
            if let Some(fresh) = Sound::new(&sound.says) {
                *sound = fresh;
            }
        }
        self.ready.clear();
        self.over = false;
        self.from = (i128::from(time) * i128::from(RATE) / i128::from(SECOND)) as u64;
        Ok(())
    }

    /// Nothing before `time` is wanted: go on from the key picture before it, when that is still to come. (Only in an
    /// MP4, which says where they are.)
    pub fn pass_to(&mut self, time: i64) -> Answer<()> {
        let Source::Mp4 { file, tracks } = &mut self.source else { return Ok(()) };
        let ahead = tracks.iter().find(|t| t.number == 0).is_some_and(|t| key_place(Some(file), &t.track, time) > t.next);
        if ahead { self.jump(time) } else { Ok(()) }
    }

    /// No more pictures are read.
    pub fn leave_pictures(&mut self) {
        self.source.leave(0);
        self.pictures = None;
        self.ready.retain(|r| matches!(r, Next::Sound { .. }));
    }

    /// No more of this sound track is read.
    pub fn leave_sound(&mut self, track: usize) {
        self.source.leave(track + 1);
    }

    /// The next picture or piece of sound. None: that was all.
    pub fn read(&mut self) -> Answer<Option<Next>> {
        loop {
            if let Some(ready) = self.ready.pop_front() {
                return Ok(Some(ready));
            }
            if self.over {
                return Ok(None);
            }
            let Some(packet) = self.source.next()? else {
                self.over = true;
                if let Some(p) = &mut self.pictures {
                    p.end(&mut self.ready)?;
                }
                continue;
            };
            if packet.track > 0 {
                // (The last pictures come before sound that goes on alone.)
                if let Some(p) = &mut self.pictures {
                    p.alone(packet.time, &self.times, &mut self.ready)?;
                }
                let track = packet.track - 1;
                if let Some((start, samples)) = self.sounds.get_mut(track).and_then(|s| s.read(packet, self.from, self.end)) {
                    self.ready.push_back(Next::Sound { track, start, samples });
                }
            } else if let Some(p) = &mut self.pictures {
                self.keyed = self.keyed || p.kinds.iter().any(|k| k.is_key(&packet.data));
                if self.keyed {
                    p.take(&packet, &mut self.ready)?;
                }
            }
        }
    }

    /// The next picture. (Sound on the way to it is left out.)
    pub fn picture(&mut self) -> Answer<Option<Picture>> {
        loop {
            match self.read()? {
                Some(Next::Picture(p)) => return Ok(Some(p)),
                Some(_) => {}
                None => return Ok(None),
            }
        }
    }

    /// The memory of a picture that was shown is used again.
    pub fn recycle(&mut self, picture: Picture) {
        if let Some(Pictures { decoder: Decoder::H264(timed), .. }) = &mut self.pictures {
            timed.recycle(picture.frame);
        }
    }
}

/// How long a video lasts, its sound tracks, and how long one of its pictures mostly stays (100 ns).
pub struct Facts {
    pub length: i64,
    pub sounds: usize,
    pub stays: i64,
}

impl Facts {
    /// Nothing is there from `start` on. (No, when the length isn't known.)
    pub fn ends_before(&self, start: i64) -> bool {
        self.length > 0 && self.length <= start
    }
}

pub fn facts(path: &Path) -> Option<Facts> {
    if let Some((_, tracks)) = crate::mp4read::open(path) {
        let length = tracks.iter().map(Track::length).max()?;
        let pictures = tracks.iter().find(|t| !t.sound);
        let stays = pictures.and_then(|t| most(t.samples.iter().map(|s| t.from_clock(s.stays.into())))).unwrap_or(0);
        let layout = Layout::of(path);
        let sounds = tracks.iter().filter(|t| t.sound && !layout.leaves_out(t.heard)).count();
        return Some(Facts { length, sounds, stays });
    }
    let mut reader = playback::reader(path).ok()?;
    let sounds = reader.tracks().iter().filter(|t| t.codec_params.as_ref().is_some_and(|c| c.audio().is_some())).count();
    let clocks: Vec<(u32, TimeBase, bool)> = reader.tracks().iter().filter_map(|t| Some((t.id, t.time_base?, t.codec_params.as_ref()?.video().is_some()))).collect();
    let info = reader.media_info();
    let said = info.time_base.zip(info.duration).map(|(clock, long)| time_of(clock, Timestamp::new(long.get() as i64))).filter(|l| *l > 0);
    let mut times = Vec::new();
    while times.len() < 200 {
        let Ok(Some(p)) = reader.next_packet() else { break };
        let Some((id, clock, pictures)) = clocks.iter().find(|c| c.0 == p.track_id) else { continue };
        if *pictures && clocks.iter().find(|c| c.2).is_some_and(|c| c.0 == *id) {
            times.push(time_of(*clock, p.pts));
        }
    }
    times.sort_unstable();
    // (Files that a browser recorded don't say how long they are, and one that was cut off is shorter than it says.)
    let length = crate::matroska::length(path).map(|l| (l * SECOND as f64) as i64).or(said).unwrap_or(0);
    // (Times are whole milliseconds there: the mean of many is closer.)
    let common = most(times.windows(2).map(|t| t[1] - t[0]));
    let like: Vec<i64> = common.map(|c| times.windows(2).map(|t| t[1] - t[0]).filter(|d| (d - c).abs() <= 10_000).collect()).unwrap_or_default();
    Some(Facts { length, sounds, stays: like.iter().sum::<i64>() / like.len().max(1) as i64 })
}

/// The value that comes most often.
fn most(values: impl Iterator<Item = i64>) -> Option<i64> {
    let mut count = std::collections::HashMap::new();
    values.filter(|v| *v > 0).for_each(|v| *count.entry(v).or_insert(0u32) += 1);
    count.into_iter().max_by_key(|(v, n)| (*n, -*v)).map(|c| c.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drive that is gone in the middle isn't the end: else a shorter video would be said to be whole.
    #[test]
    fn what_can_not_be_read_is_no_end() {
        let file = crate::testvideos::temp("unread");
        crate::testvideos::exact_pictures(&file, 320, 240, crate::testvideos::PLAIN, &[crate::testvideos::HD; 30]);
        let mut reader = Reader::open(&file, true, false).unwrap();
        reader.picture().unwrap().unwrap();
        // (A file that is only open for writing gives an error at each read.)
        if let Source::Mp4 { file: open, .. } = &mut reader.source {
            *open = File::options().write(true).open(&file).unwrap();
        }
        let end = loop {
            match reader.picture() {
                Ok(Some(_)) => {}
                end => break end.map(drop),
            }
        };
        std::fs::remove_file(&file).unwrap();
        assert!(end.is_err());
    }

    #[test]
    fn seven_channels_of_opus_go_to_their_places() {
        let sent = ["FL", "FC", "FR", "SL", "SR", "BC", "LFE"];
        let got: Vec<_> = opus_order(7).iter().take(7).map(|c| sent[*c]).collect();
        assert_eq!(got, ["FL", "FR", "FC", "LFE", "BC", "SL", "SR"]);
    }
}
