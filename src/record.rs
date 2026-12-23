//! Screen recording through an ffmpeg the person already has (not bundled, to stay small).

use crate::capture::{PickedWindow, Rect};
use crate::history::{self, Item, Kind};
use crate::naming::{self, NameInfo};
use crate::tasks::{Event, Held, NotSaved, Shared};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct Recording {
    /// ffmpeg, when it does the recording.
    child: Option<Child>,
    /// Our own recorder (the default).
    native: Option<crate::rec_native::NativeRec>,
    temp: PathBuf,
    target: PathBuf,
    gif: bool,
    size: (u32, u32),
    started: std::time::Instant,
    /// Its exact copy, when one is made.
    exact: Option<PathBuf>,
    /// Stops by itself after this many seconds (0 = not).
    pub limit: u64,
    /// The drive is almost full (`watch_room`).
    full: Arc<AtomicBool>,
    /// A fullscreen game is recorded.
    pub game: bool,
    /// ffmpeg records a microphone.
    mic: bool,
}

/// Looks every second if there's still room for a recording. (In a thread of its own: a drive in
/// the network can take its time.) Ends with the recording.
fn watch_room(target: &Path, temp: &Path) -> Arc<AtomicBool> {
    let full = Arc::new(AtomicBool::new(false));
    let (seen, files) = (Arc::downgrade(&full), [target.to_path_buf(), temp.to_path_buf()]);
    std::thread::spawn(move || {
        while let Some(full) = seen.upgrade() {
            if files.iter().filter_map(|f| f.parent()).any(crate::tasks::nearly_full) {
                return full.store(true, Ordering::SeqCst);
            }
            drop(full);
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    });
    full
}

impl Recording {
    /// The encoder has stopped by itself, or there's no room for more.
    pub fn ended(&mut self) -> bool {
        self.full.load(Ordering::SeqCst) || self.native.as_ref().is_some_and(|n| n.ended()) || self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))))
    }

    /// Recorded time so far, pauses left out.
    pub fn elapsed(&self) -> std::time::Duration {
        match &self.native {
            Some(n) => n.clock.elapsed(),
            None => self.started.elapsed(),
        }
    }

    /// A microphone is heard now, also during a pause. (ffmpeg opens it itself: as it was asked to.)
    pub fn microphone(&self) -> bool {
        if self.native.is_some() { crate::audio::microphone_open() } else { self.mic }
    }

    /// The built-in recorder can pause; ffmpeg can't.
    pub fn can_pause(&self) -> bool {
        self.native.is_some()
    }

    pub fn paused(&self) -> bool {
        self.native.as_ref().is_some_and(|n| n.clock.paused())
    }

    /// Pause or go on; the new state, or None when this recording can't.
    pub fn toggle_pause(&self) -> Option<bool> {
        let n = self.native.as_ref()?;
        let on = !n.clock.paused();
        n.clock.set_paused(on);
        Some(on)
    }
}

/// Put a finished recording on the clipboard as a file (pasted as the video itself).
pub fn copy_recording(path: &Path) -> bool {
    arboard::Clipboard::new().and_then(|mut cb| cb.set().file_list(&[path])).is_ok()
}

fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

/// Where ffmpeg is: the setting, next to this program, or on PATH.
pub fn find_ffmpeg(setting: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    if !setting.trim().is_empty() {
        let p = PathBuf::from(setting.trim());
        return p.is_file().then_some(p);
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        let p = dir.join(exe);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        if let Some(p) = std::env::split_paths(&path).map(|d| d.join(exe)).find(|p| p.is_file()) {
            return Some(p);
        }
    }
    // An ffmpeg that's already on this PC: ShareX's own copy (no second download needed),
    // or one installed with winget.
    let mut places: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(v) = std::env::var_os(var) {
            places.push(PathBuf::from(v).join("ShareX").join(exe));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        places.push(local.join("Programs").join("ShareX").join(exe));
        places.push(local.join("Microsoft").join("WinGet").join("Links").join(exe));
    }
    places.into_iter().find(|p| p.is_file())
}

const PRESETS: [&str; 10] =
    ["ultrafast", "superfast", "veryfast", "faster", "fast", "medium", "slow", "slower", "veryslow", "placebo"];

