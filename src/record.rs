//! A recording from start to stop: where its file goes, and what comes after it. The pictures and
//! the sound are rec_native.rs.

use crate::capture::{PickedWindow, Rect};
use crate::history::{self, Item, Kind};
use crate::naming::{self, NameInfo};
use crate::tasks::{Event, Held, NotSaved, Shared};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct Recording {
    native: crate::rec_native::NativeRec,
    target: PathBuf,
    gif: bool,
    size: (u32, u32),
    /// Its exact copy, when one is made.
    exact: Option<PathBuf>,
    /// Stops by itself after this many seconds (0 = not).
    pub limit: u64,
    /// The drive is almost full (`watch_room`).
    full: Arc<AtomicBool>,
    /// A fullscreen game is recorded.
    pub game: bool,
    /// `NameInfo::window`.
    window: String,
}

/// Looks every second if there's still room for a recording. (In a thread of its own: a drive in
/// the network can take its time.) Ends with the recording.
fn watch_room(target: &Path) -> Arc<AtomicBool> {
    let full = Arc::new(AtomicBool::new(false));
    let (seen, folder) = (Arc::downgrade(&full), target.parent().map(Path::to_path_buf));
    std::thread::spawn(move || {
        while let Some(full) = seen.upgrade() {
            if folder.as_deref().is_some_and(crate::tasks::nearly_full) {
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
    pub fn ended(&self) -> bool {
        self.full.load(Ordering::SeqCst) || self.native.ended()
    }

    /// Recorded time so far, pauses left out.
    pub fn elapsed(&self) -> std::time::Duration {
        self.native.clock.elapsed()
    }

    /// A microphone is heard now, also during a pause.
    pub fn microphone(&self) -> bool {
        crate::audio::microphone_open()
    }

    pub fn paused(&self) -> bool {
        self.native.clock.paused()
    }

    /// Pause or go on; the new state.
    pub fn toggle_pause(&self) -> bool {
        let on = !self.paused();
        self.native.clock.set_paused(on);
        on
    }
}

/// Put a finished recording on the clipboard as a file (pasted as the video itself).
pub fn copy_recording(path: &Path) -> bool {
    arboard::Clipboard::new().and_then(|mut cb| cb.set().file_list(&[path])).is_ok()
}

/// Where ffmpeg is (the converter uses it for AV1 when the graphics card can't make it): the setting, next to this program, or on PATH.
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
    let ext = if gif { "gif" } else { "mp4" };
    let target = crate::tasks::new_path(&s, &info, false, ext);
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
    let start = |h265: bool| {
        let extras = crate::rec_native::Extras { camera: camera.clone(), hdr: s.hdr_mode, gif_dither: s.gif_dither != "none", exact: exact.clone(), highlight: s.record_highlight, window, h265 };
        crate::rec_native::start_with(region, fps, s.record_cursor, game, target.clone(), s.bitrate_for(w, h, fps), gif, plan.clone(), extras)
    };
    let wanted = !gif && s.video_codec == crate::settings::H265;
    let native = match start(wanted) {
        // H.264 is there on every PC, up to its largest size.
        Err(_) if wanted && !crate::rec_native::mf::too_big_for_h264(w as u32, h as u32) => start(false).inspect(|_| shared.send(Event::Failed("H.265 couldn't start here, so this recording is H.264.".into()))),
        started => started,
    }
    .map_err(|e| format!("Couldn't start recording: {e}"))?;
    if !gif {
        let with = if sound.is_empty() { String::new() } else { format!(", sound: {}", sound.join(" + ")) };
        shared.send(Event::Status(format!("Recording with {}{with}", native.encoder_name)));
    }
    Ok(Recording { full: watch_room(&target), exact, native, target, gif, size: (w as u32, h as u32), limit: s.record_length_secs as u64, game, window: info.window() })
}

/// Record a whole monitor that a fullscreen game is on, without any picker.
pub fn start_game(shared: &Arc<Shared>, monitor: Rect, gif: bool, info: NameInfo) -> Result<Recording, String> {
    start_with(shared, monitor, gif, true, None, info)
}

/// Stop and throw the recording away.
pub fn abort(shared: Arc<Shared>, rec: Recording) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        rec.native.discard();
        let _ = std::fs::remove_file(&rec.target);
        for f in crate::audio::wav_paths(&shared.settings().audio_plan(), &rec.target.with_extension("")) {
            let _ = std::fs::remove_file(f);
        }
        shared.send(Event::Recording(false));
        shared.send(Event::Status("Recording thrown away.".into()));
    })
}

