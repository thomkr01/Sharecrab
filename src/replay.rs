//! Replay: the last seconds of a screen, kept in memory as finished video. This is the film of one
//! screen; `films` has one for each screen, as the settings want it.
//!
//! What's kept is a row of parts, each with its own pictures, so the oldest can go while new ones
//! come. The system makes them (`sys::replay`): Windows' writer an endless file (`parts`), Linux one
//! part for each picture. The sound is kept beside them. Nothing is on the disk until a clip is saved.

use crate::locks::Mutex;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, MutexGuard, TryLockError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::audio::{AudioPlan, Source};
use crate::sound::{Chunk, Mixer, RATE};
use crate::capture::Rect;
use crate::clock::{Pace, RecClock, REFRESH_AT_LEAST, SLEPT};
use crate::movie::{by_kind, RECORDED, WEBM_ONLY};
use crate::savefile::{when_free, LONG_WAIT};
use crate::mf;
use crate::settings::Settings;
use crate::sys::replay::{self as own, Picture, Press};

pub mod films;
#[cfg(any(windows, test))]
pub mod parts;

pub const SECOND: i64 = 10_000_000;

/// 100 ns in `per` units a second, to the nearest one.
pub fn units(t: i64, per: u32) -> u64 {
    ((t.max(0) as i128 * per as i128 + SECOND as i128 / 2) / SECOND as i128) as u64
}

/// The bytes of one or more pictures. They count as used until the last holder lets go of them.
pub struct Data {
    bytes: Vec<u8>,
    used: Arc<AtomicUsize>,
}

impl std::ops::Deref for Data {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes.len(), Ordering::SeqCst);
    }
}

/// A finished part.
#[derive(Clone)]
pub struct Part {
    /// The same as in the part before: a key picture that still stands.
    pub data: Arc<Data>,
    /// 100 ns, since replay began.
    pub start: i64,
    pub end: i64,
    /// When its first key picture is: a clip can begin there.
    pub key: Option<i64>,
}

/// The newest parts, and the sound that goes with them.
///
/// The sound isn't in the parts. Windows' writer puts at most 0.3 s of it in each part, and a part
/// holds at least one picture: while the screen is still, the sound fell further and further
/// behind the pictures. It's kept as it is (11 MB a minute) and encoded when a clip is saved.
pub struct Shelf {
    /// What a player needs before the first part.
    pub head: Vec<u8>,
    pub size: (u32, u32),
    pub parts: VecDeque<Part>,
    /// Bytes that aren't a finished part yet.
    pub beside: usize,
    /// 48 kHz stereo, and which frame since the start is the first one here.
    sound: VecDeque<i16>,
    sound_at: u64,
    /// The most to keep: 100 ns, and bytes with those a save still holds.
    length: i64,
    pub most: usize,
    used: Arc<AtomicUsize>,
    /// One of the clips of several screens is made of it: that one waits for its turn, and holds all it has.
    queued: bool,
    /// Why it can't be used any more.
    pub fault: Option<String>,
}

/// The most memory `seconds` of a video of `kbps` with sound can need. A clip begins at a key
/// picture, up to 2 s earlier than asked, and up to 2 s more are on their way.
pub fn most_bytes(seconds: u32, kbps: u32) -> usize {
    (seconds as usize + 4) * (kbps as usize * 125 + RATE as usize * 4)
}

impl Shelf {
    pub fn new(size: (u32, u32), seconds: u32, most: usize) -> Shelf {
        Shelf {
            head: Vec::new(),
            size,
            parts: VecDeque::new(),
            beside: 0,
            sound: VecDeque::new(),
            sound_at: 0,
            length: i64::from(seconds) * SECOND,
            most,
            used: Default::default(),
            queued: false,
            fault: None,
        }
    }

    /// The next part.
    pub fn add(&mut self, bytes: Vec<u8>, start: i64, end: i64, key: Option<i64>) {
        self.used.fetch_add(bytes.len(), Ordering::SeqCst);
        self.push(Part { data: Arc::new(Data { bytes, used: self.used.clone() }), start, end, key });
    }

    /// The last part's picture stands for longer. A key picture is one again, so a clip can begin at
    /// each of these.
    #[cfg(any(target_os = "linux", test))]
    pub fn stands(&mut self, start: i64, end: i64) {
        match self.parts.back().filter(|p| p.key.is_some()).map(|p| p.data.clone()) {
            Some(data) => self.push(Part { data, start, end, key: Some(start) }),
            None => self.add(Vec::new(), start, end, None),
        }
    }

    /// What came in this time is taken away: the last picture before it stands on, without a sound.
    #[cfg(any(target_os = "linux", test))]
    pub fn hide(&mut self, from: i64, until: i64) {
        while self.parts.back().is_some_and(|p| p.start >= from) {
            self.parts.pop_back();
        }
        if let Some(last) = self.parts.back_mut() {
            last.end = until;
        }
        let first = (units(from, RATE).saturating_sub(self.sound_at) as usize * 2).min(self.sound.len());
        self.sound.range_mut(first..).for_each(|s| *s = 0);
    }

    fn push(&mut self, part: Part) {
        self.parts.push_back(part);
        self.drop_old();
    }

    /// The next sound: 48 kHz stereo, without a gap.
    pub fn sound(&mut self, samples: &[i16]) {
        self.sound.extend(samples);
        self.drop_old();
    }

    /// Until when (100 ns) the finished parts have pictures.
    pub fn until(&self) -> i64 {
        self.parts.back().map_or(0, |p| p.end)
    }

    /// The sound is there up to `time`.
    fn heard(&self, time: i64) -> bool {
        self.sound_at + self.sound.len() as u64 / 2 >= units(time, RATE)
    }

    /// Where the part ends that has this time, or the last one.
    fn end_at(&self, time: i64) -> i64 {
        self.parts.iter().map(|p| p.end).find(|end| *end >= time).unwrap_or(self.until())
    }

    /// Pictures and sound are there up to `time`.
    fn covers(&self, time: i64) -> bool {
        self.until() >= time && self.heard(time)
    }

    /// Bytes in memory: the parts kept, those a save holds, the one being written, and the sound.
    pub fn used(&self) -> usize {
        self.used.load(Ordering::SeqCst) + self.rest()
    }

    fn rest(&self) -> usize {
        self.beside + self.head.len() + self.sound.len() * 2
    }

    /// Old parts go once the rest is long enough from a key picture on, or when the bytes don't
    /// fit: then whatever the length. Sound from before the first part goes too. Parts that only a
    /// save still holds may come on top of the limit, up to a quarter of it (64 MB at most): it
    /// lets go of them as it writes, and without this a slow drive would cost all that's kept. A clip that is
    /// `queued` may be there whole.
    pub fn drop_old(&mut self) {
        while let Some(last) = self.parts.back() {
            let second = self.parts.iter().enumerate().skip(1).find_map(|(i, p)| Some((i, p.key?)));
            let enough = second.is_some_and(|(_, key)| last.end - key >= self.length);
            // (All that is held is never less than the parts alone. Those are only counted when it matters: there are
            // thousands of them.)
            let fits = || self.used() <= self.most || bytes(&self.parts) + self.rest() <= self.most && (self.queued || self.used() <= self.most + (self.most / 4).min(64 << 20));
            if !enough && fits() {
                break;
            }
            self.parts.drain(..second.map_or(1, |s| s.0));
        }
        let now = self.sound_at + self.sound.len() as u64 / 2;
        let longest = units(self.length, RATE) + 4 * u64::from(RATE);
        let from = self.parts.front().map_or(0, |p| units(p.start, RATE)).max(now.saturating_sub(longest)).min(now);
        if from > self.sound_at {
            self.sound.drain(..(from - self.sound_at) as usize * 2);
            self.sound_at = from;
        }
    }

    /// Everything a clip up to `upto` needs. The parts are shared, not copied.
    pub fn clip(&self, upto: i64) -> Result<Clip, String> {
        if let Some(why) = &self.fault {
            return Err(why.clone());
        }
        let parts: Vec<_> = self.parts.iter().skip_while(|p| p.key.is_none()).take_while(|p| p.end <= upto).cloned().collect();
        let Some(key) = parts.first().and_then(|p| p.key) else { return Err(crate::faults::NOT_YET[1].into()) };
        let end = parts.last().map_or(0, |p| p.end);
        let at = |t: i64| (units(t, RATE).saturating_sub(self.sound_at) as usize * 2).min(self.sound.len());
        Ok(Clip { head: self.head.clone(), size: self.size, key, sound: self.sound.range(at(key)..at(end)).copied().collect(), parts })
    }
}

