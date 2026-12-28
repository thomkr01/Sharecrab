//! What an action does, on every system. How the screen is read, an area is picked or a window is put
//! away is the system's part (`crate::native`); it calls `do_action` on its helper thread, and
//! `delay_over` and `auto_capture_tick` when the timers it was asked for are over. Which action does
//! what is in the table of `crate::action`.

use crate::action::{Does, Filmed, Take};
use crate::capture::{self, Rect};
use crate::faults::{self, Code};
use crate::frozen;
use crate::locks::Mutex;
use crate::naming::NameInfo;
use crate::native;
use crate::settings::Action;
use crate::tasks::{self, Event, Shared};
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What the helper thread is asked to wait for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    /// Again and again: auto capture.
    Auto,
    /// A capture's delay is over.
    Delay,
}

/// What can be picked on the frozen screen.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Area,
    /// Or a window, with a click.
    AreaOrWindow,
    /// The same, and turning the wheel while dragging asks for a scrolling capture.
    Scrolling,
    /// The same, and the area can be drawn on before it's taken. `draws`: that is on from the start.
    Region { draws: bool },
}

impl Pick {
    pub fn scrolls(self) -> bool {
        matches!(self, Pick::Scrolling | Pick::Region { .. })
    }

    /// Whether the area is drawn on at first. None: that isn't offered.
    pub fn draws(self) -> Option<bool> {
        match self {
            Pick::Region { draws } => Some(draws),
            Pick::Area | Pick::AreaOrWindow | Pick::Scrolling => None,
        }
    }
}

/// The picked area and what was there.
pub struct Picked {
    pub area: Rect,
    pub picture: RgbaImage,
    pub draws: Draws,
}

/// Whether the person drew on it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Draws {
    No,
    /// Yes, and that is in the picture.
    Done(frozen::End),
    /// They want to, but it couldn't be done on the screen.
    InEditor,
}

impl Draws {
    /// What follows then of these steps, that the person chose for this picture just now, or in the settings.
    /// What was drawn on the screen needs no editor, unless they ask for one, and it's saved as in there.
    /// When Sharecrab ends, nothing can be asked: it's saved in any case.
    fn steps(self, mut steps: tasks::Steps, just_now: bool) -> tasks::Steps {
        match self {
            Draws::No => {}
            Draws::Done(end) if end.leaving => (steps.annotate, steps.save, steps.save_dialog) = (false, true, false),
            Draws::Done(_) if steps.annotate && !just_now => (steps.annotate, steps.save) = (false, true),
            Draws::Done(_) => {}
            Draws::InEditor => steps.annotate = true,
        }
        steps
    }
}

/// A capture that waits out its delay.
struct Delayed {
    shared: Arc<Shared>,
    action: Action,
    from_ui: bool,
    /// Sharecrab's window was put away for it.
    hidden: bool,
    /// Sharecrab doesn't end before it.
    _work: crate::working::Work,
}

/// Do what a hotkey, the tray menu or the window asks for. On the helper thread only.
pub fn do_action(shared: Arc<Shared>, action: Action, from_ui: bool) {
    let does = action.info().does;
    let from = if from_ui { " (from the window)" } else { "" };
    let recording = if native::recording_now() { " (while recording)" } else { "" };
    // Also while a capture is made: the seconds would be gone after it.
    if let Does::AtOnce(what) = does {
        return what(&shared, from_ui);
    }
    if capturing() {
        crate::applog::line(&format!("{} skipped: another capture is still busy.", action.label()));
        return;
    }
    crate::applog::line(&format!("Action: {}{from}{recording}", action.label()));
    if !crate::sys::offers(action) {
        // (From settings that came over from another desktop, or a command.)
        return shared.send(Event::Failed(format!("{} isn't in Sharecrab for this desktop.", action.label())));
    }
    match does {
        Does::Do(what) | Does::AtOnce(what) => what(&shared, from_ui),
        // (From the window it's in front already.)
        Does::Open(_) if over_a_game(&shared, from_ui) => not_in_game(action.label()),
        Does::Open(place) => {
            native::show_main();
            shared.send(Event::OpenPage(place));
        }
        Does::Film { .. } if native::stop_running(&shared) => {}
        Does::Film { .. } => capture_now(shared, action, from_ui, false),
        Does::Take(_) => {
            let delay = shared.settings().capture_delay_secs.clamp(0.0, 60.0);
            if delay > 0.0 {
                capture_later(&shared, action, from_ui, delay);
            } else {
                capture_now(shared, action, from_ui, false);
            }
        }
    }
}

