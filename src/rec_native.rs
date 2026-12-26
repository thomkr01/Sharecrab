//! Our own screen recorder, without ffmpeg. Frames come from the screen (a reused GDI buffer, or
//! the graphics driver for fullscreen games) on one thread and go through a small queue to an
//! encoder thread, so a slow encoder drops a frame instead of stalling the capture:
//! - MP4: Windows' own H.264 or H.265 encoder (Media Foundation sink writer, on the graphics
//!   card when it has one).
//! - GIF: straight from the recorded pictures (no video in between), see gifrec.rs.

#[cfg(windows)]
use crate::capture::PickedWindow;
use crate::capture::Rect;
use crate::clock::RecClock;
use crate::gifrec::GifRecorder;
#[cfg(windows)]
use crate::locks::Mutex;
#[cfg(windows)]
use crate::{gpu::HdrMode, webcam::{Ring, RingLook}};
use crate::webcam::Camera;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Encode a still picture the way Sharecrab records a still screen, without showing anything:
/// the picture, then a fresh copy every half second, for `secs` (as the recorder does when
/// nothing changes).
#[cfg(any(windows, test))]
pub fn encode_still(img: &image::RgbaImage, out: &Path, secs: f64, fps: u32, kbps: u32) -> Result<(), String> {
    let _s = mf::Session::start()?;
    let (w, h) = (img.width() / 2 * 2, img.height() / 2 * 2);
    let wr = mf::Writer::new(out, w, h, fps, kbps, 0)?;
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let p = img.get_pixel(x, y);
            bgra.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    let step = REFRESH_AT_LEAST.as_nanos() as i64 / 100;
    let end = (secs * 10_000_000.0) as i64;
    let mut t = 0i64;
    while t < end {
        wr.write(&bgra, t, step.min(end - t))?;
        t += step;
    }
    wr.finish()
}

/// Write given B,G,R,X frames as a GIF with the recorder's own GIF encoder (for the comparison).
#[cfg(windows)]
pub fn encode_gif_frames(frames: &[Vec<u8>], w: u32, h: u32, fps: u32, out: &Path) -> Result<(), String> {
    let mut rec = GifRecorder::new(w, h)?;
    let d = 10_000_000 / fps as i64;
    for (i, f) in frames.iter().enumerate() {
        rec.push(f, i as i64 * d)?;
    }
    rec.finish(out, frames.len() as i64 * d, true).map(|_| ())
}

/// The last picture of a video (RGBA, width, height), to compare it with what was recorded.
#[cfg(any(windows, test))]
pub fn last_frame(path: &Path) -> Option<image::RgbaImage> {
    let _s = mf::Session::start().ok()?;
    let mut last = None;
    mf::decode(path, |rgba, w, h, _| last = Some((rgba, w, h))).ok()?;
    let (rgba, w, h) = last?;
    image::RgbaImage::from_raw(w, h, rgba)
}

/// What a recording can have besides the screen.
#[derive(Clone)]
pub struct Extras {
    pub camera: Option<Arc<Camera>>,
    #[cfg(windows)]
    pub hdr: HdrMode,
    /// Mix GIF colours with a fixed pattern where there are more than 255.
    pub gif_dither: bool,
    /// Also write an exact copy (lossless animated WebP) here.
    pub exact: Option<PathBuf>,
    /// A ring around the mouse pointer.
    pub highlight: bool,
    /// Only this window, not what's behind it or in front of it.
    #[cfg(windows)]
    pub window: Option<PickedWindow>,
    /// The video in H.265 instead of H.264.
    pub h265: bool,
    /// The bytes that a GIF's temporary file has so far.
    pub stored: Arc<AtomicU64>,
}

/// Whether a recording like this can be H.265: tried with real pictures on the graphics card it will
/// use (None: the usual one), so that no recording is lost to an encoder that refuses them. An encoder
/// that takes too long is a no. (What worked isn't tried again, and one that's stuck isn't joined by
/// another.) Where H.264 can't be made there's nothing to fall back to, and so nothing to try.
#[cfg(windows)]
fn h265_works(card: Option<&windows::Win32::Graphics::Direct3D11::ID3D11Device>, w: u32, h: u32, fps: u32, kbps: u32) -> bool {
    type Tried = (Option<(u32, i32)>, u32, u32, u32, u32);
    static WORKED: Mutex<Vec<Tried>> = Mutex::new(Vec::new());
    static TRYING: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
    fn worked() -> std::sync::MutexGuard<'static, Vec<Tried>> {
        WORKED.lock().unwrap_or_else(|e| e.into_inner())
    }
    let card = card.and_then(mf::adapter);
    let this = (card.as_ref().and_then(mf::adapter_id), w, h, fps, kbps);
    if mf::too_big_for_h264(w, h) || worked().contains(&this) {
        return true;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let mut trying = TRYING.lock().unwrap_or_else(|e| e.into_inner());
        if trying.as_ref().is_some_and(|t| !t.is_finished()) {
            return false;
        }
        *trying = Some(std::thread::spawn(move || {
            let works = mf::makes(card, Extras { h265: true, ..Default::default() }.setup(), w, h, fps, kbps).is_some();
            // (A yes that comes too late for this recording is there for the next.)
            if works {
                worked().push(this);
            }
            let _ = tx.send(works);
        }));
    }
    rx.recv_timeout(Duration::from_secs(3)).unwrap_or(false)
}

const NO_H265: &str = "no encoder here makes H.265 like this";

impl Extras {
    fn setup(&self) -> mf::Setup {
        let mut setup = mf::RECORDING;
        if self.h265 {
            setup.codec = mf::Codec::Hevc;
        }
        setup
    }
}

impl Default for Extras {
    fn default() -> Self {
        Extras {
            camera: None,
            #[cfg(windows)]
            hdr: HdrMode::default(),
            gif_dither: true,
            exact: None,
            highlight: false,
            #[cfg(windows)]
            window: None,
            h265: false,
            stored: Default::default(),
        }
    }
}

/// How many frames may wait for the encoder before new ones are dropped.
pub(crate) const QUEUE: usize = 4;

/// An exact copy that's still being written: how many pictures it lacks, or why there's none.
pub type ExactJob = JoinHandle<Result<u64, String>>;
type ExactSlot = Arc<crate::locks::Mutex<Option<ExactJob>>>;

/// The most an exact copy may need while recording (compressed, on disk).
const EXACT_MOST: u64 = 12 << 30;

/// Pictures on their way into an exact copy.
struct Exact {
    tx: Option<SyncSender<Frame>>,
    free: Receiver<Vec<u8>>,
    missed: Arc<AtomicU64>,
    made: usize,
}

impl Exact {
    /// The copy's own thread starts right away; its result ends up in `slot`.
    fn start(out: PathBuf, w: u32, h: u32, slot: &ExactSlot, discard: Arc<AtomicBool>) -> Option<Exact> {
        let mut rec = GifRecorder::for_exact(w, h).ok()?;
        let (tx, rx) = sync_channel::<Frame>(6);
        let (free_tx, free) = std::sync::mpsc::channel();
        let missed = Arc::new(AtomicU64::new(0));
        let missed2 = missed.clone();
        let job = std::thread::Builder::new()
            .name("exact-copy".into())
            .spawn(move || {
                crate::faults::part_of(crate::faults::Code::RecordCopy);
                let mut end = 0;
                for f in rx {
                    end = f.time;
                    if f.px.is_empty() {
                        break;
                    }
                    if rec.stored() > EXACT_MOST {
                        return Err("too much changed to keep every pixel (over 12 GB)".to_string());
                    }
                    rec.push(&f.px, f.time)?;
                    let _ = free_tx.send(f.px);
                }
                rec.finish_exact(&out, end, &discard)?;
                Ok(missed2.load(Ordering::SeqCst))
            })
            .ok()?;
        if let Ok(mut s) = slot.lock() {
            *s = Some(job);
        }
        Some(Exact { tx: Some(tx), free, missed, made: 0 })
    }

    /// A buffer to fill; None when the copy can't keep up right now (that picture is left out of it).
    fn buffer(&mut self, len: usize) -> Option<Vec<u8>> {
        let b = match self.free.try_recv() {
            Ok(b) => Some(b),
            Err(_) if self.made < 8 => {
                self.made += 1;
                Some(vec![0u8; len])
            }
            Err(_) => None,
        };
        if b.is_none() && self.tx.is_some() {
            self.missed.fetch_add(1, Ordering::SeqCst);
        }
        b
    }

    fn send(&mut self, px: Vec<u8>, time: i64) {
        if let Some(tx) = &self.tx {
            match tx.try_send(Frame { px, time }) {
                Ok(()) => {}
                Err(std::sync::mpsc::TrySendError::Full(_)) => {
                    self.made = self.made.saturating_sub(1);
                    self.missed.fetch_add(1, Ordering::SeqCst);
                }
                // The copy gave up (no room): recording goes on without it.
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => self.tx = None,
            }
        }
    }

    fn end(&mut self, time: i64) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Frame { px: Vec::new(), time });
        }
    }
}

pub struct NativeRec {
    exact: ExactSlot,
    stop: Arc<AtomicBool>,
    /// Throw the recording away: no time is spent on finishing it.
    discard: Arc<AtomicBool>,
    pub clock: Arc<RecClock>,
    capture: Option<JoinHandle<()>>,
    encoder: Option<JoinHandle<Result<Written, String>>>,
    dropped: Arc<AtomicU64>,
    #[cfg(windows)]
    unchanged: Arc<AtomicU64>,
    /// Which encoder Windows picked, e.g. "NVIDIA H.264 Encoder MFT (graphics card)".
    pub encoder_name: String,
}

/// How many pictures an encoder wrote, why it stopped early when it did, and why some of the sound is missing.
type Written = (u64, Option<String>, Option<String>);

/// Writes the sound that has come. The pictures go on without a piece that fails, and the first reason is `lost`.
fn write_sound(writer: &mf::Writer, came: &Receiver<crate::sound::Chunk>, lost: &mut Option<String>) {
    for c in came.try_iter() {
        if let Err(e) = writer.write_audio(c.track, c.start, &c.samples) {
            lost.get_or_insert(e);
        }
    }
}

/// The end of a recording. One that broke off is still a recording up to there, when its file
/// could be closed.
fn written(result: Result<(), String>, closed: Result<Option<String>, String>, count: u64, lost: Option<String>) -> Result<Written, String> {
    match (result, closed) {
        (Ok(()), closed) => closed.map(|short| (count, short, lost)),
        (Err(why), Ok(_)) if count > 1 => Ok((count, Some(why), lost)),
        (Err(why), _) => Err(why),
    }
}

/// What a finished recording reports.
pub struct Done {
    pub frames: u64,
    /// Why it stopped before it was asked to.
    pub cut: Option<String>,
    /// Why some of its sound is missing.
    pub silent: Option<String>,
    pub dropped: u64,
    /// Moments nothing in the area changed: no picture taken, nothing encoded.
    #[cfg(windows)]
    pub unchanged: u64,
}

/// One that nobody finishes (its task broke off) doesn't go on filming: its file ends there.
impl Drop for NativeRec {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl NativeRec {
    /// Stop without finishing the file (it's thrown away).
    pub fn discard(self) {
        self.discard.store(true, Ordering::SeqCst);
        let exact = self.exact.clone();
        let _ = self.finish();
        let job = exact.lock().ok().and_then(|mut e| e.take());
        if let Some(j) = job {
            let _ = j.join();
        }
    }

    /// Where the exact copy's job will be (look after `finish`).
    pub fn exact_job(&self) -> ExactSlot {
        self.exact.clone()
    }

    /// The encoder has stopped by itself.
    pub fn ended(&self) -> bool {
        self.encoder.as_ref().is_some_and(|h| h.is_finished())
    }

    /// Stop and wait for the file to be finished.
    pub fn finish(mut self) -> Result<Done, String> {
        self.stop.store(true, Ordering::SeqCst);
        let broke = self.capture.take().is_some_and(|c| c.join().is_err());
        let (frames, mut cut, silent) = match self.encoder.take() {
            Some(h) => h.join().unwrap_or_else(|_| Err("the recorder stopped unexpectedly".into()))?,
            None => (0, None, None),
        };
        if broke {
            cut.get_or_insert_with(|| "the screen's pictures stopped unexpectedly".into());
        }
        Ok(Done {
            frames,
            cut,
            silent,
            dropped: self.dropped.load(Ordering::SeqCst),
            #[cfg(windows)]
            unchanged: self.unchanged.load(Ordering::SeqCst),
        })
    }
}

/// A frame on its way to the encoder: top-down B,G,R,X rows and its time (100 ns units).
pub(crate) struct Frame {
    pub px: Vec<u8>,
    pub time: i64,
}

/// Start recording `region` to an MP4 (or, with `gif`, straight to a GIF). Returns once the
/// encoder is ready, or with the reason it couldn't start.
#[cfg(windows)]
pub fn start(region: Rect, fps: u32, cursor: bool, game: bool, out: PathBuf, bitrate_kbps: u32, gif: bool) -> Result<NativeRec, String> {
    start_av(region, fps, cursor, game, out, bitrate_kbps, gif, crate::audio::AudioPlan::default())
}

/// Like `start`, with sound: the plan's sources become the MP4's sound tracks (GIFs have none).
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub fn start_av(region: Rect, fps: u32, cursor: bool, game: bool, out: PathBuf, bitrate_kbps: u32, gif: bool, audio: crate::audio::AudioPlan) -> Result<NativeRec, String> {
    start_with(region, fps, cursor, game, out, bitrate_kbps, gif, audio, Extras::default())
}

/// The part of a wanted region that's recorded: H.264 needs even sizes; GIF is limited to 65535.
pub fn recorded_area(region: Rect) -> Rect {
    Rect { x: region.x, y: region.y, w: (region.w / 2 * 2).clamp(2, 65_534), h: (region.h / 2 * 2).clamp(2, 65_534) }
}

/// Everything a recording can have.
#[allow(clippy::too_many_arguments)]
pub fn start_with(
    region: Rect,
    fps: u32,
    cursor: bool,
    game: bool,
    out: PathBuf,
    bitrate_kbps: u32,
    gif: bool,
    audio: crate::audio::AudioPlan,
    extras: Extras,
) -> Result<NativeRec, String> {
    let audio = if gif { crate::audio::AudioPlan::default() } else { audio };
    let fps = fps.clamp(1, 120);
    let area = recorded_area(region);
    let (w, h) = (area.w, area.h);
    // MP4: straight from the graphics card when it can; the processor path otherwise.
    #[cfg(windows)]
    if !gif && std::env::var_os("SHARECRAB_NO_DIRECT").is_none() {
        match start_direct(area, fps, cursor, game, out.clone(), bitrate_kbps, audio.clone(), extras.clone()) {
            // (H.264 from the card is better than H.265 the slow way, and a stuck encoder is waited for once.)
            Err(e) if e != NO_H265 => {}
            done => return done,
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    let discard = Arc::new(AtomicBool::new(false));
    let exact: ExactSlot = Default::default();
    let clock = Arc::new(RecClock::default());
    let dropped = Arc::new(AtomicU64::new(0));
    let unchanged = Arc::new(AtomicU64::new(0));
    let (frame_tx, frame_rx) = sync_channel::<Frame>(QUEUE);
    let (free_tx, free_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<String, String>>();

    #[cfg(target_os = "linux")]
    let round = 0.0;
    #[cfg(windows)]
    let round = extras.window.and_then(|w| crate::capture::corner_radius(w.hwnd as _)).unwrap_or(0.0);
    let (clock2, discard2, dither, exact_out, exact2, setup, stored) = (clock.clone(), discard.clone(), extras.gif_dither, extras.exact.clone(), exact.clone(), extras.setup(), extras.stored.clone());
    let encoder = std::thread::Builder::new()
        .name("recorder-encoder".into())
        .spawn(move || {
            crate::faults::part_of(crate::faults::Code::Record);
            if gif {
                encode_gif(&out, w as u32, h as u32, frame_rx, free_tx, ready_tx, dither, round, discard2, exact_out, exact2, stored)
            } else {
                encode_mp4(&out, w as u32, h as u32, fps, bitrate_kbps, setup, frame_rx, free_tx, ready_tx, audio, clock2, exact_out.and_then(|p| Exact::start(p, w as u32, h as u32, &exact2, discard2)))
            }
        })
        .map_err(|e| e.to_string())?;
    let encoder_name = match ready_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(name)) => name,
        Ok(Err(e)) => {
            let _ = encoder.join();
            return Err(e);
        }
        Err(_) => return Err("the video encoder didn't start".into()),
    };
    let (stop2, dropped2, unchanged2, clock2) = (stop.clone(), dropped.clone(), unchanged.clone(), clock.clone());
    let capture = std::thread::Builder::new()
        .name("recorder-capture".into())
        .spawn(move || {
            crate::faults::part_of(crate::faults::Code::Record);
            capture_loop(area, fps, cursor, game, stop2, dropped2, unchanged2, frame_tx, free_rx, clock2, extras)
        })
        .map_err(|e| e.to_string())?;
    Ok(NativeRec {
        exact,
        stop,
        discard,
        clock,
        capture: Some(capture),
        encoder: Some(encoder),
        dropped,
        #[cfg(windows)]
        unchanged,
        encoder_name,
    })
}

#[cfg(target_os = "linux")]
pub(crate) use crate::sys::{film::capture_loop, mf};

#[cfg(target_os = "linux")]
fn h265_works(_: Option<()>, _w: u32, _h: u32, _fps: u32, _kbps: u32) -> bool {
    mf::H265.name().is_some()
}

#[cfg(windows)]
pub(crate) mod mf {
    pub use crate::movie::*;
    use crate::gpu::cut;
    use crate::reading::Reader;
    pub use crate::soundtracks::every_sound;
    /// A picture as it was read, before `Stills::picture` makes pixels of it.
    pub struct Still(IMFSample, std::rc::Rc<Pictures>);
    use windows::core::{GUID, HSTRING};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    pub struct Session;

    impl Session {
        pub fn start() -> Result<Session, String> {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| format!("Windows video isn't available: {e}"))?;
            }
            Ok(Session)
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            unsafe {
                let _ = MFShutdown();
            }
        }
    }