fn preset_name(p: &str) -> &'static str {
    PRESETS.iter().copied().find(|x| *x == p.trim()).unwrap_or("ultrafast")
}

pub fn presets() -> &'static [&'static str] {
    &PRESETS
}

/// GIF palette options, in the original's enum order (FFmpegPaletteGenStatsMode / FFmpegPaletteUseDither).
pub const GIF_STATS_MODES: [&str; 3] = ["full", "diff", "single"];
pub const GIF_DITHERS: [&str; 9] =
    ["none", "bayer", "heckbert", "floyd_steinberg", "sierra2", "sierra2_4a", "sierra3", "burkes", "atkinson"];

/// Video encoders (FFmpegVideoCodec minus the image formats), with a plain description.
pub const VIDEO_CODECS: [(&str, &str); 9] = [
    ("libx264", "H.264 (works everywhere)"),
    ("libx265", "H.265 (smaller files)"),
    ("libvpx-vp9", "VP9 (WebM)"),
    ("h264_nvenc", "H.264 on NVIDIA graphics"),
    ("hevc_nvenc", "H.265 on NVIDIA graphics"),
    ("h264_amf", "H.264 on AMD graphics"),
    ("hevc_amf", "H.265 on AMD graphics"),
    ("h264_qsv", "H.264 on Intel graphics"),
    ("hevc_qsv", "H.265 on Intel graphics"),
];

pub fn codec_label(codec: &str) -> &'static str {
    VIDEO_CODECS.iter().find(|(c, _)| *c == codec).map(|(_, l)| *l).unwrap_or("H.264 (works everywhere)")
}

/// True when the codec uses CRF and a speed preset (software x264/x265).
pub fn codec_uses_crf(codec: &str) -> bool {
    matches!(codec, "libx264" | "libx265")
}

/// ShareX's GIF filter, for the comparison's test.
pub fn gif_filter_pub(stats: &str, dither: &str, bayer_scale: u32) -> String {
    gif_filter(stats, dither, bayer_scale)
}

/// Adapted from ShareX (ScreenRecorder, its GIF filter), changed for Rust.
fn gif_filter(stats: &str, dither: &str, bayer_scale: u32) -> String {
    let stats = GIF_STATS_MODES.iter().find(|m| **m == stats).copied().unwrap_or("full");
    let dither = GIF_DITHERS.iter().find(|d| **d == dither).copied().unwrap_or("sierra2_4a");
    format!(
        "palettegen=stats_mode={stats}[palette],[0:v][palette]paletteuse=dither={dither}:bayer_scale={}:new=1",
        bayer_scale.min(5)
    )
}

/// Encoder arguments and file extension for a final video (the GIF path always records H.264 first).
pub(crate) fn video_args(s: &crate::settings::Settings, gif: bool) -> (Vec<String>, &'static str) {
    let crf = s.record_crf.min(51).to_string();
    let rate = format!("{}k", s.record_bitrate_kbps.max(100));
    let mut a: Vec<String> = Vec::new();
    let mut push = |xs: &[&str]| a.extend(xs.iter().map(|x| x.to_string()));
    if gif {
        // Lossless-enough intermediate for the palette step.
        push(&["-c:v", "libx264", "-preset", "ultrafast", "-crf", "15", "-pix_fmt", "yuv420p"]);
        return (a, "mp4");
    }
    let codec = VIDEO_CODECS.iter().map(|(c, _)| *c).find(|c| *c == s.video_codec).unwrap_or("libx264");
    match codec {
        "libx264" | "libx265" => {
            push(&["-c:v", codec, "-preset", preset_name(&s.record_preset)]);
            if s.record_use_bitrate {
                push(&["-b:v", &rate]);
            } else {
                push(&["-crf", &crf]);
            }
            if codec == "libx265" {
                push(&["-tag:v", "hvc1"]);
            }
            push(&["-pix_fmt", "yuv420p", "-movflags", "+faststart"]);
            (a, "mp4")
        }
        "libvpx-vp9" => {
            push(&["-c:v", "libvpx-vp9", "-deadline", "realtime", "-b:v", &rate, "-pix_fmt", "yuv420p"]);
            (a, "webm")
        }
        hw => {
            push(&["-c:v", hw, "-b:v", &rate, "-pix_fmt", "yuv420p"]);
            if hw.starts_with("hevc") {
                push(&["-tag:v", "hvc1"]);
            }
            push(&["-movflags", "+faststart"]);
            (a, "mp4")
        }
    }
}

