//! Signing out and shutting down: what would be lost holds it, as far as the desktop lets a program do
//! that, and a window that has something at stake asks as when it's closed.

use super::{native, window};
use crate::actions;
use crate::locks::Mutex;
use gpui::AsyncApp;
use sharecrab_linux::leave::{self, Leaver};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{MutexGuard, Once};
use std::time::Duration;

/// Why a window can't just go.
struct Hold {
    hwnd: isize,
    why: String,
    asks: bool,
}

static HOLDS: Mutex<Vec<Hold>> = Mutex::new(Vec::new());
static ENDS: AtomicBool = AtomicBool::new(false);

fn holds() -> MutexGuard<'static, Vec<Hold>> {
    HOLDS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The session ends now, and nothing holds it any more.
pub fn signing_out() -> bool {
    ENDS.load(Ordering::SeqCst)
}

/// Hear of the end of the session. (Until then a signal just ends the program.)
pub fn listen() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if let Err(e) = leave::listen(Leaver { asked, ends }) {
            crate::applog::line(&format!("Error: the end of the session isn't told: {e:#}"));
        }
    });
}

/// As long as there is a `why`, signing out is held over this window, and with `asks` it asks as when
/// it's closed. (Forced to, the desktop signs out anyway.)
pub fn hold(hwnd: isize, why: Option<&str>, asks: bool) {
    let mut all = holds();
    let old = all.iter().position(|h| h.hwnd == hwnd);
    match (old, why) {
        (None, None) => return,
        (Some(i), Some(why)) if all[i].why == why && all[i].asks == asks => return,
        (Some(i), _) => drop(all.remove(i)),
        _ => {}
    }
    all.extend(why.map(|why| Hold { hwnd, why: why.into(), asks }));
    drop(all);
    listen();
    settle();
}

/// The window is gone.
pub fn let_go(hwnd: isize) {
    hold(hwnd, None, false);
}

/// Something is at stake in this window.
pub fn holds_window(hwnd: isize) -> bool {
    holds().iter().any(|h| h.hwnd == hwnd)
}

fn first_hold() -> Option<String> {
    holds().first().map(|h| h.why.clone())
}

/// Tell the reason there is now, for desktops that don't ask at a shutdown.
pub fn settle() {
    static TOLD: Mutex<Option<String>> = Mutex::new(None);
    // (Locked first: the newest reason has to be told last.)
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    let recording = || native::recording().then(|| actions::RECORDS.to_string());
    let why = first_hold().or_else(delayed).or_else(recording);
    if *told != why {
        leave::hold(why.as_deref());
        *told = why;
    }
}

fn delayed() -> Option<String> {
    actions::delay_runs().then(|| actions::DELAY_RUNS.into())
}

/// The person wants to leave: what holds that. The windows show their questions.
fn asked() -> Option<String> {
    let (tell, told) = channel();
    window::later(move |cx| {
        let _ = tell.send(ask_windows(cx));
    });
    // (The desktop doesn't wait longer than a second.)
    told.recv_timeout(Duration::from_millis(700)).unwrap_or_else(|_| first_hold()).or_else(delayed)
}

fn ask_windows(cx: &mut AsyncApp) -> Option<String> {
    let why = first_hold();
    let ask: Vec<isize> = holds().iter().filter(|h| h.asks).map(|h| h.hwnd).collect();
    ask.into_iter().for_each(|hwnd| window::close_asked(hwnd, cx));
    why
}

/// Save everything, and go: this program ends in here.
fn ends() {
    ENDS.store(true, Ordering::SeqCst);
    crate::applog::line("The session ends.");
    if !native::exit_now() {
        // (A viewer: what it still has to do is done as it quits.)
        window::later(|cx| cx.update(|cx| cx.quit()));
    }
    std::thread::sleep(Duration::from_secs(185));
}