    fn video_type(subtype: &GUID, w: u32, h: u32, fps: u32) -> windows::core::Result<IMFMediaType> {
        unsafe {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
            t.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
            // Say which colours the video means (BT.709, 16-235), so every player shows the same
            // ones instead of guessing.
            t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_CHROMA_SITING, MFVideoChromaSubsampling_MPEG2.0 as u32)?;
            Ok(t)
        }
    }

    pub struct Writer {
        writer: IMFSinkWriter,
        /// It was opened with `unhurried`: see `put`.
        paced: Option<std::cell::Cell<bool>>,
        keys: Option<std::cell::Cell<crate::keypictures::KeyPictures>>,
        stream: u32,
        w: u32,
        h: u32,
        /// Sound tracks (AAC), in the order of the recording's sources.
        audio: Vec<u32>,
        /// The kind of video, in words.
        name: &'static str,
        /// Turns pictures from memory into video pictures on the graphics card.
        feeder: Option<std::cell::RefCell<Feeder>>,
        /// The graphics card handed to Windows' video pipeline (kept alive with it).
        _gpu: Option<IMFDXGIDeviceManager>,
        _trim: Option<Trim>,
        /// `finish` was called: nothing is left to wait for.
        finished: bool,
    }

    /// How long letting go of a writer waits for its encoder.
    const LAST_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

    /// Every way out of a video that isn't `finish` (replay switched off, a fault) ends
    /// here. A writer released while its encoder still works is called into after it's gone, which
    /// ends the program (seen with NVIDIA's encoder), so it's finished first.
    impl Drop for Writer {
        fn drop(&mut self) {
            if self.finished {
                return;
            }
            struct Last(IMFSinkWriter);
            // (Media Foundation's objects are used from any thread of its apartment, which the
            // thread below joins.)
            unsafe impl Send for Last {}
            let last = Last(self.writer.clone());
            let (done, wait) = std::sync::mpsc::channel();
            // On a thread of its own, which holds the writer as long as a stuck driver takes: the
            // caller goes on, and nothing is released under the encoder.
            let spawned = std::thread::Builder::new().name("video-end".into()).spawn(move || {
                let last = last;
                let _session = Session::start();
                // (Fails when no picture was written: then there's nothing to wait for.)
                unsafe { _ = last.0.Finalize() };
                drop(last);
                let _ = done.send(());
            });
            if spawned.is_ok() {
                let _ = wait.recv_timeout(LAST_WAIT);
            }
        }
    }

    /// Give the graphics driver's spare memory back when this is dropped: after the last encoder it
    /// would keep some 250 MB until the program ends. (Keep it as a struct's last field: what used
    /// the device has to be gone by then.)
    pub struct Trim(pub windows::Win32::Graphics::Direct3D11::ID3D11Device);

    impl Drop for Trim {
        fn drop(&mut self) {
            use windows::core::Interface;
            if let Ok(d) = self.0.cast::<windows::Win32::Graphics::Dxgi::IDXGIDevice3>() {
                unsafe { d.Trim() };
            }
        }
    }

    /// Pictures from memory, converted on the graphics card.
    pub struct Feeder {
        painter: crate::gpu::Painter,
        picture: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
        pool: Vec<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
    }

    impl Feeder {
        fn new(device: &windows::Win32::Graphics::Direct3D11::ID3D11Device, w: u32, h: u32) -> Option<Feeder> {
            let painter = crate::gpu::Painter::new(device).ok()?;
            let picture = painter.picture_texture(w, h)?;
            let first = painter.video_texture(w, h)?;
            // Only if the card really can draw into video pictures.
            painter.to_video(&picture, &first, w, h).then(|| Feeder { painter, picture, pool: vec![first] })
        }

        fn video(&mut self, px: &[u8], w: u32, h: u32) -> Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D> {
            let free = self.pool.iter().position(|t| super::holders(t) == 1);
            let i = match free {
                Some(i) => i,
                None if self.pool.len() < super::GPU_POOL * 2 => {
                    self.pool.push(self.painter.video_texture(w, h)?);
                    self.pool.len() - 1
                }
                None => return None,
            };
            self.painter.upload(&self.picture, px, w);
            let t = self.pool[i].clone();
            self.painter.to_video(&self.picture, &t, w, h).then_some(t)
        }
    }

    /// Where a video is written.
    #[derive(Clone, Copy)]
    pub enum Target<'a> {
        File(&'a std::path::Path),
        /// An MP4 in parts (see replay.rs).
        Parts(&'a IMFByteStream),
    }

    /// How the encoder is set up.
    #[derive(Clone, Copy, Debug)]
    pub struct Setup {
        /// 66 = Baseline, 77 = Main, 100 = High (H.264).
        pub profile: u32,
        pub low_latency: bool,
        pub codec: Codec,
        /// For files made without hurry (the converter): the encoder's best settings.
        pub tuned: bool,
        /// The graphics card's encoder where there is one. False: only the one on the processor.
        pub card: bool,
        /// For a file asked for in H.264: easy pictures may take less than the bitrate, which is the limit for
        /// the others. (Also where H.265 takes over, on a very big screen.) Not for replay, whose memory is
        /// sized for a fixed one.
        ///
        /// Measured on six clips with NVIDIA's encoder: what moves on a desktop takes 13-27 % less, nothing
        /// takes more, and the worst picture stays as good. (Without the limit, short clips of films and
        /// games got up to 6 % larger.) So only that encoder does it: Windows' own on the processor makes
        /// films visibly worse with it, and the others weren't measured.
        pub saves: bool,
        /// A recording gets a key picture after a while at the latest (`keypictures`). Replay sets its own.
        pub keys: bool,
    }

    /// Sharecrab's own: Main profile. Measured on moving pictures, it beats Baseline (the encoder's
    /// default) by about 0.5 dB or 6-15 % of the size, and is as good as High.
    pub const OURS: Setup = Setup { profile: 77, low_latency: false, codec: Codec::H264, tuned: false, card: true, saves: false, keys: false };
    pub const RECORDING: Setup = Setup { saves: true, keys: true, ..OURS };
    /// ShareX 22.4's recorder (MediaFoundationWriter in ShareX.ScreenRecordingLib.dll): Main
    /// profile and low latency, through the same Windows encoder.
    pub const SHAREX: Setup = Setup { profile: 77, low_latency: true, codec: Codec::H264, tuned: false, card: true, saves: false, keys: false };

    /// The encoder's settings; SHARECRAB_ENC ("qvs=100,b=2,rc=3,q=70,gop=60") overrides them for
    /// measuring.
    ///
    /// A rate that varies freely makes a clip of a screen 30-40 % smaller at the same quality
    /// (measured on an NVIDIA card); a clip where everything moves stays the same. Fewer key
    /// pictures save more, but only the converter has them: a recording of a still screen gets two
    /// pictures a second, so its key pictures would be too far apart to cut at.
    ///
    /// No encoder stores pictures out of order (no B-pictures): with them Windows' writer gives
    /// wrong times to pictures that stay up unevenly long, as on a still screen. The encoder on the
    /// processor uses them unasked.
    fn encoder_params(setup: Setup, fps: u32, bitrate: u32) -> Option<IMFAttributes> {
        let spec = std::env::var("SHARECRAB_ENC").unwrap_or_else(|_| match (setup.codec, setup.tuned) {
            (Codec::H264 | Codec::Hevc, true) => format!("{TUNED},rc=2,gop={}", fps * 2),
            (Codec::Hevc, false) => "rc=2,b=0".into(),
            (_, true) => TUNED.into(),
            (Codec::H264, false) if setup.saves => format!("rc=1,max={bitrate},b=0"),
            (Codec::H264, false) => "b=0".into(),
            _ => String::new(),
        });
        // (For tests of videos whose pictures are stored out of order.)
        #[cfg(test)]
        let spec = if REORDER.get() { "b=2".to_string() } else { spec };
        if spec.is_empty() {
            return None;
        }
        unsafe {
            let mut a: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut a, 6).ok()?;
            let a = a?;
            for kv in spec.split(',').filter(|s| !s.is_empty()) {
                let Some((k, v)) = kv.split_once('=') else { continue };
                let Ok(v) = v.trim().parse::<u32>() else { continue };
                let key = match k.trim() {
                    "qvs" => CODECAPI_AVEncCommonQualityVsSpeed,
                    "b" => CODECAPI_AVEncMPVDefaultBPictureCount,
                    "rc" => CODECAPI_AVEncCommonRateControlMode,
                    "q" => CODECAPI_AVEncCommonQuality,
                    "gop" => CODECAPI_AVEncMPVGOPSize,
                    "max" => CODECAPI_AVEncCommonMaxBitRate,
                    "qp" => CODECAPI_AVEncVideoEncodeQP,
                    _ => continue,
                };
                if key == CODECAPI_AVEncVideoEncodeQP {
                    let _ = a.SetUINT64(&key, v as u64);
                } else {
                    let _ = a.SetUINT32(&key, v);
                }
            }
            Some(a)
        }
    }

    /// The converter's encoder settings: best quality for the time. (Two B-pictures were worth
    /// 0.05 dB, PARITY.md: not for wrong times. A quality-based rate, rc=3, was worse.)
    const TUNED: &str = "qvs=100,b=0";

    /// The best Windows Media Audio type the encoder offers for 48 kHz stereo.
    fn wma_type(rate: u32) -> Result<IMFMediaType, String> {
        use windows::core::Interface;
        unsafe {
            let list = MFTranscodeGetAudioOutputAvailableTypes(&MFAudioFormat_WMAudioV8, MFT_ENUM_FLAG_ALL.0 as u32, None).map_err(|e| format!("The Windows Media Audio encoder isn't available: {e}"))?;
            let mut best: Option<(u32, IMFMediaType)> = None;
            for i in 0..list.GetElementCount().unwrap_or(0) {
                let Some(t) = list.GetElement(i).ok().and_then(|u| u.cast::<IMFMediaType>().ok()) else { continue };
                let ok = t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) == Ok(rate) && t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) == Ok(2);
                let bytes = t.GetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND).unwrap_or(0);
                if ok && best.as_ref().is_none_or(|b| bytes > b.0) {
                    best = Some((bytes, t));
                }
            }
            best.map(|b| b.1).ok_or_else(|| "Windows Media Audio has no 48 kHz stereo setting here".into())
        }
    }

    /// The graphics card a device is on.
    pub fn adapter(device: &windows::Win32::Graphics::Direct3D11::ID3D11Device) -> Option<windows::Win32::Graphics::Dxgi::IDXGIAdapter> {
        use windows::core::Interface;
        unsafe { device.cast::<windows::Win32::Graphics::Dxgi::IDXGIDevice>().ok()?.GetAdapter().ok() }
    }

    pub fn adapter_id(card: &windows::Win32::Graphics::Dxgi::IDXGIAdapter) -> Option<(u32, i32)> {
        let luid = unsafe { card.GetDesc().ok()?.AdapterLuid };
        Some((luid.LowPart, luid.HighPart))
    }

    fn of_nvidia(device: &windows::Win32::Graphics::Direct3D11::ID3D11Device) -> bool {
        adapter(device).and_then(|a| unsafe { a.GetDesc().ok() }).is_some_and(|d| d.VendorId == 0x10DE)
    }

    /// What makes a video like this here, on this graphics card or else the usual one (as
    /// `encoder_name`): a short one is really made and opened again, because some encoders refuse only
    /// the first picture. None: nothing.
    pub fn makes(card: Option<windows::Win32::Graphics::Dxgi::IDXGIAdapter>, setup: Setup, w: u32, h: u32, fps: u32, kbps: u32) -> Option<String> {
        let out = std::env::temp_dir().join(format!("{}{}{}", TRIED.0, crate::naming::random_u64(), TRIED.1));
        let make = || -> Result<Option<String>, String> {
            let _s = Session::start()?;
            let frame = 10_000_000 / fps as i64;
            let wr = match card {
                // (A device of its own: a stuck encoder must not hold up the recording's.)
                Some(card) => {
                    let device = device_on(Some(&card)).ok_or("the graphics card can't be used")?;
                    let mgr = manager_for(&device)?;
                    Writer::with(Target::File(&out), w, h, fps, kbps, Some((device, mgr)), 0, setup)?
                }
                None => Writer::set_up(&out, w, h, fps, kbps, 0, setup)?,
            };
            let name = wr.encoder_name();
            for i in 0..3i64 {
                wr.write(&[90, (i * 60) as u8, 160, 255].repeat((w * h) as usize), i * frame, frame)?;
            }
            wr.finish()?;
            Ok(duration(&out).is_some_and(|d| d > frame).then_some(name))
        };
        let made = make().ok().flatten();
        let _ = std::fs::remove_file(&out);
        made
    }

    pub static H265: Maker = Maker::of(|| makes(None, Setup { codec: Codec::Hevc, tuned: true, ..OURS }, 640, 360, 30, 2000));
    pub static AV1: Maker = Maker::of(|| makes(None, Setup { codec: Codec::Av1, tuned: true, ..OURS }, 640, 360, 30, 2000));

    /// Where `transcode` puts pictures and sound (times in 100 ns).
    enum Sink {
        /// With how far each sound track is written (48 kHz frames).
        Windows(Writer, Vec<u64>),
        WebM { movie: rusty_webm::Movie<std::io::BufWriter<std::fs::File>>, w: usize, h: usize },
    }

    /// Why `transcode` stopped.
    enum Fault {
        /// Windows' writer, so perhaps the graphics card's encoder.
        Writer(String),
        Other(String),
    }

    impl<T: Into<String>> From<T> for Fault {
        fn from(why: T) -> Fault {
            Fault::Other(why.into())
        }
    }

    impl Sink {
        fn write(&mut self, px: &[u8], time: i64, duration: i64) -> Result<(), Fault> {
            match self {
                Sink::Windows(to, _) => to.write(px, time, duration).map_err(Fault::Writer),
                Sink::WebM { movie, w, h } => movie.picture(&crate::gpu::to_nv12(px, *w, *h), time.max(0) as u64 * 100).map_err(|e| e.to_string().into()),
            }
        }

        fn write_audio(&mut self, track: usize, start: u64, pcm: &[i16]) -> Result<(), Fault> {
            match self {
                // (Silence where the video has no sound: not every encoder keeps a hole.)
                Sink::Windows(to, ends) => {
                    let end = &mut ends[track];
                    while *end < start {
                        let n = (start - *end).min(crate::sound::RATE.into());
                        to.write_audio(track, *end, &vec![0; n as usize * 2]).map_err(Fault::Writer)?;
                        *end += n;
                    }
                    *end = (*end).max(start + pcm.len() as u64 / 2);
                    to.write_audio(track, start, pcm).map_err(Fault::Writer)
                }
                Sink::WebM { .. } if pcm.is_empty() => Ok(()),
                Sink::WebM { movie, .. } => movie.sound(start, pcm).map_err(|e| e.to_string().into()),
            }
        }

        fn encoder_name(&self) -> String {
            match self {
                Sink::Windows(to, _) => to.encoder_name(),
                Sink::WebM { .. } => "Sharecrab's own (VP9)".into(),
            }
        }

        fn finish(self, end: i64) -> Result<(), Fault> {
            match self {
                Sink::Windows(to, _) => to.finish().map_err(Fault::Writer),
                Sink::WebM { movie, .. } => movie.finish(end.max(0) as u64 * 100).and_then(|mut file| std::io::Write::flush(&mut file)).map_err(|e| e.to_string().into()),
            }
        }
    }

    /// Encode the part of a video from `start` to `end` (100 ns; end <= start = to the end) again
    /// as `kind`, at most `width` wide (0 = as it is), with its sound tracks (any rate or channels,
    /// made 48 kHz stereo) when `sound`: each on its own in an MP4, mixed to one in the kinds that
    /// players only take one of. Pictures are cut exactly at
    /// `start`, not at the key picture before it.
    #[allow(clippy::too_many_arguments)]
    pub fn transcode(from: &std::path::Path, to: &std::path::Path, kind: Kind, width: u32, start: i64, end: i64, sound: bool, edit: &Edit) -> Result<Transcoded, String> {
        // A graphics card makes only so many videos at once (NVIDIA's 12, of all programs together), and
        // refuses one more, mostly only at its first pictures. The processor's encoder then makes the file.
        let make = |card| transcode_on(card, from, to, kind, width, start, end, sound, edit);
        match make(true) {
            Err(Fault::Writer(why)) => make(false).map_err(|_| edit.look.goes_on().err().unwrap_or(why)),
            done => done.map_err(|(Fault::Writer(why) | Fault::Other(why))| why),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn transcode_on(card: bool, from: &std::path::Path, to: &std::path::Path, kind: Kind, width: u32, start: i64, end: i64, sound: bool, edit: &Edit) -> Result<Transcoded, Fault> {
        let e = |e: windows::core::Error| e.to_string();
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1).map_err(e)?;
            let attrs = attrs.ok_or("no attributes")?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1).map_err(e)?;
            let mut reader = Reader::open(from, &attrs).map_err(|x| format!("Couldn't open the video: {x}"))?;
            let vs = first_pictures(&reader, from)?;
            let native = reader.GetNativeMediaType(vs, 0).map_err(e)?;
            let rate = native.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(30u64 << 32 | 1);
            let fps = (((rate >> 32) as f64 / (rate & 0xFFFF_FFFF).max(1) as f64).round() as u32).clamp(1, 240);
            // (A picture that is kept for later also keeps what was true for it.)
            let mut pictures = std::rc::Rc::new(Pictures::ask(&mut reader, vs, true, crate::marks::of(from)).map_err(|x| format!("This video can't be read: {x}"))?);
            // (Smaller ones of a video that changes their size are made as large as the largest.)
            let all = crate::playback::largest(from, start as f64 / 1e7, end as f64 / 1e7, &edit.look)?.unwrap_or(pictures.size());
            let part = crate::videoedit::crop_pixels(edit.crop, all.0, all.1).unwrap_or((0, 0, all.0, all.1));
            let (.., w, h) = part;
            let parts = edit.saved(start, end);
            let mut audio = if sound { crate::soundtracks::Tracks::open(&reader, from) } else { Default::default() };
            // Even sizes (the encoders need them), never wider than asked.
            let (mut ow, mut oh) = if width > 0 && width < w { (width, ((h as u64 * width as u64) / w as u64) as u32) } else { (w, h) };
            ow = (ow & !1).max(2);
            oh = (oh & !1).max(2);
            let separate = matches!(kind, Kind::Windows(codec, _) if codec != Codec::Wmv);
            let tracks = if separate { audio.count() } else { audio.count().min(1) };
            let mut mix = (audio.count() > tracks).then(|| crate::sound::Mixer::new(audio.count()));
            let mut kbps = 0;
            let length = length_of(&reader, from).unwrap_or(0);
            let until = if end > start { end.min(length) } else { length };
            let long = if edit.parts.is_empty() { until - start } else { parts.iter().map(|p| p.1 - p.0).sum() }.max(0);
            let mut writer = match kind {
                Kind::Windows(codec, bpp) => {
                    kbps = ((ow as f64 * oh as f64 * fps as f64 * bpp / 1000.0).round() as u32).clamp(300, 200_000);
                    // (With 192 kbps of sound.)
                    crate::vidtools::has_room(from, to, long as f64 / length.max(1) as f64, Some((f64::from(kbps + 192 * tracks as u32) * long as f64 / 80_000.) as u64))?;
                    let setup = Setup { codec, tuned: true, card, ..OURS };
                    let to = if codec == Codec::Wmv { Writer::with(Target::File(to), ow, oh, fps, kbps, None, tracks, setup) } else { Writer::set_up(to, ow, oh, fps, kbps, tracks, setup) };
                    let to = to.map_err(Fault::Writer)?;
                    Sink::Windows(to, vec![0; tracks])
                }
                Kind::WebM(quality) => {
                    let file = std::io::BufWriter::new(std::fs::File::create(to).map_err(|e| e.to_string())?);
                    Sink::WebM { movie: rusty_webm::Movie::new(file, ow as usize, oh as usize, quality, tracks > 0).map_err(|e| e.to_string())?, w: ow as usize, h: oh as usize }
                }
            };
            let (late, _) = crate::mp4meta::starts_at(from);
            if start > 0 {
                reader.jump(start + late).map_err(e)?;
            }
            let frame = 10_000_000 / fps as i64;
            // Where what's saved begins, in the source and in its parts, once there is a picture. (Where sound comes
            // before it, it is shown from there on.)
            let mut base: Option<(i64, i64)> = None;
            let mut last = 0i64;
            let mut open = 1 + audio.count();
            let mut at = 0i64;
            let mut held: Option<(Vec<u8>, i64)> = None;
            // Sound that is read before the first picture is: a decoder can hold several back.
            let mut early: Vec<(u32, IMFSample, i64)> = Vec::new();
            // The sound tracks that ended, for the writer to know.
            let mut ended_now: Vec<usize> = Vec::new();
            let mut shown: Shown<(IMFSample, std::rc::Rc<Pictures>)> = Shown::new(&parts);
            while open > 0 {
                edit.look.goes_on()?;
                let Some((idx, flags, time, sample)) = next_sample(&mut reader, at)? else { break };
                at = at.max(time);
                let video = idx == vs;
                let time = time - if video { late } else { audio.late(idx) };
                let over = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
                let ended = over || (end > start && time >= end);
                if video && flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    let now = pictures.again(&reader, vs).map_err(e)?;
                    if (now.w, now.h) != (pictures.w, pictures.h) {
                        pictures = now.into();
                    }
                }
                if video {
                    // Pictures before the start (decoding begins at the key picture before it).
                    // (Where the first part begins with a picture from before it, its sound begins there too.)
                    if sample.is_some() && base.is_none() && time + EDGE < parts[0].0 {
                        base = Some((parts[0].0, 0));
                    }
                    let when = if over { i64::MAX } else { time };
                    let picture = sample.clone().filter(|_| !over).map(|s| (s, pictures.clone()));
                    for ((s, pictures), source, new) in shown.at(when, picture) {
                        let heard = || early.iter().map(|s| s.2).min().or_else(|| (sound && new > LATE).then(|| first_sound(from, start)).flatten());
                        let b = base.get_or_insert_with(|| crate::movie::begins(&parts, (source, new), heard())).1;
                        edit.look.saved(new - b, long - b);
                        let mut px = cut(crate::gpu::fit(pictures.bgrx(&s)?, pictures.size(), all)?, all.0, part);
                        px = crate::gpu::stretched(px, (w, h), (ow, oh))?;
                        // Each picture lasts until the next one. (Never back: some joined files start over.)
                        let mut t = 0;
                        if let Some((prev, pt)) = held.take() {
                            t = (new - b).max(pt + 1);
                            writer.write(&prev, pt, t - pt)?;
                        }
                        held = Some((px, t));
                        last = last.max(t.max(new - b) + s.GetSampleDuration().ok().filter(|stays| *stays > 0).unwrap_or(frame));
                    }
                }
                if !video && !ended && time + EDGE >= start {
                    early.extend(sample.map(|s| (idx, s, time)));
                }
                if ended {
                    reader.leave(idx);
                    open = open.saturating_sub(1);
                    ended_now.extend(audio.track(idx));
                }
                let Some((b, _)) = base else { continue };
                for (idx, s, time) in early.drain(..).filter(|s| s.2 >= b) {
                    let Some((track, first, out)) = audio.read(idx, &s, time - b)? else { continue };
                    let mut put = |start: u64, pcm: &[i16]| match &mut mix {
                        Some(mix) => mix.through(crate::sound::Chunk { track, start, samples: pcm.to_vec() }, |start, pcm| writer.write_audio(0, start, &pcm)),
                        None => writer.write_audio(track, start, pcm),
                    };
                    let until = first + out.len() as u64 / 2;
                    let sample = |t: i64| ((t.saturating_sub(b).max(0) as u128 * crate::sound::RATE as u128) / 10_000_000) as u64;
                    // Each part's place is counted from the source's times, so nothing drifts over many parts.
                    let mut before = 0u64;
                    for &(from, to, silent) in &parts {
                        let (lo, hi) = (sample(from), sample(to));
                        let (a, z) = (lo.clamp(first, until), hi.clamp(first, until));
                        if z > a {
                            let pcm = &out[(a - first) as usize * 2..(z - first) as usize * 2];
                            let loud = if silent >> track.min(31) & 1 == 1 { 0. } else { edit.volumes.get(track).copied().unwrap_or(1.) };
                            if loud == 1. {
                                put(before + (a - lo), pcm)?;
                            } else {
                                let pcm: Vec<i16> = pcm.iter().map(|&v| (v as f32 * loud).round() as i16).collect();
                                put(before + (a - lo), &pcm)?;
                            }
                        }
                        before = before.saturating_add(hi - lo);
                    }
                }
                // (Mixed sound ends with the last of its tracks.)
                if let Some(mut mix) = mix.take_if(|_| ended_now.len() == audio.count()) {
                    writer.write_audio(0, mix.at(), &mix.rest())?;
                    ended_now = vec![0];
                }
                if let (None, Sink::Windows(to, _)) = (&mix, &writer) {
                    ended_now.drain(..).try_for_each(|track| to.sound_ends(track)).map_err(Fault::Writer)?;
                }
            }
            last = edit.over(&parts, base.map_or(0, |b| b.1), last);
            let Some((prev, pt)) = held.take() else {
                drop(writer);
                let _ = std::fs::remove_file(to);
                return Err("no pictures in that part of the video".into());
            };
            writer.write(&prev, pt, (last - pt).max(EDGE))?;
            if let Some(mix) = &mut mix {
                let from = mix.at();
                writer.write_audio(0, from, &mix.rest())?;
            }
            let encoder = writer.encoder_name();
            writer.finish(last)?;
            // (VP9 goes by quality: its rate is known only now.)
            if let Kind::WebM(_) = kind {
                kbps = (std::fs::metadata(to).map_or(0, |m| m.len()) as f64 * 80_000.0 / last.max(1) as f64).round() as u32;
            }
            Ok(Transcoded { width: ow, height: oh, fps, kbps, length: last, sound: tracks > 0, encoder })
        }
    }

    /// The next sample of any stream: (stream, flags, time, sample). `seen` is how far it was read:
    /// some WebM files end in an error instead of an end, which is then taken as one (None).
    unsafe fn next_sample(reader: &mut Reader, seen: i64) -> Result<Option<(u32, u32, i64, Option<IMFSample>)>, String> {
        match reader.read(MF_SOURCE_READER_ANY_STREAM.0 as u32) {
            Ok((_, flags, ..)) if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 => Err("Windows couldn't read the video further.".into()),
            Ok(read) => Ok(Some(read)),
            Err(_) if ends_at(reader, seen) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Whether an error after `seen` is taken as the end of the file.
    unsafe fn ends_at(reader: &IMFSourceReader, seen: i64) -> bool {
        seen > 0 && reader_length(reader).is_none_or(|all| all <= 0 || seen + 5_000_000 >= all)
    }

    /// Whether Windows refuses to go to `time` because the file has no index: it can't even go to the
    /// beginning then. (It also refuses a time after the end.)
    pub(crate) unsafe fn cannot_jump(reader: &IMFSourceReader, time: i64) -> bool {
        reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &position(0)).is_err() && reader_length(reader).is_none_or(|all| all <= 0 || time < all)
    }

    /// Read a sound stream as floats (or 16-bit, when false) at whatever rate it has; the converter
    /// makes it 48 kHz stereo. None: there's no sound, or Windows can't read it.
    pub(crate) unsafe fn sound_reader(reader: &IMFSourceReader, au: u32) -> Option<(crate::sound::Converter, bool)> {
        reader.SetStreamSelection(au, true).ok()?;
        for (sub, float) in [(MFAudioFormat_Float, true), (MFAudioFormat_PCM, false)] {
            let Ok(t) = MFCreateMediaType() else { continue };
            let _ = t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
            let _ = t.SetGUID(&MF_MT_SUBTYPE, &sub);
            if !float {
                let _ = t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
            }
            if reader.SetCurrentMediaType(au, None, &t).is_ok() {
                if let Ok(c) = reader.GetCurrentMediaType(au) {
                    let bits = c.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE).unwrap_or(if float { 32 } else { 16 });
                    if (float && bits == 32) || (!float && bits == 16) {
                        let r = c.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(48_000);
                        let ch = c.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2) as usize;
                        let mask = c.GetUINT32(&MF_MT_AUDIO_CHANNEL_MASK).unwrap_or(0);
                        return Some((crate::sound::Converter::new(r, ch, mask), float));
                    }
                }
            }
        }
        let _ = reader.SetStreamSelection(au, false);
        None
    }

    pub(crate) unsafe fn sound_floats(s: &IMFSample, float: bool) -> Result<Vec<f32>, String> {
        let e = |e: windows::core::Error| e.to_string();
        let buf = s.ConvertToContiguousBuffer().map_err(e)?;
        let mut p: *mut u8 = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut p, None, Some(&mut len)).map_err(e)?;
        let bytes = std::slice::from_raw_parts(p, len as usize);
        let floats = if float {
            bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
        } else {
            bytes.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect()
        };
        let _ = buf.Unlock();
        Ok(floats)
    }

    /// Play a video with Windows' decoders, from `start` seconds, as `playback::play_for` does: on the
    /// graphics card when possible, without it otherwise. The pictures stay on `view`'s card when they can.
    pub fn play_for(view: &crate::playback::View, path: &std::path::Path, start: f64, mut emit: impl FnMut(f64, crate::playback::Output) -> bool) -> Result<(), String> {
        use crate::playback::Output;
        let _s = Session::start()?;
        // The last picture that was given, and where the sound ends that was.
        let (shown, heard) = (std::cell::Cell::new(None::<f64>), std::cell::Cell::new(None::<f64>));
        let mut emit = |t: f64, mut out: Output| {
            match &mut out {
                Output::Picture { .. } | Output::Card(_) => shown.set(Some(t)),
                Output::Sound(a) => heard.set(Some(t + a.long())),
                _ => {}
            }
            emit(t, out)
        };
        let mut outgrown = false;
        if let Some(mut frames) = view.card.as_ref().and_then(CardFrames::new) {
            let done = manager_for(&frames.device).and_then(|gpu| play_with(view, path, start, Some(&gpu), Some(&mut frames), &mut emit));
            if done.is_ok() || shown.get().is_some() {
                let device = frames.device.clone();
                drop(frames);
                if view.rests() {
                    drop(Trim(device));
                }
                if done != Ok(false) {
                    return done.map(|_| ());
                }
                outgrown = true;
            } else {
                crate::applog::line(&format!("Video not kept on the graphics card: {}", done.unwrap_err()));
            }
        }
        if let Some((device, gpu)) = if outgrown { None } else { gpu_manager() } {
            let done = play_with(view, path, start, Some(&gpu), None, &mut emit);
            if done.is_ok() || shown.get().is_some() {
                drop(gpu);
                if view.rests() {
                    drop(Trim(device));
                }
                if done != Ok(false) {
                    return done.map(|_| ());
                }
            }
        }
        // Without the card it goes on after what was given already. It begins a little before the end of that,
        // since a block of sound is only taken whole, and leaves out what's known. (Sound can end long before the
        // pictures.)
        let (last, heard) = (shown.get(), heard.get());
        let from = last.map_or(start, |t| heard.map_or(t - 1., |h| h.clamp(t - 1., t)) - 0.2).max(start);
        play_with(view, path, from, None, None, &mut |mut t, mut out| {
            match (&mut out, last, heard) {
                (Output::Picture { .. }, Some(last), _) if t < last + 0.002 => return true,
                (Output::SilentTrack, Some(_), _) => return true,
                (Output::Sound(a), _, Some(heard)) if t < heard => {
                    let known = ((heard - t) * f64::from(a.rate)).round() as usize * usize::from(a.channels);
                    a.samples.drain(..known.min(a.samples.len()));
                    if a.samples.is_empty() {
                        return true;
                    }
                    t = heard;
                }
                _ => {}
            }
            emit(t, out)
        })
        .map(|_| ())
    }

    /// Pictures on their way to the window, on the graphics card that draws it.
    struct CardFrames {
        device: crate::playback::Card,
        /// With who shows it: once nobody does, the next picture goes there.
        used: Vec<(windows::Win32::Graphics::Direct3D11::ID3D11Texture2D, std::sync::Weak<gpui::D3D11Surface>)>,
        /// The colour standard that the file says, see `Marks`.
        said: Option<u8>,
    }

    impl CardFrames {
        /// `None` when shaders can't read decoded pictures on this card. The window draws with the
        /// device meanwhile, so it must have `ID3D11Multithread` protection.
        fn new(device: &crate::playback::Card) -> Option<CardFrames> {
            use windows::Win32::Graphics::Direct3D11::*;
            use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
            let need = (D3D11_FORMAT_SUPPORT_TEXTURE2D.0 | D3D11_FORMAT_SUPPORT_SHADER_SAMPLE.0 | D3D11_FORMAT_SUPPORT_DECODER_OUTPUT.0) as u32;
            unsafe { device.CheckFormatSupport(DXGI_FORMAT_NV12) }.ok().filter(|has| has & need == need)?;
            Some(CardFrames { device: device.clone(), used: Vec::new(), said: None })
        }

        /// Ask for pictures as they were decoded.
        unsafe fn ask(&mut self, reader: &Reader, stream: u32, said: Option<u8>) -> Result<Pictures, String> {
            self.said = said;
            let e = |e: windows::core::Error| e.to_string();
            let stored = reader.GetNativeMediaType(stream, 0).map_err(e)?;
            // Windows' converter deinterlaces; the decoder alone doesn't, and doesn't say it either.
            let kind = stored.GetGUID(&MF_MT_SUBTYPE).map_err(e)?;
            let whole = if [MFVideoFormat_H264, MFVideoFormat_H264_ES].contains(&kind) {
                h264_header(&stored).is_some_and(|i| !i.interlaced)
            } else {
                [MFVideoFormat_HEVC, MFVideoFormat_HEVC_ES, MFVideoFormat_VP80, MFVideoFormat_VP90, MFVideoFormat_AV1].contains(&kind)
            };
            if !whole {
                return Err("it may be interlaced".into());
            }
            let want = MFCreateMediaType().map_err(e)?;
            want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(e)?;
            want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).map_err(e)?;
            reader.SetCurrentMediaType(stream, None, &want).map_err(e)?;
            every_picture(reader, stream);
            self.given(reader, stream)
        }

        /// What the pictures are like, asked again when that changes: some of it Windows only knows
        /// from the first picture.
        unsafe fn given(&mut self, reader: &Reader, stream: u32) -> Result<Pictures, String> {
            let e = |e: windows::core::Error| e.to_string();
            let stored = reader.GetNativeMediaType(stream, 0).map_err(e)?;
            let cur = reader.GetCurrentMediaType(stream).map_err(e)?;
            let hdr = [MFVideoTransFunc_2084, MFVideoTransFunc_HLG].map(|f| f.0 as u32);
            if [&stored, &cur].iter().any(|t| t.GetUINT32(&MF_MT_TRANSFER_FUNCTION).is_ok_and(|f| hdr.contains(&f))) {
                return Err("it's HDR".into());
            }
            let full = cur.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE) == Ok(MFNominalRange_0_255.0 as u32);
            let pictures = Pictures::given(reader, stream, Way { own: None, turn: 0, shape: (1, 1), card: false }).map_err(e)?;
            let colours = crate::gpu::Yuv::new(stored_matrix(reader, stream, self.said).unwrap_or(2), full, pictures.h).matrix();
            Ok(Pictures { colours, ..pictures })
        }

        /// The decoder needs its texture back, so the picture gets one of its own.
        unsafe fn copy(&mut self, sample: &IMFSample, pictures: &Pictures) -> windows::core::Result<std::sync::Arc<gpui::D3D11Surface>> {
            use windows::core::Interface;
            use windows::Win32::Graphics::Direct3D11::*;
            let buf: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut from: Option<ID3D11Texture2D> = None;
            buf.GetResource(&ID3D11Texture2D::IID, &mut from as *mut _ as *mut *mut std::ffi::c_void)?;
            let from = from.ok_or(MF_E_INVALIDMEDIATYPE)?;
            let mut like = D3D11_TEXTURE2D_DESC::default();
            from.GetDesc(&mut like);
            let same = |t: &ID3D11Texture2D| {
                let mut d = D3D11_TEXTURE2D_DESC::default();
                t.GetDesc(&mut d);
                (d.Width, d.Height) == (like.Width, like.Height)
            };
            self.used.retain(|(t, _)| same(t));
            let free = self.used.iter().position(|(_, by)| by.strong_count() == 0);
            let at = match free {
                Some(at) => at,
                None => {
                    let desc = D3D11_TEXTURE2D_DESC { MipLevels: 1, ArraySize: 1, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, CPUAccessFlags: 0, MiscFlags: 0, ..like };
                    let mut made = None;
                    self.device.CreateTexture2D(&desc, None, Some(&mut made))?;
                    self.used.push((made.ok_or(MF_E_INVALIDMEDIATYPE)?, Default::default()));
                    self.used.len() - 1
                }
            };
            let to = self.used[at].0.clone();
            self.device.GetImmediateContext()?.CopySubresourceRegion(&to, 0, 0, 0, 0, &from, buf.GetSubresourceIndex()?, None);
            let (x, y, w, h) = pictures.area;
            let area = gpui::Bounds::new(gpui::point((x as i32).into(), (y as i32).into()), gpui::size((w as i32).into(), (h as i32).into()));
            let made = std::sync::Arc::new(gpui::D3D11Surface::new(to, area, pictures.colours));
            self.used[at].1 = std::sync::Arc::downgrade(&made);
            Ok(made)
        }
    }

    /// `play` as it is on a PC without a usable graphics card.
    #[cfg(test)]
    pub fn play_soft(path: &std::path::Path, mut emit: impl FnMut(f64, crate::playback::Output) -> bool) -> Result<(), String> {
        play_with(&Default::default(), path, 0., None, None, &mut emit).map(|_| ())
    }

    /// Gives whether it's done: the graphics card can't go on in some videos, see `Reader::outgrown`.
    fn play_with(view: &crate::playback::View, path: &std::path::Path, start: f64, gpu: Option<&IMFDXGIDeviceManager>, mut card: Option<&mut CardFrames>, emit: &mut dyn FnMut(f64, crate::playback::Output) -> bool) -> Result<bool, String> {
        use crate::playback::Output;
        let e = |e: windows::core::Error| e.to_string();
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 3).map_err(e)?;
            let attrs = attrs.ok_or("no attributes")?;
            if let Some(gpu) = gpu {
                attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, gpu).map_err(e)?;
                attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1).map_err(e)?;
                attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).map_err(e)?;
            } else {
                attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1).map_err(e)?;
            }
            let mut reader = Reader::open(path, &attrs).map_err(|_| "Windows can't read this kind of video.")?;
            let vs = first_pictures(&reader, path).map_err(|_| "There is no picture in this file.")?;
            let marks = crate::marks::of(path);
            // (A picture that is kept for later also keeps what was true for it.)
            let mut pictures = std::rc::Rc::new(match &mut card {
                Some(_) if marks.turn > 0 => return Err("it's turned".into()),
                Some(_) if pixel_shape(&reader, vs, &marks) != (1, 1) => return Err("its pixels aren't square".into()),
                Some(card) => card.ask(&reader, vs, marks.matrix)?,
                None => Pictures::ask(&mut reader, vs, gpu.is_none(), marks).map_err(|_| "Windows has no decoder for this video.")?,
            });
            let picture = |card: &mut Option<&mut CardFrames>, pictures: &Pictures, s: &IMFSample| -> Result<Output, String> {
                Ok(match card {
                    Some(card) => Output::Card(card.copy(s, pictures).map_err(|e| e.to_string())?),
                    None => {
                        let (width, height) = pictures.size();
                        Output::Picture { width, height, bgra: pictures.bgrx(s)?, whole: pictures.whole_size() }
                    }
                })
            };
            // The graphics card makes them the size they're shown at, so less is copied back from it.
            let mut shrinks = gpu.is_some() && card.is_none();
            // Another size on the way costs a picture or two, so not while the window is still changing.
            let mut wanted = (None, std::time::Instant::now());
            let au = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            let has_sound = reader.GetNativeMediaType(au, 0).is_ok();
            let mut audio = crate::soundtracks::Tracks::open(&reader, path);
            if has_sound && audio.count() == 0 && !emit(start, Output::SilentTrack) {
                return Ok(true);
            }
            // All tracks are heard, as one.
            let mut mix: Option<crate::sound::Mixer> = None;
            let (late, _) = crate::mp4meta::starts_at(path);
            if start > 0. {
                // (A file that can't jump is read from its beginning up to there.)
                let _ = reader.jump((start * 1e7) as i64 + late);
            }
            let (mut sounds, times) = (crate::playback::Waiting::default(), crate::playback::Times::of(path));
            let mut sounding = audio.count();
            let mut open = 1 + sounding;
            let (mut shown, mut tried) = (false, false);
            // The last picture before `start`: the one to show when no other comes after it.
            let mut before = None;
            // Pictures that are late already aren't fetched, but never more than three in a row. The
            // last one is, since a video ends on it.
            let (mut skipped, mut last) = (0, None);
            let mut seen = 0i64;
            let mut changed = false;
            // Windows gives a picture as soon as it is decoded. After one that stays for long, that is before the
            // sound that is heard meanwhile: it waits here until that has come, up to `heard`. (Not many: they are
            // the decoder's.)
            const NEAR: f64 = 1.;
            const MOST_AHEAD: usize = 3;
            let (mut ahead, mut heard) = (std::collections::VecDeque::<(f64, IMFSample, std::rc::Rc<Pictures>)>::new(), if sounding > 0 { start } else { f64::MAX });
            loop {
                let done = open == 0;
                while ahead.front().is_some_and(|(t, ..)| done || *t <= heard + NEAR) || ahead.len() > MOST_AHEAD {
                    let Some((t, s, pictures)) = ahead.pop_front() else { break };
                    sounds.picture(t);
                    let skips = skipped < 3 && view.is_late(t);
                    // Before its sound is given: when it can't be made, another way starts over.
                    let out = if skips { None } else { Some(picture(&mut card, &pictures, &s)?) };
                    while let Some((at, block)) = if shown || out.is_some() { sounds.with(t) } else { None } {
                        if !emit(at, Output::Sound(block)) {
                            return Ok(true);
                        }
                    }
                    let Some(out) = out else {
                        skipped += 1;
                        last = Some((t, (s, pictures)));
                        continue;
                    };
                    (skipped, last, shown) = (0, None, true);
                    if !emit(t, out) {
                        return Ok(true);
                    }
                }
                if done {
                    break;
                }
                // (The picture that said it was made in the old size, and it costs one or two as well.)
                let resized = if std::mem::take(&mut changed) && gpu.is_some() && card.is_none() { pictures.resized(&reader, vs) } else { None };
                let grown = resized.is_some();
                pictures = resized.map_or(pictures, Into::into);
                let want = view.room.smaller(pictures.whole_size());
                if want != wanted.0 {
                    wanted = (want, std::time::Instant::now());
                }
                if grown || shrinks && want != pictures.want && (!shown || wanted.1.elapsed().as_millis() > 200) {
                    let fits = pictures.fitted(&reader, vs, want.filter(|_| shrinks)).or_else(|_| {
                        shrinks = false;
                        pictures.fitted(&reader, vs, None)
                    });
                    // (Better a new size that isn't sharp than an end.)
                    pictures = if grown { fits.or_else(|_| pictures.again(&reader, vs)) } else { fits }.map_err(e)?.into();
                }
                let read = next_sample(&mut reader, seen);
                if reader.outgrown.is_some() {
                    return Ok(false);
                }
                let Some((idx, flags, time, sample)) = read? else {
                    open = 0;
                    continue;
                };
                seen = seen.max(time);
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    let _ = reader.SetStreamSelection(idx, false);
                    open -= 1;
                    sounding -= usize::from(idx != vs);
                    if sounding == 0 {
                        heard = f64::MAX;
                    }
                    continue;
                }
                if idx == vs && flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    pictures = match &mut card {
                        Some(card) => card.given(&reader, vs)?,
                        None => pictures.again(&reader, vs).map_err(e)?,
                    }.into();
                    changed = true;
                }
                let Some(s) = sample else { continue };
                let time = time - if idx == vs { late } else { audio.late(idx) };
                let t = time as f64 / 1e7;
                if idx == vs {
                    // (Times are rounded: a picture within 1 ms of the start counts as on it.)
                    if t + 0.001 < start {
                        sounds.picture(t);
                        before = Some((s, pictures.clone()));
                        if !emit(t, Output::Progress) {
                            return Ok(true);
                        }
                        continue;
                    }
                    if !shown && card.is_some() && s.GetUINT32(&MFSampleExtension_Interlaced) == Ok(1) {
                        return Err("it's interlaced".into());
                    }
                    // (The picture that is on the screen at the start comes first, before all sound.)
                    if let Some((s, pictures)) = before.take_if(|_| !shown && t > start + 0.001) {
                        shown = true;
                        if !emit(start, picture(&mut card, &pictures, &s)?) {
                            return Ok(true);
                        }
                    }
                    ahead.push_back((t, s, pictures.clone()));
                } else if t >= start {
                    heard = heard.max(t);
                    sounds.ahead = ahead.front().map(|p| p.0);
                    if sounds.is_alone(&times) {
                        // (The picture that stays meanwhile comes first.)
                        let stays = last.take().or(if shown { None } else { before.take().map(|p| (start, p)) });
                        if let Some((t, (s, pictures))) = stays {
                            (skipped, shown) = (0, true);
                            if !emit(t, picture(&mut card, &pictures, &s)?) {
                                return Ok(true);
                            }
                        }
                        // (When pictures can't be made, another way starts over: that shows before any sound is given.)
                        if let Some((_, s, pictures)) = ahead.front().filter(|_| !shown && !tried) {
                            picture(&mut card, pictures, s)?;
                            tried = true;
                        }
                        while let Some((at, block)) = sounds.alone(&times) {
                            if !emit(at, Output::Sound(block)) {
                                return Ok(true);
                            }
                        }
                    }
                    if let Some((track, first, mut samples)) = audio.read(idx, &s, time)? {
                        if let Some(levels) = &view.levels {
                            let loud = levels.lock().unwrap_or_else(|e| e.into_inner()).gain(track, t);
                            if loud != 1. {
                                samples.iter_mut().for_each(|v| *v = (*v as f32 * loud).round() as i16);
                            }
                        }
                        let mix = mix.get_or_insert_with(|| crate::sound::Mixer::starting(audio.count(), first));
                        let now = first + samples.len() as u64 / 2;
                        // (Nothing is played before the next sound's time.)
                        if mix.far_from(first) {
                            mixed(mix, u64::MAX).into_iter().for_each(|(at, block)| sounds.add(at, block));
                            *mix = crate::sound::Mixer::starting(audio.count(), first);
                        }
                        mix.add(crate::sound::Chunk { track, start: first, samples });
                        mixed(mix, now).into_iter().for_each(|(at, block)| sounds.add(at, block));
                    }
                }
            }
            if !shown && last.is_none() {
                last = Some((start, before.ok_or("Past the end of the video")?));
            }
            if let Some((t, (s, pictures))) = last {
                if !emit(t, picture(&mut card, &pictures, &s)?) {
                    return Ok(true);
                }
            }
            let rest = mix.as_mut().and_then(|mix| mixed(mix, u64::MAX));
            for (at, block) in sounds.chain(rest) {
                if !emit(at, Output::Sound(block)) {
                    break;
                }
            }
            Ok(true)
        }
    }

    /// What's complete of the mixed sound at frame `now` (at the end: all that's left), with its time.
    fn mixed(mix: &mut crate::sound::Mixer, now: u64) -> Option<(f64, crate::playback::Audio)> {
        let at = mix.at() as f64 / crate::sound::RATE as f64;
        let samples = if now == u64::MAX { mix.rest() } else { mix.take(now) };
        (!samples.is_empty()).then(|| (at, crate::playback::Audio { samples, channels: 2, rate: crate::sound::RATE }))
    }

    /// Reads only the first picture track of the file at `path`: the one that its marks and its start are
    /// taken from. Gives its stream.
    unsafe fn first_pictures(reader: &IMFSourceReader, path: &std::path::Path) -> Result<u32, String> {
        let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
        let first = crate::soundtracks::in_file_order(reader, path, MFMediaType_Video).first().copied();
        first.filter(|&s| reader.SetStreamSelection(s, true).is_ok()).ok_or("no picture found in that file".into())
    }

    /// The decoder works on one picture at a time from now on. For a 4K video it then holds 30 to 70 MB less,
    /// and jumps take 0.05 to 0.1 s less. (Reading on is slower.) The pictures stay the same, and
    /// in their order: checked for H.264 with pictures stored out of order, so only that does it.
    unsafe fn picture_by_picture(reader: &IMFSourceReader, stream: u32) {
        use windows::core::Interface;
        let Ok(reader) = reader.cast::<IMFSourceReaderEx>() else { return };
        let (mut kind, mut decoder) = (GUID::zeroed(), None);
        if reader.GetTransformForStream(stream, 0, Some(&mut kind), &mut decoder).is_ok() && kind == MFT_CATEGORY_VIDEO_DECODER {
            // (Not every maker's decoder knows it.)
            let _ = decoder.and_then(|d| d.GetAttributes().ok()).map(|a| a.SetUINT32(&CODECAPI_AVLowLatencyMode, 1));
        }
    }

    /// A graphics-card device for the video pipeline, so Windows converts the frames' colours
    /// (RGB to the encoder's NV12) on the graphics card instead of the processor.
    pub fn gpu_manager() -> Option<(windows::Win32::Graphics::Direct3D11::ID3D11Device, IMFDXGIDeviceManager)> {
        let device = shared_device()?;
        let mgr = manager_for(&device).ok()?;
        Some((device, mgr))
    }

    /// A graphics-card device that several threads can use.
    pub fn shared_device() -> Option<windows::Win32::Graphics::Direct3D11::ID3D11Device> {
        device_on(None)
    }

    /// The same on this graphics card.
    fn device_on(card: Option<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>) -> Option<windows::Win32::Graphics::Direct3D11::ID3D11Device> {
        use windows::core::Interface;
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN};
        use windows::Win32::Graphics::Direct3D11::*;
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            let kind = if card.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
            D3D11CreateDevice(card, kind, HMODULE::default(), D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None).ok()?;
            let device = device?;
            // The pipeline uses the device from several threads.
            if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }
            Some(device)
        }
    }

    /// Windows' video pipeline gets this graphics-card device to work with.
    pub fn manager_for(device: &windows::Win32::Graphics::Direct3D11::ID3D11Device) -> Result<IMFDXGIDeviceManager, String> {
        unsafe {
            let mut token = 0u32;
            let mut mgr: Option<IMFDXGIDeviceManager> = None;
            MFCreateDXGIDeviceManager(&mut token, &mut mgr).map_err(|e| e.to_string())?;
            let mgr = mgr.ok_or("no device manager")?;
            mgr.ResetDevice(device, token).map_err(|e| e.to_string())?;
            Ok(mgr)
        }
    }

    /// A frame that stays on the graphics card: the texture itself goes to the encoder.
    pub fn texture_sample(tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D, time: i64) -> Result<IMFSample, String> {
        use windows::core::Interface;
        unsafe {
            let buf = MFCreateDXGISurfaceBuffer(&windows::Win32::Graphics::Direct3D11::ID3D11Texture2D::IID, tex, 0, false).map_err(|e| e.to_string())?;
            if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                if let Ok(len) = b2.GetContiguousLength() {
                    let _ = buf.SetCurrentLength(len);
                }
            }
            let s = MFCreateSample().map_err(|e| e.to_string())?;
            s.AddBuffer(&buf).map_err(|e| e.to_string())?;
            s.SetSampleTime(time).map_err(|e| e.to_string())?;
            Ok(s)
        }
    }

    unsafe fn buffer(from: *const u8, len: usize) -> windows::core::Result<IMFMediaBuffer> {
        let buf = MFCreateMemoryBuffer(len as u32)?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        buf.Lock(&mut ptr, None, None)?;
        std::ptr::copy_nonoverlapping(from, ptr, len);
        buf.Unlock()?;
        buf.SetCurrentLength(len as u32)?;
        Ok(buf)
    }

    /// Interleaved 48 kHz stereo 16-bit samples starting at frame `start`.
    unsafe fn sound_sample(start: u64, samples: &[i16]) -> windows::core::Result<IMFSample> {
        let rate = crate::sound::RATE as u64;
        let s = MFCreateSample()?;
        s.AddBuffer(&buffer(samples.as_ptr() as *const u8, samples.len() * 2)?)?;
        s.SetSampleTime((start * 10_000_000 / rate) as i64)?;
        s.SetSampleDuration((samples.len() as u64 / 2 * 10_000_000 / rate) as i64)?;
        Ok(s)
    }

    /// A sound track: AAC at 192 kbps (or the best WMA) from 48 kHz stereo 16-bit.
    unsafe fn add_sound(writer: &IMFSinkWriter, codec: Codec) -> Result<u32, String> {
        let rate = crate::sound::RATE;
        let a = |sub: &GUID, avg: u32| -> windows::core::Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, sub)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, avg)?;
            Ok(t)
        };
        let out = if codec == Codec::Wmv { wma_type(rate)? } else { a(&MFAudioFormat_AAC, 24_000).map_err(|e| e.to_string())? };
        let idx = writer.AddStream(&out).map_err(|e| format!("The sound encoder isn't available: {e}"))?;
        let input = a(&MFAudioFormat_PCM, rate * 4).map_err(|e| e.to_string())?;
        input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4).map_err(|e| e.to_string())?;
        input.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1).map_err(|e| e.to_string())?;
        writer.SetInputMediaType(idx, &input, None).map_err(|e| format!("The sound encoder doesn't accept the sound: {e}"))?;
        Ok(idx)
    }

    /// For a file that is made as fast as it goes. Windows' writer lets a track that is far ahead of another wait
    /// until that one comes after it. When a video's pictures end before its sound, that is for good. So it
    /// lets none wait, and `put` keeps what is on its way small.
    unsafe fn unhurried(attrs: &IMFAttributes) -> windows::core::Result<()> {
        attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)
    }

    /// Gives an `unhurried` writer its next sample, once there is room for it. `stuck`: waiting made none.
    unsafe fn put(writer: &IMFSinkWriter, stuck: &std::cell::Cell<bool>, stream: u32, sample: &IMFSample) -> windows::core::Result<()> {
        const MOST: u32 = 64 << 20;
        let on_its_way = || {
            let mut now = MF_SINK_WRITER_STATISTICS { cb: std::mem::size_of::<MF_SINK_WRITER_STATISTICS>() as u32, ..Default::default() };
            writer.GetStatistics(MF_SINK_WRITER_ALL_STREAMS.0 as u32, &mut now).map_or((0, 0), |()| (now.dwByteCountQueued, now.qwByteCountProcessed))
        };
        let (mut was, mut since) = (on_its_way(), std::time::Instant::now());
        // (What waits for another track's next sample gets no smaller by waiting.)
        stuck.set(stuck.get() && was.0 > MOST);
        while was.0 > MOST && !stuck.get() {
            std::thread::sleep(std::time::Duration::from_millis(2));
            stuck.set(since.elapsed().as_secs() >= 2);
            let now = on_its_way();
            if now != was {
                (was, since) = (now, std::time::Instant::now());
            }
        }
        writer.WriteSample(stream, sample)
    }

    /// `Writer::encoder_name`, for a writer that isn't ready yet. `kind`: such as "H.264".
    unsafe fn encoder_of(writer: &IMFSinkWriter, stream: u32, kind: &str) -> String {
        let Ok(ex) = windows::core::Interface::cast::<IMFSinkWriterEx>(writer) else {
            return format!("Windows {kind} encoder");
        };
        for i in 0..8u32 {
            let mut cat = GUID::zeroed();
            let mut t: Option<IMFTransform> = None;
            if ex.GetTransformForStream(stream, i, Some(&mut cat), &mut t).is_err() {
                break;
            }
            if cat != MFT_CATEGORY_VIDEO_ENCODER {
                continue;
            }
            let Some(attrs) = t.and_then(|t| t.GetAttributes().ok()) else { continue };
            let mut p = windows::core::PWSTR::null();
            let mut n = 0u32;
            let name = if attrs.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut n).is_ok() {
                let s = p.to_string().unwrap_or_default();
                windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
                s
            } else {
                format!("{kind} encoder")
            };
            let hardware = attrs.GetStringLength(&MFT_ENUM_HARDWARE_URL_Attribute).is_ok();
            return format!("{name} ({})", if hardware { "graphics card" } else { "software" });
        }
        format!("Windows {kind} encoder")
    }

    impl Writer {
        unsafe fn put(&self, stream: u32, sample: &IMFSample) -> windows::core::Result<()> {
            if let Some(kept) = self.keys.as_ref().filter(|_| stream == self.stream) {
                let mut keys = kept.get();
                if keys.wants(sample.GetSampleTime()?) {
                    self.key_picture();
                }
                kept.set(keys);
            }
            match &self.paced {
                Some(stuck) => put(&self.writer, stuck, stream, sample),
                None => self.writer.WriteSample(stream, sample),
            }
        }

        /// No more sound comes in `track`: the pictures after it don't wait for any.
        pub fn sound_ends(&self, track: usize) -> Result<(), String> {
            self.audio.get(track).map_or(Ok(()), |&stream| unsafe { self.writer.NotifyEndOfSegment(stream) }).map_err(|e| e.to_string())
        }

        /// `audio`: how many sound tracks the file gets.
        pub fn new(path: &std::path::Path, w: u32, h: u32, fps: u32, bitrate_kbps: u32, audio: usize) -> Result<Writer, String> {
            Self::set_up(path, w, h, fps, bitrate_kbps, audio, OURS)
        }

        /// Like `new`, with a chosen encoder set-up (the comparison reproduces ShareX's).
        pub fn set_up(path: &std::path::Path, w: u32, h: u32, fps: u32, bitrate_kbps: u32, audio: usize, setup: Setup) -> Result<Writer, String> {
            // With the graphics card doing the colour conversion when possible; without it otherwise.
            if let Some(gpu) = gpu_manager().filter(|_| setup.card) {
                if let Ok(wr) = Self::with(Target::File(path), w, h, fps, bitrate_kbps, Some(gpu), audio, setup) {
                    return Ok(wr);
                }
            }
            Self::with(Target::File(path), w, h, fps, bitrate_kbps, None, audio, setup)
        }

        /// Frames will come as graphics-card textures of `device`.
        #[allow(clippy::too_many_arguments)]
        pub fn with_device(
            to: Target,
            w: u32,
            h: u32,
            fps: u32,
            bitrate_kbps: u32,
            device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
            mgr: IMFDXGIDeviceManager,
            audio: usize,
        ) -> Result<Writer, String> {
            Self::with(to, w, h, fps, bitrate_kbps, Some((device, mgr)), audio, OURS)
        }

        /// A piece of sound track `track`: interleaved 48 kHz stereo 16-bit samples starting at
        /// frame `start` of the recording.
        pub fn write_audio(&self, track: usize, start: u64, samples: &[i16]) -> Result<(), String> {
            let Some(&stream) = self.audio.get(track) else { return Ok(()) };
            if samples.is_empty() {
                return Ok(());
            }
            unsafe { sound_sample(start, samples).and_then(|s| self.put(stream, &s)).map_err(|e| e.to_string()) }
        }

        pub fn write_sample(&self, sample: &IMFSample, duration: i64) -> Result<(), String> {
            unsafe {
                sample.SetSampleDuration(duration).map_err(|e| e.to_string())?;
                self.put(self.stream, sample).map_err(|e| e.to_string())
            }
        }

        /// Frames come from memory, or as graphics-card textures of `gpu`'s device.
        #[allow(clippy::too_many_arguments)]
        pub fn with(
            to: Target,
            w: u32,
            h: u32,
            fps: u32,
            bitrate_kbps: u32,
            gpu: Option<(windows::Win32::Graphics::Direct3D11::ID3D11Device, IMFDXGIDeviceManager)>,
            audio_tracks: usize,
            setup: Setup,
        ) -> Result<Writer, String> {
            // (First, so that it's last to go when the encoder can't start.)
            let trim = gpu.as_ref().map(|g| Trim(g.0.clone()));
            unsafe {
                let mut attrs: Option<IMFAttributes> = None;
                MFCreateAttributes(&mut attrs, 5).map_err(|e| e.to_string())?;
                let attrs = attrs.ok_or("no attributes")?;
                // Use the graphics card's encoder when there is one. They refuse very small pictures
                // (NVIDIA's below 145 x 49), some only once the first one comes.
                let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, u32::from(setup.card && w >= 160 && h >= 64));
                if setup.tuned {
                    unhurried(&attrs).map_err(|e| e.to_string())?;
                }
                if setup.low_latency {
                    let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
                }
                if let Some((_, mgr)) = &gpu {
                    attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, mgr).map_err(|e| e.to_string())?;
                }
                let writer = match to {
                    Target::File(path) => MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, &attrs),
                    Target::Parts(stream) => {
                        attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_FMPEG4).map_err(|e| e.to_string())?;
                        MFCreateSinkWriterFromURL(None, stream, &attrs)
                    }
                }
                .map_err(|e| format!("Couldn't create the video file: {e}"))?;
                // Encoder settings (ICodecAPI values handed over by the sink writer). For the kind that was
                // asked for: replay's memory is sized for a fixed bitrate, on a very big screen too.
                let bitrate = bitrate_kbps.clamp(100, 200_000) * 1000;
                let asked = setup;
                let setup = Setup { saves: setup.saves && setup.codec == Codec::H264 && gpu.as_ref().is_some_and(|g| of_nvidia(&g.0)), ..setup };
                let params = encoder_params(setup, fps, bitrate);
                let setup = if too_big_for_h264(w, h) && setup.codec == Codec::H264 { Setup { codec: Codec::Hevc, ..setup } } else { setup };
                let (kind, name, profile) = match setup.codec {
                    Codec::Wmv => (&MFVideoFormat_WMV3, "WMV 9", None),
                    Codec::Hevc => (&MFVideoFormat_HEVC, "H.265", Some(1)),
                    Codec::Av1 => (&MFVideoFormat_AV1, "AV1", None),
                    Codec::H264 => (&MFVideoFormat_H264, "H.264", Some(setup.profile)),
                };
                let out = video_type(kind, w, h, fps).map_err(|e| e.to_string())?;
                out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate).map_err(|e| e.to_string())?;
                if let Some(p) = profile {
                    let _ = out.SetUINT32(&MF_MT_MPEG2_PROFILE, p);
                }
                let stream = writer.AddStream(&out).map_err(|e| format!("The {name} encoder isn't available: {e}"))?;
                // Frames come as finished video pictures (NV12): the conversion from the screen's
                // colours is Sharecrab's own (gpu.rs). Windows' converter uses the old TV colours
                // (BT.601) below 1280 x 720 whatever the file says, which shifted colours.
                let input = video_type(&MFVideoFormat_NV12, w, h, fps).map_err(|e| e.to_string())?;
                input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w).map_err(|e| e.to_string())?;
                let takes = writer.SetInputMediaType(stream, &input, params.as_ref());
                // (Windows can take another one, such as for a size that the card's refuses, and an encoder's
                // way with the bitrate can't be changed any more. And a driver can refuse a rate that varies: the
                // other settings still count.)
                if setup.saves && (takes.is_err() || !encoder_of(&writer, stream, name).starts_with("NVIDIA")) {
                    drop(writer);
                    return Self::with(to, w, h, fps, bitrate_kbps, gpu, audio_tracks, Setup { saves: false, ..asked });
                }
                takes
                    // (Not every maker's encoder knows them.)
                    .or_else(|e| if params.is_some() { writer.SetInputMediaType(stream, &input, None) } else { Err(e) })
                    .map_err(|e| format!("The encoder doesn't accept this size ({w}x{h}): {e}"))?;
                let mut audio = Vec::new();
                for _ in 0..audio_tracks {
                    audio.push(add_sound(&writer, setup.codec)?);
                }
                writer.BeginWriting().map_err(|e| e.to_string())?;
                let feeder = gpu.as_ref().and_then(|(d, _)| Feeder::new(d, w, h)).map(std::cell::RefCell::new);
                Ok(Writer { writer, paced: setup.tuned.then(std::cell::Cell::default), keys: setup.keys.then(std::cell::Cell::default), stream, w, h, audio, name, feeder, _gpu: gpu.map(|g| g.1), _trim: trim, finished: false })
            }
        }

        /// One frame of top-down B,G,R,X rows; times in 100-nanosecond units.
        pub fn write(&self, bgra: &[u8], time: i64, duration: i64) -> Result<(), String> {
            let len = (self.w * self.h * 4) as usize;
            if bgra.len() < len {
                return Err("frame too small".into());
            }
            if let Some(f) = &self.feeder {
                let t = f.borrow_mut().video(&bgra[..len], self.w, self.h);
                if let Some(t) = t {
                    return self.write_sample(&texture_sample(&t, time)?, duration);
                }
            }
            let nv12 = crate::gpu::to_nv12(&bgra[..len], self.w as usize, self.h as usize);
            let len = nv12.len();
            unsafe {
                let buf = MFCreateMemoryBuffer(len as u32).map_err(|e| e.to_string())?;
                let mut ptr: *mut u8 = std::ptr::null_mut();
                buf.Lock(&mut ptr, None, None).map_err(|e| e.to_string())?;
                std::ptr::copy_nonoverlapping(nv12.as_ptr(), ptr, len);
                buf.Unlock().map_err(|e| e.to_string())?;
                buf.SetCurrentLength(len as u32).map_err(|e| e.to_string())?;
                let sample = MFCreateSample().map_err(|e| e.to_string())?;
                sample.AddBuffer(&buf).map_err(|e| e.to_string())?;
                sample.SetSampleTime(time).map_err(|e| e.to_string())?;
                sample.SetSampleDuration(duration).map_err(|e| e.to_string())?;
                self.put(self.stream, &sample).map_err(|e| e.to_string())
            }
        }

        /// The next picture becomes a key picture: a video can begin there. False: the encoder can't.
        pub fn key_picture(&self) -> bool {
            use windows::core::Interface;
            unsafe {
                let mut api = std::ptr::null_mut();
                if self.writer.GetServiceForStream(self.stream, &GUID::zeroed(), &ICodecAPI::IID, &mut api).is_err() || api.is_null() {
                    return false;
                }
                ICodecAPI::from_raw(api).SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &1u32.into()).is_ok()
            }
        }

        /// The encoder Windows chose, and whether it runs on the graphics card.
        pub fn encoder_name(&self) -> String {
            unsafe { encoder_of(&self.writer, self.stream, self.name) }
        }

        /// Finishes a recording. (Why it's shorter than it should be, if it is: never told here.)
        pub fn end(self) -> Result<Option<String>, String> {
            self.finish().map(|()| None)
        }

        pub fn finish(mut self) -> Result<(), String> {
            self.finished = true;
            unsafe { self.writer.Finalize().map_err(|e| format!("Couldn't finish the video: {e}")) }
        }
    }

    /// A decoded or camera sample's picture as top-down B,G,R,X rows without padding.
    pub fn pixels(sample: &IMFSample, w: u32, h: u32, stride: i32) -> Result<Vec<u8>, String> {
        use windows::core::Interface;
        unsafe {
            // Decoders pad their rows (to 16 pixels and more): read the picture through its
            // 2-D buffer, which gives the real row length, when it has one.
            let row = (w * 4) as usize;
            let first = sample.GetBufferByIndex(0).map_err(|e| e.to_string())?;
            let two_d = {
                first.cast::<IMF2DBuffer>().ok()
            };
            let (ptr, pitch, len, locked_2d) = match &two_d {
                Some(b2) => {
                    let mut p0: *mut u8 = std::ptr::null_mut();
                    let mut pitch = 0i32;
                    match b2.cast::<IMF2DBuffer2>() {
                        Ok(b3) => {
                            let (mut start, mut len) = (std::ptr::null_mut(), 0u32);
                            b3.Lock2DSize(MF2DBuffer_LockFlags_Read, &mut p0, &mut pitch, &mut start, &mut len).map_err(|e| e.to_string())?;
                            // The first and the last row have to be in it.
                            let (all, top) = (start as i64..=start as i64 + i64::from(len), p0 as i64);
                            let end = top + (i64::from(h) - 1) * i64::from(pitch);
                            if ![top, top + row as i64, end, end + row as i64].iter().all(|at| all.contains(at)) {
                                let _ = b2.Unlock2D();
                                return Err("The picture is smaller than it should be.".into());
                            }
                        }
                        Err(_) => b2.Lock2D(&mut p0, &mut pitch).map_err(|e| e.to_string())?,
                    }
                    // Lock2D gives the top row and a negative pitch for bottom-up pictures.
                    (p0 as *const u8, pitch as isize, 0usize, true)
                }
                None => {
                    let mut p: *mut u8 = std::ptr::null_mut();
                    let mut l = 0u32;
                    first.Lock(&mut p, None, Some(&mut l)).map_err(|e| e.to_string())?;
                    // Rows padded to 16, 32 or 64 pixels: the first row length that divides
                    // the buffer evenly and fits every row.
                    let l = l as usize;
                    let pitch = [1usize, 16, 32, 64]
                        .iter()
                        .map(|a| (w as usize).div_ceil(*a) * a * 4)
                        .find(|p| p * h as usize <= l && l % p == 0)
                        .unwrap_or(stride.unsigned_abs() as usize);
                    (p as *const u8, if stride < 0 { -(pitch as isize) } else { pitch as isize }, l, false)
                }
            };
            let mut out = vec![0u8; row * h as usize];
            for y in 0..h as usize {
                let line = if locked_2d {
                    ptr.offset(y as isize * pitch)
                } else {
                    // A negative stride means the rows are stored bottom-up.
                    let p = pitch.unsigned_abs().max(row);
                    let sy = if pitch < 0 { h as usize - 1 - y } else { y };
                    if sy * p + row > len {
                        break;
                    }
                    ptr.add(sy * p)
                };
                out[y * row..][..row].copy_from_slice(std::slice::from_raw_parts(line, row));
            }
            match &two_d {
                Some(b2) => b2.Unlock2D().map_err(|e| e.to_string())?,
                None => first.Unlock().map_err(|e| e.to_string())?,
            }
            Ok(out)
        }
    }

    /// Decode a video into RGBA frames (the tests and the ShareX comparison use it), calling `each` with (rgba, width, height, time).
    pub fn decode(path: &std::path::Path, mut each: impl FnMut(Vec<u8>, u32, u32, i64)) -> Result<(), String> {
        decode_from(path, 0, |a, b, c, d| {
            each(a, b, c, d);
            true
        })
    }

    /// A position for the source reader (100 ns units).
    pub(crate) fn position(t: i64) -> windows::Win32::System::Com::StructuredStorage::PROPVARIANT {
        let mut pv = windows::Win32::System::Com::StructuredStorage::PROPVARIANT::default();
        unsafe {
            let inner = &mut *pv.Anonymous.Anonymous;
            inner.vt = windows::Win32::System::Variant::VT_I8;
            inner.Anonymous.hVal = t;
        }
        pv
    }

    /// How many of a video's pictures are decoded at another time than they're shown.
    #[cfg(test)]
    fn out_of_order(path: &std::path::Path) -> usize {
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).unwrap();
            let (mut n, stream) = (0, MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32);
            loop {
                let (mut flags, mut sample) = (0u32, None);
                reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample)).unwrap();
                if let Some(s) = sample {
                    let decoded = s.GetUINT64(&MFSampleExtension_DecodeTimestamp).ok();
                    n += decoded.is_some_and(|d| d as i64 != s.GetSampleTime().unwrap()) as usize;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return n;
                }
            }
        }
    }

    #[cfg(test)]
    thread_local!(static REORDER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

    /// Pictures that stay up unevenly long keep their own times, also from the encoder on the
    /// processor (which very small pictures go to).
    #[test]
    fn uneven_pictures_keep_their_times() {
        let _s = Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-times-{}.mp4", crate::naming::random_u64()));
        let writer = Writer::new(&file, 64, 64, 30, 500, 0).unwrap();
        let times = [0i64, 5_000_000, 5_333_333, 5_666_666, 10_666_666, 11_000_000, 16_000_000, 16_333_333, 16_666_666];
        for (n, t) in times.windows(2).enumerate() {
            writer.write(&[20 + 20 * n as u8; 64 * 64 * 4], t[0], t[1] - t[0]).unwrap();
        }
        writer.finish().unwrap();
        let mut seen = Vec::new();
        decode_from(&file, 0, |_, _, _, t| {
            seen.push(t);
            true
        })
        .unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(seen.len() == 8 && seen.iter().zip(times).all(|(a, b)| a.abs_diff(b) < 10_000), "{seen:?}");
    }

    /// A piece that starts between two key pictures begins at the one before, and so does its sound.
    #[test]
    fn a_trim_keeps_the_sound_of_its_start() {
        let _s = Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-trim-sound-{}.mp4", crate::naming::random_u64()));
        let writer = Writer::with(Target::File(&file), 320, 240, 30, 4000, None, 1, OURS).unwrap();
        // Sound in every second second, and a key picture every three.
        for n in 0..150i64 {
            let mut p = vec![20 + (n % 20) as u8 * 11; 320 * 240 * 4];
            p.chunks_mut(320 * 4).for_each(|row| row[320 * 2..].fill(20 + (n / 20) as u8 * 15));
            writer.write(&p, n * 333_333, 333_333).unwrap();
            let v: i16 = if n / 30 % 2 == 1 { 16_000 } else { 0 };
            let tone: Vec<i16> = (0..1600).flat_map(|k| [if k / 24 % 2 == 0 { v } else { -v }; 2]).collect();
            writer.write_audio(0, n as u64 * 1600, &tone).unwrap();
        }
        writer.finish().unwrap();
        let copy = file.with_extension("copy.mp4");
        remux(&file, &copy, 25_000_000, i64::MAX).unwrap();
        let (mut quiet, mut onset) = (false, None);
        crate::playback::play(&copy, 0.0, |t, out| {
            if let crate::playback::Output::Sound(a) = out {
                for (k, v) in a.samples.iter().step_by(2).enumerate() {
                    if onset.is_none() && quiet && v.unsigned_abs() > 8000 {
                        onset = Some(t + k as f64 / 48_000.0);
                    }
                    quiet |= v.unsigned_abs() < 100;
                }
            }
            true
        })
        .unwrap();
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_file(&copy);
        assert!(onset.is_some_and(|t| (t - 1.0).abs() < 0.1), "{onset:?}");
    }

    /// A still scene has key pictures too, so a trim without loss starts near the asked place.
    #[test]
    fn a_still_scene_has_key_pictures() {
        let _s = Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-keys-{}.mp4", crate::naming::random_u64()));
        let writer = Writer::set_up(&file, 320, 240, 30, 2000, 0, RECORDING).unwrap();
        for n in 0..70i64 {
            writer.write(&[90, 60, 30, 255].repeat(320 * 240), n * 5_000_000, 5_000_000).unwrap();
        }
        writer.finish().unwrap();
        let keys = [150_000_000, 250_000_000, 340_000_000].map(|t| unsafe { key_before(&file, MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, t) }.unwrap());
        std::fs::remove_file(&file).unwrap();
        // (The encoder makes the next picture that it takes one. Here they come faster than it takes them, so that can be
        // one from a little before.)
        assert!(keys.iter().zip([100_000_000i64, 200_000_000, 300_000_000]).all(|(k, at)| (at - 30_000_000..=at + 5_000_000).contains(k)), "{keys:?}");
    }

    /// After a still scene, a video with pictures stored out of order starts at once, and ends at the asked end.
    #[test]
    fn a_trim_after_a_still_scene_ends_in_time() {
        let _s = Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-trim-still-{}.mp4", crate::naming::random_u64()));
        REORDER.set(true);
        let writer = Writer::with(Target::File(&file), 128, 72, 30, 2000, None, 0, OURS).unwrap();
        REORDER.set(false);
        for n in 0..150i64 {
            let shade = 20 + (n % 20 * 10) as u8;
            writer.write(&[shade, shade, shade, 255].repeat(128 * 72), n * 333_333, 333_333).unwrap();
        }
        writer.finish().unwrap();
        // (There is a key picture each second, or each third one. The one of 3 s is shown at 9 s now.)
        crate::testvideos::stands_before(&file, 90, 6.);
        let copy = file.with_extension("copy.mp4");
        let length = remux(&file, &copy, 91_000_000, 95_000_000).unwrap();
        let mut times = Vec::new();
        decode_from(&copy, 0, |_, _, _, t| {
            times.push(t);
            true
        })
        .unwrap();
        // (Past the end there may be the one or two that others are made from.)
        assert!((15..=18).contains(&times.len()) && times[0] < 1_500_000 && length < 8_000_000, "{length}: {times:?}");
        [file, copy].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// A video larger than full HD is decoded picture by picture: they still come in their order.
    #[test]
    fn large_pictures_come_in_order() {
        let _s = Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-large-{}.mp4", crate::naming::random_u64()));
        let (w, h, shade) = (2560, 1440, |n: usize| 20 + 7 * n as u8);
        REORDER.set(true);
        let writer = Writer::with(Target::File(&file), w, h, 30, 8000, None, 0, Setup { card: false, ..OURS });
        REORDER.set(false);
        let writer = writer.unwrap();
        for n in 0..30 {
            writer.write(&[shade(n), shade(n), shade(n), 255].repeat((w * h) as usize), n as i64 * 333_333, 333_333).unwrap();
        }
        writer.finish().unwrap();
        assert!(out_of_order(&file) > 0, "stored in order, so this shows nothing");
        let mut video = Stills::open(&file, true, &crate::icons::Room::of(320., 180.)).unwrap();
        let mut seen = Vec::new();
        while let Some((picture, time)) = video.read().unwrap() {
            seen.push((video.picture(&picture).unwrap().2[0], time));
        }
        drop(video);
        // (Compared with what the decoder on the processor makes of it: the encoder changes shades and times.)
        let mut all = Vec::new();
        decode_from(&file, 0, |rgba, _, _, t| {
            all.push((rgba[0], t));
            true
        })
        .unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(seen.len() == 30 && all.len() == 30 && seen.iter().zip(&all).all(|(a, b)| a.0.abs_diff(b.0) <= 3 && a.1.abs_diff(b.1) < 10_000), "{seen:?} {all:?}");
    }

    /// A trim without encoding keeps every picture, also where they're stored out of order: by
    /// Sharecrab's own writer, and by Windows' encoder on the processor with two B-pictures.
    #[test]
    fn a_trim_keeps_every_picture() {
        let _s = Session::start().unwrap();
        let shade = |n: i64| 20 + (n % 20 * 10) as u8;
        // ("keyed" is stored in order, with a key picture every two seconds: to start from one.)
        for name in ["own", "software", "keyed"] {
            let (w, h, keyed) = (if name == "own" { 64 } else { 128 }, if name == "own" { 64 } else { 72 }, name == "keyed");
            let file = std::env::temp_dir().join(format!("sharecrab-trim-{name}-{}.mp4", crate::naming::random_u64()));
            REORDER.set(name != "keyed");
            let writer = match name {
                "own" => Writer::new(&file, w, h, 30, 500, 1),
                _ => Writer::with(Target::File(&file), w, h, 30, 2000, None, 1, Setup { tuned: keyed, ..OURS }),
            };
            let writer = writer.unwrap();
            REORDER.set(false);
            // Sound in every second half second, so that where it starts says whether it's in step.
            for n in 0..90i64 {
                writer.write(&[shade(n), shade(n), shade(n), 255].repeat((w * h) as usize), n * 333_333, 333_333).unwrap();
                let v: i16 = if n / 15 % 2 == 1 { 16_000 } else { 0 };
                let tone: Vec<i16> = (0..1600).flat_map(|k| [if k / 24 % 2 == 0 { v } else { -v }; 2]).collect();
                writer.write_audio(0, n as u64 * 1600, &tone).unwrap();
            }
            writer.finish().unwrap();
            assert!(keyed || out_of_order(&file) > 0, "{name}: stored in order, so this shows nothing");
            let copy = file.with_extension("copy.mp4");
            for (start, end) in [(0, i64::MAX), (0, 20_000_000), (22_000_000, i64::MAX)] {
                let length = remux(&file, &copy, start, end).unwrap();
                let mut pictures = Vec::new();
                decode_from(&copy, 0, |bgra, _, _, t| {
                    pictures.push((bgra[0], t));
                    true
                })
                .unwrap();
                // The first and last pictures of the copy, counted in the source.
                let kept = pictures.len() as i64;
                let (first, last) = if start == 0 { (0, kept - 1) } else { (90 - kept, 89) };
                let what = format!("{name} {start} {end}: {kept} pictures, length {length}");
                // (Past the end there may be the one or two that others are made from.)
                assert!(if end < 30_000_000 { (60..=63).contains(&kept) } else { first % 30 == 0 && last == 89 }, "{what}");
                assert!(start != 0 || end < 30_000_000 || kept == 90, "{what}");
                assert!(pictures[0].0.abs_diff(shade(first)) <= 4, "{what}: {} first", pictures[0].0);
                for (i, p) in pictures.iter().enumerate().take(60) {
                    assert!(p.0.abs_diff(shade(first + i as i64)) <= 4, "{what}: {} at {i}", p.0);
                }
                let span = pictures[pictures.len() - 1].1 - pictures[0].1;
                assert!((span - (kept - 1) * 333_333).abs() < 1_000_000, "{what}: {span}");
                assert!((length - duration(&copy).unwrap()).abs() < 1_000_000, "{what}: {:?}", duration(&copy));
                // The first sound that starts, against the picture it started with.
                let (mut quiet, mut onset) = (false, None);
                crate::playback::play(&copy, 0.0, |t, out| {
                    if let crate::playback::Output::Sound(a) = out {
                        for (k, v) in a.samples.iter().step_by(2).enumerate() {
                            if onset.is_none() && quiet && v.unsigned_abs() > 8000 {
                                onset = Some(t + k as f64 / 48_000.0);
                            }
                            quiet |= v.unsigned_abs() < 100;
                        }
                    }
                    true
                })
                .unwrap();
                let loud = (first..).find(|n| n % 30 == 15).unwrap();
                let picture = pictures[(loud - first) as usize].1 as f64 / 10_000_000.0;
                assert!((onset.unwrap() - picture).abs() < 0.08, "{what}: sound at {onset:?}, picture at {picture}");
            }
            // From a key picture in the middle, with its own sound: it still starts at once.
            if keyed {
                let mut times = Vec::new();
                decode_from(&file, 0, |_, _, _, t| {
                    times.push(t);
                    true
                })
                .unwrap();
                remux_from(&file, &copy, times[60], &[0; 96_000]).unwrap();
                let mut after = Vec::new();
                decode_from(&copy, 0, |_, _, _, t| {
                    after.push(t);
                    true
                })
                .unwrap();
                assert!(after.len() == 30 && after[0] < 1_000_000, "{} pictures from {:?}", after.len(), after.first());
            }
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::remove_file(&copy);
        }
    }

    /// How long a video lasts (100 ns units), when it says.
    pub fn duration(path: &std::path::Path) -> Option<i64> {
        unsafe {
            length_of(&MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).ok()?, path)
        }
    }

    /// What an editor has to know of a video: how long it is, how many sound tracks it has and how
    /// long a picture lasts, all in seconds.
    pub fn facts(path: &std::path::Path) -> Option<(f64, usize, f64)> {
        let _s = Session::start().ok()?;
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).ok()?;
            let length = length_of(&reader, path).map(|l| l as f64 / 1e7).or_else(|| crate::matroska::length(path))?;
            let (mut stream, mut sounds, mut rate) = (0, 0, 0u64);
            while let Ok(kind) = reader.GetNativeMediaType(stream, 0) {
                let major = kind.GetGUID(&MF_MT_MAJOR_TYPE).ok();
                if major == Some(MFMediaType_Audio) {
                    sounds += 1;
                } else if major == Some(MFMediaType_Video) && rate == 0 {
                    rate = kind.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
                }
                stream += 1;
            }
            let fps = (rate >> 32) as f64 / (rate & 0xFFFF_FFFF).max(1) as f64;
            (length > 0.).then_some((length, sounds, 1. / if (1. ..=240.).contains(&fps) { fps } else { 30. }))
        }
    }

    pub(crate) unsafe fn reader_length(reader: &IMFSourceReader) -> Option<i64> {
        let pv = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok()?;
        Some(pv.Anonymous.Anonymous.Anonymous.uhVal as i64)
    }

    /// The same for the video at `path`, also of an MP4 in parts that doesn't say it.
    unsafe fn length_of(reader: &IMFSourceReader, path: &std::path::Path) -> Option<i64> {
        reader_length(reader).filter(|l| *l > 0).or_else(|| crate::mp4meta::length(path))
    }

    /// Whether `remux` takes a track of an MKV that is coded so.
    pub fn copies(codec: &[u8]) -> bool {
        [&b"V_MPEG4/ISO/AVC"[..], b"V_MPEGH/ISO/HEVC", b"A_MPEG/L3"].contains(&codec) || codec.starts_with(b"A_AAC")
    }

    /// Copy the part of a video from `start` to `end` (100 ns) into a new MP4 without encoding
    /// anything again: the picture and the sound tracks are taken over as they are, so
    /// nothing is lost. It starts at the key picture at or before `start`. The video's length.
    pub fn remux(from: &std::path::Path, to: &std::path::Path, start: i64, end: i64) -> Result<i64, String> {
        remux_with(from, to, start, end, None)
    }

    /// The same for all of a video without sound from its key picture at exactly `key`, with `sound`
    /// (48 kHz stereo from there on) as its sound track. (A file in parts has no list of its key
    /// pictures to jump by, so it's read from its beginning.)
    pub fn remux_from(from: &std::path::Path, to: &std::path::Path, key: i64, sound: &[i16]) -> Result<i64, String> {
        remux_with(from, to, 0, 0, Some((key, sound)))
    }

    fn remux_with(from: &std::path::Path, to: &std::path::Path, start: i64, end: i64, own: Option<(i64, &[i16])>) -> Result<i64, String> {
        let e = |e: windows::core::Error| e.to_string();
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(from.as_os_str()), None).map_err(e)?;
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1).and_then(|()| attrs.as_ref().map_or(Ok(()), |a| unhurried(a))).map_err(e)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(to.as_os_str()), None, attrs.as_ref()).map_err(|e| format!("Couldn't create the file: {e}"))?;
            // The first picture and every sound stream, as they're stored.
            let starts = crate::mp4meta::sound_starts(from);
            let picture = first_pictures(&reader, from)?;
            let marks = crate::marks::of(from);
            // (The sound in the file's order, so that the copy keeps it.)
            let wanted = std::iter::once(picture).chain(crate::soundtracks::in_file_order(&reader, from, MFMediaType_Audio));
            let mut streams: Vec<(u32, u32, bool)> = Vec::new();
            for i in wanted {
                let t = reader.GetNativeMediaType(i, 0).map_err(e)?;
                reader.SetStreamSelection(i, true).map_err(e)?;
                reader.SetCurrentMediaType(i, None, &t).map_err(e)?;
                // (Not said of AAC in an MKV, and the MP4 writer can't do without.)
                if i != picture && t.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE).is_err() {
                    t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(e)?;
                }
                let out = writer.AddStream(&t).map_err(|x| format!("this video can't be copied as it is: {x}"))?;
                writer.SetInputMediaType(out, &t, None).map_err(|x| format!("this video can't be copied as it is: {x}"))?;
                streams.push((i, out, i == picture));
            }
            let (late, _) = crate::mp4meta::starts_at(from);
            let holds_back = crate::mp4meta::holds_back(from);
            let sound_late: Vec<(u32, i64)> = streams.iter().filter(|s| !s.2).enumerate().map(|(n, s)| (s.0, starts.get(n).copied().unwrap_or(0))).collect();
            // (A file without an index is read from its beginning, and one in parts from further back where the
            // sound has a hole, so where to start is looked up before.)
            let mut base = own.map(|o| o.0);
            if start > 0 {
                let parts = crate::mp4meta::parts(from);
                let went = crate::reading::go(&reader, from, parts.as_ref(), start + late);
                if went.is_err() && !cannot_jump(&reader, start + late) {
                    return Err(e(went.unwrap_err()));
                }
                if went.is_err() || parts.as_ref().is_some_and(|p| went.as_ref().is_ok_and(|w| *w < p.filled(start + late, &[]))) {
                    base = Some(key_before(from, picture, start + late).map_err(e)? - late);
                } else {
                    // The pictures come from the key picture before, but the sound can come from a later place.
                    // So the jump goes to that picture itself.
                    let mut plain = None;
                    MFCreateAttributes(&mut plain, 0).map_err(e)?;
                    let lands = plain.map(|a| crate::reading::Reader::open(from, &a).and_then(|r| r.lands(picture, start + late)));
                    if let Some(Ok((key, Some(_)))) = lands {
                        if key < start + late {
                            crate::reading::go(&reader, from, parts.as_ref(), key).map_err(e)?;
                            // (A file in parts, or a time that's rounded, can lead further back.)
                            base = Some(key - late);
                        }
                    }
                }
            }
            let mut sound = match own {
                Some((_, s)) if !s.is_empty() => Some((add_sound(&writer, Codec::H264)?, 0u64, s.chunks(9600))),
                _ => None,
            };
            writer.BeginWriting().map_err(e)?;
            let mut last = 0i64;
            let mut open = streams.len();
            let stuck = std::cell::Cell::new(false);
            // The streams that ended, for the writer to know: the others don't wait for them.
            let mut over: Vec<u32> = Vec::new();
            // How far every time moves along, so that no picture is decoded before 0.
            let mut shift: Option<i64> = None;
            // Sound that's read before the first picture is, though it plays with it or after.
            let mut early: Vec<(u32, i64, IMFSample)> = Vec::new();
            // Where pictures are stored out of order, they're shown this much later, and so is the end.
            let mut late_shown = 0;
            let mut next_decoded = i64::MIN;
            // Pictures shown at the end or after it. They're only needed when one before it is built on them, which
            // comes after them then.
            let mut past: Vec<(u32, i64, IMFSample)> = Vec::new();
            let mut needed = std::collections::VecDeque::new();
            let mut seen = 0;
            while open > 0 {
                let (mut idx, mut flags, mut time) = (0u32, 0u32, 0i64);
                let mut sample: Option<IMFSample> = None;
                let again = needed.pop_front();
                let sure = again.is_some();
                if let Some((i, at, s)) = again {
                    (idx, time, sample) = (i, at, Some(s));
                } else if let Err(why) = reader.ReadSample(MF_SOURCE_READER_ANY_STREAM.0 as u32, 0, Some(&mut idx), Some(&mut flags), Some(&mut time), Some(&mut sample)) {
                    if ends_at(&reader, seen) {
                        break;
                    }
                    return Err(e(why));
                }
                seen = seen.max(time);
                let Some(&(_, out, video)) = streams.iter().find(|s| s.0 == idx) else { continue };
                let read = time;
                let mut time = time - if video { late } else { sound_late.iter().find(|s| s.0 == idx).map_or(0, |s| s.1) };
                // Where pictures are stored out of order, each is decoded some time before it's shown.
                let mut decoded = sample.as_ref().filter(|_| video).and_then(|s| s.GetUINT64(&MFSampleExtension_DecodeTimestamp).ok()).map(|at| at as i64 - late);
                // (The end is by when a picture is decoded: the ones before it can be stored after it.)
                let ended = !sure && (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || (decoded.unwrap_or(time) > end && end > start));
                if ended {
                    // That stream is done: no more of it.
                    let _ = reader.SetStreamSelection(idx, false);
                    over.push(out);
                    open -= 1;
                }
                // (Not before what came early is written.)
                if shift.is_some() {
                    over.drain(..).try_for_each(|out| writer.NotifyEndOfSegment(out)).map_err(e)?;
                }
                if ended {
                    continue;
                }
                let Some(s) = sample else { continue };
                let cut = end.saturating_add(late_shown);
                if video && end > start && shift.is_some() && !sure && (time >= cut || !past.is_empty()) {
                    past.push((idx, read, s));
                    if time < cut {
                        needed.extend(past.drain(..));
                    }
                    continue;
                }
                // A picture that stands longer stays only until the end.
                let rest = if video && end > start { cut - time } else { 0 };
                if rest > 0 && s.GetSampleDuration().is_ok_and(|d| d > rest) {
                    s.SetSampleDuration(rest).map_err(e)?;
                }
                // (What's before the given start is left out. Times are rounded: 0.1 ms before a known
                // key picture is that picture.)
                if video && base.is_some_and(|b| time < b - 1000) {
                    continue;
                }
                // Everything starts with the first picture (or where the given sound does).
                if shift.is_none() {
                    if !video {
                        // (Pictures are decoded less than a second before they're shown.)
                        if base.is_none_or(|b| time + 10_000_000 > b) {
                            early.push((out, time, s));
                        }
                        continue;
                    }
                    // (Where sound comes before it, it is shown from there on.)
                    let heard = early.iter().map(|e| e.1.max(start).max(0)).min().or_else(|| (time - start.max(0) > LATE).then(|| first_sound(from, start.max(0))).flatten());
                    // (After a still scene it was decoded in that scene, long before others need it to be.)
                    decoded = decoded.map(|d| holds_back.map_or(d, |h| d.max(time - h)));
                    // (An edit list, which `late` is from, takes that delay off again.)
                    late_shown = decoded.map_or(0, |d| (time - d - late.max(0)).max(0));
                    let b = *base.get_or_insert(heard.map_or(time, |h| time.min(h)));
                    (time, decoded) = (b, decoded.map(|d| d.min(b)));
                    let ahead = decoded.map_or(0, |d| b - d);
                    shift = Some(ahead);
                    if let Some((_, at, _)) = &mut sound {
                        *at = ahead as u64 * crate::sound::RATE as u64 / 10_000_000;
                    }
                }
                let b = base.unwrap_or(0);
                // What's 0 in the new file.
                let from = b - shift.unwrap_or(0);
                for (out, time, s) in early.drain(..).filter(|e| e.1 >= from) {
                    s.SetSampleTime(time - from).map_err(e)?;
                    last = last.max(time - from + s.GetSampleDuration().unwrap_or(0));
                    put(&writer, &stuck, out, &s).map_err(e)?;
                }
                let first = if video { b } else { from };
                if !video && time < first {
                    continue;
                }
                let time = time.max(first);
                s.SetSampleTime(time - from).map_err(e)?;
                if let Some(mut decoded) = decoded {
                    if holds_back.is_some() {
                        // (1 ms after the one before, where that one was moved.)
                        decoded = decoded.max(next_decoded);
                        next_decoded = decoded + 10_000;
                    }
                    s.SetUINT64(&MFSampleExtension_DecodeTimestamp, (decoded - from).max(0) as u64).map_err(e)?;
                }
                let d = s.GetSampleDuration().unwrap_or(0);
                last = last.max(time - from + d);
                // Its sound goes along with it, a little ahead.
                if let Some((stream, at, rest)) = &mut sound {
                    while (*at * 10_000_000 / crate::sound::RATE as u64) as i64 <= time - from + d {
                        let Some(piece) = rest.next() else {
                            writer.NotifyEndOfSegment(*stream).map_err(e)?;
                            sound = None;
                            break;
                        };
                        put(&writer, &stuck, *stream, &sound_sample(*at, piece).map_err(e)?).map_err(e)?;
                        *at += piece.len() as u64 / 2;
                    }
                }
                put(&writer, &stuck, out, &s).map_err(e)?;
            }
            writer.Finalize().map_err(|x| format!("Couldn't finish the file: {x}"))?;
            // (Windows' writer keeps the mark of a turned picture, but not all others.)
            let (kept, shape) = (crate::marks::of(to), pixel_shape(&reader, picture, &marks));
            if kept.turn != marks.turn || !crate::marks::alike(kept.shape.unwrap_or((1, 1)), shape) {
                crate::mp4meta::set_marks(to, marks.turn, shape)?;
            }
            Ok(last)
        }
    }

    /// A first picture that comes so long after the start can have sound before it. (Windows gives the picture
    /// first, so that sound is looked for.)
    const LATE: i64 = 1_000_000;

    /// When the first sound from `start` on begins.
    unsafe fn first_sound(path: &std::path::Path, start: i64) -> Option<i64> {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).ok()?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).ok()?;
        let (tracks, late) = (crate::soundtracks::in_file_order(&reader, path, MFMediaType_Audio), crate::mp4meta::sound_starts(path));
        tracks.iter().try_for_each(|t| reader.SetStreamSelection(*t, true)).ok()?;
        if start > 0 {
            // (Where it can't jump, it reads from the beginning.)
            let _ = crate::reading::go(&reader, path, crate::mp4meta::parts(path).as_ref(), start);
        }
        let mut open = tracks.len();
        while open > 0 {
            let (mut idx, mut flags, mut time, mut sample) = (0u32, 0u32, 0i64, None);
            reader.ReadSample(MF_SOURCE_READER_ANY_STREAM.0 as u32, 0, Some(&mut idx), Some(&mut flags), Some(&mut time), Some(&mut sample)).ok()?;
            let track = tracks.iter().position(|t| *t == idx);
            let time = time - track.and_then(|n| late.get(n)).copied().unwrap_or(0);
            if sample.is_some() && time + EDGE >= start {
                return Some(time.max(start));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                reader.SetStreamSelection(idx, false).ok()?;
                open -= 1;
            }
        }
        None
    }

    /// The time of the last key picture of `stream` at or before `time`, found by reading up to there.
    unsafe fn key_before(path: &std::path::Path, stream: u32, time: i64) -> windows::core::Result<i64> {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(stream, true)?;
        let (mut key, mut seen) = (0, 0);
        loop {
            let (mut flags, mut at, mut sample) = (0, 0, None);
            match reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample)) {
                Err(_) if ends_at(&reader, seen) => return Ok(key),
                read => read?,
            }
            // (Nothing comes before that time.)
            if seen == 0 && at > time {
                return Ok(time);
            }
            seen = seen.max(at);
            let clean = sample.as_ref().is_some_and(|s| s.GetUINT32(&MFSampleExtension_CleanPoint) == Ok(1));
            // (Those shown before a key picture can be stored after it, so a later one doesn't end it.)
            if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 || (clean && at > time) {
                return Ok(key);
            }
            if clean {
                key = at;
            }
        }
    }

    /// The colour standard a video says it has, as H.264 numbers them. `said` is what's read from the
    /// file itself, for what Windows doesn't say.
    unsafe fn stored_matrix(reader: &IMFSourceReader, stream: u32, said: Option<u8>) -> Option<u8> {
        let stored = reader.GetNativeMediaType(stream, 0).ok()?;
        match stored.GetUINT32(&MF_MT_YUV_MATRIX) {
            Ok(1) => return Some(1),
            Ok(2) => return Some(6),
            Ok(3) => return Some(7),
            Ok(4 | 5) => return Some(9),
            _ => {}
        }
        // Windows doesn't say it for VP9, only the colours that mostly go with it.
        if stored.GetGUID(&MF_MT_SUBTYPE) == Ok(MFVideoFormat_VP90) {
            return said.or(colours_say(&stored));
        }
        // Nor for H.264.
        h264_header(&stored).map(|i| i.matrix).filter(|m| *m != 2).or(said)
    }

    /// How wide and how high each pixel of a video is: most are square.
    unsafe fn pixel_shape(reader: &IMFSourceReader, stream: u32, marks: &crate::marks::Marks) -> (u32, u32) {
        let Ok(stored) = reader.GetNativeMediaType(stream, 0) else { return (1, 1) };
        let header = || crate::marks::h264_shape(crate::marks::first_unit(&crate::reading::h264_head(&stored)?)?);
        marks.shape.or(Some(windows_shape(&stored)).filter(|s| *s != (1, 1))).or_else(header).unwrap_or((1, 1))
    }

    unsafe fn windows_shape(stored: &IMFMediaType) -> (u32, u32) {
        let said = stored.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO).unwrap_or(0);
        crate::marks::shape((said >> 32) as u32, said as u32).unwrap_or((1, 1))
    }

    /// The colour standard that mostly goes with the colours Windows says a video has.
    unsafe fn colours_say(stored: &IMFMediaType) -> Option<u8> {
        let said = MFVideoPrimaries(stored.GetUINT32(&MF_MT_VIDEO_PRIMARIES).ok()? as i32);
        let old = [MFVideoPrimaries_BT470_2_SysBG, MFVideoPrimaries_SMPTE170M].contains(&said);
        if said == MFVideoPrimaries_BT709 { Some(1) } else { old.then_some(6) }
    }

    unsafe fn h264_header(stored: &IMFMediaType) -> Option<rusty_h264_decoder::StreamInfo> {
        crate::marks::h264_says(&crate::reading::h264_head(stored)?)
    }

    /// No other frame rate than the file's own pictures. The graphics card's converter makes as many
    /// a second as the file says it has, and some MKV files say half of what they have. And no turning
    /// by it: the other converters don't, so `Pictures` does.
    pub(crate) unsafe fn every_picture(reader: &IMFSourceReader, stream: u32) {
        use windows::core::Interface;
        let Ok(reader) = reader.cast::<IMFSourceReaderEx>() else { return };
        for i in 0.. {
            let mut step = None;
            if reader.GetTransformForStream(stream, i, None, &mut step).is_err() {
                break;
            }
            // (The others don't know these, and leave them.)
            if let Some(c) = step.as_ref().and_then(|s| s.cast::<IMFVideoProcessorControl>().ok()) {
                let _ = c.SetRotation(ROTATION_NONE);
            }
            if let Some(attrs) = step.and_then(|s| s.GetAttributes().ok()) {
                let _ = attrs.SetUINT32(&MF_XVP_DISABLE_FRC, 1);
            }
        }
    }

    /// What the graphics card's converter gets from the decoder.
    unsafe fn converted_from(reader: &IMFSourceReader, stream: u32) -> Option<IMFMediaType> {
        use windows::core::Interface;
        let reader = reader.cast::<IMFSourceReaderEx>().ok()?;
        (0..).map_while(|i| {
            let mut step = None;
            reader.GetTransformForStream(stream, i, None, &mut step).ok()?;
            step
        }).find(|s| s.cast::<IMFVideoProcessorControl>().is_ok())?.GetInputCurrentType(0).ok()
    }

    /// The shape of pixels, as Windows takes it, with which `size` pixels are as wide to their height as `all`.
    fn filling(all: (u64, u64), size: (u32, u32)) -> u64 {
        let (mut x, mut y) = (all.0 * u64::from(size.1), all.1 * u64::from(size.0));
        let (mut a, mut b) = (x, y);
        while b > 0 {
            (a, b) = (b, a % b);
        }
        (x, y) = (x / a.max(1), y / a.max(1));
        while x.max(y) > u64::from(u32::MAX) {
            (x, y) = (x / 2, y / 2);
        }
        x << 32 | y
    }

    /// What pictures need after they were read. All of it is about pictures as they're stored.
    #[derive(Clone, Copy)]
    struct Way {
        /// They come as they were stored (NV12), and get the screen's colours here: by which standard, and
        /// whether in full range.
        own: Option<(u8, bool)>,
        /// What makes them upright, see `Marks`.
        turn: u8,
        /// How wide and how high each pixel is.
        shape: (u32, u32),
        /// The graphics card's converter gives only the shown part, with square pixels.
        card: bool,
    }

    /// How a reader gives its pictures.
    struct Pictures {
        w: u32,
        h: u32,
        stride: i32,
        /// The part of them that is shown.
        area: (u32, u32, u32, u32),
        /// The size of that part in the file, and with square pixels, when Windows doesn't make it smaller.
        stored: (u32, u32),
        whole: (u32, u32),
        /// The size Windows was asked to make them, when upright.
        want: Option<(u32, u32)>,
        way: Way,
        /// How the graphics card makes colours of them, when they stay on it.
        colours: [[f32; 4]; 3],
    }

    impl Pictures {
        /// Ask for pictures in the screen's colours. Windows' converter on the processor (`soft`)
        /// takes every video for limited range, and one of more than 576 rows for BT.709. Where the
        /// file says something else, the pictures are converted here.
        unsafe fn ask(reader: &mut Reader, stream: u32, soft: bool, marks: crate::marks::Marks) -> windows::core::Result<Pictures> {
            let shape = pixel_shape(reader, stream, &marks);
            let way = Way { own: None, turn: marks.turn, shape, card: !soft };
            if soft && reader.decodes_here(stream)?.is_some() {
                let says = h264_header(&reader.GetNativeMediaType(stream, 0)?);
                let (matrix, full) = (stored_matrix(reader, stream, marks.matrix).unwrap_or(2), says.is_some_and(|s| s.full_range));
                return Pictures::given(reader, stream, Way { own: Some((matrix, full)), ..way });
            }
            let set = |subtype: &GUID| {
                let want = MFCreateMediaType()?;
                want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                want.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                reader.SetCurrentMediaType(stream, None, &want)
            };
            let stored = reader.GetNativeMediaType(stream, 0)?;
            let vp9 = stored.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_VP90;
            if soft && set(&MFVideoFormat_NV12).is_ok() {
                let cur = reader.GetCurrentMediaType(stream)?;
                let size = cur.GetUINT64(&MF_MT_FRAME_SIZE)?;
                // (Columns on the left or rows at the top that aren't shown: they're cut off here.)
                let (x, y, ..) = shown_area(reader, stream, &cur, (size >> 32) as u32, size as u32);
                let matrix = stored_matrix(reader, stream, marks.matrix).unwrap_or(2);
                // (Windows doesn't say it for an MKV before the first picture.)
                let full = cur.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE) == Ok(MFNominalRange_0_255.0 as u32) || h264_header(&stored).is_some_and(|s| s.full_range);
                // (Also BT.601 in small ones: later ones can be larger. And Windows doesn't convert VP9
                // pictures without the graphics card.)
                if full || !matches!(matrix, 1 | 2) || vp9 || x > 0 || y > 0 {
                    return Pictures::given(reader, stream, Way { own: Some((matrix, full)), ..way });
                }
            }
            if soft {
                set(&MFVideoFormat_RGB32)?;
                return Pictures::given(reader, stream, way);
            }
            // The graphics card's converter only goes by what Windows says: of the colours of VP9 (see
            // `stored_matrix`; to it, those that aren't said at all are BT.709), and of the shape of pixels.
            let size = stored.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let takes = colours_say(&stored).or_else(|| stored.GetUINT32(&MF_MT_VIDEO_PRIMARIES).is_err().then_some(1));
            let right = !vp9 || match stored_matrix(reader, stream, marks.matrix) {
                Some(1) => takes == Some(1),
                Some(5 | 6) => takes == Some(6),
                None => takes == Some(if size as u32 > 576 { 1 } else { 6 }),
                Some(_) => takes != Some(1),
            };
            if !right || !crate::marks::alike(windows_shape(&stored), shape) {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            set(&MFVideoFormat_RGB32)?;
            // It offers the size of a turned picture, or one with the rows that aren't shown, and leaves
            // those out: there would be bars. So it's asked for the size that is shown.
            let (_, _, w, h) = shown_area(reader, stream, &reader.GetCurrentMediaType(stream)?, (size >> 32) as u32, size as u32);
            Pictures { stored: (w, h), whole: crate::marks::squared((w, h), shape), ..Pictures::given(reader, stream, way)? }.fitted(reader, stream, None)
        }

        unsafe fn given(reader: &Reader, stream: u32, way: Way) -> windows::core::Result<Pictures> {
            let (w, h, stride, area) = match reader.size_here() {
                Some((w, h)) => (w, h, w as i32, (0, 0, w, h)),
                None => {
                    let cur = reader.GetCurrentMediaType(stream)?;
                    let size = cur.GetUINT64(&MF_MT_FRAME_SIZE)?;
                    let (w, h) = ((size >> 32) as u32, size as u32);
                    let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(w as i32 * 4);
                    (w, h, stride, if way.card { (0, 0, w, h) } else { shown_area(reader, stream, &cur, w, h) })
                }
            };
            let pictures = Pictures { w, h, stride, area, stored: (area.2, area.3), whole: (0, 0), want: None, way, colours: Default::default() };
            Ok(Pictures { whole: pictures.shown(), ..pictures })
        }

        /// The same after the reader changed them by itself.
        unsafe fn again(&self, reader: &Reader, stream: u32) -> windows::core::Result<Pictures> {
            let now = Pictures::given(reader, stream, self.way)?;
            // (They're still the size that was asked for.)
            Ok(if self.way.card { Pictures { stored: self.stored, whole: self.whole, want: self.want, ..now } } else { now })
        }

        /// The same once the pictures have another size in the file. The graphics card goes on making them
        /// as large as the first ones until it's asked for another size (see `fitted`).
        unsafe fn resized(&self, reader: &Reader, stream: u32) -> Option<Pictures> {
            let now = converted_from(reader, stream)?;
            let size = now.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
            let (_, _, w, h) = shown_area(reader, stream, &now, (size >> 32) as u32, size as u32);
            ((w, h) != self.stored).then(|| Pictures { stored: (w, h), whole: crate::marks::squared((w, h), self.way.shape), ..*self })
        }

        /// The shown part at `want` pixels, made by the graphics card, or as large as it is.
        unsafe fn fitted(&self, reader: &Reader, stream: u32, want: Option<(u32, u32)>) -> windows::core::Result<Pictures> {
            let (w, h) = want.map_or(self.whole, |s| crate::gpu::turned_size(s, self.way.turn));
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            kind.SetUINT64(&MF_MT_FRAME_SIZE, u64::from(w) << 32 | u64::from(h))?;
            // (Rounded sides are not quite the picture's shape. Windows would keep that, with a black
            // row or column: with pixels of this shape there's no room for one.)
            let (sw, sh) = self.stored;
            let all = (u64::from(sw) * u64::from(self.way.shape.0), u64::from(sh) * u64::from(self.way.shape.1));
            kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, filling(all, (w, h)))?;
            reader.SetCurrentMediaType(stream, None, &kind)?;
            every_picture(reader, stream);
            let now = Pictures::given(reader, stream, self.way)?;
            if (now.w, now.h) != (w, h) {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            Ok(Pictures { stored: self.stored, whole: self.whole, want, ..now })
        }

        /// The size of the shown part, with square pixels.
        fn shown(&self) -> (u32, u32) {
            let size = (self.area.2, self.area.3);
            if self.way.card { size } else { crate::marks::squared(size, self.way.shape) }
        }

        /// How large they are when upright, and how large in the file.
        fn size(&self) -> (u32, u32) {
            crate::gpu::turned_size(self.shown(), self.way.turn)
        }

        fn whole_size(&self) -> (u32, u32) {
            crate::gpu::turned_size(self.whole, self.way.turn)
        }

        /// The part of a picture that is shown, upright, as solid B,G,R,X.
        fn bgrx(&self, sample: &IMFSample) -> Result<Vec<u8>, String> {
            let px = match &self.way.own {
                Some((matrix, full)) => self.convert(sample, &crate::gpu::Yuv::new(*matrix, *full, self.h)).map_err(|e| e.to_string())?,
                None => pixels(sample, self.w, self.h, self.stride)?,
            };
            let mut px = cut(px, self.w, self.area);
            for p in px.chunks_exact_mut(4) {
                p[3] = 255;
            }
            let shown = self.shown();
            let px = crate::gpu::stretched(px, (self.area.2, self.area.3), shown)?;
            Ok(crate::gpu::turned(px, shown.0 as usize, self.way.turn))
        }

        fn convert(&self, sample: &IMFSample, colours: &crate::gpu::Yuv) -> windows::core::Result<Vec<u8>> {
            let (w, h) = (self.w as usize, self.h as usize);
            let mut out = vec![0; w * h * 4];
            unsafe {
                let buf = sample.ConvertToContiguousBuffer()?;
                let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
                buf.Lock(&mut p, None, Some(&mut len))?;
                let data = std::slice::from_raw_parts(p, len as usize);
                // Brightness for each pixel, then colour for each two by two. Decoders store whole
                // blocks: rows and columns are padded to the size that fits the buffer.
                let padded = [1usize, 16, 32, 64].map(|a| (w.div_ceil(a) * a, h.div_ceil(a) * a));
                // (Both to the same size first: other pairs can fit by chance.)
                let fit = padded.into_iter().chain(padded.iter().flat_map(|p| padded.map(|q| (p.0, q.1)))).find(|(p, r)| p * r * 3 / 2 == data.len());
                if let Some((pitch, rows)) = fit {
                    let (ys, uvs) = data.split_at(pitch * rows);
                    for (n, out) in out.chunks_exact_mut(w * 4).enumerate() {
                        let uv = &uvs[(n / 2 * pitch).min(uvs.len() - w)..][..w];
                        let (u, v): (Vec<u8>, Vec<u8>) = uv.chunks_exact(2).map(|c| (c[0], c[1])).unzip();
                        colours.row(&ys[n * pitch..][..w], &u, &v, out);
                    }
                }
                buf.Unlock()?;
                fit.map(|_| out).ok_or(MF_E_INVALIDMEDIATYPE.into())
            }
        }
    }

    /// Whether a stored type is about pictures that are decoded to this size. (Whole blocks are of 16 to 64 pixels.)
    unsafe fn about(t: &IMFMediaType, w: u32, h: u32) -> bool {
        let blocks = |(of, now): &(u32, u32)| of == now || [16, 32, 64].iter().any(|b| of.next_multiple_of(*b) == *now);
        t.GetUINT64(&MF_MT_FRAME_SIZE).is_ok_and(|s| [((s >> 32) as u32, w), (s as u32, h)].iter().all(blocks))
    }

    /// Whether the decoder of `stream` makes pictures of another size than the file says at its start.
    pub(crate) unsafe fn other_size(reader: &IMFSourceReader, stream: u32) -> windows::core::Result<bool> {
        use windows::core::Interface;
        let mut decoder = None;
        reader.cast::<IMFSourceReaderEx>()?.GetTransformForStream(stream, 0, None, &mut decoder)?;
        let size = decoder.ok_or(MF_E_INVALIDMEDIATYPE)?.GetOutputCurrentType(0)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
        Ok(!about(&reader.GetNativeMediaType(stream, 0)?, (size >> 32) as u32, size as u32))
    }

    /// The part of a decoded picture that is shown: decoders give whole blocks (H.265 pictures
    /// of 90 rows come out as 96), and the file says which part is the picture. (x, y, w, h).
    fn shown_area(reader: &IMFSourceReader, stream: u32, t: &IMFMediaType, w: u32, h: u32) -> (u32, u32, u32, u32) {
        unsafe {
            // The stored type says it (the decoded one often doesn't), else the decoded one. But the
            // stored one is only about the first pictures of a video that changes their size.
            let native = reader.GetNativeMediaType(stream, 0).ok().filter(|t| about(t, w, h));
            for ty in native.iter().chain(std::iter::once(t)) {
                let mut a = MFVideoArea::default();
                let buf = std::slice::from_raw_parts_mut(&mut a as *mut MFVideoArea as *mut u8, std::mem::size_of::<MFVideoArea>());
                if ty.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, buf, None).is_ok() {
                    let (x, y) = (a.OffsetX.value.max(0) as u32, a.OffsetY.value.max(0) as u32);
                    let (cw, ch) = (a.Area.cx.max(0) as u32, a.Area.cy.max(0) as u32);
                    if cw > 0 && ch > 0 && x + cw <= w && y + ch <= h {
                        return (x, y, cw, ch);
                    }
                }
            }
            (0, 0, w, h)
        }
    }

    /// A video's decoder, kept open: its pictures from wherever asked, upright and in the screen's
    /// colours. For the thread that opened it.
    pub struct Stills {
        reader: Reader,
        /// The one of its streams that is read.
        stream: u32,
        /// (Each picture keeps what was true for it.)
        pictures: std::rc::Rc<Pictures>,
        /// How much later the file says its pictures start.
        late: i64,
        /// How long the file is: Windows refuses to jump past that.
        length: i64,
        /// How far it was read.
        seen: i64,
        /// It was read from, or jumped in.
        used: bool,
        /// Where a jump should have led that hasn't been read from yet.
        jumped: Option<i64>,
        /// How it was opened.
        opened: (std::path::PathBuf, Option<IMFDXGIDeviceManager>, crate::icons::Room),
        _trim: Option<Trim>,
        // (Last, so that it ends after what it serves.)
        _session: Session,
    }

    impl Stills {
        /// With the graphics card (`card`) they also come no larger than `room`, when it can.
        pub fn open(path: &std::path::Path, card: bool, room: &crate::icons::Room) -> Result<Stills, String> {
            let session = Session::start()?;
            if let Some((device, gpu)) = if card { gpu_manager() } else { None } {
                // (A card that opens a video may still fail on its pictures, so one is read first.)
                let tried = Stills::with(path, Some(&gpu), room, Session::start()?).and_then(|mut s| {
                    let Some((sample, _)) = s.read()? else { return Err("no picture in it".into()) };
                    s.picture(&sample)?;
                    // (A file without an index can't go back.)
                    if s.jump(0).is_err() {
                        s = Stills::with(path, Some(&gpu), room, Session::start()?)?;
                    }
                    Ok(s)
                });
                if let Ok(mut stills) = tried {
                    stills._trim = Some(Trim(device));
                    return Ok(stills);
                }
            }
            Stills::with(path, None, room, session)
        }

        fn with(path: &std::path::Path, gpu: Option<&IMFDXGIDeviceManager>, room: &crate::icons::Room, session: Session) -> Result<Stills, String> {
            let e = |e: windows::core::Error| e.to_string();
            unsafe {
                let mut attrs: Option<IMFAttributes> = None;
                MFCreateAttributes(&mut attrs, 3).map_err(e)?;
                let attrs = attrs.ok_or("no attributes")?;
                if let Some(gpu) = gpu {
                    attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, gpu).map_err(e)?;
                    attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1).map_err(e)?;
                    attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).map_err(e)?;
                } else {
                    attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1).map_err(e)?;
                }
                let mut reader = Reader::open(path, &attrs).map_err(e)?;
                let stream = first_pictures(&reader, path)?;
                let mut pictures = Pictures::ask(&mut reader, stream, gpu.is_none(), crate::marks::of(path)).map_err(e)?;
                if gpu.is_some() {
                    let whole = pictures.whole_size();
                    if let Some(want) = room.smaller(whole) {
                        pictures = pictures.fitted(&reader, stream, Some(want)).or_else(|_| pictures.fitted(&reader, stream, None)).map_err(e)?;
                    }
                    let h264 = reader.GetNativeMediaType(stream, 0).and_then(|t| t.GetGUID(&MF_MT_SUBTYPE)) == Ok(MFVideoFormat_H264);
                    if h264 && whole.0 * whole.1 > 1920 * 1088 {
                        picture_by_picture(&reader, stream);
                    }
                }
                let (late, _) = crate::mp4meta::starts_at(path);
                let length = reader_length(&reader).unwrap_or(i64::MAX);
                Ok(Stills { reader, stream, pictures: pictures.into(), late, length, seen: 0, used: false, jumped: None, opened: (path.into(), gpu.cloned(), room.clone()), _trim: None, _session: session })
            }
        }

        /// Read on from the key picture at or before `time` (100 ns).
        pub fn jump(&mut self, time: i64) -> Result<(), String> {
            let to = (time.max(0) + self.late).min(self.length.saturating_sub(10_000).max(0));
            unsafe {
                let used = std::mem::replace(&mut self.used, true);
                self.jumped = None;
                match self.reader.jump(to) {
                    // (No reader can jump in a file without an index.)
                    Err(_) if used && self.reader.lands(self.stream, to).is_ok() => self.anew(to),
                    done => done.map(|to| self.jumped = Some(to).filter(|_| used)).map_err(|e| e.to_string()),
                }
            }
        }

        /// Another reader takes over, from the key picture at or before `to`.
        unsafe fn anew(&mut self, to: i64) -> Result<(), String> {
            let (path, gpu, room) = &self.opened;
            let new = Stills::with(path, gpu.as_ref(), room, Session::start()?)?;
            *self = Stills { used: true, _trim: self._trim.take(), ..new };
            self.reader.jump(to).map(|_| ()).map_err(|e| e.to_string())
        }

        /// The next picture and its time, until the video ends.
        pub fn read(&mut self) -> Result<Option<(Still, i64)>, String> {
            self.used = true;
            let Some(to) = self.jumped.take() else { return self.next() };
            let read = self.next();
            // In an MKV only the first thing done with Windows' reader is sure to be a right jump. Later ones
            // can fail: the next read gives an error, or goes on from where it was, and so does every jump
            // forward after that. Only another reader helps.
            // (Looking is only worth it when much would be read for nothing, or it's past the wanted time.)
            let at = read.as_ref().ok().and_then(|p| p.as_ref()).map(|p| p.1 + self.late);
            let missed = at.is_none_or(|at| !(-10_000..=20_000_000).contains(&(to - at)))
                && unsafe { self.reader.lands(self.stream, to) }.is_ok_and(|(right, sample)| {
                    sample.is_some() && at.is_none_or(|at| if at > to { right + 20_000 < at } else { right > at + 5_000_000 })
                });
            if !missed {
                return read;
            }
            unsafe { self.anew(to)? };
            self.next()
        }

        fn next(&mut self) -> Result<Option<(Still, i64)>, String> {
            let e = |e: windows::core::Error| e.to_string();
            unsafe {
                // (What was read before another reader took over isn't given again.)
                let mut from = i64::MIN;
                loop {
                    let (_, flags, time, sample) = match self.reader.read(self.stream) {
                        Err(_) if self.reader.outgrown.is_some() => {
                            from = self.reader.outgrown.unwrap_or(from);
                            self.opened.1 = None;
                            self.anew(from)?;
                            continue;
                        }
                        Err(_) if ends_at(&self.reader, self.seen) => return Ok(None),
                        read => read.map_err(e)?,
                    };
                    self.seen = self.seen.max(time);
                    if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        return Ok(None);
                    }
                    if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                        self.pictures = self.pictures.again(&self.reader, self.stream).map_err(e)?.into();
                    }
                    if let Some(sample) = sample.filter(|_| time >= from) {
                        return Ok(Some((Still(sample, self.pictures.clone()), time - self.late)));
                    }
                }
            }
        }

        /// The size of its pictures in the file, when upright.
        pub fn whole_size(&self) -> (u32, u32) {
            self.pictures.whole_size()
        }

        /// A picture that was read: its width, its height and its solid B,G,R,X pixels.
        pub fn picture(&self, Still(sample, pictures): &Still) -> Result<(u32, u32, Vec<u8>), String> {
            let (w, h) = pictures.size();
            Ok((w, h, pictures.bgrx(sample)?))
        }
    }

    /// Like `decode`, from `start` (100 ns), for as long as `each` says so.
    pub fn decode_from(path: &std::path::Path, start: i64, mut each: impl FnMut(Vec<u8>, u32, u32, i64) -> bool) -> Result<(), String> {
        let mut video = Stills::open(path, false, &Default::default())?;
        if start > 0 {
            video.jump(start)?;
        }
        while let Some((sample, time)) = video.read()? {
            let (w, h, mut rgba) = video.picture(&sample)?;
            for p in rgba.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            if !each(rgba, w, h, time) {
                break;
            }
        }
        Ok(())
    }
}