/// `window`: record only this window; `region` is its frame.
pub fn start(shared: &Arc<Shared>, region: Rect, gif: bool, window: Option<PickedWindow>, info: NameInfo) -> Result<Recording, String> {
    // Else the screen would be recorded where the window was.
    if window.is_some_and(|w| !w.shown()) {
        return Err("The window was closed or minimised before the recording started.".into());
    }
    start_with(shared, region, gif, false, window, info)
}

fn start_with(shared: &Arc<Shared>, region: Rect, gif: bool, game: bool, window: Option<PickedWindow>, info: NameInfo) -> Result<Recording, String> {
    let s = shared.settings();
    if crate::tasks::nearly_full(&s.screenshots_root()) {
        return Err("There's no room for a recording.".into());
    }
    // H.264 needs even sizes.
    let w = (region.w / 2 * 2).max(2);
    let h = (region.h / 2 * 2).max(2);
    let info = NameInfo { width: w as u32, height: h as u32, ..info };
    let fps = if gif { s.gif_fps.max(1) } else { s.record_fps.max(1) };
    let found = find_ffmpeg(&s.ffmpeg_path);
    // Our own recorder does H.264 video with sound (desktop and microphone) and GIFs. ffmpeg is
    // used when it's chosen, or for what only it does here: other video formats.
    let needs_ffmpeg = !s.recorder_native || (!gif && s.video_codec != "libx264");
    if !needs_ffmpeg || found.is_none() {
        let ext = if gif { "gif" } else { "mp4" };
        let target = crate::tasks::new_path(&s, &info, false, ext);
        // GIFs are written directly, no video in between.
        let temp = target.clone();
        let plan = s.audio_plan();
        let sound: Vec<&str> = plan.sources().iter().map(|x| x.label()).collect();
        // The camera first, so the recording starts with its picture; without one it goes on.
        let camera = s.cam_plan().and_then(|p| {
            let cam = crate::webcam::Camera::start(p, crate::rec_native::recorded_area(region));
            match cam {
                Ok(c) => {
                    for _ in 0..40 {
                        if c.seq() > 0 {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    Some(Arc::new(c))
                }
                Err(e) => {
                    shared.send(Event::Failed(format!("Recording without the webcam: {e}.")));
                    None
                }
            }
        });
        // Lossless pictures of a game would be gigabytes a minute.
        let exact = (s.exact_copy && !game).then(|| target.with_extension("webp")).filter(|p| !p.exists());
        let extras = crate::rec_native::Extras { camera, hdr: s.hdr_mode, gif_dither: s.gif_dither != "none", exact: exact.clone(), highlight: s.record_highlight, window, h265: false };
        match crate::rec_native::start_with(region, fps, s.record_cursor, game, temp.clone(), s.bitrate_for(w, h, fps), gif, plan, extras) {
            Ok(n) => {
                if needs_ffmpeg {
                    shared.send(Event::Status("No ffmpeg found: recording with the built-in recorder (H.264).".into()));
                } else if !gif {
                    let with = if sound.is_empty() { String::new() } else { format!(", sound: {}", sound.join(" + ")) };
                    shared.send(Event::Status(format!("Recording with {}{with}", n.encoder_name)));
                }
                return Ok(Recording { full: watch_room(&target, &temp), exact, child: None, native: Some(n), temp, target, gif, size: (w as u32, h as u32), started: std::time::Instant::now(), limit: s.record_length_secs as u64, game, mic: false });
            }
            Err(e) if found.is_none() => return Err(format!("Couldn't start recording: {e}")),
            Err(_) => {} // try ffmpeg instead
        }
    }
    let ffmpeg = found.ok_or("Screen recording needs ffmpeg for these settings.")?;
    if window.is_some() {
        shared.send(Event::Status("ffmpeg records this part of the screen, also what is behind the window or in front of it.".into()));
    }
    let (enc_args, video_ext) = video_args(&s, gif);
    let ext = if gif { "gif" } else { video_ext };
    let target = crate::tasks::new_path(&s, &info, false, ext);
    let temp = if gif {
        std::env::temp_dir().join(format!("sharecrab-{}.mp4", naming::random_u64()))
    } else {
        target.clone()
    };
    let mouse = if s.record_cursor { "1" } else { "0" };
    // A microphone, when one is chosen (videos only; GIFs have no sound). The original's AAC
    // bitrate default is 128 kbps (FFmpegOptions AAC_Bitrate / Opus_Bitrate).
    // ffmpeg needs the microphone's name: Windows' default is the first one Windows lists.
    let mic = match s.record_mic.trim() {
        m if m == crate::settings::DEFAULT_MIC => crate::audio::microphones().into_iter().next().unwrap_or_default(),
        m => m.to_string(),
    };
    let (audio_in, audio_enc): (Vec<String>, Vec<String>) = if gif || mic.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        let codec = if video_ext == "webm" { "libopus" } else { "aac" };
        (
            vec!["-f".into(), "dshow".into(), "-i".into(), format!("audio={mic}")],
            {
                let mut a: Vec<String> = vec!["-c:a".into(), codec.into(), "-b:a".into(), "192k".into()];
                if s.mic_volume != 100 {
                    a.extend(["-filter:a".to_string(), format!("volume={:.2}", s.mic_volume as f32 / 100.0)]);
                }
                a
            },
        )
    };
    let spawn = |input: Vec<String>| -> Result<Child, String> {
        let mut cmd = Command::new(&ffmpeg);
        cmd.args(["-y", "-hide_banner", "-loglevel", "error"])
            .args(&input)
            .args(&audio_in)
            // By default: libx264, preset ultrafast, CRF 28.
            .args(&enc_args)
            .args(&audio_enc)
            .arg(&temp)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        no_window(&mut cmd).spawn().map_err(|e| format!("Couldn't start ffmpeg: {e}"))
    };
    let gdi: Vec<String> = [
        "-f", "gdigrab", "-framerate", &fps.to_string(), "-draw_mouse", mouse,
        "-offset_x", &region.x.to_string(), "-offset_y", &region.y.to_string(),
        "-video_size", &format!("{w}x{h}"), "-i", "desktop",
    ]
    .iter()
    .map(|x| x.to_string())
    .collect();
    // Games: grab through the graphics driver (ddagrab, as the original offers), which sees
    // fullscreen games that GDI shows black. Older ffmpeg builds lack it: then use GDI.
    let dda = game.then(|| crate::gamecap::ddagrab_output(region)).flatten().map(|idx| {
        vec![
            "-f".to_string(),
            "lavfi".into(),
            "-i".into(),
            format!("ddagrab=output_idx={idx}:framerate={fps}:draw_mouse={mouse}"),
            "-vf".into(),
            "hwdownload,format=bgra".into(),
        ]
    });
    let child = match dda {
        Some(input) => {
            let mut child = spawn(input)?;
            std::thread::sleep(std::time::Duration::from_millis(1200));
            if matches!(child.try_wait(), Ok(Some(_))) {
                spawn(gdi)?
            } else {
                child
            }
        }
        None => spawn(gdi)?,
    };
    Ok(Recording { full: watch_room(&target, &temp), exact: None, child: Some(child), native: None, temp, target, gif, size: (w as u32, h as u32), started: std::time::Instant::now(), limit: s.record_length_secs as u64, game, mic: !audio_in.is_empty() })
}

/// Record a whole monitor that a fullscreen game is on, without any picker.
pub fn start_game(shared: &Arc<Shared>, monitor: Rect, gif: bool, info: NameInfo) -> Result<Recording, String> {
    start_with(shared, monitor, gif, true, None, info)
}

/// Stop and throw the recording away.
pub fn abort(shared: Arc<Shared>, mut rec: Recording) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        if let Some(n) = rec.native.take() {
            n.discard();
        }
        if let Some(child) = rec.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(&rec.temp);
        for f in crate::audio::wav_paths(&shared.settings().audio_plan(), &rec.target.with_extension("")) {
            let _ = std::fs::remove_file(f);
        }
        shared.send(Event::Recording(false));
        shared.send(Event::Status("Recording thrown away.".into()));
    })
}

