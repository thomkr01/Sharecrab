//! A recording from start to stop: where its file goes, and what comes after it. The pictures and
//! the sound are rec_native.rs.

#[cfg(windows)]
use crate::capture::PickedWindow;
use crate::capture::Rect;
use crate::faults::{self, Code};
use crate::gifrec::Kept;
use crate::hardware::{self, Hardware, Here};
use crate::history::{self, Item, Kind};
use crate::naming::{self, NameInfo};
use crate::replay::films::{sentence, Clips, Savers};
use crate::sys::awake::Awake;
use crate::tasks::{Event, Held, NotSaved, Shared};
use crate::unfinished::{self, About, Gif};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

pub struct Recording {
    native: crate::rec_native::NativeRec,
    target: PathBuf,
    /// What there is of it until it's done: a GIF only has its temporary files by then, and `target` can be the name
    /// of another one meanwhile.
    begun: PathBuf,
    /// The .wav file of each sound, when these were asked for.
    sounds: Vec<PathBuf>,
    gif: bool,
    size: (u32, u32),
    /// The size of what is recorded, which the exact copy keeps.
    whole: (u32, u32),
    /// Its exact copy, when one is made.
    exact: Option<PathBuf>,
    /// Stops by itself after this many seconds (0 = not).
    pub limit: u64,
    /// Why the drive takes no more (`watch_room`).
    full: Arc<OnceLock<&'static str>>,
    /// A fullscreen game is recorded.
    #[cfg(windows)]
    pub game: bool,
    /// `NameInfo::window`.
    window: String,
    /// For the next start, should this one not come to the end of the recording.
    /// Goes when nothing is left to do for the next start.
    note: Option<unfinished::Note>,
    /// The screen doesn't go dark in the middle of it.
    awake: Awake,
}

/// The drive with the temporary files takes no more of a GIF. (Only that file goes there, and it's removed at the end:
/// it may use more of the drive than what is kept.)
fn no_room_to_work() -> bool {
    crate::savefile::room(&crate::sys::files::working_folder()).is_some_and(|free| free < 20 << 20)
}

