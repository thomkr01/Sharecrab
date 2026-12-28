//! A video or GIF that plays: its decoder, its clock, its sound and the picture that is shown.

use super::files::is_gif;
use super::near::Near;
use super::queue::{queue, Giver, Taker};
use super::shown::Shown;
use crate::colours::LIMIT;
use crate::cutlist::Levels;
use crate::faults::{self, Code};
use crate::frames::{Follower, STAYS};
use crate::icons::{Fitted, Room};
use crate::imgtools::gif;
use crate::playback::{Audio, Output, View};
use crate::shrink::Shrink;
use crate::speaker::Speaker;
use crate::sys::card::{is_gone, Card};
use crate::timeline::Scrub;
use gpui::{RenderImage, Window};
use image::{AnimationDecoder, Frame, ImageDecoder};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// `Output` with its pictures ready to be drawn.
enum Part {
    Picture(Shown),
    Sound(Audio),
    SilentTrack,
    Progress,
}

/// The graphics card that draws the window: the pictures of large video stay on it.
pub(super) fn card(window: &Window) -> Option<Card> {
    crate::sys::card::of(window)
}

type Message = Result<(f64, Part), String>;

/// What the decoder makes, ready to be drawn. On a thread of its own, so the next picture is decoded
/// meanwhile.
fn prepare(made: Receiver<Result<(f64, Output), String>>, ready: Giver<Message>, solid: bool, room: &Room, slow: &AtomicBool) {
    let mut tool = Shrink::new(solid);
    let mut before = f64::MIN;
    loop {
        let Ok(next) = made.recv() else { return };
        let message = match next {
            Err(e) => Err(e),
            Ok((pts, output)) => {
                let part = match output {
                    Output::Picture { width, height, bgra, whole } => {
                        let Some(pixels) = image::RgbaImage::from_raw(width, height, bgra) else { continue };
                        let full = crate::icons::frames_to_show(vec![Frame::new(pixels)]);
                        Part::Picture(Shown::Memory(if slow.load(Relaxed) { Fitted::plain(full) } else { Fitted::by(&mut tool, full, room) }, whole))
                    }
                    #[cfg(windows)]
                    Output::Card(p) => Part::Picture(Shown::Card(p)),
                    Output::Sound(a) => Part::Sound(a),
                    Output::SilentTrack => Part::SilentTrack,
                    Output::Progress => Part::Progress,
                };
                Ok((pts, part))
            }
        };
        // (How far it is on the way to its place is only worth telling when somebody looks: the decoder doesn't
        // wait for that.)
        let gone = match message {
            Ok((_, Part::Progress)) => !ready.offer(message),
            // (A GIF has no sound to hold up.)
            Ok((_, Part::Picture(_))) if !solid => !ready.picture(message, f64::MAX),
            Ok((pts, Part::Picture(_))) => !ready.picture(message, pts - std::mem::replace(&mut before, pts)),
            _ => !ready.give(message),
        };
        if gone {
            return;
        }
    }
}

// A screen recording can represent gigabytes of uncompressed GIF frames.
// Only keep the current frame and a short queue, even for looping files.
/// `most`: how many bytes one picture of a GIF that plays may take.
fn stream_gif(path: &Path, most: u64, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
    let picture = |mut pixels: image::RgbaImage| {
        let (width, height) = pixels.dimensions();
        crate::cores::swap_red_blue(&mut pixels);
        Output::Picture { width, height, bgra: pixels.into_raw(), whole: (width, height) }
    };
    // (Another kind of picture that only has the name of a GIF. And one too large to play: its first picture is
    // shown, as in the editor.)
    let is_gif = crate::picturefiles::inside(path) == Some(image::ImageFormat::Gif);
    if !is_gif || gif(path)?.total_bytes() > most {
        emit(0., picture(crate::picturefiles::still(path)?));
        let moves = is_gif && crate::picturefiles::moves(path);
        return if moves { Err("This GIF is too large to play here: this is its first picture".into()) } else { Ok(()) };
    }
    let mut pts = 0.;
    let mut loops = 0u32;
    loop {
        let decoder = gif(path)?;
        let repeat = decoder.loop_count();
        let mut count = 0;
        for frame in decoder.into_frames() {
            let frame = frame.map_err(|e| e.to_string())?;
            let stays = crate::pace::stays(&frame);
            if !emit(pts, picture(frame.into_buffer())) {
                return Ok(());
            }
            pts += stays.as_secs_f64();
            count += 1;
        }
        if count == 0 {
            return Err("Empty GIF".into());
        }
        loops += 1;
        if count == 1 || matches!(repeat,image::metadata::LoopCount::Finite(n) if loops >= n.get())
        {
            return Ok(());
        }
    }
}

/// One place that is played from, for the thread that decodes and the one that shows it.
#[derive(Default)]
struct Run {
    /// Something came: it isn't still looking for its place.
    came: AtomicBool,
    /// Nobody waits for more of it.
    over: AtomicBool,
}

/// What is made from one place on.
struct Made {
    rx: Taker<Message>,
    run: Arc<Run>,
}

impl Made {
    fn nothing() -> Made {
        Made { rx: queue(0).1, run: Default::default() }
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        self.run.over.store(true, Relaxed);
    }
}

/// Play from here, and give what's decoded to this.
struct Go {
    at: f64,
    to: SyncSender<Result<(f64, Output), String>>,
    run: Arc<Run>,
}

impl Go {
    fn give(&self, pts: f64, data: Output) -> bool {
        let wanted = !self.run.over.load(Relaxed) && self.to.send(Ok((pts, data))).is_ok();
        self.run.came.fetch_or(wanted, Relaxed);
        wanted
    }
}

/// From `at` on: the order for the thread that decodes, and what will come of it.
fn from_here(at: f64, view: &View, solid: bool, slow: &Arc<AtomicBool>) -> (Go, Made) {
    // Backpressure caps the number of full-size decoded frames.
    let (to, made) = sync_channel(1);
    // (Pictures on the graphics card are there at once, and take its memory.)
    let (ready, rx) = queue(if view.card.is_some() { 3 } else { 5 });
    let (room, slow, run) = (view.room.clone(), slow.clone(), Arc::new(Run::default()));
    faults::spawn(Code::Action, move || prepare(made, ready, solid, &room, &slow));
    (Go { at, to, run: run.clone() }, Made { rx, run })
}

/// The thread that decodes a video.
struct Source {
    made: Made,
    /// Where it's told to go on from another place. None: it's gone, or can't do that.
    go: Option<Sender<Go>>,
    /// What it plays for.
    view: View,
    /// Where the video's first thing is, known before that comes.
    begins: Arc<std::sync::OnceLock<f64>>,
}

