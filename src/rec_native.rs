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
#[cfg(any(windows, test))]
use crate::clock::REFRESH_AT_LEAST;
use crate::gifrec::{self, GifRecorder};
use crate::mf;
#[cfg(windows)]
use crate::os::film::Film;
#[cfg(windows)]
use crate::locks::Mutex;
#[cfg(windows)]
use crate::{clock::{goes_on, held}, gpu::HdrMode, webcam::{Ring, RingLook}};
use crate::webcam::Camera;
mod exact;
use exact::{put_exact, Exact, ExactSlot};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
#[cfg(any(windows, test))]
use std::time::Instant;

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
    rec.finish(out, frames.len() as i64 * d, gifrec::Style { dither: true, ..Default::default() }).map(|_| ())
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
    pub gif: gifrec::Style,
    /// Also write an exact copy (lossless animated WebP) here.
    pub exact: Option<PathBuf>,
    /// A ring around the mouse pointer.
    pub highlight: bool,
    /// Only this window, not what's behind it or in front of it.
    #[cfg(windows)]
    pub window: Option<PickedWindow>,
    /// The video in H.265 instead of H.264.
    pub h265: bool,
    /// The temporary file with the pictures of a GIF or an exact copy.
    pub kept: gifrec::Kept,
    /// That of a GIF's exact copy when the GIF is smaller than what is recorded.
    pub copys: gifrec::Kept,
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

#[cfg(windows)]
impl Extras {
    /// A window was wanted by itself, and the screen is recorded there.
    fn tell_covered(&self, from: Option<&Duplicator>) {
        if self.window.is_some() && !from.is_some_and(|d| d.is_window()) {
            crate::faults::say(NOT_BY_ITSELF.into());
        }
    }
}

/// A window whose own pictures the system doesn't give.
pub const NOT_BY_ITSELF: &str = "The window can't be recorded by itself here: what lies over it is in the recording too.";

impl Default for Extras {
    fn default() -> Self {
        Extras {
            camera: None,
            #[cfg(windows)]
            hdr: HdrMode::default(),
            gif: gifrec::Style { dither: true, ..Default::default() },
            exact: None,
            highlight: false,
            #[cfg(windows)]
            window: None,
            h265: false,
            kept: gifrec::Kept::new(),
            copys: gifrec::Kept::new(),
        }
    }
}

/// How many frames may wait for the encoder before new ones are dropped.
pub(crate) const QUEUE: usize = 4;

#[cfg_attr(test, derive(Default))]
pub struct NativeRec {
    exact: ExactSlot,
    stop: Arc<AtomicBool>,
    /// Throw the recording away: no time is spent on finishing it.
    discard: Arc<AtomicBool>,
    pub clock: Arc<RecClock>,
    /// True: the window was closed before there was a picture of it.
    pub capture: Option<JoinHandle<bool>>,
    pub encoder: Option<JoinHandle<Result<Written, String>>>,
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
    /// Stop without finishing the file (it's thrown away). Files that came to their place before are given back: the
    /// one at `target`, and the exact copy.
    pub fn discard(self, target: &Path) -> Vec<PathBuf> {
        self.discard.store(true, Ordering::SeqCst);
        let exact = self.exact.clone();
        let whole = self.finish().is_ok_and(|done| done.frames > 0);
        let job = exact.lock().ok().and_then(|mut e| e.take());
        let copy = job.and_then(|j| Some(j.join().ok()?.ok()?.0));
        whole.then(|| target.to_path_buf()).into_iter().chain(copy).collect()
    }

    /// Where the exact copy's job will be (look after `finish`).
    pub fn exact_job(&self) -> ExactSlot {
        self.exact.clone()
    }

    /// The encoder has stopped by itself.
    pub fn ended(&self) -> bool {
        self.encoder.as_ref().is_some_and(|h| h.is_finished())
    }