/// A camera sample's picture (top-down B,G,R,X rows).
#[cfg(windows)]
pub fn sample_pixels(sample: &windows::Win32::Media::MediaFoundation::IMFSample, w: u32, h: u32, stride: i32) -> Option<Vec<u8>> {
    mf::pixels(sample, w, h, stride).ok()
}

/// Reads the recorded area straight from the graphics card (DXGI desktop duplication): the same
/// picture Windows shows, without the slow screen copy (BitBlt) of the older way. The driver
/// also says which parts of the screen changed and whether the pointer moved, so when nothing in
/// the area changed no picture is taken and nothing is encoded: the previous frame simply lasts
/// longer in the video, which shows exactly the same thing. Fullscreen games are recorded this
/// way too (the older way gives black pictures for them).
#[cfg(windows)]
struct Duplicator {
    from: Source,
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    ctx: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    /// The area's newest pixels, kept on the graphics card.
    latest: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    /// Where latest is copied to be read by the processor (the older, non-direct path).
    staging: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    /// The area's top-left corner on the screen.
    origin: (i32, i32),
    /// The recorded area, relative to its monitor.
    area: Rect,
    meta: Vec<u8>,
    pointer: Option<(i32, i32)>,
    /// `staging` holds a picture.
    has_copy: bool,
    hdr: HdrMode,
    game: bool,
    /// The screen's SDR white and peak in nits while it shows HDR.
    screen_hdr: Option<(f32, f32)>,
    /// Draws on the graphics card (HDR conversion, webcam); made when first needed.
    painter: Option<crate::gpu::Painter>,
    /// The whole screen it reads (see `from_reader`).
    screen: Option<Rect>,
    /// Until when the newest picture of the whole screen is kept, and that picture: a scrolling
    /// capture also asks while nothing moves, and then Windows gives no new one.
    keep_until: Option<Instant>,
    whole: Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
    /// When the newest picture came since the screen was opened. (Before the first, Windows can give an
    /// empty one.)
    newest: Option<Instant>,
}

