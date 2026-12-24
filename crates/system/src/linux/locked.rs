//! Whether the screen is locked. The session manager of the system knows it, and so do
//! the desktops' own screen savers. Not every desktop tells both, so either one counts.

use std::{
    io::ErrorKind,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use ashpd::zbus::{Connection, Error, MessageStream, OwnedObjectPath, Result, connection::Builder};
use async_channel::Sender;
use futures_lite::{
    StreamExt,
    future::{block_on, or, zip},
};

use super::portal::running;

/// Name, path and interface of the screen savers. A desktop has one or two of them.
const SAVERS: [(&str, &str, &str); 6] = [
    // GNOME's own part. The next one only passes it on, and often does not run.
    (
        "org.gnome.Shell.ScreenShield",
        "/org/gnome/ScreenSaver",
        "org.gnome.ScreenSaver",
    ),
    (
        "org.gnome.ScreenSaver",
        "/org/gnome/ScreenSaver",
        "org.gnome.ScreenSaver",
    ),
    // KDE.
    (
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
    ),
    (
        "org.xfce.ScreenSaver",
        "/org/xfce/ScreenSaver",
        "org.xfce.ScreenSaver",
    ),
    (
        "org.cinnamon.ScreenSaver",
        "/org/cinnamon/ScreenSaver",
        "org.cinnamon.ScreenSaver",
    ),
    (
        "org.mate.ScreenSaver",
        "/org/mate/ScreenSaver",
        "org.mate.ScreenSaver",
    ),
];
const LOGIN: &str = "org.freedesktop.login1";

/// What tells that the answer can be another one now. `org` leaves out the plain numbers
/// that every small tool gets when it uses the bus.
const SAVER_NEWS: [&str; 2] = [
    "type='signal',member='ActiveChanged'",
    "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='org'",
];
const LOGIN_NEWS: [&str; 2] = [
    "type='signal',sender='org.freedesktop.login1',member='PropertiesChanged',\
     path_namespace='/org/freedesktop/login1/session'",
    "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',\
     arg0='org.freedesktop.login1'",
];

/// How long one program may take to answer.
const PATIENCE: Duration = Duration::from_secs(5);

/// Follows the lock until it is dropped.
pub struct Watch {
    state: Arc<State>,
    _until_dropped: Sender<()>,
}

#[derive(Default)]
struct State {
    saver: AtomicBool,
    login: AtomicBool,
    last: Mutex<Option<Instant>>,
}

impl State {
    fn is_locked(&self) -> bool {
        self.saver.load(Ordering::SeqCst) || self.login.load(Ordering::SeqCst)
    }

    fn set(&self, part: &AtomicBool, locked: bool) {
        if self.is_locked() {
            *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        }
        part.store(locked, Ordering::SeqCst);
    }
}

impl Watch {
    pub fn is_locked(&self) -> bool {
        self.state.is_locked()
    }

    /// Now if it is locked, else when it last was. `None`: not since the start of this watch.
    pub fn last_locked(&self) -> Option<Instant> {
        if self.is_locked() {
            return Some(Instant::now());
        }
        *self
            .state
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Starts to listen, and waits for the first answers: some milliseconds, a second at most. Where
/// nothing tells of a lock, the screen counts as not locked.
pub fn watch() -> Watch {
    let state = Arc::new(State::default());
    let (until_dropped, dropped) = async_channel::bounded::<()>(1);
    let (first, answers) = mpsc::channel();
    let follow = {
        let state = state.clone();
        async move {
            let ended = async {
                let _ = dropped.recv().await;
            };
            let savers = async {
                let told = follow(Builder::session(), SAVER_NEWS, savers, |locked| {
                    state.set(&state.saver, locked);
                    let _ = first.send(());
                });
                if let Err(error) = told.await {
                    log::info!("no screen saver tells of a lock: {error}");
                }
                state.set(&state.saver, false);
                let _ = first.send(());
            };
            let logins = async {
                let told = follow(Builder::system(), LOGIN_NEWS, login, |locked| {
                    state.set(&state.login, locked);
                    let _ = first.send(());
                });
                if let Err(error) = told.await {
                    log::info!("the system does not tell of a lock: {error}");
                }
                state.set(&state.login, false);
                let _ = first.send(());
            };
            or(ended, async {
                zip(savers, logins).await;
            })
            .await;
        }
    };
    let thread = std::thread::Builder::new().name("locked".into());
    if let Err(error) = thread.spawn(move || block_on(follow)) {
        log::warn!("a locked screen is not noticed: {error}");
    }
    let until = Instant::now() + Duration::from_secs(1);
    for _ in 0..2 {
        let _ = answers.recv_timeout(until.saturating_duration_since(Instant::now()));
    }
    Watch {
        state,
        _until_dropped: until_dropped,
    }
}

/// Asks now and after each of the `news`, for as long as the bus lives.
async fn follow(
    bus: Builder<'_>,
    news: [&str; 2],
    ask: impl AsyncFn(&Connection) -> Result<bool>,
    tell: impl Fn(bool),
) -> Result<()> {
    let bus = bus.method_timeout(PATIENCE).build().await?;
    let [first, second] = news;
    let first = MessageStream::for_match_rule(first, &bus, None).await?;
    let second = MessageStream::for_match_rule(second, &bus, None).await?;
    let mut news = first.or(second);
    loop {
        match ask(&bus).await {
            Ok(locked) => tell(locked),
            // Too slow, perhaps because it locks just now. Nothing would tell when it is ready.
            Err(error) if is_slow(&error) => continue,
            Err(_) => tell(false),
        }
        if news.try_next().await?.is_none() {
            return Ok(());
        }
    }
}

fn is_slow(error: &Error) -> bool {
    matches!(error, Error::InputOutput(error) if error.kind() == ErrorKind::TimedOut)
}

/// Whether one of these is locked. One that is not there is not locked.
fn any(answers: impl IntoIterator<Item = Result<bool>>) -> Result<bool> {
    let mut slow = None;
    for answer in answers {
        match answer {
            Ok(true) => return Ok(true),
            Err(error) if is_slow(&error) => slow = Some(error),
            _ => {}
        }
    }
    slow.map_or(Ok(false), Err)
}

async fn savers(bus: &Connection) -> Result<bool> {
    let mut answers = Vec::new();
    for saver in SAVERS {
        let active = async { running(bus, saver).await?.call("GetActive", &()).await };
        answers.push(active.await);
    }
    any(answers)
}

/// Three ways lead to the person's session, and each can lead nowhere or to one without a
/// screen. It depends on what started this program.
async fn login(bus: &Connection) -> Result<bool> {
    let named = async {
        let Ok(id) = std::env::var("XDG_SESSION_ID") else {
            return Ok(false);
        };
        let manager = (
            LOGIN,
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        );
        let manager = running(bus, manager).await?;
        let path: OwnedObjectPath = manager.call("GetSession", &(id,)).await?;
        hint(bus, path.as_str()).await
    };
    let shown = async {
        let user = (
            LOGIN,
            "/org/freedesktop/login1/user/self",
            "org.freedesktop.login1.User",
        );
        let user = running(bus, user).await?;
        let (_, path): (String, OwnedObjectPath) = user.get_property("Display").await?;
        hint(bus, path.as_str()).await
    };
    let own = hint(bus, "/org/freedesktop/login1/session/auto");
    any([named.await, own.await, shown.await])
}

async fn hint(bus: &Connection, session: &str) -> Result<bool> {
    let session = (LOGIN, session, "org.freedesktop.login1.Session");
    running(bus, session)
        .await?
        .get_property("LockedHint")
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_remembers_when_the_screen_was_last_locked() {
        let state = Arc::new(State::default());
        let watch = Watch {
            state: state.clone(),
            _until_dropped: async_channel::bounded(1).0,
        };
        assert_eq!((watch.is_locked(), watch.last_locked()), (false, None));
        state.set(&state.saver, true);
        state.set(&state.login, true);
        state.set(&state.saver, false);
        assert!(watch.is_locked());
        let before = Instant::now();
        state.set(&state.login, false);
        assert!(!watch.is_locked());
        let last = watch.last_locked().unwrap();
        assert!(last >= before);
        state.set(&state.login, false);
        assert_eq!(watch.last_locked(), Some(last));
    }
}