/// Bytes of these parts in memory: a picture that still stands is there once.
fn bytes<'a>(parts: impl IntoIterator<Item = &'a Part>) -> usize {
    let mut before = std::ptr::null();
    let new = |p: &&Part| std::mem::replace(&mut before, Arc::as_ptr(&p.data)) != Arc::as_ptr(&p.data);
    parts.into_iter().filter(new).map(|p| p.data.len()).sum()
}

/// The parts of one clip.
pub struct Clip {
    pub head: Vec<u8>,
    pub size: (u32, u32),
    pub parts: Vec<Part>,
    /// 100 ns: where it begins. What's before the first key picture can't be shown.
    pub key: i64,
    /// Its sound, from `key` on.
    pub sound: Vec<i16>,
}

impl Clip {
    /// 100 ns.
    #[cfg(test)]
    pub fn length(&self) -> i64 {
        self.parts.last().map_or(0, |p| p.end) - self.key
    }

    /// Where in its first part it begins (100 ns).
    #[cfg(any(windows, test))]
    pub fn begins(&self) -> i64 {
        self.key - self.parts.first().map_or(0, |p| p.start)
    }
}

/// What replay keeps, and how.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub seconds: u32,
    pub fps: u32,
    pub cursor: bool,
    /// A film for each screen, not only one of the main screen.
    pub all_screens: bool,
    /// A ring around the mouse pointer.
    pub highlight: bool,
    #[cfg(windows)]
    pub hdr: crate::gpu::HdrMode,
    /// How loud the PC's sound is (1.0 = as it is).
    pub volume: f32,
    /// A microphone and how loud it is, None for none. "" is the system's default one.
    pub mic: Option<(String, f32)>,
}

impl Plan {
    /// As these settings want it; None while replay is off.
    pub fn of(s: &Settings) -> Option<Plan> {
        let sound = AudioPlan::of(s);
        s.replay.then(|| Plan {
            seconds: s.replay_seconds.clamp(15, 60),
            fps: s.record_fps.clamp(1, 120),
            cursor: s.record_cursor,
            all_screens: s.replay_all_screens,
            highlight: s.record_highlight,
            #[cfg(windows)]
            hdr: s.hdr_mode,
            volume: sound.desktop_volume,
            // ("None" in the picker: no microphone, whatever the tick says.)
            mic: sound.mic.filter(|_| s.replay_mic).map(|name| (name, sound.mic_volume)),
        })
    }
}

/// Standard quality, whatever recordings use.
fn kbps(area: Rect, fps: u32) -> u32 {
    crate::settings::quality_bitrate_kbps(area.w, area.h, fps, 0)
}

/// The most memory (in MB) replay keeps of this PC's screens, with these settings.
pub fn most_megabytes(s: &Settings) -> usize {
    let mut screens = own::screens();
    if s.replay_all_screens {
        screens.retain(|(_, name)| own::can_film(name));
    } else {
        screens.truncate(1);
    }
    let mut screens: Vec<Rect> = screens.into_iter().map(|s| s.0).collect();
    if screens.is_empty() {
        // (Nobody tells them now.)
        screens.push(crate::capture::virtual_screen());
    }
    let most = |screen: Rect| most_bytes(s.replay_seconds.clamp(15, 60), kbps(crate::rec_native::recorded_area(screen), s.record_fps.clamp(1, 120)));
    screens.into_iter().map(most).sum::<usize>().div_ceil(1_000_000)
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Starting,
    On,
    /// Nothing is kept now, and why. It goes on by itself.
    Waiting(String),
    /// It ended, and why: the person said no to the desktop.
    Over(String),
}

/// Where the pictures and the sound come from. (The tests have their own.)
pub trait World: Send + 'static {
    /// All screens, the main one first: where each is, and its name (another one can have the same size).
    fn screens(&self) -> Vec<(Rect, String)>;
    /// Whether this screen can be filmed at all, by its name.
    fn can_film(&self, _screen: &str) -> bool {
        true
    }
    /// The same PC for the film of the screen with this name. None: of the main one, whichever that is.
    fn of(&self, screen: Option<String>) -> Self
    where
        Self: Sized;
    /// The screen that's filmed.
    fn screen(&self) -> Option<(Rect, String)>;
    /// Since when it's locked. Pictures and sound from then on don't stay.
    fn locked(&self) -> Option<Instant>;
    /// The person doesn't let the screen be read (any more), and isn't asked again.
    fn over(&self) -> Option<String> {
        None
    }
    /// Once it's `called_off`, the person isn't asked any more.
    fn open(&self, area: Rect, plan: &Plan, called_off: &Arc<AtomicBool>) -> Result<Box<dyn Eyes>, String>;
    /// Sound goes to `tx` until what this gives is dropped.
    fn listen(&self, plan: &Plan, clock: Arc<RecClock>, tx: Sender<Chunk>) -> Box<dyn std::any::Any>;
}

/// See `rec_native::Direct`.
pub trait Eyes {
    fn changed(&mut self) -> Option<bool>;
    fn reopen(&mut self) -> bool;
    /// The same screen, of the same size, is at another place now. Whether it can go on with that.
    fn moved(&mut self, to: Rect) -> bool;
    fn ready(&mut self) -> bool;
    fn draw(&mut self) -> Option<Picture>;
    /// What makes video of its pictures, for this shelf.
    fn press(&self, shelf: &Arc<Mutex<Shelf>>, fps: u32, kbps: u32) -> Result<Press, String>;
    /// The next picture is drawn whole: the last ones are gone.
    fn forget(&mut self) {}
    /// The PC is locked, and nothing is read. Now and then.
    fn look_away(&mut self) {}
    /// Now and then: is a game in front?
    fn look_around(&mut self) {}
    /// Nothing more can come from it.
    fn fault(&self) -> Result<(), String> {
        Ok(())
    }
}

/// The sound of one time that's heard, until it's dropped. What's still on its way then is gone too.
struct Ears {
    _open: Box<dyn std::any::Any>,
    heard: Receiver<Chunk>,
}

impl Ears {
    fn new(world: &dyn World, plan: &Plan, clock: &Arc<RecClock>) -> Ears {
        let (tx, heard) = std::sync::mpsc::channel();
        Ears { _open: world.listen(plan, clock.clone(), tx), heard }
    }

    fn give(&self, mixer: &mut Mixer) {
        self.heard.try_iter().for_each(|c| mixer.add(c));
    }
}

/// Hears what the plan wants. `told`: the person knows that the microphone is missing.
pub fn listen(plan: &Plan, clock: Arc<RecClock>, tx: Sender<Chunk>, told: &Arc<AtomicBool>) -> Box<dyn std::any::Any> {
    let mic = plan.mic.clone().map(|(name, volume)| (Source::Microphone(name), volume));
    let sources = std::iter::once((Source::Desktop, plan.volume)).chain(mic).collect();
    Box::new(crate::audio::listen(sources, clock, tx, told.clone()))
}

/// What one run of the engine keeps. A save holds it too, so it can end meanwhile.
#[derive(Clone)]
struct Kept {
    shelf: Arc<Mutex<Shelf>>,
    clock: Arc<RecClock>,
}

struct Own {
    stop: Arc<AtomicBool>,
    /// A save waits for the newest pictures.
    hurry: AtomicBool,
    kept: Mutex<Option<Kept>>,
    state: Mutex<State>,
}

pub fn open<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Own {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn say(&self, s: State) {
        *open(&self.state) = s;
    }

    /// Wait so long, or until it's switched off.
    fn rest(&self, time: Duration) {
        let until = Instant::now() + time;
        while !self.stopped() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20).min(time));
        }
    }
}

/// Replay of one screen while it's on: its last seconds stay in memory. Dropping it switches it
/// off, and nothing is left.
pub struct Replay {
    own: Arc<Own>,
    thread: Option<JoinHandle<()>>,
}

impl Replay {
    fn on(plan: Plan, world: impl World) -> Result<Replay, String> {
        let own = Arc::new(Own { stop: Default::default(), hurry: false.into(), kept: Mutex::new(None), state: Mutex::new(State::Starting) });
        let own2 = own.clone();
        let thread = std::thread::Builder::new().name("replay".into()).spawn(move || keep_going(&plan, &world, &own2)).map_err(|e| e.to_string())?;
        crate::applog::line("Replay on.");
        Ok(Replay { own, thread: Some(thread) })
    }

    pub fn state(&self) -> State {
        open(&self.own.state).clone()
    }

