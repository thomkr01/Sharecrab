//! Frames for a recording: a part of the plane of all screens, at a steady rate.

use super::capture::Plane;
use crate::capture::Rect;
use crate::clock::RecClock;
use crate::rec_native::{Extras, Frame, Pace, QUEUE, REFRESH_AT_LEAST};
use sharecrab_linux::film::{self, Pointer};
use sharecrab_linux::{screens, Can, Error, Place, Screen, Seen};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Whether this desktop lets its screens be filmed. Asked once: it doesn't change while the desktop runs.
pub fn can() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    *CAN.get_or_init(|| film::can() == Can::Yes)
}

/// The films of the screens that an area touches.
struct Films {
    parts: Vec<(Part, Box<dyn film::Film>)>,
    /// The frame has places without a screen.
    gaps: bool,
    /// When the newest picture was on the screen, if `is_ready` was told that already.
    told: Option<Instant>,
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
    /// Where it is in the frame.
    to: (usize, usize),
}

fn parts(area: Rect) -> Result<Vec<Part>, Error> {
    let part = |(screen, at): (&Screen, Rect)| {
        let p = area.intersect(&at)?;
        let from = Place { x: p.x - at.x, y: p.y - at.y, width: p.w as u32, height: p.h as u32 };
        Some(Part { of: Of::Screen(screen.clone()), from, to: ((p.x - area.x) as usize, (p.y - area.y) as usize) })
    };
    Ok(Plane::new(screens::list()?).screens().filter_map(part).collect())
}

impl Films {
    fn open(area: Rect, parts: Vec<Part>, pointer: Pointer, called_off: &AtomicBool) -> Result<Films, Error> {
        if let [part @ Part { of: Of::Window(window, place), .. }] = &parts[..] {
            let film = film::of_window(window, *place, pointer)?.ok_or_else(|| Error::msg("this desktop films no window by itself"))?.film;
            return Ok(Films { parts: vec![(part.clone(), film)], gaps: false, told: None });
        }
        let screen = |p: &Part| match &p.of {
            Of::Screen(screen) => Some(screen.clone()),
            Of::Window(..) | Of::Chosen => None,
        };
        let screens: Vec<_> = parts.iter().filter_map(screen).collect();
        let films = super::capture::asking(|| film::open(&screens, pointer, called_off))?;
        let filmed: u64 = parts.iter().map(|p| u64::from(p.from.width) * u64::from(p.from.height)).sum();
        Ok(Films { parts: parts.into_iter().zip(films).collect(), gaps: filmed < area.w as u64 * area.h as u64, told: None })
    }

    /// Opens the same parts again after the screens changed. What is where can be another place now,
    /// so the screens are found by their names.
    fn open_again(area: Rect, parts: &[Part], pointer: Pointer) -> Result<Films, Error> {
        let now = screens::list()?;
        let still = |p: &Part| {
            let Of::Screen(screen) = &p.of else { return Some(p.clone()) };
            let screen = now.iter().find(|s| s.name == screen.name)?;
            let fits = p.from.x as u32 + p.from.width <= screen.pixels.0 && p.from.y as u32 + p.from.height <= screen.pixels.1;
            fits.then(|| Part { of: Of::Screen(screen.clone()), ..p.clone() })
        };
        Self::open(area, parts.iter().filter_map(still).collect(), pointer, &AtomicBool::new(false))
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
            let (x, y) = part.to;
            film.read(part.from, &mut frame[(y * w + x) * 4..], w * 4).map_err(|e| format!("{e:#}"))?;
        }
        Ok(())
    }

    /// Where the pointer's ring goes in the frame (its top-left corner), and whether a button is held.
    fn ring(&self, size: i32) -> Option<((i32, i32), bool)> {
        self.parts.iter().find_map(|(part, film)| {
            let ((x, y), held) = film.pointer()?;
            let along = |at: i32, from: i32, to: usize| at - from + to as i32 - size / 2;
            Some(((along(x, part.from.x, part.to.0), along(y, part.from.y, part.to.1)), held))
        })
    }
}

/// Opened by `prepare` for the recording that starts now.
static READY: Mutex<Option<(Rect, Pointer, Films)>> = Mutex::new(None);

/// Opens the films for a recording before it starts: the desktop can ask the person first, but not any
/// more once it was `called_off`.
pub fn prepare(area: Rect, pointer: Pointer, called_off: &AtomicBool) -> Result<(), Error> {
    let films = Films::open(area, parts(area)?, pointer, called_off)?;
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
    ready().replace((area, pointer, Films { parts: vec![(Part { of, from, to: (0, 0) }, film)], gaps: false, told: None }));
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

/// Closes the films of `prepare` when the recording didn't start.
pub fn forget() {
    let films = ready().take();
    drop(films);
}

fn ready() -> MutexGuard<'static, Option<(Rect, Pointer, Films)>> {
    READY.lock().unwrap_or_else(|e| e.into_inner())
}

/// How often lost screens are looked for again (one was unplugged, or changed its size).
const TRY_AGAIN: Duration = Duration::from_secs(1);

