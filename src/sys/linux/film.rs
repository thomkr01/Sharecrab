//! Frames for a recording: a part of the plane of all screens, at a steady rate.

use super::capture::Plane;
use super::late::Late;
use super::replay::{self, Sharing};
use crate::capture::Rect;
use crate::clock::{goes_on, held, Pace, RecClock, REFRESH_AT_LEAST};
use crate::locks::Mutex;
use crate::rec_native::{Extras, Frame, QUEUE};
use crate::webcam::{Ring, RingLook};
use fast_image_resize::{images::{Image, ImageRef}, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use sharecrab_linux::film::{self, Pointer};
use sharecrab_linux::{around, screens, Can, Error, Place, Screen, Seen};
use sharecrab_picker::desk;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Whether this desktop lets its screens be filmed. Asked once: it doesn't change while the desktop runs.
pub fn can() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    *CAN.get_or_init(|| film::can() == Can::Yes)
}

/// The films of the screens that an area touches.
struct Films {
    parts: Vec<(Part, Box<dyn film::Film>)>,
    larger: Larger,
    /// The frame has places without a screen.
    gaps: bool,
    /// When the newest picture was on the screen, if `is_ready` was told that already.
    told: Option<Instant>,
    /// None: only a window is shared, or the desktop doesn't ask.
    sharing: Option<Sharing>,
    /// The window that couldn't be filmed by itself: the screen is filmed where it is.
    in_place_of: Option<Seen>,
}

#[derive(Clone)]
enum Of {
    Screen(Screen),
    /// This window by itself, and what was chosen of it. (As it was when that was chosen.)
    Window(Box<Seen>, Place),
    /// A window that the person chose in the desktop's own list. It can't be found again.
    Chosen,
}

/// The part of a screen or a window that is in the frame.
#[derive(Clone)]
struct Part {
    of: Of,
    /// In its own pixels.
    from: Place,
    /// Where it is in the frame. Larger than `from` where another screen in the area is finer: then it can also
    /// reach beyond the frame.
    to: Rect,
}

fn parts(area: Rect) -> Result<Vec<Part>, Error> {
    let screens = screens::list()?;
    if screens.is_empty() {
        return Ok(Vec::new());
    }
    let part = |(screen, from, to): (&Screen, desk::Rect, desk::Rect)| Part {
        of: Of::Screen(screen.clone()),
        from: Place { x: from.x, y: from.y, width: from.width as u32, height: from.height as u32 },
        to: Rect { x: to.x, y: to.y, w: to.width, h: to.height },
    };
    Ok(Plane::new(screens).laid(area).into_iter().map(part).collect())
}

/// Makes parts larger.
#[derive(Default)]
struct Larger {
    tool: Resizer,
    read: Vec<u8>,
    made: Vec<u8>,
}

impl Larger {
    /// A part whose pixels aren't the frame's (`frame` is `w` pixels wide), as `Desk::cut` makes it.
    fn read(&mut self, film: &mut dyn film::Film, part: &Part, frame: &mut [u8], w: usize) -> Result<(), Error> {
        let (from, to) = (part.from, part.to);
        let bytes = |w: u32, h: u32| w as usize * h as usize * 4;
        self.read.resize(bytes(from.width, from.height), 0);
        film.read(from, &mut self.read, from.width as usize * 4)?;
        let (wide, high) = (to.w.max(1) as u32, to.h.max(1) as u32);
        self.made.resize(bytes(wide, high), 0);
        // Twice as large is every pixel twice. Anything between needs a filter.
        let how = if wide % from.width == 0 && high % from.height == 0 { ResizeAlg::Nearest } else { ResizeAlg::Convolution(FilterType::CatmullRom) };
        let source = ImageRef::new(from.width, from.height, &self.read, PixelType::U8x4)?;
        let mut made = Image::from_slice_u8(wide, high, &mut self.made, PixelType::U8x4)?;
        self.tool.resize(&source, &mut made, &ResizeOptions::new().resize_alg(how).use_alpha(false))?;
        let all = Rect { x: 0, y: 0, w: w as i32, h: (frame.len() / 4 / w) as i32 };
        let Some(seen) = to.intersect(&all) else { return Ok(()) };
        for y in seen.y..seen.y + seen.h {
            let at = |row: i32, x: i32, wide: usize| (row as usize * wide + x as usize) * 4;
            let (here, there) = (at(y, seen.x, w), at(y - to.y, seen.x - to.x, wide as usize));
            let long = seen.w as usize * 4;
            frame[here..here + long].copy_from_slice(&self.made[there..there + long]);
        }
        Ok(())
    }
}