/// Screenshots asked of a screen reader that runs (a recording): Windows lets a program read each
/// screen through the graphics driver only once at a time, so a second reader can't start.
#[cfg(windows)]
struct Ask {
    id: u64,
    screen: Rect,
    part: Rect,
    /// How an HDR screen becomes normal colours: the mode, and whether it's a game.
    look: (HdrMode, bool),
    reply: std::sync::mpsc::Sender<Vec<u8>>,
}

#[cfg(windows)]
static ASKS: crate::locks::Mutex<Vec<Ask>> = crate::locks::Mutex::new(Vec::new());
/// The screens a reader is open on.
#[cfg(windows)]
static READING: crate::locks::Mutex<Vec<Rect>> = crate::locks::Mutex::new(Vec::new());

/// `part` of `screen` (B,G,R,255 rows) from the reader that has that screen open, with its next
/// picture: None when none is open, or no picture comes within `wait` (nothing at all moves).
#[cfg(windows)]
pub fn from_reader(screen: Rect, part: Rect, wait: Duration) -> Option<Vec<u8>> {
    ask_reader(screen, part, wait, (HdrMode::Auto, false))
}

/// The same with a chosen conversion for a screen showing HDR.
#[cfg(windows)]
fn ask_reader(screen: Rect, part: Rect, wait: Duration, look: (HdrMode, bool)) -> Option<Vec<u8>> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if !READING.lock().ok()?.contains(&screen) {
        return None;
    }
    let (reply, answer) = std::sync::mpsc::channel();
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    ASKS.lock().ok()?.push(Ask { id, screen, part, look, reply });
    let got = answer.recv_timeout(wait).ok();
    if let Ok(mut asks) = ASKS.lock() {
        asks.retain(|a| a.id != id);
    }
    got
}

