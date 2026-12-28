//! What happens when something goes wrong: only that task ends, the person is told what failed and what to
//! do, with a code, and the log gets a line with the same code and the technical cause.
//!
//! Every task goes through here, each with a code from the table (`codes`):
//! * `run`: a job on this thread that may break off (a panic).
//! * `caught`: the same for a job with another way to go on.
//! * `attempt`: the same for a job that can also fail with an error.
//! * `spawn`: a job on a thread of its own.
//! * `background`: a job for a window, on GPUI's threads.
//! * `part_of`: a thread that another one waits for.
//! * `report`: an error that is at hand already.
//!
//! What the person cancelled is no fault: don't report it. A reason that is none either (something isn't set up,
//! say) belongs in the list in `plain`, and is told without a code. A thread that goes around all this is still
//! caught (`watch_over`), with a code that only says that something stopped.
//!
//! While nothing fails, none of this does any work or keeps any memory.
//!
//! This module knows no window, no settings and no capture: `Program` and `tell_through` give it what it asks of
//! them. What is saved when Sharecrab itself has to start again is in `rescue`.

mod cause;
mod codes;
mod plain;
#[cfg(test)]
mod everywhere;

pub use cause::plain as plain_cause;
pub use codes::Code;
pub use plain::{plain, LOCKED, MAYBE_GONE, NOT_YET};

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe, Location};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// What the person is told: the code, and why in words, when there's more to say than the code does.
#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub code: Code,
    pub why: String,
}

thread_local! {
    /// The code of the task that runs on this thread.
    static TASK: Cell<Option<Code>> = const { Cell::new(None) };
    /// What this thread is a part of, when another one waits for it and tells what came of it.
    static PART: Cell<Option<Code>> = const { Cell::new(None) };
    /// Without this thread Sharecrab can't be used: when it breaks off, the program starts again.
    static NEEDED: Cell<bool> = const { Cell::new(false) };
}

/// A program of its own for one window (the viewer, a setup): it ends when the window's own thread breaks off, as
/// nothing else goes on in it. (Of the others, the log knows.)
static ONE_WINDOW: AtomicBool = AtomicBool::new(false);

/// What only the whole program can do.
pub struct Program {
    /// The person lets it write a log. (Only asked in a program for one window.)
    pub may_log: fn() -> bool,
    /// The last thing it does when a thread that it needs broke off.
    pub start_again: fn(Code) -> !,
}

static PROGRAM: OnceLock<Program> = OnceLock::new();

/// What the window shows.
pub enum Told {
    /// Something that is no fault.
    Says(String),
    Fault(Fault),
}

type Tell = Box<dyn Fn(Told) + Send + Sync>;
static TELL: OnceLock<Tell> = OnceLock::new();

/// From here on there is a window that tells the person.
pub fn tell_through(tell: impl Fn(Told) + Send + Sync + 'static) {
    let _ = TELL.set(Box::new(tell));
}

/// Whether there is one to tell the person something.
pub fn has_window() -> bool {
    TELL.get().is_some()
}

/// Tell the person that something didn't work, where that is no fault of a task (the log only, in a program without the window).
pub fn say(says: String) {
    match TELL.get() {
        Some(tell) => tell(Told::Says(says)),
        None => crate::applog::line(&format!("Error: {says}")),
    }
}

/// Do this. When it breaks off, it's cleaned up as after any other end (whatever it holds is dropped), the
/// person is told, and None comes back.
pub fn run<T>(code: Code, job: impl FnOnce() -> T) -> Option<T> {
    let done = caught(code, job);
    if done.is_none() {
        told(code);
    }
    done
}

/// The same for a job with another way to go on: None is only in the log.
pub fn caught<T>(code: Code, job: impl FnOnce() -> T) -> Option<T> {
    let before = TASK.replace(Some(code));
    // (The log gets it with its place: `watch_over`.)
    let done = catch_unwind(AssertUnwindSafe(|| {
        stand_in(code);
        job()
    }));
    TASK.set(before);
    done.ok()
}