    /// It ends by itself, without anybody waiting for it, and nobody has to answer for it any more.
    fn leave(&self) {
        self.own.stop.store(true, Ordering::SeqCst);
        own::take_back(&self.own.stop);
    }

    fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    /// Switch it off, and wait until then at most.
    fn end(&mut self, until: Instant) {
        self.leave();
        let Some(t) = self.thread.take() else { return };
        while !t.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        let ended = t.is_finished() && t.join().is_ok();
        crate::applog::line(if ended { "Replay off." } else { "Replay off, but its thread has not ended." });
    }

    /// Saves clips, on a thread of its own: replay goes on meanwhile, or can be switched off.
    fn saver(&self) -> Saver {
        Saver(self.own.clone())
    }
}

/// A stuck driver or sound service must not hold up who ends replay: after this it ends by itself.
const PATIENCE: Duration = Duration::from_secs(5);

impl Drop for Replay {
    fn drop(&mut self) {
        self.end(Instant::now() + PATIENCE);
    }
}

/// Run after run, until it's switched off. After a fault the next one waits longer and longer.
fn keep_going(plan: &Plan, world: &dyn World, own: &Own) {
    const LONGEST: u64 = 10;
    let (mut wait, mut told) = (0, false);
    while !own.stopped() {
        let from = Instant::now();
        // (One that broke off starts again too, a while later.)
        let ended = crate::faults::run(crate::faults::Code::Replay, || run(plan, world, own)).unwrap_or_else(|| Err("It stopped unexpectedly.".into()));
        *open(&own.kept) = None;
        if own.stopped() {
            return;
        }
        if from.elapsed() > Duration::from_secs(60) {
            (wait, told) = (0, false);
        }
        if let Some(why) = world.over() {
            return own.say(State::Over(why));
        }
        match ended {
            Ok(()) => {
                own.say(State::Starting);
                own.rest(Duration::from_millis(200));
            }
            Err(why) => {
                own.say(State::Waiting(why.clone()));
                if world.locked().is_some() {
                    own.rest(Duration::from_secs(1));
                    continue;
                }
                // (Most are over at once: another screen, a graphics card that starts again. And a screen that is
                // switched off is none.)
                if wait == LONGEST && world.screen().is_some() && !std::mem::replace(&mut told, true) {
                    crate::faults::report(crate::faults::Code::Replay, why);
                }
                wait = (wait * 2).clamp(1, LONGEST);
                own.rest(Duration::from_secs(wait));
            }
        }
    }
}

/// Read, encode and keep, until it's switched off or has to start again (Ok: at once), as after
/// another screen size.
fn run(plan: &Plan, world: &dyn World, own: &Own) -> Result<(), String> {
    const LOOK: Duration = Duration::from_millis(250);
    /// Unreadable for so long: maybe the screen's output is another one now.
    const AFRESH: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
    const KEY: Duration = Duration::from_secs(2);
    if world.locked().is_some() {
        return Err("The PC is locked.".into());
    }
    let _session = mf::Session::start()?;
    let mut screen = world.screen().ok_or("The screen isn't there.")?;
    let mut area = crate::rec_native::recorded_area(screen.0);
    let fps = plan.fps.clamp(1, 120);
    let kbps = kbps(area, fps);
    let mut eyes = world.open(area, plan, &own.stop)?;
    let size = (area.w as u32, area.h as u32);
    let shelf = Arc::new(Mutex::new(Shelf::new(size, plan.seconds, most_bytes(plan.seconds, kbps))));
    let mut press = eyes.press(&shelf, fps, kbps)?;
    let clock = Arc::new(RecClock::default());
    let tracks = 1 + usize::from(plan.mic.is_some());
    let mut mixer = Mixer::new(tracks);
    let mut ears: Option<Ears> = None;
    let mut pace = Pace::new(Duration::from_nanos(1_000_000_000 / u64::from(fps)));
    let mut pending: Option<(Picture, i64)> = None;
    let (mut last_time, mut last_taken, mut key_at): (i64, Option<Instant>, Option<Instant>) = (-1, None, None);
    let mut lost: Option<Instant> = None;
    let mut tried = Instant::now();
    let (mut turn, mut looked) = (Instant::now(), None::<Instant>);
    // When the time stopped for a lock, and since when that was there.
    let mut lock: Option<(Instant, Instant)> = None;
    while !own.stopped() {
        pace.wait();
        if turn.elapsed() > SLEPT {
            // (What's kept is from before.)
            return Ok(());
        }
        turn = Instant::now();
        if looked.is_none_or(|at| at.elapsed() >= LOOK) {
            looked = Some(turn);
            let since = world.locked();
            if since.is_some() && lock.is_none() {
                clock.set_paused(true);
                // All that was heard up to now, and nothing for later.
                if let Some(ears) = ears.take() {
                    ears.give(&mut mixer);
                }
                let sound = mixer.take(units(clock.ticks(), RATE) + Mixer::WAIT);
                open(&shelf).sound(&sound);
                mixer = Mixer::starting(tracks, mixer.at());
                eyes.forget();
            }
            // (It's noticed a moment late, and can turn out to be older still.)
            if let Some(since) = since.filter(|since| lock.is_none_or(|(_, known)| *since < known)) {
                let noticed = lock.map_or(lost.unwrap_or(turn), |(noticed, _)| noticed);
                lock = Some((noticed, since));
                let now = clock.ticks();
                let from = (now - (noticed.saturating_duration_since(since).as_nanos() / 100) as i64).max(0);
                if from < now {
                    if let Some((p, pt)) = pending.take().filter(|p| p.1 < from) {
                        press.write(p, pt, from - pt)?;
                    }
                    press.hide(from, now)?;
                }
            }
            if since.is_none() {
                lock = None;
            }
            if let Some(now) = world.screen().filter(|now| lock.is_none() && *now != screen) {
                // (One beside it came or went. What's kept stays.)
                let only_moved = (now.0.w, now.0.h, &now.1) == (screen.0.w, screen.0.h, &screen.1);
                if !only_moved || !eyes.moved(now.0) {
                    return Ok(());
                }
                screen = now;
                area = crate::rec_native::recorded_area(screen.0);
            }
        }
        let locked = lock.is_some();
        let seen = if locked { None } else { eyes.changed() };
        let Some(changed) = seen else {
            // Locked, a Windows prompt, a mode change: the time stands still, and after a moment
            // the sound (with the microphone) is closed too.
            clock.set_paused(true);
            let since = *lost.get_or_insert_with(|| {
                tried = turn;
                turn
            });
            if since.elapsed() > Duration::from_secs(1) || locked {
                if let Some(ears) = ears.take() {
                    ears.give(&mut mixer);
                }
                own.say(State::Waiting(if locked { "The PC is locked." } else { "The screen can't be read now." }.into()));
            }
            eyes.fault()?;
            if locked {
                eyes.look_away();
                tried = turn;
            } else if eyes.reopen() {
                // (That can wait for the person. The PC didn't sleep.)
                turn = Instant::now();
                continue;
            } else if let Some(why) = world.over() {
                return Err(why);
            } else if tried.elapsed() > AFRESH {
                // (While Windows asks for an administrator a new one can't be opened either: what's
                // kept stays.)
                tried = Instant::now();
                if world.open(area, plan, &own.stop).is_ok() {
                    return Ok(());
                }
            }
            own.rest(Duration::from_millis(250));
            continue;
        };
        if lost.take().is_some() {
            clock.set_paused(false);
            (last_taken, key_at) = (None, None);
        }
        if let Some(ears) = &ears {
            ears.give(&mut mixer);
        }
        let sound = mixer.take(units(clock.ticks(), RATE));
        if !sound.is_empty() {
            open(&shelf).sound(&sound);
        }
        let due = last_taken.is_none_or(|at| at.elapsed() >= REFRESH_AT_LEAST) || own.hurry.load(Ordering::SeqCst);
        if !eyes.ready() || !(changed || due) {
            continue;
        }
        // (Now, not once it's drawn: a large picture takes long enough to be late for its sound.)
        let seen = clock.ticks();
        let Some(picture) = eyes.draw() else {
            // (What changed is still to come.)
            last_taken = None;
            continue;
        };
        // The time begins with the first picture.
        clock.begin();
        if ears.is_none() {
            ears = Some(Ears::new(world, plan, &clock));
            *open(&own.kept) = Some(Kept { shelf: shelf.clone(), clock: clock.clone() });
            own.say(State::On);
        }
        let t = if last_time < 0 { 0 } else { seen.max(last_time + 1) };
        (last_time, last_taken) = (t, Some(Instant::now()));
        // Each picture is written once the next one is there, and lasts until then.
        if let Some((p, pt)) = pending.replace((picture, t)) {
            if key_at.is_none_or(|at| at.elapsed() >= KEY) {
                key_at = Some(Instant::now());
                press.key_picture();
                eyes.look_around();
                if let Some(why) = &open(&shelf).fault {
                    return Err(why.clone());
                }
            }
            press.write(p, pt, t - pt)?;
        }
    }
    Ok(())
}

