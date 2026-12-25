//! The helper thread: it hears the hotkeys, the tray and other starts of Sharecrab, and runs the
//! actions. Actions wait for the person, so they stay off the thread that draws.

use super::capture::{self, Plane};
use super::{recording, replay};
use super::scrollui;
use super::window::{self, MAIN};
use crate::actions::{self, Pick, Picked, Timer, HOTKEYS_OFF, UNREAD};
use crate::capture::Rect;
use crate::naming::NameInfo;
use crate::overlays;
use crate::settings::{Action, Hotkey, Settings};
use crate::tasks::{self, Event, Shared, Steps};
use crate::traymenu;
use crate::updates::{held, FINISHING, FINISHING_TAKES};
use gpui::AsyncApp;
use image::RgbaImage;
use sharecrab_linux::windows::{self, Presses};
use sharecrab_linux::{around, backdrop, front, instance, keys, notices, tray, Bound, Can, Change, Heard, Key, Listening, NoPicture, OtherWindow, Picture, Screen};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

pub use super::highlight::highlighter_on;
pub use super::rulerbar::ruler_open;
pub use super::toolbar::{toggle_toolbar, toolbar_open, toolbar_place};
pub use crate::replay::most_megabytes as replay_megabytes;
pub use crate::actions::{auto_capture_on, busy, do_action};

enum Ask {
    Run(Action, bool),
    /// Capture this window, by what the desktop knows it by.
    Window(String),
    ShowMain,
    /// The tray icon, its tip or its menu has changed.
    Tray,
    Quit,
}

static ASKS: LazyLock<(Mutex<Sender<Ask>>, Mutex<Option<Receiver<Ask>>>)> = LazyLock::new(|| {
    let (tell, told) = channel();
    (Mutex::new(tell), Mutex::new(Some(told)))
});
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Sharecrab ends: what is still going on is called off.
static LEAVING: AtomicBool = AtomicBool::new(false);
static IN_TRAY: AtomicBool = AtomicBool::new(false);
static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn ask(what: Ask) {
    let _ = lock(&ASKS.0).send(what);
}

/// Ask the helper thread to run an action. `from_ui` hides the main window first.
pub fn run(action: Action, from_ui: bool) {
    // (A scrolling capture can start in the picker for an area too.)
    if matches!(action, Action::ScrollingCapture | Action::Region | Action::LastRegion) && scrollui::finish_running() {
        return;
    }
    match SHARED.get().cloned() {
        // At once: the seconds would be gone once the helper thread has time.
        Some(shared) if action == Action::SaveReplay => drop(tasks::spawn(move || do_action(shared, action, from_ui))),
        // (That thread waits for the person, and would do this after it.)
        Some(_) if actions::capturing() => crate::applog::line(&format!("{} skipped: another capture is still busy.", action.label())),
        _ => ask(Ask::Run(action, from_ui)),
    }
}

/// Capture one particular window (picked from the list in the Capture menu).
pub fn run_window(listed: isize) {
    if let Some(id) = capture::listed(listed).filter(|_| !actions::capturing()) {
        ask(Ask::Window(id));
    }
}

pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// Without its window, Sharecrab can still be used: from the tray, or with its hotkeys.
pub fn works_unseen() -> bool {
    IN_TRAY.load(Ordering::SeqCst) || lock(&LISTENING).is_some()
}

/// What to say the first time the window is closed and Sharecrab goes on.
pub fn still_runs() -> (&'static str, &'static str) {
    if IN_TRAY.load(Ordering::SeqCst) {
        let how = if super::key_commands().is_some() { "Right-click the tray icon for the menu or to exit." } else { "Hotkeys keep working. Right-click the tray icon for the menu or to exit." };
        return ("Still running in the tray", how);
    }
    ("Sharecrab is still running", "Hotkeys keep working. Start it again for its window; right-click its icon among your programs to exit.")
}

pub use super::leaving::signing_out;

/// End without a question, once everything is saved. False: this isn't the program with the window.
pub fn exit_now() -> bool {
    SHARED.get().map(|s| s.send(Event::Exit { ask: false })).is_some()
}

/// On the way out `since` then: an area that is still being picked is called off. Whether the desktop
/// asks something, which isn't waited for: a picture itself takes far less than 3 seconds. (The question
/// goes with the program.)
pub fn call_off(since: Instant) -> bool {
    LEAVING.store(true, Ordering::SeqCst);
    sharecrab_picker::call_off();
    super::menu::call_off();
    capture::ASKING.load(Ordering::SeqCst) > 0 && since.elapsed() > Duration::from_secs(3)
}

pub fn shutdown() {
    ask(Ask::Quit);
    let since = Instant::now();
    // The helper thread waits for an area that is still being picked, or a page that scrolls.
    while running() && !call_off(since) && since.elapsed().as_secs() < 180 {
        scrollui::finish_running();
        std::thread::sleep(Duration::from_millis(10));
    }
    super::highlight::end();
    // The desktop gives the hotkeys back.
    drop(lock(&LISTENING).take());
}

// ---------------------------------------------------------------- one copy

/// The test build has its own, so it runs beside the installed one.
const NAMES: [&str; 2] = ["sharecrab-dev", "sharecrab"];
const NAME: usize = if cfg!(debug_assertions) { 0 } else { 1 };
static ONLY: Mutex<Option<instance::Running>> = Mutex::new(None);
/// Another copy runs, and has this one's arguments.
static HANDED_OVER: AtomicBool = AtomicBool::new(false);

/// When another copy is already running, it gets this one's arguments, and this returns true.
pub fn signal_existing_instance(_wake: bool) -> bool {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--edit") {
        if let Some(p) = args.get_mut(i + 1) {
            // (That copy was started in another folder.)
            *p = std::path::absolute(&*p).map_or_else(|_| p.clone(), Into::into);
        }
    }
    match instance::claim(NAMES[NAME], &args, |args| {
        started_again(&args);
    }) {
        Ok(Some(only)) => *lock(&ONLY) = Some(only),
        Ok(None) => HANDED_OVER.store(true, Ordering::SeqCst),
        Err(e) => {
            eprintln!("Sharecrab: {e:#}");
            HANDED_OVER.store(true, Ordering::SeqCst);
        }
    }
    HANDED_OVER.load(Ordering::SeqCst)
}

/// The running copy got the picture with the arguments (`signal_existing_instance`).
pub fn edit_in_running(_: &Path) -> bool {
    HANDED_OVER.load(Ordering::SeqCst)
}

/// Have the running Sharecrab keep this in its settings. False when none is running.
pub fn format_to_running(name: &str) -> bool {
    // (The viewer itself holds no name, and a claim that is let go at once stops nobody.)
    matches!(instance::claim(NAMES[NAME], &[EDITOR_FORMAT.into(), name.into()], |_| {}), Ok(None))
}