/// For trying it out in the test build: a task breaks off when its code is in the file "break off" in
/// Sharecrab's folder.
pub fn stand_in(code: Code) {
    if cfg!(debug_assertions) && !cfg!(test) && std::fs::read_to_string(crate::folders::data_dir().join("break off")).is_ok_and(|codes| codes.contains(code.text())) {
        panic!("a stand-in for a fault");
    }
}

/// This thread is a part of a larger job: when it breaks off, the log says so with this code, and the thread that waits
/// for it goes on as with any error, and tells what that means for the whole.
pub fn part_of(code: Code) {
    PART.set(Some(code));
}

/// The code of the work on this thread, for a thread that it starts.
pub fn of_this_thread() -> Code {
    TASK.get().or(PART.get()).unwrap_or(Code::Background)
}

/// What a window says where the shared part can't: in the viewer, a program of its own.
pub fn says(code: Code) -> String {
    format!("{}. Error code: {}.", code.what(), code.text())
}

impl Fault {
    /// The same with the reason, where there is one.
    pub fn says(&self) -> String {
        if self.why.is_empty() { says(self.code) } else { with_code(self.code, &self.why) }
    }
}

fn with_code(code: Code, why: &str) -> String {
    format!("{}. Error code: {}.", why.trim_end_matches('.'), code.text())
}

/// The same for an error that such a window says beside its work: `why` with its code, which the log gets too.
#[track_caller]
pub fn noted(code: Code, why: &str) -> String {
    if let Some(says) = plain(why) {
        return says;
    }
    log(code, why);
    with_code(code, why)
}

/// The same for a job that can fail with an error too.
#[track_caller]
pub fn attempt<T, E: std::fmt::Display>(code: Code, job: impl FnOnce() -> Result<T, E>) -> Option<T> {
    let at = Location::caller();
    run(code, job)?.map_err(|e| failed(code, &e.to_string(), &e.to_string(), at)).ok()
}

/// `std::thread::spawn` for a job with a code. None: it broke off, and that was told.
pub fn spawn<T: Send + 'static>(code: Code, job: impl FnOnce() -> T + Send + 'static) -> std::thread::JoinHandle<Option<T>> {
    std::thread::spawn(move || run(code, job))
}

/// A job for a window, off its thread. None: it broke off, and that was told.
pub fn background<T: Send + 'static>(threads: &gpui::BackgroundExecutor, code: Code, job: impl FnOnce() -> T + Send + 'static) -> gpui::Task<Option<T>> {
    threads.spawn(async move { run(code, job) })
}

/// Something failed. The person gets `why` as it is, the log only its technical part.
#[track_caller]
pub fn report(code: Code, why: impl std::fmt::Display) {
    let why = why.to_string();
    failed(code, &why, &why, Location::caller());
}

/// The same, when the words for the person name files: `cause` is for the log.
#[track_caller]
pub fn report_as(code: Code, why: impl Into<String>, cause: impl std::fmt::Display) {
    failed(code, &why.into(), &cause.to_string(), Location::caller());
}

fn failed(code: Code, why: &str, cause: &str, at: &Location) {
    if let Some(says) = plain(why) {
        return say(says);
    }
    note(code, &cause::plain(cause), &cause::place(at));
    tell(Fault { code, why: why.to_string() });
}

/// Only a line in the log, for what is told in another way.
#[track_caller]
pub fn log(code: Code, cause: impl std::fmt::Display) {
    note(code, &cause::plain(&cause.to_string()), &cause::place(Location::caller()));
}

fn note(code: Code, cause: &str, place: &str) {
    if ONE_WINDOW.load(Ordering::Relaxed) {
        // (Such a program doesn't look at the settings for this otherwise. A setup leaves no folder behind.)
        crate::applog::set_enabled(crate::folders::data_dir().is_dir() && PROGRAM.get().is_some_and(|p| (p.may_log)()));
    }
    crate::applog::line(&log_text(code, cause, place));
}

fn log_text(code: Code, cause: &str, place: &str) -> String {
    format!("FAULT {} (Sharecrab {}, {place}): {}", code.text(), crate::VERSION, if cause.is_empty() { "no cause given" } else { cause })
}

/// Tell the person of a fault that the log has already.
pub fn told(code: Code) {
    tell(Fault { code, why: String::new() });
}