impl Source {
    fn open(path: &Path, at: f64, view: &View, slow: &Arc<AtomicBool>) -> Source {
        let gif = is_gif(path);
        let (first, made) = from_here(at, view, !gif, slow);
        let begins = Arc::new(std::sync::OnceLock::new());
        let (found, wanted, source) = (begins.clone(), view.clone(), path.to_owned());
        let (go, orders) = channel();
        faults::spawn(Code::Action, move || {
            if let Some(at) = crate::matroska::begins(&source) {
                let _ = found.set(at);
            }
            let (mut next, mut kept) = (Some(first), None);
            while let Some(now) = next.take() {
                let play = || if gif {
                    stream_gif(&source, LIMIT / 8, |pts, data| now.give(pts, data))
                } else {
                    crate::playback::play_on(&wanted, &source, now.at, &mut kept, |pts, data| now.give(pts, data))
                };
                let result = faults::caught(Code::Action, play).unwrap_or_else(|| Err(faults::says(Code::Action)));
                if let Err(e) = result {
                    let _ = now.to.send(Err(e));
                }
                drop(now);
                if gif {
                    break;
                }
                next = match orders.recv_timeout(STAYS) {
                    Ok(order) => Some(order),
                    Err(RecvTimeoutError::Disconnected) => None,
                    // (The video ran out: its decoder isn't kept for longer.)
                    Err(RecvTimeoutError::Timeout) => {
                        kept = None;
                        crate::os::pc::give_memory_back();
                        orders.recv().ok()
                    }
                };
            }
            drop(kept);
            crate::os::pc::give_memory_back();
        });
        Source { made, go: Some(go).filter(|_| !gif), view: view.clone(), begins }
    }

    /// Go on from `at`, with the decoder that's open. False: another one has to do it, as this one can't, or
    /// still looks for the place before (that can take long in a file without an index).
    fn goes(&mut self, at: f64, view: &View, slow: &Arc<AtomicBool>) -> bool {
        let Some(go) = self.go.as_ref().filter(|_| self.made.run.came.load(Relaxed) && self.view.plays_as(view)) else { return false };
        let (order, made) = from_here(at, view, true, slow);
        self.view.is_at(at);
        // (What was on its way is dropped: it stops waiting for room.)
        self.made = made;
        go.send(order).is_ok()
    }

    /// Let go of the decoder.
    fn end(&mut self) {
        (self.made, self.go) = (Made::nothing(), None);
        // (Its view holds the graphics card, too.)
        self.view.card = None;
    }
}

/// The last time of a video that still has a picture, a little before its end.
pub(super) fn last_time(length: f64) -> f64 {
    (length - 0.05).max(0.)
}

/// So many seconds before its time, sound goes to the speaker.
const EARLY: f64 = 0.12;
/// A picture that is due so soon is shown. (The clock starts with a picture of the screen, so the video's often
/// come at the same time as one: a hair too late would be the whole time of a picture.)
const SOON: f64 = 0.002;
/// Times are rounded: a picture this near to a time counts as on it.
pub(super) const SAME: f64 = 0.001;
/// Reading on to a picture this far ahead is quicker than a jump. (Each on the way is made ready to be drawn,
/// which a jump leaves out.)
const AHEAD: f64 = 0.1;
/// While it plays it's drawn at least this often: its time line goes on where a picture stays for long. (Longer than
/// a picture of most videos, or each would be drawn twice. After a gap of 0.1 s the window is taken for hidden, see `looks`.)
const REST: f64 = 0.05;
/// In place of the first picture until it's there.
pub(super) const LOADING: &str = "Loading…";
/// After the last one.
pub(super) const FINISHED: &str = "Finished";
/// Beside the time of a video whose sound can't be heard.
const NO_SOUND: &str = "No audio output";

pub(super) struct Video {
    pub(super) path: PathBuf,
    source: Source,
    /// What came from there and isn't due yet.
    pending: VecDeque<Message>,
    pub(super) frame: Option<Shown>,
    /// Those shown before it.
    old: Vec<Arc<RenderImage>>,
    /// The time of that picture.
    at: f64,
    pub(super) view: View,
    /// The window was hidden, and nothing is decoded until it's back.
    resting: bool,
    /// The window's size when a larger picture was asked for: once is enough, it can fail.
    tried: (u32, u32),
    /// It fell behind: its pictures are drawn as they are from now on, which is less work.
    slow: Arc<AtomicBool>,
    /// So many pictures in a row were shown too late.
    late: u32,
    /// When it was last looked at, and whether that had taken long.
    looked: (Instant, bool),
    speaker: Option<Speaker>,
    /// Rate and channels of its sound, once known.
    sound: Option<(u32, u16)>,
    /// How long the video is, once that's been looked up.
    pub(super) length: Arc<std::sync::OnceLock<f64>>,
    started: Option<Instant>,
    offset: f64,
    pub(super) paused: bool,
    /// Paused after a jump: its first picture is still to come.
    pub(super) waiting: bool,
    /// That picture is read on for from the one shown: the last one that came on the way.
    onward: bool,
    /// The time of the last picture that came.
    read: f64,
    /// The last step went back, with how long a picture mostly stays.
    back: Option<f64>,
    /// Those around the one shown, for steps.
    near: Near<Shown>,
    passed: Option<(Shown, f64)>,
    /// Its decoder is gone: playing on opens another.
    pub(super) closed: bool,
    /// Just opened: none of its sound has been played.
    opens: bool,
    pub(super) muted: bool,
    pub(super) ended: bool,
    /// How many pictures were shown since it was opened here.
    pub(super) pictures: usize,
    pub(super) status: String,
    /// Reads the pictures while the time line is dragged.
    follow: Option<Follower>,
}

impl Video {
    pub(super) fn open(path: PathBuf, offset: f64, room: &Room, slow: Arc<AtomicBool>, card: Option<Card>) -> Self {
        Self::open_at(path, offset, room, slow, card, None)
    }

    fn open_at(path: PathBuf, offset: f64, room: &Room, slow: Arc<AtomicBool>, card: Option<Card>, levels: Option<Levels>) -> Self {
        let mut view = View::new(card.filter(|_| !is_gif(&path)), room.clone());
        view.levels = levels;
        let source = Source::open(&path, offset, &view, &slow);
        Self::with(path, offset, view, slow, source)
    }