/// Looks every second if there's still room for a recording. (In a thread of its own: a drive in
/// the network can take its time.) Ends with the recording. `kept`: a GIF is written from this temporary file, and a
/// part of it is there already.
fn watch_room(target: &Path, kept: Option<Kept>) -> Arc<OnceLock<&'static str>> {
    let full = Arc::new(OnceLock::new());
    let (seen, target) = (Arc::downgrade(&full), target.to_path_buf());
    faults::spawn(Code::Record, move || {
        let Some(folder) = target.parent() else { return };
        // (As much is kept free in the file as on the drive.)
        let most = crate::sys::files::largest(folder).map_or(u64::MAX, |most| most - crate::savefile::LEAST_ROOM);
        while let Some(full) = seen.upgrade() {
            let later = kept.as_ref().map_or(0, |k| crate::gifrec::needs(k.stored.load(Ordering::Relaxed)).saturating_sub(k.written.load(Ordering::Relaxed)));
            let why = if crate::savefile::room(folder).is_some_and(|free| free < crate::savefile::LEAST_ROOM + later) {
                Some("the drive is almost full")
            } else if kept.is_some() && no_room_to_work() {
                Some("the drive with the temporary files is almost full")
            } else {
                target.metadata().is_ok_and(|m| m.len() > most).then_some("a file on this drive can't be larger than 4 GB")
            };
            if let Some(why) = why {
                let _ = full.set(why);
                return;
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
        self.full.get().is_some() || self.native.ended()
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
        self.awake.keep(!on);
        on
    }
}

/// Not a fault: the person closed it.
pub const GONE: &str = "The window was closed or minimised before the recording started.";

/// Not a fault: a GIF keeps its pictures there until it is written.
const NO_ROOM_TO_WORK: &str = "There's no room for a GIF recording. The drive with the temporary files is almost full.";

/// The reason as a sentence. The one that is no fault stays as it is: `no_start` knows it by its text.
fn not_started(why: String) -> String {
    if why == GONE { why } else { format!("Couldn't start recording: {why}") }
}

/// Say why it didn't start. An empty reason is said already.
pub fn no_start(shared: &Shared, why: String) {
    shared.send(Event::Recording(false));
    if why.is_empty() {
        return;
    }
    let folder = shared.settings().screenshots_root();
    if crate::savefile::nearly_full(&folder) {
        let says = format!("{} There's no room for a recording.", crate::savefile::is_full(&folder));
        shared.send(Event::NotSaved(Box::new(NotSaved { full: true, says, folder, held: Held::Nothing })));
    } else if why == GONE || why == NO_ROOM_TO_WORK {
        shared.send(Event::Failed(why));
    } else {
        faults::report(Code::RecordStart, why);
    }
}

/// `window`: record only this window; `region` is its frame.
/// `game`: a fullscreen game is on this whole monitor.
pub fn start(shared: &Arc<Shared>, region: Rect, gif: bool, game: bool, #[cfg(windows)] window: Option<PickedWindow>, info: NameInfo) -> Result<Recording, String> {
    // Else the screen would be recorded where the window was.
    #[cfg(windows)]
    let shown = || if window.is_none_or(|w| w.shown()) { Ok(()) } else { Err(GONE.to_string()) };
    #[cfg(windows)]
    shown()?;
    let s = shared.settings();
    if crate::savefile::nearly_full(&s.screenshots_root()) {
        return Err("There's no room for a recording.".into());
    }
    if gif && no_room_to_work() {
        return Err(NO_ROOM_TO_WORK.into());
    }
    // H.264 needs even sizes.
    let w = (region.w / 2 * 2).max(2);
    let h = (region.h / 2 * 2).max(2);
    let (style, whole) = (s.gif_style(), (w as u32, h as u32));
    let size = if gif { style.size(whole.0, whole.1) } else { whole };
    let info = NameInfo { width: size.0, height: size.1, ..info };
    let fps = if gif { s.gif_fps.max(1) } else { s.record_fps.max(1) };
    let ext = if gif { "gif" } else { crate::movie::RECORDED };
    let plan = crate::audio::AudioPlan::of(&s);
    // Lossless pictures of a game would be gigabytes a minute.
    let copied = s.exact_copy && !game;
    let copy_of = |target: &Path| target.with_extension("webp");
    let sounds_of = |target: &Path| if gif { Vec::new() } else { crate::audio::wav_paths(&plan, &target.with_extension("")) };
    let sound: Vec<&str> = plan.sources().iter().map(|x| x.label()).collect();
    // The camera first, so the recording starts with its picture; without one it goes on.
    let camera = crate::webcam::CamPlan::of(&s).and_then(|p| {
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
    // (Asked again: a camera can take seconds.)
    #[cfg(windows)]
    shown()?;
    #[cfg(target_os = "linux")]
    if crate::sys::film::window_gone() {
        return Err(GONE.into());
    }
    // (Now for the same reason: another file could get the name meanwhile. And an earlier recording whose
    // video is gone can have left its sounds.)
    let target = crate::tasks::new_path_with(&s, &info, false, ext, |target| sounds_of(target).into_iter().chain(copied.then(|| copy_of(target))).collect());
    let (exact, sounds) = (copied.then(|| copy_of(&target)), sounds_of(&target));
    let (mut kept, copys) = (Kept::new(), Kept::new());
    let half = gif.then(|| crate::savefile::half_name(&target));
    kept.gif = half.clone();
    let begun = if gif { kept.path.clone() } else { target.clone() };
    let window_name = info.window();
    let note = unfinished::note(&About {
        path: target.to_string_lossy().into_owned(),
        size,
        window: window_name.clone(),
        exact: copied,
        gif: gif.then(|| Gif { kept: kept.path.to_string_lossy().into_owned(), dither: style.dither, near: style.near, half: half.map(|half| half.to_string_lossy().into_owned()) }),
        copys: (copied && (!gif || size != whole)).then(|| if gif { &copys } else { &kept }.path.to_string_lossy().into_owned()),
        ..Default::default()
    });
    let start = |h265: bool| {
        let extras = crate::rec_native::Extras {
            camera: camera.clone(),
            #[cfg(windows)]
            hdr: s.hdr_mode,
            gif: style,
            exact: exact.clone(),
            highlight: s.record_highlight,
            #[cfg(windows)]
            window,
            h265,
            kept: kept.clone(),
            copys: copys.clone(),
        };
        crate::rec_native::start_with(region, fps, s.record_cursor, game, target.clone(), s.bitrate_for(w, h, fps), gif, plan.clone(), extras)
    };
    let wanted = !gif && s.video_codec == crate::settings::H265 && crate::settings::RECORDS.contains(&crate::settings::H265);
    let native = match start(wanted) {
        // H.264 is there on every PC, up to its largest size.
        Err(_) if wanted && !crate::mf::too_big_for_h264(w as u32, h as u32) => {
            crate::mf::H265.forget();
            start(false).inspect(|_| shared.send(Event::Failed("H.265 couldn't start here, so this recording is H.264.".into())))
        }
        started => started,
    }
    .map_err(|e| {
        // (Nothing was recorded.)
        let _ = gone(&begun);
        not_started(e)
    })?;
    let has = [(Hardware::Microphone, !gif), (Hardware::Camera, camera.is_some())];
    tell_swapped(&s, has.into_iter().filter(|h| h.1).map(|h| h.0).collect());
    if !gif {
        let with = if sound.is_empty() { String::new() } else { format!(", sound: {}", sound.join(" + ")) };
        shared.send(Event::Status(format!("Recording with {}{with}", native.encoder_name)));
    }
    let awake = Awake::new("A screen recording runs", None);
    awake.keep(true);
    Ok(Recording {
        awake,
        full: watch_room(&target, gif.then_some(kept)),
        exact,
        native,
        target,
        begun,
        sounds,
        gif,
        size,
        whole,
        limit: s.record_length_secs as u64,
        #[cfg(windows)]
        game,
        window: window_name,
        note,
    })
}

/// Says when another microphone or camera takes the place of the chosen one: once, until that is back.
/// `asked`: what this recording has of the two.
fn tell_swapped(s: &crate::settings::Settings, asked: Vec<Hardware>) {
    static TOLD: crate::locks::Mutex<Vec<(Hardware, String)>> = crate::locks::Mutex::new(Vec::new());
    let wanted = s.wants();
    // (The recording doesn't wait for the lists.)
    crate::working::spawn_as(Code::Background, move || {
        let named = |what, name: &Option<String>| asked.contains(&what) && name.as_ref().is_some_and(|n| !n.is_empty());
        let here = Here {
            microphones: named(Hardware::Microphone, &wanted.microphone).then(crate::audio::microphones),
            cameras: named(Hardware::Camera, &wanted.camera).then(crate::webcam::cameras),
            ..Default::default()
        };
        let says = hardware::swapped(&wanted, &here);
        let new = hardware::new_ones(&mut TOLD.lock().unwrap_or_else(|e| e.into_inner()), &asked, says);
        new.into_iter().for_each(crate::faults::say);
    });
}

/// However its end goes, the window learns that it's over.
struct Over(Arc<Shared>);

impl Drop for Over {
    fn drop(&mut self) {
        self.0.send(Event::Recording(false));
    }
}

/// Delete a new file. (A virus scanner or a sync program can have it for a moment.)
fn gone(file: &Path) -> std::io::Result<()> {
    crate::savefile::when_free(crate::savefile::LONG_WAIT, crate::os::files::used, || std::fs::remove_file(file))
}

/// Stop and throw the recording away.
pub fn abort(shared: Arc<Shared>, mut rec: Recording) -> std::thread::JoinHandle<()> {
    let over = Over(shared.clone());
    rec.note.iter_mut().for_each(unfinished::Note::thrown);
    rec.awake.keep(false);
    crate::working::spawn_as(Code::Record, move || {
        let _over = over;
        // (Named here, or it would go before this thread begins.)
        let _note = rec.note;
        // (It could have come to its end by itself just before.)
        let done = rec.native.discard(&rec.target);
        let mut left = [&rec.begun].into_iter().chain(&rec.sounds).chain(done.iter().filter(|f| **f != rec.begun)).filter_map(|f| {
            let why = gone(f).err().filter(|e| e.kind() != std::io::ErrorKind::NotFound)?;
            Some(format!("Couldn't delete {}: {why}", f.display()))
        });
        let left: Vec<String> = left.by_ref().collect();
        shared.send(if left.is_empty() { Event::Status("Recording thrown away.".into()) } else { Event::Failed(left.join("\n")) });
    })
}

/// Where recordings are from, in the history.
const FROM_SCREEN: &str = "Screen recording";

/// At a start: recordings that broke off are finished and go into the history. (Never uploaded or copied: the
/// person doesn't expect them any more.)
pub fn finish_broken_off(shared: &Shared) {
    unfinished::finish_all(|about, when| {
        let (lacks_copy, path) = (about.exact, PathBuf::from(&about.path));
        // (It could have come to its end, and only its note was left.)
        if !history::load().iter().any(|i| i.path == about.path) {
            let kind = if about.gif.is_some() { Kind::Gif } else { Kind::Video };
            let item = made(Path::new(&about.path), kind, FROM_SCREEN, about.size, about.window);
            let unix = when.duration_since(std::time::UNIX_EPOCH).map_or(item.unix, |t| t.as_secs());
            shared.send(Event::BrokeOff(Item { time: history::local_time_text(when), unix, ..item }));
        }
        // (Also when the recording itself was done: its copy takes longer.)
        if lacks_copy {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            faults::say(format!("The exact copy of {name} couldn't be made."));
        }
    });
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
        more: Default::default(),
    }
}

/// The recordings themselves go to the clipboard, ready to paste into a chat, an e-mail or a folder:
/// "Copy image to clipboard" means the recording here (there's no picture to copy), as does "Copy
/// file to clipboard".
fn copy_steps(s: &crate::settings::Settings, paths: &[&Path]) {
    let copied = !(s.copy_file || s.copy_image) || crate::tasks::copy_files(paths);
    let lines = || paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\n");
    if s.copy_file_path && !crate::tasks::copy_text(&lines()) || !copied {
        faults::told(Code::CopyText);
    }
}

/// Save what replay keeps, with what comes after a recording. But it's never uploaded by itself:
/// everything that was on the screen is in it.
pub fn save_replay(shared: Arc<Shared>, savers: Savers, info: NameInfo) -> std::thread::JoinHandle<()> {
    crate::working::spawn_as(Code::Replay, move || {
        let s = shared.settings();
        let info = NameInfo { at: Some(info.at.unwrap_or_else(naming::taken_now)), ..info };
        let to = crate::tasks::paths_together(&s, &info, &savers.sizes(), crate::movie::RECORDED);
        let folder = to.first().and_then(|p| p.parent()).map(Path::to_path_buf);
        let clips = savers.save(to);
        if let Some(other) = clips.saved.iter().map(|c| c.path.parent()).find(|f| *f != folder.as_deref()) {
            shared.send(Event::Failed(format!("The replay is in {} instead.", other.unwrap_or(Path::new("")).display())));
        }
        if !clips.saved.is_empty() {
            copy_steps(&s, &clips.saved.iter().map(|c| c.path.as_path()).collect::<Vec<_>>());
        }
        // One message for all: the one of the main screen's clip, which comes last and so stands first in the history.
        for (n, clip) in clips.saved.iter().enumerate().rev() {
            let item = made(&clip.path, Kind::Video, history::REPLAY, (clip.width, clip.height), info.window());
            shared.send(if n == 0 { Event::Captured(item, None) } else { Event::Added(item) });
        }
        tell_missing(&shared, &clips);
    })
}

/// Which screens have no clip, or an older one, and why.
fn tell_missing(shared: &Shared, clips: &Clips) {
    let full = clips.missing.iter().find(|(_, why)| why.starts_with(crate::replay::NO_ROOM));
    if let Some((_, why)) = full.or(clips.missing.first()).filter(|_| clips.saved.is_empty()) {
        return match full {
            Some(_) => faults::report_as(Code::Full, why, "no room for the replay"),
            None => faults::report(Code::Replay, why),
        };
    }
    let screen = |n: Option<usize>| n.map_or("A screen".into(), |n| format!("Screen {n}"));
    let missing = clips.missing.iter().map(|(n, why)| format!("{} is missing from the replay. {}", screen(*n), sentence(why)));
    let early = clips.early.iter().map(|n| format!("{} can't be seen now, so its video ends earlier.", screen(Some(*n))));
    let says = missing.chain(early).collect::<Vec<_>>().join(" ");
    if full.is_some() {
        faults::report_as(Code::Full, says, "no room for a part of the replay");
    } else if !says.is_empty() {
        crate::applog::line(&format!("Warning: {says}"));
        shared.send(Event::Failed(says));
    }
}

pub fn stop(shared: Arc<Shared>, rec: Recording) -> std::thread::JoinHandle<()> {
    let over = Over(shared.clone());
    // (Before the card about it comes up, which would be in the last picture.)
    rec.native.film_no_more();
    rec.awake.keep(false);
    crate::working::spawn_as(Code::Record, move || {
        // (Named here, or it would go before this thread begins.)
        let note = rec.note;
        // One channel per toast. A click can arrive before or after finalization.
        // Dropping the sender on any failure cancels the pending open.
        let ready = shared.settings().show_notification.then(|| crate::toast::recording(rec.gif));
        let exact_job = rec.native.exact_job();
        if rec.gif {
            shared.send(Event::Status("Making the GIF\u{2026}".into()));
        }
        // A full drive is the reason for whatever went wrong.
        let folder = rec.target.parent().is_some_and(crate::savefile::nearly_full).then(|| crate::tasks::chosen_folder(&rec.target, &shared.settings()));
        let no_room = |folder: &PathBuf, then: &str, held| Event::NotSaved(Box::new(NotSaved { full: true, folder: folder.clone(), says: format!("{} {then}", crate::savefile::is_full(folder)), held }));
        // The exact copy takes a little longer than the recording. Once it is there it's in the gallery too.
        // `ended`: the recording itself is there. (Else what was said of that is enough on a full drive, and a GIF
        // has no copy yet.)
        let copy = |ended: bool| {
            let job = exact_job.lock().ok().and_then(|mut j| j.take());
            rec.exact.as_ref().filter(|_| ended || job.is_some())?;
            // (Half a copy has another name, and goes by itself later.)
            let broke = |_| Err("it stopped unexpectedly".into());
            match job.map_or_else(|| Err("it couldn't start".into()), |job| job.join().unwrap_or_else(broke)) {
                Ok((path, missed)) => {
                    if missed > 0 {
                        shared.send(Event::Failed(format!("The exact copy is missing {missed} picture{} (the PC couldn't keep up); the others are exact.", crate::plaintext::s_of(missed as usize))));
                    }
                    let item = made(&path, Kind::Gif, "Screen recording (exact copy)", rec.whole, rec.window.clone());
                    let file = (path, Some(item.id));
                    shared.send(Event::Captured(item, None));
                    Some(file)
                }
                Err(e) => {
                    if ended || folder.is_none() {
                        faults::report(Code::RecordCopy, e);
                    }
                    None
                }
            }
        };
        // Nothing that can be played: "Discard" takes away what there is.
        let failed = |why: String, then: &str| match &folder {
            Some(folder) => {
                let files = [&rec.begun].into_iter().chain(&rec.sounds).map(|f| (f.clone(), None)).chain(copy(false)).collect();
                shared.send(no_room(folder, then, Held::Recording { files, rest: Box::new(|| {}) }));
            }
            None => faults::report_as(Code::Record, then, why),
        };
        // (What was recorded is told, before the exact copy is there.)
        let copy_after = |over: Over| {
            drop(over);
            if folder.is_none() {
                copy(false);
            }
        };
        let mut stopped = rec.full.get().map(|why| why.to_string());
        match rec.native.finish() {
            Ok(d) => {
                // (One cause for both is told once.)
                let silent = d.silent.filter(|why| d.cut.as_ref() != Some(why));
                stopped = stopped.or(d.cut);
                if d.dropped > d.frames / 10 && d.dropped > 5 {
                    shared.send(Event::Status(format!("{} frames were skipped because the encoder couldn't keep up; a lower frame rate or bitrate helps.", d.dropped)));
                }
                if let Some(why) = silent {
                    faults::report(Code::RecordSound, why);
                }
            }
            Err(e) if e == GONE => {
                // (The sounds have begun, and the exact copy only says that it has no picture either.)
                let _ = exact_job.lock().ok().and_then(|mut job| job.take()).map(|job| job.join());
                for file in [&rec.begun].into_iter().chain(&rec.sounds) {
                    let _ = gone(file);
                }
                shared.send(Event::Failed(e));
                return;
            }
            Err(e) => {
                // (No start can finish a video without a picture.)
                let note = note.filter(|_| rec.gif || !unfinished::is_nothing(&rec.begun));
                let there = rec.begun.metadata().is_ok_and(|m| m.len() > 0);
                failed(e, match (there, rec.gif) {
                    (true, true) if note.is_some() => "The GIF couldn't be finished now. The next start of Sharecrab tries it again.",
                    (_, false) if note.is_some() => "The recording couldn't be finished now. The next start of Sharecrab tries it again.",
                    (true, false) => "The recording couldn't be finished. What there is of it stays in the folder of the recordings.",
                    _ => "The recording couldn't be finished.",
                });
                // (Its drive can be gone for now. The next start finds out what there is to finish.)
                if !rec.gif {
                    note.map(unfinished::Note::stays);
                }
                return copy_after(over);
            }
        }
        let s = shared.settings();
        if !rec.target.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
            if rec.target.metadata().is_ok_and(|m| m.is_file() && m.len() == 0) {
                let _ = gone(&rec.target);
            }
            failed("no file, or an empty one".into(), "The recording couldn't be saved.");
            return copy_after(over);
        }
        // Nothing about this PC or the time in the file: the same video and sound, untouched.
        if rec.target.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
            if let Err(e) = crate::mp4meta::clean_file(&rec.target) {
                crate::applog::line(&format!("Recording's file details not cleared: {e}"));
            }
        }
        let item = made(&rec.target, if rec.gif { Kind::Gif } else { Kind::Video }, FROM_SCREEN, rec.size, rec.window.clone());
        if let Some(tx) = ready {
            let _ = tx.send(rec.target.clone());
        }
        // What comes after it. When there was no room for all of it, the window asks first.
        let rest = {
            let (shared, item, target) = (shared.clone(), item.clone(), rec.target.clone());
            move || {
                copy_steps(&s, &[&target]);
                if s.upload_image {
                    crate::tasks::upload_step(&shared, &crate::tasks::Steps::from(&s), item);
                }
            }
        };
        let mut files = vec![(rec.target.clone(), Some(item.id))];
        files.extend(rec.sounds.iter().map(|f| (f.clone(), None)));
        let ask = match (stopped, &folder) {
            (Some(_), Some(folder)) => Some((folder, rest)),
            (stopped, _) => {
                if let Some(why) = stopped {
                    faults::report(Code::cut_short(&why), why);
                }
                rest();
                None
            }
        };
        drop(over);
        shared.send(Event::Captured(item, None));
        files.extend(copy(true));
        // Asked when all of it is there, so "Discard" takes all of it away.
        if let Some((folder, rest)) = ask {
            shared.send(no_room(folder, "The recording stopped, and is saved up to there.", Held::Recording { files, rest: Box::new(rest) }));
        }
    })
}

/// Another GIF got the name while this one was recorded. Its note goes too, but only after its pictures.
#[test]
fn a_gif_that_is_thrown_away_takes_no_other_along() {
    let dir = std::env::temp_dir().join(format!("sharecrab-abort-{:x}", naming::random_u64()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("clip.gif");
    let (tx, _rx) = std::sync::mpsc::channel();
    let shared = Arc::new(Shared { settings: Default::default(), tx: crate::locks::Mutex::new(tx), wake: Default::default() });
    let area = Rect { x: 0, y: 0, w: 64, h: 64 };
    let kept = Kept::new();
    let begun = kept.path.clone();
    let notes = dir.join("notes");
    let gif = Some(Gif { kept: begun.to_string_lossy().into_owned(), dither: true, near: false, half: None });
    let note = unfinished::note_in(&notes, &About { path: target.to_string_lossy().into_owned(), gif, ..Default::default() }).ok();
    assert!(note.is_some());
    let extras = crate::rec_native::Extras { kept, ..Default::default() };
    let native = crate::rec_native::start_with(area, 10, false, false, target.clone(), 1000, true, Default::default(), extras).unwrap();
    std::fs::write(&target, b"the first GIF").unwrap();
    let rec = Recording {
        native,
        target: target.clone(),
        begun: begun.clone(),
        sounds: Vec::new(),
        gif: true,
        size: (64, 64),
        whole: (64, 64),
        exact: None,
        limit: 0,
        full: Default::default(),
        #[cfg(windows)]
        game: false,
        window: String::new(),
        note,
        awake: Awake::new("a test", None),
    };
    abort(shared, rec).join().unwrap();
    assert!(target.exists() && !begun.exists());
    assert_eq!(std::fs::read_dir(&notes).unwrap().count(), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A video whose end fails.
#[cfg(test)]
fn broken(target: &Path, sounds: Vec<PathBuf>, note: Option<unfinished::Note>) -> Recording {
    let mut native = crate::rec_native::NativeRec::default();
    native.encoder = Some(std::thread::spawn(|| Err("broken on purpose".into())));
    Recording {
        native,
        target: target.into(),
        begun: target.into(),
        sounds,
        gif: false,
        size: (64, 64),
        whole: (64, 64),
        exact: None,
        limit: 0,
        full: Default::default(),
        #[cfg(windows)]
        game: false,
        window: String::new(),
        note,
        awake: Awake::new("a test", None),
    }
}

/// A GIF, or the exact copy of a video, that came to its end by itself just before is thrown away too.
#[test]
fn one_that_ended_by_itself_is_thrown_away_too() {
    let dir = std::env::temp_dir().join(format!("sharecrab-thrown-{:x}", naming::random_u64()));
    std::fs::create_dir_all(&dir).unwrap();
    let (target, copy) = (dir.join("clip.gif"), dir.join("clip.webp"));
    for whole in [true, false] {
        std::fs::write(&target, b"a gif").unwrap();
        std::fs::write(&copy, b"a copy").unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let shared = Arc::new(Shared { settings: Default::default(), tx: crate::locks::Mutex::new(tx), wake: Default::default() });
        let mut rec = broken(&target, Vec::new(), None);
        (rec.gif, rec.begun) = (true, dir.join("pictures"));
        rec.native.encoder = Some(std::thread::spawn(move || if whole { Ok((5, Some("no room".into()), None)) } else { Err("its name was taken".into()) }));
        let made = copy.clone();
        *rec.native.exact_job().lock().unwrap() = Some(std::thread::spawn(move || Ok((made, 0))));
        abort(shared, rec).join().unwrap();
        // (Not another one that has the name.)
        assert_eq!((target.exists(), copy.exists()), (!whole, false));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A video whose end failed can be mended once its drive is back: its note stays, until the person throws the video
/// away. One without a picture can't, and goes at once.
#[test]
fn a_video_that_could_not_be_finished_keeps_its_note() {
    let dir = std::env::temp_dir().join(format!("sharecrab-broke-{:x}", naming::random_u64()));
    std::fs::create_dir_all(&dir).unwrap();
    let (target, notes) = (dir.join("clip.mp4"), dir.join("notes"));
    let (tx, _rx) = std::sync::mpsc::channel();
    let shared = Arc::new(Shared { settings: Default::default(), tx: crate::locks::Mutex::new(tx), wake: Default::default() });
    let left = || std::fs::read_dir(&notes).unwrap().count();
    let stopped = || {
        let note = unfinished::note_in(&notes, &About { path: target.to_string_lossy().into_owned(), ..Default::default() }).ok();
        assert!(note.is_some());
        stop(shared.clone(), broken(&target, Vec::new(), note)).join().unwrap();
        left()
    };
    let picture = crate::mp4file::Holds::Video { coded: b"avc1", config: Vec::new(), size: (64, 64) };
    drop(crate::mp4file::Mp4::live(std::fs::File::create(&target).unwrap(), vec![picture], crate::mp4file::PART).unwrap());
    assert!(target.metadata().unwrap().len() > 0);
    assert_eq!((stopped(), target.exists()), (0, false));
    std::fs::write(&target, b"half a video").unwrap();
    assert_eq!((stopped(), target.exists()), (1, true));
    unfinished::forget_in(&notes, &dir.join("other.mp4"));
    assert_eq!(left(), 1);
    unfinished::forget_in(&notes, &target);
    assert_eq!(left(), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Its window closed while the recording started: that is told as it is, and not as a fault.
#[test]
fn a_window_that_closed_during_the_start_is_no_fault() {
    let (tx, told) = std::sync::mpsc::channel();
    let shared = Shared { settings: Default::default(), tx: crate::locks::Mutex::new(tx), wake: Default::default() };
    no_start(&shared, not_started(GONE.into()));
    let told: Vec<_> = told.try_iter().filter_map(|e| if let Event::Failed(says) = e { Some(says) } else { None }).collect();
    assert_eq!(told, [GONE]);
}

/// Its window closed before there was a picture: that is said once, and nothing of it stays.
#[test]
fn a_window_that_closed_at_the_start_is_told_once() {
    let dir = std::env::temp_dir().join(format!("sharecrab-closed-{:x}", naming::random_u64()));
    std::fs::create_dir_all(&dir).unwrap();
    let (target, notes) = (dir.join("clip.mp4"), dir.join("notes"));
    let picture = crate::mp4file::Holds::Video { coded: b"avc1", config: Vec::new(), size: (64, 64) };
    drop(crate::mp4file::Mp4::live(std::fs::File::create(&target).unwrap(), vec![picture], crate::mp4file::PART).unwrap());
    let (tx, told) = std::sync::mpsc::channel();
    let shared = Arc::new(Shared { settings: Default::default(), tx: crate::locks::Mutex::new(tx), wake: Default::default() });
    let note = unfinished::note_in(&notes, &About { path: target.to_string_lossy().into_owned(), ..Default::default() }).ok();
    let sound = dir.join("clip (microphone).wav");
    std::fs::write(&sound, b"no sound yet").unwrap();
    let mut rec = broken(&target, vec![sound.clone()], note);
    rec.native.capture = Some(std::thread::spawn(|| true));
    let copy = rec.native.exact_job();
    *copy.lock().unwrap() = Some(std::thread::spawn(|| Err("nothing was recorded".into())));
    stop(shared, rec).join().unwrap();
    let told: Vec<_> = told.try_iter().filter_map(|e| if let Event::Failed(says) = e { Some(says) } else { None }).collect();
    assert_eq!(told, [GONE]);
    assert!(copy.lock().unwrap().is_none());
    assert_eq!((std::fs::read_dir(&notes).unwrap().count(), target.exists(), sound.exists()), (0, false, false));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// "Discard" after a full drive also takes the sounds that were saved as files of their own.
#[test]
fn discard_takes_the_sounds_of_a_recording_along() {
    let dir = std::env::temp_dir().join(format!("sharecrab-sounds-{:x}", naming::random_u64()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("drive is full"), b"").unwrap();
    let (target, sound) = (dir.join("clip.mp4"), dir.join("clip (microphone).wav"));
    std::fs::write(&target, b"half a video").unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let shared = Arc::new(Shared { settings: Default::default(), tx: crate::locks::Mutex::new(tx), wake: Default::default() });
    stop(shared, broken(&target, vec![sound.clone()], None)).join().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let files = rx.try_iter().find_map(|e| match e {
        Event::NotSaved(n) => match n.held { Held::Recording { files, .. } => Some(files), _ => None },
        _ => None,
    });
    assert_eq!(files.unwrap(), [(target, None), (sound, None)]);
}

/// The video's end fails, but its exact copy is whole: it is in the gallery, and "Discard" takes it along. One that isn't
/// this recording's stays.
#[test]
fn an_exact_copy_outlives_its_video() {
    let dir = std::env::temp_dir().join(format!("sharecrab-copy-{:x}", naming::random_u64()));
    std::fs::create_dir_all(&dir).unwrap();
    let (target, copy) = (dir.join("clip.mp4"), dir.join("clip.webp"));
    std::fs::write(&copy, b"a copy").unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let shared = Arc::new(Shared { settings: Default::default(), tx: crate::locks::Mutex::new(tx), wake: Default::default() });
    let at = copy.clone();
    let ends = |missed: Result<u64, String>| {
        let (at, job) = (at.clone(), move |at: PathBuf| missed.map(|m| (at, m)));
        let mut rec = broken(&target, Vec::new(), None);
        rec.exact = Some(copy.clone());
        *rec.native.exact_job().lock().unwrap() = Some(std::thread::spawn(move || job(at)));
        stop(shared.clone(), rec).join().unwrap();
        let (mut shown, mut discards) = (false, false);
        for e in rx.try_iter() {
            match e {
                Event::Captured(i, _) => shown |= Path::new(&i.path) == copy,
                Event::NotSaved(n) => discards |= matches!(&n.held, Held::Recording { files, .. } if files.iter().any(|(f, id)| *f == copy && id.is_some())),
                _ => {}
            }
        }
        (shown, discards)
    };
    assert_eq!(ends(Ok(0)), (true, false));
    std::fs::write(dir.join("drive is full"), b"").unwrap();
    assert_eq!(ends(Ok(0)), (true, true));
    assert_eq!(ends(Err("no room".into())), (false, false));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A virus scanner that has the new file for a moment doesn't keep it from being thrown away.
#[cfg(windows)]
#[test]
fn a_recording_that_another_program_reads_is_thrown_away_too() {
    use std::os::windows::fs::OpenOptionsExt;
    let target = std::env::temp_dir().join(format!("sharecrab-read-{:x}.mp4", naming::random_u64()));
    std::fs::write(&target, b"a video").unwrap();
    let (tx, _rx) = std::sync::mpsc::channel();
    let shared = Arc::new(Shared { settings: Default::default(), tx: crate::locks::Mutex::new(tx), wake: Default::default() });
    let other = std::fs::OpenOptions::new().read(true).share_mode(0).open(&target).unwrap();
    let reads = crate::savefile::tests::let_go_later(other);
    abort(shared, broken(&target, Vec::new(), None)).join().unwrap();
    reads.join().unwrap();
    assert!(!target.exists());
}
