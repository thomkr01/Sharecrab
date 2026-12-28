//! The screen stays on, and the computer awake, while a recording runs or a video plays. The system takes it back
//! when Sharecrab ends, also in a crash.

use crate::faults::{self, Code};
use crate::locks::Mutex;
use crate::working::Work;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

/// Nobody looks at a video whose window wasn't drawn for so long: it is minimized.
pub const UNSEEN: Duration = Duration::from_secs(5);

/// One thing that can need the screen.
pub struct Awake {
    /// Shown where a system lists what keeps it awake.
    why: &'static str,
    /// It ends by itself when `keep` isn't called again for so long.
    lapses: Option<Duration>,
    held: Mutex<Option<Held>>,
}

struct Held {
    /// The thread that holds it ends with this. The program doesn't end before it let go.
    until: Sender<Work>,
    /// It is still wanted. The thread has the other one of the two.
    wanted: Arc<AtomicBool>,
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.until.send(Work::start());
    }
}

impl Awake {
    pub fn new(why: &'static str, lapses: Option<Duration>) -> Awake {
        Awake { why, lapses, held: Mutex::new(None) }
    }

    /// The screen has to stay on now, or needn't any more. Waits for nothing, so it can be called for each picture.
    pub fn keep(&self, on: bool) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let runs = held.as_ref().filter(|h| Arc::strong_count(&h.wanted) > 1);
        match (on, runs) {
            (false, _) => *held = None,
            (true, Some(held)) => held.wanted.store(true, Relaxed),
            (true, None) => *held = Some(self.hold(crate::os::pc::stay_on)),
        }
    }

    /// `stay_on` is asked on a thread of its own: the system can take its time.
    fn hold<T>(&self, stay_on: impl FnOnce(&str) -> T + Send + 'static) -> Held {
        let ((until, ended), wanted) = (channel(), Arc::new(AtomicBool::new(false)));
        let (why, lapses, still) = (self.why, self.lapses, wanted.clone());
        faults::spawn(Code::Background, move || {
            let kept = stay_on(why);
            let _work = wait(&ended, &still, lapses);
            // (First: who wants it from now on asks anew.)
            drop(still);
            drop(kept);
        });
        Held { until, wanted }
    }
}

/// Until it is let go of, or isn't wanted any more.
fn wait(ended: &Receiver<Work>, wanted: &AtomicBool, lapses: Option<Duration>) -> Option<Work> {
    let Some(lapses) = lapses else { return ended.recv().ok() };
    loop {
        match ended.recv_timeout(lapses) {
            Err(RecvTimeoutError::Timeout) if wanted.swap(false, Relaxed) => {}
            over => return over.ok(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::tests::until;

    /// Tells when it is let go of.
    struct Kept(Arc<AtomicBool>);

    impl Drop for Kept {
        fn drop(&mut self) {
            self.0.store(true, Relaxed);
        }
    }

    fn held(lapses: Option<Duration>) -> (Held, Arc<AtomicBool>) {
        let gone = Arc::new(AtomicBool::new(false));
        let kept = Kept(gone.clone());
        (Awake::new("a test", lapses).hold(move |_| kept), gone)
    }

    #[test]
    fn it_ends_with_what_needs_it() {
        let (recording, gone) = held(None);
        assert!(!gone.load(Relaxed) && Arc::strong_count(&recording.wanted) == 2);
        drop(recording);
        until("let go", || gone.load(Relaxed));
    }

    #[test]
    fn a_video_that_nobody_sees_lets_go() {
        let (video, gone) = held(Some(Duration::from_millis(100)));
        // (Drawn again and again for longer than that.)
        let began = std::time::Instant::now();
        while began.elapsed() < Duration::from_millis(400) {
            video.wanted.store(true, Relaxed);
            assert!(!gone.load(Relaxed));
            std::thread::yield_now();
        }
        until("let go", || gone.load(Relaxed));
        // The next picture finds nobody that holds it, and asks anew.
        until("the thread ends", || Arc::strong_count(&video.wanted) == 1);
    }

    #[test]
    fn a_pause_lets_go_and_going_on_holds_again() {
        let recording = Awake::new("a test", None);
        let holds = || recording.held.lock().unwrap().is_some();
        for on in [true, true, false, false, true] {
            recording.keep(on);
            assert_eq!(holds(), on);
        }
    }
}
