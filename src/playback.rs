//! Content probing, track selection and decoding. The output sink supplies the
//! clock and device, keeping the codecs independent of the window and OS.

use crate::gpu::Yuv;
pub use crate::os::card::Card;
#[cfg(windows)]
pub use crate::os::card::Surface;
use rusty_h264_decoder::{Decoder16, StreamDecoder, StreamInfo, YuvFrame, YuvFrame16};
use std::{collections::VecDeque, path::Path};
use symphonia::core::{
    codecs::video::well_known::{extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG, CODEC_ID_H264, CODEC_ID_VP9},
    formats::{probe::Hint, FormatReader, SeekMode, SeekTo, TrackType},
    io::MediaSourceStream,
    packet::Packet,
    units::{TimeBase, Timestamp},
};

pub struct Audio {
    pub samples: Vec<i16>,
    pub channels: u16,
    pub rate: u32,
}

impl Audio {
    /// Seconds.
    pub fn long(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.channels.max(1)) / f64::from(self.rate.max(1))
    }
}

/// After so many seconds of sound without a picture between them, the next one isn't near.
const ALONE: f64 = 5.;

/// When all pictures of a file are shown. It's looked up once, when sound goes on without them.
pub(crate) struct Times(std::path::PathBuf, std::cell::OnceCell<Option<(Vec<f64>, bool)>>);

impl Times {
    pub fn of(path: &Path) -> Times {
        Times(path.into(), Default::default())
    }

    fn known(&self) -> Option<&(Vec<f64>, bool)> {
        // (The readers put an MP4 in order themselves.)
        let look = || crate::mp4meta::picture_times(&self.0).map(|t| (t, true)).or_else(|| crate::matroska::picture_times(&self.0, ALONE));
        self.1.get_or_init(look).as_ref()
    }

    /// No picture comes much later in the file than its sound. (Some files have a minute of sound first.)
    fn in_step(&self) -> bool {
        self.known().is_some_and(|k| k.1)
    }

    /// After the picture at `last` none is shown up to `t`.
    fn none_until(&self, last: f64, t: f64) -> bool {
        self.known().is_some_and(|(times, _)| times.get(times.partition_point(|t| *t <= last + 0.01)).is_none_or(|next| *next > t))
    }
}

/// Sound that was read before the pictures it is heard with.
#[derive(Default)]
pub(crate) struct Waiting {
    sounds: VecDeque<(f64, Audio)>,
    /// How many seconds it is.
    long: f64,
    /// The time of the last picture that was read.
    last: Option<f64>,
    /// The time of the next one, when that was read before its sound.
    pub ahead: Option<f64>,
}

impl Waiting {
    /// More isn't kept.
    const MOST: f64 = 11.;

    pub fn add(&mut self, at: f64, sound: Audio) {
        let long = sound.long();
        if self.long < Self::MOST && long > 0. {
            self.long += long;
            self.sounds.push_back((at, sound));
        }
    }

    /// The picture at `t` was read.
    pub fn picture(&mut self, t: f64) {
        self.last = Some(t);
    }

    /// The next one that is heard with a picture at `t`.
    pub fn with(&mut self, t: f64) -> Option<(f64, Audio)> {
        self.sounds.front().filter(|s| s.0 <= t + 0.10)?;
        self.next()
    }

    /// There is no room for more, and the next one is heard before the next picture is shown: the picture that
    /// was read last stays meanwhile, or none was shown yet.
    pub fn is_alone(&self, times: &Times) -> bool {
        let next = self.sounds.front().filter(|_| self.long >= Self::MOST);
        next.is_some_and(|(at, _)| self.ahead.map_or_else(|| times.none_until(self.last.unwrap_or(f64::MIN), *at), |t| *at < t))
    }

    /// The next one that is heard then.
    pub fn alone(&mut self, times: &Times) -> Option<(f64, Audio)> {
        if self.is_alone(times) { self.next() } else { None }
    }
}

impl Iterator for Waiting {
    type Item = (f64, Audio);

    fn next(&mut self) -> Option<(f64, Audio)> {
        let next = self.sounds.pop_front()?;
        self.long -= next.1.long();
        Some(next)
    }
}

/// What whoever shows a video says about it to the threads that make its pictures.
#[derive(Clone, Default)]
pub struct View {
    /// The graphics card that draws the window: the pictures of large video stay on it.
    pub card: Option<Card>,
    /// How large the pictures are shown.
    pub room: crate::icons::Room,
    /// While a video is edited: how loud each sound track is heard. Windows then plays it, which
    /// keeps the tracks apart.
    pub levels: Option<crate::cutlist::Levels>,
    /// The time of the video now, in seconds (`f64` bits).
    clock: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// No other pictures are wanted soon.
    rests: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl View {
    pub fn new(card: Option<Card>, room: crate::icons::Room) -> View {
        View { card, room, ..Default::default() }
    }

    /// Whoever plays for the one plays for the other as well.
    pub fn plays_as(&self, other: &View) -> bool {
        let levels = match (&self.levels, &other.levels) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        self.card == other.card && levels
    }

    /// The driver's spare memory goes too, once the decoder has ended. (Between two jumps it stays:
    /// the next decoder is ready sooner with it.)
    pub fn rest(&self) {
        self.rests.store(true, std::sync::atomic::Ordering::Relaxed);
        // (At the end of the video it ended by itself. The driver can take a third of a second.)
        #[cfg(windows)]
        if let Some(card) = self.card.clone() {
            std::thread::spawn(move || drop(crate::mf::Trim(card)));
        }
    }

    #[cfg(windows)]
    pub fn rests(&self) -> bool {
        self.rests.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn is_at(&self, now: f64) {
        self.clock.store(now.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the time for a picture has gone.
    pub fn is_late(&self, t: f64) -> bool {
        t + 0.05 < f64::from_bits(self.clock.load(std::sync::atomic::Ordering::Relaxed))
    }
}

pub enum Output {
    /// `whole` is its size in the file, when it was made smaller.
    Picture { width: u32, height: u32, bgra: Vec<u8>, whole: (u32, u32) },
    /// A picture that stays on the graphics card.
    #[cfg(windows)]
    Card(std::sync::Arc<Surface>),
    Sound(Audio),
    SilentTrack,
    Progress,
}

/// Planar YUV to GPUI's BGRA pixels, in the colours the video means, upright and with square pixels.
fn convert(frame: &YuvFrame, colours: Yuv, light: Option<&crate::hdrfilm::Light>, turn: u8, shape: (u32, u32)) -> Result<Output, String> {
    let (w, h) = (frame.width, frame.height);
    if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 || w * h > 33_554_432 {
        return Err("Unsupported video dimensions".into());
    }
    let mut bgra = colours.picture(w, &frame.y, &frame.u, &frame.v);
    if let Some(light) = light {
        light.on_screen(&mut bgra, w);
    }
    let stored = (w as u32, h as u32);
    let size = crate::marks::squared(stored, shape);
    let bgra = crate::gpu::turned(crate::gpu::stretched(bgra, stored, size)?, size.0 as usize, turn);
    let (width, height) = crate::gpu::turned_size(size, turn);
    Ok(Output::Picture { width, height, bgra, whole: (width, height) })
}

/// Pictures of 8 bits a colour are decoded on several threads. The few files with more bits are
/// decoded on one, and put in the order they're shown in here.
enum Decoder {
    Eight(StreamDecoder),
    More { from: Decoder16, reorder: usize, part: u32, waiting: Vec<((u32, i32), YuvFrame16)> },
}

impl Decoder {
    fn new(says: &StreamInfo) -> Decoder {
        // Pictures wait for earlier ones only as long as the file says they must (it may not say:
        // 16, the most there is).
        let reorder = says.max_reorder_frames.map_or(16, |n| n as usize);
        if says.bit_depth > 8 {
            return Decoder::More { from: Decoder16::new(), reorder, part: 0, waiting: Vec::new() };
        }
        // More than four at a time cost more work and memory for little speed.
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        Decoder::Eight(StreamDecoder::new(threads, reorder))
    }

    /// Takes one unit of the file, and gives the pictures that are ready, in the order they're shown.
    fn decode(&mut self, unit: &[u8]) -> Result<Vec<YuvFrame>, String> {
        match self {
            Decoder::Eight(from) => from.decode_nal(unit).map_err(|e| format!("{e:?}")),
            Decoder::More { from, reorder, part, waiting } => {
                // The first piece of a picture that needs no earlier one.
                *part += u32::from(unit.len() > 1 && unit[0] & 0x1F == 5 && unit[1] & 0x80 != 0);
                let made = from.decode(&[&[0, 0, 1], unit].concat()).map_err(|e| format!("{e:?}"))?;
                waiting.extend(made.map(|f| ((*part, from.last_poc()), f)));
                waiting.sort_by_key(|(at, _)| *at);
                // Nothing of the part before comes any more.
                let old = waiting.iter().filter(|((p, _), _)| p != part).count();
                let ready = old.max(waiting.len().saturating_sub(*reorder));
                Ok(waiting.drain(..ready).map(|(_, f)| eight(&f)).collect())
            }
        }
    }

    /// How many pictures are still to come from what it took.
    fn pending(&self) -> usize {
        match self {
            Decoder::Eight(from) => from.pending(),
            Decoder::More { from, waiting, .. } => from.pending() + waiting.len(),
        }
    }

    /// The pictures that are left at the end.
    fn flush(&mut self) -> Vec<YuvFrame> {
        match self {
            Decoder::Eight(from) => from.flush(),
            Decoder::More { from, part, waiting, .. } => {
                while let Some(f) = from.flush() {
                    waiting.push(((*part, from.last_poc()), f));
                }
                waiting.sort_by_key(|(at, _)| *at);
                waiting.drain(..).map(|(_, f)| eight(&f)).collect()
            }
        }
    }

    /// What went wrong in a picture since the last call: it was filled from the one before.
    fn error(&mut self) -> Option<String> {
        match self {
            Decoder::Eight(from) => from.take_error().map(|e| format!("{e:?}")),
            Decoder::More { .. } => None,
        }
    }

    /// A picture that was shown: the next one is made in its memory.
    fn recycle(&mut self, frame: YuvFrame) {
        if let Decoder::Eight(from) = self {
            from.recycle_frame(frame);
        }
    }
}

/// Decoded pictures in the order they're shown, each with its time. Some files give times in the
/// order of decoding, also when that's another one: a picture gets the earliest time that is left.
pub(crate) struct Timed {
    decoder: Decoder,
    stamps: VecDeque<f64>,
    last: f64,
    decoded: usize,
    /// The time of the first sound after the last packet.
    quiet: Option<f64>,
}

impl Timed {
    pub(crate) fn new(says: &StreamInfo) -> Timed {
        Timed { decoder: Decoder::new(says), stamps: VecDeque::new(), last: 0., decoded: 0, quiet: None }
    }

    /// The units that come before all pictures.
    pub(crate) fn head<'a>(&mut self, units: impl Iterator<Item = &'a [u8]>) -> Result<(), String> {
        units.into_iter().try_for_each(|unit| self.decoder.decode(unit).map(|_| ()))
    }

    /// Takes the units of the picture at `pts`, and gives those that are ready.
    pub(crate) fn take<'a>(&mut self, units: impl Iterator<Item = &'a [u8]>, pts: f64) -> Result<Vec<(f64, YuvFrame)>, String> {
        if self.stamps.len() >= 256 {
            return Err("Too many packets without a picture".into());
        }
        self.quiet = None;
        self.stamps.insert(self.stamps.partition_point(|t| *t <= pts), pts);
        let prior = std::mem::replace(&mut self.last, pts);
        let mut ready = Vec::new();
        for unit in units {
            let made = self.decoder.decode(unit);
            // Windows may be able to play what can't be decoded here from the beginning on.
            // Later on, damaged pictures are left out.
            if let Some(e) = made.as_ref().err().cloned().or_else(|| self.decoder.error()).filter(|_| self.decoded == 0) {
                return Err(e);
            }
            for frame in made.unwrap_or_default() {
                self.decoded += 1;
                ready.push((self.stamps.pop_front().unwrap_or(pts), frame));
            }
        }
        // Nothing comes of this packet, or of the one before: its time isn't for another picture.
        while self.stamps.len() > self.decoder.pending() {
            let lost = [pts, prior].iter().find_map(|lost| self.stamps.iter().position(|t| t == lost));
            self.stamps.remove(lost.unwrap_or(self.stamps.len() - 1));
        }
        Ok(ready)
    }

    /// Sound for `at` was read. After much of it without a packet, this gives the pictures that are left: what
    /// comes later is shown later, too. (The decoder keeps at least one until it gets the next.)
    pub(crate) fn alone(&mut self, at: f64, times: &Times) -> Result<Vec<(f64, YuvFrame)>, String> {
        let since = *self.quiet.get_or_insert(at);
        if at - since < ALONE || self.stamps.back().is_none_or(|last| *last > at - ALONE) || !times.in_step() {
            return Ok(Vec::new());
        }
        let left = self.end();
        self.stamps.clear();
        left
    }

    /// The pictures that are left at the end.
    pub(crate) fn end(&mut self) -> Result<Vec<(f64, YuvFrame)>, String> {
        let made = self.decoder.flush();
        if let Some(e) = self.decoder.error().filter(|_| self.decoded == 0) {
            return Err(e);
        }
        self.decoded += made.len();
        Ok(made.into_iter().map(|frame| (self.stamps.pop_front().unwrap_or(self.last), frame)).collect())
    }

    pub(crate) fn recycle(&mut self, frame: YuvFrame) {
        self.decoder.recycle(frame);
    }
}

pub(crate) fn eight(f: &YuvFrame16) -> YuvFrame {
    let plane = |values: &[u16], bits: u8| {
        let less = bits.saturating_sub(8);
        values.iter().map(|v| ((u32::from(*v) + (1 << less >> 1)) >> less).min(255) as u8).collect()
    };
    YuvFrame { width: f.width, height: f.height, y: plane(&f.y, f.bit_depth), u: plane(&f.u, f.bit_depth_chroma), v: plane(&f.v, f.bit_depth_chroma) }
}

/// The units in a piece of an MP4 or MKV file, which each come after their length.
pub(crate) fn units(mut data: &[u8], length: usize) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        let (head, rest) = data.split_at_checked(length)?;
        let size = head.iter().fold(0usize, |n, b| n << 8 | *b as usize);
        let (unit, rest) = rest.split_at_checked(size)?;
        data = rest;
        Some(unit)
    })
}