/// Where the pictures come from.
#[cfg(windows)]
enum Source {
    /// (None: it couldn't be opened again.)
    Screen(Option<windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication>, windows::Win32::Graphics::Dxgi::IDXGIOutput1),
    Window(WindowPictures),
}

/// One window's own pictures, as Windows puts them on the screen (Windows.Graphics.Capture): nothing
/// behind it or in front of it, also for a program that runs as administrator.
#[cfg(windows)]
struct WindowPictures {
    window: PickedWindow,
    device: windows::Graphics::DirectX::Direct3D11::IDirect3DDevice,
    pool: windows::Graphics::Capture::Direct3D11CaptureFramePool,
    session: windows::Graphics::Capture::GraphicsCaptureSession,
    size: windows::Graphics::SizeInt32,
}

/// Keep Windows' COM (its MTA) until Sharecrab ends. It would end with the last thread that asked
/// for it, and the libraries behind a window's pictures would be unloaded: a crash, also when that
/// is just after the last picture, as they still work on their own threads then.
#[cfg(windows)]
pub(crate) fn keep_com() {
    static KEPT: std::sync::Once = std::sync::Once::new();
    KEPT.call_once(|| {
        let _ = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() };
    });
}

/// What Windows' own pictures of a window or a screen come with.
#[cfg(windows)]
type Filmed = (
    windows::Graphics::DirectX::Direct3D11::IDirect3DDevice,
    windows::Graphics::Capture::Direct3D11CaptureFramePool,
    windows::Graphics::Capture::GraphicsCaptureSession,
    windows::Graphics::SizeInt32,
);

/// Let Windows bring the pictures of a window or a screen to this graphics device, without the
/// pointer. `set` has the last word before the first one.
#[cfg(windows)]
pub(crate) fn film(
    device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
    item: &windows::Graphics::Capture::GraphicsCaptureItem,
    set: impl FnOnce(&windows::Graphics::Capture::Direct3D11CaptureFramePool, &windows::Graphics::Capture::GraphicsCaptureSession) -> windows::core::Result<()>,
) -> windows::core::Result<Filmed> {
    use windows::core::Interface;
    use windows::Graphics::{Capture::Direct3D11CaptureFramePool, DirectX::DirectXPixelFormat};
    use windows::Win32::{Graphics::Dxgi::IDXGIDevice, System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice};
    let device = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)? }.cast()?;
    let size = item.Size()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
    let session = pool.CreateCaptureSession(item)?;
    session.SetIsCursorCaptureEnabled(false)?;
    set(&pool, &session)?;
    session.StartCapture()?;
    Ok((device, pool, session, size))
}

/// A graphics device of one's own.
#[cfg(windows)]
pub(crate) fn graphics() -> Option<(windows::Win32::Graphics::Direct3D11::ID3D11Device, windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext)> {
    Duplicator::device(None, false)
}

#[cfg(windows)]
impl WindowPictures {
    fn new(window: PickedWindow, device: &windows::Win32::Graphics::Direct3D11::ID3D11Device) -> windows::core::Result<WindowPictures> {
        use windows::Graphics::Capture::GraphicsCaptureItem;
        use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
        keep_com();
        let item: GraphicsCaptureItem = unsafe { windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(windows::Win32::Foundation::HWND(window.hwnd as _))? };
        let (device, pool, session, size) = film(device, &item, |_, session| {
            // No coloured frame around the window on the screen (Windows 10 always shows it).
            let _ = session.SetIsBorderRequired(false);
            Ok(())
        })?;
        Ok(WindowPictures { window, device, pool, session, size })
    }
}

#[cfg(windows)]
impl Drop for WindowPictures {
    fn drop(&mut self) {
        // The window closed this moment: while Windows is still taking it away, closing the session
        // never returns.
        if !self.window.shown() {
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[cfg(windows)]
impl Drop for Duplicator {
    fn drop(&mut self) {
        if let (Some(s), Ok(mut r)) = (self.screen, READING.lock()) {
            if let Some(i) = r.iter().position(|x| *x == s) {
                r.remove(i);
            }
        }
    }
}

/// A window's picture (see `WindowPictures`).
#[cfg(windows)]
pub fn window_picture(window: PickedWindow, frame: Rect, cursor: bool) -> Option<image::RgbaImage> {
    let mut d = Duplicator::of_window(window, frame, false)?;
    let mut ok = false;
    let mut g = crate::capture::GdiGrabber::new(frame.w, frame.h)?;
    let mut px = g.compose(d.origin.0, d.origin.1, cursor, |bits| ok = d.read(bits)).to_vec();
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
        p[3] = 255;
    }
    image::RgbaImage::from_raw(frame.w as u32, frame.h as u32, px).filter(|_| ok)
}

#[cfg(windows)]
impl Duplicator {
    /// The window's pictures when one is wanted; the screen's otherwise, or when Windows can't give them.
    fn open(area: Rect, window: Option<PickedWindow>, video: bool) -> Option<Duplicator> {
        if let Some(w) = window {
            let d = Self::of_window(w, area, video);
            if d.is_some() {
                return d;
            }
            crate::applog::line("The window couldn't be recorded by itself: the screen is recorded there.");
        }
        Self::new(area, video)
    }

    /// Returns once the first picture is there. None: Windows gives none (a minimised window).
    fn of_window(window: PickedWindow, area: Rect, video: bool) -> Option<Duplicator> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::ID3D11Multithread;
        let (device, ctx) = Self::device(None, video)?;
        // Windows brings the pictures from its own threads.
        let mt: ID3D11Multithread = device.cast().ok()?;
        let _ = unsafe { mt.SetMultithreadProtected(true) };
        let pictures = WindowPictures::new(window, &device).ok()?;
        let mut d = Self::with(Source::Window(pictures), device, ctx, (area.x, area.y), Rect { x: 0, y: 0, ..area }, None)?;
        d.blank();
        let until = Instant::now() + Duration::from_secs(1);
        while !d.has_copy && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
            d.poll_window(false);
        }
        d.has_copy.then_some(d)
    }

    fn device(adapter: Option<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>, video: bool) -> Option<(windows::Win32::Graphics::Direct3D11::ID3D11Device, windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext)> {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN};
        use windows::Win32::Graphics::Direct3D11::*;
        let (mut device, mut ctx) = (None, None);
        let kind = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
        let flags = if video { D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT } else { D3D11_CREATE_DEVICE_BGRA_SUPPORT };
        unsafe { D3D11CreateDevice(adapter, kind, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx)).ok()? };
        Some((device?, ctx?))
    }

    /// `area` is relative to where the pictures come from, `origin` is on the screen.
    fn with(
        from: Source,
        device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
        ctx: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        origin: (i32, i32),
        area: Rect,
        screen_hdr: Option<(f32, f32)>,
    ) -> Option<Duplicator> {
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
        let latest = gpu_texture(&device, area.w as u32, area.h as u32, false)?;
        let sd = D3D11_TEXTURE2D_DESC {
            Width: area.w as u32,
            Height: area.h as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging: Option<ID3D11Texture2D> = None;
        unsafe { device.CreateTexture2D(&sd, None, Some(&mut staging)).ok()? };
        Some(Duplicator { from, device, ctx, latest, staging: staging?, origin, area, meta: Vec::new(), pointer: None, has_copy: false, hdr: HdrMode::default(), game: false, screen_hdr, painter: None, screen: None, keep_until: None, whole: None, newest: None })
    }

    fn is_window(&self) -> bool {
        matches!(self.from, Source::Window(_))
    }

    /// The newest picture all black: what the window doesn't cover stays that way.
    fn blank(&self) {
        let black = vec![0u8; (self.area.w * self.area.h * 4) as usize];
        unsafe { self.ctx.UpdateSubresource(&self.latest, 0, None, black.as_ptr() as *const _, self.area.w as u32 * 4, 0) };
    }

    /// `poll` for a window. It can move and change its size meanwhile; the recording keeps its own.
    fn poll_window(&mut self, cursor: bool) -> bool {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
        let Source::Window(w) = &mut self.from else { return false };
        let offset = w.window.offset;
        if let Some(at) = crate::capture::window_rect_raw(w.window.hwnd as _) {
            self.origin = (at.x + offset.0, at.y + offset.1);
        }
        let mut newest = None;
        while let Ok(f) = w.pool.TryGetNextFrame() {
            newest = Some(f);
        }
        let mut hit = false;
        if let Some(f) = newest {
            let size = f.ContentSize().unwrap_or(w.size);
            let tex = f.Surface().and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>()).and_then(|a| unsafe { a.GetInterface::<ID3D11Texture2D>() });
            let resized = size != w.size;
            if resized {
                w.size = size;
                let _ = w.pool.Recreate(&w.device, windows::Graphics::DirectX::DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size);
                self.blank();
            }
            if let Ok(tex) = tex {
                let mut d = D3D11_TEXTURE2D_DESC::default();
                unsafe { tex.GetDesc(&mut d) };
                let right = (offset.0 + self.area.w).min(size.Width).min(d.Width as i32);
                let bottom = (offset.1 + self.area.h).min(size.Height).min(d.Height as i32);
                if right > offset.0 && bottom > offset.1 {
                    let bx = D3D11_BOX { left: offset.0 as u32, top: offset.1 as u32, front: 0, right: right as u32, bottom: bottom as u32, back: 1 };
                    unsafe { self.ctx.CopySubresourceRegion(&self.latest, 0, 0, 0, 0, &tex, 0, Some(&bx)) };
                    self.has_copy = true;
                    hit = true;
                }
            }
        }
        if cursor {
            let now = crate::capture::cursor_top_left().map(|(x, y)| (x - self.origin.0, y - self.origin.1));
            let near = |q: Option<(i32, i32)>| q.is_some_and(|(x, y)| self.touches(x, y, 64, 64));
            hit |= now != self.pointer && (near(now) || near(self.pointer));
            self.pointer = now;
        }
        hit
    }

    /// For an area inside one unrotated monitor; None otherwise (the older way is used then).
    /// `video`: a device Windows' video pipeline can use too (for the direct path).
    fn new(area: Rect, video: bool) -> Option<Duplicator> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::ID3D11Multithread;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED};
        use windows::Win32::Graphics::Dxgi::*;
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let mut ai = 0;
            while let Ok(adapter) = factory.EnumAdapters1(ai) {
                ai += 1;
                let mut oi = 0;
                while let Ok(output) = adapter.EnumOutputs(oi) {
                    oi += 1;
                    let Ok(desc) = output.GetDesc() else { continue };
                    let r = desc.DesktopCoordinates;
                    let mon = Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top };
                    let inside = area.x >= mon.x && area.y >= mon.y && area.x + area.w <= mon.x + mon.w && area.y + area.h <= mon.y + mon.h;
                    if !inside {
                        continue;
                    }
                    if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED {
                        return None;
                    }
                    let (device, ctx) = Self::device(Some(&adapter.cast().ok()?), video)?;
                    if video {
                        // Windows' video pipeline uses the device from its own threads too.
                        let mt: ID3D11Multithread = device.cast().ok()?;
                        let _ = mt.SetMultithreadProtected(true);
                    }
                    let output1: IDXGIOutput1 = output.cast().ok()?;
                    let (dup, screen_hdr) = open_screen(&output1, &device)?;
                    let rel = Rect { x: area.x - mon.x, y: area.y - mon.y, w: area.w, h: area.h };
                    let mut d = Self::with(Source::Screen(Some(dup), output1), device, ctx, (area.x, area.y), rel, screen_hdr)?;
                    d.screen = Some(mon);
                    if let Ok(mut r) = READING.lock() {
                        r.push(mon);
                    }
                    return Some(d);
                }
            }
            None
        }
    }

    /// Did anything in the area (or the pointer over it, when it's recorded) change since the
    /// last call? A changed area is copied (on the graphics card) to be read with `read`.
    /// None: duplication stopped working (screen mode change, secure desktop...).
    fn poll(&mut self, cursor: bool) -> Option<bool> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::*;
        let Source::Screen(dup, _) = &self.from else { return Some(self.poll_window(cursor)) };
        let dup = dup.clone()?;
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            match dup.AcquireNextFrame(0, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    // Nothing new on the screen: a screenshot inside the recorded area has its picture.
                    if self.has_copy && self.asked() {
                        let a = self.area;
                        let (x, y) = self.origin;
                        // (On an HDR screen `latest` has the recording's colours: its source has all of them.)
                        let source = if self.screen_hdr.is_some() { self.painter.as_ref().and_then(|p| p.last_hdr()) } else { None };
                        let newest = source.unwrap_or_else(|| self.latest.clone());
                        self.answer_asks(&newest, Rect { x, y, w: a.w, h: a.h });
                    }
                    self.note_asks();
                    if let (Some(whole), Some(screen)) = (self.whole.clone(), self.screen) {
                        self.answer_asks(&whole, screen);
                    }
                    if self.whole.is_none() && self.newest.is_some_and(|at| Duplicator::still(at, Instant::now())) && self.asked() {
                        // A screen that is opened again gives its picture, however still it is. (A
                        // screenshot can have it open for a moment. `newest` is None then: only once.)
                        drop(dup);
                        for _ in 0..10 {
                            let open = self.reopen();
                            std::thread::sleep(Duration::from_millis(10));
                            if open {
                                break;
                            }
                        }
                        return self.poll(cursor);
                    }
                    return Some(false);
                }
                Err(_) => return None,
            }
            let tex = res.and_then(|r| r.cast::<ID3D11Texture2D>().ok());
            self.note_asks();
            if info.LastPresentTime != 0 {
                self.newest = Some(Instant::now());
            }
            if let (Some(tex), Some(screen), true) = (&tex, self.screen, self.newest.is_some()) {
                self.answer_asks(tex, screen);
                self.keep_whole(tex);
            }
            let mut hit = false;
            if info.LastPresentTime != 0 {
                hit = !self.has_copy || self.area_changed(&dup, info.TotalMetadataBufferSize as usize);
                if hit {
                    if let Some(tex) = tex {
                        let a = self.area;
                        let bx = D3D11_BOX { left: a.x as u32, top: a.y as u32, front: 0, right: (a.x + a.w) as u32, bottom: (a.y + a.h) as u32, back: 1 };
                        let mut d = D3D11_TEXTURE2D_DESC::default();
                        tex.GetDesc(&mut d);
                        if d.Format == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT {
                            let (white, peak) = self.screen_hdr.unwrap_or((200.0, 1000.0));
                            let t = crate::gpu::Tone::new(self.hdr, self.game, white, peak);
                            let latest = self.latest.clone();
                            if let Some(p) = self.painter() {
                                p.tone(&tex, &bx, &latest, t);
                            }
                        } else {
                            self.ctx.CopySubresourceRegion(&self.latest, 0, 0, 0, 0, &tex, 0, Some(&bx));
                        }
                        self.has_copy = true;
                    }
                }
            }
            if cursor && info.LastMouseUpdateTime != 0 {
                let p = info.PointerPosition;
                let now = p.Visible.as_bool().then_some((p.Position.x, p.Position.y));
                // The pointer drawn before or after this move overlaps the area (64 px covers
                // the largest standard pointer).
                let near = |q: Option<(i32, i32)>| q.is_some_and(|(x, y)| self.touches(x, y, 64, 64));
                if now != self.pointer && (near(now) || near(self.pointer)) {
                    hit = true;
                }
                self.pointer = now;
            }
            let _ = dup.ReleaseFrame();
            Some(hit)
        }
    }

    /// Give the screenshots asked of this screen (see `from_reader`) whose part `tex` holds their
    /// picture: `tex` shows `shows` (on the desktop), the whole screen or the recorded area. One of
    /// a screen showing HDR gets the screenshot's own colour conversion.
    unsafe fn answer_asks(&mut self, tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D, shows: Rect) {
        let Some(screen) = self.screen else { return };
        let held = |a: &Ask| a.screen == screen && a.part.x >= shows.x && a.part.y >= shows.y && a.part.x + a.part.w <= shows.x + shows.w && a.part.y + a.part.h <= shows.y + shows.h;
        let asks: Vec<Ask> = match ASKS.lock() {
            Ok(mut a) if a.iter().any(held) => {
                let (mine, rest) = std::mem::take(&mut *a).into_iter().partition(held);
                *a = rest;
                mine
            }
            _ => return,
        };
        let (white, peak) = self.screen_hdr.unwrap_or((200.0, 1000.0));
        let (device, ctx) = (self.device.clone(), self.ctx.clone());
        for a in asks {
            let at = Rect { x: a.part.x - shows.x, y: a.part.y - shows.y, w: a.part.w, h: a.part.h };
            let tone = crate::gpu::Tone::new(a.look.0, a.look.1, white, peak);
            if let Some(px) = cut_out(&device, &ctx, tex, at, tone, || self.painter()) {
                let _ = a.reply.send(px);
            }
        }
    }

    /// Keep whole pictures for the next 3 s if one is asked for now.
    fn note_asks(&mut self) {
        if self.asked() {
            self.keep_until = Some(Instant::now() + Duration::from_secs(3));
        } else if self.keep_until.is_some_and(|t| t <= Instant::now()) {
            (self.keep_until, self.whole) = (None, None);
        }
    }

    unsafe fn keep_whole(&mut self, tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D) {
        use windows::Win32::Graphics::Direct3D11::*;
        if self.keep_until.is_none() {
            return;
        }
        if self.whole.is_none() {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut d);
            let d = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, CPUAccessFlags: 0, MiscFlags: 0, ..d };
            let _ = self.device.CreateTexture2D(&d, None, Some(&mut self.whole));
        }
        if let Some(whole) = &self.whole {
            self.ctx.CopyResource(whole, tex);
        }
    }

    /// Whether a screen whose newest picture came `at` stands still now. (Pictures of a film are up to 42 ms apart.)
    fn still(at: Instant, now: Instant) -> bool {
        now.saturating_duration_since(at) >= Duration::from_millis(100)
    }

    /// A screenshot waits for this screen's picture (see `from_reader`).
    fn asked(&self) -> bool {
        self.screen.is_some_and(|s| ASKS.lock().is_ok_and(|a| a.iter().any(|a| a.screen == s)))
    }

    /// The driver's lists of moved and redrawn rectangles touch the area.
    unsafe fn area_changed(&mut self, dup: &windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication, need: usize) -> bool {
        use windows::Win32::Graphics::Dxgi::*;
        if need == 0 {
            return true; // a new picture without details: assume the area changed
        }
        if self.meta.len() < need {
            self.meta.resize(need, 0);
        }
        let mut used = 0u32;
        if dup.GetFrameMoveRects(need as u32, self.meta.as_mut_ptr() as *mut DXGI_OUTDUPL_MOVE_RECT, &mut used).is_err() {
            return true;
        }
        let moves = std::slice::from_raw_parts(self.meta.as_ptr() as *const DXGI_OUTDUPL_MOVE_RECT, used as usize / std::mem::size_of::<DXGI_OUTDUPL_MOVE_RECT>());
        for m in moves {
            let d = m.DestinationRect;
            let (w, h) = (d.right - d.left, d.bottom - d.top);
            if self.touches(d.left, d.top, w, h) || self.touches(m.SourcePoint.x, m.SourcePoint.y, w, h) {
                return true;
            }
        }
        used = 0;
        if dup.GetFrameDirtyRects(need as u32, self.meta.as_mut_ptr() as *mut windows::Win32::Foundation::RECT, &mut used).is_err() {
            return true;
        }
        let rects = std::slice::from_raw_parts(self.meta.as_ptr() as *const windows::Win32::Foundation::RECT, used as usize / std::mem::size_of::<windows::Win32::Foundation::RECT>());
        rects.iter().any(|r| self.touches(r.left, r.top, r.right - r.left, r.bottom - r.top))
    }

    fn touches(&self, x: i32, y: i32, w: i32, h: i32) -> bool {
        let a = self.area;
        x < a.x + a.w && y < a.y + a.h && x + w > a.x && y + h > a.y
    }

    /// Start reading again after the screen stopped being readable (a mode change, a
    /// Windows security prompt...), on the same device. False while it still can't.
    fn reopen(&mut self) -> bool {
        let Source::Screen(dup, output) = &mut self.from else { return false };
        // (Windows opens a screen only once for a program.)
        *dup = None;
        (self.whole, self.newest) = (None, None);
        match unsafe { open_screen(output, &self.device) } {
            Some((new, hdr)) => {
                *dup = Some(new);
                self.screen_hdr = hdr;
                true
            }
            None => false,
        }
    }

    fn painter(&mut self) -> Option<&mut crate::gpu::Painter> {
        if self.painter.is_none() {
            self.painter = crate::gpu::Painter::new(&self.device).ok();
        }
        self.painter.as_mut()
    }

    /// The older screen copy's picture as the newest one. While nothing at all moves on the
    /// screen, the driver gives none, not even a first one. The driver's next one replaces it.
    fn stand_in(&mut self) -> bool {
        let Some(mut g) = crate::capture::GdiGrabber::new(self.area.w, self.area.h) else { return false };
        let px = g.grab(self.origin.0, self.origin.1, false);
        if self.screen_hdr.is_some() {
            crate::applog::line("Recording: nothing moves, so the first picture has Windows' normal colours instead of HDR.");
        }
        unsafe { self.ctx.UpdateSubresource(&self.latest, 0, None, px.as_ptr() as *const _, self.area.w as u32 * 4, 0) };
        true
    }

    /// Copy the area's newest picture (top-down B,G,R,X rows) into `dst`.
    fn read(&mut self, dst: &mut [u8]) -> bool {
        if !self.has_copy {
            return false;
        }
        let latest = self.latest.clone();
        self.read_from(&latest, dst)
    }

    /// The same for any picture of the area's size on the card.
    fn read_from(&mut self, from: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D, dst: &mut [u8]) -> bool {
        use windows::Win32::Graphics::Direct3D11::*;
        unsafe {
            self.ctx.CopyResource(&self.staging, from);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            if self.ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).is_err() {
                return false;
            }
            let (w, h) = (self.area.w as usize, self.area.h as usize);
            let row = w * 4;
            let pitch = m.RowPitch as usize;
            let src = std::slice::from_raw_parts(m.pData as *const u8, pitch * (h - 1) + row);
            for y in 0..h {
                dst[y * row..][..row].copy_from_slice(&src[y * pitch..][..row]);
            }
            self.ctx.Unmap(&self.staging, 0);
            true
        }
    }
}
/// Where the screens are that show HDR now, asked again after a few seconds.
#[cfg(windows)]
pub fn hdr_screens() -> Vec<Rect> {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::*;
    static KNOWN: crate::locks::Mutex<Option<(Instant, Vec<Rect>)>> = crate::locks::Mutex::new(None);
    let mut known = match KNOWN.lock() {
        Ok(k) => k,
        Err(_) => return Vec::new(),
    };
    if known.as_ref().is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(5)) {
        let mut v = Vec::new();
        unsafe {
            if let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() {
                let mut ai = 0;
                while let Ok(a) = f.EnumAdapters1(ai) {
                    ai += 1;
                    let mut oi = 0;
                    while let Ok(o) = a.EnumOutputs(oi) {
                        oi += 1;
                        let (Ok(d), Ok(o1)) = (o.GetDesc(), o.cast::<IDXGIOutput1>()) else { continue };
                        if crate::gpu::hdr_state(&o1).is_some() {
                            let r = d.DesktopCoordinates;
                            v.push(Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top });
                        }
                    }
                }
            }
        }
        *known = Some((Instant::now(), v));
    }
    known.as_ref().map(|(_, v)| v.clone()).unwrap_or_default()
}