/// Grabs frames at a steady rate and hands them to the encoder (dropping them when it's behind).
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
) {
    let (w, h) = (area.w as usize, area.h as usize);
    let rings = [crate::webcam::ring(false), crate::webcam::ring(true)];
    let ring_size = rings[0].w as i32;
    let pointer = Pointer { drawn: cursor, told: extras.highlight };
    let (mut cam_was, mut ring_was) = (0u64, None);
    // (A window stays the one that was prepared, also if the pointer's settings changed since: its area can
    // be nowhere on the screens.)
    let fits = |r: &(Rect, Pointer, Films)| r.0 == area && (r.1 == pointer || r.2.parts.iter().any(|(part, _)| !matches!(part.of, Of::Screen(_))));
    let prepared = ready().take().filter(fits).map(|r| r.2);
    let mut films = prepared.or_else(|| told(parts(area).and_then(|parts| Films::open(area, parts, pointer, &AtomicBool::new(false)))));
    let mut wanted: Vec<Part> = films.iter().flat_map(|f| &f.parts).map(|(part, _)| part.clone()).collect();
    let mut tried = Instant::now();
    // A picture came; the screens' newest one isn't in a frame yet, and is from then.
    let (mut any, mut waiting) = (false, None::<Instant>);
    let mut last_taken: Option<Instant> = None;
    let mut made = 0usize;
    // The screens in the last frame, and a buffer that wasn't needed.
    let (mut seen, mut spare) = (Vec::new(), None);
    clock.begin();
    let mut pace = Pace::new(Duration::from_nanos(1_000_000_000 / fps as u64));
    let mut last_time: i64 = -1;
    while !stop.load(Ordering::SeqCst) {
        pace.wait();
        if films.is_none() && tried.elapsed() >= TRY_AGAIN {
            if wanted.is_empty() {
                wanted = told(parts(area)).unwrap_or_default();
            }
            films = told(Films::open_again(area, &wanted, pointer));
            tried = Instant::now();
        }
        match films.as_mut().map(Films::look) {
            Some(Ok(new)) => {
                any |= new.is_some();
                waiting = new.or(waiting);
            }
            Some(Err(e)) => {
                lost(&e);
                (films, any, tried) = (None, false, Instant::now());
            }
            None => {}
        }
        if films.is_none() && (film::is_asked_for() || wanted.iter().any(|part| matches!(part.of, Of::Chosen))) {
            // The person or the desktop ended it, and the person isn't asked again.
            let window = wanted.iter().any(|part| !matches!(part.of, Of::Screen(_)));
            let what = if window { "The window was closed or is no longer shared" } else { "The screen is no longer shared" };
            crate::tasks::failed(format!("{what}, so the recording ended there. It is being saved."));
            break;
        }
        if clock.paused() {
            last_taken = None;
            waiting = waiting.map(|_| Instant::now());
            continue;
        }
        let refresh = last_taken.is_none_or(|at| at.elapsed() >= REFRESH_AT_LEAST);
        let cam_now = extras.camera.as_ref().map_or(0, |c| c.seq());
        let ring_now = films.as_ref().filter(|_| extras.highlight).and_then(|f| f.ring(ring_size));
        if waiting.is_none() && !refresh && cam_now == cam_was && ring_now == ring_was {
            unchanged.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let Some(films_now) = films.as_mut().filter(|_| any) else { continue };
        // A buffer to fill: one the encoder handed back, or a new one while there are few.
        let mut buf = match spare.take().ok_or(()).or_else(|()| free.try_recv()) {
            Ok(b) => b,
            Err(_) if made < QUEUE + 2 => {
                made += 1;
                vec![0u8; w * h * 4]
            }
            Err(_) => {
                dropped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
        };
        if let Err(e) = films_now.read(&mut buf, w) {
            lost(&e);
            (films, any, tried) = (None, false, Instant::now());
            made -= 1; // that buffer is gone; another may be made
            continue;
        }
        if buf == seen && !refresh && cam_now == cam_was && ring_now == ring_was {
            // Something changed elsewhere on the screen.
            waiting = None;
            spare = Some(buf);
            unchanged.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        seen.clone_from(&buf);
        if let Some(cam) = &extras.camera {
            if let Some(pic) = cam.latest() {
                crate::webcam::blend(&mut buf, w, &pic, crate::webcam::place(&cam.plan, (pic.w, pic.h), (w as u32, h as u32)));
            }
            cam_was = cam_now;
        }
        if let Some((at, held)) = ring_now {
            crate::webcam::blend_clipped(&mut buf, w, h, &rings[held as usize], at);
        }
        ring_was = ring_now;
        // The time when the picture was on the screen, so it's in step with the sound.
        let age = waiting.take().map_or(Duration::ZERO, |at| at.elapsed());
        let t = (clock.ticks() - (age.as_nanos() / 100) as i64).max(last_time + 1);
        last_time = t;
        last_taken = Some(Instant::now());
        match frames.try_send(Frame { px: buf, time: t }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                dropped.fetch_add(1, Ordering::Relaxed);
                made -= 1;
            }
            Err(TrySendError::Disconnected(_)) => break,
        }
    }
    // Where the video ends (the last picture lasts until then), then dropping `frames` tells
    // the encoder to finish.
    let end = clock.ticks().max(last_time + 1);
    let _ = frames.send(Frame { px: Vec::new(), time: end });
}

fn told<T>(got: Result<T, Error>) -> Option<T> {
    got.inspect_err(|e| lost(&format!("{e:#}"))).ok()
}

fn lost(e: &str) {
    crate::applog::line(&format!("Warning: the screen can't be recorded now: {e}"));
}
