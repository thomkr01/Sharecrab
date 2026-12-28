//! Reading and writing videos on Linux, with the names that windows.rs has.

pub mod coder;
mod cuts;
pub mod reader;
mod remux;
mod scrolls;
mod transcode;
mod turns;
pub mod webm;

pub use crate::movie::*;
use coder::{Coded, Coder};
use webm::WebM;
pub use transcode::transcode;
use reader::{Next, Picture, Reader};
use crate::sound::{Chunk, Mixer, Unbroken, RATE};
use crate::icons::Room;
use crate::mixfirst::{Layout, MixFirst};
use crate::mp4file::{Holds, Mp4, PART};
use crate::keeper::Keeper;
use rusty_aac::{audio_specific_config_bytes, AacEncoder, AacEncoderConfig, Error as Aac};
use crate::playback::{Audio, Output, Times, View, Waiting};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

type Answer<T> = Result<T, String>;

/// (Nothing has to be started here.)
pub struct Session;

impl Session {
    pub fn start() -> Answer<Session> {
        Ok(Session)
    }
}

/// How the encoder is set up.
#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub codec: Codec,
    /// For a recording: what is in the file by then plays, however Sharecrab or the computer ends.
    pub live: bool,
    /// What an MP4 with several sounds gets.
    pub sounds: Layout,
}

pub const OURS: Setup = Setup { codec: if WEBM_ONLY { Codec::Vp9 } else { Codec::H264 }, live: false, sounds: Layout::Mix };
/// (The encoders here always take less for easy pictures.)
pub const RECORDING: Setup = Setup { live: true, ..OURS };

/// AAC at 192 kbps, as on Windows.
const SOUND_BITS: u32 = 192_000;

/// Writes a video file: an MP4 with AAC sound, or a WebM for VP9.
pub struct Writer(RefCell<Writing>);

struct Writing {
    to: To,
    coder: Box<dyn Coder>,
    /// When the pictures end that aren't done yet (100 ns).
    ends: VecDeque<i64>,
    size: (u32, u32),
    /// Of a recording.
    _keeper: Option<Keeper>,
}

enum To {
    Mp4 { file: Mp4<File>, sounds: Vec<(Voice, Unbroken)>, first: MixFirst },
    /// `end`: when its last picture ends (100 ns).
    WebM { file: WebM, end: i64 },
}

/// Encodes a sound track.
pub struct Voice {
    encoder: AacEncoder,
    /// The encoder puts so many samples of its own before the sound. As many of the sound's first are left
    /// out instead of telling players to skip them, as not all of them do that: 21 ms.
    lead: usize,
}

impl Voice {
    pub fn new() -> Voice {
        let mut encoder = AacEncoder::new(AacEncoderConfig { bitrate_bps: SOUND_BITS, ..Default::default() });
        encoder.set_streaming(true);
        let lead = encoder.priming_samples() as usize;
        Voice { encoder, lead }
    }

    pub fn holds(&self) -> Holds {
        Holds::Aac { config: audio_specific_config_bytes(crate::sound::RATE, 2), rate: crate::sound::RATE, channels: 2, bits: SOUND_BITS }
    }

    fn take(&mut self, pcm: &[f32]) -> Answer<()> {
        let left_out = pcm.len().min(self.lead * 2);
        self.lead -= left_out / 2;
        if left_out == pcm.len() {
            return Ok(());
        }
        self.encoder.push_pcm(&pcm[left_out..], 2, crate::sound::RATE).map_err(|e| e.to_string())
    }

    /// 48 kHz stereo samples that come after those before.
    pub fn put(&mut self, samples: &[i16]) -> Answer<()> {
        let pcm: Vec<f32> = samples.iter().map(|s| f32::from(*s) / 32768.0).collect();
        self.take(&pcm)
    }

    /// Writes all that's left.
    pub fn end(&mut self, track: usize, file: &mut Mp4<File>) -> Answer<()> {
        self.encoder.finish();
        self.give(track, file)
    }

