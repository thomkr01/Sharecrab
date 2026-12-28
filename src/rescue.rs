//! The window's thread or the hotkeys' thread broke off. What it left half done can't be known, so nothing
//! goes on in it: what is still being saved is finished, and Sharecrab starts again, in the tray, with the
//! hotkeys back. The new one says what happened. It gets nothing of what was being done, so nothing is
//! uploaded or copied again.
//!
//! When that happens to the new one too, soon after, it only says so and ends: never in a circle.

mod action;
mod unsaved;

pub use action::{action, put_away};
pub use unsaved::{hold, let_go, Held};

use crate::faults::{self, Code, Fault};
use crate::locks::Mutex;
use crate::tasks::{self, Event, Shared};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

/// Given to the new one. Its input ends when the old one is gone.
pub const ARGUMENT: &str = "--after-fault";
/// A new one that lasts this long can be started again itself.
const SOON: Duration = Duration::from_secs(600);
/// Saving, uploading and a recording's end get this long.
const FINISHING: Duration = Duration::from_secs(180);

/// When this program was started again.
static AGAIN: OnceLock<Instant> = OnceLock::new();

/// Sharecrab is on its way out.
static LEAVING: AtomicBool = AtomicBool::new(false);

pub fn leaving() {
    LEAVING.store(true, Ordering::SeqCst);
}

/// Wait until the old one is gone, and with it its hotkeys and its name. One that was asked to exit, and still finishes
/// its work, has no window and no icon any more: it can't take over what this start is asked for. `quiet`: nobody looks.
/// `command`: what was asked for only makes sense now. An error: it was too long for that.
pub fn wait_for_the_old(args: &[String], quiet: bool, command: bool) -> Result<(), String> {
    if args.iter().any(|a| a == ARGUMENT) {
        let _ = AGAIN.set(Instant::now());
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        // (Its input ends a moment before the rest of it is gone.)
        std::thread::sleep(Duration::from_millis(500));
    }
    // (One without work to finish still has its name for a moment.)
    let gone = || _ = free_within(crate::updates::LEAVING, Duration::from_secs(10));
    if command {
        return if free_within(crate::updates::FINISHING, Duration::from_secs(8)) { Ok(gone()) } else { Err(format!("{} is still finishing its last work, such as an upload, or asks you something in its window. Try again when that is done.", crate::APP_NAME)) };
    }
    if quiet || !free_within(crate::updates::FINISHING, Duration::from_secs(2)) {
        let _says = (!quiet).then(|| crate::sys::Meanwhile::say(&format!("{0} is still finishing its last work, such as an upload, or asks you something in its window. It starts by itself when that is done.", crate::APP_NAME)));
        // (After that it hangs, and the start goes on as with any other that runs.)
        free_within(crate::updates::FINISHING, Duration::from_secs(crate::updates::FINISHING_TAKES));
    }
    gone();
    Ok(())
}

/// Said when another copy has the name and gives no sign.
pub fn no_answer() -> String {
    format!("The {} that runs doesn't answer. Close it in its tray menu, or end it, and try again.", crate::APP_NAME)
}