/// A finished recording for the history.
fn made(path: &Path, kind: Kind, source: &str, (width, height): (u32, u32)) -> Item {
    Item {
        id: history::new_id(),
        kind,
        path: path.to_string_lossy().into_owned(),
        time: naming::now().text(),
        unix: naming::unix_time(),
        url: String::new(),
        uploads: Vec::new(),
        source: source.into(),
        width,
        height,
        bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
    }
}

/// The recording itself goes to the clipboard, ready to paste into a chat, an e-mail or a folder:
/// "Copy image to clipboard" means the recording here (there's no picture to copy), as does "Copy
/// file to clipboard".
fn copy_steps(s: &crate::settings::Settings, path: &Path) {
    if s.copy_file || s.copy_image {
        copy_recording(path);
    }
    if s.copy_file_path {
        crate::tasks::copy_text(&path.to_string_lossy());
    }
}

/// `Item::source` of a saved replay.
#[cfg(windows)]
pub const REPLAY: &str = "Replay";

/// Save what replay keeps, with what comes after a recording. But it's never uploaded by itself:
/// everything that was on the screen is in it.
#[cfg(windows)]
pub fn save_replay(shared: Arc<Shared>, saver: crate::replay::Saver, mut info: NameInfo) -> std::thread::JoinHandle<()> {
    crate::tasks::spawn(move || {
        let s = shared.settings();
        (info.width, info.height) = saver.size().unwrap_or_default();
        let to = crate::tasks::new_path(&s, &info, false, "mp4");
        match saver.save(&to) {
            Ok(saved) => {
                if saved.path.parent() != to.parent() {
                    shared.send(Event::Failed(format!("The replay is in {} instead.", saved.path.parent().unwrap_or(&saved.path).display())));
                }
                copy_steps(&s, &saved.path);
                shared.send(Event::Captured(made(&saved.path, Kind::Video, REPLAY, (saved.width, saved.height))));
            }
            Err(e) => shared.send(Event::Failed(e)),
        }
    })
}