/// The screens showing HDR that overlap `area`, as normal colours: where, and the picture (B,G,R,X
/// rows). Screenshots use it, because the older screen copy has washed-out or cut-off colours
/// there. Empty (and quick: the answer is kept for a few seconds) when no screen shows HDR.
#[cfg(windows)]
pub fn hdr_parts(area: Rect, mode: HdrMode, game: bool) -> Vec<(Rect, Vec<u8>)> {
    let mut out = Vec::new();
    for (screen, part) in hdr_screens().iter().filter_map(|s| Some((*s, s.intersect(&area)?))) {
        // A recording that reads this screen has its picture: a second reader can't start.
        if let Some(px) = ask_reader(screen, part, Duration::from_millis(500), (mode, game)) {
            out.push((part, px));
            continue;
        }
        let Some(mut d) = Duplicator::new(part, false) else { continue };
        d.hdr = mode;
        d.game = game;
        for _ in 0..25 {
            if d.poll(false).is_none() || d.has_copy {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut px = vec![0u8; (part.w * part.h * 4) as usize];
        if d.screen_hdr.is_some() && d.read(&mut px) {
            out.push((part, px));
        }
    }
    out
}

/// Start reading a screen. One that shows HDR is asked for its full-range picture (Windows' own
/// conversion to normal colours would cut it down first); its SDR white and peak come along.
#[cfg(windows)]
unsafe fn open_screen(
    output: &windows::Win32::Graphics::Dxgi::IDXGIOutput1,
    device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
) -> Option<(windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication, Option<(f32, f32)>)> {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT};
    if let Some(hdr) = crate::gpu::hdr_state(output) {
        if let Ok(o5) = output.cast::<windows::Win32::Graphics::Dxgi::IDXGIOutput5>() {
            if let Ok(d) = o5.DuplicateOutput1(device, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM]) {
                return Some((d, Some(hdr)));
            }
        }
    }
    output.DuplicateOutput(device).ok().map(|d| (d, None))
}

/// A picture-sized texture on the graphics card: for the newest picture, the frames handed to the
/// encoder, or (`gdi`) the small patch the pointer is drawn on.
#[cfg(windows)]
fn gpu_texture(device: &windows::Win32::Graphics::Direct3D11::ID3D11Device, w: u32, h: u32, gdi: bool) -> Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D> {
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: if gdi { D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32 } else { 0 },
    };
    let mut t: Option<ID3D11Texture2D> = None;
    unsafe { device.CreateTexture2D(&d, None, Some(&mut t)).ok()? };
    t
}

/// The part `at` of a screen's picture as B,G,R,255 rows. A picture with HDR's range (from a
/// screen showing HDR) is converted with `tone`, on the graphics card.
#[cfg(windows)]
unsafe fn cut_out<'a>(
    device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
    ctx: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    at: Rect,
    tone: crate::gpu::Tone,
    painter: impl FnOnce() -> Option<&'a mut crate::gpu::Painter>,
) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT};
    let mut td = D3D11_TEXTURE2D_DESC::default();
    tex.GetDesc(&mut td);
    if at.x < 0 || at.y < 0 || at.w <= 0 || at.h <= 0 || at.x + at.w > td.Width as i32 || at.y + at.h > td.Height as i32 {
        return None;
    }
    let (w, h) = (at.w as u32, at.h as u32);
    let bx = D3D11_BOX { left: at.x as u32, top: at.y as u32, front: 0, right: at.x as u32 + w, bottom: at.y as u32 + h, back: 1 };
    let sd = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0, ..td };
    let mut staging: Option<ID3D11Texture2D> = None;
    device.CreateTexture2D(&sd, None, Some(&mut staging)).ok()?;
    let staging = staging?;
    match td.Format {
        DXGI_FORMAT_B8G8R8A8_UNORM => ctx.CopySubresourceRegion(&staging, 0, 0, 0, 0, tex, 0, Some(&bx)),
        DXGI_FORMAT_R16G16B16A16_FLOAT => {
            let normal = gpu_texture(device, w, h, false)?;
            if !painter()?.tone_apart(tex, &bx, &normal, tone) {
                return None;
            }
            ctx.CopyResource(&staging, &normal);
        }
        _ => return None,
    }
    let mut m = D3D11_MAPPED_SUBRESOURCE::default();
    ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).ok()?;
    let (row, pitch) = (w as usize * 4, m.RowPitch as usize);
    let src = std::slice::from_raw_parts(m.pData as *const u8, pitch * (h as usize - 1) + row);
    let mut out = Vec::with_capacity(row * h as usize);
    for line in src.chunks(pitch) {
        out.extend_from_slice(&line[..row]);
    }
    ctx.Unmap(&staging, 0);
    for p in out.chunks_exact_mut(4) {
        p[3] = 255;
    }
    Some(out)
}

/// How many holders a texture has right now (COM reference count). A pool texture only we
/// hold has 1: the encoder is done with it and it can take the next picture.
#[cfg(windows)]
fn holders(tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D) -> u32 {
    use windows::core::Interface;
    unsafe {
        let raw = tex.as_raw();
        let vt = *(raw as *const *const windows::core::IUnknown_Vtbl);
        let n = ((*vt).AddRef)(raw);
        ((*vt).Release)(raw);
        n.saturating_sub(1)
    }
}

/// The pointer's ring in a recording of the area at `origin`; None without a highlight.
#[cfg(windows)]
pub(crate) fn ring_in(on: bool, origin: (i32, i32)) -> Option<Ring> {
    if !on {
        return None;
    }
    let ((x, y), held) = crate::webcam::pointer()?;
    let scale = crate::capture::dpi_at(x, y) as f32 / 96.0;
    Some(Ring { at: (x - origin.0, y - origin.1), look: RingLook { held, scale } })
}

/// Keeps a loop at its frame rate; when it falls far behind (or was paused) it starts over from
/// now instead of catching up in a rush.
pub struct Pace {
    frame: Duration,
    next: Instant,
}

impl Pace {
    pub fn new(frame: Duration) -> Pace {
        Pace { frame, next: Instant::now() }
    }

    pub fn wait(&mut self) {
        let now = Instant::now();
        if self.next > now {
            std::thread::sleep(self.next - now);
        } else if now - self.next > self.frame * 2 {
            self.next = now;
        }
        self.next += self.frame;
    }
}

/// Frames handed to the encoder at once (each a picture on the graphics card).
#[cfg(windows)]
const GPU_POOL: usize = 8;

/// The direct path for MP4: the picture never leaves the graphics card. The driver's newest
/// picture of the area is copied (on the card) into a frame texture, the pointer is drawn into a
/// small patch of it, and the texture goes to Windows' encoder, which converts and encodes it on
/// the card too. Unchanged moments still cost nothing. Returns once the encoder is ready, or with
/// the reason this path can't be used (the processor path is used then).
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn start_direct(area: Rect, fps: u32, cursor: bool, game: bool, out: PathBuf, bitrate_kbps: u32, audio: crate::audio::AudioPlan, extras: Extras) -> Result<NativeRec, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let clock = Arc::new(RecClock::default());
    let clock2 = clock.clone();
    let discard = Arc::new(AtomicBool::new(false));
    let exact: ExactSlot = Default::default();
    let (discard2, exact2) = (discard.clone(), exact.clone());
    let dropped = Arc::new(AtomicU64::new(0));
    let unchanged = Arc::new(AtomicU64::new(0));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<String, String>>();
    let (stop2, dropped2, unchanged2) = (stop.clone(), dropped.clone(), unchanged.clone());
    let handle = std::thread::Builder::new()
        .name("recorder-direct".into())
        .spawn(move || {
            crate::faults::part_of(crate::faults::Code::Record);
            record_direct(area, fps, cursor, game, &out, bitrate_kbps, stop2, dropped2, unchanged2, ready_tx, audio, clock2, extras, exact2, discard2)
        })
        .map_err(|e| e.to_string())?;
    match ready_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(name)) => Ok(NativeRec { exact, stop, discard, clock, capture: None, encoder: Some(handle), dropped, unchanged, encoder_name: name }),
        Ok(Err(e)) => {
            let _ = handle.join();
            Err(e)
        }
        Err(_) => {
            stop.store(true, Ordering::SeqCst);
            Err("the direct recorder didn't start".into())
        }
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn record_direct(
    area: Rect,
    fps: u32,
    cursor: bool,
    game: bool,
    out: &Path,
    bitrate_kbps: u32,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    unchanged: Arc<AtomicU64>,
    ready: std::sync::mpsc::Sender<Result<String, String>>,
    audio: crate::audio::AudioPlan,
    clock: Arc<RecClock>,
    extras: Extras,
    exact_slot: ExactSlot,
    discard: Arc<AtomicBool>,
) -> Result<Written, String> {
    let fail = |e: String| {
        let _ = ready.send(Err(e.clone()));
        Err(e)
    };
    let _session = match mf::Session::start() {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let mut d = match Direct::open(area, cursor, game, &extras) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    let (w, h) = d.size;
    if extras.h265 && !h265_works(Some(d.device()), w, h, fps, bitrate_kbps) {
        return fail(NO_H265.into());
    }
    let writer = match mf::manager_for(d.device()).and_then(|m| mf::Writer::with(mf::Target::File(out), w, h, fps, bitrate_kbps, Some((d.device().clone(), m)), audio.sources().len(), extras.setup())) {
        Ok(wr) => wr,
        Err(e) => return fail(e),
    };
    let _ = ready.send(Ok(format!("{} — direct from the graphics card", writer.encoder_name())));

    let frame = Duration::from_nanos(1_000_000_000 / fps as u64);
    // The exact copy gets each whole picture too.
    let mut exact = extras.exact.clone().and_then(|p| Exact::start(p, w, h, &exact_slot, discard));
    clock.begin();
    // Sound on the same clock as the picture.
    let (sound_tx, sound_rx) = std::sync::mpsc::channel::<crate::sound::Chunk>();
    let sound = (!audio.sources().is_empty()).then(|| crate::audio::start(&audio, clock.clone(), sound_tx, Some(out.with_extension(""))));
    let mut pace = Pace::new(frame);
    let mut last_time: i64 = -1;
    let mut last_taken: Option<Instant> = None;
    let mut pending: Option<(windows::Win32::Media::MediaFoundation::IMFSample, i64)> = None;
    let (mut count, mut lost) = (0u64, None);
    let mut result: Result<(), String> = Ok(());
    let begun = Instant::now();
    while goes_on(&stop, last_time >= 0, begun) && result.is_ok() {
        pace.wait();
        write_sound(&writer, &sound_rx, &mut lost);
        if held(&clock, &stop, last_time >= 0) {
            // Right after the pause a fresh picture is taken.
            last_taken = None;
            d.answer();
            continue;
        }
        let Some(changed) = d.changed() else {
            // Not readable for a moment (a Windows prompt, a mode change): the last picture
            // simply lasts until it is again.
            d.reopen();
            unchanged.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let refresh = last_taken.is_none_or(|at| at.elapsed() >= REFRESH_AT_LEAST);
        if !d.ready() || (!changed && !refresh) {
            unchanged.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let Some(tex) = d.draw() else {
            dropped.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let t = clock.ticks().max(last_time + 1);
        last_time = t;
        last_taken = Some(Instant::now());
        let sample = match mf::texture_sample(&tex, t) {
            Ok(s) => s,
            Err(e) => {
                result = Err(e);
                break;
            }
        };
        if let Some(x) = exact.as_mut() {
            if let Some(mut px) = x.buffer((w * h * 4) as usize) {
                if d.read_whole(&mut px) {
                    x.send(px, t);
                }
            }
        }
        // Each picture is written once the next one arrives, lasting exactly until then.
        if let Some((p, pt)) = pending.replace((sample, t)) {
            result = writer.write_sample(&p, t - pt);
            count += 1;
        }
    }
    let end = clock.ticks().max(last_time + 1);
    if let Some(x) = exact.as_mut() {
        x.end(end);
    }
    if let Some(s) = sound {
        s.finish();
    }
    write_sound(&writer, &sound_rx, &mut lost);
    if let Some((p, pt)) = pending.take() {
        if result.is_ok() {
            result = writer.write_sample(&p, (end - pt).max(1));
            count += 1;
        }
    }
    written(result, writer.end(), count, lost)
}

/// The direct path's pictures: the screen (or a window), webcam, ring and pointer come together on
/// the graphics card and become a video picture there. Recordings and replay use it.
#[cfg(windows)]
pub struct Direct {
    size: (u32, u32),
    cursor: bool,
    highlight: bool,
    camera: Option<Arc<Camera>>,
    pool: Vec<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
    /// Where screen, webcam and pointer come together.
    whole: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    patch: Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
    cam_seq: u64,
    cam_now: u64,
    ring_was: Option<Ring>,
    ring_now: Option<Ring>,
    ring_look: Option<RingLook>,
    /// The width of the ring's picture.
    ring_side: u32,
    stood_in: bool,
    stand_in_at: Option<Instant>,
    d: Duplicator,
    _trim: mf::Trim,
}

/// The pointer is drawn into a square of this size.
#[cfg(windows)]
const PATCH: u32 = 256;

#[cfg(windows)]
impl Direct {
    pub fn open(area: Rect, cursor: bool, game: bool, extras: &Extras) -> Result<Direct, String> {
        let Some(mut d) = Duplicator::open(area, extras.window, true) else {
            return Err("the screen can't be read through the graphics card here".into());
        };
        d.hdr = extras.hdr;
        d.game = game;
        // The card turns the picture into a video picture (and draws the webcam); without that the
        // processor does it.
        if d.painter().is_none() {
            return Err("the graphics card can't convert the picture here".into());
        }
        let (w, h) = (area.w as u32, area.h as u32);
        let pool: Vec<_> = (0..GPU_POOL).filter_map(|_| d.painter().and_then(|p| p.video_texture(w, h))).collect();
        let whole = gpu_texture(&d.device, w, h, false);
        let patch = gpu_texture(&d.device, PATCH, PATCH, true);
        let Some(whole) = whole.filter(|_| pool.len() >= 3 && (!cursor || patch.is_some())) else {
            return Err("not enough graphics memory for the direct path".into());
        };
        if !d.painter().is_some_and(|p| p.to_video(&whole, &pool[0], w, h)) {
            return Err("the graphics card can't make video pictures here".into());
        }
        Ok(Direct {
            size: (w, h),
            cursor,
            highlight: extras.highlight,
            camera: extras.camera.clone(),
            pool,
            whole,
            patch,
            cam_seq: 0,
            cam_now: 0,
            ring_was: None,
            ring_now: None,
            ring_look: None,
            ring_side: 0,
            stood_in: false,
            stand_in_at: None,
            _trim: mf::Trim(d.device.clone()),
            d,
        })
    }

    pub fn device(&self) -> &windows::Win32::Graphics::Direct3D11::ID3D11Device {
        &self.d.device
    }

    /// Something in the picture changed since the last call. None: it can't be read now.
    pub fn changed(&mut self) -> Option<bool> {
        let mut changed = self.d.poll(self.cursor)?;
        // A new webcam picture is a change too.
        self.cam_now = self.camera.as_ref().map(|c| c.seq()).unwrap_or(0);
        changed |= self.cam_now != self.cam_seq;
        self.ring_now = ring_in(self.highlight, self.d.origin);
        Some(changed | (self.ring_now != self.ring_was))
    }

    pub fn reopen(&mut self) -> bool {
        self.d.reopen()
    }

    /// A game fills the screen (an HDR one gets other colours than the desktop).
    pub fn set_game(&mut self, game: bool) {
        self.d.game = game;
    }

    /// While no pictures are taken: only give screenshots theirs.
    fn answer(&mut self) {
        self.d.note_asks();
        if self.d.asked() && self.d.poll(self.cursor).is_none() {
            self.d.reopen();
        }
    }

    /// There is a picture to draw.
    pub fn ready(&mut self) -> bool {
        // A moment for the driver's first picture. (A game's is always waited for: the older way
        // gives black.)
        let at = *self.stand_in_at.get_or_insert_with(|| Instant::now() + Duration::from_millis(100));
        if !self.d.has_copy && !self.stood_in && !self.d.game && Instant::now() >= at {
            self.stood_in = self.d.stand_in();
        }
        self.d.has_copy || self.stood_in
    }

    fn read_whole(&mut self, dst: &mut [u8]) -> bool {
        self.d.read_from(&self.whole, dst)
    }

    /// The newest picture, ready for the encoder. None: it can't be made in time, it's left out.
    pub fn draw(&mut self) -> Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::IDXGISurface1;
        // A frame texture the encoder is done with.
        let tex = self.pool.iter().find(|t| holders(t) == 1)?.clone();
        let ((w, h), d, whole) = (self.size, &mut self.d, &self.whole);
        unsafe {
            d.ctx.CopyResource(whole, &d.latest);
            if let Some(cam) = &self.camera {
                if let (Some(pic), Some(p)) = (cam.latest(), d.painter()) {
                    if self.cam_now != self.cam_seq {
                        p.set_overlay(&pic.px, pic.w, pic.h);
                    }
                    let (x, y) = crate::webcam::place(&cam.plan, (pic.w, pic.h), (w, h));
                    p.overlay(whole, x, y);
                }
                self.cam_seq = self.cam_now;
            }
            if let (Some(ring), Some(p)) = (self.ring_now, d.painter()) {
                if self.ring_look != Some(ring.look) {
                    let r = crate::webcam::ring_at(ring.look.held, ring.look.scale);
                    p.set_mark(&r.px, r.w, r.h);
                    (self.ring_look, self.ring_side) = (Some(ring.look), r.w);
                }
                let (x, y) = ring.corner(self.ring_side);
                p.mark(whole, x, y);
            }
            self.ring_was = self.ring_now;
            if self.cursor {
                if let (Some(p), Some((cx, cy))) = (&self.patch, crate::capture::cursor_top_left()) {
                    // The pointer's square, clipped to the area: copy it out, draw the pointer
                    // with GDI exactly as the other path does, copy it back.
                    let (px, py) = ((cx - d.origin.0).clamp(0, w as i32), (cy - d.origin.1).clamp(0, h as i32));
                    let (pw, ph) = ((PATCH as i32).min(w as i32 - px), (PATCH as i32).min(h as i32 - py));
                    if pw > 0 && ph > 0 && cx < d.origin.0 + w as i32 && cy < d.origin.1 + h as i32 && cx + PATCH as i32 > d.origin.0 && cy + PATCH as i32 > d.origin.1 {
                        let bx = D3D11_BOX { left: px as u32, top: py as u32, front: 0, right: (px + pw) as u32, bottom: (py + ph) as u32, back: 1 };
                        d.ctx.CopySubresourceRegion(p, 0, 0, 0, 0, whole, 0, Some(&bx));
                        if let Ok(s) = p.cast::<IDXGISurface1>() {
                            if let Ok(dc) = s.GetDC(false) {
                                crate::capture::draw_cursor_on(dc.0 as isize, d.origin.0 + px, d.origin.1 + py);
                                let _ = s.ReleaseDC(None);
                            }
                        }
                        let back = D3D11_BOX { left: 0, top: 0, front: 0, right: pw as u32, bottom: ph as u32, back: 1 };
                        d.ctx.CopySubresourceRegion(whole, 0, px as u32, py as u32, 0, p, 0, Some(&back));
                    }
                }
            }
        }
        d.painter().is_some_and(|p| p.to_video(whole, &tex, w, h)).then_some(tex)
    }
}

/// A recording goes on until it's stopped. One that is stopped at once still gets its first picture, if
/// that comes within a second.
pub fn goes_on(stop: &AtomicBool, taken: bool, begun: Instant) -> bool {
    !stop.load(Ordering::SeqCst) || (!taken && begun.elapsed() < Duration::from_secs(1))
}

/// A pause holds the pictures back, also once the recording is stopped: what's on the screen then was not to
/// be recorded. Only one that's stopped at once still takes its first picture.
pub fn held(clock: &RecClock, stop: &AtomicBool, taken: bool) -> bool {
    clock.paused() && (taken || !stop.load(Ordering::SeqCst))
}

/// However still the screen is, a fresh picture at least this often (in case a change wasn't
/// reported, for example video drawn straight by the graphics card).
pub const REFRESH_AT_LEAST: Duration = Duration::from_millis(500);

/// Grabs frames at a steady rate and hands them to the encoder (dropping them when it's behind).
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn capture_loop(
    area: Rect,
    fps: u32,
    cursor: bool,
    game: bool,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    unchanged: Arc<AtomicU64>,
    frames: SyncSender<Frame>,
    free: Receiver<Vec<u8>>,
    clock: Arc<RecClock>,
    extras: Extras,
) {
    let (w, h) = (area.w as usize, area.h as usize);
    let len = w * h * 4;
    let mut cam_seq = 0u64;
    let (mut ring_was, mut ring_drawn) = (None, None);
    // Straight from the graphics card when the area is on one monitor; the older screen copy
    // (GDI) otherwise, and as a fallback.
    let mut dupe = Duplicator::open(area, extras.window, false);
    let window = dupe.as_ref().is_some_and(|d| d.is_window());
    if let Some(d) = dupe.as_mut() {
        d.hdr = extras.hdr;
        d.game = game;
    }
    let mut gdi = crate::capture::GdiGrabber::new(area.w, area.h);
    let mut last_taken: Option<Instant> = None;
    let mut made = 0usize;
    let frame = Duration::from_nanos(1_000_000_000 / fps as u64);
    clock.begin();
    let mut pace = Pace::new(frame);
    let mut last_time: i64 = -1;
    let begun = Instant::now();
    while goes_on(&stop, last_time >= 0, begun) {
        pace.wait();
        if held(&clock, &stop, last_time >= 0) {
            last_taken = None;
            if let Some(d) = dupe.as_mut() {
                d.note_asks();
                if d.asked() {
                    d.poll(cursor);
                }
            }
            continue;
        }
        // What changed since the last tick, as the graphics driver reports it.
        let report = match dupe.as_mut() {
            Some(d) => match d.poll(cursor) {
                Some(c) => Some(c),
                None => {
                    dupe = None;
                    None
                }
            },
            None => None,
        };
        // However still the screen is, a fresh picture now and then (in case a change wasn't
        // reported); games are only ever read through the driver (the older way gives black).
        let refresh = last_taken.is_none_or(|at| at.elapsed() >= REFRESH_AT_LEAST);
        let cam_now = extras.camera.as_ref().map(|c| c.seq()).unwrap_or(0);
        let origin = dupe.as_ref().map_or((area.x, area.y), |d| d.origin);
        let ring_now = ring_in(extras.highlight, origin);
        if report == Some(false) && !refresh && cam_now == cam_seq && ring_now == ring_was {
            unchanged.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        // A buffer to fill: one the encoder handed back, or a new one while there are few.
        let mut buf = match free.try_recv() {
            Ok(b) => b,
            Err(_) if made < QUEUE + 2 => {
                made += 1;
                vec![0u8; len]
            }
            Err(_) => {
                dropped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
        };
        // An HDR screen is only read through the driver (the older way has other colours).
        let hdr = dupe.as_ref().is_some_and(|d| d.screen_hdr.is_some());
        let from_driver = report == Some(true) || ((game || hdr || window || cam_now != cam_seq) && report.is_some());
        let mut filled = false;
        if from_driver {
            if let (Some(d), Some(g)) = (dupe.as_mut(), gdi.as_mut()) {
                // Into the GDI picture first, so the pointer is drawn exactly as before.
                let mut ok = false;
                let px = g.compose(origin.0, origin.1, cursor, |bits| ok = d.read(bits));
                if ok {
                    buf.copy_from_slice(&px[..len]);
                    filled = true;
                }
            } else if let Some(d) = dupe.as_mut() {
                filled = d.read(&mut buf);
            }
        }
        if !filled && !game && !window {
            if let Some(g) = gdi.as_mut() {
                buf.copy_from_slice(&g.grab(area.x, area.y, cursor)[..len]);
                filled = true;
            }
        }
        if !filled && game {
            // Nothing from the driver yet: try the older way once rather than nothing.
            if let Some(g) = gdi.as_mut() {
                buf.copy_from_slice(&g.grab(area.x, area.y, cursor)[..len]);
                filled = true;
            }
        }
        if !filled {
            made -= 1; // that buffer is gone; another may be made
            continue;
        }
        if let Some(cam) = &extras.camera {
            if let Some(pic) = cam.latest() {
                crate::webcam::blend(&mut buf, w, &pic, crate::webcam::place(&cam.plan, (pic.w, pic.h), (w as u32, h as u32)));
            }
            cam_seq = cam_now;
        }
        if let Some(ring) = &ring_now {
            ring.lay(&mut buf, w, h, &mut ring_drawn);
        }
        ring_was = ring_now;
        // Real time stamps keep the video at the right speed even when a frame is late.
        let t = clock.ticks().max(last_time + 1);
        last_time = t;
        last_taken = Some(Instant::now());
        match frames.try_send(Frame { px: buf, time: t }) {
            Ok(()) => {}
            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                dropped.fetch_add(1, Ordering::Relaxed);
                made -= 1; // that buffer is gone; another may be made
            }
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break,
        }
    }
    // Where the video ends (the last picture lasts until then), then dropping `frames` tells
    // the encoder to finish.
    let end = clock.ticks().max(last_time + 1);
    let _ = frames.send(Frame { px: Vec::new(), time: end });
}

#[allow(clippy::too_many_arguments)]
fn encode_mp4(
    out: &Path,
    w: u32,
    h: u32,
    fps: u32,
    bitrate_kbps: u32,
    setup: mf::Setup,
    frames: Receiver<Frame>,
    free: std::sync::mpsc::Sender<Vec<u8>>,
    ready: std::sync::mpsc::Sender<Result<String, String>>,
    audio: crate::audio::AudioPlan,
    clock: Arc<RecClock>,
    mut exact: Option<Exact>,
) -> Result<Written, String> {
    let _session = match mf::Session::start() {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Err(e);
        }
    };
    if setup.codec == mf::Codec::Hevc && !h265_works(None, w, h, fps, bitrate_kbps) {
        let _ = ready.send(Err(NO_H265.into()));
        return Err(NO_H265.into());
    }
    let writer = match mf::Writer::set_up(out, w, h, fps, bitrate_kbps, audio.sources().len(), setup) {
        Ok(wr) => wr,
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Err(e);
        }
    };
    let _ = ready.send(Ok(writer.encoder_name()));
    let duration = 10_000_000 / fps as i64;
    let (mut count, mut lost) = (0u64, None);
    let mut result = Ok(());
    // Each picture is written once the next one (or the end) arrives, lasting exactly until
    // then: unchanged moments cost nothing and the video still shows them.
    let mut pending: Option<Frame> = None;
    // Sound starts with the first picture: the clock runs from when the screen can be read, which
    // takes a moment.
    let (sound_tx, sound_rx) = std::sync::mpsc::channel::<crate::sound::Chunk>();
    let mut start_sound = (!audio.sources().is_empty()).then(|| || crate::audio::start(&audio, clock, sound_tx, Some(out.with_extension(""))));
    let mut sound = None;
    loop {
        let f = match frames.recv_timeout(Duration::from_millis(20)) {
            Ok(f) => f,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                write_sound(&writer, &sound_rx, &mut lost);
                continue;
            }
            Err(_) => break,
        };
        if let Some(start) = start_sound.take() {
            sound = Some(start());
        }
        write_sound(&writer, &sound_rx, &mut lost);
        if let Some(p) = pending.take() {
            if result.is_ok() {
                result = writer.write(&p.px, p.time, (f.time - p.time).max(1));
                count += 1;
            }
            let _ = free.send(p.px);
        }
        if f.px.is_empty() || result.is_err() {
            if let Some(x) = exact.as_mut() {
                x.end(f.time);
            }
            break; // the end, or nothing more can be written
        }
        if let Some(x) = exact.as_mut() {
            if let Some(mut px) = x.buffer(f.px.len()) {
                px.copy_from_slice(&f.px);
                x.send(px, f.time);
            }
        }
        pending = Some(f);
    }
    if let Some(s) = sound {
        s.finish();
    }
    write_sound(&writer, &sound_rx, &mut lost);
    if let Some(p) = pending.take() {
        if result.is_ok() {
            result = writer.write(&p.px, p.time, duration);
            count += 1;
        }
    }
    written(result, writer.end(), count, lost)
}

/// Pictures for a GIF, kept as they come; the GIF is written once its colours are known.
#[allow(clippy::too_many_arguments)]
fn encode_gif(
    out: &Path,
    w: u32,
    h: u32,
    frames: Receiver<Frame>,
    free: std::sync::mpsc::Sender<Vec<u8>>,
    ready: std::sync::mpsc::Sender<Result<String, String>>,
    dither: bool,
    round: f32,
    discard: Arc<AtomicBool>,
    exact: Option<PathBuf>,
    slot: ExactSlot,
    stored: Arc<AtomicU64>,
) -> Result<Written, String> {
    let mut rec = match GifRecorder::for_recording(w, h, stored) {
        Ok(r) => r,
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Err(e);
        }
    };
    rec.round = round;
    let _ = ready.send(Ok("built-in GIF encoder".into()));
    let (mut end, mut cut) = (0, None);
    for f in frames {
        end = f.time;
        if f.px.is_empty() {
            break;
        }
        if let Err(e) = rec.push(&f.px, f.time) {
            cut = Some(e);
            break;
        }
        let _ = free.send(f.px);
    }
    if discard.load(Ordering::SeqCst) {
        return Ok((0, None, None));
    }
    let n = rec.finish(out, end, dither).map_err(|e| cut.clone().unwrap_or(e))?;
    let cut = rec.cut.take().or(cut);
    if let (Some(to), Ok(mut s)) = (exact, slot.lock()) {
        *s = std::thread::Builder::new().name("exact-copy".into()).spawn(move || {
            crate::faults::part_of(crate::faults::Code::RecordCopy);
            rec.finish_exact(&to, end, &discard).map(|_| 0)
        }).ok();
    }
    Ok((n, cut, None))
}

