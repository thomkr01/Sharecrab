//! What an action does, on every system. How the screen is read, an area is picked or a window is put
//! away is the system's part (`crate::native`); it calls `do_action` on its helper thread, and
//! `delay_over` and `auto_capture_tick` when the timers it was asked for are over. An action that only
//! one system has is that system's own (`own_action`, `own_capture`).

use crate::capture::{self, Rect};
use crate::naming::NameInfo;
use crate::native;
use crate::settings::Action;
use crate::tasks::{self, Event, Shared};
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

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
}

/// The picked area and what was there.
pub struct Picked {
    pub area: Rect,
    pub picture: RgbaImage,
}

/// A capture that waits out its delay.
struct Delayed {
    shared: Arc<Shared>,
    action: Action,
    from_ui: bool,
    /// Sharecrab's window was put away for it.
    hidden: bool,
    /// Sharecrab doesn't end before it.
    _work: tasks::Work,
}

/// Do what a hotkey, the tray menu or the window asks for. On the helper thread only.
pub fn do_action(shared: Arc<Shared>, action: Action, from_ui: bool) {
    let recording = native::recording_now();
    // Also while a capture is made: the seconds would be gone after it.
    if action == Action::SaveReplay {
        return native::save_replay(&shared);
    }
    if capturing() {
        crate::applog::line(&format!("{} skipped: another capture is still busy.", action.label()));
        return;
    }
    crate::applog::line(&format!("Action: {}{}{}", action.label(), if from_ui { " (from the window)" } else { "" }, if recording { " (while recording)" } else { "" }));
    if !crate::sys::offers(action) {
        // (From settings that came over from another desktop, or a command.)
        return shared.send(Event::Failed(format!("{} isn't in Sharecrab for this desktop.", action.label())));
    }
    match action {
        Action::OpenMainWindow => return open_main(&shared),
        Action::OpenScreenshotsFolder => {
            let dir = shared.settings().screenshots_root();
            let _ = std::fs::create_dir_all(&dir);
            tasks::open_path(&dir);
            return;
        }
        Action::UploadUrl => return tasks::after_saves(move || upload_link(&shared)),
        Action::StopUploads => {
            crate::upload::stop_all();
            return shared.send(Event::Status("Uploads stopped.".into()));
        }
        Action::TrayMenu => return native::show_tray_menu(),
        Action::UploadClipboard => return upload_clipboard(&shared),
        Action::ClipboardPreview => {
            // Over a fullscreen game nothing pops up: it waits in Sharecrab's window.
            let game = shared.settings().never_leave_fullscreen && !from_ui && crate::gamecap::fullscreen_foreground().is_some();
            if game {
                native::message("Clipboard ready to upload", "Open Sharecrab to see it and upload it.");
            } else {
                native::show_main();
            }
            return tasks::after_saves(move || shared.send(Event::ClipboardPreview(!game, tasks::read_clipboard())));
        }
        Action::AutoCapture => return toggle_auto_capture(&shared),
        Action::PinClipboard => {
            return tasks::after_saves(move || match tasks::from_clipboard(|mut c| c.get_image().ok()) {
                Some(i) => match RgbaImage::from_raw(i.width as u32, i.height as u32, i.bytes.into_owned()) {
                    Some(img) => shared.send(Event::Pin(Box::new(img))),
                    None => shared.send(Event::Failed("The copied picture couldn't be read.".into())),
                },
                None => shared.send(Event::Failed("There's no picture on the clipboard.".into())),
            });
        }
        Action::ClosePins => return shared.send(Event::ClosePins),
        Action::DisableHotkeys => {
            let off = !HOTKEYS_OFF.fetch_xor(true, Ordering::SeqCst);
            shared.send(Event::Status(if off { "Hotkeys are off. The same hotkey switches them on again." } else { "Hotkeys are on again." }.into()));
            native::reload_hotkeys();
            return;
        }
        Action::OpenHistory | Action::OpenImageHistory | Action::OpenEditor | Action::OpenTools | Action::BorderlessPicker | Action::VideoConverter => {
            native::show_main();
            return shared.send(Event::OpenPage(action));
        }
        Action::Exit => return shared.send(Event::Exit { ask: true }),
        Action::ActionsToolbar => return toggle_toolbar(&shared),
        Action::TopMost => return toggle_top_most(&shared),
        Action::Borderless => return toggle_borderless(&shared),
        _ if native::own_action(&shared, action, from_ui, recording) => return,
        _ => {}
    }
    let delay = shared.settings().capture_delay_secs.clamp(0.0, 60.0);
    if delay > 0.0 && !matches!(action, Action::RecordVideo | Action::RecordGif | Action::RecordCustomRegion | Action::RecordGifCustomRegion | Action::RecordActiveWindow | Action::RecordGifActiveWindow) {
        capture_later(&shared, action, from_ui, delay);
    } else {
        capture_now(shared, action, from_ui, false);
    }
}