    /// Writes the packets that are ready.
    pub fn give(&mut self, track: usize, file: &mut Mp4<File>) -> Answer<()> {
        loop {
            match self.encoder.next_packet() {
                Ok(p) => file.add(track, &p.data, p.duration, true).map_err(|e| e.to_string())?,
                Err(Aac::Again | Aac::Eof) => return Ok(()),
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

impl Writing {
    /// Writes pictures that are done.
    fn put(&mut self, done: Vec<Coded>) -> Answer<()> {
        for coded in done {
            let ends = self.ends.pop_front().unwrap_or(coded.time);
            match &mut self.to {
                To::Mp4 { file, .. } => {
                    // (Several encoders take turns, and each describes its pictures itself.)
                    if let Some(config) = self.coder.config().filter(|_| coded.key) {
                        file.describe(0, video(config, self.size));
                    }
                    file.until(0, &coded.data, ends, coded.key).map_err(|e| e.to_string())?;
                }
                To::WebM { file, end } => {
                    *end = ends;
                    file.picture(coded)?;
                }
            }
        }
        Ok(())
    }
}

impl Writer {
    #[cfg(test)]
    pub fn new(path: &Path, w: u32, h: u32, fps: u32, bitrate_kbps: u32, audio: usize) -> Answer<Writer> {
        Writer::set_up(path, w, h, fps, bitrate_kbps, audio, OURS)
    }

    /// `audio`: how many sounds go into the file.
    pub fn set_up(path: &Path, w: u32, h: u32, fps: u32, bitrate_kbps: u32, audio: usize, setup: Setup) -> Answer<Writer> {
        let coder = coder::best(setup.codec, w, h, fps, bitrate_kbps.clamp(100, 200_000))?;
        crate::savefile::still_wanted()?;
        let file = File::create(path).map_err(|e| format!("Couldn't create the video file: {e}"))?;
        let _keeper = if setup.live { Keeper::of(path) } else { None };
        let with = |to| Ok(Writer(RefCell::new(Writing { to, coder, ends: VecDeque::new(), size: (w, h), _keeper })));
        if setup.codec == Codec::Vp9 {
            return with(To::WebM { file: WebM::new(file, (w, h), audio)?, end: 0 });
        }
        let first = MixFirst::of(audio, setup.sounds, setup.live);
        let sounds: Vec<_> = (0..first.track(audio)).map(|_| (Voice::new(), Unbroken::default())).collect();
        let mut tracks = vec![video((b"avc1", Vec::new()), (w, h))];
        tracks.extend(sounds.iter().map(|s| s.0.holds()));
        let file = if setup.live { Mp4::live(file, tracks, PART) } else { Mp4::new(file, tracks) }.map_err(|e| e.to_string())?.sounds(first.layout());
        with(To::Mp4 { file, sounds, first })
    }

    pub fn encoder_name(&self) -> String {
        self.0.borrow().coder.name()
    }

    /// One picture of top-down B,G,R,X rows; times in 100 ns.
    pub fn write(&self, bgrx: &[u8], time: i64, duration: i64) -> Answer<()> {
        let mut now = self.0.borrow_mut();
        let now = &mut *now;
        let (w, h) = now.size;
        let px = bgrx.get(..(w * h * 4) as usize).ok_or("frame too small")?;
        let mut nv12 = now.coder.spare();
        crate::gpu::to_nv12_in(px, w as usize, h as usize, &mut nv12);
        now.ends.push_back(time + duration);
        let done = now.coder.picture(nv12, time)?;
        now.put(done)
    }

    /// A piece of sound number `track`: interleaved 48 kHz stereo 16-bit samples starting at
    /// frame `start` of the recording.
    pub fn write_audio(&self, track: usize, start: u64, samples: &[i16]) -> Answer<()> {
        let mut now = self.0.borrow_mut();
        let (file, sounds, first) = match &mut now.to {
            To::Mp4 { file, sounds, first } => (file, sounds, first),
            To::WebM { file, .. } => return file.sound(track, start, samples),
        };
        first.put(track, start, samples, |track, start, samples| into_track(file, sounds, track, start, samples))
    }

    pub fn finish(self) -> Answer<()> {
        self.end()?.map_or(Ok(()), Err)
    }

    /// Finishes a recording: when no more could be written, what's before that is saved. Then this says why.
    pub fn end(self) -> Answer<Option<String>> {
        let mut now = self.0.into_inner();
        let (done, why) = now.coder.rest();
        let why = now.put(done).err().or(why);
        let (mut file, mut sounds, mut first) = match now.to {
            To::Mp4 { file, sounds, first } => (file, sounds, first),
            To::WebM { file, end } => return Ok(file.finish(end)?.or(why)),
        };
        let _ = first.end(|track, start, samples| into_track(&mut file, &mut sounds, track, start, samples));
        for (i, (mut voice, _)) in sounds.into_iter().enumerate() {
            // (The file itself knows when it takes no more.)
            let _ = voice.end(i + 1, &mut file);
        }
        let Some(config) = now.coder.config() else { return Err(why.unwrap_or_else(|| "there was no picture".into())) };
        file.describe(0, video(config, now.size));
        let (_, short) = file.finish().map_err(|e| format!("Couldn't finish the video: {e}"))?;
        Ok(short.map(|e| e.to_string()).or(why))
    }
}

/// The next samples of a sound track of the file.
fn into_track(file: &mut Mp4<File>, sounds: &mut [(Voice, Unbroken)], track: usize, start: u64, samples: &[i16]) -> Answer<()> {
    let Some((voice, whole)) = sounds.get_mut(track) else { return Ok(()) };
    whole.put(start, samples, |_, piece| {
        voice.put(piece)?;
        voice.give(track + 1, file)
    })
}

pub fn video((coded, config): (&'static [u8; 4], Vec<u8>), (w, h): (u32, u32)) -> Holds {
    Holds::Video { coded, config, size: (w as u16, h as u16) }
}

pub static H265: Maker = Maker::of(|| coder::makes(Codec::Hevc));
pub static AV1: Maker = Maker::of(|| coder::makes(Codec::Av1));

/// A picture as it was read, before `Stills::picture` makes pixels of it.
pub type Still = Picture;

/// A video's decoder, kept open: its pictures from wherever asked, upright and in the screen's
/// colours.
pub struct Stills {
    reader: Reader,
    /// Read already, to know its size.
    first: Option<Picture>,
    whole: (u32, u32),
    /// The time of the picture read last, and whether the file is an MKV that has no index.
    at: i64,
    no_index: bool,
    /// Pictures needn't be larger than for this.
    room: Option<Room>,
}

impl Stills {
    /// `fitted`: they also come not much larger than `room`.
    pub fn open(path: &Path, fitted: bool, room: &Room) -> Answer<Stills> {
        let mut reader = Reader::open(path, true, false)?;
        let first = reader.picture()?.ok_or("no picture in it")?;
        Ok(Stills { whole: first.whole_size(), first: Some(first), reader, at: i64::MIN, no_index: crate::mkvcues::lacks_index(path), room: fitted.then(|| room.clone()) })
    }

    /// Read on from the key picture at or before `time` (100 ns). In a file without an index the reader
    /// would look for it from the beginning, so once something was read that's an error, as on Windows.
    pub fn jump(&mut self, time: i64) -> Answer<()> {
        if self.no_index && self.at > i64::MIN {
            return Err("there is no index".into());
        }
        self.first = None;
        self.reader.jump(time)
    }

    /// The next picture and its time, until the video ends.
    pub fn read(&mut self) -> Answer<Option<(Still, i64)>> {
        let next = match self.first.take() {
            Some(first) => Some(first),
            None => self.reader.picture()?,
        };
        Ok(next.map(|p| {
            self.whole = p.whole_size();
            self.at = p.time;
            (p, self.at)
        }))
    }

    /// The size of its pictures in the file, when upright.
    pub fn whole_size(&self) -> (u32, u32) {
        self.whole
    }

    /// A picture that was read: its width, its height and its solid B,G,R,X pixels.
    pub fn picture(&self, still: &Still) -> Answer<(u32, u32, Vec<u8>)> {
        self.room.as_ref().map_or_else(|| still.pixels(), |room| still.pixels_for(room))
    }
}

/// How long a video lasts (100 ns), when it says.
pub fn duration(path: &Path) -> Option<i64> {
    reader::facts(path).map(|f| f.length)
}

/// What an editor has to know of a video: how long it is, how many sound tracks it has and how long a
/// picture lasts, all in seconds.
pub fn facts(path: &Path) -> Option<(f64, usize, f64)> {
    let f = reader::facts(path).filter(|f| f.length > 0)?;
    let stays = f.stays as f64 / 1e7;
    // (Only those that can be played and saved: the others have no number there.)
    let sounds = reader::Reader::open(path, false, true).map_or(f.sounds, |r| r.sounds());
    Some((f.length as f64 / 1e7, sounds, if (1. / 240. ..=1.).contains(&stays) { stays } else { 1. / 30. }))
}

/// Whether `remux` takes a track of an MKV that is coded so.
pub fn copies(codec: &[u8]) -> bool {
    codec == b"V_MPEG4/ISO/AVC" || codec.starts_with(b"A_AAC")
}

/// Copy the part of a video from `start` to `end` (100 ns) into a new MP4 without encoding anything
/// again. It starts at the key picture at or before `start`. The video's length.
pub fn remux(from: &Path, to: &Path, start: i64, end: i64) -> Answer<i64> {
    remux::copy(from, to, start, end)
}

/// Decode a video into RGBA pictures, calling `each` with (rgba, width, height, time).
#[cfg(test)]
pub fn decode(path: &Path, mut each: impl FnMut(Vec<u8>, u32, u32, i64)) -> Answer<()> {
    decode_from(path, 0, |px, w, h, t| {
        each(px, w, h, t);
        true
    })
}

/// A video's pictures as RGBA from `start` (100 ns), for as long as `each` says so.
#[cfg(test)]
pub fn decode_from(path: &Path, start: i64, mut each: impl FnMut(Vec<u8>, u32, u32, i64) -> bool) -> Answer<()> {
    let mut reader = Reader::open(path, true, false)?;
    if start > 0 {
        reader.jump(start)?;
    }
    while let Some(picture) = reader.picture()? {
        let (w, h, mut px) = picture.pixels()?;
        crate::cores::swap_red_blue(&mut px);
        let time = picture.time;
        reader.recycle(picture);
        if !each(px, w, h, time) {
            break;
        }
    }
    Ok(())
}

/// Read all the sound of a video: `opened` hears how many tracks it has, `each` gets a track's next
/// samples (48 kHz stereo) and where they start (48 kHz frames).
pub fn every_sound(path: &Path, stop: &AtomicBool, opened: impl FnOnce(usize), mut each: impl FnMut(usize, u64, &[i16])) -> Answer<()> {
    let mut reader = Reader::open(path, false, true)?;
    opened(reader.sounds());
    while reader.sounds() > 0 && !stop.load(Relaxed) {
        let Some(read) = reader.read()? else { break };
        if let Next::Sound { track, start, samples } = read {
            each(track, start, &samples);
        }
    }
    Ok(())
}

/// Play a video from `start` seconds, as `playback::play_for` does: all sound tracks are heard as one,
/// and pictures that are late already are left out.
#[cfg(test)]
pub fn play_for(view: &View, path: &Path, start: f64, emit: impl FnMut(f64, Output) -> bool) -> Answer<()> {
    play_on(view, path, start, &mut None, emit)
}

/// What stays open of a video between two places that are played, see `playback::play_on`.
pub struct Kept {
    reader: Reader,
    /// It has sound, but none that can be decoded here.
    silent: bool,
}

/// `play_for`, with what was `kept` open of the same video.
pub fn play_on(view: &View, path: &Path, start: f64, kept: &mut Option<Kept>, emit: impl FnMut(f64, Output) -> bool) -> Answer<()> {
    let mut open = match kept.take() {
        Some(mut open) => {
            open.reader.jump((start * 1e7) as i64)?;
            open
        }
        None => {
            let mut reader = Reader::open(path, true, true)?;
            if start > 0. {
                reader.jump((start * 1e7) as i64)?;
            }
            let silent = reader.sounds() == 0 && reader::facts(path).is_some_and(|f| f.sounds > 0);
            Kept { reader, silent }
        }
    };
    play_from(view, path, start, &mut open, emit)?;
    *kept = Some(open);
    Ok(())
}

/// Plays from `start`, where the reader is already.
fn play_from(view: &View, path: &Path, start: f64, Kept { reader, silent }: &mut Kept, mut emit: impl FnMut(f64, Output) -> bool) -> Answer<()> {
    if *silent && !emit(start, Output::SilentTrack) {
        return Ok(());
    }
    let picture = |p: &Picture| {
        let (width, height, bgra) = p.pixels_for(&view.room)?;
        Answer::Ok(Output::Picture { width, height, bgra, whole: p.whole_size() })
    };
    // (While it's edited, `levels` says which are heard.)
    let count = if view.levels.is_none() && reader.layout.only_first(&[]) { reader.sounds().min(1) } else { reader.sounds() };
    let mut mix: Option<Mixer> = None;
    let (mut sounds, times) = (Waiting::default(), Times::of(path));
    let mut shown = false;
    // The last picture before `start`: the one to show when no other comes after it.
    let mut before = None;
    // Pictures that are late already aren't made, but never more than three in a row. The last one is,
    // since a video ends on it.
    let (mut skipped, mut last) = (0, None);
    while let Some(read) = reader.read()? {
        match read {
            Next::Picture(p) => {
                let t = p.time as f64 / 1e7;
                sounds.picture(t);
                // (Times are rounded: a picture within 1 ms of the start counts as on it.)
                if t + 0.001 < start {
                    before.replace(p).into_iter().for_each(|old| reader.recycle(old));
                    if !emit(t, Output::Progress) {
                        return Ok(());
                    }
                    continue;
                }
                // (The picture that is on the screen at the start comes first, before all sound.)
                if let Some(stays) = before.take_if(|_| !shown && t > start + 0.001) {
                    shown = true;
                    if !emit(start, picture(&stays)?) {
                        return Ok(());
                    }
                    reader.recycle(stays);
                }
                let skips = skipped < 3 && view.is_late(t);
                let out = if skips { None } else { Some(picture(&p)?) };
                while let Some((at, block)) = if shown || out.is_some() { sounds.with(t) } else { None } {
                    if !emit(at, Output::Sound(block)) {
                        return Ok(());
                    }
                }
                let Some(out) = out else {
                    skipped += 1;
                    last.replace(p).into_iter().for_each(|old| reader.recycle(old));
                    continue;
                };
                last.take().into_iter().chain([p]).for_each(|old| reader.recycle(old));
                (skipped, shown) = (0, true);
                if !emit(t, out) {
                    return Ok(());
                }
            }
            Next::Sound { track, .. } if track >= count => {}
            Next::Sound { track, start: first, mut samples } => {
                if sounds.is_alone(&times) {
                    // (The picture that stays meanwhile comes first.)
                    if let Some(p) = last.take().or(if shown { None } else { before.take() }) {
                        (skipped, shown) = (0, true);
                        if !emit((p.time as f64 / 1e7).max(start), picture(&p)?) {
                            return Ok(());
                        }
                        reader.recycle(p);
                    }
                    while let Some((at, block)) = sounds.alone(&times) {
                        if !emit(at, Output::Sound(block)) {
                            return Ok(());
                        }
                    }
                }
                if let Some(levels) = &view.levels {
                    let at = first as f64 / f64::from(RATE);
                    let loud = levels.lock().unwrap_or_else(|e| e.into_inner()).gain(track, at);
                    if loud != 1. {
                        samples.iter_mut().for_each(|v| *v = (f32::from(*v) * loud).round() as i16);
                    }
                }
                let mix = mix.get_or_insert_with(|| Mixer::starting(count, first));
                let now = first + samples.len() as u64 / 2;
                // (Nothing is played before the next sound's time.)
                if mix.far_from(first) {
                    mixed(mix, None).into_iter().for_each(|(at, block)| sounds.add(at, block));
                    *mix = Mixer::starting(count, first);
                }
                mix.add(Chunk { track, start: first, samples });
                mixed(mix, Some(now)).into_iter().for_each(|(at, block)| sounds.add(at, block));
            }
        }
    }
    if let Some(p) = last.or(if shown { None } else { Some(before.ok_or("Past the end of the video")?) }) {
        if !emit((p.time as f64 / 1e7).max(start), picture(&p)?) {
            return Ok(());
        }
    }
    let rest = mix.as_mut().and_then(|mix| mixed(mix, None));
    for (at, block) in sounds.chain(rest) {
        if !emit(at, Output::Sound(block)) {
            break;
        }
    }
    Ok(())
}

/// What's complete of the mixed sound at frame `now` (None: all that's left), with its time.
fn mixed(mix: &mut Mixer, now: Option<u64>) -> Option<(f64, Audio)> {
    let at = mix.at() as f64 / f64::from(RATE);
    let samples = match now {
        Some(now) => mix.take(now),
        None => mix.rest(),
    };
    (!samples.is_empty()).then_some((at, Audio { samples, channels: 2, rate: RATE }))
}

/// (There is no graphics card that pictures stay on, so every way to play is the same one.)
#[cfg(test)]
pub fn shared_device() -> Option<crate::os::card::Card> {
    None
}

#[cfg(test)]
pub fn play_soft(path: &Path, emit: impl FnMut(f64, Output) -> bool) -> Answer<()> {
    play_for(&View::default(), path, 0., emit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::play_for;

    const SECOND: i64 = 10_000_000;

    #[test]
    fn what_is_written_plays_with_pictures_and_sound_at_their_times() {
        plays(OURS);
        plays(RECORDING);
        plays(Setup { codec: Codec::Vp9, ..OURS });
    }

    /// A white square moves one step to the right with each picture, and a tone begins half a second in.
    fn plays(setup: Setup) {
        let file = std::env::temp_dir().join(format!("sharecrab-written-{}.mp4", crate::naming::random_u64()));
        let (w, h) = (320u32, 180u32);
        let writer = Writer::set_up(&file, w, h, 30, 2000, 1, setup).unwrap();
        // (The third second is one still picture.)
        let times: Vec<i64> = (0..=60).map(|i| i * SECOND / 30).chain([3 * SECOND]).collect();
        for (i, t) in times.windows(2).enumerate() {
            let left = i as u32 * 4;
            let px: Vec<u8> = (0..w * h).flat_map(|p| [if (left..left + 40).contains(&(p % w)) { 235 } else { 16 }; 4]).collect();
            writer.write(&px, t[0], t[1] - t[0]).unwrap();
        }
        let tone: Vec<i16> = (0..48_000 * 5 / 2).flat_map(|i| [((i as f32 * 0.13).sin() * 16_000.0) as i16; 2]).collect();
        for (i, piece) in tone.chunks(960).enumerate() {
            writer.write_audio(0, 24_000 + i as u64 * 480, piece).unwrap();
        }
        writer.finish().unwrap();

        let (mut pictures, mut sound) = (Vec::new(), Vec::new());
        play_for(&View::default(), &file, 0.0, |t, out| {
            match out {
                Output::Picture { bgra, .. } => pictures.push((t, bgra[(h / 2 * w * 4) as usize..].chunks(4).position(|p| p[1] > 125).unwrap())),
                Output::Sound(a) => sound.extend(a.samples.chunks(2).enumerate().map(|(i, s)| (t + i as f64 / 48_000.0, s[0]))),
                _ => {}
            }
            true
        })
        .unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(pictures.len(), 61);
        for (i, (t, left)) in pictures.iter().enumerate() {
            assert!((t - i as f64 / 30.0).abs() < 0.0006 && left.abs_diff(i * 4) <= 1, "picture {i}: {left} at {t}");
        }
        let begins = sound.iter().find(|s| s.1.abs() > 4000).unwrap().0;
        assert!((begins - 0.5).abs() < 0.002, "the tone begins at {begins}");
        let ends = sound.last().unwrap().0;
        assert!((ends - 3.0).abs() < 0.03, "the sound ends at {ends}");
    }

    /// The silence before it is made in many pieces, and the sound is still at its time.
    #[test]
    fn a_long_wait_before_the_sound() {
        let file = std::env::temp_dir().join(format!("sharecrab-wait-{:x}.mp4", crate::naming::random_u64()));
        let writer = Writer::set_up(&file, 64, 64, 1, 500, 1, OURS).unwrap();
        (0..22).for_each(|n| writer.write(&[90; 64 * 64 * 4], n * SECOND, SECOND).unwrap());
        let tone: Vec<i16> = (0..48_000).flat_map(|i| [((i as f32 * 0.13).sin() * 16_000.0) as i16; 2]).collect();
        writer.write_audio(0, 20 * 48_000 + 24_000, &tone).unwrap();
        writer.finish().unwrap();
        let mut begins = None;
        every_sound(&file, &AtomicBool::new(false), |_| (), |_, start, samples| {
            begins = begins.or(samples.iter().position(|s| s.unsigned_abs() > 4000).map(|i| (start + i as u64 / 2) as f64 / 48_000.0));
        })
        .unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(begins.is_some_and(|b| (b - 20.5).abs() < 0.002), "{begins:?}");
    }

    /// Small H.264 with sound that only the reader here decodes: 5.1, and AAC with high tones apart.
    #[test]
    fn small_video_has_its_sound() {
        use crate::testvideos::*;
        let file = temp("surround");
        exact_pictures(&file, 64, 64, PLAIN, &[HD; 30]);
        for (channels, rate, config) in [(6u16, 48_000u32, audio_specific_config_bytes(48_000, 6)), (2, 24_000, vec![0x2B, 0x11, 0x88, 0])] {
            let mut encoder = AacEncoder::new(AacEncoderConfig { bitrate_bps: 192_000, ..Default::default() });
            let tone: Vec<f32> = (0..rate).flat_map(|n| vec![(n as f32 * 0.06).sin() * 0.3; channels.into()]).collect();
            encoder.push_pcm(&tone, channels, rate).unwrap();
            encoder.finish();
            let packets = std::iter::from_fn(|| encoder.next_packet().ok()).enumerate().map(|(n, p)| (n as i64 * 1024_000 / i64::from(rate), p.data.to_vec())).collect();
            let head = [num(0x83, 2), el(0x86, b"A_AAC"), el(0x63A2, &config), el(0xE1, &[real(0xB5, rate.into()), num(0x9F, channels.into())].concat())].concat();
            let mut tracks = stored(&file, &[]);
            tracks.push(Track { head, first: Vec::new(), packets, keys: 1 });
            let film = file.with_extension("mkv");
            mkv(&film, &tracks);
            let (mut pictures, mut heard) = (0, 0);
            play_for(&View::default(), &film, 0., |_, out| {
                match out {
                    Output::Picture { .. } => pictures += 1,
                    Output::Sound(a) => {
                        assert_eq!((a.channels, a.rate), (2, RATE));
                        heard += a.samples.iter().filter(|s| s.unsigned_abs() > 2000).count();
                    }
                    Output::SilentTrack => panic!("{channels} channels aren't heard"),
                    Output::Progress => {}
                }
                true
            })
            .unwrap();
            assert!(pictures == 30 && heard > 48_000, "{channels}: {pictures} {heard}");
            std::fs::remove_file(film).unwrap();
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_video_without_pictures_is_no_video() {
        let file = std::env::temp_dir().join(format!("sharecrab-empty-{}.mp4", crate::naming::random_u64()));
        assert!(Writer::set_up(&file, 320, 180, 30, 2000, 1, OURS).unwrap().finish().is_err());
        std::fs::remove_file(&file).unwrap();
    }
}
