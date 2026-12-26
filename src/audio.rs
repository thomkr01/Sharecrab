//! Sound for recordings, with Windows' own audio system (WASAPI): the microphone and what the
//! computer plays (desktop sound, read back from the speakers' output), each kept as its own
//! track. Every source is turned into 48 kHz stereo 16-bit, the AAC encoder's input, and laid
//! on one timeline with the video: when a source sends nothing (no sound playing, a microphone
//! that's slow to start), silence fills the gap so the sound stays in step with the picture.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use std::time::Instant;
use crate::clock::RecClock;
use crate::faults::{self, Code};
use crate::settings::Settings;

/// The sound tracks' format: 48 kHz, stereo, 16 bit.
pub const RATE: u32 = 48_000;

/// What a recording takes sound from.
#[derive(Clone, Debug)]
pub struct AudioPlan {
    /// The microphone: None for none, Some("") for Windows' default, else its name.
    pub mic: Option<String>,
    /// What the computer plays.
    pub desktop: bool,
    /// Also save each sound as its own .wav file beside the video.
    pub wav_files: bool,
    /// How loud each source is recorded (1.0 = as it is).
    pub mic_volume: f32,
    pub desktop_volume: f32,
}

impl Default for AudioPlan {
    fn default() -> Self {
        AudioPlan { mic: None, desktop: false, wav_files: false, mic_volume: 1.0, desktop_volume: 1.0 }
    }
}

impl AudioPlan {
    /// The sound a recording should take, from these settings.
    pub fn of(s: &Settings) -> AudioPlan {
        AudioPlan {
            mic: s.microphone(),
            desktop: s.record_desktop_audio,
            wav_files: s.audio_wav_files,
            mic_volume: s.mic_volume.min(400) as f32 / 100.0,
            desktop_volume: s.desktop_volume.min(400) as f32 / 100.0,
        }
    }

    fn volume(&self, s: &Source) -> f32 {
        match s {
            Source::Desktop => self.desktop_volume,
            Source::Microphone(_) => self.mic_volume,
        }
        .clamp(0.0, 4.0)
    }

    /// The tracks in order: desktop sound first, then the microphone.
    pub fn sources(&self) -> Vec<Source> {
        let mut v = Vec::new();
        if self.desktop {
            v.push(Source::Desktop);
        }
        if let Some(m) = &self.mic {
            v.push(Source::Microphone(m.clone()));
        }
        v
    }
}

#[derive(Clone, Debug)]
pub enum Source {
    Desktop,
    /// "" = Windows' default microphone.
    Microphone(String),
}

impl Source {
    pub fn label(&self) -> &'static str {
        match self {
            Source::Desktop => "desktop sound",
            Source::Microphone(_) => "microphone",
        }
    }
}

/// A piece of one track: interleaved stereo samples starting at `start` (in 48 kHz frames).
pub struct Chunk {
    pub track: usize,
    pub start: u64,
    pub samples: Vec<i16>,
}