fn toggle_toolbar(shared: &Arc<Shared>) {
    let s = shared.settings();
    let (open, was) = (native::toolbar_open(), native::toolbar_place());
    native::toggle_toolbar(s.toolbar_actions.clone(), s.toolbar_place);
    if let Ok(mut st) = shared.settings.lock() {
        st.toolbar_open = !open;
        if was.is_some() {
            st.toolbar_place = was;
        }
    }
}

fn toggle_top_most(shared: &Arc<Shared>) {
    let Some(w) = native::other_in_front() else { return };
    let on = !native::is_on_top(w);
    shared.send(match native::set_on_top(w, on) {
        Err(e) => Event::Failed(e),
        Ok(()) if on => Event::Status("That window stays on top now.".into()),
        Ok(()) => Event::Status("That window is normal again.".into()),
    });
}

fn toggle_borderless(shared: &Arc<Shared>) {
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
        let copied = tasks::copy_text(&hex);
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
    *waits = Some(Delayed { shared: shared.clone(), action, from_ui, hidden, _work: tasks::Work::start() });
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

/// On the way out: wait for the capture that is being made or waits out its delay.
pub fn all_done() {
    let since = std::time::Instant::now();
    let mut delayed = false;
    while busy() && since.elapsed().as_secs() < 180 {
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
    let cursor = settings.show_cursor;
    // A fullscreen game in front: show nothing and take no focus, so the game keeps running.
    if settings.never_leave_fullscreen && !from_ui && native::took_from_game(&shared, action, &settings, &front) {
        if hide {
            native::bring_back(false);
        }
        set_busy(&shared, false);
        return;
    }
    match action {
        Action::Fullscreen => {
            let r = capture::virtual_screen();
            finish(&shared, native::screen_picture(r, cursor), front, false, "Entire screen");
        }
        Action::ActiveMonitor => {
            finish(&shared, native::monitor_picture(cursor), front, false, "Active monitor");
        }
        Action::ActiveWindow if !crate::sys::chooses_window() => {
            let w = capture::foreground_window();
            match capture::window_rect(w) {
                Some(r) => {
                    finish_with(&shared, native::window_picture(w, r, &settings, hide), native::name_info(w), true, "Active window");
                }
                None => shared.send(Event::Failed("No active window to capture.".into())),
            }
        }
        Action::LastRegion if settings.last_region.is_some() => {
            let [x, y, w, h] = settings.last_region.unwrap_or_default();
            let r = Rect { x, y, w, h };
            finish(&shared, native::screen_picture(r, cursor), front, false, "Last region");
        }
        Action::AnalyzeImage | Action::PinRegion => {
            if let Some(Picked { picture, .. }) = native::pick_area(&shared, Pick::AreaOrWindow) {
                if action == Action::PinRegion {
                    shared.send(Event::Pin(Box::new(picture)));
                } else {
                    tasks::start_analysis(shared.clone(), picture);
                }
            }
        }
        Action::Ruler => {
            if let Some(Picked { area: sel, .. }) = native::pick_area(&shared, Pick::Area) {
                let d = ((sel.w as f64).powi(2) + (sel.h as f64).powi(2)).sqrt();
                let angle = (sel.h as f64).atan2(sel.w as f64).to_degrees();
                let text = format!("{} \u{00D7} {} px", sel.w, sel.h);
                let shared = shared.clone();
                tasks::after_saves(move || {
                    let copied = if tasks::copy_text(&text) { " (copied)" } else { "" };
                    shared.send(Event::Status(format!("{text}{copied} \u{00B7} from {}, {} \u{00B7} diagonal {d:.0} px at {angle:.1}\u{00B0}", sel.x, sel.y)));
                });
            }
        }
        Action::CustomRegion => {
            if let Some(r) = fixed_region(&shared) {
                finish(&shared, native::screen_picture(r, cursor), front, false, "Fixed region");
            }
        }
        Action::Region | Action::LastRegion => {
            // Turning the wheel while dragging starts a scrolling capture of the area.
            if let Some(Picked { area: sel, picture: crop }) = native::pick_area(&shared, Pick::Scrolling) {
                if let Ok(mut s) = shared.settings.lock() {
                    s.last_region = Some([sel.x, sel.y, sel.w, sel.h]);
                }
                let info = native::picked_info(sel, front);
                match native::scroll_if_asked(&shared, sel, crop) {
                    Ok(Some(img)) => finish(&shared, Some(img), info, false, "Scrolling capture"),
                    Ok(None) => {}
                    Err(crop) => {
                        // A window was clicked: only that window.
                        let window = native::window_alone(sel, false);
                        finish_with(&shared, now_or_later(hide, move || window.and_then(|w| w()).or(Some(crop))), info, false, "Region");
                    }
                }
            }
        }
        Action::QrScan => {
            if let Some(Picked { picture, .. }) = native::pick_area(&shared, Pick::AreaOrWindow) {
                let shared = shared.clone();
                tasks::after_saves(move || shared.send(Event::QrFound(crate::extras::qr_read(&picture))));
            }
        }
        Action::Ocr => {
            // Pick an area of the frozen screen, then read its text (nothing is saved).
            if let Some(Picked { picture, .. }) = native::pick_area(&shared, Pick::AreaOrWindow) {
                tasks::start_ocr(shared.clone(), picture);
            }
        }
        _ => native::own_capture(&shared, action, &settings, front, hide),
    }
    if hide {
        // (Behind the program that came to the front while an area was picked.)
        native::bring_back(!native::take_left());
    }
    set_busy(&shared, false);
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
    match action {
        Action::Fullscreen => {
            finish(shared, everything(capture::virtual_screen()), front, false, "Entire screen");
        }
        Action::ActiveMonitor | Action::ActiveWindow => {
            finish(shared, game_screen(), front, true, "Game");
        }
        Action::LastRegion if settings.last_region.is_some() => {
            let [x, y, w, h] = settings.last_region.unwrap_or_default();
            let r = Rect { x, y, w, h };
            let screen = capture::virtual_screen();
            let crop = everything(screen).and_then(|full| {
                let r = r.intersect(&screen)?;
                Some(image::imageops::crop_imm(&full, (r.x - screen.x) as u32, (r.y - screen.y) as u32, r.w as u32, r.h as u32).to_image())
            });
            finish(shared, crop, front, false, "Last region");
        }
        Action::Region | Action::LastRegion | Action::RegionLive => {
            // Picking an area would take the game out of fullscreen: take the whole game screen.
            finish(shared, game_screen(), front, true, "Game");
            shared.send(Event::Status("Fullscreen game: took the whole game screen without leaving the game.".into()));
        }
        Action::AnalyzeImage => match game_screen() {
            Some(img) => tasks::start_analysis(shared.clone(), img),
            None => shared.send(Event::Failed("Couldn't read the game's screen.".into())),
        },
        Action::QrScan => match game_screen() {
            Some(img) => {
                let shared = shared.clone();
                tasks::after_saves(move || shared.send(Event::QrFound(crate::extras::qr_read(&img))));
            }
            None => shared.send(Event::Failed("Couldn't read the game's screen.".into())),
        },
        Action::Ocr => match game_screen() {
            Some(img) => tasks::start_ocr(shared.clone(), img),
            None => shared.send(Event::Failed("Couldn't read the game's screen.".into())),
        },
        Action::CustomRegion if settings.custom_region.is_some() => {
            let [x, y, w, h] = settings.custom_region.unwrap_or_default();
            let screen = capture::virtual_screen();
            let crop = everything(screen).and_then(|full| {
                let r = Rect { x, y, w, h }.intersect(&screen)?;
                Some(image::imageops::crop_imm(&full, (r.x - screen.x) as u32, (r.y - screen.y) as u32, r.w as u32, r.h as u32).to_image())
            });
            finish(shared, crop, front, false, "Fixed region");
        }
        Action::CustomRegion => finish(shared, game_screen(), front, true, "Game"),
        Action::RecordVideo | Action::RecordGif | Action::RecordCustomRegion | Action::RecordGifCustomRegion | Action::RecordActiveWindow | Action::RecordGifActiveWindow => {
            let gif = matches!(action, Action::RecordGif | Action::RecordGifCustomRegion | Action::RecordGifActiveWindow);
            native::record_game(shared, settings, mon, gif, front);
        }
        // The others only work with something shown over the game.
        _ => not_in_game(action.label()),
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
    native::recording() || tasks::working() || busy()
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

/// The fixed region from the settings (kept on the screens there are now). Without one yet, it's
/// picked once on screen and kept.
pub fn fixed_region(shared: &Arc<Shared>) -> Option<Rect> {
    let screen = capture::virtual_screen();
    if let Some([x, y, w, h]) = shared.settings().custom_region {
        let on_screen = Rect { x, y, w, h }.intersect(&screen).filter(|r| r.w > 1 && r.h > 1);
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

pub fn finish(shared: &Arc<Shared>, img: Option<RgbaImage>, info: NameInfo, window: bool, source: &'static str) {
    let Some(img) = img else {
        shared.send(Event::Failed(native::why_unread()));
        return;
    };
    finish_with(shared, move || Some(img), info, window, source);
}

/// The same with a picture that is still being made (by the window itself, which can take its time):
/// that is waited for on the thread that saves it.
pub fn finish_with(shared: &Arc<Shared>, picture: impl FnOnce() -> Option<RgbaImage> + Send + 'static, mut info: NameInfo, window: bool, source: &'static str) {
    info.at = Some(crate::naming::taken_now());
    let s = shared.settings();
    if s.play_sound {
        crate::extras::play_capture_sound();
    }
    // Windows would pull a fullscreen game out of fullscreen: no menus, windows, editor or pin then.
    let in_game = s.never_leave_fullscreen && crate::gamecap::fullscreen_foreground().is_some();
    let mut steps = tasks::Steps::from(&s);
    let menu = s.quick_task_menu && !in_game;
    // The menu comes once the picture is there: it could be in one that is read from the screen.
    let picture = if menu { now_or_later(true, picture) } else { Box::new(picture) };
    if menu {
        match native::quick_task_menu() {
            Some(chosen) => steps = chosen,
            None => return,
        }
    }
    if in_game {
        (steps.pin, steps.annotate) = (false, false);
    }
    let review = s.after_capture_window && !in_game;
    // (The dialog belongs in front, before Sharecrab's window comes back: that one is waited for here.)
    let here = steps.save_dialog && !review && !steps.annotate;
    let shared = shared.clone();
    let rest = move || {
        let Some(img) = picture() else { return shared.send(Event::Failed(native::why_unread())) };
        let pending = |steps| crate::editor::Pending { info: info.clone(), window, source: source.into(), steps: Some(steps) };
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
fn toggle_auto_capture(shared: &Arc<Shared>) {
    if AUTO_ON.swap(false, Ordering::SeqCst) {
        native::stop_timer(Timer::Auto);
        shared.send(Event::AutoCapture(false));
    } else {
        let secs = shared.settings().auto_capture_secs.clamp(1, 86_400);
        native::start_timer(Timer::Auto, secs * 1000);
        AUTO_ON.store(true, Ordering::SeqCst);
        shared.send(Event::AutoCapture(true));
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
            tasks::save_in_order(move || tasks::after_capture(&shared, img, info, false, tasks::AUTO))
        }
        None if told => {}
        None => shared.send(Event::Failed("Auto capture couldn't read the screen.".into())),
    }
}

/// The person opens Sharecrab itself, not one of its tools: a waiting update asks again.
pub fn open_main(shared: &Arc<Shared>) {
    crate::updates::opened();
    native::show_main();
    shared.send(Event::AskUpdate);
}

/// Upload the file a copied link points to.
fn upload_link(shared: &Arc<Shared>) {
    let link = tasks::from_clipboard(|mut c| c.get_text().ok()).unwrap_or_default();
    let link = link.trim();
    if link.starts_with("http://") || link.starts_with("https://") {
        tasks::upload_from_link(shared.clone(), link.to_string());
    } else {
        shared.send(Event::Failed("Copy a link (http:// or https://) first, then use this hotkey; Upload › Upload from a link also takes one typed in.".into()));
    }
}

fn upload_clipboard(shared: &Arc<Shared>) {
    let shared = shared.clone();
    tasks::after_saves(move || match tasks::read_clipboard() {
        Some(c) => tasks::upload_content_here(&shared, c),
        None => shared.send(Event::Failed("The clipboard has no picture, file or text to upload.".into())),
    });
}

pub const UNREAD: &str = "Couldn't read the screen.";
