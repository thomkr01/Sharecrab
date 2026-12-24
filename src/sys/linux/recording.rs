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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What is to be recorded.
struct Planned {
    area: Rect,
    gif: bool,
    info: NameInfo,
    /// Recording stops by itself after this many seconds (0 = not).
    limit: u64,
}

#[derive(Default)]
struct Now {
    /// It starts then.
    pending: Option<(Planned, Instant)>,
    /// It is starting now, which can take as long as the person needs to answer the desktop.
    starting: bool,
    recording: Option<Recording>,
    /// What it records.
    area: Option<Rect>,
    /// Still being written after they were stopped: Sharecrab waits for them at its end.
    finishing: Vec<JoinHandle<()>>,
    /// The recording in the tray icon's tip.
    tip: String,
}

static NOW: Mutex<Now> = Mutex::new(Now { pending: None, starting: false, recording: None, area: None, finishing: Vec::new(), tip: String::new() });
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
    now.starting || now.recording.is_some() || !now.finishing.is_empty()
}

pub fn paused() -> bool {
    now().recording.as_ref().is_some_and(Recording::paused)
}

/// The recorded area and what the bar says about it. None: nothing runs or counts down.
pub fn state() -> Option<(Rect, State)> {
    let now = now();
    if let Some((plan, at)) = &now.pending {
        let left = at.saturating_duration_since(Instant::now());
        return Some((crate::rec_native::recorded_area(plan.area), State { secs: left.as_secs_f64().ceil() as u64, counting_down: true, limit: plan.limit, ..Default::default() }));
    }
    let r = now.recording.as_ref()?;
    Some((now.area?, State { secs: r.elapsed().as_secs(), paused: r.paused(), counting_down: false, limit: r.limit, mic: r.microphone() }))
}

pub fn tip() -> String {
    now().tip.clone()
}

/// The actions of a recording that runs. Whether this was one.
pub fn act(shared: &Arc<Shared>, action: Action) -> bool {
    match action {
        Action::StopRecording => stop(shared),
        Action::PauseRecording => pause(shared),
        Action::AbortRecording => end(shared, record::abort),
        a if starts(a) && on() => stop(shared),
        _ => return false,
    }
    true
}

fn starts(action: Action) -> bool {
    use Action::*;
    matches!(action, RecordVideo | RecordGif | RecordCustomRegion | RecordGifCustomRegion | RecordActiveWindow | RecordGifActiveWindow)
}

/// Record what an action says. Whether it was one of these.
pub fn begin(shared: &Arc<Shared>, action: Action, settings: &Settings, front: NameInfo) -> bool {
    let gif = matches!(action, Action::RecordGif | Action::RecordGifCustomRegion | Action::RecordGifActiveWindow);
    let area = match action {
        Action::RecordVideo | Action::RecordGif => native::pick_area(shared, Pick::AreaOrWindow).map(|Picked { area, .. }| area),
        Action::RecordCustomRegion | Action::RecordGifCustomRegion => actions::fixed_region(shared),
        Action::RecordActiveWindow | Action::RecordGifActiveWindow => {
            let area = capture::window_rect(capture::foreground_window());
            if area.is_none() {
                shared.send(Event::Failed("No active window to record.".into()));
            }
            area
        }
        _ => return false,
    };
    let Some(area) = area else { return true };
    let plan = Planned { area, gif, info: front, limit: settings.record_length_secs as u64 };
    match settings.record_delay_secs.min(60) as u64 {
        0 => {
            now().starting = true;
            look_after(shared, Some(plan));
        }
        wait => {
            now().pending = Some((plan, Instant::now() + Duration::from_secs(wait)));
            shared.send(Event::Recording(true));
            look_after(shared, None);
        }
    }
    true
}

fn start(shared: &Arc<Shared>, Planned { area, gif, info, .. }: Planned) {
    now().starting = true;
    replay::make_way(shared);
    let settings = shared.settings();
    let pointer = Pointer { drawn: settings.record_cursor, told: settings.record_highlight };
    drop(settings);
    let started = film::prepare(crate::rec_native::recorded_area(area), pointer, &CALLED_OFF);
    let started = match started {
        // (Said already.)
        _ if CALLED_OFF.load(Ordering::SeqCst) => Err(String::new()),
        Ok(()) => record::start(shared, area, gif, info),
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
            now.area = Some(crate::rec_native::recorded_area(area));
            drop(now);
            shared.send(Event::Recording(true));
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
        (Some((_, at)), _) => format!("recording in {} s", at.saturating_duration_since(Instant::now()).as_secs_f64().ceil()),
        (None, Some(r)) => {
            // (It's open during a pause too.)
            let mic = if r.microphone() { ", microphone on" } else { "" };
            if r.paused() { format!("recording paused{mic}") } else { format!("recording{mic} (click tray menu to stop)") }
        }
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