/// The running sound capture (one thread per source). Stops when dropped or finished.
pub struct AudioRec {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl AudioRec {
    /// Stop: each source fills its track up to now with what's left, then stops.
    pub fn finish(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for AudioRec {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn wav_path(base: &std::path::Path, source: &Source) -> PathBuf {
    base.with_file_name(format!("{} ({}).wav", base.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), source.label()))
}

/// The .wav files a recording with this plan makes.
pub fn wav_paths(plan: &AudioPlan, base: &std::path::Path) -> Vec<PathBuf> {
    if plan.wav_files { plan.sources().iter().map(|s| wav_path(base, s)).collect() } else { Vec::new() }
}

/// Start capturing every source of `plan`; chunks for track i (the order of `plan.sources()`)
/// go to `tx`, timed on the recording's `clock`. `wav_base` names the .wav files when they're wanted
/// (e.g. "C:\…\abc" → "abc (desktop sound).wav").
pub fn start(plan: &AudioPlan, clock: Arc<RecClock>, tx: Sender<Chunk>, wav_base: Option<PathBuf>) -> AudioRec {
    let stop = Arc::new(AtomicBool::new(false));
    let mut threads = Vec::new();
    for (track, source) in plan.sources().into_iter().enumerate() {
        let (stop, tx, clock) = (stop.clone(), tx.clone(), clock.clone());
        let volume = plan.volume(&source);
        let wav = wav_base.as_ref().filter(|_| plan.wav_files).map(|b| wav_path(b, &source));
        if let Ok(t) = std::thread::Builder::new()
            .name(format!("audio-{}", source.label()))
            .spawn(move || capture(source, track, clock, volume, stop, tx, wav))
        {
            threads.push(t);
        }
    }
    AudioRec { stop, threads }
}

/// Keeps one track on the timeline: real sound when it comes, silence where it doesn't.
pub struct Track {
    track: usize,
    pub clock: Arc<RecClock>,
    pub written: u64,
    tx: Sender<Chunk>,
    wav: Option<Wav>,
    /// For a `Mixer`: it puts silence where nothing is sent.
    pub mixed: bool,
}

impl Track {
    pub fn due(&self) -> u64 {
        (self.clock.elapsed().as_secs_f64() * RATE as f64) as u64
    }

    pub fn send(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        if let Some(w) = self.wav.as_mut() {
            w.write(samples);
        }
        let frames = samples.len() as u64 / 2;
        // The video's AAC encoder takes 16 bits; the .wav file keeps 24.
        let samples = samples.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16).collect();
        let _ = self.tx.send(Chunk { track: self.track, start: self.written, samples });
        self.written += frames;
    }

    /// Silence up to `behind` frames before now (a little is left for sound that's on its way).
    pub fn fill_silence(&mut self, behind: u64) {
        let due = self.due().saturating_sub(behind);
        if self.mixed {
            self.written = self.written.max(due);
        } else if due > self.written {
            let n = (due - self.written) as usize;
            self.send(&vec![0f32; n * 2]);
        }
    }
}

/// What `heard` gives for one that broke off, which is told already.
const BROKE: &str = "it broke off";

/// The same as `hear`. One that breaks off is like a source that stops.
fn heard(source: &Source, t: &mut Track, volume: f32, stop: &AtomicBool) -> Result<(), String> {
    faults::run(Code::RecordSound, || hear(source, t, volume, stop)).unwrap_or_else(|| Err(BROKE.into()))
}

fn capture(source: Source, track: usize, clock: Arc<RecClock>, volume: f32, stop: Arc<AtomicBool>, tx: Sender<Chunk>, wav: Option<PathBuf>) {
    let mut t = Track { track, clock, written: 0, tx, wav: wav.and_then(|p| Wav::create(&p)), mixed: false };
    // A source that can't be opened, or stops, still gives a track of the right length: silent.
    if let Err(e) = heard(&source, &mut t, volume, &stop) {
        // (A device that isn't there, or that the person doesn't allow, is no fault. One that broke off is told already.)
        if e != BROKE {
            crate::faults::say(format!("The recording goes on without {}: {e}", source.label()));
        }
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
            t.fill_silence(0);
        }
    }
    t.fill_silence(0);
    if let Some(w) = t.wav.take() {
        w.finish();
    }
}

/// Sound for replay, which runs for days: each source (with its volume) becomes a track for a
/// `Mixer`. A source that stops is opened again, and so is Windows' default device when it's
/// another one now. A microphone chosen by name is never replaced by another one. `told`: the
/// person knows that the microphone is missing (kept by the caller, so it's said once).
pub fn listen(sources: Vec<(Source, f32)>, clock: Arc<RecClock>, tx: Sender<Chunk>, told: Arc<AtomicBool>) -> Listening {
    let stop = Arc::new(AtomicBool::new(false));
    let mut threads = Vec::new();
    for (track, (source, volume)) in sources.into_iter().enumerate() {
        let (stop, tx, clock, told) = (stop.clone(), tx.clone(), clock.clone(), told.clone());
        let job = move || {
            let mut t = Track { track, clock, written: 0, tx, wav: None, mixed: true };
            let mut logged = false;
            while !stop.load(Ordering::SeqCst) {
                let from = Instant::now();
                let ended = heard(&source, &mut t, volume, &stop);
                let worked = from.elapsed() > LOOK_AGAIN;
                if let Source::Microphone(_) = source {
                    if worked {
                        told.store(false, Ordering::SeqCst);
                    }
                    // (One that worked is tried again first.)
                    if let Some(why) = ended.as_ref().err().filter(|why| *why != BROKE && !worked && !told.swap(true, Ordering::SeqCst)) {
                        crate::faults::say(without_microphone(why));
                    }
                } else if let Some(why) = ended.as_ref().err().filter(|_| !worked && !std::mem::replace(&mut logged, true)) {
                    // (A computer without a sound output is no fault.)
                    crate::applog::line(&format!("Replay goes on without {}: {why}", source.label()));
                }
                // Lost just now: at once. Not there: every few seconds.
                let wait = if ended.is_ok() || worked { Duration::from_millis(100) } else { LOOK_AGAIN };
                let until = Instant::now() + wait;
                while !stop.load(Ordering::SeqCst) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        };
        if let Ok(t) = std::thread::Builder::new().name("replay-sound".into()).spawn(job) {
            threads.push(t);
        }
    }
    Listening(Some(AudioRec { stop, threads }))
}

/// Hears nothing more once it's dropped. Windows can take a second to close a device, and a recording
/// that starts must not wait for it: that's done apart, and Sharecrab's end waits for it.
pub struct Listening(Option<AudioRec>);

impl Drop for Listening {
    fn drop(&mut self) {
        if let Some(rec) = self.0.take() {
            rec.stop.store(true, Ordering::SeqCst);
            crate::working::spawn(move || drop(rec));
        }
    }
}

fn without_microphone(why: &str) -> String {
    // (E_ACCESSDENIED: Windows' privacy settings.)
    let blocked = if why.contains("0x80070005") { " Windows' privacy settings don't let Sharecrab use it." } else { "" };
    format!("Replay goes on without the microphone.{blocked}")
}

/// The microphones open right now, for a recording or replay.
static MICROPHONES: AtomicUsize = AtomicUsize::new(0);

/// A microphone is really open now: Sharecrab hears it.
pub fn microphone_open() -> bool {
    MICROPHONES.load(Ordering::SeqCst) > 0
}

/// Counts an open microphone as long as it's there.
pub struct Hearing;

impl Hearing {
    pub fn new() -> Hearing {
        MICROPHONES.fetch_add(1, Ordering::SeqCst);
        Hearing
    }
}

impl Drop for Hearing {
    fn drop(&mut self) {
        MICROPHONES.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How often replay looks for a missing device, or another default one.
const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// Makes one track of several: their sounds are added by their place in time, and what doesn't
/// come in time is silence.
pub struct Mixer {
    /// The next frame to give.
    at: u64,
    /// Each track's samples from there on.
    tracks: Vec<VecDeque<i16>>,
    limit: Limiter,
    /// For so many frames it waits for a track that is late.
    wait: u64,
}

impl Mixer {
    pub const WAIT: u64 = RATE as u64 / 5;

    pub fn new(tracks: usize) -> Mixer {
        Mixer::starting(tracks, 0)
    }

    /// One whose first frame is `at`.
    pub fn starting(tracks: usize, at: u64) -> Mixer {
        Mixer { at, tracks: vec![VecDeque::new(); tracks], limit: Limiter::new(), wait: Self::WAIT }
    }

    /// One that waits for so many frames.
    #[cfg(target_os = "linux")]
    pub fn waiting(self, wait: u64) -> Mixer {
        Mixer { wait, ..self }
    }

    /// The frame the next taken sound begins at.
    pub fn at(&self) -> u64 {
        self.at
    }

    /// Whether sound at frame `start` is so far on that the silence before it needs much memory.
    pub fn far_from(&self, start: u64) -> bool {
        self.at + 10 * u64::from(RATE) < start
    }

    /// Adds a sound, and gives what's complete with it, each piece with where it starts.
    pub fn through<E>(&mut self, c: Chunk, mut give: impl FnMut(u64, Vec<i16>) -> Result<(), E>) -> Result<(), E> {
        while self.far_from(c.start) {
            let from = self.at;
            give(from, self.take(from + u64::from(RATE) + self.wait))?;
        }
        let now = c.start + c.samples.len() as u64 / 2;
        self.add(c);
        let from = self.at;
        give(from, self.take(now))
    }

    /// Everything that's still held, at the end.
    pub fn rest(&mut self) -> Vec<i16> {
        let end = self.tracks.iter().map(|t| self.at + t.len() as u64 / 2).max().unwrap_or(self.at);
        self.take(end + self.wait)
    }

    pub fn add(&mut self, c: Chunk) {
        let Some(t) = self.tracks.get_mut(c.track) else { return };
        let have = self.at + t.len() as u64 / 2;
        t.resize(t.len() + c.start.saturating_sub(have) as usize * 2, 0);
        // (What came too late has its silence already.)
        t.extend(c.samples.iter().skip(have.saturating_sub(c.start) as usize * 2));
    }

    /// The sound that's complete at frame `now`: it goes on where the last one ended.
    pub fn take(&mut self, now: u64) -> Vec<i16> {
        let all = self.tracks.iter().map(|t| self.at + t.len() as u64 / 2).min().unwrap_or(0);
        let n = all.max(now.saturating_sub(self.wait)).saturating_sub(self.at);
        let mut sum = vec![0f32; n as usize * 2];
        for t in &mut self.tracks {
            for (s, v) in sum.iter_mut().zip(t.drain(..t.len().min(n as usize * 2))) {
                *s += f32::from(v) / 32767.0;
            }
        }
        self.at += n;
        self.limit.run(&mut sum, 1.0);
        sum.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16).collect()
    }
}

#[cfg(windows)]
unsafe fn device(source: &Source, strict: bool) -> Result<windows::Win32::Media::Audio::IMMDevice, String> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
    match source {
        Source::Desktop => en.GetDefaultAudioEndpoint(eRender, eConsole).map_err(|_| "no speakers or headphones".to_string()),
        Source::Microphone(name) if name.is_empty() => en.GetDefaultAudioEndpoint(eCapture, eConsole).map_err(|_| "no microphone".to_string()),
        Source::Microphone(name) => {
            let list = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE).map_err(|e| e.to_string())?;
            for i in 0..list.GetCount().unwrap_or(0) {
                if let Ok(d) = list.Item(i) {
                    if friendly_name(&d).as_deref() == Some(name.as_str()) {
                        return Ok(d);
                    }
                }
            }
            if strict {
                return Err(format!("\"{name}\" isn't connected"));
            }
            // Not plugged in now: the default one rather than nothing.
            en.GetDefaultAudioEndpoint(eCapture, eConsole).map_err(|_| format!("\"{name}\" isn't connected"))
        }
    }
}

#[cfg(windows)]
unsafe fn id(d: &windows::Win32::Media::Audio::IMMDevice) -> Option<String> {
    let p = d.GetId().ok()?;
    let s = p.to_string().ok();
    windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
    s
}

#[cfg(windows)]
unsafe fn friendly_name(d: &windows::Win32::Media::Audio::IMMDevice) -> Option<String> {
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::{CoTaskMemFree, STGM_READ};
    let store = d.OpenPropertyStore(STGM_READ).ok()?;
    let v = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
    let p = PropVariantToStringAlloc(&v).ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as _));
    s
}