// What the table names for actions that are over at once.

pub fn stop_recording(shared: &Arc<Shared>, _: bool) {
    native::stop_recording(shared);
}

pub fn pause_recording(shared: &Arc<Shared>, _: bool) {
    native::pause_recording(shared);
}

pub fn abort_recording(shared: &Arc<Shared>, _: bool) {
    native::abort_recording(shared);
}

pub fn save_replay(shared: &Arc<Shared>, _: bool) {
    native::save_replay(shared);
}

pub fn open_window(shared: &Arc<Shared>, _: bool) {
    open_main(shared);
}

pub fn open_folder(shared: &Arc<Shared>, from_ui: bool) {
    if over_a_game(shared, from_ui) {
        return not_in_game(Action::OpenScreenshotsFolder.label());
    }
    let dir = shared.settings().screenshots_root();
    let _ = std::fs::create_dir_all(&dir);
    tasks::open_path(&dir);
}

pub fn stop_uploads(shared: &Arc<Shared>, _: bool) {
    crate::outgoing::stop_all();
    shared.send(Event::Status("Uploads stopped.".into()));
}

pub fn show_tray_menu(_: &Arc<Shared>, _: bool) {
    native::show_tray_menu();
}

/// A window that comes up now would take a game out of fullscreen, and the person doesn't want that.
fn over_a_game(shared: &Shared, from_ui: bool) -> bool {
    !from_ui && shared.settings().never_leave_fullscreen && crate::gamecap::fullscreen_foreground().is_some()
}

pub fn preview_clipboard(shared: &Arc<Shared>, from_ui: bool) {
    // Over a fullscreen game nothing pops up: it waits in Sharecrab's window.
    let game = over_a_game(shared, from_ui);
    if !game {
        native::show_main();
    }
    let shared = shared.clone();
    tasks::after_saves(move || {
        let found = tasks::read_clipboard().map(|content| {
            let sizes = content.sizes();
            (content, sizes)
        });
        if game && found.is_some() {
            native::message("Clipboard ready to upload", "Open Sharecrab to see it and upload it.");
        } else if game {
            native::message("Nothing to upload", "The clipboard has no picture, file or text to upload.");
        }
        shared.send(Event::ClipboardPreview(!game, found))
    });
}

pub fn pin_clipboard(shared: &Arc<Shared>, from_ui: bool) {
    if over_a_game(shared, from_ui) {
        return not_in_game("Pin the copied picture");
    }
    let shared = shared.clone();
    tasks::after_saves(move || match tasks::from_clipboard(|mut c| c.get_image().ok()) {
        Some(i) => match RgbaImage::from_raw(i.width as u32, i.height as u32, i.bytes.into_owned()) {
            Some(img) => shared.send(Event::Pin(Box::new(img))),
            None => shared.send(Event::Failed("The copied picture couldn't be read.".into())),
        },
        None => shared.send(Event::Failed("There's no picture on the clipboard.".into())),
    });
}

pub fn close_pins(shared: &Arc<Shared>, _: bool) {
    shared.send(Event::ClosePins);
}

pub fn toggle_hotkeys(shared: &Arc<Shared>, _: bool) {
    let off = !HOTKEYS_OFF.fetch_xor(true, Ordering::SeqCst);
    let says = if off { "Hotkeys are off. The same hotkey switches them on again." } else { "Hotkeys are on again." };
    shared.send(Event::Status(says.into()));
    // (Nothing else shows it when the window is closed.)
    native::message("Hotkeys", says);
    native::reload_hotkeys();
}

pub fn exit(shared: &Arc<Shared>, _: bool) {
    shared.send(Event::Exit { ask: true });
}

pub fn test_monitor(shared: &Arc<Shared>, from_ui: bool) {
    if over_a_game(shared, from_ui) {
        return not_in_game(Action::MonitorTest.label());
    }
    native::test_monitor();
}

pub fn toggle_highlighter(shared: &Arc<Shared>, _: bool) {
    native::toggle_highlighter(shared);
}