#[cfg(test)]
mod sound_tests {
    /// Sound that can't be written is known when the recording ends.
    #[cfg(target_os = "linux")]
    #[test]
    fn lost_sound_is_told() {
        use super::*;
        // (A file there is no room for. The encoder works on its own threads, and sound is only written once its
        // pictures are there: how soon that is depends on what else the computer does.)
        let writer = || mf::Writer::set_up(Path::new("/dev/full"), 64, 64, 10, 500, 1, mf::Setup { codec: crate::movie::Codec::Vp9 }).unwrap();
        let (tx, came) = std::sync::mpsc::channel();
        let noise = |n: u64| (0..96_000u64).map(|k| ((k * 7919 + n * 104_729) % 20_011) as i16).collect();
        let give = |writer: &mf::Writer, n: u64, lost: &mut Option<String>| {
            let _ = writer.write(&[90; 64 * 64 * 4], n as i64 * 10_000_000, 10_000_000);
            tx.send(crate::sound::Chunk { track: 0, start: n * 48_000, samples: noise(n) }).unwrap();
            write_sound(writer, &came, lost);
        };
        let (mut lost, since) = (None, Instant::now());
        let long = writer();
        for n in 0.. {
            give(&long, n, &mut lost);
            if lost.is_some() {
                break;
            }
            assert!(since.elapsed() < Duration::from_secs(60), "nothing is said");
            std::thread::sleep(Duration::from_millis(5));
        }
        // One that ends before that says it at its end.
        let (short, mut early) = (writer(), None);
        give(&short, 0, &mut early);
        assert!(early.is_some() || short.end().map_or(true, |why| why.is_some()));
        assert!(came.try_recv().is_err());
        assert_eq!(written(Ok(()), Ok(None), 9, lost.clone()).unwrap(), (9, None, lost));
    }
}

#[cfg(all(test, windows))]
pub mod tests {
    use super::*;

    #[test]
    fn a_film_does_not_stand_still() {
        let at = Instant::now();
        let after = |ms| Duplicator::still(at, at + Duration::from_millis(ms));
        assert!(!after(0) && !after(42) && !after(99));
        assert!(after(100) && after(5000));
    }