/// The microphones Windows knows (connected ones), by name.
pub fn microphones() -> Vec<String> {
    #[cfg(target_os = "linux")]
    return crate::sys::audio::microphones();
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Media::Audio::*;
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return Vec::new() };
        let Ok(list) = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else { return Vec::new() };
        (0..list.GetCount().unwrap_or(0)).filter_map(|i| list.Item(i).ok()).filter_map(|d| friendly_name(&d)).collect()
    }
}

/// Whether there is something that plays sound.
#[cfg(windows)]
pub fn speakers() -> bool {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        device(&Source::Desktop, false).is_ok()
    }
}

/// Whether sound is missing before this packet (Windows sends none while nothing plays), by the
/// times it gives. `ended`: where the packet before it ended (100 ns), and then where this one does.
#[cfg(any(windows, test))]
fn after_a_gap(ended: &mut u64, heard: u64, frames: u32, rate: u32) -> bool {
    let gap = heard.saturating_sub(*ended) > 200_000;
    *ended = heard + u64::from(frames) * 10_000_000 / u64::from(rate.max(1));
    gap
}

/// Windows' performance counter now, in 100 ns.
#[cfg(windows)]
fn counter() -> u64 {
    use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut now, mut a_second) = (0i64, 0i64);
    unsafe {
        QueryPerformanceCounter(&mut now);
        QueryPerformanceFrequency(&mut a_second);
    }
    (now as u128 * 10_000_000 / a_second.max(1) as u128) as u64
}

/// How long ago `heard` was, a time of the counter. None: a time that isn't to be trusted.
#[cfg(windows)]
fn since(heard: u64) -> Option<Duration> {
    let now = counter();
    // (A moment ahead counts as now. Sound doesn't wait a second to be read.)
    let age = now.saturating_sub(heard);
    (heard > 0 && heard < now + 1_000_000 && age < 10_000_000).then(|| Duration::from_nanos(age * 100))
}

/// The device's own sample format.
#[cfg(any(windows, test))]
#[derive(Clone, Copy)]
enum Sample {
    F32,
    I16,
    I24,
    I32,
}

#[cfg(target_os = "linux")]
use crate::sys::audio::hear;
#[cfg(target_os = "linux")]
pub(crate) use crate::sys::audio::{output, speakers};

#[cfg(windows)]
fn hear(source: &Source, t: &mut Track, volume: f32, stop: &AtomicBool) -> Result<(), String> {
    /// How long a recording waits for another device.
    const NEXT_ONE: Duration = Duration::from_secs(5);
    let mut opened = false;
    let mut ended = unsafe { capture_device(source, t, volume, stop, &mut opened) };
    // Unplugged, or another one is the default now: a recording goes on with that one. But a microphone chosen by
    // name is never replaced.
    if t.mixed || matches!(source, Source::Microphone(name) if !name.is_empty()) {
        return ended;
    }
    // (Windows can take a moment to choose the next one.)
    let mut until = Instant::now() + NEXT_ONE;
    while opened && !stop.load(Ordering::SeqCst) {
        if ended.is_err() {
            if Instant::now() > until {
                return ended;
            }
            std::thread::sleep(Duration::from_millis(100));
            t.fill_silence(RATE as u64 / 10);
        }
        let mut again = false;
        ended = unsafe { capture_device(source, t, volume, stop, &mut again) };
        if again {
            until = Instant::now() + NEXT_ONE;
        }
    }
    // (One that is lost as the recording stops is no loss.)
    if opened { Ok(()) } else { ended }
}