const EDITOR_FORMAT: &str = "--editor-format";

/// Have the running Sharecrab close this window of its own.
pub fn close_in_running(window: isize) {
    let _ = instance::claim(NAMES[NAME], &[CLOSE_WINDOW.into(), window.to_string().into()], |_| {});
}

const CLOSE_WINDOW: &str = "--close-window";

/// The installed Sharecrab runs.
pub fn installed_runs() -> bool {
    held(NAMES[1])
}

/// Ask the other copy to end, and wait a while for that: it still saves its settings, or what it says
/// it finishes first. Whether it's gone.
pub fn end_running() -> bool {
    let since = Instant::now();
    loop {
        match instance::claim(NAMES[NAME], &["--quit".into()], |_| {}) {
            Ok(None) if since.elapsed().as_secs() < if held(FINISHING) { FINISHING_TAKES } else { 10 } => std::thread::sleep(Duration::from_millis(200)),
            gone => return matches!(gone, Ok(Some(_))),
        }
    }
}

/// What later starts asked for while this one was still starting.
static EARLY: Mutex<Vec<Vec<std::ffi::OsString>>> = Mutex::new(Vec::new());

fn started_again(args: &[std::ffi::OsString]) {
    let mut early = lock(&EARLY);
    if SHARED.get().is_none() {
        return early.push(args.to_vec());
    }
    drop(early);
    // (A file keeps its own name: that needn't be text.)
    let file = args.iter().position(|a| a == "--edit").and_then(|i| args.get(i + 1));
    let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    if args.iter().any(|a| a == "--quit") {
        exit_now();
    } else if let Some(action) = asked_action(&args) {
        run(action, false);
    } else if let Some(p) = file {
        if let Some(shared) = SHARED.get() {
            shared.send(Event::EditFile(p.into()));
        }
    } else if let Some(format) = args.iter().position(|a| a == EDITOR_FORMAT).and_then(|i| args.get(i + 1)) {
        if let Some(shared) = SHARED.get() {
            if let Ok(mut s) = shared.settings.lock() {
                s.editor_format = format.clone();
            }
            shared.settings().save();
        }
    } else if let Some(window) = args.iter().position(|a| a == CLOSE_WINDOW).and_then(|i| args.get(i + 1)) {
        if let Ok(window) = window.parse() {
            window::later(move |cx| window::close_asked(window, cx));
        }
    } else if !args.iter().any(|a| a == "--minimized" || a == "--tray") {
        ask(Ask::ShowMain);
    }
}

/// What a key of the desktop can be bound to.
const COMMANDS: &[(&str, Action)] = &[
    ("sharecrab --capture region", Action::Region),
    ("sharecrab --capture screen", Action::Fullscreen),
    ("sharecrab --capture live-region", Action::RegionLive),
    ("sharecrab --capture last-region", Action::LastRegion),
    ("sharecrab --capture window", Action::ActiveWindow),
    ("sharecrab --capture monitor", Action::ActiveMonitor),
    ("sharecrab --capture scrolling", Action::ScrollingCapture),
    ("sharecrab --capture text", Action::Ocr),
    ("sharecrab --capture qr", Action::QrScan),
    ("sharecrab --capture colour", Action::ColorPicker),
    ("sharecrab --capture video", Action::RecordVideo),
    ("sharecrab --capture gif", Action::RecordGif),
    ("sharecrab --capture video-fixed", Action::RecordCustomRegion),
    ("sharecrab --capture gif-fixed", Action::RecordGifCustomRegion),
    ("sharecrab --capture video-window", Action::RecordActiveWindow),
    ("sharecrab --capture gif-window", Action::RecordGifActiveWindow),
    ("sharecrab --capture stop", Action::StopRecording),
    ("sharecrab --capture pause", Action::PauseRecording),
    ("sharecrab --capture discard", Action::AbortRecording),
    ("sharecrab --capture replay", Action::SaveReplay),
    ("sharecrab --pin region", Action::PinRegion),
    ("sharecrab --pin clipboard", Action::PinClipboard),
    ("sharecrab --pin none", Action::ClosePins),
    ("sharecrab --show toolbar", Action::ActionsToolbar),
    ("sharecrab --show ruler", Action::RulerBar),
    ("sharecrab --show tray-menu", Action::TrayMenu),
    ("sharecrab --show pointer", Action::MouseHighlighter),
    ("sharecrab --show monitor-test", Action::MonitorTest),
    ("sharecrab --window on-top", Action::TopMost),
    ("sharecrab --window borderless", Action::Borderless),
];

/// Those that work here, each with what it does.
pub fn commands() -> Vec<(&'static str, &'static str)> {
    COMMANDS.iter().filter(|c| super::offers(c.1)).map(|c| (c.0, c.1.label())).collect()
}

/// Whether a key of the desktop started this: no window comes with it.
pub fn by_key(args: &[String]) -> bool {
    args.iter().any(|a| COMMANDS.iter().any(|c| c.0.split(' ').nth(1) == Some(a)))
}

/// What the command asks for, also when this desktop can't do it: then that is said. `--capture` alone is a region.
pub fn asked_action(args: &[String]) -> Option<Action> {
    let at = args.iter().position(|a| by_key(std::slice::from_ref(a)))?;
    let what = args.get(at + 1).map_or("region", String::as_str);
    let asked = format!("sharecrab {} {what}", args[at]);
    COMMANDS.iter().find(|c| c.0 == asked).map(|c| c.1)
}

/// What to say when no command has this word: nothing would come of it.
pub fn unknown_word(args: &[String]) -> Option<String> {
    let at = args.iter().position(|a| by_key(std::slice::from_ref(a)))?;
    if asked_action(args).is_some() {
        return None;
    }
    let words: Vec<_> = COMMANDS.iter().map(|c| c.0.split(' ').skip(1)).filter_map(|mut c| (c.next()? == args[at]).then(|| c.next())?).collect();
    let wrong = args.get(at + 1).map(|a| format!(", not \u{201C}{a}\u{201D}")).unwrap_or_default();
    Some(format!("{} takes one of these{wrong}: {}.", args[at], words.join(", ")))
}

pub struct Alone {
    _until_dropped: Option<std::fs::File>,
}

/// The test build and the installed Sharecrab share one history: as long as this is kept, the other
/// one doesn't start. The name of the other one is returned when it's running.
pub fn alone() -> Result<Alone, &'static str> {
    match instance::keep_out(NAMES[1 - NAME]) {
        Ok(None) => Err(["Sharecrab", "DevSharecrab"][NAME]),
        Ok(kept) => Ok(Alone { _until_dropped: kept }),
        // (No folder for running programs: there can be no other.)
        Err(_) => Ok(Alone { _until_dropped: None }),
    }
}

// ---------------------------------------------------------------- the thread

