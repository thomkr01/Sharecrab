//! A recording from the action that starts it to the one that stops it. A thread of its own looks
//! after it (its start delay, its longest length, the tip in the tray), as the helper thread can be
//! waiting for the person.

use super::capture;
use super::{film, native, replay};
use crate::actions::{self, Pick, Picked};
use crate::capture::Rect;
use crate::naming::NameInfo;
use crate::overlays::recording::State;
use crate::record::{self, Recording};
use crate::settings::{Action, Settings};
use crate::tasks::{self, Event, Shared};
use sharecrab_linux::film::{self as films, Pointer};
use sharecrab_linux::{around, Seen};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What is to be recorded.
struct Planned {
    area: Rect,
    of: Of,
    gif: bool,
    info: NameInfo,
    /// Recording stops by itself after this many seconds (0 = not).
    limit: u64,
}

enum Of {
    /// All that is in the area.
    Screen,
    /// The window that was there, by itself: what lies over it isn't recorded.
    Window(Seen),
    /// A window that the person still has to choose in the desktop's own list.
    ToChoose,
    /// The window that they chose. Its film is open already.
    Chosen,
}

impl Planned {
    /// The area on the screens. Where a chosen window is, nobody tells: then it's a point at the lower edge.
    fn shown(&self) -> Rect {
        match self.of {
            Of::Screen | Of::Window(_) => crate::rec_native::recorded_area(self.area),
            Of::ToChoose | Of::Chosen => nowhere(),
        }
    }
}

/// The point at the lower edge of the first screen, where the recording bar has room above it.
fn nowhere() -> Rect {
    let screen = capture::Plane::now().and_then(|plane| plane.rects.first().copied());
    let on = screen.unwrap_or(Rect { x: 0, y: 0, w: 0, h: 0 });
    Rect { x: on.x + on.w / 2, y: on.y + on.h, w: 0, h: 0 }
}

#[derive(Default)]
struct Now {
    /// It starts then.
    pending: Option<(Planned, Instant)>,
    /// It is starting now, which can take as long as the person needs to answer the desktop.
    starting: bool,
    /// The person chooses the window for it in the desktop's list. Nothing is recorded yet.
    choosing: bool,
    recording: Option<Recording>,
    /// What it records.
    area: Option<Rect>,
    /// It films a window by itself, so nothing that lies over it.
    alone: bool,
    /// Still being written after they were stopped: Sharecrab waits for them at its end.
    finishing: Vec<JoinHandle<()>>,
    /// It films a fullscreen game.
    game: bool,
    /// The recording in the tray icon's tip.
    tip: String,
}

static NOW: Mutex<Now> = Mutex::new(Now { pending: None, starting: false, choosing: false, recording: None, area: None, alone: false, finishing: Vec::new(), game: false, tip: String::new() });
static RECORDING: AtomicBool = AtomicBool::new(false);
/// The one that is starting was called off. (Changed only while `NOW` is locked.)
static CALLED_OFF: AtomicBool = AtomicBool::new(false);

fn now() -> MutexGuard<'static, Now> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

/// A recording runs, or counts down. (One before it may still be being saved.)
pub fn on() -> bool {
    RECORDING.load(Ordering::SeqCst)
}

/// A recording starts, runs or is still being saved: replay waits for it.
pub fn busy() -> bool {
    let mut now = now();
    now.finishing.retain(|j| !j.is_finished());
    now.starting && !now.choosing || now.recording.is_some() || !now.finishing.is_empty()
}

pub fn paused() -> bool {
    now().recording.as_ref().is_some_and(Recording::paused)
}

/// The recorded area and what the bar says about it. None: nothing runs or counts down.
pub fn state() -> Option<(Rect, State)> {
    let now = now();
    if let Some((plan, at)) = &now.pending {
        let left = at.saturating_duration_since(Instant::now());
        return Some((plan.shown(), State { secs: left.as_secs_f64().ceil() as u64, counting_down: true, limit: plan.limit, ..Default::default() }));
    }
    let r = now.recording.as_ref()?;
    Some((now.area?, State { secs: r.elapsed().as_secs(), paused: r.paused(), counting_down: false, limit: r.limit, mic: r.microphone() }))
}

