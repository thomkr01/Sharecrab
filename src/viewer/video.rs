//! A video or GIF that plays: its decoder, its clock, its sound and the picture that is shown.

use super::files::is_gif;
use crate::cutlist::Levels;
use crate::faults::{self, Code};
use crate::frames::Follower;
use crate::icons::{Fitted, Room};
use crate::imgtools::{gif, LIMIT};
use crate::playback::{Audio, Output, View};
use crate::shrink::Shrink;
use crate::speaker::Speaker;
#[cfg(windows)]
use crate::sys::card::Surface;
use crate::sys::card::{is_gone, Card};
use crate::timeline::Scrub;
use gpui::{RenderImage, Window};
use image::{AnimationDecoder, Frame, ImageDecoder};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::Arc;
use std::time::Instant;

/// `Output` with its pictures ready to be drawn.
enum Part {
    Picture(Shown),
    Sound(Audio),
    SilentTrack,
    Progress,
}

/// A picture of a video.
pub(super) enum Shown {
    /// With its size in the file: it can have been made smaller for the window.
    Memory(Fitted, (u32, u32)),
    /// It never leaves the graphics card, which also makes it the right size.
    #[cfg(windows)]
    Card(Arc<Surface>),
}

impl Shown {
    /// Its size in the file.
    pub(super) fn size(&self) -> (u32, u32) {
        match self {
            Shown::Memory(_, whole) => *whole,
            #[cfg(windows)]
            Shown::Card(p) => crate::sys::card::size(p),
        }
    }

    /// What has to be taken off the graphics card afterwards.
    pub(super) fn uploaded(&self) -> Option<Arc<RenderImage>> {
        match self {
            Shown::Memory(p, _) => Some(p.drawn().clone()),
            #[cfg(windows)]
            Shown::Card(_) => None,
        }
    }

    /// It was made for a smaller window than there is now.
    fn too_small(&self, room: &Room) -> bool {
        match self {
            Shown::Memory(p, whole) => p.size().0 < room.smaller(*whole).unwrap_or(*whole).0,
            #[cfg(windows)]
            Shown::Card(_) => false,
        }
    }
}

/// The graphics card that draws the window: the pictures of large video stay on it.
pub(super) fn card(window: &Window) -> Option<Card> {
    crate::sys::card::of(window)
}

type Message = Result<(f64, Part), String>;

/// What the decoder makes, ready to be drawn. On a thread of its own, so the next picture is decoded
/// meanwhile.
fn prepare(made: Receiver<Result<(f64, Output), String>>, ready: SyncSender<Message>, solid: bool, room: &Room, slow: &AtomicBool) {
    let mut tool = Shrink::new(solid);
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
        if ready.send(message).is_err() {
            return;
        }
    }
}