/// When each timer is over next. Auto capture's starts again by itself.
static TIMERS: Mutex<[Option<(Instant, Duration)>; 2]> = Mutex::new([None; 2]);

const fn place_of_timer(timer: Timer) -> usize {
    match timer {
        Timer::Auto => 0,
        Timer::Delay => 1,
    }
}

pub fn start_timer(timer: Timer, ms: u32) {
    let every = Duration::from_millis(ms.into());
    lock(&TIMERS)[place_of_timer(timer)] = Some((Instant::now() + every, every));
    if timer == Timer::Delay {
        hear_esc();
    }
    super::leaving::settle();
}

/// Esc calls off a capture that waits out its delay, also while another program is in front. Only X11
/// tells of keys that another program gets.
static ESC: Mutex<Option<Arc<Presses>>> = Mutex::new(None);

fn hear_esc() {
    let mut esc = lock(&ESC);
    if esc.is_some() || windows::can() != Can::Yes {
        return;
    }
    let Ok(presses) = Presses::of_key("Escape").map(Arc::new) else { return };
    *esc = Some(presses.clone());
    drop(esc);
    std::thread::spawn(move || {
        while let Ok(Some(_)) = presses.next() {
            // (Esc in the tray menu, or while an area is picked, is for those.)
            if actions::delay_runs() && !in_tray_menu() {
                actions::call_off_delay();
            }
        }
    });
}

pub fn stop_timer(timer: Timer) {
    if timer == Timer::Delay {
        if let Some(presses) = lock(&ESC).take() {
            presses.end();
        }
    }
    lock(&TIMERS)[place_of_timer(timer)] = None;
    super::leaving::settle();
}

/// Right after sign-in the desktop's tray can come later than Sharecrab.
const TRAY_AFTER: [u64; 5] = [2, 5, 15, 30, 60];

