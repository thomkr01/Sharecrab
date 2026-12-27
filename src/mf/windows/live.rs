//! A recording's MP4 on Windows, which plays however Sharecrab or the PC ends. Windows' own writers can't make
//! such a file: one refuses H.265, and lets the sound lag behind while the screen stands still. So Windows only
//! encodes: the pictures and each sound track have a writer of their own, which gives what it made to our file.

use super::sounds::{aac_type, sound_sample, take_sound};
use super::{Setup, Target, Writer};
use crate::keeper::Keeper;
use crate::locks::Mutex;
use crate::mixfirst::{Layout, MixFirst};
use crate::mp4file::{video_time, Holds, Mp4, PART};
use crate::sound::Unbroken;
use crate::units::{avc_config, hevc_config, units_with_lengths, Sets};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::{Arc, MutexGuard, PoisonError};
use windows::core::{implement, Ref, Result as WinResult, GUID};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Media::MediaFoundation::*;

/// The track of the pictures. The sound tracks come after it.
pub const PICTURES: usize = 0;

/// Moments of sound in a packet of AAC.
const PACKET: u32 = 1024;

/// Where what was encoded goes.
enum To {
    File(Mp4<File>),
    Pictures(Each),
}

/// Gets each picture: when it begins and ends (100 ns), its bytes, and with a key picture the decoder's
/// configuration box. (An encoder can leave one out: then there is a gap.)
pub type Each = Box<dyn FnMut(i64, i64, Vec<u8>, Option<Vec<u8>>) + Send>;

/// The file as it grows, or who gets the pictures instead.
struct Joined {
    to: To,
    size: (u16, u16),
    h264: bool,
    sets: Sets,
    /// What the encoder says about its pictures beside them. (Most put it before the first one.)
    told: Vec<u8>,
    /// The time of the picture that came last (100 ns).
    last: Option<i64>,
    /// When each picture that is on its way through the encoder is shown, and when it ends (100 ns).
    given: VecDeque<(i64, i64)>,
    /// How many pictures and packets of sound came.
    taken: usize,
    /// Why nothing more is taken.
    broken: Option<String>,
}

impl Joined {
    fn new(file: File, size: (u16, u16), sounds: usize, layout: Layout) -> io::Result<Joined> {
        let sound = || Holds::Aac { config: vec![0x11, 0x90], rate: crate::sound::RATE, channels: 2, bits: 192_000 };
        // (What the pictures are is known with the first one.)
        let picture = Holds::Video { coded: b"avc1", config: Vec::new(), size };
        let tracks = std::iter::once(picture).chain((0..sounds).map(|_| sound())).collect();
        Ok(Joined::of(To::File(Mp4::live(file, tracks, PART)?.sounds(layout)), size))
    }

    fn of(to: To, size: (u16, u16)) -> Joined {
        Joined { to, size, h264: true, sets: Sets::default(), told: Vec::new(), last: None, given: VecDeque::new(), taken: 0, broken: None }
    }

    /// What an encoder made: a picture with its time, or a packet of sound. (What went wrong is kept.)
    fn take(&mut self, track: usize, time: i64, data: &[u8]) {
        self.taken += 1;
        if self.broken.is_none() {
            let taken = match &mut self.to {
                To::File(file) if track != PICTURES => file.add(track, data, PACKET, true),
                _ => self.picture(time, data),
            };
            self.broken = taken.err().map(|e| e.to_string());
        }
    }