/// `opened`: it got as far as hearing something.
#[cfg(windows)]
unsafe fn capture_device(source: &Source, t: &mut Track, volume: f32, stop: &AtomicBool, opened: &mut bool) -> Result<(), String> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let dev = device(source, t.mixed)?;
    // (Before the client, so it ends after it.)
    let _hearing;
    let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).map_err(|e| e.to_string())?;
    let fmt = client.GetMixFormat().map_err(|e| e.to_string())?;
    let wf = std::ptr::read_unaligned(fmt);
    let channels = wf.nChannels.max(1) as usize;
    let rate = wf.nSamplesPerSec.max(1);
    let bits = wf.wBitsPerSample;
    // WAVE_FORMAT_EXTENSIBLE keeps the real kind in its sub-format (first 4 bytes at offset 24).
    let tag = if wf.wFormatTag == 0xFFFE && wf.cbSize >= 22 {
        std::ptr::read_unaligned((fmt as *const u8).add(24) as *const u32) as u16
    } else {
        wf.wFormatTag
    };
    // Which speaker each channel is for (only the extensible format says; the usual layout otherwise).
    let mask = if wf.wFormatTag == 0xFFFE && wf.cbSize >= 22 { std::ptr::read_unaligned((fmt as *const u8).add(20) as *const u32) } else { 0 };
    let mix = downmix(channels, mask);
    let kind = match (tag, bits) {
        (3, 32) => Sample::F32,
        (1, 16) => Sample::I16,
        (1, 24) => Sample::I24,
        (1, 32) => Sample::I32,
        _ => {
            CoTaskMemFree(Some(fmt as _));
            return Err(format!("sound format {tag}/{bits} bits isn't supported"));
        }
    };
    let flags = if matches!(source, Source::Desktop) { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
    let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, fmt, None);
    CoTaskMemFree(Some(fmt as _));
    init.map_err(|e| e.to_string())?;
    let cap: IAudioCaptureClient = client.GetService().map_err(|e| e.to_string())?;
    client.Start().map_err(|e| e.to_string())?;
    *opened = true;
    _hearing = matches!(source, Source::Microphone(_)).then(Hearing::new);
    let mut rs = Resampler::new(rate);
    let mut limit = Limiter::new();
    let block = channels * bits as usize / 8;
    let mut looked = Instant::now();
    // (A recording keeps the microphone it has, when that was chosen by name.)
    let follows = t.mixed || !matches!(source, Source::Microphone(name) if !name.is_empty());
    let every = if t.mixed { LOOK_AGAIN } else { Duration::from_secs(1) };
    // When the last packet's sound ended, by the device's times.
    let mut ended = 0u64;
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(10));
        if follows && looked.elapsed() >= every {
            looked = Instant::now();
            // Another one is the default now.
            if device(source, true).is_ok_and(|d| id(&d) != id(&dev)) {
                break;
            }
        }
        loop {
            let n = match cap.GetNextPacketSize() {
                Ok(n) => n,
                // Unplugged, for one.
                Err(e) => return Err(e.to_string()),
            };
            if n == 0 {
                break;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut fl = 0u32;
            let mut heard = 0u64;
            if cap.GetBuffer(&mut data, &mut frames, &mut fl, None, Some(&mut heard)).is_err() {
                break;
            }
            let silent = fl & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null();
            let bytes = if silent { &[][..] } else { std::slice::from_raw_parts(data, frames as usize * block) };
            let stereo = to_stereo(bytes, frames as usize, channels, kind, silent, &mix);
            let _ = cap.ReleaseBuffer(frames);
            if t.clock.paused() {
                continue; // paused: nothing is kept
            }
            // The device's clock is a little faster than the PC's: over days that adds up.
            if t.mixed && t.written > t.due() + RATE as u64 / 20 {
                continue;
            }
            // A source that started late, or paused: catch up with silence first. After a gap in
            // the sound, the packet goes where it was heard. (Not else: a device whose clock is a
            // little slow would get a hole each time the difference showed.)
            let timed = fl & (AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32) == 0;
            let age = (timed && after_a_gap(&mut ended, heard, frames, rate)).then(|| since(heard)).flatten();
            t.fill_silence(age.map_or(RATE as u64 / 20, |age| (age.as_secs_f64() * RATE as f64) as u64));
            let mut sound = rs.run(&stereo);
            limit.run(&mut sound, volume);
            t.send(&sound);
        }
        // Nothing playing (desktop sound sends nothing then): keep the track in step.
        t.fill_silence(RATE as u64 / 10);
    }
    let _ = client.Stop();
    Ok(())
}

/// How much of each device channel goes to the left and the right: stereo as it is, mono to both,
/// surround folded down the standard way (ITU-R BS.775: centre and surrounds at -3 dB), so a
/// film's voices (the centre speaker) aren't lost.
fn downmix(channels: usize, mask: u32) -> Vec<[f32; 2]> {
    if channels == 1 {
        return vec![[1.0, 1.0]];
    }
    const H: f32 = std::f32::consts::FRAC_1_SQRT_2;
    // Windows' usual layouts where the device doesn't say.
    let mask = match (mask, channels) {
        (0, 2) => 0x3,
        (0, 3) => 0x7,
        (0, 4) => 0x33,
        (0, 5) => 0x37,
        (0, 6) => 0x3F,
        (0, 8) => 0x63F,
        (m, _) => m,
    };
    let mut bits = (0..32).filter(|b| mask & (1 << b) != 0);
    (0..channels)
        .map(|_| match bits.next() {
            Some(0) => [1.0, 0.0],                          // front left
            Some(1) => [0.0, 1.0],                          // front right
            Some(2) => [H, H],                              // front centre
            Some(3) => [0.0, 0.0],                          // subwoofer (left out, as the standard says)
            Some(4) | Some(9) => [H, 0.0],                  // back / side left
            Some(5) | Some(10) => [0.0, H],                 // back / side right
            Some(6) => [1.0, H * 0.5],                      // front left of centre
            Some(7) => [H * 0.5, 1.0],                      // front right of centre
            Some(8) => [0.5, 0.5],                          // back centre
            Some(12) | Some(15) => [H, 0.0],                // height, left
            Some(14) | Some(17) => [0.0, H],                // height, right
            Some(_) => [0.5, 0.5],
            None => [0.0, 0.0],
        })
        .collect()
}

/// Where a track's pieces go that a file gives with rounded times: each after the one before, unless it
/// comes after a gap in the track.
#[derive(Default)]
pub struct Follows(Option<i64>);