/// The person doesn't see this window any more. (Not every desktop tells it.)
pub fn unseen(window: &Seen) -> bool {
    around::windows().is_ok_and(|now| now.iter().all(|n| n.id != window.id))
}

impl Films {
    /// A window that the person can't see now brings no pictures: the one that is here can be from a pause.
    fn hidden(&self) -> bool {
        self.parts.iter().any(|(part, _)| matches!(&part.of, Of::Window(w, _) if unseen(w)))
    }

    fn open(area: Rect, parts: Vec<Part>, pointer: Pointer, called_off: &AtomicBool) -> Result<Films, Error> {
        if let [part @ Part { of: Of::Window(window, place), .. }] = &parts[..] {
            let film = film::of_window(window, *place, pointer)?.ok_or_else(|| Error::msg("this desktop films no window by itself"))?.film;
            return Ok(Films { parts: vec![(part.clone(), film)], larger: Larger::default(), gaps: false, told: None, sharing: None, in_place_of: None });
        }
        let screen = |p: &Part| match &p.of {
            Of::Screen(screen) => Some(screen.clone()),
            Of::Window(..) | Of::Chosen => None,
        };
        let screens: Vec<_> = parts.iter().filter_map(screen).collect();
        let sharing = Sharing::begin();
        let films = match super::capture::asking(|| film::open(&screens, pointer, called_off)) {
            Ok(films) => films,
            Err(e) => {
                let Some(film::Stopped(at)) = e.downcast_ref::<film::Stopped>() else { return Err(e) };
                let by_person = sharing.is_some_and(|sharing| sharing.by_person(false, || Some(*at)));
                if !by_person {
                    return Err(Error::msg(format!("{e:#}")));
                }
                replay::off_too(Some("The screen is no longer shared, so nothing is recorded.".into()));
                return Err(e);
            }
        };
        let all = Rect { x: 0, y: 0, ..area };
        let filmed: i64 = parts.iter().filter_map(|p| p.to.intersect(&all)).map(|p| i64::from(p.w) * i64::from(p.h)).sum();
        Ok(Films { parts: parts.into_iter().zip(films).collect(), larger: Larger::default(), gaps: filmed < i64::from(area.w) * i64::from(area.h), told: None, sharing, in_place_of: None })
    }

    /// The parts that can be filmed now, after the screens changed. What is where can be another place,
    /// so the screens are found by their names.
    fn there(parts: &[Part]) -> Result<Vec<Part>, Error> {
        let now = screens::list()?;
        let still = |p: &Part| {
            let Of::Screen(screen) = &p.of else { return Some(p.clone()) };
            let screen = now.iter().find(|s| s.name == screen.name)?;
            let fits = p.from.x as u32 + p.from.width <= screen.pixels.0 && p.from.y as u32 + p.from.height <= screen.pixels.1;
            fits.then(|| Part { of: Of::Screen(screen.clone()), ..p.clone() })
        };
        Ok(parts.iter().filter_map(still).collect())
    }

    /// Since when the desktop sends nothing any more, or rests.
    fn stopped(&self) -> Option<Instant> {
        self.parts.iter().find_map(|(_, film)| film.stopped())
    }

    /// When the newest picture was on the screen, if there is a new one.
    fn look(&mut self) -> Result<Option<Instant>, String> {
        let mut newest = self.told.take();
        for (_, film) in &mut self.parts {
            newest = newest.max(film.look().map_err(|e| format!("{e:#}"))?);
        }
        Ok(newest)
    }

