//! Reading and writing videos with Windows' own video system (Media Foundation).

#[path = "windows/jump.rs"]
mod jump;
#[path = "windows/live.rs"]
mod live;
#[path = "windows/play.rs"]
mod play;
#[path = "windows/sounds.rs"]
mod sounds;

pub use crate::movie::*;
#[cfg(test)]
pub use jump::can_stay;
pub use play::*;
use crate::gpu::cut;
use crate::mixfirst::{Layout, MixFirst};
use crate::reading::Reader;
use sounds::{add_sound, sound_sample};
pub use crate::soundtracks::every_sound;
use windows::core::{GUID, HSTRING};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// A picture as it was read, before `Stills::picture` makes pixels of it.
pub struct Still(IMFSample, std::rc::Rc<Pictures>);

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
    /// Where a recording goes that plays however it ends: it has the sound tracks then.
    live: Option<live::Live>,
    /// Its sound tracks (AAC). A recording's are in `live`.
    audio: Vec<u32>,
    /// Makes them out of the recording's sources.
    first: std::cell::RefCell<MixFirst>,
    /// How many sources ended.
    ended: std::cell::Cell<usize>,
    /// The file, when it has to be marked at its end.
    marked: Option<std::path::PathBuf>,
    /// The kind of video, in words.
    name: &'static str,
    /// Turns pictures from memory into video pictures on the graphics card.
    /// Made with the first picture from memory: replay and most recordings bring theirs on the graphics card.
    feeder: std::cell::OnceCell<Option<std::cell::RefCell<Feeder>>>,
    /// The graphics card handed to Windows' video pipeline (kept alive with it).
    _gpu: Option<IMFDXGIDeviceManager>,
    trim: Option<Trim>,
    /// `finish` was called: nothing is left to wait for.
    finished: bool,
}

/// How long the end of a video waits for an encoder that gives nothing.
const LAST_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Every way out of a video that isn't `finish` (replay switched off, a fault) ends
/// here. A writer released while its encoder still works is called into after it's gone, which
/// ends the program (seen with NVIDIA's encoder), so it's finished first.
impl Drop for Writer {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        // (Fails when no picture was written: then there's nothing to wait for.)
        let _ = self.close(false);
        self.live.iter().for_each(live::Live::close);
    }
}

impl Writer {
    /// Its graphics card is gone. (The encoder doesn't always say so: it can wait for it without an end.)
    fn fault(&self) -> Result<(), String> {
        self.trim.as_ref().map_or(Ok(()), |card| crate::os::card::fault(&card.0))
    }

    /// Finishes all writers on a thread of its own, which holds them as long as a stuck driver takes: the
    /// caller goes on, and nothing is released under the encoder. `whole`: the video is wanted, so one that is
    /// still made has its time.
    fn close(&self, whole: bool) -> Result<(), String> {
        struct Last {
            writers: Vec<IMFSinkWriter>,
            _sinks: Vec<live::Sink>,
        }
        // (Media Foundation's objects are used from any thread of its apartment, which the
        // thread below joins.)
        unsafe impl Send for Last {}
        // (The pictures last: the sound is whole when their encoder is stuck.)
        let mut writers: Vec<_> = self.writers().cloned().collect();
        writers.reverse();
        let last = Last { writers, _sinks: self.live.as_ref().map(live::Live::sinks).unwrap_or_default() };
        let (done, wait) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("video-end".into()).spawn(move || {
            let last = last;
            let _session = Session::start();
            // (Each of them, also after one that fails.)
            let ended: Vec<_> = last.writers.iter().map(|writer| unsafe { writer.Finalize() }).collect();
            drop(last);
            let _ = done.send(ended.into_iter().collect::<windows::core::Result<()>>());
        });
        spawned.map_err(|e| e.to_string())?;
        // (A file that isn't written in parts can take long at its end: only one without its card is given up.)
        let begun = std::time::Instant::now();
        let made = || match &self.live {
            _ if !whole => 0,
            Some(live) => live.taken(),
            None if self.fault().is_ok() => begun.elapsed().as_nanos() as usize,
            None => 0,
        };
        let ended = answer(&wait, LAST_WAIT, made).ok_or_else(|| self.why("The video encoder doesn't answer.".into()))?;
        ended.map_err(|e| self.why(format!("Couldn't finish the video: {e}")))
    }

    /// Why something went wrong: a graphics card that is gone comes before all else.
    fn why(&self, other: String) -> String {
        self.fault().err().unwrap_or(other)
    }
}