/// The part of the screens that is in a recording now, with all that lies there.
pub fn filmed() -> Option<Rect> {
    let now = now();
    now.area.filter(|_| (now.starting || now.recording.is_some()) && !now.alone)
}

pub fn tip() -> String {
    now().tip.clone()
}

/// The actions of a recording that runs. Whether this was one.
pub fn act(shared: &Arc<Shared>, action: Action) -> bool {
    if starts(action) {
        let end = Instant::now() + ENDS_WITHIN;
        while ends() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    match action {
        Action::StopRecording => stop(shared),
        Action::PauseRecording => pause(shared),
        Action::AbortRecording => end(shared, record::abort),
        a if starts(a) && on() => stop(shared),
        _ => return false,
    }
    true
}

/// How long the next recording waits for one that was called off: the desktop closes its question first.
const ENDS_WITHIN: Duration = Duration::from_secs(2);

/// Whether the last one is about to be over. There is nothing left of it to stop, so an action that
/// starts a recording means the next one.
fn ends() -> bool {
    let now = now();
    on() && (CALLED_OFF.load(Ordering::SeqCst) || !now.starting && now.pending.is_none() && now.recording.is_none())
}

fn starts(action: Action) -> bool {
    use Action::*;
    matches!(action, RecordVideo | RecordGif | RecordCustomRegion | RecordGifCustomRegion | RecordActiveWindow | RecordGifActiveWindow)
}

/// Record what an action says. Whether it was one of these.
pub fn begin(shared: &Arc<Shared>, action: Action, settings: &Settings, front: NameInfo) -> bool {
    let gif = matches!(action, Action::RecordGif | Action::RecordGifCustomRegion | Action::RecordGifActiveWindow);
    if crate::sys::chooses_window() && matches!(action, Action::RecordActiveWindow | Action::RecordGifActiveWindow) {
        {
            // (Nothing is filmed yet, also not the area of the last recording.)
            let mut now = now();
            (now.game, now.starting, now.choosing, now.area) = (false, true, true, None);
        }
        let area = Rect { x: 0, y: 0, w: 0, h: 0 };
        // (Which program the window is of, the desktop doesn't tell either.)
        look_after(shared, Some(Planned { area, of: Of::ToChoose, gif, info: NameInfo::default(), limit: settings.record_length_secs as u64 }));
        return true;
    }
    let mut window = None;
    let area = match action {
        Action::RecordVideo | Action::RecordGif => native::pick_area(shared, Pick::AreaOrWindow).map(|Picked { area, .. }| {
            window = native::picked_window(area);
            area
        }),
        Action::RecordCustomRegion | Action::RecordGifCustomRegion => actions::fixed_region(shared),
        Action::RecordActiveWindow | Action::RecordGifActiveWindow => {
            window = around::front().ok().flatten();
            let area = capture::window_rect(capture::foreground_window());
            if area.is_none() {
                shared.send(Event::Failed("No active window to record.".into()));
            }
            area
        }
        _ => return false,
    };
    if let Some(area) = area {
        begin_with(shared, settings, area, window, gif, native::picked_info(area, front), false);
    }
    true
}

/// Record this area now, or after the start delay. `game`: it's the screen of a fullscreen game.
pub fn begin_with(shared: &Arc<Shared>, settings: &Settings, area: Rect, window: Option<Seen>, gif: bool, info: NameInfo, game: bool) {
    now().game = game;
    let of = window.map_or(Of::Screen, Of::Window);
    let plan = Planned { area, of, gif, info, limit: settings.record_length_secs as u64 };
    match delay(settings) {
        None => {
            now().starting = true;
            look_after(shared, Some(plan));
        }
        Some(wait) => {
            now().pending = Some((plan, Instant::now() + wait));
            counts_down(shared);
            look_after(shared, None);
        }
    }
}

fn delay(settings: &Settings) -> Option<Duration> {
    let seconds = settings.record_delay_secs.min(60) as u64;
    (seconds > 0).then(|| Duration::from_secs(seconds))
}

/// Said once a countdown has begun.
fn counts_down(shared: &Arc<Shared>) {
    shared.send(Event::Recording(true));
    // (The tip has nothing new, but the menu and the bar do.)
    native::renew_tray();
}

/// The person chooses a window in the desktop's list. Then it counts down, or the recording starts.
fn choose(shared: &Arc<Shared>, plan: Planned) {
    let (pointer, wait) = {
        let settings = shared.settings();
        (Pointer { drawn: settings.record_cursor, told: settings.record_highlight }, delay(&settings))
    };
    super::toast::make_way();
    let chosen = film::prepare_chosen(pointer, &CALLED_OFF);
    let mut now = now();
    now.choosing = false;
    let called_off = CALLED_OFF.swap(false, Ordering::SeqCst);
    match chosen {
        Ok(area) if !called_off => {
            let plan = Planned { area, of: Of::Chosen, ..plan };
            let Some(wait) = wait else {
                drop(now);
                return start(shared, plan);
            };
            now.starting = false;
            now.pending = Some((plan, Instant::now() + wait));
            drop(now);
            counts_down(shared);
        }
        chosen => {
            now.starting = false;
            drop(now);
            film::forget();
            over();
            shared.send(Event::Recording(false));
            // (That it was called off is said already.)
            let why = chosen.err().filter(|_| !called_off).and_then(|e| native::unchosen(&e));
            why.into_iter().for_each(|why| shared.send(Event::Failed(why)));
        }
    }
}

fn start(shared: &Arc<Shared>, plan: Planned) {
    if matches!(plan.of, Of::ToChoose) {
        return choose(shared, plan);
    }
    let shown = plan.shown();
    let Planned { mut area, of, gif, info, .. } = plan;
    {
        let mut now = now();
        (now.starting, now.area, now.alone) = (true, Some(shown), false);
    }
    replay::make_way(shared);
    super::toast::make_way();
    let settings = shared.settings();
    let pointer = Pointer { drawn: settings.record_cursor, told: settings.record_highlight };
    drop(settings);
    let (window, chosen) = match of {
        Of::Window(window) => (Some(window), false),
        of => (None, matches!(of, Of::Chosen)),
    };
    // Else the screen would be recorded where the window was.
    let gone = window.as_ref().is_some_and(|w| around::windows().is_ok_and(|now| now.iter().all(|n| n.id != w.id))) || chosen && !film::is_ready();
    let wanted = window.is_some();
    let by_itself = window.filter(|_| !gone).and_then(|w| {
        let film = film::prepare_window(&w, area, pointer);
        film.inspect_err(|e| crate::applog::line(&format!("The window couldn't be recorded by itself: the screen is recorded there. {e:#}"))).ok()?
    });
    let alone = chosen || by_itself.is_some();
    let started = match by_itself {
        Some(shown) => {
            area = shown;
            Ok(())
        }
        None if gone || chosen => Ok(()),
        None => film::prepare(crate::rec_native::recorded_area(area), pointer, &CALLED_OFF),
    };
    let started = match started {
        _ if gone => Err("The window was closed or minimised before the recording started.".into()),
        // (Said already.)
        _ if CALLED_OFF.load(Ordering::SeqCst) => Err(String::new()),
        Ok(()) => {
            let game = now().game;
            record::start(shared, area, gif, game, info)
        },
        Err(e) => {
            native::unread(&e);
            Err(native::why_unread())
        }
    };
    if started.is_err() {
        film::forget();
    }
    let mut now = now();
    now.starting = false;
    if CALLED_OFF.swap(false, Ordering::SeqCst) {
        now.finishing.extend(started.map(|rec| record::abort(shared.clone(), rec)));
        drop(now);
        return over();
    }
    match started {
        Ok(rec) => {
            now.recording = Some(rec);
            (now.area, now.alone) = (Some(if chosen { shown } else { crate::rec_native::recorded_area(area) }), alone);
            drop(now);
            shared.send(Event::Recording(true));
            if wanted && !alone {
                shared.send(Event::Status("The window can't be recorded by itself here: what lies over it is in the recording too.".into()));
            }
            tell();
        }
        Err(e) => {
            drop(now);
            over();
            shared.send(Event::Recording(false));
            let folder = shared.settings().screenshots_root();
            shared.send(if tasks::nearly_full(&folder) {
                Event::NotSaved(Box::new(tasks::NotSaved { full: true, says: format!("{} There's no room for a recording.", tasks::is_full(&folder)), folder, held: tasks::Held::Nothing }))
            } else {
                Event::Failed(e)
            });
        }
    }
}

/// Looks 5 times a second, until the recording is over. `at_once` starts first, on this thread too: the
/// desktop can ask the person, and the one that takes the keys has to hear a stop meanwhile.
fn look_after(shared: &Arc<Shared>, at_once: Option<Planned>) {
    tell();
    if RECORDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let shared = shared.clone();
    std::thread::spawn(move || {
        if let Some(plan) = at_once {
            start(&shared, plan);
        }
        while on() {
            std::thread::sleep(Duration::from_millis(200));
            let (due, ended) = {
                let mut now = now();
                let ended = now.recording.as_ref().is_some_and(|r| r.ended() || r.limit > 0 && r.elapsed().as_secs() >= r.limit);
                let due = now.pending.take_if(|(_, at)| *at <= Instant::now());
                now.starting |= due.is_some();
                (due, ended)
            };
            if let Some((plan, _)) = due {
                start(&shared, plan);
            } else if ended {
                stop(&shared);
            }
            tell();
        }
    });
}

fn over() {
    RECORDING.store(false, Ordering::SeqCst);
    now().tip.clear();
    // (Its menu can say that a recording runs while the tip never did: one that did not start.)
    native::renew_tray();
}

/// Renews the tip in the tray when it has changed.
fn tell() {
    let mut now = now();
    let tip = match (&now.pending, &now.recording) {
        (None, Some(r)) => crate::traymenu::recording_tip(r.paused(), now.game, r.microphone()),
        _ => String::new(),
    };
    if now.tip != tip {
        now.tip = tip;
        drop(now);
        native::renew_tray();
    }
}

fn pause(shared: &Arc<Shared>) {
    let paused = now().recording.as_ref().map(Recording::toggle_pause);
    match paused {
        Some(true) => shared.send(Event::Status("Recording paused. The same hotkey or button goes on.".into())),
        Some(false) => shared.send(Event::Status("Recording again.".into())),
        None => {}
    }
    tell();
}

fn stop(shared: &Arc<Shared>) {
    end(shared, record::stop);
}

/// Ends the recording with `how`. One that is counting down is called off.
fn end(shared: &Arc<Shared>, how: fn(Arc<Shared>, Recording) -> JoinHandle<()>) {
    let (pending, starting, recording) = {
        let mut now = now();
        let starting = now.starting && !CALLED_OFF.swap(true, Ordering::SeqCst);
        (now.pending.take(), starting, now.recording.take())
    };
    if starting {
        films::take_back();
    }
    if pending.is_some() {
        // (That of a chosen window is open already.)
        film::forget();
    }
    if pending.is_some() || starting {
        shared.send(Event::Recording(false));
        shared.send(Event::Status("The recording was called off before it started.".into()));
    }
    if pending.is_some() || recording.is_some() {
        over();
    }
    if let Some(rec) = recording {
        let job = how(shared.clone(), rec);
        let mut now = now();
        now.finishing.retain(|j| !j.is_finished());
        now.finishing.push(job);
    }
}

/// Sharecrab ends: what was recorded is still saved.
pub fn finish(shared: &Arc<Shared>) {
    stop(shared);
    // One that is starting ends as soon as it has started. (The person may never answer the desktop.)
    let end = Instant::now() + Duration::from_secs(5);
    while now().starting && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let jobs = std::mem::take(&mut now().finishing);
    for job in jobs {
        let _ = job.join();
    }
}