    fn picture(&mut self, time: i64, data: &[u8]) -> io::Result<()> {
        let wrong = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what);
        let (data, key) = units_with_lengths(data, &mut self.sets, self.h264);
        if data.is_empty() {
            return Ok(());
        }
        let (begin, end) = self.given_for(time).ok_or(wrong("more pictures came than were given"))?;
        // (A later one can bring something new.)
        let mut described = None;
        if key || self.last.is_none() {
            let holds = self.holds().or_else(|| {
                units_with_lengths(&std::mem::take(&mut self.told), &mut self.sets, self.h264);
                self.holds()
            });
            let (coded, config) = holds.ok_or(wrong("the encoder doesn't describe its pictures"))?;
            match &mut self.to {
                To::File(file) => file.describe(PICTURES, Holds::Video { coded, config, size: self.size }),
                To::Pictures(_) => described = Some(config),
            }
        }
        if self.last.is_some_and(|last| time <= last) {
            return Err(wrong("the pictures are out of order"));
        }
        let first = self.last.replace(time).is_none();
        // (The one before stays for those that the encoder left out.)
        match &mut self.to {
            To::File(file) => {
                if !first && video_time(begin) > file.reaches(PICTURES) + 1 {
                    file.until(PICTURES, &[], begin, false)?;
                }
                file.until(PICTURES, &data, end, key)
            }
            To::Pictures(each) => {
                each(begin, end, data, described);
                Ok(())
            }
        }
    }

    /// What the pictures are, once their sets are known.
    fn holds(&self) -> Option<(&'static [u8; 4], Vec<u8>)> {
        Some(if self.h264 { (b"avc1", avc_config(&self.sets.sequence, &self.sets.picture)?) } else { (b"hvc1", hevc_config(&self.sets)?) })
    }

    /// Which picture this is, by its time. (An encoder can leave one out.)
    fn given_for(&mut self, time: i64) -> Option<(i64, i64)> {
        let mut now = self.given.pop_front()?;
        while self.given.front().is_some_and(|next| (next.0 - time).abs() < (now.0 - time).abs()) {
            now = self.given.pop_front()?;
        }
        Some(now)
    }

    /// The end. Why the file holds less than it was given, if it does.
    fn finish(self) -> Result<Option<String>, String> {
        if !self.given.is_empty() {
            crate::applog::line(&format!("{} pictures of the recording didn't come out of the encoder.", self.given.len()));
        }
        if self.last.is_none() {
            return Err(self.broken.unwrap_or_else(|| "there was no picture".into()));
        }
        let To::File(file) = self.to else { return Ok(self.broken) };
        let (_, short) = file.finish().map_err(|e| format!("Couldn't finish the video: {e}"))?;
        Ok(short.map(|e| e.to_string()).or(self.broken))
    }
}

/// None once it's finished: a writer that is let go of late writes nowhere.
#[derive(Clone)]
struct Shared(Arc<Mutex<Option<Joined>>>);

impl Shared {
    fn now(&self) -> MutexGuard<'_, Option<Joined>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Windows hands it all that is encoded for one track.
#[implement(IMFSampleGrabberSinkCallback)]
struct Taker {
    file: Shared,
    track: usize,
}

impl IMFClockStateSink_Impl for Taker_Impl {
    fn OnClockStart(&self, _now: i64, _from: i64) -> WinResult<()> {
        Ok(())
    }

    fn OnClockStop(&self, _now: i64) -> WinResult<()> {
        Ok(())
    }

    fn OnClockPause(&self, _now: i64) -> WinResult<()> {
        Ok(())
    }

    fn OnClockRestart(&self, _now: i64) -> WinResult<()> {
        Ok(())
    }

    fn OnClockSetRate(&self, _now: i64, _rate: f32) -> WinResult<()> {
        Ok(())
    }
}

impl IMFSampleGrabberSinkCallback_Impl for Taker_Impl {
    fn OnSetPresentationClock(&self, _clock: Ref<IMFPresentationClock>) -> WinResult<()> {
        Ok(())
    }

    fn OnProcessSample(&self, _kind: *const GUID, _flags: u32, time: i64, _stays: i64, data: *const u8, size: u32) -> WinResult<()> {
        if let Some(file) = self.file.now().as_mut().filter(|_| !data.is_null()) {
            file.take(self.track, time, unsafe { std::slice::from_raw_parts(data, size as usize) });
        }
        Ok(())
    }

    fn OnShutdown(&self) -> WinResult<()> {
        Ok(())
    }
}

/// Where a writer's encoder puts what it made. (It's only gone once it's shut down.)
pub struct Sink(IMFMediaSink);

impl Drop for Sink {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Shutdown() };
    }
}

pub struct Live {
    file: Shared,
    sounds: Vec<Sound>,
    sinks: RefCell<Vec<Sink>>,
    _keeper: Option<Keeper>,
}

struct Sound {
    writer: IMFSinkWriter,
    whole: RefCell<Unbroken>,
}

impl Live {
    fn of(file: Joined) -> Live {
        Live { file: Shared(Arc::new(Mutex::new(Some(file)))), sounds: Vec::new(), sinks: RefCell::default(), _keeper: None }
    }

