//! All the sound tracks of a video, read through Windows' reader. Sharecrab's recordings have one
//! for what the computer plays and one for the microphone: playing and saving take both, and mix them themselves.

use crate::sound::{Converter, Follows, RATE};
use crate::mf;
use crate::mixfirst::Layout;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::HSTRING;
use windows::Win32::Media::MediaFoundation::*;

struct Track {
    stream: u32,
    converter: Converter,
    float: bool,
    /// How far into the track the file starts to play (100 ns).
    late: i64,
    follows: Follows,
}

/// The streams of a kind in the order of the file at `path`. Windows' reader of MP4 lists the tracks
/// from the file's last to its first.
pub unsafe fn in_file_order(reader: &IMFSourceReader, path: &Path, major: windows::core::GUID) -> Vec<u32> {
    let mut streams = Vec::new();
    let mut stream = 0;
    while let Ok(kind) = reader.GetNativeMediaType(stream, 0) {
        if kind.GetGUID(&MF_MT_MAJOR_TYPE).ok() == Some(major) {
            streams.push(stream);
        }
        stream += 1;
    }
    if streams.len() > 1 && crate::mp4meta::is_mp4(path) {
        streams.reverse();
    }
    streams
}

#[derive(Default)]
pub struct Tracks {
    all: Vec<Track>,
    /// Where the file ends (48 kHz frames).
    end: i64,
}

impl Tracks {
    /// Every sound track of `reader` (of the file at `path`) that Windows can read, in the file's
    /// order, which needn't be the reader's. They are selected for reading. The mix isn't one of them, and with
    /// `only_first` neither are those after the first.
    pub unsafe fn open(reader: &IMFSourceReader, path: &Path, layout: Layout, only_first: bool) -> Tracks {
        let late = crate::mp4meta::sound_starts(path);
        let mut tracks = Vec::new();
        for (nth, stream) in in_file_order(reader, path, MFMediaType_Audio).into_iter().enumerate() {
            if nth < layout.left_out() || only_first && !tracks.is_empty() {
                let _ = reader.SetStreamSelection(stream, false);
                continue;
            }
            if let Some((converter, float)) = mf::sound_reader(reader, stream) {
                tracks.push(Track { stream, converter, float, late: late.get(nth).copied().unwrap_or(0), follows: Follows::default() });
            }
        }
        // (Some files don't say how long they are.)
        let long = mf::reader_length(reader).filter(|l| *l > 0).map_or(24 * 3600, |l| l / 10_000_000 + 1);
        Tracks { all: tracks, end: long.min(100 * 3600) * RATE as i64 }
    }

    pub fn count(&self) -> usize {
        self.all.len()
    }

    pub fn late(&self, stream: u32) -> i64 {
        self.all.iter().find(|t| t.stream == stream).map_or(0, |t| t.late)
    }

    /// Which track `stream` is.
    pub fn track(&self, stream: u32) -> Option<usize> {
        self.all.iter().position(|t| t.stream == stream)
    }

    /// The samples of `stream` at `time` (100 ns from where the caller counts): which track, where
    /// they go (48 kHz frames) and the 48 kHz stereo samples.
    pub unsafe fn read(&mut self, stream: u32, sample: &IMFSample, time: i64) -> Result<Option<(usize, u64, Vec<i16>)>, String> {
        let Some((n, track)) = self.all.iter_mut().enumerate().find(|t| t.1.stream == stream) else { return Ok(None) };
        let samples = track.converter.run(&mf::sound_floats(sample, track.float)?);
        let place = (time.max(0) as i128 * RATE as i128 / 10_000_000) as i64;
        let start = track.follows.start(place, samples.len() / 2, self.end);
        Ok(Some((n, start as u64, samples)))
    }
}

/// Read all the sound of a video: `opened` hears how many tracks it has, `each` gets a track's next
/// samples (48 kHz stereo) and where they start (48 kHz frames).
pub fn every_sound(path: &Path, stop: &AtomicBool, opened: impl FnOnce(usize), mut each: impl FnMut(usize, u64, &[i16])) -> Result<(), String> {
    let e = |e: windows::core::Error| e.to_string();
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).map_err(e)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).map_err(e)?;
        let mut audio = Tracks::open(&reader, path, Layout::of(path), false);
        opened(audio.count());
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
                each(track, start, &samples);
            }
        }
    }
    Ok(())
}