    fn read(&mut self, frame: &mut [u8], w: usize) -> Result<(), String> {
        if self.gaps {
            frame.fill(0);
        }
        for (part, film) in &mut self.parts {
            let to = part.to;
            let done = if (to.w as u32, to.h as u32) == (part.from.width, part.from.height) && to.x >= 0 && to.y >= 0 && (to.x + to.w) as usize <= w && (to.y + to.h) as usize * w * 4 <= frame.len() {
                film.read(part.from, &mut frame[(to.y as usize * w + to.x as usize) * 4..], w * 4)
            } else {
                self.larger.read(film.as_mut(), part, frame, w)
            };
            done.map_err(|e| format!("{e:#}"))?;
        }
        Ok(())
    }

    /// The pointer's ring in the frame.
    fn ring(&self) -> Option<Ring> {
        self.parts.iter().find_map(|(part, film)| {
            let ((x, y), held) = film.pointer()?;
            let along = |at: i32, from: i32, long: u32, to: i32, longer: i32| (at - from) * longer / long.max(1) as i32 + to;
            let (from, to) = (part.from, part.to);
            // (As large as the part around it.)
            let scale = film.scale() as f32 * to.w as f32 / from.width.max(1) as f32;
            Some(Ring { at: (along(x, from.x, from.width, to.x, to.w), along(y, from.y, from.height, to.y, to.h)), look: RingLook { held, scale } })
        })
    }
}

/// Opened by `prepare` for the recording that starts now.
static READY: Mutex<Option<(Rect, Pointer, Films)>> = Mutex::new(None);

/// Opens the films for a recording before it starts: the desktop can ask the person first, but not any
/// more once it was `called_off`. `Stopped`: the person ended the sharing meanwhile, and was told what that means.
/// The screen is filmed `in_place_of` a window that can't be filmed by itself.
pub fn prepare(area: Rect, pointer: Pointer, in_place_of: Option<Seen>, called_off: &AtomicBool) -> Result<(), Error> {
    let films = Films { in_place_of, ..Films::open(area, parts(area)?, pointer, called_off)? };
    ready().replace((area, pointer, films));
    Ok(())
}

/// The same for one window by itself, of which `area` was chosen. Gives the area that is filmed. None: the
/// desktop has no films of windows.
pub fn prepare_window(window: &Seen, area: Rect, pointer: Pointer) -> Result<Option<Rect>, Error> {
    // (On X11, where only a part of a window can be chosen, a unit is a pixel.)
    let place = Place { x: area.x, y: area.y, width: area.w as u32, height: area.h as u32 };
    let Some(filmed) = film::of_window(window, place, pointer)? else { return Ok(None) };
    let at = filmed.place.and_then(|shown| {
        if super::over::knows_pointer() {
            // (It can have moved, also partly off the screens.)
            return Some((shown.x, shown.y));
        }
        Plane::now()?.rect_of_place(shown).map(|r| (r.x, r.y))
    });
    Ok(Some(ready_window(filmed, at.unwrap_or((area.x, area.y)), Of::Window(Box::new(window.clone()), place), pointer)))
}

/// Lets the person choose a window in the desktop's own list, and opens its film. Gives the area that is
/// filmed, which is nowhere on the screens: the desktop doesn't tell where the window is.
pub fn prepare_chosen(pointer: Pointer, called_off: &AtomicBool) -> Result<Rect, Error> {
    let filmed = super::capture::asking(|| film::chosen(pointer.drawn, called_off))?;
    Ok(ready_window(filmed, (0, 0), Of::Chosen, pointer))
}

fn ready_window(film::Filmed { film, size: (w, h), .. }: film::Filmed, (x, y): (i32, i32), of: Of, pointer: Pointer) -> Rect {
    let area = crate::rec_native::recorded_area(Rect { x, y, w: w as i32, h: h as i32 });
    let from = Place { x: 0, y: 0, width: area.w as u32, height: area.h as u32 };
    ready().replace((area, pointer, Films { parts: vec![(Part { of, from, to: Rect { x: 0, y: 0, ..area } }, film)], larger: Larger::default(), gaps: false, told: None, sharing: None, in_place_of: None }));
    area
}