pub fn toggle_ruler(shared: &Arc<Shared>, from_ui: bool) {
    if !native::ruler_open() && over_a_game(shared, from_ui) {
        not_in_game("Ruler bar");
    } else {
        native::toggle_ruler();
    }
}

pub fn toggle_toolbar(shared: &Arc<Shared>, from_ui: bool) {
    if !native::toolbar_open() && over_a_game(shared, from_ui) {
        return not_in_game("Toolbar");
    }
    let s = shared.settings();
    let (open, was) = (native::toolbar_open(), native::toolbar_place());
    native::toggle_toolbar(s.toolbar_actions.clone(), s.toolbar_place);
    shared.change(|s| {
        s.toolbar_open = !open;
        if was.is_some() {
            s.toolbar_place = was;
        }
    });
}

pub fn toggle_top_most(shared: &Arc<Shared>, _: bool) {
    let Some(w) = native::other_in_front() else { return };
    let on = !native::is_on_top(w);
    shared.send(match native::set_on_top(w, on) {
        Err(e) => Event::Failed(e),
        Ok(()) if on => Event::Status("That window stays on top now.".into()),
        Ok(()) => Event::Status("That window is normal again.".into()),
    });
}

pub fn toggle_borderless(shared: &Arc<Shared>, _: bool) {
    let Some(w) = native::other_in_front() else { return };
    let on = !native::is_borderless(w);
    shared.send(match native::set_borderless(w, on) {
        Err(e) => Event::Failed(e),
        Ok(()) if on => Event::Status("That window is borderless now; the same again puts it back.".into()),
        Ok(()) => Event::Status("That window has its border again.".into()),
    });
}

/// A colour was picked from the screen: it's copied as #RRGGBB and said.
pub fn picked_colour(shared: &Arc<Shared>, [r, g, b]: [u8; 3]) {
    let hex = format!("#{r:02X}{g:02X}{b:02X}");
    let shared = shared.clone();
    tasks::after_saves(move || {
        let copied = tasks::put_text(&hex);
        shared.send(Event::ColorPicked(hex, copied));
    });
}

/// A capture waits out its delay.
static DELAYED: AtomicBool = AtomicBool::new(false);

static WAITING: Mutex<Option<Delayed>> = Mutex::new(None);

fn waiting() -> std::sync::MutexGuard<'static, Option<Delayed>> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Capture after the delay. Meanwhile everything else goes on; Esc calls it off, and another capture
/// takes its place.
fn capture_later(shared: &Arc<Shared>, action: Action, from_ui: bool, secs: f32) {
    DELAYED.store(true, Ordering::SeqCst);
    let hidden = from_ui && native::put_away();
    let mut waits = waiting();
    let hidden = hidden || waits.as_ref().is_some_and(|d| d.hidden);
    *waits = Some(Delayed { shared: shared.clone(), action, from_ui, hidden, _work: crate::working::Work::start() });
    drop(waits);
    // (A moment more for the window to be gone from the screen.)
    let ms = secs * 1000.0 + if hidden { 250.0 } else { 0.0 };
    native::start_timer(Timer::Delay, ms as u32);
}

pub fn delay_over() {
    // Another capture, or the tray menu, is finished first.
    if capturing() || native::in_tray_menu() {
        native::start_timer(Timer::Delay, 50);
        return;
    }
    native::stop_timer(Timer::Delay);
    let waited = waiting().take();
    if let Some(d) = waited {
        native::forget_early();
        capture_now(d.shared, d.action, d.from_ui, d.hidden);
    }
}

pub fn call_off_delay() {
    native::stop_timer(Timer::Delay);
    let waited = waiting().take();
    let Some(d) = waited else { return };
    if d.hidden {
        // (Not in front: Esc can have been meant for another program too.)
        native::bring_back(false);
    }
    set_busy(&d.shared, false);
    d.shared.send(Event::Status("The capture was called off.".into()));
}

