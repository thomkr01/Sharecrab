//! How loud a video's sound tracks are along it, read once through in the background: a byte for
//! each hundredth of a second of each track. It knows nothing about what draws it.

use crate::audio::RATE;
use crate::rec_native::mf;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::HSTRING;
use windows::Win32::Media::MediaFoundation::*;

/// Sound frames in one value.
const EACH: u64 = RATE as u64 / 100;

type Loudness = Arc<Mutex<Vec<Vec<u8>>>>;

pub struct Waves {
    tracks: Loudness,
    done: Arc<AtomicBool>,
    /// Set when nobody wants the rest.
    stop: Arc<AtomicBool>,
}

impl Drop for Waves {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Waves {
    pub fn start(path: PathBuf) -> Waves {
        let waves = Waves { tracks: Default::default(), done: Default::default(), stop: Default::default() };
        let (tracks, done, stop) = (waves.tracks.clone(), waves.done.clone(), waves.stop.clone());
        std::thread::spawn(move || {
            // (A track that can't be read stays flat.)
            let _ = read(&path, &tracks, &stop);
            done.store(true, Ordering::Release);
        });
        waves
    }

    /// Whether all has been read.
    pub fn done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    /// The loudest of `track` between two times in seconds, 0 to 1, for each of `parts` stretches.
    pub fn peaks(&self, track: usize, from: f64, to: f64, parts: usize) -> Vec<f32> {
        let all = self.tracks.lock().unwrap_or_else(|e| e.into_inner());
        let Some(values) = all.get(track) else { return vec![0.; parts] };
        let at = |part: usize| (((from + (to - from) * part as f64 / parts as f64).max(0.) * 100.) as usize).min(values.len());
        (0..parts).map(|p| values[at(p)..at(p + 1).max(at(p) + 1).min(values.len())].iter().max().map_or(0., |&v| v as f32 / 255.)).collect()
    }
}

/// Take `samples` (48 kHz stereo) that start at frame `start` into the values of a track.
fn add(values: &mut Vec<u8>, start: u64, samples: &[i16]) {
    for (n, frame) in samples.chunks_exact(2).enumerate() {
        let at = ((start + n as u64) / EACH) as usize;
        if at >= values.len() {
            values.resize(at + 1, 0);
        }
        let loud = (frame[0].unsigned_abs().max(frame[1].unsigned_abs()) >> 7).min(255) as u8;
        values[at] = values[at].max(loud);
    }
}

fn read(path: &Path, into: &Loudness, stop: &AtomicBool) -> Result<(), String> {
    let e = |e: windows::core::Error| e.to_string();
    let _s = mf::Session::start()?;
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).map_err(e)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).map_err(e)?;
        let mut audio = crate::soundtracks::Tracks::open(&reader, path);
        into.lock().unwrap_or_else(|e| e.into_inner()).resize(audio.count(), Vec::new());
        let mut open = audio.count();
        while open > 0 && !stop.load(Ordering::Relaxed) {
            let (mut stream, mut flags, mut time) = (0u32, 0u32, 0i64);
            let mut sample: Option<IMFSample> = None;
            reader.ReadSample(MF_SOURCE_READER_ANY_STREAM.0 as u32, 0, Some(&mut stream), Some(&mut flags), Some(&mut time), Some(&mut sample)).map_err(e)?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                reader.SetStreamSelection(stream, false).map_err(e)?;
                open -= 1;
                continue;
            }
            let Some(sample) = sample else { continue };
            if let Some((track, start, samples)) = audio.read(stream, &sample, time - audio.late(stream))? {
                add(&mut into.lock().unwrap_or_else(|e| e.into_inner())[track], start, &samples);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_hundredth_keeps_its_loudest() {
        let mut values = Vec::new();
        add(&mut values, 0, &[100, -12_800, 200, 300]);
        add(&mut values, 960, &[i16::MIN, 0]);
        assert_eq!(values, [100, 0, 255]);
    }

    /// Two tracks, the second loud only in its second second: read in the file's order, which a
    /// copy made without encoding, and one encoded again, both keep.
    #[test]
    fn both_tracks_are_read() {
        let _s = mf::Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-waves-{}.mp4", crate::naming::random_u64()));
        let writer = mf::Writer::new(&file, 64, 64, 30, 500, 2).unwrap();
        for n in 0..60i64 {
            writer.write(&[0, 0, 0, 255].repeat(64 * 64), n * 333_333, 333_333).unwrap();
            for track in 0..2 {
                let v: i16 = if track == 0 || n >= 30 { 16_000 } else { 0 };
                let tone: Vec<i16> = (0..1600).flat_map(|k| [if k / 24 % 2 == 0 { v } else { -v }; 2]).collect();
                writer.write_audio(track, n as u64 * 1600, &tone).unwrap();
            }
        }
        writer.finish().unwrap();
        let (copied, again) = (file.with_extension("copied.mp4"), file.with_extension("again.mp4"));
        mf::remux(&file, &copied, 0, i64::MAX).unwrap();
        mf::transcode(&file, &again, mf::Kind::Windows(mf::Codec::H264, 0.1), 0, 0, 0, true, &Default::default()).unwrap();
        for file in [file, copied, again] {
            let waves = Waves::start(file.clone());
            for _ in 0..3000 {
                if waves.done() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(waves.done());
            // (Every picture is there, also where they are stored out of order.)
            let mut pictures = 0;
            mf::decode_from(&file, 0, |_, _, _, _| {
                pictures += 1;
                true
            })
            .unwrap();
            assert_eq!(pictures, 60, "{}", file.display());
            // (A copy may start up to a picture later, with its sound.)
            let (first, quiet, loud) = (waves.peaks(0, 0.1, 1.9, 4), waves.peaks(1, 0.1, 0.9, 2), waves.peaks(1, 1.1, 1.9, 2));
            assert!(first.iter().all(|&v| v > 0.3), "{}: {first:?}", file.display());
            assert!(quiet.iter().all(|&v| v < 0.1) && loud.iter().all(|&v| v > 0.3), "{}: {quiet:?} {loud:?}", file.display());
            assert_eq!(waves.peaks(5, 0., 2., 2), [0., 0.]);
            let _ = std::fs::remove_file(file);
        }
    }
}
