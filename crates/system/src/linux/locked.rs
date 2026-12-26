//! Whether the screen is locked. The session manager of the system knows it, and so do
//! the desktops' own screen savers. Not every desktop tells both, so either one counts.
//! Plain lockers tell neither, but each of them runs only while the screen is locked.

use std::{
    io::ErrorKind,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use ashpd::zbus::{Connection, Error, MessageStream, OwnedObjectPath, Result, connection::Builder};
use async_channel::Sender;
use futures_lite::{
    StreamExt,
    future::{block_on, or, poll_once, zip},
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

/// Programs that lock the screen and tell nobody. The kernel keeps 15 letters of a name.
const LOCKERS: [&str; 9] = [
    "swaylock",
    "hyprlock",
    "waylock",
    "gtklock",
    "i3lock",
    "i3lock-color",
    "xsecurelock",
    "slock",
    "physlock",
];

/// How often they are looked for.
const LOOK: Duration = Duration::from_secs(1);

/// Users that are no person, and what the kernel says where it does not know who signed in.
const ROOT: u32 = 0;
const NOBODY: u32 = 65534;
const UNKNOWN: u32 = u32::MAX;

/// A desktop can show its lock a moment before it tells of it. So much earlier than the news a lock
/// counts from.
pub const SHOWN_BEFORE: Duration = Duration::from_millis(500);

/// How long one program may take to answer.
const PATIENCE: Duration = Duration::from_secs(5);

/// Follows the lock until it is dropped.
pub struct Watch {
    state: Arc<State>,
    _until_dropped: (Sender<()>, mpsc::Sender<()>),
}

#[derive(Default)]
struct State {
    saver: AtomicBool,
    login: AtomicBool,
    locker: AtomicBool,
    /// `None` while it is not locked.
    since: Mutex<Option<Instant>>,
    /// The last lock: since when, and until when that is known.
    last: Mutex<Option<(Instant, Instant)>>,
}

impl State {
    fn is_locked(&self) -> bool {
        [&self.saver, &self.login, &self.locker]
            .into_iter()
            .any(|part| part.load(Ordering::SeqCst))
    }

    /// `locked`: since when, or `None` if it is not.
    fn set(&self, part: &AtomicBool, locked: Option<Instant>) {
        let mut since = self.since.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(since) = *since {
            let now = Instant::now();
            *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some((since, now));
        }
        part.store(locked.is_some(), Ordering::SeqCst);
        *since = since.into_iter().chain(locked).min().filter(|_| self.is_locked());
    }
}

impl Watch {
    pub fn is_locked(&self) -> bool {
        self.state.is_locked()
    }

    /// Since when it is locked, if it is. That can be a moment before it was noticed, and it can
    /// become an earlier one when something else tells of the same lock.
    pub fn locked_since(&self) -> Option<Instant> {
        *self
            .state
            .since
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Now if it is locked, else when it last was. `None`: not since the start of this watch.
    pub fn last_locked(&self) -> Option<Instant> {
        if self.is_locked() {
            return Some(Instant::now());
        }
        self.last_lock().map(|(_, until)| until)
    }

    /// The last lock that ended: since when and until when. It can have been a short one that nobody saw.
    pub fn last_lock(&self) -> Option<(Instant, Instant)> {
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
                state.set(&state.saver, None);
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
                state.set(&state.login, None);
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
    let (until_dropped_too, dropped) = mpsc::channel::<()>();
    let look = {
        let state = state.clone();
        // A new one can have locked right after the look before. (When it started says less: the
        // name can be younger than the program.)
        let mut before = Instant::now();
        let mut look = move || {
            let now = Instant::now();
            state.set(&state.locker, a_locker_runs().then_some(before));
            before = now;
        };
        look();
        move || {
            while dropped.recv_timeout(LOOK) == Err(RecvTimeoutError::Timeout) {
                look();
            }
        }
    };
    let thread = std::thread::Builder::new().name("lockers".into());
    if let Err(error) = thread.spawn(look) {
        log::warn!("a program that locks the screen is not noticed: {error}");
    }
    let until = Instant::now() + Duration::from_secs(1);
    for _ in 0..2 {
        let _ = answers.recv_timeout(until.saturating_duration_since(Instant::now()));
    }
    Watch {
        state,
        _until_dropped: (until_dropped, until_dropped_too),
    }
}

/// Whether one of the [`LOCKERS`] runs for this person.
fn a_locker_runs() -> bool {
    let me = rustix::process::getuid().as_raw();
    let programs = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    let mut places = programs.map(|program| program.path());
    places.any(|place| locks(&place, me).unwrap_or(false))
}

/// Whether the program at this place in `/proc` is a locker that runs for `me`.
fn locks(place: &Path, me: u32) -> Option<bool> {
    if !LOCKERS.contains(&plain(std::fs::read_to_string(place.join("comm")).ok()?.trim_end())) {
        return Some(false);
    }
    let status = std::fs::read_to_string(place.join("status")).ok()?;
    let says = |what: &str| status.lines().find_map(|line| line.strip_prefix(what)).map(str::trim_start);
    // One that has ended stays in the list until its parent asks how.
    if says("State:")?.starts_with(['Z', 'X']) {
        return Some(false);
    }
    let user: u32 = says("Uid:")?.split_whitespace().next()?.parse().ok()?;
    // Some run as root, and slock as nobody. The system can know who signed in to start them.
    let signed_in = || std::fs::read_to_string(place.join("loginuid")).ok()?.trim_end().parse().ok();
    Some(user == me || [ROOT, NOBODY].contains(&user) && signed_in().is_none_or(|by: u32| by == me || by == UNKNOWN))
}

/// A program's name without what NixOS makes of it: `.swaylock-wrapped`, cut after 15 letters.
fn plain(name: &str) -> &str {
    let inner = name.strip_prefix('.').and_then(|name| name.rsplit_once("-w"));
    inner.map_or(name, |(name, _)| name)
}

/// Asks now and after each of the `news`, for as long as the bus lives. Tells since when it is
/// locked: from the news on, however long the answer takes. A lock that is over by the time of the
/// answer is told too.
async fn follow(
    bus: Builder<'_>,
    news: [&str; 2],
    ask: impl AsyncFn(&Connection) -> Result<bool>,
    tell: impl Fn(Option<Instant>),
) -> Result<()> {
    let bus = bus.method_timeout(PATIENCE).build().await?;
    let [first, second] = news;
    let first = MessageStream::for_match_rule(first, &bus, None).await?;
    let second = MessageStream::for_match_rule(second, &bus, None).await?;
    let mut news = first.or(second);
    let shown = |at: Instant| at.checked_sub(SHOWN_BEFORE).unwrap_or(at);
    let mut since = shown(Instant::now());
    loop {
        let asked = Instant::now();
        let locked = loop {
            match ask(&bus).await {
                // Too slow, perhaps because it locks just now. Nothing would tell when it is ready.
                Err(error) if is_slow(&error) => {}
                answer => break answer.unwrap_or(false),
            }
        };
        tell(locked.then_some(since));
        // News that is here already came while it was asked.
        let next = match poll_once(news.try_next()).await {
            Some(next) => {
                since = shown(asked);
                next?
            }
            None => {
                let next = news.try_next().await?;
                since = shown(Instant::now());
                next
            }
        };
        let Some(message) = next else { return Ok(()) };
        // (Only `ActiveChanged` holds one plain yes or no.)
        if message.body().deserialize::<bool>() == Ok(true) {
            tell(Some(since));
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
            _until_dropped: (async_channel::bounded(1).0, mpsc::channel().0),
        };
        assert_eq!((watch.is_locked(), watch.last_locked()), (false, None));
        let from = Instant::now();
        state.set(&state.saver, Some(from));
        state.set(&state.login, Some(Instant::now()));
        state.set(&state.saver, None);
        assert!(watch.is_locked());
        assert_eq!(watch.locked_since(), Some(from));
        let before = Instant::now();
        state.set(&state.login, None);
        assert_eq!(watch.locked_since(), None);
        assert!(!watch.is_locked());
        let last = watch.last_locked().unwrap();
        assert!(last >= before);
        state.set(&state.login, None);
        assert_eq!(watch.last_locked(), Some(last));
        assert_eq!(watch.last_lock(), Some((from, last)));
    }

    #[test]
    fn a_lock_can_turn_out_to_be_older() {
        let state = State::default();
        let since = || *state.since.lock().unwrap();
        let (first, second) = (Instant::now(), Instant::now() + LOOK);
        state.set(&state.saver, Some(second));
        state.set(&state.locker, Some(first));
        assert_eq!(since(), Some(first));
        state.set(&state.saver, None);
        state.set(&state.locker, Some(second));
        assert_eq!(since(), Some(first));
        // The next lock is another one.
        state.set(&state.locker, None);
        assert_eq!(since(), None);
        state.set(&state.locker, Some(second));
        assert_eq!(since(), Some(second));
    }

    /// Any program with the name of a locker will do.
    #[test]
    fn a_running_locker_means_locked() {
        let folder = std::env::temp_dir().join(format!("locker-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["swaylock", ".i3lock-color-wrapped"] {
            let locker = folder.join(name);
            std::fs::copy("/bin/sh", &locker).unwrap();
            let mut running = std::process::Command::new(&locker)
                .args(["-c", "read line"])
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            // (A program gets its name a moment after it was started.)
            let since = Instant::now();
            while !a_locker_runs() {
                assert!(since.elapsed() < Duration::from_secs(5), "{name}");
                std::thread::sleep(Duration::from_millis(5));
            }
            running.kill().unwrap();
            // It has ended, and nobody has asked how.
            let ended = std::path::PathBuf::from(format!("/proc/{}/status", running.id()));
            while !std::fs::read_to_string(&ended).unwrap().contains("State:\tZ") {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!a_locker_runs(), "{name}");
            running.wait().unwrap();
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn only_the_wrapping_goes_from_a_name() {
        let names = ["swaylock", ".swaylock-wrapp", ".i3lock-color-w", ".hidden", "a-w"];
        assert_eq!(names.map(plain), ["swaylock", "swaylock", "i3lock-color", ".hidden", "a-w"]);
    }
}