impl Follows {
    /// A piece this much (48 kHz frames) after the end of the one before comes after a gap. Anything less
    /// is how times are rounded.
    const GAP: i64 = RATE as i64 / 20;

    /// Where so many frames begin that the file puts at `place`. No sound comes after `end`, whatever a
    /// damaged file says.
    pub fn start(&mut self, place: i64, frames: usize, end: i64) -> i64 {
        let start = self.0.filter(|next| place <= next + Self::GAP || place > end).unwrap_or(place.min(end));
        self.0 = Some(start + frames as i64);
        start
    }
}

/// Any sound (float samples, any rate, any number of channels) to 48 kHz stereo 16-bit, a piece
/// at a time, the way recorded sound is made: surround folded down, the same sinc resampler, and
/// peaks held instead of cut off.
pub struct Converter {
    channels: usize,
    mix: Vec<[f32; 2]>,
    resampler: Resampler,
    limiter: Limiter,
}

impl Converter {
    pub fn new(rate: u32, channels: usize, mask: u32) -> Converter {
        let channels = channels.max(1);
        Converter { channels, mix: downmix(channels, mask), resampler: Resampler::new(rate.max(1)), limiter: Limiter::new() }
    }

    /// Interleaved samples in, interleaved 48 kHz stereo out.
    pub fn run(&mut self, samples: &[f32]) -> Vec<i16> {
        let frames = samples.len() / self.channels;
        let mut stereo = vec![0f32; frames * 2];
        for (f, o) in stereo.chunks_exact_mut(2).enumerate() {
            for (c, m) in self.mix.iter().enumerate().take(self.channels) {
                let v = samples[f * self.channels + c];
                o[0] += v * m[0];
                o[1] += v * m[1];
            }
        }
        let mut out = self.resampler.run(&stereo);
        self.limiter.run(&mut out, 1.0);
        out.iter().map(|v| (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16).collect()
    }
}

/// Device samples to stereo floats.
#[cfg(any(windows, test))]
fn to_stereo(bytes: &[u8], frames: usize, channels: usize, kind: Sample, silent: bool, mix: &[[f32; 2]]) -> Vec<f32> {
    let mut out = vec![0f32; frames * 2];
    if silent {
        return out;
    }
    let size = match kind {
        Sample::F32 | Sample::I32 => 4,
        Sample::I24 => 3,
        Sample::I16 => 2,
    };
    let read = |i: usize| -> f32 {
        let b = &bytes[i * size..i * size + size];
        match kind {
            Sample::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            Sample::I16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
            Sample::I24 => (((b[2] as i32) << 24 | (b[1] as i32) << 16 | (b[0] as i32) << 8) >> 8) as f32 / 8_388_608.0,
            Sample::I32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        }
    };
    for (f, o) in out.chunks_exact_mut(2).enumerate() {
        for (c, m) in mix.iter().enumerate().take(channels) {
            let v = read(f * channels + c);
            o[0] += v * m[0];
            o[1] += v * m[1];
        }
    }
    out
}

/// The volume, with peaks held at full scale instead of cut off: sound that fits passes through
/// unchanged (at 100 % exactly), too loud moments are turned down and come back within 0.2 s.
pub struct Limiter {
    gain: f32,
}

impl Limiter {
    pub fn new() -> Limiter {
        Limiter { gain: 1.0 }
    }

    pub fn run(&mut self, stereo: &mut [f32], volume: f32) {
        let back = 1.0 / (RATE as f32 * 0.2);
        for f in stereo.chunks_exact_mut(2) {
            let (l, r) = (f[0] * volume, f[1] * volume);
            let peak = l.abs().max(r.abs());
            self.gain = (self.gain + back).min(1.0);
            if peak * self.gain > 1.0 {
                self.gain = 1.0 / peak;
            }
            f[0] = l * self.gain;
            f[1] = r * self.gain;
        }
    }
}

/// Any device rate to 48 kHz with a windowed-sinc filter (Kaiser, about 100 dB of rejection), keeping its
/// place between pieces. 48 kHz sound passes through untouched.
pub struct Resampler {
    /// 48 kHz positions advance by `num`/`den` device frames.
    num: u64,
    den: u64,
    /// Filter reach to each side, in device frames.
    half: usize,
    /// One filter per position between two device frames.
    phases: Vec<Vec<f32>>,
    /// Device frames still needed (stereo), the first at `base`.
    hist: Vec<f32>,
    /// Next output's position: device frame index into `hist`, and the part of `den` after it.
    at: usize,
    part: u64,
}

impl Resampler {
    pub fn new(rate: u32) -> Resampler {
        // A file can say any rate. At 1 Hz one piece of its sound is hours long, and at 4 GHz the filter alone
        // takes all memory.
        let rate = rate.clamp(4_000, 768_000);
        let gcd = |mut a: u64, mut b: u64| {
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a
        };
        let g = gcd(rate as u64, RATE as u64);
        let (num, den) = (rate as u64 / g, RATE as u64 / g);
        let step = num as f64 / den as f64;
        // Downwards, the filter gets wider and cuts what 48 kHz can't hold.
        let wide = step.max(1.0);
        let half = (32.0 * wide).ceil() as usize;
        let cut = 0.955 / wide;
        let phases = if num == den {
            Vec::new()
        } else {
            // Bessel I0, for the Kaiser window.
            let i0 = |x: f64| {
                let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
                while term > 1e-12 * sum {
                    term *= (x / (2.0 * k)).powi(2);
                    sum += term;
                    k += 1.0;
                }
                sum
            };
            let beta = 10.0;
            let table = den.min(2048);
            (0..table)
                .map(|p| {
                    let frac = p as f64 / table as f64;
                    let mut taps: Vec<f64> = (0..half * 2)
                        .map(|i| {
                            let x = i as f64 - (half as f64 - 1.0) - frac;
                            let s = if x.abs() < 1e-9 { cut } else { (std::f64::consts::PI * x * cut).sin() / (std::f64::consts::PI * x) };
                            let w = x / half as f64;
                            s * i0(beta * (1.0 - w * w).max(0.0).sqrt()) / i0(beta)
                        })
                        .collect();
                    let sum: f64 = taps.iter().sum();
                    taps.iter_mut().for_each(|t| *t /= sum);
                    taps.into_iter().map(|t| t as f32).collect()
                })
                .collect()
        };
        // Silence before the first frame, so the sound starts in its place.
        Resampler { num, den, half, phases, hist: vec![0.0; (half - 1) * 2], at: half - 1, part: 0 }
    }