/// Whether the prepared film still goes on: a chosen window can be closed before the recording starts.
pub fn is_ready() -> bool {
    ready().as_mut().is_some_and(|(_, _, films)| {
        let look = films.look();
        films.told = look.as_ref().ok().copied().flatten();
        look.is_ok()
    })
}

/// The prepared film is one of a window, and that is gone: the screen would show what was behind it.
pub fn window_gone() -> bool {
    let of = |(_, _, films): &(Rect, Pointer, Films)| (films.in_place_of.clone(), films.parts.iter().any(|(part, _)| !matches!(part.of, Of::Screen(_))));
    let of = ready().as_ref().map(of);
    match of {
        Some((Some(window), _)) => unseen(&window),
        Some((None, by_itself)) => by_itself && !is_ready(),
        None => false,
    }
}

/// Closes the films of `prepare` when the recording didn't start.
pub fn forget() {
    let films = ready().take().map(|ready| ready.2);
    let Some(mut films) = films else { return };
    // (It can be the person who ended them: then replay doesn't film on either.)
    if films.sharing.take().is_some_and(|sharing| sharing.by_person(false, || films.stopped())) {
        replay::off_too(None);
    }
}

fn ready() -> MutexGuard<'static, Option<(Rect, Pointer, Films)>> {
    READY.lock().unwrap_or_else(|e| e.into_inner())
}

/// How often lost screens are looked for again (one was unplugged, or changed its size).
const TRY_AGAIN: Duration = Duration::from_secs(1);

