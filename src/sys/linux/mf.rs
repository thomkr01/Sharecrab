//! Reading and writing videos. A recording is written here; the rest isn't there yet: every call says
//! so, and `sys::offers` keeps what needs it out of sight.

pub use crate::movie::*;
use super::coder::{self, Coder};
use crate::icons::Room;
use crate::mp4file::{avc_config, video_time, Holds, Mp4};
use rusty_aac::{audio_specific_config_bytes, AacEncoder, AacEncoderConfig, Error as Aac};
use std::cell::RefCell;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::AtomicBool;

const NOT_YET: &str = "Video isn't available on Linux yet";

type Answer<T> = Result<T, String>;

fn not_yet<T>() -> Answer<T> {
    Err(NOT_YET.into())
}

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
}

pub const OURS: Setup = Setup { codec: Codec::H264 };

/// AAC at 192 kbps, as on Windows.
const SOUND_BITS: u32 = 192_000;

/// Writes a video file: H.264 and AAC in an MP4.
pub struct Writer(RefCell<Writing>);

struct Writing {
    file: Mp4<File>,
    coder: Box<dyn Coder>,
    size: (u32, u32),
    /// Where the video is now, in the file's time.
    at: u64,
    sounds: Vec<Sound>,
}

struct Sound {
    encoder: AacEncoder,
    /// Samples given to it, of each channel.
    taken: u64,
    /// The encoder puts so many samples of its own before the sound. As many of the sound's first are left
    /// out instead of telling players to skip them, as not all of them do that: 21 ms.
    lead: usize,
}

impl Sound {
    fn new() -> Sound {
        let mut encoder = AacEncoder::new(AacEncoderConfig { bitrate_bps: SOUND_BITS, ..Default::default() });
        encoder.set_streaming(true);
        let lead = encoder.priming_samples() as usize;
        Sound { encoder, taken: 0, lead }
    }

    fn holds(&self) -> Holds {
        Holds::Aac { config: audio_specific_config_bytes(crate::audio::RATE, 2), rate: crate::audio::RATE, channels: 2, bits: SOUND_BITS }
    }

    fn take(&mut self, pcm: &[f32]) -> Answer<()> {
        self.taken += pcm.len() as u64 / 2;
        let left_out = pcm.len().min(self.lead * 2);
        self.lead -= left_out / 2;
        if left_out == pcm.len() {
            return Ok(());
        }
        self.encoder.push_pcm(&pcm[left_out..], 2, crate::audio::RATE).map_err(|e| e.to_string())
    }

