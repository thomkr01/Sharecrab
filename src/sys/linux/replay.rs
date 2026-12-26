//! Replay's pictures and video on Linux: a film of a screen, and our own encoder. Each picture
//! becomes a part of its own, and one that stands is neither read nor encoded again. The end of this
//! file is replay's own helper thread, as the one for actions can be waiting for the person.

use crate::mf::coder::{self, Coded, Coder};
use crate::mf::{self, Voice};
use super::recording;
use crate::mf::webm::WebM;
use crate::sound::{Chunk, RATE};
use crate::capture::Rect;
use crate::clock::RecClock;
use crate::locks::Mutex;
use crate::movie::WEBM_ONLY;
use crate::mp4file::{video_time, Mp4};
use crate::replay::films::{Host, Savers};
use crate::replay::{films, open, Clip, Eyes, Part, Plan, Shelf, World, SECOND};
use crate::tasks::{Event, Shared};
use crate::webcam::{Ring, RingLook};
use sharecrab_linux::film::{self, Pointer};
use sharecrab_linux::{locked, screens, NoPicture, Place, Screen};
use std::cell::Cell;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The screen at one moment.
pub struct Picture {
    /// As video has it (NV12). None: as the one before.
    nv12: Option<Vec<u8>>,
    /// It has stood for a while. As a key picture it can stand on for nothing.
    key: bool,
}

/// Memory for pictures, to use again.
type Buffers = Arc<Mutex<Vec<Vec<u8>>>>;

/// Makes video of the pictures.
pub struct Press {
    shelf: Arc<Mutex<Shelf>>,
    coder: Box<dyn Coder>,
    /// When the pictures end that the coder hasn't given back yet (100 ns).
    ends: VecDeque<i64>,
    buffers: Buffers,
}

impl Press {
    fn new(shelf: &Arc<Mutex<Shelf>>, fps: u32, kbps: u32, buffers: Buffers) -> Result<Press, String> {
        let (w, h) = open(shelf).size;
        Ok(Press { shelf: shelf.clone(), coder: coder::lean(mf::OURS.codec, w, h, fps, kbps)?, ends: VecDeque::new(), buffers })
    }

    /// (The coder makes one every two seconds by itself.)
    pub fn key_picture(&mut self) {}

    /// A picture that's there from `time` on, for so long (100 ns).
    pub fn write(&mut self, picture: Picture, time: i64, lasts: i64) -> Result<(), String> {
        let end = time + lasts;
        let Some(nv12) = picture.nv12 else {
            // (It comes after all those before it, and there's time for them now.)
            let (done, why) = self.coder.rest();
            self.put(done)?;
            open(&self.shelf).stands(time, end);
            while !self.coder.spare().is_empty() {}
            return why.map_or(Ok(()), Err);
        };
        if picture.key {
            self.coder.key_picture();
        }
        self.ends.push_back(end);
        let done = self.coder.picture(nv12, time)?;
        self.put(done)?;
        let spare = self.coder.spare();
        if !spare.is_empty() {
            open(&self.buffers).push(spare);
        }
        Ok(())
    }

    /// What came in this time is taken away. The next picture stands alone, as those before it can be gone.
    pub fn hide(&mut self, from: i64, until: i64) -> Result<(), String> {
        let (done, why) = self.coder.rest();
        self.put(done)?;
        open(&self.shelf).hide(from, until);
        self.coder.key_picture();
        why.map_or(Ok(()), Err)
    }

    fn put(&mut self, done: Vec<Coded>) -> Result<(), String> {
        for coded in done {
            let end = self.ends.pop_front().unwrap_or(coded.time);
            let mut shelf = open(&self.shelf);
            if coded.key {
                // (A WebM needs no description.)
                shelf.head = match self.coder.config() {
                    Some((_, head)) => head,
                    None if WEBM_ONLY => Vec::new(),
                    None => return Err("the encoder doesn't describe its video".into()),
                };
            }
            shelf.add(coded.data, coded.time, end, coded.key.then_some(coded.time));
        }
        Ok(())
    }
}