/// A clip that was saved.
#[derive(Debug)]
pub struct Saved {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
}

/// Saves what replay keeps of one screen (see `Replay::saver`).
struct Saver(Arc<Own>);

impl Saver {
    /// The size of what's kept now.
    fn size(&self) -> Option<(u32, u32)> {
        open(&self.0.kept).as_ref().map(|k| open(&k.shelf).size)
    }

    /// Why nothing is kept now.
    fn waiting(&self) -> Option<String> {
        match &*open(&self.0.state) {
            State::Waiting(why) => Some(why.clone()),
            // (What the person said ends all films. This is one alone.)
            State::Over(_) => Some("The desktop gives no pictures of it.".into()),
            _ => None,
        }
    }

    #[cfg(test)]
    fn save_or(&self, to: &Path, others: &[PathBuf]) -> Result<Saved, String> {
        save_all(&[(self, to.into())], others).remove(0)
    }
}

/// The last seconds of these screens, each as a video: its path, or another free name or folder when that
/// one can't be used. All end at this moment. One that fails doesn't keep the others. Takes a moment.
fn save_all(films: &[(&Saver, PathBuf)], others: &[PathBuf]) -> Vec<Result<Saved, String>> {
    let _saving = match SAVING.try_lock() {
        Ok(s) => s,
        Err(TryLockError::Poisoned(s)) => s.into_inner(),
        Err(TryLockError::WouldBlock) => return films.iter().map(|_| Err(crate::faults::NOT_YET[0].into())).collect(),
    };
    // Up to this moment: the newest pictures are still in the encoder.
    let until = Instant::now() + Duration::from_millis(1500);
    let kept: Vec<_> = films.iter().map(|(film, _)| {
        let kept = open(&film.0.kept).clone();
        film.0.hurry.store(kept.is_some(), Ordering::SeqCst);
        kept.map(|k| (k.clock.ticks(), k))
    }).collect();
    let wait = |until: Instant, there: &dyn Fn() -> bool| {
        while !there() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    for ((film, _), kept) in films.iter().zip(&kept) {
        let Some((now, kept)) = kept else { continue };
        // (Nothing more comes from one that can't see its screen.)
        wait(until, &|| open(&kept.shelf).covers(*now) || film.0.stopped() || film.waiting().is_some());
        film.0.hurry.store(false, Ordering::SeqCst);
    }
    let clips: Vec<Result<_, String>> = films.iter().zip(kept).map(|((film, _), kept)| {
        let (now, kept) = kept.ok_or(crate::faults::NOT_YET[1])?;
        // Sound comes a little after the pictures, up to 0.2 s with a silent source (a microphone
        // that's gone): it's waited for, so the clip doesn't end without it.
        let end = open(&kept.shelf).end_at(now);
        wait(Instant::now() + Duration::from_millis(400), &|| open(&kept.shelf).heard(end) || film.0.stopped());
        let mut shelf = open(&kept.shelf);
        let clip = shelf.clip(end)?;
        shelf.queued = films.len() > 1;
        drop(shelf);
        Ok((clip, kept.shelf))
    }).collect();
    films.iter().zip(clips).map(|((_, to), clip)| {
        let (clip, shelf) = clip?;
        let (width, height) = clip.size;
        let made = make(clip, to, others);
        open(&shelf).queued = false;
        Ok(Saved { path: made?, width, height })
    }).collect()
}

/// No folder has room for it. What replay keeps stays there.
pub const NO_ROOM: &str = "There is no room for the replay in";

/// One save at a time: another would use the same working files, also one from before an off and on.
static SAVING: Mutex<()> = Mutex::new(());

/// The working files of a save, beside its clip.
const WORKING: [&str; 2] = ["sharecrab-replay-parts.mp4", by_kind("sharecrab-replay.mp4", "sharecrab-replay.webm")];

fn clean(folder: &Path) {
    for name in WORKING {
        // (It shows the screen: a virus scanner that reads it doesn't keep it there.)
        let _ = when_free(LONG_WAIT, crate::os::files::used, || std::fs::remove_file(folder.join(name)));
    }
}

/// Delete the working files a crash left where clips go: a clip nobody knows of must not stay.
pub fn clean_up(s: &Settings) {
    let root = s.screenshots_root();
    let now = root.join(crate::naming::expand_folder(&s.subfolder_pattern, None));
    // As deep as the pattern goes.
    let mut folders = vec![root.clone()];
    let mut level = folders.clone();
    for _ in 0..now.strip_prefix(&root).map_or(1, |p| p.components().count()) {
        let inside = |f: &PathBuf| std::fs::read_dir(f).into_iter().flatten().flatten();
        level = level.iter().flat_map(inside).filter(|f| f.file_type().is_ok_and(|t| t.is_dir())).map(|f| f.path()).collect();
        folders.extend(level.iter().cloned());
    }
    for folder in folders.into_iter().chain([now]).chain(crate::tasks::other_folders()) {
        let _saving = open(&SAVING);
        clean(&folder);
    }
}

fn make(clip: Clip, to: &Path, others: &[PathBuf]) -> Result<PathBuf, String> {
    let own = to.parent().unwrap_or(Path::new(""));
    // The parts and the clip are there at once.
    let needed = bytes(&clip.parts) as u64 * 2 + clip.sound.len() as u64;
    let folder = std::iter::once(own)
        .chain(others.iter().map(|o| o.as_path()))
        .find(|f| crate::savefile::takes(f, needed))
        .ok_or_else(|| format!("{NO_ROOM} {}.", own.display()))?;
    let done = write_in(clip, folder, to.file_stem().unwrap_or_default());
    clean(folder);
    done.map_err(|e| format!("The replay couldn't be saved: {e}"))
}

fn write_in(clip: Clip, folder: &Path, name: &std::ffi::OsStr) -> Result<PathBuf, String> {
    let _session = mf::Session::start()?;
    let [parts, whole] = WORKING.map(|n| folder.join(n));
    own::write(clip, &parts, &whole)?;
    // Nothing about this PC or the time in the file. (Sharecrab's own WebM has nothing of that.)
    if !WEBM_ONLY {
        // (Without that the clip is still worth more than none.)
        if let Err(e) = crate::mp4meta::clean_file(&whole) {
            crate::applog::line(&format!("A replay's file details not cleared: {e}"));
        }
    }
    let _ = std::fs::remove_file(parts);
    // (Its name isn't on the drive before all of it is. When that can't be made sure, it's saved all the same.)
    let sure = std::fs::OpenOptions::new().write(true).open(&whole).and_then(|f| f.sync_all());
    if let Err(e) = sure {
        crate::applog::line(&format!("A replay isn't surely on the drive yet: {e}"));
    }
    place(&whole, folder, &name.to_string_lossy(), LONG_WAIT).map_err(|e| e.to_string())
}

/// The clip gets its name. A program that reads it for longer than `wait` leaves the working file to `clean`.
fn place(whole: &Path, folder: &Path, name: &str, wait: std::time::Duration) -> std::io::Result<PathBuf> {
    // (Asked anew each time: another file can get the name meanwhile.)
    let put = |how: &dyn Fn(&Path) -> std::io::Result<()>| {
        let _only = crate::os::files::Placing::start(&folder.join(format!("{name}.{RECORDED}")));
        let to = crate::naming::free_path(folder, name, RECORDED);
        how(&to).map(|()| to)
    };
    when_free(wait, crate::os::files::used, || put(&|to| std::fs::rename(whole, to)))
        .or_else(|_| put(&|to| std::fs::copy(whole, to).map(drop).inspect_err(|_| _ = std::fs::remove_file(to))))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A clip's file name.
    fn named(name: &str) -> String {
        format!("{name}.{RECORDED}")
    }
    use crate::sys::replay::tests::{memory, Easel};

    /// A clip goes over no other file, and one that a program reads for long is copied.
    #[test]
    fn a_clip_that_is_read_for_long_is_kept() {
        let dir = std::env::temp_dir().join(format!("sharecrab-clip-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let whole = dir.join(WORKING[1]);
        std::fs::write(&whole, b"a clip").unwrap();
        std::fs::write(dir.join(named("clip")), b"another").unwrap();
        // (1: others may only read.)
        #[cfg(windows)]
        let reads = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 1).open(&whole).unwrap();
        let to = place(&whole, &dir, "clip", std::time::Duration::ZERO).unwrap();
        #[cfg(windows)]
        drop(reads);
        clean(&dir);
        assert_eq!((to.file_name().unwrap().to_str().unwrap(), std::fs::read(&to).unwrap()), (named("clip (1)").as_str(), b"a clip".to_vec()));
        assert!(std::fs::read(dir.join(named("clip"))).unwrap() == b"another" && !whole.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Replay hears the chosen microphone only with its tick, and choosing one never adds the tick.
    #[test]
    fn a_plan_follows_the_settings() {
        let mut s = Settings { record_mic: "Mine".into(), mic_volume: 50, record_fps: 60, video_quality: 2, ..Default::default() };
        assert_eq!(Plan::of(&s), None);
        s.replay = true;
        let plan = Plan::of(&s).unwrap();
        assert_eq!((plan.seconds, plan.fps, plan.mic), (30, 60, None));
        s.replay_mic = true;
        assert_eq!(Plan::of(&s).unwrap().mic, Some(("Mine".into(), 0.5)));
        // "None": no microphone, also with the tick still saved.
        s.record_mic.clear();
        assert_eq!(Plan::of(&s).unwrap().mic, None);
        s.set_record_mic(crate::settings::DEFAULT_MIC.into());
        assert_eq!((s.replay_mic, Plan::of(&s).unwrap().mic), (false, None));
        s.replay_mic = true;
        assert_eq!(Plan::of(&s).unwrap().mic, Some((String::new(), 0.5)));
        s.set_record_mic("Mine".into());
        assert!(s.replay_mic, "another microphone keeps the tick");
        s.set_record_mic(String::new());
        assert!(!s.replay_mic);
        s.replay_seconds = 36_000;
        assert_eq!(Plan::of(&s).unwrap().seconds, 60);
    }

    /// A key picture that still stands takes its memory once, however long, and a clip can begin at
    /// each time it's kept again.
    #[test]
    fn a_still_picture_is_kept_once() {
        let mut s = Shelf::new((640, 360), 10, 1 << 20);
        s.add(vec![1; 1000], 0, SECOND, Some(0));
        (1..600).for_each(|i| s.stands(i * SECOND, (i + 1) * SECOND));
        assert_eq!((s.used(), bytes(&s.parts)), (1000, 1000));
        let c = s.clip(i64::MAX).unwrap();
        assert_eq!((c.key, c.length()), (590 * SECOND, 10 * SECOND));
        // What follows it builds on it. Another picture stands too, but no clip begins there.
        s.add(vec![2; 100], 600 * SECOND, 601 * SECOND, None);
        s.stands(601 * SECOND, 602 * SECOND);
        assert_eq!((s.used(), s.parts.back().unwrap().key), (1100, None));
        s.add(vec![3; 1000], 602 * SECOND, 603 * SECOND, Some(602 * SECOND));
        (603..613).for_each(|i| s.stands(i * SECOND, (i + 1) * SECOND));
        drop(c);
        assert_eq!(s.used(), 1000);
    }

    /// A clip that waits for its turn costs nothing of what's kept since, and one that's written slowly may cost some of
    /// it.
    #[test]
    fn a_clip_that_waits_leaves_the_rest() {
        let mut s = Shelf::new((640, 360), 10, 12_000);
        let ten_more = |s: &mut Shelf| {
            let from = s.until() / SECOND;
            (from..from + 10).for_each(|i| s.add(vec![1; 1000], i * SECOND, (i + 1) * SECOND, Some(i * SECOND)));
            s.parts.len()
        };
        assert_eq!(ten_more(&mut s), 10);
        let clip = s.clip(i64::MAX).unwrap();
        s.queued = true;
        assert_eq!(ten_more(&mut s), 10);
        drop(clip);
        let clip = s.clip(i64::MAX).unwrap();
        s.queued = false;
        assert!(ten_more(&mut s) < 10);
        drop(clip);
        assert_eq!(ten_more(&mut s), 10);
    }

    /// What a crash left goes, wherever a clip can be, and nothing else.
    #[test]
    fn a_crash_leaves_no_clip() {
        let root = folder();
        let month = root.join("26").join("11");
        std::fs::create_dir_all(&month).unwrap();
        for f in [&root, &month] {
            for name in [WORKING[0], WORKING[1], "mine.mp4"] {
                std::fs::write(f.join(name), "x").unwrap();
            }
        }
        clean_up(&Settings { screenshots_folder: root.display().to_string(), subfolder_pattern: r"%y\%mo".into(), ..Default::default() });
        assert_eq!((files(&root), files(&month)), (vec!["26".to_string(), "mine.mp4".into()], vec!["mine.mp4".to_string()]));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The whole way in small: pictures through the encoder into memory, the oldest dropped, and
    /// a normal MP4 from the rest, with its sound.
    #[test]
    fn a_clip_plays() {
        plays(320, 240, Easel::new);
    }

    /// Without a graphics card, replay's pictures are drawn and encoded by the processor.
    #[test]
    #[cfg(windows)]
    fn a_clip_plays_without_a_graphics_card() {
        plays(320, 240, |size| Easel::on(crate::os::card::without_a_card(), size));
    }

    /// H.264 can't have a screen that is so wide.
    #[test]
    #[cfg(windows)]
    fn a_clip_of_a_very_wide_screen_plays() {
        let _s = mf::Session::start().unwrap();
        let (dir, w, h) = (folder(), 5120, 360);
        // (Not every PC has an encoder for H.265.)
        let can = mf::Writer::new(&dir.join("can.mp4"), w, h, 30, 4000, 0).map(drop);
        let _ = std::fs::remove_dir_all(dir);
        match can {
            Ok(()) => plays(w, h, Easel::new),
            Err(e) => println!("skipped: {e}"),
        }
    }

    fn plays(w: u32, h: u32, easel: fn((u32, u32)) -> Result<Easel, String>) {
        let fps = 30i64;
        let _s = mf::Session::start().unwrap();
        let shelf = Arc::new(Mutex::new(Shelf::new((w, h), 2, 50 << 20)));
        let mut easel = easel((w, h)).unwrap();
        let mut press = easel.press(&shelf, fps as u32, 4000).unwrap();
        for i in 0..8 * fps {
            // (Not quite even, as real ones are.)
            let at = |i: i64| i * SECOND / fps + i % 7 * 1111;
            if i % fps == 0 {
                press.key_picture();
            }
            open(&shelf).sound(&vec![1000; 96_000 / fps as usize]);
            press.write(easel.paint((i % fps * 8) as u8).unwrap(), at(i), at(i + 1) - at(i)).unwrap();
        }
        drop(press);
        let clip = open(&shelf).clip(i64::MAX).unwrap();
        let (key, length) = (clip.key, clip.length());
        println!("begins {}, lasts {length}, {} bytes", clip.begins(), bytes(&clip.parts));
        assert!((2 * SECOND..=4 * SECOND).contains(&length), "{length}");
        let dir = folder();
        let out = dir.join(named("clip"));
        own::write(clip, &dir.join("parts.mp4"), &out).unwrap();
        let made = mf::duration(&out).unwrap();
        assert!((made - length).abs() < 300_000, "{made} for {length}");
        let (mut greys, mut heard) = (Vec::new(), 0);
        mf::play_for(&Default::default(), &out, 0.0, |t, o| {
            match o {
                // (In the middle: the edge has what tells the pictures apart.)
                crate::playback::Output::Picture { bgra, .. } => greys.push((t, bgra[((h / 2 * w + w / 2) * 4) as usize])),
                crate::playback::Output::Sound(a) => heard += a.samples.len() / 2,
                _ => {}
            }
            true
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(greys[0].0 < 0.001, "{:?}", greys[0]);
        // Each picture is there at its own time.
        for (t, grey) in &greys {
            // (A WebM has whole milliseconds.)
            let i = ((key as f64 / 1e7 + t) * fps as f64 + 0.05) as i64;
            assert!((i % fps * 8 - i64::from(*grey)).abs() < 5, "picture {i} at {t}: {grey}");
        }
        assert_eq!(greys.len() as i64, (length * fps + SECOND / 2) / SECOND);
        assert!((heard as i64 - units(length, RATE) as i64).abs() < 3000, "{heard} frames of sound");
    }

    /// A made-up PC: its screen and its sound have a flash and a tone in the first 0.1 s of each
    /// second of the kept time.
    #[derive(Clone, Default)]
    pub struct Fake(Arc<Knobs>, Arc<Mutex<Vec<Told>>>, FollowsMain);

    /// Of several screens it's the main one, whichever that is.
    type FollowsMain = bool;

    /// A screen of it: its place, its name, and its own knobs.
    type Told = ((Rect, String), Arc<Knobs>);

    pub struct Knobs {
        screen: Mutex<(Rect, String)>,
        still: AtomicBool,
        locked: AtomicBool,
        /// The lock was there before anyone noticed.
        since: Mutex<Option<Instant>>,
        /// The screen can't be read.
        dark: AtomicBool,
        /// After a lock or that it has to be opened again.
        gone: AtomicBool,
        /// A new output can be opened, the old one can't.
        replaced: AtomicBool,
        broken: AtomicBool,
        /// Something changes once.
        changes: AtomicBool,
        /// So many of the next pictures can't be drawn.
        refuses: AtomicUsize,
        drawn: AtomicUsize,
        /// The microphone is gone.
        unplugged: AtomicBool,
        opened: AtomicUsize,
        listening: Arc<AtomicUsize>,
        clock: Mutex<Option<Arc<RecClock>>>,
    }

    impl Default for Knobs {
        fn default() -> Self {
            Knobs {
                screen: Mutex::new((Rect { x: 0, y: 0, w: 640, h: 360 }, "1".into())),
                still: false.into(),
                locked: false.into(),
                since: Mutex::new(None),
                dark: false.into(),
                gone: false.into(),
                replaced: false.into(),
                broken: false.into(),
                changes: false.into(),
                refuses: 0.into(),
                drawn: 0.into(),
                unplugged: false.into(),
                opened: 0.into(),
                listening: Default::default(),
                clock: Mutex::new(None),
            }
        }
    }

    struct FakeEyes {
        knobs: Arc<Knobs>,
        easel: Easel,
    }

    struct FakeEars(Arc<AtomicBool>, Option<JoinHandle<()>>);

    impl Drop for FakeEars {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
            let _ = self.1.take().unwrap().join();
        }
    }

    /// For the tests with several screens (`films`).
    impl Fake {
        pub fn with(screens: &[(&str, i32, i32, i32)]) -> Fake {
            let pc = Fake::default();
            screens.iter().for_each(|(name, x, w, h)| pc.plug_in(name, *x, *w, *h));
            pc
        }

        pub fn plug_in(&self, name: &str, x: i32, w: i32, h: i32) {
            let screen = (Rect { x, y: 0, w, h }, name.to_string());
            let knobs = Knobs { screen: Mutex::new(screen.clone()), ..Default::default() };
            open(&self.1).push((screen, Arc::new(knobs)));
        }

        pub fn screen_of(&self, name: &str) -> Fake {
            self.of(Some(name.into()))
        }

        pub fn make_main(&self, name: &str) {
            open(&self.1).sort_by_key(|((_, own), _)| own != name);
        }

        pub fn move_to(&self, name: &str, x: i32) {
            for ((place, own), knobs) in open(&self.1).iter_mut().filter(|((_, own), _)| own == name) {
                place.x = x;
                *open(&knobs.screen) = (*place, own.clone());
            }
        }

        pub fn unplug(&self, name: &str) {
            open(&self.1).retain(|((_, own), _)| own != name);
        }

        pub fn unplug_all(&self) -> Vec<Told> {
            std::mem::take(&mut open(&self.1))
        }

        pub fn plug_back(&self, screens: Vec<Told>) {
            *open(&self.1) = screens;
        }

        /// It can't be read.
        pub fn darken(&self, dark: bool) {
            self.0.dark.store(dark, Ordering::SeqCst);
        }

        pub fn break_it(&self, broken: bool) {
            self.0.broken.store(broken, Ordering::SeqCst);
        }
    }

    impl Replay {
        /// What it keeps now.
        pub fn kept_now(&self) -> std::sync::Weak<Mutex<Shelf>> {
            Arc::downgrade(&open(&self.own.kept).as_ref().unwrap().shelf)
        }
    }

    impl World for Fake {
        fn screens(&self) -> Vec<(Rect, String)> {
            open(&self.1).iter().map(|s| s.0.clone()).collect()
        }
        fn of(&self, screen: Option<String>) -> Fake {
            let screens = open(&self.1);
            let found = screens.iter().find(|((_, own), _)| Some(own) == screen.as_ref());
            Fake(found.map_or(self.0.clone(), |s| s.1.clone()), self.1.clone(), screen.is_none())
        }
        fn screen(&self) -> Option<(Rect, String)> {
            let main = self.2.then(|| open(&self.1).first().map(|s| s.0.clone())).flatten();
            Some(main.unwrap_or_else(|| open(&self.0.screen).clone()))
        }
        fn locked(&self) -> Option<Instant> {
            let locked = self.0.locked.load(Ordering::SeqCst);
            self.0.gone.fetch_or(locked, Ordering::SeqCst);
            locked.then(|| open(&self.0.since).unwrap_or_else(Instant::now))
        }
        fn open(&self, area: Rect, _: &Plan, _: &Arc<AtomicBool>) -> Result<Box<dyn Eyes>, String> {
            if self.0.broken.load(Ordering::SeqCst) {
                return Err("no graphics card".into());
            }
            if self.0.dark.load(Ordering::SeqCst) && !self.0.replaced.load(Ordering::SeqCst) {
                return Err("dark".into());
            }
            self.0.opened.fetch_add(1, Ordering::SeqCst);
            self.0.gone.store(false, Ordering::SeqCst);
            Ok(Box::new(FakeEyes { knobs: self.0.clone(), easel: Easel::new((area.w as u32, area.h as u32))? }))
        }
        fn listen(&self, plan: &Plan, clock: Arc<RecClock>, tx: Sender<Chunk>) -> Box<dyn std::any::Any> {
            *open(&self.0.clock) = Some(clock.clone());
            let stop = Arc::new(AtomicBool::new(false));
            let (stop2, listening, mic, knobs) = (stop.clone(), self.0.listening.clone(), plan.mic.is_some(), self.0.clone());
            listening.fetch_add(1, Ordering::SeqCst);
            let job = move || {
                let mut at = units(clock.ticks(), RATE);
                while !stop2.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                    let now = units(clock.ticks(), RATE);
                    if now > at && !clock.paused() {
                        let samples = (at..now).flat_map(|i| [if i % 48_000 < 4800 { (i as f32 * 0.1).sin() * 10_000.0 } else { 0.0 } as i16; 2]).collect();
                        let _ = tx.send(Chunk { track: 0, start: at, samples });
                        // The microphone hears a quiet hum all the time.
                        if mic && !knobs.unplugged.load(Ordering::SeqCst) {
                            let samples = (at..now).flat_map(|i| [((i as f32 * 0.05).sin() * 2000.0) as i16; 2]).collect();
                            let _ = tx.send(Chunk { track: 1, start: at, samples });
                        }
                        at = now;
                    }
                }
                listening.fetch_sub(1, Ordering::SeqCst);
            };
            Box::new(FakeEars(stop, Some(std::thread::spawn(job))))
        }
    }

    impl Eyes for FakeEyes {
        fn changed(&mut self) -> Option<bool> {
            self.knobs.gone.fetch_or(self.knobs.dark.load(Ordering::SeqCst), Ordering::SeqCst);
            (!self.knobs.gone.load(Ordering::SeqCst)).then(|| self.knobs.changes.swap(false, Ordering::SeqCst) || !self.knobs.still.load(Ordering::SeqCst))
        }
        fn reopen(&mut self) -> bool {
            let dark = self.knobs.dark.load(Ordering::SeqCst);
            self.knobs.gone.store(dark, Ordering::SeqCst);
            !dark
        }
        fn moved(&mut self, _: Rect) -> bool {
            true
        }
        fn ready(&mut self) -> bool {
            true
        }
        fn draw(&mut self) -> Option<Picture> {
            if self.knobs.refuses.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok() {
                return None;
            }
            self.knobs.drawn.fetch_add(1, Ordering::SeqCst);
            // How bright the flash is says how long after its second this picture was taken (1 step
            // for 2 ms, 255 is on the dot): a busy PC takes some late, and `watch` allows for that.
            let into = open(&self.knobs.clock).as_ref().map(|c| c.ticks() % SECOND).filter(|t| *t < SECOND / 10);
            let level = into.map_or(20, |t| 255 - (t / (SECOND / 500)) as u8);
            self.easel.paint(level)
        }
        fn press(&self, shelf: &Arc<Mutex<Shelf>>, fps: u32, kbps: u32) -> Result<Press, String> {
            self.easel.press(shelf, fps, kbps)
        }
    }

    pub fn plan(seconds: u32) -> Plan {
        let s = Settings { replay: true, record_fps: 60, record_cursor: true, ..Default::default() };
        Plan { seconds, ..Plan::of(&s).unwrap() }
    }

    pub fn until(what: &str, mut is: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !is() {
            assert!(Instant::now() < end, "not in time: {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn folder() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sharecrab-replay-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// (Only one save goes at a time, and other tests save too.)
    fn save(s: &Saver, to: &Path) -> Saved {
        loop {
            match s.save_or(to, &[]) {
                Err(e) if e.contains("still being saved") => std::thread::sleep(Duration::from_millis(5)),
                saved => return saved.unwrap(),
            }
        }
    }

    pub fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    /// A change whose picture couldn't be drawn is there with the next one, not only when a still screen is read again.
    #[test]
    fn a_change_waits_for_no_refresh() {
        let pc = Fake::default();
        pc.0.still.store(true, Ordering::SeqCst);
        let _r = Replay::on(plan(2), pc.clone()).unwrap();
        let drawn = || pc.0.drawn.load(Ordering::SeqCst);
        // (Of three tries the quickest: a busy PC can be late.)
        let quickest = (0..3).map(|_| {
            let before = drawn();
            until("a picture of the still screen", || drawn() > before);
            let before = drawn();
            pc.0.refuses.store(1, Ordering::SeqCst);
            pc.0.changes.store(true, Ordering::SeqCst);
            let from = Instant::now();
            until("the change", || drawn() > before);
            from.elapsed()
        });
        let quickest = quickest.min().unwrap();
        assert!(quickest < Duration::from_millis(250), "{quickest:?}");
    }

    #[test]
    fn saves_the_last_seconds() {
        let pc = Fake::default();
        let r = Replay::on(plan(2), pc.clone()).unwrap();
        // (Another test can save at this moment.)
        until("the answer", || r.state() == State::On || r.saver().save_or(Path::new("x.mp4"), &[]).unwrap_err().contains("nothing"));
        until("the start", || r.state() == State::On);
        std::thread::sleep(Duration::from_secs(5));
        let dir = folder();
        let to = dir.join(named("a"));
        let from = Instant::now();
        let saver = r.saver();
        // While one save goes, another is turned away.
        let going = open(&SAVING);
        assert!(saver.save_or(&to, &[]).unwrap_err().contains("still being saved"));
        drop(going);
        let first = save(&saver, &to);
        println!("saved in {:.2} s", from.elapsed().as_secs_f64());
        assert_eq!((first.path.clone(), first.width, first.height), (to.clone(), 640, 360));
        let s = watch(&to);
        println!("{s:.3?}");
        assert!((1.98..5.0).contains(&s.length) && s.first < 0.001 && s.pictures as f64 > s.length * 40.0, "{s:?}");
        assert!(s.flashes.len() >= 2 && s.apart < 0.04, "{s:?}");
        // On a still screen, to the same name, and then to a full drive.
        pc.0.still.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_secs(1));
        let from = Instant::now();
        assert_eq!(save(&r.saver(), &to).path, dir.join(named("a (1)")));
        println!("saved a still screen in {:.2} s", from.elapsed().as_secs_f64());
        let (full, other) = (dir.join("full"), dir.join("other"));
        std::fs::create_dir_all(&full).unwrap();
        std::fs::write(full.join("drive is full"), "").unwrap();
        assert!(r.saver().save_or(&full.join(named("b")), &[]).unwrap_err().contains("no room"));
        assert_eq!(r.saver().save_or(&full.join(named("b")), &[other.clone()]).unwrap().path, other.join(named("b")));
        assert_eq!(r.state(), State::On);
        // Only the clips are left.
        assert_eq!((files(&dir), files(&full), files(&other)), (vec![named("a (1)"), named("a"), "full".into(), "other".into()], vec!["drive is full".into()], vec![named("b")]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_locked_pc_is_not_kept() {
        let pc = Fake::default();
        let r = Replay::on(plan(15), pc.clone()).unwrap();
        until("the start", || r.state() == State::On);
        std::thread::sleep(Duration::from_secs(2));
        for (knob, says) in [(&pc.0.locked, "locked"), (&pc.0.dark, "can't be read")] {
            knob.store(true, Ordering::SeqCst);
            until(says, || matches!(r.state(), State::Waiting(w) if w.contains(says)));
            assert_eq!(pc.0.listening.load(Ordering::SeqCst), 0, "nothing listens");
            let at = open(&r.own.kept).as_ref().unwrap().clock.ticks();
            std::thread::sleep(Duration::from_secs(2));
            assert_eq!(open(&r.own.kept).as_ref().unwrap().clock.ticks(), at, "the time stands still");
            knob.store(false, Ordering::SeqCst);
            until("going on", || r.state() == State::On && pc.0.listening.load(Ordering::SeqCst) == 1);
            std::thread::sleep(Duration::from_secs(2));
        }
        let dir = folder();
        let s = watch(&save(&r.saver(), &dir.join(named("a"))).path);
        println!("{s:.3?}");
        // It is one clip without the time between, and still in step.
        assert!((5.5..9.0).contains(&s.length) && s.apart < 0.04, "{s:?}");
        assert_eq!(pc.0.opened.load(Ordering::SeqCst), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_is_hidden_is_gone_and_the_rest_stays_in_step() {
        let mut shelf = Shelf::new((64, 64), 15, 1 << 20);
        for i in 0..4 {
            shelf.add(vec![1], i * SECOND, (i + 1) * SECOND, (i % 2 == 0).then_some(i * SECOND));
            shelf.sound(&vec![7; 2 * RATE as usize]);
        }
        shelf.hide(SECOND * 3 / 2, 4 * SECOND);
        assert_eq!(shelf.parts.iter().map(|p| (p.start, p.end)).collect::<Vec<_>>(), [(0, SECOND), (SECOND, 4 * SECOND)]);
        let clip = shelf.clip(i64::MAX).unwrap();
        assert_eq!((clip.length(), clip.sound.len()), (4 * SECOND, 8 * RATE as usize));
        let heard = 3 * RATE as usize;
        assert!(clip.sound[..heard].iter().all(|s| *s == 7) && clip.sound[heard..].iter().all(|s| *s == 0));
        shelf.hide(0, 5 * SECOND);
        assert!(shelf.clip(i64::MAX).is_err());
    }

    /// A program can lock the screen without telling. What came from behind it goes, once it's noticed.
    #[cfg(target_os = "linux")]
    #[test]
    fn nothing_stays_from_behind_a_lock_that_is_noticed_late() {
        let pc = Fake::default();
        let r = Replay::on(plan(15), pc.clone()).unwrap();
        until("the start", || r.state() == State::On);
        std::thread::sleep(Duration::from_millis(3500));
        let kept = open(&r.own.kept).clone().unwrap();
        let since = Instant::now() - Duration::from_millis(1700);
        let from = kept.clock.ticks() - SECOND * 17 / 10;
        // Nothing is left from this time on.
        let ends = |from: i64| {
            let shelf = open(&kept.shelf);
            let quiet = (units(from + SECOND / 10, RATE) - shelf.sound_at) as usize * 2;
            shelf.parts.back().unwrap().start < from + SECOND / 10 && shelf.sound.len() > quiet && shelf.sound.range(quiet..).all(|s| *s == 0)
        };
        *open(&pc.0.since) = Some(since);
        pc.0.locked.store(true, Ordering::SeqCst);
        until("the lock", || matches!(r.state(), State::Waiting(_)));
        assert!(ends(from) && !ends(from - SECOND));
        // Something else tells that it was there before that.
        std::thread::sleep(Duration::from_millis(600));
        *open(&pc.0.since) = Some(since - Duration::from_secs(1));
        until("the earlier lock", || ends(from - SECOND));
        pc.0.locked.store(false, Ordering::SeqCst);
        until("going on", || r.state() == State::On && pc.0.listening.load(Ordering::SeqCst) == 1);
        std::thread::sleep(Duration::from_millis(2500));
        let dir = folder();
        let s = watch(&save(&r.saver(), &dir.join(named("a"))).path);
        println!("{s:.3?}");
        assert!((5.5..8.0).contains(&s.length) && s.apart < 0.04, "{s:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The PC's sound and the microphone are one track, also after the microphone is gone.
    #[test]
    fn the_microphone_is_mixed_in() {
        let pc = Fake::default();
        let r = Replay::on(Plan { mic: Some((String::new(), 1.0)), ..plan(15) }, pc.clone()).unwrap();
        until("the start", || r.state() == State::On);
        std::thread::sleep(Duration::from_secs(3));
        pc.0.unplugged.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_secs(3));
        let dir = folder();
        let clip = save(&r.saver(), &dir.join(named("a"))).path;
        let s = watch(&clip);
        println!("{s:.3?}");
        assert!(s.flashes.len() >= 5 && s.apart < 0.04, "{s:?}");
        // The PC's sound is there to the end, also with the microphone gone.
        assert!(s.length - s.heard < 0.05, "{s:?}");
        // How loud it is between the tones (0.3 s to 0.8 s of each second).
        let _session = mf::Session::start().unwrap();
        let mut hum = [0i32; 6];
        mf::play_for(&Default::default(), &clip, 0.0, |t, o| {
            if let crate::playback::Output::Sound(a) = o {
                for (i, v) in a.samples.chunks(2).enumerate() {
                    let at = t + i as f64 / f64::from(RATE);
                    if let Some(h) = hum.get_mut(at as usize).filter(|_| (0.3..0.8).contains(&at.fract())) {
                        *h = (*h).max(i32::from(v[0]).abs());
                    }
                }
            }
            true
        })
        .unwrap();
        println!("{hum:?}");
        assert!(hum[..2].iter().all(|h| (1800..2300).contains(h)) && hum[4..].iter().all(|h| *h < 100), "{hum:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn starts_again_by_itself() {
        let pc = Fake::default();
        pc.0.broken.store(true, Ordering::SeqCst);
        let r = Replay::on(plan(2), pc.clone()).unwrap();
        until("the reason", || r.state() == State::Waiting("no graphics card".into()));
        pc.0.broken.store(false, Ordering::SeqCst);
        until("the start", || r.state() == State::On);
        let old = Arc::downgrade(&open(&r.own.kept).as_ref().unwrap().shelf);
        open(&pc.0.screen).0 = Rect { x: 0, y: 0, w: 801, h: 600 };
        until("the new size", || open(&r.own.kept).as_ref().is_some_and(|k| open(&k.shelf).size == (800, 600)));
        until("letting go of the old one", || old.strong_count() == 0);
        // Another main screen of the same size.
        let old = Arc::downgrade(&open(&r.own.kept).as_ref().unwrap().shelf);
        open(&pc.0.screen).1 = "2".into();
        until("the new screen", || old.strong_count() == 0 && r.state() == State::On);
        // The screen's output is gone for good, and there is a new one.
        let opened = pc.0.opened.load(Ordering::SeqCst);
        pc.0.replaced.store(true, Ordering::SeqCst);
        pc.0.dark.store(true, Ordering::SeqCst);
        until("a new output", || pc.0.opened.load(Ordering::SeqCst) >= opened + 2);
    }

    #[test]
    fn nothing_is_left_after_off() {
        let pc = Fake::default();
        for i in 0..8 {
            let r = Replay::on(plan(2), pc.clone()).unwrap();
            // (Also switched off at once.)
            if i % 4 == 0 {
                continue;
            }
            until("the start", || r.state() == State::On);
            std::thread::sleep(Duration::from_millis(300));
            let shelf = Arc::downgrade(&open(&r.own.kept).as_ref().unwrap().shelf);
            drop(r);
            assert_eq!(pc.0.listening.load(Ordering::SeqCst), 0);
            until("letting go of the memory", || shelf.strong_count() == 0);
        }
    }

    /// Switched on and off 50 times at a big screen's size, with a save now and then: the memory
    /// doesn't grow. (cargo test -- --ignored --nocapture on_and_off)
    #[test]
    #[ignore = "takes a minute"]
    fn on_and_off_leaves_no_memory() {
        let pc = Fake::default();
        open(&pc.0.screen).0 = Rect { x: 0, y: 0, w: 2560, h: 1600 };
        let dir = folder();
        println!("{:.0} MB before", memory());
        let mut after = Vec::new();
        let times = std::env::var("REPLAY_TIMES").ok().and_then(|s| s.parse().ok()).unwrap_or(50usize).max(20);
        for i in 0..times {
            let r = Replay::on(plan(15), pc.clone()).unwrap();
            until("the start", || r.state() == State::On);
            std::thread::sleep(Duration::from_millis(400));
            if i % 5 == 4 {
                save(&r.saver(), &dir.join(named("a")));
            }
            drop(r);
            std::thread::sleep(Duration::from_millis(200));
            after.push(memory());
        }
        println!("after each off: {after:.0?}");
        std::fs::remove_dir_all(&dir).unwrap();
        // (It goes up and down by 10 MB, so the most of ten rounds. In 150 rounds it levelled off.)
        let most = |m: &[f64]| m.iter().copied().fold(0.0, f64::max);
        assert!(most(&after[times - 10..]) - most(&after[10..20]) < 10.0 && most(&after) < 100.0);
    }

    /// The real screen and the PC's sound, for a minute (or REPLAY_SECONDS), with the memory used.
    /// (cargo test -- --ignored --nocapture keeps_the_real_screen)
    #[test]
    #[ignore = "records the real screen"]
    fn keeps_the_real_screen() {
        let seconds = std::env::var("REPLAY_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
        println!("main screen {:?}, locked {:?}, {:.0} MB before", own::Pc::default().screen(), own::Pc::default().locked(), memory());
        let r = Replay::on(plan(30), own::Pc::default()).unwrap();
        for i in 0..seconds {
            std::thread::sleep(Duration::from_secs(1));
            if i % 10 == 9 {
                let kept = open(&r.own.kept).as_ref().map(|k| open(&k.shelf).used() as f64 / f64::from(1 << 20));
                println!("{} s: {:?}, {kept:.0?} MB kept, {:.0} MB in all", i + 1, r.state(), memory());
            }
        }
        let dir = folder();
        let saved = r.saver().save_or(&dir.join(named("real")), &[]).unwrap();
        println!("{saved:?}");
        drop(r);
        std::thread::sleep(Duration::from_secs(2));
        println!("{:.0} MB after", memory());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What a clip shows: its flashes and tones, and how far they're apart at most.
    #[derive(Debug)]
    pub struct Seen {
        pub length: f64,
        pictures: usize,
        pub first: f64,
        pub flashes: Vec<f64>,
        tones: Vec<f64>,
        pub apart: f64,
        /// Where the sound ends.
        heard: f64,
    }

    pub fn watch(clip: &Path) -> Seen {
        let mut s = Seen { length: 0.0, pictures: 0, first: 9.0, flashes: Vec::new(), tones: Vec::new(), apart: 0.0, heard: 0.0 };
        let _session = mf::Session::start().unwrap();
        s.length = mf::duration(clip).unwrap() as f64 / 1e7;
        let (mut lit, mut quiet, mut late) = (false, 0usize, Vec::new());
        mf::play_for(&Default::default(), clip, 0.0, |t, o| {
            match o {
                crate::playback::Output::Picture { width, bgra, .. } => {
                    s.pictures += 1;
                    s.first = s.first.min(t);
                    let level = bgra[(width as usize * 100 + 500) * 4];
                    let now = level > 200;
                    if now && !lit {
                        s.flashes.push(t);
                        late.push(f64::from(255 - level) * 0.002);
                    }
                    lit = now;
                }
                crate::playback::Output::Sound(a) => {
                    s.heard = s.heard.max(t + (a.samples.len() / 2) as f64 / f64::from(RATE));
                    for (i, v) in a.samples.chunks(2).enumerate() {
                        if v[0].unsigned_abs() > 3000 {
                            if quiet > 24_000 {
                                s.tones.push(t + i as f64 / f64::from(RATE));
                            }
                            quiet = 0;
                        } else {
                            quiet += 1;
                        }
                    }
                }
                _ => {}
            }
            true
        })
        .unwrap();
        // (A flash or a tone the clip begins with has nothing before it.)
        let off = |(f, late): (&f64, &f64)| s.tones.iter().map(|t| (t + late - f).abs()).fold(9.0, f64::min);
        s.apart = s.flashes.iter().zip(&late).filter(|(f, _)| **f > 0.6).map(off).fold(0.0, f64::max);
        s
    }
}