/// Wait until no program holds this name.
fn free_within(name: &str, longest: Duration) -> bool {
    let since = Instant::now();
    while crate::updates::held(name) {
        if since.elapsed() > longest {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

#[test]
fn a_start_waits_for_the_one_that_still_finishes() {
    let name = format!("SharecrabTest{:x}", crate::naming::random_u64());
    let old = crate::os::once::Held::new(&name);
    assert!(!free_within(&name, Duration::from_millis(50)));
    drop(old);
    assert!(free_within(&name, Duration::ZERO));
    #[cfg(target_os = "linux")]
    crate::os::once::forget(&name);
}

/// From here on every thread that breaks off is noticed (`faults::watch_over`), and Sharecrab starts again when it
/// can't be used without that thread. `one_window`: this program is only a viewer, a setup or a helper.
pub fn watch_over(one_window: bool) {
    faults::watch_over(one_window, faults::Program { may_log: || !crate::settings::Settings::load().disable_logging, start_again: now });
}

/// The faults that came up and that nobody has closed yet, for the next start should this one break off.
static UNSEEN: Mutex<Vec<Code>> = Mutex::new(Vec::new());

pub fn unseen(codes: Vec<Code>) {
    if let Ok(mut unseen) = UNSEEN.lock() {
        *unseen = codes;
    }
}

fn soon_again(started: Option<Duration>) -> bool {
    started.is_some_and(|since| since < SOON)
}

/// The last thing this program does. (Called while the thread breaks off: it must not wait for anything
/// without an end, as that thread can hold a lock.)
fn now(code: Code) -> ! {
    static ONCE: AtomicBool = AtomicBool::new(false);
    if ONCE.swap(true, Ordering::SeqCst) {
        // The other one does it.
        loop {
            std::thread::park();
        }
    }
    let host = std::thread::current().name() == Some(crate::native::THREAD);
    if !host {
        crate::native::window_gone();
    } else if let Some(shared) = tasks::shared() {
        crate::native::save_recording(&shared);
    }
    let (done, wait) = mpsc::channel();
    std::thread::spawn(move || {
        finish(host);
        let _ = done.send(());
    });
    let _ = wait.recv_timeout(FINISHING);
    keep(code);
    // Exit was chosen, or a setup asked for it: that's the end.
    if LEAVING.load(Ordering::SeqCst) {
        crate::os::pc::end_now();
    }
    if soon_again(AGAIN.get().map(Instant::elapsed)) {
        crate::applog::line("Sharecrab ends: it was started again only a moment ago.");
        // (Nothing comes up over a game: the next start says it.)
        if crate::gamecap::fullscreen_foreground().is_none() {
            let (says, said) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = says.send(crate::sys::last_word(&format!("{} stopped, and starting it again didn't help. Error code: {}", crate::APP_NAME, code.text())));
            });
            if said.recv() == Ok(true) {
                let _ = std::fs::remove_file(file());
            }
        }
    } else {
        crate::applog::line("Sharecrab starts again.");
        let new = crate::os::files::program_now().and_then(|me| Command::new(me).args([ARGUMENT, "--tray"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn());
        match new {
            // (It waits for the end of its input, which is this program's end.)
            Ok(new) => std::mem::forget(new),
            Err(e) => crate::applog::line(&format!("It couldn't: {}", faults::plain_cause(&e.to_string()))),
        }
    }
    crate::os::pc::end_now()
}

/// What runs on other threads is finished, and what comes of it is kept as it comes: the time can run out, and no
/// window does it any more. `host`: it's the hotkeys' thread that broke off.
fn finish(host: bool) {
    let Some(shared) = tasks::shared() else { return };
    // Changed by a drag that hasn't ended. (Not waited for without an end: the thread that broke off can hold them.)
    let settings = (0..50).find_map(|_| {
        let there = shared.settings.try_lock().map(|s| s.clone()).ok();
        if there.is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
        there
    });
    match settings {
        Some(settings) => settings.save(),
        None => crate::applog::line("The settings couldn't be saved: they were in use when Sharecrab stopped."),
    }
    let (tx, rx) = mpsc::channel();
    if let Ok(mut to) = shared.tx.lock() {
        *to = tx;
    }
    let (done, wait) = mpsc::channel::<()>();
    let to = shared.clone();
    std::thread::spawn(move || {
        for (img, p) in unsaved::take_all() {
            save_as_taken(&to, img, p);
        }
        if host {
            // (Nothing takes it any more, and its work would be waited for.)
            crate::actions::give_up_delayed();
        } else {
            // (An area can stay unpicked as long as nobody looks, and a recording needs its time after it.)
            crate::actions::all_done(FINISHING / 3);
            crate::native::shutdown();
        }
        crate::working::finish_work();
        drop(done);
    });
    let mut last = false;
    loop {
        // What the window hasn't got yet comes first.
        for event in tasks::unread().into_iter().chain(rx.try_iter()) {
            keep_what_came(&shared, event);
        }
        if last {
            break;
        }
        last = wait.recv_timeout(Duration::from_millis(50)) == Err(mpsc::RecvTimeoutError::Disconnected);
    }
    let unseen = UNSEEN.lock().map(|mut u| std::mem::take(&mut *u)).unwrap_or_default();
    unseen.into_iter().for_each(keep);
    // A history that couldn't be written a moment ago.
    for _ in 0..20 {
        if crate::history::write_left() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if !crate::history::leave() {
        keep(Code::Lists);
    }
}

/// (Whatever isn't kept is dropped: a file mover that waits for the window ends with that, and goes on at the
/// next start.)
fn keep_what_came(shared: &Arc<Shared>, event: Event) {
    match event {
        Event::Captured(item, _) | Event::Added(item) | Event::BrokeOff(item) => _ = crate::history::append(&item),
        Event::Uploaded { mut item, url, key, .. } => {
            item.uploaded(url, key);
            crate::history::append(&item);
        }
        // One that waits for a question or the editor is saved as it was taken. Its file comes as an event too.
        Event::EditCapture(b) | Event::AfterCaptureWindow(b) => save_as_taken(shared, b.0, b.1),
        // (Its files are moved already.)
        Event::ShareXImported(mut out) => out.keep(&shared.settings, &crate::history::load()),
        Event::NotSaved(n) => {
            keep(n.code());
            if let tasks::Held::Recording { rest, .. } = n.held {
                rest();
            }
        }
        Event::Edited(e) => match e.done {
            tasks::Done::Saved(item, _) => _ = crate::history::append(&item),
            tasks::Done::Not(t) => keep(t.code()),
            tasks::Done::There(..) | tasks::Done::Unchanged(_) | tasks::Done::BrokeOff => {}
        },
        Event::Fault(fault) => keep(fault.code),
        // (Chosen before the window saw it.)
        Event::Exit { .. } => leaving(),
        _ => {}
    }
}

fn save_as_taken(shared: &Arc<Shared>, img: image::RgbaImage, p: crate::editor::Pending) {
    faults::run(Code::Capture, || tasks::after_capture_with(shared, img, p.info, p.window, &p.source, tasks::Steps { save: true, ..Default::default() }));
}

// ------------------------------------------------------------- for the next start

fn file() -> PathBuf {
    crate::folders::data_dir().join("fault.txt")
}

/// The next start says it.
pub fn keep(code: Code) {
    let kept = std::fs::read_to_string(file()).unwrap_or_default();
    if !codes_in(&kept).contains(&code) {
        let _ = std::fs::write(file(), format!("{kept}{}\n", code.text()));
    }
}

/// What the program before this one couldn't say any more.
pub fn left_over() -> Vec<Fault> {
    let Ok(kept) = std::fs::read_to_string(file()) else { return Vec::new() };
    let _ = std::fs::remove_file(file());
    codes_in(&kept).into_iter().map(|code| Fault { code, why: String::new() }).collect()
}

fn codes_in(kept: &str) -> Vec<Code> {
    kept.lines().filter_map(|line| Code::ALL.iter().copied().find(|c| c.text() == line.trim())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_never_goes_round_in_a_circle() {
        assert!(!soon_again(None), "a program the person started is started again");
        assert!(soon_again(Some(Duration::from_secs(5))));
        assert!(!soon_again(Some(SOON)));
    }

    /// An edited picture is saved beside the window, which is gone before it hears of that.
    #[test]
    fn a_saved_edit_that_no_window_took_is_in_the_history() {
        let Some(home) = crate::oldfiles::in_a_folder_of_its_own("rescue::tests::a_saved_edit_that_no_window_took_is_in_the_history") else { return };
        let settings = crate::settings::Settings { screenshots_folder: home.to_string_lossy().into_owned(), ..Default::default() };
        let taken = crate::editor::Pending { info: Default::default(), window: false, source: "Edited".into(), steps: None, held: None };
        let item = tasks::new_picture(&settings, &image::RgbaImage::new(4, 4), taken).unwrap().0;
        let shared = Arc::new(Shared { settings: Mutex::new(settings), tx: Mutex::new(std::sync::mpsc::channel().0), wake: Default::default() });
        let done = tasks::Done::Saved(item.clone(), None);
        keep_what_came(&shared, Event::Edited(Box::new(tasks::Edited { id: 1, img: Default::default(), done })));
        assert_eq!(crate::history::load().iter().map(|i| i.path.clone()).collect::<Vec<_>>(), [item.path]);
    }

    #[test]
    fn the_next_start_knows_the_codes() {
        assert_eq!(codes_in("MAIN-01\nnonsense\nUPLOAD-01\r\n"), [Code::Program, Code::Upload]);
        assert!(codes_in("").is_empty());
    }
}