pub fn stop(shared: Arc<Shared>, mut rec: Recording) -> std::thread::JoinHandle<()> {
    crate::tasks::spawn(move || {
        // One channel per toast. A click can arrive before or after finalization.
        // Dropping the sender on any failure cancels the pending open.
        #[cfg(windows)]
        let ready = shared.settings().show_notification.then(|| crate::toast::recording(rec.gif));
        let was_native = rec.native.is_some();
        let exact_job = rec.native.as_ref().map(|n| n.exact_job());
        if was_native && rec.gif {
            shared.send(Event::Status("Making the GIF\u{2026}".into()));
        }
        // A full drive is the reason for whatever went wrong.
        let folder = [&rec.target, &rec.temp].into_iter().find(|f| f.parent().is_some_and(crate::tasks::nearly_full)).map(|f| crate::tasks::chosen_folder(f, &shared.settings()));
        let no_room = |folder: &PathBuf, then: &str, held| Event::NotSaved(Box::new(NotSaved { full: true, folder: folder.clone(), says: format!("{} {then}", crate::tasks::is_full(folder)), held }));
        // Nothing that can be played: "Discard" takes away what there is.
        let failed = |says: String, then: &str, files: &[&Path]| {
            shared.send(match &folder {
                Some(folder) => no_room(folder, then, Held::Recording { files: files.iter().map(|f| (f.to_path_buf(), None)).collect(), rest: Box::new(|| {}) }),
                None => Event::Failed(says),
            })
        };
        let mut stopped = rec.full.load(Ordering::SeqCst).then(|| "the drive is almost full".to_string());
        if let Some(n) = rec.native.take() {
            match n.finish() {
                Ok(crate::rec_native::Done { cut: Some(why), .. }) => {
                    stopped.get_or_insert(why);
                }
                Ok(d) if d.dropped > d.frames / 10 && d.dropped > 5 => shared.send(Event::Status(format!(
                    "{} frames were skipped because the encoder couldn't keep up; a lower frame rate or bitrate helps.",
                    d.dropped
                ))),
                Ok(_) => {}
                Err(e) => {
                    failed(format!("The recording couldn't be finished: {e}"), "The recording couldn't be finished.", &[&rec.target]);
                    shared.send(Event::Recording(false));
                    return;
                }
            }
        }
        if let Some(child) = rec.child.as_mut() {
            if let Some(stdin) = child.stdin.as_mut() {
                let _ = stdin.write_all(b"q");
                let _ = stdin.flush();
            }
            if !child.wait().is_ok_and(|status| status.success()) {
                let part = if std::fs::metadata(&rec.temp).is_ok_and(|m| m.len() > 0) { format!(" What it wrote is in {}.", rec.temp.display()) } else { String::new() };
                failed(format!("The recording encoder failed.{part}"), &format!("The recording couldn't be finished.{part}"), &[&rec.temp]);
                shared.send(Event::Recording(false));
                return;
            }
        }
        let s = shared.settings();
        if rec.gif && !was_native {
            shared.send(Event::Status("Making the GIF…".into()));
            // (A file that moved here can have its name by now, and the folder can be gone.)
            rec.target = crate::tasks::still_free(std::mem::take(&mut rec.target));
            let converted = find_ffmpeg(&s.ffmpeg_path).is_some_and(|ffmpeg| {
                // The original's GIF conversion filter; defaults stats_mode=full,
                // dither=sierra2_4a (GIFDither 5), bayer_scale=2, new=1.
                let filter = gif_filter(&s.gif_stats_mode, &s.gif_dither, s.gif_bayer_scale);
                let filter = filter.as_str();
                let mut cmd = Command::new(ffmpeg);
                cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
                    .arg(&rec.temp)
                    .args(["-lavfi", filter])
                    .arg(&rec.target)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                no_window(&mut cmd).status().is_ok_and(|status| status.success())
            });
            if !converted {
                let kept = format!("Source kept at {}", rec.temp.display());
                failed(format!("GIF conversion failed. {kept}"), &format!("The GIF couldn't be made. {kept}"), &[&rec.temp, &rec.target]);
                shared.send(Event::Recording(false));
                return;
            }
            let _ = std::fs::remove_file(&rec.temp);
        }
        if !rec.target.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
            failed("The recording couldn't be saved.".into(), "The recording couldn't be saved.", &[&rec.target]);
            shared.send(Event::Recording(false));
            return;
        }
        // Nothing about this PC or the time in the file: the same video and sound, untouched.
        if rec.target.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
            if let Err(e) = crate::mp4meta::clean_file(&rec.target) {
                crate::applog::line(&format!("Recording's file details not cleared: {e}"));
            }
        }
        let item = made(&rec.target, if rec.gif { Kind::Gif } else { Kind::Video }, "Screen recording", rec.size);
        #[cfg(windows)]
        if let Some(tx) = ready {
            let _ = tx.send(rec.target.clone());
        }
        // What comes after it. When there was no room for all of it, the window asks first.
        let rest = {
            let (shared, item, target) = (shared.clone(), item.clone(), rec.target.clone());
            move || {
                copy_steps(&s, &target);
                if s.upload_image {
                    crate::tasks::upload_step(&shared, &crate::tasks::Steps::from(&s), item);
                }
            }
        };
        let mut files = vec![(rec.target.clone(), Some(item.id))];
        let ask = match (stopped, &folder) {
            (Some(_), Some(folder)) => Some((folder, rest)),
            (stopped, _) => {
                if let Some(why) = stopped {
                    shared.send(Event::Failed(format!("The recording stopped early: {why}. It's saved up to there.")));
                }
                rest();
                None
            }
        };
        shared.send(Event::Recording(false));
        let clip = (item.width, item.height);
        shared.send(Event::Captured(item));
        // The exact copy takes a little longer; the recording itself is ready already.
        let job = exact_job.and_then(|j| j.lock().ok().and_then(|mut j| j.take()));
        if let (Some(job), Some(path)) = (job, rec.exact) {
            match job.join().unwrap_or_else(|_| Err("it stopped unexpectedly".into())) {
                Ok(missed) => {
                    if missed > 0 {
                        shared.send(Event::Status(format!("The exact copy is missing {missed} pictures (the PC couldn't keep up); the others are exact.")));
                    }
                    let item = made(&path, Kind::Gif, "Screen recording (exact copy)", clip);
                    files.push((path, Some(item.id)));
                    shared.send(Event::Captured(item));
                }
                Err(e) => shared.send(Event::Status(format!("No exact copy of this recording: {e}."))),
            }
        }
        // Asked when all of it is there, so "Discard" takes all of it away.
        if let Some((folder, rest)) = ask {
            shared.send(no_room(folder, "The recording stopped, and is saved up to there.", Held::Recording { files, rest: Box::new(rest) }));
        }
    })
}