/// A finished recording for the history.
fn made(path: &Path, kind: Kind, source: &str, (width, height): (u32, u32), window: String) -> Item {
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
        window,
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
                shared.send(Event::Captured(made(&saved.path, Kind::Video, REPLAY, (saved.width, saved.height), info.window())));
            }
            Err(e) => shared.send(Event::Failed(e)),
        }
    })
}

pub fn stop(shared: Arc<Shared>, rec: Recording) -> std::thread::JoinHandle<()> {
    crate::tasks::spawn(move || {
        // One channel per toast. A click can arrive before or after finalization.
        // Dropping the sender on any failure cancels the pending open.
        #[cfg(windows)]
        let ready = shared.settings().show_notification.then(|| crate::toast::recording(rec.gif));
        let exact_job = rec.native.exact_job();
        if rec.gif {
            shared.send(Event::Status("Making the GIF\u{2026}".into()));
        }
        // A full drive is the reason for whatever went wrong.
        let folder = rec.target.parent().is_some_and(crate::tasks::nearly_full).then(|| crate::tasks::chosen_folder(&rec.target, &shared.settings()));
        let no_room = |folder: &PathBuf, then: &str, held| Event::NotSaved(Box::new(NotSaved { full: true, folder: folder.clone(), says: format!("{} {then}", crate::tasks::is_full(folder)), held }));
        // Nothing that can be played: "Discard" takes away what there is.
        let failed = |says: String, then: &str| {
            shared.send(match &folder {
                Some(folder) => no_room(folder, then, Held::Recording { files: vec![(rec.target.clone(), None)], rest: Box::new(|| {}) }),
                None => Event::Failed(says),
            })
        };
        let mut stopped = rec.full.load(Ordering::SeqCst).then(|| "the drive is almost full".to_string());
        match rec.native.finish() {
            Ok(crate::rec_native::Done { cut: Some(why), .. }) => {
                stopped.get_or_insert(why);
            }
            Ok(d) if d.dropped > d.frames / 10 && d.dropped > 5 => shared.send(Event::Status(format!(
                "{} frames were skipped because the encoder couldn't keep up; a lower frame rate or bitrate helps.",
                d.dropped
            ))),
            Ok(_) => {}
            Err(e) => {
                failed(format!("The recording couldn't be finished: {e}"), "The recording couldn't be finished.");
                shared.send(Event::Recording(false));
                return;
            }
        }
        let s = shared.settings();
        if !rec.target.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
            failed("The recording couldn't be saved.".into(), "The recording couldn't be saved.");
            shared.send(Event::Recording(false));
            return;
        }
        // Nothing about this PC or the time in the file: the same video and sound, untouched.
        if rec.target.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
            if let Err(e) = crate::mp4meta::clean_file(&rec.target) {
                crate::applog::line(&format!("Recording's file details not cleared: {e}"));
            }
        }
        let item = made(&rec.target, if rec.gif { Kind::Gif } else { Kind::Video }, "Screen recording", rec.size, rec.window.clone());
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
        let job = exact_job.lock().ok().and_then(|mut j| j.take());
        if let (Some(job), Some(path)) = (job, rec.exact) {
            match job.join().unwrap_or_else(|_| Err("it stopped unexpectedly".into())) {
                Ok(missed) => {
                    if missed > 0 {
                        shared.send(Event::Status(format!("The exact copy is missing {missed} pictures (the PC couldn't keep up); the others are exact.")));
                    }
                    let item = made(&path, Kind::Gif, "Screen recording (exact copy)", clip, rec.window);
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