/// What tells a picture from another one, quickly.
fn print(mut before: u64, rows: &[u8]) -> u64 {
    let mut lanes = [before; 4];
    let (blocks, rest) = rows.as_chunks::<32>();
    for block in blocks {
        for (lane, eight) in lanes.iter_mut().zip(block.as_chunks::<8>().0) {
            *lane = (lane.rotate_left(23) ^ u64::from_le_bytes(*eight)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }
    for n in lanes.into_iter().chain(rest.iter().map(|b| (*b).into())) {
        before = (before.rotate_left(23) ^ n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    before
}

/// Write a clip as a video file.
pub fn write(clip: Clip, _: &Path, to: &Path) -> Result<(), String> {
    if WEBM_ONLY { write_webm(clip, to) } else { write_mp4(clip, to) }
}

/// Up to where (in samples) the sound goes beside this part's picture: whole seconds.
fn beside(part: &Part, key: i64) -> usize {
    ((part.end - key) / SECOND * i64::from(RATE) * 2) as usize
}

fn write_webm(clip: Clip, to: &Path) -> Result<(), String> {
    let file = std::fs::File::create(to).map_err(|e| e.to_string())?;
    let mut file = WebM::new(file, clip.size, 1)?;
    let (mut heard, mut end, mut before) = (0, 0, None);
    for part in clip.parts {
        end = part.end - clip.key;
        let now = beside(&part, clip.key);
        // (Each picture stays until the next one.)
        if !part.data.is_empty() && !before.as_ref().is_some_and(|b| Arc::ptr_eq(b, &part.data)) {
            file.picture(Coded { data: part.data.to_vec(), key: part.key.is_some(), time: part.start - clip.key })?;
            before = Some(part.data);
        }
        if let Some(sound) = clip.sound.get(heard..now).filter(|s| !s.is_empty()) {
            file.sound(0, heard as u64 / 2, sound)?;
            heard = now;
        }
    }
    file.sound(0, heard as u64 / 2, &clip.sound[heard..])?;
    file.finish(end)?.map_or(Ok(()), Err)
}

fn write_mp4(clip: Clip, to: &Path) -> Result<(), String> {
    let mut voice = Voice::new();
    let file = std::fs::File::create(to).map_err(|e| e.to_string())?;
    let mut file = Mp4::new(file, vec![mf::video((b"avc1", clip.head), clip.size), voice.holds()]).map_err(|e| e.to_string())?;
    // (Counted from the clip's beginning, so nothing adds up.)
    let (mut at, mut heard, mut before) = (0, 0, None);
    for part in clip.parts {
        let now = beside(&part, clip.key);
        let end = video_time(part.end - clip.key).max(at + 1);
        let stays = u32::try_from(end - at).map_err(|_| "a picture stayed too long")?;
        at = end;
        if part.data.is_empty() || before.as_ref().is_some_and(|b| Arc::ptr_eq(b, &part.data)) {
            file.longer(0, stays);
        } else {
            file.add(0, &part.data, stays, part.key.is_some()).map_err(|e| e.to_string())?;
            before = Some(part.data);
        }
        // The sound of about a second goes beside its pictures.
        if let Some(sound) = clip.sound.get(heard..now).filter(|s| !s.is_empty()) {
            voice.put(sound)?;
            voice.give(1, &mut file)?;
            heard = now;
        }
    }
    voice.put(&clip.sound[heard..])?;
    voice.end(1, &mut file)?;
    match file.finish().map_err(|e| e.to_string())? {
        (_, Some(short)) => Err(short.to_string()),
        _ => Ok(()),
    }
}

/// The last answer about the screens, and when it was asked for.
static SCREENS: Mutex<Option<(Instant, Vec<Screen>)>> = Mutex::new(None);
/// So long an answer holds: asking takes some milliseconds.
const HOLDS: Duration = Duration::from_secs(2);

/// All screens, the main one first: where each is, and its name. For the window: a slow desktop doesn't hold it
/// up, so the answer can be the one from before.
pub fn screens() -> Vec<(Rect, String)> {
    // (Taken out first: else the lock would be held while it is asked for.)
    let last = open(&SCREENS).clone();
    let screens = match last {
        Some((at, screens)) if at.elapsed() > HOLDS => {
            *open(&SCREENS) = Some((Instant::now(), screens.clone()));
            crate::working::spawn(|| {
                ask();
            });
            screens
        }
        Some((_, screens)) => screens,
        None => ask(),
    };
    screens.iter().map(told).collect()
}

/// (Any screen that the desktop shows can be filmed.)
pub fn can_film(_: &str) -> bool {
    true
}

/// As the film knows it. (Its place is the desktop's own: that one only changes when the screen really moves.)
fn told(screen: &Screen) -> (Rect, String) {
    let (at, (w, h)) = (screen.place, screen.pixels);
    (Rect { x: at.x, y: at.y, w: w as i32, h: h as i32 }, screen.name.clone())
}

/// When the screens were last seen to be others (one came or went, moved or changed its size), or a question
/// about them was taken back.
struct Changes {
    now: Vec<Screen>,
    at: Option<Instant>,
}

static CHANGES: Mutex<Changes> = Mutex::new(Changes { now: Vec::new(), at: None });

impl Changes {
    fn look(&mut self, all: &[Screen]) {
        if self.now != all {
            self.at = (!self.now.is_empty()).then(Instant::now);
            self.now = all.to_vec();
        }
    }
}

fn ask() -> Vec<Screen> {
    let now = screens::list().and_then(|all| Ok((screens::main()?.name, all)));
    if let Ok((_, all)) = &now {
        open(&CHANGES).look(all);
    }
    let screens = now.map(|(main, all)| in_order(all, &main)).unwrap_or_default();
    *open(&SCREENS) = Some((Instant::now(), screens.clone()));
    screens
}

/// The main screen first, and each picture once: a screen that shows only what is on one before it is left out.
fn in_order(mut all: Vec<Screen>, main: &str) -> Vec<Screen> {
    let area = |s: &Screen| u64::from(s.place.width) * u64::from(s.place.height);
    all.sort_by_key(|s| (s.name != main, std::cmp::Reverse(area(s))));
    let within = |s: &Place, on: &Place| {
        let ends = |p: &Place| (p.x + p.width as i32, p.y + p.height as i32);
        s.x >= on.x && s.y >= on.y && ends(s).0 <= ends(on).0 && ends(s).1 <= ends(on).1
    };
    let mut kept: Vec<Screen> = Vec::new();
    for screen in all {
        if !kept.iter().any(|other| within(&screen.place, &other.place)) {
            kept.push(screen);
        }
    }
    kept
}

fn lately() -> Vec<Screen> {
    let last = open(&SCREENS).clone().filter(|(at, _)| at.elapsed() <= HOLDS);
    last.map_or_else(ask, |(_, screens)| screens)
}

/// Takes back the question that the desktop asks the person for replay.
pub fn take_back() {
    // (GNOME's own part can fall over when the question's screen is gone. Then all its films end at once,
    // and that isn't the person's word.)
    open(&CHANGES).at = Some(Instant::now());
    film::take_back();
}

/// Films that one question gave for the other screens, until those take theirs.
type Spare = Vec<(String, Box<dyn film::Film>)>;

/// What Settings says about it besides.
pub fn note() -> &'static str {
    match super::film::can() {
        false if screens().len() > 1 => " This desktop doesn't let Sharecrab see several screens, so replay can only work while one is connected.",
        _ if film::is_asked_for() => " Your desktop asks first, and shows a sign while the screen is shared.",
        _ => "",
    }
}

const REFUSED: &str = "Replay is off: the desktop doesn't let Sharecrab see the screen. Switch replay on again to be asked once more.";
const SOME_SCREENS: &str = "Replay is off: share all screens with Sharecrab when the desktop asks. The settings choose which of them it keeps. Switch replay on again to be asked once more.";
const NO_FILM: &str = "Replay is off: the desktop gives Sharecrab no pictures of the screen. Switch replay on again to try once more.";
const ENDED: &str = "Replay is off, as the screen is no longer shared. What it kept is gone.";

pub struct Pc {
    /// The name of the screen to film. None: the main one, whichever that is.
    which: Option<String>,
    /// The person knows that the microphone is missing.
    told: Arc<AtomicBool>,
    lock: Arc<locked::Watch>,
    /// When it was last asked for the lock.
    asked: Cell<Instant>,
    /// The person's word: it's for all screens.
    over: Arc<Mutex<Option<String>>>,
    /// The desktop gives no film of this screen.
    given_up: Arc<AtomicBool>,
    /// How often in a row that was so, without a reason of the person's.
    failed: Arc<AtomicUsize>,
    /// One film after the other, as the desktop shares all screens at once: what the first one is given for the
    /// others is here, with the time.
    spare: Arc<Mutex<(Instant, Spare)>>,
}

impl Default for Pc {
    fn default() -> Pc {
        Pc {
            which: None,
            told: Default::default(),
            lock: Arc::new(locked::watch()),
            asked: Instant::now().into(),
            over: Default::default(),
            given_up: Default::default(),
            failed: Default::default(),
            spare: Arc::new(Mutex::new((Instant::now(), Spare::new()))),
        }
    }
}

impl World for Pc {
    fn screens(&self) -> Vec<(Rect, String)> {
        // (What nobody took. While a question is open, it is asked for at the next look.)
        if let Ok(mut spare) = self.spare.try_lock() {
            if spare.0.elapsed() > UNTAKEN {
                spare.1.clear();
            }
        }
        lately().iter().map(told).collect()
    }

    fn of(&self, screen: Option<String>) -> Pc {
        let (told, lock, over, spare) = (self.told.clone(), self.lock.clone(), self.over.clone(), self.spare.clone());
        Pc { which: screen, told, lock, asked: Instant::now().into(), over, given_up: Default::default(), failed: Default::default(), spare }
    }

    fn screen(&self) -> Option<(Rect, String)> {
        self.find(&lately()).map(told)
    }

    fn locked(&self) -> Option<Instant> {
        let asked = self.asked.replace(Instant::now());
        // (One that came and went since the last look counts too.)
        let over = || self.lock.last_lock().filter(|(_, until)| *until > asked || until.elapsed() < CLEARS);
        self.lock.locked_since().or_else(|| over().map(|(since, _)| since))
    }

    fn over(&self) -> Option<String> {
        open(&self.over).clone().or_else(|| self.given_up.load(Ordering::SeqCst).then(|| NO_FILM.into()))
    }

    fn open(&self, area: Rect, plan: &Plan, called_off: &Arc<AtomicBool>) -> Result<Box<dyn Eyes>, String> {
        let screen = self.find(&ask()).ok_or("The screen isn't there.")?.clone();
        let mut eyes = Filmed {
            film: None,
            ended: None,
            screen,
            area,
            cursor: plan.cursor,
            highlight: plan.highlight,
            new: false,
            ring_drawn: None,
            last: None,
            buffers: Default::default(),
            lock: self.lock.clone(),
            over: self.over.clone(),
            given_up: self.given_up.clone(),
            spare: self.spare.clone(),
            alone: self.which.is_none(),
            called_off: called_off.clone(),
            tried: Instant::now(),
            may: false,
            failed: self.failed.clone(),
            unread: None,
        };
        eyes.start()?;
        Ok(Box::new(eyes))
    }

    fn listen(&self, plan: &Plan, clock: Arc<RecClock>, tx: Sender<Chunk>) -> Box<dyn std::any::Any> {
        crate::replay::listen(plan, clock, tx, &self.told)
    }
}

impl Pc {
    fn find<'a>(&self, screens: &'a [Screen]) -> Option<&'a Screen> {
        screens.iter().find(|s| self.which.as_ref().is_none_or(|which| *which == s.name))
    }
}

/// The film of one screen.
struct Filmed {
    /// None: it ended.
    film: Option<Box<dyn film::Film>>,
    /// Since when it's gone.
    ended: Option<Instant>,
    screen: Screen,
    area: Rect,
    cursor: bool,
    highlight: bool,
    /// Something changed since the last picture.
    new: bool,
    /// The last picture of the ring around the pointer.
    ring_drawn: Option<(RingLook, crate::webcam::Picture)>,
    last: Option<Last>,
    buffers: Buffers,
    lock: Arc<locked::Watch>,
    over: Arc<Mutex<Option<String>>>,
    given_up: Arc<AtomicBool>,
    spare: Arc<Mutex<(Instant, Spare)>>,
    /// No other screen is filmed.
    alone: bool,
    /// Replay is switched off: the person isn't asked any more.
    called_off: Arc<AtomicBool>,
    /// When it was last tried to open it again, and whether that's known to be all right.
    tried: Instant,
    may: bool,
    failed: Arc<AtomicUsize>,
    /// Since when its pictures can't be read.
    unread: Option<Instant>,
}

/// The last picture.
struct Last {
    print: u64,
    ring: Option<Ring>,
    since: Instant,
    /// It was made a key picture.
    key: bool,
}

/// A picture that stands for so long is likely to stand on. (A cursor that blinks isn't.)
const STANDS: Duration = Duration::from_secs(2);

/// So long after a lock the desktop can still give a picture of it.
const CLEARS: Duration = Duration::from_millis(500);

/// So many films in a row that didn't open, where the desktop asks: then it isn't tried any more.
const TRIES: usize = 3;

/// So long a film waits for the one that it is for.
const UNTAKEN: Duration = Duration::from_secs(10);

/// Rows that are read at once: the screen's own format takes far more memory than the video's.
const ROWS: usize = 64;

impl Filmed {
    fn start(&mut self) -> Result<(), String> {
        let spare = self.spare.clone();
        let mut spare = open(&spare);
        if let Some(why) = open(&self.over).clone() {
            return Err(why);
        }
        let all = screens::list().map_err(|e| format!("{e:#}"))?;
        // (Nobody is asked for a film that ends, or for a screen that is gone.)
        if self.called_off.load(Ordering::SeqCst) || !all.iter().any(|s| s.name == self.screen.name) {
            return Err("The screen isn't there.".into());
        }
        let pointer = Pointer { drawn: self.cursor, told: self.highlight };
        // One question brings a film for each screen.
        if let Some(i) = spare.1.iter().position(|(name, _)| *name == self.screen.name) {
            let (_, mut film) = spare.1.swap_remove(i);
            if spare.0.elapsed() <= UNTAKEN && film.look().is_ok() {
                // (What it has now can be older than the last look.)
                (self.film, self.ended, self.may, self.unread, self.new) = (Some(film), None, false, None, true);
                return Ok(());
            }
        }
        let mut wanted = vec![self.screen.clone()];
        if film::is_asked_for() && !self.alone {
            wanted.extend(in_order(all, &self.screen.name).into_iter().filter(|s| s.name != self.screen.name));
        }
        let opened = film::open(&wanted, pointer, &self.called_off);
        let films = opened.map_err(|e| {
            // (It was taken back, or its screen went before the answer. That is no word against the others.)
            if self.called_off.load(Ordering::SeqCst) {
                return format!("{e:#}");
            }
            let says = match e.downcast_ref::<NoPicture>() {
                Some(NoPicture::SomeScreens) => SOME_SCREENS,
                Some(_) => REFUSED,
                // (Each try can be a question to the person.)
                None if film::is_asked_for() && self.failed.fetch_add(1, Ordering::SeqCst) + 1 >= TRIES => {
                    self.given_up.store(true, Ordering::SeqCst);
                    return NO_FILM.into();
                }
                None => return format!("{e:#}"),
            };
            *open(&self.over) = Some(says.into());
            says.into()
        })?;
        self.failed.store(0, Ordering::SeqCst);
        let mut films = films.into_iter();
        (self.film, self.ended, self.may, self.unread) = (films.next(), None, false, None);
        *spare = (Instant::now(), wanted.into_iter().skip(1).map(|s| s.name).zip(films).collect());
        Ok(())
    }

    /// The ring around the pointer.
    fn ring(&self) -> Option<Ring> {
        let film = self.film.as_ref().filter(|_| self.highlight)?;
        let (at, held) = film.pointer()?;
        Some(Ring { at, look: RingLook { held, scale: film.scale() as f32 } })
    }

    fn lose(&mut self, why: &str) {
        crate::applog::line(&format!("Warning: replay can't see the screen now: {why}"));
        self.tried = Instant::now();
        (self.film, self.ended) = (None, Some(self.tried));
    }

    /// The film's newest picture as video has it.
    fn read(&mut self, ring: Option<Ring>) -> Result<(Vec<u8>, u64), String> {
        let (w, h) = (self.area.w as usize, self.area.h as usize);
        let mut nv12 = open(&self.buffers).pop().unwrap_or_else(|| vec![0; w * h * 3 / 2]);
        let mut seen = 0;
        let film = self.film.as_mut().ok_or("no film")?;
        let drawn = &mut self.ring_drawn;
        let whole = Place { x: 0, y: 0, width: w as u32, height: h as u32 };
        let mut some = vec![0; w * ROWS.min(h) * 4];
        let held = film.hold(whole, &mut |read| {
            let (ys, uvs) = nv12.split_at_mut(w * h);
            for (i, (ys, uvs)) in ys.chunks_mut(w * ROWS).zip(uvs.chunks_mut(w * ROWS / 2)).enumerate() {
                let rows = ys.len() / w;
                let some = &mut some[..w * rows * 4];
                let top = (i * ROWS) as i32;
                read(Place { y: top, height: rows as u32, ..whole }, some, w * 4)?;
                if let Some(Ring { at: (x, y), look }) = ring {
                    Ring { at: (x, y - top), look }.lay(some, w, rows, drawn);
                }
                crate::gpu::nv12_rows(some, w, rows, ys, uvs);
                seen = print(print(seen, ys), uvs);
            }
            Ok(())
        });
        held.map_err(|e| format!("{e:#}")).map(|()| (nv12, seen))
    }
}

impl Eyes for Filmed {
    fn changed(&mut self) -> Option<bool> {
        match self.film.as_mut()?.look() {
            Ok(new) => self.new |= new.is_some(),
            Err(e) => {
                self.lose(&format!("{e:#}"));
                return None;
            }
        }
        let ring = self.ring();
        Some(self.new || self.last.as_ref().is_none_or(|last| last.ring != ring))
    }

    /// Where the desktop asks the person, they can also end it there, and that is their word. But it
    /// ends by itself too, when the screen is locked or the screens change.
    fn reopen(&mut self) -> bool {
        let Some(ended) = self.ended else { return self.film.is_some() };
        if film::is_asked_for() {
            const SOON: Duration = Duration::from_secs(2);
            if self.tried.elapsed() < SOON {
                return false;
            }
            self.tried = Instant::now();
            let locked = self.lock.last_locked().is_some_and(|at| at + SOON > ended);
            // (Not against those at its start: a screen can come, and go again.)
            ask();
            let changed = open(&CHANGES).at.is_some_and(|at| at + SOON > ended);
            self.may |= changed || locked;
            if !self.may {
                *open(&self.over) = Some(ENDED.into());
                return false;
            }
        }
        self.start().is_ok()
    }

    fn moved(&mut self, to: Rect) -> bool {
        (self.screen.place.x, self.screen.place.y) = (to.x, to.y);
        // (On X11 a film is of a place. One that the person was asked for goes with its screen.)
        film::is_asked_for() || {
            self.film = None;
            self.start().is_ok()
        }
    }

    fn ready(&mut self) -> bool {
        true
    }

    fn forget(&mut self) {
        self.last = None;
        // (On Sway a picture is asked for ahead, and that one can be of the lock. Where the person is
        // asked, the film stays open.)
        if !film::is_asked_for() {
            (self.film, self.ended) = (None, Some(Instant::now()));
        }
    }

    fn draw(&mut self) -> Option<Picture> {
        let ring = self.ring();
        let same = !self.new && self.last.as_ref().is_some_and(|last| last.ring == ring);
        let key = self.last.as_ref().is_some_and(|last| !last.key && last.since.elapsed() >= STANDS);
        if same && !key {
            if self.last.as_ref().is_some_and(|last| last.key) {
                // (It can stand for hours.)
                open(&self.buffers).clear();
            }
            return Some(Picture { nv12: None, key });
        }
        let (nv12, print) = match self.read(ring) {
            Ok(read) => read,
            // (A film that changes its form has no picture for a moment.)
            Err(e) => {
                if self.unread.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(1) {
                    self.lose(&e);
                }
                return None;
            }
        };
        (self.new, self.unread) = (false, None);
        match &mut self.last {
            // (Something can be drawn and look the same.)
            Some(last) if last.print == print && !key => {
                last.ring = ring;
                open(&self.buffers).push(nv12);
                Some(Picture { nv12: None, key })
            }
            Some(last) if last.print == print => {
                (last.ring, last.key) = (ring, true);
                Some(Picture { nv12: Some(nv12), key })
            }
            last => {
                *last = Some(Last { print, ring, since: Instant::now(), key: false });
                Some(Picture { nv12: Some(nv12), key: false })
            }
        }
    }

    fn press(&self, shelf: &Arc<Mutex<Shelf>>, fps: u32, kbps: u32) -> Result<Press, String> {
        Press::new(shelf, fps, kbps, self.buffers.clone())
    }
}

// ---------------------------------------------------------------- the helper thread

/// Replay while it's on.
static HOST: Mutex<Option<Host>> = Mutex::new(None);
/// Wakes the thread that looks after it. None: replay is off.
static WAKE: Mutex<Option<Sender<()>>> = Mutex::new(None);
/// Whether it keeps what's on the screen now, and what the tray tells about it.
static SHOWN: Mutex<(bool, String)> = Mutex::new((false, String::new()));
/// Sharecrab ends.
static ENDS: AtomicBool = AtomicBool::new(false);

/// Do at once what the settings say about replay.
pub fn renew(shared: &Arc<Shared>) {
    let mut wake = open(&WAKE);
    if wake.as_ref().is_some_and(|wake| wake.send(()).is_ok()) || !shared.settings().replay {
        return;
    }
    let (tell, told) = channel();
    let _ = tell.send(());
    *wake = Some(tell);
    let shared = shared.clone();
    let made = std::thread::Builder::new().name("replay-host".into()).spawn(move || {
        const LOOKS: Duration = Duration::from_secs(1);
        let mut wait = LOOKS;
        loop {
            let at_once = told.recv_timeout(wait).is_ok();
            // One that breaks off starts anew, later each time.
            wait = if crate::faults::run(crate::faults::Code::Replay, || look(&shared, at_once)).is_some() {
                LOOKS
            } else {
                *open(&HOST) = None;
                (wait * 2).min(LOOKS * 60)
            };
            let mut wake = open(&WAKE);
            if !shared.settings().replay && told.try_recv().is_err() {
                *wake = None;
                return;
            }
        }
    });
    if made.is_err() {
        *wake = None;
    }
}

fn look(shared: &Shared, at_once: bool) {
    // (Asked before: a slow desktop must not hold up who saves, or a recording that starts.)
    if shared.settings().replay {
        lately();
    }
    // (Held meanwhile: a recording that starts takes replay after this, or this sees the recording.)
    let mut host = open(&HOST);
    let may = !ENDS.load(Ordering::SeqCst) && !recording::busy();
    let shown = host.get_or_insert_default().look(shared, at_once, may);
    drop(host);
    show(shown);
}

fn show(now: (bool, String)) {
    let mut shown = open(&SHOWN);
    if *shown != now {
        *shown = now;
        drop(shown);
        super::native::renew_tray();
    }
}

pub fn keeps() -> bool {
    open(&SHOWN).0
}

pub fn tip() -> String {
    open(&SHOWN).1.clone()
}

/// Whether it hears the microphone.
pub fn listens() -> bool {
    open(&HOST).as_ref().is_some_and(Host::listens)
}

pub fn saver() -> Option<Savers> {
    open(&HOST).as_ref().and_then(Host::saver)
}

/// A recording starts: replay ends, and starts again after it.
pub fn make_way(shared: &Shared) {
    let was = open(&HOST).as_mut().and_then(|host| {
        // (Else the person would be asked again after the recording.)
        host.end_when_over(shared);
        host.take()
    });
    if was.is_some() {
        shared.send(Event::Status(films::MAKES_WAY.into()));
    }
}

/// Sharecrab ends: nothing it kept is left.
pub fn finish() {
    ENDS.store(true, Ordering::SeqCst);
    let was = open(&HOST).as_mut().and_then(Host::take);
    drop(was);
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Paints pictures of one grey.
    pub struct Easel {
        size: (u32, u32),
        number: u64,
    }

    impl Easel {
        pub fn new(size: (u32, u32)) -> Result<Easel, String> {
            Ok(Easel { size, number: 0 })
        }

        pub fn paint(&mut self, level: u8) -> Option<Picture> {
            let (w, h) = (self.size.0 as usize, self.size.1 as usize);
            self.number += 1;
            let mut px = vec![level; w * h * 4];
            // (The encoder leaves out a picture that's the same as the one before.)
            px[..64 * 4].fill((self.number % 16) as u8 * 16);
            Some(Picture { nv12: Some(crate::gpu::to_nv12(&px, w, h)), key: false })
        }

        pub fn press(&self, shelf: &Arc<Mutex<Shelf>>, fps: u32, kbps: u32) -> Result<Press, String> {
            Press::new(shelf, fps, kbps, Default::default())
        }
    }

    /// This program's own memory in MB.
    pub fn memory() -> f64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let of = |name: &str| status.lines().find_map(|l| l.strip_prefix(name)?.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0);
        (of("RssAnon:") + of("RssShmem:")) / 1024.0
    }

    /// A picture that stands is encoded once more, as a key picture, and then never again.
    #[test]
    fn a_still_screen_costs_nothing() {
        let shelf = Arc::new(Mutex::new(Shelf::new((320, 240), 15, 1 << 20)));
        let mut easel = Easel::new((320, 240)).unwrap();
        let mut press = easel.press(&shelf, 30, 1000).unwrap();
        let stands = || Picture { nv12: None, key: false };
        press.write(easel.paint(50).unwrap(), 0, SECOND / 2).unwrap();
        press.write(easel.paint(90).unwrap(), SECOND / 2, SECOND / 2).unwrap();
        press.write(stands(), SECOND, SECOND).unwrap();
        // (All that went before is there at once, in order.)
        let lengths: Vec<_> = open(&shelf).parts.iter().map(|p| (p.start, p.key.is_some(), p.data.is_empty())).collect();
        assert_eq!(lengths, [(0, true, false), (SECOND / 2, false, false), (SECOND, false, true)]);
        press.write(Picture { key: true, ..easel.paint(90).unwrap() }, 2 * SECOND, SECOND).unwrap();
        press.write(stands(), 3 * SECOND, SECOND).unwrap();
        let used = open(&shelf).used();
        (4..100).for_each(|i| press.write(stands(), i * SECOND, SECOND).unwrap());
        assert!(open(&shelf).used() <= used);
        assert_eq!(open(&shelf).clip(i64::MAX).unwrap().key, 85 * SECOND);
    }

    /// A screen that's drawn again and again and always looks the same.
    struct Same;

    impl film::Film for Same {
        fn look(&mut self) -> Result<Option<Instant>, sharecrab_linux::Error> {
            Ok(Some(Instant::now()))
        }

        fn hold(&mut self, _: Place, then: film::Reads) -> Result<(), sharecrab_linux::Error> {
            then(&|_, into, _| {
                into.fill(90);
                Ok(())
            })
        }

        fn pointer(&self) -> Option<((i32, i32), bool)> {
            None
        }
    }

    /// Without a key picture nothing before it could ever go.
    #[test]
    fn what_is_drawn_again_and_looks_the_same_gets_its_key_picture_too() {
        let mut eyes = Filmed {
            film: Some(Box::new(Same)),
            ended: None,
            screen: Screen { name: "one".into(), place: Place { x: 0, y: 0, width: 64, height: 64 }, pixels: (64, 64) },
            area: Rect { x: 0, y: 0, w: 64, h: 64 },
            cursor: true,
            highlight: false,
            new: false,
            ring_drawn: None,
            last: None,
            buffers: Default::default(),
            lock: Arc::new(locked::watch()),
            over: Default::default(),
            given_up: Default::default(),
            spare: Arc::new(Mutex::new((Instant::now(), Spare::new()))),
            alone: true,
            called_off: Default::default(),
            tried: Instant::now(),
            may: false,
            failed: Default::default(),
            unread: None,
        };
        let mut next = || {
            assert_eq!(eyes.changed(), Some(true));
            let picture = eyes.draw().unwrap();
            // (Time goes on.)
            eyes.last.as_mut().unwrap().since -= STANDS / 2;
            (picture.nv12.is_some(), picture.key)
        };
        let drawn: Vec<_> = (0..6).map(|_| next()).collect();
        assert_eq!(drawn, [(true, false), (false, false), (true, true), (false, false), (false, false), (false, false)]);
    }

    /// The window gets an answer at once, whether there is none yet, an old one or a new one.
    #[test]
    fn the_window_never_waits_for_the_screens() {
        let (done, was) = channel();
        std::thread::spawn(move || {
            let old = Instant::now().checked_sub(HOLDS * 2);
            for last in [None, old.map(|at| (at, Vec::new())), Some((Instant::now(), Vec::new()))] {
                *open(&SCREENS) = last;
                screens();
            }
            let _ = done.send(());
        });
        assert!(was.recv_timeout(Duration::from_secs(20)).is_ok());
    }

    /// The main screen comes first, and screens that show the same are one.
    #[test]
    fn a_screen_that_comes_and_goes_is_a_change_each_time() {
        let screen = |name: &str| Screen { name: name.into(), place: Place { x: 0, y: 0, width: 800, height: 600 }, pixels: (800, 600) };
        let mut changes = Changes { now: Vec::new(), at: None };
        changes.look(&[screen("1")]);
        assert_eq!(changes.at, None, "the first look is no change");
        changes.look(&[screen("1"), screen("2")]);
        assert!(changes.at.take().is_some(), "one came");
        changes.look(&[screen("1"), screen("2")]);
        assert_eq!(changes.at, None);
        changes.look(&[screen("1")]);
        assert!(changes.at.is_some(), "the same screens as at the start, and yet a change");
    }

    #[test]
    fn each_picture_is_filmed_once() {
        let at = |name: &str, x: i32, width: u32, height: u32| Screen { name: name.into(), place: Place { x, y: 0, width, height }, pixels: (width, height) };
        let names = |all: Vec<Screen>, main: &str| in_order(all, main).into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names(vec![at("left", -800, 800, 600), at("main", 0, 1920, 1080), at("right", 1920, 800, 600)], "main"), ["main", "left", "right"]);
        // The beamer shows the same as the main screen, or a part of it.
        assert_eq!(names(vec![at("beamer", 0, 1920, 1080), at("main", 0, 1920, 1080)], "main"), ["main"]);
        assert_eq!(names(vec![at("beamer", 0, 1024, 768), at("main", 0, 1920, 1080), at("right", 1920, 800, 600)], "main"), ["main", "right"]);
    }

    #[test]
    fn each_byte_counts_for_what_tells_pictures_apart() {
        let mut rows = vec![16; 101];
        let was = print(0, &rows);
        for i in 0..rows.len() {
            rows[i] = 17;
            assert_ne!(print(0, &rows), was, "byte {i}");
            rows[i] = 16;
        }
        assert_eq!(print(0, &rows), was);
    }
}