fn tell(fault: Fault) {
    if let Some(tell) = TELL.get() {
        tell(Told::Fault(fault));
    }
}

/// This thread is the window's or the hotkeys'.
pub fn needed_here() {
    NEEDED.set(true);
}

/// From here on every thread that breaks off is noticed, also one without a code. `one_window`: this
/// program is only a viewer, a setup or a helper.
pub fn watch_over(one_window: bool, program: Program) {
    let _ = PROGRAM.set(program);
    ONE_WINDOW.store(one_window, Ordering::Relaxed);
    needed_here();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let earlier = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| broke_off(info, &earlier)));
    });
}

fn start_again(code: Code) -> ! {
    match PROGRAM.get() {
        Some(program) => (program.start_again)(code),
        None => crate::os::pc::end_now(),
    }
}

/// What Rust says when a fault would go on into the code of the system, which can't take it, or when cleaning
/// up after a fault breaks off too.
const THE_END: [&str; 2] = ["panic in a function that cannot unwind", "panic in a destructor during cleanup"];

fn broke_off(info: &std::panic::PanicHookInfo, earlier: &dyn Fn(&std::panic::PanicHookInfo)) {
    let one_window = ONE_WINDOW.load(Ordering::Relaxed);
    let (task, needed) = (TASK.try_with(Cell::get).ok().flatten(), NEEDED.try_with(Cell::get).unwrap_or(false));
    let part = PART.try_with(Cell::get).ok().flatten();
    let code = task.or(part).unwrap_or(if needed { Code::Program } else { Code::Background });
    let (why, place) = cause::of(info);
    note(code, &why, &place);
    earlier(info);
    if THE_END.contains(&why.as_str()) {
        // (Rust ends the program after this, whatever thread it is.)
        if one_window {
            crate::os::pc::end_now();
        }
        start_again(Code::Program);
    }
    if task.or(part).is_some() {
        // `run` goes on from here, or the thread that waits for this one.
    } else if needed && one_window {
        crate::os::pc::end_now();
    } else if needed {
        start_again(code);
    } else if !one_window {
        told(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_window_says_why_too() {
        let fault = |why: &str| Fault { code: Code::Delete, why: why.into() }.says();
        assert_eq!(fault("Another program uses a.mp4."), format!("Another program uses a.mp4. Error code: {}.", Code::Delete.text()));
        assert_eq!(fault(""), says(Code::Delete));
    }

    fn breaks_off() -> i32 {
        std::panic::resume_unwind(Box::new(()))
    }

    #[test]
    fn a_task_that_breaks_off_ends_alone() {
        struct Half<'a>(&'a Cell<bool>);
        impl Drop for Half<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let cleaned = Cell::new(false);
        let done = run(Code::Tool, || {
            let _half = Half(&cleaned);
            breaks_off()
        });
        assert!(done.is_none() && cleaned.get());
        assert_eq!(run(Code::Tool, || 7), Some(7));
        assert_eq!(spawn(Code::Tool, breaks_off).join().unwrap(), None);
        assert_eq!(spawn(Code::Tool, || 7).join().unwrap(), Some(7));
    }

    #[test]
    fn a_task_in_a_task_has_its_own_code() {
        run(Code::Tool, || {
            assert_eq!(TASK.get(), Some(Code::Tool));
            assert!(run(Code::Upload, || {
                assert_eq!(TASK.get(), Some(Code::Upload));
                breaks_off()
            })
            .is_none());
            assert_eq!(TASK.get(), Some(Code::Tool));
        })
        .unwrap();
        assert_eq!(TASK.get(), None);
    }

    #[test]
    fn an_error_ends_a_task_too() {
        assert_eq!(attempt(Code::Tool, || Ok::<_, String>(1)), Some(1));
        assert_eq!(attempt(Code::Tool, || Err::<i32, _>("no")), None);
    }

    #[test]
    fn the_log_line_has_all_there_is_to_know() {
        let line = log_text(Code::Upload, "status 403", "src/tasks.rs:12");
        assert_eq!(line, format!("FAULT UPLOAD-01 (Sharecrab {}, src/tasks.rs:12): status 403", crate::VERSION));
    }
}
