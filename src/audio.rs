//! Sound for recordings, with Windows' own audio system (WASAPI): the microphone and what the
//! computer plays (desktop sound, read back from the speakers' output), each kept as its own
//! track. Every source is turned into 48 kHz stereo 16-bit, the AAC encoder's input, and laid
//! on one timeline with the video: when a source sends nothing (no sound playing, a microphone
//! that's slow to start), silence fills the gap so the sound stays in step with the picture.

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
use crate::sound::{Chunk, RATE};
#[cfg(windows)]
use crate::sound::{Limiter, Resampler};
#[cfg(any(windows, test))]
use crate::sound::downmix;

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

    pub fn send(&mut self, mut samples: &[f32]) {
        if self.clock.ended() {
            // Only what is left up to the recording's end.
            samples = &samples[..samples.len().min(self.due().saturating_sub(self.written) as usize * 2)];
        }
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
    let no_file = |e| crate::faults::say(format!("The recording has no file of its own for {}: {e}", source.label()));
    let wav = wav.and_then(|p| Wav::create(&p).map_err(no_file).ok());
    let mut t = Track { track, clock, written: 0, tx, wav, mixed: false };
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

/// A plain .wav file (48 kHz stereo 24 bit) written as the sound comes in. Each second its head says how much
/// there is, so it plays up to there however Sharecrab ends.
struct Wav {
    file: std::io::BufWriter<std::fs::File>,
    bytes: u32,
    said: u32,
    _keeper: Option<crate::keeper::Keeper>,
}

impl Wav {
    fn create(p: &std::path::Path) -> std::io::Result<Wav> {
        use std::io::Write;
        let file = std::fs::File::create(p)?;
        let _keeper = crate::keeper::Keeper::of(p);
        let mut file = std::io::BufWriter::new(file);
        file.write_all(&header(0))?;
        Ok(Wav { file, bytes: 0, said: 0, _keeper })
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
        if self.bytes - self.said >= RATE * 6 {
            self.say();
        }
    }

    /// Writes how much there is into the head.
    fn say(&mut self) {
        use std::io::{Seek, SeekFrom, Write};
        self.said = self.bytes;
        let head = header(self.bytes);
        // (Each of these brings what is still in memory into the file first.)
        let _ = self.file.seek(SeekFrom::Start(0)).and_then(|_| self.file.write_all(&head)).and_then(|()| self.file.seek(SeekFrom::End(0)));
    }

    fn finish(mut self) {
        use std::io::Write;
        self.say();
        let _ = self.file.flush();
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

    /// A device that closes slowly, or still has sound, makes the sound no longer than the pictures.
    #[test]
    fn the_sound_ends_where_the_recording_does() {
        let clock = Arc::new(RecClock::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let mut track = Track { track: 0, clock: clock.clone(), written: 0, tx, wav: None, mixed: false };
        clock.begin();
        crate::replay::tests::until("some sound", || clock.elapsed() > Duration::from_millis(60));
        track.send(&[0.5; 960]);
        let end = clock.end();
        std::thread::sleep(Duration::from_millis(50));
        clock.set_paused(false);
        // The last sound from before the end is kept.
        track.send(&[0.5; 960]);
        track.send(&vec![0.5; 96_000]);
        track.fill_silence(0);
        drop(track);
        let heard: Vec<i16> = rx.iter().flat_map(|c| c.samples).collect();
        // (The end is rounded, so it can be one frame off.)
        assert!((heard.len() as i64 / 2 - end * i64::from(RATE) / 10_000_000).abs() < 2 && clock.ticks() == end);
        assert!(heard.iter().all(|v| *v != 0));
    }

    /// Cut off at any moment, a sound beside a recording has all but its last second.
    #[test]
    fn a_wav_that_was_cut_off_plays() {
        let path = std::env::temp_dir().join(format!("sharecrab-wav-{:x}.wav", crate::naming::random_u64()));
        let mut wav = Wav::create(&path).unwrap();
        (0..25).for_each(|_| wav.write(&[0.5; 9600]));
        std::mem::forget(wav);
        let left = std::fs::read(&path).unwrap();
        let says = u32::from_le_bytes(left[40..44].try_into().unwrap());
        assert_eq!((says, u32::from_le_bytes(left[4..8].try_into().unwrap())), (2 * RATE * 6, 36 + 2 * RATE * 6));
        assert!(left.len() - 44 >= says as usize && left[44..44 + says as usize].chunks(3).all(|s| s == [0, 0, 64]));
        std::fs::remove_file(path).unwrap();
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