/// On the way out: wait for the capture that is being made or waits out its delay, `within` that time.
pub fn all_done(within: std::time::Duration) {
    let since = std::time::Instant::now();
    let mut delayed = false;
    while busy() && since.elapsed() < within {
        // (The window doesn't come back after it.)
        delayed |= waiting().as_mut().map(|d| d.hidden = false).is_some();
        // (An area for one that waited out its delay is still picked.)
        if !delayed && native::call_off(since) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// There is no time left for the delay: the capture that is given up.
pub fn give_up_delayed() -> Option<Action> {
    let waited = waiting().take();
    DELAYED.store(false, Ordering::SeqCst);
    waited.map(|d| d.action)
}

/// `hidden`: Sharecrab's window was put away already, and comes back afterwards.
fn capture_now(shared: Arc<Shared>, action: Action, from_ui: bool, hidden: bool) {
    set_busy(&shared, true);
    native::take_left();
    // Move our own window out of the way when the capture was started from it.
    let away = from_ui && native::put_away();
    if away {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let hide = hidden || away;
    // For the file name: read before the area picker is in front.
    let front = native::program_in_front();
    let settings = shared.settings();
    // A fullscreen game in front: show nothing and take no focus, so the game keeps running.
    if settings.never_leave_fullscreen && !from_ui && native::took_from_game(&shared, action, &settings, &front) {
        if hide {
            native::bring_back(false);
        }
        set_busy(&shared, false);
        return;
    }
    match action.info().does {
        Does::Film { gif, what } => native::film(&shared, &settings, gif, what, front),
        Does::Take(take) => take_picture(&shared, take, &settings, front, hide),
        // (Never here: `do_action` did it.)
        Does::Open(_) | Does::Do(_) | Does::AtOnce(_) => {}
    }
    if hide {
        // (Behind the program that came to the front while an area was picked.)
        native::bring_back(!native::take_left());
    }
    set_busy(&shared, false);
}

fn take_picture(shared: &Arc<Shared>, take: Take, settings: &crate::settings::Settings, front: NameInfo, hide: bool) {
    let cursor = settings.show_cursor;
    match take {
        Take::Screen => {
            let r = capture::virtual_screen();
            finish(shared, native::screen_picture(r, cursor), front, false, "Entire screen");
        }
        Take::Monitor => {
            finish(shared, native::monitor_picture(cursor), front, false, "Active monitor");
        }
        // (Nobody tells which one is active, nor which one it is then.)
        Take::Window if crate::sys::chooses_window() => native::capture_chosen(shared, settings),
        Take::Window => {
            let w = capture::foreground_window();
            match capture::window_rect(w) {
                Some(r) => {
                    finish_with(shared, native::window_picture(w, r, settings, hide), native::name_info(w), true, "Active window");
                }
                None => shared.send(Event::Failed("No active window to capture.".into())),
            }
        }
        Take::LastRegion if settings.last_region.is_some() => {
            let [x, y, w, h] = settings.last_region.unwrap_or_default();
            let r = Rect { x, y, w, h };
            match native::screen_picture(r, cursor) {
                None => no_picture_of(shared, r),
                picture => finish(shared, picture, front, false, "Last region"),
            }
        }
        Take::Analysis | Take::Pin => {
            if let Some(Picked { picture, .. }) = native::pick_area(shared, Pick::AreaOrWindow) {
                if take == Take::Pin {
                    shared.send(Event::Pin(Box::new(picture)));
                } else {
                    tasks::start_analysis(shared.clone(), picture, false);
                }
            }
        }
        Take::Distance => {
            if let Some(Picked { area: sel, .. }) = native::pick_area(shared, Pick::Area) {
                let d = ((sel.w as f64).powi(2) + (sel.h as f64).powi(2)).sqrt();
                let angle = (sel.h as f64).atan2(sel.w as f64).to_degrees();
                let text = format!("{} \u{00D7} {} px", sel.w, sel.h);
                let shared = shared.clone();
                tasks::after_saves(move || {
                    let copied = if tasks::put_text(&text) { " (copied)" } else { "" };
                    shared.send(Event::Status(format!("{text}{copied} \u{00B7} from {}, {} \u{00B7} diagonal {d:.0} px at {angle:.1}\u{00B0}", sel.x, sel.y)));
                });
            }
        }
        Take::FixedRegion => {
            if let Some(r) = fixed_region(shared) {
                finish(shared, native::screen_picture(r, cursor), front, false, "Fixed region");
            }
        }
        Take::Region | Take::LastRegion | Take::DrawRegion => {
            // Turning the wheel while dragging starts a scrolling capture of the area.
            if let Some(Picked { area: sel, picture: crop, draws }) = native::pick_area(shared, Pick::Region { draws: take == Take::DrawRegion }) {
                if let Ok(mut s) = shared.settings.lock() {
                    s.last_region = Some([sel.x, sel.y, sel.w, sel.h]);
                }
                let info = native::picked_info(sel, front);
                match draws {
                    Draws::Done(_) | Draws::InEditor => finish_drawn(shared, crop, info, draws),
                    Draws::No => match native::scroll_if_asked(shared, sel, crop) {
                        Ok(Some(img)) => finish(shared, Some(img), info, false, "Scrolling capture"),
                        Ok(None) => {}
                        Err(crop) => {
                            // A window was clicked: only that window.
                            let window = native::window_alone(sel, false);
                            finish_with(shared, now_or_later(hide, move || window.and_then(|w| w()).or(Some(crop))), info, false, "Region");
                        }
                    },
                }
            }
        }
        Take::Qr => {
            if let Some(Picked { picture, .. }) = native::pick_area(shared, Pick::AreaOrWindow) {
                let shared = shared.clone();
                tasks::after_saves(move || shared.send(Event::QrFound(crate::extras::qr_read(&picture), false)));
            }
        }
        Take::Text => {
            // Pick an area of the frozen screen, then read its text (nothing is saved).
            if let Some(Picked { picture, .. }) = native::pick_area(shared, Pick::AreaOrWindow) {
                tasks::start_ocr(shared.clone(), picture, false);
            }
        }
        Take::Scrolling => native::capture_scrolling(shared, front),
        Take::LiveRegion => native::capture_live(shared, settings, front, hide),
        Take::Colour => native::pick_colour(shared),
    }
}

/// Captures while a fullscreen game is in front: no area picker and no windows, so the game
/// never loses focus. On Windows the game's screen is read through the graphics driver (GDI if it can't).
pub fn take_from_game(shared: &Arc<Shared>, action: Action, mon: Rect, settings: &crate::settings::Settings, front: NameInfo) {
    let game_screen = || crate::gamecap::grab_monitor(mon).or_else(|| capture::grab(mon, false));
    // The whole desktop with the game's monitor read through the driver.
    let everything = |r: Rect| -> Option<RgbaImage> {
        let mut full = capture::grab(r, settings.show_cursor)?;
        if let Some(g) = crate::gamecap::grab_monitor(mon) {
            if g.width() as i32 == mon.w && g.height() as i32 == mon.h {
                image::imageops::replace(&mut full, &g, (mon.x - r.x) as i64, (mon.y - r.y) as i64);
            }
        }
        Some(full)
    };
    // An area that is on the screens.
    let part = |r: Rect| -> Option<RgbaImage> {
        let screen = capture::virtual_screen();
        let full = everything(screen)?;
        Some(image::imageops::crop_imm(&full, (r.x - screen.x) as u32, (r.y - screen.y) as u32, r.w as u32, r.h as u32).to_image())
    };
    let take = match action.info().does {
        // (Whatever it films: the whole game.)
        Does::Film { gif, what: Filmed::Region | Filmed::FixedRegion | Filmed::Window } => return native::record_game(shared, settings, mon, gif, front),
        Does::Take(take) => take,
        Does::Open(_) | Does::Do(_) | Does::AtOnce(_) => return not_in_game(action.label()),
    };
    match take {
        Take::Screen => {
            finish(shared, everything(capture::virtual_screen()), front, false, "Entire screen");
        }
        Take::Monitor | Take::Window => {
            finish(shared, game_screen(), front, true, "Game");
        }
        Take::LastRegion if settings.last_region.is_some() => {
            let [x, y, w, h] = settings.last_region.unwrap_or_default();
            let last = Rect { x, y, w, h };
            match last.intersect(&capture::virtual_screen()) {
                Some(r) => finish(shared, part(r), front, false, "Last region"),
                None => no_picture_of(shared, last),
            }
        }
        Take::Region | Take::LastRegion | Take::LiveRegion | Take::DrawRegion => {
            // Picking an area would take the game out of fullscreen: take the whole game screen.
            finish(shared, game_screen(), front, true, "Game");
            shared.send(Event::Status("Fullscreen game: took the whole game screen without leaving the game.".into()));
        }
        Take::Analysis => match game_screen() {
            Some(img) => tasks::start_analysis(shared.clone(), img, false),
            None => faults::report(Code::Screen, "no picture of the game's screen"),
        },
        Take::Qr => match game_screen() {
            Some(img) => {
                let shared = shared.clone();
                tasks::after_saves(move || shared.send(Event::QrFound(crate::extras::qr_read(&img), false)));
            }
            None => faults::report(Code::Screen, "no picture of the game's screen"),
        },
        Take::Text => match game_screen() {
            Some(img) => tasks::start_ocr(shared.clone(), img, false),
            None => faults::report(Code::Screen, "no picture of the game's screen"),
        },
        // (One that is on no screen is told there.)
        Take::FixedRegion if settings.custom_region.is_some() => {
            if let Some(r) = fixed_region(shared) {
                finish(shared, part(r), front, false, "Fixed region");
            }
        }
        Take::FixedRegion => finish(shared, game_screen(), front, true, "Game"),
        // The others only work with something shown over the game.
        Take::Scrolling | Take::Pin | Take::Distance | Take::Colour => not_in_game(action.label()),
    }
}

/// Said when an action needs something shown over the game.
pub fn not_in_game(what: &str) {
    native::message(what, "It works once the game isn't fullscreen (it would take the game out of fullscreen).");
}

/// Capture one window, which `raise` brings to the front first. None: it's gone.
pub fn capture_window(shared: &Arc<Shared>, raise: impl FnOnce() -> Option<capture::Window>) {
    if capturing() {
        return;
    }
    set_busy(shared, true);
    let hide = native::put_away();
    let window = raise();
    std::thread::sleep(std::time::Duration::from_millis(350));
    match window.and_then(|w| Some((w, capture::window_rect(w)?))) {
        Some((w, r)) => finish_with(shared, native::window_picture(w, r, &shared.settings(), hide), native::name_info(w), true, "Window"),
        None => shared.send(Event::Failed("That window can't be captured (it may be closed or off screen).".into())),
    }
    if hide {
        native::bring_back(true);
    }
    set_busy(shared, false);
}

/// Makes a picture on another thread, begun at once; what this returns waits for it. `now`: it's made
/// here, as Sharecrab's window comes back right after this and could be in it.
pub fn now_or_later(now: bool, picture: impl FnOnce() -> Option<RgbaImage> + Send + 'static) -> Box<dyn FnOnce() -> Option<RgbaImage> + Send> {
    if now {
        let picture = picture();
        return Box::new(move || picture);
    }
    let made = std::thread::spawn(picture);
    Box::new(move || made.join().ok().flatten())
}

static BUSY: AtomicBool = AtomicBool::new(false);

/// A capture is being made, or waits out its delay.
pub fn busy() -> bool {
    capturing() || DELAYED.load(Ordering::SeqCst)
}

/// A recording, a capture, an upload or a file being saved: Sharecrab doesn't end, and isn't updated,
/// before it's done.
pub fn at_work() -> bool {
    native::recording() || crate::working::working() || busy()
}

/// Why signing out waits, for the desktop to show.
pub const DELAY_RUNS: &str = "Your delayed capture isn't taken yet.";
pub const RECORDS: &str = "Saving your recording";

/// A capture waits out its delay, and nothing else is being captured.
pub fn delay_runs() -> bool {
    DELAYED.load(Ordering::SeqCst) && !capturing()
}

/// A capture is being made.
pub fn capturing() -> bool {
    BUSY.load(Ordering::SeqCst)
}

pub fn set_busy(shared: &Arc<Shared>, b: bool) {
    BUSY.store(b, Ordering::SeqCst);
    DELAYED.store(waiting().is_some(), Ordering::SeqCst);
    if !b {
        shared.send(Event::CaptureOver);
    }
}

/// What of a kept region is on the screens there are now.
pub fn on_the_screens([x, y, w, h]: [i32; 4], screens: Rect) -> Option<Rect> {
    Rect { x, y, w, h }.intersect(&screens).filter(|r| r.w > 1 && r.h > 1)
}

/// The fixed region from the settings (kept on the screens there are now). Without one yet, it's
/// picked once on screen and kept.
pub fn fixed_region(shared: &Arc<Shared>) -> Option<Rect> {
    let screen = capture::virtual_screen();
    if let Some([x, y, w, h]) = shared.settings().custom_region {
        let on_screen = on_the_screens([x, y, w, h], screen);
        if on_screen.is_none() {
            shared.send(Event::Failed("Your fixed region is on a screen that isn't connected. Settings › Capture changes it.".into()));
        }
        return on_screen;
    }
    let sel = native::pick_area(shared, Pick::AreaOrWindow)?.area;
    if let Ok(mut s) = shared.settings.lock() {
        s.custom_region = Some([sel.x, sel.y, sel.w, sel.h]);
    }
    shared.send(Event::Status("Kept as your fixed region; Settings › Capture changes it.".into()));
    Some(sel)
}

/// Say why there's no picture of the last region.
fn no_picture_of(shared: &Shared, last: Rect) {
    if last.intersect(&capture::virtual_screen()).is_some() {
        return native::say_unread(shared);
    }
    shared.send(Event::Failed("The last region is on a screen that isn't connected. Capture a region once to change it.".into()));
}

pub fn finish(shared: &Arc<Shared>, img: Option<RgbaImage>, info: NameInfo, window: bool, source: &'static str) {
    let Some(img) = img else {
        return native::say_unread(shared);
    };
    finish_with(shared, move || Some(img), info, window, source);
}

/// The same with a picture that is still being made (by the window itself, which can take its time):
/// that is waited for on the thread that saves it.
pub fn finish_with(shared: &Arc<Shared>, picture: impl FnOnce() -> Option<RgbaImage> + Send + 'static, info: NameInfo, window: bool, source: &'static str) {
    finish_as(shared, picture, info, window, source, Draws::No);
}

/// The picture of an area that was drawn on, or is to be in the editor.
fn finish_drawn(shared: &Arc<Shared>, picture: RgbaImage, mut info: NameInfo, draws: Draws) {
    info.edited = matches!(draws, Draws::Done(end) if end.edited);
    finish_as(shared, move || Some(picture), info, false, "Region", draws);
}

fn finish_as(shared: &Arc<Shared>, picture: impl FnOnce() -> Option<RgbaImage> + Send + 'static, mut info: NameInfo, window: bool, source: &'static str, draws: Draws) {
    info.at = Some(crate::naming::taken_now());
    let s = shared.settings();
    if s.play_sound {
        crate::extras::play_capture_sound();
    }
    // Windows would pull a fullscreen game out of fullscreen: no menus, windows, editor or pin then.
    let in_game = s.never_leave_fullscreen && crate::gamecap::fullscreen_foreground().is_some();
    // (A button beside the drawing said what to do with it, or Sharecrab ends.)
    let (only, leaving) = match draws {
        Draws::Done(end) => (end.does.only(), end.leaving),
        Draws::No | Draws::InEditor => (None, false),
    };
    let asks = only.is_none() && !leaving && !in_game;
    let mut steps = draws.steps(only.unwrap_or_else(|| tasks::Steps::from(&s)), false);
    let menu = s.quick_task_menu && asks;
    // The menu comes once the picture is there: it could be in one that is read from the screen.
    let picture = if menu { now_or_later(true, picture) } else { Box::new(picture) };
    if menu {
        match native::quick_task_menu() {
            Some(chosen) => steps = draws.steps(chosen, true),
            None => return,
        }
    }
    if in_game {
        steps = tasks::Steps { annotate: draws == Draws::InEditor, ..steps.unseen(&s) };
    }
    let review = s.after_capture_window && asks && draws != Draws::InEditor;
    // (The dialog belongs in front, before Sharecrab's window comes back: that one is waited for here.)
    let here = steps.save_dialog && !review && !steps.annotate;
    let shared = shared.clone();
    let rest = move || {
        let Some(img) = picture() else { return native::say_unread(&shared) };
        let pending = |steps| crate::editor::Pending { info: info.clone(), window, source: source.into(), steps: Some(steps), held: None };
        if review {
            return shared.send(Event::AfterCaptureWindow(Box::new((img, pending(steps)))));
        }
        if steps.pin {
            shared.send(Event::Pin(Box::new(img.clone())));
        }
        if steps.annotate {
            // The editor's Done button runs the remaining after-capture steps.
            return shared.send(Event::EditCapture(Box::new((img, pending(steps)))));
        }
        tasks::after_capture_with(&shared, img, info, window, source, steps);
    };
    if here {
        tasks::saves_done();
        rest();
    } else {
        tasks::save_in_order(rest);
    }
}

/// Every hotkey but the one that switches them back on is off.
pub static HOTKEYS_OFF: AtomicBool = AtomicBool::new(false);

static AUTO_ON: AtomicBool = AtomicBool::new(false);

pub fn auto_capture_on() -> bool {
    AUTO_ON.load(Ordering::SeqCst)
}

/// Auto capture: a capture every N seconds until switched off.
pub fn toggle_auto_capture(shared: &Arc<Shared>, _: bool) {
    if AUTO_ON.swap(false, Ordering::SeqCst) {
        native::stop_timer(Timer::Auto);
        shared.send(Event::AutoCapture(false));
    } else {
        AUTO_ON.store(true, Ordering::SeqCst);
        renew_auto_capture(shared);
        shared.send(Event::AutoCapture(true));
    }
}

/// From now on in the time that the settings say. (On the thread of `toggle_auto_capture`.)
pub fn renew_auto_capture(shared: &Shared) {
    if auto_capture_on() {
        native::start_timer(Timer::Auto, shared.settings().auto_capture_secs.clamp(1, 86_400) * 1000);
    }
}

pub fn auto_capture_tick(shared: Arc<Shared>) {
    // (On a slow drive: not more than it can take.)
    if capturing() || tasks::saving() {
        return;
    }
    let s = shared.settings();
    let r = match (s.auto_capture_last_region, s.last_region) {
        (true, Some([x, y, w, h])) => Rect { x, y, w, h },
        _ => capture::virtual_screen(),
    };
    // Straight to the after-capture steps: no editor or pin popping up every time.
    let img = crate::gamecap::fullscreen_foreground()
        .filter(|m| s.never_leave_fullscreen && *m == r)
        .and_then(crate::gamecap::grab_monitor)
        .or_else(|| capture::grab(r, s.show_cursor));
    // Said once, not at each picture (the screen can be locked for hours).
    static UNREAD_BEFORE: AtomicBool = AtomicBool::new(false);
    let told = UNREAD_BEFORE.swap(img.is_none(), Ordering::SeqCst);
    match img {
        Some(img) => {
            let info = NameInfo { at: Some(crate::naming::taken_now()), ..native::program_in_front() };
            tasks::save_in_order(move || tasks::after_auto_capture(&shared, img, info))
        }
        None if told => {}
        None => no_picture_of(&shared, r),
    }
}

/// The person opens Sharecrab itself, not one of its tools: a waiting update asks again.
pub fn open_main(shared: &Arc<Shared>) {
    crate::updates::opened();
    native::show_main();
    shared.send(Event::AskUpdate);
}

/// Upload the file a copied link points to.
pub fn upload_copied_link(shared: &Arc<Shared>, _: bool) {
    let shared = shared.clone();
    tasks::after_saves(move || upload_link(&shared));
}

fn upload_link(shared: &Arc<Shared>) {
    let link = tasks::from_clipboard(|mut c| c.get_text().ok()).unwrap_or_default();
    let link = link.trim();
    if link.starts_with("http://") || link.starts_with("https://") {
        tasks::upload_from_link(shared.clone(), link.to_string());
    } else {
        shared.send(Event::Failed("Copy a link (http:// or https://) first, then use this hotkey; Upload › Upload from a link also takes one typed in.".into()));
    }
}

pub fn upload_clipboard(shared: &Arc<Shared>, _: bool) {
    let shared = shared.clone();
    tasks::after_saves(move || match tasks::read_clipboard() {
        Some(c) => tasks::upload_content_here(&shared, c),
        None => shared.send(Event::Failed("The clipboard has no picture, file or text to upload.".into())),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tasks::Steps;

    /// Also when the editor was the only step.
    #[test]
    fn what_was_drawn_on_the_screen_is_never_dropped() {
        let made = |leaving| Draws::Done(frozen::End { edited: true, does: frozen::Does::Steps, leaving });
        let done = made(false);
        let editor = || Steps { annotate: true, ..Default::default() };
        let saved = Steps { save: true, ..Default::default() };
        assert_eq!(done.steps(editor(), false), saved);
        assert_eq!(made(true).steps(Steps { save_dialog: true, ..Default::default() }, false), saved, "nothing can be asked any more");
        assert_eq!(done.steps(editor(), true), editor(), "asked for in the menu");
        let copied = Steps { copy_image: true, ..Default::default() };
        assert_eq!(done.steps(copied.clone(), false), copied);
        assert_eq!((Draws::No.steps(editor(), false), Draws::InEditor.steps(Steps::default(), false)), (editor(), editor()));
    }
}
