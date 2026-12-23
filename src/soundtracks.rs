//! All the sound tracks of a video, read through Windows' reader. Sharecrab's recordings have one
//! for what the computer plays and one for the microphone: playing and saving take both.

use crate::audio::{Converter, RATE};
use crate::rec_native::mf;
use std::path::Path;
use windows::Win32::Media::MediaFoundation::*;

struct Track {
    stream: u32,
    converter: Converter,
    float: bool,
    /// How far into the track the file starts to play (100 ns).
    late: i64,
    /// Where its next samples go (48 kHz frames): after those before, once it has begun.
    next: Option<u64>,
}

#[derive(Default)]
pub struct Tracks(Vec<Track>);

impl Tracks {
    /// Every sound track of `reader` (of the file at `path`) that Windows can read, in the file's
    /// order. They are selected for reading.
    pub unsafe fn open(reader: &IMFSourceReader, path: &Path) -> Tracks {
        let late = crate::mp4meta::sound_starts(path);
        let mut tracks = Vec::new();
        let (mut stream, mut nth) = (0, 0);
        while let Ok(kind) = reader.GetNativeMediaType(stream, 0) {
            if kind.GetGUID(&MF_MT_MAJOR_TYPE).ok() == Some(MFMediaType_Audio) {
                if let Some((converter, float)) = mf::sound_reader(reader, stream) {
                    tracks.push(Track { stream, converter, float, late: late.get(nth).copied().unwrap_or(0), next: None });
                }
                nth += 1;
            }
            stream += 1;
        }
        Tracks(tracks)
    }

    pub fn count(&self) -> usize {
        self.0.len()
    }

    pub fn late(&self, stream: u32) -> i64 {
        self.0.iter().find(|t| t.stream == stream).map_or(0, |t| t.late)
    }

    /// The samples of `stream` at `time` (100 ns from where the caller counts): which track, where
    /// they go (48 kHz frames) and the 48 kHz stereo samples.
    pub unsafe fn read(&mut self, stream: u32, sample: &IMFSample, time: i64) -> Result<Option<(usize, u64, Vec<i16>)>, String> {
        let Some((n, track)) = self.0.iter_mut().enumerate().find(|t| t.1.stream == stream) else { return Ok(None) };
        let samples = track.converter.run(&mf::sound_floats(sample, track.float)?);
        let start = *track.next.get_or_insert((time.max(0) as u128 * RATE as u128 / 10_000_000) as u64);
        track.next = Some(start + samples.len() as u64 / 2);
        Ok(Some((n, start, samples)))
    }
}