/// What such a file says about all its pictures: the length of a length, and the units that come first.
pub(crate) fn config(data: &[u8]) -> Option<(usize, Vec<&[u8]>)> {
    let length = (data.get(4)? & 3) as usize + 1;
    let mut rest = data.get(5..).filter(|_| data[0] == 1)?;
    let mut first = Vec::new();
    for most in [0x1F, 0xFF] {
        let (count, left) = rest.split_first()?;
        rest = left;
        for _ in 0..count & most {
            let unit = units(rest, 2).next()?;
            rest = &rest[2 + unit.len()..];
            first.push(unit);
        }
    }
    Some((length, first))
}

/// A picture that needs no earlier one (an IDR).
pub(crate) fn is_key(data: &[u8], length: usize) -> bool {
    units(data, length).any(|unit| unit.first().is_some_and(|b| b & 0x1F == 5))
}

pub(crate) fn reader(path: &Path) -> Result<Box<dyn FormatReader>, String> {
    let file = crate::mkvcues::Source::open(path).map_err(|e| e.to_string())?;
    let source = MediaSourceStream::new(Box::new(file), Default::default());
    symphonia::default::get_probe().probe(&Hint::new(), source, Default::default(), Default::default()).map_err(|e| format!("Unsupported container: {e}"))
}

/// The largest size that the pictures from `start` to `end` seconds have (`end` <= `start`: to the end),
/// upright and with square pixels. None: all have that of the first in the file, or their kind isn't
/// known here. (An MKV or WebM file is read up to `end` to find out, an MP4 only says it for all of it.)
/// An error only when `look` is to stop.
pub fn largest(path: &Path, start: f64, end: f64, look: &crate::movie::Look) -> Result<Option<(u32, u32)>, String> {
    /// More pixels than any picture has: that's damage.
    const MOST: u64 = 1 << 26;
    let marks = crate::marks::of(path);
    let mut sizes: Vec<(u32, u32)> = Vec::new();
    let mut first = None;
    let mut found = |t: f64, size: (u32, u32), shape: Option<(u32, u32)>| {
        if u64::from(size.0) * u64::from(size.1) > MOST || (end > start && t >= end) {
            return;
        }
        let size = crate::gpu::turned_size(crate::marks::squared(size, marks.shape.or(shape).unwrap_or((1, 1))), marks.turn);
        first.get_or_insert(size);
        if t <= start {
            sizes.clear();
        }
        if !sizes.contains(&size) {
            sizes.push(size);
        }
    };
    if crate::mp4meta::is_mp4(path) {
        crate::mp4meta::sizes(path).into_iter().for_each(|(size, shape)| found(start + 1e-9, size, shape));
    } else {
        let Ok(mut reader) = reader(path) else { return Ok(None) };
        let Some((id, clock, video)) = reader.tracks().iter().find_map(|t| Some((t.id, t.time_base, t.codec_params.as_ref()?.video()?))) else { return Ok(None) };
        let h264 = |unit: &[u8]| {
            let says = StreamInfo::parse(unit).ok()?;
            Some(((says.width as u32, says.height as u32), crate::marks::h264_shape(unit)))
        };
        let length = match video.codec {
            CODEC_ID_VP9 => None,
            CODEC_ID_H264 => {
                let head = video.extra_data.iter().find(|e| e.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG);
                let Some((length, first)) = head.and_then(|e| config(&e.data)) else { return Ok(None) };
                first.into_iter().filter_map(h264).for_each(|(size, shape)| found(0., size, shape));
                Some(length)
            }
            _ => return Ok(None),
        };
        let all = std::fs::metadata(path).map_or(0, |m| m.len()).max(1) as f64;
        let mut read = 0;
        while let Ok(Some(packet)) = reader.next_packet() {
            read += packet.data.len();
            if packet.track_id != id {
                continue;
            }
            let t = clock.map_or(0., |c| c.calc_time_saturating(packet.pts).as_secs_f64());
            // (Pictures aren't always stored in the order they're shown.)
            if end > start && t > end + 1. {
                break;
            }
            look.go(Some(if end > start { t / end } else { read as f64 / all }))?;
            match length {
                Some(length) => units(&packet.data, length).filter_map(h264).for_each(|(size, shape)| found(t, size, shape)),
                None => crate::marks::vp9_size(&packet.data).into_iter().for_each(|size| found(t, size, None)),
            }
        }
    }
    look.go(None)?;
    // (The first of those that are as large.)
    Ok(sizes.iter().rev().copied().max_by_key(|s| u64::from(s.0) * u64::from(s.1)).filter(|s| sizes.len() > 1 || first != Some(*s)))
}

/// A reader at the last key picture at or before `start` seconds, if one is found. It's a new
/// one: an MP4 reader that came to the end of the file once fails when it gets there again.
pub(crate) fn jump(path: &Path, mut reader: Box<dyn FormatReader>, id: u32, clock: TimeBase, is_key: &dyn Fn(&[u8]) -> bool, start: f64) -> Result<(Box<dyn FormatReader>, bool), String> {
    let secs = |t: Timestamp| clock.calc_time_saturating(t).as_secs_f64();
    let unit = secs(Timestamp::new(1_000_000)) / 1e6;
    for back in [1., 4., 16., 64.] {
        if unit <= 0. || start <= back / 4. {
            break;
        }
        let ts = Timestamp::new(((start - back).max(0.) / unit) as i64);
        if reader.seek(SeekMode::Accurate, SeekTo::Timestamp { ts, track_id: id }).is_err() {
            break;
        }
        let mut key = None;
        while let Ok(Some(packet)) = reader.next_packet() {
            if packet.track_id != id {
                continue;
            }
            if secs(packet.pts) > start {
                break;
            }
            if is_key(&packet.data) {
                key = Some(packet.pts);
            }
        }
        if let Some(ts) = key {
            let mut fresh = self::reader(path)?;
            // (An index can be wrong.)
            if fresh.seek(SeekMode::Accurate, SeekTo::Timestamp { ts, track_id: id }).is_ok_and(|to| to.actual_ts <= ts) {
                return Ok((fresh, true));
            }
            break;
        }
    }
    Ok((self::reader(path)?, false))
}

/// H.264 with more pixels than this takes three times the processor's work here, so Windows plays it.
/// (u32::MAX: the decoder here plays every size.)
pub const LARGE: u32 = 1280 * 720;
const TOO_LARGE: &str = "Too large for the decoder here";
const OTHER_SOUND: &str = "Sound for the other reader";