    pub fn run(&mut self, stereo: &[f32]) -> Vec<f32> {
        if self.num == self.den {
            return stereo.to_vec();
        }
        self.hist.extend_from_slice(stereo);
        let frames = self.hist.len() / 2;
        let mut out = Vec::with_capacity((stereo.len() as u64 * self.den / self.num) as usize + 4);
        let table = self.phases.len() as u64;
        while self.at + self.half < frames {
            let taps = &self.phases[(self.part * table / self.den) as usize];
            let first = self.at + 1 - self.half;
            let src = &self.hist[first * 2..(first + taps.len()) * 2];
            let (mut l, mut r) = (0f32, 0f32);
            for (t, s) in taps.iter().zip(src.chunks_exact(2)) {
                l += t * s[0];
                r += t * s[1];
            }
            out.push(l);
            out.push(r);
            self.part += self.num;
            self.at += (self.part / self.den) as usize;
            self.part %= self.den;
        }
        // Drop what no later output reaches back to.
        let drop = (self.at + 1 - self.half).min(frames);
        self.hist.drain(..drop * 2);
        self.at -= drop;
        out
    }
}

/// A plain .wav file (48 kHz stereo 24 bit) written as the sound comes in.
struct Wav {
    file: std::io::BufWriter<std::fs::File>,
    bytes: u32,
}

impl Wav {
    fn create(p: &std::path::Path) -> Option<Wav> {
        use std::io::Write;
        let mut file = std::io::BufWriter::new(std::fs::File::create(p).ok()?);
        file.write_all(&header(0)).ok()?;
        Some(Wav { file, bytes: 0 })
    }