    /// The file with so many sound tracks.
    fn open(path: &Path, (w, h): (u32, u32), sounds: usize, layout: Layout) -> Result<Live, String> {
        let file = File::create(path).map_err(|e| format!("Couldn't create the video file: {e}"))?;
        let _keeper = Keeper::of(path);
        let file = Joined::new(file, (w as u16, h as u16), sounds, layout).map_err(|e| e.to_string())?;
        let mut live = Live { _keeper, ..Live::of(file) };
        for track in 1..=sounds {
            let sound = live.sound_writer(track)?;
            live.sounds.push(sound);
        }
        Ok(live)
    }

    /// A writer whose only stream is encoded as `kind`, for this track of the file.
    pub fn writer(&self, track: usize, kind: &IMFMediaType, attrs: &IMFAttributes) -> WinResult<IMFSinkWriter> {
        unsafe {
            if let Some(file) = self.file.now().as_mut().filter(|_| track == PICTURES) {
                file.h264 = kind.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_H264;
            }
            let taker: IMFSampleGrabberSinkCallback = Taker { file: self.file.clone(), track }.into();
            let made = MFCreateSampleGrabberSinkActivate(kind, &taker)?;
            // (As they come, and not at the time when they'd be shown.)
            made.SetUINT32(&MF_SAMPLEGRABBERSINK_IGNORE_CLOCK, 1)?;
            let sink = Sink(made.ActivateObject()?);
            let writer = MFCreateSinkWriterFromMediaSink(&sink.0, attrs);
            self.sinks.borrow_mut().push(sink);
            writer
        }
    }

    fn sound_writer(&self, track: usize) -> Result<Sound, String> {
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1).map_err(|e| e.to_string())?;
            let attrs: IMFAttributes = attrs.ok_or("no attributes")?;
            let writer = self.writer(track, &aac_type()?, &attrs).map_err(|e| format!("The sound can't be written: {e}"))?;
            take_sound(&writer, 0)?;
            writer.BeginWriting().map_err(|e| e.to_string())?;
            Ok(Sound { writer, whole: Default::default() })
        }
    }

    /// Keeps what the encoder of the pictures says about them.
    fn listen(&self, writer: &IMFSinkWriter) {
        let told = unsafe {
            super::encoder_in(writer, 0).and_then(|encoder| encoder.GetOutputCurrentType(0).ok()).and_then(|kind| {
                let mut told = vec![0; kind.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()? as usize];
                kind.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut told, None).ok().map(|()| told)
            })
        };
        if let (Some(file), Some(told)) = (self.file.now().as_mut(), told) {
            file.told = told;
        }
    }

    /// The next picture that goes to the writer is shown so long (100 ns).
    pub fn picture(&self, begin: i64, end: i64) {
        if let Some(file) = self.file.now().as_mut() {
            file.given.push_back((begin, end));
        }
    }

    /// Why the file takes nothing more, if that is so.
    pub fn fault(&self) -> Result<(), String> {
        self.file.now().as_ref().and_then(|file| file.broken.clone()).map_or(Ok(()), Err)
    }

    pub fn sound(&self, track: usize, start: u64, samples: &[i16]) -> Result<(), String> {
        let Some(sound) = self.sounds.get(track) else { return Ok(()) };
        let give = |at, piece: &[i16]| unsafe { sound.writer.WriteSample(0, &sound_sample(at, piece)?) };
        sound.whole.borrow_mut().put(start, samples, give).map_err(|e| e.to_string())?;
        self.fault()
    }

    /// The end, once all writers are finished. Why the file is shorter than it should be, if it is.
    pub fn end(&self) -> Result<Option<String>, String> {
        let file = self.file.now().take().ok_or("the video is finished already")?;
        file.finish()
    }

    /// How many pictures and packets of sound were taken.
    pub fn taken(&self) -> usize {
        self.file.now().as_ref().map_or(0, |file| file.taken)
    }

    /// They have to stay until the writers are finished.
    pub fn sinks(&self) -> Vec<Sink> {
        self.sinks.take()
    }

    /// Nothing more goes into the file.
    pub fn close(&self) {
        self.file.now().take();
    }
}

