//! A recording's MP4 on Windows, which plays however Sharecrab or the PC ends. Windows' own writer can only
//! make such a file whose sound lags behind while the screen stands still. So it makes the pictures alone, a writer
//! of their own makes each sound track, and `mp4parts` puts them into one file as they come.

use super::{add_sound, sound_sample, stream, Codec, Setup, Target, Writer};
use crate::keeper::Keeper;
use crate::locks::Mutex;
use crate::mp4file::{Mp4, PART};
use crate::mp4parts::Joined;
use crate::sound::Unbroken;
use std::cell::RefCell;
use std::fs::File;
use std::path::Path;
use std::sync::{Arc, MutexGuard, PoisonError};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Media::MediaFoundation::*;

/// The file. None once it's finished: a writer that is let go of late writes nowhere.
#[derive(Clone)]
struct Shared(Arc<Mutex<Option<Joined<File>>>>);

impl Shared {
    fn now(&self) -> MutexGuard<'_, Option<Joined<File>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Live {
    file: Shared,
    sounds: Vec<Sound>,
    _keeper: Option<Keeper>,
}

struct Sound {
    writer: IMFSinkWriter,
    stream: u32,
    whole: RefCell<Unbroken>,
}

impl Live {
    /// The file with so many sound tracks, and where the writer of its pictures writes to.
    pub fn open(path: &Path, (w, h): (u32, u32), sounds: usize) -> Result<(Live, IMFByteStream), String> {
        let size = (w as u16, h as u16);
        let file = File::create(path).map_err(|e| format!("Couldn't create the video file: {e}"))?;
        let _keeper = Keeper::of(&file);
        let file = Mp4::live(file, Joined::<File>::tracks(size, sounds), PART).map_err(|e| e.to_string())?;
        let file = Shared(Arc::new(Mutex::new(Some(Joined::new(file, size, sounds)))));
        let sounds = (0..sounds).map(|track| Sound::open(&file, track)).collect::<Result<_, _>>()?;
        let to = file.clone();
        let pictures = stream::to(move |at, d| {
            // (What went wrong is asked for after each picture.)
            let _ = to.now().as_mut().map(|file| file.pictures(at, d));
        });
        Ok((Live { file, sounds, _keeper }, pictures))
    }

    /// The next picture that goes to the writer is shown so long (100 ns).
    pub fn picture(&self, begin: i64, end: i64) {
        if let Some(file) = self.file.now().as_mut() {
            file.picture(begin, end);
        }
    }

    /// Why the file takes nothing more, if that is so.
    pub fn fault(&self) -> Result<(), String> {
        self.file.now().as_ref().and_then(|file| file.broken.clone()).map_or(Ok(()), Err)
    }

    pub fn sound(&self, track: usize, start: u64, samples: &[i16]) -> Result<(), String> {
        let Some(sound) = self.sounds.get(track) else { return Ok(()) };
        let give = |at, piece: &[i16]| unsafe { sound.writer.WriteSample(sound.stream, &sound_sample(at, piece)?) };
        sound.whole.borrow_mut().put(start, samples, give).map_err(|e| e.to_string())?;
        self.fault()
    }

    /// The end, once all writers are finished. Why the file is shorter than it should be, if it is.
    pub fn end(&self) -> Result<Option<String>, String> {
        let file = self.file.now().take().ok_or("the video is finished already")?;
        file.finish().map(|(_, short)| short)
    }

    /// Nothing more goes into the file.
    pub fn close(&self) {
        self.file.now().take();
    }
}

impl Sound {
    fn open(file: &Shared, track: usize) -> Result<Sound, String> {
        let file = file.clone();
        let to = stream::to(move |_, d| {
            let _ = file.now().as_mut().map(|file| file.sound(track, d));
        });
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1).map_err(|e| e.to_string())?;
            let attrs: IMFAttributes = attrs.ok_or("no attributes")?;
            attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_ADTS).map_err(|e| e.to_string())?;
            let writer = MFCreateSinkWriterFromURL(None, &to, &attrs).map_err(|e| format!("The sound can't be written: {e}"))?;
            let stream = add_sound(&writer, Codec::H264)?;
            writer.BeginWriting().map_err(|e| e.to_string())?;
            Ok(Sound { writer, stream, whole: Default::default() })
        }
    }
}

/// (What a recording's writer has more than any other.)
impl Writer {
    /// A recording's file. Where Windows can't make it like this, it's one that has to be finished.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn live(path: &Path, w: u32, h: u32, fps: u32, kbps: u32, gpu: Option<(ID3D11Device, IMFDXGIDeviceManager)>, sounds: usize, setup: Setup) -> Result<Writer, String> {
        let plain = Setup { live: false, ..setup };
        let made = Live::open(path, (w, h), sounds).and_then(|(live, pictures)| {
            let writer = Self::with(Target::Parts(&pictures), w, h, fps, kbps, gpu.clone(), 0, setup);
            match writer {
                Ok(mut writer) => {
                    writer.live = Some(live);
                    Ok(writer)
                }
                Err(e) => {
                    live.close();
                    Err(e)
                }
            }
        });
        made.or_else(|e| {
            crate::applog::line(&format!("This recording can't be opened before its end: {e}"));
            Self::with(Target::File(path), w, h, fps, kbps, gpu, sounds, plain)
        })
    }

    /// All that have to be finished.
    pub(super) fn writers(&self) -> impl Iterator<Item = &IMFSinkWriter> {
        std::iter::once(&self.writer).chain(self.live.iter().flat_map(|live| live.sounds.iter().map(|s| &s.writer)))
    }

    pub fn finish(self) -> Result<(), String> {
        self.end()?.map_or(Ok(()), Err)
    }

    /// Finishes a recording: when no more could be written, what's before that is saved. Then this says why.
    pub fn end(mut self) -> Result<Option<String>, String> {
        self.finished = true;
        // (Each of them, also after one that fails.)
        let ended: Vec<_> = self.writers().map(|writer| unsafe { writer.Finalize() }).collect();
        let ended = ended.into_iter().collect::<Result<(), _>>().map_err(|e| format!("Couldn't finish the video: {e}"));
        match &self.live {
            Some(live) => live.end().map(|short| short.or(ended.err())),
            None => ended.map(|()| None),
        }
    }
}