/// What comes in the end. None: nothing came for so long, and no more was made meanwhile.
fn answer<T>(from: &std::sync::mpsc::Receiver<T>, longest: std::time::Duration, made: impl Fn() -> usize) -> Option<T> {
    let mut was = made();
    loop {
        match (from.recv_timeout(longest), made()) {
            (Ok(it), _) => return Some(it),
            (Err(_), now) if now == was => return None,
            (Err(_), now) => was = now,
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
        let free = self.pool.iter().position(|t| holders(t) == 1);
        let i = match free {
            Some(i) => i,
            None if self.pool.len() < GPU_POOL * 2 => {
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
    /// Our own file, which takes the pictures as they come.
    Live(&'a live::Live),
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
    /// For a recording: what is in the file by then plays, however Sharecrab or the PC ends.
    pub live: bool,
    /// What an MP4 with several sounds gets.
    pub sounds: Layout,
}

/// Sharecrab's own: Main profile. Measured on moving pictures, it beats Baseline (the encoder's
/// default) by about 0.5 dB or 6-15 % of the size, and is as good as High.
pub const OURS: Setup = Setup { profile: 77, low_latency: false, codec: Codec::H264, tuned: false, card: true, saves: false, keys: false, live: false, sounds: Layout::Mix };
pub const RECORDING: Setup = Setup { saves: true, keys: true, live: true, ..OURS };
/// ShareX 22.4's recorder (MediaFoundationWriter in ShareX.ScreenRecordingLib.dll): Main
/// profile and low latency, through the same Windows encoder.
pub const SHAREX: Setup = Setup { profile: 77, low_latency: true, codec: Codec::H264, tuned: false, card: true, saves: false, keys: false, live: false, sounds: Layout::Mix };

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
        // The encoder on the processor keeps a picture back for each of its threads, and has as many as the processor:
        // with 16, a crash cost 9 s of a still screen. Four are as fast, up to 4K, and the pictures as good.
        // (So do the pictures that replay keeps.)
        if !setup.tuned && !setup.low_latency && setup.codec == Codec::H264 {
            let _ = a.SetUINT32(&CODECAPI_AVEncNumWorkerThreads, 4);
        }
        Some(a)
    }
}

/// The converter's encoder settings: best quality for the time. (Two B-pictures were worth
/// 0.05 dB, PARITY.md: not for wrong times. A quality-based rate, rc=3, was worse.)
const TUNED: &str = "qvs=100,b=0";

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
    Windows(Writer, Vec<crate::sound::Unbroken>),
    WebM { movie: rusty_webm::Movie<std::io::BufWriter<std::fs::File>>, w: usize, h: usize },
}

/// Who makes the pictures of the new file.
#[derive(Clone, Copy, PartialEq)]
enum Encoder {
    Card,
    Processor,
    /// The processor, or the card where only that makes this kind.
    Either,
}

/// The step at which a new file is opened. A kind that this PC doesn't make fails here.
const OPENING: &str = "opening the new file";

/// A fault of Windows' writer, so perhaps of the graphics card's encoder.
fn by_writer(step: &'static str) -> impl Fn(String) -> Fault {
    move |why| Fault { other_way: true, ..Fault::at(step, why) }
}

impl Sink {
    fn write(&mut self, px: &[u8], time: i64, duration: i64) -> Result<(), Fault> {
        match self {
            Sink::Windows(to, _) => to.write(px, time, duration).map_err(by_writer("writing a picture")),
            Sink::WebM { movie, w, h } => movie.picture(&crate::gpu::to_nv12(px, *w, *h), time.max(0) as u64 * 100).map_err(|e| e.to_string().into()),
        }
    }

    fn write_audio(&mut self, track: usize, start: u64, pcm: &[i16]) -> Result<(), Fault> {
        match self {
            // (Silence where the video has no sound: not every encoder keeps a hole.)
            Sink::Windows(to, whole) => whole[track].put(start, pcm, |at, piece| to.write_audio(track, at, piece)).map_err(by_writer("writing sound")),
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
            Sink::Windows(to, _) => to.finish().map_err(by_writer("finishing the new file")),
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
    // (A writer whose card is gone can hold its file for long: the first try has a name of its own.)
    let first = to.with_file_name(format!("{}{:x}.{}", crate::imgtools::MADE, crate::naming::random_u64(), crate::plaintext::extension(to)));
    let make = |by, to: &std::path::Path| transcode_on(by, from, to, kind, width, start, end, sound, edit);
    let on_card = || make(Encoder::Card, &first).and_then(|made| {
        let moved = crate::savefile::when_free(std::time::Duration::from_secs(5), crate::os::files::used, || std::fs::rename(&first, to));
        // (Another program that only reads it can hold it for longer.)
        moved.or_else(|_| std::fs::copy(&first, to).map(drop)).map(|()| made).map_err(|e| e.to_string().into())
    });
    twice(&edit.look, |before| match before {
        None => {
            let made = on_card();
            let _ = std::fs::remove_file(&first);
            made
        }
        // (Not on the card again when it didn't even open the new file. For H.265 and AV1 there is often nothing else.)
        Some(fault) if fault.step == OPENING && !fault.passes() => make(Encoder::Processor, to),
        Some(_) => make(Encoder::Either, to),
    })
}

#[allow(clippy::too_many_arguments)]
fn transcode_on(by: Encoder, from: &std::path::Path, to: &std::path::Path, kind: Kind, width: u32, start: i64, end: i64, sound: bool, edit: &Edit) -> Result<Transcoded, Fault> {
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
        // Even sizes (the encoders need them), never wider than asked.
        let (mut ow, mut oh) = if width > 0 && width < w { (width, ((h as u64 * width as u64) / w as u64) as u32) } else { (w, h) };
        ow = (ow & !1).max(2);
        oh = (oh & !1).max(2);
        let separate = matches!(kind, Kind::Windows(codec, _) if codec != Codec::Wmv);
        let layout = Layout::of(from);
        let only_first = layout.only_first(&edit.volumes);
        // (A kind with one track gets only what is heard.)
        let mut audio = if sound { crate::soundtracks::Tracks::open(&reader, from, layout, only_first && !separate) } else { Default::default() };
        let sounds = if only_first { layout } else { Layout::Mix };
        let tracks = if separate { audio.count() } else { audio.count().min(1) };
        let mut mix = (audio.count() > tracks).then(|| crate::sound::Mixer::new(audio.count()).waiting(crate::sound::Mixer::APART));
        let mut kbps = 0;
        let length = length_of(&reader, from).unwrap_or(0);
        if length > 0 && start >= length {
            return Err(crate::movie::ENDS_BEFORE.to_string().into());
        }
        let until = if end > start { end.min(length) } else { length };
        let long = if edit.parts.is_empty() { until - start } else { parts.iter().map(|p| p.1 - p.0).sum() }.max(0);
        let mut writer = match kind {
            Kind::Windows(codec, bpp) => {
                kbps = ((ow as f64 * oh as f64 * fps as f64 * bpp / 1000.0).round() as u32).clamp(300, 200_000);
                // (With 192 kbps of sound.)
                super::has_room(from, to, long as f64 / length.max(1) as f64, Some((f64::from(kbps + 192 * sounds.tracks(tracks) as u32) * long as f64 / 80_000.) as u64))?;
                let open = |card| {
                    let setup = Setup { codec, tuned: true, card, sounds, ..OURS };
                    if codec == Codec::Wmv { Writer::with(Target::File(to), ow, oh, fps, kbps, None, tracks, setup) } else { Writer::set_up(to, ow, oh, fps, kbps, tracks, setup) }
                };
                let to = open(by == Encoder::Card).or_else(|why| if by == Encoder::Either { open(true) } else { Err(why) });
                let to = to.map_err(by_writer(OPENING))?;
                Sink::Windows(to, (0..tracks).map(|_| Default::default()).collect())
            }
            Kind::WebM(quality) => {
                let file = std::io::BufWriter::new(std::fs::File::create(to).map_err(|e| e.to_string())?);
                Sink::WebM { movie: rusty_webm::Movie::new(file, ow as usize, oh as usize, quality, tracks > 0).map_err(|e| e.to_string())?, w: ow as usize, h: oh as usize }
            }
        };
        let (late, _) = crate::mp4meta::starts_at(from);
        if start > 0 {
            reader.jump(start + late).map_err(|why| Fault::at("jumping to the start", e(why)))?;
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
            let read = next_sample(&mut reader, at).map_err(|why| Fault::at("reading", why))?;
            let Some((idx, flags, time, sample)) = read else { break };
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
                    let mut px = cut(crate::gpu::fit(pictures.bgrx(&s).map_err(|why| Fault::at("reading a picture", why))?, pictures.size(), all)?, all.0, part);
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
                let Some((track, first, out)) = audio.read(idx, &s, time - b).map_err(|why| Fault::at("reading sound", why))? else { continue };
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
                ended_now.drain(..).try_for_each(|track| to.sound_ends(track)).map_err(by_writer("ending the sound"))?;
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
        Err(e) if !reader.stuck && ends_at(reader, &reader.path, seen, &e) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether an error after `seen` is taken as the end of the file.
unsafe fn ends_at(reader: &IMFSourceReader, path: &std::path::Path, seen: i64, why: &windows::core::Error) -> bool {
    // (Windows' video system can stop at any place in a file. A save gets a second try then, see `movie::twice`:
    // as an end, it would lose the last pictures without a word.)
    // (One that says no length is looked through: the drive can be gone, and that is no end.)
    let ends = why.code() != MF_E_SHUTDOWN && seen > 0 && length_of(reader, path).is_some_and(|all| seen + 5_000_000 >= all);
    if ends {
        crate::applog::line(&format!("A video ends with an error, {:.2} s in: {why}", seen as f64 / 1e7));
    }
    ends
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
        if transfer(&stored).or(transfer(&cur)).is_some() {
            return Err("it's HDR".into());
        }
        let full = cur.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE) == Ok(MFNominalRange_0_255.0 as u32);
        let pictures = Pictures::given(reader, stream, Way { own: None, transfer: None, turn: 0, shape: (1, 1), card: false }).map_err(e)?;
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
        // (After steps back many are free at once: only as many stay as come and go while it plays.)
        let mut spare = 0;
        self.used.retain(|(t, by)| {
            spare += usize::from(by.strong_count() == 0);
            same(t) && (by.strong_count() > 0 || spare <= 4)
        });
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

/// A video that is open for playing.
struct Open {
    reader: Reader,
    /// The one of its streams that has the pictures.
    stream: u32,
    /// (A picture that is kept for later also keeps what was true for it.)
    pictures: std::rc::Rc<Pictures>,
    /// The pictures got another size in the file, and that wasn't looked at yet.
    changed: bool,
    card: Option<CardFrames>,
    gpu: Option<IMFDXGIDeviceManager>,
}

fn open(path: &std::path::Path, gpu: Option<IMFDXGIDeviceManager>, mut card: Option<CardFrames>) -> Result<Open, String> {
    let e = |e: windows::core::Error| e.to_string();
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 3).map_err(e)?;
        let attrs = attrs.ok_or("no attributes")?;
        if let Some(gpu) = &gpu {
            attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, gpu).map_err(e)?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1).map_err(e)?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).map_err(e)?;
        } else {
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1).map_err(e)?;
        }
        let mut reader = Reader::open(path, &attrs).map_err(|_| "Windows can't read this kind of video.")?;
        let vs = first_pictures(&reader, path).map_err(|_| "There is no picture in this file.")?;
        let marks = crate::marks::of(path);
        let pictures = std::rc::Rc::new(match &mut card {
            Some(_) if marks.turn > 0 => return Err("it's turned".into()),
            Some(_) if crate::hdrfilm::Light::of(marks.transfer).is_some() => return Err("it's HDR".into()),
            Some(_) if pixel_shape(&reader, vs, &marks) != (1, 1) => return Err("its pixels aren't square".into()),
            Some(card) => card.ask(&reader, vs, marks.matrix)?,
            None => Pictures::ask(&mut reader, vs, gpu.is_none(), marks).map_err(|_| "Windows has no decoder for this video.")?,
        });
        Ok(Open { reader, stream: vs, pictures, changed: false, card, gpu })
    }
}