/// Grabs frames at a steady rate and hands them to the encoder (dropping them when it's behind). True: the window was
/// closed before there was a picture of it.
#[allow(clippy::too_many_arguments)]
pub fn capture_loop(
    area: Rect,
    fps: u32,
    cursor: bool,
    _game: bool,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    unchanged: Arc<AtomicU64>,
    frames: SyncSender<Frame>,
    free: Receiver<Vec<u8>>,
    clock: Arc<RecClock>,
    extras: Extras,
) -> bool {
    let (w, h) = (area.w as usize, area.h as usize);
    let pointer = Pointer { drawn: cursor, told: extras.highlight };
    let (mut cam_was, mut ring_was, mut ring_drawn) = (0u64, None, None);
    // (A window stays the one that was prepared, also if the pointer's settings changed since: its area can
    // be nowhere on the screens. The person isn't asked twice either.)
    let fits = |r: &(Rect, Pointer, Films)| r.0 == area && (r.1 == pointer || film::is_asked_for() || r.2.parts.iter().any(|(part, _)| !matches!(part.of, Of::Screen(_))));
    let prepared = ready().take().filter(fits).map(|r| r.2);
    let mut films = prepared.or_else(|| told(parts(area).and_then(|parts| Films::open(area, parts, pointer, &AtomicBool::new(false)))));
    let mut sharing = films.as_mut().and_then(|f| f.sharing.take());
    let mut follow = |films: &Films| sharing.iter_mut().for_each(|sharing| sharing.follow(films.stopped()));
    let mut wanted: Vec<Part> = films.iter().flat_map(|f| &f.parts).map(|(part, _)| part.clone()).collect();
    let mut tried = Instant::now();
    // A picture came; the screens' newest one isn't in a frame yet, and is from then.
    let (mut any, mut waiting) = (false, None::<Instant>);
    // Something new since the last picture that went out or was missed. (One that is tried again isn't missing twice.)
    let (mut came, mut cam_seen) = (false, 0);
    let mut last_taken: Option<Instant> = None;
    let mut made = 0usize;
    // The screens in the last frame, and a buffer that wasn't needed.
    let (mut seen, mut spare) = (Vec::new(), None);
    clock.begin();
    let mut pace = Pace::new(Duration::from_nanos(1_000_000_000 / fps as u64));
    let mut late = Late::new(fps);
    let mut last_time: i64 = -1;
    // The newest picture can be from a pause.
    let mut in_pause = false;
    let begun = Instant::now();
    // The films that gave an error. They still know why.
    let mut broken = None;
    // What the person has to know about its end.
    let (mut says, mut gone) = (None, false);
    while goes_on(&stop, last_time >= 0, begun) {
        pace.wait();
        // (Stopped meanwhile: what comes up then isn't to be in it.)
        if !goes_on(&stop, last_time >= 0, begun) {
            break;
        }
        if films.is_none() && tried.elapsed() >= TRY_AGAIN {
            if wanted.is_empty() {
                wanted = told(parts(area)).unwrap_or_default();
            }
            broken = None;
            films = told(Films::there(&wanted).and_then(|parts| Films::open(area, parts, pointer, &AtomicBool::new(false))));
            tried = Instant::now();
        }
        // One of several screens is still missing. The others are filmed on until it is back.
        if let Some(some) = films.as_mut().filter(|f| f.parts.len() < wanted.len() && tried.elapsed() >= TRY_AGAIN) {
            let back = Films::there(&wanted).ok().filter(|parts| parts.len() > some.parts.len());
            if let Some(all) = back.and_then(|parts| Films::open(area, parts, pointer, &AtomicBool::new(false)).ok()) {
                (*some, any) = (all, false);
            }
            tried = Instant::now();
        }
        let look = films.as_mut().map(|films| late.look(|| films.look()));
        films.iter().for_each(&mut follow);
        match look {
            Some(Ok(new)) => {
                any |= new.is_some();
                came |= new.is_some();
                waiting = new.or(waiting);
            }
            Some(Err(e)) => {
                lost(&e);
                (broken, any, tried) = (films.take(), false, Instant::now());
            }
            None => {}
        }
        let closed = |part: &Part| matches!(&part.of, Of::Window(w, _) if last_time < 0 && unseen(w));
        if films.is_none() && (film::is_asked_for() || wanted.iter().any(|part| matches!(part.of, Of::Chosen) || closed(part))) {
            // The person or the desktop ended it, and the person isn't asked again.
            let window = wanted.iter().any(|part| !matches!(part.of, Of::Screen(_)));
            let what = if window { "The window was closed or is no longer shared" } else { "The screen is no longer shared" };
            gone = window && last_time < 0;
            says = (!gone).then(|| format!("{what}, so the recording ended there. It is being saved."));
            break;
        }
        if held(&clock, &stop, last_time >= 0) {
            (last_taken, in_pause) = (None, from_pause(in_pause, waiting));
            waiting = waiting.map(|_| Instant::now());
            continue;
        }
        let refresh = last_taken.is_none_or(|at| at.elapsed() >= REFRESH_AT_LEAST);
        let cam_now = extras.camera.as_ref().map_or(0, |c| c.seq());
        came |= cam_now != std::mem::replace(&mut cam_seen, cam_now);
        let ring_now = films.as_ref().filter(|_| extras.highlight).and_then(Films::ring);
        if waiting.is_none() && !refresh && cam_now == cam_was && ring_now == ring_was {
            unchanged.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        // (A picture that stays for many hours breaks the file off: without a film the last one goes out once more.)
        let once_more = !any && !seen.is_empty() && clock.stands_long(last_time);
        if !once_more && !(any && films.is_some()) {
            continue;
        }
        // A buffer to fill: one the encoder handed back, or a new one while there are few.
        let mut buf = match spare.take().ok_or(()).or_else(|()| free.try_recv()) {
            Ok(b) => b,
            Err(_) if made < QUEUE + 2 => {
                made += 1;
                vec![0u8; w * h * 4]
            }
            Err(_) => {
                dropped.fetch_add(u64::from(std::mem::take(&mut came)), Ordering::Relaxed);
                continue;
            }
        };
        in_pause = in_pause && films.as_ref().is_some_and(Films::hidden);
        if once_more {
            buf.clone_from(&seen);
        } else if in_pause {
            buf.fill(0);
        } else if let Some((films_now, Err(e))) = films.as_mut().map(|films| { let read = films.read(&mut buf, w); (films, read) }) {
            lost(&e);
            follow(films_now);
            (broken, any, tried) = (films.take(), false, Instant::now());
            made -= 1; // that buffer is gone; another may be made
            continue;
        } else if !seen.is_empty() && films.as_ref().is_some_and(|f| f.parts.iter().any(|(_, film)| film.comes_back())) {
            buf.clone_from(&seen);
        }
        if buf == seen && !refresh && cam_now == cam_was && ring_now == ring_was {
            // Something changed elsewhere on the screen.
            (waiting, came) = (None, false);
            spare = Some(buf);
            unchanged.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        // (It closed since `window_gone` looked: the encoder takes its time to start. A film of the window itself can
        // still have its last picture.)
        if last_time < 0 && films.as_ref().is_some_and(|f| f.hidden() || f.in_place_of.as_ref().is_some_and(unseen)) {
            gone = true;
            break;
        }
        seen.clone_from(&buf);
        if let Some(cam) = &extras.camera {
            if let Some(pic) = cam.latest() {
                crate::webcam::blend(&mut buf, w, &pic, crate::webcam::place(&cam.plan, (pic.w, pic.h), (w as u32, h as u32)));
            }
            cam_was = cam_now;
        }
        if let Some(ring) = &ring_now {
            ring.lay(&mut buf, w, h, &mut ring_drawn);
        }
        ring_was = ring_now;
        // The time when the picture was on the screen, so it's in step with the sound.
        let age = waiting.take().map_or(Duration::ZERO, |at| at.elapsed());
        let t = (clock.ticks() - (age.as_nanos() / 100) as i64).max(last_time + 1);
        last_time = t;
        last_taken = Some(Instant::now());
        match frames.try_send(Frame { px: buf, time: t }) {
            Ok(()) => came = false,
            Err(TrySendError::Full(_)) => {
                last_taken = None; // (What changed is still to come.)
                dropped.fetch_add(u64::from(std::mem::take(&mut came)), Ordering::Relaxed);
                made -= 1;
            }
            Err(TrySendError::Disconnected(_)) => break,
        }
    }
    // Where the video ends (the last picture lasts until then), then dropping `frames` tells
    // the encoder to finish.
    let end = clock.end().max(last_time + 1);
    let _ = frames.send(Frame { px: Vec::new(), time: end });
    drop(frames);
    // (Replay waits for the end of this thread. Its setting is off before that.)
    let broke = films.is_none();
    let films = films.or(broken);
    let by_person = sharing.is_some_and(|sharing| sharing.by_person(broke, || films.as_ref().and_then(Films::stopped)));
    match says {
        says if by_person => replay::off_too(says),
        says => says.into_iter().for_each(crate::faults::say),
    }
    gone
}

fn told<T>(got: Result<T, Error>) -> Option<T> {
    got.inspect_err(|e| lost(&format!("{e:#}"))).ok()
}

fn lost(e: &str) {
    crate::applog::line(&format!("Warning: the screen can't be recorded now: {e}"));
}

/// Whether the next picture is from a pause. Not without a new one: then it was in the recording before.
fn from_pause(was: bool, waiting: Option<Instant>) -> bool {
    was || waiting.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_from_before_a_pause_stays() {
        assert!(!from_pause(false, None) && from_pause(false, Some(Instant::now())) && from_pause(true, None));
    }

    #[test]
    fn a_stop_takes_only_the_first_picture() {
        let (clock, stop, begun) = (RecClock::default(), AtomicBool::new(false), Instant::now());
        clock.set_paused(true);
        assert!(held(&clock, &stop, false) && held(&clock, &stop, true));
        stop.store(true, Ordering::SeqCst);
        // Without a picture yet it still takes one, or the file would be empty.
        assert!(goes_on(&stop, false, begun) && !held(&clock, &stop, false));
        // With one, a pause holds until the end: what's on the screen then was not to be recorded.
        assert!(!goes_on(&stop, true, begun) && held(&clock, &stop, true));
        // (None comes: a screen that can't be read doesn't keep the recording open.)
        assert!(!goes_on(&stop, false, begun - Duration::from_secs(2)));
    }
}