/// Play with the decoder here, or with Windows' own for what it can't read and for large
/// video. Stops when the receiver is dropped or replaced.
#[cfg(any(windows, test))]
pub fn play(path: &Path, start: f64, emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
    play_on(&View::default(), path, start, &mut None, emit)
}

/// `play`, with the pictures of large video as `view` wants them.
#[cfg(test)]
pub fn play_for(view: &View, path: &Path, start: f64, emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
    play_on(view, path, start, &mut None, emit)
}

/// `play_for`, again and again from other places. `kept` is what stays open from one to the next, for the same
/// `view` and `path`: nothing at first, and nothing where only a new reader is sure to find the place.
pub fn play_on(view: &View, path: &Path, start: f64, kept: &mut Option<crate::mf::Kept>, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
    let shown = std::cell::Cell::new(false);
    // Where the sound ends that was given before the first picture. (Another way may start over then, and give
    // it again.)
    let mut heard = f64::MIN;
    let mut emit = |t, out| {
        match &out {
            Output::Sound(_) if !shown.get() && t < heard - 0.01 => return true,
            Output::Sound(a) if !shown.get() => heard = t + a.long(),
            Output::Sound(_) | Output::SilentTrack | Output::Progress => {}
            _ => shown.set(true),
        }
        emit(t, out)
    };
    if kept.is_some() {
        let done = crate::mf::play_on(view, path, start, kept, &mut emit);
        if done.is_ok() || shown.get() {
            return done;
        }
        // (It can't go on: all is opened anew.)
        *kept = None;
    }
    if view.levels.is_some() {
        let windows = crate::mf::play_on(view, path, start, kept, &mut emit);
        if windows.is_ok() || shown.get() {
            return windows;
        }
    }
    let here = play_here(path, start, LARGE, &mut emit);
    let left = matches!(&here, Err(e) if [TOO_LARGE, OTHER_SOUND].contains(&&e[..]));
    if here.is_ok() || shown.get() {
        return here;
    }
    let windows = crate::mf::play_on(view, path, start, kept, &mut emit);
    if windows.is_err() && left && !shown.get() {
        // (Unless nobody waits for it any more.)
        return if emit(start, Output::Progress) { play_here(path, start, u32::MAX, emit) } else { Ok(()) };
    }
    windows
}