/// Plays from `start`. `again`: something was read from it before. Gives whether it's done: the graphics card
/// can't go on in some videos, see `Reader::outgrown`.
fn play_with(open: &mut Open, view: &crate::playback::View, path: &std::path::Path, start: f64, again: bool, emit: &mut dyn FnMut(f64, crate::playback::Output) -> bool) -> Result<bool, String> {
    use crate::playback::Output;
    let e = |e: windows::core::Error| e.to_string();
    let Open { reader, stream: vs, pictures, changed, card, gpu } = open;
    let (vs, mut card) = (*vs, card.as_mut());
    unsafe {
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
        if again {
            // (It was left out at the end of the file, as each stream is.)
            reader.SetStreamSelection(vs, true).map_err(e)?;
        }
        // (While it's edited, `levels` says which are heard.)
        let layout = Layout::of(path);
        let mut audio = crate::soundtracks::Tracks::open(reader, path, layout, view.levels.is_none() && layout.only_first(&[]));
        if has_sound && audio.count() == 0 && !emit(start, Output::SilentTrack) {
            return Ok(true);
        }
        // All tracks are heard, as one.
        let mut mix: Option<crate::sound::Mixer> = None;
        let (late, _) = crate::mp4meta::starts_at(path);
        if again || start > 0. {
            let went = reader.jump((start * 1e7) as i64 + late);
            // (A file that can't jump is read from its beginning up to there: by a reader that is there.)
            if again {
                went.map_err(e)?;
            }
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
            let resized = if std::mem::take(changed) && gpu.is_some() && card.is_none() { pictures.resized(reader, vs) } else { None };
            let grown = resized.is_some();
            if let Some(resized) = resized {
                *pictures = resized.into();
            }
            let want = view.room.smaller(pictures.whole_size());
            if want != wanted.0 {
                wanted = (want, std::time::Instant::now());
            }
            if grown || shrinks && want != pictures.want && (!shown || wanted.1.elapsed().as_millis() > 200) {
                let fits = pictures.fitted(reader, vs, want.filter(|_| shrinks)).or_else(|_| {
                    shrinks = false;
                    pictures.fitted(reader, vs, None)
                });
                // (Better a new size that isn't sharp than an end.)
                *pictures = if grown { fits.or_else(|_| pictures.again(reader, vs)) } else { fits }.map_err(e)?.into();
            }
            let read = next_sample(reader, seen);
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
                *pictures = match &mut card {
                    Some(card) => card.given(reader, vs)?,
                    None => pictures.again(reader, vs).map_err(e)?,
                }.into();
                *changed = true;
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
    // (Windows' own drawing with the processor isn't one: what is made for the processor is used then.)
    let device = shared_device().filter(crate::os::card::has_video)?;
    let mgr = manager_for(&device).ok()?;
    Some((device, mgr))
}

/// A graphics-card device that several threads can use.
pub fn shared_device() -> Option<windows::Win32::Graphics::Direct3D11::ID3D11Device> {
    device_on(None)
}

/// The same on this graphics card.
fn device_on(card: Option<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>) -> Option<windows::Win32::Graphics::Direct3D11::ID3D11Device> {
    // The pipeline uses the device from several threads.
    crate::os::card::device(card, true).and_then(|(device, _)| crate::os::card::shared(device))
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

/// The encoder of a stream of pictures.
unsafe fn encoder_in(writer: &IMFSinkWriter, stream: u32) -> Option<IMFTransform> {
    let writer = windows::core::Interface::cast::<IMFSinkWriterEx>(writer).ok()?;
    (0..8).find_map(|i| {
        let (mut kind, mut step) = (GUID::zeroed(), None);
        writer.GetTransformForStream(stream, i, Some(&mut kind), &mut step).ok()?;
        step.filter(|_| kind == MFT_CATEGORY_VIDEO_ENCODER)
    })
}

/// `Writer::encoder_name`, for a writer that isn't ready yet. `kind`: such as "H.264".
unsafe fn encoder_of(writer: &IMFSinkWriter, stream: u32, kind: &str) -> String {
    let Some(attrs) = encoder_in(writer, stream).and_then(|t| t.GetAttributes().ok()) else {
        return format!("Windows {kind} encoder");
    };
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
    format!("{name} ({})", if hardware { "graphics card" } else { "software" })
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

    /// `audio`: how many sounds go into the file.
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

    pub fn write_sample(&self, sample: &IMFSample, duration: i64) -> Result<(), String> {
        self.fault()?;
        unsafe {
            sample.SetSampleDuration(duration).map_err(|e| e.to_string())?;
            if let Some(live) = &self.live {
                let begin = sample.GetSampleTime().map_err(|e| e.to_string())?;
                live.picture(begin, begin + duration);
                live.fault()?;
            }
            self.put(self.stream, sample).map_err(|e| self.why(e.to_string()))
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
        sounds: usize,
        setup: Setup,
    ) -> Result<Writer, String> {
        crate::savefile::still_wanted()?;
        if let (Target::File(path), true) = (to, setup.live) {
            return Self::live(path, w, h, fps, bitrate_kbps, gpu, sounds, setup);
        }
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
            let writer = match to {
                Target::Live(live) => live.writer(live::PICTURES, &out, &attrs),
                Target::File(path) => MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, &attrs),
                Target::Parts(stream) => {
                    attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_FMPEG4).map_err(|e| e.to_string())?;
                    MFCreateSinkWriterFromURL(None, stream, &attrs)
                }
            }
            .map_err(|e| format!("Couldn't create the video file: {e}"))?;
            let stream = if let Target::Live(_) = to { 0 } else { writer.AddStream(&out).map_err(|e| format!("The {name} encoder isn't available: {e}"))? };
            // Frames come as finished video pictures (NV12): the conversion from the screen's
            // colours is Sharecrab's own (gpu.rs). Windows' converter uses the old TV colours
            // (BT.601) below 1280 x 720 whatever the file says, which shifted colours.
            let input = video_type(&MFVideoFormat_NV12, w, h, fps).map_err(|e| e.to_string())?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w).map_err(|e| e.to_string())?;
            let mut takes = writer.SetInputMediaType(stream, &input, params.as_ref());
            // (A graphics card's encoder has no use for it, and could refuse it.)
            if let (Err(_), Some(params)) = (&takes, params.as_ref().filter(|p| !setup.tuned && p.DeleteItem(&CODECAPI_AVEncNumWorkerThreads).is_ok())) {
                takes = writer.SetInputMediaType(stream, &input, params);
            }
            // (Windows can take another one, such as for a size that the card's refuses, and an encoder's
            // way with the bitrate can't be changed any more. And a driver can refuse a rate that varies: the
            // other settings still count.)
            if setup.saves && (takes.is_err() || !encoder_of(&writer, stream, name).starts_with("NVIDIA")) {
                drop(writer);
                return Self::with(to, w, h, fps, bitrate_kbps, gpu, sounds, Setup { saves: false, ..asked });
            }
            takes
                // (Not every maker's encoder knows them. One that puts pictures out of order then can't write a recording
                // that is open: see `live`.)
                .or_else(|e| if params.is_some() && !setup.live { writer.SetInputMediaType(stream, &input, None) } else { Err(e) })
                .map_err(|e| format!("The encoder doesn't accept this size ({w}x{h}): {e}"))?;
            let first = MixFirst::of(sounds, setup.sounds, setup.live);
            let audio = (0..first.track(sounds)).map(|_| add_sound(&writer, setup.codec)).collect::<Result<_, _>>()?;
            let marked = if let Target::File(path) = to { Some(path.to_path_buf()) } else { None };
            writer.BeginWriting().map_err(|e| e.to_string())?;
            Ok(Writer { writer, paced: setup.tuned.then(std::cell::Cell::default), keys: setup.keys.then(std::cell::Cell::default), stream, w, h, live: None, audio, first: first.into(), ended: Default::default(), marked, name, feeder: Default::default(), _gpu: gpu.map(|g| g.1), trim, finished: false })
        }
    }

    /// None: there is no graphics card for it.
    pub fn feeder(&self) -> Option<&std::cell::RefCell<Feeder>> {
        self.feeder.get_or_init(|| self.trim.as_ref().and_then(|t| Feeder::new(&t.0, self.w, self.h)).map(std::cell::RefCell::new)).as_ref()
    }

    /// One frame of top-down B,G,R,X rows; times in 100-nanosecond units.
    pub fn write(&self, bgra: &[u8], time: i64, duration: i64) -> Result<(), String> {
        let len = (self.w * self.h * 4) as usize;
        if bgra.len() < len {
            return Err("frame too small".into());
        }
        if let Some(f) = self.feeder() {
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
            self.write_sample(&sample, duration)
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
    // The encoder makes the next picture that it takes a key picture. In a recording none waits for it. Here they
    // come much faster, so it gets the time to take them all before one is asked for.
    let waiting = || unsafe {
        let mut now = MF_SINK_WRITER_STATISTICS { cb: std::mem::size_of::<MF_SINK_WRITER_STATISTICS>() as u32, ..Default::default() };
        writer.writer.GetStatistics(writer.stream, &mut now).unwrap();
        now.qwNumSamplesReceived - now.qwNumSamplesEncoded
    };
    for n in 0..70i64 {
        let start = std::time::Instant::now();
        while n % 20 == 0 && waiting() > 0 && start.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        writer.write(&[90, 60, 30, 255].repeat(320 * 240), n * 5_000_000, 5_000_000).unwrap();
    }
    writer.finish().unwrap();
    let keys = [150_000_000, 250_000_000, 340_000_000].map(|t| unsafe { key_before(&file, MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, t) }.unwrap());
    std::fs::remove_file(&file).unwrap();
    // (An encoder can keep some to itself.)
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
        let length = length_of(&reader, path).map(|l| l as f64 / 1e7)?;
        let (mut stream, mut rate) = (0, 0u64);
        while let Ok(kind) = reader.GetNativeMediaType(stream, 0) {
            let major = kind.GetGUID(&MF_MT_MAJOR_TYPE).ok();
            if major == Some(MFMediaType_Video) && rate == 0 {
                rate = kind.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
            }
            stream += 1;
        }
        let fps = (rate >> 32) as f64 / (rate & 0xFFFF_FFFF).max(1) as f64;
        // (Only those that can be played and saved: the others have no number there.)
        let sounds = crate::soundtracks::Tracks::open(&reader, path, Layout::of(path), false).count();
        (length > 0.).then_some((length, sounds, 1. / if (1. ..=240.).contains(&fps) { fps } else { 30. }))
    }
}

pub(crate) unsafe fn reader_length(reader: &IMFSourceReader) -> Option<i64> {
    let pv = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok()?;
    Some(pv.Anonymous.Anonymous.Anonymous.uhVal as i64)
}

/// The same for the video at `path`, also of one that doesn't say it.
unsafe fn length_of(reader: &IMFSourceReader, path: &std::path::Path) -> Option<i64> {
    // (A WebM or MKV from a browser says it nowhere: it's read through.)
    reader_length(reader).filter(|l| *l > 0).or_else(|| crate::mp4meta::length(path)).or_else(|| crate::matroska::length(path).map(|l| (l * 1e7) as i64))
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
    twice(&Default::default(), |_| remux_once(from, to, start, end, own).map_err(|why| Fault::at("copying", why)))
}

fn remux_once(from: &std::path::Path, to: &std::path::Path, start: i64, end: i64, own: Option<(i64, &[i16])>) -> Result<i64, String> {
    let e = |e: windows::core::Error| e.to_string();
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(from.as_os_str()), None).map_err(e)?;
        if start > 0 && length_of(&reader, from).is_some_and(|length| length > 0 && start >= length) {
            return Err(crate::movie::ENDS_BEFORE.into());
        }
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
                if ends_at(&reader, from, seen, &why) {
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
        Layout::of(from).mark(to)?;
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
            Err(e) if ends_at(&reader, path, seen, &e) => return Ok(key),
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

/// What Windows says that a video's numbers mean as light, as H.264 numbers it. (Only where it's HDR.)
unsafe fn transfer(t: &IMFMediaType) -> Option<u8> {
    let said = t.GetUINT32(&MF_MT_TRANSFER_FUNCTION).ok()? as i32;
    [(MFVideoTransFunc_2084, 16), (MFVideoTransFunc_HLG, 18)].into_iter().find(|(of, _)| of.0 == said).map(|f| f.1)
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
    /// What their numbers mean as light then, see `Marks`.
    transfer: Option<u8>,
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
        let stored = reader.GetNativeMediaType(stream, 0)?;
        let way = Way { own: None, transfer: transfer(&stored).or(marks.transfer), turn: marks.turn, shape, card: !soft };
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
        let vp9 = stored.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_VP90;
        if soft && set(&MFVideoFormat_NV12).is_ok() {
            let cur = reader.GetCurrentMediaType(stream)?;
            let size = cur.GetUINT64(&MF_MT_FRAME_SIZE)?;
            // (Columns on the left or rows at the top that aren't shown: they're cut off here.)
            let (x, y, ..) = shown_area(reader, stream, &cur, (size >> 32) as u32, size as u32);
            let matrix = stored_matrix(reader, stream, marks.matrix).unwrap_or(2);
            // (Windows doesn't say it for an MKV before the first picture.)
            let full = cur.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE) == Ok(MFNominalRange_0_255.0 as u32) || h264_header(&stored).is_some_and(|s| s.full_range);
            // (Also BT.601 in small ones: later ones can be larger. And Windows doesn't convert VP9 pictures or
            // the light of HDR without the graphics card. Of some kinds it learns that only from a picture.)
            let own = crate::hdrfilm::Light::of(way.transfer).is_some() || [MFVideoFormat_VP90, MFVideoFormat_HEVC, MFVideoFormat_HEVC_ES, MFVideoFormat_AV1].contains(&stored.GetGUID(&MF_MT_SUBTYPE)?);
            if full || own || !matches!(matrix, 1 | 2) || x > 0 || y > 0 {
                return Pictures::given(reader, stream, Way { own: Some((matrix, full)), ..way });
            }
        }
        if soft {
            set(&MFVideoFormat_RGB32)?;
            return Pictures::given(reader, stream, way);
        }
        // (It doesn't know of the light that only the head of an H.264 film says.)
        if h264_header(&stored).is_some() && crate::hdrfilm::Light::of(way.transfer).is_some() && transfer(&stored).is_none() {
            return Err(MF_E_INVALIDMEDIATYPE.into());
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
        // (Of some files Windows only knows it from the first picture.)
        let way = Way { transfer: reader.GetCurrentMediaType(stream).ok().and_then(|t| transfer(&t)).or(way.transfer), ..way };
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
        let mut px = match &self.way.own {
            Some((matrix, full)) => self.convert(sample, &crate::gpu::Yuv::new(crate::hdrfilm::matrix(*matrix, self.way.transfer), *full, self.h)).map_err(|e| e.to_string())?,
            None => pixels(sample, self.w, self.h, self.stride)?,
        };
        if let Some(light) = crate::hdrfilm::Light::of(self.way.transfer.filter(|_| self.way.own.is_some())) {
            light.on_screen(&mut px, self.w as usize);
        }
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

/// What decodes `stream`.
unsafe fn decoder(reader: &IMFSourceReader, stream: u32) -> windows::core::Result<IMFTransform> {
    use windows::core::Interface;
    let mut decoder = None;
    reader.cast::<IMFSourceReaderEx>()?.GetTransformForStream(stream, 0, None, &mut decoder)?;
    decoder.ok_or(MF_E_INVALIDMEDIATYPE.into())
}

/// Whether the decoder of `stream` makes pictures of another size than the file says at its start.
pub(crate) unsafe fn other_size(reader: &IMFSourceReader, stream: u32) -> windows::core::Result<bool> {
    let size = decoder(reader, stream)?.GetOutputCurrentType(0)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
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
    /// Where another reader goes on: from where it jumps to, and from when its pictures are new.
    next: (i64, i64),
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
            Ok(Stills { reader, stream, pictures: pictures.into(), late, length, seen: 0, used: false, jumped: None, next: (0, i64::MIN), opened: (path.into(), gpu.cloned(), room.clone()), _trim: None, _session: session })
        }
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
        let missed = !self.reader.stuck
            && at.is_none_or(|at| !(-10_000..=20_000_000).contains(&(to - at)))
            && unsafe { self.reader.lands(self.stream, to) }.is_ok_and(|(right, sample)| {
                sample.is_some() && at.is_none_or(|at| if at > to { right + 20_000 < at } else { right > at + 5_000_000 })
            });
        if !missed {
            return read;
        }
        // (Not where the wrong jump led, should this one not answer.)
        self.next = (to, i64::MIN);
        unsafe { self.anew(to)? };
        self.next()
    }

    fn next(&mut self) -> Result<Option<(Still, i64)>, String> {
        let e = |e: windows::core::Error| e.to_string();
        unsafe {
            // (What was read before another reader took over isn't given again.)
            let (mut from, mut again) = (i64::MIN, false);
            loop {
                let (_, flags, time, sample) = match self.reader.read(self.stream) {
                    Err(_) if self.reader.outgrown.is_some() => {
                        from = self.reader.outgrown.unwrap_or(from);
                        self.opened.1 = None;
                        self.anew(from)?;
                        continue;
                    }
                    Err(_) if self.reader.stuck && !again => {
                        again = true;
                        from = from.max(self.next.1);
                        self.opens_again()?;
                        continue;
                    }
                    Err(e) if self.reader.stuck => {
                        self.leaves_trim();
                        return Err(e.to_string());
                    }
                    Err(e) if ends_at(&self.reader, &self.reader.path, self.seen, &e) => return Ok(None),
                    read => read.map_err(e)?,
                };
                self.seen = self.seen.max(time);
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    self.pictures = self.pictures.again(&self.reader, self.stream).map_err(e)?.into();
                }
                if sample.is_some() {
                    self.next = (time, time + 1);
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
        crate::cores::swap_red_blue(&mut rgba);
        if !each(rgba, w, h, time) {
            break;
        }
    }
    Ok(())
}

/// How many holders a texture has right now (COM reference count). A pool texture only we
/// hold has 1: the encoder is done with it and it can take the next picture.
pub fn holders(tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D) -> u32 {
    use windows::core::Interface;
    unsafe {
        let raw = tex.as_raw();
        let vt = *(raw as *const *const windows::core::IUnknown_Vtbl);
        let n = ((*vt).AddRef)(raw);
        ((*vt).Release)(raw);
        n.saturating_sub(1)
    }
}

/// Frames handed to the encoder at once (each a picture on the graphics card).
pub const GPU_POOL: usize = 8;