pub fn spawn(shared: Arc<Shared>) {
    let early = {
        let mut early = lock(&EARLY);
        let _ = SHARED.set(shared.clone());
        std::mem::take(&mut *early)
    };
    early.iter().for_each(|args| started_again(args));
    let Some(asks) = lock(&ASKS.1).take() else { return };
    RUNNING.store(true, Ordering::SeqCst);
    let settings = shared.settings();
    // The actions toolbar, when it was open last time.
    if settings.toolbar_open && super::offers(Action::ActionsToolbar) {
        toggle_toolbar(settings.toolbar_actions, settings.toolbar_place);
    }
    // (GNOME can take a while to answer at sign-in.)
    std::thread::spawn(super::settle_windows);
    super::leaving::listen();
    // (Where the desktop asks the person about it, replay starts with `window::ask_the_desktop`.)
    let replays = shared.clone();
    std::thread::spawn(move || {
        if !sharecrab_linux::film::is_asked_for() {
            replay::renew(&replays);
        }
    });
    let made = std::thread::Builder::new().name("sharecrab-host".into()).spawn(move || {
        let start = Instant::now();
        let (mut icon, mut looks) = (None, TRAY_AFTER.iter());
        let mut look_at = Some(start);
        let mut ends = false;
        // (A capture that waits out its delay is still made.)
        while !ends || busy() {
            if icon.is_none() && look_at.is_some_and(|at| at <= Instant::now()) {
                icon = add_tray(&shared);
                IN_TRAY.store(icon.is_some(), Ordering::SeqCst);
                look_at = looks.next().map(|secs| start + Duration::from_secs(*secs));
            }
            let due = due_timer();
            let next = lock(&TIMERS).iter().flatten().map(|t| t.0).chain(look_at.filter(|_| icon.is_none())).min();
            match due {
                Some(Timer::Auto) => actions::auto_capture_tick(shared.clone()),
                Some(Timer::Delay) => actions::delay_over(),
                None => {}
            }
            let asked = match next.filter(|_| due.is_none()) {
                Some(at) => asks.recv_timeout(at.saturating_duration_since(Instant::now())),
                None if due.is_some() => asks.recv_timeout(Duration::ZERO),
                None => asks.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match asked {
                Ok(Ask::Run(action, from_ui)) => {
                    do_action(shared.clone(), action, from_ui);
                    renew(&shared, &icon);
                }
                Ok(Ask::Window(id)) => actions::capture_window(&shared, || capture::raise(&id)),
                Ok(Ask::ShowMain) => actions::open_main(&shared),
                Ok(Ask::Tray) => renew(&shared, &icon),
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Ask::Quit) => ends = true,
                Err(RecvTimeoutError::Disconnected) => break,
            }
            // (Such as a recording that began or ended.)
            super::leaving::settle();
        }
        replay::finish();
        recording::finish(&shared);
        drop(icon);
        // Where the toolbar was, for next time.
        if let (Some(place), Ok(mut s)) = (toolbar_place(), shared.settings.lock()) {
            s.toolbar_place = Some(place);
            s.save();
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
    if made.is_err() {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

fn due_timer() -> Option<Timer> {
    let now = Instant::now();
    let mut timers = lock(&TIMERS);
    [Timer::Delay, Timer::Auto].into_iter().find(|t| {
        let slot = &mut timers[place_of_timer(*t)];
        match slot {
            Some((at, every)) if *at <= now => {
                *at = now + *every;
                true
            }
            _ => false,
        }
    })
}

// ---------------------------------------------------------------- hotkeys

static LISTENING: Mutex<Option<Listening>> = Mutex::new(None);
/// One question at a time. Apart from `LISTENING`, so that Sharecrab can end while it's open.
static ASKING: Mutex<()> = Mutex::new(());

/// Listen for the hotkeys as they are set now. The desktop can show them to the person first, so this
/// has a thread of its own.
pub fn reload_hotkeys() {
    listen_again(false);
}

/// `moved`: only the layout of the keyboard is another one.
fn listen_again(moved: bool) {
    /// Those that didn't work the last time.
    static PROBLEMS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let Some(shared) = SHARED.get().cloned() else { return };
    let _ = std::thread::Builder::new().name("sharecrab-keys".into()).spawn(move || {
        let _one = lock(&ASKING);
        drop(lock(&LISTENING).take());
        super::opener::look_for_print();
        super::look_for_hotkeys();
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| {
            if let Some(started) = crate::STARTED.get() {
                crate::applog::line(&format!("Startup time: {} ms", started.elapsed().as_millis()));
            }
        });
        // A window needs these answers to draw itself. The desktop can take long over one, and the window
        // would stand still for it, so they are asked for here, mostly before there is a window.
        Action::ALL.iter().for_each(|a| _ = super::offers(*a));
        _ = super::shows("Highlight the mouse pointer");
        if keys::can() != Can::Yes {
            crate::applog::line("Hotkeys: this desktop has none for Sharecrab (as it was started)");
            return;
        }
        let settings = shared.settings();
        let mut used = Vec::new();
        let wanted: Vec<(&Hotkey, Key)> = settings
            .hotkeys
            .iter()
            .filter(|hk| hk.key != 0 && super::offers(hk.action))
            .filter(|hk| !HOTKEYS_OFF.load(Ordering::SeqCst) || hk.action == Action::DisableHotkeys)
            .filter(|hk| {
                let new = !used.contains(&hk.combo());
                used.push(hk.combo());
                new
            })
            .filter_map(|hk| Some((hk, Key { id: id_of(hk), about: hk.action.label().into(), press: press_of(hk)? })))
            .collect();
        if !running() {
            return;
        }
        if wanted.is_empty() {
            lock(&PROBLEMS).clear();
            shared.send(Event::HotkeyProblems(Vec::new()));
            return;
        }
        let asked: Vec<Key> = wanted.iter().map(|w| w.1.clone()).collect();
        let actions: Vec<(String, Action)> = wanted.iter().map(|(hk, key)| (key.id.clone(), hk.action)).collect();
        let heard = move |heard: Heard| match heard {
            Heard::Pressed(id) => {
                if let Some((_, action)) = actions.iter().find(|a| a.0 == id) {
                    run(*action, false);
                }
            }
            Heard::Moved => {
                crate::applog::line("Hotkeys: the keyboard has another layout; asking again");
                listen_again(true);
            }
            Heard::Ended => {
                crate::applog::line("Hotkeys ended by the desktop; asking again");
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_secs(2));
                    reload_hotkeys();
                });
            }
        };
        match keys::listen(&asked, heard) {
            Ok(now) => {
                let mut problems = Vec::new();
                for ((hk, _), bound) in wanted.iter().zip(&now.keys) {
                    let what = format!("{} ({})", hk.text(), hk.action.label());
                    crate::applog::line(&format!("Hotkey {what}: {bound:?}"));
                    if !matches!(bound, Bound::Works(_)) {
                        problems.push(what);
                    }
                }
                *lock(&LISTENING) = Some(now);
                if !running() {
                    // (It ended meanwhile, and nobody else gives them back.)
                    drop(lock(&LISTENING).take());
                    return;
                }
                // (Not said anew at each change of the layout.)
                let before = std::mem::replace(&mut *lock(&PROBLEMS), problems.clone());
                if !moved || before != problems {
                    shared.send(Event::HotkeyProblems(problems));
                }
            }
            Err(e) => {
                crate::applog::line(&format!("Error: no hotkeys: {e:#}"));
                shared.send(Event::Failed(format!("The desktop gives Sharecrab no hotkeys: {e:#}.")));
            }
        }
    });
}

/// The same action and keys have the same name each time: the desktop remembers the person's answer by it.
fn id_of(hk: &Hotkey) -> String {
    format!("{:?}-{}", hk.action, press_of(hk).unwrap_or_default().replace('+', "-")).to_lowercase()
}

/// The keys as the desktop writes them. None: Linux has no name for that key here.
fn press_of(hk: &Hotkey) -> Option<String> {
    let key = match hk.key {
        0x2C => "Print".into(),
        0x13 => "Pause".into(),
        0x91 => "Scroll_Lock".into(),
        0x2D => "Insert".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "Prior".into(),
        0x22 => "Next".into(),
        k @ 0x70..=0x87 => format!("F{}", k - 0x6F),
        k @ (0x30..=0x39 | 0x41..=0x5A) => char::from_u32(k)?.to_lowercase().to_string(),
        _ => return None,
    };
    let held = [(hk.ctrl, "CTRL+"), (hk.alt, "ALT+"), (hk.shift, "SHIFT+"), (hk.win, "LOGO+")];
    Some(held.iter().filter(|h| h.0).map(|h| h.1).collect::<String>() + &key)
}

/// Whether other programs leave these keys free. (A Wayland desktop tells only once it has asked the
/// person for them.)
pub fn hotkey_free(hk: &Hotkey) -> bool {
    let Some(press) = press_of(hk).filter(|_| super::over::knows_pointer()) else { return true };
    let key = Key { id: id_of(hk), about: String::new(), press };
    keys::listen(&[key], |_| {}).is_ok_and(|asked| matches!(asked.keys[..], [Bound::Works(_)]))
}

// ---------------------------------------------------------------- the tray

static UPDATE_TIP: Mutex<String> = Mutex::new(String::new());

fn add_tray(shared: &Arc<Shared>) -> Option<tray::Shown<traymenu::Does>> {
    if tray::can() != Can::Yes {
        return None;
    }
    let shown = tray::show(&tray_icon(), &tray_tip(), icon_menu(shared), |does| does.map_or_else(icon_clicked, chosen));
    shown.inspect_err(|e| crate::applog::line(&format!("Error: no tray icon: {e:#}"))).ok()
}

/// A line of the tray menu was chosen.
fn chosen(does: traymenu::Does) {
    match does {
        traymenu::Does::Action(action) => run(action, false),
        traymenu::Does::Exit => {
            if let Some(shared) = SHARED.get() {
                shared.send(Event::Exit { ask: true });
            }
        }
        traymenu::Does::Replay => {
            if let Some(shared) = SHARED.get() {
                crate::replay::switch(shared, hotkey_free);
                replay::renew(shared);
                renew_tray();
                reload_hotkeys();
            }
        }
    }
}

/// A click on the tray icon. With an update waiting (the dot on the icon), straight to it.
fn icon_clicked() {
    ask(Ask::ShowMain);
    if let Some(shared) = SHARED.get().filter(|_| !lock(&UPDATE_TIP).is_empty()) {
        shared.send(Event::OpenAbout);
    }
}

fn renew(shared: &Arc<Shared>, icon: &Option<tray::Shown<traymenu::Does>>) {
    if let Some(icon) = icon {
        icon.renew(&tray_icon(), &tray_tip(), icon_menu(shared));
    }
}

/// The tray icon and its tip as they are now, also after another theme was chosen.
pub fn wants_recording_bar() -> bool {
    SHARED.get().is_some_and(|s| s.settings().record_bar)
}

pub fn renew_tray() {
    super::recbar::follow();
    ask(Ask::Tray);
}

fn tray_icon() -> RgbaImage {
    const SIDE: u32 = 48;
    let mut logo = crate::icons::logo_rgba(crate::icons::theme(), SIDE);
    if replay::keeps() {
        crate::icons::add_dot(&mut logo, SIDE, crate::icons::RED);
    } else if !lock(&UPDATE_TIP).is_empty() {
        crate::icons::add_dot(&mut logo, SIDE, crate::icons::AMBER);
    }
    logo
}

fn tray_tip() -> String {
    traymenu::tip(&recording::tip(), &replay::tip(), &lock(&UPDATE_TIP))
}

fn tray_menu(shared: &Arc<Shared>) -> Vec<Vec<traymenu::Line>> {
    // (Without hotkeys, the menu names none.)
    let hotkeys = super::key_commands().map_or_else(|| shared.settings().hotkeys, |_| Vec::new());
    let now = traymenu::Now {
        auto_capture: auto_capture_on(),
        recording: recording::on(),
        paused: recording::on().then(recording::paused),
        replay: shared.settings().replay,
        listens: replay::listens(),
    };
    traymenu::lines(now, &hotkeys)
}

/// The same for the tray, where the desktop draws the menu.
fn icon_menu(shared: &Arc<Shared>) -> tray::Menu<traymenu::Does> {
    let line = |l: traymenu::Line| {
        let keys = l.keys.map(|k| format!("   {k}")).unwrap_or_default();
        tray::Line { text: format!("{}{keys}", l.text), on: l.on, does: l.does }
    };
    tray_menu(shared).into_iter().map(|group| group.into_iter().map(line).collect()).collect()
}

static IN_TRAY_MENU: AtomicBool = AtomicBool::new(false);

/// The tray menu is open at the pointer. (The one of the tray icon is the desktop's.)
pub fn in_tray_menu() -> bool {
    IN_TRAY_MENU.load(Ordering::SeqCst)
}

/// The same menu at the pointer; once more closes it.
pub fn show_tray_menu() {
    let Some(shared) = SHARED.get().filter(|_| super::offers(Action::TrayMenu)) else { return };
    if IN_TRAY_MENU.swap(true, Ordering::SeqCst) {
        return super::menu::call_off();
    }
    let (mut lines, mut does) = (Vec::new(), Vec::new());
    for group in tray_menu(shared) {
        if !lines.is_empty() {
            lines.push(super::menu::Line::GAP);
            does.push(None);
        }
        for line in group {
            lines.push(super::menu::Line { text: line.text.into(), keys: line.keys.unwrap_or_default().into(), on: line.on });
            does.push(Some(line.does));
        }
    }
    window::later(move |cx| {
        cx.spawn(async move |cx| {
            let line = super::menu::choose(lines, super::over::last_pointed(), cx).await;
            IN_TRAY_MENU.store(false, Ordering::SeqCst);
            if let Some(does) = line.and_then(|i| does.get(i).copied().flatten()) {
                // The window that had the keyboard before the menu is in front again first.
                cx.background_executor().timer(Duration::from_millis(100)).await;
                chosen(does);
            }
        })
        .detach();
    });
}

// ---------------------------------------------------------------- notices

fn notice(title: String, text: String, picture: Option<RgbaImage>, clicked: impl FnOnce() + Send + 'static) {
    // (The desktop can take long to start its message part.)
    std::thread::spawn(move || {
        if let Err(e) = notices::show(&title, &text, picture.as_ref(), clicked) {
            crate::applog::line(&format!("Error: a message couldn't be shown: {e:#}"));
        }
    });
}

/// A capture's preview.
pub fn show_picture(img: RgbaImage, on_click: Box<dyn Fn() + Send>) {
    notice("Captured".into(), "Click to edit it.".into(), Some(img), move || on_click());
}

/// Called when a capture was saved: a click opens the file.
pub fn announce(title: &str, path: &str) {
    let path = PathBuf::from(path);
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    notice(title.into(), format!("{name}\nClick to open it."), None, move || tasks::open_path(&path));
}

pub fn update_notice(version: &str, ready: bool, say: bool) {
    *lock(&UPDATE_TIP) = traymenu::update_tip(version, ready);
    renew_tray();
    if say {
        let (title, text) = traymenu::update_message(version, ready);
        notice(title, text.into(), None, || {
            if let Some(shared) = SHARED.get() {
                shared.send(Event::OpenAbout);
            }
        });
    }
}

pub fn message(title: &str, text: &str) {
    notice(title.into(), text.into(), None, show_main);
}

/// Something didn't work, and there's no window to say it in.
pub fn failure(text: &str) {
    message(crate::APP_NAME, text);
}

/// Why the screens couldn't be read the last time.
static WHY: Mutex<Option<String>> = Mutex::new(None);
/// The desktop has to ask first, and Sharecrab's window has to be in front for that.
static ASK_FIRST: AtomicBool = AtomicBool::new(false);

/// The screens couldn't be read: say what the person can do about it, instead of `UNREAD`.
pub fn why_unread() -> String {
    lock(&WHY).take().unwrap_or_else(|| UNREAD.into())
}

/// What to say when the person got no window from the desktop's list. None: they chose none.
pub fn unchosen(why: &sharecrab_linux::Error) -> Option<String> {
    (why.downcast_ref() != Some(&NoPicture::Refused)).then(|| format!("Couldn't read the window: {why:#}."))
}

pub fn unread(why: &sharecrab_linux::Error) {
    let says = match why.downcast_ref::<NoPicture>() {
        Some(NoPicture::NeedsWindow) => {
            ASK_FIRST.store(true, Ordering::SeqCst);
            window::raise_window(MAIN);
            "The desktop asks you once if Sharecrab may take pictures, and only while its window is open. Try again now.".into()
        }
        Some(NoPicture::Refused) => "The desktop doesn't let Sharecrab take pictures. Allow screen sharing or screenshots for it in the desktop's settings, or answer yes the next time.".into(),
        Some(NoPicture::SomeScreens) => "Share all screens with Sharecrab: you still choose the area yourself.".into(),
        None => format!("Couldn't read the screen: {why:#}."),
    };
    let mut before = lock(&WHY);
    if before.as_ref() != Some(&says) {
        // (Not at each picture of the auto capture.)
        crate::applog::line(&format!("Error: no picture of the screen: {why:#}"));
    }
    *before = Some(says);
}

// ---------------------------------------------------------------- the main window

pub fn show_main() {
    window::raise_window(MAIN);
    if let Some(shared) = SHARED.get() {
        shared.send(Event::ShowWindow);
        crate::updates::check_now();
    }
}

/// Move our own window out of the way. Whether it was there.
pub fn put_away() -> bool {
    if ASK_FIRST.swap(false, Ordering::SeqCst) {
        // For the question only: Sharecrab's window is in this picture.
        let _ = capture::asking(|| sharecrab_linux::screens::picture(false));
    }
    while window::opening() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let shown = window::visible(MAIN);
    if shown {
        window::hide(MAIN);
        while window::visible(MAIN) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    shown
}

pub fn bring_back(_in_front: bool) {
    if !LEAVING.load(Ordering::SeqCst) {
        window::raise_window(MAIN);
    }
}

/// Sharecrab's window is open (not in the tray), or is within 5 seconds: it was just started.
pub fn wait_until_shown() -> bool {
    (0..100).any(|_| {
        let shown = window::visible(MAIN);
        if !shown {
            std::thread::sleep(Duration::from_millis(50));
        }
        shown
    })
}

/// The desktop chooses where a window comes up.
pub fn center_next_show() {}
pub fn take_center_next() -> bool {
    false
}
pub fn place_of(_: isize) -> Option<Vec<f32>> {
    window::main_place()
}
pub fn as_card(hwnd: isize, size: (f32, f32)) {
    window::resize(hwnd, size);
}

pub fn drag_card(hwnd: isize, _: (f32, f32), _: &gpui::App) {
    window::drag_pin(hwnd);
}

// ---------------------------------------------------------------- captures

pub fn screen_picture(r: Rect, cursor: bool) -> Option<RgbaImage> {
    capture::grab(r, cursor)
}

pub fn monitor_picture(cursor: bool) -> Option<RgbaImage> {
    capture::monitor(cursor)
}

/// Shows the frozen screens with `picker` and waits for what it gives back. None: the screens can't be
/// read, or the picker failed; both are said.
fn on_frozen_screens<T, F>(shared: &Arc<Shared>, help: Vec<&'static str>, picker: impl FnOnce(Vec<Picture>, sharecrab_picker::Look, AsyncApp) -> F + Send + 'static) -> Option<T>
where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T, sharecrab_linux::Error>> + 'static,
{
    let Some(pictures) = capture::pictures(false) else {
        shared.send(Event::Failed(why_unread()));
        return None;
    };
    with_picker(shared, help, move |look, cx| picker(pictures, look, cx))
}

/// Opens `picker` with the colour of its frame and with this help, and waits for what it gives back. None: it failed,
/// which is said.
fn with_picker<T, F>(shared: &Arc<Shared>, help: Vec<&'static str>, picker: impl FnOnce(sharecrab_picker::Look, AsyncApp) -> F + Send + 'static) -> Option<T>
where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T, sharecrab_linux::Error>> + 'static,
{
    let (tell, told) = channel();
    let accent = {
        let c = crate::icons::screen_accent();
        u32::from_be_bytes([0, c.r(), c.g(), c.b()])
    };
    let look = sharecrab_picker::Look { accent, font: crate::icons::text_font(), help };
    window::later(move |cx| {
        let picking = picker(look, cx.clone());
        cx.spawn(async move |_| {
            let _ = tell.send(picking.await);
        })
        .detach();
    });
    match told.recv() {
        Ok(Ok(picked)) => Some(picked),
        Ok(Err(e)) => {
            shared.send(Event::Failed(format!("The area picker couldn't open: {e:#}.")));
            None
        }
        Err(_) => None,
    }
}

thread_local! {
    /// The turn of the wheel that ended the last pick, and with it asked for a scrolling capture.
    static TURNED: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
    /// The window that a click took in the last pick, with the area that this gave.
    static CLICKED: std::cell::RefCell<Option<(Rect, sharecrab_linux::Seen)>> = const { std::cell::RefCell::new(None) };
}

/// Keeps which window a click took. `among`: the places that were given to the picker.
fn clicked(area: Rect, among: &[sharecrab_linux::Place], which: Option<usize>) {
    let place = which.and_then(|i| among.get(i));
    let window = place.and_then(|place| around::windows().ok()?.into_iter().find(|w| w.place == *place));
    CLICKED.set(window.map(|w| (area, w)));
}

/// The window that was clicked to pick this area.
pub fn picked_window(area: Rect) -> Option<sharecrab_linux::Seen> {
    CLICKED.with_borrow(|c| c.as_ref().filter(|(r, _)| *r == area).map(|(_, w)| w.clone()))
}

/// An area of the frozen screens, picked by the person. None: called off, or the screens can't be read.
pub fn pick_area(shared: &Arc<Shared>, pick: Pick) -> Option<Picked> {
    let wheel = pick == Pick::Scrolling && super::offers(Action::ScrollingCapture);
    // (Before the picker, so that it isn't one of them.)
    let windows = if pick == Pick::Area { Vec::new() } else { sharecrab_picker::windows() };
    let (help, given) = (overlays::picker_hint(wheel, !windows.is_empty()), windows.clone());
    let (plane, picked) = on_frozen_screens(shared, help, move |pictures, look, mut cx| async move {
        let plane = Plane::new(pictures.iter().map(|p| p.screen.clone()).collect());
        Ok((plane, sharecrab_picker::pick(pictures, windows, wheel, look, &mut cx).await?))
    })?;
    TURNED.set(picked.as_ref().and_then(|p| p.turned));
    picked.map(|p| {
        super::over::pointed(p.pointer);
        let area = plane.rect_of(p.area);
        clicked(area, &given, p.clicked);
        Picked { area, picture: p.image }
    })
}

/// An area picked while the screens go on, and how to take its picture. None: called off, or it can't be picked.
fn pick_live(shared: &Arc<Shared>) -> Option<(Rect, impl Fn(bool) -> Option<RgbaImage> + Send + 'static)> {
    let Some(plane) = Plane::now() else {
        shared.send(Event::Failed(UNREAD.into()));
        return None;
    };
    let screens: Vec<Screen> = plane.screens().map(|(s, _)| s.clone()).collect();
    let windows = sharecrab_picker::windows();
    let wheel = super::offers(Action::ScrollingCapture);
    let (help, given) = (overlays::picker_hint(wheel, !windows.is_empty()), windows.clone());
    let all = screens.clone();
    let picked = with_picker(shared, help, move |look, mut cx| async move { sharecrab_picker::pick_live(all, windows, wheel, look, &mut cx).await })??;
    super::over::pointed(picked.pointer);
    TURNED.set(picked.turned);
    let area = plane.rect_of(picked.area);
    clicked(area, &given, picked.clicked);
    // The screens are drawn again without the layer first.
    std::thread::sleep(Duration::from_millis(100));
    let (on, part) = (screens[picked.area.screen].name.clone(), picked.area.part);
    Some((area, move |cursor| capture::grab_picked(&on, part, cursor)))
}

/// A picture of the window in front: by itself, or see-through with its shadow.
pub fn window_picture(_: capture::Window, r: Rect, s: &Settings, now: bool) -> Box<dyn FnOnce() -> Option<RgbaImage> + Send> {
    let cursor = s.show_cursor;
    // (That one is made of the window in front, which can be a dialog of this one.)
    if s.window_transparent && super::composited() && capture::window_rect(capture::Window::Front) == Some(r) {
        super::toast::make_way();
        let shots = backdrop::front(crate::imgtools::GREY).inspect_err(|e| crate::applog::line(&format!("Error: no see-through window: {e:#}"))).ok().flatten();
        let picture = shots.and_then(|shots| crate::imgtools::see_through(&shots)).or_else(|| screen_picture(r, cursor));
        return Box::new(move || picture);
    }
    actions::now_or_later(now, move || capture::window_at(r, cursor).or_else(|| screen_picture(r, cursor)))
}

pub fn program_in_front() -> NameInfo {
    let front = front::window();
    named(front.program, front.title)
}

/// A window's program and title, for the file name. Sharecrab isn't named as a program.
fn named(program: String, title: String) -> NameInfo {
    let own = program.to_lowercase().contains("sharecrab");
    NameInfo { process: if own { String::new() } else { program }, title, ..Default::default() }
}

pub fn name_info(_: capture::Window) -> NameInfo {
    program_in_front()
}

/// Those of the window that was picked; for another area, of the program that was in front.
pub fn picked_info(area: Rect, front: NameInfo) -> NameInfo {
    picked_window(area).map_or(front, |w| named(w.program, w.title))
}

/// The window that was clicked to pick this area, by itself: without what lies over it. None: no window
/// was clicked, or the desktop shows windows only as they are on the screen.
pub fn window_alone(area: Rect, cursor: bool) -> Option<Box<dyn FnOnce() -> Option<RgbaImage> + Send>> {
    capture::window_alone(picked_window(area)?, area, cursor)
}

/// The wheel was turned while an area was picked: a scrolling capture of it, with `crop` as its first
/// picture. Else `crop` is given back.
pub fn scroll_if_asked(shared: &Arc<Shared>, sel: Rect, crop: RgbaImage) -> Result<Option<RgbaImage>, RgbaImage> {
    let Some(turned) = TURNED.take() else { return Err(crop) };
    Ok(scrollui::capture(shared, sel, crop, Some(turned)))
}

/// A fullscreen game is in front, and the capture was made from it. False: none is, or the desktop
/// doesn't tell.
pub fn took_from_game(shared: &Arc<Shared>, action: Action, settings: &Settings, front: &NameInfo) -> bool {
    let Some(screen) = capture::filled_screen() else { return false };
    actions::take_from_game(shared, action, screen, settings, front.clone());
    true
}

/// Record the screen that a fullscreen game has.
pub fn record_game(shared: &Arc<Shared>, settings: &Settings, screen: Rect, gif: bool, info: NameInfo) {
    recording::begin_with(shared, settings, screen, None, gif, info, true);
}

/// The quick task menu: right after a capture, a menu at the pointer says what to do with
/// it. None: called off (the capture is dropped).
pub fn quick_task_menu() -> Option<Steps> {
    if !super::over::can() {
        // (From settings that came over from another desktop.)
        return SHARED.get().map(|s| Steps::from(&s.settings()));
    }
    let tasks = tasks::quick_tasks();
    let lines = tasks.iter().map(|t| t.0).chain(["", "Cancel"]).map(Into::into).collect();
    let (tell, told) = channel();
    window::later(move |cx| {
        cx.spawn(async move |cx| {
            let _ = tell.send(super::menu::choose(lines, super::over::last_pointed(), cx).await);
        })
        .detach();
    });
    let chosen = told.recv().ok().flatten()?;
    tasks.into_iter().nth(chosen).map(|t| t.1)
}

// ---------------------------------------------------------------- windows of other programs

pub fn can_change(what: Change) -> bool {
    static CAN: OnceLock<[Can; 2]> = OnceLock::new();
    let [top, border] = CAN.get_or_init(|| [Change::OnTop, Change::Borderless].map(front::can_change));
    *(if what == Change::OnTop { top } else { border }) == Can::Yes
}

/// The windows as they were listed last, each with its number for Sharecrab.
static OTHERS: Mutex<Vec<(isize, OtherWindow)>> = Mutex::new(Vec::new());

fn list_others() {
    let now = front::list().unwrap_or_else(|e| {
        crate::applog::line(&format!("Error: the windows couldn't be listed: {e:#}"));
        Vec::new()
    });
    let mut known = lock(&OTHERS);
    let before = std::mem::take(&mut *known);
    // (The numbers of closed windows aren't given again.)
    static NEXT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(1);
    let number = |w: &OtherWindow| before.iter().find(|(_, b)| b.id == w.id).map_or_else(|| NEXT.fetch_add(1, Ordering::SeqCst), |b| b.0);
    *known = now.into_iter().map(|w| (number(&w), w)).collect();
}

/// The windows of other programs: number, title and program.
pub fn other_windows() -> Vec<(isize, String, String)> {
    list_others();
    lock(&OTHERS).iter().map(|(n, w)| (*n, w.title.clone(), w.program.clone())).collect()
}

/// The window in front, if it's another program's.
pub fn other_in_front() -> Option<isize> {
    list_others();
    lock(&OTHERS).iter().find(|(_, w)| w.front).map(|w| w.0)
}

fn other<T>(w: isize, of: impl FnOnce(&mut OtherWindow) -> T) -> Option<T> {
    lock(&OTHERS).iter_mut().find(|(n, _)| *n == w).map(|(_, window)| of(window))
}

fn set_other(w: isize, what: Change, on: bool) -> Result<(), String> {
    let id = other(w, |w| w.id.clone()).ok_or("That window is gone.")?;
    front::change(&id, what, on).map_err(|e| format!("The desktop couldn't change that window: {e:#}."))?;
    other(w, |w| *(if what == Change::OnTop { &mut w.on_top } else { &mut w.borderless }) = on);
    Ok(())
}

/// Whether a window stays on top of the others.
pub fn is_on_top(w: isize) -> bool {
    other(w, |w| w.on_top).unwrap_or(false)
}

/// Keep any program's window on top, or not.
pub fn set_on_top(w: isize, on: bool) -> Result<(), String> {
    set_other(w, Change::OnTop, on)
}

/// Whether a window fills its screen without a border.
pub fn is_borderless(w: isize) -> bool {
    other(w, |w| w.borderless).unwrap_or(false)
}

/// Make any program's window borderless, filling its screen; the desktop puts it back as it was.
pub fn set_borderless(w: isize, on: bool) -> Result<(), String> {
    set_other(w, Change::Borderless, on)
}

/// The person went to another program while an area was picked. The desktop doesn't tell.
pub fn take_left() -> bool {
    false
}

/// The actions that this system does its own way. False: it's none of them.
pub fn own_action(shared: &Arc<Shared>, action: Action, from_ui: bool, _: bool) -> bool {
    match action {
        Action::RulerBar if !from_ui && !super::rulerbar::ruler_open() && capture::filled_screen().is_some() && shared.settings().never_leave_fullscreen => actions::not_in_game("Ruler bar"),
        Action::RulerBar => super::rulerbar::toggle_ruler(),
        Action::MouseHighlighter => super::highlight::toggle(shared),
        Action::MonitorTest => super::screentest::open(),
        _ => return recording::act(shared, action),
    }
    true
}

pub fn own_capture(shared: &Arc<Shared>, action: Action, settings: &Settings, front: NameInfo, hide: bool) {
    match action {
        // (`sys::chooses_window`: nobody tells which one is active, nor which one it is then.)
        Action::ActiveWindow => match capture::chosen_window(settings.show_cursor) {
            Ok(picture) => actions::finish(shared, Some(picture), NameInfo::default(), true, "Window"),
            Err(e) => unchosen(&e).into_iter().for_each(|why| shared.send(Event::Failed(why))),
        },
        Action::ScrollingCapture => {
            if let Some(Picked { area, picture }) = pick_area(shared, Pick::Scrolling) {
                if let Some(long) = scrollui::capture(shared, area, picture, TURNED.take()) {
                    actions::finish(shared, Some(long), picked_info(area, front), false, "Scrolling capture");
                }
            }
        }
        Action::RegionLive => {
            if let Some((area, picture)) = pick_live(shared) {
                if let Ok(mut s) = shared.settings.lock() {
                    s.last_region = Some([area.x, area.y, area.w, area.h]);
                }
                let info = picked_info(area, front);
                if let Some(turned) = TURNED.take() {
                    if let Some(long) = picture(false).and_then(|first| scrollui::capture(shared, area, first, Some(turned))) {
                        actions::finish(shared, Some(long), info, false, "Scrolling capture");
                    }
                    return;
                }
                let cursor = settings.show_cursor;
                match window_alone(area, cursor) {
                    Some(w) => actions::finish_with(shared, actions::now_or_later(hide, move || w().or_else(|| picture(cursor))), info, false, "Region"),
                    None => actions::finish(shared, picture(cursor), info, false, "Region"),
                }
            }
        }
        Action::ColorPicker => {
            let colour = on_frozen_screens(shared, overlays::COLOUR_HINT.into(), |pictures, look, mut cx| async move { sharecrab_picker::pick_colour(pictures, look, &mut cx).await });
            if let Some(Some(colour)) = colour {
                actions::picked_colour(shared, colour);
            }
        }
        _ if recording::begin(shared, action, settings, front) => {}
        _ => shared.send(Event::Failed(UNREAD.into())),
    }
}

pub use recording::on as recording;
pub use recording::on as recording_now;

pub fn save_replay(shared: &Arc<Shared>) {
    crate::replay::save(shared, replay::saver(), program_in_front);
}

pub fn renew_replay() {
    if let Some(shared) = SHARED.get() {
        replay::renew(shared);
    }
}

/// Sharecrab has no part that runs as administrator here.
pub mod adminkeys {
    pub fn possible() -> bool {
        false
    }
}

/// There is one main window, and it isn't always there.
pub fn set_main_window(_: isize) {}
/// The desktop tells of the hotkeys (`reload_hotkeys`).
pub fn listen_keys() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hotkey_gets_the_names_of_linux() {
        let hk = Hotkey { action: Action::Region, ctrl: true, alt: false, shift: true, win: false, key: 0x2C };
        assert_eq!(press_of(&hk).as_deref(), Some("CTRL+SHIFT+Print"));
        assert_eq!(id_of(&hk), "region-ctrl-shift-print");
        assert_eq!(press_of(&Hotkey { key: 0x53, win: true, ..hk.clone() }).as_deref(), Some("CTRL+SHIFT+LOGO+s"));
        assert_eq!(press_of(&Hotkey { key: 0x07, ..hk }), None);
    }

    #[test]
    fn every_key_with_a_name_can_be_a_hotkey() {
        for key in (0..=0xFF).filter(|&key| !crate::settings::key_name(key).starts_with("Key ")) {
            let hk = Hotkey { action: Action::Region, ctrl: false, alt: false, shift: false, win: false, key };
            assert!(press_of(&hk).is_some(), "{}", crate::settings::key_name(key));
        }
    }

    #[test]
    fn an_action_is_asked_for_by_its_words() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(asked_action(&args("--capture region")) == Some(Action::Region));
        assert!(asked_action(&args("--capture")) == Some(Action::Region));
        assert!(asked_action(&args("--capture nothing")).is_none());
        assert!(asked_action(&args("--minimized")).is_none());
        // A word that is wrong or missing is said, with the right ones.
        for known in ["--capture region", "--capture", "--pin", "--window on-top", "--minimized", "--edit a.png"] {
            assert_eq!(unknown_word(&args(known)), None, "{known}");
        }
        assert_eq!(unknown_word(&args("--window ontop")).unwrap(), "--window takes one of these, not \u{201C}ontop\u{201D}: on-top, borderless.");
        assert!(unknown_word(&args("--capture regoin")).unwrap().contains("region, screen, live-region"));
        assert!(unknown_word(&args("--show")).unwrap().starts_with("--show takes one of these: toolbar"));
        // (Here no desktop runs that could do it, and `do_action` says so.)
        assert!(asked_action(&args("--window on-top")) == Some(Action::TopMost));
    }

    /// Here no window can lie over the others. Settings from another desktop, or a command, can still ask for one.
    #[test]
    fn what_is_not_here_is_said() {
        let (tell, told) = channel();
        let shared = Arc::new(Shared { settings: Mutex::new(Settings::default()), tx: Mutex::new(tell), wake: Default::default() });
        for action in [Action::TrayMenu, Action::PinClipboard, Action::ClosePins, Action::PinRegion] {
            // (Another test can be in the middle of a capture.)
            let says = (0..50).find_map(|_| {
                actions::do_action(shared.clone(), action, false);
                told.recv_timeout(Duration::from_millis(100)).ok()
            });
            assert!(matches!(&says, Some(Event::Failed(says)) if says.ends_with("isn't in Sharecrab for this desktop.")), "{}", action.label());
        }
    }

    /// The helper thread is with the person until the area is picked. Afterwards nothing that was asked for
    /// meanwhile comes up, as a second picker would, or stops the recording that has just begun.
    #[test]
    fn nothing_waits_behind_a_pick() {
        let (tell, told) = channel();
        let shared = Arc::new(Shared { settings: Mutex::new(Settings::default()), tx: Mutex::new(tell), wake: Default::default() });
        let _ = SHARED.set(shared.clone());
        actions::set_busy(&shared, true);
        for action in [Action::Region, Action::RecordVideo, Action::StopRecording, Action::PauseRecording, Action::SaveReplay] {
            run(action, false);
        }
        let saved = told.recv_timeout(Duration::from_secs(5));
        actions::set_busy(&shared, false);
        run(Action::Region, false);
        let asked = lock(&ASKS.1);
        let asked = asked.as_ref().unwrap().try_iter().filter(|a| matches!(a, Ask::Run(..))).count();
        // (Replay is off here, and that is said at once.)
        assert!(matches!(&saved, Ok(Event::Failed(says)) if says.starts_with("Replay is off")), "the replay waits");
        assert_eq!(asked, 1, "only the one after the pick");
    }
}