/// (What a recording's writer has more than any other.)
impl Writer {
    /// A recording's file. Where Windows can't make it like this, it's one that has to be finished.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn live(path: &Path, w: u32, h: u32, fps: u32, kbps: u32, gpu: Option<(ID3D11Device, IMFDXGIDeviceManager)>, sounds: usize, setup: Setup) -> Result<Writer, String> {
        let plain = Setup { live: false, ..setup };
        let first = MixFirst::of(sounds, setup.sounds, true);
        let made = Live::open(path, (w, h), first.track(sounds), first.layout()).and_then(|live| {
            let mut writer = Self::over(live, w, h, fps, kbps, gpu.clone(), setup)?;
            writer.first = first.into();
            Ok(writer)
        });
        made.or_else(|e| {
            crate::applog::line(&format!("This recording can't be opened before its end: {e}"));
            Self::with(Target::File(path), w, h, fps, kbps, gpu, sounds, plain)
        })
    }

    /// Makes no file: each picture is given away as it comes out of the encoder.
    pub fn each(each: Each, (w, h): (u32, u32), fps: u32, kbps: u32, gpu: (ID3D11Device, IMFDXGIDeviceManager)) -> Result<Writer, String> {
        let live = Live::of(Joined::of(To::Pictures(each), (w as u16, h as u16)));
        Self::over(live, w, h, fps, kbps, Some(gpu), Setup { live: true, ..super::OURS })
    }

    fn over(live: Live, w: u32, h: u32, fps: u32, kbps: u32, gpu: Option<(ID3D11Device, IMFDXGIDeviceManager)>, setup: Setup) -> Result<Writer, String> {
        match Self::with(Target::Live(&live), w, h, fps, kbps, gpu, 0, setup) {
            Ok(mut writer) => {
                live.listen(&writer.writer);
                writer.live = Some(live);
                Ok(writer)
            }
            Err(e) => {
                live.close();
                Err(e)
            }
        }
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
        let rest = self.end_mix();
        match &self.live {
            Some(live) => {
                let ended = self.close();
                live.end().map(|short| short.or(ended.err()).or(rest.err()))
            }
            // (Its end can take long: Windows writes the whole index then.)
            None => {
                if let Err(gone) = self.fault() {
                    let _ = self.close();
                    return Err(gone);
                }
                unsafe { self.writer.Finalize() }.map_err(|e| format!("Couldn't finish the video: {e}"))?;
                // (Without the marks its sounds would play twice.)
                let marked = self.marked.as_ref().map_or(Ok(()), |path| self.first.borrow().layout().mark(path));
                Ok(rest.and(marked).err())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mf::{decode, Codec, Session, RECORDING};

    fn own_place(what: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("sharecrab-{what}-{:x}.mp4", crate::naming::random_u64()))
    }

    /// None of them goes the way of a file that has to be finished, which nobody would see.
    #[test]
    fn every_kind_of_picture_goes_into_an_open_file() {
        let _s = Session::start().unwrap();
        // (A small one goes to the encoder on the processor, and a very wide one is H.265.)
        for (codec, w, h) in [(Codec::H264, 640, 360), (Codec::H264, 100, 40), (Codec::Hevc, 640, 360), (Codec::H264, 5120, 720)] {
            let to = own_place("open");
            let writer = match Writer::set_up(&to, w, h, 30, 2000, 1, Setup { codec, ..RECORDING }) {
                Ok(writer) => writer,
                // (Not every PC has an encoder for H.265.)
                Err(_) if codec == Codec::Hevc || w > 4096 => continue,
                Err(e) => panic!("{codec:?} {w}x{h}: {e}"),
            };
            assert!(writer.live.is_some(), "{codec:?} {w}x{h}");
            for i in 0..20i64 {
                writer.write(&vec![i as u8 * 10; (w * h * 4) as usize], i * 333_333, 333_333).unwrap();
                writer.write_audio(0, i as u64 * 1600, &[0; 3200]).unwrap();
            }
            writer.finish().unwrap();
            let mut times = Vec::new();
            decode(&to, |_, _, _, time| times.push(time)).unwrap();
            assert!(times.len() == 20 && times.iter().enumerate().all(|(i, t)| t.abs_diff(i as i64 * 333_333) < 200), "{codec:?} {w}x{h}: {times:?}");
            std::fs::remove_file(to).unwrap();
        }
    }

    fn joined(what: &str) -> (std::path::PathBuf, Joined) {
        let to = own_place(what);
        (to.clone(), Joined::new(File::create(to).unwrap(), (640, 360), 1, Layout::Together).unwrap())
    }

    /// One that is slow has its time, and one that lost its graphics card isn't waited for.
    #[test]
    fn an_encoder_that_gives_nothing_more_is_given_up() {
        let short = std::time::Duration::from_millis(20);
        let (slow, answers) = std::sync::mpsc::channel();
        let left = std::cell::Cell::new(4);
        let works = || {
            left.set(left.get() + 1);
            if left.get() == 8 {
                slow.send("made").unwrap();
            }
            Some(left.get())
        };
        assert_eq!(crate::mf::windows::answer(&answers, short, works), Some("made"));
        assert_eq!(crate::mf::windows::answer(&answers, short, || Some(4)), None);
        assert_eq!(crate::mf::windows::answer(&answers, short, || None), None);
    }

    /// A recording that is stopped at once has one picture, which stays for a moment.
    #[test]
    fn one_full_picture_plays() {
        let _s = Session::start().unwrap();
        let (w, h) = (320u32, 240u32);
        let full: Vec<u8> = (0..w * h * 4).map(|i| ((i / 4).wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let to = std::env::temp_dir().join(format!("sharecrab-one-{}.mp4", crate::naming::random_u64()));
        let writer = Writer::set_up(&to, w, h, 30, 4000, 0, crate::mf::Setup { live: true, ..crate::mf::RECORDING }).unwrap();
        writer.write(&full, 0, 1).unwrap();
        writer.finish().unwrap();
        let mut seen = 0;
        crate::mf::decode(&to, |_, _, _, _| seen += 1).unwrap();
        assert_eq!(seen, 1);
        std::fs::remove_file(&to).unwrap();
        // (Without a picture there is no video, and that is said at once.)
        let writer = Writer::set_up(&to, w, h, 30, 4000, 1, crate::mf::Setup { live: true, ..crate::mf::RECORDING }).unwrap();
        assert!(writer.finish().is_err());
        std::fs::remove_file(to).unwrap();
    }

    #[test]
    fn a_picture_that_was_left_out_moves_no_other() {
        let (to, mut file) = joined("left-out");
        file.given = (0..60).map(|i| (i * 10_000_000 / 60, (i + 1) * 10_000_000 / 60)).collect();
        let came: Vec<i64> = (0..60).filter(|i| ![20, 21].contains(i)).collect();
        for &i in &came {
            let sets = [&[0, 0, 0, 1, 0x67, 77, 0, 42, 9][..], &[0, 0, 0, 1, 0x68, 1]].concat();
            let picture = [0, 0, 0, 1, if i == 0 { 0x65 } else { 0x41 }, i as u8 + 1];
            file.take(PICTURES, i * 10_000_000 / 60, &[if i == 0 { &sets[..] } else { &[] }, &picture].concat());
        }
        assert_eq!(file.finish(), Ok(None));
        let samples = crate::mp4read::open(&to).unwrap().1.remove(0).samples;
        assert_eq!(samples.iter().map(|s| s.decoded).collect::<Vec<_>>(), came.iter().map(|i| i * 1500).collect::<Vec<_>>());
        std::fs::remove_file(to).unwrap();
    }

    #[test]
    fn pictures_can_be_described_beside_them_or_later() {
        let (first, more, key) = ([0, 0, 0, 1, 0x67, 77, 0, 42, 9, 0, 0, 0, 1, 0x68, 1], [0, 0, 0, 1, 0x68, 2], [0, 0, 0, 1, 0x65, 8]);
        let (to, mut file) = joined("described");
        file.given = vec![(0, 1), (333_333, 666_666)].into();
        file.told = first.to_vec();
        file.take(PICTURES, 0, &key);
        file.take(PICTURES, 333_333, &[&more[..], &key].concat());
        assert_eq!(file.finish(), Ok(None));
        let entry = crate::mp4read::open(&to).unwrap().1.remove(0).entries.concat();
        let config = avc_config(&[first[4..9].to_vec()], &[vec![0x68, 1], vec![0x68, 2]]).unwrap();
        assert!(entry.windows(config.len()).any(|at| at == config), "{entry:x?}");
        std::fs::remove_file(to).unwrap();
    }

    #[test]
    fn what_can_not_be_read_ends_it() {
        // Pictures that nothing describes, one that nobody gave, and one from before.
        let describes = [0, 0, 0, 1, 0x67, 77, 0, 42, 9, 0, 0, 0, 1, 0x68, 1, 0, 0, 0, 1, 0x65, 8];
        for (given, first, second) in [(2, &describes[15..], &describes[15..]), (1, &describes[..], &describes[15..]), (2, &describes[..], &describes[15..])] {
            let (to, mut file) = joined("wrong");
            file.given = vec![(0, 1); given].into();
            file.take(PICTURES, 0, first);
            file.take(PICTURES, 0, second);
            assert!(file.broken.is_some());
            std::fs::remove_file(to).unwrap();
        }
    }
}