    fn write(&mut self, samples: &[f32]) {
        use std::io::Write;
        let mut b = Vec::with_capacity(samples.len() * 3);
        for s in samples {
            let v = (s.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
            b.extend_from_slice(&v.to_le_bytes()[..3]);
        }
        if self.file.write_all(&b).is_ok() {
            self.bytes = self.bytes.saturating_add(b.len() as u32);
        }
    }

    fn finish(mut self) {
        use std::io::{Seek, SeekFrom, Write};
        let _ = self.file.flush();
        if let Ok(f) = self.file.get_mut().seek(SeekFrom::Start(0)).map(|_| ()) {
            let _ = f;
            let _ = self.file.get_mut().write_all(&header(self.bytes));
        }
    }
}

fn header(data: u32) -> Vec<u8> {
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + data).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes()); // PCM
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&RATE.to_le_bytes());
    h.extend_from_slice(&(RATE * 6).to_le_bytes());
    h.extend_from_slice(&6u16.to_le_bytes());
    h.extend_from_slice(&24u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_no_sound_has_takes_no_memory() {
        assert!(Resampler::new(1).run(&[0.0; 2000]).len() <= 2 * 13 * 1000);
        assert!(Resampler::new(u32::MAX).run(&[0.0; 2000]).len() < 2000);
    }

    #[test]
    fn resampler_keeps_time() {
        // One second at 44.1 kHz becomes about one second at 48 kHz.
        let mut r = Resampler::new(44_100);
        let mut total = 0;
        for _ in 0..10 {
            total += r.run(&vec![0.25f32; 4410 * 2]).len() / 2;
        }
        assert!((total as i64 - 48_000).abs() < 60, "{total} frames");
        // 48 kHz passes straight through.
        let mut same = Resampler::new(48_000);
        assert_eq!(same.run(&[0.5, -0.5]), vec![0.5, -0.5]);
    }

    /// A pure tone stays pure through the rate change: everything that isn't the tone is at
    /// least 90 dB below it (joining the dots with straight lines left about 45 dB).
    #[test]
    fn resampler_keeps_tones_pure() {
        for (rate, hz) in [(44_100u32, 1000.0f64), (44_100, 10_000.0), (96_000, 5000.0), (16_000, 3000.0), (192_000, 15_000.0)] {
            let tone: Vec<f32> = (0..rate as usize).flat_map(|i| {
                let v = (i as f64 * hz * std::f64::consts::TAU / rate as f64).sin() as f32 * 0.8;
                [v, v]
            }).collect();
            let mut r = Resampler::new(rate);
            let mut out = Vec::new();
            for piece in tone.chunks(882) {
                out.extend(r.run(piece));
            }
            // Fit the tone (sine and cosine) to a middle stretch; what's left over is error.
            let left: Vec<f64> = out.chunks_exact(2).skip(4800).take(38_400).map(|f| f[0] as f64).collect();
            let w = hz * std::f64::consts::TAU / RATE as f64;
            let n = left.len() as f64;
            let s = left.iter().enumerate().map(|(i, v)| v * (w * i as f64).sin()).sum::<f64>() * 2.0 / n;
            let c = left.iter().enumerate().map(|(i, v)| v * (w * i as f64).cos()).sum::<f64>() * 2.0 / n;
            let err = left.iter().enumerate().map(|(i, v)| (v - s * (w * i as f64).sin() - c * (w * i as f64).cos()).powi(2)).sum::<f64>() / n;
            let db = 10.0 * ((s * s + c * c) / 2.0 / err.max(1e-30)).log10();
            eprintln!("{rate} Hz, {hz} Hz tone: {db:.0} dB clean, level {:.4}", (s * s + c * c).sqrt());
            assert!(db > 90.0, "{rate} Hz: only {db:.0} dB");
            assert!(((s * s + c * c).sqrt() - 0.8).abs() < 0.002);
        }
    }

    /// A microphone chosen by name that isn't there: replay takes no other one, says so once and
    /// goes on looking.
    #[cfg(windows)]
    #[test]
    fn replay_takes_no_other_microphone() {
        let (tx, rx) = std::sync::mpsc::channel();
        let told = Arc::new(AtomicBool::new(false));
        let clock = Arc::new(RecClock::default());
        clock.begin();
        let ears = listen(vec![(Source::Microphone("No such microphone".into()), 1.0)], clock, tx, told.clone());
        let until = Instant::now() + Duration::from_secs(10);
        while !told.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(told.load(Ordering::SeqCst));
        assert!(!microphone_open());
        drop(ears);
        assert_eq!(rx.try_iter().count(), 0);
        assert_eq!(without_microphone("it isn't connected"), "Replay goes on without the microphone.");
        assert!(without_microphone("Access is denied. (0x80070005)").contains("privacy"));
    }

    #[test]
    fn a_mixer_adds_by_place() {
        let chunk = |track, start: u64, n: usize, v: i16| Chunk { track, start, samples: vec![v; n * 2] };
        let mut m = Mixer::new(2);
        m.add(chunk(0, 0, 4800, 1000));
        assert!(m.take(4800).is_empty(), "the other one may still come");
        // It starts later: silence before it, and only what both have is given.
        m.add(chunk(1, 2400, 1200, 500));
        let got = m.take(4800);
        assert_eq!((got.len(), got[0], got[2 * 2400 - 1], got[2 * 2400]), (3600 * 2, 1000, 1000, 1500));
        // Nothing more of the second one: after 0.2 s the first goes on alone.
        assert!(m.take(3600 + 9600).is_empty());
        let got = m.take(4800 + 9600);
        assert_eq!((got.len(), got[0]), (1200 * 2, 1000));
        // What comes too late is left out, the rest is in its place.
        m.add(chunk(1, 4700, 200, 700));
        m.add(chunk(0, 4800, 100, 100));
        assert_eq!(m.take(4900), vec![800; 200]);
        // Loud ones don't go over.
        m.add(chunk(0, 4900, 100, 30_000));
        m.add(chunk(1, 4900, 100, 30_000));
        assert!(m.take(5000).iter().all(|v| *v > 32_000));
        // No source at all is silence.
        assert_eq!(Mixer::new(0).take(9700), vec![0; 200]);
        // One source alone comes out as it was.
        let mut m = Mixer::new(1);
        let samples: Vec<i16> = (-32767..=32767).collect::<Vec<i16>>()[..65_534].to_vec();
        m.add(Chunk { track: 0, start: 0, samples: samples.clone() });
        assert_eq!(m.take(0), samples);
    }

    #[test]
    fn volume_and_peaks() {
        let mut a = [0.25f32, -0.5, 0.1, 0.2];
        let same = a;
        Limiter::new().run(&mut a, 1.0);
        assert_eq!(a, same, "100 % changes nothing");
        let mut a = [0.25f32, -0.5];
        Limiter::new().run(&mut a, 0.5);
        assert_eq!(a, [0.125, -0.25]);
        let mut loud: Vec<f32> = (0..9600).flat_map(|i| { let v = (i as f32 * 0.05).sin(); [v, v] }).collect();
        Limiter::new().run(&mut loud, 2.0);
        assert!(loud.iter().all(|v| v.abs() <= 1.0001), "never over full scale");
        let mut mute = [0.5f32, 0.5];
        Limiter::new().run(&mut mute, 0.0);
        assert_eq!(mute, [0.0, 0.0]);
    }

    #[test]
    fn formats_become_stereo() {
        let mono16: Vec<u8> = [1000i16, -1000].iter().flat_map(|s| s.to_le_bytes()).collect();
        let s = to_stereo(&mono16, 2, 1, Sample::I16, false, &downmix(1, 0));
        assert_eq!(s.len(), 4);
        assert!((s[0] - s[1]).abs() < 1e-6 && s[0] > 0.0 && s[2] < 0.0);
        let surround: Vec<u8> = (0..6).flat_map(|i| (i as f32 / 10.0).to_le_bytes()).collect();
        // 5.1: front left 0.0, right 0.1, centre 0.2, subwoofer 0.3, back 0.4 and 0.5.
        let s = to_stereo(&surround, 1, 6, Sample::F32, false, &downmix(6, 0x3F));
        let h = std::f32::consts::FRAC_1_SQRT_2;
        assert!((s[0] - 0.6 * h).abs() < 1e-6 && (s[1] - (0.1 + 0.7 * h)).abs() < 1e-6, "{s:?}");
        let stereo: Vec<u8> = [0.3f32, -0.7].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(to_stereo(&stereo, 1, 2, Sample::F32, false, &downmix(2, 0)), vec![0.3, -0.7]);
        // Whole numbers of 24 and 32 bits: a half up, a quarter down.
        let (half, quarter) = (1i32 << 30, -(1i32 << 29));
        let whole: Vec<u8> = [half, quarter].iter().flat_map(|v| v.to_le_bytes()).collect();
        let short: Vec<u8> = [half, quarter].iter().flat_map(|v| v.to_le_bytes()[1..].to_vec()).collect();
        assert_eq!(to_stereo(&whole, 1, 2, Sample::I32, false, &downmix(2, 0)), vec![0.5, -0.25]);
        assert_eq!(to_stereo(&short, 1, 2, Sample::I24, false, &downmix(2, 0)), vec![0.5, -0.25]);
    }

    /// After a quiet moment a packet counts as after a gap; one that just follows doesn't, even
    /// when its time is a few milliseconds off.
    #[test]
    fn gaps_in_the_sound_are_told_by_the_packets_times() {
        let mut ended = 0;
        let ms = 10_000;
        assert!(after_a_gap(&mut ended, 1_000 * ms, 480, 48_000), "the first one");
        for (heard, gap) in [(1_010, false), (1_022, false), (1_029, false), (1_300, true), (1_310, false)] {
            assert_eq!(after_a_gap(&mut ended, heard * ms, 480, 48_000), gap, "at {heard} ms");
        }
    }

    #[cfg(windows)]
    #[test]
    fn packet_times_are_read_on_the_counter() {
        let ms = Duration::from_millis;
        let age = since(counter() - 100_000).unwrap();
        assert!(age >= ms(10) && age < ms(900), "{age:?}");
        assert_eq!(since(counter() + 500_000), Some(Duration::ZERO));
        assert_eq!((since(0), since(counter() + 20_000_000), since(counter() - 20_000_000)), (None, None, None));
    }

    /// The PC slept for a minute: no minute of silence comes, for a recording or for replay.
    #[test]
    fn no_silence_for_the_sleep() {
        for mixed in [false, true] {
            let (tx, rx) = std::sync::mpsc::channel();
            let clock = Arc::new(RecClock::default());
            clock.begin();
            let mut t = Track { track: 0, clock: clock.clone(), written: 0, tx, wav: None, mixed };
            std::thread::sleep(Duration::from_millis(50));
            t.fill_silence(0);
            clock.sleep(Duration::from_secs(60));
            t.fill_silence(0);
            std::thread::sleep(Duration::from_millis(50));
            t.fill_silence(0);
            assert!((4_800..48_000).contains(&t.written), "{} frames", t.written);
            let sent: usize = rx.try_iter().map(|c| c.samples.len() / 2).sum();
            assert_eq!(sent as u64, if mixed { 0 } else { t.written });
        }
    }

    /// Records a moment of desktop sound and the default microphone; both tracks come out as
    /// long as the recording, silence or not.
    /// Uses the real microphone, so only when asked for (cargo test -- --ignored).
    #[test]
    #[ignore]
    fn tracks_stay_in_step() {
        let plan = AudioPlan { mic: Some(String::new()), desktop: true, ..Default::default() };
        let (tx, rx) = std::sync::mpsc::channel();
        let clock = Arc::new(RecClock::default());
        clock.begin();
        let rec = start(&plan, clock, tx, None);
        std::thread::sleep(Duration::from_millis(600));
        rec.finish();
        let mut frames = [0u64; 2];
        for c in rx.try_iter() {
            assert_eq!(c.start, frames[c.track], "track {} has a gap or overlap", c.track);
            frames[c.track] += c.samples.len() as u64 / 2;
        }
        eprintln!("frames per track: {frames:?}");
        for f in frames {
            assert!((25_000..40_000).contains(&f), "{f} frames for 0.6 s");
        }
    }
}