    /// Recordings read the same screens: two at once get no pictures ("no samples were processed by
    /// the sink"), so the tests that record take turns.
    fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        static TURN: crate::locks::Mutex<()> = crate::locks::Mutex::new(());
        TURN.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Why what's on the screen can't be checked now: a fullscreen program (a game) is in front, or a
    /// window drawn straight on the graphics card covers `area`. Then Windows' screen copy (GDI)
    /// keeps an old picture, and pictures of windows behind it stop coming.
    fn screen_busy(area: Option<Rect>) -> Option<&'static str> {
        if crate::gamecap::fullscreen_foreground().is_some() {
            return Some("a fullscreen program is in front");
        }
        area.filter(|a| crate::capture::gpu_drawn_window_shown(*a)).map(|_| "a window drawn on the graphics card covers the area")
    }

    /// Says that a test left out its look at the screen.
    pub fn not_compared(why: &str) {
        say(&format!("NOT COMPARED with the screen: {}: {why}", std::thread::current().name().unwrap_or_default()));
    }

    /// Written past the test harness, which hides what a passed test prints.
    pub fn say(line: &str) {
        let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{line}\n").as_bytes());
    }

    /// Until `ms` are recorded. (On a busy computer a recording starts a little after `start`.)
    fn record(rec: &NativeRec, ms: u64) {
        let since = Instant::now();
        while rec.clock.elapsed() < Duration::from_millis(ms) {
            assert!(since.elapsed() < Duration::from_secs(20), "the recording doesn't run");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The MKV file says 12 pictures a second and has 24.
    #[test]
    #[ignore = "requires local test clips as documented in README.md"]
    fn windows_gives_every_picture() {
        for ext in ["mp4", "mkv"] {
            let mut n = 0;
            mf::play_for(&Default::default(), &PathBuf::from(format!("tests/media/b-frames.{ext}")), 0., |_, out| {
                n += u32::from(matches!(out, crate::playback::Output::Picture { .. }));
                true
            })
            .unwrap();
            assert_eq!(n, 24, "{ext}");
        }
    }

    /// A writer that's let go of without `finish`, as when replay is switched off, is finished all
    /// the same: its encoder is done with it, and the file is whole.
    #[test]
    fn a_writer_let_go_is_finished_first() {
        let _s = mf::Session::start().unwrap();
        let out = std::env::temp_dir().join(format!("sharecrab-let-go-{}.mp4", crate::naming::random_u64()));
        let (w, h) = (640u32, 360u32);
        let wr = mf::Writer::new(&out, w, h, 30, 2000, 0).unwrap();
        let picture = vec![128u8; (w * h * 4) as usize];
        for i in 0..10 {
            wr.write(&picture, i * 333_333, 333_333).unwrap();
        }
        drop(wr);
        let mut pictures = 0;
        let read = mf::decode(&out, |_, _, _, _| {
            pictures += 1;
        });
        let _ = std::fs::remove_file(&out);
        assert!(read.is_ok() && pictures == 10, "{pictures} pictures, {:?}", read.err());
    }

    /// Encode a known pattern with the Windows encoder, decode it, and check it's the right way up.
    #[test]
    fn encodes_and_decodes_h264() {
        let _turn = one_at_a_time();
        let dir = std::env::temp_dir().join(format!("sharecrab-rec-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("t.mp4");
        let (w, h, fps) = (320u32, 240u32, 15u32);
        let name;
        {
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&mp4, w, h, fps, 2000, 0).unwrap();
            name = wr.encoder_name();
            for i in 0..15i64 {
                // Top half red, bottom half blue (B,G,R,X).
                let mut px = vec![0u8; (w * h * 4) as usize];
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        let p = &mut px[(y * w as usize + x) * 4..][..4];
                        p.copy_from_slice(if y < h as usize / 2 { &[0, 0, 255, 255] } else { &[255, 0, 0, 255] });
                    }
                }
                wr.write(&px, i * 10_000_000 / fps as i64, 10_000_000 / fps as i64).unwrap();
            }
            wr.finish().unwrap();
        }
        eprintln!("encoder: {name}");
        assert!(!name.is_empty());
        assert!(std::fs::metadata(&mp4).unwrap().len() > 500);
        let mut frames = Vec::new();
        {
            let _s = mf::Session::start().unwrap();
            mf::decode(&mp4, |rgba, fw, fh, _| frames.push((rgba, fw, fh))).unwrap();
        }
        assert!(frames.len() >= 10, "decoded {} frames", frames.len());
        let (rgba, fw, _) = &frames[5];
        let px = |x: u32, y: u32| &rgba[((y * fw + x) * 4) as usize..][..3];
        assert!(px(160, 40)[0] > 180 && px(160, 40)[2] < 80, "top should be red: {:?}", px(160, 40));
        assert!(px(160, 200)[2] > 180 && px(160, 200)[0] < 80, "bottom should be blue: {:?}", px(160, 200));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// H.265 of every size a recording can have, down to a very small area: it's made and opens again.
    #[test]
    fn h265_of_every_size() {
        let _turn = one_at_a_time();
        let _s = mf::Session::start().unwrap();
        if mf::H265.name().is_none() {
            eprintln!("Windows makes no H.265 here");
            return;
        }
        assert!(h265_works(None, 640, 360, 60, 5000) && !h265_works(None, 16, 16, 60, 5000));
        for (w, h) in [(2u32, 2u32), (16, 16), (64, 40), (130, 34), (160, 64), (200, 120), (322, 242), (854, 480), (1366, 768)] {
            let out = std::env::temp_dir().join(format!("sharecrab-h265-{}.mp4", crate::naming::random_u64()));
            let made = mf::Writer::set_up(&out, w, h, 30, 10_000, 0, Extras { h265: true, ..Default::default() }.setup()).and_then(|wr| {
                let name = wr.encoder_name();
                let px = [60u8, 120, 200, 255].repeat((w * h) as usize);
                (0..5i64).try_for_each(|i| wr.write(&px, i * 333_333, 333_333))?;
                wr.finish().map(|_| name)
            });
            let shown = made.is_ok().then(|| last_frame(&out)).flatten().map(|f| (f.dimensions(), *f.get_pixel(w / 2, h / 2)));
            let _ = std::fs::remove_file(&out);
            eprintln!("{w}x{h}: {made:?} {shown:?}");
            // (Without H.265 for a size, the recording is H.264 and says so.)
            if let Ok(name) = made {
                let (size, p) = shown.unwrap_or_else(|| panic!("{w}x{h} by {name} doesn't open"));
                assert_eq!(size, (w, h));
                // (Windows shows the small ones of its software encoder in slightly other colours.)
                assert!((0..3).all(|k| (p[k] as i32 - [200, 120, 60][k]).abs() <= 20), "{w}x{h}: {p:?}");
            }
        }
    }

    /// When a picture can't be written, the video up to there is still a whole file.
    #[test]
    fn a_broken_off_recording_is_kept() {
        let out = std::env::temp_dir().join(format!("sharecrab-cut-{}.mp4", crate::naming::random_u64()));
        let (w, h) = (320u32, 240u32);
        let (frame_tx, frame_rx) = sync_channel::<Frame>(40);
        let (free_tx, _free) = std::sync::mpsc::channel();
        let (ready_tx, _ready) = std::sync::mpsc::channel();
        for i in 0..20i64 {
            // The sixteenth is no picture.
            let px = vec![(i * 12) as u8; if i == 15 { 8 } else { (w * h * 4) as usize }];
            frame_tx.send(Frame { px, time: i * 666_667 }).unwrap();
        }
        let done = encode_mp4(&out, w, h, 15, 2000, mf::OURS, frame_rx, free_tx, ready_tx, crate::audio::AudioPlan::default(), Default::default(), None);
        assert!(frame_tx.send(Frame { px: Vec::new(), time: 0 }).is_err(), "it goes on with nothing to write to");
        assert_eq!(done, Ok((16, Some("frame too small".into()), None)));
        let mut n = 0;
        {
            let _s = mf::Session::start().unwrap();
            mf::decode(&out, |_, _, _, _| n += 1).unwrap();
        }
        let _ = std::fs::remove_file(&out);
        assert!(n >= 14, "{n} pictures can be read");
    }

    /// The direct path's video shows what's on screen (H.264 is lossy, so close, not identical).
    #[test]
    fn direct_recording_shows_the_screen() {
        if crate::capture::no_screen("direct_recording_shows_the_screen") {
            return;
        }
        for h265 in [false, true] {
            direct_recording(h265);
        }
    }

    fn direct_recording(h265: bool) {
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        // 200 × 120: not a multiple of 16, as most picked areas aren't.
        let area = Rect { x: m.x + 16, y: m.y + 16, w: 200, h: 120 };
        let out = std::env::temp_dir().join(format!("sharecrab-direct-{}.mp4", crate::naming::random_u64()));
        let Ok(rec) = start_direct(area, 30, false, false, out.clone(), 20_000, crate::audio::AudioPlan::default(), Extras { h265, ..Default::default() }) else {
            eprintln!("direct path not available here");
            return;
        };
        eprintln!("encoder: {}", rec.encoder_name);
        record(&rec, 1500);
        let screen = crate::capture::grab(area, false).unwrap();
        let done = rec.finish().unwrap();
        eprintln!("{} encoded, {} unchanged, {} dropped", done.frames, done.unchanged, done.dropped);
        let kind = if h265 { b"hvc1" } else { b"avc1" };
        assert!(std::fs::read(&out).unwrap().windows(4).any(|b| b == kind), "another kind of video");
        let mut last = None;
        {
            let _s = mf::Session::start().unwrap();
            mf::decode(&out, |rgba, w, h, _| last = Some((rgba, w, h))).unwrap();
        }
        let _ = std::fs::remove_file(&out);
        let (rgba, w, h) = last.expect("no frames decoded");
        assert_eq!((w, h), (200, 120));
        let diff: u64 = rgba.chunks_exact(4).zip(screen.pixels()).map(|(a, b)| (0..3).map(|i| (a[i] as i32 - b[i] as i32).unsigned_abs() as u64).sum::<u64>()).sum();
        let mean = diff as f64 / (w * h * 3) as f64;
        eprintln!("mean difference from the screen: {mean:.2} of 255");
        match screen_busy(Some(area)) {
            Some(why) => not_compared(why),
            None => assert!(mean < 12.0, "video doesn't look like the screen (mean difference {mean:.1})"),
        }
    }

    /// Desktop sound and microphone each become their own track, and .wav files when asked.
    /// Uses the real microphone, so only when asked for (cargo test -- --ignored).
    #[test]
    #[ignore]
    fn sound_tracks_in_the_video() {
        let m = crate::capture::cursor_monitor();
        let area = Rect { x: m.x, y: m.y, w: 320, h: 240 };
        let dir = std::env::temp_dir().join(format!("sharecrab-sound-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("clip.mp4");
        let plan = crate::audio::AudioPlan { mic: Some(String::new()), desktop: true, wav_files: true, ..Default::default() };
        let rec = start_av(area, 30, false, false, out.clone(), 4000, false, plan).unwrap();
        record(&rec, 1500);
        rec.finish().unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let count = |tag: &[u8]| bytes.windows(4).filter(|w| *w == tag).count();
        // Each track has a handler box naming its kind: one picture, two sounds.
        assert_eq!(count(b"vide"), 1, "one video track");
        assert_eq!(count(b"soun"), 2, "two sound tracks");
        for name in ["clip (desktop sound).wav", "clip (microphone).wav"] {
            let w = std::fs::read(dir.join(name)).unwrap();
            assert_eq!(&w[..4], b"RIFF");
            let secs = (w.len() - 44) as f64 / (crate::sound::RATE * 6) as f64;
            eprintln!("{name}: {secs:.2} s");
            assert!((1.3..1.8).contains(&secs), "{name} lasts {secs:.2} s");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bitrate measurements on moving pictures, all off screen (cargo test -- --ignored bitrates).
    #[test]
    #[ignore]
    fn bitrates_on_moving_pictures() {
        let _turn = one_at_a_time();
        use image::{Rgba, RgbaImage};
        for (w, h, fps) in [(1920u32, 1080u32, 30u32), (2560, 1440, 30)] {
            // Scrolling text, and a game-like pan over detailed colour.
            let mut pm = tiny_skia::Pixmap::new(w, h * 2).unwrap();
            pm.fill(tiny_skia::Color::from_rgba8(30, 30, 34, 255));
            for i in 0..(h * 2 / 24) {
                let s = format!("{i:03}  The quick brown fox jumps over the lazy dog - settings, history, upload, region {}", i * 7919);
                crate::letters::draw_text(&mut pm, crate::icons::geo::Pos2::new(20.0, (i * 24) as f32), &s, crate::icons::geo::Color32::from_rgb(220, 220, 220), 17.0, false);
            }
            let text = RgbaImage::from_raw(w, h * 2, pm.data().to_vec()).unwrap();
            let hash = |x: u32, y: u32| ((x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_mul(1_274_126_177) >> 16) as u8;
            let game = RgbaImage::from_fn(w + 400, h * 2, |x, y| {
                let a = hash(x / 24, y / 24);
                let b = hash(x / 5, y / 5) / 4;
                let c = hash(x, y) / 16;
                let v = |k: u8| (k / 2).saturating_add(b).saturating_add(c);
                Rgba([v(a), v(a.wrapping_mul(3)), v(a.wrapping_mul(7)), 255])
            });
            for (name, src, dx, dy) in [("text scroll", &text, 0u32, 5u32), ("game pan", &game, 3, 3)] {
                let n = 45u32;
                let shots: Vec<RgbaImage> = (0..n).map(|i| image::imageops::crop_imm(src, dx * i, dy * i, w, h).to_image()).collect();
                let bgra: Vec<Vec<u8>> = shots.iter().map(|f| f.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect()).collect();
                for (bpp, setup) in std::env::var("SHARECRAB_BPP").ok().map(|v| v.split(',').filter_map(|x| x.parse::<f64>().ok()).map(|b| (b, mf::OURS)).collect::<Vec<_>>()).unwrap_or_else(|| [0.0904f64, 0.14].iter().flat_map(|b| [mf::Setup { profile: 66, ..mf::OURS }, mf::SHAREX, mf::Setup { profile: 77, ..mf::OURS }, mf::OURS].map(|s| (*b, s))).collect()) {
                    let kbps = (w as f64 * h as f64 * fps as f64 * bpp / 1000.0) as u32;
                    let out = std::env::temp_dir().join(format!("sharecrab-br-{}.mp4", crate::naming::random_u64()));
                    let _s = mf::Session::start().unwrap();
                    let wr = mf::Writer::set_up(&out, w, h, fps, kbps, 0, setup).unwrap();
                    let d = 10_000_000 / fps as i64;
                    for (i, px) in bgra.iter().enumerate() {
                        wr.write(px, i as i64 * d, d).unwrap();
                    }
                    wr.finish().unwrap();
                    let size = std::fs::metadata(&out).unwrap().len();
                    let (mut k, mut sum, mut low) = (0usize, 0.0f64, 999.0f64);
                    mf::decode(&out, |rgba, _, _, _| {
                        if k < shots.len() {
                            // Brightness only: free of any colour-standard guess.
                            let (mut e, mut c) = (0f64, 0f64);
                            for (a, b) in rgba.chunks_exact(4).zip(shots[k].as_raw().chunks_exact(4)).step_by(3) {
                                let y = |p: &[u8]| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                                e += (y(a) - y(b)).powi(2);
                                c += 1.0;
                            }
                            let p = 10.0 * (65025.0 / (e / c).max(1e-9)).log10();
                            sum += p;
                            low = low.min(p);
                        }
                        k += 1;
                    })
                    .unwrap();
                    let real = size as f64 * 8.0 / (n as f64 / fps as f64) / 1000.0;
                    eprintln!("{w}x{h}@{fps} {name} {setup:?}: {kbps} kbps asked, {real:.0} used, luma PSNR {:.1} (worst {low:.1}), {k} frames", sum / k.max(1) as f64);
                    let _ = std::fs::remove_file(&out);
                }
            }
        }
    }

    /// The graphics card's picture of an area is the same as the older screen copy's.
    #[test]
    fn driver_picture_matches_screen_copy() {
        if crate::capture::no_screen("driver_picture_matches_screen_copy") {
            return;
        }
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        let area = Rect { x: m.x + 8, y: m.y + 8, w: 400, h: 300 };
        if let Some(why) = screen_busy(Some(area)) {
            return not_compared(why);
        }
        let no_picture = "the graphics card gives no picture";
        let Some(mut d) = Duplicator::new(area, false) else { return not_compared(no_picture) };
        let mut buf = vec![0u8; (area.w * area.h * 4) as usize];
        let mut got = false;
        for _ in 0..50 {
            if d.poll(false).is_none() {
                return not_compared(no_picture);
            }
            if d.read(&mut buf) {
                got = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !got {
            return not_compared("nothing moves on the screen, so the graphics card gives no picture");
        }
        // Something on screen may change between the two pictures: compare a few times and
        // keep the best (each try reads both as close together as possible).
        let mut g = crate::capture::GdiGrabber::new(area.w, area.h).unwrap();
        let mut share = 0.0f64;
        for _ in 0..5 {
            let _ = d.poll(false);
            d.read(&mut buf);
            let gdi = g.grab(area.x, area.y, false);
            let same = buf.chunks_exact(4).zip(gdi.chunks_exact(4)).filter(|(a, b)| a[..3] == b[..3]).count();
            share = share.max(same as f64 / (area.w * area.h) as f64);
            if share > 0.999 {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        eprintln!("{:.2} % of pixels identical", share * 100.0);        assert!(share > 0.98, "only {:.1} % identical", share * 100.0);
    }

    /// A screenshot while a recording reads the screen gets its picture from the recording's reader
    /// (a second one can't start), not GDI's copy, which is an old picture where a game is in front.
    #[test]
    fn screenshot_during_a_recording() {
        if crate::capture::no_screen("screenshot_during_a_recording") {
            return;
        }
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        let out = std::env::temp_dir().join(format!("sharecrab-during-{}.mp4", crate::naming::random_u64()));
        let rec = start(Rect { x: m.x, y: m.y, w: 320, h: 240 }, 30, false, false, out.clone(), 4000, false).unwrap();
        record(&rec, 200);
        let part = Rect { x: m.x + 400, y: m.y + 100, w: 200, h: 120 };
        let first = crate::gamecap::read_screen(m, part, true);
        std::thread::sleep(Duration::from_millis(700));
        let second = crate::gamecap::read_screen(m, part, true);
        rec.finish().unwrap();
        let _ = std::fs::remove_file(&out);
        match (first, second) {
            (Some(a), Some(b)) => {
                assert_eq!(a.len(), 200 * 120 * 4);
                eprintln!("same after 0.7 s: {}", a == b);
            }
            (a, b) if crate::gamecap::fullscreen_foreground().is_some() => panic!("no picture while a game moves: {} {}", a.is_some(), b.is_some()),
            _ => not_compared("nothing moves on the screen, so the driver gives no picture"),
        }
    }

    /// Screenshots during a recording, outside of the recorded area, while nothing moves and Windows
    /// gives no new picture: each comes at once, also the first, and shows the screen.
    #[test]
    fn still_screen_during_a_recording() {
        if crate::capture::no_screen("still_screen_during_a_recording") {
            return;
        }
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        // (A GIF and a video read the screen each in their own way.)
        for gif in [false, true] {
            let out = std::env::temp_dir().join(format!("sharecrab-still-{}.{}", crate::naming::random_u64(), if gif { "gif" } else { "mp4" }));
            let rec = start(Rect { x: m.x, y: m.y, w: 320, h: 240 }, 10, false, false, out.clone(), 4000, gif).unwrap();
            record(&rec, 200);
            if !READING.lock().unwrap().contains(&m) {
                rec.finish().unwrap();
                let _ = std::fs::remove_file(&out);
                return not_compared("the driver can't read this screen");
            }
            let part = Rect { x: m.x + 400, y: m.y + 100, w: 200, h: 120 };
            std::thread::sleep(Duration::from_millis(500));
            let since = Instant::now();
            let still: Vec<_> = (0..5).map(|_| from_reader(m, part, Duration::from_millis(1500))).collect();
            let took = since.elapsed();
            // (Not before: Windows' own copy makes a new picture come.)
            let mut gdi = crate::capture::GdiGrabber::new(part.w, part.h).unwrap();
            let shown = gdi.grab(part.x, part.y, false).to_vec();
            std::thread::sleep(Duration::from_millis(100));
            let same = shown == gdi.grab(part.x, part.y, false) && still.windows(2).all(|w| w[0] == w[1]) && screen_busy(Some(part)).is_none();
            rec.finish().unwrap();
            let _ = std::fs::remove_file(&out);
            assert!(still.iter().all(|s| s.is_some()) && took < Duration::from_secs(1), "{:?} in {took:?}", still.iter().map(|s| s.is_some()).collect::<Vec<_>>());
            if !same || !hdr_parts(part, HdrMode::Auto, false).is_empty() {
                return not_compared("it moves, or Windows' copy can't show it");
            }
            for px in still.into_iter().flatten() {
                assert!(px.chunks_exact(4).zip(shown.chunks_exact(4)).all(|(a, b)| a[..3] == b[..3]), "not what is on the screen");
            }
        }
    }

    /// The same from a screen showing HDR: the part asked for is, to the last bit, what the whole
    /// picture gives with that conversion, and the recording's own source picture stays. Made up, so
    /// no HDR screen is needed.
    #[test]
    fn hdr_screenshot_during_a_recording() {
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let Some((device, ctx)) = Duplicator::device(None, false) else { return };
        let (w, h) = (300u32, 200u32);
        // Half floats: 0x3C00 is 1.0; up to about 12 here, so far above white.
        let px: Vec<u16> = (0..w * h).flat_map(|i| [0x3000 + (i * 7 % 0x1A00) as u16, 0x3000 + (i * 13 % 0x1A00) as u16, 0x3000 + (i % 0x1A00) as u16, 0x3C00]).collect();
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let init = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr() as _, SysMemPitch: w * 8, SysMemSlicePitch: 0 };
        let mut screen = None;
        unsafe { device.CreateTexture2D(&d, Some(&init), Some(&mut screen)).unwrap() };
        let screen = screen.unwrap();
        let mut painter = crate::gpu::Painter::new(&device).unwrap();
        let all = Rect { x: 0, y: 0, w: w as i32, h: h as i32 };
        let part = Rect { x: 40, y: 30, w: 120, h: 77 };
        // The recording converts it its own way first.
        let latest = gpu_texture(&device, w, h, false).unwrap();
        let bx = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
        assert!(painter.tone(&screen, &bx, &latest, crate::gpu::Tone::new(HdrMode::Bright, true, 200.0, 1000.0)));
        let tone = crate::gpu::Tone::new(HdrMode::Auto, false, 200.0, 1000.0);
        for source in [&screen, &painter.last_hdr().unwrap()] {
            let mut cut = |at| unsafe { cut_out(&device, &ctx, source, at, tone, || Some(&mut painter)) };
            let whole = cut(all).unwrap();
            let got = cut(part).unwrap();
            assert_eq!(got.len(), 120 * 77 * 4);
            for y in 0..77 {
                let from = ((y + 30) * 300 + 40) * 4;
                assert_eq!(got[y * 480..][..480], whole[from..][..480], "row {y}");
            }
            assert!(cut(Rect { x: 200, ..part }).is_none(), "not all of it is on the screen");
        }
        let normal = unsafe { cut_out(&device, &ctx, &latest, part, tone, || None) }.unwrap();
        assert_ne!(normal, unsafe { cut_out(&device, &ctx, &screen, part, tone, || Some(&mut painter)) }.unwrap());
    }

    /// Moments where nothing changed aren't encoded, yet the video still lasts the whole time.
    #[test]
    fn unchanged_moments_still_fill_the_video() {
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        let region = Rect { x: m.x, y: m.y, w: 320, h: 240 };
        let out = std::env::temp_dir().join(format!("sharecrab-still-{}.mp4", crate::naming::random_u64()));
        let rec = start(region, 30, false, false, out.clone(), 4000, false).unwrap();
        record(&rec, 2000);
        let done = rec.finish().unwrap();
        eprintln!("{} encoded, {} unchanged, {} dropped", done.frames, done.unchanged, done.dropped);
        let mut last = 0i64;
        let mut n = 0;
        {
            let _s = mf::Session::start().unwrap();
            mf::decode(&out, |_, _, _, t| {
                last = last.max(t);
                n += 1;
            })
            .unwrap();
        }
        let _ = std::fs::remove_file(&out);
        assert!(n >= 1);
        // Pictures are taken at least every 0.5 s, so the last one starts after 1.4 s.
        assert!(last >= 14_000_000, "video ends too early: last picture at {} ms", last / 10_000);
        // No moment is missing up to the last picture, 30 a second. (Counted from the first one: on
        // a busy computer the recording starts a little later.)
        let (moments, wanted) = (done.frames + done.unchanged + done.dropped, last as u64 * 30 / 10_000_000);
        assert!(moments as u64 + 2 >= wanted, "{moments} moments, {wanted} wanted");
    }

    /// Stopped at once, also while it's paused: the file has a picture.
    #[test]
    fn records_a_picture_when_stopped_at_once() {
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        for (gif, pause) in [(true, false), (true, true), (false, false), (false, true)] {
            let out = std::env::temp_dir().join(format!("sharecrab-once-{}.{}", crate::naming::random_u64(), if gif { "gif" } else { "mp4" }));
            let _gone = Gone([out.clone(), out.with_extension("none")]);
            let rec = start(Rect { x: m.x, y: m.y, w: 320, h: 240 }, 30, false, false, out.clone(), 4000, gif).unwrap();
            rec.clock.set_paused(pause);
            rec.finish().unwrap();
            let mut n = 0;
            if gif {
                let data = std::fs::read(&out).unwrap();
                let mut dec = gif::DecodeOptions::new().read_info(&data[..]).unwrap();
                while dec.read_next_frame().unwrap().is_some() {
                    n += 1;
                }
            } else {
                let _s = mf::Session::start().unwrap();
                mf::decode(&out, |_, _, _, _| n += 1).unwrap();
            }
            assert!(n >= 1, "GIF {gif}, paused {pause}: no picture");
        }
    }

    /// Stopped while it's paused: the screen isn't read again.
    #[test]
    fn takes_no_picture_when_stopped_while_paused() {
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        let out = std::env::temp_dir().join(format!("sharecrab-paused-{}.mp4", crate::naming::random_u64()));
        let _gone = Gone([out.clone(), out.with_extension("none")]);
        // A picture a second, so that the pause and the stop both come while the loop waits for the next one.
        let rec = start(Rect { x: m.x, y: m.y, w: 320, h: 240 }, 1, false, false, out.clone(), 4000, false).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        rec.clock.set_paused(true);
        let paused_at = rec.clock.ticks();
        rec.finish().unwrap();
        let _s = mf::Session::start().unwrap();
        let mut last = -1;
        mf::decode(&out, |_, _, _, t| last = t).unwrap();
        assert!((0..paused_at - 2_000_000).contains(&last), "last picture at {last}, paused at {paused_at}");
    }

    /// A window is read by itself where no screen shows it, and after many changes at once the
    /// newest one is there. It can move meanwhile.
    #[test]
    fn a_window_gives_its_newest_picture() {
        let _turn = one_at_a_time();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            window_pictures(screen_busy(None));
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(Duration::from_secs(15)).is_ok(), "failed, or closing the session hangs");
    }

    /// `busy`: why the window's pictures may stop coming now; then they aren't waited for.
    fn window_pictures(busy: Option<&str>) {
        use windows_sys::Win32::Graphics::Gdi::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let name: Vec<u16> = "Static\0".encode_utf16().collect();
        let frame = Rect { x: -20_000, y: -20_000, w: 200, h: 100 };
        let null = std::ptr::null_mut();
        let w = unsafe { CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, name.as_ptr(), std::ptr::null(), WS_POPUP, frame.x, frame.y, frame.w, frame.h, null, null, null, std::ptr::null()) };
        assert!(!w.is_null());
        let paint = |colour: u32| unsafe {
            let (dc, brush) = (GetDC(w), CreateSolidBrush(colour));
            FillRect(dc, &windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 200, bottom: 100 }, brush);
            DeleteObject(brush as _);
            ReleaseDC(w, dc);
            GdiFlush();
        };
        // Layered: Windows keeps what is painted outside the screens too.
        unsafe { SetLayeredWindowAttributes(w, 0, 255, LWA_ALPHA) };
        unsafe { ShowWindow(w, SW_SHOWNOACTIVATE) };
        paint(0x0000FF);
        // Another thread that works with video begins before the pictures, and ends during them.
        let (begun, begins) = std::sync::mpsc::channel();
        let (end, ends) = std::sync::mpsc::channel::<()>();
        let other = std::thread::spawn(move || {
            let _s = mf::Session::start().unwrap();
            begun.send(()).unwrap();
            let _ = ends.recv();
        });
        begins.recv().unwrap();
        let Some(mut d) = Duplicator::of_window(crate::capture::picked_window(w, frame).unwrap(), frame, false) else {
            eprintln!("no pictures of a window here");
            return;
        };
        drop(end);
        other.join().unwrap();
        let shows = |d: &mut Duplicator, colour: [u8; 3]| {
            let mut px = vec![0u8; 200 * 100 * 4];
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until {
                d.poll(false).unwrap();
                if d.read(&mut px) && px[(50 * 200 + 100) * 4..][..3] == colour {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        };
        let seen = |ok: bool, what: &str| match busy {
            Some(why) if !ok => eprintln!("not checked ({what}): {why}"),
            _ => assert!(ok, "{what}"),
        };
        // Nobody takes these pictures: the last one still comes.
        for i in 1..=20u32 {
            paint(0x010101 * (i * 10));
            std::thread::sleep(Duration::from_millis(20));
        }
        seen(shows(&mut d, [200; 3]), "the newest picture");
        unsafe { SetWindowPos(w, null, -19_000, -20_000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
        paint(0x30C010);
        seen(shows(&mut d, [0x30, 0xC0, 0x10]), "after a move (B, G, R)");
        assert_eq!(d.origin, (-19_000, -20_000));
        unsafe { SetWindowPos(w, null, 0, 0, 260, 140, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
        paint(0x2040A0);
        seen(shows(&mut d, [0x20, 0x40, 0xA0]), "after a new size");
        assert!(d.is_window());
        let picked = crate::capture::picked_window(w, frame).unwrap();
        assert!(picked.shown());
        unsafe { ShowWindow(w, SW_HIDE) };
        assert!(!picked.shown(), "no recording starts of a window that is gone");
        unsafe { ShowWindow(w, SW_SHOWNOACTIVATE) };
        // The window closes during the recording: stopping must still end.
        unsafe { DestroyWindow(w) };
        drop(d);
    }

    /// Only the window is recorded. Run on purpose with --ignored and SHARECRAB_TEST_CLASS=<a visible
    /// window's class>, with something else in front of it or at its edges.
    #[test]
    #[ignore]
    fn records_a_window_alone() {
        let _turn = one_at_a_time();
        let Ok(class) = std::env::var("SHARECRAB_TEST_CLASS") else { return };
        let class: Vec<u16> = class.encode_utf16().chain(Some(0)).collect();
        let w = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(class.as_ptr(), std::ptr::null()) };
        let area = crate::capture::window_rect(w).unwrap();
        for ext in ["gif", "mp4"] {
            let out = PathBuf::from(format!("target/window-alone.{ext}"));
            let extras = Extras { window: crate::capture::picked_window(w, area), ..Default::default() };
            let rec = start_with(area, 30, false, false, out, 20_000, ext == "gif", Default::default(), extras).unwrap();
            let name = rec.encoder_name.clone();
            record(&rec, 2000);
            let done = rec.finish().unwrap();
            eprintln!("{ext}: {name}, {} pictures, {} dropped", done.frames, done.dropped);
            assert!(done.frames > 0);
        }
        last_frame(Path::new("target/window-alone.mp4")).unwrap().save("target/window-alone.png").unwrap();
        crate::capture::window_only(w, area, false)().unwrap().save("target/window-alone-still.png").unwrap();
    }

    /// A GIF lasts as long as what was recorded, at any frame rate.
    #[test]
    fn gif_keeps_its_length() {
        for fps in [15u32, 24, 30] {
            let frames: Vec<Vec<u8>> = (0..fps * 2).map(|i| vec![(i * 4) as u8; 32 * 16 * 4]).collect();
            let out = std::env::temp_dir().join(format!("sharecrab-len-{}.gif", crate::naming::random_u64()));
            encode_gif_frames(&frames, 32, 16, fps, &out).unwrap();
            let data = std::fs::read(&out).unwrap();
            let mut dec = gif::DecodeOptions::new().read_info(&data[..]).unwrap();
            let mut total = 0u32;
            while let Some(f) = dec.read_next_frame().unwrap() {
                total += f.delay as u32;
            }
            assert!((199..=201).contains(&total), "{fps} fps: {total} hundredths instead of 200");
            let _ = std::fs::remove_file(&out);
        }
    }

    /// The frame rates in Settings: with something new to show at every moment, the video has that
    /// many pictures a second.
    #[test]
    fn videos_have_the_chosen_frame_rate() {
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        let area = Rect { x: m.x, y: m.y, w: 640, h: 360 };
        for fps in [24u32, 30, 60] {
            let plan = crate::webcam::CamPlan { device: String::new(), corner: crate::settings::Corner::TopLeft, round: false, width: 30, margin: 8, mirror: false };
            let cam = crate::webcam::Camera::made_up(plan, (640, 360), |i| ([(i * 9) as u8, 200, 30, 255].repeat(160 * 90), 160, 90));
            let extras = Extras { camera: Some(Arc::new(cam)), ..Default::default() };
            let out = std::env::temp_dir().join(format!("sharecrab-rate-{}.mp4", crate::naming::random_u64()));
            let rec = start_with(area, fps, false, false, out.clone(), 8000, false, Default::default(), extras).unwrap();
            record(&rec, 2000);
            rec.finish().unwrap();
            let mut times = Vec::new();
            {
                let _s = mf::Session::start().unwrap();
                mf::decode(&out, |_, _, _, t| times.push(t)).unwrap();
            }
            let _ = std::fs::remove_file(&out);
            let rate = (times.len() - 1) as f64 * 1e7 / (times[times.len() - 1] - times[0]) as f64;
            eprintln!("{fps} chosen: {} pictures, {rate:.1} a second", times.len());
            // (A busy computer may miss some.)
            assert!((0.75..1.1).contains(&(rate / fps as f64)), "{fps} chosen, {rate:.1} in the video");
        }
    }

    /// A pause isn't in the video: one second, a pause, half a second more lasts 1.5 seconds.
    #[test]
    fn pauses_are_not_in_the_video() {
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        let region = Rect { x: m.x, y: m.y, w: 320, h: 240 };
        for gif in [false, true] {
            let out = std::env::temp_dir().join(format!("sharecrab-pause-{}.{}", crate::naming::random_u64(), if gif { "gif" } else { "mp4" }));
            let rec = start(region, 30, false, false, out.clone(), 4000, gif).unwrap();
            record(&rec, 1000);
            rec.clock.set_paused(true);
            std::thread::sleep(Duration::from_millis(1200));
            rec.clock.set_paused(false);
            record(&rec, 1500);
            let kept = rec.clock.elapsed().as_secs_f64();
            rec.finish().unwrap();
            assert!((1.2..1.8).contains(&kept), "{kept:.2} s on the clock");
            if gif {
                let data = std::fs::read(&out).unwrap();
                let mut dec = gif::DecodeOptions::new().read_info(&data[..]).unwrap();
                let mut total = 0u32;
                while let Some(f) = dec.read_next_frame().unwrap() {
                    total += f.delay as u32;
                }
                assert!((115..190).contains(&total), "GIF lasts {total} hundredths");
            } else {
                let mut last = 0i64;
                let _s = mf::Session::start().unwrap();
                mf::decode(&out, |_, _, _, t| last = last.max(t)).unwrap();
                assert!((8_000_000..18_000_000).contains(&last), "last picture at {} ms", last / 10_000);
            }
            let _ = std::fs::remove_file(&out);
        }
    }

    /// The webcam's picture (a made-up one here, no camera is used) is in the recording, on both
    /// paths: from the graphics card and through memory.
    #[test]
    fn webcam_is_in_the_recording() {
        let _turn = one_at_a_time();
        use crate::settings::Corner;
        use crate::webcam::{CamPlan, Camera};
        let m = crate::capture::cursor_monitor();
        let area = Rect { x: m.x, y: m.y, w: 640, h: 360 };
        let plan = CamPlan { device: String::new(), corner: Corner::BottomRight, round: false, width: 25, margin: 20, mirror: false };
        for direct in [true, false] {
            // Green, as a camera would deliver it.
            let cam = Camera::made_up(plan.clone(), (640, 360), |_| ([20u8, 200, 30, 255].repeat(320 * 180), 320, 180));
            std::thread::sleep(Duration::from_millis(100));
            let extras = Extras { camera: Some(Arc::new(cam)), ..Default::default() };
            let out = std::env::temp_dir().join(format!("sharecrab-cam-{}.{}", crate::naming::random_u64(), if direct { "mp4" } else { "gif" }));
            let rec = start_with(area, 30, true, false, out.clone(), 8000, !direct, Default::default(), extras).unwrap();
            record(&rec, 800);
            rec.finish().unwrap();
            let img = if direct {
                last_frame(&out).unwrap()
            } else {
                let f = std::fs::File::open(&out).unwrap();
                image::load(std::io::BufReader::new(f), image::ImageFormat::Gif).unwrap().to_rgba8()
            };
            let _ = std::fs::remove_file(&out);
            // 160 × 90 at (460, 250).
            for (x, y) in [(470, 260), (540, 295), (610, 330)] {
                let p = img.get_pixel(x, y);
                assert!((p[0] as i32 - 30).abs() < 25 && (p[1] as i32 - 200).abs() < 25 && (p[2] as i32 - 20).abs() < 25, "direct {direct}: {p:?} at {x},{y}");
            }
        }
    }

    /// Plain colours come back as they were (within what H.264 allows), at every size and on both
    /// ways into the encoder: from memory and as graphics-card textures.
    #[test]
    fn video_colours_are_right() {
        let _turn = one_at_a_time();
        let colours = [[30u8, 200, 20], [200, 30, 40], [20, 40, 220], [240, 220, 30], [128, 128, 128], [255, 255, 255], [0, 0, 0], [255, 0, 255]];
        let mut worst = 0;
        for (w, h) in [(640u32, 360u32), (852, 486), (1280, 720), (1920, 1080), (2560, 1440)] {
            for (texture, h265) in [(false, false), (false, true), (true, false), (true, true)] {
                let setup = Extras { h265, ..Default::default() }.setup();
                let px: Vec<u8> = (0..w * h).flat_map(|i| { let c = colours[((i % w) * 8 / w) as usize]; [c[2], c[1], c[0], 255] }).collect();
                let out = std::env::temp_dir().join(format!("sharecrab-col-{}.mp4", crate::naming::random_u64()));
                let _s = mf::Session::start().unwrap();
                let name;
                if texture {
                    let m = crate::capture::cursor_monitor();
                    let Some(mut d) = Duplicator::new(Rect { x: m.x, y: m.y, w: w as i32, h: h as i32 }, true) else { continue };
                    let mgr = mf::manager_for(&d.device).unwrap();
                    let wr = mf::Writer::with(mf::Target::File(&out), w, h, 30, 20_000, Some((d.device.clone(), mgr)), 0, setup).unwrap();
                    name = wr.encoder_name();
                    let p = d.painter().unwrap();
                    let (pic, t) = (p.picture_texture(w, h).unwrap(), p.video_texture(w, h).unwrap());
                    p.upload(&pic, &px, w);
                    assert!(p.to_video(&pic, &t, w, h));
                    for i in 0..5i64 {
                        wr.write_sample(&mf::texture_sample(&t, i * 333_333).unwrap(), 333_333).unwrap();
                    }
                    wr.finish().unwrap();
                } else {
                    let wr = mf::Writer::set_up(&out, w, h, 30, 20_000, 0, setup).unwrap();
                    name = wr.encoder_name();
                    for i in 0..5i64 {
                        wr.write(&px, i * 333_333, 333_333).unwrap();
                    }
                    wr.finish().unwrap();
                }
                let f = last_frame(&out).unwrap();
                let _ = std::fs::remove_file(&out);
                // Windows' software H.265 encoder names the colours in the MP4 only, not in the video
                // itself, and Windows' decoder looks only there: it guesses for small pictures.
                if h265 && h <= 576 && name.contains("software") {
                    continue;
                }
                for (i, c) in colours.iter().enumerate() {
                    let p = f.get_pixel(w * i as u32 / 8 + w / 16, h / 2);
                    let e = (0..3).map(|k| (p[k] as i32 - c[k] as i32).abs()).max().unwrap();
                    worst = worst.max(e);
                    eprintln!("{w}x{h} texture {texture} H.265 {h265}: {c:?} became {:?} ({e})", &p.0[..3]);
                }
            }
        }
        assert!(worst <= 4, "a colour is off by {worst}");
    }

    /// A recording takes less than replay's fixed bitrate where little moves, and never more.
    #[test]
    fn recordings_save_on_easy_pictures() {
        let _turn = one_at_a_time();
        let _s = mf::Session::start().unwrap();
        let (w, h) = (1280usize, 720usize);
        let noise = |x: usize, y: usize, n: usize| ((x * 7919 + y * 104_729 + n * 1_299_709) as u32).wrapping_mul(2_654_435_761) >> 24;
        // A small part that is new in each picture, on a plain desktop, and pictures that are new all over.
        let easy = |x: usize, y: usize, n: usize| if x < 200 && y < 120 { noise(x / 4, y / 4, n) } else { 60 };
        let busy = |x: usize, y: usize, n: usize| noise(x / 4, y / 4, n);
        let size = |setup: mf::Setup, look: &dyn Fn(usize, usize, usize) -> u32| {
            let out = Gone([(); 2].map(|_| std::env::temp_dir().join(format!("sharecrab-size-{}.mp4", crate::naming::random_u64()))));
            let wr = mf::Writer::set_up(&out.0[0], w as u32, h as u32, 30, 6000, 0, setup).unwrap();
            let by = wr.encoder_name();
            for n in 0..90 {
                let px: Vec<u8> = (0..w * h).flat_map(|i| [look(i % w, i / w, n) as u8; 4]).collect();
                wr.write(&px, n as i64 * 333_333, 333_333).unwrap();
            }
            wr.finish().unwrap();
            (std::fs::metadata(&out.0[0]).unwrap().len() as f64, by)
        };
        // (Too small for a card's encoder, so Windows' own takes over.)
        assert!(mf::makes(None, Extras::default().setup(), 128, 48, 30, 1000).is_some());
        for card in [true, false] {
            for (what, look) in [("easy", &easy as &dyn Fn(usize, usize, usize) -> u32), ("busy", &busy)] {
                let (now, by) = size(mf::Setup { card, ..Extras::default().setup() }, look);
                let (fixed, _) = size(mf::Setup { card, ..mf::OURS }, look);
                eprintln!("{what}, {by}: {now} bytes, {fixed} at a fixed bitrate");
                let most = if by.starts_with("NVIDIA") && what == "easy" { 0.95 } else { 1.03 };
                assert!(now <= fixed * most, "{what}, {by}: {now} bytes, {fixed} at a fixed bitrate");
            }
        }
    }

    /// Files that go when the test ends, also when it fails: they show the screen.
    struct Gone([PathBuf; 2]);

    impl Drop for Gone {
        fn drop(&mut self) {
            for file in &self.0 {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    /// The exact copy of a real recording: all its pictures together are what was on screen, and
    /// it lasts as long as the video. (The area is small; nothing is kept.)
    #[test]
    fn recordings_get_an_exact_copy() {
        if crate::capture::no_screen("recordings_get_an_exact_copy") {
            return;
        }
        let _turn = one_at_a_time();
        use image::AnimationDecoder;
        let m = crate::capture::cursor_monitor();
        // A corner of the screen where nothing is moving right now.
        let area = [(10, 10), (m.w - 330, 10), (10, m.h - 260), (m.w - 330, m.h - 260), (m.w / 2, m.h / 2)]
            .map(|(x, y)| Rect { x: m.x + x, y: m.y + y, w: 320, h: 200 })
            .into_iter()
            .max_by_key(|a| {
                let one = crate::capture::grab(*a, false).unwrap();
                std::thread::sleep(Duration::from_millis(200));
                let two = crate::capture::grab(*a, false).unwrap();
                one.pixels().zip(two.pixels()).filter(|(p, q)| p == q).count()
            })
            .unwrap();
        for gif in [false, true] {
            let id = crate::naming::random_u64();
            let out = std::env::temp_dir().join(format!("sharecrab-ec-{id}.{}", if gif { "gif" } else { "mp4" }));
            let exact = out.with_extension("webp");
            let _gone = Gone([out.clone(), exact.clone()]);
            // A made-up camera changes the picture all the time, so there are many frames.
            let plan = crate::webcam::CamPlan { device: String::new(), corner: crate::settings::Corner::TopLeft, round: true, width: 30, margin: 8, mirror: false };
            let cam = crate::webcam::Camera::made_up(plan, (320, 200), |i| ([(i * 9) as u8, 200, 30, 255].repeat(160 * 90), 160, 90));
            let extras = Extras { camera: Some(Arc::new(cam)), exact: Some(exact.clone()), ..Default::default() };
            let rec = start_with(area, 30, false, false, out.clone(), 8000, gif, Default::default(), extras).unwrap();
            record(&rec, 1);
            // The screen is in use: pictures of several moments to compare with.
            let screens: Vec<_> = (0..8)
                .map(|_| {
                    std::thread::sleep(Duration::from_millis(125));
                    crate::capture::grab(area, false).unwrap()
                })
                .collect();
            let job = rec.exact_job();
            let done = rec.finish().unwrap();
            let job = job.lock().unwrap().take().expect("no exact copy");
            let missed = job.join().unwrap().unwrap();
            assert_eq!(missed, 0);
            let file = std::io::BufReader::new(std::fs::File::open(&exact).unwrap());
            let shown = image::codecs::webp::WebPDecoder::new(file).unwrap().into_frames().collect_frames().unwrap();
            let secs: f64 = shown.iter().map(|f| { let (n, d) = f.delay().numer_denom_ms(); n as f64 / d as f64 / 1000.0 }).sum();
            eprintln!("gif {gif}: {} frames in the recording, {} in the exact copy, {secs:.2} s", done.frames, shown.len());
            // As long as the recording itself (on a busy computer that starts a little later).
            let length = (done.frames + done.unchanged + done.dropped) as f64 / 30.0;
            assert!(shown.len() >= 15 && (secs - length).abs() < 0.15, "{secs:.2} s, the recording {length:.2} s");
            // The part outside the camera against the screen itself, as Windows gives it.
            let same = |a: &image::RgbaImage, b: &image::RgbaImage| (0..200u32).flat_map(|y| (150..320u32).map(move |x| (x, y))).filter(|(x, y)| a.get_pixel(*x, *y).0[..3] == b.get_pixel(*x, *y).0[..3]).count();
            let best = screens.iter().flat_map(|s| shown.iter().map(move |f| (s, f))).map(|(s, f)| same(s, f.buffer())).max().unwrap();
            eprintln!("{best} of {} pixels identical to the screen copy", 170 * 200);
            // The made-up camera is plain in its middle: exactly its colour in every picture.
            for f in &shown {
                let p = f.buffer().get_pixel(8 + 48, 8 + 48).0;
                assert!(p[0] == 30 && p[1] == 200, "{p:?}");
            }
            if let Some(why) = screen_busy(Some(area)) {
                not_compared(why);
            } else if screens.windows(2).all(|w| same(&w[0], &w[1]) == 170 * 200) {
                assert_eq!(best, 170 * 200, "not identical to the screen");
            } else {
                not_compared("something kept moving there");
            }
        }
    }

    /// The highest quality level's bitrate is accepted at the biggest usual size (4K, 60 frames).
    #[test]
    fn highest_quality_bitrate_is_accepted() {
        let _turn = one_at_a_time();
        let (w, h) = (3840u32, 2160u32);
        let kbps = crate::settings::quality_bitrate_kbps(w as i32, h as i32, 60, 2);
        let out = std::env::temp_dir().join(format!("sharecrab-hq-{}.mp4", crate::naming::random_u64()));
        let _s = mf::Session::start().unwrap();
        let wr = mf::Writer::new(&out, w, h, 60, kbps, 0).unwrap();
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i / w % 199) as u8, 60, 255]).collect();
        for i in 0..4 {
            wr.write(&px, i * 166_666, 166_666).unwrap();
        }
        wr.finish().unwrap();
        assert!(std::fs::metadata(&out).unwrap().len() > 1000);
        let _ = std::fs::remove_file(&out);
    }

    /// Above 4096 pixels the video is H.265, and it decodes back to what went in.
    #[test]
    fn very_big_recordings_are_h265() {
        let _turn = one_at_a_time();
        let (w, h) = (5120u32, 1440u32);
        let out = std::env::temp_dir().join(format!("sharecrab-big-{}.mp4", crate::naming::random_u64()));
        let _s = mf::Session::start().unwrap();
        let wr = match mf::Writer::new(&out, w, h, 30, 40_000, 0) {
            Ok(wr) => wr,
            Err(e) => {
                eprintln!("no H.265 encoder here: {e}");
                return;
            }
        };
        eprintln!("encoder: {}", wr.encoder_name());
        let px: Vec<u8> = (0..w * h).flat_map(|i| [((i % w) / 20) as u8, ((i / w) / 8) as u8, 90, 255]).collect();
        for i in 0..6 {
            wr.write(&px, i * 333_333, 333_333).unwrap();
        }
        wr.finish().unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.windows(4).any(|b| b == b"hvc1" || b == b"hev1"), "not H.265");
        match last_frame(&out) {
            Some(f) => {
                assert_eq!(f.dimensions(), (w, h));
                let p = f.get_pixel(2560, 720);
                assert!((p[2] as i32 - 128).abs() < 12 && (p[1] as i32 - 90).abs() < 12, "{p:?}");
            }
            None => eprintln!("no H.265 decoder here to look at it"),
        }
        let _ = std::fs::remove_file(&out);
    }

    /// GIFs the way they were (colours chosen per frame, changed rectangle) against now: how close
    /// each frame is to the recording, size, and how much still pixels change (flicker).
    #[test]
    #[ignore]
    fn gif_before_and_after() {
        use image::{Rgba, RgbaImage};
        let (w, h) = (960u32, 540u32);
        let hash = |x: u32, y: u32| ((x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_mul(1_274_126_177) >> 16) as u8;
        let mut pm = tiny_skia::Pixmap::new(w, h * 2).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(30, 30, 34, 255));
        for i in 0..(h * 2 / 24) {
            crate::letters::draw_text(&mut pm, crate::icons::geo::Pos2::new(20.0, (i * 24) as f32), &format!("{i:03}  The quick brown fox jumps over the lazy dog - {}", i * 7919), crate::icons::geo::Color32::from_rgb(220, 220, 220), 17.0, false);
        }
        let text = RgbaImage::from_raw(w, h * 2, pm.data().to_vec()).unwrap();
        let game = RgbaImage::from_fn(w + 400, h * 2, |x, y| {
            let a = hash(x / 24, y / 24);
            let b = hash(x / 5, y / 5) / 4;
            let c = hash(x, y) / 16;
            let v = |k: u8| (k / 2).saturating_add(b).saturating_add(c);
            Rgba([v(a), v(a.wrapping_mul(3)), v(a.wrapping_mul(7)), 255])
        });
        // A desktop: smooth wallpaper, with a small colourful thing moving across it.
        let wall = |x: u32, y: u32| Rgba([(x * 200 / w) as u8 + 20, (y * 180 / h) as u8 + 30, 160 - (x * 100 / w) as u8, 255]);
        let sets: Vec<(&str, Vec<RgbaImage>)> = vec![
            ("text scroll", (0..30).map(|i| image::imageops::crop_imm(&text, 0, 5 * i, w, h).to_image()).collect()),
            ("game pan", (0..30).map(|i| image::imageops::crop_imm(&game, 3 * i, 3 * i, w, h).to_image()).collect()),
            (
                "desktop",
                (0..30u32)
                    .map(|i| {
                        RgbaImage::from_fn(w, h, |x, y| {
                            let (dx, dy) = (x as i32 - 100 - i as i32 * 20, y as i32 - 270);
                            if dx * dx + dy * dy < 80 * 80 { Rgba([hash(x / 8, y / 8), (128 + dx) as u8, (128 + dy) as u8, 255]) } else { wall(x, y) }
                        })
                    })
                    .collect(),
            ),
        ];
        let play = |data: &[u8]| -> Vec<Vec<u8>> {
            let mut o = gif::DecodeOptions::new();
            o.set_color_output(gif::ColorOutput::RGBA);
            let mut dec = o.read_info(data).unwrap();
            let mut canvas = vec![0u8; (w * h * 4) as usize];
            let mut v = Vec::new();
            while let Some(f) = dec.read_next_frame().unwrap() {
                for y in 0..f.height as usize {
                    for x in 0..f.width as usize {
                        let s = &f.buffer[(y * f.width as usize + x) * 4..][..4];
                        if s[3] > 0 {
                            canvas[((y + f.top as usize) * w as usize + x + f.left as usize) * 4..][..4].copy_from_slice(s);
                        }
                    }
                }
                v.push(canvas.clone());
            }
            v
        };
        for (name, shots) in &sets {
            let bgra: Vec<Vec<u8>> = shots.iter().map(|f| f.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect()).collect();
            let out = std::env::temp_dir().join(format!("sharecrab-ba-{}.gif", crate::naming::random_u64()));
            let before = {
                let mut buf = Vec::new();
                let mut enc = gif::Encoder::new(&mut buf, w as u16, h as u16, &[]).unwrap();
                let mut shown = vec![0u8; bgra[0].len()];
                for (i, px) in bgra.iter().enumerate() {
                    let r = if i == 0 { Some(Rect { x: 0, y: 0, w: w as i32, h: h as i32 }) } else { crate::gifrec::changed_rect(px, &shown, w as usize, h as usize) };
                    let Some(r) = r else { continue };
                    let mut rgba = image::imageops::crop_imm(&shots[i], r.x as u32, r.y as u32, r.w as u32, r.h as u32).to_image().into_raw();
                    let mut f = gif::Frame::from_rgba_speed(r.w as u16, r.h as u16, &mut rgba, 10);
                    (f.left, f.top, f.delay, f.dispose) = (r.x as u16, r.y as u16, 7, gif::DisposalMethod::Keep);
                    enc.write_frame(&f).unwrap();
                    shown.copy_from_slice(px);
                }
                drop(enc);
                buf
            };
            let t = Instant::now();
            encode_gif_frames(&bgra, w, h, 15, &out).unwrap();
            let took = t.elapsed().as_millis();
            let after = std::fs::read(&out).unwrap();
            let _ = std::fs::remove_file(&out);
            let plain = {
                let mut rec = GifRecorder::new(w, h).unwrap();
                for (i, f) in bgra.iter().enumerate() {
                    rec.push(f, i as i64 * 666_666).unwrap();
                }
                rec.finish(&out, 20_000_000, false).unwrap();
                let b = std::fs::read(&out).unwrap();
                let _ = std::fs::remove_file(&out);
                b
            };
            for (what, data) in [("before", &before), ("now", &after), ("now, no pattern", &plain)] {
                let v = play(data);
                let (mut psnr, mut soft, mut flick, mut still) = (0.0, 0.0, 0u64, 0u64);
                for (i, (a, b)) in v.iter().zip(shots).enumerate() {
                    let b = b.as_raw();
                    let mse = |a: &[u8], b: &[u8]| a.chunks_exact(4).zip(b.chunks_exact(4)).map(|(p, q)| (0..3).map(|c| (p[c] as f64 - q[c] as f64).powi(2)).sum::<f64>()).sum::<f64>() / (a.len() / 4 * 3) as f64;
                    let db = |e: f64| 10.0 * (65025.0 / e.max(1e-3)).log10();
                    psnr += db(mse(a, b));
                    // As seen from a little further away (4 × 4 averages): what the eye makes of patterns.
                    let small = |p: &[u8]| image::imageops::thumbnail(&RgbaImage::from_raw(w, h, p.to_vec()).unwrap(), w / 4, h / 4).into_raw();
                    soft += db(mse(&small(a), &small(b)));
                    if i > 0 {
                        for ((a, p), (s, q)) in a.chunks_exact(4).zip(v[i - 1].chunks_exact(4)).zip(b.chunks_exact(4).zip(shots[i - 1].as_raw().chunks_exact(4))) {
                            if s == q {
                                still += 1;
                                flick += (a != p) as u64;
                            }
                        }
                    }
                }
                let n = v.len() as f64;
                eprintln!("{name:12} {what:16} {:>6} KB  {:.1} dB, from further away {:.1} dB, still pixels that changed: {:.2} %", data.len() / 1000, psnr / n, soft / n, flick as f64 * 100.0 / still.max(1) as f64);
            }
            let t = Instant::now();
            let mut rec = GifRecorder::for_exact(w, h).unwrap();
            for (i, f) in bgra.iter().enumerate() {
                rec.push(f, i as i64 * 666_666).unwrap();
            }
            let pushed = t.elapsed().as_millis();
            rec.finish_exact(&out, 20_000_000, &Default::default()).unwrap();
            eprintln!("{name}: GIF written in {took} ms; exact copy {} KB, kept in {pushed} ms, written in {} ms", std::fs::metadata(&out).unwrap().len() / 1000, t.elapsed().as_millis() - pushed);
            let _ = std::fs::remove_file(&out);
        }
    }

    /// Records the real screen to MP4 and to GIF for a moment.

    #[test]
    fn records_the_screen() {
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        let region = Rect { x: m.x, y: m.y, w: 640, h: 360 };
        for gif in [false, true] {
            let out = std::env::temp_dir().join(format!("sharecrab-screen-{}.{}", crate::naming::random_u64(), if gif { "gif" } else { "mp4" }));
            let rec = start(region, if gif { 15 } else { 30 }, true, false, out.clone(), 4000, gif).unwrap();
            eprintln!("encoder: {}", rec.encoder_name);
            record(&rec, 700);
            let done = rec.finish().unwrap();
            eprintln!("{} frames written, {} dropped", done.frames, done.dropped);
            assert!(done.frames >= 1);
            assert!(std::fs::metadata(&out).unwrap().len() > 500);
            let _ = std::fs::remove_file(&out);
        }
    }
}