    /// Writes the packets that are ready.
    fn give(&mut self, track: usize, file: &mut Mp4<File>) -> Answer<()> {
        loop {
            match self.encoder.next_packet() {
                Ok(p) => file.add(track, &p.data, p.duration, true).map_err(|e| e.to_string())?,
                Err(Aac::Again | Aac::Eof) => return Ok(()),
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

impl Writer {
    /// `audio`: how many sound tracks the file gets.
    pub fn set_up(path: &Path, w: u32, h: u32, fps: u32, bitrate_kbps: u32, audio: usize, setup: Setup) -> Answer<Writer> {
        let coder = coder::best(setup.codec, w, h, fps, bitrate_kbps.clamp(100, 200_000))?;
        let sounds: Vec<Sound> = (0..audio).map(|_| Sound::new()).collect();
        let file = File::create(path).map_err(|e| format!("Couldn't create the video file: {e}"))?;
        let mut tracks = vec![video(&[], (w, h))];
        tracks.extend(sounds.iter().map(Sound::holds));
        let file = Mp4::new(file, tracks).map_err(|e| e.to_string())?;
        Ok(Writer(RefCell::new(Writing { file, coder, size: (w, h), at: 0, sounds })))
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
        let coded = now.coder.picture(&crate::gpu::to_nv12(px, w as usize, h as usize), time)?;
        // (Counted from the file's beginning, so nothing adds up.)
        let end = video_time(time + duration).max(now.at + 1);
        let stays = u32::try_from(end - now.at).map_err(|_| "a picture stayed too long")?;
        if coded.data.is_empty() {
            now.file.longer(0, stays);
        } else {
            now.file.add(0, &coded.data, stays, coded.key).map_err(|e| e.to_string())?;
        }
        now.at = end;
        Ok(())
    }

    /// A piece of sound track `track`: interleaved 48 kHz stereo 16-bit samples starting at
    /// frame `start` of the recording.
    pub fn write_audio(&self, track: usize, start: u64, samples: &[i16]) -> Answer<()> {
        let mut now = self.0.borrow_mut();
        let now = &mut *now;
        let Some(sound) = now.sounds.get_mut(track) else { return Ok(()) };
        if start > sound.taken {
            sound.take(&vec![0.0; (start - sound.taken) as usize * 2])?;
        }
        let late = (sound.taken.saturating_sub(start) as usize * 2).min(samples.len());
        let pcm: Vec<f32> = samples[late..].iter().map(|s| f32::from(*s) / 32768.0).collect();
        sound.take(&pcm)?;
        sound.give(track + 1, &mut now.file)
    }

    pub fn finish(self) -> Answer<()> {
        self.end()?.map_or(Ok(()), Err)
    }

    /// Finishes a recording: when no more could be written, what's before that is saved. Then this says why.
    pub fn end(self) -> Answer<Option<String>> {
        let mut now = self.0.into_inner();
        for (i, sound) in now.sounds.iter_mut().enumerate() {
            sound.encoder.finish();
            // (The file itself knows when it takes no more.)
            let _ = sound.give(i + 1, &mut now.file);
        }
        let sets = now.coder.sets();
        let config = avc_config(&sets.sequence, &sets.picture).ok_or("there was no picture")?;
        now.file.describe(0, video(&config, now.size));
        let (_, short) = now.file.finish().map_err(|e| format!("Couldn't finish the video: {e}"))?;
        Ok(short.map(|e| e.to_string()))
    }
}

fn video(config: &[u8], (w, h): (u32, u32)) -> Holds {
    Holds::Video { coded: b"avc1", config: config.to_vec(), size: (w as u16, h as u16) }
}

pub static H265: Maker = Maker::of(|| None);
pub static AV1: Maker = Maker::of(|| None);

/// A picture as it was read, before `Stills::picture` makes pixels of it.
pub enum Still {}

pub enum Stills {}

impl Stills {
    pub fn open(_: &Path, _card: bool, _: &Room) -> Answer<Stills> {
        not_yet()
    }

    pub fn jump(&mut self, _time: i64) -> Answer<()> {
        match *self {}
    }

    pub fn read(&mut self) -> Answer<Option<(Still, i64)>> {
        match *self {}
    }

    pub fn whole_size(&self) -> (u32, u32) {
        match *self {}
    }

    pub fn picture(&self, _: &Still) -> Answer<(u32, u32, Vec<u8>)> {
        match *self {}
    }
}

pub fn duration(_: &Path) -> Option<i64> {
    None
}

/// Its length in seconds, its sound tracks and its pictures a second.
pub fn facts(_: &Path) -> Option<(f64, usize, f64)> {
    None
}

#[allow(clippy::too_many_arguments)]
pub fn transcode(_from: &Path, _to: &Path, _: Kind, _width: u32, _start: i64, _end: i64, _sound: bool, _: &Edit) -> Answer<Transcoded> {
    not_yet()
}

pub fn remux(_from: &Path, _to: &Path, _start: i64, _end: i64) -> Answer<i64> {
    not_yet()
}

pub fn decode_from(_: &Path, _start: i64, _each: impl FnMut(Vec<u8>, u32, u32, i64) -> bool) -> Answer<()> {
    not_yet()
}

pub fn every_sound(_: &Path, _stop: &AtomicBool, _opened: impl FnOnce(usize), _each: impl FnMut(usize, u64, &[i16])) -> Answer<()> {
    not_yet()
}

pub fn play_for(_: &crate::playback::View, _: &Path, _start: f64, _emit: impl FnMut(f64, crate::playback::Output) -> bool) -> Answer<()> {
    not_yet()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::{play_for, Output, View};

    const SECOND: i64 = 10_000_000;

    /// A white square moves one step to the right with each picture, and a tone begins half a second in.
    #[test]
    fn what_is_written_plays_with_pictures_and_sound_at_their_times() {
        let file = std::env::temp_dir().join(format!("sharecrab-written-{}.mp4", crate::naming::random_u64()));
        let (w, h) = (320u32, 180u32);
        let writer = Writer::set_up(&file, w, h, 30, 2000, 1, OURS).unwrap();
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
            assert!((t - i as f64 / 30.0).abs() < 0.0001 && left.abs_diff(i * 4) <= 1, "picture {i}: {left} at {t}");
        }
        let begins = sound.iter().find(|s| s.1.abs() > 4000).unwrap().0;
        assert!((begins - 0.5).abs() < 0.002, "the tone begins at {begins}");
        let ends = sound.last().unwrap().0;
        assert!((ends - 3.0).abs() < 0.03, "the sound ends at {ends}");
    }

    #[test]
    fn a_video_without_pictures_is_no_video() {
        let file = std::env::temp_dir().join(format!("sharecrab-empty-{}.mp4", crate::naming::random_u64()));
        assert!(Writer::set_up(&file, 320, 180, 30, 2000, 1, OURS).unwrap().finish().is_err());
        std::fs::remove_file(&file).unwrap();
    }
}