    /// Nothing is filmed from now on. (`finish` waits for the rest.)
    pub fn film_no_more(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Stop and wait for the file to be finished.
    pub fn finish(mut self) -> Result<Done, String> {
        self.film_no_more();
        let filmed = self.capture.take().map(|c| c.join());
        let why = |e| if matches!(filmed, Some(Ok(true))) { crate::record::GONE.into() } else { e };
        let (frames, mut cut, silent) = match self.encoder.take() {
            Some(h) => h.join().unwrap_or_else(|_| Err("the recorder stopped unexpectedly".into())).map_err(why)?,
            None => (0, None, None),
        };
        if matches!(filmed, Some(Err(_))) {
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
    #[cfg(windows)]
    if extras.window.is_some_and(|w| !w.shown()) {
        return Err(crate::record::GONE.into());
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
    let (clock2, stop3, discard2, style, exact_out, exact2, setup, kept, copys) = (clock.clone(), stop.clone(), discard.clone(), extras.gif, extras.exact.clone(), exact.clone(), extras.setup(), extras.kept.clone(), extras.copys.clone());
    let encoder = std::thread::Builder::new()
        .name("recorder-encoder".into())
        .spawn(move || {
            crate::faults::part_of(crate::faults::Code::Record);
            if gif {
                encode_gif(&out, w as u32, h as u32, frame_rx, free_tx, ready_tx, style, round, discard2, exact_out, exact2, kept, copys)
            } else {
                encode_mp4(&out, w as u32, h as u32, fps, bitrate_kbps, setup, frame_rx, free_tx, ready_tx, audio, clock2, stop3, || exact_out.and_then(|p| Exact::start(p, w as u32, h as u32, &exact2, discard2, kept)))
            }
        })
        .map_err(|e| e.to_string())?;
    let encoder_name = match ready_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(name)) => name,
        Ok(Err(e)) => {
            let _ = encoder.join();
            return Err(e);
        }
        Err(_) => {
            stop.store(true, Ordering::SeqCst);
            return Err("the video encoder didn't start".into());
        }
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
pub(crate) use crate::sys::film::capture_loop;

#[cfg(target_os = "linux")]
fn h265_works(_: Option<()>, _w: u32, _h: u32, _fps: u32, _kbps: u32) -> bool {
    mf::H265.name().is_some()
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
    /// For reading a picture back, made with the first one that is.
    staging: Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
    /// The area's top-left corner on the screen.
    origin: (i32, i32),
    /// The recorded area, relative to its monitor.
    area: Rect,
    meta: Vec<u8>,
    pointer: Option<(i32, i32)>,
    /// `staging` holds a picture.
    has_copy: bool,
    /// Where the part of the area ends that the screen shows: a game can make the screen smaller.
    reaches: (i32, i32),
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
    /// It came soon after the one before.
    moves: bool,
    /// How long the next picture of a screen or window that moves is waited for (ms). Beside a game, Windows brings many of them
    /// late. (At 60 a second beside a full graphics card, 127 of 841 were missing without the wait, and 17 with it. The
    /// game stayed as fast.)
    late: u32,
    /// Brings the pictures of a screen (see `start_film`), at least `apart` ms after each other.
    film: Option<Film>,
    apart: u32,
    /// It is in `READING`.
    listed: bool,
    /// A program had the screen to itself (exclusive full screen) when that was last looked at.
    alone: (bool, Instant),
    /// The newest picture is one that came in a pause.
    in_pause: bool,
    /// When a turned screen's reader was looked for last.
    tried: Instant,
    /// The older screen copy, while it's needed.
    older: Option<crate::capture::GdiGrabber>,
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
    let until = Instant::now() + wait;
    let mut got = None;
    // (The reader can close meanwhile.)
    while got.is_none() && Instant::now() < until && READING.lock().is_ok_and(|r| r.contains(&screen)) {
        got = answer.recv_timeout(Duration::from_millis(50)).ok();
    }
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
    film: Film,
    /// It was out of sight, and no picture came since.
    away: bool,
}

/// How long a window that comes back has for its second picture, besides what is wanted between two (`pace`).
#[cfg(windows)]
const COMES_BACK: Duration = Duration::from_millis(100);

#[cfg(windows)]
impl Drop for WindowPictures {
    fn drop(&mut self) {
        // The window closed this moment: while Windows is still taking it away, closing the session
        // never returns.
        if !self.window.shown() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(windows)]
impl Drop for Duplicator {
    fn drop(&mut self) {
        self.listed(false);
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

/// How much of an area of this size, whose corner is at `origin`, is on `screen`. (None: on any.)
#[cfg(any(windows, test))]
fn still_shown((w, h): (i32, i32), origin: (i32, i32), screen: Option<Rect>) -> (i32, i32) {
    screen.map_or((w, h), |s| ((s.x + s.w - origin.0).clamp(0, w), (s.y + s.h - origin.1).clamp(0, h)))
}

#[test]
fn a_turned_screen_shows_less_of_the_area() {
    let screen = |x, w, h| Some(Rect { x, y: 0, w, h });
    assert_eq!(still_shown((1920, 1080), (0, 0), None), (1920, 1080));
    assert_eq!(still_shown((1920, 1080), (-1920, 0), screen(-1920, 1920, 1080)), (1920, 1080));
    assert_eq!(still_shown((1920, 1080), (-1080, 0), screen(-1080, 1080, 1920)), (1080, 1080));
    assert_eq!(still_shown((400, 300), (1000, 1000), screen(0, 800, 600)), (0, 0));
}

#[cfg(windows)]
impl Duplicator {
    /// The window's pictures when one is wanted; the screen's otherwise, or when Windows can't give them.
    fn open(area: Rect, window: Option<PickedWindow>, video: bool) -> Option<Duplicator> {
        if let Some(d) = window.and_then(|w| Self::of_window(w, area, video)) {
            return Some(d);
        }
        // (It closed meanwhile: the screen shows what was behind it.)
        if window.is_some_and(|w| !w.shown()) {
            return None;
        }
        let mut d = Self::new(area, video)?;
        d.start_film();
        Some(d)
    }

    /// The pictures of a screen that is recorded come from Windows' own film where that is as good. A screen's reader
    /// lends one picture at a time, and beside a game that fills the graphics card the copy of it is late: of 601
    /// pictures 160 were missing, and 5 with the film. Only one of both is open: the two together cost the game 2 %.
    /// (Not with HDR: a film has normal colours. And not while a program has the screen to itself: Windows films only a
    /// part of its pictures then.)
    fn start_film(&mut self) {
        let Source::Screen(dup, output) = &mut self.from else { return };
        self.alone = (crate::gamecap::exclusive_fullscreen(), Instant::now());
        if crate::gpu::hdr_state(output).is_some() || (self.alone.0 && dup.is_some()) {
            return;
        }
        let Ok(screen) = (unsafe { output.GetDesc() }) else { return };
        let r = screen.DesktopCoordinates;
        let whole = (self.area.w, self.area.h) == (r.right - r.left, r.bottom - r.top);
        self.film = Film::of_screen(&self.device, screen.Monitor, self.apart, !whole);
        if self.film.is_some() {
            (*dup, self.screen_hdr) = (None, None);
            self.listed(false);
        }
    }

    /// Whether screenshots ask here for a picture of this screen: only while its reader is open, as they open one
    /// themselves else.
    fn listed(&mut self, now: bool) {
        if let (Some(s), Ok(mut all), true) = (self.screen, READING.lock(), self.listed != now) {
            if now {
                all.push(s);
            } else if let Some(i) = all.iter().position(|x| *x == s) {
                all.remove(i);
            }
            self.listed = now;
        }
    }

    /// Returns once the first picture is there. None: Windows gives none (a minimised window).
    fn of_window(window: PickedWindow, area: Rect, video: bool) -> Option<Duplicator> {
        let (device, ctx) = crate::os::card::device(None, video)?;
        let pictures = WindowPictures { window, film: Film::of_window(&device, window.hwnd as _).ok()?, away: false };
        let mut d = Self::with(Source::Window(pictures), device, ctx, (area.x, area.y), Rect { x: 0, y: 0, ..area }, None)?;
        d.blank();
        let until = Instant::now() + Duration::from_secs(1);
        while !d.has_copy && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
            d.poll_window(false);
        }
        d.has_copy.then_some(d)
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
        let latest = crate::os::card::texture(&device, area.w as u32, area.h as u32, false)?;
        Some(Duplicator { from, device, ctx, latest, staging: None, origin, area, meta: Vec::new(), pointer: None, has_copy: false, reaches: (area.x + area.w, area.y + area.h), hdr: HdrMode::default(), game: false, screen_hdr, painter: None, screen: None, keep_until: None, whole: None, newest: None, moves: false, late: 0, film: None, apart: 8, listed: false, alone: (false, Instant::now()), older: None, in_pause: false, tried: Instant::now() })
    }

    fn is_window(&self) -> bool {
        matches!(self.from, Source::Window(_))
    }

    /// The newest picture all black: what the window doesn't cover stays that way.
    fn blank(&self) {
        let black = vec![0u8; (self.area.w * self.area.h * 4) as usize];
        unsafe { self.ctx.UpdateSubresource(&self.latest, 0, None, black.as_ptr() as *const _, self.area.w as u32 * 4, 0) };
    }

    /// Keep the area's part of a picture that Windows brought. The area begins at `from` in it.
    fn take(&mut self, new: &crate::os::film::Shown, from: (i32, i32)) -> bool {
        use windows::Win32::Graphics::Direct3D11::*;
        let mut d = D3D11_TEXTURE2D_DESC::default();
        unsafe { new.picture.GetDesc(&mut d) };
        let right = (from.0 + self.area.w).min(new.size.0).min(d.Width as i32);
        let bottom = (from.1 + self.area.h).min(new.size.1).min(d.Height as i32);
        // (What the screen or window no longer shows is black.)
        let other = std::mem::replace(&mut self.reaches, (right, bottom)) != (right, bottom);
        if other {
            self.blank();
        }
        let some = right > from.0 && bottom > from.1;
        if some {
            let bx = D3D11_BOX { left: from.0 as u32, top: from.1 as u32, front: 0, right: right as u32, bottom: bottom as u32, back: 1 };
            unsafe { self.ctx.CopySubresourceRegion(&self.latest, 0, 0, 0, 0, &new.picture, 0, Some(&bx)) };
            self.has_copy = true;
        }
        some || other
    }

    /// `poll` for a window. It can move and change its size meanwhile; the recording keeps its own.
    fn poll_window(&mut self, cursor: bool) -> bool {
        let wait = Duration::from_millis(self.wait() as u64);
        let second = COMES_BACK + Duration::from_millis(self.apart.into());
        let Source::Window(w) = &mut self.from else { return false };
        let offset = w.window.offset;
        let mut newest = w.film.newest(wait);
        // The first picture of a window that comes back can be empty: Windows gives it before the window has drawn itself.
        if !w.window.shown() {
            w.away = true;
        } else if newest.is_some() && std::mem::take(&mut w.away) {
            newest = w.film.newest(second).or(newest);
        }
        // (After the wait: the pointer is drawn from here.)
        if let Some(at) = crate::capture::window_rect_raw(w.window.hwnd as _) {
            self.origin = (at.x + offset.0, at.y + offset.1);
        }
        let hit = newest.is_some_and(|new| {
            self.came();
            self.take(&new, offset)
        });
        hit | (cursor && self.pointer_moved())
    }

    /// For an area inside one unrotated monitor; None otherwise (the older way is used then).
    /// `video`: a device Windows' video pipeline can use too (for the direct path).
    fn new(area: Rect, video: bool) -> Option<Duplicator> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::ID3D11Multithread;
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
                    if crate::os::card::turned(&output) {
                        return None;
                    }
                    let (device, ctx) = crate::os::card::device(Some(&adapter.cast().ok()?), video)?;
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
                    d.listed(true);
                    return Some(d);
                }
            }
            None
        }
    }

    /// Did anything in the area (or the pointer over it, when it's recorded) change since the
    /// last call? A changed area is copied (on the graphics card) to be read with `read`.
    /// None: the screen can't be read now (screen mode change, secure desktop, graphics card gone...).
    fn poll(&mut self, cursor: bool) -> Option<bool> {
        self.in_pause = false;
        // (Windows goes on saying that nothing is new.)
        crate::os::card::fault(&self.device).ok()?;
        if self.is_window() {
            return Some(self.poll_window(cursor));
        }
        if self.alone.1.elapsed() >= Duration::from_millis(250) {
            let alone = crate::gamecap::exclusive_fullscreen();
            let other = std::mem::replace(&mut self.alone, (alone, Instant::now())).0 != alone;
            // (With `alone` and a film, something else had the screen open. It's tried again.)
            if (other || self.film.as_ref().is_some_and(|f| alone || f.outdated() || crate::os::pc::asks_for_administrator())) && !self.reopen() {
                return None;
            }
        }
        if self.film.is_some() {
            return Some(self.poll_film(cursor));
        }
        self.poll_screen(cursor)
    }

    /// While no pictures are taken: only give screenshots theirs. What Windows brings by itself is taken all the same, else
    /// the first picture afterwards is one from before. False: the screen can't be read now, and the picture that is here
    /// is from before.
    fn rest(&mut self, cursor: bool) -> bool {
        self.note_asks();
        // (After a question of an administrator nothing is open: it's tried again.)
        let none = self.film.is_none() && matches!(self.from, Source::Screen(None, _));
        let before = (self.newest, self.in_pause);
        let read = !(none || self.is_window() || self.film.is_some() || self.asked()) || self.poll(cursor).is_some();
        self.in_pause = before.1 || self.newest != before.0;
        // (A window that isn't shown brings no other picture, and the one that is here is from the pause.)
        if self.in_pause && self.reaches != (0, 0) && matches!(&self.from, Source::Window(w) if !w.window.shown()) {
            self.blank();
            self.reaches = (0, 0);
        }
        self.has_copy &= read;
        read
    }

    /// `poll` for a screen that Windows films.
    fn poll_film(&mut self, cursor: bool) -> bool {
        let wait = Duration::from_millis(self.wait() as u64);
        let newest = self.film.as_mut().and_then(|f| f.newest(wait));
        let hit = newest.is_some_and(|new| {
            self.came();
            let (first, at) = (!self.has_copy, (self.area.x, self.area.y));
            self.take(&new, at) && (first || new.changed.as_ref().is_none_or(|all| all.iter().any(|r| self.touches(r.X, r.Y, r.Width, r.Height))))
        });
        hit | (cursor && self.pointer_moved())
    }

    /// The pointer moved in the area, or came or went.
    fn pointer_moved(&mut self) -> bool {
        let now = crate::capture::cursor_top_left().map(|(x, y)| (x - self.origin.0 + self.area.x, y - self.origin.1 + self.area.y));
        let near = |q: Option<(i32, i32)>| q.is_some_and(|(x, y)| self.touches(x, y, 64, 64));
        let hit = now != self.pointer && (near(now) || near(self.pointer));
        self.pointer = now;
        hit
    }

    /// `poll` for a screen's reader.
    fn poll_screen(&mut self, cursor: bool) -> Option<bool> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::*;
        let Source::Screen(dup, _) = &self.from else { return None };
        let dup = dup.clone()?;
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            match dup.AcquireNextFrame(self.wait(), &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    // Nothing new on the screen: a screenshot inside the recorded area has its picture.
                    if self.has_copy && self.asked() {
                        let a = self.area;
                        let (x, y) = self.origin;
                        // (On an HDR screen `latest` has the recording's colours: its source has all of them.)
                        let source = if self.screen_hdr.is_some() { self.painter.as_ref().and_then(|p| p.last_hdr()) } else { None };
                        let newest = source.unwrap_or_else(|| self.latest.clone());
                        self.answer_asks(&newest, Rect { x, y, w: self.reaches.0 - a.x, h: self.reaches.1 - a.y });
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
                            let open = self.open_again();
                            std::thread::sleep(Duration::from_millis(10));
                            if open {
                                break;
                            }
                        }
                        return self.poll_screen(cursor);
                    }
                    return Some(false);
                }
                Err(_) => return None,
            }
            let tex = res.and_then(|r| r.cast::<ID3D11Texture2D>().ok());
            self.note_asks();
            if info.LastPresentTime != 0 {
                self.came();
            }
            if let (Some(tex), Some(screen), true) = (&tex, self.screen, self.newest.is_some()) {
                self.answer_asks(tex, screen);
                self.keep_whole(tex);
            }
            let mut hit = false;
            if info.LastPresentTime != 0 {
                let a = self.area;
                let mut d = D3D11_TEXTURE2D_DESC::default();
                if let Some(tex) = &tex {
                    tex.GetDesc(&mut d);
                }
                // (What the screen no longer shows is black. A box that isn't in the picture can cost the device.)
                let reaches = ((a.x + a.w).min(d.Width as i32), (a.y + a.h).min(d.Height as i32));
                let other = tex.is_some() && std::mem::replace(&mut self.reaches, reaches) != reaches;
                if other {
                    self.blank();
                }
                hit = other || !self.has_copy || self.area_changed(&dup, info.TotalMetadataBufferSize as usize);
                if hit {
                    if let Some(tex) = tex {
                        let bx = D3D11_BOX { left: a.x as u32, top: a.y as u32, front: 0, right: reaches.0.max(a.x) as u32, bottom: reaches.1.max(a.y) as u32, back: 1 };
                        let made = if bx.right == bx.left || bx.bottom == bx.top {
                            // (None of the area is there.)
                            true
                        } else if d.Format == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT {
                            let (white, peak) = self.screen_hdr.unwrap_or((200.0, 1000.0));
                            let t = crate::gpu::Tone::new(self.hdr, self.game, white, peak);
                            let latest = self.latest.clone();
                            // (Without the graphics memory for it, there is no picture.)
                            self.painter().is_some_and(|p| p.tone(&tex, &bx, &latest, t))
                        } else {
                            self.ctx.CopySubresourceRegion(&self.latest, 0, 0, 0, 0, &tex, 0, Some(&bx));
                            true
                        };
                        self.has_copy |= made;
                        hit = made;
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

    /// Let Windows give its next picture `ms` after the last one. (By itself it does that after about 16.)
    fn pace(&mut self, ms: u32) {
        self.apart = ms;
        if let Source::Window(WindowPictures { film, .. }) = &self.from {
            film.pace(ms);
        }
        if let Some(film) = &self.film {
            film.pace(ms);
        }
    }

    /// A new picture is here.
    fn came(&mut self) {
        self.moves = self.newest.replace(Instant::now()).is_some_and(|at| !Duplicator::still(at, Instant::now()));
    }

    /// How long the next picture is waited for (ms): not at all once nothing has moved for a moment.
    fn wait(&self) -> u32 {
        self.newest.filter(|at| self.moves && !Duplicator::still(*at, Instant::now())).map_or(0, |_| self.late)
    }

    /// Whether a screen or window whose newest picture came `at` stands still now. (Pictures of a film are up to 42 ms apart.)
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
        let film = self.film.take();
        if self.is_window() || crate::os::pc::asks_for_administrator() {
            return false;
        }
        let open = self.open_again();
        // (Not one of a graphics card that is gone.)
        self.film = film.filter(|f| !open && !f.outdated() && !crate::os::card::is_gone(&self.device));
        if self.film.is_none() {
            self.start_film();
        }
        open || self.film.is_some()
    }

    fn open_again(&mut self) -> bool {
        let Source::Screen(dup, output) = &mut self.from else { return false };
        // (Windows opens a screen only once for a program.)
        *dup = None;
        (self.whole, self.newest) = (None, None);
        let now = crate::os::card::as_now(output);
        if let Some((now, _)) = &now {
            *output = now.clone();
        }
        // (The pictures of a turned screen come as they were before the turn.)
        let opened = if crate::os::card::turned(output) { None } else { unsafe { open_screen(output, &self.device) } };
        if let Some((_, r)) = now {
            self.moved(Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top });
        } else if let (Some(was), false) = (self.screen, crate::os::card::is_gone(&self.device)) {
            // (Windows no longer has it: nothing of the area is shown, whatever screen is at its place now.)
            self.moved(Rect { w: 0, h: 0, ..was });
        }
        let Some((new, hdr)) = opened else { return false };
        if let Source::Screen(dup, _) = &mut self.from {
            *dup = Some(new);
        }
        self.screen_hdr = hdr;
        self.listed(true);
        if let Some(p) = self.painter.as_mut() {
            p.forget_hdr();
        }
        true
    }

    /// The desktop has the same screen at another place now, or with another size.
    fn moved(&mut self, screen: Rect) {
        if let (Some(was), Ok(mut all), true) = (self.screen.replace(screen), READING.lock(), self.listed) {
            Direct::moves(&mut all, was, screen);
        }
        self.origin = (screen.x + self.area.x, screen.y + self.area.y);
    }

    fn painter(&mut self) -> Option<&mut crate::gpu::Painter> {
        if self.painter.is_none() {
            self.painter = crate::gpu::Painter::new(&self.device).ok();
        }
        self.painter.as_mut()
    }

    /// The screen is turned and Windows doesn't film it (an HDR screen, or Windows before 11 24H2).
    fn turned(&self) -> bool {
        self.film.is_none() && matches!(&self.from, Source::Screen(None, output) if crate::os::card::turned(output))
    }

    /// The older screen copy's picture as the newest one. While nothing at all moves on the
    /// screen, the driver gives none, not even a first one. The driver's next one replaces it.
    fn stand_in(&mut self) -> bool {
        if self.older.is_none() {
            self.older = crate::capture::GdiGrabber::new(self.area.w, self.area.h);
        }
        let (w, h) = self.on_screen();
        if (w, h) != (self.area.w, self.area.h) {
            self.blank();
        }
        let Some(g) = self.older.as_mut() else { return false };
        let px = g.grab(self.origin.0, self.origin.1, false);
        if w > 0 && h > 0 {
            let part = windows::Win32::Graphics::Direct3D11::D3D11_BOX { left: 0, top: 0, front: 0, right: w as u32, bottom: h as u32, back: 1 };
            unsafe { self.ctx.UpdateSubresource(&self.latest, 0, Some(&part), px.as_ptr() as *const _, self.area.w as u32 * 4, 0) };
        }
        true
    }

    /// How much of the area its screen shows now. (Beside a turned or smaller one is another, which nobody records.)
    fn on_screen(&self) -> (i32, i32) {
        still_shown((self.area.w, self.area.h), self.origin, self.screen)
    }

    /// A pause goes on and there is no reader: look for one, a turned screen once a second.
    fn again(&mut self) {
        if !self.turned() || self.tried.elapsed() >= Duration::from_secs(1) {
            self.tried = Instant::now();
            self.reopen();
        }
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
            if self.staging.is_none() {
                let mut same = D3D11_TEXTURE2D_DESC::default();
                from.GetDesc(&mut same);
                let to_read = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0, ..same };
                let _ = self.device.CreateTexture2D(&to_read, None, Some(&mut self.staging));
            }
            let Some(staging) = &self.staging else { return false };
            self.ctx.CopyResource(staging, from);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            if self.ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).is_err() {
                return false;
            }
            let (w, h) = (self.area.w as usize, self.area.h as usize);
            let row = w * 4;
            let pitch = m.RowPitch as usize;
            let src = std::slice::from_raw_parts(m.pData as *const u8, pitch * (h - 1) + row);
            for y in 0..h {
                dst[y * row..][..row].copy_from_slice(&src[y * pitch..][..row]);
            }
            self.ctx.Unmap(staging, 0);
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
            let normal = crate::os::card::texture(device, w, h, false)?;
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
    let mut d = match Direct::open(area, fps, cursor, game, &extras) {
        // (Windows' own drawing with the processor could do it too. The other way is made for the processor.)
        Ok(d) if !crate::os::card::has_video(d.device()) => return fail("no graphics card for video here".into()),
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    let (w, h) = d.size;
    if extras.h265 && !h265_works(Some(d.device()), w, h, fps, bitrate_kbps) {
        return fail(NO_H265.into());
    }
    let writer = match crate::savefile::in_time(&stop, || mf::manager_for(d.device()).and_then(|m| mf::Writer::with(mf::Target::File(out), w, h, fps, bitrate_kbps, Some((d.device().clone(), m)), audio.sources().len(), extras.setup()))) {
        Ok(wr) => wr,
        Err(e) => return fail(e),
    };
    if ready.send(Ok(format!("{} — direct from the graphics card", writer.encoder_name()))).is_ok() {
        extras.tell_covered(Some(&d.d));
    }

    // The exact copy gets each whole picture too.
    let mut exact = extras.exact.clone().and_then(|p| Exact::start(p, w, h, &exact_slot, discard, extras.kept.clone()));
    // (A picture from before isn't the first one.)
    d.answer();
    clock.begin();
    // Sound on the same clock as the picture.
    let (sound_tx, sound_rx) = std::sync::mpsc::channel::<crate::sound::Chunk>();
    let sound = (!audio.sources().is_empty()).then(|| crate::audio::start(&audio, clock.clone(), sound_tx, Some(out.with_extension(""))));
    let mut pace = crate::clock::Pace::new(Duration::from_nanos(1_000_000_000 / fps as u64));
    let mut last_time: i64 = -1;
    // (A pause ends the first one only.)
    let mut last_taken = None::<Instant>;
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
        let changed = d.changed();
        if changed.is_none() {
            // Not readable for a moment (a Windows prompt, a mode change): the last picture
            // simply lasts until it is again. (With a card that is gone it never is.)
            result = crate::os::card::fault(d.device());
            d.reopen();
            // (On a locked PC for hours: a picture in a video lasts 13 at most.)
            if result.is_err() || !clock.stands_long(last_time) {
                unchanged.fetch_add(1, Ordering::Relaxed);
                continue;
            }
        }
        let changed = changed == Some(true);
        let refresh = last_taken.is_none_or(|at| at.elapsed() >= REFRESH_AT_LEAST);
        if !d.ready() || (!changed && !refresh) {
            unchanged.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let Some(tex) = d.draw() else {
            last_taken = None; // (What changed is still to come.)
            dropped.fetch_add(u64::from(changed), Ordering::Relaxed);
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
    let end = clock.end().max(last_time + 1);
    if let Some(x) = exact.as_mut() {
        x.end(end);
    }
    if let Some(s) = sound {
        s.finish();
    }
    // (Once no picture can be written, no sound can either: that is told already.)
    let mut after = None;
    write_sound(&writer, &sound_rx, if result.is_ok() { &mut lost } else { &mut after });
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
    /// The webcam's picture and the ring at the last look for a change.
    cam_seen: u64,
    ring_seen: Option<Ring>,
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
    pub fn open(area: Rect, fps: u32, cursor: bool, game: bool, extras: &Extras) -> Result<Direct, String> {
        let Some(mut d) = Duplicator::open(area, extras.window, true) else {
            return Err("the screen can't be read through the graphics card here".into());
        };
        d.hdr = extras.hdr;
        d.game = game;
        // (Never more than half of the time that each picture has, so that it delays no other.)
        d.late = (500 / fps.max(1)).min(8);
        d.pace(500 / fps.max(1));
        // The card turns the picture into a video picture (and draws the webcam); without that the
        // processor does it.
        if d.painter().is_none() {
            return Err("the graphics card can't convert the picture here".into());
        }
        let (w, h) = (area.w as u32, area.h as u32);
        let pool: Vec<_> = (0..mf::GPU_POOL).filter_map(|_| d.painter().and_then(|p| p.video_texture(w, h))).collect();
        let whole = crate::os::card::texture(&d.device, w, h, false);
        let patch = crate::os::card::texture(&d.device, PATCH, PATCH, true);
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
            cam_seen: 0,
            ring_seen: None,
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
        let mut changed = self.d.poll(self.cursor).inspect(|_| self.d.older = None).or_else(|| self.beside())?;
        // A new webcam picture is a change too.
        self.cam_now = self.camera.as_ref().map(|c| c.seq()).unwrap_or(0);
        // (Compared with the last call: one that couldn't be drawn yet isn't a new one each time.)
        changed |= self.cam_now != std::mem::replace(&mut self.cam_seen, self.cam_now);
        self.ring_now = ring_in(self.highlight, self.d.origin);
        Some(changed | (self.ring_now != std::mem::replace(&mut self.ring_seen, self.ring_now)))
    }

    pub fn reopen(&mut self) -> bool {
        self.d.reopen()
    }

    /// The picture of a turned screen by the older screen copy. (Each second the screen is tried again: it can be
    /// turned back.)
    fn beside(&mut self) -> Option<bool> {
        if !self.d.turned() || crate::os::card::fault(&self.d.device).is_err() {
            return None;
        }
        if self.d.tried.elapsed() >= Duration::from_secs(1) {
            self.d.tried = Instant::now();
            if crate::os::pc::asks_for_administrator() || self.d.reopen() {
                return None;
            }
        }
        self.stood_in = self.d.stand_in();
        self.stood_in.then_some(true)
    }

    /// A reader's screen is at another place now. (Only one entry changes: a screen that took this place can be there too.)
    fn moves(all: &mut [Rect], was: Rect, now: Rect) {
        if let Some(s) = all.iter_mut().find(|s| **s == was) {
            *s = now;
        }
    }

    /// The desktop has the same screen at another place now.
    pub fn moved(&mut self, screen: Rect) {
        self.d.moved(screen);
    }

    /// A game fills the screen (an HDR one gets other colours than the desktop).
    pub fn set_game(&mut self, game: bool) {
        self.d.game = game;
    }

    /// While no pictures are taken: only give screenshots theirs.
    fn answer(&mut self) {
        if !self.d.rest(self.cursor) {
            self.stood_in = false;
            self.d.again();
        }
    }

    /// There is a picture to draw.
    pub fn ready(&mut self) -> bool {
        // A moment for the driver's first picture. (A game's is always waited for: the older way
        // gives black.)
        let at = *self.stand_in_at.get_or_insert_with(|| Instant::now() + Duration::from_millis(100));
        if !self.d.has_copy && !self.stood_in && !self.d.game && Instant::now() >= at {
            self.stood_in = self.d.stand_in();
            self.d.older = None;
            if self.d.screen_hdr.is_some() {
                crate::applog::line("Recording: nothing moves, so the first picture has Windows' normal colours instead of HDR.");
            }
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
        let tex = self.pool.iter().find(|t| mf::holders(t) == 1)?.clone();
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

/// The part of a screen showing HDR in an area over several screens, with a reader of its own: the older screen copy
/// has washed-out colours there.
#[cfg(windows)]
struct HdrBelow {
    part: Rect,
    from: Duplicator,
    px: Vec<u8>,
}

#[cfg(windows)]
impl HdrBelow {
    fn new(area: Rect, ready: impl Fn(Duplicator) -> Duplicator) -> Vec<HdrBelow> {
        let parts = hdr_screens().into_iter().filter_map(|s| s.intersect(&area));
        parts.filter_map(|part| Some(HdrBelow { part, from: ready(Duplicator::new(part, false)?), px: vec![0; (part.w * part.h * 4) as usize] })).collect()
    }

    /// Lays its newest picture over that of the older screen copy.
    fn lay(&mut self, all: &mut [u8], area: Rect) {
        if self.from.poll(false).is_none() {
            self.from.has_copy = false;
            if self.from.tried.elapsed() >= Duration::from_secs(1) {
                self.from.tried = Instant::now();
                self.from.reopen();
            }
            return;
        }
        if self.from.screen_hdr.is_none() || !self.from.read(&mut self.px) {
            return;
        }
        let (row, long) = (area.w as usize * 4, self.part.w as usize * 4);
        let first = (self.part.y - area.y) as usize * row + (self.part.x - area.x) as usize * 4;
        for (line, to) in self.px.chunks_exact(long).zip(all[first..].chunks_mut(row)) {
            to[..long].copy_from_slice(line);
        }
    }
}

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
    frames: std::sync::mpsc::SyncSender<Frame>,
    free: Receiver<Vec<u8>>,
    clock: Arc<RecClock>,
    extras: Extras,
) -> bool {
    let (w, h) = (area.w as usize, area.h as usize);
    let len = w * h * 4;
    let mut cam_seq = 0u64;
    let (mut ring_was, mut ring_drawn) = (None, None);
    let ready = |mut d: Duplicator| {
        (d.hdr, d.game) = (extras.hdr, game);
        d.pace((500 / fps.max(1)).min(16));
        d
    };
    // Straight from the graphics card when the area is on one monitor; the older screen copy
    // (GDI) otherwise, and as a fallback.
    let mut dupe = Duplicator::open(area, extras.window, false).map(ready);
    if dupe.is_none() && extras.window.is_some_and(|w| !w.shown()) {
        return true;
    }
    extras.tell_covered(dupe.as_ref());
    let window = dupe.as_ref().is_some_and(|d| d.is_window());
    let mut gdi = crate::capture::GdiGrabber::new(area.w, area.h);
    let mut lights = if dupe.is_none() { HdrBelow::new(area, ready) } else { Vec::new() };
    let (mut last_taken, mut lost) = (None::<Instant>, None::<Instant>);
    let (mut only_driver, mut driver_gave) = (false, false);
    // Since when there is no picture from the driver.
    let mut gone = None::<Instant>;
    let mut made = 0usize;
    clock.begin();
    let mut pace = crate::clock::Pace::new(Duration::from_nanos(1_000_000_000 / fps as u64));
    let mut last_time: i64 = -1;
    let begun = Instant::now();
    while goes_on(&stop, last_time >= 0, begun) {
        pace.wait();
        if held(&clock, &stop, last_time >= 0) {
            last_taken = None;
            // (Each reader: a screenshot asks them all.)
            for d in dupe.iter_mut().chain(lights.iter_mut().map(|l| &mut l.from)) {
                if !d.rest(cursor) {
                    d.again();
                }
            }
            continue;
        }
        // (One that was lost, by a question of an administrator or another screen mode, is mostly back at once.)
        if lost.is_some_and(|at| at.elapsed() >= REFRESH_AT_LEAST) {
            // (The same reader goes on where the screen is smaller now, and no longer holds the whole area.)
            let mut back = dupe.as_mut().is_some_and(|d| d.reopen());
            if !back {
                let new = match extras.window.filter(|_| window) {
                    Some(w) => Duplicator::of_window(w, area, false),
                    // (By its place only when the card is gone: another screen can be there now.)
                    None => dupe.as_ref().filter(|d| crate::os::card::is_gone(&d.device)).and_then(|_| Duplicator::open(area, None, false)),
                };
                (back, dupe) = (new.is_some(), new.map(ready).or(dupe));
            }
            lost = (!back).then(Instant::now);
        }
        // What changed since the last tick, as the graphics driver reports it.
        let report = dupe.as_mut().filter(|_| lost.is_none()).and_then(|d| d.poll(cursor));
        if report.is_some() {
            gone = None;
        } else if dupe.is_some() {
            lost.get_or_insert_with(Instant::now);
            gone.get_or_insert_with(Instant::now);
        }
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
        let again = last_taken.take().is_none(); // (Until the encoder has the picture.)
        // A buffer to fill: one the encoder handed back, or a new one while there are few.
        let mut buf = match free.try_recv() {
            Ok(b) => b,
            Err(_) if made < QUEUE + 2 => {
                made += 1;
                vec![0u8; len]
            }
            Err(_) => {
                dropped.fetch_add(u64::from(report != Some(false)), Ordering::Relaxed);
                continue;
            }
        };
        // An HDR screen is only read through the driver (the older way has other colours).
        let hdr = dupe.as_ref().is_some_and(|d| d.screen_hdr.is_some());
        only_driver |= hdr || game;
        let from_driver = report == Some(true) || ((game || hdr || window || again || cam_now != cam_seq) && report.is_some());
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
        driver_gave |= filled;
        // (A picture that stays for hours breaks the file off. The older way is refused while the PC is locked, and gives
        // the last one once more.)
        let lately = !clock.stands_long(last_time);
        let stands = only_driver && driver_gave && lately && (gone.is_none_or(|at| at.elapsed() < Duration::from_secs(2)) || crate::os::pc::asks_for_administrator());
        if !filled && (game || !window) && !stands {
            // Nothing from the driver (yet): the older way rather than nothing. (Once the driver gave a picture of a
            // game or an HDR screen, that one stands for a moment, and as long as Windows asks for an administrator.)
            if let Some(g) = gdi.as_mut() {
                buf.copy_from_slice(&g.grab(origin.0, origin.1, cursor && lights.is_empty())[..len]);
                if !lights.is_empty() {
                    lights.iter_mut().for_each(|l| l.lay(&mut buf, area));
                    // (The pointer is on top of all.)
                    if cursor {
                        let px = g.compose(origin.0, origin.1, true, |bits| bits[..len].copy_from_slice(&buf));
                        buf.copy_from_slice(&px[..len]);
                    }
                }
                if let Some(d) = dupe.as_ref().filter(|d| !d.is_window()) {
                    let (shown_w, shown_h) = d.on_screen();
                    for (y, line) in (0..).zip(buf.chunks_exact_mut(w * 4)) {
                        line[if y < shown_h { shown_w as usize * 4 } else { 0 }..].fill(0);
                    }
                }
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
        match frames.try_send(Frame { px: buf, time: t }) {
            Ok(()) => last_taken = Some(Instant::now()),
            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                dropped.fetch_add(u64::from(report != Some(false)), Ordering::Relaxed);
                made -= 1; // that buffer is gone; another may be made
            }
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break,
        }
    }
    // Where the video ends (the last picture lasts until then), then dropping `frames` tells
    // the encoder to finish.
    let end = clock.end().max(last_time + 1);
    let _ = frames.send(Frame { px: Vec::new(), time: end });
    last_time < 0 && extras.window.is_some_and(|w| !w.shown())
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
    stop: Arc<AtomicBool>,
    exact: impl FnOnce() -> Option<Exact>,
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
    let writer = match crate::savefile::in_time(&stop, || mf::Writer::set_up(out, w, h, fps, bitrate_kbps, audio.sources().len(), setup)) {
        Ok(wr) => wr,
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Err(e);
        }
    };
    // (Only now: a recording that failed or came too late would put its empty copy over that of the next try.)
    let mut exact = exact();
    // (Made before the first picture waits for it.)
    #[cfg(windows)]
    writer.feeder();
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
    let mut after = None;
    write_sound(&writer, &sound_rx, if result.is_ok() { &mut lost } else { &mut after });
    if let Some(p) = pending.take() {
        if result.is_ok() {
            result = writer.write(&p.px, p.time, duration);
            count += 1;
        }
    }
    written(result, writer.end(), count, lost)
}

/// Pictures for a GIF, kept as they come, and written meanwhile.
#[allow(clippy::too_many_arguments)]
fn encode_gif(
    out: &Path,
    w: u32,
    h: u32,
    frames: Receiver<Frame>,
    free: std::sync::mpsc::Sender<Vec<u8>>,
    ready: std::sync::mpsc::Sender<Result<String, String>>,
    style: gifrec::Style,
    round: f32,
    discard: Arc<AtomicBool>,
    exact: Option<PathBuf>,
    slot: ExactSlot,
    kept: gifrec::Kept,
    copys: gifrec::Kept,
) -> Result<Written, String> {
    // (Only a whole one comes to its place.)
    let made = kept.gif.clone().unwrap_or_else(|| crate::savefile::half_name(out));
    let size = style.size(w, h);
    let smaller = size != (w, h);
    let begin = || {
        let round = round * size.0 as f32 / w as f32;
        let rec = GifRecorder::for_recording(size.0, size.1, kept, round, Some((made.clone(), style)))?;
        // (The exact copy has the pictures as they were.)
        let whole = exact.as_ref().filter(|_| smaller).map(|_| gifrec::exact_fits(w as usize, h as usize).and_then(|()| GifRecorder::for_exact_in(w, h, copys)));
        Ok::<_, String>((rec, whole, exact::CopyRoom::default()))
    };
    let (mut rec, mut whole, mut room) = match begin() {
        Ok(r) => r,
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Err(e);
        }
    };
    let _ = ready.send(Ok("built-in GIF encoder".into()));
    let mut shrink = crate::shrink::Shrink::for_gif();
    let (mut end, mut cut) = (0, None);
    for f in frames {
        end = f.time;
        if f.px.is_empty() {
            break;
        }
        let small = smaller.then(|| shrink.make(&f.px, (w, h), size).ok_or("a picture can't be made smaller")).transpose();
        let pushed = small.map_err(String::from).and_then(|small| rec.push(small.as_deref().unwrap_or(&f.px), f.time));
        if let Err(e) = pushed {
            cut = Some(e);
            break;
        }
        if let Some(Ok(copy)) = &mut whole {
            // (Without room for it only the copy ends.)
            if let Err(why) = room.is_there(copy).and_then(|()| copy.push(&f.px, f.time)) {
                whole = Some(Err(why));
            }
        }
        let _ = free.send(f.px);
    }
    if discard.load(Ordering::SeqCst) {
        return Ok((0, None, None));
    }
    // (Also when the program's own fault ends it here.)
    rec.for_later = true;
    let placed = rec.finish(&made, end, style).map_err(|e| cut.clone().unwrap_or(e)).and_then(|n| crate::savefile::put_new(&made, out).map(|()| n));
    rec.for_later = placed.is_err() && rec.stored() > 0;
    if let Some(Ok(copy)) = &mut whole {
        // (The next start sees by its file that this copy is missing.)
        copy.for_later = rec.for_later;
    }
    let n = placed?;
    rec.done();
    let cut = rec.cut.take().or(cut);
    if let (Some(to), Ok(mut s)) = (exact, slot.lock()) {
        *s = std::thread::Builder::new().name("exact-copy".into()).spawn(move || {
            crate::faults::part_of(crate::faults::Code::RecordCopy);
            let mut whole = whole.transpose()?;
            put_exact(whole.as_mut().unwrap_or(&mut rec), &to, end, &discard).map(|to| (to, 0))
        }).ok();
    }
    Ok((n, cut, None))
}

#[cfg(test)]
mod sound_tests {
    use super::*;

    /// What is in a recording's file after one that came too late: it was called off, and nobody listens.
    pub(super) fn left_by_a_late_one(record: impl FnOnce(&Path, Arc<AtomicBool>) -> Result<Written, String>) -> Vec<u8> {
        let out = std::env::temp_dir().join(format!("sharecrab-late-{}.mp4", crate::naming::random_u64()));
        std::fs::write(&out, b"the recording that runs").unwrap();
        let done = record(&out, Arc::new(AtomicBool::new(true)));
        let left = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&out);
        assert!(done.is_err(), "it goes on");
        left
    }

    /// The same when it's called off while the encoder starts.
    #[test]
    fn a_late_encoder_leaves_the_file_alone() {
        let left = left_by_a_late_one(|out, stop| {
            stop.store(false, Ordering::SeqCst);
            let _session = mf::Session::start()?;
            crate::savefile::in_time(&stop, || {
                stop.store(true, Ordering::SeqCst);
                mf::Writer::set_up(out, 320, 240, 15, 2000, 0, mf::OURS)
            })?;
            Ok((0, None, None))
        });
        assert_eq!(left, b"the recording that runs");
    }

    /// It took too long to start, and another try records into the file by now.
    #[test]
    fn a_late_recorder_leaves_the_file_alone() {
        let left = left_by_a_late_one(|out, stop| {
            let ((free, _), (ready, _), (_, frames)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel(), sync_channel::<Frame>(1));
            encode_mp4(out, 320, 240, 15, 2000, mf::OURS, frames, free, ready, Default::default(), Default::default(), stop, || panic!("it starts an exact copy"))
        });
        assert_eq!(left, b"the recording that runs");
    }

    /// Another file that took the name of an exact copy meanwhile stays, also when the recording is thrown away.
    #[test]
    fn an_exact_copy_goes_over_no_other_file() {
        let dir = std::env::temp_dir().join(format!("sharecrab-exact-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("film.webp");
        for thrown_away in [false, true] {
            std::fs::write(&out, b"a screenshot").unwrap();
            let slot = ExactSlot::default();
            let mut exact = Exact::start(out.clone(), 64, 64, &slot, Arc::new(AtomicBool::new(thrown_away)), gifrec::Kept::new()).unwrap();
            let tx = exact.tx.take().unwrap();
            tx.send(Frame { px: vec![90; 64 * 64 * 4], time: 0 }).unwrap();
            tx.send(Frame { px: Vec::new(), time: 10_000_000 }).unwrap();
            drop(tx);
            let job = slot.lock().unwrap().take().unwrap();
            let (made, beside) = (job.join().unwrap(), dir.join("film (1).webp"));
            assert!(std::fs::read(&out).is_ok_and(|left| left == b"a screenshot"), "thrown away: {thrown_away}");
            assert!(beside.exists() != thrown_away && made.is_ok_and(|m| m.0 == beside) != thrown_away);
            let _ = std::fs::remove_file(beside);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Another file that took the name of a GIF meanwhile stays, and nothing half stays beside it.
    #[test]
    fn a_gif_goes_over_no_other_file() {
        let dir = std::env::temp_dir().join(format!("sharecrab-put-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (made, to) = (dir.join("made.tmp"), dir.join("film.gif"));
        for (what, goes) in [("first", true), ("second", false)] {
            std::fs::write(&made, what).unwrap();
            assert_eq!(crate::savefile::put_new(&made, &to).is_ok(), goes);
            assert!(!made.exists() && std::fs::read(&to).unwrap() == b"first");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A GIF whose name is taken or whose folder is gone when it ends: its pictures stay for the next start.
    #[test]
    fn a_gif_without_a_place_keeps_its_pictures() {
        use super::*;
        let dir = std::env::temp_dir().join(format!("sharecrab-later-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("taken.gif"), b"another").unwrap();
        for (to, pictures, stays) in [("free.gif", 1, false), ("taken.gif", 1, true), ("gone/film.gif", 1, true), ("gone/film.gif", 0, false)] {
            let kept = gifrec::Kept::new();
            let path = kept.path.clone();
            let (tx, frames) = std::sync::mpsc::channel();
            (0..pictures).for_each(|i| tx.send(Frame { px: vec![90; 20 * 10 * 4], time: i }).unwrap());
            tx.send(Frame { px: Vec::new(), time: 1_000_000 }).unwrap();
            let (free, ready) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
            let r = encode_gif(&dir.join(to), 20, 10, frames, free.0, ready.0, Default::default(), 0.0, Arc::default(), None, Default::default(), kept, gifrec::Kept::new());
            assert_eq!((r.is_ok(), path.exists()), (to == "free.gif", stays), "{to}");
            let _ = std::fs::remove_file(path);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A GIF is no wider than was chosen, and never larger than the area. Its exact copy is as large as the area.
    #[test]
    fn a_gif_is_shrunk_and_its_copy_is_not() {
        use super::*;
        let dir = std::env::temp_dir().join(format!("sharecrab-width-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (gif, copy) = (dir.join("film.gif"), dir.join("film.webp"));
        for (width, size) in [(40, (40, 30)), (0, (80, 60)), (1280, (80, 60))] {
            let (tx, frames) = std::sync::mpsc::channel();
            (0..3).for_each(|i| tx.send(Frame { px: vec![90 + i as u8 * 40; 80 * 60 * 4], time: i * 1_000_000 }).unwrap());
            tx.send(Frame { px: Vec::new(), time: 3_000_000 }).unwrap();
            let (free, ready, slot) = (std::sync::mpsc::channel(), std::sync::mpsc::channel(), ExactSlot::default());
            let style = gifrec::Style { width, ..Default::default() };
            let kept = [gifrec::Kept::new(), gifrec::Kept::new()];
            let files = kept.clone().map(|kept| kept.path);
            let [kept, copys] = kept;
            let made = encode_gif(&gif, 80, 60, frames, free.0, ready.0, style, 0.0, Arc::default(), Some(copy.clone()), slot.clone(), kept, copys);
            assert_eq!(made.unwrap().0, 3);
            let copied = slot.lock().unwrap().take().unwrap();
            copied.join().unwrap().unwrap();
            assert_eq!([&gif, &copy].map(|file| image::image_dimensions(file).unwrap()), [size, (80, 60)]);
            [&gif, &copy].into_iter().for_each(|file| std::fs::remove_file(file).unwrap());
            assert!(files.iter().all(|file| !file.exists()) && std::fs::read_dir(&dir).unwrap().count() == 0, "a file is left");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Sound that can't be written is known when the recording ends.
    #[cfg(target_os = "linux")]
    #[test]
    fn lost_sound_is_told() {
        // (A file there is no room for. The encoder works on its own threads, and sound is only written once its
        // pictures are there: how soon that is depends on what else the computer does.)
        let writer = || mf::Writer::set_up(Path::new("/dev/full"), 64, 64, 10, 500, 1, mf::Setup { codec: crate::movie::Codec::Vp9, ..mf::OURS }).unwrap();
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
    fn screens_that_change_places_are_both_still_read() {
        let at = |x| Rect { x, y: 0, w: 1920, h: 1080 };
        let (one, two) = ((at(0), at(-1920)), (at(1920), at(0)));
        for order in [[one, two], [two, one]] {
            let mut all = vec![at(0), at(1920)];
            order.into_iter().for_each(|(was, now)| Direct::moves(&mut all, was, now));
            assert!(all.contains(&at(0)) && all.contains(&at(-1920)));
        }
    }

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
        let done = encode_mp4(&out, w, h, 15, 2000, mf::OURS, frame_rx, free_tx, ready_tx, crate::audio::AudioPlan::default(), Default::default(), Default::default(), || None);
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

    /// The same on the way over the graphics card.
    #[test]
    fn a_late_direct_recorder_leaves_the_file_alone() {
        if crate::capture::no_screen("a_late_direct_recorder_leaves_the_file_alone") {
            return;
        }
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        let area = Rect { x: m.x + 16, y: m.y + 16, w: 320, h: 200 };
        let left = super::sound_tests::left_by_a_late_one(|out, stop| {
            let (ready, _) = std::sync::mpsc::channel();
            record_direct(area, 30, false, false, out, 2000, stop, Default::default(), Default::default(), ready, Default::default(), Default::default(), Extras::default(), Default::default(), Default::default())
        });
        assert_eq!(left, b"the recording that runs");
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

    /// Desktop sound and microphone each become their own track behind their mix, and .wav files when asked.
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
        // Each track has a handler box naming its kind: one picture, two sounds and their mix.
        assert_eq!(count(b"vide"), 1, "one video track");
        assert_eq!(count(b"soun"), 3, "the mix, and two sound tracks");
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
        // (A GIF and a video read the screen each in their own way. Without a film, the recording's reader gives them.)
        for (gif, film) in [(false, true), (true, true), (false, false), (true, false)] {
            crate::os::film::NONE.store(!film, Ordering::SeqCst);
            let out = std::env::temp_dir().join(format!("sharecrab-still-{}.{}", crate::naming::random_u64(), if gif { "gif" } else { "mp4" }));
            let rec = start(Rect { x: m.x, y: m.y, w: 320, h: 240 }, 10, false, false, out.clone(), 4000, gif).unwrap();
            record(&rec, 200);
            let listed = READING.lock().unwrap().contains(&m);
            crate::os::film::NONE.store(false, Ordering::SeqCst);
            if !film && !listed {
                rec.finish().unwrap();
                let _ = std::fs::remove_file(&out);
                return not_compared("the driver can't read this screen");
            }
            let part = Rect { x: m.x + 400, y: m.y + 100, w: 200, h: 120 };
            std::thread::sleep(Duration::from_millis(500));
            let since = Instant::now();
            let still: Vec<_> = (0..5).map(|_| crate::gamecap::read_screen(m, part, true)).collect();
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
        let Some((device, ctx)) = crate::os::card::device(None, false) else { return };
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
        let latest = crate::os::card::texture(&device, w, h, false).unwrap();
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

    /// A recorded screen's newest picture comes from Windows' film, without the windows that are kept out of recordings.
    #[test]
    fn a_recorded_screen_is_filmed() {
        use windows_sys::Win32::Graphics::Gdi::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        if crate::capture::no_screen("a_recorded_screen_is_filmed") {
            return;
        }
        let _turn = one_at_a_time();
        let m = crate::capture::cursor_monitor();
        let area = Rect { x: m.x + 40, y: m.y + 40, w: 200, h: 100 };
        if let Some(why) = screen_busy(None) {
            return not_compared(why);
        }
        let name: Vec<u16> = "Static\0".encode_utf16().collect();
        let null = std::ptr::null_mut();
        let window = || unsafe {
            let w = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED, name.as_ptr(), std::ptr::null(), WS_POPUP, area.x, area.y, area.w, area.h, null, null, null, std::ptr::null());
            assert!(!w.is_null());
            SetLayeredWindowAttributes(w, 0, 255, LWA_ALPHA);
            w
        };
        let paint = |w, colour: u32| unsafe {
            let (dc, brush) = (GetDC(w), CreateSolidBrush(colour));
            FillRect(dc, &windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: area.w, bottom: area.h }, brush);
            DeleteObject(brush as _);
            ReleaseDC(w, dc);
            GdiFlush();
        };
        // Waits for the screen's next picture.
        let next = || unsafe { windows_sys::Win32::Graphics::Dwm::DwmFlush() };
        let (shown, hidden) = (window(), window());
        unsafe { SetWindowDisplayAffinity(hidden, WDA_EXCLUDEFROMCAPTURE) };
        unsafe { ShowWindow(shown, SW_SHOWNOACTIVATE) };
        let mut d = Duplicator::open(area, None, false);
        let shows_now = |d: &mut Duplicator, colour: u8| {
            let mut px = vec![0u8; (area.w * area.h * 4) as usize];
            d.read(&mut px) && px.chunks_exact(4).all(|p| p[..3] == [colour; 3])
        };
        let shows = |d: &mut Duplicator, colour: u8| {
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until {
                if d.poll(false).is_some() && shows_now(d, colour) {
                    return true;
                }
                next();
            }
            false
        };
        let filmed = d.as_ref().is_some_and(|d| d.film.is_some());
        let (mut newest, mut without, mut stays, mut goes_on) = (true, true, true, true);
        if let Some(d) = d.as_mut().filter(|_| filmed) {
            for i in 1..=10u8 {
                paint(shown, 0x010101 * (i as u32 * 20));
                newest &= shows(d, i * 20);
            }
            // Nobody takes these pictures (a pause): the last one still comes.
            for i in 1..=30u32 {
                paint(shown, 0x010101 * i);
                next();
            }
            newest &= shows(d, 30);
            // While nothing is taken, `rest` follows: the next picture is none from before.
            for i in 1..=30u32 {
                paint(shown, if i < 20 { 0x010101 * i } else { 0x505050 });
                d.rest(false);
                next();
            }
            newest &= d.has_copy && shows_now(d, 80);
            // A question in the pause took the film: what was filmed before it isn't the next picture.
            d.film = None;
            if let Source::Screen(dup, _) = &mut d.from {
                *dup = None;
            }
            paint(shown, 0x646464);
            next();
            d.rest(false);
            newest &= !d.has_copy || shows_now(d, 100);
            d.reopen();
            paint(shown, 0xC8C8C8);
            newest &= shows(d, 200);
            // What Sharecrab keeps out of recordings isn't in the film either.
            unsafe { ShowWindow(hidden, SW_SHOWNOACTIVATE) };
            for i in 0..60u32 {
                paint(hidden, 0x010101 * (i * 4));
                without &= shows(d, 200);
            }
            stays = d.film.is_some();
            // A film that has ended is opened again.
            d.film.as_ref().unwrap().stop();
            for i in 1..=10u8 {
                paint(shown, 0x010101 * (i as u32 * 10));
                goes_on &= shows(d, i * 10);
            }
        }
        drop(d);
        unsafe { DestroyWindow(hidden) };
        unsafe { DestroyWindow(shown) };
        if !filmed {
            return not_compared("Windows can't film this screen as wanted (before Windows 11 24H2, HDR, or a program in exclusive full screen)");
        }
        assert!(newest && without && stays && goes_on, "the newest picture {newest}, without hidden windows {without}, still filmed {stays}, goes on after its end {goes_on}");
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

    /// A change that came while the encoder had no room is there as soon as it has, not only when a still window is read again.
    #[test]
    fn a_change_waits_for_no_refresh() {
        use windows_sys::Win32::Graphics::Gdi::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let _turn = one_at_a_time();
        if let Some(why) = screen_busy(None) {
            return not_compared(why);
        }
        let name: Vec<u16> = "Static\0".encode_utf16().collect();
        let frame = Rect { x: -20_000, y: -20_000, w: 200, h: 100 };
        let null = std::ptr::null_mut();
        let w = unsafe { CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, name.as_ptr(), std::ptr::null(), WS_POPUP, frame.x, frame.y, frame.w, frame.h, null, null, null, std::ptr::null()) };
        assert!(!w.is_null());
        let paint = |level: u8| unsafe {
            let (dc, brush) = (GetDC(w), CreateSolidBrush(0x010101 * level as u32));
            FillRect(dc, &windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 200, bottom: 100 }, brush);
            DeleteObject(brush as _);
            ReleaseDC(w, dc);
            GdiFlush();
        };
        // Layered: Windows keeps what is painted outside the screens too.
        unsafe { SetLayeredWindowAttributes(w, 0, 255, LWA_ALPHA) };
        unsafe { ShowWindow(w, SW_SHOWNOACTIVATE) };
        paint(10);
        let (tx, frames) = sync_channel::<Frame>(1);
        let (give_back, free) = std::sync::mpsc::channel();
        let (stop, dropped): (Arc<AtomicBool>, Arc<AtomicU64>) = Default::default();
        let extras = Extras { window: crate::capture::picked_window(w, frame), ..Default::default() };
        let (stop2, dropped2) = (stop.clone(), dropped.clone());
        let film = std::thread::spawn(move || capture_loop(frame, 60, false, false, stop2, dropped2, Default::default(), tx, free, Arc::new(RecClock::default()), extras));
        let until = |level: u8| {
            let from = Instant::now();
            while from.elapsed() < Duration::from_secs(5) {
                let Ok(f) = frames.recv_timeout(Duration::from_secs(2)) else { break };
                let there = f.px[0] == level;
                let _ = give_back.send(f.px);
                if there {
                    return from.elapsed();
                }
            }
            Duration::MAX
        };
        let mut quickest = Duration::MAX;
        for i in 1..=3u8 {
            // One picture waits, so the next has no room.
            until(i * 40 - 30);
            let before = dropped.load(Ordering::SeqCst);
            paint(i * 40);
            let from = Instant::now();
            let mut second = false;
            while dropped.load(Ordering::SeqCst) == before && from.elapsed() < Duration::from_secs(3) {
                if !second && from.elapsed() > Duration::from_millis(100) {
                    paint(i * 40 + 10);
                    second = true;
                }
                unsafe { windows_sys::Win32::Graphics::Dwm::DwmFlush() };
            }
            quickest = quickest.min(until(i * 40 + 10));
        }
        stop.store(true, Ordering::SeqCst);
        drop(frames);
        let _ = film.join();
        unsafe { DestroyWindow(w) };
        assert!(quickest < Duration::from_millis(250), "{quickest:?}");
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
        assert!(Duplicator::open(Rect { x: 0, y: 0, w: 200, h: 100 }, Some(picked), false).is_none(), "the screen is recorded in place of a closed window");
    }

    /// A window that was out of sight comes back: no picture between is empty.
    #[test]
    fn a_window_that_comes_back_is_not_black() {
        use windows_sys::Win32::Graphics::Gdi::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let _turn = one_at_a_time();
        if let Some(why) = screen_busy(None) {
            return not_compared(why);
        }
        let name: Vec<u16> = "SharecrabComesBack\0".encode_utf16().collect();
        let null = std::ptr::null_mut();
        let frame = Rect { x: 0, y: 0, w: 200, h: 100 };
        let w = unsafe {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hbrBackground: CreateSolidBrush(0x2040A0), lpszClassName: name.as_ptr(), ..std::mem::zeroed() });
            CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE, name.as_ptr(), std::ptr::null(), WS_POPUP, frame.x, frame.y, frame.w, frame.h, null, null, null, std::ptr::null())
        };
        assert!(!w.is_null());
        let show = |how| unsafe {
            ShowWindow(w, how);
            UpdateWindow(w);
        };
        show(SW_SHOWNOACTIVATE);
        let Some(mut d) = Duplicator::of_window(crate::capture::picked_window(w, frame).unwrap(), frame, false) else {
            unsafe { DestroyWindow(w) };
            return not_compared("no pictures of a window here");
        };
        let mut px = vec![0u8; 200 * 100 * 4];
        let mut pictures = |d: &mut Duplicator, long: u64| {
            let (from, mut empty) = (Instant::now(), 0);
            while from.elapsed() < Duration::from_millis(long) {
                empty += u32::from(d.poll(false).unwrap() && d.read(&mut px) && px[(50 * 200 + 100) * 4..][..3] == [0; 3]);
                std::thread::sleep(Duration::from_millis(2));
            }
            empty
        };
        let mut empty = 0;
        for i in 0..8 {
            // (As at 60 pictures a second, and at 5.)
            d.pace(if i < 4 { 8 } else { 100 });
            pictures(&mut d, 200);
            show(SW_HIDE);
            pictures(&mut d, 300);
            show(SW_SHOWNOACTIVATE);
            empty += pictures(&mut d, 400);
        }
        drop(d);
        unsafe { DestroyWindow(w) };
        assert_eq!(empty, 0);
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
        std::fs::create_dir_all("target").unwrap();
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
                // (With as many threads: those of the processor's encoder decide how soon it knows what a picture took.)
                let (fixed, _) = size(mf::Setup { card, live: true, ..mf::OURS }, look);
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
            let (_, missed) = job.join().unwrap().unwrap();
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
                rec.finish(&out, 20_000_000, Default::default()).unwrap();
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