#[cfg(windows)]
pub(crate) mod output {
    //! The Windows audio device, for decoded sound. (See speaker.rs for when it's opened and closed.)
    use std::collections::VecDeque;
    use std::time::Duration;
    use windows_sys::Win32::Media::Audio::*;
    use windows_sys::Win32::Media::{MMTIME, TIME_BYTES};

    const SIZE: u32 = std::mem::size_of::<WAVEHDR>() as u32;
    struct Block {
        header: WAVEHDR,
        _samples: Vec<i16>,
    }

    /// Everything of the device stays on one thread.
    pub struct Device {
        device: HWAVEOUT,
        queue: VecDeque<Box<Block>>,
        format: (u32, u16),
        /// Samples given since it was last empty, for each channel.
        given: u64,
    }

    impl crate::speaker::Output for Device {
        fn open((rate, channels): (u32, u16)) -> Option<Self> {
            if !(1..=2).contains(&channels) || !(8000..=192000).contains(&rate) {
                return None;
            }
            let fmt = WAVEFORMATEX {
                wFormatTag: 1,
                nChannels: channels,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * u32::from(channels) * 2,
                nBlockAlign: channels * 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut device = std::ptr::null_mut();
            let ok = unsafe { waveOutOpen(&mut device, WAVE_MAPPER, &fmt, 0, 0, 0) } == 0;
            ok.then(|| Self {
                device,
                queue: VecDeque::new(),
                format: (rate, channels),
                given: 0,
            })
        }
        fn format(&self) -> (u32, u16) {
            self.format
        }
        /// Forget what is still to be heard. The device stays open.
        fn empty(&mut self) {
            unsafe {
                waveOutReset(self.device);
                waveOutRestart(self.device);
            }
            self.given = 0;
            self.reclaim();
        }
        fn left(&self) -> Option<Duration> {
            let mut at = MMTIME { wType: TIME_BYTES, ..Default::default() };
            let bytes = unsafe {
                if waveOutGetPosition(self.device, &mut at, std::mem::size_of::<MMTIME>() as u32) != 0 || at.wType != TIME_BYTES {
                    return None;
                }
                at.u.cb
            };
            // (Windows counts in 32 bits: seven hours without a jump.)
            let left = ((self.given * u64::from(self.format.1) * 2) as u32).wrapping_sub(bytes) as i32;
            Some(Duration::from_secs_f64(f64::from(left.max(0)) / (f64::from(self.format.0) * f64::from(self.format.1) * 2.)))
        }
        fn pause(&self, paused: bool) {
            unsafe {
                if paused {
                    waveOutPause(self.device);
                } else {
                    waveOutRestart(self.device);
                }
            }
        }
        fn write(&mut self, mut samples: Vec<i16>) -> bool {
            self.reclaim();
            if self.queue.len() >= 64 || samples.is_empty() {
                return true;
            }
            let header = WAVEHDR {
                lpData: samples.as_mut_ptr().cast(),
                dwBufferLength: (samples.len() * 2) as u32,
                ..Default::default()
            };
            let mut b = Box::new(Block {
                header,
                _samples: samples,
            });
            unsafe {
                if waveOutPrepareHeader(self.device, &raw mut b.header, SIZE) != 0 {
                    return false;
                }
                if waveOutWrite(self.device, &raw mut b.header, SIZE) != 0 {
                    waveOutUnprepareHeader(self.device, &raw mut b.header, SIZE);
                    return false;
                }
            }
            self.given += b._samples.len() as u64 / u64::from(self.format.1);
            self.queue.push_back(b);
            true
        }
    }
    impl Device {
        fn reclaim(&mut self) {
            while let Some(block) = self.queue.front_mut() {
                // The driver refuses unprepare until the buffer has been returned.
                if unsafe { waveOutUnprepareHeader(self.device, &raw mut block.header, SIZE) } != 0 {
                    break;
                }
                self.queue.pop_front();
            }
        }
    }
    impl Drop for Device {
        fn drop(&mut self) {
            unsafe {
                waveOutReset(self.device);
            }
            self.reclaim();
            // Even a faulty driver must never retain pointers to freed buffers.
            for b in self.queue.drain(..) {
                Box::leak(b);
            }
            unsafe {
                waveOutClose(self.device);
            }
        }
    }

    /// Paused and emptied, as at a jump, it plays what comes next. (Silence, on the real device.)
    #[test]
    fn goes_on_after_a_jump() {
        use crate::speaker::Output;
        let silence = |ms: usize| vec![0; 96 * ms];
        let Some(mut device) = Device::open((48_000, 2)) else { return };
        assert!(device.write(silence(5000)));
        assert!(device.left() > Some(Duration::from_secs(4)));
        device.pause(true);
        device.empty();
        assert!(device.queue.is_empty() && device.left() == Some(Duration::ZERO));
        assert!(device.write(silence(50)));
        for _ in 0..300 {
            std::thread::sleep(Duration::from_millis(10));
            device.reclaim();
            if device.queue.is_empty() {
                return;
            }
        }
        panic!("it stands still");
    }
}