    fn with(path: PathBuf, offset: f64, view: View, slow: Arc<AtomicBool>, source: Source) -> Self {
        Self {
            path,
            source,
            pending: VecDeque::new(),
            frame: None,
            old: Vec::new(),
            at: offset,
            view,
            resting: false,
            tried: (0, 0),
            slow,
            late: 0,
            looked: (Instant::now(), false),
            speaker: None,
            sound: None,
            length: Arc::default(),
            started: None,
            offset,
            paused: false,
            waiting: false,
            onward: false,
            read: offset,
            back: None,
            near: Near::default(),
            passed: None,
            closed: false,
            opens: true,
            follow: None,
            muted: false,
            ended: false,
            pictures: 0,
            status: LOADING.into(),
        }
    }
    /// Paused, or at its end.
    pub(super) fn stands_still(&self) -> bool {
        self.paused || self.ended
    }
    /// Its pictures go on: it isn't waited for either.
    pub(super) fn plays(&self) -> bool {
        self.started.is_some() && !self.stands_still()
    }
    pub(super) fn time(&self) -> f64 {
        self.offset + self.started.map_or(0., |at| at.elapsed().as_secs_f64())
    }
    /// Go to `time` and play from there, or show only its picture. What's shown stays until then.
    pub(super) fn seek(&mut self, time: f64, play: bool) {
        let mut next = if self.source.goes(time, &self.view, &self.slow) {
            let view = self.view.clone();
            let gone = Source { made: Made::nothing(), go: None, view: view.clone(), begins: Default::default() };
            Self::with(self.path.clone(), time, view, self.slow.clone(), std::mem::replace(&mut self.source, gone))
        } else {
            Self::open_at(self.path.clone(), time, &self.view.room, self.slow.clone(), self.view.card.clone(), self.view.levels.clone())
        };
        (next.frame, next.old) = (self.frame.take(), std::mem::take(&mut self.old));
        next.muted = self.muted;
        (next.speaker, next.sound, next.opens) = (self.speaker.take(), self.sound, self.opens);
        if let Some(speaker) = &next.speaker {
            speaker.empty();
        }
        next.length = self.length.clone();
        (next.paused, next.waiting) = (!play, !play);
        *self = next;
    }
    /// It stands still: show the picture at `time`, where a picture mostly stays for `each`. Those near the one
    /// shown are here already, or are the next ones to be decoded.
    pub(super) fn step(&mut self, time: f64, each: f64) {
        let back = (time < self.at - SAME).then_some(each);
        if !self.paused || self.ended || self.closed || self.waiting || self.pictures == 0 {
            self.seek(time, false);
        } else if let Some((at, picture)) = self.near.at(time) {
            self.picture(picture, at);
            self.offset = time;
        } else {
            // (While earlier ones come, one of those is meant.)
            let comes = match self.near.fills() {
                Some(from) => back.is_some() && time >= from,
                None => time >= self.read && time - self.read <= AHEAD,
            };
            if comes {
                (self.offset, self.waiting, self.onward) = (time, true, true);
            } else {
                self.seek(time, false);
            }
        }
        self.back = back;
        self.look_back();
    }
    /// After a step back the ones before it are decoded, for the next steps. (The first step comes sooner without
    /// them.)
    fn look_back(&mut self) {
        let Some(each) = self.back.filter(|_| self.paused && !self.ended && !self.closed && !self.waiting) else { return };
        if let (true, Some(shown)) = (self.near.is_empty(), &self.frame) {
            self.near.put(self.at, shown.drawn(), self.at, false);
        }
        if let Some(from) = self.near.before(self.offset, each) {
            if self.source.goes(from, &self.view, &self.slow) {
                self.pending.clear();
                self.near.come(from);
            }
        }
    }
    /// Pictures around the one shown are being decoded, for the next steps.
    fn fills(&self) -> bool {
        self.paused && !self.waiting && self.near.fills().is_some()
    }
    /// What came for that is kept. (Its sound isn't heard: playing on starts at its own place.)
    fn fill(&mut self) {
        self.look_back();
        while self.fills() && self.near.has_room(self.at) {
            match self.pending.pop_front().map_or_else(|| self.source.made.rx.try_recv(), Ok) {
                Ok(Ok((pts, Part::Picture(p)))) => {
                    self.near.put(pts, p.drawn(), self.at, false);
                    self.read = pts;
                }
                Ok(Ok(_)) => {}
                Err(TryRecvError::Empty) => return,
                // (A step to where it fails says so.)
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                    self.near.stop();
                    self.back = None;
                }
            }
        }
    }
    /// Its time line is pressed at `to`: it stands still while that's held. `on`: it plays on from there when it had ended.
    pub(super) fn hold(&mut self, to: f64, on: bool) -> Scrub {
        let play = if self.ended { on } else { !self.paused };
        if !self.ended && !self.paused {
            self.play_pause();
        }
        Scrub::new(to, play)
    }
    /// The held time line moves. A decoder that stays open shows where it goes; a GIF jumps.
    pub(super) fn drag(&mut self) {
        if self.follow.is_none() && !is_gif(&self.path) {
            self.follow = Some(Follower::start(self.path.clone(), &self.view.room));
            // (The player's own picture of an earlier place mustn't come after these, and letting
            // go opens it anew.)
            self.waiting = false;
            self.close();
        }
    }
    /// Show where the held time line is.
    pub(super) fn follow(&mut self, scrub: &mut Scrub, window: &mut Window) {
        let gone = self.follow.as_ref().map(Follower::gone);
        match (&self.follow, gone) {
            (Some(follow), Some(false)) => {
                if let Some(to) = scrub.next(false) {
                    follow.want(to);
                }
                let made = follow.newest();
                if follow.waits() {
                    window.request_animation_frame();
                }
                if follow.gone() {
                    scrub.again();
                    window.request_animation_frame();
                }
                if let Some(made) = made {
                    self.still(made, window);
                }
            }
            _ => {
                if let Some(to) = scrub.next(self.waiting) {
                    self.seek(to, false);
                    window.request_animation_frame();
                }
            }
        }
    }
    /// A picture read while the time line is held.
    fn still(&mut self, made: crate::frames::Picture, window: &mut Window) {
        let Some(pixels) = image::RgbaImage::from_raw(made.width, made.height, made.bgra) else { return };
        let full = crate::icons::frames_to_show(vec![Frame::new(pixels)]);
        self.picture(Shown::Memory(Fitted::plain(full), made.whole), made.time);
        self.clear(window);
        self.status.clear();
    }
    /// The time line is let go.
    pub(super) fn release(&mut self, scrub: Scrub) {
        // (After a drag the player still stands where it was.)
        let jump = if self.follow.take().is_some() { Some((scrub.at(), scrub.plays())) } else { scrub.let_go() };
        if let Some((to, play)) = jump {
            self.seek(to, play);
        }
    }
    /// The editor closed: play as it is in the file. A time line that's still held is let go, as nothing else would.
    pub(super) fn edited_no_more(&mut self, held: Option<Scrub>) {
        self.view.levels = None;
        if let Some(scrub) = held {
            self.release(scrub);
        }
        self.again();
    }
    /// Make the picture shown anew, and go on as it was. A video that ended stays at its end.
    pub(super) fn again(&mut self) {
        let playing = !self.stands_still();
        let end = self.length.get().map_or(f64::MAX, |&l| last_time(l));
        let at = if playing || self.waiting { self.time().min(end) } else { self.at };
        let (paused, ended, status) = (self.paused, self.ended, std::mem::take(&mut self.status));
        self.seek(at, playing);
        if ended {
            (self.paused, self.ended, self.status) = (paused, true, status);
        }
    }
    /// Windows' decoder plays it on the graphics card, and holds a lot of memory.
    pub(super) fn large(&self) -> bool {
        !is_gif(&self.path) && self.frame.as_ref().is_some_and(|f| f.size().0 * f.size().1 > crate::playback::LARGE)
    }
    /// The picture that stays was made for a smaller window.
    fn wants_larger(&self) -> bool {
        self.tried != self.view.room.get() && self.frame.as_ref().is_some_and(|f| f.too_small(&self.view.room))
    }
    /// Its window is hidden: nothing here keeps the graphics card in use any more.
    pub(super) fn rest(&mut self) {
        self.close();
        (self.view.card, self.resting) = (None, true);
    }
    /// Let go of the decoder: a large video's takes hundreds of megabytes. What's shown stays.
    pub(super) fn close(&mut self) {
        // (The decoder's thread gives back what is free when it ends: these go first.)
        (self.pending, self.near, self.closed) = (VecDeque::new(), Near::default(), true);
        self.source.end();
        if let Some(speaker) = &self.speaker {
            speaker.empty();
            self.keep_awake();
        }
    }
    /// Have the sound device ready for this sound. False: it isn't yet.
    fn wake(&mut self, audio: &crate::playback::Audio) -> bool {
        self.sound = Some((audio.rate, audio.channels));
        self.muted || self.speaker.get_or_insert_with(Speaker::new).wake(audio.rate, audio.channels)
    }
    /// It stands still, but somebody is here: the sound is ready when they press Play.
    pub(super) fn keep_awake(&self) {
        if let (true, false, Some(speaker), Some((rate, channels))) = (self.stands_still(), self.muted, &self.speaker, self.sound) {
            speaker.wake(rate, channels);
        }
    }
    /// After the end it starts over.
    pub(super) fn play_pause(&mut self) {
        if self.ended {
            return self.seek(0., true);
        }
        // (After steps the decoder isn't where the picture is.)
        if self.paused && (self.closed || !self.near.is_empty()) {
            return self.seek(self.time(), true);
        }
        self.paused = !self.paused;
        // After a jump the clock starts with the first picture.
        let waited = std::mem::take(&mut self.waiting);
        // (A step that has no picture yet is over: from here on the clock counts again.)
        (self.onward, self.passed) = (false, None);
        if self.paused {
            self.offset = self.time();
            self.started = None;
            // Paused before the first picture from here came: it's still shown.
            self.waiting = self.pictures == 0;
        } else {
            // Its pictures are as small as the window from here on.
            self.tried = (0, 0);
            if self.pictures > 0 && !waited {
                self.started = Some(Instant::now());
            }
        }
        if let Some(speaker) = &self.speaker {
            speaker.pause(self.paused);
        }
    }
    pub(super) fn mute(&mut self) {
        self.muted = !self.muted;
        if let (true, Some(speaker)) = (self.muted, &self.speaker) {
            speaker.empty();
        }
    }
    /// Jump `by` seconds. A paused video stays paused; after the end it plays again.
    pub(super) fn skip(&mut self, by: f64) {
        let end = self.length.get().map_or(f64::MAX, |&l| last_time(l));
        self.seek((self.time() + by).min(end).max(0.), !self.paused || self.ended);
    }
    fn picture(&mut self, frame: Shown, at: f64) {
        self.pictures += 1;
        self.at = at;
        self.old.extend(self.frame.replace(frame).and_then(|f| f.uploaded()));
    }
    /// Take the pictures that were shown off the graphics card.
    fn clear(&mut self, window: &mut Window) {
        let shown = self.frame.as_ref().and_then(Shown::uploaded);
        // (A step back and forward can bring the same one again.)
        for old in self.old.drain(..).filter(|old| shown.as_ref().is_none_or(|s| !Arc::ptr_eq(s, old))) {
            let _ = window.drop_image(old);
        }
    }
    /// A picture is shown, so many seconds late.
    fn keep_pace(&mut self, behind: f64) {
        self.late = if behind > 0.1 { self.late + 1 } else { 0 };
        if self.late == 10 && !self.slow.swap(true, Relaxed) {
            // (Its sound came as late: the clock goes back to both.)
            self.offset -= behind;
        }
    }
    /// Nothing is looked at while the window is minimized or held up: the clock stood still then.
    /// Not when it's always so slow.
    fn looks(&mut self) {
        let gap = self.started.map_or(0., |s| self.looked.0.max(s).elapsed().as_secs_f64());
        let long = gap > 0.1;
        if long && !self.looked.1 {
            self.offset -= gap;
        }
        self.looked = (Instant::now(), long);
    }
    /// While a picture is waited for, sound for `at` came: a picture that is shown before it would have come first.
    /// So a video that begins with sound keeps that for Play.
    fn has_no_picture_at(&self, at: f64) -> bool {
        !self.ended && at > self.time() + EARLY
    }
    /// A piece of a longer video can keep its times, and then nothing comes for an hour: the clock goes
    /// to its beginning. (Not every reader gives the file's own times.)
    fn skip_to_beginning(&mut self, pts: f64) {
        if let Some(&begins) = self.source.begins.get().filter(|b| self.time() < **b - EARLY && pts >= **b - EARLY) {
            (self.offset, self.started) = (begins, self.started.map(|_| Instant::now()));
        }
    }
    /// Before each time the window is drawn: show and play what is due. Gives when to draw it again, at the
    /// latest when it's at `stop`. None: with the next picture of the screen, which is asked for here, or
    /// not by itself.
    pub(super) fn tick(&mut self, stop: Option<f64>, window: &mut Window) -> Option<Instant> {
        let next = self.goes_on(stop, window);
        // (Also when it stands still: a step can have shown a picture that was here already.)
        self.clear(window);
        next
    }
    fn goes_on(&mut self, stop: Option<f64>, window: &mut Window) -> Option<Instant> {
        if !self.follows_card(window) {
            return None;
        }
        self.fill();
        if self.fills() && self.near.has_room(self.at) {
            window.request_animation_frame();
        }
        if self.stays() {
            return None;
        }
        self.looks();
        // (After a step the pictures up to its time are still wanted.)
        self.view.is_at(self.near.fills().unwrap_or(if self.onward { self.at } else { self.time() }));
        for _ in 0..128 {
            let Some((pts, part)) = self.next() else { break };
            // (The one after a kept piece isn't shown before its time.)
            if stop.is_some_and(|stop| pts > self.time() && pts >= stop - SAME) && matches!(part, Part::Picture(_)) {
                self.pending.push_front(Ok((pts, part)));
                break;
            }
            if !self.take(pts, part) {
                break;
            }
        }
        // (Before the next step asks for them.)
        self.look_back();
        let rests = self.rests_for(stop);
        if rests.is_none() {
            window.request_animation_frame();
        }
        rests.map(|long| Instant::now() + long)
    }
    /// How long nothing new is to be seen. None: that isn't known, or not worth a rest.
    fn rests_for(&mut self, stop: Option<f64>) -> Option<Duration> {
        self.started?;
        let next = self.nothing_until()?.min(stop.unwrap_or(f64::MAX));
        let long = (next - self.time()).min(REST) - SOON;
        (long > 0.).then(|| Duration::from_secs_f64(long))
    }
    /// No picture is shown before this time. None: what comes next isn't there yet.
    fn nothing_until(&mut self) -> Option<f64> {
        let mut last = None;
        for i in 0.. {
            if i == self.pending.len() {
                // (Sound comes up to 0.1 s before the picture it's heard with, see `Waiting::with`.)
                if last.is_some_and(|t| t - 0.1 > self.time() + REST) {
                    break;
                }
                match self.source.made.rx.try_recv() {
                    Ok(next) => self.pending.push_back(next),
                    Err(_) => break,
                }
            }
            match &self.pending[i] {
                Ok((pts, Part::Picture(_))) => return Some(*pts),
                Ok((pts, Part::Sound(_))) => last = Some(*pts),
                Ok((_, Part::Progress | Part::SilentTrack)) | Err(_) => return None,
            }
        }
        last.map(|t| t - 0.1)
    }
    /// The window can have got another graphics card, or was hidden: go on with the one it has now.
    /// False: it gets one soon.
    fn follows_card(&mut self, window: &mut Window) -> bool {
        if let Some(card) = &self.view.card {
            let now = crate::sys::card::current(window);
            if now.is_none() || is_gone(card) && now.as_ref() == Some(card) {
                window.request_animation_frame();
                return false;
            }
            self.resting = now.as_ref() != Some(card);
        }
        if std::mem::take(&mut self.resting) {
            self.looks();
            self.view.card = card(window);
            self.again();
        }
        true
    }
    /// It stands still, and its picture is large enough.
    fn stays(&mut self) -> bool {
        if self.waiting || !self.stands_still() {
            return false;
        }
        if !self.wants_larger() {
            return true;
        }
        self.again();
        self.tried = self.view.room.get();
        false
    }
    /// What the decoder made next, if it's there.
    fn next(&mut self) -> Option<(f64, Part)> {
        match self.pending.pop_front().map_or_else(|| self.source.made.rx.try_recv(), Ok) {
            Ok(Ok(made)) => return Some(made),
            Ok(Err(e)) => self.fails(e),
            // (The picture before the end is the one.)
            Err(TryRecvError::Disconnected) if self.waiting && self.onward => {
                self.arrives();
                self.near.stop();
            }
            Err(TryRecvError::Disconnected) => self.stops(FINISHED.into()),
            Err(TryRecvError::Empty) => {}
        }
        None
    }
    fn fails(&mut self, e: String) {
        if let Some(card) = &self.view.card {
            if is_gone(card) {
                return;
            }
            // The way over the graphics card failed on the way: it goes on without.
            if self.pictures > 0 {
                crate::applog::line(&format!("Video not kept on the graphics card any more: {e}"));
                self.view.card = None;
                return self.again();
            }
        }
        self.stops(e);
    }
    /// Nothing more comes.
    fn stops(&mut self, status: String) {
        self.offset = self.time();
        self.started = None;
        self.ended = true;
        self.waiting = false;
        self.near.stop();
        self.status = status;
    }
    /// Show or play this once it's due. False: nothing after it is due either.
    fn take(&mut self, pts: f64, part: Part) -> bool {
        match part {
            Part::Progress => {
                if !self.ended {
                    self.status = format!("Seeking… {:.1}s", pts);
                }
                return true;
            }
            Part::SilentTrack => {
                self.status = "Unsupported audio".into();
                return true;
            }
            Part::Picture(_) | Part::Sound(_) if self.waiting => return self.waits_for_picture(pts, part),
            Part::Picture(_) | Part::Sound(_) => {}
        }
        // A video that is just opened starts with its sound.
        if let (true, Part::Sound(audio)) = (self.opens, &part) {
            self.opens = !self.wake(audio);
            if self.opens {
                // (Its first picture can be there already.)
                (self.offset, self.started) = (self.time(), None);
                self.pending.push_front(Ok((pts, part)));
                return false;
            }
        }
        self.started.get_or_insert_with(Instant::now);
        // (A video can also seek while it plays, see `Reader::outgrown`.)
        if self.status == LOADING || self.status.starts_with("Seeking") {
            self.status.clear();
        }
        let early = if matches!(part, Part::Sound(_)) { EARLY } else { SOON };
        self.skip_to_beginning(pts);
        if pts > self.time() + early {
            self.pending.push_front(Ok((pts, part)));
            return false;
        }
        match part {
            Part::Picture(frame) => {
                self.keep_pace(self.time() - pts);
                self.picture(frame, pts);
                self.read = pts;
            }
            Part::Sound(audio) if !self.muted => self.hear(audio, pts),
            Part::Sound(_) | Part::Progress | Part::SilentTrack => {}
        }
        true
    }
    /// Paused after a jump: the first picture is shown, and the sound before it isn't played. False: it came.
    fn waits_for_picture(&mut self, pts: f64, part: Part) -> bool {
        match part {
            // (A video can begin with nothing: its first picture is the one then.)
            Part::Picture(_) if self.onward && pts > self.offset + SAME && (self.near.fills().is_none() || self.near.last_at(self.offset).is_some()) => {
                self.pending.push_front(Ok((pts, part)));
                self.arrives();
                return false;
            }
            Part::Picture(frame) if self.onward => {
                self.near.put(pts, frame.drawn(), self.offset, true);
                self.read = pts;
                self.passed = Some((frame, pts));
                if pts >= self.offset - SAME {
                    self.arrives();
                    return false;
                }
            }
            Part::Picture(frame) => {
                self.picture(frame, pts);
                (self.waiting, self.read) = (false, pts);
                if self.ended {
                    self.view.rest();
                    self.close();
                } else {
                    self.status.clear();
                }
                return false;
            }
            Part::Sound(ref audio) => {
                self.wake(audio);
                if self.has_no_picture_at(pts) {
                    self.pending.push_front(Ok((pts, part)));
                    self.arrives();
                    return false;
                }
            }
            Part::Progress | Part::SilentTrack => {}
        }
        true
    }
    /// The picture that was waited for is there, or the one shown stays.
    fn arrives(&mut self) {
        // (None came on the way: it can be here from before.)
        let kept = || self.near.last_at(self.offset).map(|(pts, frame)| (frame, pts)).filter(|(_, pts)| *pts != self.at);
        if let Some((frame, pts)) = self.passed.take().or_else(kept) {
            self.picture(frame, pts);
        }
        (self.waiting, self.onward) = (false, false);
        self.status.clear();
    }
    /// Sound for `pts` goes to the speaker.
    fn hear(&mut self, audio: Audio, pts: f64) {
        let (now, off) = (Instant::now(), pts - self.time());
        let far = std::time::Duration::from_secs_f64(off.abs());
        let at = if off < 0. { now.checked_sub(far).unwrap_or(now) } else { now + far };
        // (The speaker tries again by itself.)
        let heard = self.speaker.get_or_insert_with(Speaker::new).write(audio, at);
        if !heard {
            self.status = NO_SOUND.into();
        } else if self.status == NO_SOUND {
            self.status.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::tests::until;

    /// A GIF that is too large to play says so beside its first picture. One of a single picture has nothing to say.
    #[test]
    fn a_gif_too_large_to_play_says_so() {
        let file = std::env::temp_dir().join(format!("sharecrab-large-{:x}.gif", crate::naming::random_u64()));
        for (count, says) in [(1, false), (2, true)] {
            let mut to = image::codecs::gif::GifEncoder::new(std::fs::File::create(&file).unwrap());
            (0..count).for_each(|n| to.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(8, 4, image::Rgba([n * 200, 0, 0, 255])))).unwrap());
            drop(to);
            // (Some programs leave the end sign out.)
            let whole = std::fs::read(&file).unwrap();
            for part in [&whole[..], &whole[..whole.len() - 1]] {
                std::fs::write(&file, part).unwrap();
                let mut pictures = 0;
                let done = stream_gif(&file, 1, |_, _| {
                    pictures += 1;
                    true
                });
                assert_eq!((pictures, done.is_err()), (1, says));
            }
        }
        std::fs::remove_file(&file).unwrap();
    }

    /// A PNG with the name of a GIF is shown all the same.
    #[test]
    fn a_picture_named_gif_is_shown() {
        let file = std::env::temp_dir().join(format!("sharecrab-named-{:x}.gif", crate::naming::random_u64()));
        // (With a limit of one byte, the GIF is one that is too large to play.)
        for (kind, most) in [(image::ImageFormat::Png, LIMIT), (image::ImageFormat::Gif, LIMIT), (image::ImageFormat::Gif, 1)] {
            image::RgbaImage::from_pixel(8, 4, image::Rgba([250, 0, 0, 255])).save_with_format(&file, kind).unwrap();
            let mut shown = Vec::new();
            stream_gif(&file, most, |_, p| {
                shown.extend(match p { Output::Picture { width, height, bgra, .. } => Some((width, height, bgra[..4].to_vec())), _ => None });
                true
            }).unwrap();
            assert_eq!(shown, [(8, 4, vec![0, 0, 250, 255])], "{kind:?}");
        }
        std::fs::write(&file, "x").unwrap();
        assert!(stream_gif(&file, LIMIT, |_, _| true).is_err());
        std::fs::remove_file(&file).unwrap();
    }

    /// A held time line stops the video, and letting go leaves it playing or paused as it was.
    #[test]
    fn a_held_video_goes_on_as_before() {
        for (paused, ended) in [(false, false), (true, false), (false, true)] {
            let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
            (v.paused, v.ended, v.pictures, v.started) = (paused, ended, 1, (!paused && !ended).then(Instant::now));
            let scrub = v.hold(2., true);
            assert!(ended || v.paused);
            v.release(scrub);
            assert_eq!((v.offset, v.paused, v.ended), (2., paused, false));
        }
        // In the editor one that ran out stands where the time line is pressed.
        let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
        (v.ended, v.pictures) = (true, 1);
        let scrub = v.hold(2., false);
        v.release(scrub);
        assert_eq!((v.offset, v.paused, v.ended), (2., true, false));
    }

    /// Closing the editor while its time line is held leaves the video as it was too.
    #[test]
    fn a_held_video_goes_on_without_its_editor() {
        for paused in [false, true] {
            let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
            (v.paused, v.pictures, v.started) = (paused, 1, (!paused).then(Instant::now));
            let scrub = v.hold(2., false);
            v.edited_no_more(Some(scrub));
            assert_eq!((v.offset, v.paused), (2., paused));
        }
    }

    /// A piece of a longer video that keeps its times starts at once. Nothing is skipped where a reader begins such a
    /// piece at 0, nor before a picture that comes late in the middle.
    #[test]
    fn a_late_beginning_is_not_waited_for() {
        let mut v = Video::open("none.gif".into(), 0., &Room::default(), Arc::default(), None);
        v.started = Some(Instant::now());
        v.skip_to_beginning(3600.);
        assert!(v.time() < 1.);
        v.source.begins.set(3600.).unwrap();
        v.skip_to_beginning(0.5);
        assert!(v.time() < 1.);
        v.skip_to_beginning(3600.);
        assert!((3600. ..3601.).contains(&v.time()));
        v.skip_to_beginning(3610.);
        assert!(v.time() < 3601.);
    }

    /// Paused before a first picture that comes late, a video keeps the sound that is heard before it.
    #[test]
    fn a_pause_before_a_late_picture_keeps_the_sound() {
        let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
        (v.opens, v.started) = (false, Some(Instant::now()));
        v.play_pause();
        assert!(v.waiting && v.paused);
        // (Sound of the same moment can come before its picture.)
        assert_eq!([5., 5.1, 5.3].map(|at| v.has_no_picture_at(at)), [false, false, true]);
        v.ended = true;
        assert!(!v.has_no_picture_at(5.3));
    }

    /// Paused and left alone, a video lets go of its decoder: it still shows its place, and plays on from it.
    #[test]
    fn a_rested_video_plays_on() {
        let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
        (v.paused, v.pictures) = (true, 1);
        v.close();
        assert_eq!((v.time(), v.paused, v.closed), (5., true, true));
        v.play_pause();
        assert_eq!((v.time(), v.paused, v.closed), (5., false, false));
    }

    /// Video pictures get a copy of the size shown, until ten in a row are late; then none of that
    /// video does, and its clock goes back to what is shown.
    #[test]
    fn a_late_video_gets_no_copies() {
        let room = Room::of(20.0, 20.0);
        let mut v = Video::open("none.gif".into(), 5., &room, Arc::default(), None);
        let copies = |v: &Video| {
            let (tx, made) = sync_channel(3);
            (0..3).for_each(|n| tx.send(Ok((n as f64, Output::Picture { width: 40, height: 20, bgra: vec![255; 3200], whole: (40, 20) }))).unwrap());
            drop(tx);
            let (ready, rx) = queue(3);
            prepare(made, ready, true, &room, &v.slow);
            std::iter::from_fn(|| rx.try_recv().ok()).filter(|m| matches!(m, Ok((_, Part::Picture(Shown::Memory(p, _)))) if p.fits(&room))).count()
        };
        (0..9).for_each(|_| v.keep_pace(0.3));
        v.keep_pace(0.);
        (0..9).for_each(|_| v.keep_pace(0.3));
        assert_eq!((copies(&v), v.offset), (3, 5.));
        v.keep_pace(0.3);
        assert_eq!((copies(&v), v.offset), (0, 4.7));
        (0..20).for_each(|_| v.keep_pace(0.3));
        v.keep_pace(0.);
        v.seek(1., true);
        assert_eq!((copies(&v), v.offset, v.late), (0, 1., 0));
    }

    /// Its picture is made anew, such as with another graphics card: everything else stays as it was.
    #[test]
    fn a_video_keeps_its_place() {
        let ago = |s: f64| Instant::now() - std::time::Duration::from_secs_f64(s);
        let new = || {
            let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
            v.length.set(9.).unwrap();
            v.at = 6.;
            v
        };
        // It plays: on from now, but not past the end.
        for (since, at) in [(2., 7.), (8., 8.95)] {
            let mut v = new();
            v.started = Some(ago(since));
            v.again();
            assert!((v.offset - at).abs() < 0.05 && !v.paused && !v.ended && !v.waiting);
        }
        // Paused: the picture that is shown.
        let mut v = new();
        v.paused = true;
        v.again();
        assert_eq!((v.offset, v.paused, v.waiting), (6., true, true));
        // The window is hidden before that picture came.
        v.rest();
        v.again();
        assert_eq!((v.offset, v.paused, v.waiting), (6., true, true));
        // At its end: that's where it stays, and Play starts over.
        let mut v = new();
        (v.ended, v.status) = (true, "Finished".into());
        v.again();
        assert_eq!((v.offset, v.paused, v.ended, v.waiting, v.status.as_str()), (6., false, true, true, "Finished"));
        v.play_pause();
        assert_eq!((v.offset, v.paused, v.ended, v.waiting), (0., false, false, false));
    }

    /// A larger window gets a larger picture, but it's asked for only once: the file can be gone.
    #[test]
    fn a_larger_picture_is_asked_for_once() {
        let room = Room::of(100., 100.);
        let mut v = Video::open("none.gif".into(), 0., &room, Arc::default(), None);
        let small = crate::icons::frames_to_show(vec![image::Frame::new(image::RgbaImage::new(100, 50))]);
        v.frame = Some(Shown::Memory(Fitted::plain(small), (400, 200)));
        assert!(!v.wants_larger());
        room.set(200., 200.);
        assert!(v.wants_larger());
        v.tried = room.get();
        assert!(!v.wants_larger());
        room.set(300., 300.);
        assert!(v.wants_larger());
        // Played for a while in a small window, it's asked for again.
        v.tried = room.get();
        (v.paused, v.pictures) = (true, 1);
        v.play_pause();
        v.play_pause();
        assert!(v.paused && v.wants_larger());
    }

    /// Nothing of a video keeps the graphics card in use after its window was hidden.
    #[cfg(windows)]
    #[test]
    fn a_hidden_video_lets_go_of_the_graphics_card() {
        use windows::core::Interface;
        let _s = crate::mf::Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-rest-{}.mp4", crate::naming::random_u64()));
        crate::rec_native::encode_still(&image::RgbaImage::from_pixel(1920, 1080, image::Rgba([30, 200, 20, 255])), &file, 3.0, 30, 4000).unwrap();
        let card = crate::mf::shared_device().unwrap();
        let users = || unsafe {
            let raw = card.as_raw();
            (card.vtable().base__.AddRef)(raw);
            (card.vtable().base__.Release)(raw)
        };
        let alone = users();
        let mut v = Video::open(file.clone(), 0., &Room::default(), Arc::default(), Some(card.clone()));
        let mut first = None;
        until("the first picture", || {
            first = v.source.made.rx.try_recv().ok();
            first.is_some()
        });
        let first = first.unwrap().unwrap();
        assert!(matches!(first.1, Part::Picture(Shown::Card(_))) && users() > alone);
        drop(first);
        v.rest();
        let since = Instant::now();
        while users() > alone && since.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = std::fs::remove_file(&file);
        assert_eq!(users(), alone);
    }

    /// Shows what is due until the picture that is waited for is there.
    fn arrives(v: &mut Video) {
        until("the picture", || {
            v.fill();
            while v.waiting && v.next().is_some_and(|(pts, part)| v.take(pts, part)) {}
            assert!(!v.ended, "{} at {}", v.status, v.offset);
            !v.waiting
        });
    }

    /// Steps and jumps show the picture of their time, and that takes no new player.
    #[test]
    fn steps_and_jumps_keep_the_player() {
        const EACH: f64 = 1. / 30.;
        use crate::testvideos::*;
        let _s = crate::mf::Session::start().unwrap();
        let file = temp("steps");
        // Each second picture has its own brightness, and decoding can begin at every tenth.
        let shades: Vec<[[u8; 3]; 1]> = (0..60).map(|n| [[40 + n / 2 * 6; 3]]).collect();
        let looks: Vec<Look> = shades.iter().map(|s| Look { colours: s, ..HD }).collect();
        exact_pictures(&file, 320, 240, Kind { sound: true, starts: 10, ..PLAIN }, &looks);
        let levels = Some(crate::cutlist::Levels::default());
        for levels in [None, levels] {
            let mut v = Video::open_at(file.clone(), 0., &Room::default(), Arc::default(), None, levels.clone());
            v.muted = true;
            (v.paused, v.waiting) = (true, true);
            arrives(&mut v);
            let first = v.source.begins.clone();
            for n in [1, 2, 3, 13, 12, 50, 59, 58, 0, 20, 21, 21] {
                let to = n as f64 / 30.;
                v.step(to, EACH);
                arrives(&mut v);
                let Some(Shown::Memory(p, _)) = &v.frame else { panic!("no picture") };
                let shade = p.drawn().as_bytes(0).unwrap()[0];
                assert!(shade.abs_diff(shades[n][0][0]) <= 3, "{n}: {shade}");
                assert_eq!((v.time(), v.paused, v.ended), (to, true, false));
            }
            // Between two pictures the earlier one stays.
            v.step(21.5 / 30., EACH);
            arrives(&mut v);
            assert!((v.at - 21. / 30.).abs() < 0.002, "{}", v.at);
            for (play, to) in [(true, 1.), (true, 0.2), (false, 1.5)] {
                v.seek(to, play);
                assert_eq!(v.paused, !play);
                until("the first picture from there", || {
                    while v.next().is_some_and(|(pts, part)| v.take(pts, part)) {}
                    v.pictures > 0
                });
                assert!((v.at - to).abs() < 0.002, "{} is not {to}", v.at);
            }
            assert!(Arc::ptr_eq(&first, &v.source.begins), "a new player was opened");
            // Closed, or played for something else, it gets a new one.
            v.close();
            v.step(1., EACH);
            arrives(&mut v);
            assert!(!Arc::ptr_eq(&first, &v.source.begins) && !v.closed);
            let second = v.source.begins.clone();
            v.view.levels = Some(Default::default());
            v.step(0.5, EACH);
            arrives(&mut v);
            assert!(!Arc::ptr_eq(&second, &v.source.begins));
        }
        std::fs::remove_file(file).unwrap();
    }

    /// The playhead is between two pictures, and those before come slowly: the earlier one is shown each time.
    #[test]
    fn steps_between_pictures_show_the_earlier_one() {
        use crate::testvideos::*;
        const EACH: f64 = 1. / 30.;
        let _s = crate::mf::Session::start().unwrap();
        let file = temp("between");
        let shades: Vec<[[u8; 3]; 1]> = (0..60).map(|n| [[40 + n * 3; 3]]).collect();
        let looks: Vec<Look> = shades.iter().map(|s| Look { colours: s, ..HD }).collect();
        exact_pictures(&file, 320, 240, Kind { sound: true, starts: 20, ..PLAIN }, &looks);
        for few in 0..4 {
            let mut v = Video::open_at(file.clone(), 0., &Room::default(), Arc::default(), None, Some(Default::default()));
            v.muted = true;
            (v.paused, v.waiting) = (true, true);
            arrives(&mut v);
            for n in (5..55).rev().chain(6..55).chain((40..54).rev()) {
                v.step((f64::from(n) + 0.4) * EACH, EACH);
                until("the picture", || {
                    while v.waiting && v.next().is_some_and(|(pts, part)| v.take(pts, part)) {}
                    !v.waiting
                });
                let shade = v.frame.as_ref().and_then(Shown::uploaded).unwrap().as_bytes(0).unwrap()[0];
                assert!(shade.abs_diff(shades[n as usize][0][0]) <= 1, "{n} with {few}: {shade}");
                // Only a few of those before are there until the next step.
                v.look_back();
                for _ in 0..few {
                    let Some((pts, Part::Picture(p))) = v.fills().then(|| v.next()).flatten() else { break };
                    v.near.put(pts, p.drawn(), v.at, false);
                    v.read = pts;
                }
            }
        }
        std::fs::remove_file(file).unwrap();
    }

    /// Steps back show each picture at once, and playing goes on from the last one of them.
    #[test]
    fn steps_back_need_no_wait() {
        use crate::testvideos::*;
        const EACH: f64 = 1. / 30.;
        let _s = crate::mf::Session::start().unwrap();
        let file = temp("back");
        let shades: Vec<[[u8; 3]; 1]> = (0..60).map(|n| [[40 + n * 3; 3]]).collect();
        let looks: Vec<Look> = shades.iter().map(|s| Look { colours: s, ..HD }).collect();
        exact_pictures(&file, 320, 240, Kind { sound: true, starts: 20, ..PLAIN }, &looks);
        let mut v = Video::open_at(file.clone(), 0., &Room::default(), Arc::default(), None, Some(Default::default()));
        v.muted = true;
        (v.paused, v.waiting) = (true, true);
        arrives(&mut v);
        v.step(57. * EACH, EACH);
        arrives(&mut v);
        for n in (3..57).rev() {
            v.step(f64::from(n) * EACH, EACH);
            assert!(n == 56 || !v.waiting, "{n} had to wait");
            arrives(&mut v);
            let shade = v.frame.as_ref().and_then(Shown::uploaded).unwrap().as_bytes(0).unwrap()[0];
            assert!(shade.abs_diff(shades[n as usize][0][0]) <= 1, "{n}: {shade}");
            // (Those before it come as far as there's room.)
            until("the ones before", || {
                v.fill();
                !v.fills() || !v.near.has_room(v.at)
            });
        }
        // Forwards again, also past what is kept.
        for n in 4..50 {
            v.step(f64::from(n) * EACH, EACH);
            arrives(&mut v);
            assert!((v.at - f64::from(n) * EACH).abs() < 0.002, "{} is not picture {n}", v.at);
        }
        v.step(30. * EACH, EACH);
        arrives(&mut v);
        v.play_pause();
        assert!(v.near.is_empty() && !v.paused);
        until("the first picture from there", || {
            while v.next().is_some_and(|(pts, part)| v.take(pts, part)) {}
            v.pictures > 0
        });
        assert!((v.at - 1.).abs() < 0.05, "{}", v.at);
        std::fs::remove_file(file).unwrap();
    }

    /// A playing video is drawn when its next picture is due, though sound comes before that, and before the end
    /// of a kept piece; at least so often that its time line goes on.
    #[test]
    fn a_playing_video_rests_until_something_is_new() {
        let picture = |t: f64| Ok((t, Part::Picture(Shown::Memory(Fitted::plain(crate::icons::frames_to_show(vec![Frame::new(image::RgbaImage::new(2, 2))])), (2, 2)))));
        let sound = |t: f64| Ok((t, Part::Sound(Audio { samples: vec![0; 2], channels: 2, rate: 48_000 })));
        let rests = |path: &str, stop: Option<f64>, all: Vec<Message>| {
            let mut v = Video::open(path.into(), 5., &Room::default(), Arc::default(), None);
            let many = all.len();
            (v.started, v.pending, v.source.made) = (Some(Instant::now()), all.into(), Made::nothing());
            let long = v.rests_for(stop).map(|d| d.as_secs_f64());
            // Nothing is lost by looking.
            assert_eq!(v.pending.len(), many);
            (long, v.time() - 5.)
        };
        // (Some time goes by meanwhile, a lot on a busy computer: so much shorter it can be.)
        let about = |(is, went): (Option<f64>, f64), most: f64| is.map_or(went >= most, |is| (most - went - 1e-6..=most + 1e-6).contains(&is));
        assert!(about(rests("none.mp4", None, vec![sound(5.13), picture(5.02), picture(5.03)]), 0.018));
        assert!(about(rests("none.mp4", None, vec![picture(9.)]), REST - SOON));
        assert!(about(rests("none.gif", None, vec![picture(9.)]), REST - SOON));
        // The next draw is the one of the next picture.
        for a_second in [24., 25., 30., 60.] {
            let stays = 1. / a_second;
            assert!(about(rests("none.mp4", None, vec![picture(5. + stays)]), stays - SOON), "{a_second}");
        }
        assert!(about(rests("none.mp4", Some(5.02), vec![picture(9.)]), 0.018));
        // Sound alone: no picture comes before it.
        assert!(about(rests("none.mp4", None, vec![sound(5.2), sound(5.3)]), REST - SOON));
        for now in [vec![], vec![picture(5.)], vec![sound(5.05)], vec![Err("broken".into())]] {
            assert_eq!(rests("none.mp4", None, now).0, None);
        }
    }

    /// While its window is minimized, a video's clock stands still.
    #[test]
    fn a_video_waits_while_nobody_looks() {
        let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
        let ago = |s: f64| Instant::now() - std::time::Duration::from_secs_f64(s);
        (v.started, v.looked) = (Some(ago(9.)), (ago(8.), false));
        v.looks();
        assert!((v.time() - 6.).abs() < 0.05);
        // Looked at rarely all the time: it goes on.
        v.looked = (ago(0.3), true);
        v.looks();
        assert!((v.time() - 6.).abs() < 0.05);
        // Not looked at while it was paused.
        (v.started, v.looked, v.offset) = (Some(Instant::now()), (ago(30.), false), 5.);
        v.looks();
        assert!((v.time() - 5.).abs() < 0.05);
    }
}