/// H.264. A jump decodes from the key picture before it, since other pictures are built on
/// earlier ones.
fn play_here(path: &Path, start: f64, largest: u32, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
    let mut reader = reader(path)?;
    let track = reader
        .tracks()
        .iter()
        .find(|t| {
            t.codec_params
                .as_ref()
                .and_then(|c| c.video())
                .is_some_and(|v| v.codec == CODEC_ID_H264)
        })
        .ok_or("This viewer needs an H.264 video track.")?;
    let video = track.codec_params.as_ref().and_then(|c| c.video());
    if video.is_some_and(|v| v.width.unwrap_or(0) as u32 * v.height.unwrap_or(0) as u32 > largest) {
        return Err(TOO_LARGE.into());
    }
    let id = track.id;
    let clock = track.time_base.ok_or("Missing video time base")?;
    let extra = track
        .codec_params
        .as_ref()
        .and_then(|c| c.video())
        .and_then(|v| {
            v.extra_data
                .iter()
                .find(|e| e.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG)
        })
        .ok_or("Missing AVC configuration")?;
    let (length, first) = config(&extra.data).ok_or("Missing AVC configuration")?;
    let head = *first.first().ok_or("Missing AVC configuration")?;
    let says = StreamInfo::parse(head).map_err(|e| format!("{e:?}"))?;
    let mut pictures = Timed::new(&says);
    pictures.head(first.into_iter())?;
    let marks = crate::marks::of(path);
    let matrix = Some(says.matrix).filter(|m| *m != 2).or(marks.matrix).unwrap_or(2);
    let matrix = crate::hdrfilm::matrix(matrix, marks.transfer);
    let full = says.full_range;
    let light = crate::hdrfilm::Light::of(marks.transfer);
    let shape = marks.shape.or_else(|| crate::marks::h264_shape(head)).unwrap_or((1, 1));
    let audio_track = reader.default_track(TrackType::Audio);
    let mut audio = audio_track.and_then(|t| {
        let params = t.codec_params.as_ref()?.audio()?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &Default::default())
            .ok()?;
        Some((t.id, t.time_base?, decoder))
    });
    // Only the other reader mixes several sound tracks, or more than two channels, and it knows more kinds of
    // sound. (If it fails: one track is better than none, and pictures without sound are, too.)
    let several = reader.tracks().iter().filter(|t| t.codec_params.as_ref().is_some_and(|c| c.audio().is_some())).count() > 1;
    let plays = audio.as_ref().is_some_and(|a| a.2.codec_params().channels.as_ref().is_none_or(|c| c.count() <= 2));
    if largest != u32::MAX && (several || audio_track.is_some() && !plays) {
        return Err(OTHER_SOUND.into());
    }
    if audio_track.is_some() && audio.is_none() && !emit(start, Output::SilentTrack) {
        return Ok(());
    }
    // The reader gives an MP4's tracks as if they all began at once.
    let waits = crate::mp4meta::waits(path);
    let wait = |id: u32| waits.iter().find(|w| w.0 == id).map_or(0., |w| w.1);
    let sound = audio.as_ref().map(|a| a.0);
    let sound_clock = audio.as_ref().map(|a| a.1);
    let (late, late_sound) = (wait(id), sound.map_or(0., wait));
    let inside = start - late.max(late_sound);
    // After a jump, pictures before the key picture can't be decoded.
    let mut keyed = true;
    if inside > 0. {
        let (there, at_key) = jump(path, reader, id, clock, &|data| is_key(data, length), inside)?;
        (reader, keyed) = (there, !at_key);
    }
    let (mut sounds, times) = (Waiting::default(), Times::of(path));
    let mut count = 0;
    // The last picture before `start`: the one to show when no other comes after it.
    let mut before = None;
    // (None: no other comes for now, and the sound goes on.)
    let mut show = |pictures: &mut Timed, frame: Option<YuvFrame>, pts: f64, sounds: &mut Waiting| -> Result<bool, String> {
        if frame.is_some() {
            sounds.picture(pts);
        }
        if frame.is_some() && pts < start {
            if let Some(old) = frame.and_then(|frame| before.replace(frame)) {
                pictures.recycle(old);
            }
            return Ok(emit(pts, Output::Progress));
        }
        // (The picture that is on the screen at the start comes first, before all sound.)
        if let Some(stays) = before.take_if(|_| count == 0 && (frame.is_none() || pts > start + 0.001)) {
            count += 1;
            let picture = convert(&stays, Yuv::new(matrix, full, stays.height as u32), light, marks.turn, shape)?;
            pictures.recycle(stays);
            if !emit(start, picture) {
                return Ok(false);
            }
        }
        if let Some(frame) = frame {
            count += 1;
            // Before its sound is given: when it can't be shown, Windows starts over.
            let picture = convert(&frame, Yuv::new(matrix, full, frame.height as u32), light, marks.turn, shape)?;
            pictures.recycle(frame);
            while let Some((time, block)) = sounds.with(pts) {
                if !emit(time, Output::Sound(block)) {
                    return Ok(false);
                }
            }
            if !emit(pts, picture) {
                return Ok(false);
            }
        }
        while let Some((time, block)) = sounds.alone(&times) {
            if !emit(time, Output::Sound(block)) {
                return Ok(false);
            }
        }
        Ok(true)
    };
    // The callback for progress also services cancellation while seeking.
    let mut read = || match reader.next_packet() {
        // (A file that was cut off ends there.)
        Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        read => read.map_err(|e| e.to_string()),
    };
    // What a track gives that begins later than the other waits until that one is as far.
    let (later, gap) = if late > late_sound { (Some(id), late - late_sound) } else { (sound, late_sound - late) };
    let mut held = VecDeque::new();
    let mut far = inside.max(0.) + late.min(late_sound);
    let mut next = || -> Result<Option<(f64, Packet)>, String> {
        loop {
            if let Some(due) = held.pop_front_if(|p: &mut (f64, Packet)| p.0 <= far) {
                return Ok(Some(due));
            }
            let Some(packet) = read()? else {
                far = f64::MAX;
                return Ok(held.pop_front());
            };
            let (base, wait) = if packet.track_id == id { (Some(clock), late) } else { (sound_clock, late_sound) };
            let t = base.map_or(0., |b| b.calc_time_saturating(packet.pts).as_secs_f64()) + wait;
            if gap > 0. && later == Some(packet.track_id) {
                // (The other one has ended.)
                if t - gap > far + 2. {
                    far = f64::MAX;
                }
                held.push_back((t, packet));
                continue;
            }
            if sound.is_none_or(|s| [id, s].contains(&packet.track_id)) {
                far = far.max(t);
            }
            return Ok(Some((t, packet)));
        }
    };
    while let Some((t, packet)) = next()? {
        if packet.track_id == id {
            keyed = keyed || is_key(&packet.data, length);
            if !keyed {
                continue;
            }
            for (t, frame) in pictures.take(units(&packet.data, length), t)? {
                if !show(&mut pictures, Some(frame), t, &mut sounds)? {
                    return Ok(());
                }
            }
        } else if let Some((aid, _, dec)) = audio.as_mut() {
            if packet.track_id != *aid {
                continue;
            }
            for (t, frame) in pictures.alone(t, &times)? {
                if !show(&mut pictures, Some(frame), t, &mut sounds)? {
                    return Ok(());
                }
            }
            if sounds.is_alone(&times) && !show(&mut pictures, None, start, &mut sounds)? {
                return Ok(());
            }
            if t < start {
                continue;
            }
            if let Ok(buf) = dec.decode(&packet) {
                let mut samples = vec![0i16; buf.samples_interleaved()];
                buf.copy_to_slice_interleaved(&mut samples);
                sounds.add(
                    t,
                    Audio {
                        samples,
                        rate: buf.spec().rate(),
                        channels: buf.spec().channels().count() as u16,
                    },
                );
            }
        }
    }
    for (t, frame) in pictures.end()? {
        if !show(&mut pictures, Some(frame), t, &mut sounds)? {
            return Ok(());
        }
    }
    if pictures.decoded == 0 {
        return Err("No decodable frames".into());
    }
    if count == 0 {
        let last = before.ok_or("Past the end of the video")?;
        if !emit(start, convert(&last, Yuv::new(matrix, full, last.height as u32), light, marks.turn, shape)?) {
            return Ok(());
        }
    }
    for (t, block) in sounds {
        if !emit(t, Output::Sound(block)) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testvideos::*;

    /// A still screen gets a picture every half second. Close to the end, the last one is shown.
    #[test]
    fn last_picture_lasts_to_the_end() {
        let file = std::env::temp_dir().join(format!("sharecrab-last-{}.mp4", crate::naming::random_u64()));
        crate::rec_native::encode_still(&image::RgbaImage::from_pixel(640, 360, image::Rgba([30, 200, 20, 255])), &file, 3.0, 30, 4000).unwrap();
        // (With all of the graphics card's encoders busy, Windows' own writes a kind of MP4 that only
        // Windows' decoder reads here.)
        let ours = std::fs::read(&file).unwrap().windows(4).any(|b| b == b"avc1");
        for windows in [false, true].into_iter().filter(|w| *w || ours) {
            let mut times = Vec::new();
            let emit = |t, out| {
                if matches!(out, Output::Picture { .. }) {
                    times.push(t);
                }
                true
            };
            let done = if windows { crate::mf::play_for(&View::default(), &file, 2.9, emit) } else { play_here(&file, 2.9, u32::MAX, emit) };
            assert_eq!((done, times), (Ok(()), vec![2.9]), "with Windows' decoder: {windows}");
        }
        let _ = std::fs::remove_file(&file);
    }

    /// A video that stays open gives the same from every place as one that is opened there: forwards and
    /// backwards, after it was left in the middle and after its end.
    #[test]
    fn an_open_video_plays_every_place_as_a_new_one() {
        use crate::{icons::Room, mf};
        let _s = mf::Session::start().unwrap();
        let file = temp("places");
        let turned = file.with_extension("turned.mp4");
        let parts = file.with_extension("parts.mp4");
        let shades: Vec<[[u8; 3]; 2]> = (0..60).map(|n| [[40 + n * 3, 90, 60], [60, 200 - n * 2, 90]]).collect();
        let looks: Vec<Look> = shades.iter().map(|s| Look { colours: s, ..HD }).collect();
        exact_pictures(&file, 320, 240, Kind { sound: true, starts: 12, ..PLAIN }, &looks);
        let mkv = as_mkv(&file, &[]);
        let indexed = file.with_extension("index.mkv");
        let mut tracks = stored(&file, &[]);
        tracks[0].keys = 12;
        mkv_with(&indexed, &tracks, 2000., true);
        std::fs::copy(&file, &turned).unwrap();
        mark(&turned, 1);
        std::fs::copy(&file, &parts).unwrap();
        in_parts(&parts, &[(12, 0., true), (24, 0.4, true), (24, 1.2, true)]);
        // What was given: pictures by a few of their pixels, sound by its samples.
        type Given = Vec<(f64, (u32, u32), Vec<i32>)>;
        let keep = |all: &mut Given, passed: &mut usize, t, out: Output| match out {
            Output::Picture { width, height, bgra, .. } => all.push((t, (width, height), bgra.iter().step_by(997).map(|v| i32::from(*v)).collect())),
            #[cfg(windows)]
            Output::Card(p) => {
                let (width, px) = from_card(&p);
                all.push((t, (width, px.len() as u32 / 4 / width), px.iter().step_by(997).map(|v| i32::from(*v)).collect()));
            }
            Output::Sound(a) => all.push((t, (0, 0), a.samples.iter().map(|v| i32::from(*v) / 100).collect())),
            Output::Progress => *passed += 1,
            Output::SilentTrack => {}
        };
        let views = [
            ("as it is", View::default()),
            ("edited", View { levels: Some(Default::default()), ..Default::default() }),
            ("made smaller", View::new(None, Room::of(100., 100.))),
            ("on the card", View::new(mf::shared_device().and_then(crate::os::card::shared), Room::default())),
        ];
        for path in [&file, &mkv, &indexed, &turned, &parts] {
            let stays = path.extension().unwrap() != "mkv";
            #[cfg(windows)]
            let stays = stays && mf::can_stay(path);
            for (how, view) in &views {
                for direct in [false, true] {
                    let mut kept = None;
                    for (start, most) in [(0., 9), (1.5, 9), (0.41, 9), (1.9, usize::MAX), (0., 9), (1.97, usize::MAX), (0.7, 1), (0.7, usize::MAX), (0., usize::MAX)] {
                        let what = format!("{} {how} {direct} from {start}", path.display());
                        let (mut open, mut new, mut passed) = (Given::new(), Given::new(), [0; 2]);
                        let each = |t, out| {
                            keep(&mut open, &mut passed[0], t, out);
                            open.len() < most
                        };
                        if direct { mf::play_on(view, path, start, &mut kept, each) } else { play_on(view, path, start, &mut kept, each) }.unwrap();
                        let each = |t, out| {
                            keep(&mut new, &mut passed[1], t, out);
                            new.len() < most
                        };
                        if direct { mf::play_for(view, path, start, each) } else { play_for(view, path, start, each) }.unwrap();
                        // (The decoder has several threads: a picture can be ready just before or after a sound.)
                        let [open, new] = [open, new].map(|all| all.into_iter().partition::<Given, _>(|g| g.1 == (0, 0)));
                        let many = [open.0.len(), open.1.len(), new.0.len(), new.1.len()];
                        assert!(many[0] + many[1] > 0 && (most < usize::MAX || many[..2] == many[2..]), "{what}: {many:?}");
                        for (a, b) in open.0.iter().zip(&new.0).chain(open.1.iter().zip(&new.1)) {
                            assert!((a.0 - b.0).abs() < 0.0005 && a.1 == b.1 && a.2.len() == b.2.len(), "{what}: {} {:?} {} is not {} {:?} {}", a.0, a.1, a.2.len(), b.0, b.1, b.2.len());
                            assert!(a.2.iter().zip(&b.2).all(|(a, b)| (a - b).abs() <= 2), "{what}: another picture or sound at {}", a.0);
                        }
                        // (An open one doesn't read more of the file to get there.)
                        assert!(passed[0] <= passed[1], "{what}: {passed:?} pictures on the way");
                        // (Only then is anything gained.)
                        assert!(!direct || !stays || kept.is_some(), "{what}: not kept open");
                    }
                }
            }
        }
        [file, mkv, indexed, turned, parts].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// Windows plays large H.264: the same pictures at the same times as the decoder here.
    #[test]
    #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
    fn large_video_looks_the_same() {
        use crate::mf;
        let file = std::env::temp_dir().join(format!("sharecrab-large-{}.mp4", crate::naming::random_u64()));
        let (w, h) = (1920u32, 1080u32);
        {
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&file, w, h, 30, 20_000, 0).unwrap();
            for i in 0..30i64 {
                let px: Vec<u8> = (0..w * h).flat_map(|p| [(i * 8) as u8, (p % w / 8) as u8, 60, 255]).collect();
                wr.write(&px, i * 333_333, 333_333).unwrap();
            }
            wr.finish().unwrap();
        }
        assert_eq!(play_here(&file, 0., LARGE, |_, _| true), Err(TOO_LARGE.into()));
        for start in [0., 0.5] {
            let (mut here, mut windows) = (Vec::new(), Vec::new());
            let keep = |all: &mut Vec<_>, t, out| {
                if let Output::Picture { width, height, bgra, .. } = out {
                    assert_eq!((width, height), (w, h));
                    all.push((t, bgra.chunks_exact(4).step_by(9973).map(|p| [p[0], p[1], p[2]]).collect::<Vec<_>>()));
                }
                true
            };
            play_here(&file, start, u32::MAX, |t, out| keep(&mut here, t, out)).unwrap();
            play(&file, start, |t, out| keep(&mut windows, t, out)).unwrap();
            assert!(here.len() >= 14 && here.len() == windows.len(), "{} {}", here.len(), windows.len());
            for ((t, a), (u, b)) in here.iter().zip(&windows) {
                assert!((t - u).abs() < 0.002, "{t} {u}");
                let off = a.iter().zip(b).flat_map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c]))).max();
                assert!(off < Some(8), "{off:?} at {t}");
            }
        }
        let _ = std::fs::remove_file(&file);
    }

    /// A picture on the graphics card as B,G,R,X, with the colours its shader is told to use.
    #[cfg(windows)]
    pub(crate) fn from_card(p: &gpui::D3D11Surface) -> (u32, Vec<u8>) {
        use windows::Win32::Graphics::Direct3D11::*;
        unsafe {
            let tex = p.texture().unwrap();
            let device = tex.GetDevice().unwrap();
            let mut d = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut d);
            let desc = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..d };
            let mut copy = None;
            device.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
            let (copy, ctx) = (copy.unwrap(), device.GetImmediateContext().unwrap());
            ctx.CopyResource(&copy, &tex);
            let mut at = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut at)).unwrap();
            let (pitch, rows) = (at.RowPitch as usize, d.Height as usize);
            let data = std::slice::from_raw_parts(at.pData as *const u8, pitch * rows * 3 / 2);
            let area = p.visible();
            let [x0, y0, w, h] = [area.origin.x.0, area.origin.y.0, area.size.width.0, area.size.height.0].map(|v| v as usize);
            let mut out = Vec::new();
            for (y, x) in (y0..y0 + h).flat_map(|y| (x0..x0 + w).map(move |x| (y, x))) {
                let c = pitch * (rows + y / 2) + x / 2 * 2;
                let yuv = [data[y * pitch + x], data[c], data[c + 1]].map(|v| v as f32 / 255.);
                let [r, g, b] = p.color_matrix().map(|m| ((m[0] * yuv[0] + m[1] * yuv[1] + m[2] * yuv[2] + m[3]) * 255.).round() as u8);
                out.extend([b, g, r, 255]);
            }
            ctx.Unmap(&copy, 0);
            (w as u32, out)
        }
    }

    /// An HDR film's white is white, however it is read, and in what is made of it. (Its number is 148 of 255.)
    #[test]
    fn an_hdr_film_is_not_pale() {
        use crate::{convert, mf};
        let _s = mf::Session::start().unwrap();
        let [file, small] = ["hdr", "hdr-made"].map(temp);
        exact_video(&file, 320, 240, &[[148; 3], [0; 3], [255; 3]], 9, (0.2627, 0.0593), false);
        let look = |out| {
            let (width, px) = match out {
                Output::Picture { width, bgra, .. } => (width, bgra),
                #[cfg(windows)]
                Output::Card(p) => from_card(&p),
                _ => return true,
            };
            let shown = [1, 3, 5].map(|sixth| px[((120 * width + width * sixth / 6) * 4) as usize]);
            assert!((230..=246).contains(&shown[0]) && shown[1] <= 2 && shown[2] >= 252, "{shown:?}");
            false
        };
        play_here(&file, 0., u32::MAX, |_, out| look(out)).unwrap();
        for view in [View::default(), View { card: mf::shared_device(), ..Default::default() }] {
            mf::play_for(&view, &file, 0., |_, out| look(out)).unwrap();
        }
        mf::play_soft(&file, |_, out| look(out)).unwrap();
        let made = small.with_extension(crate::movie::RECORDED);
        let format = if crate::movie::WEBM_ONLY { convert::Format::Vp9 } else { convert::Format::H264 };
        convert::convert(&file, &made, &convert::Options { format, quality: 3, width: 0, start: 0., end: 0., fps: 10., sound: false, ffmpeg: None, plain_colours: false }, &Default::default()).unwrap();
        mf::play_soft(&made, |_, out| look(out)).unwrap();
        // (Only the MKV around it says that it's HDR, and then the MP4 that a part is copied to.)
        exact_video(&file, 320, 240, &[[148; 3], [0; 3], [255; 3]], 2, (0.2627, 0.0593), false);
        let mkv = as_mkv(&file, &el(0x55B0, &num(0x55BA, 16)));
        play_here(&mkv, 0., u32::MAX, |_, out| look(out)).unwrap();
        #[cfg(target_os = "linux")]
        {
            mf::remux(&mkv, &file, 0, 0).unwrap();
            assert_eq!(crate::marks::of(&file).transfer, Some(16));
            play_here(&file, 0., u32::MAX, |_, out| look(out)).unwrap();
        }
        [file, made, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// Every way a video is read shows the colours the file means: small and large pictures,
    /// each colour standard, limited and full range.
    #[test]
    fn colours_the_file_means() {
        use crate::mf;
        let _s = mf::Session::start().unwrap();
        let colours = [[255u8, 0, 0], [0, 255, 0], [0, 120, 212], [200, 80, 60], [128, 128, 128], [255, 255, 255], [0, 0, 0], [240, 220, 30]];
        let (hd, sd) = ((0.2126, 0.0722), (0.299, 0.114));
        let file = std::env::temp_dir().join(format!("sharecrab-tags-{}.mp4", crate::naming::random_u64()));
        let mut wrong = Vec::new();
        let view = View { card: mf::shared_device(), ..Default::default() };
        for (w, h) in [(320u32, 240u32), (1024, 576), (1024, 592), (1280, 720)] {
            // (A file that doesn't say: the old standard up to 576 rows, as players take it.)
            for (matrix, k) in [(1, hd), (6, sd), (2, if h <= 576 { sd } else { hd })] {
                for full in [false, true] {
                    exact_video(&file, w, h, &colours, matrix, k, full);
                    let mut check = |how: &str, width: u32, px: &[u8], bgr: bool| {
                        let off = |i: usize| {
                            let at = ((h / 2 * width + width * i as u32 / 8 + width / 16) * 4) as usize;
                            let p = &px[at..at + 3];
                            (0..3).map(|c| p[if bgr { 2 - c } else { c }].abs_diff(colours[i][c])).max().unwrap()
                        };
                        let worst = (0..8).map(off).max().unwrap();
                        println!("{w}x{h} matrix {matrix} full {full}: {how} is off by {worst}");
                        if worst > 3 {
                            wrong.push(format!("{w}x{h} matrix {matrix} full {full}: {how} {worst}"));
                        }
                    };
                    let mut one = |how: &str, out| {
                        let (width, bgra) = match out {
                            Output::Picture { width, bgra, .. } => (width, bgra),
                            #[cfg(windows)]
                            Output::Card(p) => from_card(&p),
                            _ => return true,
                        };
                        check(how, width, &bgra, true);
                        false
                    };
                    play_here(&file, 0., u32::MAX, |_, out| one("the decoder here", out)).unwrap();
                    mf::play_for(&View::default(), &file, 0., |_, out| one("Windows", out)).unwrap();
                    mf::play_for(&view, &file, 0., |_, out| {
                        assert!(cfg!(target_os = "linux") || !matches!(out, Output::Picture { .. }), "not kept on the graphics card");
                        one("Windows on the window's graphics card", out)
                    })
                    .unwrap();
                    mf::play_soft(&file, |_, out| one("Windows without the graphics card", out)).unwrap();
                    mf::decode_from(&file, 0, |px, width, _, _| {
                        check("Windows for tools", width, &px, false);
                        false
                    })
                    .unwrap();
                }
            }
        }
        let _ = std::fs::remove_file(&file);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// The size and the largest difference to a colour.
    fn off(out: &Output, colour: [u8; 3]) -> Option<((u32, u32), u8)> {
        let (w, px) = match out {
            Output::Picture { width, bgra, .. } => (*width, bgra.clone()),
            #[cfg(windows)]
            Output::Card(p) => from_card(p),
            _ => return None,
        };
        let worst = px.chunks_exact(4).flat_map(|p| (0..3).map(|c| p[2 - c].abs_diff(colour[c]))).max()?;
        Some(((w, px.len() as u32 / 4 / w), worst))
    }

    /// Videos that phones store turned are upright wherever they're shown and in all that is
    /// made of them, once.
    #[test]
    #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
    fn turned_videos_are_upright() {
        use crate::{convert, icons::Room, mf, vidtools};
        let _s = mf::Session::start().unwrap();
        let colours = [[200, 80, 60], [60, 160, 80], [50, 70, 190]];
        // Played here, and by Windows.
        // (The larger one has rows that aren't shown.)
        for (w, h, hidden) in [(480, 272, 0), (1280, 728, 4)] {
            for turn in 0..4u8 {
                let file = temp("turned");
                exact_pictures(&file, w, h + 2 * hidden, Kind { hidden, ..PLAIN }, &[Look { colours: &colours, ..HD }; 12]);
                mark(&file, turn);
                let size = crate::gpu::turned_size((w, h), turn);
                // Red, green and blue, from the side that was stored on the left, up to the edges.
                let check = |what: &str, bgra: &[u8], (pw, ph): (u32, u32), of: (u32, u32)| {
                    assert!((pw as f64 / ph as f64 - of.0 as f64 / of.1 as f64).abs() < 0.02, "{what} {turn}: {pw} x {ph}");
                    for n in 0..3 {
                        let along = |side: u32, back: bool| side * if back { 5 - 2 * n } else { 1 + 2 * n } / 6;
                        for part in [0, 1, 2] {
                            let across = |side: u32| 1 + (side - 3) * part / 2;
                            let (x, y) = if turn % 2 == 0 { (along(pw, turn == 2), across(ph)) } else { (across(pw), along(ph, turn == 3)) };
                            let p = &bgra[((y * pw + x) * 4) as usize..][..3];
                            assert!((0..3).all(|c| p[2 - c].abs_diff(colours[n as usize][c]) < 25), "{what} {turn}: {p:?} at {x}, {y}");
                        }
                    }
                };
                let shown = |what: &str, file: &Path, view: &View, of: (u32, u32), windows: bool| {
                    let mut seen = 0;
                    let each = |_, out| {
                        match out {
                            Output::Picture { width, height, bgra, whole } => {
                                assert_eq!(whole, of, "{what} {turn}");
                                check(what, &bgra, (width, height), of);
                                seen += 1;
                            }
                            #[cfg(windows)]
                            Output::Card(p) => {
                                assert!(turn == 0, "{what} {turn}: left on the card");
                                let (w, px) = from_card(&p);
                                check(what, &px, (w, px.len() as u32 / 4 / w), of);
                                seen += 1;
                            }
                            _ => {}
                        }
                        true
                    };
                    if windows { mf::play_for(view, file, 0., each) } else { play_for(view, file, 0., each) }.unwrap();
                    assert!(seen >= 10, "{what} {turn}: {seen} pictures");
                };
                shown("played", &file, &View::default(), size, false);
                shown("played by Windows", &file, &View::default(), size, true);
                shown("made smaller", &file, &View::new(None, Room::of(200., 200.)), size, true);
                shown("on the card", &file, &View::new(mf::shared_device().and_then(crate::os::card::shared), Room::default()), size, true);
                mf::play_soft(&file, |_, out| {
                    if let Output::Picture { width, height, bgra, .. } = out {
                        assert_eq!((width, height), size);
                        check("without a card", &bgra, size, size);
                    }
                    true
                })
                .unwrap();

                // All that is made of it, with no mark but where it's copied as it is.
                let made = |ext: &str| file.with_extension(format!("made.{ext}"));
                let to = made("mp4");
                vidtools::trim(&file, &to, 0., 0.).unwrap();
                shown("trimmed", &to, &View::default(), size, false);
                assert_eq!(crate::marks::of(&to).turn, turn, "other players need the mark");
                let narrow = size.0 / 4 * 2;
                for (format, ext) in [(convert::Format::H264, "mp4"), (convert::Format::Vp9, "webm"), (convert::Format::Gif, "gif")] {
                    let to = made(ext);
                    convert::convert(&file, &to, &convert::Options { format, quality: 3, width: narrow, start: 0., end: 0., fps: 10., sound: false, ffmpeg: None, plain_colours: false }, &Default::default()).unwrap();
                    if ext == "gif" {
                        let mut img = image::open(&to).unwrap().into_rgba8();
                        img.pixels_mut().for_each(|p| p.0.swap(0, 2));
                        assert_eq!(img.width(), narrow);
                        check("gif", &img, img.dimensions(), size);
                    } else {
                        assert_eq!(crate::marks::of(&to).turn, 0);
                        shown(ext, &to, &View::default(), (narrow, (narrow * size.1 / size.0) & !1), false);
                    }
                    let _ = std::fs::remove_file(&to);
                }
                // H.265 has rows that aren't shown, which Windows doesn't say at first.
                if mf::H265.name().is_some() {
                    let (from, to) = (temp("stored"), made("mp4"));
                    std::fs::copy(&file, &from).unwrap();
                    mark(&from, 0);
                    convert::convert(&from, &to, &convert::Options { format: convert::Format::H265, quality: 3, width: 0, start: 0., end: 0., fps: 10., sound: false, ffmpeg: None, plain_colours: false }, &Default::default()).unwrap();
                    std::fs::remove_file(&from).unwrap();
                    mark(&to, turn);
                    shown("H.265", &to, &View::default(), size, true);
                    shown("H.265 made smaller", &to, &View::new(None, Room::of(200., 200.)), size, true);
                }
                // The third that is red, and a part of its other side.
                let third = size.0.max(size.1) / 3 & !1;
                let crop = match turn { 0 => (0, 16, third, 200), 1 => (16, 0, 200, third), 2 => (size.0 - third, 16, third, 200), _ => (16, size.1 - third, 200, third) };
                let of = |v: u32, all: u32| v as f32 / all as f32;
                let part = [of(crop.0, size.0), of(crop.1, size.1), of(crop.0 + crop.2, size.0), of(crop.1 + crop.3, size.1)];
                for ext in ["mp4", "gif"] {
                    let to = vidtools::export(&file, if ext == "gif" { crate::convert::Format::Gif } else { crate::convert::Format::H264 }, false, &mf::Edit { crop: Some(part), parts: vec![(0, 3_000_000, 0)], ..Default::default() }).unwrap();
                    let px = if ext == "gif" { Some(image::open(&to).unwrap().into_rgba8()) } else { crate::rec_native::last_frame(&to) }.unwrap();
                    assert_eq!((px.dimensions(), crate::marks::of(&to).turn), ((crop.2, crop.3), 0));
                    assert!([(10, 10), (crop.2 - 10, crop.3 - 10)].iter().all(|&(x, y)| (0..3).all(|c| px.get_pixel(x, y)[c].abs_diff(colours[0][c]) < 25)), "crop {ext} {turn}");
                    std::fs::remove_file(&to).unwrap();
                }
                let _ = std::fs::remove_file(made("mp4"));
                std::fs::remove_file(&file).unwrap();
            }
        }
    }

    /// Columns on the left and rows at the top can be stored and not shown. They stay out of the
    /// player without a card and out of what is made of the video.
    #[test]
    #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
    fn hidden_columns_and_rows_are_left_out() {
        use crate::{convert, mf};
        let _s = mf::Session::start().unwrap();
        let colours = [[200, 80, 60], [60, 160, 80], [50, 70, 190]];
        let file = temp("shifted");
        exact_pictures(&file, 640, 368, Kind { before: 4, ..PLAIN }, &[Look { colours: &colours, ..HD }; 12]);
        // The first colour up to the left edge, the last one up to the right edge, top and bottom.
        let check = |what: &str, bgra: &[u8], size: (u32, u32)| {
            assert_eq!(size, (632, 360), "{what}");
            for (x, n) in [(1, 0), (size.0 - 2, 2)] {
                for y in [1, size.1 - 2] {
                    let p = &bgra[((y * size.0 + x) * 4) as usize..][..3];
                    assert!((0..3).all(|c| p[2 - c].abs_diff(colours[n][c]) < 25), "{what}: {p:?} at {x}, {y}");
                }
            }
        };
        let without_a_card = |what: &str, file: &Path| {
            let mut seen = 0;
            mf::play_soft(file, |_, out| {
                if let Output::Picture { width, height, bgra, .. } = out {
                    check(what, &bgra, (width, height));
                    seen += 1;
                }
                true
            })
            .unwrap();
            assert!(seen > 0, "{what}: no picture");
        };
        without_a_card("played", &file);
        for (format, ext) in [(convert::Format::H264, "mp4"), (convert::Format::Vp9, "webm"), (convert::Format::Gif, "gif")] {
            let to = file.with_extension(format!("made.{ext}"));
            convert::convert(&file, &to, &convert::Options { format, quality: 3, width: 0, start: 0., end: 0., fps: 10., sound: false, ffmpeg: None, plain_colours: false }, &Default::default()).unwrap();
            if ext == "gif" {
                let mut img = image::open(&to).unwrap().into_rgba8();
                img.pixels_mut().for_each(|p| p.0.swap(0, 2));
                check(ext, &img, img.dimensions());
            } else {
                without_a_card(ext, &to);
            }
            std::fs::remove_file(&to).unwrap();
        }
        std::fs::remove_file(&file).unwrap();
    }

    /// A graphics card that can't decode: the pictures come through memory.
    #[test]
    #[cfg(windows)]
    fn a_card_that_cannot_decode_is_left_out() {
        use crate::mf;
        use windows::Win32::{Foundation::HMODULE, Graphics::Direct3D::D3D_DRIVER_TYPE_WARP, Graphics::Direct3D11::*};
        let _s = mf::Session::start().unwrap();
        let file = temp("warp");
        exact_pictures(&file, 1280, 720, PLAIN, &[HD; 3]);
        let mut view = View::default();
        unsafe { D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut view.card), None, None) }.unwrap();
        let mut pictures = 0;
        let played = mf::play_for(&view, &file, 0., |_, out| {
            assert!(!matches!(out, Output::Card(_)));
            pictures += u32::from(matches!(out, Output::Picture { .. }));
            true
        });
        let _ = std::fs::remove_file(&file);
        assert_eq!((played, pictures), (Ok(()), 3));
    }

    /// The decoder alone doesn't deinterlace, so such a video goes through Windows' converter. That's
    /// only known at its first picture, and no sound is given before it: it would play twice.
    #[test]
    fn an_interlaced_video_starts_once() {
        use crate::mf;
        let _s = mf::Session::start().unwrap();
        let file = temp("fields");
        exact_pictures(&file, 1280, 736, Kind { fields: true, sound: true, ..PLAIN }, &[HD; 12]);
        let view = View { card: mf::shared_device(), ..Default::default() };
        let (mut pictures, mut sounds) = (Vec::new(), Vec::new());
        let played = mf::play_for(&view, &file, 0., |t, out| {
            match &out {
                #[cfg(windows)]
                Output::Card(_) => panic!("not deinterlaced"),
                Output::Sound(_) => sounds.push(t),
                Output::Picture { .. } => pictures.push((t, off(&out, RED[0]).unwrap())),
                _ => {}
            }
            true
        });
        let mut here = 0;
        let ours = play_here(&file, 0., u32::MAX, |_, out| {
            here += u32::from(off(&out, RED[0]).is_some_and(|o| o.1 <= 3));
            true
        });
        let _ = std::fs::remove_file(&file);
        assert_eq!((played, ours, here), (Ok(()), Ok(()), 12));
        assert!(pictures.len() >= 11 && pictures.iter().all(|(_, o)| o.1 <= 3), "{pictures:?}");
        assert!(pictures.windows(2).all(|p| p[1].0 > p[0].0), "{pictures:?}");
        assert!(sounds.len() > 5 && sounds.windows(2).all(|s| s[1] > s[0]), "{sounds:?}");
    }

    /// Without the graphics card's help much larger pictures are made half as large, or a quarter.
    #[cfg(target_os = "linux")]
    #[test]
    fn pictures_are_halved_for_a_small_window() {
        use crate::icons::Room;
        let file = temp("halves");
        exact_pictures(&file, 1280, 736, Kind { hidden: 4, ..PLAIN }, &[HD; 2]);
        for (room, size) in [((801., 700.), (1280, 728)), ((640., 700.), (640, 364)), ((200., 200.), (320, 182))] {
            let mut seen = 0;
            play_for(&View::new(None, Room::of(room.0, room.1)), &file, 0., |_, out| {
                if let Output::Picture { whole, .. } = &out {
                    assert_eq!((*whole, off(&out, RED[0]).map(|o| (o.0, o.1 <= 3))), ((1280, 728), Some((size, true))));
                    seen += 1;
                }
                true
            })
            .unwrap();
            assert_eq!(seen, 2);
        }
        let _ = std::fs::remove_file(&file);
    }

    /// The graphics card makes pictures the size they're shown, also when that changes, and with
    /// rows that aren't shown. No edge gets another colour.
    #[test]
    #[cfg(windows)]
    fn pictures_come_as_large_as_the_window() {
        use crate::{icons::Room, mf};
        let _s = mf::Session::start().unwrap();
        let file = temp("room");
        for hidden in [0, 4] {
            exact_pictures(&file, 1280, 736, Kind { hidden, ..PLAIN }, &[HD; 34]);
            let whole = (1280, 736 - 2 * hidden);
            let view = View::new(None, Room::of(801., 700.));
            let mut sizes = Vec::new();
            let (mut asked, mut short) = (std::time::Instant::now(), true);
            mf::play_for(&view, &file, 0., |_, out| {
                if let Output::Picture { whole: says, .. } = &out {
                    let (size, worst) = off(&out, RED[0]).unwrap();
                    assert!(*says == whole && worst <= 3, "{says:?} {size:?} is off by {worst}");
                    sizes.push(size);
                    match sizes.len() {
                        8 => view.room.set(1111., 1000.),
                        // (Not for long enough.)
                        18 => {
                            asked = std::time::Instant::now();
                            view.room.set(500., 500.)
                        }
                        20 => {
                            // (On a busy computer it can be long enough.)
                            short = asked.elapsed().as_millis() < 200;
                            view.room.set(3000., 3000.)
                        }
                        _ => false,
                    };
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
                true
            })
            .unwrap();
            let fit = |w, h| Room::of(w, h).smaller(whole).unwrap();
            // (Two changes, which can cost two pictures each. One more on a busy computer.)
            assert!(sizes.len() >= if short { 30 } else { 28 }, "{sizes:?}");
            if !short {
                sizes.retain(|s| *s != fit(500., 500.));
            }
            sizes.dedup();
            assert_eq!(sizes, [fit(801., 700.), fit(1111., 1000.), whole]);
        }
        let _ = std::fs::remove_file(&file);
    }

    /// A picture that was kept for the end of the video is read as it was made, also when the window
    /// has another size by then.
    #[test]
    #[cfg(windows)]
    fn a_kept_picture_keeps_its_size() {
        use crate::{icons::Room, mf};
        let _s = mf::Session::start().unwrap();
        let file = temp("kept");
        exact_pictures(&file, 1280, 736, PLAIN, &[HD; 60]);
        let view = View::new(None, Room::of(400., 400.));
        let mut seen = Vec::new();
        mf::play_for(&view, &file, 1.99, |t, out| {
            seen.extend(off(&out, RED[0]));
            if t > 1.95 {
                view.room.set(3000., 3000.);
            }
            true
        })
        .unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].0 .0 <= 400 && seen[0].1 <= 3, "{seen:?}");
        let _ = std::fs::remove_file(&file);
    }

    /// What can't be decoded here goes to Windows, not grey pictures on the screen. One damaged
    /// picture later on is left out, and the others keep their times.
    #[test]
    fn damaged_pictures_are_not_shown() {
        let file = temp("damaged");
        let damage = |which: &dyn Fn(usize) -> bool, at: usize| {
            exact_pictures(&file, 320, 240, PLAIN, &[HD; 11]);
            let mut data = std::fs::read(&file).unwrap();
            let size = 300 * 384;
            let slices: Vec<usize> = (4..data.len() - 1).filter(|&i| data[i] == 0x65 && data[i + 1] == 0x88 && (size..size + 2000).contains(&(u32::from_be_bytes(data[i - 4..i].try_into().unwrap()) as usize))).collect();
            assert_eq!(slices.len(), 11);
            for (_, i) in slices.iter().enumerate().filter(|(n, _)| which(*n)) {
                data[i + at..i + at + 9].fill(if at == 1 { 0 } else { 0xFF });
            }
            std::fs::write(&file, data).unwrap();
            let mut shown = Vec::new();
            let done = play_here(&file, 0., u32::MAX, |t, out| {
                shown.extend(off(&out, RED[0]).map(|o| ((t * 30.).round() as u32, o.1 <= 3)));
                true
            });
            (done, shown)
        };
        let (done, shown) = damage(&|_| true, 4);
        assert!(done.is_err() && shown.is_empty(), "{done:?} {shown:?}");
        let (done, shown) = damage(&|n| n == 8, 1);
        assert_eq!(done, Ok(()));
        assert_eq!(shown, (0..11).filter(|n| *n != 8).map(|n| (n, true)).collect::<Vec<_>>());
        let _ = std::fs::remove_file(&file);
    }

    /// Pictures that are lost in a damaged file take their times with them.
    #[test]
    fn lost_pictures_keep_no_time() {
        let file = temp("lost");
        // Each picture has a brightness of its own. The first ones come out after 16 others, and
        // damage before that would be for Windows.
        let greys: Vec<[[u8; 3]; 1]> = (0..24).map(|i| [[20 + i * 9; 3]]).collect();
        let looks: Vec<Look> = greys.iter().map(|g| Look { colours: g, ..HD }).collect();
        for (kind, h) in [(PLAIN, 240), (Kind { bits: 10, ..PLAIN }, 240), (Kind { fields: true, ..PLAIN }, 256)] {
            let parts = 1 + kind.fields as usize;
            for zeros in [true, false] {
                exact_pictures(&file, 320, h, kind, &looks);
                let mut data = std::fs::read(&file).unwrap();
                let least = 320 * h as usize * 3 / 2 / parts;
                let slices: Vec<(usize, usize)> = (4..data.len() - 1)
                    .map(|i| (i, u32::from_be_bytes(data[i - 4..i].try_into().unwrap()) as usize))
                    .filter(|&(i, n)| matches!(data[i], 0x61 | 0x65) && (least..least * 14 / 10).contains(&n))
                    .collect();
                assert_eq!(slices.len(), 24 * parts);
                // Whole packets are empty, or the last part of a picture can't be read.
                for (i, n) in [20, 21].iter().flat_map(|p| &slices[if zeros { p * parts } else { p * parts + parts - 1 }..(p + 1) * parts]) {
                    let from = if zeros { i - 4 } else { i + 1 };
                    data[from..if zeros { i + n } else { i + 10 }].fill(0);
                }
                std::fs::write(&file, data).unwrap();
                let mut shown = Vec::new();
                play_here(&file, 0., u32::MAX, |t, out| {
                    if let Output::Picture { bgra, .. } = &out {
                        // Both of the first two rows are right.
                        let which = |row: usize| (f32::from(bgra[row * 320 * 4]) - 20.) / 9.;
                        assert!((which(0) - which(1)).abs() < 0.3, "{} {}", which(0), which(1));
                        shown.push(((t * 30.).round() as i32, which(0).round() as i32));
                    }
                    true
                })
                .unwrap_or_else(|e| panic!("{} {} {zeros}: {e}", kind.bits, kind.fields));
                assert!(shown.len() >= 22, "{shown:?}");
                assert!(shown.iter().all(|(time, picture)| time == picture || matches!(time, 20 | 21) && *picture < 22), "{} {} {zeros}: {shown:?}", kind.bits, kind.fields);
            }
        }
        let _ = std::fs::remove_file(&file);
    }

    /// Of pictures that are late three in four are left out, but never the last one.
    #[test]
    fn late_pictures_are_skipped() {
        use crate::mf;
        let _s = mf::Session::start().unwrap();
        let file = temp("late");
        exact_pictures(&file, 320, 240, PLAIN, &[HD; 11]);
        for card in [None, mf::shared_device()] {
            let view = View { card, ..Default::default() };
            let shown = |now: f64| {
                view.is_at(now);
                let mut shown = Vec::new();
                mf::play_for(&view, &file, 0., |t, out| {
                    shown.extend(off(&out, RED[0]).map(|_| (t * 30.).round() as u32));
                    true
                })
                .unwrap();
                shown
            };
            assert_eq!(shown(0.), Vec::from_iter(0..11));
            assert_eq!(shown(99.), [3, 7, 10]);
        }
        let _ = std::fs::remove_file(&file);
    }

    /// Files with 10 bits a colour, which Windows can't read.
    #[test]
    fn ten_bit_video_plays() {
        let file = temp("deep");
        exact_pictures(&file, 320, 240, Kind { bits: 10, ..PLAIN }, &[HD; 5]);
        let mut seen = Vec::new();
        let played = play_for(&View::default(), &file, 0., |_, out| {
            seen.extend(off(&out, RED[0]));
            true
        });
        let _ = std::fs::remove_file(&file);
        assert_eq!(played, Ok(()));
        assert!(seen.len() == 5 && seen.iter().all(|s| s.0 == (320, 240) && s.1 <= 3), "{seen:?}");
    }

    #[test]
    fn what_a_file_says_first() {
        let whole = [1, 66, 0, 30, 0xFF, 0xE1, 0, 2, 0x67, 9, 1, 0, 1, 0x68];
        assert_eq!(config(&whole), Some((4, vec![&[0x67, 9][..], &[0x68]])));
        assert!((0..whole.len()).all(|n| config(&whole[..n]).is_none()));
        assert_eq!(config(&[0; 20]), None);
    }

    /// How many pictures and pieces of sound are given of a file, and how often it's said that nobody can
    /// decode its sound.
    fn given(file: &Path) -> [usize; 3] {
        let mut all = [0; 3];
        let done = play(file, 0., |_, out| {
            match out {
                Output::Sound(_) => all[1] += 1,
                Output::SilentTrack => all[2] += 1,
                Output::Progress => {}
                _ => all[0] += 1,
            }
            true
        });
        assert_eq!(done, Ok(()), "{}", file.display());
        all
    }

    /// Sound that the decoder here isn't for goes to the other reader. When that one fails, too, the video
    /// still plays, with one of its sound tracks if there is one.
    #[test]
    fn a_video_plays_whatever_its_sound_is() {
        let file = temp("sounds");
        exact_pictures(&file, 64, 64, Kind { sound: true, ..PLAIN }, &[HD; 30]);
        let unknown = |kind: u64, codec: &[u8], more: Vec<u8>| Track { head: [num(0x83, kind), el(0x86, codec), more].concat(), first: Vec::new(), packets: vec![(0, vec![7; 64])], keys: 1 };
        let mkv = file.with_extension("mkv");
        // (Other pictures come first in some files: only the decoder here looks for the ones it knows.)
        for other in [false, true] {
            for known in [2, 0] {
                let mut tracks = stored(&file, &[]);
                let sound = tracks.pop().unwrap();
                if known == 0 {
                    tracks.push(unknown(2, b"A_TRUEHD", el(0xE1, &[real(0xB5, 48_000.), num(0x9F, 6)].concat())));
                } else {
                    tracks.extend((0..known).map(|_| Track { head: sound.head.clone(), first: Vec::new(), packets: sound.packets.clone(), keys: 1 }));
                }
                if other {
                    tracks.insert(0, unknown(1, b"V_REAL/RV40", el(0xE0, &[num(0xB0, 64), num(0xBA, 64)].concat())));
                }
                mkv_with(&mkv, &tracks, 1000., true);
                let [pictures, sounds, silent] = given(&mkv);
                assert_eq!((pictures, sounds > 0, silent), (30, known > 0, usize::from(known == 0)), "{other} {known}");
            }
        }
        [file, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// Sound goes on after the last picture, and while one stays for long, also from the middle on.
    #[test]
    fn sound_goes_on_without_new_pictures() {
        let _s = crate::mf::Session::start().unwrap();
        let file = temp("alone");
        let mkv = file.with_extension("mkv");
        // (Which pictures come later, and how much: ms.)
        for (late, after) in [(30, None), (30, Some(5_000)), (30, Some(14_000)), (0, Some(14_000))] {
            exact_pictures(&file, 64, 64, Kind { sound: true, starts: 60, ..PLAIN }, &[HD; 600]);
            let mut tracks = stored(&file, &[]);
            tracks[0].packets.truncate(if after.is_some() { 60 } else { 30 });
            tracks[0].packets.iter_mut().skip(late).for_each(|p| p.0 += after.unwrap_or(0));
            tracks[0].keys = 60;
            mkv_with(&mkv, &tracks, 20_000., true);
            crate::mf::remux(&mkv, &file, 0, 0).unwrap();
            for (path, here, start) in [&mkv, &file].into_iter().flat_map(|f| [(f, true, 0.), (f, true, 3.), (f, false, 0.), (f, false, 3.)]) {
                // (Windows' decoder keeps the last pictures of an MKV until the file ends, and in a copy made there
                // the first picture is shown from the beginning.)
                if cfg!(windows) && if late > 0 { !here && path == &mkv } else { path == &file } {
                    continue;
                }
                let what = format!("{} {late} {after:?} {here} {start}", path.display());
                let (mut pictures, mut end, mut early) = (Vec::new(), None::<f64>, None);
                let each = |t: f64, out: Output| {
                    match out {
                        Output::Sound(a) => {
                            assert!(end.is_none_or(|end| (t - end).abs() < 0.05), "{what}: {end:?} {t}");
                            // A paused player shows the picture that is on the screen, and only then plays.
                            assert!(start == 0. || late == 0 || !pictures.is_empty(), "{what}: sound first, at {t}");
                            end = Some(t + a.samples.len() as f64 / f64::from(a.channels) / f64::from(a.rate));
                            if t > start + 1.5 {
                                early.get_or_insert(pictures.len());
                            }
                        }
                        Output::SilentTrack | Output::Progress => {}
                        _ => pictures.push(t),
                    }
                    true
                };
                if here { play_here(path, start, LARGE, each) } else { crate::mf::play_for(&View::default(), path, start, each) }.unwrap();
                assert!((end.unwrap() - 20.).abs() < 0.1, "{what}: {end:?}");
                let first = if start > 0. { late.min(1) } else { late };
                assert_eq!(pictures.len(), first + if late == 0 { 60 } else if after.is_some() { 30 } else { 0 }, "{what}: {pictures:?}");
                let begins = if late == 0 { 14. } else { start };
                assert!((pictures[0] - begins).abs() < 0.05, "{what}: {pictures:?}");
                // None of them waits until the sound is over.
                assert_eq!(early, Some(first), "{what}");
            }
        }
        [file, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// The pictures or the sound of an MP4 can begin later than its start: both readers play them at the same
    /// times, wherever playing begins.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_track_that_waits_plays_in_step() {
        let file = temp("waits");
        let mkv = file.with_extension("mkv");
        for (later, by, starts) in [(0, 14_000, [0., 3., 15.]), (1, 5_000, [0., 3., 8.])] {
            exact_pictures(&file, 64, 64, Kind { sound: true, starts: 30, ..PLAIN }, &[HD; 300]);
            let mut tracks = stored(&file, &[]);
            tracks[0].keys = 30;
            tracks[later].packets.iter_mut().for_each(|p| p.0 += by);
            mkv_with(&mkv, &tracks, 24_000., true);
            crate::mf::remux(&mkv, &file, 0, 0).unwrap();
            for start in starts {
                // (When the first and the last picture come, and where the sound begins and ends.)
                let [here, other] = [true, false].map(|here| {
                    let (mut pictures, mut heard) = (Vec::new(), Vec::new());
                    let each = |t: f64, out: Output| {
                        match out {
                            Output::Sound(a) => heard.extend([t, t + a.long()]),
                            Output::SilentTrack | Output::Progress => {}
                            _ => {
                                // (None comes long before its sound, which ends at 10 s then.)
                                assert!(later == 1 || start > 10. || *heard.last().unwrap() > t.min(9.9) - 1.5, "{start} {t}: {:?}", heard.last());
                                pictures.push(t);
                            }
                        }
                        true
                    };
                    if here { play_here(&file, start, u32::MAX, each) } else { crate::mf::play_for(&View::default(), &file, start, each) }.unwrap();
                    [pictures.first(), pictures.last(), heard.first(), heard.last()].map(|t| t.copied().unwrap_or(-1.))
                });
                assert!(here.iter().zip(other).all(|(a, b)| (a - b).abs() < 0.06), "{later} {start}: {here:?} {other:?}");
            }
        }
        [file, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// The sound before a late first picture is given once, also when another way must make the pictures.
    #[cfg(windows)]
    #[test]
    fn sound_is_given_once_when_another_way_starts_over() {
        let file = temp("over");
        exact_pictures(&file, 64, 64, Kind { sound: true, starts: 60, ..PLAIN }, &[HD; 600]);
        let mut tracks = stored(&file, &[]);
        tracks[0].packets.truncate(60);
        tracks[0].packets.iter_mut().for_each(|p| p.0 += 14_000);
        tracks[0].keys = 60;
        // (Its first picture is damaged: only Windows' decoder goes on after that.)
        tracks[0].packets[0].1 = [&9u32.to_be_bytes()[..], &[0x65; 9]].concat();
        let mkv = file.with_extension("mkv");
        mkv_with(&mkv, &tracks, 20_000., true);
        let (mut end, mut pictures) = (0., 0);
        play_for(&View::default(), &mkv, 0., |t, out| {
            if let Output::Sound(a) = out {
                assert!((t - end).abs() < 0.05, "{end} {t}");
                end = t + a.long();
            } else {
                pictures += usize::from(!matches!(out, Output::Progress));
            }
            true
        })
        .unwrap();
        assert!((end - 20.).abs() < 0.1 && pictures > 50, "{end} {pictures}");
        [file, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// A trim and a conversion end, though Windows' writer waits for the track that is behind: here none comes
    /// any more, or not for long.
    #[test]
    #[cfg_attr(not(feature = "h264"), ignore = "It makes a video with H.264.")]
    fn a_track_that_ends_early_stops_nothing() {
        let _s = crate::mf::Session::start().unwrap();
        let file = temp("behind");
        exact_pictures(&file, 64, 64, Kind { sound: true, starts: 60, ..PLAIN }, &[HD; 600]);
        // (How many pictures, how much later the ones after the first second are, and how long the sound is: ms.
        // And by how many bytes each picture is larger: more than what is kept for a track that is behind.)
        for (n, (many, later, sound, more)) in [(30, 0, 20_000, 0), (60, 14_000, 20_000, 0), (600, 0, 1000, 0), (600, 0, 1000, 250_000)].into_iter().enumerate() {
            let mkv = file.with_extension(format!("{n}.mkv"));
            let mut tracks = stored(&file, &[]);
            tracks[0].packets.truncate(many);
            tracks[0].packets.iter_mut().skip(30).for_each(|p| p.0 += later);
            tracks[0].keys = 60;
            tracks[1].packets.retain(|p| p.0 < sound);
            if more > 0 {
                // (Filler data, which decoders pass over.)
                let filler = [&u32::to_be_bytes(more + 2)[..], &[12], &vec![0xFF; more as usize], &[0x80]].concat();
                tracks[0].packets.iter_mut().for_each(|p| p.1.extend(&filler));
            }
            let ends: Vec<i64> = tracks.iter().map(|t| t.packets.last().unwrap().0).collect();
            mkv_with(&mkv, &tracks, 20_000., true);
            for copied in [true, false] {
                let (from, to, (tell, told)) = (mkv.clone(), temp("behind-made"), std::sync::mpsc::channel());
                let made = to.clone();
                std::thread::spawn(move || {
                    let o = crate::convert::Options { format: crate::convert::Format::USUAL, quality: 1, width: 0, start: 0., end: 0., fps: 30., sound: true, ffmpeg: None, plain_colours: false };
                    let _ = tell.send(if copied { crate::vidtools::trim(&from, &to, 0., 0.) } else { crate::convert::convert(&from, &to, &o, &Default::default()) });
                });
                let what = format!("{many} {later} {sound} {more} copied {copied}");
                told.recv_timeout(std::time::Duration::from_secs(60)).unwrap_or_else(|_| panic!("{what}: it stands still")).unwrap();
                for (track, end) in stored(&made, &[]).iter().zip(&ends) {
                    let last = track.packets.last().unwrap().0;
                    assert!((last - end).abs() < 100, "{what}: {last} for {end}");
                }
                assert_eq!(stored(&made, &[])[0].packets.len(), many, "{what}");
                std::fs::remove_file(made).unwrap();
            }
            std::fs::remove_file(mkv).unwrap();
        }
        std::fs::remove_file(file).unwrap();
    }

    /// The first picture can come long after the first sound: all of that is kept. Where both come late, as in a
    /// piece of a longer video, what is made begins with them.
    #[test]
    #[cfg_attr(not(feature = "h264"), ignore = "It makes a video with H.264.")]
    fn what_is_made_begins_with_the_first_sound() {
        let _s = crate::mf::Session::start().unwrap();
        let file = temp("begins");
        exact_pictures(&file, 64, 64, Kind { sound: true, starts: 60, ..PLAIN }, &[HD; 600]);
        for later in [0, 14_000] {
            let mkv = file.with_extension(format!("{later}.mkv"));
            let mut tracks = stored(&file, &[]);
            tracks[0].packets.truncate(60);
            tracks[0].packets.iter_mut().for_each(|p| p.0 += 14_000);
            tracks[1].packets.iter_mut().for_each(|p| p.0 += later);
            let ends = tracks[1].packets.last().unwrap().0;
            mkv_with(&mkv, &tracks, 20_000. + later as f64, true);
            for copied in [true, false] {
                let made = temp("begins-made");
                let start = if copied { 2. } else { 0. };
                let o = crate::convert::Options { format: crate::convert::Format::USUAL, quality: 1, width: 0, start: 0., end: 0., fps: 30., sound: true, ffmpeg: None, plain_colours: false };
                if copied { crate::vidtools::trim(&mkv, &made, start, 0.) } else { crate::convert::convert(&mkv, &made, &o, &Default::default()) }.unwrap();
                let (all, begin) = (stored(&made, &[]), later.max((start * 1000.) as i64));
                let sound = &all[1].packets;
                let (first, last) = (sound[0].0, sound.last().unwrap().0);
                assert!(first < 100 && (last - (ends - begin)).abs() < 150, "{later} copied {copied}: {first} to {last}, {ends} in the source");
                assert_eq!(all[0].packets.len(), 60);
                std::fs::remove_file(made).unwrap();
            }
            std::fs::remove_file(mkv).unwrap();
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn key_pictures_are_found() {
        assert!(is_key(&[0, 0, 0, 2, 9, 16, 0, 0, 0, 2, 101, 184], 4));
        assert!(!is_key(&[0, 0, 0, 2, 9, 48, 0, 0, 0, 2, 97, 224], 4));
        // Cut short.
        assert!(!is_key(&[255, 255, 255, 255, 9], 4) && !is_key(&[0, 0], 4));
    }

    #[test]
    #[ignore = "requires local test clips as documented in README.md"]
    fn avc_b_frames_and_audio_in_display_order() {
        for ext in ["mp4", "mkv"] {
            let path = format!("tests/media/b-frames.{ext}");
            let mut pts = Vec::new();
            let mut samples = 0;
            play_for(&View::default(), Path::new(&path), 0., |time, output| {
                match output {
                    Output::Picture { width, height, bgra, .. } => {
                        assert_eq!((width, height), (160, 96));
                        assert_eq!(bgra.len(), 160 * 96 * 4);
                        assert!(bgra.chunks_exact(4).all(|p| p[3] == 255));
                        pts.push(time);
                    }
                    Output::Sound(block) => {
                        assert_eq!(block.rate, 48000);
                        assert_eq!(block.channels, 1);
                        samples += block.samples.len();
                    }
                    _ => {}
                }
                true
            })
            .unwrap();
            assert_eq!(pts.len(), 24);
            assert!(pts.windows(2).all(|p| p[1] > p[0]));
            assert!(samples >= 46000);
        }
    }

    #[test]
    #[ignore = "requires local test clips as documented in README.md"]
    fn cancel_during_seek() {
        let mut calls = 0;
        play_for(&View::default(), Path::new("tests/media/b-frames.mp4"), 0.7, |_, out| {
            if matches!(out, Output::Progress) {
                calls += 1;
                return false;
            }
            true
        })
        .unwrap();
        assert_eq!(calls, 1);
    }
}
