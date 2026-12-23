//! The end of the session: signing out, restarting and shutting down. A session
//! manager asks each program first, and there are two kinds of them. Where none
//! is, only logind and the signals say that the end comes.

use std::sync::{
    Mutex, OnceLock, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use anyhow::Result;
use futures_lite::future::block_on;

mod gnome;
mod logind;
mod xsmp;

/// What a program does about the end of the session. Both are called on threads
/// of this module.
#[derive(Clone, Copy)]
pub struct Leaver {
    /// The person wants to leave. What would be lost is a reason to stay: the
    /// desktop shows it or drops the plan, and the program asks its own question.
    /// The desktop waits one second for the answer.
    pub asked: fn() -> Option<String>,
    /// The session ends now, and nothing holds it any more. Returns when all is saved.
    pub ends: fn(),
}

/// The reason for logind, kept until the thread for it runs.
static REASONS: OnceLock<(
    async_channel::Sender<Option<String>>,
    async_channel::Receiver<Option<String>>,
)> = OnceLock::new();

fn reasons() -> &'static (
    async_channel::Sender<Option<String>>,
    async_channel::Receiver<Option<String>>,
) {
    REASONS.get_or_init(async_channel::unbounded)
}

/// From now on the program hears of the end of the session. Does not wait.
pub fn listen(leaver: Leaver) -> Result<()> {
    let ends = {
        static LEAVER: OnceLock<Leaver> = OnceLock::new();
        let _ = LEAVER.set(leaver);
        // More than one can tell it, and once is enough. The others wait for the first.
        || {
            static ONE: Mutex<bool> = Mutex::new(false);
            let mut done = ONE.lock().unwrap_or_else(PoisonError::into_inner);
            if !std::mem::replace(&mut *done, true)
                && let Some(leaver) = LEAVER.get()
            {
                (leaver.ends)();
            }
        }
    };
    let leaver = Leaver { ends, ..leaver };
    let mut signals = signal_hook::iterator::Signals::new([signal_hook::consts::SIGTERM])?;
    if !outlives_terminal() {
        signals.add_signal(signal_hook::consts::SIGHUP)?;
    }
    let thread = |name: &str| std::thread::Builder::new().name(name.into());
    thread("leave-signals").spawn(move || {
        for _ in &mut signals {
            (leaver.ends)();
        }
    })?;
    thread("leave-session").spawn(move || {
        let managed = AtomicBool::new(false);
        let found = |managed: &AtomicBool| {
            managed.store(true, Ordering::SeqCst);
            start_logind(leaver, false);
        };
        let mut told = block_on(gnome::listen(leaver, || found(&managed)));
        if !managed.load(Ordering::SeqCst) {
            told = xsmp::listen(leaver, || found(&managed));
        }
        if let Err(error) = told {
            log::info!("no session manager: {error:#}");
        }
        if !managed.load(Ordering::SeqCst) {
            start_logind(leaver, true);
        }
    })?;
    Ok(())
}

/// Started with `nohup`, a program goes on when its terminal closes.
fn outlives_terminal() -> bool {
    // SAFETY: nothing is set. The answer is written into a value that may be all zeros.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut now) == 0
            && now.sa_sigaction == libc::SIG_IGN
    }
}

/// `alone`: no session manager asks, so logind gets the reasons.
fn start_logind(leaver: Leaver, alone: bool) {
    let made = std::thread::Builder::new()
        .name("leave-logind".into())
        .spawn(move || {
            if let Err(error) = block_on(logind::listen(leaver, alone, &reasons().1)) {
                log::info!("logind tells nothing: {error:#}");
            }
        });
    if let Err(error) = made {
        log::warn!("logind is not listened to: {error}");
    }
}

/// As long as there is a reason, logind does not let the person shut down where
/// no session manager asks. It shows the reason. (The administrator can do it anyway.)
pub fn hold(why: Option<&str>) {
    let _ = reasons().0.try_send(why.map(str::to_owned));
}