// A screen recording can represent gigabytes of uncompressed GIF frames.
// Only keep the current frame and a short queue, even for looping files.
fn stream_gif(path: &Path, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
    let mut pts = 0.;
    let mut loops = 0u32;
    loop {
        let decoder = gif(path)?;
        if decoder.total_bytes() > LIMIT / 8 {
            return Err("GIF frame exceeds memory budget".into());
        }
        let repeat = decoder.loop_count();
        let mut count = 0;
        for frame in decoder.into_frames() {
            let frame = frame.map_err(|e| e.to_string())?;
            let (num, den) = frame.delay().numer_denom_ms();
            let mut pixels = frame.into_buffer();
            let (width, height) = pixels.dimensions();
            for p in pixels.pixels_mut() {
                p.0.swap(0, 2);
            }
            if !emit(
                pts,
                Output::Picture {
                    width,
                    height,
                    bgra: pixels.into_raw(),
                    whole: (width, height),
                },
            ) {
                return Ok(());
            }
            pts += (num as f64 / den as f64 / 1000.).max(0.01);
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

/// The last time of a video that still has a picture, a little before its end.
pub(super) fn last_time(length: f64) -> f64 {
    (length - 0.05).max(0.)
}

/// So many seconds before its time, sound goes to the speaker.
const EARLY: f64 = 0.12;
/// In place of the first picture until it's there.
pub(super) const LOADING: &str = "Loading…";
/// After the last one.
pub(super) const FINISHED: &str = "Finished";
/// Beside the time of a video whose sound can't be heard.
const NO_SOUND: &str = "No audio output";

pub(super) struct Video {
    pub(super) path: PathBuf,
    rx: Receiver<Message>,
    pending: Option<(f64, Part)>,
    pub(super) frame: Option<Shown>,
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
    /// Where its first thing is, known before that comes.
    begins: Arc<std::sync::OnceLock<f64>>,
    started: Option<Instant>,
    offset: f64,
    pub(super) paused: bool,
    /// Paused after a jump: its first picture is still to come.
    pub(super) waiting: bool,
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
        // Backpressure caps the number of full-size decoded frames. Replacing
        // the receiver on seek/close also cancels its decoder.
        let (tx, made) = sync_channel(1);
        let gif = is_gif(&path);
        let mut view = View::new(card.filter(|_| !gif), room.clone());
        view.levels = levels;
        // (Pictures on the graphics card are there at once, and take its memory.)
        let (ready, rx) = sync_channel(if view.card.is_some() { 3 } else { 5 });
        let (solid, place, keeps) = (!gif, room.clone(), slow.clone());
        faults::spawn(Code::Action, move || prepare(made, ready, solid, &place, &keeps));
        let source = path.clone();
        let wanted = view.clone();
        let begins = Arc::new(std::sync::OnceLock::new());
        let found = begins.clone();
        faults::spawn(Code::Action, move || {
            if let Some(at) = crate::matroska::begins(&source) {
                let _ = found.set(at);
            }
            let emit = |pts, data| tx.send(Ok((pts, data))).is_ok();
            let play = || if gif {
                stream_gif(&source, emit)
            } else {
                crate::playback::play_for(&wanted, &source, offset, emit)
            };
            let result = faults::caught(Code::Action, play).unwrap_or_else(|| Err(faults::says(Code::Action)));
            if let Err(e) = result {
                let _ = tx.send(Err(e));
            }
        });
        Self {
            path,
            rx,
            pending: None,
            frame: None,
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
            begins,
            started: None,
            offset,
            paused: false,
            waiting: false,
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
    pub(super) fn time(&self) -> f64 {
        self.offset + self.started.map_or(0., |at| at.elapsed().as_secs_f64())
    }
    /// Go to `time` and play from there, or show only its picture. What's shown stays until then.
    pub(super) fn seek(&mut self, time: f64, play: bool) {
        let mut next = Self::open_at(self.path.clone(), time, &self.view.room, self.slow.clone(), self.view.card.clone(), self.view.levels.clone());
        next.frame = self.frame.take();
        next.muted = self.muted;
        (next.speaker, next.sound, next.opens) = (self.speaker.take(), self.sound, self.opens);
        if let Some(speaker) = &next.speaker {
            speaker.empty();
        }
        next.length = self.length.clone();
        (next.paused, next.waiting) = (!play, !play);
        *self = next;
    }
    /// Its time line is pressed at `to`: it stands still while that's held.
    pub(super) fn hold(&mut self, to: f64) -> Scrub {
        // (Like the 10 s buttons, it plays on after the end.)
        let play = self.ended || !self.paused;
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
        self.picture(Shown::Memory(Fitted::plain(full), made.whole), made.time, window);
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
        (self.rx, self.pending, self.closed) = (sync_channel(0).1, None, true);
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
        if self.paused && self.closed {
            return self.seek(self.time(), true);
        }
        self.paused = !self.paused;
        // After a jump the clock starts with the first picture.
        let waited = std::mem::take(&mut self.waiting);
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
    fn picture(&mut self, frame: Shown, at: f64, window: &mut Window) {
        self.pictures += 1;
        self.at = at;
        if let Some(old) = self.frame.replace(frame).and_then(|f| f.uploaded()) {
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
        if let Some(&begins) = self.begins.get().filter(|b| self.time() < **b - EARLY && pts >= **b - EARLY) {
            (self.offset, self.started) = (begins, self.started.map(|_| Instant::now()));
        }
    }
    /// Before each time the window is drawn: show and play what is due.
    pub(super) fn tick(&mut self, window: &mut Window) {
        if !self.follows_card(window) || self.stays() {
            return;
        }
        self.looks();
        self.view.is_at(self.time());
        window.request_animation_frame();
        for _ in 0..128 {
            let Some((pts, part)) = self.next() else { return };
            if !self.take(pts, part, window) {
                return;
            }
        }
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
        if let Some(kept) = self.pending.take() {
            return Some(kept);
        }
        match self.rx.try_recv() {
            Ok(Ok(made)) => return Some(made),
            Ok(Err(e)) => self.fails(e),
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
        self.status = status;
    }
    /// Show or play this once it's due. False: nothing after it is due either.
    fn take(&mut self, pts: f64, part: Part, window: &mut Window) -> bool {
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
            Part::Picture(_) | Part::Sound(_) if self.waiting => return self.waits_for_picture(pts, part, window),
            Part::Picture(_) | Part::Sound(_) => {}
        }
        // A video that is just opened starts with its sound.
        if let (true, Part::Sound(audio)) = (self.opens, &part) {
            self.opens = !self.wake(audio);
            if self.opens {
                // (Its first picture can be there already.)
                (self.offset, self.started) = (self.time(), None);
                self.pending = Some((pts, part));
                return false;
            }
        }
        self.started.get_or_insert_with(Instant::now);
        // (A video can also seek while it plays, see `Reader::outgrown`.)
        if self.status == LOADING || self.status.starts_with("Seeking") {
            self.status.clear();
        }
        let early = if matches!(part, Part::Sound(_)) { EARLY } else { 0. };
        self.skip_to_beginning(pts);
        if pts > self.time() + early {
            self.pending = Some((pts, part));
            return false;
        }
        match part {
            Part::Picture(frame) => {
                self.keep_pace(self.time() - pts);
                self.picture(frame, pts, window);
            }
            Part::Sound(audio) if !self.muted => self.hear(audio, pts),
            Part::Sound(_) | Part::Progress | Part::SilentTrack => {}
        }
        true
    }
    /// Paused after a jump: the first picture is shown, and the sound before it isn't played. False: it came.
    fn waits_for_picture(&mut self, pts: f64, part: Part, window: &mut Window) -> bool {
        match part {
            Part::Picture(frame) => {
                self.picture(frame, pts, window);
                self.waiting = false;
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
                    self.pending = Some((pts, part));
                    self.waiting = false;
                    self.status.clear();
                    return false;
                }
            }
            Part::Progress | Part::SilentTrack => {}
        }
        true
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

    /// A held time line stops the video, and letting go leaves it playing or paused as it was.
    #[test]
    fn a_held_video_goes_on_as_before() {
        for (paused, ended) in [(false, false), (true, false), (false, true)] {
            let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
            (v.paused, v.ended, v.pictures, v.started) = (paused, ended, 1, (!paused && !ended).then(Instant::now));
            let scrub = v.hold(2.);
            assert!(ended || v.paused);
            v.release(scrub);
            assert_eq!((v.offset, v.paused, v.ended), (2., paused, false));
        }
    }

    /// Closing the editor while its time line is held leaves the video as it was too.
    #[test]
    fn a_held_video_goes_on_without_its_editor() {
        for paused in [false, true] {
            let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
            (v.paused, v.pictures, v.started) = (paused, 1, (!paused).then(Instant::now));
            let scrub = v.hold(2.);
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
        v.begins.set(3600.).unwrap();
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
            let (ready, rx) = sync_channel(3);
            prepare(made, ready, true, &room, &v.slow);
            rx.iter().filter(|m| matches!(m, Ok((_, Part::Picture(Shown::Memory(p, _)))) if p.fits(&room))).count()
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
        let _s = crate::rec_native::mf::Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-rest-{}.mp4", crate::naming::random_u64()));
        crate::rec_native::encode_still(&image::RgbaImage::from_pixel(1920, 1080, image::Rgba([30, 200, 20, 255])), &file, 3.0, 30, 4000).unwrap();
        let card = crate::rec_native::mf::shared_device().unwrap();
        let users = || unsafe {
            let raw = card.as_raw();
            (card.vtable().base__.AddRef)(raw);
            (card.vtable().base__.Release)(raw)
        };
        let alone = users();
        let mut v = Video::open(file.clone(), 0., &Room::default(), Arc::default(), Some(card.clone()));
        let first = v.rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap().unwrap();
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
